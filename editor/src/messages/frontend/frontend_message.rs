use super::IconName;
use super::utility_types::{JoiningDocument, MouseCursorIcon, PersistedState, RenderStatus};
#[cfg(not(target_family = "wasm"))]
use crate::messages::app_window::app_window_message_handler::AppWindowPlatform;
use crate::messages::frontend::utility_types::{DocumentInfo, EyedropperPreviewImage, FileDialogOptions, FileFilter};
use crate::messages::input_mapper::utility_types::misc::ActionShortcut;
use crate::messages::layout::utility_types::math_expression::MathExpressionCompletions;
use crate::messages::layout::utility_types::menu_search::MenuSearchResult;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::node_graph::graph_ui::GraphNameField;
use crate::messages::portfolio::document::node_graph::utility_types::FrontendRemoteCursor;
use crate::messages::portfolio::document::rulers::FrontendRuler;
use crate::messages::portfolio::document::utility_types::nodes::{LayerPanelEntry, LayerStructureEntry};
use crate::messages::portfolio::ingest::utility_types::{DataTransfer, IngestAction};
use crate::messages::portfolio::utility_types::WorkspacePanelLayout;
use crate::messages::prelude::*;
use graph_craft::document::NodeId;
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::FillChoice;
use std::path::PathBuf;

#[impl_message(Message, Frontend)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(derivative::Derivative, Clone, serde::Serialize, serde::Deserialize)]
#[derivative(Debug, PartialEq)]
pub enum FrontendMessage {
	// Display prefix: make the frontend show something, like a dialog
	DisplayDialog {
		title: String,
		icon: IconName,
	},
	DialogClose,
	DisplayDialogPanic {
		#[serde(rename = "panicInfo")]
		panic_info: String,
	},
	DisplayRemoveCanvasTextField,
	/// Begins editing text that's drawn on the canvas by the editor, with a hidden field in the frontend that takes what's typed.
	DisplayCanvasTextField {
		text: String,
	},
	/// Selects text in the hidden field, by positions counted in UTF-16 code units.
	UpdateCanvasTextFieldSelection {
		anchor: u32,
		focus: u32,
	},
	/// Moves the hidden field to the caret, in viewport coordinates, which is where input methods open their window.
	UpdateCanvasTextFieldPosition {
		position: [f64; 2],
		height: f64,
	},

	// Send prefix: Send global, static data to the frontend that is never updated
	SendShortcutFullscreen {
		shortcut: Option<ActionShortcut>,
		#[serde(rename = "shortcutMac")]
		shortcut_mac: Option<ActionShortcut>,
	},
	SendShortcutAltClick {
		shortcut: Option<ActionShortcut>,
	},
	SendShortcutShiftClick {
		shortcut: Option<ActionShortcut>,
	},
	SendShortcutClick {
		shortcut: Option<ActionShortcut>,
	},

	// Trigger prefix: cause a frontend specific API to do something
	TriggerAboutGraphiteLocalizedCommitDate {
		#[serde(rename = "commitDate")]
		commit_date: String,
	},
	TriggerDisplayThirdPartyLicensesDialog,
	TriggerBrowse {
		options: FileDialogOptions,
		action: IngestAction,
	},
	TriggerSaveDocument {
		document_id: DocumentId,
		name: String,
		path: Option<PathBuf>,
		folder: Option<PathBuf>,
		filters: Vec<FileFilter>,
		content: serde_bytes::ByteBuf,
	},
	/// Renames the file that a document was opened from, unless a file already has the new name. Only the desktop app knows a document's file.
	TriggerRenameDocumentFile {
		document_id: DocumentId,
		path: PathBuf,
		new_path: PathBuf,
	},
	TriggerSaveFile {
		name: String,
		folder: Option<PathBuf>,
		filters: Vec<FileFilter>,
		content: serde_bytes::ByteBuf,
	},
	/// Asks the desktop app's user to pick a folder, then makes a new folder with this name in it for the export's frames.
	TriggerChooseExportFolder {
		export_id: u64,
		name: String,
		folder: Option<PathBuf>,
	},
	/// Writes an exported frame to its file on desktop.
	TriggerWriteExportFrame {
		export_id: u64,
		path: PathBuf,
		content: serde_bytes::ByteBuf,
	},
	/// Turns the name on a document's tab into a text field, as double-clicking it does.
	TriggerDocumentTabRename {
		#[serde(rename = "documentId")]
		document_id: DocumentId,
	},
	TriggerFetchAndOpenDocument {
		name: String,
		filename: String,
	},
	TriggerPersistenceReadState,
	TriggerPersistenceWriteState {
		state: PersistedState,
	},
	TriggerOpenLaunchDocuments,
	TriggerLoadPreferences,
	TriggerUpdatePreferences {
		#[cfg_attr(feature = "wasm", tsify(type = "unknown"))]
		preferences: PreferencesMessageHandler,
	},
	TriggerVisitLink {
		url: String,
	},
	/// Reloads the page once the queued browser storage writes are done.
	TriggerReloadPage,
	TriggerClipboardRead {
		#[serde(rename = "textOnly")]
		text_only: bool,
	},
	TriggerClipboardWrite {
		#[cfg_attr(feature = "wasm", tsify(type = "unknown"))]
		content: DataTransfer,
	},
	TriggerSelectionRead {
		cut: bool,
	},
	TriggerSelectionWrite {
		content: String,
	},

	// Update prefix: give the frontend a new value or state for it to use
	UpdateActiveDocument {
		#[serde(rename = "documentId")]
		document_id: DocumentId,
	},
	UpdateGradientStopColorPickerPosition {
		color: SRGBA8, // TODO: Color (without `none`) -> Color (with `none`)
		position: (f64, f64),
		/// Whether this opens the color picker, rather than keeping an open one up to date.
		opening: bool,
	},
	/// The Rust color picker handler picked a new color/gradient. The frontend `<ColorPicker />` forwards this as its `colorOrGradient` event.
	ColorPickerColorChanged {
		value: FillChoice<SRGBA8>,
	},
	/// The Rust color picker handler is starting an undo transaction. The frontend `<ColorPicker />` forwards this as its `startHistoryTransaction` event.
	ColorPickerStartHistoryTransaction,
	/// The Rust color picker handler is committing the in-flight undo transaction. The frontend `<ColorPicker />` forwards this as its `commitHistoryTransaction` event.
	ColorPickerCommitHistoryTransaction,
	/// Whether the color picker is sampling a color from the viewport, when using the pointer there leaves it open.
	UpdateColorPickerEyedropper {
		active: bool,
	},
	/// Whether the network shown in the graph lies inside a built-in node, whose contents are read-only until made editable.
	UpdateNetworkReadOnly {
		#[serde(rename = "readOnly")]
		read_only: bool,
	},
	UpdateRemoteCursors {
		cursors: Vec<FrontendRemoteCursor>,
	},
	UpdateHistoryPanel {
		state: crate::messages::portfolio::history::utility_types::HistoryPanelState,
	},
	/// Opens the popover for editing the description of an import or export of the viewed subgraph, pointing at `anchor` in graph space.
	EditImportExportDescription {
		#[serde(rename = "isImport")]
		is_import: bool,
		index: u32,
		description: String,
		anchor: (f64, f64),
	},
	UpdateGraphViewOverlay {
		open: bool,
	},
	UpdateGraphTooltip {
		label: String,
		description: String,
	},
	UpdateGraphNameField {
		field: Option<GraphNameField>,
		opens: bool,
	},
	UpdateWorkspacePanelLayout {
		#[serde(rename = "panelLayout")]
		panel_layout: WorkspacePanelLayout,
	},
	UpdateLayout {
		#[serde(rename = "layoutTarget")]
		layout_target: LayoutTarget,
		diff: Vec<WidgetDiff>, // TODO: Align this with what's generated
	},
	/// The tokens of what a math expression widget holds, for it to color and typeset once they arrive, and the names offered to
	/// finish the one at the caret, where they were asked for.
	UpdateMathExpressionAnalysis {
		#[serde(rename = "widgetId")]
		widget_id: WidgetId,
		source: String,
		tokens: Vec<MathExpressionToken>,
		tooltips: Vec<MathExpressionTooltip>,
		completions: Option<MathExpressionCompletions>,
	},
	/// The entries a search of a widget's menu found below the submenu at `value_path`, best match first, each with the values leading to it from there.
	UpdateMenuSearchResults {
		#[serde(rename = "widgetId")]
		widget_id: WidgetId,
		#[serde(rename = "valuePath")]
		value_path: Vec<String>,
		search: String,
		results: Vec<MenuSearchResult>,
	},
	/// The value of math typed in a math expression widget's number popover, written as a number, or `None` where it isn't a finite real number.
	UpdateMathExpressionEvaluation {
		#[serde(rename = "widgetId")]
		widget_id: WidgetId,
		source: String,
		result: Option<String>,
	},
	UpdateDocumentArtwork {
		svg: String,
	},
	UpdateRenderStatus {
		status: RenderStatus,
	},
	UpdateDocumentLayerDetails {
		data: LayerPanelEntry,
	},
	UpdateDocumentLayerStructure {
		#[serde(rename = "layerStructure")]
		layer_structure: Vec<LayerStructureEntry>,
	},
	UpdateDocumentRulers {
		/// The zero coordinate of the rulers, in viewport pixels.
		origin: (f64, f64),
		spacing: f64,
		interval: f64,
		visible: bool,
		/// The top ruler, then the left ruler.
		rulers: [FrontendRuler; 2],
		#[serde(rename = "selectionQuad")]
		selection_quad: Option<[(f64, f64); 4]>,
	},
	UpdateDocumentScrollbars {
		position: (f64, f64),
		size: (f64, f64),
		multiplier: (f64, f64),
	},
	UpdateEyedropperSamplingState {
		image: Option<EyedropperPreviewImage>,
		#[serde(rename = "mousePosition")]
		mouse_position: Option<(f64, f64)>,
		#[serde(rename = "primaryColor")]
		primary_color: String,
		#[serde(rename = "secondaryColor")]
		secondary_color: String,
		/// The color that would be picked from under the pointer, if there is one.
		#[serde(rename = "colorChoice")]
		color_choice: String,
	},
	UpdateMouseCursor {
		#[serde(serialize_with = "MouseCursorIcon::serialize_appearance")]
		#[cfg_attr(feature = "wasm", tsify(type = "CursorAppearance"))]
		cursor: MouseCursorIcon,
	},
	/// Shows an open hand over the canvas in place of the tool's cursor, while a drag would pan it.
	UpdateOpenHandCursor {
		shown: bool,
	},
	UpdateNodeGraphSelection {
		selected: Vec<NodeId>,
	},
	UpdateNodeGraphTransform {
		translation: (f64, f64),
		scale: f64,
	},
	ClearNodeThumbnails {
		ids: Vec<NodeId>,
	},
	UpdateNodeThumbnailPixels {
		id: NodeId,
		width: u32,
		height: u32,
		pixels: serde_bytes::ByteBuf,
	},
	UpdateNodeThumbnailCanvas {
		id: NodeId,
		#[serde(rename = "canvasId")]
		canvas_id: u64,
	},
	UpdateJoiningDocuments {
		#[serde(rename = "joiningDocuments")]
		joining_documents: Vec<JoiningDocument>,
	},
	UpdateOpenDocumentsList {
		#[serde(rename = "openDocuments")]
		open_documents: Vec<DocumentInfo>,
		#[serde(rename = "loadingDocuments")]
		loading_documents: Vec<DocumentId>,
	},
	#[cfg(not(target_family = "wasm"))]
	UpdatePlatform {
		platform: AppWindowPlatform,
	},
	#[cfg(not(target_family = "wasm"))]
	UpdateMaximized {
		maximized: bool,
	},
	#[cfg(not(target_family = "wasm"))]
	UpdateFullscreen {
		fullscreen: bool,
	},
	#[cfg(not(target_family = "wasm"))]
	UpdateViewportPhysicalBounds {
		x: f64,
		y: f64,
		width: f64,
		height: f64,
	},
	#[cfg(not(target_family = "wasm"))]
	UpdateUIScale {
		scale: f64,
	},

	/// Wakes the desktop's graph runtime so it draws the new overlays or samples the artwork.
	#[cfg(not(target_family = "wasm"))]
	WakeNodeRuntime,

	// Window prefix: cause the application window to do something
	#[cfg(not(target_family = "wasm"))]
	WindowPointerLock,
	#[cfg(not(target_family = "wasm"))]
	WindowPointerLockMove {
		position: (f64, f64),
	},
	#[cfg(not(target_family = "wasm"))]
	WindowUpdateDirectInput {
		enabled: bool,
	},
	#[cfg(not(target_family = "wasm"))]
	WindowClose,
	#[cfg(not(target_family = "wasm"))]
	WindowMinimize,
	#[cfg(not(target_family = "wasm"))]
	WindowMaximize,
	WindowFullscreen,
	#[cfg(not(target_family = "wasm"))]
	WindowDrag,
	#[cfg(not(target_family = "wasm"))]
	WindowHide,
	#[cfg(not(target_family = "wasm"))]
	WindowFocus,
	#[cfg(not(target_family = "wasm"))]
	WindowHideOthers,
	#[cfg(not(target_family = "wasm"))]
	WindowShowAll,
	#[cfg(not(target_family = "wasm"))]
	WindowRestart,
	#[cfg(not(target_family = "wasm"))]
	WindowAllowUpdateInHomeFolder,
}
