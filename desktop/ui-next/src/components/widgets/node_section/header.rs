use super::pointer_events;
use super::style::NodeSectionStyle;
use crate::components::editor::{self, Cx, TooltipExt};
use crate::components::layout::atoms;
use crate::components::layout::place;
use crate::components::widgets::buttons::icon_button;
use crate::components::widgets::labels::{icon_label, text_label};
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

fn header_title<'a>(style: &NodeSectionStyle, name_width: f32) -> ContainerAtom<'a> {
	let mut container = header_group(Align2::LEFT_TOP);
	container.push_right(slot(ICON, style.icon_slot, Align2::LEFT_TOP));
	container.push_right(Atom::default().atom_size(vec2(style.name_margin, 0.)));
	container.push_right(slot(NAME, vec2(name_width, style.name_height), Align2::LEFT_CENTER));
	container
}

fn header_buttons<'a>(style: &NodeSectionStyle, buttons: [(&'static str, bool); 3], grip: bool) -> ContainerAtom<'a> {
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

	let buttons = [(VISIBILITY, !section.visible || buttons_shown), (TRASH, buttons_shown), (PIN, section.pinned || buttons_shown)];
	let end = header_buttons(style, buttons, reorderable).measure(ui, header.size()).paint_at(ui, header);
	let buttons_left = end.first().map_or(header.max.x, |(_, button)| button.min.x);

	let title = header.with_min_x(header.min.x + style.wire_center - style.icon_slot.x / 2.);
	let name_left = title.min.x + style.icon_slot.x + style.name_margin;
	let name_width = text_label::measure(ui, &section.name).min((buttons_left - name_left).max(0.));
	let start = header_title(style, name_width).measure(ui, title.size()).paint_at(ui, title);
	let button = |name| atoms::custom_rect(&end, IdSalt::new(name));
	let (visibility, trash, pin, grip) = (button(VISIBILITY), button(TRASH), button(PIN), button(GRIP));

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

	let mut on_disabled_button = false;
	let mut show_button = |ui: &mut Ui, name: &str, rect: Rect, button: &IconButton| {
		let response = place(ui, rect, |ui| ui.add(icon_button::IconButton::new(id.with(name), button)));
		on_disabled_button |= button.disabled && response.contains_pointer();
		response.clicked()
	};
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
			&& (response.hovered() || grip_response.as_ref().is_some_and(|grip| grip.hovered()))
		{
			editor::frame(ui.ctx(), |frame| frame.section_press = Some((section.id, origin)));
		}
	}

	if response.clicked() && !on_disabled_button && expandable && !(target == LayoutTarget::Inspector && editor::frame(ui.ctx(), |frame| frame.section_click_suppressed)) {
		let modifiers = ui.input(|input| input.modifiers);
		cx.send(EditorCommand::ToggleNodeInspectorSectionExpanded {
			id: section.id,
			recursive: modifiers.alt || modifiers.command,
		});
	}
}
