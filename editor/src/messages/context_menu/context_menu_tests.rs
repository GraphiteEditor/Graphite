use crate::messages::context_menu::ContextMenuArea;
use crate::messages::input_mapper::utility_types::pointer::MouseKeys;
use crate::messages::layout::utility_types::menu_search;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::node_graph::context_menus::{context_menu_sections, node_catalog_menu};
use crate::messages::portfolio::document::node_graph::utility_types::{ContextMenuData, ContextMenuInformation};
use crate::messages::portfolio::document::utility_types::network_interface::TransactionStatus;
use crate::test_utils::test_prelude::*;

/// Every entry of a menu at every depth, with the values leading to it.
fn all_entries(sections: &MenuListEntrySections) -> Vec<(Vec<String>, &MenuListEntry)> {
	let mut found = Vec::new();
	for entry in sections.iter().flatten() {
		found.push((vec![entry.value.clone()], entry));
		for (mut path, child) in all_entries(&entry.children) {
			path.insert(0, entry.value.clone());
			found.push((path, child));
		}
	}
	found
}

#[tokio::test]
async fn right_click_with_a_tool_shows_its_menu_and_selects_the_clicked_layer() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![] }).await;
	assert!(editor.context_menu().is_none());

	editor.click_tool(ToolType::Select, MouseKeys::RIGHT, DVec2::new(50., 50.), ModifierKeys::empty()).await;

	let values = editor.context_menu_values();
	for expected in ["Cut", "Copy", "Paste", "Duplicate", "Delete", "Select All"] {
		assert!(values.iter().any(|value| value == expected), "{expected} is missing from {values:?}");
	}
	assert_eq!(
		editor.active_document().network_interface.selected_nodes().selected_layers(editor.active_document().metadata()).count(),
		1
	);

	// The selection the right-click made is what the menu's entries act on
	let delete = editor
		.context_menu()
		.and_then(|(_, menu)| menu.menu_list_children.iter().flatten().find(|entry| entry.value == "Delete").cloned())
		.unwrap();
	assert!(!delete.disabled);
}

#[tokio::test]
async fn picking_an_entry_runs_it_and_closes_the_menu() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	assert_eq!(editor.active_document().metadata().all_layers().count(), 1);

	editor.click_tool(ToolType::Select, MouseKeys::RIGHT, DVec2::new(50., 50.), ModifierKeys::empty()).await;
	editor.pick_context_menu_entry(&["Duplicate"]).await;

	assert_eq!(editor.active_document().metadata().all_layers().count(), 2);
	assert!(editor.context_menu().is_none());
}

#[tokio::test]
async fn right_click_on_an_unselected_layer_in_the_layers_panel_selects_it_first() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	editor.draw_ellipse(200., 200., 300., 300.).await;
	let layers: Vec<_> = editor.active_document().metadata().all_layers().collect();
	let first = *layers.last().unwrap();
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![] }).await;

	editor
		.handle_message(ContextMenuMessage::OpenArea {
			area: ContextMenuArea::Layer { id: first.to_node() },
		})
		.await;

	let selected: Vec<_> = editor
		.active_document()
		.network_interface
		.selected_nodes()
		.selected_layers(editor.active_document().metadata())
		.collect();
	assert_eq!(selected, vec![first]);
	assert!(editor.context_menu_values().contains(&"Group".to_string()));
}

#[tokio::test]
async fn right_click_on_a_chain_node_selects_it_for_its_menu_to_act_on_rather_than_its_layer() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	let layer = editor.active_document().metadata().all_layers().next().unwrap().to_node();
	let chain = editor.active_document().network_interface.layer_chain_nodes(layer, &[]);
	let node = *chain.first().expect("A drawn rectangle's layer should have a chain");
	editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![] }).await;

	editor
		.handle_message(ContextMenuMessage::OpenArea {
			area: ContextMenuArea::ChainNode { layer, node },
		})
		.await;

	let selected: Vec<_> = editor.active_document().network_interface.selected_nodes().selected_nodes().copied().collect();
	assert_eq!(selected, vec![node]);
	assert!(editor.context_menu_values().contains(&"Show in Graph".to_string()));

	editor.pick_context_menu_entry(&["Delete"]).await;
	let network_interface = &editor.active_document().network_interface;
	assert!(network_interface.is_layer(&layer, &[]), "the layer should stay");
	assert!(!network_interface.layer_chain_nodes(layer, &[]).contains(&node), "the chain node should be deleted");
}

#[tokio::test]
async fn other_areas_show_their_own_menus() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let document_id = editor.portfolio_message_handler().active_document_id().unwrap();

	editor.handle_message(ContextMenuMessage::OpenArea { area: ContextMenuArea::LayersPanel }).await;
	assert!(editor.context_menu_values().contains(&"New".to_string()));

	editor
		.handle_message(ContextMenuMessage::OpenArea {
			area: ContextMenuArea::DocumentTab { id: document_id },
		})
		.await;
	let values = editor.context_menu_values();
	assert!(values.contains(&"Close Others".to_string()), "{values:?}");
	assert!(values.contains(&"Rename".to_string()), "{values:?}");

	editor.handle_message(ContextMenuMessage::OpenArea { area: ContextMenuArea::WorkingColors }).await;
	assert_eq!(editor.context_menu_values(), ["Swap", "Reset", "Random Primary", "Random Secondary"]);

	editor.handle_message(ContextMenuMessage::Close).await;
	assert!(editor.context_menu().is_none());
}

#[tokio::test]
async fn searching_a_menu_finds_entries_inside_its_submenus() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	let layer = editor.active_document().metadata().all_layers().next().unwrap();
	editor
		.handle_message(ContextMenuMessage::OpenArea {
			area: ContextMenuArea::Layer { id: layer.to_node() },
		})
		.await;
	let (widget_id, _) = editor.context_menu().expect("The selected layers' menu should show");

	let responses = editor
		.handle_message(LayoutMessage::SearchMenu {
			layout_target: LayoutTarget::ContextMenu,
			widget_id,
			value_path: Vec::new(),
			search: "align left".to_string(),
		})
		.await;
	let results = responses
		.into_iter()
		.find_map(|message| match message {
			FrontendMessage::UpdateMenuSearchResults { results, .. } => Some(results),
			_ => None,
		})
		.expect("The search should be answered");

	assert_eq!(results.first().map(|result| result.value_path.join(" › ")).as_deref(), Some("Align › Align Left"), "{results:?}");
}

#[tokio::test]
async fn a_popover_button_without_a_popover_opens_its_menu_as_the_context_menu() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	// A popover button opening a menu, as the Layers panel's Add Operation button opens the node catalog, in a layout nothing else writes to here
	let layout_target = LayoutTarget::DialogButtons;
	let button = PopoverButton::new()
		.icon("Node")
		.on_update(|_| {
			ContextMenuMessage::Show {
				sections: vec![vec![MenuListEntry::new("Blur").label("Blur"), MenuListEntry::new("Sharpen").label("Sharpen")]],
				search: Some(String::new()),
				on_close: None,
			}
			.into()
		})
		.widget_instance();
	editor
		.handle_message(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(vec![button])]),
			layout_target,
		})
		.await;

	let widget_id = editor
		.editor
		.dispatcher
		.message_handlers
		.layout_message_handler
		.layout(layout_target)
		.0
		.iter()
		.flat_map(|group| match group {
			LayoutGroup::Row(WidgetRow { widgets }) => widgets.as_slice(),
			_ => &[][..],
		})
		.find(|widget| matches!(*widget.widget, Widget::PopoverButton(_)))
		.map(|widget| widget.widget_id)
		.expect("The popover button should be in the layout");

	// A click on the button asks for its menu, which shows as the context menu with its search box
	editor
		.handle_message(LayoutMessage::WidgetValueUpdate {
			layout_target,
			widget_id,
			value: serde_json::Value::Null,
		})
		.await;

	let (_, menu) = editor.context_menu().expect("The button's menu should show as the context menu");
	assert_eq!(menu.menu_search.as_deref(), Some(""));
	assert_eq!(editor.context_menu_values(), vec!["Blur".to_string(), "Sharpen".to_string()]);
}

#[tokio::test]
async fn working_colors_menu_swaps_the_colors() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.select_primary_color(Color::RED).await;
	editor.select_secondary_color(Color::BLUE).await;

	editor.handle_message(ContextMenuMessage::OpenArea { area: ContextMenuArea::WorkingColors }).await;
	editor.pick_context_menu_entry(&["Swap"]).await;

	let colors = &editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.document_tool_data;
	assert_eq!(colors.primary_color, Color::BLUE);
	assert_eq!(colors.secondary_color, Color::RED);
}

#[tokio::test]
async fn working_colors_menu_randomizes_only_the_color_picked() {
	for (entry, randomizes_primary) in [("Random Primary", true), ("Random Secondary", false)] {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Random colors are opaque, so they can't come out the same as this one
		let translucent = Color::RED.with_alpha(0.5);
		editor.select_primary_color(translucent).await;
		editor.select_secondary_color(translucent).await;

		editor.handle_message(ContextMenuMessage::OpenArea { area: ContextMenuArea::WorkingColors }).await;
		editor.pick_context_menu_entry(&[entry]).await;

		let colors = &editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.document_tool_data;
		assert_eq!(colors.primary_color != translucent, randomizes_primary, "{entry}");
		assert_eq!(colors.secondary_color != translucent, !randomizes_primary, "{entry}");
	}
}

#[test]
fn an_import_or_export_that_cant_be_changed_shows_its_menu_grayed_out() {
	let menu = |editable: bool| {
		let data = ContextMenuData::ModifyImportExport {
			is_import: false,
			index: 0,
			exposed: true,
			connected: true,
			description: String::new(),
			description_anchor: (0., 0.),
			editable,
		};
		context_menu_sections(&data, (0, 0))
	};

	assert!(menu(false).iter().flatten().all(|entry| entry.disabled), "every entry should be grayed out");
	assert!(menu(true).iter().flatten().any(|entry| !entry.disabled), "an editable one should offer its entries");
}

#[test]
fn node_catalog_branches_by_category() {
	let catalog = node_catalog_menu(|_| Message::NoOp);
	let categories: Vec<_> = catalog.iter().flatten().collect();
	assert!(categories.len() > 3, "Expected several categories, found {}", categories.len());

	for category in &categories {
		assert!(!category.children.is_empty(), "{} has no entries", category.value);
		assert!(category.children.iter().all(|section| !section.is_empty()), "{} has an empty section", category.value);
	}

	// Every node is somewhere in the tree, and nodes sit only at the leaves
	let entries = all_entries(&catalog);
	let leaves: Vec<_> = entries.iter().filter(|(_, entry)| entry.children.is_empty()).collect();
	assert!(leaves.len() > 50, "Expected many nodes, found {}", leaves.len());

	// Subcategories go below their category, named without it
	for (path, entry) in &entries {
		if path.len() > 1 && !entry.children.is_empty() {
			assert!(entry.value.starts_with(&format!("{}: ", path[0])), "{} is not under {}", entry.value, path[0]);
			assert!(!entry.label.contains(": "), "{} repeats its category", entry.label);
		}
	}
}

#[test]
fn node_shelf_holds_the_whole_catalog() {
	use crate::messages::layout::utility_types::layout_widget::{LayoutGroup, Widget};
	use crate::messages::portfolio::document::node_graph::context_menus::node_shelf;

	let catalog = node_catalog_menu(|_| Message::NoOp);
	let mut nodes: Vec<_> = catalog
		.iter()
		.flatten()
		.filter(|category| category.value != "Debug")
		.flat_map(|category| all_entries(&category.children))
		.collect();
	nodes.retain(|(_, entry)| entry.children.is_empty());
	let mut in_menu: Vec<_> = nodes.into_iter().map(|(_, entry)| entry.value.clone()).collect();

	let shelf = node_shelf(false);
	let LayoutGroup::Row(row) = &shelf.0[0] else { panic!("the shelf should be a row of buttons") };
	let panels: Vec<_> = row
		.widgets
		.iter()
		.flat_map(|widget| match &*widget.widget {
			Widget::RibbonButton(button) => button.panels.clone(),
			Widget::Separator(_) => Vec::new(),
			_ => panic!("the shelf should hold only ribbon buttons and separators"),
		})
		.collect();

	assert!(
		panels
			.iter()
			.all(|panel| !panel.entries.is_empty() && panel.entries.iter().flatten().all(|entry| entry.children.is_empty()))
	);
	let mut in_shelf: Vec<_> = panels.iter().flat_map(|panel| panel.entries.iter().flatten()).map(|entry| entry.value.clone()).collect();
	in_menu.sort();
	in_shelf.sort();
	assert_eq!(in_shelf, in_menu);

	let first_section = row.widgets.iter().take_while(|widget| matches!(&*widget.widget, Widget::RibbonButton(_))).count();
	assert_eq!(first_section, catalog[0].len(), "the shelf's separator should be where the menu's divider is");
	assert_eq!(catalog[0].last().map(|category| category.value.as_str()), Some("Compositing"));
	assert!(
		matches!(&*row.widgets.last().unwrap().widget, Widget::RibbonButton(_)),
		"no separator should be left at the end where Debug isn't shown"
	);
	if cfg!(debug_assertions) {
		let last_section: Vec<_> = catalog.last().unwrap().iter().map(|category| category.value.as_str()).collect();
		assert_eq!(last_section, ["Debug"]);
	}

	let arithmetic = panels.iter().find(|panel| panel.label == "Arithmetic").expect("Numeric should have an Arithmetic panel");
	let labels: Vec<Vec<_>> = arithmetic.entries.iter().map(|section| section.iter().map(|entry| entry.label.as_str()).collect()).collect();
	let expected = [
		vec!["Add", "Subtract", "Sum"],
		vec!["Multiply", "Divide", "Product", "Reciprocal", "Modulo"],
		vec!["Exponent", "Root", "Logarithm"],
	];
	assert_eq!(labels, expected, "the groups and their nodes should be in catalog order");
}

#[test]
fn node_catalog_tags_nodes_by_input_type() {
	let catalog = node_catalog_menu(|_| Message::NoOp);
	let entries = all_entries(&catalog);
	let leaves: Vec<_> = entries.iter().map(|(_, entry)| entry).filter(|entry| entry.children.is_empty()).collect();

	assert!(leaves.iter().any(|entry| entry.search_tags.iter().any(|tag| tag.starts_with("type:") && tag != "type:*")));
	for entry in &leaves {
		let mut sorted = entry.search_tags.clone();
		sorted.sort();
		sorted.dedup();
		let mut given = entry.search_tags.clone();
		given.sort();
		assert_eq!(sorted, given, "{} repeats a tag", entry.label);
	}
}

#[test]
fn node_catalog_finds_merge_by_its_keyword() {
	let catalog = node_catalog_menu(|_| Message::NoOp);
	let results = menu_search::search_menu_entries(&catalog, "layer");

	let merge = results.iter().find(|result| result.value_path.last().map(String::as_str) == Some("NETWORK:Merge"));
	let merge = merge.unwrap_or_else(|| panic!("Merge should be found by its keyword: {results:?}"));
	assert_eq!(merge.keyword.as_deref(), Some("Layer"));
	assert_eq!(merge.keyword_matches, vec![0, 1, 2, 3, 4]);
}

#[tokio::test]
async fn node_graph_menu_creates_a_node_and_lets_go_when_closed() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;

	// What a right-click on an open area of the graph shows
	let document_id = editor.portfolio_message_handler().active_document_id().unwrap();
	let graph = &mut editor.active_document_mut().node_graph_handler;
	graph.context_menu = Some(ContextMenuInformation {
		node_creation_coordinates: (0, 0),
		context_menu_data: ContextMenuData::CreateNode { compatible_type: None },
	});
	let mut responses = VecDeque::new();
	graph.show_context_menu(document_id, &mut responses);
	for message in responses {
		editor.handle_message(message).await;
	}

	let (_, menu) = editor.context_menu().expect("The node catalog should show");
	assert_eq!(menu.menu_search.as_deref(), Some(""));
	let path = all_entries(&menu.menu_list_children)
		.into_iter()
		.find(|(_, entry)| entry.label == "Merge" && entry.children.is_empty())
		.map(|(path, _)| path)
		.expect("Merge should be in the catalog");
	let path: Vec<&str> = path.iter().map(String::as_str).collect();

	let nodes_before = editor.active_document().network_interface.document_network().nodes.len();
	editor.pick_context_menu_entry(&path).await;

	assert_eq!(editor.active_document().network_interface.document_network().nodes.len(), nodes_before + 1);
	assert!(editor.active_document().node_graph_handler.context_menu.is_none());
	assert!(editor.context_menu().is_none());
}

#[tokio::test]
async fn dismissing_the_catalog_for_a_dropped_wire_lets_go_of_it_and_ends_its_history_step() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.handle_message(DocumentMessage::GraphViewOverlay { open: true }).await;

	// What dropping a wire into empty space leaves: its drag's history step open, the wire held, and the catalog showing
	editor.handle_message(DocumentMessage::StartTransaction).await;
	let document_id = editor.portfolio_message_handler().active_document_id().unwrap();
	let graph = &mut editor.active_document_mut().node_graph_handler;
	graph.wire_in_progress_from_connector = Some(DVec2::ZERO);
	graph.context_menu = Some(ContextMenuInformation {
		node_creation_coordinates: (0, 0),
		context_menu_data: ContextMenuData::CreateNode { compatible_type: None },
	});
	let mut responses = VecDeque::new();
	graph.show_context_menu(document_id, &mut responses);
	for message in responses {
		editor.handle_message(message).await;
	}

	editor.handle_message(ContextMenuMessage::Close).await;

	let document = editor.active_document();
	assert!(document.node_graph_handler.wire_in_progress_from_connector.is_none());
	assert!(document.node_graph_handler.context_menu.is_none());
	assert_eq!(document.network_interface.transaction_status(), TransactionStatus::Finished, "Undo waits for a finished history step");
}

#[tokio::test]
async fn close_others_asks_once_about_every_unsaved_document_it_would_close() {
	let mut editor = EditorTestUtils::create();
	for _ in 0..4 {
		editor.new_document().await;
	}
	let ids: Vec<DocumentId> = editor.portfolio_message_handler().document_ids().collect();
	let kept = ids[0];
	let portfolio = editor.portfolio_message_handler_mut();
	portfolio.documents.get_mut(&ids[1]).unwrap().set_save_state(true);
	for id in &ids[2..] {
		portfolio.documents.get_mut(id).unwrap().set_save_state(false);
	}

	// Every document waits on the one dialog about the unsaved ones, rather than some closing while their dialogs replace each other
	editor.handle_message(PortfolioMessage::CloseOtherDocumentsWithConfirmation { document_id: kept }).await;
	assert_eq!(editor.portfolio_message_handler().document_ids().count(), 4);

	// Discarding their changes closes every document but the one kept, which is left showing
	editor.handle_message(PortfolioMessage::CloseOtherDocuments { document_id: kept }).await;
	assert_eq!(editor.portfolio_message_handler().document_ids().collect::<Vec<_>>(), vec![kept]);
	assert_eq!(editor.portfolio_message_handler().active_document_id(), Some(kept));
}

#[tokio::test]
async fn the_layers_panel_cuts_layers_even_while_the_path_tool_edits_points() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;
	let layer = editor.active_document().metadata().all_layers().next().unwrap();
	editor.select_tool(ToolType::Path).await;

	editor
		.handle_message(ContextMenuMessage::OpenArea {
			area: ContextMenuArea::Layer { id: layer.to_node() },
		})
		.await;
	editor.pick_context_menu_entry(&["Cut"]).await;

	assert_eq!(editor.active_document().metadata().all_layers().count(), 0);
}
