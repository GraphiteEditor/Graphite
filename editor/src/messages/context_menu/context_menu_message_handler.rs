use crate::messages::context_menu::ContextMenuArea;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::menu_bar::menu_sections::*;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::*;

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
				let sections = match area {
					ContextMenuArea::Layer { id } => {
						let Some(document) = portfolio.active_document_mut() else { return };
						let layer = LayerNodeIdentifier::new(id, &document.network_interface);

						// Like a file browser, a right-click on a layer outside the selection selects it, so the menu acts on the layer that was clicked
						if !document.network_interface.selected_nodes().selected_layers_contains(layer, document.metadata()) {
							responses.add(DocumentMessage::SelectLayer { id, ctrl: false, shift: false });
							responses.add(ContextMenuMessage::OpenArea {
								area: ContextMenuArea::LayersPanelSelection,
							});
							return;
						}

						selected_layers_menu(&SelectionState::from_document(document))
					}
					ContextMenuArea::LayersPanelSelection => {
						let Some(document) = portfolio.active_document_mut() else { return };
						selected_layers_menu(&SelectionState::from_document(document))
					}
					ContextMenuArea::LayersPanel => {
						let selection = SelectionState::new(portfolio);
						vec![new_layer_section(&selection), clipboard_section(&selection), select_all_section(&selection)]
					}
					ContextMenuArea::DocumentTab { id } => document_tab_menu(portfolio, id),
					ContextMenuArea::WorkingColors => working_colors_menu(),
				};

				responses.add(ContextMenuMessage::Show {
					sections,
					search: None,
					on_close: None,
				});
			}
			ContextMenuMessage::Show { sections, search, on_close } => {
				// Leave out empty sections, which would otherwise draw separators with nothing between them
				let sections: MenuListEntrySections = sections.into_iter().filter(|section| !section.is_empty()).collect();
				if sections.is_empty() && search.is_none() {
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

/// The menu for the selected layers, as a right-click on one in the Layers panel shows.
fn selected_layers_menu(selection: &SelectionState) -> MenuListEntrySections {
	vec![
		clipboard_section(selection),
		duplicate_delete_section(selection),
		group_section(selection),
		clipping_mask_section(selection),
		visibility_section(selection),
		arrange_section(selection),
		path_section(selection),
	]
}

/// The menu for a document's tab, which acts on that document whether or not it's the one showing.
fn document_tab_menu(portfolio: &PortfolioMessageHandler, document_id: DocumentId) -> MenuListEntrySections {
	let others: Vec<DocumentId> = portfolio.document_ids().filter(|&id| id != document_id).collect();
	let has_others = !others.is_empty();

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
			MenuListEntry::new("Save As…").label("Save As…").on_commit(move |_| in_document(DocumentMessage::SaveDocumentAs.into())),
			MenuListEntry::new("Export…")
				.label("Export…")
				.icon("FileExport")
				.on_commit(move |_| in_document(DialogMessage::RequestExportDialog.into())),
		],
		vec![
			MenuListEntry::new("Close")
				.label("Close")
				.icon("Close")
				.on_commit(move |_| PortfolioMessage::CloseDocumentWithConfirmation { document_id }.into()),
			MenuListEntry::new("Close Others").label("Close Others").disabled(!has_others).on_commit(move |_| {
				let messages: Vec<Message> = others.iter().map(|&document_id| PortfolioMessage::CloseDocumentWithConfirmation { document_id }.into()).collect();
				Message::Batched { messages: messages.into() }
			}),
			MenuListEntry::new("Close All")
				.label("Close All")
				.icon("CloseAll")
				.on_commit(|_| PortfolioMessage::CloseAllDocumentsWithConfirmation.into()),
		],
	]
}

/// The menu for the working colors below the tool shelf.
fn working_colors_menu() -> MenuListEntrySections {
	use crate::messages::input_mapper::utility_types::macros::action_shortcut;

	vec![vec![
		MenuListEntry::new("Swap")
			.label("Swap Colors")
			.icon("SwapVertical")
			.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::SwapColors))
			.on_commit(|_| ToolMessage::SwapColors.into()),
		MenuListEntry::new("Reset")
			.label("Reset to Black and White")
			.icon("WorkingColors")
			.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::ResetColors))
			.on_commit(|_| ToolMessage::ResetColors.into()),
	]]
}
