use core_types::list::Item;
use core_types::{Color, Ctx};
use graphic_types::blend_if::{BlendIfRanges, BlendRange, ChannelRanges};
use graphic_types::raster_types::Image;
use graphic_types::{BlendIfChannel, Effect, EffectOperation, Generator, Graphic, Vector, stamp_effect};
use vector_types::Gradient;

/// Shows the content only where the levels of its own colors, and those of what lies beneath it, fall within ranges, fading it out across each range's falloffs.
/// The content's own ranges fade it like its fill does, leaving the shadows and glows cast from it, while the ranges beneath fade everything it draws like its opacity does. The gray, red, green, and blue channels' ranges all apply together.
#[node_macro::node(category("Compositing", "Blending", 2, 2), keywords("Luminance Key", "Luma Key"), icon("NodeBlendIf"), inspector("blend_if_inspector"))]
fn blend_if<T>(
	_: impl Ctx,
	/// The content that will be composited when rendering.
	#[implementations(Graphic, Vector, Image, Color, Gradient, String, Generator)]
	content: Item<T>,
	/// Hides the content where its gray level falls below this, fading it in from here to the range start.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	content_falloff_start: Item<f64>,
	/// Shows the content fully where its gray level is at least this, up to the range end.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	content_range_start: Item<f64>,
	/// Shows the content fully where its gray level is at most this, down to the range start.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	content_range_end: Item<f64>,
	/// Hides the content where its gray level rises above this, fading it in from here to the range end.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	content_falloff_end: Item<f64>,
	/// Hides the content and its effects where the gray level of what lies beneath it falls below this, fading it in from here to the range start.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	underlying_falloff_start: Item<f64>,
	/// Shows the content and its effects fully where the gray level of what lies beneath it is at least this, up to the range end.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	underlying_range_start: Item<f64>,
	/// Shows the content and its effects fully where the gray level of what lies beneath it is at most this, down to the range start.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	underlying_range_end: Item<f64>,
	/// Hides the content and its effects where the gray level of what lies beneath it rises above this, fading it in from here to the range end.
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	underlying_falloff_end: Item<f64>,
	/// Hides the content where its red level falls below this, fading it in from here to the range start.
	#[name("(Red) Content Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	red_content_falloff_start: Item<f64>,
	/// Shows the content fully where its red level is at least this, up to the range end.
	#[name("(Red) Content Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	red_content_range_start: Item<f64>,
	/// Shows the content fully where its red level is at most this, down to the range start.
	#[name("(Red) Content Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	red_content_range_end: Item<f64>,
	/// Hides the content where its red level rises above this, fading it in from here to the range end.
	#[name("(Red) Content Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	red_content_falloff_end: Item<f64>,
	/// Hides the content and its effects where the red level of what lies beneath it falls below this, fading it in from here to the range start.
	#[name("(Red) Underlying Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	red_underlying_falloff_start: Item<f64>,
	/// Shows the content and its effects fully where the red level of what lies beneath it is at least this, up to the range end.
	#[name("(Red) Underlying Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	red_underlying_range_start: Item<f64>,
	/// Shows the content and its effects fully where the red level of what lies beneath it is at most this, down to the range start.
	#[name("(Red) Underlying Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	red_underlying_range_end: Item<f64>,
	/// Hides the content and its effects where the red level of what lies beneath it rises above this, fading it in from here to the range end.
	#[name("(Red) Underlying Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	red_underlying_falloff_end: Item<f64>,
	/// Hides the content where its green level falls below this, fading it in from here to the range start.
	#[name("(Green) Content Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	green_content_falloff_start: Item<f64>,
	/// Shows the content fully where its green level is at least this, up to the range end.
	#[name("(Green) Content Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	green_content_range_start: Item<f64>,
	/// Shows the content fully where its green level is at most this, down to the range start.
	#[name("(Green) Content Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	green_content_range_end: Item<f64>,
	/// Hides the content where its green level rises above this, fading it in from here to the range end.
	#[name("(Green) Content Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	green_content_falloff_end: Item<f64>,
	/// Hides the content and its effects where the green level of what lies beneath it falls below this, fading it in from here to the range start.
	#[name("(Green) Underlying Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	green_underlying_falloff_start: Item<f64>,
	/// Shows the content and its effects fully where the green level of what lies beneath it is at least this, up to the range end.
	#[name("(Green) Underlying Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	green_underlying_range_start: Item<f64>,
	/// Shows the content and its effects fully where the green level of what lies beneath it is at most this, down to the range start.
	#[name("(Green) Underlying Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	green_underlying_range_end: Item<f64>,
	/// Hides the content and its effects where the green level of what lies beneath it rises above this, fading it in from here to the range end.
	#[name("(Green) Underlying Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	green_underlying_falloff_end: Item<f64>,
	/// Hides the content where its blue level falls below this, fading it in from here to the range start.
	#[name("(Blue) Content Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	blue_content_falloff_start: Item<f64>,
	/// Shows the content fully where its blue level is at least this, up to the range end.
	#[name("(Blue) Content Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	blue_content_range_start: Item<f64>,
	/// Shows the content fully where its blue level is at most this, down to the range start.
	#[name("(Blue) Content Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	blue_content_range_end: Item<f64>,
	/// Hides the content where its blue level rises above this, fading it in from here to the range end.
	#[name("(Blue) Content Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	blue_content_falloff_end: Item<f64>,
	/// Hides the content and its effects where the blue level of what lies beneath it falls below this, fading it in from here to the range start.
	#[name("(Blue) Underlying Falloff Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	blue_underlying_falloff_start: Item<f64>,
	/// Shows the content and its effects fully where the blue level of what lies beneath it is at least this, up to the range end.
	#[name("(Blue) Underlying Range Start")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(0.)]
	blue_underlying_range_start: Item<f64>,
	/// Shows the content and its effects fully where the blue level of what lies beneath it is at most this, down to the range start.
	#[name("(Blue) Underlying Range End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	blue_underlying_range_end: Item<f64>,
	/// Hides the content and its effects where the blue level of what lies beneath it rises above this, fading it in from here to the range end.
	#[name("(Blue) Underlying Falloff End")]
	#[unit("%")]
	#[range]
	#[hard(0..100)]
	#[default(100.)]
	blue_underlying_falloff_end: Item<f64>,
	/// Which channel's ranges are shown for editing.
	_channel: Item<BlendIfChannel>,
) -> Item<T> {
	let range = |falloff_start: Item<f64>, range_start: Item<f64>, range_end: Item<f64>, falloff_end: Item<f64>| BlendRange {
		falloff_start: falloff_start.into_element(),
		range_start: range_start.into_element(),
		range_end: range_end.into_element(),
		falloff_end: falloff_end.into_element(),
	};
	let ranges = BlendIfRanges {
		content: ChannelRanges {
			gray: range(content_falloff_start, content_range_start, content_range_end, content_falloff_end),
			red: range(red_content_falloff_start, red_content_range_start, red_content_range_end, red_content_falloff_end),
			green: range(green_content_falloff_start, green_content_range_start, green_content_range_end, green_content_falloff_end),
			blue: range(blue_content_falloff_start, blue_content_range_start, blue_content_range_end, blue_content_falloff_end),
		},
		underlying: ChannelRanges {
			gray: range(underlying_falloff_start, underlying_range_start, underlying_range_end, underlying_falloff_end),
			red: range(red_underlying_falloff_start, red_underlying_range_start, red_underlying_range_end, red_underlying_falloff_end),
			green: range(green_underlying_falloff_start, green_underlying_range_start, green_underlying_range_end, green_underlying_falloff_end),
			blue: range(blue_underlying_falloff_start, blue_underlying_range_start, blue_underlying_range_end, blue_underlying_falloff_end),
		},
	};

	let mut content = content;
	stamp_effect(&mut content, Effect::new(&EffectOperation::BlendIf(Box::new(ranges))));
	content
}
