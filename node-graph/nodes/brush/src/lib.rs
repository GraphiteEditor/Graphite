use core_types::list::{ATTR_COLOR, ATTR_DIAMETER, ATTR_FLOW, ATTR_HARDNESS, Item, List};
use core_types::{Color, Ctx};
use graphic_types::Graphic;

pub mod basic_brush;

pub use brush_types::*;

// Fallbacks for stroke items carrying no such attribute, mirroring the `Brush Strokes` defaults below (which the node macro requires as literals)
pub(crate) const DEFAULT_DIAMETER: f64 = 40.;
pub(crate) const DEFAULT_HARDNESS: f64 = 0.;
pub(crate) const DEFAULT_FLOW: f64 = 100.;
pub(crate) const DEFAULT_COLOR: Color = Color::BLACK;

/// Bundles strokes painted with the Brush tool together with the color, size, hardness, and flow to paint them with, ready for a **Basic Brush** node to render.
#[node_macro::node(category("Raster"), icon("NodeBrushStrokes"))]
fn brush_strokes(
	_: impl Ctx,
	/// The paths the brush traced, with the pen pressure along them, which scales the brush's diameter.
	strokes: List<Stroke>,
	/// The paint color, where only the first is used if several are given. Its alpha makes the strokes translucent.
	color: List<Color>,
	/// The width of the painted line at full pen pressure, in document units, whether the brush is hard or soft.
	#[unit(" px")]
	#[hard(0..)]
	#[default(40.)]
	diameter: Item<f64>,
	/// How crisp the brush's edge is, from a soft, gradual falloff at 0% to a sharp edge at 100%. Edges keep at least a pixel or two of smoothing on screen.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	hardness: Item<f64>,
	/// How much paint the brush lays down, so lower values give translucent strokes that build up where a stroke crosses over itself.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	flow: Item<f64>,
) -> List<Graphic> {
	let (diameter, hardness, flow) = (diameter.into_element(), hardness.into_element(), flow.into_element());
	List::new_from_item(
		Item::new_from_element(Graphic::from(strokes))
			.with_attribute(ATTR_COLOR, color.element(0).copied().unwrap_or_default())
			.with_attribute(ATTR_DIAMETER, diameter)
			.with_attribute(ATTR_HARDNESS, hardness / 100.)
			.with_attribute(ATTR_FLOW, flow / 100.),
	)
}
