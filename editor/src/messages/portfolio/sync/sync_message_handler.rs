use super::identity::{anonymous_name, user_color};
use crate::application::{Environment, generate_uuid};
use crate::messages::frontend::utility_types::{JoinStage, JoiningDocument};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::DocumentMessageHandler;
use crate::messages::portfolio::document::node_graph::utility_types::FrontendRemoteCursor;
use crate::messages::portfolio::document::utility_types::network_interface::TransactionStatus;
use crate::messages::portfolio::document_storage_io::DocumentStoreHandle;
use crate::messages::portfolio::ingest::utility_types::TransferData;
use crate::messages::portfolio::utility_types::PanelType;
use crate::messages::prelude::*;
use crate::messages::resource_storage::ResourcesHandle;
use crate::messages::viewport::Position;
use document_format::GddV1;
use document_graph_storage::{HistoryMetadata, Subject, UserId, user_attr};
use glam::{DAffine2, DVec2};
use graph_craft::application_io::resource::{LoadResource, ResourceHash};
use peer_transport::{
	BUILD, CursorPosition, CursorSpace, DEFAULT_SIGNALING_SERVER, Event, Incoming, LocalChannel, MessageLoopFuture, PeerBuild, RemotePeer, Role, Room, SessionToken, SyncPacket, SyncTarget, Transfer,
	Transport, TransportEvent, TransportPeerId,
};
use std::collections::HashSet;

/// How long a peer in a hostless room waits before it takes the role.
const ROLE_GRACE_MS: f64 = 1_500.;
/// The wait before reconnecting a downed transport.
const RECONNECT_AFTER_MS: f64 = 3_000.;
/// The wait before retrying remote changes.
const APPLY_RETRY_MS: f64 = 1_000.;
/// How long a window joining another window's document waits for an answer.
const LOCAL_JOIN_TIMEOUT_MS: f64 = if cfg!(test) { 1_000. } else { 10_000. };
/// Tests reach no signaling server, so their sessions fail at once instead of reaching out.
const SIGNALING_SERVER: &str = if cfg!(test) { "ws://127.0.0.1:9" } else { DEFAULT_SIGNALING_SERVER };

#[derive(ExtractField)]
pub struct SyncMessageContext<'a> {
	pub environment: Environment,
	pub documents: &'a mut HashMap<DocumentId, DocumentMessageHandler>,
	pub active_document_id: Option<DocumentId>,
	pub resource_storage: &'a ResourceStorageMessageHandler,
	pub preferences: &'a PreferencesMessageHandler,
	pub ipp: &'a InputPreprocessorMessageHandler,
	pub viewport: &'a ViewportMessageHandler,
	pub tools: &'a ToolMessageHandler,
	pub document_store: &'a DocumentStoreHandle,
}

#[derive(Default)]
struct ListeningRooms(HashMap<DocumentId, LocalChannel>);

impl std::fmt::Debug for ListeningRooms {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_set().entries(self.0.keys()).finish()
	}
}

/// Drives every document's session. Connects to rooms, polls them and applies remote changes.
#[derive(Debug, Default, ExtractField)]
pub struct SyncMessageHandler {
	pending_joins: HashMap<DocumentId, SessionToken>,
	/// Rooms joined by link until the host's state arrives, since the document's own id names another room.
	joined: HashMap<DocumentId, SessionToken>,
	polling: bool,
	incoming: HashMap<DocumentId, (u32, Incoming)>,
	connections: u32,
	dirty: HashSet<DocumentId>,
	/// Documents whose viewport is fitted once the synced content is applied.
	fit_after_sync: HashSet<DocumentId>,
	/// Documents that joined a session and are applying and rendering the host's state.
	building: HashSet<DocumentId>,
	/// The build of a refused peer in a session being joined, and when it was refused.
	refused_build: HashMap<DocumentId, (Option<PeerBuild>, f64)>,
	/// Documents for which reloading to a newer build was offered, once each.
	update_offered: HashSet<DocumentId>,
	joining_documents: Vec<JoiningDocument>,
	undecided_since: HashMap<DocumentId, f64>,
	blocked_reason: HashMap<DocumentId, String>,
	decoding: HashSet<(DocumentId, ResourceHash)>,
	last_cursor: HashMap<DocumentId, Option<CursorPosition>>,
	remote_cursors: Vec<FrontendRemoteCursor>,
	/// When each document next retries, since a try can convert the whole registry.
	retry_at: HashMap<DocumentId, f64>,
	reconnect_at: HashMap<DocumentId, f64>,
	/// Rooms of documents this window writes, waiting for another window to join.
	listening: ListeningRooms,
	/// Documents this window writes and edits with its other windows.
	local_hosts: HashSet<DocumentId>,
	/// Documents another window writes, joined in its room.
	local_guests: HashSet<DocumentId>,
}

#[message_handler_data]
impl MessageHandler<SyncMessage, SyncMessageContext<'_>> for SyncMessageHandler {
	fn process_message(&mut self, message: SyncMessage, responses: &mut VecDeque<Message>, context: SyncMessageContext) {
		let SyncMessageContext {
			environment,
			documents,
			active_document_id,
			resource_storage,
			preferences,
			ipp,
			viewport,
			tools,
			document_store,
		} = context;

		match message {
			SyncMessage::Share => {
				let Some(document_id) = active_document_id else { return };
				if self.local_guests.contains(&document_id) {
					return;
				}
				let Some(document) = documents.get_mut(&document_id) else { return };
				// The other windows follow the document into its network room
				if self.local_hosts.contains(&document_id)
					&& let Some(gdd) = document.storage_mut()
				{
					let token = self.session_token(document_id, gdd);
					if let Err(error) = gdd.redirect_peers(&token.to_string()) {
						log::error!("Sending the other windows to the session failed: {error}");
					}
					gdd.disconnect();
					self.detach(document_id);
				}
				let Some(gdd) = document.storage() else {
					log::warn!("Cannot share a document before its working copy is mounted");
					return;
				};
				if gdd.role().is_some() {
					return;
				}
				if gdd.is_shared() {
					// A reconnect leaves the clipboard and the panels alone
					let Some(gdd) = document.storage_mut() else { return };
					self.connect_document(document_id, gdd, preferences, responses);
					return;
				}
				document.stage_name_attribute();
				let Some(gdd) = document.storage_mut() else { return };
				self.host(document_id, gdd, preferences, environment.url, responses);
			}
			SyncMessage::Join { token } => {
				let token = token.trim();
				if token.is_empty() {
					return;
				}
				let token = match token.parse::<SessionToken>() {
					Ok(token) => token,
					Err(error) => {
						log::warn!("Ignoring session link: {error}");
						return;
					}
				};
				let document_id = DocumentId(generate_uuid());
				self.pending_joins.insert(document_id, token);
				responses.add(PortfolioMessage::NewDocumentWithId {
					name: "Shared session".into(),
					document_id,
				});
			}
			SyncMessage::ResumeJoin { document_id, token } => {
				let Ok(token) = token.parse::<SessionToken>() else { return };
				let Some(gdd) = documents.get(&document_id).and_then(|document| document.storage()) else { return };

				// Until the host's state arrives, the document's own id names another room
				let still_joining = token != SessionToken::for_document(gdd.manifest().document_id);
				if gdd.is_shared() && still_joining {
					self.pending_joins.insert(document_id, token);
				}
			}
			SyncMessage::StorageMounted { document_id, local_guest } => {
				let Some(gdd) = documents.get_mut(&document_id).and_then(|document| document.storage_mut()) else {
					return;
				};
				// Every document polls, shared or not, since retirement runs on the frame tick
				self.start_polling(responses);
				if local_guest {
					let channel = document_store.rooms().join(document_id);
					let incoming = channel.incoming();
					gdd.join_locally(channel, UserId(preferences.user_id));
					announce_name(gdd, &preferences.user_name);
					self.local_guests.insert(document_id);
					self.attach(document_id, incoming, None, responses);
				} else {
					self.local_guests.remove(&document_id);
					if let Some(token) = self.pending_joins.remove(&document_id) {
						self.join_session(document_id, gdd, token, preferences, responses);
					} else if gdd.is_shared() && gdd.role().is_none() {
						self.connect_document(document_id, gdd, preferences, responses);
					} else {
						responses.add(SyncMessage::RefreshPanel);
					}
					self.listen(document_id, document_store, responses);
				}
			}
			SyncMessage::FollowRedirect { document_id, token } => {
				if !self.local_guests.contains(&document_id) {
					return;
				}
				let Ok(token) = token.parse::<SessionToken>() else {
					log::warn!("Ignoring a malformed session from another window");
					return;
				};
				let Some(gdd) = documents.get_mut(&document_id).and_then(|document| document.storage_mut()) else {
					return;
				};
				gdd.disconnect();
				self.detach(document_id);
				self.join_session(document_id, gdd, token, preferences, responses);
			}
			SyncMessage::LocalWake { document_id } => {
				let Some(gdd) = documents.get_mut(&document_id).and_then(|document| document.storage_mut()) else {
					self.listening.0.remove(&document_id);
					return;
				};
				// Alone, the writer hosts the windows joining it
				if !gdd.is_shared() {
					let Some(channel) = self.listening.0.remove(&document_id) else { return };
					// Already hosting the windows in its room, which leaving empty brings listening back
					if gdd.role().is_some() {
						return;
					}
					let incoming = channel.incoming();
					gdd.host_locally(channel, UserId(preferences.user_id));
					announce_name(gdd, &preferences.user_name);
					self.local_hosts.insert(document_id);
					self.attach(document_id, incoming, None, responses);
					refresh_session_views(responses);
					return;
				}

				let token = self.session_token(document_id, gdd).to_string();
				let Some(channel) = self.listening.0.get_mut(&document_id) else { return };
				for event in channel.poll() {
					if let TransportEvent::PeerConnected(peer) = event
						&& let Err(error) = channel.send(peer, &SyncPacket::Redirect { token: token.clone() })
					{
						log::error!("Sending another window to the session failed: {error}");
					}
				}
				self.arm_listening(document_id, responses);
			}
			SyncMessage::TookOver { document_id } => {
				if self.local_guests.remove(&document_id) {
					self.local_hosts.insert(document_id);
				}
				// A document in a local room listens once the room empties
				if documents.get(&document_id).and_then(|document| document.storage()).is_some_and(|gdd| gdd.is_shared()) {
					self.listen(document_id, document_store, responses);
				}
				responses.add(SyncMessage::LeaveEmptyLocalRoom { document_id });
				refresh_session_views(responses);
			}
			SyncMessage::LeaveEmptyLocalRoom { document_id } => {
				let Some(gdd) = documents.get_mut(&document_id).and_then(|document| document.storage_mut()) else {
					return;
				};
				if !self.local_hosts.contains(&document_id) || gdd.peers().next().is_some() {
					return;
				}
				gdd.disconnect();
				self.detach(document_id);
				self.listen(document_id, document_store, responses);
				refresh_session_views(responses);
			}
			SyncMessage::Leave => {
				let Some(document_id) = active_document_id else { return };
				let Some(gdd) = documents.get_mut(&document_id).and_then(|document| document.storage_mut()) else {
					return;
				};
				gdd.leave();
				self.detach(document_id);
				self.joined.remove(&document_id);
				refresh_session_views(responses);
			}
			SyncMessage::Fork => {
				let Some(document_id) = active_document_id else { return };
				let Some(document) = documents.get_mut(&document_id) else { return };
				document.stage_name_attribute();
				let Some(gdd) = document.storage_mut() else { return };
				gdd.leave();
				self.detach(document_id);
				self.joined.remove(&document_id);
				// The room derives from the manifest's document id, so a fresh id is a fresh room
				if let Err(error) = gdd.update_manifest(|manifest| manifest.document_id = generate_uuid()) {
					log::error!("Forking the session failed: {error}");
					refresh_session_views(responses);
					return;
				}
				self.host(document_id, gdd, preferences, environment.url, responses);
			}
			SyncMessage::JoinRendered { document_id } => {
				self.building.remove(&document_id);
			}
			SyncMessage::Disconnected { document_id, generation } => {
				if !self.is_current(document_id, generation) {
					return;
				}
				self.detach(document_id);
				// The document stays shared, so it reconnects after a pause and on reopen
				if let Some(gdd) = documents.get_mut(&document_id).and_then(|document| document.storage_mut()) {
					gdd.disconnect();
					self.reconnect_at.insert(document_id, now_ms() + RECONNECT_AFTER_MS);
				}
				refresh_session_views(responses);
			}
			SyncMessage::RefreshPanel => {
				let local_host = active_document_id.is_some_and(|id| self.local_hosts.contains(&id));
				let local_guest = active_document_id.is_some_and(|id| self.local_guests.contains(&id));
				let joining = active_document_id.is_some_and(|id| self.joined.contains_key(&id));
				let layout = collaboration_panel_layout(documents, active_document_id, preferences, environment.url, local_host, local_guest, joining);
				responses.add(LayoutMessage::SendLayout {
					layout,
					layout_target: LayoutTarget::CollaborationPanel,
				});
			}
			SyncMessage::Poll => {
				let cursor = active_cursor(documents, active_document_id, ipp, viewport, tools);
				self.poll(documents, active_document_id, resource_storage.resources_mut(), preferences, cursor, None, responses);
			}
			SyncMessage::Wake { document_id, generation } => {
				if !self.is_current(document_id, generation) {
					return;
				}
				let cursor = active_cursor(documents, active_document_id, ipp, viewport, tools);
				self.poll(documents, active_document_id, resource_storage.resources_mut(), preferences, cursor, Some(document_id), responses);
				// The poll drained the inbox, so the next arrival wakes the next poll
				self.arm(document_id, responses);
			}
			SyncMessage::DeclarationLoaded { document_id, hash, bytes } => {
				let Some(bytes) = bytes else {
					// Stays in `decoding` so it isn't requested every frame
					log::warn!("Declaration {hash} is recorded as held but the byte store has no bytes for it");
					return;
				};
				let Some(document) = documents.get_mut(&document_id) else {
					self.decoding.remove(&(document_id, hash));
					return;
				};
				// A malformed one stays too, and the remote changes wait behind it
				if document.cache_declaration_bytes(hash, &bytes) {
					log::debug!("Decoded held declaration {hash} ({} bytes)", bytes.len());
					self.decoding.remove(&(document_id, hash));
					self.dirty.insert(document_id);
				}
			}
			SyncMessage::ResourceLoaded { document_id, to, hash, bytes } => {
				log::debug!("Sending resource {hash} ({} bytes)", bytes.len());
				let Some(gdd) = documents.get_mut(&document_id).and_then(|document| document.storage_mut()) else {
					return;
				};
				if let Err(error) = gdd.send_resource(to, hash, bytes) {
					log::warn!("Failed to send resource {hash} to a peer: {error}");
				}
			}
		}
	}

	advertise_actions!(SyncMessageDiscriminant; Share, Leave);
}

impl SyncMessageHandler {
	fn host(&mut self, document_id: DocumentId, gdd: &mut GddV1, preferences: &PreferencesMessageHandler, url: &str, responses: &mut VecDeque<Message>) {
		let Some(token) = self.connect_document(document_id, gdd, preferences, responses) else { return };
		responses.add(ClipboardMessage::Write {
			content: TransferData::Text(session_link(url, token)).into(),
		});
		responses.add(WorkspaceMessage::FocusPanel { panel_type: PanelType::Collaboration });
	}

	fn connect_document(&mut self, document_id: DocumentId, gdd: &mut GddV1, preferences: &PreferencesMessageHandler, responses: &mut VecDeque<Message>) -> Option<SessionToken> {
		let token = self.session_token(document_id, gdd);
		let (room, driver) = Room::connect(&token.signaling_url(SIGNALING_SERVER));
		let incoming = room.incoming();
		if let Err(error) = gdd.connect(room, UserId(preferences.user_id)) {
			log::error!("Connecting to the session failed: {error}");
			return None;
		}
		announce_name(gdd, &preferences.user_name);
		self.undecided_since.insert(document_id, now_ms());
		self.reconnect_at.remove(&document_id);
		self.attach(document_id, incoming, Some(driver), responses);
		refresh_session_views(responses);
		Some(token)
	}

	/// The session a document is in or joining, if it is shared.
	pub fn session_of(&self, document_id: DocumentId, gdd: Option<&GddV1>) -> Option<SessionToken> {
		if let Some(token) = self.pending_joins.get(&document_id) {
			return Some(*token);
		}
		let gdd = gdd.filter(|gdd| gdd.is_shared())?;
		Some(self.session_token(document_id, gdd))
	}

	/// The session of a document this window writes, which it is in or would host.
	fn session_token(&self, document_id: DocumentId, gdd: &GddV1) -> SessionToken {
		self.joined.get(&document_id).copied().unwrap_or_else(|| SessionToken::for_document(gdd.manifest().document_id))
	}

	fn join_session(&mut self, document_id: DocumentId, gdd: &mut GddV1, token: SessionToken, preferences: &PreferencesMessageHandler, responses: &mut VecDeque<Message>) {
		let (room, driver) = Room::connect(&token.signaling_url(SIGNALING_SERVER));
		let incoming = room.incoming();
		if let Err(error) = gdd.connect(room, UserId(preferences.user_id)) {
			log::error!("Joining the session failed: {error}");
			return;
		}
		announce_name(gdd, &preferences.user_name);
		self.joined.insert(document_id, token);
		self.attach(document_id, incoming, Some(driver), responses);
		refresh_session_views(responses);
	}

	/// Answers the other windows that join a document this window writes. Alone it hosts them, and shared it sends
	/// them to the session.
	fn listen(&mut self, document_id: DocumentId, document_store: &DocumentStoreHandle, responses: &mut VecDeque<Message>) {
		if self.listening.0.contains_key(&document_id) {
			return;
		}
		self.listening.0.insert(document_id, document_store.rooms().join(document_id));
		self.arm_listening(document_id, responses);
	}

	fn arm_listening(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		let Some(incoming) = self.listening.0.get(&document_id).map(LocalChannel::incoming) else { return };
		let future = async move {
			match incoming.wait().await {
				true => SyncMessage::LocalWake { document_id }.into(),
				false => Message::NoOp,
			}
		};
		responses.add(future);
	}

	/// Runs the transport and polls on each packet, since a hidden browser tab gets about one frame a second.
	fn attach(&mut self, document_id: DocumentId, incoming: Incoming, driver: Option<MessageLoopFuture>, responses: &mut VecDeque<Message>) {
		self.connections += 1;
		self.incoming.insert(document_id, (self.connections, incoming));
		self.arm(document_id, responses);
		if let Some(driver) = driver {
			responses.add(driver_future(document_id, self.connections, driver));
		}
		self.start_polling(responses);
	}

	fn detach(&mut self, document_id: DocumentId) {
		self.incoming.remove(&document_id);
		self.local_hosts.remove(&document_id);
		self.local_guests.remove(&document_id);
		self.building.remove(&document_id);
		self.refused_build.remove(&document_id);
		self.last_cursor.remove(&document_id);
		self.reconnect_at.remove(&document_id);
		self.retry_at.remove(&document_id);
		self.undecided_since.remove(&document_id);
		self.decoding.retain(|&(id, _)| id != document_id);
	}

	fn is_current(&self, document_id: DocumentId, generation: u32) -> bool {
		self.incoming.get(&document_id).is_some_and(|(current, _)| *current == generation)
	}

	fn arm(&mut self, document_id: DocumentId, responses: &mut VecDeque<Message>) {
		let Some((generation, incoming)) = self.incoming.get(&document_id).cloned() else { return };
		let future = async move {
			match incoming.wait().await {
				true => SyncMessage::Wake { document_id, generation }.into(),
				false => Message::NoOp,
			}
		};
		responses.add(future);
	}

	fn start_polling(&mut self, responses: &mut VecDeque<Message>) {
		if self.polling {
			return;
		}
		self.polling = true;
		responses.add(BroadcastMessage::SubscribeEvent {
			on: EventMessage::AnimationFrame,
			send: Box::new(SyncMessage::Poll.into()),
		});
	}

	/// Polls `only`, or every document when it is `None`.
	#[allow(clippy::too_many_arguments)]
	fn poll(
		&mut self,
		documents: &mut HashMap<DocumentId, DocumentMessageHandler>,
		active_document_id: Option<DocumentId>,
		resources: ResourcesHandle,
		preferences: &PreferencesMessageHandler,
		active_cursor: Option<CursorPosition>,
		only: Option<DocumentId>,
		responses: &mut VecDeque<Message>,
	) {
		for (&document_id, document) in documents.iter_mut().filter(|(id, _)| only.is_none_or(|only| only == **id)) {
			let cursor = (Some(document_id) == active_document_id).then(|| active_cursor.clone()).flatten();
			self.poll_document(document_id, document, &resources, preferences, cursor, responses);
		}

		let active_document = active_document_id.and_then(|id| documents.get(&id));
		let remote_cursors = active_document.map(|document| remote_cursors(document, preferences)).unwrap_or_default();
		if remote_cursors != self.remote_cursors {
			self.remote_cursors = remote_cursors.clone();
			responses.add(FrontendMessage::UpdateRemoteCursors { cursors: remote_cursors });
		}

		self.apply_dirty(documents, active_document_id, &resources, responses);

		let joining_documents = self.joining_documents(documents);
		if joining_documents != self.joining_documents {
			self.joining_documents = joining_documents.clone();
			responses.add(FrontendMessage::UpdateJoiningDocuments { joining_documents });
		}
	}

	fn joining_documents(&self, documents: &HashMap<DocumentId, DocumentMessageHandler>) -> Vec<JoiningDocument> {
		let stage = |document_id: &DocumentId, document: &DocumentMessageHandler| {
			if self.building.contains(document_id) {
				return Some(JoinStage::Building);
			}
			if self.pending_joins.contains_key(document_id) {
				return Some(JoinStage::Connecting);
			}
			if self.refused_build.get(document_id).is_some_and(|(build, _)| build.as_ref().is_some_and(PeerBuild::is_older)) {
				return Some(JoinStage::AwaitingUpdate);
			}

			let joining = self.joined.contains_key(document_id) || self.local_guests.contains(document_id);
			let gdd = document.storage().filter(|gdd| joining && gdd.role().is_some() && !gdd.is_synced())?;
			Some(match gdd.incoming_transfer() {
				Some(Transfer { received, total }) => JoinStage::Receiving {
					received: received as u32,
					total: total as u32,
				},
				None => JoinStage::Connecting,
			})
		};

		let mut joining: Vec<_> = documents
			.iter()
			.filter_map(|(&document_id, document)| stage(&document_id, document).map(|stage| JoiningDocument { document_id, stage }))
			.collect();
		joining.sort_by_key(|joining| joining.document_id);
		joining
	}

	fn poll_document(
		&mut self,
		document_id: DocumentId,
		document: &mut DocumentMessageHandler,
		resources: &ResourcesHandle,
		preferences: &PreferencesMessageHandler,
		cursor: Option<CursorPosition>,
		responses: &mut VecDeque<Message>,
	) {
		// A local undo that couldn't apply its changes leaves them here too
		if !document.pending_remote.is_empty() {
			self.dirty.insert(document_id);
		}
		let idle = document.network_interface.transaction_status() == TransactionStatus::Finished;
		let Some(gdd) = document.storage_mut() else { return };
		if let Err(error) = gdd.retire_due(now_ms(), idle) {
			log::error!("Retirement failed: {error}");
		}
		record_profile(gdd, preferences);
		if self.reconnect_at.get(&document_id).is_some_and(|&due| now_ms() >= due) {
			self.reconnect_at.remove(&document_id);
			if gdd.is_shared() && gdd.role().is_none() {
				log::info!("Reconnecting {document_id:?} to its session");
				self.connect_document(document_id, gdd, preferences, responses);
			}
		}

		match gdd.role() {
			None => return,
			Some(Role::Undecided) => {
				let since = *self.undecided_since.entry(document_id).or_insert_with(now_ms);
				// A joiner holds nothing yet, so it waits for a host instead of taking the room
				let may_host = !self.joined.contains_key(&document_id) && !self.local_guests.contains(&document_id);
				if may_host && now_ms() - since >= ROLE_GRACE_MS && gdd.decide_role().is_some() {
					self.undecided_since.remove(&document_id);
					refresh_session_views(responses);
				}
				if self.local_guests.contains(&document_id) && now_ms() - since >= LOCAL_JOIN_TIMEOUT_MS {
					self.detach(document_id);
					responses.add(PortfolioMessage::GuestJoinFailed { document_id });
					return;
				}
				// A host of this build may still greet if only part of the room runs another, and an older one may update
				if let Some((build, refused_at)) = self.refused_build.get(&document_id).cloned()
					&& !build.as_ref().is_some_and(PeerBuild::is_older)
					&& now_ms() - refused_at >= ROLE_GRACE_MS
				{
					gdd.leave();
					self.detach(document_id);
					self.joined.remove(&document_id);
					refresh_session_views(responses);
					responses.add(DialogMessage::DisplayDialogError {
						title: "The session runs another version of Graphite".into(),
						description: incompatible_build_description(build.as_ref()),
					});
					return;
				}
			}
			Some(_) => {
				self.undecided_since.remove(&document_id);
			}
		}

		document.stage_pending_edits(resources);
		let Some(gdd) = document.storage_mut() else { return };
		announce_name(gdd, &preferences.user_name);
		if self.last_cursor.get(&document_id) != Some(&cursor) {
			match gdd.send_cursor(cursor.clone()) {
				Ok(()) => {
					self.last_cursor.insert(document_id, cursor);
				}
				Err(error) => log::warn!("Sending the pointer position failed: {error}"),
			}
		}

		let events = gdd.poll_peers();
		// Taken on every poll, since a full sync can replace the registry without a change event
		let changes = gdd.take_remote_changes();
		if !changes.is_empty() {
			document.pending_remote.extend(changes);
			self.dirty.insert(document_id);
		}
		for event in events {
			match event {
				Event::Synced => {
					log::debug!("Synced with the host, applying its state");
					if self.joined.remove(&document_id).is_some() || self.local_guests.contains(&document_id) {
						self.building.insert(document_id);
					}
					self.refused_build.remove(&document_id);
					refresh_session_views(responses);
					self.dirty.insert(document_id);
					self.fit_after_sync.insert(document_id);
				}
				Event::Changed => {
					self.dirty.insert(document_id);
				}
				Event::ResourceRequested { from, hash } => {
					log::debug!("Peer asked for resource {hash}");
					responses.add(load_resource_future(document_id, from, hash, resources.clone()));
				}
				// The replica already stored the bytes. Only the decoded declaration is missing
				Event::ResourceReceived { hash, bytes } => {
					log::debug!("Received resource {hash} ({} bytes)", bytes.len());
					document.cache_declaration_bytes(hash, &bytes);
					self.dirty.insert(document_id);
				}
				Event::Redirected { token } => responses.add(SyncMessage::FollowRedirect { document_id, token }),
				Event::Incompatible { build } => {
					let joining = self.joined.contains_key(&document_id);
					if build.as_ref().is_some_and(PeerBuild::is_newer) {
						if self.update_offered.insert(document_id) {
							responses.add(DialogMessage::RequestUpdateAvailableDialog { joining });
						}
					} else if joining {
						self.refused_build.entry(document_id).or_insert((build, now_ms()));
					}
				}
				Event::RoleChanged { role } => {
					log::debug!("Session role is now {role:?}");
					refresh_session_views(responses);
				}
				// A new peer hasn't seen the pointer yet, even if it stayed put
				Event::PeerJoined { .. } => {
					self.refused_build.remove(&document_id);
					self.last_cursor.remove(&document_id);
					refresh_session_views(responses);
				}
				Event::PeerLeft { .. } => {
					responses.add(SyncMessage::LeaveEmptyLocalRoom { document_id });
					refresh_session_views(responses);
				}
				Event::ProfileChanged { .. } => refresh_session_views(responses),
				Event::MetadataChanged => refresh_session_views(responses),
				Event::CursorMoved { .. } => {}
			}
		}
	}

	/// Applies remote changes once their resources are cached. Never under an open transaction, whose tool state may
	/// name nodes a peer removed.
	fn apply_dirty(&mut self, documents: &mut HashMap<DocumentId, DocumentMessageHandler>, active_document_id: Option<DocumentId>, resources: &ResourcesHandle, responses: &mut VecDeque<Message>) {
		for document_id in self.dirty.clone() {
			let Some(document) = documents.get_mut(&document_id) else {
				self.dirty.remove(&document_id);
				continue;
			};
			if self.retry_at.get(&document_id).is_some_and(|&due| now_ms() < due) {
				continue;
			}
			let Some(gdd) = document.storage() else { continue };
			let missing = SyncTarget::missing_resources(gdd).len();
			let transaction = document.network_interface.transaction_status();
			if missing > 0 || transaction != TransactionStatus::Finished {
				self.wait(document_id, format!("missing {missing} transaction {transaction:?}"));
				continue;
			}
			// A declaration from an earlier session never came from a peer, so read it from the byte store
			let undecoded = document.undecoded_declaration_hashes();
			if !undecoded.is_empty() {
				self.wait(document_id, format!("decoding {} held declarations", undecoded.len()));
				for hash in undecoded {
					if self.decoding.insert((document_id, hash)) {
						responses.add(decode_declaration_future(document_id, hash, resources.clone()));
					}
				}
				continue;
			}
			self.blocked_reason.remove(&document_id);

			if !document.apply_remote_changes(responses) {
				self.retry_at.insert(document_id, now_ms() + APPLY_RETRY_MS);
			} else {
				self.retry_at.remove(&document_id);
				self.dirty.remove(&document_id);
				// Alone, a tab may be named after its file, and only undo and redo speak for the stored name
				if document.is_in_session() && document.adopt_name_from_storage() {
					responses.add(PortfolioMessage::UpdateOpenDocumentsList);
				}
				document.adopt_guides_from_storage(responses);
				let fit = self.fit_after_sync.remove(&document_id);
				let is_active = Some(document_id) == active_document_id;
				if !is_active {
					self.building.remove(&document_id);
				}

				// The bounds come from the render, so the fit waits for the graph to run
				let mut after_render = Vec::new();
				if is_active && fit {
					after_render.push(DocumentMessage::ZoomCanvasToFitAll.into());
				}
				if is_active && self.building.contains(&document_id) {
					after_render.push(SyncMessage::JoinRendered { document_id }.into());
				}
				if !after_render.is_empty() {
					responses.add(DeferMessage::AfterGraphRun { messages: after_render });
				}
			}
			responses.add(PortfolioMessage::ResolveDocumentResources { document_id });
		}
	}

	fn wait(&mut self, document_id: DocumentId, reason: String) {
		if self.blocked_reason.get(&document_id) != Some(&reason) {
			log::debug!("Applying remote changes to {document_id:?} waits: {reason}");
			self.blocked_reason.insert(document_id, reason);
		}
	}
}

fn driver_future(document_id: DocumentId, generation: u32, driver: MessageLoopFuture) -> Message {
	let future = async move {
		if let Err(error) = driver.await {
			log::warn!("Session transport for {document_id:?} ended: {error}");
		}
		SyncMessage::Disconnected { document_id, generation }.into()
	};
	future.into()
}

fn decode_declaration_future(document_id: DocumentId, hash: ResourceHash, resources: ResourcesHandle) -> Message {
	let future = async move {
		let bytes = resources.load(hash).await.map(|resource| resource.as_ref().to_vec());
		SyncMessage::DeclarationLoaded { document_id, hash, bytes }.into()
	};
	future.into()
}

fn load_resource_future(document_id: DocumentId, to: TransportPeerId, hash: ResourceHash, resources: ResourcesHandle) -> Message {
	let future = async move {
		let Some(resource) = resources.load(hash).await else {
			log::warn!("A peer asked for resource {hash} which is not in the byte store");
			return Message::NoOp;
		};
		SyncMessage::ResourceLoaded {
			document_id,
			to,
			hash,
			bytes: resource.as_ref().to_vec(),
		}
		.into()
	};
	future.into()
}

pub(crate) fn now_ms() -> f64 {
	#[cfg(target_arch = "wasm32")]
	{
		js_sys::Date::now()
	}
	#[cfg(not(target_arch = "wasm32"))]
	{
		std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.map(|elapsed| elapsed.as_secs_f64() * 1000.)
			.unwrap_or(0.)
	}
}

fn incompatible_build_description(build: Option<&PeerBuild>) -> String {
	let short = |hash: &str| hash.get(..8).unwrap_or(hash).to_string();
	let theirs = build.map(|build| format!("build {}", short(&build.hash))).unwrap_or_else(|| "an older build".into());
	format!(
		"For now, everyone in a live session needs the exact same version of Graphite. This window runs build {} and the session runs {theirs}. Reload the page that runs the older version, then join again.",
		short(BUILD)
	)
}

fn refresh_session_views(responses: &mut VecDeque<Message>) {
	responses.add(PortfolioMessage::UpdateOpenDocumentsList);
	responses.add(SyncMessage::RefreshPanel);
}

fn session_link(url: &str, token: SessionToken) -> String {
	format!("{url}?session={token}")
}

fn collaboration_panel_layout(
	documents: &HashMap<DocumentId, DocumentMessageHandler>,
	active_document_id: Option<DocumentId>,
	preferences: &PreferencesMessageHandler,
	url: &str,
	local_host: bool,
	local_guest: bool,
	joining: bool,
) -> Layout {
	let heading = |text: &str| LayoutGroup::row(vec![TextLabel::new(text).bold(true).widget_instance()]);
	let note = |text: &str| LayoutGroup::row(vec![TextLabel::new(text).multiline(true).widget_instance()]);
	let user_name = preferences.user_name.as_str();
	let name_description = "How others in the session see you. Left empty, an anonymous name is shown instead.";
	let name_row = || {
		LayoutGroup::row(vec![
			TextLabel::new("Your name")
				.table_align(true)
				.sizing(WidgetSizing::fixed(90))
				.tooltip_label("Your Name")
				.tooltip_description(name_description)
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			TextInput::new(user_name)
				.placeholder(anonymous_name(UserId(preferences.user_id)))
				.tooltip_label("Your Name")
				.tooltip_description(name_description)
				.on_update(|input: &TextInput| PreferencesMessage::UserName { name: input.value.clone() }.into())
				.widget_instance(),
		])
	};
	let cursors_description = "Draw the other peers' pointers over the document.";
	let cursors_row = || {
		let checkbox_id = CheckboxId::new();
		LayoutGroup::row(vec![
			TextLabel::new("Show cursors")
				.table_align(true)
				.sizing(WidgetSizing::fixed(90))
				.tooltip_label("Show Cursors")
				.tooltip_description(cursors_description)
				.for_checkbox(checkbox_id)
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			CheckboxInput::new(preferences.show_remote_cursors)
				.tooltip_label("Show Cursors")
				.tooltip_description(cursors_description)
				.on_update(|checkbox: &CheckboxInput| PreferencesMessage::ShowRemoteCursors { enabled: checkbox.checked }.into())
				.for_label(checkbox_id)
				.widget_instance(),
		])
	};

	let Some(document) = active_document_id.and_then(|id| documents.get(&id)) else {
		return Layout(vec![note("Open a document to share it.")]);
	};
	let Some(gdd) = document.storage() else {
		return Layout(vec![name_row(), cursors_row(), note("The document's working copy is still being mounted.")]);
	};

	if local_guest {
		return Layout(vec![
			name_row(),
			cursors_row(),
			heading("Open in another window"),
			note("Edits made here and in the other window appear in both. Share it from the window that opened it first."),
		]);
	}
	let role = gdd.role().filter(|_| !local_host);

	let fork = || {
		TextButton::new("Fork")
			.tooltip_label("Fork the session")
			.tooltip_description("Leave this room and host the document as a new session with its own link. The others keep the room they are in.")
			.on_commit(|_| SyncMessage::Fork.into())
			.widget_instance()
	};
	let leave_description = "Leaves the session for good, keeping this document as a local copy that won't reconnect when reopened.";
	let (state, actions, detail) = match role {
		None if gdd.is_shared() => (
			"Disconnected, reconnecting",
			vec![
				TextButton::new("Reconnect")
					.icon("Link")
					.emphasized(true)
					.tooltip_description("Tries to reconnect now, rather than waiting for the next automatic attempt.")
					.on_commit(|_| SyncMessage::Share.into())
					.widget_instance(),
				TextButton::new("Stop Sharing")
					.tooltip_description(leave_description)
					.on_commit(|_| SyncMessage::Leave.into())
					.widget_instance(),
				fork(),
			],
			note("The connection to the session was lost. The editor keeps trying to reconnect, and the document stays editable meanwhile."),
		),
		None => (
			"Not shared",
			vec![
				TextButton::new("Share Live Session")
					.icon("Link")
					.emphasized(true)
					.tooltip_description(match local_host {
						true => "Hosts this document as a live session and copies its link to the clipboard. The other windows editing it join the session too.",
						false => "Hosts this document as a live session and copies its link to the clipboard, ready to send to others.",
					})
					.on_commit(|_| SyncMessage::Share.into())
					.widget_instance(),
			],
			LayoutGroup::column(vec![
				TextLabel::new("Share this document to edit it live with others. Everyone who opens the link works on the same document.")
					.multiline(true)
					.widget_instance(),
			]),
		),
		// A joining guest holds its own id until the host's state arrives, so a link from it would lead elsewhere
		Some(_) if joining => (
			"Connecting",
			vec![
				TextButton::new("Disconnect")
					.tooltip_description(leave_description)
					.on_commit(|_| SyncMessage::Leave.into())
					.widget_instance(),
				fork(),
			],
			note("The link appears once the document has arrived."),
		),
		Some(_) => {
			let token = SessionToken::for_document(gdd.manifest().document_id);
			let link = session_link(url, token);
			let token = token.to_string();
			let copy_token = token.clone();
			(
				"Live session",
				vec![
					TextButton::new("Copy Link")
						.icon("Copy")
						.emphasized(true)
						.tooltip_description("Copies the link that others open to join this session.")
						.on_commit(move |_| {
							ClipboardMessage::Write {
								content: TransferData::Text(link.clone()).into(),
							}
							.into()
						})
						.widget_instance(),
					TextButton::new("Disconnect")
						.tooltip_description(leave_description)
						.on_commit(|_| SyncMessage::Leave.into())
						.widget_instance(),
					fork(),
				],
				LayoutGroup::row(vec![
					TextLabel::new(token)
						.monospace(true)
						.selectable(true)
						.tooltip_label("Session")
						.tooltip_description("Opening the editor with this session in the link joins the room.")
						.widget_instance(),
					IconButton::new("Copy", 24)
						.tooltip_label("Copy Session Token")
						.on_update(move |_| {
							ClipboardMessage::Write {
								content: TransferData::Text(copy_token.clone()).into(),
							}
							.into()
						})
						.widget_instance(),
				]),
			)
		}
	};
	let mut groups = vec![name_row(), cursors_row(), heading(state), LayoutGroup::row(actions), detail];
	if role.is_none() && !gdd.is_shared() {
		let join_description = "Opens the shared document in a new tab, following the session behind the link.";
		groups.push(LayoutGroup::row(vec![
			TextLabel::new("Join a session")
				.table_align(true)
				.sizing(WidgetSizing::fixed(90))
				.tooltip_label("Join a Session")
				.tooltip_description(join_description)
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			TextInput::new("")
				.placeholder("Paste a link")
				.tooltip_label("Join a Session")
				.tooltip_description(join_description)
				.on_update(|input: &TextInput| SyncMessage::Join { token: input.value.clone() }.into())
				.widget_instance(),
		]));
	}

	if gdd.role().is_some() {
		let mut peers: Vec<_> = gdd.peers().collect();
		peers.sort_by_key(|remote| remote.peer);
		groups.push(heading(&format!("In the session ({})", peers.len() + 1)));
		let me = match user_name.is_empty() {
			true => anonymous_name(UserId(preferences.user_id)),
			false => user_name.to_string(),
		};
		groups.push(peer_row(&format!("{me} (you)"), user_name.is_empty()));
		let metadata = gdd.metadata();
		groups.extend(peers.iter().map(|remote| peer_row(&display_name(remote, metadata), is_anonymous(remote, metadata))));
	}
	Layout(groups)
}

fn peer_row(name: &str, anonymous: bool) -> LayoutGroup {
	LayoutGroup::row(vec![TextLabel::new(name).italic(anonymous).widget_instance()])
}

/// Records this user's name in the document. An empty name is recorded only to clear one.
fn record_profile(gdd: &mut GddV1, preferences: &PreferencesMessageHandler) {
	let name = preferences.user_name.trim();
	let user = UserId(preferences.user_id);
	if gdd.metadata().user_name(user).unwrap_or_default() == name {
		return;
	}
	if let Err(error) = gdd.record(Subject::User(user), user_attr::NAME, serde_json::Value::from(name), now_ms()) {
		log::warn!("Recording the display name failed: {error}");
	}
}

fn announce_name(gdd: &mut GddV1, name: &str) {
	if let Err(error) = gdd.set_name(name) {
		log::warn!("Announcing the display name failed: {error}");
	}
}

fn active_cursor(
	documents: &HashMap<DocumentId, DocumentMessageHandler>,
	active_document_id: Option<DocumentId>,
	ipp: &InputPreprocessorMessageHandler,
	viewport: &ViewportMessageHandler,
	tools: &ToolMessageHandler,
) -> Option<CursorPosition> {
	let document = documents.get(&active_document_id?)?;
	cursor_position(document, ipp, viewport, tools)
}

/// The pointer over the viewport, in the graph's network or the document. Rounded, so jitter sends nothing.
fn cursor_position(document: &DocumentMessageHandler, ipp: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler, tools: &ToolMessageHandler) -> Option<CursorPosition> {
	let mouse = ipp.mouse.position;
	let size = viewport.size();
	if mouse.x < 0. || mouse.y < 0. || mouse.x > size.x() || mouse.y > size.y() {
		return None;
	}
	let (to_viewport, space) = shown_space(document)?;
	let position = to_viewport.inverse().transform_point2(mouse);
	if !position.is_finite() {
		return None;
	}
	let tool = tools.active_tool_icon();
	Some(CursorPosition {
		position: [(position.x * 100.).round() / 100., (position.y * 100.).round() / 100.],
		space,
		tool: (!tool.is_empty()).then_some(tool),
	})
}

fn shown_space(document: &DocumentMessageHandler) -> Option<(DAffine2, CursorSpace)> {
	Some(match document.is_graph_overlay_open() {
		true => (graph_to_viewport(document)?, CursorSpace::Graph { network: shown_network(document) }),
		false => (document.metadata().document_to_viewport, CursorSpace::Document),
	})
}

fn remote_cursors(document: &DocumentMessageHandler, preferences: &PreferencesMessageHandler) -> Vec<FrontendRemoteCursor> {
	if !preferences.show_remote_cursors {
		return Vec::new();
	}
	let Some(gdd) = document.storage().filter(|gdd| gdd.role().is_some()) else { return Vec::new() };
	let Some((to_viewport, shown)) = shown_space(document) else { return Vec::new() };
	gdd.peers()
		.filter_map(|remote| {
			let cursor = remote.cursor.as_ref().filter(|cursor| cursor.space == shown)?;
			remote_cursor(remote, UserId(preferences.user_id), cursor, to_viewport, gdd.metadata())
		})
		.collect()
}

/// A peer's pointer in viewport pixels. `None` if not a finite point.
fn remote_cursor(remote: &RemotePeer, own_user: UserId, cursor: &CursorPosition, to_viewport: DAffine2, metadata: &HistoryMetadata) -> Option<FrontendRemoteCursor> {
	let [x, y] = cursor.position;
	let point = to_viewport.transform_point2(DVec2::new(x, y));
	point.is_finite().then(|| FrontendRemoteCursor {
		x: point.x,
		y: point.y,
		name: if remote.user == own_user { "Other Window".to_string() } else { display_name(remote, metadata) },
		anonymous: is_anonymous(remote, metadata),
		color: user_color(remote.user),
		tool: cursor.tool.clone(),
	})
}

fn graph_to_viewport(document: &DocumentMessageHandler) -> Option<DAffine2> {
	let metadata = document.network_interface.network_metadata(document.breadcrumb_network_path())?;
	Some(metadata.persistent_metadata.navigation_metadata.node_graph_to_viewport)
}

fn shown_network(document: &DocumentMessageHandler) -> Vec<u64> {
	document.breadcrumb_network_path().iter().map(|id| id.0).collect()
}

/// The document's record of the user, else the announced name, else the stand-in.
fn display_name(remote: &RemotePeer, metadata: &HistoryMetadata) -> String {
	if let Some(name) = metadata.user_name(remote.user) {
		return name.to_string();
	}
	match remote.name.is_empty() {
		true => anonymous_name(remote.user),
		false => remote.name.clone(),
	}
}

fn is_anonymous(remote: &RemotePeer, metadata: &HistoryMetadata) -> bool {
	metadata.user_name(remote.user).is_none() && remote.name.is_empty()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::application::DEFAULT_ENVIRONMENT;

	#[test]
	fn a_second_join_does_not_drop_the_first() {
		let mut sync = SyncMessageHandler::default();
		let (resource_storage, preferences, ipp, viewport, tools) = Default::default();
		let mut documents = HashMap::new();
		for byte in [1, 2] {
			let context = SyncMessageContext {
				environment: DEFAULT_ENVIRONMENT,
				documents: &mut documents,
				active_document_id: None,
				resource_storage: &resource_storage,
				preferences: &preferences,
				ipp: &ipp,
				viewport: &viewport,
				tools: &tools,
				document_store: &DocumentStoreHandle::default(),
			};
			let token = SessionToken([byte; 16]).to_string();
			sync.process_message(SyncMessage::Join { token }, &mut VecDeque::new(), context);
		}

		let mut tokens: Vec<_> = sync.pending_joins.values().copied().collect();
		tokens.sort_by_key(|token| token.0);
		assert_eq!(tokens, [SessionToken([1; 16]), SessionToken([2; 16])]);
	}
}
