use super::LayersState;
use super::input::FrameInput;
use super::style::{LayersStyle, Styles};
use super::target::contains;
use crate::components::editor::Cx;
use crate::components::layout::scroll_latch;
use crate::components::layout::scrollbar::{Look, Scrollbar};
use egui::{Id, Pos2, Rect, Ui};
use graph_craft::document::NodeId;
use graphite_editor::messages::portfolio::document::utility_types::nodes::LayerStructureEntry;
use graphite_wasm_wrapper::EditorCommand;
use std::collections::HashSet;

const RENDERED_BEYOND_VIEW_PIXELS: f32 = 240.;

#[derive(Clone)]
pub(super) struct LayerListingInfo {
	pub(super) id: NodeId,
	pub(super) folder_index: usize,
	pub(super) depth: usize,
	pub(super) parent_id: Option<NodeId>,
	pub(super) parents_visible: bool,
	pub(super) parents_unlocked: bool,
	pub(super) children_present: bool,
	pub(super) expanded: bool,
	pub(super) selected: bool,
	pub(super) ancestor_of_selected: bool,
	pub(super) tree_path: Vec<NodeId>,
	pub(super) top: f32,
	height: f32,
}

pub(super) fn rebuild_layer_hierarchy(state: &mut LayersState, cx: &Cx, styles: &Styles) {
	let generation = cx.stores.portfolio.layer_structure_generation;
	if state.layers_built_from == Some(generation) {
		return;
	}
	state.layers_built_from = Some(generation);

	fn recurse(layers: &mut Vec<LayerListingInfo>, styles: &Styles, children: &[LayerStructureEntry], parent_path: &[NodeId], parents_visible: bool, parents_unlocked: bool) {
		for (index, item) in children.iter().enumerate() {
			let tree_path = [parent_path, &[item.layer_id]].concat();
			let top = layers.last().map_or(0., |listing| listing.top + listing.height);

			layers.push(LayerListingInfo {
				id: item.layer_id,
				folder_index: index,
				depth: tree_path.len(),
				parent_id: parent_path.last().copied(),
				parents_visible,
				parents_unlocked,
				children_present: item.children_present,
				expanded: item.children_present && !item.children.is_empty(),
				selected: item.selected,
				ancestor_of_selected: item.descendant_selected,
				tree_path: tree_path.clone(),
				top,
				height: styles.layer.height() + item.chain_rows as f32 * styles.chain_node.height(),
			});

			recurse(layers, styles, &item.children, &tree_path, parents_visible && item.visible, parents_unlocked && item.unlocked);
		}
	}

	state.layers.clear();
	recurse(&mut state.layers, styles, &cx.stores.portfolio.layer_structure, &[], true, true);
	state.list_height = state.layers.last().map_or(0., |listing| listing.top + listing.height);
}

fn max_scroll_top(state: &LayersState, style: &LayersStyle, list_area: Rect) -> f32 {
	(style.list_padding_top + state.list_height - list_area.height()).max(0.)
}

pub(super) fn scrollbar(state: &LayersState, style: &LayersStyle, list_area: Rect) -> Option<Scrollbar> {
	Scrollbar::vertical(Look::SCROLLABLE, list_area, style.list_padding_top + state.list_height, state.scroll_top)
}

pub(super) fn scrollbar_id(id: Id) -> Id {
	id.with("scrollbar")
}

pub(super) fn update_scroll(ui: &Ui, id: Id, state: &mut LayersState, style: &LayersStyle, input: &FrameInput, list_area: Rect) {
	let unobstructed = |position: Pos2| ui.ctx().layer_id_at(position) == Some(ui.layer_id());

	let hovered = input.pointer.is_some_and(|pointer| unobstructed(pointer) && contains(list_area, pointer));
	state.scroll_top -= scroll_latch::scroll_delta(ui, id, hovered).y;

	if let Some(scrollbar) = scrollbar(state, style, list_area) {
		scrollbar.interact(ui, scrollbar_id(id), &mut state.scroll_top);
	}

	state.scroll_top = state.scroll_top.clamp(0., max_scroll_top(state, style, list_area));
	if state.auto_scroller.running() {
		let requested = state.scroll_top + state.auto_scroller.frame(input.time);
		state.scroll_top = requested.clamp(0., max_scroll_top(state, style, list_area));

		// With nothing left to scroll, it rests until the pointer moves again
		if state.scroll_top != requested {
			state.auto_scroller.stop();
		}
	}
}

pub(super) fn update_rendered_rows(state: &mut LayersState, cx: &mut Cx, style: &LayersStyle, list_area: Rect) {
	let view_top = state.scroll_top - style.list_padding_top;
	let rendered_top = view_top - RENDERED_BEYOND_VIEW_PIXELS;
	let rendered_bottom = view_top + list_area.height() + RENDERED_BEYOND_VIEW_PIXELS;

	state.first_rendered = state.first_listing_where(|listing| listing.top + listing.height > rendered_top);
	state.end_rendered = state.first_listing_where(|listing| listing.top >= rendered_bottom);

	if let Some(editing) = &state.editing
		&& !(state.first_rendered..state.end_rendered).contains(&editing.row)
	{
		state.editing = None;
	}

	send_rendered_layers(state, cx);
}

fn send_rendered_layers(state: &mut LayersState, cx: &mut Cx) {
	let portfolio = &cx.stores.portfolio;
	let document_id = portfolio.documents.get(portfolio.active_document_index).map(|document| document.id.0);
	let rendered = &state.layers[state.first_rendered..state.end_rendered];
	if document_id == state.rendered_document_sent && rendered.iter().map(|listing| listing.id).eq(state.rendered_layers_sent.iter().copied()) {
		return;
	}
	let other_document = document_id != state.rendered_document_sent;
	state.rendered_document_sent = document_id;
	state.rendered_layers_sent = rendered.iter().map(|listing| listing.id).collect();

	let rendered_set: HashSet<NodeId> = state.rendered_layers_sent.iter().copied().collect();
	state.textures.thumbnails.retain(|id, _| rendered_set.contains(id));
	cx.stores.portfolio.retain_layer_details(rendered_set, other_document);

	let layer_cache = &cx.stores.portfolio.layer_cache;
	let layers_missing_details = state.rendered_layers_sent.iter().filter(|id| !layer_cache.contains_key(id)).map(|id| id.0).collect();
	let layers = state.rendered_layers_sent.iter().map(|id| id.0).collect();
	cx.send(EditorCommand::SetLayersPanelView { layers, layers_missing_details });
}

pub(super) fn scroll_listing_into_view(state: &mut LayersState, styles: &Styles, list_area: Rect, row: usize) {
	let Some(listing) = state.layers.get(row) else { return };

	let top = styles.layers.list_padding_top + listing.top;
	if top < state.scroll_top {
		state.scroll_top = top;
	} else if top + styles.layer.height() > state.scroll_top + list_area.height() {
		state.scroll_top = top + styles.layer.height() - list_area.height();
	}
}
