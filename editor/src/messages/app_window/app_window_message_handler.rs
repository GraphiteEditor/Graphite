use crate::application::Host;
use crate::application::{Environment, Platform};
use crate::messages::app_window::{AppWindowMessage, UpdateInstall};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;
use graphite_proc_macros::{ExtractField, message_handler_data};

#[derive(Debug, Clone, Default, ExtractField)]
pub struct AppWindowMessageHandler {}

#[message_handler_data]
impl MessageHandler<AppWindowMessage, ()> for AppWindowMessageHandler {
	fn process_message(&mut self, message: AppWindowMessage, responses: &mut std::collections::VecDeque<Message>, _: ()) {
		match message {
			AppWindowMessage::PointerLock => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowPointerLock);
			}
			AppWindowMessage::PointerLockMove { x, y } => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowPointerLockMove { position: (x, y) });
				#[cfg(target_family = "wasm")]
				let _ = (x, y);
			}
			AppWindowMessage::DirectInput { enabled } => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowUpdateDirectInput { enabled });
				#[cfg(target_family = "wasm")]
				let _ = enabled;
			}
			AppWindowMessage::Close => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowClose);
			}
			AppWindowMessage::Minimize => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowMinimize);
			}
			AppWindowMessage::Maximize => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowMaximize);
			}
			AppWindowMessage::Fullscreen => {
				responses.add(FrontendMessage::WindowFullscreen);
			}
			AppWindowMessage::Drag => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowDrag);
			}
			AppWindowMessage::Focus => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowFocus);
			}
			AppWindowMessage::Hide => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowHide);
			}
			AppWindowMessage::HideOthers => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowHideOthers);
			}
			AppWindowMessage::ShowAll => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowShowAll);
			}
			AppWindowMessage::Restart => {
				responses.add(PortfolioMessage::AutoSaveAllDocumentsThenRestart);
			}
			AppWindowMessage::AllowUpdateInHomeFolder => {
				#[cfg(not(target_family = "wasm"))]
				responses.add(FrontendMessage::WindowAllowUpdateInHomeFolder);
			}
			AppWindowMessage::OfferUpdate { version, install } => {
				responses.add(LayoutMessage::SendLayout {
					layout: update_layout(&version, install),
					layout_target: LayoutTarget::TitleBarUpdate,
				});
			}
		}
	}
	advertise_actions!(AppWindowMessageDiscriminant;
		Close,
		Minimize,
		Maximize,
		Fullscreen,
		Drag,
		Hide,
		HideOthers,
	);
}

fn update_layout(version: &str, install: UpdateInstall) -> Layout {
	let button = match install {
		UpdateInstall::OnClose => TextButton::new("Restart to Update")
			.tooltip_description(format!(
				"Graphite {version} is ready. Your working state will be restored to where you left off, including tabs, unsaved documents, and undo history."
			))
			.on_update(|_| AppWindowMessage::Restart.into()),
		UpdateInstall::InHomeFolder => TextButton::new("Install Update")
			.tooltip_description(format!("Graphite {version} is ready to be installed."))
			.on_update(|_| DialogMessage::RequestInstallUpdateInHomeFolderDialog.into()),
		UpdateInstall::Manually { link } => TextButton::new("Download Update")
			.tooltip_description(format!("Graphite {version} can be downloaded from the website."))
			.on_update(move |_| FrontendMessage::TriggerVisitLink { url: link.clone() }.into()),
	};

	// Sets it apart from the window buttons, or only from the window's edge on Mac where those are on the other side
	let gap = if cfg!(target_os = "macos") { SeparatorStyle::Related } else { SeparatorStyle::Unrelated };

	Layout(vec![LayoutGroup::row(vec![
		button.icon("Resync").flush(true).narrow(true).widget_instance(),
		Separator::new(gap).widget_instance(),
	])])
}

#[derive(PartialEq, Eq, Clone, Copy, Default, Debug, serde::Serialize, serde::Deserialize)]
pub enum AppWindowPlatform {
	#[default]
	Web,
	Windows,
	Mac,
	Linux,
}

impl From<Environment> for AppWindowPlatform {
	fn from(environment: Environment) -> Self {
		match (environment.platform, environment.host) {
			(Platform::Web, _) => AppWindowPlatform::Web,
			(Platform::Desktop, Host::Linux) => AppWindowPlatform::Linux,
			(Platform::Desktop, Host::Mac) => AppWindowPlatform::Mac,
			(Platform::Desktop, Host::Windows) => AppWindowPlatform::Windows,
		}
	}
}
