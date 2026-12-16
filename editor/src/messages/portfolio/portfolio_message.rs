use super::document::node_graph::graph_ui::GraphUiPart;
use super::document::utility_types::document_metadata::LayerNodeIdentifier;
use super::history::HistoryMessage;
use super::persistent_state::PersistentStateMessage;
use super::sync::SyncMessage;
use crate::messages::frontend::utility_types::{ExportBounds, FileType, PersistedState};
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::prelude::*;
use document_container::AnyContainer;
use std::path::PathBuf;

#[impl_message(Message, Portfolio)]
#[derive(derivative::Derivative, serde::Serialize, serde::Deserialize)]
#[derivative(Clone, Debug, PartialEq)]
pub enum PortfolioMessage {
	// Sub-messages
	#[child]
	Document(DocumentMessage),
	#[child]
	FailedDocuments(FailedDocumentsMessage),
	#[child]
	Fonts(FontsMessage),
	#[child]
	Ingest(IngestMessage),
	#[child]
	PersistentState(PersistentStateMessage),
	#[child]
	History(HistoryMessage),
	#[child]
	Sync(SyncMessage),
	#[child]
	Workspace(WorkspaceMessage),

	// Messages
	Init,
	DocumentPassMessage {
		document_id: DocumentId,
		message: DocumentMessage,
	},
	AutoSaveActiveDocument,
	AutoSaveAllDocuments,
	AutoSaveDocument {
		document_id: DocumentId,
	},
	CloseActiveDocumentWithConfirmation,
	CloseAllDocuments,
	/// The saved state read from the storage of documents held here but not decoded, each with its read's token, after which `then` is repeated.
	StoredSaveStatesRead {
		states: Vec<(DocumentId, u64, bool)>,
		then: Box<Message>,
	},
	/// A closed document's storage was marked for removal, so the tab list can stop listing it, or failed to be, which keeps it listed while this tab owns it.
	StoredDocumentMarked {
		document_id: DocumentId,
		marked: bool,
	},
	/// Closes all documents if the unsaved ones are still only those the user confirmed discarding, and otherwise asks again.
	DiscardAllDocuments {
		confirmed: Vec<DocumentId>,
	},
	CloseAllDocumentsWithConfirmation,
	CloseDocument {
		document_id: DocumentId,
	},
	CloseDocumentWithConfirmation {
		document_id: DocumentId,
	},
	DeleteDocument {
		document_id: DocumentId,
	},
	DestroyAllDocuments,
	GarbageCollectResources,
	ResolveResources,
	ResolveDocumentResources {
		document_id: DocumentId,
	},
	LoadPersistedState {
		state: PersistedState,
	},
	/// `document_ids` are the stored documents this tab now holds, and `held` the ones another tab has open.
	StoredDocumentsListed {
		document_ids: Option<Vec<DocumentId>>,
		held: Vec<DocumentId>,
	},
	JoinStoredSession {
		source: DocumentId,
	},
	CollectResources,
	StoredDocumentLoaded {
		document_id: DocumentId,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		document: Option<Box<DocumentMessageHandler>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		gdd: Option<Box<document_format::GddV1>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore")]
		declarations: document_graph_storage::Declarations,
	},
	NewDocumentWithName {
		name: String,
	},
	/// Creates the document under a given id, so the sender can recognize it on mount.
	NewDocumentWithId {
		name: String,
		document_id: DocumentId,
	},
	OpenLegacyDocumentFile {
		document_name: Option<String>,
		document_path: Option<PathBuf>,
		document_serialized_content: String,
	},
	OpenDocumentFile {
		document_name: Option<String>,
		document_path: Option<PathBuf>,
		content: Vec<u8>,
		fresh_identity: bool,
	},
	DocumentFileLoaded {
		document_id: DocumentId,
		document_name: Option<String>,
		document_path: Option<PathBuf>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		document: Option<Box<DocumentMessageHandler>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		gdd: Option<Box<document_format::GddV1>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore")]
		declarations: document_graph_storage::Declarations,
	},
	StorageAttached {
		document_id: DocumentId,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		container: Option<AnyContainer>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		gdd: Option<Box<document_format::GddV1>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore")]
		declarations: document_graph_storage::Declarations,
	},
	NextDocument,
	PrevDocument,
	CenterLayers {
		layers: Vec<LayerNodeIdentifier>,
	},
	ReorderDocument {
		document_id: DocumentId,
		new_index: usize,
	},
	RequestWelcomeScreenButtonsLayout,
	SyncBrowserTabs {
		state: PersistedState,
	},
	ClaimDocument {
		document_id: DocumentId,
		request: String,
	},
	CancelClaim {
		document_id: DocumentId,
		request: String,
	},
	DocumentClaimed {
		document_id: DocumentId,
		acquired: bool,
	},
	ReleaseDocument {
		document_id: DocumentId,
		request: String,
	},
	DocumentFlushed {
		document_id: DocumentId,
		request: String,
		success: bool,
	},
	/// Sent by the frontend once the tab list with a document being handed off has been written, or failed to be.
	ReleasingDocumentIndexed {
		document_id: DocumentId,
		request: String,
		index_written: bool,
	},
	ViewLockedDocument {
		document_id: DocumentId,
	},
	/// A tool changed a read-only copy directly instead of through a document message.
	ReadOnlyCopyEdited {
		document_id: DocumentId,
	},
	/// Cancels the active tool's gesture on an edited read-only copy, then drops the copy.
	DiscardReadOnlyCopy {
		document_id: DocumentId,
	},
	DropReadOnlyCopy {
		document_id: DocumentId,
	},
	HoldBackDocument {
		document_id: DocumentId,
	},
	OpenHeldBackDocument {
		document_id: DocumentId,
	},
	ReadOnlyDocumentLoaded {
		document_id: DocumentId,
		generation: u64,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		document: Option<Box<DocumentMessageHandler>>,
	},
	RequestStatusBarInfoLayout,
	SaveDocumentAfterLoading {
		document_id: DocumentId,
	},
	SelectDocument {
		document_id: DocumentId,
	},
	RenameDocument {
		new_name: String,
	},
	SubmitDocumentExport {
		name: String,
		file_type: FileType,
		scale_factor: f64,
		bounds: ExportBounds,
		artboard_name: Option<String>,
		artboard_count: usize,
	},
	SubmitActiveGraphRender,
	SubmitGraphRender {
		document_id: DocumentId,
		ignore_hash: bool,
	},
	SubmitEyedropperPreviewRender,
	SubmitThumbnailsInView,
	SubmitClipboardSvg {
		id: u64,
	},
	SubmitInspectContextOverrides {
		overrides: graphene_std::ContextOverrides,
	},
	UpdateGraphUi {
		part: GraphUiPart,
	},
	RenderOverlays {
		#[serde(skip, default = "OverlayContext::default")]
		#[derivative(Debug = "ignore", PartialEq = "ignore")]
		context: OverlayContext,
	},
	PollNodeGraphEvaluation,
	ToggleResetNodesToDefinitionsOnOpen,
	ToggleRulers,
	UpdateDocumentWidgets,
	UpdateOpenDocumentsList,
}

/// Clone helper for non-serializable payloads: a cloned completion message carries none.
fn clone_to_none<T>(_: &Option<T>) -> Option<T> {
	None
}
