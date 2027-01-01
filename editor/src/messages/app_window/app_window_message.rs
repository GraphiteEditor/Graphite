use crate::messages::prelude::*;

/// How an update to the desktop app gets installed.
#[derive(PartialEq, Eq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum UpdateInstall {
	/// It's ready, and swapped in when the app closes or restarts.
	OnClose,
	/// It's ready, but restarting puts it in the user's home folder, which they're asked about first.
	InHomeFolder,
	/// The user has to download it from the given URL.
	Manually { link: String },
}

#[impl_message(Message, AppWindow)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum AppWindowMessage {
	PointerLock,
	PointerLockMove {
		x: f64,
		y: f64,
	},
	DirectInput {
		enabled: bool,
	},
	Restart,
	/// Lets restarting install the update in the user's home folder.
	AllowUpdateInHomeFolder,
	/// Shows that a newer version of the desktop app is out.
	OfferUpdate {
		version: String,
		install: UpdateInstall,
	},
	Close,
	Minimize,
	Maximize,
	Fullscreen,
	Drag,
	Focus,
	Hide,
	HideOthers,
	ShowAll,
}
