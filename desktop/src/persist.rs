use crate::window::WindowPlacement;
use crate::wrapper::messages::PersistedState;

pub(crate) fn read_state_with_crash() -> PersistedState {
	if let Err(error) = migrate_documents() {
		tracing::error!("Autosave migration failed: {error}");
	}

	PersistedState {
		crash_log: crate::crash_log::read_previous(),
		..read_state()
	}
}

/// Records that the document being opened, if any, isn't to blame for the app closing.
pub(crate) fn closed_normally() {
	let state = read_state();
	if state.opening_document.is_some() {
		write_state(PersistedState { opening_document: None, ..state });
	}
}

fn read_state() -> PersistedState {
	let path = state_file_path();
	let data = match std::fs::read_to_string(&path) {
		Ok(d) => d,
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
			tracing::info!("No persistent data file found at {path:?}, starting fresh");
			return PersistedState::default();
		}
		Err(e) => {
			tracing::error!("Failed to read persistent data from disk: {e}");
			return PersistedState::default();
		}
	};
	match ron::from_str(&data) {
		Ok(d) => d,
		Err(e) => {
			tracing::error!("Failed to deserialize persistent data: {e}");
			PersistedState::default()
		}
	}
}

pub(crate) fn write_state(state: PersistedState) {
	let state: &PersistedState = &state;
	let data = match ron::ser::to_string_pretty(state, Default::default()) {
		Ok(d) => d,
		Err(e) => {
			tracing::error!("Failed to serialize persistent data: {e}");
			return;
		}
	};
	if let Err(e) = write_atomically(&state_file_path(), data.as_bytes()) {
		tracing::error!("Failed to write persistent data to disk: {e}");
	}
}

pub(crate) fn read_window_placement() -> WindowPlacement {
	let Ok(data) = std::fs::read_to_string(window_placement_file_path()) else {
		return WindowPlacement::default();
	};
	let placement: WindowPlacement = ron::from_str(&data).unwrap_or_else(|e| {
		tracing::error!("Failed to deserialize the window placement: {e}");
		WindowPlacement::default()
	});
	placement.validated()
}

/// Returns whether it was written.
pub(crate) fn write_window_placement(placement: &WindowPlacement) -> bool {
	let data = match ron::ser::to_string_pretty(placement, Default::default()) {
		Ok(d) => d,
		Err(e) => {
			tracing::error!("Failed to serialize the window placement: {e}");
			return false;
		}
	};
	if let Err(e) = write_atomically(&window_placement_file_path(), data.as_bytes()) {
		tracing::error!("Failed to write the window placement to disk: {e}");
		return false;
	}
	true
}

fn window_placement_file_path() -> std::path::PathBuf {
	crate::dirs::app_data_dir().join(crate::consts::APP_WINDOW_PLACEMENT_FILE_NAME)
}

fn write_atomically(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
	let mut staging = path.as_os_str().to_owned();
	staging.push(".writing");
	let staging = std::path::PathBuf::from(staging);

	std::fs::write(&staging, data)?;
	std::fs::rename(staging, path)
}

fn state_file_path() -> std::path::PathBuf {
	let mut path = crate::dirs::app_data_dir();
	path.push(crate::consts::APP_STATE_FILE_NAME);
	path
}

// TODO: Remove this migration code
fn migrate_documents() -> std::io::Result<()> {
	let root = crate::dirs::app_autosave_documents_dir();
	let entries = match std::fs::read_dir(&root) {
		Ok(entries) => entries,
		Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
		Err(error) => return Err(error),
	};
	for entry in entries {
		let entry = match entry {
			Ok(entry) => entry,
			Err(error) => {
				tracing::error!("Skipping an unreadable autosave entry: {error}");
				continue;
			}
		};
		if let Err(error) = migrate_document(&root, &entry) {
			tracing::error!("Autosave migration of {} failed: {error}", entry.path().display());
		}
	}
	Ok(())
}

fn migrate_document(root: &std::path::Path, entry: &std::fs::DirEntry) -> std::io::Result<()> {
	let path = entry.path();
	if !entry.file_type()?.is_file() || path.extension().and_then(|s| s.to_str()) != Some(graphite_desktop_wrapper::LEGACY_FILE_EXTENSION) {
		return Ok(());
	}
	let Some(id) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| u64::from_str_radix(s, 16).ok()) else {
		return Ok(());
	};
	let destination = root.join(format!("{id:016x}"));
	if !destination.join("legacy.graphite").exists() && !destination.join("manifest.json").exists() {
		std::fs::create_dir_all(&destination)?;
		let staging = destination.join("legacy.graphite.migrating");
		std::fs::copy(&path, &staging)?;
		std::fs::rename(staging, destination.join("legacy.graphite"))?;
	}
	let backup = path.with_extension(format!("{}.migrated", graphite_desktop_wrapper::LEGACY_FILE_EXTENSION));
	if backup.exists() {
		return Ok(());
	}
	std::fs::rename(path, backup)
}
