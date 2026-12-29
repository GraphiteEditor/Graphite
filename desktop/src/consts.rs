pub(crate) const APP_NAME: &str = "Graphite";
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) const APP_ID: &str = "art.graphite.Graphite";
/// Keeps a build that isn't a release from sharing a launcher with one.
#[cfg(target_os = "linux")]
pub(crate) const DEVELOPMENT_APP_ID: &str = "art.graphite.GraphiteDev";

#[cfg(target_os = "linux")]
pub(crate) const APP_DIRECTORY_NAME: &str = "graphite";
#[cfg(not(target_os = "linux"))]
pub(crate) const APP_DIRECTORY_NAME: &str = "Graphite";
pub(crate) const APP_LOCK_FILE_NAME: &str = "instance.lock";
pub(crate) const APP_SOCKET_FILE_NAME: &str = "instance.sock";
pub(crate) const APP_STATE_FILE_NAME: &str = "state.ron";
pub(crate) const APP_WINDOW_PLACEMENT_FILE_NAME: &str = "window.ron";
pub(crate) const APP_CRASH_LOG_FILE_NAME: &str = "crash.log";
pub(crate) const APP_PREVIOUS_CRASH_LOG_FILE_NAME: &str = "crash.previous.log";
pub(crate) const APP_PREFERENCES_FILE_NAME: &str = "preferences.ron";
pub(crate) const APP_UPDATE_HISTORY_FILE_NAME: &str = "updates.ron";
pub(crate) const APP_DOCUMENTS_DIRECTORY_NAME: &str = "documents";
pub(crate) const APP_RESOURCES_DIRECTORY_NAME: &str = "resources";
