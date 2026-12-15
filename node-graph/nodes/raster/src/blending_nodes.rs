use core_types::Ctx;
use core_types::blending::BlendMode;
use core_types::color::Color;
use core_types::list::Item;

pub use core_types::blending::{apply_blend_mode, blend_colors};

/// Mixes the over color onto the under color by a blend mode and opacity, as if they were stacked layers.
#[node_macro::node(category("Color"), icon("NodeMixColors"), version(2))]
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
	let mut under = under;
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
}
