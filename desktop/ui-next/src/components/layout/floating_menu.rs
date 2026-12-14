use crate::components::editor;
use crate::stores::dropdown_menus::{self, Spawner};
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::emath::GUI_ROUNDING;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Area, Color32, Context, Frame, Id, Key, LayerId, Modifiers, Order, Painter, Plugin, Pos2, Rect, Shadow, Shape, Stroke, Ui, UiBuilder, Vec2, pos2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;

pub(crate) const PADDING: f32 = 8.;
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

pub(crate) struct FloatingMenu {
	id: Id,
	spawner: Rect,
	menu_type: MenuType,
	direction: MenuDirection,
	window_edge_margin: f32,
	escape_closes: bool,
	stray_closes: bool,
	kept_open: bool,
	hover_transfer: Option<Id>,
	tail: bool,
	start_aligned: bool,
	gap: Option<f32>,
	padding: Option<f32>,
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
			kept_open: false,
			hover_transfer: None,
			tail: menu_type == MenuType::Popover,
			start_aligned: menu_type == MenuType::Dropdown,
			gap: None,
			padding: None,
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

	pub(crate) fn content_size(ctx: &Context, id: Id) -> Vec2 {
		ctx.memory(|memory| memory.area_rect(id)).map_or(Vec2::ZERO, |rect| rect.size())
	}

	pub(crate) fn show<R>(self, ui: &Ui, open: &mut bool, add_contents: impl FnOnce(&mut Ui) -> R) -> Option<R> {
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
		let (position, tail_tip) = self.place(size, window);

		let order = if self.menu_type == MenuType::Tooltip { Order::Tooltip } else { Order::Foreground };
		let classes = Classes::default()
			.with_class(type_class(self.menu_type))
			.with_class(direction_class(&self.shown_direction(size, window)))
			.with_class_if(NO_TAIL, !self.tail);
		let style = theme::style::<FloatingMenuStyle>(ui, &classes, WidgetState::Noninteractive);
		let frame = self.padding.map_or(style.frame, |padding| style.frame.inner_margin(padding));

		let first_menu = editor::frame(ui.ctx(), |frame| frame.floating_menus.len());
		let response = Area::new(self.id).order(order).fixed_pos(position).constrain(false).interactable(captures_viewport).show(ctx, |ui| {
			ui.spacing_mut().item_spacing = Vec2::ZERO;
			let offset = position - ui.max_rect().min;
			frame
				.show(ui, |ui| {
					let mut content = ui.new_child(UiBuilder::new().max_rect(ui.max_rect().translate(offset)));
					let inner = add_contents(&mut content);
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

		if let Some(tail) = &style.tail
			&& let Some((tip, _)) = tail_tip
		{
			paint_tail(&ctx.layer_painter(response.response.layer_id), tip, tail);
		}

		if captures_viewport {
			editor::frame(ui.ctx(), |frame| frame.floating_menus.push(rect));
			if !self.kept_open {
				self.watch_pointer(ctx, first_menu, open);
				if self.escape_closes && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
					*open = false;
				}
			}
		}

		Some(response.inner)
	}

	fn watch_pointer(&self, ctx: &Context, first_menu: usize, open: &mut bool) {
		let (pointer, moved, pressed, primary_pressed) = ctx.input(|input| {
			(
				input.pointer.latest_pos(),
				input.pointer.delta() != Vec2::ZERO,
				input.pointer.any_pressed(),
				input.pointer.primary_pressed(),
			)
		});
		let Some(pointer) = pointer else { return };
		let menus = editor::frame(ctx, |frame| frame.floating_menus[first_menu..].to_vec());

		if moved && self.stray_closes {
			let top_layer = ctx.layer_id_at(pointer).unwrap_or(LayerId::background());
			if let Some(target) = self
				.hover_transfer
				.and_then(|spawner| editor::last_frame(ctx, |last| dropdown_menus::hover_transfer_target(&last.spawners, spawner, pointer, top_layer)))
			{
				*open = false;
				dropdown_menus::with(ctx, |menus| menus.clicked_spawner = Some(target));
				ctx.request_repaint();
				return;
			}

			if !self.spawner.contains(pointer) && outside(&menus, pointer, POINTER_STRAY_DISTANCE) {
				*open = false;
			}
		}

		if *open && pressed && outside(&menus, pointer, 0.) {
			*open = false;
			if primary_pressed {
				cancel_click(ctx);
			}
		}
	}

	pub(crate) fn place(&self, size: Vec2, window: Rect) -> (Pos2, Option<(Pos2, MenuDirection)>) {
		self.place_toward(&self.shown_direction(size, window), size, window)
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
		let clamp_y = |y: f32| y.min(window.max.y - margin - size.y).max(window.min.y + margin);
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
			MenuDirection::TopLeft => (pos2(left(spawner.min.x), spawner.min.y - 4.), None),
			MenuDirection::TopRight => (pos2(left(spawner.max.x), spawner.min.y - 4.), None),
			MenuDirection::BottomLeft => (pos2(left(spawner.min.x), spawner.max.y), None),
			MenuDirection::BottomRight => (pos2(left(spawner.max.x - size.x), spawner.max.y), None),
			MenuDirection::Center => (pos2(left(window.center().x - size.x / 2.), window.center().y - size.y / 2.), None),
		}
	}
}

pub(crate) fn spawner(ui: &Ui, id: Id, rect: Rect) -> bool {
	editor::frame(ui.ctx(), |frame| frame.spawners.push(Spawner::new(ui, id, rect)));
	dropdown_menus::with(ui.ctx(), |menus| menus.take_click(id))
}

fn outside(menus: &[Rect], pointer: Pos2, distance: f32) -> bool {
	menus
		.iter()
		.all(|menu| menu.left() - pointer.x >= distance || pointer.x - menu.right() >= distance || menu.top() - pointer.y >= distance || pointer.y - menu.bottom() >= distance)
}

#[derive(Default)]
struct RestoreClicks(Option<f64>);

impl Plugin for RestoreClicks {
	fn debug_name(&self) -> &'static str {
		"RestoreClicks"
	}

	fn on_end_pass(&mut self, ui: &mut Ui) {
		let ctx = ui.ctx();
		if !ctx.input(|input| input.pointer.any_down())
			&& let Some(duration) = self.0.take()
		{
			ctx.options_mut(|options| options.input_options.max_click_duration = duration);
		}
	}
}

fn cancel_click(ctx: &Context) {
	let plugin = ctx.plugin_or_default::<RestoreClicks>();
	let mut saved = plugin.lock();
	if saved.0.is_none() {
		saved.0 = Some(ctx.options_mut(|options| std::mem::replace(&mut options.input_options.max_click_duration, -1.)));
	}
}

fn paint_tail(painter: &Painter, tip: Pos2, tail: &TailStyle) {
	let triangle = |tip: Pos2, color: Color32| {
		let base = tip + tail.tip_to_base;
		Shape::convex_polygon(vec![tip, base + tail.half_base, base - tail.half_base], color, Stroke::NONE)
	};
	painter.add(triangle(tip, tail.border));
	painter.add(triangle(tip + tail.fill_inset, tail.fill));
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::vec2;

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
}
