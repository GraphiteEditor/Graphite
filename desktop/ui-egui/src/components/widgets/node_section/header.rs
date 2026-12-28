use super::pointer_events;
use super::style::NodeSectionStyle;
use crate::components::editor::{self, Cx, TooltipExt};
use crate::components::layout::atoms;
use crate::components::layout::flex::{self, FlexItem};
use crate::components::layout::place;
use crate::components::panels::inspector::SectionHeader;
use crate::components::widgets::buttons::icon_button;
use crate::components::widgets::labels::{icon_label, progress_bar, text_label};
use crate::icons::{ICON_DRAG_GRIP, ICON_DRAG_GRIP_HOVER, IconFill};
use crate::stores::tooltip::TooltipContent;
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, Id, IdSalt, Rect, Sense, TextWrapMode, Ui, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutTarget, NodeSection};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::IconButton;
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;
use graphite_wasm_wrapper::EditorCommand;

const BUTTON_SIZE: u32 = 24;

const ICON: &str = "icon_slot";
const NAME: &str = "name";
const PROGRESS: &str = "progress";
const CANCEL: &str = "cancel";
const VISIBILITY: &str = "visibility";
const TRASH: &str = "trash";
const PIN: &str = "pin";
const GRIP: &str = "drag_grip";

fn header_group<'a>(align2: Align2) -> ContainerAtom<'a> {
	ContainerAtom::new(()).gap(0.).align2(align2).wrap_mode(TextWrapMode::Extend)
}

fn slot<'a>(name: &'static str, size: Vec2, align2: Align2) -> Atom<'a> {
	Atom::custom(IdSalt::new(name), size).atom_align(align2)
}

fn header_title<'a>(style: &NodeSectionStyle, name_width: f32, progress_width: Option<f32>) -> ContainerAtom<'a> {
	let mut container = header_group(Align2::LEFT_TOP);
	container.push_right(slot(ICON, style.icon_slot, Align2::LEFT_TOP));
	container.push_right(Atom::default().atom_size(vec2(style.name_margin, 0.)));
	container.push_right(slot(NAME, vec2(name_width, style.name_height), Align2::LEFT_CENTER));
	if let Some(progress_width) = progress_width {
		container.push_right(Atom::default().atom_size(vec2(style.progress_margin, 0.)));
		container.push_right(slot(PROGRESS, vec2(progress_width, style.header_height), Align2::LEFT_TOP));
	}
	container
}

fn header_buttons<'a>(style: &NodeSectionStyle, buttons: [(&'static str, bool); 4], grip: bool) -> ContainerAtom<'a> {
	let mut container = header_group(Align2::RIGHT_TOP);
	for (button, shown) in buttons {
		if shown {
			container.push_right(slot(button, Vec2::splat(BUTTON_SIZE as f32), Align2::LEFT_TOP));
		}
	}
	if grip {
		container.push_right(slot(GRIP, style.drag_grip, Align2::LEFT_TOP));
	}
	container
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_header(
	ui: &mut Ui,
	cx: &mut Cx,
	section: &NodeSection,
	style: &NodeSectionStyle,
	target: LayoutTarget,
	id: Id,
	header: Rect,
	expandable: bool,
	expanded: bool,
	highlighted: bool,
	header_hovered: bool,
	buttons_shown: bool,
	reorderable: bool,
) {
	let sense = if reorderable { Sense::click_and_drag() } else { Sense::click() };
	let response = ui.interact(header, id.with("header"), sense);

	let buttons = [
		(CANCEL, section.progress.is_some()),
		(VISIBILITY, !section.visible || buttons_shown),
		(TRASH, buttons_shown),
		(PIN, section.pinned || buttons_shown),
	];
	let end = header_buttons(style, buttons, reorderable).measure(ui, header.size()).paint_at(ui, header);
	let buttons_left = end.first().map_or(header.max.x, |(_, button)| button.min.x);

	let title = header.with_min_x(header.min.x + style.wire_center - style.icon_slot.x / 2.);
	let name_left = title.min.x + style.icon_slot.x + style.name_margin;
	let name_room = (buttons_left - name_left).max(0.);
	let name_width = text_label::measure(ui, &section.name);
	let (name_width, progress_width) = match section.progress {
		Some(_) => {
			let bar = FlexItem {
				margin_left: style.progress_margin,
				..progress_bar::flex()
			};
			let widths = flex::resolve(&[FlexItem::hug(name_width), bar], (name_room - style.progress_margin).max(0.));
			(widths[0], Some(widths[1]))
		}
		None => (name_width.min(name_room), None),
	};
	let start = header_title(style, name_width, progress_width).measure(ui, title.size()).paint_at(ui, title);
	let button = |name| atoms::custom_rect(&end, IdSalt::new(name));
	let (cancel, visibility, trash, pin, grip) = (button(CANCEL), button(VISIBILITY), button(TRASH), button(PIN), button(GRIP));

	if let Some(icon_slot) = atoms::custom_rect(&start, IdSalt::new(ICON)) {
		if highlighted {
			icon_label::paint_expand_arrow(ui.painter(), Rect::from_center_size(icon_slot.center(), style.expand_arrow), expandable, header_hovered, expanded);
		} else if let Some(icon) = &section.icon {
			icon_label::paint(ui, icon, icon_slot, style.icon_tint, false);
		}
		if expandable {
			let slot_response = ui.interact(icon_slot, id.with("icon_slot"), Sense::hover());
			let (label, description) = if expanded {
				(
					"Collapse (All)",
					"Hide this node's parameters. (To also collapse every node nested within, perform the shortcut shown.)",
				)
			} else {
				("Expand (All)", "Show this node's parameters. (To also expand every node nested within, perform the shortcut shown.)")
			};
			let shortcut = cx.stores.tooltip.alt_click_shortcut.clone();
			slot_response.on_hover_tooltip(|| TooltipContent::new(label, description, &shortcut));
		}
	}

	let name = TextLabel {
		value: section.name.clone(),
		tooltip_label: section.name.clone(),
		tooltip_description: section.description.clone(),
		..Default::default()
	};
	if let Some(name_rect) = atoms::custom_rect(&start, IdSalt::new(NAME)).filter(|name_rect| name_rect.width() > 0.) {
		place(ui, name_rect, |ui| ui.add(text_label::TextLabel::new(id.with("name"), &name).ellipsis(true)));
	}
	if let Some(progress_rect) = atoms::custom_rect(&start, IdSalt::new(PROGRESS)) {
		place(ui, progress_rect, |ui| ui.add(progress_bar::ProgressBar::new(id.with("progress"), section.progress)));
	}

	let mut on_button = false;
	let mut on_disabled_button = false;
	let mut show_button = |ui: &mut Ui, name: &str, rect: Rect, button: &IconButton| {
		let response = place(ui, rect, |ui| ui.add(icon_button::IconButton::new(id.with(name), button)));
		on_button |= response.contains_pointer();
		on_disabled_button |= button.disabled && response.contains_pointer();
		response.clicked()
	};
	if let Some(rect) = cancel {
		let button = IconButton {
			icon: "Close".to_string(),
			size: BUTTON_SIZE,
			tooltip_description: "Stop the work in progress, keeping its result so far.".to_string(),
			..Default::default()
		};
		if show_button(ui, "cancel", rect, &button) {
			cx.send(EditorCommand::CancelNodeWork { id: section.id });
		}
	}
	if let Some(rect) = visibility {
		let button = IconButton {
			icon: if section.visible { "EyeVisible" } else { "EyeHidden" }.to_string(),
			hover_icon: Some(if section.visible { "EyeHide" } else { "EyeShow" }.to_string()),
			size: BUTTON_SIZE,
			disabled: section.disabled,
			tooltip_label: if section.visible { "Hide Node" } else { "Show Node" }.to_string(),
			tooltip_description: if section.visible { "Hide this node." } else { "Show this node." }.to_string(),
			..Default::default()
		};
		if show_button(ui, "visibility", rect, &button) {
			cx.send(EditorCommand::ToggleNodeVisibilityInspector { id: section.id });
		}
	}
	if let Some(rect) = trash {
		let button = IconButton {
			icon: "Trash".to_string(),
			size: BUTTON_SIZE,
			disabled: section.disabled,
			tooltip_label: "Delete Node".to_string(),
			tooltip_description: "Delete this node from the layer chain.".to_string(),
			..Default::default()
		};
		if show_button(ui, "trash", rect, &button) {
			cx.send(EditorCommand::DeleteNode { id: section.id });
		}
	}
	if let Some(rect) = pin {
		let button = IconButton {
			icon: if section.pinned { "PinActive" } else { "PinInactive" }.to_string(),
			size: BUTTON_SIZE,
			disabled: section.disabled,
			tooltip_label: if section.pinned { "Unpin Node" } else { "Pin Node" }.to_string(),
			tooltip_description: if section.pinned {
				"Unpin this node so it's no longer shown here when nothing is selected."
			} else {
				"Pin this node so it's shown here when nothing is selected."
			}
			.to_string(),
			..Default::default()
		};
		if show_button(ui, "pin", rect, &button) {
			cx.send(EditorCommand::SetNodePinned {
				id: section.id,
				pinned: !section.pinned,
			});
		}
	}

	let grip_response = grip.map(|grip| {
		let grip_response = ui.interact(grip, id.with("drag_grip"), Sense::click_and_drag());
		let dots = if grip_response.hovered() { ICON_DRAG_GRIP_HOVER } else { ICON_DRAG_GRIP };
		let rect = Rect::from_min_size(grip.min + style.drag_grip_dots_offset, style.drag_grip_dots_size);
		icon_label::paint_sized(&ui.painter_at(grip), dots, rect, IconFill::Own, Color32::WHITE, 0);
		grip_response.on_hover_tooltip(|| TooltipContent {
			description: "Drag to reorder this node.".to_string(),
			..Default::default()
		})
	});

	if reorderable && pointer_events(ui, target) {
		let pressed = ui.input(|input| input.pointer.primary_pressed().then(|| input.pointer.press_origin()).flatten());
		if let Some(origin) = pressed
			&& !on_button
			&& (response.hovered() || grip_response.as_ref().is_some_and(|grip| grip.hovered()))
		{
			editor::frame(ui.ctx(), |frame| frame.section_press = Some((section.id, origin)));
		}
	}

	if target == LayoutTarget::Inspector && !section.disabled && pointer_events(ui, target) {
		let section_header = SectionHeader {
			node_id: section.id,
			rect: header.intersect(ui.clip_rect()),
			visible: section.visible,
		};
		editor::frame(ui.ctx(), |frame| {
			frame.middle_press_targets.push(section_header.rect);
			frame.section_headers.push(section_header);
		});
	}

	if response.clicked() && !on_disabled_button && expandable && !(target == LayoutTarget::Inspector && editor::frame(ui.ctx(), |frame| frame.section_click_suppressed)) {
		let modifiers = ui.input(|input| input.modifiers);
		cx.send(EditorCommand::ToggleNodeInspectorSectionExpanded {
			id: section.id,
			recursive: modifiers.alt || modifiers.command,
		});
	}
}

#[cfg(test)]
mod tests {
	use super::super::show;
	use crate::components::editor::{self, Cx};
	use crate::stores::Stores;
	use crate::theme;
	use egui::{Pos2, Rect, Role, vec2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;
	use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutGroup, LayoutTarget, NodeSection};
	use graphite_editor::messages::prelude::Message;
	use graphite_wasm_wrapper::EditorCommand;

	const NODE: u64 = 7;

	struct Inspector {
		stores: Stores,
		commands: Vec<Message>,
		section: NodeSection,
	}

	fn section(progress: Option<f64>) -> NodeSection {
		let LayoutGroup::NodeSection(mut section) = LayoutGroup::section("Blur", None, "", true, false, false, NODE, Layout(vec![LayoutGroup::row(Vec::new())])) else {
			unreachable!("a section is made as a node section")
		};
		section.progress = progress;
		section
	}

	fn inspector<'a>(progress: Option<f64>) -> Harness<'a, Inspector> {
		Harness::builder()
			.with_size(vec2(300., 100.))
			.with_accessibility_check(false)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, inspector: &mut Inspector| {
					let mut cx = Cx {
						stores: &mut inspector.stores,
						commands: &mut inspector.commands,
					};
					show(ui, &mut cx, &inspector.section, LayoutTarget::Inspector, None);
				},
				Inspector {
					stores: Stores::default(),
					commands: Vec::new(),
					section: section(progress),
				},
			)
	}

	fn buttons(harness: &Harness<Inspector>) -> Vec<Rect> {
		let mut buttons: Vec<Rect> = harness.get_all_by_role(Role::Button).map(|button| button.rect()).collect();
		buttons.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
		buttons
	}

	#[test]
	fn a_section_shows_a_progress_bar_and_a_stop_button_only_while_its_node_has_work_in_progress() {
		let harness = inspector(None);
		assert!(harness.query_by_role(Role::ProgressIndicator).is_none());
		assert!(harness.query_by_role(Role::Button).is_none());
		let harness = inspector(Some(0.5));
		assert!(harness.query_by_role(Role::ProgressIndicator).is_some());
		assert_eq!(buttons(&harness).len(), 1);
	}

	#[test]
	fn the_progress_bar_fills_the_header_between_the_name_and_the_stop_button() {
		let harness = inspector(Some(0.5));
		let name = harness.get_by_value("Blur").rect();
		let bar = harness.get_by_role(Role::ProgressIndicator).rect();
		assert_eq!(bar.min.x, name.max.x + 16.);
		assert_eq!(bar.max.x, buttons(&harness)[0].min.x - 16.);
	}

	#[test]
	fn the_stop_button_stops_the_work_without_toggling_the_section() {
		let mut harness = inspector(Some(0.5));
		harness.get_by_role(Role::Button).hover();
		harness.run();
		let stop = buttons(&harness)[0];
		harness.hover_at(stop.center());
		harness.drag_at(stop.center());
		harness.drop_at(stop.center());
		harness.run();
		assert_eq!(harness.state().commands, [Message::from(EditorCommand::CancelNodeWork { id: NODE })]);
	}

	#[test]
	fn a_section_shows_its_buttons_under_a_press_only_if_the_press_began_in_it() {
		for (pressed_in_the_section, shown) in [(true, 3), (false, 0)] {
			let mut harness = inspector(None);
			let name = harness.get_by_value("Blur").rect().center();
			let start = if pressed_in_the_section { name } else { Pos2::new(name.x, 98.) };
			harness.hover_at(start);
			harness.run();
			harness.drag_at(start);
			harness.hover_at(name + vec2(4., 0.));
			harness.step();
			harness.step();
			assert_eq!(harness.query_all_by_role(Role::Button).count(), shown, "pressed in the section: {pressed_in_the_section}");
		}
	}

	#[test]
	fn pressing_a_header_button_does_not_pick_up_a_reorderable_section() {
		let press = |harness: &mut Harness<Inspector>, at: Pos2| {
			harness.hover_at(at);
			harness.run();
			harness.drag_at(at);
			harness.step();
			let pressed = editor::frame(&harness.ctx, |frame| frame.section_press);
			harness.drop_at(at);
			harness.run();
			pressed
		};
		for disabled in [false, true] {
			let mut harness = inspector(Some(0.5));
			harness.state_mut().section.draggable = true;
			harness.state_mut().section.disabled = disabled;
			harness.get_by_role(Role::Button).hover();
			harness.run();
			let buttons = buttons(&harness);
			assert_eq!(buttons.len(), 4);
			let name = harness.get_by_value("Blur").rect().center();
			assert_eq!(press(&mut harness, name), Some((NODE, name)));
			for button in buttons {
				assert_eq!(press(&mut harness, button.center()), None, "disabled: {disabled}");
			}
		}
	}
}
