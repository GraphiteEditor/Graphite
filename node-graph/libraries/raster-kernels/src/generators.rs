//! The kernels rendering each [`GeneratorPattern`] across any area of its space at any resolution.

use crate::mandelbrot::{MandelbrotSetup, resolves_in_32_bits};
use core_types::Color;
use glam::{DVec2, IVec2};
use graphic_types::generator::{CellularDistanceFunction, CellularReturnType, DomainWarpType, FractalType, GeneratorPattern, NoiseSettings, NoiseType};
use raster_types::parallel_rows::fill_rows;
use raster_types::{Image, ImageError};

/// The pattern across `area` of its own space, from its minimum to its maximum corner, sampled at the centers of a `width` by `height` grid of pixels.
/// Fails where an image of that size can't be allocated.
/// The rows are rendered in parallel on native targets.
pub fn render_pattern(pattern: &GeneratorPattern, area: [DVec2; 2], width: u32, height: u32) -> Result<Image<Color>, ImageError> {
	let mut image = Image::try_new(width, height, Color::TRANSPARENT)?;
	let pixel_size = (area[1] - area[0]) / DVec2::new(width as f64, height as f64);
	let pixel_center = |x: usize, y: usize| area[0] + (DVec2::new(x as f64, y as f64) + 0.5) * pixel_size;

	match pattern {
		// Across a known area, a Mandelbrot pattern follows a reference orbit as the GPU does
		GeneratorPattern::Mandelbrot(settings) => {
			let setup = MandelbrotSetup::new(settings);
			let (plane_area, plane_texel) = (area.map(|point| setup.plane_point(point)), (pixel_size / setup.scale).min_element());
			let reference = setup.reference_orbit(plane_area, plane_texel);
			let interior_test = setup.has_interior_test() && resolves_in_32_bits(plane_area, plane_texel);
			fill_rows(&mut image.data, width as usize, |y, row| {
				row.iter_mut().enumerate().for_each(|(x, pixel)| {
					*pixel = pattern_gray(setup.sample(setup.plane_point(pixel_center(x, y)), reference.as_ref(), interior_test));
				});
			});
		}
		_ => {
			let sample = pattern_sampler(pattern);
			fill_rows(&mut image.data, width as usize, |y, row| {
				row.iter_mut().enumerate().for_each(|(x, pixel)| *pixel = sample(pixel_center(x, y)));
			});
		}
	}

	Ok(image)
}

/// The area of the pattern's own space that a thumbnail frames, for a pattern with a part worth framing rather than one alike across the whole plane.
pub fn thumbnail_area(pattern: &GeneratorPattern) -> Option<[DVec2; 2]> {
	match pattern {
		GeneratorPattern::Noise(_) => None,
		GeneratorPattern::Mandelbrot(settings) => Some(MandelbrotSetup::new(settings).thumbnail_area()),
	}
}

/// Samples the pattern's color at points in its own space, after the setup shared by every sample.
/// A Mandelbrot pattern is iterated directly in 64 bits, since the points may lie anywhere.
pub fn pattern_sampler(pattern: &GeneratorPattern) -> impl Fn(DVec2) -> Color + Sync + use<> {
	enum Sampler {
		Noise(NoiseSampler),
		Mandelbrot(MandelbrotSetup),
	}
	let sampler = match pattern {
		GeneratorPattern::Noise(settings) => Sampler::Noise(NoiseSampler::new(settings)),
		GeneratorPattern::Mandelbrot(settings) => Sampler::Mandelbrot(MandelbrotSetup::new(settings)),
	};

	move |point| match &sampler {
		Sampler::Noise(noise) => pattern_gray(noise.sample(point)),
		Sampler::Mandelbrot(setup) => pattern_gray(setup.sample(setup.plane_point(point), None, false)),
	}
}

/// A pattern's value from 0 to 1 as the gray at that gamma-encoded level, so middle values show as middle gray and a Gradient Map takes the value as the position along its gradient.
fn pattern_gray(value: f32) -> Color {
	let value = value.clamp(0., 1.);
	Color::from_gamma_srgb_channels(value, value, value, 1.)
}

/// Samples a noise pattern's value, from 0 to 1, at positions in its space.
struct NoiseSampler {
	noise: fastnoise_lite::FastNoiseLite,
	white_noise_seed: Option<i32>,
	domain_warp: bool,
}

impl NoiseSampler {
	fn new(settings: &NoiseSettings) -> Self {
		let mut noise = fastnoise_lite::FastNoiseLite::with_seed(settings.seed as i32);
		noise.set_frequency(Some(1. / (settings.scale as f32).max(f32::EPSILON)));

		// Domain warp
		let domain_warp_type = match settings.domain_warp_type {
			DomainWarpType::None => None,
			DomainWarpType::OpenSimplex2 => Some(fastnoise_lite::DomainWarpType::OpenSimplex2),
			DomainWarpType::OpenSimplex2Reduced => Some(fastnoise_lite::DomainWarpType::OpenSimplex2Reduced),
			DomainWarpType::BasicGrid => Some(fastnoise_lite::DomainWarpType::BasicGrid),
		};
		let domain_warp = domain_warp_type.is_some() && settings.domain_warp_amplitude > 0.;
		noise.set_domain_warp_type(domain_warp_type);
		noise.set_domain_warp_amp(Some(settings.domain_warp_amplitude as f32));

		// Noise and fractal
		let noise_type = match settings.noise_type {
			NoiseType::Perlin => fastnoise_lite::NoiseType::Perlin,
			NoiseType::OpenSimplex2 => fastnoise_lite::NoiseType::OpenSimplex2,
			NoiseType::OpenSimplex2S => fastnoise_lite::NoiseType::OpenSimplex2S,
			NoiseType::Cellular => fastnoise_lite::NoiseType::Cellular,
			NoiseType::ValueCubic => fastnoise_lite::NoiseType::ValueCubic,
			NoiseType::Value => fastnoise_lite::NoiseType::Value,
			NoiseType::WhiteNoise => {
				return Self {
					noise,
					white_noise_seed: Some(settings.seed as i32),
					domain_warp: false,
				};
			}
		};
		noise.set_noise_type(Some(noise_type));
		let fractal_type = match settings.fractal_type {
			FractalType::None => fastnoise_lite::FractalType::None,
			FractalType::FBm => fastnoise_lite::FractalType::FBm,
			FractalType::Ridged => fastnoise_lite::FractalType::Ridged,
			FractalType::PingPong => fastnoise_lite::FractalType::PingPong,
			FractalType::DomainWarpProgressive => fastnoise_lite::FractalType::DomainWarpProgressive,
			FractalType::DomainWarpIndependent => fastnoise_lite::FractalType::DomainWarpIndependent,
		};
		noise.set_fractal_type(Some(fractal_type));
		noise.set_fractal_octaves(Some(settings.fractal_octaves as i32));
		noise.set_fractal_lacunarity(Some(settings.fractal_lacunarity as f32));
		noise.set_fractal_gain(Some(settings.fractal_gain as f32));
		noise.set_fractal_weighted_strength(Some(settings.fractal_weighted_strength as f32));
		noise.set_fractal_ping_pong_strength(Some(settings.fractal_ping_pong_strength as f32));

		// Cellular
		let cellular_distance_function = match settings.cellular_distance_function {
			CellularDistanceFunction::Euclidean => fastnoise_lite::CellularDistanceFunction::Euclidean,
			CellularDistanceFunction::EuclideanSq => fastnoise_lite::CellularDistanceFunction::EuclideanSq,
			CellularDistanceFunction::Manhattan => fastnoise_lite::CellularDistanceFunction::Manhattan,
			CellularDistanceFunction::Hybrid => fastnoise_lite::CellularDistanceFunction::Hybrid,
		};
		let cellular_return_type = match settings.cellular_return_type {
			CellularReturnType::CellValue => fastnoise_lite::CellularReturnType::CellValue,
			CellularReturnType::Nearest => fastnoise_lite::CellularReturnType::Distance,
			CellularReturnType::NextNearest => fastnoise_lite::CellularReturnType::Distance2,
			CellularReturnType::Average => fastnoise_lite::CellularReturnType::Distance2Add,
			CellularReturnType::Difference => fastnoise_lite::CellularReturnType::Distance2Sub,
			CellularReturnType::Product => fastnoise_lite::CellularReturnType::Distance2Mul,
			CellularReturnType::Division => fastnoise_lite::CellularReturnType::Distance2Div,
		};
		noise.set_cellular_distance_function(Some(cellular_distance_function));
		noise.set_cellular_return_type(Some(cellular_return_type));
		noise.set_cellular_jitter(Some(settings.cellular_jitter as f32));

		Self {
			noise,
			white_noise_seed: None,
			domain_warp,
		}
	}

	fn sample(&self, position: DVec2) -> f32 {
		// White noise gives each square of one document unit its own random value
		if let Some(seed) = self.white_noise_seed {
			return white_noise(seed, position.floor().as_ivec2());
		}

		let (mut x, mut y) = (position.x as f32, position.y as f32);
		if self.domain_warp {
			(x, y) = self.noise.domain_warp_2d(x, y);
		}
		(self.noise.get_noise_2d(x, y) + 1.) * 0.5
	}
}

/// A random value from 0 to 1 for each cell of a grid, the same for the same seed and cell. In 32-bit math, which a GPU can match.
fn white_noise(seed: i32, cell: IVec2) -> f32 {
	let [hash, _, _] = pcg3d([cell.x as u32, cell.y as u32, seed as u32]);

	// The top 24 bits, which an f32 holds exactly
	(hash >> 8) as f32 / (1_u32 << 24) as f32
}

/// PCG3D from Jarzynski and Olano's "Hash Functions for GPU Rendering", which spreads every input bit across the result.
pub(crate) fn pcg3d(input: [u32; 3]) -> [u32; 3] {
	let mix = |[x, y, z]: [u32; 3]| {
		let x = x.wrapping_add(y.wrapping_mul(z));
		let y = y.wrapping_add(z.wrapping_mul(x));
		let z = z.wrapping_add(x.wrapping_mul(y));
		[x, y, z]
	};

	let v = mix(input.map(|value| value.wrapping_mul(1_664_525).wrapping_add(1_013_904_223)));
	mix(v.map(|value| value ^ (value >> 16)))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn renders_of_overlapping_areas_agree_where_they_overlap() {
		let noise = GeneratorPattern::Noise(NoiseSettings {
			seed: 7,
			scale: 10.,
			noise_type: NoiseType::OpenSimplex2,
			domain_warp_type: DomainWarpType::None,
			domain_warp_amplitude: 0.,
			fractal_type: FractalType::FBm,
			fractal_octaves: 3,
			fractal_lacunarity: 2.,
			fractal_gain: 0.5,
			fractal_weighted_strength: 0.,
			fractal_ping_pong_strength: 2.,
			cellular_distance_function: CellularDistanceFunction::Euclidean,
			cellular_return_type: CellularReturnType::Nearest,
			cellular_jitter: 1.,
		});

		// One pixel per unit across 0 to 32, and again across 16 to 48, as two neighboring tiles of a render would sample it
		let whole = render_pattern(&noise, [DVec2::ZERO, DVec2::splat(32.)], 32, 32).unwrap();
		let shifted = render_pattern(&noise, [DVec2::splat(16.), DVec2::splat(48.)], 32, 32).unwrap();
		for y in 0..16 {
			for x in 0..16 {
				assert_eq!(whole.data[(y + 16) * 32 + x + 16], shifted.data[y * 32 + x]);
			}
		}
	}

	#[test]
	fn pattern_values_show_as_the_gray_at_that_level() {
		for value in [0., 0.25, 0.5, 0.75, 1.] {
			let [red, green, blue, alpha] = pattern_gray(value).to_gamma_srgb_channels();
			assert!([red, green, blue].iter().all(|channel| (channel - value).abs() < 1e-5) && alpha == 1., "{value} shows as {red}");
		}

		// Values out of range clamp
		assert_eq!(pattern_gray(1.5).to_gamma_srgb_channels()[0], 1.);
		assert_eq!(pattern_gray(-0.5).to_gamma_srgb_channels()[0], 0.);
	}

	#[test]
	fn white_noise_is_the_same_wherever_and_however_finely_it_is_sampled() {
		let white_noise = |seed| {
			GeneratorPattern::Noise(NoiseSettings {
				seed,
				scale: 10.,
				noise_type: NoiseType::WhiteNoise,
				domain_warp_type: DomainWarpType::None,
				domain_warp_amplitude: 0.,
				fractal_type: FractalType::None,
				fractal_octaves: 1,
				fractal_lacunarity: 2.,
				fractal_gain: 0.5,
				fractal_weighted_strength: 0.,
				fractal_ping_pong_strength: 2.,
				cellular_distance_function: CellularDistanceFunction::Euclidean,
				cellular_return_type: CellularReturnType::Nearest,
				cellular_jitter: 1.,
			})
		};

		// Each unit cell keeps its value when sampled four times as finely
		let coarse = render_pattern(&white_noise(3), [DVec2::ZERO, DVec2::splat(4.)], 4, 4).unwrap();
		let fine = render_pattern(&white_noise(3), [DVec2::ZERO, DVec2::splat(4.)], 16, 16).unwrap();
		for y in 0..16 {
			for x in 0..16 {
				assert_eq!(fine.data[y * 16 + x], coarse.data[(y / 4) * 4 + x / 4]);
			}
		}

		// The values spread across the whole range, and another seed gives others
		let luminances: Vec<f32> = coarse.data.iter().map(|color| color.r()).collect();
		assert!(luminances.iter().any(|&value| value < 0.5) && luminances.iter().any(|&value| value > 0.5));
		assert_ne!(render_pattern(&white_noise(4), [DVec2::ZERO, DVec2::splat(4.)], 4, 4).unwrap().data, coarse.data);
	}
}
