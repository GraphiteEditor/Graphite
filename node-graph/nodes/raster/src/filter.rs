use core_types::color::Color;
use core_types::context::Ctx;
use core_types::list::Item;
use graphic_types::{Effect, EffectOperation, Generator, Graphic, Vector, stamp_effect};
use raster_types::Image;
use vector_types::Gradient;

/// Applies a median filter to reduce noise while preserving edges, giving each pixel the middle value of each channel among the pixels in a square around it.
///
/// It works on an image's own pixels, or the document's pixels for other graphics, so it looks the same at any zoom.
#[node_macro::node(category("Raster", "Filter", 4, 1), keywords("Median Filter", "Despeckle"), icon("NodeMedian"), version(3))]
fn median<T>(
	_: impl Ctx,
	/// The content to be filtered.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How far the square around each pixel reaches, in whole pixels. Larger values remove more noise but may blur fine details.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..50)]
	radius: Item<f64>,
) -> Item<T> {
	let mut content = content;
	stamp_effect(&mut content, Effect::new(&EffectOperation::Median { radius: *radius.element() }));
	content
}

/// Simplifies the input graphics into flat strokes of color which follow their edges, like an oil painting, smoothing away texture while keeping edges sharp.
///
/// It works on an image's own pixels, or the document's pixels for other graphics, so it looks the same at any zoom.
#[node_macro::node(category("Raster", "Filter", 4, 2), keywords("Oil Paint", "Painterly", "Edge-Preserving Smoothing"), icon("NodeKuwahara"))]
fn kuwahara<T>(
	_: impl Ctx,
	/// The content to be filtered.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// How large the strokes are. Details narrower than this are smoothed away.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..50)]
	#[default(6.)]
	radius: Item<f64>,
	/// How crisply the strokes are separated, from a soft blur at 0% to hard-edged patches of color at 100%.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(50.)]
	sharpness: Item<f64>,
	/// How far the strokes lengthen along edges and grain, like that of fur or grass, from round dabs at 0% to strokes up to four times as long as they are wide at 100%.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	stretch: Item<f64>,
	/// Opt to incorrectly blend the colors in gamma space for compatibility with the results from other software.
	gamma: Item<bool>,
) -> Item<T> {
	let operation = EffectOperation::Kuwahara {
		radius: *radius.element(),
		sharpness: *sharpness.element(),
		stretch: *stretch.element(),
		gamma: *gamma.element(),
	};

	let mut content = content;
	stamp_effect(&mut content, Effect::new(&operation));
	content
}
