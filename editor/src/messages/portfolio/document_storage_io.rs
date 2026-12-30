//! Document store I/O spawned by `PortfolioMessageHandler` as `FutureMessage`s. A future writes only into a
//! container no registered document owns yet; the message loop is the sole writer once a document is
//! registered, and a completion for a document closed meanwhile removes the store entry.

use super::document::DocumentMessageHandler;
use super::document::utility_types::document_metadata::LayerNodeIdentifier;
use super::document::utility_types::error::EditorError;
use super::document::utility_types::network_interface::OutputConnector;
use super::document::utility_types::network_interface::storage_metadata::{apply_network_view_settings, build_interface_from_storage, network_ids_from_entries};
use super::document_locks::{DocumentLocks, MemoryLockManager};
use super::document_migration::*;
use super::local_rooms::LocalRooms;
use super::portfolio_message::PortfolioMessage;
use crate::application::{GRAPHITE_GIT_COMMIT_HASH, generate_uuid};
use crate::messages::message::Message;
use crate::messages::portfolio::document::utility_types::misc::DocumentId;
use crate::messages::resource_storage::ResourcesHandle;
use document_container::backends::memory::MemoryBackend;
use document_container::store::{DocumentKey, DocumentStore, MemoryStore};
use document_container::{AnyContainer, AsyncContainer};
use document_format::{Error as DocumentFormatError, GsdV1, GsdV1Layout, Layout, ReadError};
use document_graph_storage::{Declarations, PeerId, UserId};
use graph_craft::application_io::resource::{DataSource, ResourceHash, ResourceStorage};
use peer_transport::MemoryRooms;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;

/// The document store with this window's locks on its documents and the rooms it shares them in with other windows.
#[derive(Clone)]
pub struct DocumentStoreHandle {
	store: Arc<dyn DocumentStore>,
	locks: Arc<dyn DocumentLocks>,
	rooms: Arc<dyn LocalRooms>,
}

impl DocumentStoreHandle {
	pub fn new(store: Arc<dyn DocumentStore>, locks: Arc<dyn DocumentLocks>, rooms: Arc<dyn LocalRooms>) -> Self {
		Self { store, locks, rooms }
	}

	pub fn locks(&self) -> &dyn DocumentLocks {
		self.locks.as_ref()
	}

	pub fn rooms(&self) -> &dyn LocalRooms {
		self.rooms.as_ref()
	}
}

impl std::ops::Deref for DocumentStoreHandle {
	type Target = dyn DocumentStore;

	fn deref(&self) -> &(dyn DocumentStore + 'static) {
		self.store.as_ref()
	}
}

impl Default for DocumentStoreHandle {
	fn default() -> Self {
		Self::new(Arc::new(MemoryStore::default()), Arc::new(MemoryLockManager::default().window()), Arc::new(MemoryRooms::default()))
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
	GsdV1Layout.legacy_path()
}

/// Lists the stored documents after claiming every one that no other tab holds.
pub(super) async fn list_stored_documents(store: DocumentStoreHandle) -> Message {
	let mut held = Vec::new();
	let claimed = async {
		for key in store.list_removing().await? {
			let document_id = DocumentId(key.0);
			if store.locks().claim(document_id).await {
				if let Err(error) = store.remove(key).await {
					log::warn!("Finishing the removal of the stored document {document_id:?} failed: {error}");
				}
				store.locks().release(document_id);
			}
		}

		let mut claimed = HashSet::new();
		for key in store.list().await? {
			let document_id = DocumentId(key.0);
			match store.locks().claim(document_id).await {
				true => claimed.insert(document_id),
				false => {
					held.push(document_id);
					false
				}
			};
		}
		// A tab releases a document after removing it, so one claimed just now may be gone
		let remaining = store.list().await.inspect_err(|_| claimed.iter().for_each(|&document_id| store.locks().release(document_id)))?;
		Ok::<_, document_container::ContainerError>(remaining.into_iter().map(|key| DocumentId(key.0)).filter(|document_id| claimed.contains(document_id)).collect())
	}
	.await;
	let document_ids = claimed.map_err(|error| log::error!("Listing the document store failed: {error}")).ok();
	PortfolioMessage::StoredDocumentsListed { document_ids, held }.into()
}

/// What an autosave writes for a document.
#[derive(Hash)]
pub(super) struct DocumentContents {
	serialized: String,
	/// Whether it's saved to a file of its own, and as what.
	saved_state: String,
}

impl DocumentContents {
	pub fn of(document: &DocumentMessageHandler) -> Self {
		Self {
			serialized: document.serialize_document(),
			saved_state: if document.is_saved() { document.saved_state_hash() } else { UNSAVED.to_string() },
		}
	}

	pub fn write(self, container: &AnyContainer) -> document_container::Result<()> {
		container.write_non_blocking(legacy_path(), self.serialized.as_bytes())?;
		container.write_non_blocking(SAVED_STATE_PATH, self.saved_state.as_bytes())
	}

	pub fn content_hash(&self) -> u64 {
		let mut hasher = std::hash::DefaultHasher::new();
		self.hash(&mut hasher);
		hasher.finish()
	}
}

pub(super) const SAVED_STATE_PATH: &str = "saved-state";
pub(super) const UNSAVED: &str = "unsaved";

/// Claims and decodes a stored document, unless another window holds it.
pub(super) async fn load_stored_document(store: DocumentStoreHandle, document_id: DocumentId, resources: ResourcesHandle) -> Message {
	if !store.locks().claim(document_id).await {
		return PortfolioMessage::StoredDocumentHeld { document_id }.into();
	}
	let mut saved_state = None;
	let (document, gsd) = match store.open_existing(document_key(document_id)).await {
		Ok(Some(container)) => {
			saved_state = container.read(SAVED_STATE_PATH).await.ok().and_then(|bytes| String::from_utf8(bytes.as_slice().to_vec()).ok());
			load_from_container(container, document_id, &resources).await
		}
		Ok(None) => (None, None),
		Err(error) => {
			log::error!("Opening the stored document {document_id:?} failed: {error}");
			(None, None)
		}
	};
	let declarations = load_declarations(gsd.as_ref(), &resources, document_id).await;
	PortfolioMessage::StoredDocumentLoaded {
		document_id,
		document: document.map(Box::new),
		gsd: gsd.map(Box::new),
		declarations,
		saved_state,
	}
	.into()
}

/// Opens the container for a document created in this session, or one in memory when the store can't, since undo needs it.
pub(super) async fn attach_container(store: DocumentStoreHandle, document_id: DocumentId, resources: ResourcesHandle) -> Message {
	store.locks().claim(document_id).await;
	let (container, is_stored) = match store.open(document_key(document_id)).await {
		Ok(container) => (container, true),
		Err(error) => {
			log::error!("Opening storage for {document_id:?} failed: {error}");
			(AnyContainer::Memory(MemoryBackend::new()), false)
		}
	};
	let gsd = open_storage_or_fallback_to_legacy(container.clone(), document_id, &resources).await;
	let declarations = load_declarations(gsd.as_ref(), &resources, document_id).await;
	PortfolioMessage::StorageAttached {
		document_id,
		is_stored,
		container: Some(container),
		gsd: gsd.map(Box::new),
		declarations,
	}
	.into()
}

pub(super) async fn mark_stored_document_removed(store: DocumentStoreHandle, document_id: DocumentId) -> Message {
	if let Err(error) = store.begin_removal(document_key(document_id)).await {
		log::error!("Marking the stored document {document_id:?} for removal failed: {error}");
	}
	Message::NoOp
}

pub(super) async fn remove_stored_document(store: DocumentStoreHandle, document_id: DocumentId) -> Message {
	if let Err(error) = store.remove(document_key(document_id)).await {
		log::error!("Removing the stored document {document_id:?} failed: {error}");
	}
	store.locks().release(document_id);
	Message::NoOp
}

/// Removes a document this window has not decoded, unless another window holds it and closes it there.
pub(super) async fn remove_undecoded_document(store: DocumentStoreHandle, document_id: DocumentId) -> Message {
	if let Err(error) = store.begin_removal(document_key(document_id)).await {
		log::error!("Marking the stored document {document_id:?} for removal failed: {error}");
	}
	if !store.locks().claim(document_id).await {
		return Message::NoOp;
	}
	remove_stored_document(store, document_id).await
}

/// Opens empty in-memory storage for a document another window writes, which fills it once it joins that window's room.
pub(super) async fn open_guest_storage(document_id: DocumentId, resources: ResourcesHandle) -> Message {
	let container = AnyContainer::Memory(MemoryBackend::new());
	let gsd = open_storage_or_fallback_to_legacy(container.clone(), document_id, &resources).await;
	PortfolioMessage::GuestStorageOpened {
		document_id,
		container: Some(container),
		gsd: gsd.map(Box::new),
	}
	.into()
}

/// Opens the stored container of a document this window joined as a guest and now writes, listing the files it has.
pub(super) async fn open_takeover_container(store: DocumentStoreHandle, document_id: DocumentId) -> Message {
	let opened = async {
		let container = store
			.open_existing(document_key(document_id))
			.await?
			.ok_or_else(|| document_container::ContainerError::NotFound(format!("{document_id:?}")))?;
		let mut stale_files = Vec::new();
		let mut directories = vec![String::new()];
		while let Some(directory) = directories.pop() {
			stale_files.extend(container.list(&directory).await?);
			directories.extend(container.list_dirs(&directory).await?);
		}
		Ok::<_, document_container::ContainerError>((container, stale_files))
	}
	.await;
	let (container, stale_files) = match opened {
		Ok((container, stale_files)) => (Some(container), stale_files),
		Err(error) => {
			log::error!("Opening the stored {document_id:?} to take it over failed: {error}");
			(None, Vec::new())
		}
	};
	PortfolioMessage::TakeoverContainerOpened { document_id, container, stale_files }.into()
}

/// Replaces the files of `destination` with those of the in-memory `source` at once, the manifest last.
pub(super) fn copy_guest_storage(source: &MemoryBackend, destination: &AnyContainer, stale_files: &[String]) -> document_container::Result<()> {
	use document_container::Container;

	let manifest_path = document_format::io::path_for(GsdV1Layout.manifest_basename(), document_format::MANIFEST_CODEC);

	let mut paths = Vec::new();
	let mut directories = vec![String::new()];
	while let Some(directory) = directories.pop() {
		paths.extend(Container::list(source, &directory)?);
		directories.extend(Container::list_dirs(source, &directory)?);
	}
	paths.sort_by_key(|path| *path == manifest_path);

	for stale in stale_files.iter().filter(|stale| !paths.contains(stale)) {
		destination.remove_non_blocking(stale)?;
	}
	for path in paths {
		destination.write_non_blocking(&path, Container::read(source, &path)?.as_slice())?;
	}
	Ok(())
}

/// Removes a closed document from the store once its queued writes landed, unless another window waits to take it over.
pub(super) async fn close_stored_document(store: DocumentStoreHandle, document_id: DocumentId, container: Option<AnyContainer>) -> Message {
	if let Some(container) = container {
		container.flush().await;
	}
	remove_stored_document(store, document_id).await
}

/// Waits until the window holding `document_id` lets it go, then takes it over. It may have been removed meanwhile.
pub(super) async fn wait_for_held_document(store: DocumentStoreHandle, document_id: DocumentId) -> Message {
	let claimed = store.locks().claim_when_free(document_id).await;
	// A failed listing leaves loading to report the document as unreadable
	let stored = store.list().await.map_or(true, |stored| stored.contains(&document_key(document_id)));
	PortfolioMessage::HeldDocumentFreed {
		document_id,
		available: claimed && stored,
	}
	.into()
}

/// Materializes a `.gsd` archive in memory, loads and migrates it there, then moves it into a fresh store container.
/// Each store write costs a round trip on OPFS, so the loading never waits on them. It stays in memory when the store can't hold it.
#[allow(clippy::too_many_arguments)]
pub(super) async fn open_document_file(
	store: DocumentStoreHandle,
	document_id: DocumentId,
	document_name: Option<String>,
	document_path: Option<PathBuf>,
	content: Vec<u8>,
	fresh_identity: bool,
	resources: ResourcesHandle,
) -> Message {
	store.locks().claim(document_id).await;

	let in_memory = AnyContainer::Memory(MemoryBackend::new());
	let resources_prefix = format!("{}/", GsdV1Layout.resources_dir());
	let unpacked = document_container::archive::unpack_auto(&content, &mut |path, size, fill| {
		if path.starts_with(&resources_prefix) {
			let mut bytes = vec![0; size];
			fill(&mut bytes)?;
			resources.store(&bytes);
			return Ok(());
		}

		in_memory.write_sized_non_blocking(path, size, fill)
	});

	let (mut document, mut gsd) = match unpacked {
		Ok(()) => load_from_container(in_memory.clone(), document_id, &resources).await,
		Err(error) => {
			log::error!("Opening the document archive for {document_id:?} failed: {error}");
			(None, None)
		}
	};
	// The room derives from the manifest's document id, so a fresh id is a fresh room
	if fresh_identity
		&& let Some(storage) = gsd.as_mut().or_else(|| document.as_mut().and_then(|document| document.storage_mut()))
		&& let Err(error) = storage.update_manifest(|manifest| manifest.document_id = generate_uuid())
	{
		log::error!("Giving the copy of {document_id:?} its own id failed: {error}");
		(document, gsd) = (None, None);
	}

	let mut is_stored = true;
	if document.is_some() {
		let moved = async {
			let stored = store.open(document_key(document_id)).await?;
			if let Err(error) = queue_copy_with_manifest_last(&in_memory, &stored).await {
				// A partial copy would be listed as a document that can't be read
				stored.flush().await;
				store.remove(document_key(document_id)).await?;
				return Err(error);
			}
			Ok::<_, document_container::ContainerError>(stored)
		}
		.await;

		match moved {
			Ok(stored) => {
				if let Some(storage) = gsd.as_mut().or_else(|| document.as_mut().and_then(|document| document.storage_mut())) {
					storage.rebind_working(stored.clone());
				}
				if let Some(document) = &mut document {
					document.container = Some(stored);
				}
			}
			Err(error) => {
				log::error!("Storing the opened document {document_id:?} failed: {error}");
				is_stored = false;
			}
		}
	}

	let declarations = load_declarations(gsd.as_ref(), &resources, document_id).await;
	PortfolioMessage::DocumentFileLoaded {
		document_id,
		document_name,
		document_path,
		is_stored,
		document: document.map(Box::new),
		gsd: gsd.map(Box::new),
		declarations,
	}
	.into()
}

/// Queues every file of `source` into `destination`. The manifest goes last, so storage cut off midway reads as missing
/// and is rebuilt from the legacy file.
async fn queue_copy_with_manifest_last(source: &AnyContainer, destination: &AnyContainer) -> document_container::Result<()> {
	let manifest_path = document_format::io::path_for(GsdV1Layout.manifest_basename(), document_format::MANIFEST_CODEC);
	let mut manifest = None;

	let mut directories = vec![String::new()];
	while let Some(directory) = directories.pop() {
		for path in source.list(&directory).await? {
			let bytes = source.read(&path).await?;
			if path == manifest_path {
				manifest = Some(bytes);
				continue;
			}
			destination.write_non_blocking(&path, bytes.as_slice())?;
		}
		directories.extend(source.list_dirs(&directory).await?);
	}

	if let Some(bytes) = manifest {
		destination.write_non_blocking(&manifest_path, bytes.as_slice())?;
	}
	Ok(())
}

/// Builds the document from its storage. The legacy file only stands in when the storage is missing or unusable.
pub(super) async fn load_from_container(container: AnyContainer, document_id: DocumentId, resources: &ResourcesHandle) -> (Option<DocumentMessageHandler>, Option<GsdV1>) {
	let storage_error = match open_migrating(container.clone(), resources).await {
		Ok(gsd) => match build_document_from_storage(gsd, resources, document_id).await {
			Ok(mut document) => {
				document.container = Some(container);
				return (Some(document), None);
			}
			// Keeping the storage stages the legacy document onto its history
			Err(gsd) => {
				let Some(document) = load_legacy_from(&container, document_id, resources).await else {
					return (None, None);
				};
				return (Some(document), Some(*gsd));
			}
		},
		Err(error) => error,
	};

	// Only replace the storage once the legacy document is known to load, so a document with neither keeps its files
	let Some(document) = load_legacy_from(&container, document_id, resources).await else {
		log::error!("Loading {document_id:?} failed, since its storage could not open either: {storage_error}");
		return (None, None);
	};
	let gsd = replace_unopenable_storage(container, document_id, storage_error).await;
	(Some(document), gsd)
}

/// Loads the legacy file of `container`, logging why when it is missing or broken.
async fn load_legacy_from(container: &AnyContainer, document_id: DocumentId, resources: &ResourcesHandle) -> Option<DocumentMessageHandler> {
	let loaded = match container.read(legacy_path()).await {
		Ok(bytes) => String::from_utf8(bytes.as_slice().to_vec())
			.map_err(|error| error.to_string())
			.and_then(|text| load_legacy_document(text, resources).map_err(|error| error.to_string())),
		Err(error) => Err(error.to_string()),
	};

	match loaded {
		Ok(mut document) => {
			document.set_auto_save_state(true);
			document.container = Some(container.clone());
			Some(document)
		}
		Err(error) => {
			log::error!("Loading the legacy file of {document_id:?} failed: {error}");
			None
		}
	}
}

/// Open a document's storage, offering its migrations the compiler and the global cache's declarations.
async fn open_migrating(container: AnyContainer, resources: &dyn ResourceStorage) -> Result<GsdV1, DocumentFormatError> {
	let host = migration_compiled::CompilerHost::default();
	GsdV1::open_in_with(container, GsdV1Layout, Some(resources), Some(&host)).await
}

async fn open_storage_or_fallback_to_legacy(container: AnyContainer, document_id: DocumentId, resources: &dyn ResourceStorage) -> Option<GsdV1> {
	match open_migrating(container.clone(), resources).await {
		Ok(gsd) => Some(gsd),
		Err(error) => replace_unopenable_storage(container, document_id, error).await,
	}
}

/// Fresh storage for the legacy document to fill, in place of storage that failed to open with `error`.
async fn replace_unopenable_storage(container: AnyContainer, document_id: DocumentId, error: DocumentFormatError) -> Option<GsdV1> {
	match error {
		DocumentFormatError::MissingManifest => {}
		// Container I/O, newer-format, and migration errors keep the existing files, since a later build can still read them. Anything else is broken data the legacy document replaces.
		error @ (DocumentFormatError::Container(_) | DocumentFormatError::Read(ReadError::Container(_)) | DocumentFormatError::UnsupportedVersion { .. } | DocumentFormatError::Migration(_)) => {
			log::error!("Opening storage for {document_id:?} failed: {error}");
			return None;
		}
		error => log::warn!("Storage for {document_id:?} is unusable and will be rebuilt from the legacy document: {error}"),
	}

	let version = GRAPHITE_GIT_COMMIT_HASH.to_string();
	let created = async {
		for path in container.list("").await? {
			if path != legacy_path() {
				container.remove(&path).await?;
			}
		}
		let peer = PeerId(generate_uuid());
		GsdV1::create_in(container, GsdV1Layout, peer, UserId(peer.0), document_id.0, version.clone(), version)
	}
	.await;
	match created {
		Ok(gsd) => Some(gsd),
		Err(error) => {
			log::error!("Creating storage for {document_id:?} failed: {error}");
			None
		}
	}
}

/// Decoded proto-node declarations for every node `gsd` or its history references, from the global cache.
async fn load_declarations(gsd: Option<&GsdV1>, resources: &ResourcesHandle, document_id: DocumentId) -> Declarations {
	let Some(gsd) = gsd else { return Declarations::new() };

	// A container written before resources stayed out of it still holds some
	hydrate_resources(gsd, resources, document_id).await;
	gsd.declarations(resources).await
}

/// Move every resource stored in `gsd`'s container into the global cache.
async fn hydrate_resources(gsd: &GsdV1, byte_store: &ResourcesHandle, document_id: DocumentId) {
	let hashes = match gsd.resource_hashes().await {
		Ok(hashes) => hashes,
		Err(error) => {
			log::error!("Opening document {document_id:?}: failed to list resources: {error}");
			return;
		}
	};

	for hash in hashes {
		if !byte_store.contains(&hash) {
			match gsd.read_resource(&hash).await {
				Ok(holder) => {
					byte_store.store(holder.as_slice());
				}
				Err(error) => {
					log::error!("Opening document {document_id:?}: failed to read resource {hash}: {error}");
					continue;
				}
			}
		}
		if let Err(error) = gsd.remove_resource(&hash) {
			log::error!("Opening document {document_id:?}: failed to remove resource {hash}: {error}");
		}
	}
}

/// Storage session -> runtime interface. Resources stored in the container are hydrated into the global cache first.
/// Hands `gsd` back when its registry can't become a runtime network.
async fn build_document_from_storage(gsd: GsdV1, byte_store: &ResourcesHandle, document_id: DocumentId) -> Result<DocumentMessageHandler, Box<GsdV1>> {
	hydrate_resources(&gsd, byte_store, document_id).await;

	let declarations = gsd.declarations(byte_store).await;
	let (network, node_entries, network_entries, variables) = match gsd.registry().to_runtime_with_full_metadata(&declarations, gsd.blobs()) {
		Ok(result) => result,
		Err(error) => {
			log::error!("Opening document {document_id:?}: failed to convert registry to runtime: {error}");
			return Err(Box::new(gsd));
		}
	};
	let network_ids = network_ids_from_entries(&network_entries);
	let mut interface = build_interface_from_storage(network, node_entries, network_entries, variables);
	apply_network_view_settings(&mut interface, &network_ids, gsd.network_view_settings());
	interface.give_diverged_catalog_entries_new_ids();
	// TODO: Run document upgrades here once this format has a versioned migration

	let mut document = DocumentMessageHandler::from_storage(interface, gsd, declarations, byte_store.storage(), String::new(), None);
	document.finalize_storage_load();
	Ok(document)
}

/// Deserializes a legacy `.graphite` document, running the migrations and importing its embedded resources.
pub(super) fn load_legacy_document(document_serialized_content: String, byte_store: &impl ResourceStorage) -> Result<DocumentMessageHandler, EditorError> {
	// Upgrade the document being opened to use fresh copies of all nodes
	let reset_node_definitions = document_migration_reset_node_definition(&document_serialized_content);
	let predates_ranked_types = document_migration_predates_ranked_types(&document_serialized_content);
	// Upgrade the document being opened with string replacements on the original JSON
	let document_serialized_content = document_migration_string_preprocessing(document_serialized_content);
	// Upgrade resources from being referenced by hash to being referenced by ID
	let (document_serialized_content, resource_hash_to_id_migration_map) = document_migration_replace_resources_referenced_by_hash(document_serialized_content);

	let mut document = DocumentMessageHandler::deserialize_document(&document_serialized_content)?;
	document.network_interface.lift_nested_networks();

	// Upgrade the document's nodes to be compatible with the latest version
	document_migration_upgrades(&mut document, reset_node_definitions);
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
	async fn a_failed_migration_keeps_the_stored_document() {
		let container = AnyContainer::Memory(MemoryBackend::new());
		let mut gsd = GsdV1::create_in(container.clone(), GsdV1Layout, PeerId(1), UserId(1), 1, "editor".into(), "std".into()).unwrap();

		// No format step starts from version 0, so the migration fails
		gsd.update_manifest(|manifest| manifest.format_version = 0).unwrap();
		let files = container.list("").await.unwrap();

		assert!(
			open_storage_or_fallback_to_legacy(container.clone(), DocumentId(1), &graph_craft::application_io::resource::HashMapResourceStorage::new())
				.await
				.is_none()
		);
		assert_eq!(container.list("").await.unwrap(), files, "the document's files should survive for a build that can migrate them");
		let manifest = container
			.read(&document_format::io::path_for(GsdV1Layout.manifest_basename(), document_format::MANIFEST_CODEC))
			.await
			.unwrap();
		assert!(String::from_utf8_lossy(manifest.as_slice()).contains("\"format_version\": 0"));
	}
}
