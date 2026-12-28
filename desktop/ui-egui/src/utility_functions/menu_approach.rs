use egui::{Pos2, Rect, pos2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;

pub(crate) const APPROACH_MOVES: usize = 3;
const MAX_DEGREES: f32 = 80.;

#[derive(Clone, Copy, PartialEq)]
struct Measured {
	along: f32,
	across: f32,
}

struct Edge {
	along: f32,
	start: f32,
	end: f32,
}

pub(crate) fn is_approaching_menu(pointer: &[Pos2], button: Rect, menu: Rect, direction: &MenuDirection) -> bool {
	let (Some(&oldest), Some(&latest)) = (pointer.first(), pointer.last()) else { return false };

	let measure = |Pos2 { x, y }: Pos2| match direction {
		MenuDirection::Right | MenuDirection::TopRight | MenuDirection::BottomRight => Measured { along: x, across: y },
		MenuDirection::Left | MenuDirection::TopLeft | MenuDirection::BottomLeft => Measured { along: -x, across: y },
		MenuDirection::Top => Measured { along: -y, across: x },
		MenuDirection::Bottom | MenuDirection::Center => Measured { along: y, across: x },
	};
	let edge = |rect: Rect| {
		let corners = [measure(pos2(rect.left(), rect.top())), measure(pos2(rect.right(), rect.bottom()))];
		Edge {
			along: corners[0].along.min(corners[1].along),
			start: corners[0].across.min(corners[1].across),
			end: corners[0].across.max(corners[1].across),
		}
	};

	let (before, now) = (measure(oldest), measure(latest));
	if now == before {
		return false;
	}
	let degrees_away = (now.across - before.across).atan2(now.along - before.along).abs().to_degrees();
	if degrees_away > MAX_DEGREES {
		return false;
	}

	let (from, to) = (edge(button), edge(menu));
	if now.along < from.along || now.along > to.along {
		return false;
	}

	let span = to.along - from.along;
	let progress = (now.along - from.along) / if span == 0. { 1. } else { span };
	let start = from.start + (to.start - from.start) * progress;
	let end = from.end + (to.end - from.end) * progress;
	now.across >= start && now.across <= end
}

#[cfg(test)]
mod tests {
	use super::*;

	const BUTTON: Rect = Rect::from_min_max(pos2(100., 100.), pos2(132., 132.));
	const MENU_RIGHT: Rect = Rect::from_min_max(pos2(142., 0.), pos2(500., 300.));
	const MENU_LEFT: Rect = Rect::from_min_max(pos2(-268., 0.), pos2(90., 300.));

	fn approaching(path: &[(f32, f32)], menu: Rect, direction: MenuDirection) -> bool {
		let pointer: Vec<Pos2> = path.iter().map(|&(x, y)| pos2(x, y)).collect();
		is_approaching_menu(&pointer, BUTTON, menu, &direction)
	}

	#[test]
	fn the_pointer_approaches_a_menu_heading_toward_it_within_the_trapezoid_from_the_button() {
		assert!(
			approaching(&[(120., 120.), (124., 126.), (128., 136.)], MENU_RIGHT, MenuDirection::Right),
			"down onto the button below, toward the menu"
		);
		assert!(!approaching(&[(120., 120.), (122., 140.)], MENU_RIGHT, MenuDirection::Right), "too steeply down");
		assert!(!approaching(&[(128., 136.), (120., 140.)], MENU_RIGHT, MenuDirection::Right), "away from the menu");
		assert!(!approaching(&[(80., 116.), (90., 116.)], MENU_RIGHT, MenuDirection::Right), "short of the button's far edge");
		assert!(!approaching(&[(140., 116.), (150., 116.)], MENU_RIGHT, MenuDirection::Right), "past the menu's near edge");
		assert!(!approaching(&[(100., 150.), (104., 160.)], MENU_RIGHT, MenuDirection::Right), "below the trapezoid");
	}

	#[test]
	fn the_pointer_approaches_a_menu_on_the_left_mirrored() {
		assert!(approaching(&[(112., 120.), (108., 126.), (104., 136.)], MENU_LEFT, MenuDirection::Left));
		assert!(!approaching(&[(112., 120.), (116., 126.), (120., 136.)], MENU_LEFT, MenuDirection::Left));
	}

	#[test]
	fn the_pointer_approaches_a_menu_below_along_the_vertical() {
		let below = Rect::from_min_max(pos2(0., 142.), pos2(300., 500.));
		assert!(approaching(&[(116., 120.), (126., 128.)], below, MenuDirection::Bottom));
		assert!(!approaching(&[(116., 120.), (136., 122.)], below, MenuDirection::Bottom), "too far sideways");
	}

	#[test]
	fn a_pointer_that_has_not_moved_is_not_approaching() {
		assert!(!approaching(&[], MENU_RIGHT, MenuDirection::Right));
		assert!(!approaching(&[(120., 120.)], MENU_RIGHT, MenuDirection::Right));
		assert!(!approaching(&[(120., 120.), (120., 120.)], MENU_RIGHT, MenuDirection::Right));
	}
}
