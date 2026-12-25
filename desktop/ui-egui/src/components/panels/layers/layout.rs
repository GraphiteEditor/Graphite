use super::LayersState;
use super::bars::BottomBarLayout;
use super::chain::{ChainEllipsis, ChainSlot, chain_ellipsis, chain_fits, chain_full_width, chain_slots};
use super::input::DragToggleGroup;
use super::listing::scrollbar;
use super::paint::measure_name;
use super::rename::EditingKind;
use super::style::{LayerRowStyle, Styles};
use crate::components::layout::atoms;
use crate::components::layout::scrollbar::{Look, Scrollbar};
use crate::components::widgets::inputs::field_input;
use crate::components::widgets::labels::icon_label;
use egui::emath::GuiRounding;
use egui::{Align2, Atom, AtomExt, ContainerAtom, Context, IdSalt, LayerId, Rect, TextWrapMode, Ui, Vec2, pos2, vec2};
use graph_craft::document::NodeId;
use graphite_editor::messages::portfolio::document::utility_types::nodes::{LayerPanelChainNode, LayerPanelEntry};
use std::collections::HashMap;

const VISIBILITY: &str = "visibility";
const EXPAND_ARROW: &str = "expand-arrow";
const CLIPPED: &str = "clipped";
const THUMBNAIL: &str = "thumbnail";
const NAME: &str = "name";
const LOCK: &str = "lock";
const CHAIN: &str = "chain";
const ICON: &str = "icon";

fn row_container<'a>(style: &LayerRowStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.layout.gap).min_size(style.layout.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.layout.align2 {
		container = container.align2(align2);
	}
	container
}

fn row_slot<'a>(name: &str, size: Vec2) -> Atom<'a> {
	Atom::custom(IdSalt::new(name), size).atom_align(Align2::LEFT_CENTER)
}

fn spacer<'a>(width: f32) -> Atom<'a> {
	Atom::default().atom_size(vec2(width, 0.))
}

pub(super) struct RowLayout<'a> {
	pub(super) index: usize,
	pub(super) entry: &'a LayerPanelEntry,
	pub(super) selected: bool,
	pub(super) rect: Rect,
	pub(super) visibility: Rect,
	pub(super) expand_arrow: Option<Rect>,
	pub(super) clipped: Option<Rect>,
	pub(super) thumbnail: Rect,
	pub(super) name: Rect,
	pub(super) lock: Option<Rect>,
	pub(super) lock_placeholder: bool,
	pub(super) chain: Rect,
	pub(super) chain_fits: bool,
	pub(super) chain_items: Vec<ChainItem<'a>>,
	pub(super) ellipsis: Option<ChainEllipsis<'a>>,
	pub(super) chain_button: Rect,
	pub(super) chain_arrow: Option<Rect>,
	pub(super) layer_icon: Rect,
	pub(super) chain_rows: Vec<ChainRowLayout<'a>>,
}

pub(super) struct ChainItem<'a> {
	pub(super) rect: Rect,
	pub(super) slot: Option<ChainSlot<'a>>,
}

pub(super) struct ChainRowLayout<'a> {
	pub(super) node: &'a LayerPanelChainNode,
	pub(super) node_index: usize,
	pub(super) reorderable_position: Option<usize>,
	pub(super) rect: Rect,
	pub(super) visibility: Rect,
	pub(super) name: Rect,
	pub(super) icon: Rect,
}

pub(super) struct ListFrame<'a> {
	pub(super) ctx: Context,
	pub(super) layer_id: LayerId,
	pub(super) list_area: Rect,
	pub(super) client: Rect,
	pub(super) scrollbar: Option<Scrollbar>,
	pub(super) list_top: f32,
	pub(super) rows: Vec<RowLayout<'a>>,
	pub(super) bottom_bar: BottomBarLayout,
}

pub(super) fn lay_out_list<'a>(ui: &Ui, state: &LayersState, styles: &Styles, layer_cache: &'a HashMap<NodeId, LayerPanelEntry>, list_area: Rect, bottom_bar: BottomBarLayout) -> ListFrame<'a> {
	let style = &styles.layers;
	let scrollbar = scrollbar(state, style, list_area);
	let client = if scrollbar.is_some() {
		list_area.with_max_x(list_area.max.x - Look::SCROLLABLE.thickness(ui))
	} else {
		list_area
	};
	let list_top = list_area.min.y + style.list_padding_top - state.scroll_top.round_to_pixels(ui.pixels_per_point());
	let left = client.min.x + style.row_margin;
	let right = client.max.x - style.row_margin;

	let rows = (state.first_rendered..state.end_rendered)
		.filter_map(|index| {
			let listing = &state.layers[index];
			let entry = layer_cache.get(&listing.id)?;
			Some(lay_out_row(ui, state, styles, index, entry, list_top + listing.top, left, right))
		})
		.collect();

	ListFrame {
		ctx: ui.ctx().clone(),
		layer_id: ui.layer_id(),
		list_area,
		client,
		scrollbar,
		list_top,
		rows,
		bottom_bar,
	}
}

#[allow(clippy::too_many_arguments)]
fn lay_out_row<'a>(ui: &Ui, state: &LayersState, styles: &Styles, index: usize, entry: &'a LayerPanelEntry, top: f32, left: f32, right: f32) -> RowLayout<'a> {
	let style = &styles.layer;
	let listing = &state.layers[index];
	let rect = Rect::from_min_max(pos2(left, top), pos2(right, top + style.height()));
	let content = rect.with_max_y(top + style.content_height());
	let indent = (listing.depth - 1) as f32 * style.indent;

	let selected = match state.fake_highlight_of_not_yet_selected_layer_being_dragged {
		Some(fake_highlight) => fake_highlight == listing.id,
		None => entry.selected,
	};

	let has_expand_arrow = entry.children_allowed || listing.children_present;
	let mut row = row_container(style);
	row.push_right(row_slot(VISIBILITY, style.visibility));
	row.push_right(spacer(indent));
	row.push_right(if has_expand_arrow {
		row_slot(EXPAND_ARROW, style.expand_arrow)
	} else {
		spacer(style.expand_arrow.x)
	});
	row.push_right(spacer(style.expand_arrow_margin));
	if entry.clipped {
		row.push_right(spacer(style.clipped_margin));
		row.push_right(row_slot(CLIPPED, Vec2::splat(icon_label::icon_size("Clipped"))));
		row.push_right(spacer(style.clipped_margin));
	}
	row.push_right(row_slot(THUMBNAIL, style.thumbnail));

	let width = (content.width() - atoms::natural_size(ui, row.clone()).x).max(0.);
	let editing = state.editing_at(index, EditingKind::Layer);
	let text = match editing {
		Some(editing) if editing.started => &editing.text,
		_ => &entry.alias,
	};
	let text_width = measure_name(ui, if text.is_empty() { &entry.implementation_name } else { text }, &style.layout.text_style);

	let locked = !entry.unlocked || !listing.parents_unlocked;
	let lock_placeholder = !locked && state.drag_toggle.active_group() == Some(DragToggleGroup::LayerLock);
	let has_lock = locked || lock_placeholder;
	let lock_width = if has_lock { style.lock.x } else { 0. };

	let slots = chain_slots(entry);
	let inline_slots: Vec<ChainSlot<'a>> = if entry.chain_expanded && !entry.chain_nodes.is_empty() {
		slots.iter().copied().filter(|slot| matches!(slot, ChainSlot::Insertion { .. })).collect()
	} else {
		slots.clone()
	};
	let with_arrow = !slots.is_empty();
	let full_width = chain_full_width(&style.chain, inline_slots.len(), with_arrow);

	let (name_outer, chain_width) = name_and_chain_widths(style, width, text_width, lock_width, full_width, editing.is_some());

	row.push_right(row_slot(NAME, vec2(name_outer, style.name_height)));
	if has_lock {
		row.push_right(row_slot(LOCK, style.lock));
	}
	let cells = row.measure(ui, content.size()).paint_at(ui, content);
	let cell = |name: &str| atoms::custom_rect(&cells, IdSalt::new(name)).unwrap_or(Rect::NOTHING);

	let visibility = cell(VISIBILITY);
	let expand_arrow = has_expand_arrow.then(|| cell(EXPAND_ARROW));
	let clipped = entry.clipped.then(|| cell(CLIPPED));
	let thumbnail = cell(THUMBNAIL);
	let name_cell = cell(NAME);
	let name = Rect::from_min_max(
		pos2(name_cell.min.x + style.name_margin, name_cell.min.y),
		pos2((name_cell.max.x - style.name_margin).max(name_cell.min.x + style.name_margin), name_cell.max.y),
	);
	let lock = has_lock.then(|| cell(LOCK));

	let chain_area = content.union(thumbnail);
	let mut chain_end = row_container(style).align2(Align2::RIGHT_CENTER);
	chain_end.push_right(row_slot(CHAIN, vec2(chain_width, style.chain.slot.y)));
	let chain = atoms::custom_rect(&chain_end.measure(ui, chain_area.size()).paint_at(ui, chain_area), IdSalt::new(CHAIN)).unwrap_or(Rect::NOTHING);

	let rounded_chain_width = chain_width.round();
	let fits = chain_fits(&style.chain, inline_slots.len(), with_arrow, rounded_chain_width);
	let ellipsis = chain_ellipsis(&style.chain, &inline_slots, rounded_chain_width);

	let mut items: Vec<Option<ChainSlot<'a>>> = Vec::with_capacity(inline_slots.len() + 1);
	for (slot_index, slot) in inline_slots.iter().enumerate() {
		if ellipsis.as_ref().is_some_and(|ellipsis| slot_index == ellipsis.start) {
			items.push(None);
		}
		if ellipsis.as_ref().is_none_or(|ellipsis| slot_index < ellipsis.start || slot_index >= ellipsis.end) {
			items.push(Some(*slot));
		}
	}

	let mut chain_x = chain.max.x - chain_full_width(&style.chain, items.len(), with_arrow);
	let chain_items = items
		.into_iter()
		.map(|slot| {
			let rect = Rect::from_min_size(pos2(chain_x, chain.min.y), style.chain.slot);
			chain_x += style.chain.slot.x;
			ChainItem { rect, slot }
		})
		.collect();

	let chain_button = Rect::from_min_max(pos2(chain_x, chain.min.y), chain.max);
	let chain_arrow = with_arrow.then(|| Rect::from_center_size(pos2(chain_x + style.chain.arrow_width / 2., chain.center().y), style.arrow));
	let layer_icon = Rect::from_center_size(pos2(chain.max.x - style.chain.icon_width / 2., chain.center().y), style.icon);

	let mut chain_rows = Vec::new();
	if entry.chain_expanded {
		let chain_node = &styles.chain_node;
		let inset = style.visibility.x + indent + style.expand_arrow.x + style.expand_arrow_margin + style.thumbnail.x - chain_node.visibility.x;
		let mut y = top + style.height();
		for slot in slots.iter().rev() {
			let ChainSlot::Node {
				node,
				node_index,
				reorderable_position,
			} = *slot
			else {
				continue;
			};
			let rect = Rect::from_min_max(pos2(left, y), pos2(right, y + chain_node.height()));
			let content = rect.with_max_y(y + chain_node.content_height());

			let mut icon_end = row_container(chain_node).align2(Align2::RIGHT_CENTER);
			icon_end.push_right(row_slot(ICON, chain_node.icon));
			icon_end.push_right(spacer((chain_node.chain.icon_width - chain_node.icon.x) / 2.));
			let icon = atoms::custom_rect(&icon_end.measure(ui, content.size()).paint_at(ui, content), IdSalt::new(ICON)).unwrap_or(Rect::NOTHING);

			let editing = state.editing_at(index, EditingKind::ChainNode(node.id));
			let text = match editing {
				Some(editing) if editing.started => &editing.text,
				_ => &node.name,
			};
			let text_width = measure_name(ui, if text.is_empty() { &node.implementation_name } else { text }, &chain_node.layout.text_style)
				+ if editing.is_some() { field_input::CARET_WIDTH + chain_node.name_input_padding } else { 0. };
			let mut row = row_container(chain_node);
			row.push_right(spacer(inset));
			row.push_right(row_slot(VISIBILITY, chain_node.visibility));
			row.push_right(spacer(chain_node.name_margin));
			let name_left = content.min.x + atoms::natural_size(ui, row.clone()).x;
			let name_width = text_width.min((icon.min.x - chain_node.name_margin - name_left).max(0.));
			row.push_right(row_slot(NAME, vec2(name_width, chain_node.name_height)));
			let cells = row.measure(ui, content.size()).paint_at(ui, content);
			let cell = |name: &str| atoms::custom_rect(&cells, IdSalt::new(name)).unwrap_or(Rect::NOTHING);
			let (visibility, name) = (cell(VISIBILITY), cell(NAME));

			chain_rows.push(ChainRowLayout {
				node,
				node_index,
				reorderable_position,
				rect,
				visibility,
				name,
				icon,
			});
			y += chain_node.height();
		}
	}

	RowLayout {
		index,
		entry,
		selected,
		rect,
		visibility,
		expand_arrow,
		clipped,
		thumbnail,
		name,
		lock,
		lock_placeholder,
		chain,
		chain_fits: fits,
		chain_items,
		ellipsis,
		chain_button,
		chain_arrow,
		layer_icon,
		chain_rows,
	}
}

fn name_and_chain_widths(style: &LayerRowStyle, width: f32, text_width: f32, lock_width: f32, full_width: f32, editing: bool) -> (f32, f32) {
	if editing {
		let room = width - 2. * style.name_margin - lock_width;
		let name = (room - style.spacer_min_width - full_width)
			.max(text_width + field_input::CARET_WIDTH + style.name_input_padding)
			.min(room.max(0.));
		(name + 2. * style.name_margin, (room - name - style.spacer_min_width).clamp(0., full_width))
	} else {
		let free = (width - lock_width - style.spacer_min_width).max(0.);
		let name_limit = text_width + 2. * style.name_margin;
		if name_limit <= free / 2. {
			(name_limit, full_width.min(free - name_limit))
		} else if full_width <= free / 2. {
			(name_limit.min(free - full_width), full_width)
		} else {
			(free / 2., free / 2.)
		}
	}
}

#[cfg(test)]
mod tests {
	use super::super::style::classed_row;
	use super::*;

	#[test]
	fn the_name_and_chain_split_the_row() {
		let style = classed_row(|_| false);
		assert_eq!(name_and_chain_widths(&style, 204., 34., 0., 72., false), (50., 72.));
		assert_eq!(name_and_chain_widths(&style, 204., 134., 0., 40., false), (150., 40.));
		assert_eq!(name_and_chain_widths(&style, 204., 134., 0., 140., false), (100., 100.));
		assert_eq!(name_and_chain_widths(&style, 228., 134., 24., 140., false), (100., 100.));
		assert_eq!(name_and_chain_widths(&style, 204., 34., 0., 72., true), (128., 72.));
		assert_eq!(name_and_chain_widths(&style, 204., 300., 0., 72., true), (204., 0.));
	}
}
