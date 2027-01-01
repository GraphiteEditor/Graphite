use crate::components::editor::{self, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use crate::utility_functions::colors::{
	GradientAxis, GradientStop, color32, create_s_rgba8_from_hsva, gradient_color_at, paint_gradient, paint_transparent_checkered, s_rgba8_contrasting_color, s_rgba8_opaque,
};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, AtomExt, Color32, ContainerAtom, Id, IdSalt, Key, Modifiers, Painter, PointerButton, Pos2, Rect, Response, Role, Sense, Shape, Stroke, TextWrapMode, Ui, Vec2, Widget, WidgetInfo,
	pos2, vec2,
};
use graphene_std::color::SRGBA8;
use graphite_editor::messages::input_mapper::utility_types::misc::ActionShortcut;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{VisualColorPickersInput as Props, VisualColorPickersInputUpdate};

const PICKER_SIZE: f32 = 256.;
const STRIP_WIDTH: f32 = 24.;
const STRIP_MARGIN: f32 = 8.;
pub(crate) const WIDTH: f32 = PICKER_SIZE + 2. * (STRIP_MARGIN + STRIP_WIDTH);
const DISABLED_NOTE: &str = "\n\nDisabled (read-only).";

const DISABLED: &str = "disabled";

#[derive(Clone, Debug)]
pub(crate) struct VisualColorPickersInputStyle {
	pub picker_size: f32,
	pub strip_width: f32,
	pub gap: f32,
	pub radius: u8,
	pub circle_radius: f32,
	pub circle_border: f32,
	pub needle_size: Vec2,
	pub snap_line_width: f32,
	pub snap_line_faint_opacity: f32,
}

impl WidgetStyle for VisualColorPickersInputStyle {}

pub(crate) fn style(_args: &StyleArgs<'_>) -> VisualColorPickersInputStyle {
	VisualColorPickersInputStyle {
		picker_size: PICKER_SIZE,
		strip_width: STRIP_WIDTH,
		gap: STRIP_MARGIN,
		radius: 2,
		circle_radius: 6.,
		circle_border: 2.,
		needle_size: vec2(4., 8.),
		snap_line_width: 1.,
		snap_line_faint_opacity: 0.25,
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Track {
	SaturationValue,
	Hue,
	Alpha,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum AlignedAxis {
	Saturation,
	Value,
}

#[derive(Clone, Default)]
struct State {
	dragging_picker_track: Option<Track>,
	shift_pressed: bool,
	aligned_axis: Option<AlignedAxis>,
	hue_before_drag: f64,
	saturation_before_drag: f64,
	value_before_drag: f64,
	alpha_before_drag: f64,
	axis_align_start: Option<(f64, f64)>,
	restore_when_shift_released: Option<(f64, f64)>,
	last_pointer: Option<Pos2>,
	last_shift: bool,
}

fn container<'a>(style: &VisualColorPickersInputStyle) -> ContainerAtom<'a> {
	let track = |track: Track, width: f32| Atom::custom(IdSalt::new(track as u8), vec2(width, style.picker_size)).atom_align(Align2::LEFT_TOP);
	let mut container = ContainerAtom::new(()).gap(style.gap).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	container.push_right(track(Track::SaturationValue, style.picker_size));
	container.push_right(track(Track::Hue, style.strip_width));
	container.push_right(track(Track::Alpha, style.strip_width));
	container
}

fn natural_size(ui: &Ui, props: &Props) -> Vec2 {
	atoms::natural_size(ui, container(&picker_style(ui, props)))
}

fn picker_style(ui: &Ui, props: &Props) -> VisualColorPickersInputStyle {
	theme::style(ui, &Classes::default().with_class_if(DISABLED, props.disabled), WidgetState::Inactive)
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	FlexItem::fixed(natural_size(ui, props).x)
}

pub(crate) fn height(ui: &Ui, props: &Props) -> f32 {
	natural_size(ui, props).y
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum VisualColorPickersInputEvent {
	StartHistoryTransaction,
	Update(VisualColorPickersInputUpdate),
	Dragging(bool),
	CommitHistoryTransaction,
}

pub(crate) struct VisualColorPickersInputOutput {
	pub response: Response,
	pub events: Vec<VisualColorPickersInputEvent>,
}

pub(crate) struct VisualColorPickersInput<'a> {
	id: Id,
	props: &'a Props,
	shift_click_shortcut: &'a Option<ActionShortcut>,
}

impl<'a> VisualColorPickersInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self {
			id,
			props,
			shift_click_shortcut: &None,
		}
	}

	pub(crate) fn shift_click_shortcut(self, shift_click_shortcut: &'a Option<ActionShortcut>) -> Self {
		Self { shift_click_shortcut, ..self }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> VisualColorPickersInputOutput {
		let Self { id, props, shift_click_shortcut } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo {
			enabled: !props.disabled,
			..WidgetInfo::new(Role::ColorWell)
		});
		let mut events = Vec::new();

		let style = picker_style(ui, props);
		let custom = container(&style).measure(ui, rect.size()).paint_at(ui, rect);
		let track = |track: Track| atoms::custom_rect(&custom, IdSalt::new(track as u8));
		let (Some(saturation_value), Some(hue), Some(alpha)) = (track(Track::SaturationValue), track(Track::Hue), track(Track::Alpha)) else {
			return VisualColorPickersInputOutput { response, events };
		};
		let tracks = [(Track::SaturationValue, saturation_value), (Track::Hue, hue), (Track::Alpha, alpha)];

		let sense = if props.disabled { Sense::hover() } else { Sense::drag() };
		let responses = tracks.map(|(track, track_rect)| ui.interact(track_rect, id.with(("track", track as u8)), sense));

		let state_id = id.with("state");
		let mut state: State = take_state(ui, state_id).unwrap_or_default();

		let (pointer, any_pressed, secondary_pressed, any_down, shift) = ui.input(|input| {
			(
				input.pointer.latest_pos(),
				input.pointer.any_pressed(),
				input.pointer.button_pressed(PointerButton::Secondary),
				input.pointer.any_down(),
				input.modifiers.shift,
			)
		});

		if state.dragging_picker_track.is_none() {
			let pressed = tracks
				.iter()
				.zip(&responses)
				.find(|(_, response)| !props.disabled && any_pressed && response.hovered())
				.map(|((track, _), _)| *track);
			if let Some(track) = pressed {
				state.on_pointer_down(&mut events, track, props);
				if let Some(pointer) = pointer {
					state.on_pointer_move(&mut events, pointer, shift, &tracks, props);
				}
				state.last_pointer = pointer;
			}
		} else if let Some(pointer) = pointer
			&& state.last_pointer != Some(pointer)
		{
			state.on_pointer_move(&mut events, pointer, shift, &tracks, props);
			state.last_pointer = Some(pointer);
		}

		if state.dragging_picker_track.is_some() {
			if secondary_pressed || ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
				state.abort_drag(&mut events);
			} else {
				if state.last_shift && !shift {
					state.on_shift_released(&mut events, props);
				}
				if !any_down {
					events.push(VisualColorPickersInputEvent::CommitHistoryTransaction);
					state.remove_events(&mut events);
				}
			}
		}
		state.last_shift = shift;

		let new_color = (!props.is_none).then(|| create_s_rgba8_from_hsva(props.hue, props.saturation, props.value, props.alpha));
		let opaque_hue_color = create_s_rgba8_from_hsva(props.hue, 1., 1., 1.);
		let opaque_color_only = new_color.map_or(SRGBA8::BLACK, s_rgba8_opaque);
		let opaque_contrasting = s_rgba8_contrasting_color(Some(opaque_color_only));

		let painter_for = |track: Track, track_rect: Rect, hovered: bool| {
			let mut painter = ui.painter().with_clip_rect(track_rect);
			painter.set_opacity(disabled_hover_opacity(ui.ctx(), id.with(("hover", track as u8)), props.disabled && hovered));
			painter
		};

		let painter = painter_for(Track::SaturationValue, saturation_value, responses[0].hovered());
		paint_saturation_value(&painter, saturation_value, opaque_hue_color, &style);
		if let Some(axis) = state.aligned_axis {
			paint_axis_snap_lines(&painter, saturation_value, axis, props, &state, opaque_contrasting, &style);
		}
		if !props.is_none {
			paint_selection_circle(&painter, saturation_value, props, color32(opaque_color_only), opaque_contrasting, &style);
		}

		let painter = painter_for(Track::Hue, hue, responses[1].hovered());
		paint_hue(&painter, hue, &style);
		if !props.is_none {
			paint_selection_needle(&painter, hue, props.hue, s_rgba8_contrasting_color(Some(opaque_hue_color)), &style);
		}

		let painter = painter_for(Track::Alpha, alpha, responses[2].hovered());
		paint_alpha(&painter, alpha, opaque_color_only, &style);
		if !props.is_none {
			paint_selection_needle(&painter, alpha, props.alpha, s_rgba8_contrasting_color(new_color), &style);
		}

		let note = if props.disabled { DISABLED_NOTE } else { "" };
		if responses[0].hovered() {
			editor::offer_tooltip(
				ui.ctx(),
				TooltipContent::new(
					"Saturation and Value",
					&format!("To move only along the saturation (X) or value (Y) axis, perform the shortcut shown.{note}"),
					shift_click_shortcut,
				),
			);
		}
		if responses[1].hovered() {
			editor::offer_tooltip(ui.ctx(), TooltipContent::new("Hue", &format!("The shade along the spectrum of the rainbow.{note}"), &None));
		}
		if responses[2].hovered() {
			editor::offer_tooltip(ui.ctx(), TooltipContent::new("Alpha", &format!("The level of translucency.{note}"), &None));
		}

		keep_state(ui, state_id, state);
		VisualColorPickersInputOutput { response, events }
	}
}

impl Widget for VisualColorPickersInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

impl State {
	fn on_pointer_down(&mut self, events: &mut Vec<VisualColorPickersInputEvent>, track: Track, props: &Props) {
		self.dragging_picker_track = Some(track);

		self.hue_before_drag = props.hue;
		self.saturation_before_drag = props.saturation;
		self.value_before_drag = props.value;
		self.alpha_before_drag = props.alpha;

		self.axis_align_start = None;
		self.restore_when_shift_released = None;

		events.push(VisualColorPickersInputEvent::StartHistoryTransaction);
	}

	fn on_pointer_move(&mut self, events: &mut Vec<VisualColorPickersInputEvent>, pointer: Pos2, shift: bool, tracks: &[(Track, Rect); 3], props: &Props) {
		let mut next_hue = props.hue;
		let mut next_saturation = props.saturation;
		let mut next_value = props.value;
		let mut next_alpha = props.alpha;

		if let Some((track, rectangle)) = self.dragging_picker_track.and_then(|dragging| tracks.iter().find(|(track, _)| *track == dragging)) {
			let along_y = f64::from(1. - (pointer.y - rectangle.min.y) / rectangle.height()).clamp(0., 1.);
			match track {
				Track::SaturationValue => {
					next_saturation = f64::from((pointer.x - rectangle.min.x) / rectangle.width()).clamp(0., 1.);
					next_value = along_y;

					if self.shift_pressed {
						(next_saturation, next_value) = self.apply_axis_lock(next_saturation, next_value);
					}
				}
				Track::Hue => next_hue = along_y,
				Track::Alpha => next_alpha = along_y,
			}
			events.push(VisualColorPickersInputEvent::Dragging(true));
		}

		emit_update(events, next_hue, next_saturation, next_value, next_alpha);

		if !shift {
			self.shift_pressed = false;
			self.aligned_axis = None;
		} else if !self.shift_pressed && self.dragging_picker_track.is_some() {
			self.shift_pressed = true;
			self.axis_align_start = Some((self.saturation_before_drag, self.value_before_drag));
		}
	}

	fn on_shift_released(&mut self, events: &mut Vec<VisualColorPickersInputEvent>, props: &Props) {
		self.shift_pressed = false;
		self.aligned_axis = None;

		if let Some((saturation, value)) = self.restore_when_shift_released {
			emit_update(events, props.hue, saturation, value, props.alpha);
		}
	}

	fn remove_events(&mut self, events: &mut Vec<VisualColorPickersInputEvent>) {
		self.dragging_picker_track = None;
		events.push(VisualColorPickersInputEvent::Dragging(false));
		self.shift_pressed = false;
		self.aligned_axis = None;
	}

	fn apply_axis_lock(&mut self, saturation: f64, value: f64) -> (f64, f64) {
		let Some((saturation_start, value_start)) = self.axis_align_start else {
			return (saturation, value);
		};

		let delta_saturation = saturation - saturation_start;
		let delta_value = value - value_start;

		self.restore_when_shift_released = Some((saturation, value));

		if delta_saturation.abs() < delta_value.abs() {
			self.aligned_axis = Some(AlignedAxis::Saturation);
			(saturation_start, value)
		} else {
			self.aligned_axis = Some(AlignedAxis::Value);
			(saturation, value_start)
		}
	}

	fn abort_drag(&mut self, events: &mut Vec<VisualColorPickersInputEvent>) {
		self.remove_events(events);

		emit_update(events, self.hue_before_drag, self.saturation_before_drag, self.value_before_drag, self.alpha_before_drag);
	}
}

fn emit_update(events: &mut Vec<VisualColorPickersInputEvent>, hue: f64, saturation: f64, value: f64, alpha: f64) {
	let update = VisualColorPickersInputUpdate { hue, saturation, value, alpha };
	events.push(VisualColorPickersInputEvent::Update(update));
}

fn paint_saturation_value(painter: &Painter, rect: Rect, hue: SRGBA8, style: &VisualColorPickersInputStyle) {
	let rows = rect.height() as usize;
	let cuts: Vec<f32> = (0..=rows).map(|row| row as f32 / rows as f32).collect();
	let hue_channels = [hue.red, hue.green, hue.blue].map(f32::from);
	paint_gradient(painter, rect, f32::from(style.radius), GradientAxis::Vertical, &cuts, |y, x| {
		let channel = |index: usize| ((255. + (hue_channels[index] - 255.) * x) * (1. - y)).round() as u8;
		Color32::from_rgb(channel(0), channel(1), channel(2))
	});
}

fn paint_hue(painter: &Painter, rect: Rect, style: &VisualColorPickersInputStyle) {
	const HUES: [[u8; 3]; 7] = [[255, 0, 0], [255, 255, 0], [0, 255, 0], [0, 255, 255], [0, 0, 255], [255, 0, 255], [255, 0, 0]];

	let stops: [GradientStop; 7] = std::array::from_fn(|index| GradientStop::new(index as f32 / 6., HUES[index], 1.));
	let cuts = stops.map(|stop| stop.position);
	paint_gradient(painter, rect, f32::from(style.radius), GradientAxis::Vertical, &cuts, |y, _| gradient_color_at(&stops, 1. - y));
}

fn paint_alpha(painter: &Painter, rect: Rect, opaque_color: SRGBA8, style: &VisualColorPickersInputStyle) {
	paint_transparent_checkered(painter, rect, style.radius);
	paint_gradient(painter, rect, f32::from(style.radius), GradientAxis::Vertical, &[], |y, _| {
		let channel = |channel: u8| (f32::from(channel) * (1. - y)).round() as u8;
		Color32::from_rgba_premultiplied(channel(opaque_color.red), channel(opaque_color.green), channel(opaque_color.blue), channel(255))
	});
}

fn paint_axis_snap_lines(painter: &Painter, rect: Rect, axis: AlignedAxis, props: &Props, state: &State, color: Color32, style: &VisualColorPickersInputStyle) {
	let horizontal = |value: f64| {
		let y = rect.min.y + ((1. - value as f32) * rect.height()).round();
		Rect::from_min_max(pos2(rect.min.x, y), pos2(rect.max.x, y + style.snap_line_width))
	};
	let vertical = |saturation: f64| {
		let x = rect.min.x + (saturation as f32 * rect.width()).round();
		Rect::from_min_max(pos2(x, rect.min.y), pos2(x + style.snap_line_width, rect.max.y))
	};

	let (line, faint) = match axis {
		AlignedAxis::Value => (horizontal(props.value), vertical(state.saturation_before_drag)),
		AlignedAxis::Saturation => (vertical(props.saturation), horizontal(state.value_before_drag)),
	};
	painter.rect_filled(line, 0, color);
	painter.rect_filled(faint, 0, with_alpha(color, style.snap_line_faint_opacity));
}

fn paint_selection_circle(painter: &Painter, rect: Rect, props: &Props, fill: Color32, border: Color32, style: &VisualColorPickersInputStyle) {
	let left = rect.min.x + props.saturation as f32 * rect.width() - style.circle_radius;
	let top = rect.min.y + (1. - props.value as f32) * rect.height() - style.circle_radius;
	let radius = style.circle_radius + 0.5;
	let center = pos2(left.round() + radius, top.round() + radius);

	painter.circle_filled(center, radius - style.circle_border + 0.5, fill);
	painter.circle_stroke(center, radius - style.circle_border, Stroke::new(style.circle_border, border));
}

fn paint_selection_needle(painter: &Painter, rect: Rect, position: f64, color: Color32, style: &VisualColorPickersInputStyle) {
	let y = (rect.min.y + (1. - position as f32) * rect.height()).round();
	let (width, half_height) = (style.needle_size.x, style.needle_size.y / 2.);
	let triangle = |edge: f32, tip: f32| Shape::convex_polygon(vec![pos2(edge, y - half_height), pos2(tip, y), pos2(edge, y + half_height)], color, Stroke::NONE);
	painter.add(triangle(rect.min.x, rect.min.x + width));
	painter.add(triangle(rect.max.x, rect.max.x - width));
}
