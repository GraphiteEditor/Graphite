use core_types::Ctx;
use core_types::blending::BlendMode;
use core_types::color::Color;
use core_types::list::Item;

pub use core_types::blending::{apply_blend_mode, blend_colors};

/// Mixes the over color onto the under color by a blend mode and opacity, as if they were stacked layers.
#[node_macro::node(category("Color", 2, 1), keywords("Blend Colors"), icon("NodeMixColors"), version(2))]
fn mix_colors(
	_: impl Ctx,
	/// The color beneath, which shows through wherever the over color is translucent.
	under: Item<Color>,
	/// The color painted on top, combined with the under color by the blend mode.
	#[expose]
	over: Item<Color>,
	/// How the over color combines with the under color, the same way as when stacking layers.
	blend_mode: Item<BlendMode>,
	/// How strongly the over color is applied, from leaving the under color unchanged at 0% to full strength at 100%.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	opacity: Item<f64>,
) -> Item<Color> {
	let mut under = raster_kernels::evaluate_color_parameter(under);
	let over = raster_kernels::evaluate_color_parameter(over);
	let blend_mode = blend_mode.into_element();
	let opacity = (opacity.into_element() / 100.) as f32;

	*under.element_mut() = blend_colors(*over.element(), *under.element(), blend_mode, opacity);
	under
}

#[cfg(test)]
mod test {
	use core_types::blending::BlendMode;
	use core_types::color::Color;

	#[test]
	fn mix_colors_paints_over_at_its_opacity() {
		let red = Color::from_rgbaf32_unchecked(1., 0., 0., 1.);
		let blue = Color::from_rgbaf32_unchecked(0., 0., 1., 1.);

		let mixed = super::mix_colors((), blue.into(), red.into(), BlendMode::Normal.into(), 25_f64.into()).into_element();

		assert_eq!(mixed, Color::from_rgbaf32_unchecked(0.25, 0., 0.75, 1.));
	}

	#[test]
	fn mix_colors_fades_each_color_by_its_opacity() {
		use core_types::ATTR_OPACITY;
		use core_types::list::Item;

		let half_opacity = |color: Color| Item::new_from_element(color).with_attribute(ATTR_OPACITY, 0.5_f64);
		let mix = |under: Item<Color>, over: Item<Color>| super::mix_colors((), under, over, BlendMode::Normal.into(), 100_f64.into());

		assert_eq!(*mix(Color::TRANSPARENT.into(), half_opacity(Color::RED)).element(), Color::RED.with_alpha(0.5));

		// The under color's opacity goes into its alpha, so the result carries none to fade it twice
		let mixed = mix(half_opacity(Color::BLUE), Color::TRANSPARENT.into());
		assert_eq!(*mixed.element(), Color::BLUE.with_alpha(0.5));
		assert_eq!(mixed.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.), 1.);
	}
}
