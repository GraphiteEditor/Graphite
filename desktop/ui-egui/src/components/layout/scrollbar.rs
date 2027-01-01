use crate::components::editor::{self, keep_state, take_state};
use crate::components::layout::scroll_latch;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::containers::scroll_area::{ScrollAreaOutput, ScrollBarVisibility, ScrollSource};
use egui::epaint::tessellator::path;
use egui::epaint::{CornerRadiusF32, RoundedRect};
use egui::style::{ScrollAnimation, ScrollFadeStyle, ScrollStyle};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, Event, Id, Key, LayerId, Mesh, Modifiers, Pos2, Rangef, Rect, Response, ScrollArea, Sense, Shape, Stroke, Ui, Vec2, Vec2b, pos2, vec2};

const LINE: f32 = 40.;
const PAGE_FRACTION: f32 = 0.875;
const PAGE_OVERLAP: f32 = 40.;
const REPEAT_DELAY: f64 = 0.25;
const REPEAT_INTERVAL: f64 = 0.05;

#[derive(Clone, Copy, Default)]
pub(crate) enum Width {
	Thin,
	#[default]
	Auto,
}

#[derive(Clone, Copy, Default)]
pub(crate) enum Color {
	Dimgray,
	#[default]
	Auto,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Look {
	pub width: Width,
	pub color: Color,
	/// The length left clear below a vertical bar, for the grip in the corner of an area that can be resized.
	pub clear_below: f32,
}

impl Look {
	pub(crate) const SCROLLABLE: Self = Self {
		width: Width::Thin,
		color: Color::Dimgray,
		clear_below: 0.,
	};

	pub(crate) fn thickness(self, ui: &Ui) -> f32 {
		self.themed(ui, WidgetState::Inactive).thickness()
	}

	fn classes(self) -> Classes {
		Classes::default()
			.with_class_if(THIN, matches!(self.width, Width::Thin))
			.with_class_if(DIMGRAY, matches!(self.color, Color::Dimgray))
	}

	fn themed(self, ui: &Ui, state: WidgetState) -> ScrollbarStyle {
		theme::style(ui, &self.classes(), state)
	}
}

const THIN: &str = "thin";
const DIMGRAY: &str = "dimgray";

const TRACK_THICKNESS: f32 = 15.;
const THUMB_THICKNESS: f32 = 9.;
const BUTTON_LENGTH: f32 = 18.;
const MIN_THUMB_LENGTH: f32 = 17.;
const ARROW_SIDE: f32 = 9.;
const PRESSED_ARROW_SIDE: f32 = 7.;
const THIN_PROPORTION: f32 = 2. / 3.;

const DIMGRAY_HOVERED: Color32 = Color32::from_gray(0x6a);
const AUTO_TRACK: Color32 = Color32::from_gray(0x2c);
const AUTO_THUMB: Color32 = Color32::from_gray(0x9f);
const AUTO_HOVERED: Color32 = Color32::from_gray(0xd1);

#[derive(Clone, Debug)]
pub(crate) struct ScrollbarStyle {
	pub track: Color32,
	pub thumb: Color32,
	pub proportion: f32,
	pub track_thickness: f32,
	pub thumb_thickness: f32,
	pub button_length: f32,
	pub min_thumb_length: f32,
	pub arrow_side: f32,
}

impl WidgetStyle for ScrollbarStyle {}

impl ScrollbarStyle {
	fn thickness(&self) -> f32 {
		self.track_thickness * self.proportion
	}
}

pub(crate) fn style(args: &StyleArgs<'_>) -> ScrollbarStyle {
	css(|class| args.classes.has_class(class), args.state)
}

fn css(has: impl Fn(&str) -> bool, state: WidgetState) -> ScrollbarStyle {
	let lit = matches!(state, WidgetState::Hovered | WidgetState::Active);
	let (track, thumb) = if has(DIMGRAY) {
		(Color32::TRANSPARENT, if lit { DIMGRAY_HOVERED } else { COLOR_4_DIMGRAY })
	} else {
		(AUTO_TRACK, if lit { AUTO_HOVERED } else { AUTO_THUMB })
	};
	ScrollbarStyle {
		track,
		thumb,
		proportion: if has(THIN) { THIN_PROPORTION } else { 1. },
		track_thickness: TRACK_THICKNESS,
		thumb_thickness: THUMB_THICKNESS,
		button_length: BUTTON_LENGTH,
		min_thumb_length: MIN_THUMB_LENGTH,
		arrow_side: if state == WidgetState::Active { PRESSED_ARROW_SIDE } else { ARROW_SIDE },
	}
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
	Back,
	Forward,
	BackTrack,
	ForwardTrack,
	Thumb,
}

#[derive(Clone, Copy)]
enum Press {
	Stepping { part: Part, next_at: f64 },
	Thumb { grab: f32 },
}

#[derive(Clone, Copy)]
pub(crate) struct Scrollbar {
	look: Look,
	axis: usize,
	rect: Rect,
	content: f32,
	offset: f32,
	max: f32,
}

struct Parts {
	pixels_per_point: f32,
	bar: Rect,
	back: Rect,
	forward: Rect,
	track: Rect,
	thumb: Rect,
	thumb_thickness: f32,
}

impl Parts {
	fn points(&self, pixels: Rect) -> Rect {
		pixels / self.pixels_per_point
	}

	fn part_at(&self, axis: usize, position: Pos2) -> Option<Part> {
		let position = (position.to_vec2() * self.pixels_per_point).to_pos2();
		let along = position[axis];
		self.bar.contains(position).then(|| {
			if along < self.back.max[axis] {
				Part::Back
			} else if along >= self.forward.min[axis] {
				Part::Forward
			} else if along < self.thumb.min[axis] {
				Part::BackTrack
			} else if along >= self.thumb.max[axis] {
				Part::ForwardTrack
			} else {
				Part::Thumb
			}
		})
	}
}

impl Scrollbar {
	pub(crate) fn vertical(look: Look, area: Rect, content: f32, offset: f32) -> Option<Self> {
		Self::new(look, 1, area, content, offset)
	}

	fn new(look: Look, axis: usize, rect: Rect, content: f32, offset: f32) -> Option<Self> {
		let max = content - rect.size()[axis];
		(max > 0.).then(|| Self {
			look,
			axis,
			rect,
			content,
			offset: offset.clamp(0., max),
			max,
		})
	}

	fn themed(&self, ui: &Ui, state: WidgetState) -> ScrollbarStyle {
		self.look.themed(ui, state)
	}

	fn parts(&self, style: &ScrollbarStyle, pixels_per_point: f32) -> Parts {
		let (axis, scale) = (self.axis, pixels_per_point);
		let proportion = style.proportion;
		let scaled = |length: f32| (length * proportion * scale).round();
		let span = |along: Rangef, across: Rangef| axis_rect(axis, along, across);

		let thickness = scaled(style.track_thickness);
		let across_end = (self.rect.max[1 - axis] * scale).round();
		let across = Rangef::new(across_end - thickness, across_end);
		let along = Rangef::new((self.rect.min[axis] * scale).round(), (self.rect.max[axis] * scale).round());
		let length = along.span();

		let button = scaled(style.button_length).min((length / 2.).floor());
		let track = Rangef::new(along.min + button, along.max - button);

		let total = (self.content * scale).round();
		let min_thumb = (style.min_thumb_length * proportion * scale).trunc();
		let thumb_length = (length / total * track.span()).round().max(min_thumb).min(track.span());
		let (scrollable, travel) = (total - length, track.span() - thumb_length);
		let position = if scrollable > 0. { (self.offset * scale / scrollable * travel).trunc().min(travel) } else { 0. };
		let thumb = Rangef::new(track.min + position, track.min + position + thumb_length);

		let thumb_thickness = scaled(style.thumb_thickness);
		let thumb_thickness = thumb_thickness - (thickness - thumb_thickness) % 2.;

		Parts {
			pixels_per_point,
			bar: span(along, across),
			back: span(Rangef::new(along.min, track.min), across),
			forward: span(Rangef::new(track.max, along.max), across),
			track: span(track, across),
			thumb: span(thumb, across),
			thumb_thickness,
		}
	}

	fn step(&self, part: Part) -> f32 {
		let page = page_length(self.rect.size()[self.axis]);
		match part {
			Part::Back => -LINE,
			Part::Forward => LINE,
			Part::BackTrack => -page,
			Part::ForwardTrack => page,
			Part::Thumb => 0.,
		}
	}

	pub(crate) fn interact(&self, ui: &Ui, id: Id, offset: &mut f32) {
		let axis = self.axis;
		let parts = self.parts(&self.themed(ui, WidgetState::Inactive), ui.pixels_per_point());
		let (track, thumb) = (parts.points(parts.track), parts.points(parts.thumb));
		let response = ui.interact(parts.points(parts.bar), id, Sense::click_and_drag());
		let (time, pressed) = ui.input(|input| (input.time, input.pointer.primary_pressed()));
		let mut press = ui.data(|data| data.get_temp::<Press>(id)).filter(|_| response.is_pointer_button_down_on());
		let travel = track.size()[axis] - thumb.size()[axis];

		if let Some(pointer) = response.interact_pointer_pos() {
			if pressed && let Some(part) = parts.part_at(axis, pointer) {
				press = Some(match part {
					Part::Thumb => Press::Thumb {
						grab: pointer[axis] - track.min[axis] - travel * self.offset / self.max,
					},
					part => {
						*offset += self.step(part);
						Press::Stepping { part, next_at: time + REPEAT_DELAY }
					}
				});
			}
			match &mut press {
				Some(Press::Thumb { grab }) => {
					if travel > 0. {
						*offset = (pointer[axis] - *grab - track.min[axis]) / travel * self.max;
					}
				}
				Some(Press::Stepping { part, next_at }) => {
					if time >= *next_at {
						if parts.part_at(axis, pointer) == Some(*part) {
							*offset += self.step(*part);
						}
						*next_at = time + REPEAT_INTERVAL;
					}
					ui.ctx().request_repaint_after_secs(REPEAT_INTERVAL as f32);
				}
				None => {}
			}
		}

		*offset = offset.clamp(0., self.max);
		ui.data_mut(|data| match press {
			Some(press) => {
				data.insert_temp(id, press);
			}
			None => data.remove::<Press>(id),
		});
	}

	pub(crate) fn paint(&self, ui: &Ui, id: Id) {
		let rest = self.themed(ui, WidgetState::Inactive);
		let parts = self.parts(&rest, ui.pixels_per_point());
		let response = ui.ctx().read_response(id);
		let pointer = response.as_ref().and_then(Response::hover_pos);
		let held = response.filter(Response::is_pointer_button_down_on).and_then(|_| ui.data(|data| data.get_temp::<Press>(id)));
		let over = |pixels: Rect| pointer.is_some_and(|pointer| parts.points(pixels).contains(pointer));
		let painter = ui.painter();
		let (axis, across) = (self.axis, 1 - self.axis);

		painter.rect_filled(parts.points(parts.bar), 0, rest.track);

		let mut thumb = parts.thumb;
		let inset = (thumb.size()[across] - parts.thumb_thickness) / 2.;
		thumb.min[across] += inset;
		thumb.max[across] -= inset;
		let thumb = parts.points(thumb);
		if thumb.is_positive() {
			let mut pill = Vec::new();
			path::rounded_rectangle(&mut pill, RoundedRect::new(thumb, CornerRadiusF32::same(thumb.size()[across] / 2.)));
			let state = if matches!(held, Some(Press::Thumb { .. })) {
				WidgetState::Active
			} else if over(parts.thumb) {
				WidgetState::Hovered
			} else {
				WidgetState::Inactive
			};
			painter.add(Shape::convex_polygon(pill, self.themed(ui, state).thumb, Stroke::NONE));
		}

		let mut arrows = Mesh::default();
		for (part, button) in [(Part::Back, parts.back), (Part::Forward, parts.forward)] {
			let enabled = if part == Part::Back { self.offset > 0. } else { self.offset < self.max };
			let lit = enabled && over(button);
			let pressed = lit && matches!(held, Some(Press::Stepping { part: held, .. }) if held == part);
			let state = if pressed {
				WidgetState::Active
			} else if lit {
				WidgetState::Hovered
			} else {
				WidgetState::Inactive
			};
			let style = self.themed(ui, state);
			let triangle = arrow(button, axis, part == Part::Forward, &style);
			for row in fill_triangle(triangle) {
				arrows.add_colored_rect(parts.points(row), style.thumb);
			}
		}
		painter.add(Shape::mesh(arrows));
	}
}

fn page_length(view: f32) -> f32 {
	(view * PAGE_FRACTION).floor().max(view - PAGE_OVERLAP)
}

fn axis_rect(axis: usize, along: Rangef, across: Rangef) -> Rect {
	if axis == 0 { Rect::from_x_y_ranges(along, across) } else { Rect::from_x_y_ranges(across, along) }
}

fn arrow(button: Rect, axis: usize, forward: bool, style: &ScrollbarStyle) -> [Pos2; 3] {
	let across = 1 - axis;
	let size = button.size();
	let scale = size.max_elem() / style.button_length;
	let side = (style.arrow_side * scale).ceil();
	let side = Vec2::splat(side + (size.min_elem() - side) % 2.).min(size);
	let mut min = (button.min + (size - side) / 2.).floor();
	min[axis] += if forward { 1. } else { -1. } * scale.round();

	let altitude = (side[axis].round() / 2.).trunc() + 1.;
	let (base, tip) = if axis == 1 {
		let base = min[axis] + side[axis] - (altitude / 2.).trunc() + 1.;
		(base, base - altitude)
	} else {
		let base = min[axis] + (altitude / 2.).trunc();
		(base, base + altitude)
	};
	let center = min[axis] + side[axis] / 2.;
	let mirrored = (axis == 1) == forward;
	let (base, tip) = if mirrored { (2. * center - base, 2. * center - tip) } else { (base, tip) };

	let corner = |along: f32, across_at: f32| {
		let mut corner = Pos2::ZERO;
		corner[axis] = along;
		corner[across] = across_at;
		corner
	};
	[corner(base, min[across]), corner(base, min[across] + side[across]), corner(tip, min[across] + side[across] / 2.)]
}

fn fill_triangle(corners: [Pos2; 3]) -> Vec<Rect> {
	let edges = [(corners[0], corners[1]), (corners[1], corners[2]), (corners[2], corners[0])];
	let round = |coordinate: f32| (coordinate + 0.5).floor();
	let top = corners.iter().map(|corner| corner.y).fold(f32::INFINITY, f32::min);
	let bottom = corners.iter().map(|corner| corner.y).fold(f32::NEG_INFINITY, f32::max);

	let mut rows = Vec::new();
	let mut y = round(top);
	while y < round(bottom) {
		let center = y + 0.5;
		let crossings = edges
			.iter()
			.filter(|(a, b)| a.y.min(b.y) <= center && center < a.y.max(b.y))
			.map(|(a, b)| a.x + (center - a.y) / (b.y - a.y) * (b.x - a.x));
		let (left, right) = crossings.fold((f32::INFINITY, f32::NEG_INFINITY), |(left, right), x| (left.min(x), right.max(x)));
		if round(left) < round(right) {
			rows.push(Rect::from_min_max(pos2(round(left), y), pos2(round(right), y + 1.)));
		}
		y += 1.;
	}
	rows
}

#[derive(Clone, Copy)]
struct Shown {
	client: Rect,
	content: Vec2,
	offset: Vec2,
}

impl Shown {
	fn bar(&self, look: Look, thickness: f32, axes: Vec2b, axis: usize) -> Option<Scrollbar> {
		if !axes[axis] {
			return None;
		}
		let client = self.client;
		let rect = if axis == 0 {
			Rect::from_min_max(client.left_bottom(), client.max + vec2(0., thickness))
		} else {
			Rect::from_min_max(client.right_top(), client.max + vec2(thickness, 0.))
		};
		let mut bar = Scrollbar::new(look, axis, rect, self.content[axis], self.offset[axis])?;
		if axis == 1 {
			bar.rect.max.y -= look.clear_below;
		}
		Some(bar)
	}

	/// The offset that a browser scrolls to from the given one by a key, if the key scrolls.
	fn scrolled_by_key(&self, offset: Vec2, key: Key, modifiers: Modifiers) -> Option<Vec2> {
		let page = page_length(self.client.height());
		let distance = match key {
			Key::Space if modifiers.shift_only() => vec2(0., -page),
			_ if modifiers.any() => return None,
			Key::Space | Key::PageDown => vec2(0., page),
			Key::PageUp => vec2(0., -page),
			Key::ArrowUp => vec2(0., -LINE),
			Key::ArrowDown => vec2(0., LINE),
			Key::ArrowLeft => vec2(-LINE, 0.),
			Key::ArrowRight => vec2(LINE, 0.),
			Key::Home => vec2(0., f32::NEG_INFINITY),
			Key::End => vec2(0., f32::INFINITY),
			_ => return None,
		};
		let max = (self.content - self.client.size()).max(Vec2::ZERO);
		Some((offset + distance).clamp(Vec2::ZERO, max))
	}
}

/// The offset that keys scroll the area to, which they do once it's pressed and while nothing has the focus.
pub(crate) fn scrolled_by_keys(ui: &Ui, id: Id) -> Option<Vec2> {
	let shown: Shown = take_state(ui, id)?;
	keep_state(ui, id, shown);

	let pressed_id = id.with("pressed");
	let mut pressed: bool = take_state(ui, pressed_id).unwrap_or_default();
	let press = ui.input(|input| if input.pointer.primary_pressed() { input.pointer.interact_pos() } else { None });
	if let Some(position) = press {
		pressed = shown.client.contains(position);
	}
	keep_state(ui, pressed_id, pressed);

	if !pressed || ui.memory(|memory| memory.focused().is_some()) {
		return None;
	}

	let mut scrolled = None;
	ui.input_mut(|input| {
		input.events.retain(|event| {
			let Event::Key { key, pressed: true, modifiers, .. } = event else { return true };
			let offset = shown.scrolled_by_key(scrolled.unwrap_or(shown.offset), *key, *modifiers);
			scrolled = offset.or(scrolled);
			offset.is_none()
		})
	});
	if scrolled.is_some() {
		scroll_latch::stop_coasting(ui, id);
	}
	scrolled
}

pub(crate) fn show_area<R>(ui: &mut Ui, id: Id, look: Look, axes: impl Into<Vec2b>, area: impl FnOnce(ScrollArea) -> ScrollArea, add_contents: impl FnOnce(&mut Ui) -> R) -> ScrollAreaOutput<R> {
	let axes = axes.into();
	let bar_id = |axis: usize| id.with(("scrollbar", axis));
	let style: ScrollbarStyle = theme::style(ui, &look.classes(), WidgetState::Inactive);
	let thickness = style.thickness();
	let last: Option<Shown> = take_state(ui, id);
	let locked = scroll_latch::locked_to(ui, id);

	let fresh = ScrollArea::new(axes);
	let mut area = area(if last.is_none() { fresh.scroll_offset(Vec2::ZERO) } else { fresh })
		.id_salt(id)
		.scroll_bar_visibility(ScrollBarVisibility::VisibleWhenNeeded)
		.scroll_source(ScrollSource {
			scroll_bar: false,
			mouse_wheel: locked.is_none(),
			..Default::default()
		});
	if let Some(last) = last {
		// This goes on wherever the pointer is, while the scroll area itself only scrolls under it
		let coasted = if locked == Some(true) { scroll_latch::scroll_delta(ui, id, false) } else { Vec2::ZERO };

		for axis in 0..2 {
			let Some(bar) = last.bar(look, thickness, axes, axis) else { continue };
			let max_offset = (last.content[axis] - last.client.size()[axis]).max(0.);
			let mut offset = (last.offset[axis] - coasted[axis]).clamp(0., max_offset);
			bar.interact(ui, bar_id(axis), &mut offset);
			if offset != last.offset[axis] {
				area = if axis == 0 { area.horizontal_scroll_offset(offset) } else { area.vertical_scroll_offset(offset) };
			}
		}
	}

	let own = std::mem::replace(
		&mut ui.spacing_mut().scroll,
		ScrollStyle {
			floating_allocated_width: thickness,
			dormant_background_opacity: 0.,
			active_background_opacity: 0.,
			interact_background_opacity: 0.,
			dormant_handle_opacity: 0.,
			active_handle_opacity: 0.,
			interact_handle_opacity: 0.,
			fade: ScrollFadeStyle { strength: 0., size: 0. },
			..ScrollStyle::floating()
		},
	);
	let wheel = |ui: &Ui| ui.input(|input| input.smooth_scroll_delta());
	let wheel_before = wheel(ui);
	let output = area.show(ui, add_contents);
	if wheel(ui) != wheel_before {
		scroll_latch::claim(ui, id);
	}
	ui.spacing_mut().scroll = own;

	let shown = Shown {
		client: output.inner_rect,
		content: output.content_size,
		offset: output.state.clamped_offset(),
	};
	let mut painted = [false; 2];
	for (axis, painted) in painted.iter_mut().enumerate() {
		if last.is_some_and(|last| last.bar(look, thickness, axes, axis).is_some())
			&& let Some(bar) = shown.bar(look, thickness, axes, axis)
		{
			bar.paint(ui, bar_id(axis));
			*painted = true;
		}
	}
	if painted == [true; 2] {
		ui.painter().rect_filled(Rect::from_min_size(shown.client.max, Vec2::splat(thickness)), 0, style.track);
	}
	if last.is_none() {
		ui.ctx().request_repaint();
	}
	keep_state(ui, id, shown);
	output
}

pub(crate) fn scroll_sideways(ui: &Ui, rect: Rect, content_width: f32, offset: &mut f32) {
	let id = ui.scope_id().with(("scroll-sideways", rect.min.x.to_bits(), rect.min.y.to_bits()));
	let wheel = scroll_latch::scroll_delta(ui, id, ui.rect_contains_pointer(rect));
	*offset -= wheel.y + wheel.x;

	let revealed = editor::last_frame(ui.ctx(), |last| last.revealed);
	if let Some(revealed) = revealed.filter(|revealed| revealed.layer == ui.layer_id() && rect.contains(revealed.view.center())) {
		*offset += revealed.sideways_distance();
	}

	*offset = offset.clamp(0., (content_width - rect.width()).max(0.));
}

/// What was asked to be scrolled into view, and the view it was drawn in.
#[derive(Clone, Copy)]
pub(crate) struct Revealed {
	layer: LayerId,
	view: Rect,
	rect: Rect,
}

impl Revealed {
	fn sideways_distance(&self) -> f32 {
		if self.rect.min.x < self.view.min.x {
			self.rect.min.x - self.view.min.x
		} else {
			(self.rect.max.x - self.view.max.x).max(0.)
		}
	}
}

/// Scrolls what surrounds the rectangle by the next frame so it's in view.
pub(crate) fn reveal(ui: &Ui, rect: Rect) {
	let view = ui.clip_rect();
	if view.contains_rect(rect) {
		return;
	}

	let rect = Rect::from_x_y_ranges(range_to_reveal(rect.x_range(), view.x_range()), range_to_reveal(rect.y_range(), view.y_range()));
	ui.scroll_to_rect_animation(rect, None, ScrollAnimation::none());

	// The bars that scroll sideways aren't scroll areas of egui's
	let layer = ui.layer_id();
	editor::frame(ui.ctx(), |frame| frame.revealed = Some(Revealed { layer, view, rect }));
	ui.ctx().request_repaint();
}

/// Browsers center what was wholly out of view, and otherwise scroll no farther than they need to.
fn range_to_reveal(range: Rangef, view: Rangef) -> Rangef {
	let out_of_view = range.max <= view.min || view.max <= range.min;
	if out_of_view { Rangef::point(range.center()).expand(view.span() / 2.) } else { range }
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Context, MouseWheelSource, MouseWheelUnit, PointerButton, RawInput, TouchPhase, UiBuilder};

	const AREA: Rect = Rect::from_min_max(pos2(20., 20.), pos2(140., 320.));
	const CONTENT: f32 = 656.;

	impl Look {
		fn css(self, state: WidgetState) -> ScrollbarStyle {
			let classes = self.classes();
			css(|class| classes.has_class(class), state)
		}
	}

	#[test]
	fn the_thumb_is_as_long_and_as_far_along_as_chromium_draws_it() {
		let thumb = |look: Look, content: f32, offset: f32| {
			let thumb = Scrollbar::vertical(look, AREA, content, offset).unwrap().parts(&look.css(WidgetState::Inactive), 1.).thumb;
			(thumb.min.y, thumb.height())
		};
		assert_eq!(thumb(Look::SCROLLABLE, CONTENT, 100.), (74., 126.));
		assert_eq!(thumb(Look::default(), CONTENT, 100.), (78., 121.));
		assert_eq!(thumb(Look::SCROLLABLE, CONTENT, 40.), (48., 126.), "a fraction of a pixel along");
		assert_eq!(thumb(Look::default(), CONTENT, 178.), (109., 121.), "half a pixel along");
		assert_eq!(thumb(Look::SCROLLABLE, 40_000., 0.), (32., 11.), "at its shortest");
		assert_eq!(thumb(Look::default(), 40_000., 0.), (38., 17.), "at its shortest");
		assert!(Scrollbar::vertical(Look::SCROLLABLE, AREA, AREA.height(), 0.).is_none(), "with nothing to scroll");
	}

	fn arrow_rows(look: Look, scale: f32, forward: bool, state: WidgetState) -> Vec<(f32, f32, f32)> {
		let style = look.css(state);
		let parts = Scrollbar::vertical(look, AREA, CONTENT, 0.).unwrap().parts(&style, scale);
		let button = if forward { parts.forward } else { parts.back };
		fill_triangle(arrow(button, 1, forward, &style)).iter().map(|row| (row.min.y, row.min.x, row.width())).collect()
	}

	fn rows(top: f32, left: f32, width: f32, step: f32, count: usize) -> Vec<(f32, f32, f32)> {
		(0..count).map(|row| row as f32).map(|row| (top + row, left - step * row, width + 2. * step * row)).collect()
	}

	#[test]
	fn the_arrows_are_where_chromium_draws_them() {
		assert_eq!(arrow_rows(Look::default(), 1., false, WidgetState::Inactive), rows(26., 132., 1., 1., 5));
		assert_eq!(arrow_rows(Look::default(), 1., true, WidgetState::Inactive), rows(308., 128., 9., -1., 5));
		assert_eq!(arrow_rows(Look::default(), 1., false, WidgetState::Active), rows(26., 132., 1., 1., 4), "pressed");
		assert_eq!(arrow_rows(Look::SCROLLABLE, 1., false, WidgetState::Inactive), rows(24., 134., 2., 1., 3));
		assert_eq!(arrow_rows(Look::SCROLLABLE, 1., true, WidgetState::Inactive), rows(313., 132., 6., -1., 3));
	}

	#[test]
	fn at_higher_scales_the_bar_is_laid_out_in_device_pixels_as_chromium_does() {
		let style = Look::default().css(WidgetState::Inactive);
		let parts = Scrollbar::vertical(Look::default(), AREA, CONTENT, 0.).unwrap().parts(&style, 1.5);
		assert_eq!(parts.bar.x_range(), Rangef::new(187., 210.), "22.5px rounded");
		assert_eq!(parts.thumb_thickness, 13., "13.5px rounded, less one to be as far from both sides");
		assert_eq!(arrow_rows(Look::default(), 1.5, false, WidgetState::Inactive), rows(38., 198., 1., 1., 8));
		assert_eq!(arrow_rows(Look::default(), 1.5, true, WidgetState::Inactive), rows(464., 191., 15., -1., 8));

		let parts = Scrollbar::vertical(Look::default(), AREA, CONTENT, 0.).unwrap().parts(&style, 2.);
		assert_eq!(parts.bar.x_range(), Rangef::new(250., 280.));
		assert_eq!(parts.thumb_thickness, 18.);
		assert_eq!(arrow_rows(Look::default(), 2., false, WidgetState::Inactive), rows(52., 264., 2., 1., 9));
		assert_eq!(arrow_rows(Look::default(), 2., true, WidgetState::Inactive), rows(619., 256., 18., -1., 9));
	}

	#[test]
	fn a_part_lights_up_under_the_pointer_or_held_and_only_a_held_arrow_shrinks() {
		for (look, thumb, lit) in [(Look::SCROLLABLE, COLOR_4_DIMGRAY, DIMGRAY_HOVERED), (Look::default(), AUTO_THUMB, AUTO_HOVERED)] {
			assert_eq!(look.css(WidgetState::Inactive).thumb, thumb);
			assert_eq!(look.css(WidgetState::Hovered).thumb, lit);
			assert_eq!(look.css(WidgetState::Active).thumb, lit);
			assert_eq!(look.css(WidgetState::Hovered).arrow_side, ARROW_SIDE);
			assert_eq!(look.css(WidgetState::Active).arrow_side, PRESSED_ARROW_SIDE);
		}
		let ctx = Context::default();
		theme::register(&ctx);
		let mut thickness = (0., 0.);
		ctx.run_ui(RawInput::default(), |ui| thickness = (Look::SCROLLABLE.thickness(ui), Look::default().thickness(ui)))
			.drop_without_applying_deltas();
		assert_eq!(thickness, (10., 15.));
	}

	struct Pointer {
		ctx: Context,
		offset: f32,
		pressed: bool,
	}

	impl Pointer {
		fn new() -> Self {
			let mut pointer = Self {
				ctx: Context::default(),
				offset: 0.,
				pressed: false,
			};
			theme::register(&pointer.ctx);
			pointer.pass(pos2(400., 400.), false, 0.);
			pointer
		}

		fn pass(&mut self, position: Pos2, pressed: bool, time: f64) -> f32 {
			let mut events = vec![Event::PointerMoved(position)];
			if pressed != self.pressed {
				events.push(Event::PointerButton {
					pos: position,
					button: PointerButton::Primary,
					pressed,
					modifiers: Default::default(),
				});
			}
			self.pressed = pressed;
			let (ctx, offset) = (&self.ctx, &mut self.offset);
			let input = RawInput {
				events,
				time: Some(time),
				..Default::default()
			};
			ctx.run_ui(input, |ui| {
				if let Some(bar) = Scrollbar::vertical(Look::SCROLLABLE, AREA, CONTENT, *offset) {
					bar.interact(ui, Id::unique("scrollbar"), offset);
				}
			})
			.drop_without_applying_deltas();
			self.offset
		}
	}

	#[test]
	fn a_held_arrow_steps_by_a_line_again_after_a_delay_while_the_pointer_stays_on_it() {
		let down = pos2(135., 317.);
		let mut pointer = Pointer::new();
		assert_eq!(pointer.pass(down, true, 1.), LINE);
		assert_eq!(pointer.pass(down, true, 1.2), LINE, "before the delay");
		assert_eq!(pointer.pass(down, true, 1.26), 2. * LINE);
		assert_eq!(pointer.pass(down, true, 1.32), 3. * LINE);
		assert_eq!(pointer.pass(pos2(60., 317.), true, 1.38), 3. * LINE, "off the arrow");
		assert_eq!(pointer.pass(down, true, 1.44), 4. * LINE, "back on it");
		assert_eq!(pointer.pass(down, false, 1.5), 4. * LINE, "released");
		assert_eq!(pointer.pass(down, false, 1.56), 4. * LINE);
	}

	#[test]
	fn a_held_press_on_the_track_pages_until_the_thumb_reaches_the_pointer() {
		let below = pos2(135., 220.);
		let mut pointer = Pointer::new();
		assert_eq!(pointer.pass(below, true, 1.), 262.);
		assert_eq!(pointer.pass(below, true, 1.26), 262.);
		assert_eq!(pointer.pass(below, true, 1.32), 262.);
	}

	#[test]
	fn the_dragged_thumb_follows_the_pointer_to_the_end() {
		let mut pointer = Pointer::new();
		pointer.pass(pos2(135., 40.), true, 1.);
		assert_eq!(pointer.pass(pos2(135., 40. + (280. - 130.) / 2.), true, 1.1), (CONTENT - AREA.height()) / 2.);
		assert_eq!(pointer.pass(pos2(135., 900.), true, 1.2), CONTENT - AREA.height());
	}

	#[test]
	fn pressing_the_thumb_drawn_half_a_pixel_back_leaves_the_offset_where_it_was() {
		let mut pointer = Pointer::new();
		pointer.offset = 89.;
		assert_eq!(pointer.pass(pos2(135., 100.), true, 1.), 89.);
	}

	#[test]
	fn only_what_is_wholly_out_of_view_is_centered() {
		let view = Rangef::new(100., 200.);
		assert_eq!(range_to_reveal(Rangef::new(190., 214.), view), Rangef::new(190., 214.), "partly in view");
		assert_eq!(range_to_reveal(Rangef::new(300., 324.), view), Rangef::new(262., 362.), "after the view");
		assert_eq!(range_to_reveal(Rangef::new(20., 44.), view), Rangef::new(-18., 82.), "before the view");
	}

	#[test]
	fn a_scroll_area_scrolls_to_what_is_revealed_in_it() {
		let ctx = Context::default();
		theme::register(&ctx);
		let pass = |top: Option<f32>| {
			let mut offset = 0.;
			ctx.run_ui(RawInput::default(), |ui| {
				let mut view = ui.new_child(UiBuilder::new().max_rect(AREA));
				view.shrink_clip_rect(AREA);
				view.spacing_mut().item_spacing = Vec2::ZERO;
				let output = show_area(
					&mut view,
					Id::unique("area"),
					Look::SCROLLABLE,
					[false, true],
					|area| area.auto_shrink(false),
					|ui| {
						let origin = ui.cursor().min;
						ui.allocate_exact_size(vec2(50., CONTENT), Sense::hover());
						if let Some(top) = top {
							reveal(ui, Rect::from_min_size(origin + vec2(0., top), vec2(50., 24.)));
						}
					},
				);
				offset = output.state.clamped_offset().y;
			})
			.drop_without_applying_deltas();
			offset
		};

		pass(None);
		pass(Some(100.));
		assert_eq!(pass(None), 0., "already in view");
		pass(Some(400.));
		assert_eq!(pass(None), 412. - AREA.height() / 2.);
	}

	#[test]
	fn keys_scroll_an_area_once_it_is_pressed() {
		let ctx = Context::default();
		theme::register(&ctx);
		let pass = |events: Vec<Event>| {
			let mut offset = 0.;
			ctx.run_ui(RawInput { events, ..Default::default() }, |ui| {
				let id = Id::unique("area");
				let mut view = ui.new_child(UiBuilder::new().max_rect(AREA));
				let scrolled = scrolled_by_keys(&view, id);
				let area = |area: ScrollArea| {
					let area = area.auto_shrink(false);
					match scrolled {
						Some(offset) => area.scroll_offset(offset),
						None => area,
					}
				};
				let output = show_area(&mut view, id, Look::SCROLLABLE, [false, true], area, |ui| {
					ui.allocate_exact_size(vec2(50., CONTENT), Sense::hover());
				});
				offset = output.state.clamped_offset().y;
			})
			.drop_without_applying_deltas();
			offset
		};
		let click = |position: Pos2| {
			for pressed in [true, false] {
				let button = Event::PointerButton {
					pos: position,
					button: PointerButton::Primary,
					pressed,
					modifiers: Modifiers::NONE,
				};
				pass(vec![Event::PointerMoved(position), button]);
			}
		};
		let press_key = |key: Key, modifiers: Modifiers| {
			pass(vec![Event::Key {
				key,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers,
			}])
		};

		pass(Vec::new());
		assert_eq!(press_key(Key::PageDown, Modifiers::NONE), 0., "before it's pressed");

		click(pos2(60., 100.));
		assert_eq!(press_key(Key::PageDown, Modifiers::NONE), 262.);
		assert_eq!(press_key(Key::ArrowUp, Modifiers::NONE), 262. - LINE);
		assert_eq!(press_key(Key::ArrowUp, Modifiers::SHIFT), 262. - LINE, "extending the selection");
		assert_eq!(press_key(Key::End, Modifiers::NONE), CONTENT - AREA.height());
		assert_eq!(press_key(Key::Space, Modifiers::SHIFT), CONTENT - AREA.height() - 262.);
		assert_eq!(press_key(Key::Home, Modifiers::NONE), 0.);

		editor::frame(&ctx, |frame| frame.scroll_latch.scrolled(false, false));
		scroll_latch::claim(&ctx, Id::unique("area"));
		editor::frame(&ctx, |frame| frame.scroll_latch.scrolled(true, false));
		let coasting_up = Event::MouseWheel {
			unit: MouseWheelUnit::Point,
			delta: vec2(0., 50.),
			phase: TouchPhase::Move,
			modifiers: Modifiers::NONE,
			source: MouseWheelSource::Unknown,
		};
		let end = Event::Key {
			key: Key::End,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: Modifiers::NONE,
		};
		assert_eq!(pass(vec![coasting_up.clone(), end]), CONTENT - AREA.height(), "during a coasting scroll");
		assert_eq!(pass(vec![coasting_up]), CONTENT - AREA.height(), "which it ends");
		assert_eq!(press_key(Key::Home, Modifiers::NONE), 0.);

		click(pos2(400., 400.));
		assert_eq!(press_key(Key::PageDown, Modifiers::NONE), 0., "after pressing elsewhere");
	}

	#[test]
	fn a_bar_scrolls_sideways_to_what_is_revealed_in_it() {
		const BAR: Rect = Rect::from_min_max(pos2(20., 20.), pos2(220., 52.));
		let ctx = Context::default();
		let mut offset = 0.;
		let mut pass = |left: Option<f32>, bar: Rect| {
			ctx.run_ui(RawInput::default(), |ui| {
				scroll_sideways(ui, BAR, 1000., &mut offset);
				let mut view = ui.new_child(UiBuilder::new().max_rect(bar));
				view.shrink_clip_rect(bar);
				if let Some(left) = left {
					reveal(&view, Rect::from_min_size(bar.min + vec2(left - offset, 4.), vec2(80., 24.)));
				}
			})
			.drop_without_applying_deltas();
			offset
		};

		pass(Some(600.), BAR.translate(vec2(0., 100.)));
		assert_eq!(pass(None, BAR), 0., "revealed in another bar");
		pass(Some(600.), BAR);
		assert_eq!(pass(None, BAR), 540.);
		assert_eq!(pass(None, BAR), 540., "only once");
		pass(Some(500.), BAR);
		assert_eq!(pass(None, BAR), 500., "partly in view");
	}
}
