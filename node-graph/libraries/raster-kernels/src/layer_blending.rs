//! Blends a layer onto those beneath it by a blend mode, with the W3C Compositing and Blending formulas on gamma-encoded colors, as SVG and the GPU's layers blend.
//! The modes CSS lacks, which layers read what lies beneath to blend by, take the formulas the effects share (see [`crate::blending::blend_gamma`]).

use crate::effect_kernels::Plane;
use core_types::Color;
use core_types::blending::{BlendMode, apply_blend_mode_at_strength, layer_fill_shown};
use core_types::color::BLEND_EDGE_TOLERANCE;

/// The premultiplied gamma-encoded `layer` blended by the mode onto the layers `below` it. O(width × height).
pub fn blend_layer(layer: &Plane<[f32; 4]>, below: &Plane<[f32; 4]>, blend_mode: BlendMode) -> Plane<[f32; 4]> {
	layer.zip(below, |source, backdrop| blend_pixel(source, backdrop, blend_mode))
}

/// One premultiplied pixel blended onto another: its color mixes toward the blend of both as far as the backdrop covers it, and it then composites over the backdrop.
pub fn blend_pixel(source: [f32; 4], backdrop: [f32; 4], blend_mode: BlendMode) -> [f32; 4] {
	blend_pixel_at_strength(source, backdrop, blend_mode, 1.)
}

/// One premultiplied pixel of a layer's full-strength content blended onto another by the mode, faded by the layer's `fill`, or over the backdrop
/// in a mode whose fill moves the content toward its neutral color (see [`BlendMode::fill_moves_layer_toward_neutral`]), moved there by it.
pub fn blend_layer_pixel(content: [f32; 4], backdrop: [f32; 4], blend_mode: BlendMode, fill: f32) -> [f32; 4] {
	match blend_mode.fill_moves_layer_toward_neutral() {
		true => blend_pixel_at_strength(content, backdrop, blend_mode, fill),
		false => blend_pixel(content.map(|channel| channel * fill), backdrop, blend_mode),
	}
}

/// [`blend_pixel`] with the source at `strength`, which moves it toward the mode's neutral color where it blends, and shows it as strongly as [`layer_fill_shown`] gives.
fn blend_pixel_at_strength(source: [f32; 4], backdrop: [f32; 4], blend_mode: BlendMode, strength: f32) -> [f32; 4] {
	let (source_alpha, backdrop_alpha) = (source[3], backdrop[3]);
	if source_alpha <= 0. {
		return backdrop;
	}

	let straight = |pixel: [f32; 4]| match pixel[3] > 0. {
		true => [0, 1, 2].map(|channel| (pixel[channel] / pixel[3]).clamp(0., 1.)),
		false => [0.; 3],
	};
	let (source_color, backdrop_color) = (straight(source), straight(backdrop));
	let blended = match strength < 1. {
		true => blend_at_strength(backdrop_color, source_color, blend_mode, strength),
		false => blend(backdrop_color, source_color, blend_mode),
	};

	let shown = source_alpha * layer_fill_shown(backdrop_alpha, strength);
	let mut result = [0.; 4];
	for channel in 0..3 {
		let mixed = (1. - backdrop_alpha) * source_color[channel] + backdrop_alpha * blended[channel];
		result[channel] = shown * mixed + (1. - shown) * backdrop[channel];
	}
	result[3] = shown + backdrop_alpha * (1. - shown);
	result
}

/// The mode's blend of straight `backdrop` and `source` colors.
fn blend(backdrop: [f32; 3], source: [f32; 3], blend_mode: BlendMode) -> [f32; 3] {
	match blend_mode {
		BlendMode::Hue => set_luminosity(set_saturation(source, saturation(backdrop)), luminosity(backdrop)),
		BlendMode::Saturation => set_luminosity(set_saturation(backdrop, saturation(source)), luminosity(backdrop)),
		BlendMode::Color => set_luminosity(source, luminosity(backdrop)),
		BlendMode::Luminosity => set_luminosity(backdrop, luminosity(source)),
		blend_mode if blend_mode.reads_backdrop() => crate::blending::blend_gamma(backdrop, source, blend_mode),
		_ => [0, 1, 2].map(|channel| blend_channel(backdrop[channel], source[channel], blend_mode)),
	}
}

/// The blend of straight `backdrop` and `source` colors with the source at `strength`, moved toward the mode's neutral color (see [`apply_blend_mode_at_strength`]).
fn blend_at_strength(backdrop: [f32; 3], source: [f32; 3], blend_mode: BlendMode, strength: f32) -> [f32; 3] {
	if !blend_mode.strength_moves_toward_neutral() {
		return blend(backdrop, source, blend_mode);
	}

	let color = |[red, green, blue]: [f32; 3]| Color::from_rgbaf32_unchecked(red, green, blue, 1.);
	let blended = apply_blend_mode_at_strength(color(source), color(backdrop), blend_mode, strength);
	[blended.r(), blended.g(), blended.b()]
}

/// The mode's blend of one channel of the backdrop and source, for the modes that blend each channel on its own.
fn blend_channel(backdrop: f32, source: f32, blend_mode: BlendMode) -> f32 {
	let hard_light = |backdrop: f32, source: f32| match source <= 0.5 {
		true => backdrop * 2. * source,
		false => screen(backdrop, 2. * source - 1.),
	};

	match blend_mode {
		BlendMode::Multiply => backdrop * source,
		BlendMode::Screen => screen(backdrop, source),
		BlendMode::Overlay => hard_light(source, backdrop),
		BlendMode::Darken => backdrop.min(source),
		BlendMode::Lighten => backdrop.max(source),
		BlendMode::ColorDodge if backdrop <= BLEND_EDGE_TOLERANCE => 0.,
		BlendMode::ColorDodge if source >= 1. - BLEND_EDGE_TOLERANCE => 1.,
		BlendMode::ColorDodge => (backdrop / (1. - source)).min(1.),
		BlendMode::ColorBurn if backdrop >= 1. => 1.,
		BlendMode::ColorBurn if source <= 0. => 0.,
		BlendMode::ColorBurn => 1. - ((1. - backdrop) / source).min(1.),
		BlendMode::HardLight => hard_light(backdrop, source),
		BlendMode::SoftLight if source <= 0.5 => backdrop - (1. - 2. * source) * backdrop * (1. - backdrop),
		BlendMode::SoftLight => {
			let darkened = if backdrop <= 0.25 { ((16. * backdrop - 12.) * backdrop + 4.) * backdrop } else { backdrop.sqrt() };
			backdrop + (2. * source - 1.) * (darkened - backdrop)
		}
		BlendMode::Difference => (backdrop - source).abs(),
		BlendMode::Exclusion => backdrop + source - 2. * backdrop * source,
		_ => source,
	}
}

fn screen(backdrop: f32, source: f32) -> f32 {
	backdrop + source - backdrop * source
}

fn luminosity([red, green, blue]: [f32; 3]) -> f32 {
	0.3 * red + 0.59 * green + 0.11 * blue
}

/// The color moved to the `target` luminosity, its channels pulled back toward it where they leave the range from 0 to 1.
fn set_luminosity(color: [f32; 3], target: f32) -> [f32; 3] {
	let shift = target - luminosity(color);
	let color = color.map(|channel| channel + shift);

	// Channels all equal to the luminosity have no spread to pull back, only rounding past the range, which clamping removes
	let luminosity = luminosity(color);
	let (minimum, maximum) = (color[0].min(color[1]).min(color[2]), color[0].max(color[1]).max(color[2]));
	color.map(|channel| {
		let channel = if minimum < 0. && luminosity > minimum {
			luminosity + (channel - luminosity) * luminosity / (luminosity - minimum)
		} else {
			channel
		};
		let channel = if maximum > 1. && maximum > luminosity {
			luminosity + (channel - luminosity) * (1. - luminosity) / (maximum - luminosity)
		} else {
			channel
		};
		channel.clamp(0., 1.)
	})
}

fn saturation([red, green, blue]: [f32; 3]) -> f32 {
	red.max(green).max(blue) - red.min(green).min(blue)
}

/// The color with its channels spread to the `target` saturation, keeping which is largest, middle, and smallest.
fn set_saturation(color: [f32; 3], target: f32) -> [f32; 3] {
	let (minimum, maximum) = (color[0].min(color[1]).min(color[2]), color[0].max(color[1]).max(color[2]));
	if maximum <= minimum {
		return [0.; 3];
	}
	color.map(|channel| (channel - minimum) * target / (maximum - minimum))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn blending_over_nothing_leaves_the_source_as_it_is() {
		let source = [0.2, 0.3, 0.1, 0.5];
		for blend_mode in [BlendMode::Multiply, BlendMode::Screen, BlendMode::Hue, BlendMode::ColorBurn] {
			let blended = blend_pixel(source, [0.; 4], blend_mode);
			assert!(blended.iter().zip(source).all(|(blended, source)| (blended - source).abs() < 1e-6), "{blend_mode:?}");
		}
	}

	#[test]
	fn an_opaque_backdrop_takes_the_blend_of_both_colors() {
		let multiplied = blend_pixel([0.5, 0.5, 0.5, 1.], [0.8, 0.4, 1., 1.], BlendMode::Multiply);
		assert!((multiplied[0] - 0.4).abs() < 1e-6 && (multiplied[1] - 0.2).abs() < 1e-6 && (multiplied[2] - 0.5).abs() < 1e-6);
		assert_eq!(multiplied[3], 1.);

		// Half a source mixes halfway toward the blend
		let screened = blend_pixel([0.25, 0.25, 0.25, 0.5], [0.5, 0.5, 0.5, 1.], BlendMode::Screen);
		assert!((screened[0] - (0.5 * 0.75 + 0.5 * 0.5)).abs() < 1e-6);
	}

	/// The reference formulas, for PSD interop, for the modes CSS lacks and for Color Burn and Color Dodge, at full strength, on a channel of straight gamma-encoded `backdrop` and `source` colors.
	fn reference_formula(blend_mode: BlendMode, backdrop: [f32; 3], source: [f32; 3]) -> [f32; 3] {
		let luma = |color: [f32; 3]| 0.3 * color[0] + 0.59 * color[1] + 0.11 * color[2];
		let color_burn = |b: f32, s: f32| {
			if b >= 1. {
				1.
			} else if s <= 0. {
				0.
			} else {
				1. - ((1. - b) / s).min(1.)
			}
		};
		let color_dodge = |b: f32, s: f32| {
			if b <= 0. {
				0.
			} else if s >= 1. {
				1.
			} else {
				(b / (1. - s)).min(1.)
			}
		};
		let channels = |formula: &dyn Fn(f32, f32) -> f32| [0, 1, 2].map(|channel| formula(backdrop[channel], source[channel]).clamp(0., 1.));

		match blend_mode {
			BlendMode::ColorBurn => channels(&color_burn),
			BlendMode::ColorDodge => channels(&color_dodge),
			BlendMode::LinearBurn => channels(&|b, s| b + s - 1.),
			BlendMode::LinearDodge => channels(&|b, s| b + s),
			BlendMode::VividLight => channels(&|b, s| if s <= 0.5 { color_burn(b, 2. * s) } else { color_dodge(b, 2. * s - 1.) }),
			BlendMode::LinearLight => channels(&|b, s| b + 2. * s - 1.),
			BlendMode::PinLight => channels(&|b, s| if s <= 0.5 { b.min(2. * s) } else { b.max(2. * s - 1.) }),
			BlendMode::HardMix => channels(&|b, s| 256. * b - 255. * (1. - s)),
			BlendMode::Subtract => channels(&|b, s| b - s),
			BlendMode::Divide => channels(&|b, s| {
				if b <= 0. {
					0.
				} else if s <= 0. {
					1.
				} else {
					b / s
				}
			}),
			BlendMode::DarkerColor => {
				if luma(source) < luma(backdrop) {
					source
				} else {
					backdrop
				}
			}
			BlendMode::LighterColor => {
				if luma(source) > luma(backdrop) {
					source
				} else {
					backdrop
				}
			}
			_ => panic!("{blend_mode} blends natively"),
		}
	}

	/// Pairs of a backdrop and a source color, away from Hard Mix's ramp and the lumas' ties.
	const PAIRS: [([f32; 3], [f32; 3]); 4] = [
		([0.2, 0.6, 0.45], [0.85, 0.3, 0.6]),
		([0.9, 0.1, 0.5], [0.3, 0.7, 0.2]),
		([0.55, 0.55, 0.55], [0.05, 0.95, 0.35]),
		([0., 1., 0.3], [0.6, 0.15, 0.8]),
	];

	#[test]
	fn modes_css_lacks_take_the_reference_formulas_over_any_backdrop() {
		for blend_mode in BlendMode::list().into_iter().flatten().copied().filter(BlendMode::reads_backdrop) {
			for (backdrop, source) in PAIRS {
				let expected = reference_formula(blend_mode, backdrop, source);
				let opaque = |[red, green, blue]: [f32; 3]| [red, green, blue, 1.];

				// Over an opaque backdrop, the source takes the formula
				let blended = blend_pixel(opaque(source), opaque(backdrop), blend_mode);
				assert!(
					(0..3).all(|channel| (blended[channel] - expected[channel]).abs() < 1e-5),
					"{blend_mode}: {blended:?} rather than {expected:?}"
				);

				// Over one of half alpha, its color mixes halfway from its own to the formula's, as the 16 native modes do
				let half = [backdrop[0] * 0.5, backdrop[1] * 0.5, backdrop[2] * 0.5, 0.5];
				let blended = blend_pixel(opaque(source), half, blend_mode);
				for channel in 0..3 {
					let mixed = 0.5 * source[channel] + 0.5 * expected[channel];
					assert!((blended[channel] - mixed).abs() < 1e-5, "{blend_mode} over half alpha: {blended:?}");
				}
			}
		}
	}

	#[test]
	fn fills_move_the_content_toward_neutral_in_seven_modes_and_fade_it_in_the_others() {
		let fill = 0.5;
		let reading = BlendMode::list().into_iter().flatten().copied().filter(BlendMode::reads_backdrop);
		for blend_mode in reading.chain([BlendMode::ColorDodge, BlendMode::ColorBurn]) {
			for (backdrop, source) in PAIRS {
				let blended = blend_layer_pixel([source[0], source[1], source[2], 1.], [backdrop[0], backdrop[1], backdrop[2], 1.], blend_mode, fill);

				let expected = match blend_mode {
					// The paint at full strength once moved halfway toward black, white, or middle gray
					BlendMode::ColorDodge | BlendMode::LinearDodge => reference_formula(blend_mode, backdrop, source.map(|channel| fill * channel)),
					BlendMode::ColorBurn | BlendMode::LinearBurn => reference_formula(blend_mode, backdrop, source.map(|channel| 1. - fill * (1. - channel))),
					BlendMode::VividLight | BlendMode::LinearLight => reference_formula(blend_mode, backdrop, source.map(|channel| 0.5 + fill * (channel - 0.5))),
					// A ramp a fill of half makes `clamp(2b - 1 + s)`
					BlendMode::HardMix => [0, 1, 2].map(|channel| Color::blend_hard_mix_at_strength(backdrop[channel], source[channel], fill).clamp(0., 1.)),
					// Halfway from the backdrop to the blend
					_ => {
						let full = reference_formula(blend_mode, backdrop, source);
						[0, 1, 2].map(|channel| backdrop[channel] + (full[channel] - backdrop[channel]) * fill)
					}
				};
				assert!(
					(0..3).all(|channel| (blended[channel] - expected[channel]).abs() < 1e-5),
					"{blend_mode}: {blended:?} rather than {expected:?}"
				);
				assert!((blended[3] - 1.).abs() < 1e-6, "{blend_mode} covers the opaque backdrop");
			}
		}

		// Where nothing lies beneath, the fill fades the content as it is, as a fill fades content in the other modes
		let faded = blend_layer_pixel([0.8, 0.4, 0.2, 1.], [0.; 4], BlendMode::LinearDodge, fill);
		assert!(faded.iter().zip([0.4, 0.2, 0.1, 0.5]).all(|(channel, expected)| (channel - expected).abs() < 1e-6), "{faded:?}");
	}

	#[test]
	fn fills_moving_layers_toward_neutral_blend_their_share_at_full_strength_over_opaque_backdrops_and_change_nothing_at_no_fill() {
		let close = |ours: [f32; 4], expected: [f32; 4]| ours.iter().zip(expected).all(|(ours, expected)| (ours - expected).abs() < 1e-5);
		let premultiplied = |[red, green, blue]: [f32; 3], alpha: f32| [red * alpha, green * alpha, blue * alpha, alpha];
		let pushed = |blend_mode: BlendMode, source: [f32; 3], fill: f32| {
			source.map(|channel| match blend_mode {
				BlendMode::ColorDodge | BlendMode::LinearDodge => fill * channel,
				BlendMode::ColorBurn | BlendMode::LinearBurn => 1. - fill * (1. - channel),
				_ => 0.5 + fill * (channel - 0.5),
			})
		};

		let modes = [
			BlendMode::ColorDodge,
			BlendMode::ColorBurn,
			BlendMode::LinearDodge,
			BlendMode::LinearBurn,
			BlendMode::VividLight,
			BlendMode::LinearLight,
		];
		for blend_mode in modes {
			for (backdrop, source) in PAIRS {
				for alpha in [1., 0.5] {
					for fill in [0., 0.3, 1.] {
						// Over an opaque backdrop, the content's share blends the paint moved toward neutral at full strength, the rest showing the backdrop, for PSD interop
						let full = reference_formula(blend_mode, backdrop, pushed(blend_mode, source, fill));
						let expected = [0, 1, 2].map(|channel| alpha * full[channel] + (1. - alpha) * backdrop[channel]);
						let blended = blend_layer_pixel(premultiplied(source, alpha), premultiplied(backdrop, 1.), blend_mode, fill);
						assert!(close(blended, premultiplied(expected, 1.)), "{blend_mode} at fill {fill}, alpha {alpha}: {blended:?}");

						// Over nothing, the fill fades the content as it is
						let blended = blend_layer_pixel(premultiplied(source, alpha), [0.; 4], blend_mode, fill);
						assert!(close(blended, premultiplied(source, alpha * fill)), "{blend_mode} at fill {fill} over nothing: {blended:?}");
					}

					for backdrop_alpha in [0.25, 0.5, 0.75] {
						let beneath = premultiplied(backdrop, backdrop_alpha);

						// No fill leaves a partly covering backdrop as it is, alpha included
						let unfilled = blend_layer_pixel(premultiplied(source, alpha), beneath, blend_mode, 0.);
						assert!(close(unfilled, beneath), "{blend_mode} at no fill over alpha {backdrop_alpha}: {unfilled:?}");

						// A full fill blends by the W3C's general formula, mixing toward the blend as far as the backdrop covers
						let blend = reference_formula(blend_mode, backdrop, source);
						let mixed = [0, 1, 2].map(|channel| (1. - backdrop_alpha) * source[channel] + backdrop_alpha * blend[channel]);
						let expected = [0, 1, 2]
							.map(|channel| alpha * mixed[channel] + (1. - alpha) * beneath[channel])
							.into_iter()
							.chain([alpha + (1. - alpha) * backdrop_alpha])
							.collect::<Vec<f32>>();
						let filled = blend_layer_pixel(premultiplied(source, alpha), beneath, blend_mode, 1.);
						assert!(close(filled, expected.try_into().unwrap()), "{blend_mode} at full fill over alpha {backdrop_alpha}: {filled:?}");
					}
				}
			}
		}

		// An opaque layer at no fill over half alpha leaves that alpha
		let unfilled = blend_layer_pixel([0.8, 0.4, 0.2, 1.], [0.25, 0.25, 0.25, 0.5], BlendMode::LinearDodge, 0.);
		assert!((unfilled[3] - 0.5).abs() < 1e-6, "{unfilled:?}");
	}

	#[test]
	fn the_luminosity_of_black_over_any_gray_is_black() {
		for level in 0..=255 {
			let gray = level as f32 / 255.;
			let blended = blend_pixel([0., 0., 0., 1.], [gray, gray, gray, 1.], BlendMode::Luminosity);
			assert!(blended.iter().take(3).all(|&channel| channel.abs() < 1e-6), "gray {level} gives {blended:?}");
		}
	}
}
