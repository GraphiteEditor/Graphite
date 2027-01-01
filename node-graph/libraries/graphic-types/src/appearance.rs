//! The appearance model: an ordered list of paint passes ("coverages") stored in the `ATTR_APPEARANCE` attribute.
//! Data uniform across all covers rides the outer `List<Coverage>` so columnar presence holds: the paint, and the transform the content had
//! when the coverage was stamped, like an effect's, and whether it's protected. Cover-specific data rides the inner `Item<Cover>`.

use crate::effects::{rebased_stamped_transform, stamped_transform};
use crate::graphic::Graphic;
use core_types::graphene_hash::CacheHash;
use core_types::list::{
	ATTR_ALIGN, ATTR_APPEARANCE, ATTR_CAP, ATTR_DASH_OFFSET, ATTR_DASH_PATTERN, ATTR_JOIN, ATTR_JOIN_MITER_LIMIT, ATTR_PAINT, ATTR_PROTECTED, ATTR_TRANSFORM, ATTR_WEIGHT, Item, List,
};
use dyn_any::DynAny;
use glam::DAffine2;
use vector_types::vector::style::{DashPattern, Stroke};

/// The geometry-to-region operator a coverage applies before painting:
/// the interior of the geometry (fill) or the region swept along its outline (stroke).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, CacheHash)]
pub enum Cover {
	#[default]
	Fill,
	Stroke,
}

impl std::fmt::Display for Cover {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Fill => write!(f, "Fill"),
			Self::Stroke => write!(f, "Stroke"),
		}
	}
}

/// One paint pass of an [`Appearance`]: a [`Cover`] plus its cover-specific parameters, carried as
/// attributes on the inner item. Attributes for stroke parameters are ignored on fill coverages.
#[derive(Clone, Debug, Default, PartialEq, CacheHash)]
pub struct Coverage(pub Item<Cover>);

/// An item's ordered list of paint passes, stored in the `ATTR_APPEARANCE` attribute cell.
/// Earlier coverages paint first, compositing below later ones. Each row's paint is the
/// `ATTR_PAINT` attribute beside it.
///
/// The empty appearance is its elided attribute default form, which paints nothing. Only the items that
/// draw something hold one, so painting a group means painting every vector and text item inside it.
#[derive(Clone, Debug, Default, PartialEq, CacheHash)]
pub struct Appearance(pub List<Coverage>);

/// Where a newly inserted coverage lands in the paint order when no same-cover coverage exists to replace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverPlacement {
	/// The front of the list, painting first (below every existing pass).
	Below,
	/// The back of the list, painting last (above every existing pass).
	Above,
}

/// Whether a fill or stroke keeps its look when nodes further downstream would change it.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq, Hash, CacheHash, DynAny, node_macro::ChoiceType)]
#[widget(Radio)]
pub enum Protection {
	/// Stays as it is, even where it's absent, so nodes that come after this one can't change it.
	#[default]
	Protect,
	/// Can be changed again by nodes that come after this one.
	Unprotect,
}

impl Coverage {
	/// Creates a fill coverage with no parameters beyond its cover.
	pub fn new_fill() -> Self {
		Self(Item::new_from_element(Cover::Fill))
	}

	/// Creates a stroke coverage, stamping only the parameters that differ from their implicit defaults.
	pub fn new_stroke(stroke: &Stroke) -> Self {
		let defaults = Stroke::default();
		let mut item = Item::new_from_element(Cover::Stroke);

		if stroke.weight != defaults.weight {
			item.set_attribute(ATTR_WEIGHT, stroke.weight);
		}
		if !stroke.dash_lengths.is_empty() {
			item.set_attribute(ATTR_DASH_PATTERN, DashPattern::from(stroke.dash_lengths.clone()));
		}
		if stroke.dash_offset != defaults.dash_offset {
			item.set_attribute(ATTR_DASH_OFFSET, stroke.dash_offset);
		}
		if stroke.cap != defaults.cap {
			item.set_attribute(ATTR_CAP, stroke.cap);
		}
		if stroke.join != defaults.join {
			item.set_attribute(ATTR_JOIN, stroke.join);
		}
		if stroke.join_miter_limit != defaults.join_miter_limit {
			item.set_attribute(ATTR_JOIN_MITER_LIMIT, stroke.join_miter_limit);
		}
		if stroke.align != defaults.align {
			item.set_attribute(ATTR_ALIGN, stroke.align);
		}

		Self(item)
	}

	/// Creates a coverage of the given cover which draws nothing.
	fn new_empty(cover: Cover) -> Self {
		match cover {
			Cover::Fill => Self::new_fill(),
			Cover::Stroke => Self::new_stroke(&Stroke::default()),
		}
	}

	/// This coverage's cover.
	pub fn cover(&self) -> Cover {
		*self.0.element()
	}

	/// Extracts the stroke parameters into a [`Stroke`], falling back to the default for any absent attribute.
	/// Dash lengths are clamped to non-negative, matching what rendering accepts. The transform rides the coverage's row (see [`Appearance::stroke_params_at`]).
	pub fn stroke_params(&self) -> Stroke {
		// A single walk of the attribute pairs instead of one keyed scan per parameter, since this runs per item per render pass
		let mut stroke = Stroke::default();
		for (key, value) in self.0.attributes().iter_any() {
			match key {
				ATTR_WEIGHT => stroke.weight = value.downcast_ref().copied().unwrap_or(stroke.weight),
				ATTR_DASH_PATTERN => stroke.dash_lengths = value.downcast_ref::<DashPattern>().map(DashPattern::clamped_lengths).unwrap_or(stroke.dash_lengths),
				ATTR_DASH_OFFSET => stroke.dash_offset = value.downcast_ref().copied().unwrap_or(stroke.dash_offset),
				ATTR_CAP => stroke.cap = value.downcast_ref().copied().unwrap_or(stroke.cap),
				ATTR_JOIN => stroke.join = value.downcast_ref().copied().unwrap_or(stroke.join),
				ATTR_JOIN_MITER_LIMIT => stroke.join_miter_limit = value.downcast_ref().copied().unwrap_or(stroke.join_miter_limit),
				ATTR_ALIGN => stroke.align = value.downcast_ref().copied().unwrap_or(stroke.align),
				_ => {}
			}
		}
		stroke
	}
}

/// Builds an appearance row, eliding the paint attribute when it is the default none-paint, with the `transform` the coverage was stamped at.
fn cover_row(coverage: Coverage, paint: Graphic, transform: DAffine2) -> Item<Coverage> {
	let mut row = Item::new_from_element(coverage).with_attribute(ATTR_TRANSFORM, transform);
	if paint != Graphic::default() {
		row.set_attribute(ATTR_PAINT, paint);
	}
	row
}

impl Appearance {
	/// Creates an appearance holding a single coverage with the given paint, stamped on untransformed content.
	pub fn new_single(coverage: Coverage, paint: Graphic) -> Self {
		Self(List::new_from_item(cover_row(coverage, paint, DAffine2::IDENTITY)))
	}

	/// The number of coverages in this appearance.
	pub fn len(&self) -> usize {
		self.0.len()
	}

	/// Whether this appearance holds no coverages, painting nothing.
	pub fn is_empty(&self) -> bool {
		self.0.is_empty()
	}

	/// Iterates the coverages in paint order.
	pub fn covers(&self) -> impl Iterator<Item = &Coverage> {
		self.0.iter_element_values()
	}

	/// The coverage at the given index in paint order.
	pub fn cover_at(&self, index: usize) -> Option<&Coverage> {
		self.0.element(index)
	}

	/// The paint of the coverage at the given index, or `None` if the paint attribute is absent.
	pub fn paint_at(&self, index: usize) -> Option<&Graphic> {
		self.0.attribute::<Graphic>(ATTR_PAINT, index)
	}

	/// The transform the coverage at the given index was stamped at, which sets the space its lengths are measured in.
	pub fn transform_at(&self, index: usize) -> DAffine2 {
		self.0.attribute_cloned_or_default(ATTR_TRANSFORM, index)
	}

	/// Whether the coverage at the given index is kept from being replaced by paint nodes further downstream.
	pub fn protected_at(&self, index: usize) -> bool {
		self.0.attribute_cloned_or_default(ATTR_PROTECTED, index)
	}

	/// The stroke parameters of the coverage at the given index, measured in the space it was stamped at.
	pub fn stroke_params_at(&self, index: usize) -> Option<Stroke> {
		let mut stroke = self.cover_at(index)?.stroke_params();
		stroke.transform = self.transform_at(index);
		Some(stroke)
	}

	/// The stroke parameters of the first stroke coverage, measured in the space it was stamped at.
	pub fn first_stroke_params(&self) -> Option<Stroke> {
		self.first_index_of(Cover::Stroke).and_then(|index| self.stroke_params_at(index))
	}

	/// Moves the transforms the coverages were stamped at onto content whose `baked` transform went into its geometry.
	pub fn rebase_stamped_transforms(&mut self, baked: DAffine2) {
		if let Some(transforms) = self.0.iter_attribute_values_mut::<DAffine2>(ATTR_TRANSFORM) {
			transforms.for_each(|transform| *transform = rebased_stamped_transform(*transform, baked));
		}
	}

	/// The index of the first coverage of the given cover in paint order.
	pub fn first_index_of(&self, cover: Cover) -> Option<usize> {
		self.covers().position(|coverage| coverage.cover() == cover)
	}

	/// The first coverage of the given cover in paint order.
	pub fn first_coverage_of(&self, cover: Cover) -> Option<&Coverage> {
		self.first_index_of(cover).and_then(|index| self.cover_at(index))
	}

	/// The paint of the first coverage of the given cover, filtered to paint that draws something.
	pub fn first_paint_of(&self, cover: Cover) -> Option<&Graphic> {
		self.first_index_of(cover).and_then(|index| self.paint_at(index)).filter(|paint| !paint.is_empty())
	}

	/// Iterates the coverages in paint order together with their paint, which is `None` when absent or drawing nothing.
	pub fn covers_with_paints(&self) -> impl Iterator<Item = (&Coverage, Option<&Graphic>)> {
		self.covers().enumerate().map(|(index, coverage)| (coverage, self.paint_at(index).filter(|paint| !paint.is_empty())))
	}

	/// Gathers the renderer's per-item reads in one walk of the coverage list.
	pub fn fill_and_stroke(&self) -> FillAndStroke<'_> {
		let mut first_fill = None;
		let mut first_stroke = None;
		for (index, coverage) in self.covers().enumerate() {
			match coverage.cover() {
				Cover::Fill if first_fill.is_none() => first_fill = Some(index),
				Cover::Stroke if first_stroke.is_none() => first_stroke = Some((index, coverage)),
				_ => {}
			}
		}

		let painted = |index| self.paint_at(index).filter(|paint| !paint.is_empty());
		FillAndStroke {
			stroke: first_stroke.map(|(index, coverage)| Stroke {
				transform: self.transform_at(index),
				..coverage.stroke_params()
			}),
			fill_paint: first_fill.and_then(painted),
			stroke_paint: first_stroke.and_then(|(index, _)| painted(index)),
			stroke_below: first_stroke.zip(first_fill).is_some_and(|((stroke_index, _), fill_index)| stroke_index < fill_index),
		}
	}

	/// Whether any coverage of the given cover exists, regardless of whether its paint draws anything.
	pub fn has_cover(&self, cover: Cover) -> bool {
		self.first_index_of(cover).is_some()
	}

	/// Whether any coverage of the given cover has paint that draws something, i.e. paint that is
	/// present and not empty. A coverage whose paint is [`Graphic::None`] exists but paints nothing.
	pub fn has_painted_cover(&self, cover: Cover) -> bool {
		self.covers()
			.enumerate()
			.any(|(index, coverage)| coverage.cover() == cover && self.paint_at(index).is_some_and(|paint| !paint.is_empty()))
	}

	/// Replaces the first coverage of the incoming cover in place (keeping its position in the paint order),
	/// or inserts a new row at the requested end of the paint order if none exists, either way stamped at `transform`.
	/// A protected coverage stays as it is.
	pub fn replace_or_insert(&mut self, coverage: Coverage, paint: Graphic, transform: DAffine2, placement: CoverPlacement) {
		if let Some(index) = self.first_index_of(coverage.cover()) {
			if self.protected_at(index) {
				return;
			}

			if let Some(element) = self.0.element_mut(index) {
				*element = coverage;
			}
			self.0.set_attribute(ATTR_PAINT, index, paint);
			self.0.set_attribute(ATTR_TRANSFORM, index, transform);
			return;
		}

		let row = cover_row(coverage, paint, transform);
		match placement {
			CoverPlacement::Above => self.0.push(row),
			CoverPlacement::Below => {
				let mut reordered = List::new_from_item(row);
				reordered.extend(std::mem::take(&mut self.0));
				self.0 = reordered;
			}
		}
	}

	/// Sets the paint of the first coverage of the given cover, leaving its other parameters untouched.
	/// Returns `false` without changing anything if no coverage of that cover exists. A protected one stays as it is.
	pub fn set_paint_of(&mut self, cover: Cover, paint: Graphic) -> bool {
		let Some(index) = self.first_index_of(cover) else { return false };
		if !self.protected_at(index) {
			self.0.set_attribute(ATTR_PAINT, index, paint);
		}
		true
	}

	/// Keeps paint nodes further downstream from replacing the coverages of the given cover, or lets them again.
	/// Without any, protecting stamps an empty coverage at `transform` to hold the place, which unprotecting takes away again.
	pub fn set_protection(&mut self, cover: Cover, protection: Protection, transform: DAffine2) {
		match protection {
			Protection::Protect => {
				if !self.has_cover(cover) {
					self.0.push(cover_row(Coverage::new_empty(cover), Graphic::default(), transform));
				}

				for index in 0..self.len() {
					if self.cover_at(index).is_some_and(|coverage| coverage.cover() == cover) {
						self.0.set_attribute(ATTR_PROTECTED, index, true);
					}
				}
			}
			Protection::Unprotect => {
				let is_protected = |row: &Item<Coverage>| row.element().cover() == cover && row.attribute_cloned_or_default(ATTR_PROTECTED);
				let is_empty = |row: &Item<Coverage>| *row.element() == Coverage::new_empty(cover) && row.attribute::<Graphic>(ATTR_PAINT).is_none_or(Graphic::is_empty);

				self.0 = std::mem::take(&mut self.0)
					.into_iter()
					.filter(|row| !(is_protected(row) && is_empty(row)))
					.map(|row| if is_protected(&row) { row.with_attribute(ATTR_PROTECTED, false) } else { row })
					.collect();
			}
		}
	}

	/// Discards every coverage that is not of the given cover, preserving the survivors' paint order.
	pub fn retain_cover(&mut self, cover: Cover) {
		self.0 = std::mem::take(&mut self.0).into_iter().filter(|row| row.element().cover() == cover).collect();
	}
}

/// The first fill and stroke of an appearance in the form rendering consumes: the stroke's parameters,
/// each cover's first paint (filtered to paint that draws something), and their relative paint order.
#[derive(Debug, Default)]
pub struct FillAndStroke<'a> {
	pub stroke: Option<Stroke>,
	pub fill_paint: Option<&'a Graphic>,
	pub stroke_paint: Option<&'a Graphic>,
	/// Whether the first stroke coverage sits before the first fill in the paint order, painting below it.
	pub stroke_below: bool,
}

/// Stamps a coverage into the item's `ATTR_APPEARANCE` cell, creating the attribute if absent, recording the item's transform at that point.
/// The coverage replaces the first same-cover one in place, or lands at the placement end of the paint order.
pub fn stamp_coverage<T>(item: &mut Item<T>, coverage: Coverage, paint: Graphic, placement: CoverPlacement) {
	let transform = stamped_transform(item.attribute_cloned_or_default(ATTR_TRANSFORM));
	item.attribute_mut_or_insert_default::<Appearance>(ATTR_APPEARANCE)
		.replace_or_insert(coverage, paint, transform, placement);
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::Color;
	use glam::{DAffine2, DVec2};
	use vector_types::vector::style::{StrokeAlign, StrokeCap, StrokeJoin};

	fn solid_paint(color: Color) -> Graphic {
		Graphic::ColorList(List::new_from_element(color))
	}

	fn paint_color(appearance: &Appearance, index: usize) -> Option<Color> {
		let paint = appearance.paint_at(index)?;
		let Graphic::ColorList(colors) = paint else { return None };
		colors.element(0).copied()
	}

	#[test]
	fn stroke_params_survive_the_attribute_round_trip() {
		let stroke = Stroke {
			weight: 3.,
			dash_lengths: vec![4., -2.],
			dash_offset: 1.5,
			cap: StrokeCap::Round,
			join: StrokeJoin::Bevel,
			join_miter_limit: 7.,
			align: StrokeAlign::Inside,
			transform: DAffine2::IDENTITY,
		};

		let coverage = Coverage::new_stroke(&stroke);
		assert_eq!(coverage.cover(), Cover::Stroke);

		let extracted = coverage.stroke_params();
		assert_eq!(extracted.weight, 3.);
		assert_eq!(extracted.dash_lengths, vec![4., 0.], "negative dash lengths should clamp to zero on extraction");
		assert_eq!(extracted.dash_offset, 1.5);
		assert_eq!(extracted.cap, StrokeCap::Round);
		assert_eq!(extracted.join, StrokeJoin::Bevel);
		assert_eq!(extracted.join_miter_limit, 7.);
		assert_eq!(extracted.align, StrokeAlign::Inside);
	}

	#[test]
	fn coverages_record_the_content_transform_on_their_row() {
		// Fill and stroke rows alike record the linear part of the transform the content had when they were stamped
		let mut item = Item::new_from_element(()).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale_angle_translation(DVec2::new(2., 3.), 0., DVec2::splat(5.)));
		stamp_coverage(&mut item, Coverage::new_fill(), solid_paint(Color::RED), CoverPlacement::Above);
		stamp_coverage(&mut item, Coverage::new_stroke(&Stroke::new(2.)), solid_paint(Color::BLACK), CoverPlacement::Above);

		let Some(appearance) = item.attribute::<Appearance>(ATTR_APPEARANCE) else {
			panic!("stamping should add the appearance attribute");
		};
		let scale = DAffine2::from_scale(DVec2::new(2., 3.));
		assert_eq!(appearance.transform_at(0), scale);
		assert_eq!(appearance.first_stroke_params().map(|stroke| stroke.transform), Some(scale));
		assert_eq!(appearance.fill_and_stroke().stroke.map(|stroke| stroke.transform), Some(scale));
	}

	#[test]
	fn coverages_keep_measuring_in_the_same_space_once_their_content_is_baked() {
		let stamped_at = |transform: DAffine2| {
			let mut item = Item::new_from_element(()).with_attribute(ATTR_TRANSFORM, transform);
			stamp_coverage(&mut item, Coverage::new_stroke(&Stroke::new(2.)), solid_paint(Color::BLACK), CoverPlacement::Above);
			item.attribute::<Appearance>(ATTR_APPEARANCE).cloned().unwrap_or_default()
		};
		let tripled = DAffine2::from_scale(DVec2::splat(3.));

		// Stamped on content scaled by 3, the stroke measured as viewed, which is the identity space the baked geometry now lies in
		let mut appearance = stamped_at(tripled);
		appearance.rebase_stamped_transforms(tripled);
		assert!(appearance.transform_at(0).abs_diff_eq(DAffine2::IDENTITY, 1e-12));

		// Stamped before the scale, the stroke was scaled by it, and keeps being once the scale goes into the geometry
		let mut appearance = stamped_at(DAffine2::IDENTITY);
		appearance.rebase_stamped_transforms(tripled);
		assert!(appearance.transform_at(0).abs_diff_eq(DAffine2::from_scale(DVec2::splat(1. / 3.)), 1e-12));
	}

	#[test]
	fn default_valued_stroke_parameters_elide_to_absence() {
		let coverage = Coverage::new_stroke(&Stroke::default());
		assert_eq!(coverage.0.attributes().keys().count(), 0, "default parameters should stay absent");
		assert_eq!(coverage.stroke_params(), Stroke::default(), "absent attributes should read back as the defaults");

		let coverage = Coverage::new_stroke(&Stroke::new(2.));
		let keys: Vec<_> = coverage.0.attributes().keys().collect();
		assert_eq!(keys, vec![ATTR_WEIGHT], "only the non-default weight should be stamped");
		assert_eq!(coverage.stroke_params().weight, 2.);
	}

	#[test]
	fn replace_keeps_position_and_the_other_rows_paint() {
		let mut appearance = Appearance::default();
		appearance.replace_or_insert(Coverage::new_fill(), solid_paint(Color::RED), DAffine2::IDENTITY, CoverPlacement::Above);
		appearance.replace_or_insert(Coverage::new_stroke(&Stroke::new(2.)), solid_paint(Color::BLACK), DAffine2::IDENTITY, CoverPlacement::Above);

		appearance.replace_or_insert(Coverage::new_fill(), solid_paint(Color::BLUE), DAffine2::IDENTITY, CoverPlacement::Above);

		assert_eq!(appearance.len(), 2, "replacement should not add a row");
		assert_eq!(appearance.cover_at(0).map(Coverage::cover), Some(Cover::Fill), "the fill should keep its position");
		assert_eq!(paint_color(&appearance, 0), Some(Color::BLUE));
		assert_eq!(paint_color(&appearance, 1), Some(Color::BLACK), "the stroke row's paint should be untouched");
	}

	#[test]
	fn below_insertion_prepends_and_preserves_paint_columns() {
		let mut appearance = Appearance::default();
		appearance.replace_or_insert(Coverage::new_stroke(&Stroke::new(2.)), solid_paint(Color::BLACK), DAffine2::IDENTITY, CoverPlacement::Above);
		appearance.replace_or_insert(Coverage::new_fill(), solid_paint(Color::RED), DAffine2::IDENTITY, CoverPlacement::Below);

		let covers: Vec<_> = appearance.covers().map(Coverage::cover).collect();
		assert_eq!(covers, vec![Cover::Fill, Cover::Stroke], "a below-placed fill should paint before the stroke");
		assert_eq!(paint_color(&appearance, 0), Some(Color::RED));
		assert_eq!(paint_color(&appearance, 1), Some(Color::BLACK), "the existing row's paint should survive the reorder");
	}

	#[test]
	fn painted_cover_distinguishes_none_paint_from_absence() {
		let mut appearance = Appearance::default();
		appearance.replace_or_insert(Coverage::new_fill(), Graphic::default(), DAffine2::IDENTITY, CoverPlacement::Above);

		assert!(appearance.has_cover(Cover::Fill), "a none-painted coverage still exists");
		assert!(!appearance.has_painted_cover(Cover::Fill), "a none-painted coverage draws nothing");
		assert!(!appearance.has_cover(Cover::Stroke));
		assert!(!appearance.has_painted_cover(Cover::Stroke));

		appearance.replace_or_insert(Coverage::new_fill(), solid_paint(Color::RED), DAffine2::IDENTITY, CoverPlacement::Above);
		assert!(appearance.has_painted_cover(Cover::Fill));
	}
}
