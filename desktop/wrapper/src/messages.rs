pub use graphite_editor::messages::prelude::FrontendMessage;
use std::path::PathBuf;

pub(crate) use graphite_editor::messages::prelude::Message as EditorMessage;

pub use graphite_editor::messages::frontend::utility_types::{DocumentInfo, FileDialogOptions, FileFilter, PersistedState};
pub use graphite_editor::messages::input_mapper::utility_types::keyboard::{Key, ModifierKeys};
pub use graphite_editor::messages::input_mapper::utility_types::pointer::{EditorPointerState, MouseKeys, ScrollDelta};
pub use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutTarget, WidgetId};
pub use graphite_editor::messages::layout::utility_types::widgets::input_widgets::DroppedFile;
pub use graphite_editor::messages::portfolio::ingest::utility_types::{DataTransfer, DataTransferItem, DataType, IngestAction, RawData, TransferData};
pub use graphite_editor::messages::prelude::DocumentId;
pub use graphite_editor::messages::prelude::InputPreprocessorMessage as InputMessage;
pub use graphite_editor::messages::prelude::PreferencesMessageHandler as Preferences;

pub enum DesktopFrontendMessage {
	ToUi(Vec<FrontendMessage>),
	OpenLaunchDocuments,
	OpenFileDialog {
		title: String,
		options: FileDialogOptions,
		action: IngestAction,
	},
	SaveFileDialog {
		title: String,
		default_filename: String,
		default_folder: Option<PathBuf>,
		filters: Vec<FileFilter>,
		context: SaveFileDialogContext,
	},
	WriteFile {
		path: PathBuf,
		content: Vec<u8>,
		/// The document this file saves, which is told how the write went.
		document_id: Option<DocumentId>,
	},
	OpenUrl(String),
	UpdateViewportPhysicalBounds {
		x: f64,
		y: f64,
		width: f64,
		height: f64,
	},
	WindowUpdateDirectInput {
		enabled: bool,
	},
	WakeNodeRuntime,
	PersistenceUpdatePreferences {
		preferences: Preferences,
	},
	PersistenceLoadPreferences,
	PersistenceWriteState {
		state: PersistedState,
	},
	PersistenceReadState,
	UpdateMenu {
		entries: Vec<MenuItem>,
	},
	ClipboardRead {
		action: IngestAction,
	},
	ClipboardWrite(DataTransfer),
	PointerLock,
	WindowClose,
	WindowMinimize,
	WindowMaximize,
	WindowFullscreen,
	WindowDrag,
	WindowFocus,
	WindowHide,
	WindowHideOthers,
	WindowShowAll,
	Restart,
	LoadThirdPartyLicenses,
}

pub enum DesktopWrapperMessage {
	FromUi(Box<EditorMessage>),
	Wake,
	AnimationFrame { timestamp: u64 },
	Input(InputMessage),
	Ingest { content: DataTransfer, action: IngestAction },
	DropOnWidget { layout_target: LayoutTarget, widget_id: WidgetId, file: DroppedFile },
	SaveFileDialogResult { path: Option<PathBuf>, context: SaveFileDialogContext },
	DocumentWriteResult { document_id: DocumentId, result: Result<PathBuf, String> },
	UpdateMaximized { maximized: bool },
	UpdateFullscreen { fullscreen: bool },
	LoadPersistedState { state: PersistedState },
	LoadPreferences { preferences: Preferences },
	MenuEvent { id: String },
	PointerLockMove { x: f64, y: f64 },
	LoadThirdPartyLicenses { text: String },
}

pub enum SaveFileDialogContext {
	Document { document_id: DocumentId, content: Vec<u8> },
	File { content: Vec<u8> },
}

pub enum MenuItem {
	Action {
		id: String,
		text: String,
		enabled: bool,
		shortcut: Option<Shortcut>,
	},
	Checkbox {
		id: String,
		text: String,
		enabled: bool,
		shortcut: Option<Shortcut>,
		checked: bool,
	},
	SubMenu {
		id: String,
		text: String,
		enabled: bool,
		items: Vec<MenuItem>,
	},
	Separator,
}

pub use keyboard_types::{Code as KeyCode, Modifiers};
pub struct Shortcut {
	pub key: KeyCode,
	pub modifiers: Modifiers,
}
