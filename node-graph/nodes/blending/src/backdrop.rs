use core_types::list::Item;
use core_types::{Color, Ctx};
use graphic_types::raster_types::Image;
use graphic_types::{Effect, EffectOperation, Generator, Graphic, Vector, stamp_effect};
use vector_types::Gradient;

/// Blurs what lies beneath the input graphics within their shape, like frosted glass seen through them.
///
/// The content draws over the blur, hiding it where opaque. Lowering the content's fill reveals the blur at full strength, while a translucent paint shows it only as strongly as the paint covers.
#[node_macro::node(category("Raster", "Effect", 3, 5), keywords("Frosted Glass", "Blur Beneath", "Blur Underneath"), icon("NodeBackgroundBlur"))]
fn background_blur<T>(
	_: impl Ctx,
	/// The content to see the blurred backdrop through.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How far the blur spreads each point of what lies beneath.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..100)]
	#[default(10.)]
	radius: Item<f64>,
	/// Use a box kernel instead of a circular Gaussian kernel, which averages evenly and leaves boxy artifacts.
	box_blur: Item<bool>,
	/// Opt to incorrectly blend the colors in gamma space for compatibility with the results from other software.
	gamma: Item<bool>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(
		&mut content,
		Effect::new(&EffectOperation::BackgroundBlur {
			radius: radius.into_element(),
			box_blur: box_blur.into_element(),
			gamma: gamma.into_element(),
		}),
	);
	content
}
