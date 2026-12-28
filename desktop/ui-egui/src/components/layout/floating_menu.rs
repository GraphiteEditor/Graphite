use crate::components::editor::{self, keep_state, take_state};
use crate::stores::dropdown_menus::{self, Spawner};
use crate::theme::{self, *};
use crate::utility_functions::menu_approach::{self, APPROACH_MOVES};
use egui::class::{Classes, HasClasses};
use egui::emath::GUI_ROUNDING;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Area, Color32, Context, Event, Frame, Id, Key, LayerId, Modifiers, Order, Painter, Plugin, PointerButton, Pos2, Rect, Shadow, Shape, Stroke, Ui, UiBuilder, Vec2, pos2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;

const PADDING: f32 = 8.;
const BORDER_WIDTH: f32 = 1.;
const CORNER_RADIUS: u8 = 4;
const WINDOW_EDGE_MARGIN: f32 = 6.;
const MARGIN_LEFT: f32 = -1.;
const POINTER_STRAY_DISTANCE: f32 = 100.;
const TAIL_LENGTH: f32 = 8.;
const TAIL_HALF_WIDTH: f32 = 6.;
const TAIL_MARGIN: f32 = 2.;

const POPOVER: &str = "popover";
const TOOLTIP: &str = "tooltip";
const DROPDOWN: &str = "dropdown";
const DIALOG: &str = "dialog";
const NO_TAIL: &str = "no-tail";
const TOP: &str = "top";
const BOTTOM: &str = "bottom";
const LEFT: &str = "left";
const RIGHT: &str = "right";
const TOP_LEFT: &str = "topleft";
const TOP_RIGHT: &str = "topright";
const BOTTOM_LEFT: &str = "bottomleft";
const BOTTOM_RIGHT: &str = "bottomright";
const CENTER: &str = "center";

#[derive(Clone, Debug)]
pub(crate) struct FloatingMenuStyle {
	pub frame: Frame,
	pub tail: Option<TailStyle>,
}

impl WidgetStyle for FloatingMenuStyle {}

#[derive(Clone, Debug)]
pub(crate) struct TailStyle {
	pub tip_to_base: Vec2,
	pub half_base: Vec2,
	pub fill_inset: Vec2,
	pub border: Color32,
	pub fill: Color32,
}

pub(crate) fn style(args: &StyleArgs<'_>) -> FloatingMenuStyle {
	let frame = frame();
	let tail = tail_axes(|class| args.classes.has_class(class)).map(|(along, across)| TailStyle {
		tip_to_base: along * TAIL_LENGTH,
		half_base: across * TAIL_HALF_WIDTH,
		fill_inset: along * TAIL_MARGIN,
		border: frame.stroke.color,
		fill: frame.fill,
	});
	FloatingMenuStyle { frame, tail }
}

fn tail_axes(has: impl Fn(&str) -> bool) -> Option<(Vec2, Vec2)> {
	if !has(POPOVER) || has(NO_TAIL) {
		None
	} else if has(BOTTOM) || has(BOTTOM_LEFT) || has(BOTTOM_RIGHT) {
		Some((Vec2::DOWN, Vec2::RIGHT))
	} else if has(TOP) || has(TOP_LEFT) || has(TOP_RIGHT) {
		Some((Vec2::UP, Vec2::RIGHT))
	} else if has(RIGHT) {
		Some((Vec2::RIGHT, Vec2::DOWN))
	} else if has(LEFT) {
		Some((Vec2::LEFT, Vec2::DOWN))
	} else {
		None
	}
}

fn type_class(menu_type: MenuType) -> &'static str {
	match menu_type {
		MenuType::Popover => POPOVER,
		MenuType::Tooltip => TOOLTIP,
		MenuType::Dropdown => DROPDOWN,
		MenuType::Dialog => DIALOG,
	}
}

fn direction_class(direction: &MenuDirection) -> &'static str {
	match direction {
		MenuDirection::Top => TOP,
		MenuDirection::Bottom => BOTTOM,
		MenuDirection::Left => LEFT,
		MenuDirection::Right => RIGHT,
		MenuDirection::TopLeft => TOP_LEFT,
		MenuDirection::TopRight => TOP_RIGHT,
		MenuDirection::BottomLeft => BOTTOM_LEFT,
		MenuDirection::BottomRight => BOTTOM_RIGHT,
		MenuDirection::Center => CENTER,
	}
}

fn shadow() -> Shadow {
	Shadow {
		offset: [0, 2],
		blur: 6,
		spread: 0,
		color: with_alpha(COLOR_0_BLACK, 0.5),
	}
}

pub(crate) fn frame() -> Frame {
	Frame::new()
		.inner_margin(PADDING)
		.corner_radius(CORNER_RADIUS)
		.shadow(shadow())
		.fill(COLOR_2_MILDBLACK)
		.stroke(Stroke::new(BORDER_WIDTH, COLOR_3_DARKGRAY))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MenuType {
	Popover,
	Tooltip,
	Dropdown,
	Dialog,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placement {
	pub room: f32,
	pub opens_left: bool,
}

pub(crate) struct FloatingMenu {
	id: Id,
	spawner: Rect,
	menu_type: MenuType,
	direction: MenuDirection,
	window_edge_margin: f32,
	escape_closes: bool,
	stray_closes: bool,
	canvas_press_closes: bool,
	kept_open: bool,
	hover_transfer: Option<Id>,
	tail: bool,
	start_aligned: bool,
	gap: Option<f32>,
	padding: Option<f32>,
	submenu: bool,
	slides_to_fit: bool,
	highest_top: Option<f32>,
	hover_transfer_delay: f64,
	hover_transfer_in_scope: bool,
}

#[derive(Clone, Default)]
struct HoverTransfer {
	pointer: Vec<Pos2>,
	pending: Option<(Id, f64)>,
}

impl FloatingMenu {
	pub(crate) fn new(id: Id, spawner: Rect, menu_type: MenuType, direction: MenuDirection) -> Self {
		Self {
			id,
			spawner,
			menu_type,
			direction,
			window_edge_margin: WINDOW_EDGE_MARGIN,
			escape_closes: true,
			stray_closes: true,
			canvas_press_closes: true,
			kept_open: false,
			hover_transfer: None,
			tail: menu_type == MenuType::Popover,
			start_aligned: menu_type == MenuType::Dropdown,
			gap: None,
			padding: None,
			submenu: false,
			slides_to_fit: false,
			highest_top: None,
			hover_transfer_delay: 0.,
			hover_transfer_in_scope: false,
		}
	}

	pub(crate) fn no_tail(mut self) -> Self {
		self.tail = false;
		self
	}

	pub(crate) fn padding(mut self, padding: f32) -> Self {
		self.padding = Some(padding);
		self
	}

	pub(crate) fn window_edge_margin(mut self, margin: f32) -> Self {
		self.window_edge_margin = margin;
		self
	}

	pub(crate) fn stray_closes(mut self, stray_closes: bool) -> Self {
		self.stray_closes = stray_closes;
		self
	}

	pub(crate) fn canvas_press_closes(mut self, canvas_press_closes: bool) -> Self {
		self.canvas_press_closes = canvas_press_closes;
		self
	}

	pub(crate) fn escape_closes(mut self, escape_closes: bool) -> Self {
		self.escape_closes = escape_closes;
		self
	}

	pub(crate) fn kept_open(mut self) -> Self {
		self.kept_open = true;
		self
	}

	pub(crate) fn hover_transfer(mut self, spawner: Id) -> Self {
		self.hover_transfer = Some(spawner);
		self
	}

	pub(crate) fn start_aligned(mut self) -> Self {
		self.start_aligned = true;
		self
	}

	pub(crate) fn gap(mut self, gap: f32) -> Self {
		self.gap = Some(gap);
		self
	}

	pub(crate) fn submenu(mut self) -> Self {
		self.submenu = true;
		self
	}

	pub(crate) fn slides_to_fit(mut self, slides_to_fit: bool) -> Self {
		self.slides_to_fit = slides_to_fit;
		self
	}

	pub(crate) fn highest_top(mut self, highest_top: f32) -> Self {
		self.highest_top = Some(highest_top);
		self
	}

	pub(crate) fn hover_transfer_delay(mut self, delay: f64) -> Self {
		self.hover_transfer_delay = delay;
		self
	}

	pub(crate) fn hover_transfer_in_scope(mut self) -> Self {
		self.hover_transfer_in_scope = true;
		self
	}

	pub(crate) fn content_size(ctx: &Context, id: Id) -> Vec2 {
		ctx.memory(|memory| memory.area_rect(id)).map_or(Vec2::ZERO, |rect| rect.size())
	}

	pub(crate) fn show<R>(self, ui: &Ui, open: &mut bool, add_contents: impl FnOnce(&mut Ui) -> R) -> Option<R> {
		self.show_placed(ui, open, |ui, _| add_contents(ui))
	}

	pub(crate) fn show_placed<R>(self, ui: &Ui, open: &mut bool, add_contents: impl FnOnce(&mut Ui, Placement) -> R) -> Option<R> {
		if !*open {
			return None;
		}

		let ctx = ui.ctx();
		let captures_viewport = self.menu_type != MenuType::Tooltip;
		if captures_viewport {
			editor::frame(ui.ctx(), |frame| frame.open_floating_menus += 1);
		}

		let window = ctx.content_rect();
		let placed_id = self.id.with("placed_size");
		let size = ctx.data(|data| data.get_temp(placed_id)).unwrap_or_else(|| Self::content_size(ctx, self.id));
		let (mut position, tail_tip) = self.place(size, window);
		let natural_top = position.y;
		let slides = self.slides_to_fit && self.direction == MenuDirection::Bottom;
		let slid_id = self.id.with("slid_top");
		let slid = if slides { take_state::<f32>(ui, slid_id) } else { None };
		if slides {
			position.y = slid.unwrap_or(window.min.y + self.window_edge_margin);
		}
		let in_floating_menu = ui.layer_id().order == Order::Foreground;
		let placement = self.placement(Rect::from_min_size(position, size), window, in_floating_menu);

		let order = if self.menu_type == MenuType::Tooltip { Order::Tooltip } else { Order::Foreground };
		let classes = Classes::default()
			.with_class(type_class(self.menu_type))
			.with_class(direction_class(&self.shown_direction(size, window)))
			.with_class_if(NO_TAIL, !self.tail);
		let style = theme::style::<FloatingMenuStyle>(ui, &classes, WidgetState::Noninteractive);
		let frame = self.padding.map_or(style.frame, |padding| style.frame.inner_margin(padding));

		let first_menu = editor::frame(ui.ctx(), |frame| frame.floating_menus.len());
		let area = Area::new(self.id).order(order).fixed_pos(position).constrain(false).interactable(captures_viewport).fade_in(false);
		let response = area.show(ctx, |ui| {
			ui.spacing_mut().item_spacing = Vec2::ZERO;
			let offset = position - ui.max_rect().min;
			frame
				.show(ui, |ui| {
					let mut content = ui.new_child(UiBuilder::new().max_rect(ui.max_rect().translate(offset)));
					let inner = add_contents(&mut content, placement);
					ui.advance_cursor_after_rect(Rect::from_min_size(ui.cursor().min, content.min_rect().size()));
					inner
				})
				.inner
		});

		let rect = response.response.rect;
		if (rect.size() - size).abs().max_elem() > GUI_ROUNDING {
			ctx.data_mut(|data| data.insert_temp(placed_id, rect.size()));
			ctx.request_discard("A floating menu is placed according to its size");
		}
		if slides {
			let slid = slid.unwrap_or_else(|| slid_top(natural_top, rect.height(), window, self.window_edge_margin));
			if (slid - position.y).abs() > GUI_ROUNDING {
				ctx.request_discard("A sliding menu moves up to fit once its height is known");
			}
			keep_state(ui, slid_id, slid);
		}

		if let Some(tail) = &style.tail
			&& let Some((tip, _)) = tail_tip
		{
			let bounds = Rect::from_points(&tail_points(tip, tail));
			paint_tail(&ctx.layer_painter(response.response.layer_id), tip, tail);
			Area::new(self.id.with("tail"))
				.order(order)
				.fixed_pos(bounds.min)
				.constrain(false)
				.fade_in(false)
				.show(ctx, |ui| ui.set_min_size(bounds.size()));
			editor::frame(ui.ctx(), |frame| frame.floating_menu_tails.push(bounds));
		}

		if captures_viewport {
			editor::frame(ui.ctx(), |frame| frame.floating_menus.push(rect));
			if !self.kept_open {
				let transfer_id = self.id.with("hover_transfer");
				let kept: Option<HoverTransfer> = take_state(ui, transfer_id);
				let opened = kept.is_none();
				let mut transfer = kept.unwrap_or_default();
				self.watch_pointer(ctx, first_menu, rect, &mut transfer, opened, open);
				if self.escape_closes && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
					*open = false;
				}
				if *open {
					keep_state(ui, transfer_id, transfer);
				}
			}
		}

		Some(response.inner)
	}

	fn watch_pointer(&self, ctx: &Context, first_menu: usize, own: Rect, transfer: &mut HoverTransfer, opened: bool, open: &mut bool) {
		let (pointer, moved, pressed, primary_pressed, now) = ctx.input(|input| {
			// A press while another button is held belongs to what that button is doing, such as canceling a drag that has left the menu
			let pressed = input.pointer.any_pressed() && !button_held_before(&input.pointer);
			(
				input.pointer.latest_pos(),
				input.pointer.delta() != Vec2::ZERO,
				pressed,
				pressed && input.pointer.primary_pressed(),
				input.time,
			)
		});
		if self.hover_transfer_delay > 0.
			&& moved
			&& let Some(pointer) = pointer
		{
			transfer.pointer.push(pointer);
			let excess = transfer.pointer.len().saturating_sub(APPROACH_MOVES + 1);
			transfer.pointer.drain(..excess);
		}
		let menus = editor::frame(ctx, |frame| frame.floating_menus[first_menu..].to_vec());
		let closed_by = |press: Pos2| !(opened && self.spawner.contains(press)) && outside(&menus, press, 0.);

		let (stray_closes, canvas_press_closes) = editor::frame(ctx, |frame| {
			frame.kept_open_on_stray |= !self.stray_closes;
			frame.kept_open_on_canvas_press |= !self.canvas_press_closes;
			(!frame.kept_open_on_stray, !frame.kept_open_on_canvas_press)
		});
		let kept_open_by = |press: Pos2| !canvas_press_closes && editor::last_frame(ctx, |last| last.targets_canvas(press));

		// This goes ahead of the hover transfer so the neighbor doesn't open in place of the menu being closed
		let other_press = editor::last_frame(ctx, |last| last.other_button_press);
		if other_press.is_some_and(|press| closed_by(press) && !kept_open_by(press)) {
			*open = false;
			ctx.request_repaint();
			return;
		}

		let Some(pointer) = pointer else { return };
		let top_layer = ctx.layer_id_at(pointer).unwrap_or(LayerId::background());
		let on_spawner = |spawner: Id| editor::last_frame(ctx, |last| dropdown_menus::uncovered_at(&last.spawners, spawner, pointer, top_layer));
		let in_scope = self.hover_transfer_in_scope;

		if moved && stray_closes {
			if transfer.pending.is_some_and(|(spawner, _)| !on_spawner(spawner)) {
				transfer.pending = None;
			}
			if let Some(target) = self
				.hover_transfer
				.and_then(|spawner| editor::last_frame(ctx, |last| dropdown_menus::hover_transfer_target(&last.spawners, spawner, pointer, top_layer, in_scope)))
			{
				let waits = self.hover_transfer_delay > 0. && menu_approach::is_approaching_menu(&transfer.pointer, self.spawner, own, &self.direction);
				if !waits {
					transfer_to(ctx, target, open);
					return;
				}
				transfer.pending.get_or_insert((target, now + self.hover_transfer_delay));
			}

			if !self.spawner.contains(pointer) && outside(&menus, pointer, POINTER_STRAY_DISTANCE) {
				*open = false;
			}
		}

		if *open && let Some((target, at)) = transfer.pending {
			if now >= at {
				transfer_to(ctx, target, open);
				return;
			}
			ctx.request_repaint_after_secs((at - now) as f32);
		}

		if *open
			&& primary_pressed
			&& let Some((target, _)) = transfer.pending.filter(|(spawner, _)| on_spawner(*spawner))
		{
			transfer_to(ctx, target, open);
			return;
		}

		if *open && pressed && closed_by(pointer) && !kept_open_by(pointer) && !presses_drag_toggle(ctx, pointer, top_layer) {
			*open = false;
			ctx.request_repaint();
			if primary_pressed {
				cancel_click(ctx);
			}
		}
	}

	pub(crate) fn place(&self, size: Vec2, window: Rect) -> (Pos2, Option<(Pos2, MenuDirection)>) {
		self.place_toward(&self.shown_direction(size, window), size, window)
	}

	fn placement(&self, placed: Rect, window: Rect, in_floating_menu: bool) -> Placement {
		Placement {
			room: if in_floating_menu && !self.submenu {
				f32::INFINITY
			} else {
				room(&self.direction, placed, window, self.window_edge_margin, self.top_edge(window))
			},
			opens_left: self.opens_left(placed.width(), window),
		}
	}

	fn top_edge(&self, window: Rect) -> f32 {
		match (&self.direction, self.highest_top) {
			(MenuDirection::Left | MenuDirection::Right, Some(highest_top)) => highest_top,
			_ => window.min.y + self.window_edge_margin,
		}
	}

	fn opens_left(&self, width: f32, window: Rect) -> bool {
		if !self.submenu {
			return false;
		}
		let margin = self.window_edge_margin;
		let room_left = self.spawner.min.x - (window.min.x + margin);
		let room_right = window.max.x - margin - self.spawner.max.x;
		let prefers_left = self.direction == MenuDirection::TopLeft;
		let (preferred_room, other_room) = if prefers_left { (room_left, room_right) } else { (room_right, room_left) };
		let switches_side = width > preferred_room && (width <= other_room || other_room > preferred_room);
		prefers_left != switches_side
	}

	fn shown_direction(&self, size: Vec2, window: Rect) -> MenuDirection {
		if self.menu_type != MenuType::Tooltip {
			return self.direction.clone();
		}
		let (position, _) = self.place_toward(&self.direction, size, window);
		let content = Rect::from_min_size(position, size).expand(self.window_edge_margin);
		match self.direction {
			MenuDirection::Top if content.min.y <= window.min.y => MenuDirection::Bottom,
			MenuDirection::Bottom if content.max.y >= window.max.y => MenuDirection::Top,
			MenuDirection::Left if content.min.x <= window.min.x => MenuDirection::Right,
			MenuDirection::Right if content.max.x >= window.max.x => MenuDirection::Left,
			_ => self.direction.clone(),
		}
	}

	fn place_toward(&self, direction: &MenuDirection, size: Vec2, window: Rect) -> (Pos2, Option<(Pos2, MenuDirection)>) {
		let margin = self.window_edge_margin;
		let offset = self.gap.unwrap_or(match self.menu_type {
			MenuType::Tooltip if *direction == MenuDirection::Bottom => 20.,
			MenuType::Tooltip => 10.,
			_ if self.tail => TAIL_MARGIN + TAIL_LENGTH,
			_ => 0.,
		});

		let spawner = self.spawner;
		let left = |x: f32| x + MARGIN_LEFT;
		let clamp_x = |x: f32| {
			if x - margin <= window.min.x {
				left(window.min.x + margin)
			} else if x + size.x + margin >= window.max.x {
				window.max.x - margin - size.x
			} else {
				x
			}
		};
		let top_edge = self.top_edge(window);
		let clamp_y = |y: f32| slid_top(y, size.y, window, margin).max(top_edge);
		let x_along = if self.start_aligned {
			left(spawner.min.x)
		} else {
			left(spawner.center().x - (size.x + MARGIN_LEFT) / 2.)
		};

		match direction {
			MenuDirection::Bottom => (
				pos2(clamp_x(x_along), spawner.max.y + offset),
				Some((pos2(spawner.center().x, spawner.max.y + TAIL_MARGIN), MenuDirection::Bottom)),
			),
			MenuDirection::Top => (
				pos2(clamp_x(x_along), spawner.min.y - offset - size.y),
				Some((pos2(spawner.center().x, spawner.min.y - TAIL_MARGIN), MenuDirection::Top)),
			),
			MenuDirection::Right => (
				pos2(left(spawner.max.x + offset), clamp_y(spawner.center().y - size.y / 2.)),
				Some((pos2(spawner.max.x + TAIL_MARGIN, spawner.center().y), MenuDirection::Right)),
			),
			MenuDirection::Left => (
				pos2(spawner.min.x - offset - size.x, clamp_y(spawner.center().y - size.y / 2.)),
				Some((pos2(spawner.min.x - TAIL_MARGIN, spawner.center().y), MenuDirection::Left)),
			),
			MenuDirection::TopLeft | MenuDirection::TopRight if self.submenu => {
				let x = if self.opens_left(size.x, window) { spawner.min.x - size.x } else { left(spawner.max.x) };
				(pos2(clamp_x(x), clamp_y(spawner.min.y - 4.)), None)
			}
			MenuDirection::TopLeft => (pos2(left(spawner.min.x), spawner.min.y - 4.), None),
			MenuDirection::TopRight => (pos2(left(spawner.max.x), spawner.min.y - 4.), None),
			MenuDirection::BottomLeft => (pos2(left(spawner.min.x), spawner.max.y), None),
			MenuDirection::BottomRight => (pos2(left(spawner.max.x - size.x), spawner.max.y), None),
			MenuDirection::Center => (pos2(left(window.center().x - size.x / 2.), window.center().y - size.y / 2.), None),
		}
	}
}

fn room(direction: &MenuDirection, placed: Rect, window: Rect, margin: f32, top_edge: f32) -> f32 {
	let room = match direction {
		MenuDirection::Bottom => window.max.y - margin - placed.min.y,
		MenuDirection::Top => placed.max.y - (window.min.y + margin),
		_ => window.max.y - margin - top_edge,
	};
	room.max(0.)
}

fn slid_top(top: f32, height: f32, window: Rect, margin: f32) -> f32 {
	top.min(window.max.y - margin - height).max(window.min.y + margin)
}

fn transfer_to(ctx: &Context, target: Id, open: &mut bool) {
	*open = false;
	dropdown_menus::with(ctx, |menus| menus.clicked_spawner = Some(target));
	ctx.request_repaint();
}

pub(crate) fn spawner(ui: &Ui, id: Id, rect: Rect) -> bool {
	editor::frame(ui.ctx(), |frame| frame.spawners.push(Spawner::new(ui, id, rect)));
	dropdown_menus::with(ui.ctx(), |menus| menus.take_click(id))
}

fn button_held_before(pointer: &egui::PointerState) -> bool {
	use egui::PointerButton::{Extra1, Extra2, Middle, Primary, Secondary};
	[Primary, Secondary, Middle, Extra1, Extra2]
		.into_iter()
		.any(|button| pointer.button_down(button) && !pointer.button_pressed(button))
}

/// Whether the press is on a button that toggles others when dragged across them, which keeps the press to itself.
fn presses_drag_toggle(ctx: &Context, pointer: Pos2, top_layer: LayerId) -> bool {
	let (primary, middle) = ctx.input(|input| (input.pointer.primary_pressed(), input.pointer.button_pressed(PointerButton::Middle)));
	let on_any_of = |targets: &[Rect]| targets.iter().any(|target| target.contains(pointer));

	top_layer == LayerId::background() && editor::last_frame(ctx, |last| (primary && on_any_of(&last.drag_toggle_targets)) || (middle && on_any_of(&last.middle_press_targets)))
}

fn outside(menus: &[Rect], pointer: Pos2, distance: f32) -> bool {
	menus
		.iter()
		.all(|menu| menu.left() - pointer.x >= distance || pointer.x - menu.right() >= distance || menu.top() - pointer.y >= distance || pointer.y - menu.bottom() >= distance)
}

#[derive(Default)]
pub(crate) struct RestoreClicks {
	duration: Option<f64>,
	/// The press to cancel the click of, once it reaches the interface.
	upcoming: Option<(PointerButton, Pos2)>,
}

impl RestoreClicks {
	fn cancel(&mut self, ctx: &Context) {
		self.duration
			.get_or_insert_with(|| ctx.options_mut(|options| std::mem::replace(&mut options.input_options.max_click_duration, -1.)));
	}
}

impl Plugin for RestoreClicks {
	fn debug_name(&self) -> &'static str {
		"RestoreClicks"
	}

	fn on_begin_pass(&mut self, ui: &mut Ui) {
		let Some(upcoming) = self.upcoming else { return };
		let is_upcoming = |event: &Event| matches!(event, &Event::PointerButton { pos, button, pressed: true, .. } if (button, pos) == upcoming);

		if ui.input(|input| input.events.iter().any(is_upcoming)) {
			self.upcoming = None;
			self.cancel(ui.ctx());
		}
	}

	fn on_end_pass(&mut self, ui: &mut Ui) {
		let ctx = ui.ctx();
		if !ctx.input(|input| input.pointer.any_down())
			&& let Some(duration) = self.duration.take()
		{
			ctx.options_mut(|options| options.input_options.max_click_duration = duration);
		}
	}
}

/// Cancels the click of the buttons that are down.
pub(crate) fn cancel_click(ctx: &Context) {
	ctx.plugin_or_default::<RestoreClicks>().lock().cancel(ctx);
}

/// Cancels the click of a press that has yet to reach the interface, however many passes later it does.
pub(crate) fn cancel_upcoming_click(ctx: &Context, button: PointerButton, position: Pos2) {
	ctx.plugin_or_default::<RestoreClicks>().lock().upcoming = Some((button, position));
}

/// Whether the click that a release would now make was canceled, for what works out its clicks without egui.
pub(crate) fn click_canceled(ctx: &Context) -> bool {
	ctx.plugin_or_default::<RestoreClicks>().lock().duration.is_some()
}

fn paint_tail(painter: &Painter, tip: Pos2, tail: &TailStyle) {
	let triangle = |tip: Pos2, color: Color32| Shape::convex_polygon(tail_points(tip, tail).to_vec(), color, Stroke::NONE);
	painter.add(triangle(tip, tail.border));
	painter.add(triangle(tip + tail.fill_inset, tail.fill));
}

fn tail_points(tip: Pos2, tail: &TailStyle) -> [Pos2; 3] {
	let base = tip + tail.tip_to_base;
	[tip, base + tail.half_base, base - tail.half_base]
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::vec2;

	const WINDOW: Rect = Rect::from_min_max(Pos2::ZERO, pos2(800., 600.));

	fn spawned(menu_type: MenuType, direction: MenuDirection, y: f32) -> FloatingMenu {
		FloatingMenu::new(Id::NULL, Rect::from_min_size(pos2(100., y), vec2(80., 24.)), menu_type, direction)
	}

	fn entry(left: f32, right: f32) -> Rect {
		Rect::from_min_max(pos2(left, 100.), pos2(right, 120.))
	}

	fn submenu(direction: MenuDirection, spawner: Rect) -> FloatingMenu {
		FloatingMenu::new(Id::NULL, spawner, MenuType::Dropdown, direction).submenu()
	}

	fn placement_of(menu: &FloatingMenu, size: Vec2) -> Placement {
		menu.placement(Rect::from_min_size(menu.place(size, WINDOW).0, size), WINDOW, false)
	}

	fn themed_context() -> Context {
		let ctx = Context::default();
		crate::theme::register(&ctx);
		ctx
	}

	fn show_sliding(ctx: &Context, content_height: f32) -> Rect {
		let input = egui::RawInput {
			screen_rect: Some(WINDOW),
			..Default::default()
		};
		let mut shown = Rect::NOTHING;
		ctx.run_ui(input, |ui| {
			FloatingMenu::new(Id::unique("sliding"), Rect::from_min_size(pos2(100., 500.), Vec2::ZERO), MenuType::Dropdown, MenuDirection::Bottom)
				.window_edge_margin(32.)
				.slides_to_fit(true)
				.show(ui, &mut true, |ui| {
					ui.allocate_exact_size(vec2(100., content_height), egui::Sense::hover());
				});
			shown = editor::frame(ui.ctx(), |frame| frame.floating_menus.last().copied().unwrap_or(Rect::NOTHING));
		})
		.textures_delta
		.clear();
		shown
	}

	fn recorded_tails(ctx: &Context, menu: impl Fn() -> FloatingMenu) -> Vec<Rect> {
		let mut tails = Vec::new();
		for _ in 0..2 {
			let input = egui::RawInput {
				screen_rect: Some(WINDOW),
				..Default::default()
			};
			ctx.run_ui(input, |ui| {
				menu().show(ui, &mut true, |ui| {
					ui.allocate_exact_size(vec2(100., 50.), egui::Sense::hover());
				});
				tails = editor::frame(ui.ctx(), |frame| frame.floating_menu_tails.clone());
			})
			.textures_delta
			.clear();
		}
		tails
	}

	#[test]
	fn a_shown_menu_is_laid_out_once_a_pass_after_the_first() {
		let ctx = egui::Context::default();
		crate::theme::register(&ctx);
		ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::new(2).unwrap());
		let mut passes = Vec::new();
		for _ in 0..6 {
			let mut input = egui::RawInput::default();
			input.viewports.insert(
				egui::ViewportId::ROOT,
				egui::ViewportInfo {
					native_pixels_per_point: Some(1.5),
					..Default::default()
				},
			);
			let mut count = 0;
			ctx.run_ui(input, |ui| {
				count += 1;
				let spawner = Rect::from_min_size(pos2(200.37, 100.21), vec2(31.3, 24.));
				FloatingMenu::new(Id::unique("menu"), spawner, MenuType::Popover, MenuDirection::Bottom)
					.kept_open()
					.show(ui, &mut true, |ui| {
						ui.allocate_exact_size(vec2(100.3, 20.7), egui::Sense::hover());
					});
			})
			.textures_delta
			.clear();
			passes.push(count);
		}
		assert_eq!(passes[2..], [1; 4]);
	}

	#[test]
	fn a_menu_is_fully_opaque_in_the_frame_it_opens() {
		let ctx = themed_context();
		let opacity_in_frame = |shown: bool| {
			let mut opacity = None;
			let input = egui::RawInput {
				screen_rect: Some(WINDOW),
				..Default::default()
			};
			ctx.run_ui(input, |ui| {
				if shown {
					spawned(MenuType::Popover, MenuDirection::Bottom, 100.).show(ui, &mut true, |ui| opacity = Some(ui.opacity()));
				}
			})
			.textures_delta
			.clear();
			opacity
		};
		let first = opacity_in_frame(true);
		opacity_in_frame(false);
		assert_eq!([first, opacity_in_frame(true)], [Some(1.); 2]);
	}

	#[test]
	fn a_press_of_a_button_egui_is_not_told_of_closes_a_menu_only_from_outside_it() {
		let open_after_press_at = |pointer: Pos2| {
			let ctx = themed_context();
			let mut open = true;
			for pressed in [false, true] {
				assert!(open, "before the press");
				editor::frame(&ctx, |frame| frame.other_button_press = pressed.then_some(pointer));
				let input = egui::RawInput {
					screen_rect: Some(WINDOW),
					events: vec![Event::PointerMoved(pointer)],
					..Default::default()
				};
				ctx.run_ui(input, |ui| {
					spawned(MenuType::Popover, MenuDirection::Bottom, 100.).show(ui, &mut open, |ui| {
						ui.allocate_exact_size(vec2(100., 50.), egui::Sense::hover());
					});
				})
				.textures_delta
				.clear();
			}
			open
		};
		assert!(!open_after_press_at(pos2(250., 150.)), "beside the menu");
		assert!(open_after_press_at(pos2(140., 160.)), "in the menu");
	}

	#[test]
	fn a_tooltip_flips_where_it_would_overflow_the_window() {
		let window = Rect::from_min_size(Pos2::ZERO, vec2(800., 600.));
		let size = vec2(100., 50.);
		let menu = |menu_type, x, y| FloatingMenu::new(Id::NULL, Rect::from_min_size(pos2(x, y), Vec2::ZERO), menu_type, MenuDirection::Bottom);
		assert_eq!(
			menu(MenuType::Tooltip, 400., 100.).place(size, window).0,
			pos2(349.5, 120.),
			"centered by its margin box, half a pixel left"
		);
		assert_eq!(menu(MenuType::Tooltip, 400., 560.).place(size, window).0, pos2(349.5, 500.));
		assert_eq!(menu(MenuType::Popover, 400., 560.).place(size, window).0, pos2(349.5, 570.), "only tooltips flip");
		assert_eq!(
			menu(MenuType::Tooltip, 790., 100.).place(size, window).0,
			pos2(694., 120.),
			"pinned by its right side, which the -1px margin doesn't move"
		);
		assert_eq!(menu(MenuType::Tooltip, 10., 100.).place(size, window).0, pos2(5., 120.), "pinned by its left side, which it does");
	}

	#[test]
	fn only_a_popover_keeping_its_tail_has_one_pointing_from_what_it_opens_from() {
		let classed = |classes: &[&str]| tail_axes(|class| classes.contains(&class));
		assert_eq!(classed(&[POPOVER, BOTTOM]), Some((Vec2::DOWN, Vec2::RIGHT)));
		assert_eq!(classed(&[POPOVER, TOP]), Some((Vec2::UP, Vec2::RIGHT)));
		assert_eq!(classed(&[POPOVER, LEFT]), Some((Vec2::LEFT, Vec2::DOWN)));
		assert_eq!(classed(&[POPOVER, RIGHT]), Some((Vec2::RIGHT, Vec2::DOWN)));
		assert_eq!(classed(&[POPOVER, BOTTOM, NO_TAIL]), None);
		assert_eq!(classed(&[POPOVER, CENTER]), None);
		assert_eq!(classed(&[DROPDOWN, BOTTOM]), None);
		assert_eq!(classed(&[TOOLTIP, BOTTOM]), None);
		assert_eq!(classed(&[DIALOG, CENTER]), None);
	}

	#[test]
	fn the_pointer_strays_by_its_distance_along_either_axis_from_any_nested_menu() {
		let menus = [Rect::from_min_size(Pos2::ZERO, vec2(100., 100.)), Rect::from_min_size(pos2(100., 0.), vec2(100., 50.))];
		assert!(
			!outside(&menus[..1], pos2(180., 180.), POINTER_STRAY_DISTANCE),
			"113px from the corner, but under 100px along each axis"
		);
		assert!(outside(&menus[..1], pos2(250., 50.), POINTER_STRAY_DISTANCE));
		assert!(!outside(&menus, pos2(250., 25.), POINTER_STRAY_DISTANCE), "near the nested menu");
		assert!(!outside(&menus, pos2(150., 25.), 0.), "in the nested menu");
		assert!(outside(&menus, pos2(150., 75.), 0.));
	}

	#[test]
	fn a_menu_below_its_spawner_has_the_room_down_to_the_window_margin() {
		assert_eq!(placement_of(&spawned(MenuType::Dropdown, MenuDirection::Bottom, 100.), Vec2::ZERO).room, 470.);
		assert_eq!(placement_of(&spawned(MenuType::Popover, MenuDirection::Bottom, 100.), Vec2::ZERO).room, 460., "less its tail");
		assert_eq!(placement_of(&spawned(MenuType::Dropdown, MenuDirection::Bottom, 580.), Vec2::ZERO).room, 0.);
	}

	#[test]
	fn a_menu_above_its_spawner_has_the_room_up_to_the_window_margin() {
		assert_eq!(placement_of(&spawned(MenuType::Dropdown, MenuDirection::Top, 300.), vec2(100., 50.)).room, 294.);
		assert_eq!(placement_of(&spawned(MenuType::Dropdown, MenuDirection::Top, 2.), vec2(100., 50.)).room, 0.);
	}

	#[test]
	fn a_menu_inside_another_floating_menu_is_not_capped_by_the_window() {
		let ctx = Context::default();
		crate::theme::register(&ctx);
		let spawner = Rect::from_min_size(pos2(100., 100.), vec2(80., 24.));
		let room_in = |ui: &Ui, id: &str| {
			let mut room = 0.;
			FloatingMenu::new(Id::unique(id), spawner, MenuType::Dropdown, MenuDirection::Bottom).show_placed(ui, &mut true, |_, placement| room = placement.room);
			room
		};
		let mut rooms = (0., 0.);
		let input = egui::RawInput {
			screen_rect: Some(WINDOW),
			..Default::default()
		};
		ctx.run_ui(input, |ui| {
			rooms.0 = room_in(ui, "in the window");
			FloatingMenu::new(Id::unique("popover"), spawner, MenuType::Popover, MenuDirection::Bottom).show(ui, &mut true, |ui| rooms.1 = room_in(ui, "in the popover"));
		})
		.textures_delta
		.clear();
		assert_eq!(rooms, (470., f32::INFINITY));
	}

	#[test]
	fn a_submenu_has_the_window_height_less_both_margins() {
		assert_eq!(placement_of(&submenu(MenuDirection::TopRight, entry(300., 420.)), vec2(200., 100.)).room, 588.);
	}

	#[test]
	fn a_submenu_opens_left_when_only_the_left_has_room() {
		let menu = submenu(MenuDirection::TopRight, entry(600., 750.));
		assert!(placement_of(&menu, vec2(200., 100.)).opens_left);
		assert_eq!(menu.place(vec2(200., 100.), WINDOW).0, pos2(400., 96.));
	}

	#[test]
	fn a_submenu_stays_right_when_neither_side_fits_and_the_right_is_larger() {
		assert!(!placement_of(&submenu(MenuDirection::TopRight, entry(300., 420.)), vec2(500., 100.)).opens_left);
	}

	#[test]
	fn a_submenu_that_fits_neither_side_sticks_to_the_margin_of_its_side() {
		assert_eq!(submenu(MenuDirection::TopRight, entry(300., 420.)).place(vec2(500., 100.), WINDOW).0.x, 294.);
		assert_eq!(
			submenu(MenuDirection::TopRight, entry(400., 500.)).place(vec2(500., 100.), WINDOW).0.x,
			5.,
			"pinned by its left side, which the -1px margin moves"
		);
	}

	#[test]
	fn a_submenu_keeps_opening_left_after_its_parent_did() {
		let menu = submenu(MenuDirection::TopLeft, entry(300., 420.));
		assert!(placement_of(&menu, vec2(200., 100.)).opens_left);
		assert_eq!(menu.place(vec2(200., 100.), WINDOW).0.x, 100.);
	}

	#[test]
	fn a_submenu_slides_up_to_stay_above_the_bottom_margin() {
		let menu = submenu(MenuDirection::TopRight, entry(300., 420.).translate(vec2(0., 400.)));
		assert_eq!(menu.place(vec2(200., 200.), WINDOW).0.y, 394.);
		assert_eq!(menu.place(vec2(200., 700.), WINDOW).0.y, 6., "but never above the top margin");
	}

	#[test]
	fn a_sliding_menu_moves_up_to_end_at_the_bottom_margin() {
		assert_eq!(show_sliding(&themed_context(), 200.).bottom(), 568.);
	}

	#[test]
	fn a_sliding_menu_that_fits_stays_below_its_spawner() {
		assert_eq!(show_sliding(&themed_context(), 30.).top(), 500.);
	}

	#[test]
	fn a_sliding_menu_never_starts_above_the_top_margin() {
		assert_eq!(show_sliding(&themed_context(), 700.).top(), 32.);
	}

	#[test]
	fn a_sliding_menu_keeps_its_first_top_while_shown() {
		let ctx = themed_context();
		let first = show_sliding(&ctx, 200.).top();
		assert_eq!(show_sliding(&ctx, 100.).top(), first, "it doesn't slide down as its content shrinks");
	}

	#[test]
	fn only_a_popover_with_a_tail_records_the_tails_bounds() {
		let popover = || spawned(MenuType::Popover, MenuDirection::Bottom, 100.);
		let triangle = Rect::from_min_max(pos2(134., 126.), pos2(146., 134.));
		assert_eq!(recorded_tails(&themed_context(), popover), [triangle], "12x8, its tip 2px below the spawner's middle");
		assert!(recorded_tails(&themed_context(), || popover().no_tail()).is_empty());
	}

	#[test]
	fn a_popovers_tail_takes_presses_from_what_is_underneath() {
		let ctx = themed_context();
		let tail = recorded_tails(&ctx, || spawned(MenuType::Popover, MenuDirection::Bottom, 100.))[0];
		assert_eq!(ctx.layer_id_at(tail.center()).map(|layer| layer.order), Some(Order::Foreground));
	}

	fn beside(direction: MenuDirection, highest_top: Option<f32>) -> FloatingMenu {
		let menu = FloatingMenu::new(Id::NULL, Rect::from_min_size(pos2(100., 20.), vec2(32., 32.)), MenuType::Popover, direction);
		match highest_top {
			Some(top) => menu.highest_top(top),
			None => menu,
		}
	}

	#[test]
	fn a_menu_opening_to_the_side_reaches_no_higher_than_its_highest_top() {
		let size = vec2(200., 300.);
		assert_eq!(beside(MenuDirection::Right, Some(50.)).place(size, WINDOW).0.y, 50.);
		assert_eq!(beside(MenuDirection::Left, Some(50.)).place(size, WINDOW).0.y, 50.);
		assert_eq!(beside(MenuDirection::Right, None).place(size, WINDOW).0.y, 6., "the window's margin otherwise");
	}

	#[test]
	fn a_side_menus_room_runs_from_its_highest_top_to_the_bottom_margin() {
		assert_eq!(placement_of(&beside(MenuDirection::Right, Some(50.)), vec2(200., 300.)).room, 544.);
		assert_eq!(
			placement_of(&beside(MenuDirection::Bottom, Some(50.)), vec2(200., 300.)).room,
			532.,
			"a menu below its spawner keeps its room"
		);
	}

	const OWN: Rect = Rect::from_min_max(pos2(100., 100.), pos2(132., 132.));
	const BELOW: Rect = Rect::from_min_max(pos2(100., 132.), pos2(132., 164.));

	struct Neighbors {
		ctx: Context,
		time: f64,
		open: bool,
		below_open: bool,
	}

	impl Neighbors {
		fn opened() -> Self {
			let mut neighbors = Self {
				ctx: themed_context(),
				time: 0.,
				open: true,
				below_open: false,
			};
			neighbors.move_to(116., 116.);
			neighbors.move_to(118., 118.);
			neighbors
		}

		fn pass(&mut self, events: Vec<Event>) {
			self.time += 1. / 60.;
			let input = egui::RawInput {
				screen_rect: Some(WINDOW),
				time: Some(self.time),
				events,
				..Default::default()
			};
			let (open, below_open) = (&mut self.open, &mut self.below_open);
			let content = |ui: &mut Ui| {
				ui.allocate_exact_size(vec2(200., 300.), egui::Sense::hover());
			};
			self.ctx
				.run_ui(input, |ui| {
					spawner(ui, Id::unique("own"), OWN);
					FloatingMenu::new(Id::unique("menu"), OWN, MenuType::Popover, MenuDirection::Right)
						.hover_transfer(Id::unique("own"))
						.hover_transfer_delay(0.2)
						.show(ui, open, content);
					*below_open |= spawner(ui, Id::unique("below"), BELOW);
					FloatingMenu::new(Id::unique("menu below"), BELOW, MenuType::Popover, MenuDirection::Right).show(ui, below_open, content);
				})
				.textures_delta
				.clear();
		}

		fn move_to(&mut self, x: f32, y: f32) {
			self.pass(vec![Event::PointerMoved(pos2(x, y))]);
		}

		fn wait(&mut self, seconds: f64) {
			self.time += seconds;
			self.pass(Vec::new());
		}

		fn button(&mut self, button: egui::PointerButton, x: f32, y: f32, pressed: bool) {
			self.pass(vec![Event::PointerButton {
				pos: pos2(x, y),
				button,
				pressed,
				modifiers: Modifiers::NONE,
			}]);
		}

		fn press(&mut self, x: f32, y: f32) {
			self.button(egui::PointerButton::Primary, x, y, true);
		}

		fn onto_the_neighbor_toward_the_menu(&mut self) {
			self.move_to(124., 126.);
			self.move_to(128., 136.);
		}
	}

	#[test]
	fn a_neighbor_crossed_on_the_way_into_the_menu_takes_over_only_after_the_delay() {
		let mut neighbors = Neighbors::opened();
		neighbors.onto_the_neighbor_toward_the_menu();
		assert!(neighbors.open);
		neighbors.wait(0.1);
		assert!(neighbors.open, "100ms on");
		neighbors.wait(0.15);
		assert!(!neighbors.open);
		assert!(neighbors.below_open, "the neighbor opens");
	}

	#[test]
	fn a_neighbor_hovered_off_the_way_into_the_menu_takes_over_at_once() {
		let mut neighbors = Neighbors::opened();
		neighbors.move_to(116., 140.);
		assert!(!neighbors.open, "moved straight down");
	}

	#[test]
	fn leaving_the_neighbor_cancels_its_pending_takeover() {
		let mut neighbors = Neighbors::opened();
		neighbors.onto_the_neighbor_toward_the_menu();
		neighbors.move_to(90., 150.);
		neighbors.wait(0.3);
		assert!(neighbors.open);
		assert!(!neighbors.below_open);
	}

	#[test]
	fn pressing_the_neighbor_takes_over_without_waiting() {
		let mut neighbors = Neighbors::opened();
		neighbors.onto_the_neighbor_toward_the_menu();
		neighbors.press(128., 136.);
		neighbors.pass(Vec::new());
		assert_eq!((neighbors.open, neighbors.below_open), (false, true));
	}

	#[test]
	fn a_back_press_while_moving_onto_the_neighbor_closes_the_menu_without_opening_the_neighbor() {
		let mut neighbors = Neighbors::opened();
		editor::frame(&neighbors.ctx, |frame| frame.other_button_press = Some(pos2(116., 140.)));
		neighbors.move_to(116., 140.);
		neighbors.pass(Vec::new());
		assert_eq!((neighbors.open, neighbors.below_open), (false, false));
	}

	#[test]
	fn a_menu_closes_on_a_press_elsewhere_even_in_the_pass_it_opens() {
		let mut neighbors = Neighbors::opened();
		neighbors.below_open = true;
		neighbors.press(20., 20.);
		assert!(!neighbors.below_open);
	}

	#[test]
	fn a_press_outside_a_menu_closes_it_unless_another_button_is_held() {
		let mut neighbors = Neighbors::opened();
		neighbors.press(200., 116.);
		neighbors.move_to(60., 116.);
		neighbors.button(egui::PointerButton::Secondary, 60., 116., true);
		assert!(neighbors.open, "a right click during a drag out of the menu");

		neighbors.button(egui::PointerButton::Secondary, 60., 116., false);
		neighbors.button(egui::PointerButton::Primary, 60., 116., false);
		assert!(neighbors.open);
		neighbors.button(egui::PointerButton::Secondary, 60., 116., true);
		assert!(!neighbors.open, "a right click alone");
	}

	#[test]
	fn the_approach_is_sampled_once_a_pass_however_many_moves_the_pass_brings() {
		let mut neighbors = Neighbors::opened();
		let moves = [(120., 121.), (122., 124.), (124., 127.), (126., 130.), (128., 133.), (128., 134.), (128., 135.), (128., 136.)];
		neighbors.pass(moves.map(|(x, y)| Event::PointerMoved(pos2(x, y))).to_vec());
		assert!(neighbors.open, "the pass heads toward the menu, though its last few moves head straight down");
	}

	#[test]
	fn closing_a_menu_drops_its_pending_takeover() {
		let mut neighbors = Neighbors::opened();
		neighbors.onto_the_neighbor_toward_the_menu();
		neighbors.pass(vec![Event::Key {
			key: Key::Escape,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: Modifiers::NONE,
		}]);
		assert!(!neighbors.open);
		neighbors.open = true;
		neighbors.pass(Vec::new());
		neighbors.wait(0.3);
		assert!(neighbors.open, "reopened, it isn't taken over by the neighbor it was waiting on");
	}
}
