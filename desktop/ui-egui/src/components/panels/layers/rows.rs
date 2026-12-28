use super::LayersState;
use super::chain::{ChainSlot, nonempty};
use super::chain_drag::{ChainMarker, RowEdge};
use super::layout::{ChainRowLayout, ListFrame, RowLayout};
use super::listing::{LayerListingInfo, scrollbar_id};
use super::paint::{fill, paint_name, paint_rounded, paint_stretched, paint_tiled, paint_unsnapped};
use super::rename::{EditingKind, show_name_input};
use super::style::{
	ANCESTOR_OF_SELECTED, CHAIN_NODE_ICON, CHAIN_NODE_ROW, DESCENDANT_OF_SELECTED, EDIT_IN_PROGRESS, EXPANDED, HIDDEN, INHERITED, INSERT_FOLDER, LAYER_TYPE_ICON, LayerRowStyle, LayersButtonStyle,
	SELECTED, SELECTED_BUT_NOT_IN_SELECTED_NETWORK, Styles, TOOL_TARGET, TOOL_TARGET_INSERTION, hover_state,
};
use super::target::{ChainRowPart, LayerPart, Target};
use crate::components::editor::Cx;
use crate::components::widgets::labels::icon_label;
use crate::icons::{IconFill, svg};
use crate::theme::{self, with_alpha};
use crate::utility_functions::colors::Pattern;
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::widget_style::WidgetState;
use egui::{Color32, Id, Pos2, Rect, Stroke, Ui, UiBuilder, pos2, vec2};

static CHAIN_ELLIPSIS: &[u8] = svg!("0 0 12 12", r#"<circle cx="2" cy="11" r="1" /><circle cx="6" cy="11" r="1" /><circle cx="10" cy="11" r="1" />"#);

pub(super) fn show_list(ui: &mut Ui, cx: &mut Cx, id: Id, state: &mut LayersState, styles: &Styles, frame: &ListFrame, hover: Target) {
	let style = &styles.layers;
	let mut list_ui = ui.new_child(UiBuilder::new().id_salt("layers-list").max_rect(frame.list_area));
	list_ui.shrink_clip_rect(frame.list_area);

	for row in &frame.rows {
		show_layer_row(&mut list_ui, cx, state, row, hover);
		for chain_row in &row.chain_rows {
			show_chain_row(&mut list_ui, cx, state, row, chain_row, hover);
		}
	}

	if let Some(drop) = state.chain_drop
		&& let Some(row) = frame.row(drop.row)
	{
		match drop.marker {
			ChainMarker::Inline(left) => {
				let x = row.rect.min.x + left;
				let (half_width, inset) = (style.insert_mark.width / 2., style.chain_insert_mark_inset);
				let mark = Rect::from_min_max(
					pos2(x - half_width, row.rect.min.y + inset),
					pos2(x + half_width, row.rect.min.y + styles.layer.content_height() - inset),
				);
				paint_unsnapped(&list_ui, mark, style.insert_mark.color);
			}
			ChainMarker::NodeRow(node_index, edge) => {
				if let Some(chain_row) = row.chain_rows.iter().find(|chain_row| chain_row.node_index == node_index) {
					let (height, offset) = (style.insert_mark.width, style.chain_row_insert_mark_offset);
					let top = match edge {
						RowEdge::Top => chain_row.rect.min.y - offset,
						RowEdge::Bottom => chain_row.rect.min.y + styles.chain_node.content_height() + offset - height,
					};
					let mark = Rect::from_min_max(pos2(chain_row.visibility.min.x, top), pos2(chain_row.rect.max.x, top + height));
					fill(&list_ui, mark, 0., style.insert_mark.color);
				}
			}
		}
	}

	if let Some(data) = state.dragging_data.as_ref().filter(|data| data.highlight_folder_index.is_none() && state.drag_in_panel) {
		let left = frame.list_area.min.x + style.row_margin + styles.layer.visibility.x + data.insert_depth as f32 * styles.layer.indent;
		let top = frame.list_top - style.list_padding_top + data.marker_height + style.insert_mark_margin_top;
		let mark = Rect::from_min_max(pos2(left, top), pos2(frame.client.max.x - style.row_margin, top + style.insert_mark.width));
		fill(&list_ui, mark, 0., style.insert_mark.color);
	}

	if let Some(scrollbar) = &frame.scrollbar {
		scrollbar.paint(&list_ui, scrollbar_id(id));
	}
}

#[allow(clippy::too_many_arguments)]
fn paint_toggle(ui: &Ui, state: &mut LayersState, target: Target, rect: Rect, hover: Target, inherited: bool, icon: &str, hover_icon: &str) {
	let hovered = hover == target;
	let style = theme::style::<LayersButtonStyle>(ui, &Classes::default().with_class_if(INHERITED, inherited), hover_state(hovered));
	if let Some(color) = style.fill {
		fill(ui, rect, style.corner_radius, color);
	}
	if let Some(color) = style.stripes {
		let stripes = state.textures.stripes(ui, color);
		paint_stretched(ui, rect, style.corner_radius, stripes);
	}
	let shown = if hovered && state.hover_icon_suppressed != Some(target) { hover_icon } else { icon };
	icon_label::paint(ui, shown, rect, style.tint, false);
}

fn show_layer_row(ui: &mut Ui, cx: &mut Cx, state: &mut LayersState, row: &RowLayout, hover: Target) {
	let entry = row.entry;
	let index = row.index;
	let LayerListingInfo {
		depth,
		parents_visible,
		parents_unlocked,
		ancestor_of_selected,
		expanded,
		children_present,
		..
	} = state.layers[index];
	let target = |part: LayerPart| Target::Layer { row: index, part };

	let selected_but_not_in_selected_network = row.selected && !entry.in_selected_network;
	let classes = Classes::default()
		.with_class_if(SELECTED, row.selected)
		.with_class_if(SELECTED_BUT_NOT_IN_SELECTED_NETWORK, selected_but_not_in_selected_network)
		.with_class_if(DESCENDANT_OF_SELECTED, entry.descendant_of_selected)
		.with_class_if(INSERT_FOLDER, state.dragging_data.as_ref().is_some_and(|data| data.highlight_folder_index == Some(index)));
	let style = theme::style::<LayerRowStyle>(ui, &classes, WidgetState::Inactive);
	if style.layout.frame.fill != Color32::TRANSPARENT {
		fill(ui, row.rect, style.radius(), style.layout.frame.fill);
	}
	if let Some(dots) = style.dots {
		paint_tiled(ui, row.rect, style.radius(), Pattern::Dots, dots);
	}
	paint_row_border(ui, row.rect, style.border);

	paint_toggle(
		ui,
		state,
		target(LayerPart::Visibility),
		row.visibility,
		hover,
		!parents_visible,
		if entry.visible { "EyeVisible" } else { "EyeHidden" },
		if entry.visible { "EyeHide" } else { "EyeShow" },
	);

	if let Some(arrow) = row.expand_arrow {
		let hovered = hover == target(LayerPart::ExpandArrow) && children_present;
		let classes = Classes::default().with_class_if(ANCESTOR_OF_SELECTED, ancestor_of_selected).with_class_if(EXPANDED, expanded);
		let button = theme::style::<LayersButtonStyle>(ui, &classes, hover_state(hovered));
		if let Some(color) = button.fill {
			fill(ui, arrow, button.corner_radius, color);
		}
		if let Some(dots) = button.dots {
			paint_tiled(ui, arrow, button.corner_radius, Pattern::Dots, dots);
		}
		icon_label::paint_expand_arrow(ui.painter(), Rect::from_center_size(arrow.center(), style.arrow), children_present, hovered, expanded);
	}

	if let Some(clipped) = row.clipped {
		icon_label::paint(ui, "Clipped", clipped, style.layout.image_tint, false);
	}

	paint_tiled(ui, row.thumbnail, style.thumbnail_radius, Pattern::CheckeredMini, Color32::WHITE);
	if let Some(texture) = state.textures.thumbnail(ui.ctx(), cx, entry.id) {
		paint_stretched(ui, row.thumbnail, style.thumbnail_radius, texture);
	}

	if state.editing_at(index, EditingKind::Layer).is_some() {
		show_name_input(ui, cx, state, &style, row.name, &entry.alias, &entry.implementation_name);
	} else {
		let text = if entry.alias.is_empty() { &entry.implementation_name } else { &entry.alias };
		paint_name(ui, row.name, text, &style.layout.text_style);
	}

	if let Some(lock) = row.lock.filter(|_| !row.lock_placeholder) {
		paint_toggle(
			ui,
			state,
			target(LayerPart::Lock),
			lock,
			hover,
			!parents_unlocked,
			if entry.unlocked { "PadlockUnlocked" } else { "PadlockLocked" },
			if entry.unlocked { "PadlockLocked" } else { "PadlockUnlocked" },
		);
	}

	if row.chain_fits {
		let clip = ui.clip_rect();
		ui.set_clip_rect(row.chain.intersect(clip));
		paint_chain(ui, &style, row, hover);
		ui.set_clip_rect(clip);
	}

	if !style.outline.is_empty() {
		let thickness = style.outline.width;
		let left = row.rect.min.x + style.visibility.x + (depth - 1) as f32 * style.indent - thickness;
		let outline = Rect::from_min_max(pos2(left, row.rect.min.y), pos2(row.rect.max.x + thickness, row.rect.min.y + style.content_height()));
		paint_rounded(ui, outline, style.radius(), Some(thickness), style.outline.color, None);
	}
}

fn paint_row_border(ui: &Ui, rect: Rect, border: Stroke) {
	let rect = rect.round_to_pixels(ui.pixels_per_point());
	let y = rect.max.y - border.width;
	fill(ui, Rect::from_min_max(pos2(rect.min.x + 1., y), pos2(rect.max.x - 1., rect.max.y)), 0., border.color);

	let corner = with_alpha(border.color, 0.41);
	for x in [rect.min.x, rect.max.x - 1.] {
		fill(ui, Rect::from_min_size(pos2(x, y - 1.), vec2(1., 2.)), 0., corner);
	}
}

fn paint_hidden_slash(ui: &Ui, center: Pos2, style: &LayersButtonStyle) {
	if style.slash.is_empty() {
		return;
	}
	let half_length = style.slash_length / 2.;
	let direction = vec2(std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2) * half_length;
	ui.painter().line_segment([center - direction, center + direction], style.slash);
}

fn paint_tool_target(ui: &Ui, rect: Rect, style: &LayersButtonStyle) {
	if style.outline.is_empty() {
		return;
	}
	let expansion = style.outline_offset + style.outline.width;
	paint_rounded(ui, rect.expand(expansion), style.corner_radius + expansion, Some(style.outline.width), style.outline.color, None);
}

fn paint_chain(ui: &Ui, style: &LayerRowStyle, row: &RowLayout, hover: Target) {
	for (item_index, item) in row.chain_items.iter().enumerate() {
		let item_target = Target::Layer {
			row: row.index,
			part: LayerPart::ChainItem(item_index),
		};
		match item.slot {
			Some(ChainSlot::Node { node, .. }) => {
				let classes = Classes::default()
					.with_class_if(SELECTED, node.selected)
					.with_class_if(HIDDEN, !node.visible)
					.with_class_if(TOOL_TARGET, nonempty(&node.tool_target_description))
					.with_class_if(EDIT_IN_PROGRESS, node.edit_in_progress);
				let button = theme::style::<LayersButtonStyle>(ui, &classes, hover_state(hover == item_target));
				if let Some(color) = button.fill {
					fill(ui, item.rect, button.corner_radius, color);
				}
				icon_label::paint(ui, &node.icon, item.rect, button.tint, !node.visible);
				paint_hidden_slash(ui, item.rect.center(), &button);
				paint_tool_target(ui, item.rect, &button);
			}
			Some(ChainSlot::Insertion { insertion }) => {
				let button = theme::style::<LayersButtonStyle>(ui, &Classes::default().with_class(TOOL_TARGET_INSERTION), WidgetState::Inactive);
				paint_tool_target(ui, item.rect, &button);
				icon_label::paint(ui, &insertion.icon, item.rect, button.tint, true);
			}
			None => {
				let Some(ellipsis) = &row.ellipsis else { continue };
				let classes = Classes::default()
					.with_class_if(SELECTED, ellipsis.nodes.iter().any(|node| node.selected))
					.with_class_if(TOOL_TARGET, ellipsis.nodes.iter().any(|node| nonempty(&node.tool_target_description)))
					.with_class_if(EDIT_IN_PROGRESS, ellipsis.nodes.iter().any(|node| node.edit_in_progress));
				let button = theme::style::<LayersButtonStyle>(ui, &classes, WidgetState::Inactive);
				if let Some(color) = button.fill {
					fill(ui, item.rect, button.corner_radius, color);
				}
				let dots = Rect::from_min_size(item.rect.min + style.chain.ellipsis_padding, style.chain.ellipsis);
				icon_label::paint_sized(ui.painter(), CHAIN_ELLIPSIS, dots, IconFill::Tintable, button.tint, 0);
				paint_tool_target(ui, item.rect, &button);
			}
		}
	}

	let entry = row.entry;
	let expandable = !entry.chain_nodes.is_empty();
	let button_hovered = expandable && matches!(hover, Target::Layer { row: hover_row, part: LayerPart::ChainButton | LayerPart::LayerIcon } if hover_row == row.index);
	let button = theme::style::<LayersButtonStyle>(ui, &Classes::default(), hover_state(button_hovered));
	if let Some(color) = button.fill {
		fill(ui, row.chain_button, button.corner_radius, color);
	}
	if let Some(arrow) = row.chain_arrow {
		icon_label::paint_expand_arrow(ui.painter(), arrow, expandable, button_hovered, entry.chain_expanded && expandable);
	}
	let classes = Classes::default()
		.with_class(LAYER_TYPE_ICON)
		.with_class_if(HIDDEN, !entry.visible)
		.with_class_if(TOOL_TARGET, nonempty(&entry.tool_target_description))
		.with_class_if(EDIT_IN_PROGRESS, entry.edit_in_progress);
	let icon = theme::style::<LayersButtonStyle>(ui, &classes, WidgetState::Inactive);
	icon_label::paint(ui, &entry.icon_name, row.layer_icon, icon.tint, !entry.visible);
	paint_hidden_slash(ui, row.layer_icon.center(), &icon);
	paint_tool_target(ui, row.layer_icon, &icon);
}

fn show_chain_row(ui: &mut Ui, cx: &mut Cx, state: &mut LayersState, row: &RowLayout, chain_row: &ChainRowLayout, hover: Target) {
	let node = chain_row.node;

	let classes = Classes::default().with_class(CHAIN_NODE_ROW).with_class_if(SELECTED, node.selected);
	let style = theme::style::<LayerRowStyle>(ui, &classes, WidgetState::Inactive);
	if style.layout.frame.fill != Color32::TRANSPARENT {
		fill(ui, chain_row.rect, style.radius(), style.layout.frame.fill);
	}
	paint_row_border(ui, chain_row.rect, style.border);

	let visibility = Target::ChainRow {
		row: row.index,
		node_index: chain_row.node_index,
		part: ChainRowPart::Visibility,
	};
	paint_toggle(
		ui,
		state,
		visibility,
		chain_row.visibility,
		hover,
		false,
		if node.visible { "EyeVisible" } else { "EyeHidden" },
		if node.visible { "EyeHide" } else { "EyeShow" },
	);

	if state.editing_at(row.index, EditingKind::ChainNode(node.id)).is_some() {
		show_name_input(ui, cx, state, &style, chain_row.name, &node.name, &node.implementation_name);
	} else {
		let text = if node.name.is_empty() { &node.implementation_name } else { &node.name };
		paint_name(ui, chain_row.name, text, &style.layout.text_style);
	}

	let classes = Classes::default()
		.with_class(CHAIN_NODE_ICON)
		.with_class_if(TOOL_TARGET, nonempty(&node.tool_target_description))
		.with_class_if(EDIT_IN_PROGRESS, node.edit_in_progress);
	let icon = theme::style::<LayersButtonStyle>(ui, &classes, WidgetState::Inactive);
	icon_label::paint(ui, &node.icon, chain_row.icon, icon.tint, false);
	paint_tool_target(ui, chain_row.icon, &icon);
}
