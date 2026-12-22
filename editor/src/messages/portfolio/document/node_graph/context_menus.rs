//! The node graph's context menus: for a node, for an import or export of the viewed subgraph, and the node catalog for adding a node.

use super::document_node_definitions::{DefinitionIdentifier, collect_node_descriptions, collect_node_types, resolve_document_node_type};
use super::graph_ui::GraphName;
use super::utility_types::{ContextMenuData, InputTypeConstraint};
use crate::consts::GRID_SIZE;
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::utility_types::network_interface::NetworkConnectorKey;
use crate::messages::prelude::*;
use graph_craft::document::NodeId;
use std::collections::HashMap;

/// The menu for the node graph's open context menu, where `node_creation_coordinates` is the graph grid cell a node added from the catalog goes in.
pub fn context_menu_sections(data: &ContextMenuData, node_creation_coordinates: (i32, i32)) -> MenuListEntrySections {
	match data {
		ContextMenuData::ModifyNode {
			node_id,
			can_be_layer,
			currently_is_node,
			has_selected_layers,
			all_selected_layers_locked,
			is_shared,
		} => node_menu(*node_id, *can_be_layer, *currently_is_node, *has_selected_layers, *all_selected_layers_locked, *is_shared),
		ContextMenuData::ModifyImportExport {
			is_import,
			index,
			exposed,
			connected,
			description,
			description_anchor,
			editable,
		} => import_export_menu(*is_import, *index, *exposed, *connected, description.clone(), *description_anchor, *editable),
		ContextMenuData::CreateNode { .. } => node_catalog(node_creation_coordinates),
	}
}

/// The search the menu opens with: the node catalog always shows its search box, starting with the type of a wire dropped into empty space.
pub fn context_menu_search(data: &ContextMenuData) -> Option<String> {
	match data {
		ContextMenuData::CreateNode { compatible_type } => Some(compatible_type.as_ref().map(|compatible_type| format!("{compatible_type} ")).unwrap_or_default()),
		_ => None,
	}
}

/// The menu for a right-clicked node, which is in the selection by the time it opens.
fn node_menu(node_id: NodeId, can_be_layer: bool, currently_is_node: bool, has_selected_layers: bool, all_selected_layers_locked: bool, is_shared: bool) -> MenuListEntrySections {
	let mut naming = vec![
		MenuListEntry::new("Rename")
			.label("Rename")
			.on_commit(move |_| NodeGraphMessage::BeginEditName { name: GraphName::Node(node_id) }.into()),
	];
	if is_shared {
		naming.push(make_unique_entry(node_id));
	}

	let clipboard = vec![
		MenuListEntry::new("Cut")
			.label("Cut")
			.icon("Cut")
			.tooltip_shortcut(action_shortcut!(NodeGraphMessageDiscriminant::Cut))
			.on_commit(|_| NodeGraphMessage::Cut.into()),
		MenuListEntry::new("Copy")
			.label("Copy")
			.icon("Copy")
			.tooltip_shortcut(action_shortcut!(NodeGraphMessageDiscriminant::Copy))
			.on_commit(|_| NodeGraphMessage::Copy.into()),
		MenuListEntry::new("Duplicate")
			.label("Duplicate")
			.icon("Copy")
			.tooltip_shortcut(action_shortcut!(NodeGraphMessageDiscriminant::DuplicateSelectedNodes))
			.on_commit(|_| NodeGraphMessage::DuplicateSelectedNodes.into()),
		MenuListEntry::new("Delete")
			.label("Delete")
			.icon("Trash")
			.tooltip_shortcut(action_shortcut!(NodeGraphMessageDiscriminant::DeleteSelectedNodes))
			.on_commit(|_| NodeGraphMessage::DeleteSelectedNodes { delete_children: true }.into()),
	];

	let selected_layers_locked = has_selected_layers.then_some(all_selected_layers_locked);

	vec![naming, clipboard, node_arrangement_section(node_id, can_be_layer, currently_is_node, selected_layers_locked)]
}

/// Gives a node its own copy of the contents it shares with other nodes.
pub fn make_unique_entry(node_id: NodeId) -> MenuListEntry {
	MenuListEntry::new("Make Unique")
		.label("Make Unique")
		.tooltip_description("Gives this node its own copy of the contents it shares with other nodes, so editing it leaves the others as they are.")
		.on_commit(move |_| DocumentMessage::MakeNodeUnique { node_id }.into())
}

/// Merging the selected nodes, displaying the right-clicked node as a layer or node, and locking the selected layers if there are any,
/// where `selected_layers_locked` says whether all of them are locked.
pub fn node_arrangement_section(node_id: NodeId, can_be_layer: bool, currently_is_node: bool, selected_layers_locked: Option<bool>) -> Vec<MenuListEntry> {
	let mut arrangement = vec![
		MenuListEntry::new("Merge Selected Nodes")
			.label("Merge Selected Nodes")
			.tooltip_shortcut(action_shortcut!(NodeGraphMessageDiscriminant::MergeSelectedNodes))
			.on_commit(|_| NodeGraphMessage::MergeSelectedNodes.into()),
		MenuListEntry::new("Display as Layer or Node")
			.label(if currently_is_node { "Display as Layer" } else { "Display as Node" })
			.disabled(!can_be_layer)
			.on_commit(move |_| DocumentMessage::SetToNodeOrLayer { node_id, is_layer: currently_is_node }.into()),
	];
	if let Some(all_locked) = selected_layers_locked {
		arrangement.push(
			MenuListEntry::new("Lock or Unlock")
				.label(if all_locked { "Unlock" } else { "Lock" })
				.icon(if all_locked { "PadlockUnlocked" } else { "PadlockLocked" })
				.tooltip_shortcut(action_shortcut!(NodeGraphMessageDiscriminant::ToggleSelectedLocked))
				.on_commit(|_| NodeGraphMessage::ToggleSelectedLocked.into()),
		);
	}

	arrangement
}

/// The menu for a right-clicked import or export of the viewed network.
fn import_export_menu(is_import: bool, index: usize, exposed: bool, connected: bool, description: String, description_anchor: (f64, f64), editable: bool) -> MenuListEntrySections {
	let key = if is_import { NetworkConnectorKey::Import(index) } else { NetworkConnectorKey::Export(index) };
	let in_transaction = |message: Message| -> Message {
		Message::Batched {
			messages: Box::new([DocumentMessage::AddTransaction.into(), message]),
		}
	};
	let reorder = move |start_index: usize, end_index: usize| -> Message {
		if is_import {
			NodeGraphMessage::ReorderImport { start_index, end_index }.into()
		} else {
			NodeGraphMessage::ReorderExport { start_index, end_index }.into()
		}
	};

	let naming = vec![
		MenuListEntry::new("Rename").label("Rename").on_commit(move |_| {
			NodeGraphMessage::BeginEditName {
				name: GraphName::NetworkConnector(key),
			}
			.into()
		}),
		MenuListEntry::new("Edit Description").label("Edit Description").on_commit(move |_| {
			FrontendMessage::EditImportExportDescription {
				is_import,
				index: index as u32,
				description: description.clone(),
				anchor: description_anchor,
			}
			.into()
		}),
	];

	let mut order = vec![if index > 0 {
		MenuListEntry::new("Make Primary").label("Make Primary").on_commit(move |_| in_transaction(reorder(index, 0)))
	} else {
		MenuListEntry::new("Make Secondary").label("Make Secondary").on_commit(move |_| in_transaction(reorder(0, 1)))
	}];
	if is_import && index > 0 {
		order.push(
			MenuListEntry::new("Expose or Unexpose in Graph")
				.label(if exposed { "Unexpose in Graph" } else { "Expose in Graph" })
				.on_commit(move |_| {
					in_transaction(
						NodeGraphMessage::ExposeEncapsulatingInput {
							input_index: index,
							exposed: !exposed,
						}
						.into(),
					)
				}),
		);
	}

	let removal = vec![
		MenuListEntry::new("Disconnect")
			.label("Disconnect")
			.disabled(!connected)
			.on_commit(move |_| in_transaction(NodeGraphMessage::DisconnectImportExport { index: key }.into())),
		MenuListEntry::new("Remove")
			.label("Remove")
			.icon("Trash")
			.on_commit(move |_| in_transaction(NodeGraphMessage::RemoveImportExport { index: key }.into())),
	];

	// One that can't be changed still shows what its menu offers, all grayed out
	let mut sections = vec![naming, order, removal];
	if !editable {
		sections.iter_mut().flatten().for_each(|entry| entry.disabled = true);
	}
	sections
}

/// The node catalog for the node graph's context menu, where picking a node adds it at the graph point `(x, y)`.
pub fn node_catalog((x, y): (i32, i32)) -> MenuListEntrySections {
	node_catalog_menu(move |node_type: &DefinitionIdentifier| {
		NodeGraphMessage::CreateNodeFromContextMenu {
			node_id: Some(NodeId::new()),
			node_type: node_type.clone(),
			xy: Some((x / GRID_SIZE as i32, y / GRID_SIZE as i32)),
			add_transaction: true,
		}
		.into()
	})
}

/// A node catalog category as it's gathered: its name, its own nodes, and its subcategories with their nodes.
type CatalogCategory = (String, Vec<MenuListEntry>, Vec<(String, Vec<MenuListEntry>)>);

/// Words a whole catalog category answers to, which complete a search naming one of its nodes, like "string" in "string json" for Query JSON.
const CATEGORY_KEYWORDS: &[(&str, &[&str])] = &[("Text", &["String"]), ("Numeric", &["Math"]), ("Raster", &["Image"])];

/// The node catalog as a branched menu, one submenu per category like "Raster", which holds a submenu per subcategory like "Raster: Filter"
/// above the category's own nodes. Picking a node sends what `on_pick` gives for it.
pub fn node_catalog_menu(on_pick: impl Fn(&DefinitionIdentifier) -> Message + Clone + Send + Sync + 'static) -> MenuListEntrySections {
	let descriptions: HashMap<String, String> = collect_node_descriptions().into_iter().collect();

	// The node types come sorted into catalog order, which each category and subcategory keeps by being added as it's first seen
	let mut categories: Vec<CatalogCategory> = Vec::new();
	for node_type in collect_node_types() {
		let (category, subcategory) = match node_type.category.split_once(": ") {
			Some((category, subcategory)) => (category.to_string(), Some(subcategory.to_string())),
			None => (node_type.category.clone(), None),
		};

		let entry = node_catalog_entry(&node_type.identifier, &node_type.name, &node_type.input_types, descriptions.get(&node_type.identifier), on_pick.clone());

		let index = match categories.iter().position(|(name, ..)| *name == category) {
			Some(index) => index,
			None => {
				categories.push((category, Vec::new(), Vec::new()));
				categories.len() - 1
			}
		};
		let (_, own_nodes, subcategories) = &mut categories[index];
		match subcategory {
			Some(subcategory) => match subcategories.iter_mut().find(|(name, _)| *name == subcategory) {
				Some((_, nodes)) => nodes.push(entry),
				None => subcategories.push((subcategory, vec![entry])),
			},
			None => own_nodes.push(entry),
		}
	}

	let category_entries = categories
		.into_iter()
		.map(|(category, own_nodes, subcategories)| {
			let subcategory_entries: Vec<MenuListEntry> = subcategories
				.into_iter()
				.map(|(subcategory, nodes)| MenuListEntry::new(format!("{category}: {subcategory}")).label(subcategory).children(vec![nodes]))
				.collect();
			let children = [subcategory_entries, own_nodes].into_iter().filter(|section| !section.is_empty()).collect();
			let keywords = CATEGORY_KEYWORDS
				.iter()
				.filter(|(name, _)| *name == category)
				.flat_map(|(_, keywords)| keywords.iter().map(|keyword| keyword.to_string()));
			MenuListEntry::new(category.clone()).search_keywords(keywords.collect::<Vec<_>>()).label(category).children(children)
		})
		.collect();

	vec![category_entries]
}

fn node_catalog_entry(
	identifier: &str,
	name: &str,
	input_types: &[InputTypeConstraint],
	description: Option<&String>,
	on_pick: impl Fn(&DefinitionIdentifier) -> Message + Send + Sync + 'static,
) -> MenuListEntry {
	// A search for `type:` finds the nodes taking that type at one of their inputs, or taking any type
	let mut search_tags: Vec<String> = Vec::new();
	for constraint in input_types {
		match constraint {
			InputTypeConstraint::All => search_tags.push("type:*".to_string()),
			InputTypeConstraint::Limited(types) => search_tags.extend(types.iter().map(|input_type| format!("type:{input_type}"))),
		}
	}
	search_tags.sort();
	search_tags.dedup();

	let node_type = DefinitionIdentifier::from_serialized(identifier);
	let definition = resolve_document_node_type(&node_type);
	let icon = definition.and_then(|definition| definition.icon).unwrap_or("NodeIconFallback");
	let keywords = definition.map(|definition| definition.keywords).unwrap_or_default();

	MenuListEntry::new(identifier)
		.label(name)
		.icon(icon)
		.tooltip_label(name)
		.tooltip_description(description.cloned().unwrap_or_default())
		.search_tags(search_tags)
		.search_keywords(keywords.iter().map(|keyword| keyword.to_string()).collect::<Vec<_>>())
		.on_commit(move |_| on_pick(&node_type))
}
