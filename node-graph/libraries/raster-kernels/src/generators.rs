//! The kernels rendering each [`GeneratorPattern`] across any area of its space at any resolution.

use crate::mandelbrot::{MandelbrotSetup, ReferenceOrbit, resolves_in_32_bits};
use crate::{RasterKernel, RasterKernelVisitor, Table, Wgsl, gpu_params};
use glam::{DVec2, UVec2};
use graphic_types::generator::{
	CellularDistanceFunction, CellularReturnType, DomainWarpType, FractalType, GeneratorPattern, MandelbrotExterior, MandelbrotFractal, MandelbrotInterior, MandelbrotSettings, NoiseSettings,
	NoiseType,
};

/// Hands `visitor` the kernel rendering `pattern` across `area` of its own space, from its minimum to its maximum corner, into a grid of `size` pixels.
pub fn visit_generator_kernel<V: RasterKernelVisitor>(pattern: &GeneratorPattern, area: [DVec2; 2], size: UVec2, visitor: V) -> V::Output {
	match pattern {
		GeneratorPattern::Noise(settings) => {
			let texel = ((area[1] - area[0]).as_vec2() / size.as_vec2()).to_array();
			visit_noise_kernel(settings, area[0].as_vec2().to_array(), texel, visitor)
		}
		GeneratorPattern::Mandelbrot(settings) => visitor.visit(&MandelbrotKernel::new(settings, area, size)),
	}
}

fn visit_noise_kernel<V: RasterKernelVisitor>(settings: &NoiseSettings, corner: [f32; 2], texel: [f32; 2], visitor: V) -> V::Output {
	let NoiseSettings {
		seed,
		scale,
		noise_type,
		domain_warp_type,
		domain_warp_amplitude,
		fractal_type,
		fractal_octaves,
		fractal_lacunarity,
		fractal_gain,
		fractal_weighted_strength,
		fractal_ping_pong_strength,
		cellular_distance_function,
		cellular_return_type,
		cellular_jitter,
	} = *settings;

	if noise_type == NoiseType::WhiteNoise {
		return visitor.visit(&WhiteNoise { corner, texel, seed: seed as u32 });
	}

	let domain_warp_type = match domain_warp_type {
		DomainWarpType::None => None,
		DomainWarpType::OpenSimplex2 => Some(0),
		DomainWarpType::OpenSimplex2Reduced => Some(1),
		DomainWarpType::BasicGrid => Some(2),
	};
	let noise = NoiseState {
		seed: seed as i32,
		frequency: 1. / (scale as f32).max(f32::EPSILON),
		noise_type: match noise_type {
			NoiseType::OpenSimplex2 | NoiseType::WhiteNoise => 0,
			NoiseType::OpenSimplex2S => 1,
			NoiseType::Cellular => 2,
			NoiseType::Perlin => 3,
			NoiseType::ValueCubic => 4,
			NoiseType::Value => 5,
		},
		rotation_type_3d: 0,
		fractal_type: match fractal_type {
			FractalType::None => 0,
			FractalType::FBm => 1,
			FractalType::Ridged => 2,
			FractalType::PingPong => 3,
			FractalType::DomainWarpProgressive => 4,
			FractalType::DomainWarpIndependent => 5,
		},
		octaves: fractal_octaves as i32,
		lacunarity: fractal_lacunarity as f32,
		gain: fractal_gain as f32,
		weighted_strength: fractal_weighted_strength as f32,
		ping_pong_strength: fractal_ping_pong_strength as f32,
		cellular_distance_func: match cellular_distance_function {
			CellularDistanceFunction::Euclidean => 0,
			CellularDistanceFunction::EuclideanSq => 1,
			CellularDistanceFunction::Manhattan => 2,
			CellularDistanceFunction::Hybrid => 3,
		},
		cellular_return_type: match cellular_return_type {
			CellularReturnType::CellValue => 0,
			CellularReturnType::Nearest => 1,
			CellularReturnType::NextNearest => 2,
			CellularReturnType::Average => 3,
			CellularReturnType::Difference => 4,
			CellularReturnType::Product => 5,
			CellularReturnType::Division => 6,
		},
		cellular_jitter_mod: cellular_jitter as f32,
		domain_warp_type: domain_warp_type.unwrap_or(0),
		domain_warp_amp: domain_warp_amplitude as f32,
	};

	visitor.visit(&NoisePattern {
		corner,
		texel,
		domain_warp: domain_warp_type.is_some() && domain_warp_amplitude > 0.,
		noise,
	})
}

gpu_params! {
	#[derive(Clone)]
	struct NoiseState {
		seed: i32,
		frequency: f32,
		noise_type: i32,
		rotation_type_3d: i32,
		fractal_type: i32,
		octaves: i32,
		lacunarity: f32,
		gain: f32,
		weighted_strength: f32,
		ping_pong_strength: f32,
		cellular_distance_func: i32,
		cellular_return_type: i32,
		cellular_jitter_mod: f32,
		domain_warp_type: i32,
		domain_warp_amp: f32,
	}
}

gpu_params! {
	#[derive(Clone)]
	struct NoisePattern {
		corner: [f32; 2],
		texel: [f32; 2],
		domain_warp: bool,
		noise: NoiseState,
	}
}

impl RasterKernel for NoisePattern {
	const INPUTS: usize = 0;
	fn wgsl() -> Wgsl {
		Wgsl::function(format!("{}\n{}", fastnoise_lite::WGSL_SOURCE, include_str!("wgsl/noise_pattern.wgsl")))
	}
}

gpu_params! {
	#[derive(Clone)]
	struct WhiteNoise {
		corner: [f32; 2],
		texel: [f32; 2],
		seed: u32,
	}
}

impl RasterKernel for WhiteNoise {
	const INPUTS: usize = 0;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/white_noise.wgsl"))
	}
}

gpu_params! {
	/// The kernel rendering a Mandelbrot-style fractal, which [`MandelbrotSetup::sample`] mirrors on the CPU.
	/// Its points follow the reference orbit where there is one, and are otherwise iterated directly in 32 bits.
	#[derive(Clone)]
	struct MandelbrotKernel {
		/// The area's top left corner in the complex plane, and the size of its pixels there.
		corner: [f32; 2],
		texel: [f32; 2],
		/// The area's top left corner relative to the reference point.
		delta_corner: [f32; 2],
		start_constant: [f32; 2],
		added_constant: [f32; 2],
		start_slope: f32,
		added_slope: f32,
		fractal: u32,
		exterior: u32,
		interior: u32,
		iterations: u32,
		power: f32,
		/// The power as an integer, or 0 if it isn't one.
		integer_power: u32,
		frequency: f32,
		bailout_squared: f32,
		log_bailout: f32,
		/// The reference orbit's length, or 0 if points are iterated directly.
		reference_length: u32,
		interior_test: u32,
		/// The values of the reference orbit, each followed by its value as the formula raises it.
		reference_orbit: Table,
	}
}

impl MandelbrotKernel {
	/// The kernel rendering the fractal across `area` of the pattern's space into a grid of `size` pixels.
	/// Sampled in the complex plane rather than the pattern's space, so the kernel's coordinates there round only once.
	fn new(settings: &MandelbrotSettings, area: [DVec2; 2], size: UVec2) -> Self {
		let setup = MandelbrotSetup::new(settings);
		let area = area.map(|point| setup.plane_point(point));
		let texel = (area[1] - area[0]) / size.as_dvec2();
		let finest = texel.min_element();

		// A reference orbit escaping at once leaves points to escape at once too, however imprecisely 32-bit floats place them
		let reference = setup.reference_orbit(area, finest).filter(|reference| reference.values.len() >= 2);
		let interior_test = setup.has_interior_test() && resolves_in_32_bits(area, finest);
		Self::with_reference(&setup, area[0], texel, reference.as_ref(), interior_test)
	}

	/// The kernel for an area with its top left corner at `corner` of the complex plane and pixels `texel` across there, following `reference` if there is one,
	/// and testing for the cardioid and its left bulb with `interior_test`.
	fn with_reference(setup: &MandelbrotSetup, corner: DVec2, texel: DVec2, reference: Option<&ReferenceOrbit>, interior_test: bool) -> Self {
		let reference_orbit = reference.map_or(Table::new([]), |reference| {
			Table::new(reference.values.iter().zip(&reference.raised_values).map(|(value, raised)| [value.x, value.y, raised.x, raised.y]))
		});

		Self {
			corner: corner.as_vec2().to_array(),
			texel: texel.as_vec2().to_array(),
			delta_corner: reference.map_or(DVec2::ZERO, |reference| corner - reference.point).as_vec2().to_array(),
			start_constant: setup.start_constant.as_vec2().to_array(),
			added_constant: setup.added_constant.as_vec2().to_array(),
			start_slope: setup.start_slope as f32,
			added_slope: setup.added_slope as f32,
			fractal: match setup.fractal {
				MandelbrotFractal::ClassicMandelbrot => 0,
				MandelbrotFractal::BurningShip => 1,
				MandelbrotFractal::Tricorn => 2,
			},
			exterior: match setup.exterior {
				MandelbrotExterior::SmoothEscape => 0,
				MandelbrotExterior::DiscreteEscape => 4,
				MandelbrotExterior::Proximity => 1,
				MandelbrotExterior::Tendrils => 2,
				MandelbrotExterior::Rays => 3,
				MandelbrotExterior::ClosestApproach => 5,
				MandelbrotExterior::Flat => 6,
				MandelbrotExterior::Angle => 7,
				MandelbrotExterior::ClosestIteration => 8,
			},
			interior: match setup.interior {
				MandelbrotInterior::Flat => 0,
				MandelbrotInterior::FinalDistance => 1,
				MandelbrotInterior::Period => 2,
				MandelbrotInterior::ClosestApproach => 3,
				MandelbrotInterior::ClosestIteration => 4,
				MandelbrotInterior::FinalAngle => 5,
				MandelbrotInterior::Radius => 6,
				MandelbrotInterior::Angle => 7,
				MandelbrotInterior::Rays => 9,
				MandelbrotInterior::SmoothSettling => 8,
				MandelbrotInterior::DiscreteSettling => 10,
				MandelbrotInterior::Proximity => 11,
			},
			iterations: setup.iterations,
			power: setup.power as f32,
			integer_power: setup.integer_power.unwrap_or(0),
			frequency: setup.frequency,
			bailout_squared: (setup.bailout * setup.bailout) as f32,
			log_bailout: setup.bailout.ln() as f32,
			reference_length: reference.map_or(0, |reference| reference.values.len() as u32),
			interior_test: interior_test as u32,
			reference_orbit,
		}
	}
}

impl RasterKernel for MandelbrotKernel {
	const INPUTS: usize = 0;
	fn wgsl() -> Wgsl {
		Wgsl::function(include_str!("wgsl/mandelbrot.wgsl"))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The Mandelbrot node's defaults, with `power`, at a scale placing the pattern's space on the complex plane.
	fn mandelbrot(power: f64) -> MandelbrotSettings {
		MandelbrotSettings {
			power,
			scale: 1.,
			..Default::default()
		}
	}

	#[test]
	fn areas_too_fine_for_32_bit_floats_follow_a_reference_orbit_at_any_power() {
		let corner = DVec2::new(-1.25, 0.);
		let (shallow, deep) = (2_f64.powi(-8), 2_f64.powi(-30));
		let follows_reference = |power: f64, texel: f64| MandelbrotKernel::new(&mandelbrot(power), [corner, corner + texel * 260.], UVec2::splat(260)).reference_length > 0;

		// Integer powers follow a reference orbit at any depth, while other powers are iterated directly where they can be
		assert!(follows_reference(2., shallow));
		assert!(follows_reference(2., deep));
		assert!(!follows_reference(2.5, shallow));
		assert!(follows_reference(2.5, deep));
	}

	#[test]
	fn the_kernel_samples_the_plane_at_the_scale_of_the_pattern() {
		// A hundred units of the pattern's space span one unit of the plane at the node's default scale
		let kernel = MandelbrotKernel::new(&MandelbrotSettings::default(), [DVec2::new(-200., -100.), DVec2::new(100., 200.)], UVec2::splat(300));
		assert_eq!((kernel.corner, kernel.texel), ([-2., -1.], [0.01, 0.01]));
	}
}
