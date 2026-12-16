//! Document store I/O spawned by `PortfolioMessageHandler` as `FutureMessage`s. A future writes only into a
//! container no registered document owns yet; the message loop is the sole writer once a document is
//! registered, and a completion for a document closed meanwhile removes the store entry.

use super::document::DocumentMessageHandler;
use super::document::utility_types::document_metadata::LayerNodeIdentifier;
use super::document::utility_types::error::EditorError;
use super::document::utility_types::network_interface::OutputConnector;
use super::document::utility_types::network_interface::storage_metadata::{apply_network_view_settings, build_interface_from_storage, network_ids_from_entries};
use super::document_locks;
use super::document_migration::*;
use super::portfolio_message::PortfolioMessage;
use crate::application::{GRAPHITE_GIT_COMMIT_HASH, generate_uuid};
use crate::messages::dialog::DialogMessage;
use crate::messages::frontend::FrontendMessage;
use crate::messages::message::Message;
use crate::messages::portfolio::document::utility_types::misc::DocumentId;
use crate::messages::portfolio::sync::SyncMessage;
use crate::messages::resource_storage::ResourcesHandle;
use document_container::store::{DocumentKey, DocumentStore, MemoryStore};
use document_container::{AnyContainer, AsyncContainer};
use document_format::{Error as DocumentFormatError, GddV1, GddV1Layout, Layout, ReadError};
use document_graph_storage::{Declarations, PeerId, UserId};
use graph_craft::application_io::resource::{DataSource, ResourceHash, ResourceStorage};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct DocumentStoreHandle(Arc<dyn DocumentStore>);

impl DocumentStoreHandle {
	pub fn new(store: Arc<dyn DocumentStore>) -> Self {
		Self(store)
	}
}

impl std::ops::Deref for DocumentStoreHandle {
	type Target = dyn DocumentStore;

	fn deref(&self) -> &(dyn DocumentStore + 'static) {
		self.0.as_ref()
	}
}

impl Default for DocumentStoreHandle {
	fn default() -> Self {
		Self(Arc::new(MemoryStore::default()))
	}
}

impl std::fmt::Debug for DocumentStoreHandle {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("DocumentStoreHandle").finish_non_exhaustive()
	}
}

pub(crate) fn document_key(document_id: DocumentId) -> DocumentKey {
	DocumentKey(document_id.0)
}

pub(crate) fn legacy_path() -> &'static str {
	GddV1Layout.legacy_path()
}

/// Beside the whole document, the hash its contents had when they matched the file the user last saved, or [`UNSAVED`]. A tab taking the
/// document over trusts this instead of a tab list it read earlier. Contents count as saved only when this names them, so a missing,
/// unreadable or outdated record, like one a failed write left, makes them read as unsaved.
const SAVED_STATE_PATH: &str = "saved-state";
const UNSAVED: &str = "unsaved";

fn contents_hash(contents: &[u8]) -> String {
	String::from(&ResourceHash::from(contents))
}

/// Writes the whole document with its saved state.
pub(crate) fn write_legacy_document(container: &AnyContainer, document: &mut DocumentMessageHandler) -> document_container::Result<()> {
	let contents = document.serialize_document();
	let hash = contents_hash(contents.as_bytes());
	let saved = document.is_saved();

	// Written every time, since the last one may have failed after it was queued
	if !saved {
		container.write_non_blocking(SAVED_STATE_PATH, UNSAVED.as_bytes())?;
	}
	container.write_non_blocking(legacy_path(), contents.as_bytes())?;
	if saved {
		container.write_non_blocking(SAVED_STATE_PATH, hash.as_bytes())?;
	}

	document.stored_contents_hash = Some(hash);
	Ok(())
}

/// Records that the stored document no longer matches the file the user last saved.
pub(crate) fn record_unsaved(container: &AnyContainer) {
	if let Err(error) = container.write_non_blocking(SAVED_STATE_PATH, UNSAVED.as_bytes()) {
		log::error!("Recording the saved state of a stored document failed: {error}");
	}
}

/// Records that the stored document matches the file the user just saved, if what's stored is its current state.
pub(crate) fn record_saved(container: &AnyContainer, document: &DocumentMessageHandler) {
	let Some(hash) = document.stored_contents_hash.as_ref().filter(|_| document.is_auto_saved()) else {
		return;
	};
	if let Err(error) = container.write_non_blocking(SAVED_STATE_PATH, hash.as_bytes()) {
		log::error!("Recording the saved state of a stored document failed: {error}");
	}
}

/// The recorded saved state, if there is one that could be read.
async fn read_marker(container: &AnyContainer) -> Option<Vec<u8>> {
	match container.read(SAVED_STATE_PATH).await {
		Ok(marker) => Some(marker.as_slice().to_vec()),
		Err(document_container::ContainerError::NotFound(_)) => None,
		Err(error) => {
			log::error!("Reading the saved state of a stored document failed: {error}");
			None
		}
	}
}

/// Reads whether documents this tab holds but hasn't decoded match the file the user last saved, then sends `then`.
/// Each read carries the token it was started with, so one started before the document was handed off and taken back is ignored.
pub(super) async fn read_stored_save_states(store: DocumentStoreHandle, reads: Vec<(DocumentId, u64)>, then: Message) -> Message {
	let mut states = Vec::new();
	for (document_id, token) in reads {
		let saved = async {
			let Ok(Some(container)) = store.open_existing(document_key(document_id)).await else {
				return false;
			};
			let Some(marker) = read_marker(&container).await else { return false };
			// Only a well-formed hash needs the contents read to compare with
			let is_hash = std::str::from_utf8(&marker).is_ok_and(|marker| ResourceHash::try_from(marker).is_ok());
			if !is_hash {
				return false;
			}
			let Ok(contents) = container.read(legacy_path()).await else { return false };
			marker == contents_hash(contents.as_slice()).as_bytes()
		}
		.await;
		states.push((document_id, token, saved));
	}
	PortfolioMessage::StoredSaveStatesRead { states, then: Box::new(then) }.into()
}

/// Lists the stored documents after claiming every one that no other tab holds.
pub(super) async fn list_stored_documents(store: DocumentStoreHandle) -> Message {
	let mut held = Vec::new();
	let claimed = document_locks::with_restore_lock(async {
		// Finish removals cut short, except ones a live tab is still carrying out
		for key in store.list_removing().await? {
			let document_id = DocumentId(key.0);
			if !document_locks::held_here(document_id) && document_locks::claim(document_id).await {
				if let Err(error) = store.remove(key).await {
					log::warn!("Finishing the removal of stored document {document_id:?} failed: {error}");
				}
				document_locks::release(document_id);
			}
		}

		let mut claimed = HashSet::new();
		for key in store.list().await? {
			let document_id = DocumentId(key.0);
			// One this tab already holds is being opened from a file, so it's neither restored nor released here
			if document_locks::held_here(document_id) {
				continue;
			}
			match document_locks::claim(document_id).await {
				true => claimed.insert(document_id),
				false => {
					held.push(document_id);
					false
				}
			};
		}
		// A tab releases a document after removing it, so one claimed just now may be gone
		let remaining = store.list().await.inspect_err(|_| claimed.iter().copied().for_each(document_locks::release))?;
		let documents = remaining.into_iter().map(|key| DocumentId(key.0)).filter(|document_id| claimed.remove(document_id)).collect();
		claimed.into_iter().for_each(document_locks::release);
		Ok::<_, document_container::ContainerError>(documents)
	})
	.await;
	let document_ids = claimed.map_err(|error| log::error!("Listing the document store failed: {error}")).ok();
	PortfolioMessage::StoredDocumentsListed { document_ids, held }.into()
}

pub(super) async fn load_stored_document(store: DocumentStoreHandle, document_id: DocumentId, resources: ResourcesHandle, reset_nodes: bool, send: impl Fn(Message)) -> Message {
	let mut progress = move |stage: &str| send(FrontendMessage::UpdateDocumentLoadProgress { document_id, stage: stage.into() }.into());
	let (document, gdd) = match store.open(document_key(document_id)).await {
		Ok(container) => load_with_progress(container, document_id, &resources, reset_nodes, &mut progress).await,
		Err(error) => {
			log::error!("Opening the stored document {document_id:?} failed: {error}");
			(None, None)
		}
	};
	progress("Resolving resources…");
	let declarations = load_declarations(gdd.as_ref(), &resources, document_id).await;
	progress("Preparing layers and node graph…");
	yield_for_paint().await;
	PortfolioMessage::StoredDocumentLoaded {
		document_id,
		document: document.map(Box::new),
		gdd: gdd.map(Box::new),
		declarations,
	}
	.into()
}

/// Opens the container for a document created in this session.
pub(super) async fn attach_container(store: DocumentStoreHandle, document_id: DocumentId, resources: ResourcesHandle) -> Message {
	let claimed = document_locks::claim(document_id).await;
	let opened = match claimed {
		true => store.open(document_key(document_id)).await.map_err(|error| error.to_string()),
		false => Err("another tab holds it".to_string()),
	};
	let container = match opened {
		Ok(container) => container,
		Err(error) => {
			log::error!("Opening storage for {document_id:?} failed: {error}");
			return PortfolioMessage::StorageAttached {
				document_id,
				container: None,
				gdd: None,
				declarations: Declarations::new(),
			}
			.into();
		}
	};
	let gdd = open_storage_or_fallback_to_legacy(container.clone(), document_id, &resources).await;
	let declarations = load_declarations(gdd.as_ref(), &resources, document_id).await;
	PortfolioMessage::StorageAttached {
		document_id,
		container: Some(container),
		gdd: gdd.map(Box::new),
		declarations,
	}
	.into()
}

/// Marks a closed document for removal while a load still reads it, so its storage isn't restored if this tab goes away first.
pub(super) async fn begin_removing_stored_document(store: DocumentStoreHandle, document_id: DocumentId) -> Message {
	let marked = mark_for_removal(&store, document_id).await;
	PortfolioMessage::StoredDocumentMarked { document_id, marked }.into()
}

/// Removes a closed document's storage. Once it's marked for removal, an interruption can't bring it back, so the tab list may stop listing it.
pub(super) async fn remove_stored_document(store: DocumentStoreHandle, document_id: DocumentId) -> Message {
	let marked = mark_for_removal(&store, document_id).await;
	// Storage left unmarked stays held here, since this tab keeps listing it and no other tab may take it over meanwhile
	if marked {
		if let Err(error) = store.remove(document_key(document_id)).await {
			log::error!("Removing the stored document {document_id:?} failed: {error}");
		}
		document_locks::release(document_id);
	}
	PortfolioMessage::StoredDocumentMarked { document_id, marked }.into()
}

async fn mark_for_removal(store: &DocumentStoreHandle, document_id: DocumentId) -> bool {
	if !document_locks::owns(document_id) {
		log::error!("Not removing the stored document {document_id:?}, since another tab holds it");
		return false;
	}
	store
		.begin_removal(document_key(document_id))
		.await
		.inspect_err(|error| log::error!("Marking the stored document {document_id:?} for removal failed: {error}"))
		.is_ok()
}

/// Joins the session of a stored document another tab holds, as a document and peer of this tab's own.
pub(super) async fn join_stored_session(store: DocumentStoreHandle, source: DocumentId) -> Message {
	let manifest = async {
		let opened = store.open_existing(document_key(source)).await.map_err(|error| error.to_string())?;
		let container = opened.ok_or_else(|| "the other tab closed it".to_string())?;
		GddV1::read_manifest(&container, &GddV1Layout).await.map_err(|error| error.to_string())
	}
	.await;
	match manifest {
		Ok(manifest) => SyncMessage::Join {
			token: peer_transport::SessionToken::for_document(manifest.document_id).to_string(),
		}
		.into(),
		Err(error) => DialogMessage::DisplayDialogError {
			title: "Failed to join the session".into(),
			description: format!("The session's document could not be read: {error}"),
		}
		.into(),
	}
}

/// Materializes a `.gdd` archive into a fresh store container and loads it like a stored document.
#[allow(clippy::too_many_arguments)]
pub(super) async fn open_document_file(
	store: DocumentStoreHandle,
	document_id: DocumentId,
	document_name: Option<String>,
	document_path: Option<PathBuf>,
	content: Vec<u8>,
	fresh_identity: bool,
	resources: ResourcesHandle,
	reset_nodes: bool,
) -> Message {
	let claimed = document_locks::claim(document_id).await;
	let materialized = async {
		if !claimed {
			return Err("another tab holds its storage".to_string());
		}
		let container = store.open(document_key(document_id)).await.map_err(|error| error.to_string())?;
		let resources_prefix = format!("{}/", GddV1Layout.resources_dir());
		document_container::archive::unpack_auto(&content, &mut |path, size, fill| {
			if path.starts_with(&resources_prefix) {
				let mut bytes = vec![0; size];
				fill(&mut bytes)?;
				resources.store(&bytes);
				return Ok(());
			}

			container.write_sized_non_blocking(path, size, fill)
		})
		.map_err(|error| error.to_string())?;
		Ok::<_, String>(container)
	}
	.await;
	let (mut document, mut gdd) = match materialized {
		Ok(container) => load_from_container(container, document_id, &resources, reset_nodes).await,
		Err(error) => {
			log::error!("Opening the document archive for {document_id:?} failed: {error}");
			(None, None)
		}
	};
	// The room derives from the manifest's document id, so a fresh id is a fresh room
	if fresh_identity
		&& let Some(storage) = gdd.as_mut().or_else(|| document.as_mut().and_then(|document| document.storage_mut()))
		&& let Err(error) = storage.update_manifest(|manifest| manifest.document_id = generate_uuid())
	{
		log::error!("Giving the copy of {document_id:?} its own id failed: {error}");
		(document, gdd) = (None, None);
	}
	let declarations = load_declarations(gdd.as_ref(), &resources, document_id).await;
	PortfolioMessage::DocumentFileLoaded {
		document_id,
		document_name,
		document_path,
		document: document.map(Box::new),
		gdd: gdd.map(Box::new),
		declarations,
	}
	.into()
}

/// Builds the document from its legacy file, or from its storage when that file is missing or unreadable.
pub(super) async fn load_from_container(container: AnyContainer, document_id: DocumentId, resources: &ResourcesHandle, reset_nodes: bool) -> (Option<DocumentMessageHandler>, Option<GddV1>) {
	load_with_progress(container, document_id, resources, reset_nodes, &mut |_| {}).await
}

async fn load_with_progress(
	container: AnyContainer,
	document_id: DocumentId,
	resources: &ResourcesHandle,
	reset_nodes: bool,
	progress: &mut impl FnMut(&str),
) -> (Option<DocumentMessageHandler>, Option<GddV1>) {
	progress("Reading document…");
	let legacy = match container.read(legacy_path()).await {
		Ok(bytes) => {
			progress("Decoding document…");
			yield_for_paint().await;
			decode_stored_document(&container, bytes.as_slice(), resources, reset_nodes).await
		}
		Err(error) => Err(error.to_string()),
	};
	match legacy {
		Ok(mut document) => {
			document.set_auto_save_state(true);
			document.container = Some(container.clone());
			progress("Restoring edit history…");
			yield_for_paint().await;
			let gdd = open_storage_or_fallback_to_legacy(container, document_id, resources).await;
			(Some(document), gdd)
		}
		Err(legacy_error) => {
			progress("Recovering document from history…");
			yield_for_paint().await;
			let gdd = match open_migrating(container.clone(), resources).await {
				Ok(gdd) => gdd,
				Err(storage_error) => {
					log::error!("Loading {document_id:?} failed. Legacy: {legacy_error}. Storage: {storage_error}");
					return (None, None);
				}
			};
			log::warn!("Recovering {document_id:?} from storage because its legacy file could not load: {legacy_error}");
			let Some(mut document) = build_document_from_storage(gdd, resources, document_id).await else {
				return (None, None);
			};
			document.container = Some(container);
			// With no stored contents to compare, whether they were saved can't be confirmed
			document.stored_save_state = Some(false);
			(Some(document), None)
		}
	}
}

/// Decodes a stored whole document along with whether its contents match the file the user last saved.
async fn decode_stored_document(container: &AnyContainer, bytes: &[u8], resources: &ResourcesHandle, reset_nodes: bool) -> Result<DocumentMessageHandler, String> {
	let hash = contents_hash(bytes);
	let saved = read_marker(container).await.is_some_and(|marker| marker == hash.as_bytes());
	let mut document = decode_legacy_document(bytes, resources, reset_nodes)?;
	document.stored_save_state = Some(saved);
	document.stored_contents_hash = Some(hash);
	Ok(document)
}

fn decode_legacy_document(bytes: &[u8], resources: &ResourcesHandle, reset_nodes: bool) -> Result<DocumentMessageHandler, String> {
	let text = String::from_utf8(bytes.to_vec()).map_err(|error| error.to_string())?;
	load_legacy_document(text, resources, reset_nodes).map_err(|error| error.to_string())
}

/// Lets the browser paint the progress stage just announced before the synchronous work that follows blocks it.
async fn yield_for_paint() {
	#[cfg(all(target_family = "wasm", feature = "wasm"))]
	{
		// A hidden page doesn't paint, and its throttled timers would only slow the work down
		let Some(window) = web_sys::window() else { return };
		if window.document().is_none_or(|document| document.hidden()) {
			return;
		}
		let _ = wasm_bindgen_futures::JsFuture::from(js_sys::Promise::new(&mut |resolve, _| {
			if window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 16).is_err() {
				let _ = resolve.call0(&wasm_bindgen::JsValue::UNDEFINED);
			}
		}))
		.await;
	}
}

/// Decodes a document another tab owns so this one can show it. Its files are read without ever being written,
/// and the decoded copy has no container, so nothing done to it can reach the owner's storage.
pub(super) async fn load_read_only_document(store: DocumentStoreHandle, document_id: DocumentId, generation: u64, resources: ResourcesHandle, reset_nodes: bool, send: impl Fn(Message)) -> Message {
	let progress = |stage: &str| send(FrontendMessage::UpdateDocumentLoadProgress { document_id, stage: stage.into() }.into());
	progress("Reading document…");

	let document = async {
		let container = store.open_existing(document_key(document_id)).await.ok()??;

		// The legacy file holds the whole current document, so the edit history only matters when it's unreadable
		if let Ok(bytes) = container.read(legacy_path()).await {
			progress("Decoding document…");
			yield_for_paint().await;
			match decode_stored_document(&container, bytes.as_slice(), &resources, reset_nodes).await {
				Ok(document) => return Some(document),
				Err(error) => log::warn!("Showing {document_id:?} from its history because its legacy file could not load: {error}"),
			}
		}

		progress("Recovering document from history…");
		yield_for_paint().await;
		let snapshot = AnyContainer::Memory(document_container::backends::memory::MemoryBackend::new());
		let mut directories = vec![String::new()];
		while let Some(directory) = directories.pop() {
			for path in container.list(&directory).await.ok()? {
				snapshot.write(&path, container.read(&path).await.ok()?.as_slice()).await.ok()?;
			}
			directories.extend(container.list_dirs(&directory).await.ok()?);
		}
		let gdd = open_migrating(snapshot, &resources)
			.await
			.inspect_err(|error| log::error!("Showing {document_id:?} failed: {error}"))
			.ok()?;
		let mut document = build_document_from_storage(gdd, &resources, document_id).await?;
		document.container = None;
		document.stored_save_state = Some(false);
		Some(document)
	}
	.await;

	PortfolioMessage::ReadOnlyDocumentLoaded {
		document_id,
		generation,
		document: document.map(Box::new),
	}
	.into()
}

/// Open a document's storage, offering its migrations the compiler and the global cache's declarations.
async fn open_migrating(container: AnyContainer, resources: &dyn ResourceStorage) -> Result<GddV1, DocumentFormatError> {
	let host = migration_compiled::CompilerHost::default();
	GddV1::open_in_with(container, GddV1Layout, Some(resources), Some(&host)).await
}

async fn open_storage_or_fallback_to_legacy(container: AnyContainer, document_id: DocumentId, resources: &dyn ResourceStorage) -> Option<GddV1> {
	match open_migrating(container.clone(), resources).await {
		Ok(gdd) => return Some(gdd),
		Err(DocumentFormatError::MissingManifest) => {}
		// Container I/O, newer-format, and migration errors keep the existing files, since a later build can still read them. Anything else is broken data the legacy document replaces.
		Err(error @ (DocumentFormatError::Container(_) | DocumentFormatError::Read(ReadError::Container(_)) | DocumentFormatError::UnsupportedVersion { .. } | DocumentFormatError::Migration(_))) => {
			log::error!("Opening storage for {document_id:?} failed: {error}");
			return None;
		}
		Err(error) => log::warn!("Storage for {document_id:?} is unusable and will be rebuilt from the legacy document: {error}"),
	}
	let version = GRAPHITE_GIT_COMMIT_HASH.to_string();
	let created = async {
		for path in container.list("").await? {
			if path != legacy_path() && path != SAVED_STATE_PATH {
				container.remove(&path).await?;
			}
		}
		let peer = PeerId(generate_uuid());
		GddV1::create_in(container, GddV1Layout, peer, UserId(peer.0), document_id.0, version.clone(), version)
	}
	.await;
	match created {
		Ok(gdd) => Some(gdd),
		Err(error) => {
			log::error!("Creating storage for {document_id:?} failed: {error}");
			None
		}
	}
}

/// Decoded proto-node declarations for every node `gdd` or its history references, from the global cache.
async fn load_declarations(gdd: Option<&GddV1>, resources: &ResourcesHandle, document_id: DocumentId) -> Declarations {
	let Some(gdd) = gdd else { return Declarations::new() };

	// A container written before resources stayed out of it still holds some
	hydrate_resources(gdd, resources, document_id).await;
	gdd.declarations(resources).await
}

/// Move every resource stored in `gdd`'s container into the global cache.
async fn hydrate_resources(gdd: &GddV1, byte_store: &ResourcesHandle, document_id: DocumentId) {
	let hashes = match gdd.resource_hashes().await {
		Ok(hashes) => hashes,
		Err(error) => {
			log::error!("Opening document {document_id:?}: failed to list resources: {error}");
			return;
		}
	};

	for hash in hashes {
		if !byte_store.contains(&hash) {
			match gdd.read_resource(&hash).await {
				Ok(holder) => {
					byte_store.store(holder.as_slice());
				}
				Err(error) => {
					log::error!("Opening document {document_id:?}: failed to read resource {hash}: {error}");
					continue;
				}
			}
		}
		if let Err(error) = gdd.remove_resource(&hash) {
			log::error!("Opening document {document_id:?}: failed to remove resource {hash}: {error}");
		}
	}
}

/// Storage session -> runtime interface. Resources stored in the container are hydrated into the global cache first.
async fn build_document_from_storage(gdd: GddV1, byte_store: &ResourcesHandle, document_id: DocumentId) -> Option<DocumentMessageHandler> {
	hydrate_resources(&gdd, byte_store, document_id).await;

	let declarations = gdd.declarations(byte_store).await;
	let (network, node_entries, network_entries) = match gdd.registry().to_runtime_with_full_metadata(&declarations, gdd.blobs()) {
		Ok(result) => result,
		Err(error) => {
			log::error!("Opening document {document_id:?}: failed to convert registry to runtime: {error}");
			return None;
		}
	};
	let network_ids = network_ids_from_entries(&network_entries);
	let mut interface = build_interface_from_storage(network, node_entries, network_entries);
	apply_network_view_settings(&mut interface, &network_ids, gdd.network_view_settings());
	interface.give_diverged_catalog_entries_new_ids();
	// TODO: Run document upgrades here once this format has a versioned migration

	let mut document = DocumentMessageHandler::from_storage(interface, gdd, declarations, byte_store.storage(), String::new(), None);
	document.finalize_storage_load();
	Some(document)
}

/// Deserializes a legacy `.graphite` document, running the migrations and importing its embedded resources.
pub(super) fn load_legacy_document(document_serialized_content: String, byte_store: &impl ResourceStorage, reset_node_definitions_on_open: bool) -> Result<DocumentMessageHandler, EditorError> {
	// Upgrade the document being opened to use fresh copies of all nodes
	let reset_node_definitions_on_open = reset_node_definitions_on_open || document_migration_reset_node_definition(&document_serialized_content);
	let predates_ranked_types = document_migration_predates_ranked_types(&document_serialized_content);
	// Upgrade the document being opened with string replacements on the original JSON
	let document_serialized_content = document_migration_string_preprocessing(document_serialized_content);
	// Upgrade resources from being referenced by hash to being referenced by ID
	let (document_serialized_content, resource_hash_to_id_migration_map) = document_migration_replace_resources_referenced_by_hash(document_serialized_content);

	let mut document = DocumentMessageHandler::deserialize_document(&document_serialized_content)?;
	document.network_interface.lift_nested_networks();

	// Upgrade the document's nodes to be compatible with the latest version
	document_migration_upgrades(&mut document, reset_node_definitions_on_open);
	if predates_ranked_types {
		document_migration_combine_dimensions_input(&mut document);
	}

	// Load the document's embedded resources into the resource storage
	std::mem::take(&mut document.resources.embedded).into_iter().for_each(|(hash, resource)| {
		let data: Arc<[u8]> = Arc::from(resource.as_ref());
		if ResourceHash::from(data.as_ref()) != hash {
			log::error!("Resource hash mismatch for resource with hash {hash}");
			return;
		}
		byte_store.store(&data);

		// TODO: Eventually remove this document upgrade code
		// Register any resources that were previously referenced by hash
		if let Some(id) = resource_hash_to_id_migration_map.get(&hash)
			&& !document.resources.registry.contains(id)
		{
			document.resources.registry.resolve(id, hash);
			document.resources.registry.push_source_back(id, DataSource::Embedded);
		}
	});

	// Ensure each node has the metadata for its inputs
	for (node_id, node, path) in document.network_interface.document_network().clone().recursive_nodes() {
		document.network_interface.validate_input_metadata(node_id, node, &path);
		document.network_interface.validate_output_names(node_id, node, &path);
		document.network_interface.validate_descriptions(node_id, node, &path);
	}

	// Ensure layers are positioned as stacks if they are upstream siblings of another layer
	document.network_interface.load_structure();
	let all_layers = LayerNodeIdentifier::ROOT_PARENT.descendants(document.network_interface.document_metadata()).collect::<Vec<_>>();
	for layer in all_layers {
		let Some((downstream_node, input_index)) = document
			.network_interface
			.outward_wires(&[])
			.and_then(|outward_wires| outward_wires.get(&OutputConnector::primary_output(layer.to_node())))
			.and_then(|outward_wires| outward_wires.first())
			.and_then(|input_connector| input_connector.node_id().map(|node_id| (node_id, input_connector.input_index())))
		else {
			continue;
		};

		// If the downstream node is a layer and the input is the first input and the current layer is not in a stack
		if input_index == 0 && document.network_interface.is_layer(&downstream_node, &[]) && !document.network_interface.is_stack(&layer.to_node(), &[]) {
			// Ensure the layer is horizontally aligned with the downstream layer to prevent changing the layout of old files
			let (Some(layer_position), Some(downstream_position)) = (document.network_interface.position(&layer.to_node(), &[]), document.network_interface.position(&downstream_node, &[])) else {
				log::error!("Could not get position for layer {:?} or downstream node {} when opening file", layer.to_node(), downstream_node);
				continue;
			};

			if layer_position.x == downstream_position.x {
				document.network_interface.set_stack_position_calculated_offset(&layer.to_node(), &downstream_node, &[]);
			}
		}
	}

	document.network_interface.give_diverged_catalog_entries_new_ids();
	document.network_interface.adopt_catalog_interfaces();
	document.network_interface.give_reused_node_ids_new_ids();
	document.network_interface.discard_deltas();
	document.require_whole_document_stage();

	Ok(document)
}

#[cfg(test)]
mod tests {
	use super::*;
	use document_container::backends::memory::MemoryBackend;

	#[tokio::test]
	async fn the_stored_document_records_whether_it_was_saved() {
		let container = AnyContainer::Memory(MemoryBackend::new());
		let stored_saved = async |container: &AnyContainer| {
			let contents = container.read(legacy_path()).await.unwrap();
			read_marker(container).await.is_some_and(|marker| marker == contents_hash(contents.as_slice()).as_bytes())
		};
		let mut document = DocumentMessageHandler::default();

		// Contents stored without a recorded saved state, as older builds left them, read as unsaved
		container.write(legacy_path(), document.serialize_document().as_bytes()).await.unwrap();
		assert!(!stored_saved(&container).await);

		write_legacy_document(&container, &mut document).unwrap();
		assert!(!stored_saved(&container).await);

		document.set_save_state(true);
		write_legacy_document(&container, &mut document).unwrap();
		assert!(stored_saved(&container).await);

		// The recorded hash names the contents, so contents written without it can't read as saved
		container.write(legacy_path(), b"{}").await.unwrap();
		assert!(!stored_saved(&container).await);

		// Saving records the hash of what was last stored
		write_legacy_document(&container, &mut document).unwrap();
		document.set_auto_save_state(true);
		container.write(SAVED_STATE_PATH, UNSAVED.as_bytes()).await.unwrap();
		record_saved(&container, &document);
		assert!(stored_saved(&container).await);
	}

	#[tokio::test]
	async fn a_failed_migration_keeps_the_stored_document() {
		let container = AnyContainer::Memory(MemoryBackend::new());
		let mut gdd = GddV1::create_in(container.clone(), GddV1Layout, PeerId(1), UserId(1), 1, "editor".into(), "std".into()).unwrap();

		// No format step starts from version 0, so the migration fails
		gdd.update_manifest(|manifest| manifest.format_version = 0).unwrap();
		let files = container.list("").await.unwrap();

		assert!(
			open_storage_or_fallback_to_legacy(container.clone(), DocumentId(1), &graph_craft::application_io::resource::HashMapResourceStorage::new())
				.await
				.is_none()
		);
		assert_eq!(container.list("").await.unwrap(), files, "the document's files should survive for a build that can migrate them");
		let manifest = container
			.read(&document_format::io::path_for(GddV1Layout.manifest_basename(), document_format::MANIFEST_CODEC))
			.await
			.unwrap();
		assert!(String::from_utf8_lossy(manifest.as_slice()).contains("\"format_version\": 0"));
	}
}
