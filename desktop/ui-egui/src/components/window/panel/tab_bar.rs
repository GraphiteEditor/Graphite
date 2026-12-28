use super::containers::{name_container, slot, tab_container, tab_group};
use super::drag::{TabBar, TabDrag, calculate_insertion_index, process_events};
use super::style::{SessionButtonStyle, Styles, TabBarStyle, TabStyle, tab_classes};
use super::{CLOSE, DISCONNECTED, INPUT, PanelOutput, PanelProps, SESSION, TAB, TEXT, TabLabel};
use crate::components::editor::{self, Cx, TooltipExt, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::layout::flex::{self, FlexItem};
use crate::components::layout::place;
use crate::components::layout::scrollbar;
use crate::components::widgets::buttons::icon_button;
use crate::components::widgets::inputs::field_input::{self, FieldInputProps};
use crate::stores::panel_drag::{DragHover, PanelBounds};
use crate::stores::tooltip::TooltipContent;
use crate::theme;
use egui::class::{Classes, HasClasses};
use egui::widget_style::WidgetState;
use egui::{Atom, AtomExt, Color32, CursorIcon, Id, IdSalt, Pos2, Rect, Response, Role, Sense, Shape, Ui, UiBuilder, Vec2, Widget, WidgetInfo, pos2, vec2};
use graphite_editor::messages::frontend::utility_types::SessionStatus;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::IconButton;

const NAME: &str = "name";

#[derive(Clone, Default)]
struct TabBarState {
	drag: TabDrag,
	scroll_left: f32,
	rename: Option<Rename>,
}

#[derive(Clone)]
struct Rename {
	tab_id: Option<u64>,
	tab_index: usize,
	initial_name: String,
	text: String,
	focus: bool,
}

impl Rename {
	fn new(tab_index: usize, label: &TabLabel) -> Self {
		Self {
			tab_id: label.id,
			tab_index,
			initial_name: label.name.clone(),
			text: label.name.clone(),
			focus: true,
		}
	}
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_tab_bar(ui: &mut Ui, cx: &mut Cx, panel: Rect, tab_bar: Rect, id: Id, props: &PanelProps, styles: &Styles, output: &mut PanelOutput) {
	let state_id = id.with("tab_bar");
	let mut state: TabBarState = take_state(ui, state_id).unwrap_or_default();
	// The rename follows its tab when the order changes, and ends if the tab was closed, such as by another window
	state.rename = state.rename.take().and_then(|rename| {
		let tab_index = match rename.tab_id {
			Some(id) => props.tab_labels.iter().position(|label| label.id == Some(id))?,
			None => rename.tab_index,
		};
		(tab_index < props.tab_labels.len()).then_some(Rename { tab_index, ..rename })
	});
	if props.actions.rename
		&& let Some(tab_index) = props.begin_rename
		&& let Some(label) = props.tab_labels.get(tab_index)
	{
		state.rename = Some(Rename::new(tab_index, label));
	}
	let name_before_rename = state.rename.as_ref().map(|rename| rename.initial_name.clone());

	let group = tab_bar;
	let (tab_gap, end_space) = (styles.tab_bar.tab_gap, styles.tab_bar.end_space);
	let padding = styles.tab.layout.frame.total_margin().sum().x;
	let renaming = |index: usize| state.rename.as_ref().filter(|rename| rename.tab_index == index).map(|rename| rename.text.as_str());
	let session = |label: &TabLabel| label.session.map(|_| &styles.session);
	let items: Vec<FlexItem> = props
		.tab_labels
		.iter()
		.enumerate()
		.map(|(index, label)| {
			let name = Atom::container(name_container(ui, &styles.tab, label, renaming(index)));
			let natural = atoms::natural_size(ui, tab_container(&styles.tab, session(label), props.tab_close_buttons, name)).x;
			FlexItem {
				min: styles.tab.min_width,
				max: styles.tab.max_width,
				margin_left: padding + if index > 0 { tab_gap } else { 0. },
				..FlexItem::hug(natural - padding)
			}
		})
		.collect();
	let widths = flex::resolve(&items, group.width() - tab_gap - end_space);
	let sizes: Vec<Vec2> = widths.iter().map(|width| vec2(width + padding, styles.tab.layout.min_size.y)).collect();
	let row = tab_group(&styles.tab_bar, &sizes);

	let scroll_before = state.scroll_left;
	scrollbar::scroll_sideways(ui, group, atoms::natural_size(ui, row.clone()).x, &mut state.scroll_left);

	let custom = row.measure(ui, group.size()).paint_at(ui, group.translate(vec2(-state.scroll_left, 0.)));
	let tabs: Vec<Rect> = (0..sizes.len()).filter_map(|index| atoms::custom_rect(&custom, IdSalt::new((TAB, index)))).collect();

	editor::frame(ui.ctx(), |frame| {
		frame.panels.push(PanelBounds {
			panel_id: props.panel_id,
			body: panel,
			tab_bar: props.actions.cross_panel_drop.then(|| (group, tabs.clone())),
			active: props.panel_types.get(props.tab_active_index).copied(),
			tab_types: if props.actions.cross_panel_drop { props.panel_types.clone() } else { Vec::new() },
		})
	});

	let mut bar = TabBar {
		props,
		group,
		tabs,
		buttons: Vec::new(),
	};
	if state.scroll_left != scroll_before && state.drag.dragging && state.drag.insertion.is_some() {
		calculate_insertion_index(&mut state.drag, &bar);
	}

	let mut clipped = ui.new_child(UiBuilder::new().id_salt(id.with("tabs")).max_rect(group));
	clipped.shrink_clip_rect(group);

	let empty_space = clipped.interact(group, id.with("tab-group"), Sense::click_and_drag());
	if props.actions.empty_space && (empty_space.middle_clicked() || empty_space.double_clicked()) {
		output.empty_space_activated = true;
	}

	let close = props.tab_close_buttons.then(|| IconButton {
		icon: "CloseX".to_string(),
		size: styles.tab.close_button as u32,
		tooltip_label: "Close Document".to_string(),
		tooltip_description: "If it has unsaved changes, you're asked whether to save them first.".to_string(),
		..Default::default()
	});
	let mut rename_input = None;
	for (index, label) in props.tab_labels.iter().enumerate() {
		let tab = bar.tabs[index];
		let active = index == props.tab_active_index;
		let tab_id = id.with(("tab", index));
		let response = clipped.interact(tab, tab_id, Sense::click_and_drag());
		let hover = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
		let style: TabStyle = theme::style(&clipped, &tab_classes(props, active), hover);

		let custom = tab_container(&style, session(label), props.tab_close_buttons, slot(NAME, None).atom_shrink(true))
			.measure(&clipped, tab.size())
			.paint_at(&clipped, tab);
		let part = |salt| atoms::custom_rect(&custom, IdSalt::new(salt));
		let (name, session_dot, close_button) = (part(NAME).unwrap_or(Rect::NOTHING), part(SESSION), part(CLOSE));
		bar.buttons.push(session_dot.into_iter().chain(close_button).collect());

		if style.fillet_radius > 0. {
			paint_fillets(&clipped, tab, index > 0, style.fillet_radius, style.layout.frame.fill);
		}
		if !active && (index + 1 == props.tab_labels.len() || index + 1 != props.tab_active_index) {
			let divider = styles.tab_bar.divider;
			let line = Rect::from_center_size(pos2(tab.max.x + divider.width / 2., tab.center().y), vec2(divider.width, styles.tab_bar.divider_height));
			clipped.painter().rect_filled(line, 0, divider.color);
		}

		if let (Some(close), Some(rect)) = (&close, close_button) {
			let close_response = place(&mut clipped, rect, |ui| ui.add(icon_button::IconButton::new(tab_id.with("close"), close)));
			if props.actions.close && (close_response.clicked() || close_response.middle_clicked()) {
				output.closed = Some(index);
			}
		}

		let renaming = state.rename.as_ref().filter(|rename| rename.tab_index == index).map(|rename| rename.text.as_str());
		let custom = name_container(&clipped, &style, label, renaming).measure(&clipped, name.size()).paint_at(&clipped, name);
		let part = |salt| atoms::custom_rect(&custom, IdSalt::new(salt)).unwrap_or(Rect::NOTHING);
		if let Some(rename) = state.rename.as_mut().filter(|rename| rename.tab_index == index) {
			let input_padding = style.rename_input_padding;
			let input = part(INPUT).expand2(vec2(input_padding, 0.));
			rename_input = Some(input);
			let inset = input_padding - field_input::FIELD_MARGIN;
			// Kept with the tab rather than its place, so what's typed goes along when the order changes
			let field_id = rename.tab_id.map_or(tab_id.with("rename"), |renamed_id| id.with(("rename", renamed_id)));
			let field = place(&mut clipped, input, |ui| {
				field_input::FieldInput::new(
					field_id,
					FieldInputProps {
						// The field takes on a changed value, but a name changed meanwhile shouldn't replace what's typed
						value: &rename.initial_name,
						rename: true,
						inset: (inset, inset),
						focus: std::mem::take(&mut rename.focus),
						select_all: true,
						..Default::default()
					},
				)
				.show(ui)
			});
			rename.text = field.text;
			let closes = props.actions.close && field.middle_clicked;
			if let Some(new_name) = field.text_changed {
				output.renamed = Some((index, new_name));
				state.rename = None;
			} else if field.text_change_canceled {
				state.rename = None;
			} else if closes {
				let typed = state.rename.take().map(|rename| rename.text);
				output.renamed = typed.filter(|typed| *typed != label.name).map(|typed| (index, typed));
			}
			if closes {
				output.closed = Some(index);
			}
		} else {
			let text_box = part(TEXT);
			if props.actions.rename && response.double_clicked() && response.interact_pointer_pos().is_some_and(|pointer| text_box.contains(pointer)) {
				state.rename = Some(Rename::new(index, label));
				ui.ctx().request_repaint();
			}
		}

		if props.actions.close && response.middle_clicked() {
			output.closed = Some(index);
		}

		response.on_hover_tooltip(|| TooltipContent::new(&label.tooltip_label, &label.tooltip_description, &None));

		if let (Some(session), Some(button)) = (label.session, session_dot) {
			let session_response = place(&mut clipped, button, |ui| ui.add(SessionButton::new(tab_id.with("session"), session)));
			if props.actions.session && session_response.clicked() {
				output.session_clicked = Some(index);
			}
			if props.actions.close && session_response.middle_clicked() {
				output.closed = Some(index);
			}
		}
	}

	// Leaving the name as it was shouldn't undo a rename made elsewhere meanwhile
	output.renamed = output.renamed.take().filter(|(_, name)| Some(name) != name_before_rename.as_ref());

	process_events(ui, cx, &mut state.drag, &bar, rename_input, output);
	editor::frame(ui.ctx(), |frame| frame.abortable_drag |= state.drag.dragging);

	if state.drag.dragging
		&& let Some((_, left)) = state.drag.insertion
	{
		paint_insertion_mark(ui, panel, tab_bar, left, &styles.tab_bar);
	}
	let store = &cx.stores.panel_drag;
	if !state.drag.dragging
		&& props.actions.cross_panel_drop
		&& store.drag.is_some()
		&& let Some(DragHover::TabBar { panel_id, marker_left, .. }) = store.hover
		&& panel_id == props.panel_id
	{
		paint_insertion_mark(ui, panel, tab_bar, marker_left, &styles.tab_bar);
	}

	keep_state(ui, state_id, state);
}

struct SessionButton {
	id: Id,
	status: SessionStatus,
}

impl SessionButton {
	fn new(id: Id, status: SessionStatus) -> Self {
		Self { id, status }
	}
}

impl Widget for SessionButton {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, status } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let response = ui.interact(rect, id, Sense::click());
		let hover = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
		let classes = Classes::default().with_class_if(DISCONNECTED, matches!(status, SessionStatus::Disconnected));
		let style: SessionButtonStyle = theme::style(ui, &classes, hover);
		let radius = style.size / 2.;
		if response.hovered() {
			ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
		}
		if !style.ring.is_empty() {
			ui.painter().circle_filled(rect.center(), radius + style.ring.width, style.ring.color);
		}
		ui.painter().circle_filled(rect.center(), radius, style.fill);

		let (label, description) = match status {
			SessionStatus::Connected => ("Live session", "Click to open the Collaboration panel."),
			SessionStatus::Disconnected => ("Disconnected from the session", "Reconnecting. Click to open the Collaboration panel."),
		};
		response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
		response.on_hover_tooltip(|| TooltipContent::new(label, description, &None))
	}
}

fn paint_insertion_mark(ui: &Ui, panel: Rect, tab_bar: Rect, left: f32, style: &TabBarStyle) {
	let (stroke, inset) = (style.insertion_mark, style.insertion_mark_inset);
	let mark = Rect::from_min_size(
		pos2(tab_bar.min.x + left + style.insertion_mark_offset, tab_bar.min.y + inset),
		vec2(stroke.width, style.layout.min_size.y - 2. * inset),
	);
	ui.painter().with_clip_rect(panel).rect_filled(mark, 0, stroke.color);
}

fn paint_fillets(ui: &Ui, tab: Rect, left: bool, radius: f32, color: Color32) {
	let bottom = tab.max.y;

	let fillet = |corner: Pos2, center: Pos2| {
		const STEPS: u32 = 16;
		let feather = 0.5 / ui.pixels_per_point();
		let mut mesh = egui::Mesh::default();
		mesh.colored_vertex(corner, color);
		for step in 0..=STEPS {
			let t = step as f32 / STEPS as f32 * std::f32::consts::FRAC_PI_2;
			let outward = vec2((corner.x - center.x).signum() * t.sin(), (corner.y - center.y).signum() * t.cos());
			mesh.colored_vertex(center + outward * (radius + feather), color);
			mesh.colored_vertex(center + outward * (radius - feather), Color32::TRANSPARENT);
		}
		for step in 0..STEPS {
			let (inner, next) = (1 + 2 * step, 3 + 2 * step);
			mesh.add_triangle(0, inner, next);
			mesh.add_triangle(inner, inner + 1, next);
			mesh.add_triangle(inner + 1, next + 1, next);
		}
		ui.painter().add(Shape::mesh(mesh));
	};

	if left {
		fillet(pos2(tab.min.x, bottom), pos2(tab.min.x - radius, bottom - radius));
	}
	fillet(pos2(tab.max.x, bottom), pos2(tab.max.x + radius, bottom - radius));
}

#[cfg(test)]
mod tests {
	use super::super::PanelActions;
	use super::*;
	use crate::stores::Stores;
	use egui::{Event, Modifiers, PointerButton};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graphite_editor::messages::portfolio::utility_types::PanelType;
	use graphite_editor::messages::prelude::Message;

	#[test]
	fn the_session_dot_is_a_button_named_for_the_session_status() {
		let mut harness = Harness::builder().with_size(vec2(100., 100.)).with_context_setup(theme::register).build_ui_state(
			|ui, clicks: &mut usize| {
				let rect = Rect::from_min_size(pos2(10., 10.), Vec2::splat(12.));
				if place(ui, rect, |ui| ui.add(SessionButton::new(Id::unique("session"), SessionStatus::Disconnected))).clicked() {
					*clicks += 1;
				}
			},
			0,
		);
		harness.get_by_label("Disconnected from the session").click();
		harness.run();
		assert_eq!(*harness.state(), 1);
	}

	const FIRST_TAB: Pos2 = pos2(60., 14.);
	const SECOND_TAB: Pos2 = pos2(180., 14.);

	#[derive(Default)]
	struct Bar {
		stores: Stores,
		commands: Vec<Message>,
		context_menu: bool,
		rename: bool,
		begin_rename: Option<usize>,
		asked: Option<usize>,
		names: Option<[String; 2]>,
		session: Option<SessionStatus>,
		close_buttons: bool,
		clicked: Option<usize>,
		closed: Option<usize>,
	}

	fn props(context_menu: bool) -> PanelProps {
		let label = |name: &str| TabLabel {
			name: name.to_string(),
			..Default::default()
		};
		PanelProps {
			panel_id: 1,
			is_document_panel: true,
			panel_types: vec![PanelType::Document, PanelType::Document],
			tab_labels: vec![label("One"), label("Two")],
			tab_active_index: 0,
			tab_close_buttons: false,
			tab_min_widths: true,
			begin_rename: None,
			actions: PanelActions {
				reorder: true,
				context_menu,
				..Default::default()
			},
		}
	}

	fn bar_harness<'a>(context_menu: bool) -> Harness<'a, Bar> {
		Harness::builder()
			.with_size(vec2(600., 100.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, bar: &mut Bar| {
					let mut props = props(bar.context_menu);
					props.actions.rename = bar.rename;
					props.begin_rename = bar.begin_rename;
					if let Some(names) = &bar.names {
						for (label, name) in props.tab_labels.iter_mut().zip(names) {
							label.name.clone_from(name);
						}
					}
					props.tab_labels[1].session = bar.session;
					props.tab_close_buttons = bar.close_buttons;
					props.actions.click = true;
					props.actions.close = true;
					let styles = Styles::of(ui, &props);
					let mut output = PanelOutput::default();
					let mut cx = Cx {
						stores: &mut bar.stores,
						commands: &mut bar.commands,
					};
					let tab_bar = Rect::from_min_size(Pos2::ZERO, vec2(600., 28.));
					show_tab_bar(ui, &mut cx, tab_bar.with_max_y(100.), tab_bar, Id::unique("panel"), &props, &styles, &mut output);
					bar.asked = bar.asked.or(output.context_menu_requested);
					bar.clicked = bar.clicked.or(output.clicked);
					bar.closed = bar.closed.or(output.closed);
				},
				Bar { context_menu, ..Default::default() },
			)
	}

	fn press(harness: &mut Harness<Bar>, position: Pos2, button: PointerButton) {
		harness.event(Event::PointerMoved(position));
		harness.event(Event::PointerButton {
			pos: position,
			button,
			pressed: true,
			modifiers: Modifiers::NONE,
		});
		harness.run();
	}

	fn asked_after_a_right_press(harness: &mut Harness<Bar>, position: Pos2) -> Option<usize> {
		harness.state_mut().asked = None;
		press(harness, position, PointerButton::Secondary);
		harness.state().asked
	}

	#[test]
	fn a_right_press_on_a_tab_asks_for_its_menu() {
		let mut harness = bar_harness(true);
		harness.run();
		assert_eq!(asked_after_a_right_press(&mut harness, SECOND_TAB), Some(1));
		assert_eq!(asked_after_a_right_press(&mut harness, pos2(500., 14.)), None, "beside the tabs");
	}

	#[test]
	fn a_right_press_ending_a_tab_drag_opens_no_menu() {
		let mut harness = bar_harness(true);
		harness.run();
		press(&mut harness, FIRST_TAB, PointerButton::Primary);
		harness.event(Event::PointerMoved(FIRST_TAB + vec2(30., 0.)));
		harness.run();
		assert_eq!(asked_after_a_right_press(&mut harness, SECOND_TAB), None);
		assert_eq!(asked_after_a_right_press(&mut harness, SECOND_TAB), Some(1), "once the drag has ended");
	}

	#[test]
	fn a_right_press_ending_a_drag_begun_in_the_same_pass_opens_no_menu() {
		let mut harness = bar_harness(true);
		harness.run();
		press(&mut harness, FIRST_TAB, PointerButton::Primary);
		harness.input_mut().events.extend([
			Event::PointerMoved(FIRST_TAB + vec2(30., 0.)),
			Event::PointerButton {
				pos: SECOND_TAB,
				button: PointerButton::Secondary,
				pressed: true,
				modifiers: Modifiers::NONE,
			},
		]);
		harness.run();
		assert_eq!(harness.state().asked, None);
	}

	#[test]
	fn a_left_press_on_a_tab_is_ignored_while_another_button_is_held() {
		let clicked_after = |buttons: &[PointerButton]| {
			let mut harness = bar_harness(false);
			harness.run();
			for &button in buttons {
				press(&mut harness, SECOND_TAB, button);
			}
			harness.state().clicked
		};
		assert_eq!(clicked_after(&[PointerButton::Middle, PointerButton::Primary]), None);
		assert_eq!(clicked_after(&[PointerButton::Primary]), Some(1));
	}

	#[test]
	fn a_group_without_the_action_opens_no_tab_menu() {
		let mut harness = bar_harness(false);
		harness.run();
		assert_eq!(asked_after_a_right_press(&mut harness, SECOND_TAB), None);
	}

	#[test]
	fn a_tab_bar_begins_the_rename_it_is_asked_for_only_with_the_rename_action() {
		for rename in [false, true] {
			let mut harness = bar_harness(false);
			harness.state_mut().rename = rename;
			harness.state_mut().begin_rename = Some(1);
			harness.step();
			let field = harness.query_by_role(Role::TextInput).map(|field| field.value());
			assert_eq!(field, rename.then(|| Some("Two".to_string())));
		}
	}

	#[test]
	fn the_rename_field_of_a_name_longer_than_its_tab_ends_before_the_close_button() {
		let mut harness = bar_harness(false);
		harness.state_mut().rename = true;
		harness.state_mut().begin_rename = Some(0);
		harness.state_mut().names = Some(["Long name ".repeat(12), "Another long name ".repeat(12)]);
		harness.state_mut().close_buttons = true;
		harness.step();

		let field = harness.get_by_role(Role::TextInput).rect();
		let close_button = harness.get_all_by_label("Close Document").map(|button| button.rect().min.x).fold(f32::INFINITY, f32::min);
		assert!(field.width() > 100., "it fills the room for the name");
		assert!(field.max.x < close_button);
	}

	#[test]
	fn a_name_changed_during_its_rename_keeps_what_was_typed() {
		let mut harness = bar_harness(false);
		harness.state_mut().rename = true;
		harness.state_mut().begin_rename = Some(1);
		harness.step();
		harness.state_mut().begin_rename = None;
		harness.step();

		harness.event(Event::Text("Typed".into()));
		harness.step();
		harness.state_mut().names = Some(["One".to_string(), "Changed".to_string()]);
		harness.step();
		assert_eq!(harness.get_by_role(Role::TextInput).value().as_deref(), Some("Typed"));
	}

	fn closed_by_a_middle_click(harness: &mut Harness<Bar>, position: Pos2) -> Option<usize> {
		let button = |pressed| Event::PointerButton {
			pos: position,
			button: PointerButton::Middle,
			pressed,
			modifiers: Modifiers::NONE,
		};
		harness.input_mut().events.extend([Event::PointerMoved(position), button(true)]);
		harness.step();
		harness.input_mut().events.push(button(false));
		harness.step();
		harness.state().closed
	}

	#[test]
	fn a_middle_click_on_the_session_dot_closes_its_tab() {
		let mut harness = bar_harness(false);
		harness.state_mut().session = Some(SessionStatus::Connected);
		harness.step();

		let dot = harness.get_by_label("Live session").rect().center();
		assert_eq!(closed_by_a_middle_click(&mut harness, dot), Some(1));
	}

	#[test]
	fn a_middle_click_on_the_rename_field_closes_its_tab_and_ends_the_rename() {
		let mut harness = bar_harness(false);
		harness.state_mut().rename = true;
		harness.state_mut().begin_rename = Some(1);
		harness.step();
		harness.state_mut().begin_rename = None;
		harness.step();

		let field = harness.get_by_role(Role::TextInput).rect().center();
		assert_eq!(closed_by_a_middle_click(&mut harness, field), Some(1));
		harness.step();
		assert!(harness.query_by_role(Role::TextInput).is_none());
	}
}
