use core_types::color::Color;
use core_types::context::Ctx;
use core_types::list::Item;
use graphic_types::{Effect, EffectOperation, Generator, Graphic, Vector, stamp_effect};
use raster_types::{CPU, GPU, Raster};
use vector_types::Gradient;

/// Applies a median filter to reduce noise while preserving edges, giving each pixel the middle value of each channel among the pixels in a square around it.
///
/// It works on an image's own pixels, or the document's pixels for other graphics, so it looks the same at any zoom.
#[node_macro::node(category("Raster: Filter"), keywords("Despeckle", "Median"), icon("NodeMedianFilter"), version(2))]
fn median_filter<T>(
	_: impl Ctx,
	/// The content to be filtered.
	#[implementations(Graphic, Vector, Raster<CPU>, Raster<GPU>, Color, Gradient, String, Generator)]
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
