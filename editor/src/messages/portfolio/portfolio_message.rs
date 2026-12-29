use super::document::node_graph::graph_ui::GraphUiPart;
use super::document::utility_types::document_metadata::LayerNodeIdentifier;
use super::history::HistoryMessage;
use super::persistent_state::PersistentStateMessage;
use super::sync::SyncMessage;
use crate::messages::frontend::utility_types::{ExportBounds, FileType, PersistedState};
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::prelude::*;
use crate::node_graph_executor::ArtworkSample;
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
	/// Autosaves the document as the page unloads, unless nothing would change in storage. Chrome never frees a page that's still writing a file then.
	AutoSaveDocumentBeforeUnload {
		document_id: DocumentId,
	},
	/// Cancels the work in progress of the active document's node at this full path from the root network.
	CancelNodeWork {
		node_path: Vec<graphene_std::uuid::NodeId>,
	},
	CloseActiveDocumentWithConfirmation,
	CloseAllDocuments,
	CloseAllDocumentsWithConfirmation,
	CloseDocument {
		document_id: DocumentId,
	},
	CloseDocumentWithConfirmation {
		document_id: DocumentId,
	},
	/// Closes the document if it's saved and nobody else is in it, without asking otherwise.
	CloseSavedDocument {
		document_id: DocumentId,
		/// Whether the tool was already told to finish its work in the document.
		tool_finished: bool,
	},
	/// Closes every document but this one, discarding unsaved changes.
	CloseOtherDocuments {
		document_id: DocumentId,
	},
	/// Closes every document but this one, first asking whether to discard the unsaved changes of any being closed.
	CloseOtherDocumentsWithConfirmation {
		document_id: DocumentId,
	},
	DeleteDocument {
		document_id: DocumentId,
	},
	DestroyAllDocuments,
	/// Keeps resources that no document uses for the rest of the session.
	KeepUnusedResources,
	GarbageCollectResources,
	ResolveResources,
	ResolveDocumentResources {
		document_id: DocumentId,
	},
	LoadPersistedState {
		state: PersistedState,
	},
	/// Tells the user that opening `document_id` crashed the editor, and what they can do about it.
	ShowCrashedDocumentDialog {
		document_id: DocumentId,
	},
	/// Tries again to open a document that crashed the editor before.
	OpenCrashedDocument {
		document_id: DocumentId,
	},
	/// `document_ids` are the stored documents this tab now holds, and `held` the ones another tab has open.
	StoredDocumentsListed {
		document_ids: Option<Vec<DocumentId>>,
		held: Vec<DocumentId>,
	},
	/// Another tab let go of `document_id`. It is `available` when this tab took it over and it is still stored.
	HeldDocumentFreed {
		document_id: DocumentId,
		available: bool,
	},
	/// Another window claimed `document_id` before this one could decode it.
	StoredDocumentHeld {
		document_id: DocumentId,
	},
	/// Another window opened, closed or moved a tab, or joined.
	TabsArrived,
	/// The window writing `document_id` never answered its join, so it waits as a tab again.
	GuestJoinFailed {
		document_id: DocumentId,
	},
	GuestStorageOpened {
		document_id: DocumentId,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		container: Option<AnyContainer>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		gsd: Option<Box<document_format::GsdV1>>,
	},
	TakeoverContainerOpened {
		document_id: DocumentId,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		container: Option<AnyContainer>,
		stale_files: Vec<String>,
	},
	CollectResources,
	StoredDocumentLoaded {
		document_id: DocumentId,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		document: Option<Box<DocumentMessageHandler>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		gsd: Option<Box<document_format::GsdV1>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore")]
		declarations: document_graph_storage::Declarations,
		saved_state: Option<String>,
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
		/// False when the store couldn't hold the document, which then lives only in memory.
		is_stored: bool,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		document: Option<Box<DocumentMessageHandler>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		gsd: Option<Box<document_format::GsdV1>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore")]
		declarations: document_graph_storage::Declarations,
	},
	StorageAttached {
		document_id: DocumentId,
		/// False when the store couldn't hold the document, which then lives only in memory.
		is_stored: bool,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		container: Option<AnyContainer>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore", Clone(clone_with = "clone_to_none"))]
		gsd: Option<Box<document_format::GsdV1>>,
		#[serde(skip, default)]
		#[derivative(Debug = "ignore", PartialEq = "ignore")]
		declarations: document_graph_storage::Declarations,
	},
	NextDocument,
	PrevDocument,
	/// Moves layers that are entirely out of view into the middle of it, within the undo step of the paste that added them.
	CenterLayers {
		layers: Vec<LayerNodeIdentifier>,
	},
	ReorderDocument {
		document_id: DocumentId,
		new_index: usize,
	},
	RequestWelcomeScreenButtonsLayout,
	RequestStatusBarInfoLayout,
	SelectDocument {
		document_id: DocumentId,
	},
	RenameDocument {
		document_id: DocumentId,
		new_name: String,
	},
	SubmitDocumentExport {
		name: String,
		file_type: FileType,
		scale_factor: f64,
		bounds: ExportBounds,
		text_as_outlines: bool,
		/// In seconds from the start of the animation.
		animation_time: f64,
		artboard_name: Option<String>,
		artboard_count: usize,
	},
	SubmitActiveGraphRender,
	UseNewCompiler {
		enabled: bool,
	},
	SubmitGraphRender {
		document_id: DocumentId,
		ignore_hash: bool,
	},
	/// Samples the viewport's artwork for the Eyedropper tool, or with `None` stops previewing it.
	SampleArtwork {
		sample: Option<ArtworkSample>,
	},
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
	ToggleRulers,
	UpdateDocumentWidgets,
	UpdateOpenDocumentsList,
}

/// Clone helper for non-serializable payloads: a cloned completion message carries none.
fn clone_to_none<T>(_: &Option<T>) -> Option<T> {
	None
}
