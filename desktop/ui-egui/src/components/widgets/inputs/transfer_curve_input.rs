use crate::components::editor::{keep_state, take_state};
use crate::components::layout::flex::FlexItem;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, Id, Key, Margin, Modifiers, Painter, PointerButton, Pos2, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{TransferCurveInput as Props, TransferCurveInputUpdate};

const MINIMUM_X_GAP: f64 = 1. / 1024.;
const GRAB_RADIUS: f64 = 16.;
const HANDLE_RADIUS: f32 = 4.;
const GRID_SIZE: f32 = 256.;
const RADIUS: u8 = 2;
const OUTLINE_OFFSET: f32 = 2.;

const DISABLED: &str = "disabled";
const ACTIVE: &str = "active";
const TARGETED: &str = "targeted";
const PREVIEW: &str = "preview";

#[derive(Clone, Copy)]
struct PendingInsert {
	point: (f64, f64),
	prior_count: usize,
	abandoned: bool,
}

#[derive(Clone, Default)]
struct State {
	active_point_index: Option<usize>,
	drag_restore: Option<(f64, f64)>,
	drag_inserted: bool,
	drag_moved: bool,
	pending_insert: Option<PendingInsert>,
	insert_preview: Option<(f64, f64)>,
	target_point_index: Option<usize>,
	press_index: Option<usize>,
	previous_press_index: Option<usize>,
	last_pointer: Option<Pos2>,
}

struct Frame<'a> {
	props: &'a Props,
	curve_box: Rect,
}

#[derive(Clone, Debug)]
pub(crate) struct TransferCurveStyle {
	pub frame: egui::Frame,
	pub grid_size: f32,
	pub grid: Stroke,
	pub identity_line: Stroke,
	pub curve: Stroke,
	pub handle_radius: f32,
	pub handle: Color32,
	pub handle_outline: Option<Stroke>,
	pub handle_outline_offset: f32,
}

impl WidgetStyle for TransferCurveStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> TransferCurveStyle {
	let (handle, handle_outline) = handle_colors(|class| args.classes.has_class(class));
	TransferCurveStyle {
		frame: egui::Frame::new().fill(COLOR_2_MILDBLACK).corner_radius(RADIUS).inner_margin(Margin::same(HANDLE_RADIUS as i8)),
		grid_size: GRID_SIZE,
		grid: Stroke::new(1., COLOR_3_DARKGRAY),
		identity_line: Stroke::new(1., COLOR_3_DARKGRAY),
		curve: Stroke::new(1.5, if args.classes.has_class(DISABLED) { COLOR_8_UPPERGRAY } else { COLOR_E_NEARWHITE }),
		handle_radius: HANDLE_RADIUS,
		handle,
		handle_outline: handle_outline.map(|color| Stroke::new(1., color)),
		handle_outline_offset: OUTLINE_OFFSET,
	}
}

fn handle_colors(has: impl Fn(&str) -> bool) -> (Color32, Option<Color32>) {
	let (fill, outline) = if has(ACTIVE) {
		(COLOR_F_WHITE, Some(COLOR_F_WHITE))
	} else if has(TARGETED) {
		(COLOR_E_NEARWHITE, Some(COLOR_E_NEARWHITE))
	} else if has(PREVIEW) {
		(COLOR_8_UPPERGRAY, None)
	} else {
		(COLOR_E_NEARWHITE, None)
	};
	(if has(DISABLED) { COLOR_8_UPPERGRAY } else { fill }, outline)
}

fn classes(props: &Props) -> Classes {
	Classes::default().with_class_if(DISABLED, props.disabled)
}

fn max_size(ui: &Ui) -> f32 {
	let style = theme::style::<TransferCurveStyle>(ui, &Classes::default(), WidgetState::Inactive);
	style.grid_size + style.frame.total_margin().sum().x
}

pub(crate) fn flex(ui: &Ui, _props: &Props) -> FlexItem {
	let max = max_size(ui);
	FlexItem { max, ..FlexItem::grow(max) }
}

pub(crate) fn height(ui: &Ui, width: f32) -> f32 {
	width.min(max_size(ui))
}

pub(crate) enum TransferCurveInputEvent {
	Commit,
	Update(TransferCurveInputUpdate),
}

pub(crate) struct TransferCurveInputOutput {
	pub response: Response,
	pub events: Vec<TransferCurveInputEvent>,
}

pub(crate) struct TransferCurveInput<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> TransferCurveInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> TransferCurveInputOutput {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let field = Rect::from_min_size(rect.min, Vec2::splat(height(ui, rect.width())));
		let style = theme::style::<TransferCurveStyle>(ui, &classes(props), WidgetState::Inactive);
		let curve_box = field - style.frame.total_margin();
		ui.painter().add(style.frame.paint(curve_box));
		let frame = Frame { props, curve_box };

		let response = ui.interact(field, id, if props.disabled { Sense::hover() } else { Sense::drag() });

		let state_id = id.with("state");
		let mut state: State = take_state(ui, state_id).unwrap_or_default();
		let mut events = Vec::new();

		state.adopt_inserted_point(&mut events, &frame);

		let (pointer, primary_pressed, secondary_pressed, any_down, double_clicked) = ui.input(|input| {
			(
				input.pointer.latest_pos(),
				input.pointer.button_pressed(PointerButton::Primary),
				input.pointer.button_pressed(PointerButton::Secondary),
				input.pointer.any_down(),
				input.pointer.button_double_clicked(PointerButton::Primary),
			)
		});
		let hovered = response.hovered() && pointer.is_some_and(|pointer| field.contains(pointer));
		let moved = pointer != state.last_pointer;
		let was_dragging = state.drag_restore.is_some();

		if !props.disabled
			&& hovered
			&& state.drag_restore.is_none()
			&& (primary_pressed || secondary_pressed)
			&& let Some(pointer) = pointer
		{
			state.box_pointer_down(&mut events, &frame, pointer, primary_pressed);
		} else if state.drag_restore.is_some() && secondary_pressed {
			state.abort_drag(&mut events);
		}

		if state.drag_restore.is_some() {
			if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
				state.abort_drag(&mut events);
			} else {
				// The move that brought the pointer to where it pressed isn't part of the drag
				if moved
					&& was_dragging
					&& let Some(pointer) = pointer
				{
					state.on_pointer_move(&mut events, &frame, pointer);
				}
				if !any_down {
					state.stop_drag();
				}
			}
		}

		if double_clicked && hovered {
			state.box_double_click(&mut events, &frame);
		}

		if hovered {
			if moved && let Some(pointer) = pointer {
				state.box_pointer_move(&frame, pointer);
			}
		} else {
			state.target_point_index = None;
			state.insert_preview = None;
		}
		state.last_pointer = pointer;

		paint(ui, &frame, &state, &style);

		keep_state(ui, state_id, state);

		response.widget_info(|| WidgetInfo {
			enabled: !props.disabled,
			..WidgetInfo::new(Role::Canvas)
		});
		TransferCurveInputOutput { response, events }
	}
}

impl Widget for TransferCurveInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

impl Frame<'_> {
	fn normalized_x(&self, x: f64) -> f64 {
		let [start, end] = self.props.domain;
		let span = end - start;
		(x - start) / if span == 0. { 1. } else { span }
	}

	fn normalized_y(&self, y: f64) -> f64 {
		let [start, end] = self.props.range;
		let span = end - start;
		(y - start) / if span == 0. { 1. } else { span }
	}

	fn denormalize(&self, nx: f64, ny: f64) -> (f64, f64) {
		let [x_start, x_end] = self.props.domain;
		let [y_start, y_end] = self.props.range;
		(x_start + nx * (x_end - x_start), y_start + ny * (y_end - y_start))
	}

	fn pointer_normalized(&self, pointer: Pos2) -> Option<(f64, f64)> {
		let rect = self.curve_box;
		if rect.width() == 0. || rect.height() == 0. {
			return None;
		}

		let nx = f64::from((pointer.x - rect.min.x) / rect.width()).clamp(0., 1.);
		let ny = 1. - f64::from((pointer.y - rect.min.y) / rect.height());
		Some((nx, if self.props.clamp_to_range { ny.clamp(0., 1.) } else { ny }))
	}

	fn clear_of_other_points(&self, index: usize, nx: f64) -> f64 {
		let others: Vec<f64> = self
			.props
			.points
			.iter()
			.enumerate()
			.filter(|(other, _)| *other != index)
			.map(|(_, point)| self.normalized_x(point.0))
			.collect();
		let is_clear = |x: f64| (0. ..=1.).contains(&x) && others.iter().all(|at| (x - at).abs() >= MINIMUM_X_GAP - 1e-12);
		if is_clear(nx) {
			return nx;
		}

		others
			.iter()
			.flat_map(|at| [at + MINIMUM_X_GAP, at - MINIMUM_X_GAP])
			.filter(|&candidate| is_clear(candidate))
			.min_by(|a, b| (a - nx).abs().total_cmp(&(b - nx).abs()).then(b.total_cmp(a)))
			.unwrap_or(nx)
	}

	fn nearest_point_index(&self, position: (f64, f64)) -> Option<usize> {
		let mut nearest = None;
		let mut nearest_distance = GRAB_RADIUS;

		for (index, point) in self.props.points.iter().enumerate() {
			let x = (self.normalized_x(point.0) - position.0) * f64::from(self.curve_box.width());
			let y = (self.normalized_y(point.1) - position.1) * f64::from(self.curve_box.height());
			let distance = (x * x + y * y).sqrt();
			if distance < nearest_distance {
				nearest_distance = distance;
				nearest = Some(index);
			}
		}

		nearest
	}

	fn insertion_at(&self, position: (f64, f64)) -> (f64, f64) {
		let samples = &self.props.samples;
		let height = f64::from(self.curve_box.height());
		if samples.len() < 2 || height == 0. {
			return position;
		}

		let along = position.0.clamp(0., 1.) * (samples.len() - 1) as f64;
		let lower = along.floor() as usize;
		let upper = (lower + 1).min(samples.len() - 1);
		let y = samples[lower].1 + (samples[upper].1 - samples[lower].1) * (along - lower as f64);

		if (y - position.1).abs() * height <= GRAB_RADIUS { (position.0, y) } else { position }
	}
}

impl State {
	fn begin_point_drag(&mut self, events: &mut Vec<TransferCurveInputEvent>, frame: &Frame, index: usize) {
		self.active_point_index = Some(index);
		self.drag_restore = Some(frame.props.points[index]);
		self.drag_inserted = false;
		self.drag_moved = false;
		events.push(TransferCurveInputEvent::Commit);
	}

	fn insert_point(&mut self, events: &mut Vec<TransferCurveInputEvent>, frame: &Frame, position: (f64, f64)) {
		let count = frame.props.points.len();
		let point = frame.denormalize(frame.clear_of_other_points(count, position.0), position.1);

		events.push(TransferCurveInputEvent::Commit);
		events.push(TransferCurveInputEvent::Update(TransferCurveInputUpdate::InsertPoint { x: point.0, y: point.1 }));

		self.pending_insert = Some(PendingInsert {
			point,
			prior_count: count,
			abandoned: false,
		});
		self.active_point_index = None;
		self.drag_restore = Some(point);
		self.drag_inserted = true;
		self.drag_moved = false;
	}

	fn box_pointer_down(&mut self, events: &mut Vec<TransferCurveInputEvent>, frame: &Frame, pointer: Pos2, primary: bool) {
		let Some(position) = frame.pointer_normalized(pointer) else { return };

		let index = frame.nearest_point_index(position);
		self.target_point_index = index;
		self.insert_preview = None;
		self.previous_press_index = self.press_index;
		self.press_index = index;

		if let Some(index) = index {
			if primary {
				self.begin_point_drag(events, frame, index);
			} else {
				self.remove_point(events, frame, index);
			}
			return;
		}

		if primary && frame.props.allow_insert {
			self.insert_point(events, frame, frame.insertion_at(position));
		}
	}

	fn box_double_click(&mut self, events: &mut Vec<TransferCurveInputEvent>, frame: &Frame) {
		if frame.props.disabled || self.drag_moved || self.press_index != self.previous_press_index {
			return;
		}
		if let Some(index) = self.press_index {
			self.remove_point(events, frame, index);
		}
	}

	fn remove_point(&mut self, events: &mut Vec<TransferCurveInputEvent>, frame: &Frame, index: usize) {
		let points = &frame.props.points;
		let Some(&pressed) = points.get(index) else { return };
		if !frame.props.allow_delete {
			return;
		}

		let end = if points.iter().all(|point| point.0 >= pressed.0) {
			Some(0.)
		} else if points.iter().all(|point| point.0 <= pressed.0) {
			Some(1.)
		} else {
			None
		};

		events.push(TransferCurveInputEvent::Commit);
		if let Some(end) = end {
			let corner = frame.denormalize(end, end);
			events.push(TransferCurveInputEvent::Update(TransferCurveInputUpdate::MovePoint {
				index: index as u32,
				x: corner.0,
				y: corner.1,
			}));
		} else {
			self.delete_point(events, index);
		}
	}

	fn adopt_inserted_point(&mut self, events: &mut Vec<TransferCurveInputEvent>, frame: &Frame) {
		let reported = &frame.props.points;
		let Some(pending) = self.pending_insert else { return };
		if reported.len() <= pending.prior_count {
			return;
		}

		let (x, y) = pending.point;
		let distance_squared = |point: &(f64, f64)| (point.0 - x).powi(2) + (point.1 - y).powi(2);
		let mut nearest = 0;
		for index in 1..reported.len() {
			if distance_squared(&reported[index]) < distance_squared(&reported[nearest]) {
				nearest = index;
			}
		}

		if pending.abandoned {
			self.delete_point(events, nearest);
		} else {
			self.active_point_index = Some(nearest);
		}
		self.pending_insert = None;
	}

	fn box_pointer_move(&mut self, frame: &Frame, pointer: Pos2) {
		if frame.props.disabled || self.drag_restore.is_some() {
			return;
		}

		let position = frame.pointer_normalized(pointer);
		self.target_point_index = position.and_then(|position| frame.nearest_point_index(position));
		self.insert_preview = position
			.filter(|_| frame.props.allow_insert && self.target_point_index.is_none())
			.map(|position| frame.insertion_at(position));
	}

	fn delete_point(&mut self, events: &mut Vec<TransferCurveInputEvent>, index: usize) {
		events.push(TransferCurveInputEvent::Update(TransferCurveInputUpdate::DeletePoint { index: index as u32 }));
		match self.active_point_index {
			Some(active) if active == index => self.active_point_index = None,
			Some(active) if active > index => self.active_point_index = Some(active - 1),
			_ => {}
		}
	}

	fn on_pointer_move(&mut self, events: &mut Vec<TransferCurveInputEvent>, frame: &Frame, pointer: Pos2) {
		let Some(active) = self.active_point_index else { return };
		let Some(position) = frame.pointer_normalized(pointer) else { return };
		let point = frame.denormalize(frame.clear_of_other_points(active, position.0), position.1);

		self.drag_moved = true;
		events.push(TransferCurveInputEvent::Update(TransferCurveInputUpdate::MovePoint {
			index: active as u32,
			x: point.0,
			y: point.1,
		}));
	}

	fn abort_drag(&mut self, events: &mut Vec<TransferCurveInputEvent>) {
		if let Some(active) = self.active_point_index {
			if self.drag_inserted {
				self.delete_point(events, active);
			} else if let Some(restore) = self.drag_restore {
				events.push(TransferCurveInputEvent::Update(TransferCurveInputUpdate::MovePoint {
					index: active as u32,
					x: restore.0,
					y: restore.1,
				}));
			}
		} else if let Some(pending) = &mut self.pending_insert {
			pending.abandoned = true;
		}
		self.stop_drag();
	}

	fn stop_drag(&mut self) {
		self.active_point_index = None;
		self.drag_restore = None;
		self.drag_inserted = false;
		self.pending_insert = self.pending_insert.filter(|pending| pending.abandoned);
	}
}

fn paint(ui: &Ui, frame: &Frame, state: &State, style: &TransferCurveStyle) {
	let props = frame.props;
	let painter = ui.painter();
	let curve_box = frame.curve_box;

	let grid = style.grid;
	for quarter in 0..4 {
		let offset = quarter as f32 / 4.;
		let x = (curve_box.min.x + offset * curve_box.width()).round();
		let y = (curve_box.min.y + offset * curve_box.height()).round();
		painter.rect_filled(Rect::from_min_max(pos2(curve_box.min.x, y), pos2(curve_box.max.x, y + grid.width)), 0, grid.color);
		painter.rect_filled(Rect::from_min_max(pos2(x, curve_box.min.y), pos2(x + grid.width, curve_box.max.y)), 0, grid.color);
	}
	painter.rect_stroke(curve_box, 0, grid, StrokeKind::Inside);

	let in_box = |x: f64, y: f64| curve_box.min + vec2(x as f32 * curve_box.width(), (1. - y as f32) * curve_box.height());
	painter.line_segment([in_box(0., 0.), in_box(1., 1.)], style.identity_line);
	let path: Vec<Pos2> = props.samples.iter().map(|sample| in_box(sample.0, sample.1)).collect();
	painter.add(Shape::line(path, style.curve));

	let point_style = |point: Classes| theme::style::<TransferCurveStyle>(ui, &classes(props).with_classes(point), WidgetState::Inactive);
	let is_raised = |index: usize| state.active_point_index == Some(index) || state.target_point_index == Some(index);
	for raised_pass in [false, true] {
		for (index, point) in props.points.iter().enumerate() {
			if is_raised(index) != raised_pass {
				continue;
			}
			let center = in_box(frame.normalized_x(point.0), frame.normalized_y(point.1));
			let raised = Classes::default()
				.with_class_if(ACTIVE, state.active_point_index == Some(index))
				.with_class_if(TARGETED, state.target_point_index == Some(index));
			paint_point(painter, center, &point_style(raised));
		}
	}
	if let Some(preview) = state.insert_preview {
		paint_point(painter, in_box(preview.0, preview.1), &point_style(Classes::default().with_class(PREVIEW)));
	}
}

fn paint_point(painter: &Painter, center: Pos2, style: &TransferCurveStyle) {
	painter.circle_filled(center, style.handle_radius, style.handle);

	if let Some(outline) = style.handle_outline {
		painter.circle_stroke(center, style.handle_radius + style.handle_outline_offset, outline);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::layout::place;
	use egui::{Context, Event};

	fn curve(points: Vec<(f64, f64)>) -> Props {
		Props {
			points,
			domain: [0., 1.],
			range: [0., 1.],
			samples: vec![(0., 0.), (1., 1.)],
			..Default::default()
		}
	}

	fn frame(props: &Props) -> Frame<'_> {
		Frame {
			props,
			curve_box: Rect::from_min_size(Pos2::ZERO, Vec2::splat(GRID_SIZE)),
		}
	}

	#[test]
	fn dragged_point_steps_clear_of_others() {
		let props = curve(vec![(0., 0.), (0.5, 0.5), (0.25, 0.25), (1., 1.)]);
		let frame = frame(&props);
		assert_eq!(frame.clear_of_other_points(2, 0.3), 0.3);
		assert_eq!(frame.clear_of_other_points(2, 1. - MINIMUM_X_GAP / 4.), 1. - MINIMUM_X_GAP);
		assert_eq!(frame.clear_of_other_points(2, 0.5), 0.5 + MINIMUM_X_GAP);
		assert_eq!(frame.nearest_point_index((0.5, 0.5 + 10. / 256.)), Some(1));
		assert_eq!(frame.nearest_point_index((0.5, 0.5 + 20. / 256.)), None);
	}

	#[test]
	fn insertion_snaps_to_the_curve_within_the_grab_radius() {
		let props = curve(Vec::new());
		let frame = frame(&props);
		assert_eq!(frame.insertion_at((0.5, 0.5 + 10. / 256.)), (0.5, 0.5));
		assert_eq!(frame.insertion_at((0.5, 0.5 + 20. / 256.)), (0.5, 0.5 + 20. / 256.));
	}

	#[test]
	fn a_press_that_ends_a_move_takes_hold_of_a_point_without_moving_it() {
		let props = curve(vec![(0., 0.), (0.5, 0.5), (1., 1.)]);
		let ctx = Context::default();
		theme::register(&ctx);
		let pass = |events: Vec<Event>| {
			let mut sent = Vec::new();
			let input = egui::RawInput { events, ..Default::default() };
			ctx.run_ui(input, |ui| {
				let field = Rect::from_min_size(Pos2::ZERO, Vec2::splat(max_size(ui)));
				sent.extend(place(ui, field, |ui| TransferCurveInput::new(Id::unique("curve"), &props).show(ui)).events);
			})
			.textures_delta
			.clear();
			sent
		};

		pass(Vec::new());
		let beside_the_point = pos2(142., 132.);
		let press = Event::PointerButton {
			pos: beside_the_point,
			button: PointerButton::Primary,
			pressed: true,
			modifiers: Modifiers::NONE,
		};
		let pressed = pass(vec![Event::PointerMoved(beside_the_point), press]);
		assert!(matches!(pressed[..], [TransferCurveInputEvent::Commit]));

		let moved = pass(vec![Event::PointerMoved(pos2(143., 132.))]);
		assert!(matches!(moved[..], [TransferCurveInputEvent::Update(TransferCurveInputUpdate::MovePoint { index: 1, .. })]));
	}

	#[test]
	fn handle_colors_follow_the_cascade() {
		let classed = |classes: &[&str]| handle_colors(|class| classes.contains(&class));
		assert_eq!(classed(&[]), (COLOR_E_NEARWHITE, None));
		assert_eq!(classed(&[TARGETED]), (COLOR_E_NEARWHITE, Some(COLOR_E_NEARWHITE)));
		assert_eq!(classed(&[ACTIVE, TARGETED]), (COLOR_F_WHITE, Some(COLOR_F_WHITE)));
		assert_eq!(classed(&[PREVIEW]), (COLOR_8_UPPERGRAY, None));
		assert_eq!(classed(&[DISABLED, ACTIVE]), (COLOR_8_UPPERGRAY, Some(COLOR_F_WHITE)));
	}
}
