mod app_window_message;
pub mod app_window_message_handler;

#[doc(inline)]
pub use app_window_message::{AppWindowMessage, AppWindowMessageDiscriminant, UpdateInstall};
#[doc(inline)]
pub use app_window_message_handler::AppWindowMessageHandler;
