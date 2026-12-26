use crate::components::layout::scroll_latch::ScrollLatch;
use crate::components::layout::scrollbar::Revealed;
use crate::components::panels::inspector::{ReorderableSection, SectionHeader};
use crate::components::widgets::inputs::checkbox_input::LabelState;
use crate::components::widgets::inputs::field_input::TextField;
use crate::components::window::main_window;
use crate::managers::file_drop::{DropTarget, IncomingDrag};
use crate::stores::Stores;
use crate::stores::dropdown_menus::Spawner;
use crate::stores::panel_drag::PanelBounds;
use crate::stores::tooltip::TooltipContent;
use crate::utility_functions::drag_out::DragOutButton;
use crate::utility_functions::first_press::FirstPress;
use egui::{Context, Event, Id, Plugin, PointerButton, Pos2, Rect, SurrenderFocusOn, Ui, Vec2, pos2};
use graphite_editor::messages::layout::utility_types::layout_widget::Layout;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::CheckboxId;
use graphite_editor::messages::portfolio::document::rulers::RulerPart;
use graphite_editor::messages::prelude::Message;
use graphite_wasm_wrapper::EditorCommand;
use kurbo::{Affine, Point};
use std::any::TypeId;
use std::collections::HashMap;

/// The Text tool's editing box, which has the text's transform and so isn't necessarily an upright rectangle.
pub(crate) struct TextToolInput {
	pub from_screen: Affine,
	pub size: Vec2,
	pub text: String,
}

impl TextToolInput {
	pub(crate) fn position_within(&self, position: Pos2) -> Pos2 {
		let point = self.from_screen * Point::new(f64::from(position.x), f64::from(position.y));
		pos2(point.x as f32, point.y as f32)
	}

	pub(crate) fn contains(&self, position: Pos2) -> bool {
		Rect::from_min_size(Pos2::ZERO, self.size).contains(self.position_within(position))
	}
}

#[derive(Default)]
pub(crate) struct FrameState {
	pub viewport: Option<Rect>,
	/// Whether a loading message hides the document, which then shouldn't be drawn in.
	pub viewport_covered: bool,
	pub rulers: Vec<(Rect, RulerPart)>,
	pub floating_menus: Vec<Rect>,
	pub floating_menu_tails: Vec<Rect>,
	pub context_menus: Vec<Rect>,
	pub kept_presses: Vec<Rect>,
	/// The title bar beyond its menus, which moves and controls the window rather than anything in it.
	pub window_frame: Option<Rect>,
	pub kept_wheel: Vec<Rect>,
	pub scroll_latch: ScrollLatch,
	pub first_press: FirstPress,
	pub revealed: Option<Revealed>,
	pub open_floating_menus: usize,
	/// Whether an open menu stays open when the pointer strays from it, or presses the canvas, which leaves the menus it's nested in open too.
	pub kept_open_on_stray: bool,
	pub kept_open_on_canvas_press: bool,
	/// Where a button that egui isn't told of, like back or forward, was pressed since the last pass.
	pub other_button_press: Option<Pos2>,
	pub tooltip: Option<TooltipContent>,
	pub text_field_selection: Option<String>,
	pub text_field_focused: bool,
	/// Whether F2 opens a text field to rename a layer, which gets the keys pressed after it.
	pub renames_on_f2: bool,
	pub text_tool_input: Option<TextToolInput>,
	/// How many presses the interface has been given so far.
	pub presses: usize,
	pub spawners: Vec<Spawner>,
	pub open_dropdown_menus: usize,
	/// Whether a menu is open that Tab moves through.
	pub menu_takes_keys: bool,
	pub panels: Vec<PanelBounds>,
	pub text_fields: Vec<TextField>,
	pub text_field_rects: Vec<Rect>,
	pub checkboxes: Vec<CheckboxId>,
	pub checkbox_labels: HashMap<CheckboxId, LabelState>,
	pub reorderable_sections: Vec<ReorderableSection>,
	pub section_headers: Vec<SectionHeader>,
	/// Where a middle press only toggles a node's visibility, rather than also making its panel the active one.
	pub middle_press_targets: Vec<Rect>,
	/// Buttons whose press may begin a drag that toggles others like them, which leaves an open menu open.
	pub drag_toggle_targets: Vec<Rect>,
	pub section_press: Option<(u64, Pos2)>,
	pub section_dragging: bool,
	pub section_click_suppressed: bool,
	pub abortable_drag: bool,
	/// Whether a number is being dragged, when Escape only cancels that, as it would release a browser's pointer lock.
	pub pointer_locked: bool,
	/// Whether something in use would cancel on Escape, which leaves the dialog around it open.
	pub escape_cancels_press: bool,
	pub drag_out: Option<DragOutButton>,
	pub dragged_out: Option<Id>,
	pub incoming_drag: Option<IncomingDrag>,
	/// The body of the document or welcome panel, which imports what's dropped on it.
	pub drop_area: Option<Rect>,
	/// Where the drag goes if it's over something that takes drops in a way of its own.
	pub claimed_drop: Option<DropTarget>,
}

impl FrameState {
	pub(crate) fn targets_canvas(&self, position: Pos2) -> bool {
		!self.viewport_covered && self.viewport.is_some_and(|viewport| covers(viewport, position)) && !self.in_floating_menu(position)
	}

	pub(crate) fn ruler_at(&self, position: Pos2) -> Option<RulerPart> {
		let ruler = self.rulers.iter().find(|(ruler, _)| covers(*ruler, position));
		ruler.map(|(_, part)| *part).filter(|_| !self.in_floating_menu(position))
	}

	/// A drag begun on the canvas or a ruler keeps the canvas cursor wherever it's taken.
	pub(crate) fn shows_canvas_cursor(&self, position: Pos2, dragged_from_canvas: bool) -> bool {
		self.targets_canvas(position) || dragged_from_canvas
	}

	fn begins_canvas_drag(&self, pressed_at: Pos2) -> bool {
		self.targets_canvas(pressed_at) || self.ruler_at(pressed_at).is_some()
	}

	pub(crate) fn in_floating_menu(&self, position: Pos2) -> bool {
		self.floating_menus.iter().chain(&self.floating_menu_tails).any(|menu| menu.contains(position))
	}

	pub(crate) fn in_text_field(&self, position: Pos2) -> bool {
		self.text_field_rects.iter().any(|field| field.contains(position))
	}
}

pub(crate) fn covers(rect: Rect, position: Pos2) -> bool {
	rect.min.x <= position.x && position.x < rect.max.x && rect.min.y <= position.y && position.y < rect.max.y
}

#[derive(Default)]
struct Frames {
	this: FrameState,
	last: FrameState,
	/// Where the held press began, and whether that was on the canvas or a ruler.
	press: Option<(Pos2, bool)>,
}

impl Plugin for Frames {
	fn debug_name(&self) -> &'static str {
		"frames"
	}

	fn on_begin_pass(&mut self, ui: &mut Ui) {
		let is_press = |event: &&Event| matches!(event, Event::PointerButton { pressed: true, .. });
		let presses = ui.input(|input| input.events.iter().filter(is_press).count());

		self.last = std::mem::take(&mut self.this);
		self.this.scroll_latch = self.last.scroll_latch.next_pass();
		self.this.presses = self.last.presses + presses;
		self.this.first_press = ui.input(|input| self.last.first_press.next_pass(&input.events));
		self.this.incoming_drag = self.last.incoming_drag;
	}
}

pub(crate) fn frame<R>(ctx: &Context, read: impl FnOnce(&mut FrameState) -> R) -> R {
	read(&mut ctx.plugin_or_default::<Frames>().lock().this)
}

pub(crate) fn last_frame<R>(ctx: &Context, read: impl FnOnce(&FrameState) -> R) -> R {
	read(&ctx.plugin_or_default::<Frames>().lock().last)
}

/// Whether the held press began on the canvas or a ruler, as they were laid out then, since dragging a panel's edge can move the canvas under where it began.
pub(crate) fn dragged_from_canvas(ctx: &Context) -> bool {
	let pressed_at = ctx.input(|input| input.pointer.press_origin());
	let frames = ctx.plugin_or_default::<Frames>();
	let frames = &mut *frames.lock();

	frames.press = pressed_at.map(|pressed_at| match frames.press {
		Some(press) if press.0 == pressed_at => press,
		_ => (pressed_at, frames.last.begins_canvas_drag(pressed_at)),
	});
	frames.press.is_some_and(|(_, on_canvas)| on_canvas)
}

pub(crate) fn offer_tooltip(ctx: &Context, tooltip: TooltipContent) {
	if !tooltip.is_empty() {
		frame(ctx, |frame| frame.tooltip = Some(tooltip));
	}
}

/// Whether the pointer is over the rect, unless it's dragging a press that began elsewhere.
pub(crate) fn hovers(ui: &Ui, rect: Rect) -> bool {
	let pressed = ui.input(|input| input.pointer.any_down());
	ui.rect_contains_pointer(rect) && (!pressed || holds_press(ui, rect))
}

/// Whether the pointer is held down from a press that began in the rect.
pub(crate) fn holds_press(ui: &Ui, rect: Rect) -> bool {
	let Some(pressed_at) = ui.input(|input| input.pointer.press_origin()) else { return false };
	ui.clip_rect().intersect(rect).contains(pressed_at) && ui.ctx().layer_id_at(pressed_at) == Some(ui.layer_id())
}

pub(crate) trait TooltipExt {
	fn on_hover_tooltip(self, tooltip: impl FnOnce() -> TooltipContent) -> Self;
}

impl TooltipExt for egui::Response {
	fn on_hover_tooltip(self, tooltip: impl FnOnce() -> TooltipContent) -> Self {
		if self.hovered() {
			offer_tooltip(&self.ctx, tooltip());
		}
		self
	}
}

pub(crate) struct Cx<'a> {
	pub stores: &'a mut Stores,
	pub commands: &'a mut Vec<Message>,
}

impl Cx<'_> {
	pub(crate) fn send(&mut self, command: EditorCommand) {
		self.commands.push(command.into());
	}

	pub(crate) fn with_layout<R>(&mut self, layout: impl Fn(&mut Stores) -> &mut Layout, show: impl FnOnce(&mut Self, &Layout) -> R) -> R {
		let taken = std::mem::take(layout(self.stores));
		let result = show(self, &taken);
		*layout(self.stores) = taken;
		result
	}
}

pub(crate) trait Unmount: Clone + Send + Sync + 'static {
	fn unmount(self, ui: &Ui, cx: &mut Cx, id: Id);
}

#[derive(Clone, Copy)]
struct Kept {
	pass: u64,
	expire: fn(&Ui, &mut Cx, Id),
}

#[derive(Clone, Default)]
struct KeptStates(HashMap<(Id, TypeId), Kept>);

fn kept_states<R>(ui: &Ui, read: impl FnOnce(&mut KeptStates) -> R) -> R {
	ui.data_mut(|data| read(data.get_temp_mut_or_default(Id::unique("kept_states"))))
}

fn keep<T: Clone + Send + Sync + 'static>(ui: &Ui, id: Id, state: T, expire: fn(&Ui, &mut Cx, Id)) {
	let pass = ui.ctx().cumulative_pass_nr();
	ui.data_mut(|data| data.insert_temp(id, Some((pass, state))));
	kept_states(ui, |kept| kept.0.insert((id, TypeId::of::<T>()), Kept { pass, expire }));
}

fn take_expired<T: Clone + Send + Sync + 'static>(ui: &Ui, id: Id) -> Option<T> {
	let kept = ui.data_mut(|data| data.remove_temp::<Option<(u64, T)>>(id)).flatten();
	kept.map(|(_, state)| state)
}

pub(crate) fn take_state<T: Clone + Send + Sync + 'static>(ui: &Ui, id: Id) -> Option<T> {
	let pass = ui.ctx().cumulative_pass_nr();
	let kept = ui.data_mut(|data| data.remove_temp::<Option<(u64, T)>>(id)).flatten();
	kept.filter(|(drawn, _)| drawn + 1 >= pass).map(|(_, state)| state)
}

pub(crate) fn peek_state<T: Clone + Send + Sync + 'static>(ui: &Ui, id: Id) -> Option<T> {
	let pass = ui.ctx().cumulative_pass_nr();
	let kept = ui.data(|data| data.get_temp::<Option<(u64, T)>>(id)).flatten();
	kept.filter(|(drawn, _)| drawn + 1 >= pass).map(|(_, state)| state)
}

pub(crate) fn keep_state<T: Clone + Send + Sync + 'static>(ui: &Ui, id: Id, state: T) {
	keep(ui, id, state, |ui, _, id| {
		take_expired::<T>(ui, id);
	});
}

pub(crate) fn keep_mounted<T: Unmount>(ui: &Ui, id: Id, state: T) {
	keep(ui, id, state, |ui, cx, id| {
		if let Some(state) = take_expired::<T>(ui, id) {
			state.unmount(ui, cx, id);
		}
	});
}

pub(crate) fn mounted<T: 'static>(ui: &Ui) -> bool {
	let pass = ui.ctx().cumulative_pass_nr();
	kept_states(ui, |kept| kept.0.iter().any(|(&(_, state), kept)| state == TypeId::of::<T>() && kept.pass == pass))
}

fn unmount_expired(ui: &Ui, cx: &mut Cx) {
	let pass = ui.ctx().cumulative_pass_nr();
	let expired: Vec<(Id, Kept)> = kept_states(ui, |kept| kept.0.extract_if(|_, kept| kept.pass < pass).map(|((id, _), kept)| (id, kept)).collect());
	for (id, kept) in expired {
		(kept.expire)(ui, cx, id);
	}
}

/// A copy or cut waiting for egui to give the selected text.
pub(crate) struct SelectionRead {
	pub cut: bool,
	/// Whether the selected layers are meant if it turns out that no text is.
	pub or_layers: bool,
	/// The text to take if egui gives none, for fields that draw their own.
	pub fallback: Option<String>,
}

#[derive(Default)]
pub(crate) struct Editor {
	pub stores: Stores,
	pub commands: Vec<Message>,
	pub selection_read: Option<SelectionRead>,
}

impl Editor {
	pub(crate) fn ui(&mut self, ui: &mut Ui) {
		choose_presses_that_take_focus(ui, self.stores.document.graph_view_overlay_open);

		let mut cx = Cx {
			stores: &mut self.stores,
			commands: &mut self.commands,
		};
		main_window::show(ui, &mut cx);
		unmount_expired(ui, &mut cx);
	}
}

/// Keeps a text field focused through a middle press, like one that pans the node graph, unless it's on the artwork, as browsers do.
fn choose_presses_that_take_focus(ui: &Ui, graph_open: bool) {
	let presses: Vec<(PointerButton, Pos2)> = ui.input(|input| {
		let press = |event: &Event| match *event {
			Event::PointerButton { pos, button, pressed: true, .. } => Some((button, pos)),
			_ => None,
		};
		input.events.iter().filter_map(press).collect()
	});

	let on_artwork = |position| !graph_open && last_frame(ui.ctx(), |last| last.targets_canvas(position));
	let any_take_focus = presses.iter().any(|&(button, position)| button != PointerButton::Middle || on_artwork(position));
	let surrender_focus_on = if any_take_focus { SurrenderFocusOn::Presses } else { SurrenderFocusOn::Never };
	ui.ctx().options_mut(|options| options.input_options.surrender_focus_on = surrender_focus_on);
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Modifiers, vec2};

	#[test]
	fn a_middle_press_takes_the_focus_only_on_the_artwork() {
		let takes_focus = |button: PointerButton, position: Pos2, graph_open: bool| {
			let ctx = egui::Context::default();
			ctx.set_fonts(crate::theme::font_definitions());
			let (id, mut text) = (Id::unique("field"), String::from("Lake"));
			let focused = || ctx.memory(|memory| memory.has_focus(id));
			let press = Event::PointerButton {
				pos: position,
				button,
				pressed: true,
				modifiers: Default::default(),
			};
			for (index, events) in [Vec::new(), vec![Event::PointerMoved(position)], vec![press]].into_iter().enumerate() {
				let input = egui::RawInput { events, ..Default::default() };
				ctx.run_ui(input, |ui| {
					choose_presses_that_take_focus(ui, graph_open);
					if index == 0 {
						ui.memory_mut(|memory| memory.request_focus(id));
					}
					ui.put(Rect::from_min_size(pos2(850., 300.), vec2(100., 20.)), egui::TextEdit::singleline(&mut text).id(id));
					frame(ui.ctx(), |frame| frame.viewport = Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))));
				})
				.textures_delta
				.clear();
				assert!(focused() || index == 2, "it's focused until the press");
			}
			!focused()
		};
		let (canvas, panel) = (pos2(100., 100.), pos2(900., 100.));
		assert!(takes_focus(PointerButton::Primary, panel, true));
		assert!(takes_focus(PointerButton::Middle, canvas, false));
		assert!(!takes_focus(PointerButton::Middle, canvas, true), "panning the node graph");
		assert!(!takes_focus(PointerButton::Middle, panel, false));
	}

	#[test]
	fn state_is_gone_after_a_pass_that_doesnt_draw_its_component() {
		let ctx = egui::Context::default();
		let id = Id::unique("state");
		let pass = |draw: bool| {
			let mut taken = None;
			ctx.run_ui(egui::RawInput::default(), |ui| {
				if draw {
					taken = take_state::<u32>(ui, id);
					keep_state(ui, id, 1_u32);
				}
			})
			.textures_delta
			.clear();
			taken
		};
		assert_eq!(pass(true), None, "mounted");
		assert_eq!(pass(true), Some(1));
		pass(false);
		assert_eq!(pass(true), None, "mounted anew");
	}

	#[derive(Clone)]
	struct Mount;

	impl Unmount for Mount {
		fn unmount(self, _: &Ui, cx: &mut Cx, _: Id) {
			cx.send(EditorCommand::EndTransaction {});
		}
	}

	fn pass(ctx: &egui::Context, editor: &mut Editor, draw: impl Fn(&Ui)) {
		ctx.run_ui(egui::RawInput::default(), |ui| {
			draw(ui);
			let mut cx = Cx {
				stores: &mut editor.stores,
				commands: &mut editor.commands,
			};
			unmount_expired(ui, &mut cx);
		})
		.textures_delta
		.clear();
	}

	#[test]
	fn a_mounted_state_unmounts_once_after_the_first_pass_that_doesnt_keep_it() {
		let ctx = egui::Context::default();
		let mut editor = Editor::default();
		let id = Id::unique("mounted");
		pass(&ctx, &mut editor, |ui| keep_mounted(ui, id, Mount));
		pass(&ctx, &mut editor, |ui| keep_mounted(ui, id, Mount));
		assert!(editor.commands.is_empty());
		pass(&ctx, &mut editor, |_| {});
		pass(&ctx, &mut editor, |_| {});
		assert_eq!(editor.commands.len(), 1);
	}

	#[test]
	fn a_type_is_mounted_while_a_state_of_it_was_kept_this_pass() {
		let ctx = egui::Context::default();
		let mut editor = Editor::default();
		pass(&ctx, &mut editor, |ui| {
			keep_mounted(ui, Id::unique("mounted"), Mount);
			assert!(mounted::<Mount>(ui));
		});
		pass(&ctx, &mut editor, |ui| assert!(!mounted::<Mount>(ui)));
	}

	#[test]
	fn a_state_that_isnt_kept_anymore_is_removed() {
		let ctx = egui::Context::default();
		let mut editor = Editor::default();
		let id = Id::unique("kept");
		pass(&ctx, &mut editor, |ui| keep_state(ui, id, 1_u32));
		pass(&ctx, &mut editor, |_| {});
		assert!(ctx.data(|data| data.get_temp::<Option<(u64, u32)>>(id)).is_none());
	}

	#[test]
	fn the_canvas_is_targeted_where_no_floating_menu_covers_the_viewport() {
		let frame = FrameState {
			viewport: Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))),
			floating_menus: vec![Rect::from_min_size(pos2(300., 200.), vec2(200., 100.))],
			..Default::default()
		};
		assert!(frame.targets_canvas(pos2(100., 100.)));
		assert!(!frame.targets_canvas(pos2(400., 250.)), "under a dialog");
		assert!(!frame.targets_canvas(pos2(900., 100.)), "beside the viewport");

		let covered = FrameState { viewport_covered: true, ..frame };
		assert!(!covered.targets_canvas(pos2(100., 100.)), "under a loading message");
	}

	fn frame_with_rulers() -> FrameState {
		FrameState {
			viewport: Some(Rect::from_min_size(pos2(17., 17.), vec2(800., 600.))),
			floating_menus: vec![Rect::from_min_size(pos2(300., 0.), vec2(200., 100.))],
			rulers: vec![
				(Rect::from_min_size(pos2(0., 0.), vec2(17., 17.)), RulerPart::Corner),
				(Rect::from_min_size(pos2(17., 0.), vec2(800., 17.)), RulerPart::Top),
				(Rect::from_min_size(pos2(0., 17.), vec2(17., 600.)), RulerPart::Left),
			],
			..Default::default()
		}
	}

	#[test]
	fn a_ruler_is_pressed_where_no_floating_menu_covers_it() {
		let frame = frame_with_rulers();
		assert_eq!(frame.ruler_at(pos2(8., 8.)), Some(RulerPart::Corner));
		assert_eq!(frame.ruler_at(pos2(100., 8.)), Some(RulerPart::Top));
		assert_eq!(frame.ruler_at(pos2(8., 100.)), Some(RulerPart::Left));
		assert_eq!(frame.ruler_at(pos2(400., 8.)), None, "under a dialog");
		assert_eq!(frame.ruler_at(pos2(100., 100.)), None, "in the viewport");
	}

	#[test]
	fn a_ruler_ends_just_ahead_of_the_pixel_where_the_viewport_or_the_next_part_begins() {
		let frame = frame_with_rulers();
		assert_eq!(frame.ruler_at(pos2(100., 16.9)), Some(RulerPart::Top));
		assert_eq!(frame.ruler_at(pos2(100., 17.)), None, "the first row of the viewport");
		assert_eq!(frame.ruler_at(pos2(17., 100.)), None, "the first column of the viewport");
		assert_eq!(frame.ruler_at(pos2(17., 17.)), None, "the first pixel of the viewport");
		assert_eq!(frame.ruler_at(pos2(17., 8.)), Some(RulerPart::Top));
		assert_eq!(frame.ruler_at(pos2(8., 17.)), Some(RulerPart::Left));
	}

	#[test]
	fn the_rulers_show_the_canvas_cursor_only_while_a_press_on_the_canvas_or_a_ruler_is_dragged_over_them() {
		let frame = frame_with_rulers();
		let over_the_top_ruler = pos2(100., 8.);
		let shows = |position: Pos2, pressed_at: Pos2| frame.shows_canvas_cursor(position, frame.begins_canvas_drag(pressed_at));
		assert!(!frame.shows_canvas_cursor(over_the_top_ruler, false), "hovered");
		assert!(shows(over_the_top_ruler, pos2(100., 100.)), "pressed in the viewport");
		assert!(shows(over_the_top_ruler, pos2(8., 8.)), "pressed on the corner");
		assert!(!shows(over_the_top_ruler, pos2(900., 300.)), "pressed beside the viewport");
		assert!(frame.shows_canvas_cursor(pos2(100., 100.), false), "over the viewport");

		let beside_the_viewport = pos2(900., 300.);
		assert!(shows(beside_the_viewport, pos2(100., 100.)), "dragged out of the viewport");
		assert!(shows(beside_the_viewport, pos2(8., 8.)), "dragged off a ruler");
	}

	#[test]
	fn a_press_hovers_only_what_it_began_in_until_released() {
		let row = Rect::from_min_size(pos2(100., 0.), vec2(100., 20.));
		let (in_the_row, outside_the_row) = (pos2(110., 10.), pos2(110., 60.));

		let hovered = |events: &[Event]| {
			let ctx = egui::Context::default();
			let mut hovered = false;
			for event in events {
				let input = egui::RawInput {
					screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200., 100.))),
					events: vec![event.clone()],
					..Default::default()
				};
				ctx.run_ui(input, |ui| hovered = hovers(ui, row)).textures_delta.clear();
			}
			hovered
		};

		let over_the_row = Event::PointerMoved(row.center());
		let button = |pos: Pos2, pressed: bool| Event::PointerButton {
			pos,
			button: PointerButton::Primary,
			pressed,
			modifiers: Modifiers::NONE,
		};

		assert!(hovered(&[over_the_row.clone()]), "nothing pressed");
		assert!(hovered(&[button(in_the_row, true), over_the_row.clone()]), "pressed in the row");
		assert!(!hovered(&[button(outside_the_row, true), over_the_row.clone()]), "pressed outside the row");
		assert!(hovered(&[button(outside_the_row, true), over_the_row, button(row.center(), false)]), "released over the row");
	}

	#[test]
	fn a_popovers_tail_covers_what_is_underneath() {
		let frame = FrameState {
			floating_menu_tails: vec![Rect::from_min_size(pos2(394., 302.), vec2(12., 8.))],
			..Default::default()
		};
		assert!(frame.in_floating_menu(pos2(400., 306.)));
	}
}
