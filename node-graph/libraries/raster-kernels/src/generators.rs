//! The point functions sampling each [`GeneratorPattern`] anywhere in its space, which the GPU's renders of it match.

use crate::mandelbrot::MandelbrotSetup;
use core_types::Color;
use glam::{DVec2, IVec2};
use graphic_types::generator::{CellularDistanceFunction, CellularReturnType, DomainWarpType, FractalType, GeneratorPattern, NoiseSettings, NoiseType, hash_fraction, pcg3d};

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
	hash_fraction(hash)
}

#[cfg(test)]
mod tests {
	use super::*;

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

		// The centers of a grid of `cells` across the 4 by 4 units from the origin
		let centers = |cells: usize| (0..cells * cells).map(move |index| (DVec2::new((index % cells) as f64, (index / cells) as f64) + 0.5) * 4. / cells as f64);

		// Each unit cell keeps its value when sampled four times as finely
		let sample = pattern_sampler(&white_noise(3));
		let coarse: Vec<Color> = centers(4).map(&sample).collect();
		for (index, point) in centers(16).enumerate() {
			let (x, y) = (index % 16, index / 16);
			assert_eq!(sample(point), coarse[(y / 4) * 4 + x / 4]);
		}

		// The values spread across the whole range, and another seed gives others
		let luminances: Vec<f32> = coarse.iter().map(|color| color.r()).collect();
		assert!(luminances.iter().any(|&value| value < 0.5) && luminances.iter().any(|&value| value > 0.5));
		assert_ne!(centers(4).map(pattern_sampler(&white_noise(4))).collect::<Vec<_>>(), coarse);
	}
}
