use crate::messages::context_menu::ContextMenuArea;
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::layout::utility_types::menu_sections::*;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::node_graph::context_menus::{make_unique_entry, node_arrangement_section};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::*;
use graph_craft::document::NodeId;

#[derive(ExtractField)]
pub struct ContextMenuMessageContext<'a> {
	pub portfolio: &'a mut PortfolioMessageHandler,
}

#[derive(Debug, Clone, Default, ExtractField)]
pub struct ContextMenuMessageHandler {
	/// Whether a menu is showing, so closing one that isn't sends nothing.
	open: bool,
	/// What to send once the open menu closes.
	on_close: Option<Message>,
}

#[message_handler_data]
impl MessageHandler<ContextMenuMessage, ContextMenuMessageContext<'_>> for ContextMenuMessageHandler {
	fn process_message(&mut self, message: ContextMenuMessage, responses: &mut VecDeque<Message>, context: ContextMenuMessageContext) {
		let ContextMenuMessageContext { portfolio } = context;

		match message {
			ContextMenuMessage::OpenArea { area } => {
				// Like a file browser, a right-click on a layer or chain node outside the selection selects it, so the menu acts on what was clicked
				if let Some(select) = select_right_clicked(area, portfolio) {
					responses.add(select);
				}

				responses.add(ContextMenuMessage::ShowArea { area });
			}
			ContextMenuMessage::ShowArea { area } => {
				let Some(sections) = area_menu(area, portfolio) else { return };

				responses.add(ContextMenuMessage::Show {
					sections,
					search: None,
					on_close: None,
				});
			}
			ContextMenuMessage::Show { sections, search, on_close } => {
				// Leave out empty sections, which would otherwise draw separators with nothing between them
				let sections: MenuListEntrySections = sections.into_iter().filter(|section| !section.is_empty()).collect();

				// A menu with nothing to show replaces the open one with none
				if sections.is_empty() && search.is_none() {
					responses.add(ContextMenuMessage::Close);
					return;
				}

				// Clearing an open menu first makes it show anew at the pointer even when it lists the same entries as before
				if self.open {
					responses.add(LayoutMessage::SendLayout {
						layout: Layout::default(),
						layout_target: LayoutTarget::ContextMenu,
					});
				}

				let mut menu = TextButton::new("").menu_list_children(sections);
				if let Some(search) = search {
					menu = menu.menu_search(search);
				}
				let menu = menu.widget_instance();
				responses.add(LayoutMessage::SendLayout {
					layout: Layout(vec![LayoutGroup::row(vec![menu])]),
					layout_target: LayoutTarget::ContextMenu,
				});
				self.open = true;
				self.on_close = on_close.map(|message| *message);
			}
			ContextMenuMessage::Close => {
				if !self.open {
					return;
				}

				responses.add(LayoutMessage::SendLayout {
					layout: Layout::default(),
					layout_target: LayoutTarget::ContextMenu,
				});
				self.open = false;
				if let Some(on_close) = self.on_close.take() {
					responses.add(on_close);
				}
			}
		}
	}

	fn actions(&self) -> ActionList {
		actions!(ContextMenuMessageDiscriminant;)
	}
}

/// Selecting what a right-click landed on, when it's a layer or chain node outside the selection.
fn select_right_clicked(area: ContextMenuArea, portfolio: &PortfolioMessageHandler) -> Option<Message> {
	let document = portfolio.active_document()?;
	let network_interface = &document.network_interface;
	let selected_nodes = network_interface.selected_nodes();

	match area {
		ContextMenuArea::Layer { id } if network_interface.is_layer(&id, &[]) => {
			let selected = selected_nodes.selected_layers_contains(LayerNodeIdentifier::new(id, network_interface), document.metadata());
			(!selected).then(|| DocumentMessage::SelectLayer { id, ctrl: false, shift: false }.into())
		}
		ContextMenuArea::ChainNode { layer, node } => {
			let selected = selected_nodes.selected_nodes().any(|&id| id == node);
			(!selected).then(|| {
				DocumentMessage::SelectChainNode {
					layer,
					node_id: node,
					ctrl: false,
					shift: false,
				}
				.into()
			})
		}
		_ => None,
	}
}

/// The menu for an area, or none where what was right-clicked has gone by the time its right-click arrives.
fn area_menu(area: ContextMenuArea, portfolio: &mut PortfolioMessageHandler) -> Option<MenuListEntrySections> {
	match area {
		ContextMenuArea::Layer { id } => {
			let document = portfolio.active_document_mut()?;
			document
				.network_interface
				.is_layer(&id, &[])
				.then(|| selected_layers_sections(&MenuAvailability::from_document(document)))
		}
		ContextMenuArea::ChainNode { layer, node } => {
			let document = portfolio.active_document_mut()?;
			document.network_interface.layer_chain_nodes(layer, &[]).contains(&node).then(|| chain_node_menu(node, document))
		}
		ContextMenuArea::LayersPanel => {
			let availability = MenuAvailability::new(portfolio);
			availability
				.has_active_document
				.then(|| vec![new_layer_section(&availability), layers_clipboard_section(&availability), select_all_section(&availability)])
		}
		ContextMenuArea::DocumentTab { id } => Some(document_tab_menu(portfolio, id)),
		ContextMenuArea::WorkingColors => Some(working_colors_menu()),
	}
}

/// The menu for a node in a layer's chain in the Layers panel, acting on the selection it's in like the menu for layers does.
fn chain_node_menu(node_id: NodeId, document: &mut DocumentMessageHandler) -> MenuListEntrySections {
	let availability = MenuAvailability::from_document(document);
	let network_interface = &document.network_interface;

	let mut node = vec![
		MenuListEntry::new("Show in Graph")
			.label("Show in Graph")
			.on_commit(move |_| DocumentMessage::ShowNodeInGraph { node_id }.into()),
	];
	if network_interface.is_shared(&node_id, &[]) {
		node.push(make_unique_entry(node_id));
	}

	let can_be_layer = network_interface.is_eligible_to_be_layer(&node_id, &[]);

	vec![
		node,
		layers_clipboard_section(&availability),
		duplicate_delete_section(&availability),
		vec![hide_show_entry(&availability)],
		node_arrangement_section(node_id, can_be_layer, true),
	]
}

/// The menu for a document's tab, which acts on that document whether or not it's the one showing.
fn document_tab_menu(portfolio: &PortfolioMessageHandler, document_id: DocumentId) -> MenuListEntrySections {
	let has_others = portfolio.document_ids().any(|id| id != document_id);

	// Saving and exporting act on the active document, so the tab's document is shown first
	let in_document = move |message: Message| -> Message {
		Message::Batched {
			messages: Box::new([PortfolioMessage::SelectDocument { document_id }.into(), message]),
		}
	};

	vec![
		vec![
			MenuListEntry::new("Save")
				.label("Save")
				.icon("Save")
				.on_commit(move |_| in_document(DocumentMessage::SaveDocument.into())),
			#[cfg(not(target_family = "wasm"))]
			MenuListEntry::new("Save As…")
				.label("Save As…")
				.icon("Save")
				.on_commit(move |_| in_document(DocumentMessage::SaveDocumentAs.into())),
			MenuListEntry::new("Export…")
				.label("Export…")
				.icon("FileExport")
				.on_commit(move |_| in_document(DialogMessage::RequestExportDialog.into())),
		],
		vec![
			MenuListEntry::new("Rename")
				.label("Rename")
				.icon("Edit")
				.on_commit(move |_| FrontendMessage::TriggerDocumentTabRename { document_id }.into()),
		],
		vec![
			MenuListEntry::new("Close")
				.label("Close")
				.icon("Close")
				.on_commit(move |_| PortfolioMessage::CloseDocumentWithConfirmation { document_id }.into()),
			MenuListEntry::new("Close Others")
				.label("Close Others")
				.disabled(!has_others)
				.on_commit(move |_| PortfolioMessage::CloseOtherDocumentsWithConfirmation { document_id }.into()),
			MenuListEntry::new("Close All")
				.label("Close All")
				.icon("CloseAll")
				.on_commit(|_| PortfolioMessage::CloseAllDocumentsWithConfirmation.into()),
		],
	]
}

/// The menu for the working colors below the tool shelf.
fn working_colors_menu() -> MenuListEntrySections {
	vec![
		vec![
			MenuListEntry::new("Swap")
				.label("Swap Working Colors")
				.icon("SwapVertical")
				.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::SwapColors))
				.on_commit(|_| ToolMessage::SwapColors.into()),
			MenuListEntry::new("Reset")
				.label("Reset to Black and White")
				.icon("WorkingColors")
				.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::ResetColors))
				.on_commit(|_| ToolMessage::ResetColors.into()),
		],
		vec![
			MenuListEntry::new("Random Primary")
				.label("Random Primary Color")
				.icon("Random")
				.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::SelectRandomPrimaryColor))
				.on_commit(|_| ToolMessage::SelectRandomPrimaryColor.into()),
			MenuListEntry::new("Random Secondary")
				.label("Random Secondary Color")
				.icon("Random")
				.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::SelectRandomSecondaryColor))
				.on_commit(|_| ToolMessage::SelectRandomSecondaryColor.into()),
		],
	]
}
