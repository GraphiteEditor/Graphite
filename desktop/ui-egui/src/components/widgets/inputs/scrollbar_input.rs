use super::ruler_input::Direction;
use crate::components::editor::{keep_state, take_state};
use crate::components::layout::atoms;
use crate::managers::input::{PRESS_REPEAT_DELAY, PRESS_REPEAT_INTERVAL, PRESS_REPEAT_INTERVAL_RAPID};
use crate::theme::{self, *};
use crate::utility_functions::first_press;
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, Frame, Id, IdSalt, Key, Margin, Pos2, Rect, Response, Role, Sense, Shape, Stroke, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};

const ARROW_CLICK_DISTANCE: f64 = 0.05;
const ARROW_REPEAT_DISTANCE: f64 = 0.01;
const ARROW_SIZE: f32 = 16.;
pub(crate) const THICKNESS: f32 = ARROW_SIZE;

const VERTICAL: &str = "vertical";
const HORIZONTAL: &str = "horizontal";
const DRAGGING: &str = "dragging";
const TRIANGLE: &str = "triangle";

#[derive(Clone, Debug)]
pub(crate) struct ScrollbarInputStyle {
	pub arrow_size: Vec2,
	pub triangle_margin: Margin,
	pub triangle_size: Vec2,
	pub triangle_fill: Color32,
	pub thumb: Frame,
}

impl WidgetStyle for ScrollbarInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> ScrollbarInputStyle {
	let (triangle_margin, triangle_size) = if args.classes.has_class(VERTICAL) {
		(Margin::symmetric(3, 4), vec2(10., 8.))
	} else {
		(Margin::symmetric(4, 3), vec2(8., 10.))
	};
	let (triangle_fill, thumb_fill) = colors(|class| args.classes.has_class(class), args.state);
	ScrollbarInputStyle {
		arrow_size: Vec2::splat(ARROW_SIZE),
		triangle_margin,
		triangle_size,
		triangle_fill,
		thumb: Frame::new().fill(thumb_fill).corner_radius(4),
	}
}

fn colors(has: impl Fn(&str) -> bool, state: WidgetState) -> (Color32, Color32) {
	let triangle = match state {
		WidgetState::Active => COLOR_C_BRIGHTGRAY,
		WidgetState::Hovered => COLOR_6_LOWERGRAY,
		WidgetState::Inactive | WidgetState::Noninteractive => COLOR_5_DULLGRAY,
	};
	let thumb = if state == WidgetState::Hovered || has(DRAGGING) { COLOR_6_LOWERGRAY } else { COLOR_4_DIMGRAY };
	(triangle, thumb)
}

fn arrow<'a>(style: &ScrollbarInputStyle, direction: Direction, increasing: bool) -> ContainerAtom<'a> {
	let (size, fill) = (style.triangle_size, style.triangle_fill);
	let triangle = Atom::paint(size, move |ui, args| {
		ui.painter().add(triangle(args.rect.min, size, direction, increasing, fill));
	});
	ContainerAtom::new(triangle.atom_id(IdSalt::new(TRIANGLE)))
		.gap(0.)
		.frame(Frame::new().inner_margin(style.triangle_margin))
		.min_size(style.arrow_size)
		.align2(Align2::LEFT_TOP)
		.wrap_mode(TextWrapMode::Extend)
}

#[derive(Clone, Copy, Default)]
enum Press {
	#[default]
	None,
	Thumb(f32),
	Track {
		position: f32,
		next_repeat: f64,
	},
	Arrow {
		direction: f64,
		next_repeat: f64,
	},
}

#[derive(Default)]
pub(crate) struct Events {
	pub track_shift: f64,
	pub thumb_position: Option<f64>,
	pub thumb_drag_start: bool,
	pub thumb_drag_abort: bool,
}

fn thumb_to_track(thumb_length: f64, thumb_position: f64) -> f64 {
	egui::lerp((thumb_length / 2.)..=(1. - thumb_length / 2.), thumb_position)
}

pub(crate) struct ScrollbarInputOutput {
	pub response: Response,
	pub events: Events,
}

pub(crate) struct ScrollbarInput {
	id: Id,
	direction: Direction,
	thumb_length: f64,
	thumb_position: f64,
}

impl ScrollbarInput {
	pub(crate) fn new(id: Id, direction: Direction, thumb_length: f64, thumb_position: f64) -> Self {
		Self {
			id,
			direction,
			thumb_length,
			thumb_position,
		}
	}

	pub(crate) fn show(self, ui: &mut Ui) -> ScrollbarInputOutput {
		let Self {
			id,
			direction,
			thumb_length,
			thumb_position,
		} = self;
		let rect = ui.max_rect();
		ui.advance_cursor_after_rect(rect);
		let events = show_parts(ui, id, rect, direction, thumb_length, thumb_position);
		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo {
			value: Some(thumb_position),
			..WidgetInfo::new(Role::ScrollBar)
		});
		ScrollbarInputOutput { response, events }
	}
}

impl Widget for ScrollbarInput {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

fn show_parts(ui: &mut Ui, id: Id, rect: Rect, direction: Direction, thumb_length: f64, thumb_position: f64) -> Events {
	let vertical = direction == Direction::Vertical;
	let mut events = Events::default();

	let classes = Classes::default().with_class(if vertical { VERTICAL } else { HORIZONTAL });
	let arrow_size = atoms::natural_size(ui, arrow(&theme::style(ui, &classes, WidgetState::Inactive), direction, false));
	let (decrease, track, increase) = if vertical {
		(
			Rect::from_min_size(rect.min, vec2(rect.width(), arrow_size.y)),
			Rect::from_min_max(pos2(rect.min.x, rect.min.y + arrow_size.y), pos2(rect.max.x, rect.max.y - arrow_size.y)),
			Rect::from_min_max(pos2(rect.min.x, rect.max.y - arrow_size.y), rect.max),
		)
	} else {
		(
			Rect::from_min_size(rect.min, vec2(arrow_size.x, rect.height())),
			Rect::from_min_max(pos2(rect.min.x + arrow_size.x, rect.min.y), pos2(rect.max.x - arrow_size.x, rect.max.y)),
			Rect::from_min_max(pos2(rect.max.x - arrow_size.x, rect.min.y), rect.max),
		)
	};
	if !track.is_positive() {
		return events;
	}
	if !thumb_length.is_finite() || !thumb_position.is_finite() {
		return events;
	}
	let mut press: Press = take_state(ui, id).unwrap_or_default();

	let center = thumb_to_track(thumb_length, thumb_position);
	let start = center - thumb_length / 2.;
	let end = 1. - center - thumb_length / 2.;
	let thumb = if vertical {
		Rect::from_min_max(
			pos2(track.min.x, track.min.y + track.height() * start as f32),
			pos2(track.max.x, track.max.y - track.height() * end as f32),
		)
	} else {
		Rect::from_min_max(
			pos2(track.min.x + track.width() * start as f32, track.min.y),
			pos2(track.max.x - track.width() * end as f32, track.max.y),
		)
	};

	let track_response = ui.interact(track, id.with("track"), Sense::click_and_drag());
	let thumb_response = ui.interact(thumb, id.with("thumb"), Sense::click_and_drag());
	let decrease_response = ui.interact(decrease, id.with("decrease"), Sense::click_and_drag());
	let increase_response = ui.interact(increase, id.with("increase"), Sense::click_and_drag());

	let (pointer, pressed, down, right_pressed, escape, now) = ui.input(|input| {
		(
			input.pointer.latest_pos(),
			input.pointer.primary_pressed(),
			input.pointer.primary_down(),
			input.pointer.secondary_pressed(),
			input.key_pressed(Key::Escape),
			input.time,
		)
	});
	// egui goes by where the pointer ended up in the frame of a press, which may be on a part that the press didn't begin on
	let pressed_elsewhere = first_press::origin(ui.ctx()).is_some_and(|origin| !rect.contains(origin));
	let along = |position: Pos2| if vertical { position.y } else { position.x };

	let length = f64::from(if vertical { track.height() } else { track.width() }) - if vertical { thumb_length } else { 0. };
	let offset = f64::from(along(track.min));

	let send_track_move = |position: f32, events: &mut Events| {
		let old_pointer = center * length + offset;
		let new_pointer = f64::from(position);
		let proposed = (new_pointer - offset) / length;
		if proposed >= start && proposed <= 1. - end {
			return Some(Press::Thumb(position));
		}
		events.track_shift += if new_pointer - old_pointer < 0. { 1. } else { -1. };
		None
	};

	if pressed
		&& !pressed_elsewhere
		&& let Some(pointer) = pointer
	{
		if thumb_response.hovered() {
			events.thumb_drag_start = true;
			press = Press::Thumb(along(pointer));
		} else if track_response.hovered() {
			events.thumb_drag_start = true;
			let position = along(pointer);
			press = send_track_move(position, &mut events).unwrap_or(Press::Track {
				position,
				next_repeat: now + PRESS_REPEAT_DELAY,
			});
		} else if decrease_response.hovered() || increase_response.hovered() {
			let arrow = if decrease_response.hovered() { -1. } else { 1. };
			events.thumb_drag_start = true;
			events.track_shift += -arrow * ARROW_CLICK_DISTANCE;
			press = Press::Arrow {
				direction: arrow,
				next_repeat: now + PRESS_REPEAT_DELAY,
			};
		}
	} else if right_pressed || escape {
		events.thumb_drag_abort = !matches!(press, Press::None);
		press = Press::None;
	}

	if !down {
		press = Press::None;
	}
	press = match press {
		Press::None => Press::None,
		Press::Thumb(last) => match pointer.map(along) {
			Some(position) if position != last => {
				let movement = f64::from(position - last) / (length * (1. - thumb_length));
				events.thumb_position = Some((thumb_position + movement).clamp(0., 1.));
				Press::Thumb(position)
			}
			_ => press,
		},
		Press::Track { position, next_repeat } if now >= next_repeat => send_track_move(position, &mut events).unwrap_or(Press::Track {
			position,
			next_repeat: now + PRESS_REPEAT_INTERVAL,
		}),
		Press::Track { .. } => press,
		Press::Arrow { .. } if !(decrease_response.contains_pointer() || increase_response.contains_pointer()) => Press::None,
		Press::Arrow { direction: arrow, mut next_repeat } => {
			while now >= next_repeat {
				events.track_shift += -arrow * ARROW_REPEAT_DISTANCE;
				next_repeat += PRESS_REPEAT_INTERVAL_RAPID;
			}
			Press::Arrow { direction: arrow, next_repeat }
		}
	};
	if let Press::Track { next_repeat, .. } | Press::Arrow { next_repeat, .. } = press {
		ui.ctx().request_repaint_after_secs((next_repeat - now) as f32);
	}

	let thumb_classes = classes.clone().with_class_if(DRAGGING, matches!(press, Press::Thumb(_)));
	let thumb_state = if thumb_response.hovered() && !pressed_elsewhere {
		WidgetState::Hovered
	} else {
		WidgetState::Inactive
	};
	let thumb_style = theme::style::<ScrollbarInputStyle>(ui, &thumb_classes, thumb_state);
	ui.painter().add(thumb_style.thumb.paint(thumb));

	for (response, area, increasing) in [(&decrease_response, decrease, false), (&increase_response, increase, true)] {
		// A pressed arrow counts as hovered even with the pointer off it, and one passed over by another drag only contains the pointer
		let hovered = response.hovered() && response.contains_pointer() && !pressed_elsewhere;
		let state = match (hovered, response.is_pointer_button_down_on()) {
			(true, true) => WidgetState::Active,
			(true, false) => WidgetState::Hovered,
			_ => WidgetState::Inactive,
		};
		arrow(&theme::style(ui, &classes, state), direction, increasing).measure(ui, area.size()).paint_at(ui, area);
	}

	keep_state(ui, id, press);
	events
}

fn triangle(origin: Pos2, size: Vec2, direction: Direction, increasing: bool, color: Color32) -> Shape {
	let at = |x: f32, y: f32| origin + vec2(x, y);
	let points = match (direction, increasing) {
		(Direction::Vertical, false) => vec![at(size.x / 2., 0.), at(size.x, size.y), at(0., size.y)],
		(Direction::Vertical, true) => vec![at(0., 0.), at(size.x, 0.), at(size.x / 2., size.y)],
		(Direction::Horizontal, false) => vec![at(0., size.y / 2.), at(size.x, 0.), at(size.x, size.y)],
		(Direction::Horizontal, true) => vec![at(0., 0.), at(size.x, size.y / 2.), at(0., size.y)],
	};
	Shape::convex_polygon(points, color, Stroke::NONE)
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Context, Event, Modifiers, PointerButton, RawInput};

	fn classed(classes: &[&str], state: WidgetState) -> (Color32, Color32) {
		colors(|class| classes.contains(&class), state)
	}

	#[test]
	fn a_dragged_thumb_stays_lit_away_from_the_pointer() {
		assert_eq!(classed(&[], WidgetState::Inactive).1, COLOR_4_DIMGRAY);
		assert_eq!(classed(&[], WidgetState::Hovered).1, COLOR_6_LOWERGRAY);
		assert_eq!(classed(&[DRAGGING], WidgetState::Inactive).1, COLOR_6_LOWERGRAY);
	}

	#[test]
	fn a_pressed_arrow_is_brighter_than_a_hovered_one() {
		assert_eq!(classed(&[], WidgetState::Inactive).0, COLOR_5_DULLGRAY);
		assert_eq!(classed(&[], WidgetState::Hovered).0, COLOR_6_LOWERGRAY);
		assert_eq!(classed(&[], WidgetState::Active).0, COLOR_C_BRIGHTGRAY);
	}

	#[test]
	fn a_drag_begun_elsewhere_does_not_light_up_an_arrow_it_passes_over() {
		let ctx = Context::default();
		theme::register(&ctx);
		let canvas = Rect::from_min_size(Pos2::ZERO, vec2(200., 100.));
		let bar = Rect::from_min_size(pos2(0., 100.), vec2(200., THICKNESS));
		let pass = |events: Vec<Event>| {
			let mut track_shift = 0.;
			let mut output = ctx.run_ui(RawInput { events, ..Default::default() }, |ui| {
				ui.interact(canvas, Id::unique("canvas"), Sense::drag());
				track_shift = show_parts(ui, Id::unique("scrollbar"), bar, Direction::Horizontal, 0.5, 0.5).track_shift;
			});
			output.textures_delta.clear();
			let lit = |fill: Color32| fill == COLOR_6_LOWERGRAY || fill == COLOR_C_BRIGHTGRAY;
			let any_lit = output.shapes.iter().any(|clipped| matches!(&clipped.shape, Shape::Path(path) if lit(path.fill)));
			(any_lit, track_shift != 0.)
		};
		let button = |position: Pos2, pressed: bool| Event::PointerButton {
			pos: position,
			button: PointerButton::Primary,
			pressed,
			modifiers: Modifiers::NONE,
		};
		let (on_canvas, on_arrow) = (canvas.center(), bar.min + vec2(8., 8.));

		pass(Vec::new());
		assert_eq!(pass(vec![Event::PointerMoved(on_arrow)]), (true, false), "hovered");

		pass(vec![Event::PointerMoved(on_canvas)]);
		pass(vec![button(on_canvas, true)]);
		assert_eq!(pass(vec![Event::PointerMoved(on_arrow)]), (false, false), "during the drag");
		assert_eq!(pass(vec![button(on_arrow, false)]), (true, false), "after the drag");

		pass(vec![Event::PointerMoved(on_canvas)]);
		assert_eq!(pass(vec![button(on_canvas, true), Event::PointerMoved(on_arrow)]), (false, false), "dragged onto it within a frame");
		pass(vec![button(on_arrow, false)]);
		assert_eq!(pass(vec![button(on_arrow, true)]), (true, true), "pressed itself");
	}

	fn corners(direction: Direction, increasing: bool) -> Vec<Pos2> {
		let mut corners = Vec::new();
		egui::__run_test_ui(|ui| {
			theme::register(ui.ctx());
			let classes = Classes::default().with_class(if direction == Direction::Vertical { VERTICAL } else { HORIZONTAL });
			let style: ScrollbarInputStyle = theme::style(ui, &classes, WidgetState::Inactive);
			let custom = arrow(&style, direction, increasing)
				.measure(ui, style.arrow_size)
				.paint_at(ui, Rect::from_min_size(Pos2::ZERO, style.arrow_size));
			if let Some(slot) = atoms::custom_rect(&custom, IdSalt::new(TRIANGLE))
				&& let Shape::Path(path) = triangle(slot.min, style.triangle_size, direction, increasing, style.triangle_fill)
			{
				corners = path.points;
			}
		});
		corners
	}

	#[test]
	fn the_triangles_are_inset_in_their_arrows() {
		assert_eq!(corners(Direction::Vertical, false), [pos2(8., 4.), pos2(13., 12.), pos2(3., 12.)]);
		assert_eq!(corners(Direction::Vertical, true), [pos2(3., 4.), pos2(13., 4.), pos2(8., 12.)]);
		assert_eq!(corners(Direction::Horizontal, false), [pos2(4., 8.), pos2(12., 3.), pos2(12., 13.)]);
		assert_eq!(corners(Direction::Horizontal, true), [pos2(4., 3.), pos2(12., 8.), pos2(4., 13.)]);
	}
}
