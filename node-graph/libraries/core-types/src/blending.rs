use crate::color::Color;
use core::fmt::Display;
use num_enum::{FromPrimitive, IntoPrimitive};

#[repr(i32)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(dyn_any::DynAny, graphene_hash::CacheHash, Debug, Default, Clone, Copy, Eq, PartialEq, Hash, FromPrimitive, IntoPrimitive)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BlendMode {
	// Basic group
	#[default]
	Normal,

	// Darken group
	Darken,
	Multiply,
	ColorBurn,
	LinearBurn,
	DarkerColor,

	// Lighten group
	Lighten,
	Screen,
	ColorDodge,
	LinearDodge,
	LighterColor,

	// Contrast group
	Overlay,
	SoftLight,
	HardLight,
	VividLight,
	LinearLight,
	PinLight,
	HardMix,

	// Inversion group
	Difference,
	Exclusion,
	Subtract,
	Divide,

	// Component group
	Hue,
	Saturation,
	Color,
	Luminosity,

	// Other stuff
	Erase,
	Restore,
	MultiplyAlpha,
}

impl BlendMode {
	/// All standard blend modes ordered by group.
	pub fn list() -> [&'static [BlendMode]; 6] {
		use BlendMode::*;
		[
			// Normal group
			&[Normal],
			// Darken group
			&[Darken, Multiply, ColorBurn, LinearBurn, DarkerColor],
			// Lighten group
			&[Lighten, Screen, ColorDodge, LinearDodge, LighterColor],
			// Contrast group
			&[Overlay, SoftLight, HardLight, VividLight, LinearLight, PinLight, HardMix],
			// Inversion group
			&[Difference, Exclusion, Subtract, Divide],
			// Component group
			&[Hue, Saturation, Color, Luminosity],
		]
	}

	pub fn index_in_list(&self) -> Option<usize> {
		Self::list().iter().flat_map(|x| x.iter()).position(|&blend_mode| blend_mode == *self)
	}

	/// Whether a layer in this mode reads what lies beneath it to blend, since neither SVG's `mix-blend-mode` nor Vello's layers have the mode.
	/// The alpha-only utility modes, hidden from the list, draw layers normally.
	pub fn reads_backdrop(&self) -> bool {
		self.to_svg_style_name().is_none() && !matches!(self, BlendMode::Erase | BlendMode::Restore | BlendMode::MultiplyAlpha)
	}

	/// Whether a paint's strength (an effect's opacity, or a layer's fill) moves its color toward the mode's neutral color, which then blends at full strength, rather than fading the blend, for PSD interop.
	pub fn strength_moves_toward_neutral(&self) -> bool {
		use BlendMode::*;
		matches!(self, ColorDodge | LinearDodge | ColorBurn | LinearBurn | VividLight | LinearLight | HardMix)
	}

	/// Whether a layer's fill moves its content toward the mode's neutral color (see [`Self::strength_moves_toward_neutral`]) rather than fading it, for PSD interop.
	/// The layer then reads what lies beneath it to blend (see [`Self::layer_reads_backdrop`]).
	pub fn fill_moves_layer_toward_neutral(&self) -> bool {
		self.strength_moves_toward_neutral()
	}

	/// Whether a layer in this mode at this `fill` reads what lies beneath it to blend: in a mode neither SVG's `mix-blend-mode` nor Vello's layers have,
	/// or below a full fill moving it toward the mode's neutral color, which Color Dodge and Color Burn layers otherwise blend natively without.
	pub fn layer_reads_backdrop(&self, fill: f32) -> bool {
		self.reads_backdrop() || (fill < 1. && self.fill_moves_layer_toward_neutral())
	}

	/// Convert the enum to the CSS string for the blend mode.
	/// [Read more](https://developer.mozilla.org/en-US/docs/Web/CSS/blend-mode#values)
	pub fn to_svg_style_name(&self) -> Option<&'static str> {
		match self {
			// Normal group
			BlendMode::Normal => Some("normal"),
			// Darken group
			BlendMode::Darken => Some("darken"),
			BlendMode::Multiply => Some("multiply"),
			BlendMode::ColorBurn => Some("color-burn"),
			// Lighten group
			BlendMode::Lighten => Some("lighten"),
			BlendMode::Screen => Some("screen"),
			BlendMode::ColorDodge => Some("color-dodge"),
			// Contrast group
			BlendMode::Overlay => Some("overlay"),
			BlendMode::SoftLight => Some("soft-light"),
			BlendMode::HardLight => Some("hard-light"),
			// Inversion group
			BlendMode::Difference => Some("difference"),
			BlendMode::Exclusion => Some("exclusion"),
			// Component group
			BlendMode::Hue => Some("hue"),
			BlendMode::Saturation => Some("saturation"),
			BlendMode::Color => Some("color"),
			BlendMode::Luminosity => Some("luminosity"),
			_ => None,
		}
	}

	/// Renders the blend mode CSS style declaration.
	/// A mode CSS lacks, which layers read what lies beneath to blend by, draws normally where nothing beneath can be read, as for content without bounds.
	pub fn render(&self) -> String {
		format!(
			r#" mix-blend-mode: {};"#,
			self.to_svg_style_name().unwrap_or_else(|| {
				if !self.reads_backdrop() {
					log::warn!("Unsupported blend mode {self:?}");
				}
				"normal"
			})
		)
	}
}

impl Display for BlendMode {
	fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
		match self {
			// Normal group
			BlendMode::Normal => write!(f, "Normal"),
			// Darken group
			BlendMode::Darken => write!(f, "Darken"),
			BlendMode::Multiply => write!(f, "Multiply"),
			BlendMode::ColorBurn => write!(f, "Color Burn"),
			BlendMode::LinearBurn => write!(f, "Linear Burn"),
			BlendMode::DarkerColor => write!(f, "Darker Color"),
			// Lighten group
			BlendMode::Lighten => write!(f, "Lighten"),
			BlendMode::Screen => write!(f, "Screen"),
			BlendMode::ColorDodge => write!(f, "Color Dodge"),
			BlendMode::LinearDodge => write!(f, "Linear Dodge (Add)"),
			BlendMode::LighterColor => write!(f, "Lighter Color"),
			// Contrast group
			BlendMode::Overlay => write!(f, "Overlay"),
			BlendMode::SoftLight => write!(f, "Soft Light"),
			BlendMode::HardLight => write!(f, "Hard Light"),
			BlendMode::VividLight => write!(f, "Vivid Light"),
			BlendMode::LinearLight => write!(f, "Linear Light"),
			BlendMode::PinLight => write!(f, "Pin Light"),
			BlendMode::HardMix => write!(f, "Hard Mix"),
			// Inversion group
			BlendMode::Difference => write!(f, "Difference"),
			BlendMode::Exclusion => write!(f, "Exclusion"),
			BlendMode::Subtract => write!(f, "Subtract"),
			BlendMode::Divide => write!(f, "Divide"),
			// Component group
			BlendMode::Hue => write!(f, "Hue"),
			BlendMode::Saturation => write!(f, "Saturation"),
			BlendMode::Color => write!(f, "Color"),
			BlendMode::Luminosity => write!(f, "Luminosity"),
			// Other utility blend modes (hidden from the normal list)
			BlendMode::Erase => write!(f, "Erase"),
			BlendMode::Restore => write!(f, "Restore"),
			BlendMode::MultiplyAlpha => write!(f, "Multiply Alpha"),
		}
	}
}

/// Composites `foreground` over `background` with the given blend mode, fading the result by `opacity`.
#[inline(always)]
pub fn blend_colors(foreground: Color, background: Color, blend_mode: BlendMode, opacity: f32) -> Color {
	// The alpha-only utility modes composite no color, so opacity interpolates their alpha toward the backdrop's instead
	let faded_alpha = |applied: Color| background.with_alpha(background.a() + (applied.a() - background.a()) * opacity);

	let target_color = match blend_mode {
		// Other utility blend modes (hidden from the normal list) - do not have alpha blend
		BlendMode::Erase => return faded_alpha(background.alpha_subtract(foreground)),
		BlendMode::Restore => return faded_alpha(background.alpha_add(foreground)),
		BlendMode::MultiplyAlpha => return faded_alpha(background.alpha_multiply(foreground)),
		blend_mode => {
			let mixed = apply_blend_mode(foreground, background, blend_mode);

			// The mode only mixes where the backdrop has coverage, so its alpha interpolates each channel from the raw color to the mixed color
			let channel = |foreground_channel: f32, mixed_channel: f32| foreground_channel * (1. - background.a()) + mixed_channel * background.a();
			Color::from_rgbaf32_unchecked(channel(foreground.r(), mixed.r()), channel(foreground.g(), mixed.g()), channel(foreground.b(), mixed.b()), mixed.a())
		}
	};

	background.alpha_blend(target_color.with_alpha(target_color.a() * opacity))
}

/// Mixes the two colors by the blend mode's own formula, leaving the alpha compositing to the caller.
pub fn apply_blend_mode(foreground: Color, background: Color, blend_mode: BlendMode) -> Color {
	match blend_mode {
		// Normal group
		BlendMode::Normal => background.blend_rgb(foreground, Color::blend_normal),
		// Darken group
		BlendMode::Darken => background.blend_rgb(foreground, Color::blend_darken),
		BlendMode::Multiply => background.blend_rgb(foreground, Color::blend_multiply),
		BlendMode::ColorBurn => background.blend_rgb(foreground, Color::blend_color_burn),
		BlendMode::LinearBurn => background.blend_rgb(foreground, Color::blend_linear_burn),
		BlendMode::DarkerColor => background.blend_darker_color(foreground),
		// Lighten group
		BlendMode::Lighten => background.blend_rgb(foreground, Color::blend_lighten),
		BlendMode::Screen => background.blend_rgb(foreground, Color::blend_screen),
		BlendMode::ColorDodge => background.blend_rgb(foreground, Color::blend_color_dodge),
		BlendMode::LinearDodge => background.blend_rgb(foreground, Color::blend_linear_dodge),
		BlendMode::LighterColor => background.blend_lighter_color(foreground),
		// Contrast group
		BlendMode::Overlay => background.blend_rgb(foreground, Color::blend_overlay),
		BlendMode::SoftLight => background.blend_rgb(foreground, Color::blend_softlight),
		BlendMode::HardLight => background.blend_rgb(foreground, Color::blend_hardlight),
		BlendMode::VividLight => background.blend_rgb(foreground, Color::blend_vivid_light),
		BlendMode::LinearLight => background.blend_rgb(foreground, Color::blend_linear_light),
		BlendMode::PinLight => background.blend_rgb(foreground, Color::blend_pin_light),
		BlendMode::HardMix => background.blend_rgb(foreground, Color::blend_hard_mix),
		// Inversion group
		BlendMode::Difference => background.blend_rgb(foreground, Color::blend_difference),
		BlendMode::Exclusion => background.blend_rgb(foreground, Color::blend_exclusion),
		BlendMode::Subtract => background.blend_rgb(foreground, Color::blend_subtract),
		BlendMode::Divide => background.blend_rgb(foreground, Color::blend_divide),
		// Component group
		BlendMode::Hue => background.blend_hue(foreground),
		BlendMode::Saturation => background.blend_saturation(foreground),
		BlendMode::Color => background.blend_color(foreground),
		BlendMode::Luminosity => background.blend_luminosity(foreground),
		// The alpha-only utility modes mix no color, so the foreground passes through for the caller to composite
		BlendMode::Erase | BlendMode::Restore | BlendMode::MultiplyAlpha => foreground,
	}
}

/// How strongly a layer whose fill moves it toward neutral (see [`BlendMode::fill_moves_layer_toward_neutral`]) shows over a backdrop of `backdrop_alpha`: fully over an opaque one,
/// by its `fill` over nothing, and between, the harmonic mean of the two weighted by that alpha, which shows nothing at no fill.
pub fn layer_fill_shown(backdrop_alpha: f32, fill: f32) -> f32 {
	let weighted = (1. - backdrop_alpha) + backdrop_alpha * fill;
	if weighted <= 0. { 0. } else { (fill / weighted).min(1.) }
}

/// Like [`apply_blend_mode`], with the foreground at `strength` (from 0 to 1) moved toward the mode's neutral color where it does that (see [`BlendMode::strength_moves_toward_neutral`]),
/// for the caller to composite at full strength. Other modes take the foreground as it is, for the caller to fade the blend by the strength.
pub fn apply_blend_mode_at_strength(foreground: Color, background: Color, blend_mode: BlendMode, strength: f32) -> Color {
	let toward = |neutral: f32| {
		let moved = |channel: f32| neutral + strength * (channel - neutral);
		Color::from_rgbaf32_unchecked(moved(foreground.r()), moved(foreground.g()), moved(foreground.b()), foreground.a())
	};

	match blend_mode {
		BlendMode::ColorDodge | BlendMode::LinearDodge => apply_blend_mode(toward(0.), background, blend_mode),
		BlendMode::ColorBurn | BlendMode::LinearBurn => apply_blend_mode(toward(1.), background, blend_mode),
		BlendMode::VividLight | BlendMode::LinearLight => apply_blend_mode(toward(0.5), background, blend_mode),
		BlendMode::HardMix => background.blend_rgb(foreground, |backdrop, source| Color::blend_hard_mix_at_strength(backdrop, source, strength)),
		_ => apply_blend_mode(foreground, background, blend_mode),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn blend_modes_with_a_hard_edge_take_a_channel_a_hair_off_black_or_white_as_it() {
		// Color Burn keeps a white backdrop white under any source, and gives black for a black source otherwise
		for backdrop in [1., 1. - 1e-7, 1. + 2e-7] {
			assert_eq!(Color::blend_color_burn(backdrop, 0.), 1., "a backdrop of {backdrop}");
		}
		for source in [0., 1e-7, -1e-7] {
			assert_eq!(Color::blend_color_burn(0.5, source), 0., "a source of {source}");
		}

		// Color Dodge, like Divide, keeps a black backdrop black under any source, even white, and turns any other white under a white source.
		// Divide also turns any other white under a black source.
		for backdrop in [0., 1e-7, -1e-7] {
			assert_eq!(Color::blend_color_dodge(backdrop, 1.), 0., "a backdrop of {backdrop}");
		}
		for source in [1., 1. - 1e-7, 1. + 2e-7] {
			assert_eq!(Color::blend_color_dodge(0.5, source), 1., "a source of {source}");
		}
		for backdrop in [0., 1e-7, -1e-7] {
			assert_eq!(Color::blend_divide(backdrop, 0.5), 0., "a backdrop of {backdrop}");
		}
		for source in [0., 1e-7, -1e-7] {
			assert_eq!(Color::blend_divide(0.5, source), 1., "a source of {source}");
		}

		// Past the tolerance the modes follow their formulas
		assert!((Color::blend_color_burn(0.99, 0.5) - 0.98).abs() < 1e-6);
		assert!((Color::blend_color_dodge(0.25, 0.5) - 0.5).abs() < 1e-6);
		assert!((Color::blend_divide(0.25, 0.5) - 0.5).abs() < 1e-6);
	}

	#[test]
	fn overlay_is_hard_light_with_swapped_operands() {
		let a = Color::from_rgbaf32_unchecked(0.8, 0.3, 0.6, 1.);
		let b = Color::from_rgbaf32_unchecked(0.2, 0.7, 0.4, 1.);

		let overlay = apply_blend_mode(a, b, BlendMode::Overlay);
		let swapped_hard_light = apply_blend_mode(b, a, BlendMode::HardLight);

		assert!((overlay.r() - swapped_hard_light.r()).abs() < 1e-5, "red was {} vs {}", overlay.r(), swapped_hard_light.r());
		assert!((overlay.g() - swapped_hard_light.g()).abs() < 1e-5, "green was {} vs {}", overlay.g(), swapped_hard_light.g());
		assert!((overlay.b() - swapped_hard_light.b()).abs() < 1e-5, "blue was {} vs {}", overlay.b(), swapped_hard_light.b());
	}

	#[test]
	fn blended_colors_keep_the_foreground_alpha() {
		let foreground = Color::from_rgbaf32_unchecked(0.8, 0.3, 0.6, 0.25);
		let background = Color::from_rgbaf32_unchecked(0.2, 0.7, 0.4, 1.);

		let modes = [
			BlendMode::Multiply,
			BlendMode::Overlay,
			BlendMode::DarkerColor,
			BlendMode::LighterColor,
			BlendMode::Hue,
			BlendMode::Saturation,
			BlendMode::Color,
			BlendMode::Luminosity,
		];
		for mode in modes {
			let blended = apply_blend_mode(foreground, background, mode);
			assert!((blended.a() - 0.25).abs() < 1e-5, "{mode} alpha was {}", blended.a());
		}
	}

	#[test]
	fn blending_over_nothing_keeps_the_foreground_color() {
		let red = Color::from_rgbaf32_unchecked(1., 0., 0., 1.);

		// Over a transparent backdrop, Multiply leaves the color alone rather than darkening it toward the backdrop's black
		let over_nothing = blend_colors(red, Color::TRANSPARENT, BlendMode::Multiply, 1.);
		assert_eq!(over_nothing, red);

		// A half-covering gray backdrop multiplies in half way
		let gray = Color::from_rgbaf32_unchecked(0.5, 0.5, 0.5, 0.5);
		let over_gray = blend_colors(red, gray, BlendMode::Multiply, 1.);
		assert!((over_gray.r() - 0.75).abs() < 1e-5, "red was {}", over_gray.r());
		assert!((over_gray.a() - 1.).abs() < 1e-5, "alpha was {}", over_gray.a());
	}

	#[test]
	fn darker_color_ignores_backdrop_alpha() {
		// The backdrop's low alpha doesn't darken its color, so the 0.4 gray foreground is the darker color
		let foreground = Color::from_rgbaf32_unchecked(0.4, 0.4, 0.4, 1.);
		let background = Color::from_rgbaf32_unchecked(0.5, 0.5, 0.5, 0.2);

		let blended = apply_blend_mode(foreground, background, BlendMode::DarkerColor);

		assert!((blended.r() - 0.4).abs() < 1e-5, "red was {}", blended.r());
		assert!((blended.a() - 1.).abs() < 1e-5, "alpha was {}", blended.a());
	}

	#[test]
	fn darker_and_lighter_color_pick_the_whole_color_by_luma() {
		// Blue's luma (0.11) is below the gray's (0.3), though its mean channel (a third) is above it
		let blue = Color::from_rgbaf32_unchecked(0., 0., 1., 1.);
		let gray = Color::from_rgbaf32_unchecked(0.3, 0.3, 0.3, 1.);

		assert_eq!(apply_blend_mode(gray, blue, BlendMode::DarkerColor), blue);
		assert_eq!(apply_blend_mode(gray, blue, BlendMode::LighterColor), gray);
		assert_eq!(apply_blend_mode(blue, gray, BlendMode::DarkerColor), blue);

		// Where the lumas tie, the backdrop stays, with the paint's alpha
		let tied = Color::from_rgbaf32_unchecked(0.3, 0.3, 0.3, 0.5);
		assert_eq!(apply_blend_mode(tied, gray, BlendMode::DarkerColor), gray.with_alpha(0.5));
	}

	#[test]
	fn hard_mix_ramps_steeper_with_strength_to_a_256th_wide_where_the_channels_sum_to_one() {
		let hard_mix = |backdrop: f32, source: f32, strength: f32| Color::blend_hard_mix_at_strength(backdrop, source, strength).clamp(0., 1.);

		// At full strength, white past a sum of 1 and black short of it, even a level away
		assert_eq!(hard_mix(0.6, 0.5, 1.), 1.);
		assert_eq!(hard_mix(0.5, 0.49, 1.), 0.);
		assert_eq!(hard_mix(0.5, 0.51, 1.), 1.);

		// For PSD interop, half a fill gives clamp(2b - 1 + s), and no strength leaves the backdrop as it is
		for (backdrop, source) in [(0.5, 0.3), (0.4, 0.4), (0.7, 0.1)] {
			let half = hard_mix(backdrop, source, 128. / 255.);
			assert!((half - (2. * backdrop - 1. + source).clamp(0., 1.)).abs() < 0.01, "{backdrop}, {source}: {half}");
			assert_eq!(hard_mix(backdrop, source, 0.), backdrop);
		}
	}

	#[test]
	fn strength_moves_a_paint_toward_the_modes_neutral_color() {
		let backdrop = Color::from_rgbaf32_unchecked(0.4, 0.4, 0.4, 1.);
		let paint = Color::from_rgbaf32_unchecked(0.8, 0.8, 0.8, 1.);
		let at_half = |blend_mode: BlendMode| apply_blend_mode_at_strength(paint, backdrop, blend_mode, 0.5).r();

		// Half the paint added, the paint halfway to white burned in, and the paint halfway to middle gray lighting
		assert!((at_half(BlendMode::LinearDodge) - 0.8).abs() < 1e-6, "{}", at_half(BlendMode::LinearDodge));
		assert!((at_half(BlendMode::LinearBurn) - 0.3).abs() < 1e-6, "{}", at_half(BlendMode::LinearBurn));
		assert!((at_half(BlendMode::LinearLight) - 0.7).abs() < 1e-6, "{}", at_half(BlendMode::LinearLight));

		// The modes whose strength fades their blend take the paint as it is
		assert_eq!(at_half(BlendMode::Subtract), apply_blend_mode(paint, backdrop, BlendMode::Subtract).r());

		// Layers read what lies beneath for the ten modes CSS lacks, of which five move their content toward neutral by their fill
		let reading: Vec<BlendMode> = BlendMode::list().into_iter().flatten().copied().filter(BlendMode::reads_backdrop).collect();
		assert_eq!(reading.len(), 10);
		assert_eq!(reading.iter().filter(|blend_mode| blend_mode.fill_moves_layer_toward_neutral()).count(), 5);
		assert!(!BlendMode::Erase.reads_backdrop());

		// Color Dodge and Color Burn do too below a full fill, which they otherwise blend natively at
		for blend_mode in [BlendMode::ColorDodge, BlendMode::ColorBurn] {
			assert!(!blend_mode.reads_backdrop() && !blend_mode.layer_reads_backdrop(1.) && blend_mode.layer_reads_backdrop(0.5) && blend_mode.layer_reads_backdrop(0.));
		}
		assert!(!BlendMode::Multiply.layer_reads_backdrop(0.5) && BlendMode::LinearBurn.layer_reads_backdrop(1.));
	}

	#[test]
	fn source_over_weights_straight_colors_by_alpha() {
		let over = Color::from_rgbaf32_unchecked(1., 0., 0., 0.5);
		let under = Color::from_rgbaf32_unchecked(0., 0., 1., 1.);

		let blended = under.alpha_blend(over);

		assert!((blended.r() - 0.5).abs() < 1e-5, "red was {}", blended.r());
		assert!((blended.b() - 0.5).abs() < 1e-5, "blue was {}", blended.b());
		assert!((blended.a() - 1.).abs() < 1e-5, "alpha was {}", blended.a());
	}

	#[test]
	fn alpha_only_modes_fade_with_opacity() {
		let foreground = Color::from_rgbaf32_unchecked(0.9, 0.9, 0.9, 1.);
		let background = Color::from_rgbaf32_unchecked(0.3, 0.5, 0.7, 1.);

		// A full-opacity erase removes all coverage, and half opacity fades that effect halfway back toward the backdrop
		let full = blend_colors(foreground, background, BlendMode::Erase, 1.);
		let half = blend_colors(foreground, background, BlendMode::Erase, 0.5);

		assert!((full.a() - 0.).abs() < 1e-5, "alpha was {}", full.a());
		assert!((half.a() - 0.5).abs() < 1e-5, "alpha was {}", half.a());
		assert!((half.r() - 0.3).abs() < 1e-5, "red was {}", half.r());
	}

	// A transcription of the specification's pseudocode for the component blend modes, on gamma-encoded channels:
	// https://www.w3.org/TR/compositing-1/#blendingnonseparable
	mod specification {
		pub fn lum(c: [f32; 3]) -> f32 {
			0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
		}

		fn clip_color(c: [f32; 3]) -> [f32; 3] {
			let l = lum(c);
			let n = c[0].min(c[1]).min(c[2]);
			let x = c[0].max(c[1]).max(c[2]);

			let mut c = c;
			if n < 0. {
				c = c.map(|channel| l + (channel - l) * l / (l - n));
			}
			if x > 1. {
				c = c.map(|channel| l + (channel - l) * (1. - l) / (x - l));
			}
			c
		}

		pub fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
			let d = l - lum(c);
			clip_color(c.map(|channel| channel + d))
		}

		pub fn sat(c: [f32; 3]) -> f32 {
			c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
		}

		pub fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
			let mut order = [0, 1, 2];
			order.sort_by(|&a, &b| c[a].total_cmp(&c[b]));
			let [min, mid, max] = order;

			let mut result = [0.; 3];
			if c[max] > c[min] {
				result[mid] = (c[mid] - c[min]) * s / (c[max] - c[min]);
				result[max] = s;
			}
			result
		}
	}

	#[test]
	fn component_modes_match_the_specification() {
		use specification::{lum, sat, set_lum, set_sat};

		let colors = [
			[0.8, 0.3, 0.6],
			[0.2, 0.7, 0.4],
			[1., 0., 0.],
			[0.05, 0.1, 0.95],
			[0.5, 0.5, 0.5],
			[0.95, 0.9, 0.1],
			[0., 0., 0.],
			[1., 1., 1.],
		];

		for backdrop in colors {
			for source in colors {
				let expectations = [
					(BlendMode::Hue, set_lum(set_sat(source, sat(backdrop)), lum(backdrop))),
					(BlendMode::Saturation, set_lum(set_sat(backdrop, sat(source)), lum(backdrop))),
					(BlendMode::Color, set_lum(source, lum(backdrop))),
					(BlendMode::Luminosity, set_lum(backdrop, lum(source))),
				];

				for (mode, expected) in expectations {
					let foreground = Color::from_gamma_srgb_channels(source[0], source[1], source[2], 1.);
					let background = Color::from_gamma_srgb_channels(backdrop[0], backdrop[1], backdrop[2], 1.);
					let [r, g, b, _] = apply_blend_mode(foreground, background, mode).to_gamma_srgb_channels();

					for (ours, expected) in [r, g, b].into_iter().zip(expected) {
						assert!((ours - expected).abs() < 1e-5, "{mode} of {source:?} over {backdrop:?} gave {:?}, not {expected:?}", [r, g, b]);
					}
				}
			}
		}
	}

	#[test]
	fn color_mode_pulls_an_overshooting_channel_back_without_shifting_its_luma() {
		let red = Color::from_gamma_srgb_channels(1., 0., 0., 1.);
		let gray = Color::from_gamma_srgb_channels(0.5, 0.5, 0.5, 1.);

		// Raising red's 0.3 luma to the gray's 0.5 puts red at 1.2, so every channel is pulled 5/7 of the way back toward 0.5
		let [r, g, b, _] = apply_blend_mode(red, gray, BlendMode::Color).to_gamma_srgb_channels();
		assert!((r - 1.).abs() < 1e-5 && (g - 2. / 7.).abs() < 1e-5 && (b - 2. / 7.).abs() < 1e-5, "got {r}, {g}, {b}");

		// A gray backdrop has only luma to keep, so it takes on the red's
		let [r, g, b, _] = apply_blend_mode(red, gray, BlendMode::Luminosity).to_gamma_srgb_channels();
		assert!((r - 0.3).abs() < 1e-5 && (g - 0.3).abs() < 1e-5 && (b - 0.3).abs() < 1e-5, "got {r}, {g}, {b}");
	}

	#[test]
	fn component_modes_clip_light_brighter_than_white() {
		// An exposure raised above white reaches these modes as a gray, which they take as the white it clips to
		let bright_gray = Color::from_rgbaf32_unchecked(4., 4., 4., 1.);
		let white = Color::from_gamma_srgb_channels(1., 1., 1., 1.);
		let ordinary = Color::from_rgbaf32_unchecked(0.8, 0.3, 0.6, 1.);

		for mode in [BlendMode::Hue, BlendMode::Saturation, BlendMode::Color, BlendMode::Luminosity] {
			for (bright, clipped) in [
				((bright_gray, ordinary), (white, ordinary)),
				((ordinary, bright_gray), (ordinary, white)),
				((bright_gray, bright_gray), (white, white)),
			] {
				let blended = apply_blend_mode(bright.0, bright.1, mode);
				let expected = apply_blend_mode(clipped.0, clipped.1, mode);

				let close = |ours: f32, theirs: f32| (ours - theirs).abs() < 1e-5;
				assert!(
					close(blended.r(), expected.r()) && close(blended.g(), expected.g()) && close(blended.b(), expected.b()),
					"{mode} gave {blended:?}, not {expected:?}"
				);
			}
		}
	}
}
