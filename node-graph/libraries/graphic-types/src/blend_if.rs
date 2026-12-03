//! Blend If, shaped for PSD interop as its blending ranges: the content shows only where its own colors, and the colors of what lies beneath it, fall within a range of each channel's levels.
//! The content's own range fades it like its fill does, leaving the shadows and glows cast from it as they are, and the range beneath fades everything the content draws like its opacity does.

use crate::effect_layers::is_pixel_filter;
use crate::effects::EffectOperation;
use crate::parameters::ParameterVisitor;
use core_types::graphene_hash::CacheHash;
use dyn_any::DynAny;

/// For PSD interop, the gray channel weighs the levels of the gamma-encoded red, green, and blue channels by these percentages.
pub const GRAY_PERCENTAGES: [usize; 3] = [30, 59, 11];

/// How many levels each renderer reads a channel at before weighing it, the 8 bits browsers filter with, so every renderer cuts off the same pixels.
pub const CHANNEL_LEVELS: usize = 256;

/// How near a cutoff a channel may lie, as a fraction of its full scale, and still count as reaching it: a quarter of a level, so a cutoff given in percent lands on the level it names.
const CUTOFF_TOLERANCE: f64 = 1. / 1024.;

/// Which channel of the colors a Blend If range reads.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Dropdown)]
pub enum BlendIfChannel {
	/// The lightness of the colors, weighing red, green, and blue by 30%, 59%, and 11%.
	#[default]
	Gray,
	Red,
	Green,
	Blue,
}

/// A range of one channel's levels, in percent, which shows the content fully from its range start to its end and fades it out linearly to nothing at its falloff start and end.
/// A falloff that meets its end of the range is a sharp cutoff, which shows the content at the level it lies on.
#[derive(Clone, Copy, Debug, PartialEq, CacheHash)]
pub struct BlendRange {
	pub falloff_start: f64,
	pub range_start: f64,
	pub range_end: f64,
	pub falloff_end: f64,
}

impl Default for BlendRange {
	fn default() -> Self {
		Self {
			falloff_start: 0.,
			range_start: 0.,
			range_end: 100.,
			falloff_end: 100.,
		}
	}
}

impl BlendRange {
	/// How strongly the content shows where the channel is `value`, from 0 to 1.
	pub fn weight(&self, value: f64) -> f64 {
		let value = value * 100.;
		let tolerance = CUTOFF_TOLERANCE * 100.;

		// Each side rises (or falls) across its falloff, with its ends taken in either order
		let side = |falloff: f64, range: f64, rising: bool| {
			let (low, high) = (falloff.min(range), falloff.max(range));
			match (high - low > tolerance, rising) {
				(true, true) => ((value - low) / (high - low)).clamp(0., 1.),
				(true, false) => ((high - value) / (high - low)).clamp(0., 1.),
				(false, true) => f64::from(value >= low - tolerance),
				(false, false) => f64::from(value <= high + tolerance),
			}
		};

		side(self.falloff_start, self.range_start, true) * side(self.falloff_end, self.range_end, false)
	}

	/// Whether the range shows every level fully, so it changes nothing.
	pub fn shows_everything(&self) -> bool {
		// Rising then falling, it's full everywhere once it's full at both ends
		self.weight(0.) >= 1. && self.weight(1.) >= 1.
	}

	/// The weight at each of the [`CHANNEL_LEVELS`] levels, from black to white.
	pub fn level_weights(&self) -> Vec<f64> {
		(0..CHANNEL_LEVELS).map(|level| self.weight(level as f64 / (CHANNEL_LEVELS - 1) as f64)).collect()
	}

	fn visit_parameters(&mut self, visitor: &mut impl ParameterVisitor, group: &str) {
		let key = |parameter: &str| format!("{group}_{parameter}");
		visitor.parameter(&key("falloff_start"), &mut self.falloff_start, 0.);
		visitor.parameter(&key("range_start"), &mut self.range_start, 0.);
		visitor.parameter(&key("range_end"), &mut self.range_end, 100.);
		visitor.parameter(&key("falloff_end"), &mut self.falloff_end, 100.);
	}
}

/// The ranges each channel's levels must fall within for the content to show, which multiply.
#[derive(Clone, Copy, Debug, Default, PartialEq, CacheHash)]
pub struct ChannelRanges {
	pub gray: BlendRange,
	pub red: BlendRange,
	pub green: BlendRange,
	pub blue: BlendRange,
}

impl ChannelRanges {
	/// Each channel with its range, in the order the GPU takes them.
	pub fn channels(&self) -> [(BlendIfChannel, &BlendRange); 4] {
		[
			(BlendIfChannel::Gray, &self.gray),
			(BlendIfChannel::Red, &self.red),
			(BlendIfChannel::Green, &self.green),
			(BlendIfChannel::Blue, &self.blue),
		]
	}

	/// The channels with ranges that hide some levels.
	pub fn limiting(&self) -> impl Iterator<Item = (BlendIfChannel, &BlendRange)> {
		self.channels().into_iter().filter(|(_, range)| !range.shows_everything())
	}

	/// Whether every channel's range shows every level fully, so they change nothing.
	pub fn show_everything(&self) -> bool {
		self.limiting().next().is_none()
	}

	/// How strongly the content shows for a straight gamma-encoded `color`, each channel (and the gray from them) read at its nearest level.
	pub fn weight(&self, color: [f64; 3]) -> f64 {
		self.channel_weights(color).into_iter().product()
	}

	/// The weight each channel's range gives a straight gamma-encoded `color`, in the order of [`Self::channels`], which multiply to its [`Self::weight`].
	pub fn channel_weights(&self, color: [f64; 3]) -> [f64; 4] {
		let levels = color.map(channel_level);
		let value = |level: usize| level as f64 / (CHANNEL_LEVELS - 1) as f64;
		let [red, green, blue] = levels.map(value);

		[self.gray.weight(value(gray_level(levels))), self.red.weight(red), self.green.weight(green), self.blue.weight(blue)]
	}

	fn visit_parameters(&mut self, visitor: &mut impl ParameterVisitor, side: &str) {
		self.gray.visit_parameters(visitor, side);
		self.red.visit_parameters(visitor, &format!("red_{side}"));
		self.green.visit_parameters(visitor, &format!("green_{side}"));
		self.blue.visit_parameters(visitor, &format!("blue_{side}"));
	}
}

/// The level from 0 to 255 nearest a channel's `value` from 0 to 1, with halves rounding up as the browsers' 8-bit filters round them.
pub fn channel_level(value: f64) -> usize {
	((value.clamp(0., 1.) * (CHANNEL_LEVELS - 1) as f64 + 0.5).floor() as usize).min(CHANNEL_LEVELS - 1)
}

/// The gray level of red, green, and blue levels, worked out in whole numbers so a gray exactly between two levels rounds up in every renderer.
pub fn gray_level(levels: [usize; 3]) -> usize {
	let weighed: usize = levels.iter().zip(GRAY_PERCENTAGES).map(|(level, percentage)| level * percentage).sum();
	(weighed + 50) / 100
}

/// The ranges of Blend If's two sides: those of the content's own colors, which fade the content like its fill, and those of what lies beneath it, which fade all it draws like its opacity.
#[derive(Clone, Copy, Debug, Default, PartialEq, CacheHash)]
pub struct BlendIfRanges {
	pub content: ChannelRanges,
	pub underlying: ChannelRanges,
}

impl BlendIfRanges {
	pub(crate) fn visit_parameters(&mut self, visitor: &mut impl ParameterVisitor) {
		self.content.visit_parameters(visitor, "content");
		self.underlying.visit_parameters(visitor, "underlying");
	}
}

/// How strongly all the content draws shows over a backdrop pixel with the straight gamma-encoded `color` and `alpha`, by the `underlying` ranges.
/// Where nothing lies beneath, nothing is hidden, so the weight eases to full as the backdrop turns transparent.
pub fn underlying_weight(underlying: &ChannelRanges, color: [f64; 3], alpha: f64) -> f64 {
	1. - alpha.clamp(0., 1.) * (1. - underlying.weight(color))
}

/// The Blend If rows that act just before the row at `index` among `rows`: once `index` is the first row (or follows a pixel filter, like a blur or adjustment), those from it up to the next pixel filter.
/// So each Blend If reads and fades the content as the pixel filters before it leave it, ahead of the shadows and glows around it, which are knocked out by the content as it then shows.
pub fn blend_ifs_acting_before(rows: &[EffectOperation], index: usize) -> Vec<&BlendIfRanges> {
	let follows_pixel_filter = index.checked_sub(1).is_none_or(|previous| processes_pixels(&rows[previous]));
	if !follows_pixel_filter {
		return Vec::new();
	}

	(rows[index..].iter())
		.take_while(|operation| !processes_pixels(operation))
		.filter_map(|operation| match operation {
			EffectOperation::BlendIf(ranges) => Some(ranges.as_ref()),
			_ => None,
		})
		.collect()
}

/// Whether a solid paint overlay at `index` among `rows` may mix into the content's own colors ahead of the other effects.
/// Not where a Blend If reading those colors acts in the same stretch between pixel filters, since it reads them before the overlay paints.
pub fn paint_overlay_folds(rows: &[EffectOperation], index: usize) -> bool {
	let start = rows[..index].iter().rposition(processes_pixels).map_or(0, |previous| previous + 1);
	let end = rows[index..].iter().position(processes_pixels).map_or(rows.len(), |next| index + next);
	!fades_content(&rows[start..end])
}

/// Whether a Blend If among the `operations` fades the content by its own colors, as a fill varying across it does.
pub fn fades_content(operations: &[EffectOperation]) -> bool {
	operations
		.iter()
		.any(|operation| matches!(operation, EffectOperation::BlendIf(ranges) if !ranges.content.show_everything()))
}

/// Whether a row processes the pixels of everything before it, as a pixel filter (like a blur or adjustment) that changes something does, which ends a stretch of rows that Blend Ifs act at the start of.
fn processes_pixels(operation: &EffectOperation) -> bool {
	is_pixel_filter(operation) && !operation.changes_nothing()
}

/// The ranges beneath of each Blend If row among the `operations` that hides anything by what lies beneath, which multiply.
pub fn underlying_ranges<'a>(operations: impl IntoIterator<Item = &'a EffectOperation>) -> Vec<ChannelRanges> {
	(operations.into_iter())
		.filter_map(|operation| match operation {
			EffectOperation::BlendIf(ranges) if !ranges.underlying.show_everything() => Some(ranges.underlying),
			_ => None,
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn range(falloff_start: f64, range_start: f64, range_end: f64, falloff_end: f64) -> BlendRange {
		BlendRange {
			falloff_start,
			range_start,
			range_end,
			falloff_end,
		}
	}

	/// A level from 0 to 255 as a channel value.
	fn level(level: f64) -> f64 {
		level / 255.
	}

	#[test]
	fn ranges_fade_linearly_across_their_falloffs() {
		let percent = |level: f64| level / 255. * 100.;
		let soft = range(percent(64.), percent(128.), percent(192.), percent(224.));

		assert_eq!(soft.weight(level(32.)), 0.);
		assert!((soft.weight(level(96.)) - 0.5).abs() < 1e-12);
		assert_eq!(soft.weight(level(160.)), 1.);
		assert!((soft.weight(level(208.)) - 0.5).abs() < 1e-12);
		assert_eq!(soft.weight(level(240.)), 0.);
	}

	#[test]
	fn unsplit_cutoffs_keep_the_level_they_lie_on() {
		// For PSD interop, black at 64 keeps 64 and white at 192 keeps 192, given in percent as they'd be imported
		let percent = |level: f64| level / 255. * 100.;
		let hard = range(percent(64.), percent(64.), percent(192.), percent(192.));

		assert_eq!(hard.weight(level(63.)), 0.);
		assert_eq!(hard.weight(level(64.)), 1.);
		assert_eq!(hard.weight(level(192.)), 1.);
		assert_eq!(hard.weight(level(193.)), 0.);
	}

	#[test]
	fn the_default_range_shows_everything() {
		assert!(BlendRange::default().shows_everything());
		assert!(ChannelRanges::default().show_everything());
		assert!(!range(0., 10., 100., 100.).shows_everything());
		assert!(!range(0., 0., 100., 99.).shows_everything());
	}

	#[test]
	fn channels_multiply_with_gray_weighing_the_color() {
		let ranges = ChannelRanges {
			gray: range(0., 50., 100., 100.),
			red: range(0., 0., 50., 100.),
			..Default::default()
		};

		// The gray of a light pink shows fully, but its red at full strength fades it to nothing
		assert_eq!(ranges.weight([1., 0.5, 0.5]), 0.);
		// A dark red's gray, read at its own level, lies partway up its falloff, while its red lies within its range
		let red = level(77.);
		let gray = gray_level([77, 0, 0]) as f64 / 255.;
		let expected = (gray * 100. / 50.) * ((100. - red * 100.) / 50.).min(1.);
		assert!((ranges.weight([red, 0., 0.]) - expected).abs() < 1e-12);
	}

	#[test]
	fn nothing_beneath_hides_nothing() {
		let underlying = ChannelRanges {
			gray: range(50., 50., 100., 100.),
			..Default::default()
		};

		assert_eq!(underlying_weight(&underlying, [0.; 3], 0.), 1.);
		assert_eq!(underlying_weight(&underlying, [0.; 3], 1.), 0.);
		assert!((underlying_weight(&underlying, [0.; 3], 0.25) - 0.75).abs() < 1e-12);
	}

	#[test]
	fn blend_ifs_act_after_the_blurs_and_adjustments_before_them() {
		let blend_if = EffectOperation::BlendIf(Box::default());
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		let shadow = EffectOperation::default_for(crate::EffectKind::DropShadow);
		let rows = [shadow.clone(), blend_if.clone(), blur, shadow, blend_if];

		// The first acts ahead of the shadow before it, and the second just after the blur, ahead of the shadow between them
		let acting: Vec<usize> = (0..rows.len()).map(|index| blend_ifs_acting_before(&rows, index).len()).collect();
		assert_eq!(acting, [1, 0, 0, 1, 0]);

		// A blur of no radius changes nothing, so it starts no stretch of its own
		let no_blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 0.,
			box_blur: false,
			gamma: false,
		};
		let rows = [EffectOperation::default_for(crate::EffectKind::DropShadow), no_blur, EffectOperation::BlendIf(Box::default())];
		assert_eq!(blend_ifs_acting_before(&rows, 0).len(), 1);
	}

	#[test]
	fn grays_between_two_levels_round_up() {
		// Blue at 250 weighs 27.5 levels of gray, and 249 weighs 27.39
		assert_eq!(gray_level([0, 0, 250]), 28);
		assert_eq!(gray_level([0, 0, 249]), 27);
		assert_eq!(gray_level([5, 0, 0]), 2);
		assert_eq!(gray_level([255, 255, 255]), 255);
	}

	#[test]
	fn paint_overlays_keep_their_strength_where_a_blend_if_reads_the_content_beside_them() {
		let overlay = EffectOperation::Adjustment(crate::Adjustment::ColorOverlay {
			color: core_types::Color::RED,
			blend_mode: core_types::blending::BlendMode::Normal,
			opacity: 100.,
		});
		let mut ranges = BlendIfRanges::default();
		ranges.content.gray.range_start = 40.;
		let blend_if = EffectOperation::BlendIf(Box::new(ranges));
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};

		assert!(!paint_overlay_folds(&[overlay.clone(), blend_if.clone(), blur.clone()], 0));
		assert!(paint_overlay_folds(&[overlay.clone(), blur.clone(), blend_if.clone()], 0));
		assert!(paint_overlay_folds(&[blend_if, blur, overlay.clone()], 2));
		assert!(paint_overlay_folds(&[overlay, EffectOperation::BlendIf(Box::default())], 0));
	}
}
