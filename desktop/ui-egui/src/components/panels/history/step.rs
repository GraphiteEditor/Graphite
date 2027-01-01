use super::parts::{Chip, Tag, chip_size, marker_size, paint_marker, show_text_field, tag_size};
use super::rows::{faded_ui, paint_dot, paint_row, row_rect, text_column_width};
use super::style::{HistoryExpandStyle, HistoryRowStyle, ICON_BUTTON_SIZE, hover_state};
use super::text::{author_label, count, line, text_column, truthy, when};
use super::wrap::{WrapItem, wrap};
use super::{ABANDONED, ANONYMOUS, BRANCHES, HEAD, ICON, LABEL, NAME, NAMED, OpenField, PREVIEWED, Shared, State, TAG, TAGS, UNDONE, slot, space};
use crate::components::editor::{self, Cx, TooltipExt};
use crate::components::layout::atoms;
use crate::components::layout::place;
use crate::components::widgets::buttons::icon_button;
use crate::components::widgets::labels::icon_label;
use crate::stores::tooltip::TooltipContent;
use crate::theme;
use crate::utility_functions::colors::color32_from_css;
use egui::class::{Classes, HasClasses};
use egui::widget_style::WidgetState;
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, CursorIcon, Id, IdSalt, Pos2, Rect, Response, Sense, TextWrapMode, Ui, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::IconButton;
use graphite_editor::messages::portfolio::history::utility_types::{HistoryBranch, HistoryRow};
use graphite_wasm_wrapper::EditorCommand;

fn row_actions<'a>(style: &HistoryRowStyle, name: Vec2, tag: Vec2, icons: usize) -> ContainerAtom<'a> {
	let layout = &style.actions;
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(layout.frame).min_size(layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	container.push_right(Atom::custom(IdSalt::new(NAME), name).atom_align(Align2::LEFT_CENTER));
	container.push_right(Atom::custom(IdSalt::new(TAG), tag).atom_align(Align2::LEFT_CENTER));
	for index in 0..icons {
		container.push_right(Atom::custom(IdSalt::new((ICON, index)), style.icon_button).atom_align(Align2::LEFT_TOP));
	}
	container
}

enum TagItem<'a> {
	Marker(&'static str),
	Tag(&'a str),
	Input,
}

struct StepLayout<'a> {
	text: ContainerAtom<'a>,
	tags: Vec<(TagItem<'a>, Rect)>,
	branches: Vec<Rect>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show_step_row(ui: &mut Ui, cx: &mut Cx, id: Id, top_left: Pos2, width: f32, row: &HistoryRow, shared: &Shared, state: &mut State) -> f32 {
	let history = shared.history;
	let collaborating = history.collaborating;
	let head = row.head && !shared.pending_head;
	let previewed = history.previewing.as_deref() == Some(row.id.as_str());
	let renaming = state.renaming.as_ref().is_some_and(|field| field.id == row.id);
	let tagging = state.tagging.as_ref().is_some_and(|field| field.id == row.id);

	let classes = Classes::default()
		.with_class_if(HEAD, head)
		.with_class_if(PREVIEWED, previewed)
		.with_class_if(UNDONE, row.undone)
		.with_class_if(ABANDONED, row.abandoned)
		.with_class_if(NAMED, row.named)
		.with_class_if(ANONYMOUS, row.anonymous);
	let style: HistoryRowStyle = theme::style(ui, &classes, WidgetState::Inactive);
	let (text_style, meta) = (&style.layout.text_style, &style.meta);

	let name_chip = chip_size(ui, "Name");
	let tag_chip = chip_size(ui, "Tag");
	let icons: Vec<IconButton> = if row.undone || row.abandoned {
		let description = if row.undone {
			"Redo up to and including this step."
		} else {
			"Do this step again on top of the current line."
		};
		vec![IconButton::new("HistoryRedo", ICON_BUTTON_SIZE).tooltip_label("Bring back").tooltip_description(description)]
	} else {
		let mut icons = Vec::new();
		if !row.head {
			let description = if collaborating {
				"Move everyone's document back to this step. The steps since stay as a branch."
			} else {
				"Move the document back to this step. The steps since stay as a branch."
			};
			icons.push(IconButton::new("HistoryUndo", ICON_BUTTON_SIZE).tooltip_label("Go back to here").tooltip_description(description));
		}
		icons.push(
			IconButton::new("Trash", ICON_BUTTON_SIZE)
				.tooltip_label("Remove this step")
				.tooltip_description("Take this step out and keep the ones after it."),
		);
		icons
	};
	let actions_width = atoms::natural_size(ui, row_actions(&style, name_chip, tag_chip, icons.len())).x;
	let width_of_text = text_column_width(ui, &style, width, Some(actions_width));

	let label = if renaming {
		slot(IdSalt::new(LABEL), vec2(width_of_text, style.field_height))
	} else {
		line(ui, &style, width_of_text, &[(&row.label, text_style.font_id.clone(), text_style.color)])
	};

	let mut rest = Vec::new();
	if truthy(row.time) {
		rest.push(when(row.time, shared.now));
	}
	rest.push(count(row.deltas, "change", "changes"));
	let rest = rest.join(" · ");
	let meta_line = if collaborating || !row.mine {
		let author = author_label(&row.author, row.mine);
		let rest = format!(" · {rest}");
		line(ui, &style, width_of_text, &[(&author, style.author.clone(), meta.color), (&rest, meta.font_id.clone(), meta.color)])
	} else {
		line(ui, &style, width_of_text, &[(&rest, meta.font_id.clone(), meta.color)])
	};

	let layout = layout_step(ui, &style, width_of_text, row, head, tagging, [label, meta_line]);
	let text_height = atoms::natural_size(ui, layout.text.clone()).y;
	let rect = row_rect(ui, &style, top_left, width, text_height, Some(actions_width));

	let response = ui.interact(rect, id, Sense::click());
	let hovered = editor::hovers(ui, rect);
	if hovered {
		ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
	}

	let frame = paint_row(ui, &theme::style(ui, &classes, hover_state(hovered)), rect, text_height, Some(actions_width));

	let expand_id = id.with("expand");
	let branch_id = |branch: &HistoryBranch| id.with(("branch", &branch.id));

	if row.deltas > 1 {
		let expand = ui.interact(frame.gutter, expand_id, Sense::click());
		focus_if_pressed(state, &expand);

		let expand_hovered = expand.hovered();
		if expand_hovered {
			ui.ctx().set_cursor_icon(CursorIcon::Default);
		}

		let button: HistoryExpandStyle = theme::style(ui, &Classes::default(), hover_state(expand_hovered));
		if button.frame.fill != Color32::TRANSPARENT {
			ui.painter().rect_filled(frame.gutter, button.frame.corner_radius, button.frame.fill);
		}
		let arrow = Rect::from_center_size(frame.gutter.center(), button.arrow);
		icon_label::paint_expand_arrow(ui.painter(), arrow, true, expand_hovered, row.expanded);
		let label = if row.expanded { "Hide the changes" } else { "Show the changes" };
		let expand = expand.on_hover_tooltip(|| TooltipContent::new(label, "List the individual changes grouped into this step.", &None));
		if expand.clicked() {
			cx.send(EditorCommand::ExpandHistoryInteraction {
				id: row.id.clone(),
				expanded: !row.expanded,
			});
		}
	}

	let mut faded = faded_ui(ui, frame.rect, style.opacity);
	if collaborating || !row.mine {
		paint_dot(&faded, &style, frame.rail, color32_from_css(&row.color));
	}
	let lines = layout.text.measure(&faded, frame.text.size()).paint_at(&faded, frame.text);
	let line_rect = |name: &str| atoms::custom_rect(&lines, IdSalt::new(name));

	let mut controls = vec![frame.actions];
	if row.deltas > 1 {
		controls.push(frame.gutter);
	}
	controls.extend([LABEL, TAGS, BRANCHES].into_iter().filter_map(line_rect));
	let on_control = response.interact_pointer_pos().is_some_and(|position| controls.iter().any(|control| control.contains(position)));
	if response.clicked() && !on_control && !previewed {
		let shows_current = row.head && !shared.pending_head;
		cx.send(EditorCommand::PreviewHistoryInteraction {
			id: (!shows_current).then(|| row.id.clone()),
		});
	}
	if response.double_clicked() && !on_control && !collaborating {
		cx.send(EditorCommand::GoBackToHistoryInteraction { id: row.id.clone() });
	}

	if let Some(rect) = line_rect(LABEL) {
		let field_id = id.with("rename");
		let value = if row.named { row.label.as_str() } else { "" };
		let field = state.renaming.as_mut().expect("renaming");
		let tooltip = TooltipContent::new("Step Name", "Replaces the automatically generated name. Leave it empty to go back to that name.", &None);
		let output = place(&mut faded, rect, |ui| show_text_field(ui, field_id, value, &row.label, false, !field.focused, tooltip));
		let was_focused = std::mem::replace(&mut field.focused, true);
		if let Some(label) = output.committed {
			cx.send(EditorCommand::RenameHistoryInteraction { id: row.id.clone(), label });
		}
		if output.closed || (was_focused && !output.editing) {
			state.renaming = None;
		}
	}

	let at = |name: &str, rect: Rect| line_rect(name).map_or(rect, |line| rect.translate(line.min.to_vec2()));
	for (item, rect) in &layout.tags {
		let rect = at(TAGS, *rect);
		match item {
			TagItem::Marker(text) => paint_marker(&mut faded, rect, text),
			TagItem::Tag(tag) => {
				if place(&mut faded, rect, |ui| ui.add(Tag::new(id.with(("tag", *tag)), tag, width_of_text))).clicked() {
					cx.send(EditorCommand::TagHistoryInteraction {
						id: row.id.clone(),
						tag: tag.to_string(),
						on: false,
					});
				}
			}
			TagItem::Input => {
				let Some(field) = state.tagging.as_mut() else { continue };
				let output = place(&mut faded, rect, |ui| {
					show_text_field(ui, id.with("tag_input"), "", "Tag name", true, !field.focused, TooltipContent::default())
				});
				let was_focused = std::mem::replace(&mut field.focused, true);
				if let Some(tag) = output.committed
					&& !tag.trim().is_empty()
				{
					cx.send(EditorCommand::TagHistoryInteraction { id: row.id.clone(), tag, on: true });
				}
				if output.closed || (was_focused && !output.editing) {
					state.tagging = None;
				}
			}
		}
	}

	for (branch, rect) in row.branches.iter().zip(&layout.branches) {
		let label = format!("↳ {}", branch.label);
		let chip = Chip::new(branch_id(branch), &label, "Show this branch").tooltip_description("List the steps of this branch here. The document itself doesn't change.");
		let response = place(&mut faded, at(BRANCHES, *rect), |ui| ui.add(chip));
		focus_if_pressed(state, &response);
		if response.clicked() {
			cx.send(EditorCommand::FollowHistoryBranch { id: Some(branch.id.clone()) });
		}
	}

	let button_focused = state.focused_button.is_some_and(|focused| {
		let expand_focused = row.deltas > 1 && focused == expand_id;
		expand_focused || row.branches.iter().any(|branch| focused == branch_id(branch)) || icons.iter().any(|button| focused == id.with(&button.icon))
	});
	if hovered || renaming || tagging || button_focused {
		let custom = row_actions(&style, name_chip, tag_chip, icons.len()).measure(ui, frame.actions.size()).paint_at(ui, frame.actions);
		let slot = |id: IdSalt| atoms::custom_rect(&custom, id).unwrap_or(Rect::NOTHING);
		if place(ui, slot(IdSalt::new(NAME)), |ui| ui.add(Chip::new(id.with("name"), "Name", "Name this step"))).clicked() {
			state.renaming = Some(OpenField::new(&row.id));
		}
		if place(ui, slot(IdSalt::new(TAG)), |ui| ui.add(Chip::new(id.with("tag"), "Tag", "Tag this step"))).clicked() {
			state.tagging = Some(OpenField::new(&row.id));
		}
		for (index, button) in icons.iter().enumerate() {
			let rect = slot(IdSalt::new((ICON, index)));
			let response = place(ui, rect, |ui| ui.add(icon_button::IconButton::new(id.with(&button.icon), button)));
			focus_if_pressed(state, &response);
			// The button only counts as hovered from the pass after it first shows
			if hovered && ui.rect_contains_pointer(rect) {
				ui.ctx().set_cursor_icon(CursorIcon::Default);
			}
			if response.clicked() {
				let id = row.id.clone();
				cx.send(match button.icon.as_str() {
					"HistoryRedo" => EditorCommand::BringBackHistoryInteraction { id },
					"HistoryUndo" => EditorCommand::GoBackToHistoryInteraction { id },
					_ => EditorCommand::RemoveHistoryInteraction { id },
				});
			}
		}
	}

	frame.rect.height()
}

fn focus_if_pressed(state: &mut State, button: &Response) {
	if button.is_pointer_button_down_on() || button.clicked() {
		state.focused_button = Some(button.id);
	}
}

fn layout_step<'a>(ui: &Ui, style: &HistoryRowStyle, text_width: f32, row: &'a HistoryRow, head: bool, tagging: bool, lines: [Atom<'a>; 2]) -> StepLayout<'a> {
	let mut text = text_column(style);
	for line in lines {
		text.push_right(line);
	}

	let mut tag_items = Vec::new();
	if !row.tags.is_empty() || tagging || head || row.undone || row.abandoned {
		if head {
			tag_items.push(TagItem::Marker("Current"));
		}
		if row.undone {
			tag_items.push(TagItem::Marker("Undone"));
		}
		if row.abandoned {
			tag_items.push(TagItem::Marker("Branch"));
		}
		tag_items.extend(row.tags.iter().map(|tag| TagItem::Tag(tag.as_str())));
		if tagging {
			tag_items.push(TagItem::Input);
		}
	}
	let fixed = |size: Vec2| WrapItem::fixed(size.x, size.y);
	let tag_sizes: Vec<WrapItem> = tag_items
		.iter()
		.map(|item| match item {
			TagItem::Marker(text) => fixed(marker_size(ui, text)),
			TagItem::Tag(tag) => fixed(tag_size(ui, tag, text_width)),
			TagItem::Input => WrapItem {
				width: style.tag_field.x,
				height: style.tag_field.y,
				grow: true,
			},
		})
		.collect();
	let (tag_rects, tags_height) = wrap(&tag_sizes, text_width, style.line_items_gap);
	if !tag_items.is_empty() {
		text.push_right(space(vec2(0., style.line_items_margin_top)));
		text.push_right(slot(IdSalt::new(TAGS), vec2(text_width, tags_height)));
	}

	let branch_sizes: Vec<WrapItem> = row
		.branches
		.iter()
		.map(|branch| {
			let chip = chip_size(ui, &format!("↳ {}", branch.label));
			WrapItem::fixed(chip.x.min(text_width), chip.y)
		})
		.collect();
	let (branch_rects, branches_height) = wrap(&branch_sizes, text_width, style.line_items_gap);
	if !row.branches.is_empty() {
		text.push_right(space(vec2(0., style.line_items_margin_top)));
		text.push_right(slot(IdSalt::new(BRANCHES), vec2(text_width, branches_height)));
	}

	StepLayout {
		text,
		tags: tag_items.into_iter().zip(tag_rects).collect(),
		branches: branch_rects,
	}
}
