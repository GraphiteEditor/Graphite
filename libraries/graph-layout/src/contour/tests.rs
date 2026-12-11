use super::column::{self, Column, Span};
use super::{ColumnPool, Contour};
use crate::Rect;
use glam::IVec2;

fn rectangle(min: IVec2, max: IVec2) -> Contour {
	let mut contour = Contour::default();
	contour.cover_rect(Rect::new(min, max), &mut ColumnPool::default());
	contour
}

fn union(first: Contour, second: Contour) -> Contour {
	first.union(second, &mut ColumnPool::default())
}

#[test]
fn an_outline_clears_only_what_is_above_its_own_columns() {
	let upside_down_l = union(rectangle(IVec2::ZERO, IVec2::new(2, 6)), rectangle(IVec2::ZERO, IVec2::new(8, 1)));

	let under_the_roof = rectangle(IVec2::new(4, 0), IVec2::new(7, 2));
	assert_eq!(under_the_roof.clearance_past(&upside_down_l, IVec2::ZERO), 1);

	let across_the_column = rectangle(IVec2::new(1, 0), IVec2::new(4, 2));
	assert_eq!(across_the_column.clearance_past(&upside_down_l, IVec2::ZERO), 6);
}

#[test]
fn an_outline_clears_past_a_gap_between_rows_of_another_rather_than_into_it() {
	let bars = union(rectangle(IVec2::ZERO, IVec2::new(8, 1)), rectangle(IVec2::new(0, 5), IVec2::new(8, 6)));

	let short_enough_for_the_gap = rectangle(IVec2::new(2, 0), IVec2::new(5, 3));
	assert_eq!(short_enough_for_the_gap.clearance_past(&bars, IVec2::ZERO), 6);

	let wider_than_the_bars = rectangle(IVec2::new(-4, 0), IVec2::new(12, 5));
	assert_eq!(wider_than_the_bars.clearance_past(&bars, IVec2::ZERO), 6);
}

#[test]
fn covering_merges_touching_spans() {
	let span = |top, bottom| Span { top, bottom };
	let mut covered = Column::new();
	for added in [span(0, 2), span(5, 6), span(9, 10)] {
		column::cover(&mut covered, added);
	}
	assert_eq!(covered.as_slice(), &[span(0, 2), span(5, 6), span(9, 10)]);

	column::cover(&mut covered, span(2, 5));
	assert_eq!(covered.as_slice(), &[span(0, 6), span(9, 10)]);
}

#[test]
fn the_room_above_an_outline_is_measured_to_the_nearest_part_overhead() {
	let upside_down_l = union(rectangle(IVec2::ZERO, IVec2::new(2, 6)), rectangle(IVec2::ZERO, IVec2::new(8, 1)));

	let under_the_roof = rectangle(IVec2::new(4, 3), IVec2::new(7, 5));
	assert_eq!(under_the_roof.room_above(&upside_down_l, IVec2::ZERO), Some(2));

	let beside_the_column = rectangle(IVec2::new(1, 8), IVec2::new(4, 9));
	assert_eq!(beside_the_column.room_above(&upside_down_l, IVec2::ZERO), Some(2));

	let off_to_the_side = rectangle(IVec2::new(20, 3), IVec2::new(22, 5));
	assert_eq!(off_to_the_side.room_above(&upside_down_l, IVec2::ZERO), None);
}

#[test]
fn the_room_above_an_outline_only_counts_columns_near_the_rect() {
	let roof = Rect::new(IVec2::ZERO, IVec2::new(5, 2));
	let gap = IVec2::new(2, 0);

	assert_eq!(rectangle(IVec2::new(6, 4), IVec2::new(9, 5)).room_above_rect(roof, gap), Some(2));
	assert_eq!(rectangle(IVec2::new(7, 4), IVec2::new(9, 5)).room_above_rect(roof, gap), None);
	assert_eq!(rectangle(IVec2::new(0, 2), IVec2::new(3, 4)).room_above_rect(roof, gap), Some(0));
}

#[test]
fn the_room_above_skips_what_already_overlaps() {
	let roof = Rect::new(IVec2::ZERO, IVec2::new(5, 2));

	assert_eq!(rectangle(IVec2::new(0, 1), IVec2::new(3, 3)).room_above_rect(roof, IVec2::ZERO), None);
	assert_eq!(rectangle(IVec2::new(0, 1), IVec2::new(3, 3)).room_above(&rectangle(IVec2::ZERO, IVec2::new(5, 2)), IVec2::ZERO), None);
}
