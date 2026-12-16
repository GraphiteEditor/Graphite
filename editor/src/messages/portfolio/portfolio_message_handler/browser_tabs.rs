//! A document tab may be visible in several browser windows. Only its Web Lock holder edits it and writes its
//! container, while the others may show a read-only copy. The tab index lives in IndexedDB.
use super::*;
use crate::messages::portfolio::document::utility_types::network_interface::TransactionStatus;
use crate::messages::portfolio::document_storage_io::{document_key, write_legacy_document};
use graph_craft::application_io::resource::ResourceStorage;

fn access(document_id: DocumentId, request: String, status: DocumentAccess) -> FrontendMessage {
	FrontendMessage::TriggerDocumentAccess { document_id, request, status }
}

impl PortfolioMessageHandler {
	pub(super) fn tab_details(&self, id: DocumentId) -> Option<DocumentInfo> {
		self.document_details(id).or_else(|| self.locked_documents.get(&id).cloned())
	}

	pub(super) fn send_tabs(&self, responses: &mut VecDeque<Message>) {
		let open_documents = self.document_ids.iter().filter_map(|id| self.tab_details(*id)).collect();
		let locked_documents = self.document_ids.iter().filter(|id| self.locked_documents.contains_key(id)).copied().collect();
		responses.add(FrontendMessage::UpdateOpenDocumentsList { open_documents, locked_documents });
	}

	pub(super) fn active_document_status(&self, document_id: DocumentId) -> FrontendMessage {
		let state = if self.locked_documents.contains_key(&document_id) {
			match self.read_only_view.as_ref().filter(|view| view.document_id() == document_id) {
				Some(ReadOnlyView::Loading(..)) => ActiveDocumentState::LoadingReadOnly,
				Some(ReadOnlyView::Shown(..)) => ActiveDocumentState::ReadOnly,
				_ if self.held_back.contains(&document_id) => ActiveDocumentState::HeldBack,
				_ => ActiveDocumentState::Locked,
			}
		} else if self.documents.contains_key(&document_id) {
			ActiveDocumentState::Editable
		} else if self.held_back.contains(&document_id) && self.deferred_documents.contains(&document_id) {
			ActiveDocumentState::HeldBack
		} else {
			ActiveDocumentState::Loading
		};
		FrontendMessage::UpdateActiveDocument { document_id, state }
	}

	/// Shows a tab with a document not decoded here, as a placeholder or while a read-only copy of it loads.
	pub(super) fn select_unloaded(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		self.active_document_id = Some(document_id);
		self.restore_select = None;
		self.waiting_for_render = None;
		responses.add(InspectorMessage::Clear);
		responses.add(DataPanelMessage::ClearLayout);
		HintData::clear_layout(responses);
		responses.add(MenuBarMessage::SendLayout);
		self.send_tabs(responses);
		responses.add(self.active_document_status(document_id));
	}

	/// Whether a read-only copy may show this document, which another tab owns. One in a live session is offered to join instead, and one held back after a crash waits to be opened on purpose.
	fn is_viewable(&self, document_id: DocumentId) -> bool {
		let owned_elsewhere = self.locked_documents.get(&document_id).is_some_and(|info| info.session.is_none());
		owned_elsewhere && !self.releasing.contains_key(&document_id) && !self.held_back.contains(&document_id)
	}

	/// Returns the generation of a decode to start for a copy of the active locked tab's document, if it's viewable.
	/// A copy that couldn't be read is tried again.
	pub(super) fn begin_viewing(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) -> Option<u64> {
		let viewing = matches!(&self.read_only_view, Some(view) if view.document_id() == document_id && !matches!(view, ReadOnlyView::Unavailable(_)));
		if self.active_document_id != Some(document_id) || viewing || !self.is_viewable(document_id) {
			return None;
		}
		// Only one document is decoded at a time, so this waits for the one underway
		if self.opening_deferred.is_some() || self.read_only_decoding {
			self.view_waiting = Some(document_id);
			return None;
		}

		self.read_only_decoding = true;
		self.read_only_generation += 1;
		self.read_only_view = Some(ReadOnlyView::Loading(document_id, self.read_only_generation));
		responses.add(self.active_document_status(document_id));
		Some(self.read_only_generation)
	}

	/// Starts the decode that waited for the one underway: the selected tab's own document, or else a read-only copy.
	pub(super) fn resume_waiting_decode(&mut self, responses: &mut VecDeque<Message>) {
		if self.opening_deferred.is_some() || self.read_only_decoding {
			return;
		}
		if let Some(document_id) = self.restore_select.filter(|id| self.deferred_documents.contains(id) && self.active_document_id == Some(*id)) {
			responses.add(PortfolioMessage::SelectDocument { document_id });
		} else if let Some(document_id) = self.view_waiting.take().filter(|id| self.active_document_id == Some(*id)) {
			responses.add(PortfolioMessage::ViewLockedDocument { document_id });
		}
	}

	pub(super) fn read_only_document_loaded(&mut self, document_id: DocumentId, generation: u64, document: Option<Box<DocumentMessageHandler>>, responses: &mut VecDeque<Message>) {
		self.read_only_decoding = false;
		responses.add(FrontendMessage::UpdateDocumentDecoded { document_id });
		self.resume_waiting_decode(responses);

		// A decode started for an earlier selection of this tab may finish after the one that replaced it began
		if !matches!(self.read_only_view, Some(ReadOnlyView::Loading(id, current)) if id == document_id && current == generation) {
			return;
		}
		if !self.is_viewable(document_id) {
			self.read_only_view = None;
			if self.active_document_id == Some(document_id) && self.locked_documents.contains_key(&document_id) {
				self.select_unloaded(document_id, responses);
			}
			return;
		}
		let Some(info) = self.locked_documents.get(&document_id) else { return };
		let Some(mut document) = document else {
			self.read_only_view = Some(ReadOnlyView::Unavailable(document_id));
			if self.active_document_id == Some(document_id) {
				self.select_unloaded(document_id, responses);
			}
			return;
		};

		document.name = info.name.clone();
		document.path = info.path.clone();
		document.set_save_state(info.is_saved && document.stored_save_state.unwrap_or(false));
		// Upgrading legacy gradients writes to the document, which would read as the first edit
		document.pending_gradient_bbox_bake.clear();
		document.network_interface.discard_deltas();

		self.read_only_view = Some(ReadOnlyView::Shown(document_id, document));
		if self.active_document_id == Some(document_id) {
			responses.add(PortfolioMessage::SelectDocument { document_id });
		}
	}

	/// The first edit to a read-only copy is discarded along with the copy, and the frontend asks the owner for the document.
	pub(super) fn edit_read_only(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		match self.read_only_view.take() {
			Some(ReadOnlyView::Shown(id, document)) if id == document_id => {
				// The rest of the edit, like showing a text box, still goes to the copy before the tool is canceled
				self.read_only_view = Some(ReadOnlyView::Discarding(id, document));
				responses.add(async move { PortfolioMessage::DiscardReadOnlyCopy { document_id }.into() });
			}
			Some(view @ ReadOnlyView::Discarding(..)) => self.read_only_view = Some(view),
			_ => self.drop_read_only_copy(document_id, responses),
		}
	}

	pub(super) fn drop_read_only_copy(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		self.read_only_view = None;
		if self.active_document_id == Some(document_id) && self.locked_documents.contains_key(&document_id) {
			self.select_unloaded(document_id, responses);
			responses.add(access(document_id, String::new(), DocumentAccess::Edit));
		}
	}

	/// Apply only the index, not another window's selection, layout, or edits, and don't echo
	/// the notification back as a persistence write. Our own changes may still be queued.
	pub(super) fn sync_browser_tabs(&mut self, state: PersistedState, responses: &mut VecDeque<Message>) {
		if self.restoring_documents.is_some() {
			return;
		}

		// An index read before our own removal was written still lists the documents we just closed
		let listed: HashSet<_> = state.documents.iter().map(|info| info.id).collect();
		self.closed_documents.retain(|id| listed.contains(id));

		let mut order = VecDeque::new();
		let mut locked = HashMap::new();
		for info in state.documents {
			let local = self.document_details(info.id).is_some();
			let closed = !local && !self.locked_documents.contains_key(&info.id) && self.closed_documents.contains(&info.id);
			if order.contains(&info.id) || closed {
				continue;
			}
			order.push_back(info.id);
			// The index may not have the final name and saved state of a document this window is still handing off
			if let Some(ours) = self.locked_documents.get(&info.id).filter(|_| self.releasing.contains_key(&info.id)) {
				locked.insert(info.id, ours.clone());
			} else if !local {
				locked.insert(info.id, info);
			}
		}
		for &id in &self.document_ids {
			if !order.contains(&id) && (self.document_details(id).is_some() || self.releasing.contains_key(&id)) {
				order.push_back(id);
				if let Some(info) = self.locked_documents.get(&id) {
					locked.insert(id, info.clone());
				}
			}
		}
		if self.document_ids == order && self.locked_documents == locked {
			return;
		}

		self.document_ids = order;
		self.locked_documents = locked;
		// A copy is dropped once its document is no longer another tab's to view, like when that tab shares it in a live session
		if let Some(view) = &self.read_only_view
			&& !matches!(view, ReadOnlyView::Discarding(..))
			&& !self.is_viewable(view.document_id())
		{
			let document_id = view.document_id();
			self.read_only_view = None;
			if self.active_document_id == Some(document_id) && self.locked_documents.contains_key(&document_id) {
				self.select_unloaded(document_id, responses);
			}
		}
		self.send_tabs(responses);
		if self.active_document_id.is_none_or(|id| !self.document_ids.contains(&id)) {
			self.active_document_id = None;
			self.select_after_load(responses);
			if self.document_ids.is_empty() {
				responses.add(PortfolioMessage::RequestWelcomeScreenButtonsLayout);
				responses.add(MenuBarMessage::SendLayout);
			}
		}
	}

	/// The owner may already have closed its browser tab, so try the lock before requesting a
	/// handoff. Requests made while a claim is underway get that claim's answer.
	pub(super) fn claim_document(&mut self, document_id: DocumentId, request: String, responses: &mut VecDeque<Message>) {
		if !self.locked_documents.contains_key(&document_id) || self.releasing.contains_key(&document_id) {
			responses.add(access(document_id, request, DocumentAccess::Unavailable));
			return;
		}
		if let Some(requests) = self.claiming.get_mut(&document_id) {
			requests.push(request);
			return;
		}
		self.claiming.insert(document_id, vec![request]);

		let store = self.document_store.clone();
		responses.add(async move {
			let acquired = async {
				if !document_locks::claim(document_id).await {
					return false;
				}
				// Opening a missing key would create a blank document
				if store.list().await.is_ok_and(|ids| ids.contains(&document_key(document_id))) {
					return true;
				}
				document_locks::release(document_id);
				false
			}
			.await;
			PortfolioMessage::DocumentClaimed { document_id, acquired }.into()
		});
	}

	/// Drops a request the frontend stopped waiting on, so a claim that succeeds after every request expired doesn't take the document.
	pub(super) fn cancel_claim(&mut self, document_id: DocumentId, request: String) {
		if let Some(requests) = self.claiming.get_mut(&document_id) {
			requests.retain(|waiting| *waiting != request);
		}
	}

	pub(super) fn document_claimed(&mut self, document_id: DocumentId, acquired: bool, responses: &mut VecDeque<Message>) {
		let Some(requests) = self.claiming.remove(&document_id) else { return };
		let answer = |status: DocumentAccess, responses: &mut VecDeque<Message>| requests.iter().for_each(|request| responses.add(access(document_id, request.clone(), status)));

		if !acquired {
			answer(DocumentAccess::Held, responses);
			return;
		}
		if requests.is_empty() {
			document_locks::release(document_id);
			return;
		}
		let Some(info) = self.locked_documents.remove(&document_id) else {
			document_locks::release(document_id);
			answer(DocumentAccess::Unavailable, responses);
			return;
		};

		match &self.read_only_view {
			// Its tool gesture is canceled against the copy before the document it was taken from loads
			Some(ReadOnlyView::Discarding(id, _)) if *id == document_id => responses.add(PortfolioMessage::DiscardReadOnlyCopy { document_id }),
			Some(view) if view.document_id() == document_id => self.read_only_view = None,
			_ => {}
		}
		self.loading_documents.insert(document_id, info);
		self.deferred_documents.insert(document_id);
		answer(DocumentAccess::Acquired, responses);
		responses.add(PortfolioMessage::UpdateOpenDocumentsList);
		if self.active_document_id == Some(document_id) {
			responses.add(PortfolioMessage::SelectDocument { document_id });
		}
	}

	pub(super) fn release_document(&mut self, document_id: DocumentId, request: String, tools: &ToolMessageHandler, responses: &mut VecDeque<Message>) {
		let Some(info) = self.document_details(document_id) else { return };

		// Don't move a live session, a pending restore, an unfinished gesture or text edit, or resources still resolving between peers
		let active_tool_busy = self.active_document_id == Some(document_id) && tools.tool_state.tool_data.active_tool().holds_uncommitted_edit();
		let document_busy = self.documents.get(&document_id).is_some_and(|doc| {
			doc.container.is_none() || doc.previewed_history_step().is_some() || doc.network_interface.transaction_status() != TransactionStatus::Finished || doc.resources.resolving_resources()
		});
		if info.session.is_some() || self.is_restoring(document_id) || active_tool_busy || document_busy {
			responses.add(access(document_id, request, DocumentAccess::Busy));
			return;
		}
		// Another tab may change it before this one holds it again
		self.verified_save_states.remove(&document_id);
		self.save_state_reads.remove(&document_id);

		// A document not yet decoded has nothing to write
		if !self.documents.contains_key(&document_id) && self.deferred_documents.remove(&document_id) {
			self.loading_documents.remove(&document_id);
			self.locked_documents.insert(document_id, info);
			// A tab waiting for its turn to load becomes a placeholder, which no longer waits
			if self.active_document_id == Some(document_id) {
				self.select_unloaded(document_id, responses);
			} else {
				self.send_tabs(responses);
			}
			document_locks::release(document_id);
			responses.add(access(document_id, request, DocumentAccess::Released));
			return;
		}

		// Stop routing edits, then write the tab list, then the document, keeping the original and the lock until both succeed.
		// The tab list goes first so a crash in between can't leave newer contents under an outdated saved state.
		let Some(document) = self.documents.remove(&document_id) else { return };
		self.releasing.insert(document_id, Releasing { request: request.clone(), document });
		self.locked_documents.insert(document_id, info);
		if self.active_document_id == Some(document_id) {
			self.select_unloaded(document_id, responses);
		} else {
			self.send_tabs(responses);
		}

		let context = PersistentStateMessageContext {
			persisted_state: self.persisted_state_snapshot(),
		};
		self.persistent_state.process_message(PersistentStateMessage::WriteState, responses, context);
		responses.add(access(document_id, request, DocumentAccess::Indexing));
	}

	fn is_releasing(&self, document_id: DocumentId, request: &str) -> bool {
		self.releasing.get(&document_id).is_some_and(|releasing| releasing.request == request)
	}

	/// Stores a document being handed off, once the frontend has written the tab list it's listed in.
	pub(super) fn releasing_document_indexed(&mut self, document_id: DocumentId, request: String, index_written: bool, resources: &ResourceStorageMessageHandler, responses: &mut VecDeque<Message>) {
		if !self.is_releasing(document_id, &request) {
			return;
		}
		let container = self.releasing.get(&document_id).and_then(|releasing| releasing.document.container.clone());
		let (true, Some(container)) = (index_written, container) else {
			log::error!("Writing the tab list for {document_id:?} failed, so it stays in this window");
			self.keep_releasing_document(document_id, responses);
			return;
		};
		let Some(Releasing { document, .. }) = self.releasing.get_mut(&document_id) else { return };

		// Like an autosave, the whole document is queued before its history, so a crash between them leaves the newer state to restore
		let resources = resources.resources_mut();
		let queued = write_legacy_document(&container, document);
		document.commit_storage_snapshot(&resources);
		document.retire_storage_interaction();

		responses.add(async move {
			// Reading waits for every queued write to the container, and the images it uses are stored separately
			let written = queued.is_ok() && container.exists(legacy_path()).await;
			let resources_stored = resources.flush().await;
			// An earlier failed append left a gap in the history on disk
			#[cfg(all(target_family = "wasm", feature = "wasm"))]
			let written = written && !matches!(&container, document_container::AnyContainer::Opfs(backend) if backend.write_failed());

			let success = written && resources_stored;
			if !success {
				log::error!("Checkpointing {document_id:?} for another window failed, so it stays here");
			}
			PortfolioMessage::DocumentFlushed { document_id, request, success }.into()
		});
	}

	pub(super) fn document_flushed(&mut self, document_id: DocumentId, request: String, success: bool, responses: &mut VecDeque<Message>) {
		if !self.is_releasing(document_id, &request) {
			return;
		}

		if !success {
			self.keep_releasing_document(document_id, responses);
			return;
		}

		self.releasing.remove(&document_id);
		document_locks::release(document_id);
		responses.add(access(document_id, request, DocumentAccess::Released));
	}

	/// Returns a document to this window's editable documents after its handoff failed, still holding its lock.
	fn keep_releasing_document(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		let Some(Releasing { request, document }) = self.releasing.remove(&document_id) else { return };
		if self.read_only_view.as_ref().is_some_and(|view| view.document_id() == document_id) {
			self.read_only_view = None;
		}
		self.locked_documents.remove(&document_id);
		self.documents.insert(document_id, document);
		responses.add(access(document_id, request, DocumentAccess::Busy));
		responses.add(PortfolioMessage::UpdateOpenDocumentsList);
		if self.active_document_id == Some(document_id) {
			responses.add(PortfolioMessage::SelectDocument { document_id });
		}
	}
}
