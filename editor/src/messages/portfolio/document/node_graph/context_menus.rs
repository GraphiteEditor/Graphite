//! The node graph's context menus: for a node, for an import or export of the viewed subgraph, and the node catalog for adding a node.

use super::document_node_definitions::{DefinitionIdentifier, collect_node_descriptions, collect_node_types, resolve_document_node_type};
use super::graph_ui::GraphName;
use super::utility_types::{ContextMenuData, InputTypeConstraint};
use crate::consts::GRID_SIZE;
use crate::messages::input_mapper::utility_types::keyboard::Key;
use crate::messages::input_mapper::utility_types::macros::{action_shortcut, action_shortcut_manual};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::utility_types::network_interface::NetworkConnectorKey;
use crate::messages::prelude::*;
use graph_craft::document::NodeId;
use graphene_std::registry::is_development_category;
use std::collections::HashMap;
use std::sync::LazyLock;

/// The menu for the node graph's open context menu, where `node_creation_coordinates` is the graph grid cell a node added from the catalog goes in.
pub fn context_menu_sections(data: &ContextMenuData, node_creation_coordinates: (i32, i32)) -> MenuListEntrySections {
	match data {
		ContextMenuData::ModifyNode {
			node_id,
			previewed,
			can_toggle_preview,
			can_be_layer,
			currently_is_node,
			has_selected_layers,
			all_selected_layers_locked,
			is_shared,
		} => {
			let mut sections = node_menu(*node_id, *can_be_layer, *currently_is_node, *has_selected_layers, *all_selected_layers_locked, *is_shared);
			sections.insert(1, vec![preview_entry(*node_id, *previewed, *can_toggle_preview)]);
			sections
		}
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
	let naming = vec![
		MenuListEntry::new("Rename")
			.label("Rename")
			.icon("Edit")
			.on_commit(move |_| NodeGraphMessage::BeginEditName { name: GraphName::Node(node_id) }.into()),
	];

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

	let mut arrangement = node_arrangement_section(node_id, can_be_layer, currently_is_node);
	if is_shared {
		arrangement.push(make_unique_entry(node_id));
	}

	let mut sections = vec![naming];
	if has_selected_layers {
		sections.push(vec![lock_entry(all_selected_layers_locked)]);
	}
	sections.extend([clipboard, arrangement]);
	sections
}

/// Locks the selected layers, or unlocks them if all are locked.
fn lock_entry(all_locked: bool) -> MenuListEntry {
	MenuListEntry::new("Lock or Unlock")
		.label(if all_locked { "Unlock" } else { "Lock" })
		.icon(if all_locked { "PadlockUnlocked" } else { "PadlockLocked" })
		.tooltip_shortcut(action_shortcut!(NodeGraphMessageDiscriminant::ToggleSelectedLocked))
		.on_commit(|_| NodeGraphMessage::ToggleSelectedLocked.into())
}

fn preview_entry(node_id: NodeId, previewed: bool, can_toggle_preview: bool) -> MenuListEntry {
	let (label, description) = if previewed {
		("End Preview", "Restore preview to the graph output.")
	} else {
		("Preview", "Temporarily set the graph output to this node or layer.")
	};
	MenuListEntry::new("Preview")
		.label(label)
		.icon("FrameAll")
		.tooltip_label(label)
		.tooltip_description(description)
		.tooltip_shortcut(action_shortcut_manual!(Key::Alt, Key::MouseLeft))
		.disabled(!can_toggle_preview)
		.on_commit(move |_| NodeGraphMessage::TogglePreview { node_id }.into())
}

/// Gives a node its own copy of the contents it shares with other nodes.
pub fn make_unique_entry(node_id: NodeId) -> MenuListEntry {
	MenuListEntry::new("Make Unique")
		.label("Make Unique")
		.tooltip_description("Gives this node its own copy of the contents it shares with other nodes, so editing it leaves the others as they are.")
		.on_commit(move |_| DocumentMessage::MakeNodeUnique { node_id }.into())
}

/// Merging the selected nodes, and displaying the right-clicked node as a layer or node.
pub fn node_arrangement_section(node_id: NodeId, can_be_layer: bool, currently_is_node: bool) -> Vec<MenuListEntry> {
	vec![
		MenuListEntry::new("Merge Selected Nodes")
			.label("Merge Selected Nodes")
			.tooltip_description("Combines the selected nodes into one new node that contains them as a subgraph. No unselected node can sit between them.")
			.tooltip_shortcut(action_shortcut!(NodeGraphMessageDiscriminant::MergeSelectedNodes))
			.on_commit(|_| NodeGraphMessage::MergeSelectedNodes.into()),
		MenuListEntry::new("Display as Layer or Node")
			.label(if currently_is_node { "Display as Layer" } else { "Display as Node" })
			.tooltip_description(if currently_is_node {
				"Shows this node in the graph as a layer, which has a thumbnail and can be stacked with other layers. Besides its primary input and output, a layer only has room for one exposed input, on its left."
			} else {
				"Shows this layer in the graph as an ordinary node, without a thumbnail."
			})
			.disabled(!can_be_layer)
			.on_commit(move |_| DocumentMessage::SetToNodeOrLayer { node_id, is_layer: currently_is_node }.into()),
	]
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
		MenuListEntry::new("Rename").label("Rename").icon("Edit").on_commit(move |_| {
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

/// A top-level category of the node catalog, which the catalog's menu and the node shelf each present in their own way.
struct CatalogCategory {
	name: String,
	/// The nodes in no subcategory.
	own_nodes: CatalogNodes,
	subcategories: Vec<(String, CatalogNodes)>,
}

/// The nodes of a node catalog category or subcategory, in their groups.
#[derive(Default)]
struct CatalogNodes {
	sections: MenuListEntrySections,
	last_group: u32,
}

impl CatalogNodes {
	/// Adds the next node in catalog order, starting a new section when its group differs from the last node's.
	fn push(&mut self, group: u32, entry: MenuListEntry) {
		if group != self.last_group {
			self.sections.push(Vec::new());
			self.last_group = group;
		}
		if let Some(section) = self.sections.last_mut() {
			section.push(entry);
		}
	}
}

/// Words a whole catalog category answers to, which complete a search naming one of its nodes, like "string" in "string json" for Query JSON.
const CATEGORY_KEYWORDS: &[(&str, &[&str])] = &[("Text", &["String"]), ("Numeric", &["Math"]), ("Raster", &["Image"])];

/// The node catalog's categories that each end a section, with a divider after them in the catalog's menu and the node shelf.
const CATEGORIES_ENDING_SECTIONS: &[&str] = &["Compositing"];

/// The node catalog's categories, in their sections and with everything in display order. Picking a node sends what `on_pick` gives for it.
fn node_catalog_sections(on_pick: impl Fn(&DefinitionIdentifier) -> Message + Clone + Send + Sync + 'static) -> Vec<Vec<CatalogCategory>> {
	let descriptions: HashMap<String, String> = collect_node_descriptions().into_iter().collect();

	// The node types come sorted into catalog order, which each category and subcategory keeps by being added as it's first seen
	let mut categories: Vec<CatalogCategory> = Vec::new();
	for node_type in collect_node_types() {
		let (name, subcategory) = match node_type.category.split_once(": ") {
			Some((name, subcategory)) => (name, Some(subcategory)),
			None => (node_type.category.as_str(), None),
		};

		let entry = node_catalog_entry(&node_type.identifier, &node_type.name, &node_type.input_types, descriptions.get(&node_type.identifier), on_pick.clone());

		let index = categories.iter().position(|category| category.name == name).unwrap_or_else(|| {
			categories.push(CatalogCategory {
				name: name.to_string(),
				own_nodes: CatalogNodes::default(),
				subcategories: Vec::new(),
			});
			categories.len() - 1
		});
		let CatalogCategory { own_nodes, subcategories, .. } = &mut categories[index];
		let nodes = match subcategory {
			Some(subcategory) => {
				let index = subcategories.iter().position(|(name, _)| name == subcategory).unwrap_or_else(|| {
					subcategories.push((subcategory.to_string(), CatalogNodes::default()));
					subcategories.len() - 1
				});
				&mut subcategories[index].1
			}
			None => own_nodes,
		};
		nodes.push(node_type.catalog_position.0, entry);
	}

	let mut sections = vec![Vec::new()];
	for category in categories {
		// The developer tools, listed only in development builds, are kept apart
		if is_development_category(&category.name) {
			sections.push(Vec::new());
		}

		let ends_section = CATEGORIES_ENDING_SECTIONS.contains(&category.name.as_str());
		if let Some(section) = sections.last_mut() {
			section.push(category);
		}
		if ends_section {
			sections.push(Vec::new());
		}
	}
	sections.retain(|section| !section.is_empty());
	sections
}

/// The node catalog as a branched menu, one submenu per category like "Raster", which holds a submenu per subcategory like "Raster: Filter"
/// above the category's own nodes. Dividers separate the groups of nodes. Picking a node sends what `on_pick` gives for it.
pub fn node_catalog_menu(on_pick: impl Fn(&DefinitionIdentifier) -> Message + Clone + Send + Sync + 'static) -> MenuListEntrySections {
	let category_entry = |CatalogCategory { name, own_nodes, subcategories }| {
		let subcategory_entries: Vec<MenuListEntry> = subcategories
			.into_iter()
			.map(|(subcategory, nodes)| MenuListEntry::new(format!("{name}: {subcategory}")).label(subcategory).children(nodes.sections))
			.collect();
		let children = std::iter::once(subcategory_entries).chain(own_nodes.sections).filter(|section| !section.is_empty()).collect();
		let keywords = CATEGORY_KEYWORDS
			.iter()
			.filter(|(category, _)| *category == name)
			.flat_map(|(_, keywords)| keywords.iter().map(|keyword| keyword.to_string()));
		let icon = if is_development_category(&name) { "Bug".to_string() } else { format!("NodeCategory{name}") };

		MenuListEntry::new(name.clone()).search_keywords(keywords.collect::<Vec<_>>()).children(children).icon(icon).label(name)
	};

	node_catalog_sections(on_pick).into_iter().map(|section| section.into_iter().map(category_entry).collect()).collect()
}

/// A button for each of the node catalog's categories, in their sections, opening a ribbon of its nodes. Built once, since only whether they're disabled ever changes.
static NODE_SHELF: LazyLock<Vec<Vec<RibbonButton>>> = LazyLock::new(|| {
	let category_button = |CatalogCategory { name, own_nodes, subcategories }: CatalogCategory| {
		// The category's own nodes come first in the ribbon, in a panel sharing its name
		let panels = std::iter::once((name.clone(), own_nodes))
			.chain(subcategories)
			.filter(|(_, nodes)| !nodes.sections.is_empty())
			.map(|(label, nodes)| RibbonPanel { label, entries: nodes.sections });

		RibbonButton::new(format!("NodeCategory{name}24px"), name.clone())
			.panels(panels.collect::<Vec<_>>())
			.tooltip_label(name)
	};

	node_catalog_sections(|node_type| NodeGraphMessage::StartPlacingNode { node_type: Some(node_type.clone()) }.into())
		.into_iter()
		.map(|section| section.into_iter().filter(|category| !is_development_category(&category.name)).map(category_button).collect::<Vec<_>>())
		.filter(|section| !section.is_empty())
		.collect()
});

/// The node shelf, which takes the tool shelf's place while the node graph is open.
pub fn node_shelf(disabled: bool) -> Layout {
	let mut widgets = Vec::new();
	for (index, section) in NODE_SHELF.iter().enumerate() {
		if index > 0 {
			widgets.push(Separator::new(SeparatorStyle::Section).direction(SeparatorDirection::Vertical).widget_instance());
		}
		widgets.extend(section.iter().map(|button| button.clone().disabled(disabled).widget_instance()));
	}
	Layout(vec![LayoutGroup::row(widgets)])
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
