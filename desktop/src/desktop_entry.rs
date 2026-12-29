//! Adds Graphite to the app menu and makes it open its documents, for downloads that are only unpacked rather than installed.
//! Development builds get a hidden launcher of their own, since desktops go by it for the name and icon of a running app.

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::{fs, io, thread};

use crate::consts::{APP_ID, DEVELOPMENT_APP_ID};

const LAUNCHER: &str = include_str!("../assets/art.graphite.Graphite.desktop");
const FILE_TYPE: &str = include_str!("../assets/art.graphite.Graphite.xml");
const APP_ICON: &str = include_str!("../../branding/app-icons/graphite-linux.svg");
const DOCUMENT_ICON: &str = include_str!("../../branding/file-icons/graphite-document.svg");

/// Tells our launcher from one that the user wrote or changed.
const NOTICE: &str = "# Graphite keeps this file up to date. If you wish to customize it, remove this line.";

/// Which launcher the windows belong to.
pub(crate) fn app_id() -> &'static str {
	if is_development() { DEVELOPMENT_APP_ID } else { APP_ID }
}

/// Whether this build isn't a release, or part of a package that comes with a launcher.
fn is_development() -> bool {
	let is_packaged = std::env::current_exe().is_ok_and(|executable| {
		let folder = executable.ancestors().nth(2);
		folder.is_some_and(|folder| folder.join(format!("share/applications/{APP_ID}.desktop")).exists())
	});
	env!("CARGO_PKG_VERSION") == "0.0.0" && !is_packaged
}

/// Works on another thread, since it can take a moment when something changed.
pub(crate) fn register() {
	let is_development = is_development();
	// Anything else was put there by what also takes care of its launcher
	if !is_development && !graphite_desktop_update::updates_itself() {
		return;
	}

	let executable = match std::env::current_exe() {
		Ok(executable) => executable,
		Err(error) => {
			tracing::warn!("Failed to find the executable to add to the app menu: {error}");
			return;
		}
	};
	let Some(data_folder) = dirs::data_dir() else {
		tracing::warn!("Failed to find where to add Graphite to the app menu");
		return;
	};

	// The fallback is what the specification gives: https://specifications.freedesktop.org/basedir/latest/
	let data_folders = std::env::var_os("XDG_DATA_DIRS").filter(|folders| !folders.is_empty());
	let data_folders = data_folders.unwrap_or_else(|| "/usr/local/share:/usr/share".into());

	let spawned = thread::Builder::new().name("desktop-entry".to_string()).spawn(move || {
		if let Err(error) = write(&data_folder, &data_folders, &executable, is_development) {
			tracing::warn!("Failed to add Graphite to the app menu: {error}");
		}
	});
	if let Err(error) = spawned {
		tracing::warn!("Failed to start adding Graphite to the app menu: {error}");
	}
}

fn write(data_folder: &Path, data_folders: &OsStr, executable: &Path, is_development: bool) -> io::Result<()> {
	// Anyone could put another file at a path like this once it is cleaned up, and the launcher would run it
	if let Some(shared) = executable.ancestors().skip(1).find(|folder| is_writable_by_everyone(folder)) {
		tracing::info!("Not adding Graphite to the app menu, since everyone can write to {}", shared.display());
		return Ok(());
	}

	if is_development {
		let icon = data_folder.join(format!("icons/hicolor/scalable/apps/{DEVELOPMENT_APP_ID}.svg"));
		let launcher = data_folder.join(format!("applications/{DEVELOPMENT_APP_ID}.desktop"));
		if replace(&icon, APP_ICON)? | replace(&launcher, &development_launcher_for(executable)?)? {
			refresh(Command::new("xdg-icon-resource").args(["forceupdate", "--mode", "user"]));
		}
		return Ok(());
	}

	let applications = data_folder.join("applications");
	let mime = data_folder.join("mime");
	let icons = data_folder.join("icons/hicolor/scalable");

	let launcher = applications.join(format!("{APP_ID}.desktop"));
	let is_users_own = launcher.is_symlink() || (launcher.exists() && !fs::read_to_string(&launcher)?.contains(NOTICE));

	// Ours would hide the launcher of a copy from a package or Flatpak, even after this copy is deleted
	if is_packaged(data_folders, data_folder) {
		if !is_users_own && launcher.exists() {
			fs::remove_file(&launcher)?;
			refresh(Command::new("update-desktop-database").arg(&applications));
		}
		return Ok(());
	}

	let launcher_contents = launcher_for(executable)?;

	let mut changed = false;
	for (path, contents) in [
		(mime.join(format!("packages/{APP_ID}.xml")), FILE_TYPE),
		(icons.join(format!("apps/{APP_ID}.svg")), APP_ICON),
		(icons.join(format!("mimetypes/{APP_ID}.document.svg")), DOCUMENT_ICON),
	] {
		changed |= replace(&path, contents)?;
	}
	if !is_users_own {
		changed |= replace(&launcher, &launcher_contents)?;
	}

	if changed {
		refresh(Command::new("update-mime-database").arg(&mime));
		refresh(Command::new("update-desktop-database").arg(&applications));
		refresh(Command::new("xdg-icon-resource").args(["forceupdate", "--mode", "user"]));
	}
	Ok(())
}

fn is_writable_by_everyone(folder: &Path) -> bool {
	fs::metadata(folder).is_ok_and(|metadata| metadata.permissions().mode() & 0o002 != 0)
}

/// Whether the system folders, where packages and Flatpaks put their launchers, have one for Graphite.
fn is_packaged(data_folders: &OsStr, users_own: &Path) -> bool {
	std::env::split_paths(data_folders).any(|folder| folder != users_own && folder.join(format!("applications/{APP_ID}.desktop")).exists())
}

/// Writes a file unless it's already the same, and says whether it did.
fn replace(path: &Path, contents: &str) -> io::Result<bool> {
	if fs::read(path).is_ok_and(|existing| existing == contents.as_bytes()) {
		return Ok(false);
	}
	if let Some(folder) = path.parent() {
		fs::create_dir_all(folder)?;
	}

	// Renamed into place so that nothing reads it half written
	let incomplete = path.with_extension("incomplete");
	fs::write(&incomplete, contents)?;
	fs::rename(incomplete, path)?;
	Ok(true)
}

/// The launcher that packages install, with where this copy is in place of the command they put on the path.
fn launcher_for(executable: &Path) -> io::Result<String> {
	let launcher = LAUNCHER.replace("\r\n", "\n").replace("Exec=graphite ", &format!("{} ", command_for(executable)?));
	Ok(format!("{NOTICE}\n{launcher}"))
}

/// Kept out of the app menu, and doesn't open documents in place of a release.
fn development_launcher_for(executable: &Path) -> io::Result<String> {
	let command = command_for(executable)?;
	Ok(format!(
		"[Desktop Entry]\nType=Application\nName=Graphite Dev\nIcon={DEVELOPMENT_APP_ID}\n{command}\nStartupWMClass={DEVELOPMENT_APP_ID}\nNoDisplay=true\n"
	))
}

/// The lines of a launcher that start this copy, and hide the launcher once this copy is gone.
fn command_for(executable: &Path) -> io::Result<String> {
	// Desktops disagree on how to write the last two
	let path = executable.to_str().filter(|path| !path.contains(|character: char| character.is_control() || "%=".contains(character)));
	let path = path.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "its path has characters that a launcher can't hold"))?;

	// The command is unescaped once as any value is, then again as a quoted argument
	// https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html
	let try_command = path.replace('\\', r"\\");
	let mut command = String::new();
	for character in path.chars() {
		match character {
			'\\' => command.push_str(r"\\\\"),
			'"' | '`' | '$' => command.extend([r"\\", character.encode_utf8(&mut [0; 4])]),
			_ => command.push(character),
		}
	}

	Ok(format!("TryExec={try_command}\nExec=\"{command}\""))
}

fn refresh(command: &mut Command) {
	match command.status() {
		Ok(status) if !status.success() => tracing::warn!("Failed to refresh the desktop with {command:?}: {status}"),
		Err(error) => tracing::warn!("Failed to refresh the desktop with {command:?}: {error}"),
		Ok(_) => {}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_launcher_starts_this_copy() {
		let launcher = launcher_for(Path::new(r#"/home/a user/$5 "b" \c/graphite"#)).unwrap();
		let lines = launcher.lines().collect::<Vec<_>>();
		assert_eq!(lines[..2], [NOTICE, "[Desktop Entry]"]);
		assert!(lines.contains(&r#"TryExec=/home/a user/$5 "b" \\c/graphite"#));
		assert!(lines.contains(&r#"Exec="/home/a user/\\$5 \\"b\\" \\\\c/graphite" %F"#));
	}

	#[test]
	fn a_path_that_a_launcher_cannot_hold_is_refused() {
		for path in ["/home/user/a\nb/graphite", "/home/user/100%/graphite", "/home/user/a=b/graphite"] {
			assert!(launcher_for(Path::new(path)).is_err(), "{path}");
		}
	}

	#[test]
	fn a_development_build_is_hidden_and_opens_no_documents() {
		let launcher = development_launcher_for(Path::new("/home/user/graphite")).unwrap();
		assert!(launcher.contains("NoDisplay=true") && !launcher.contains("MimeType"));
		// A release's launcher would be named by this
		assert!(!launcher.contains(&format!("{APP_ID}\n")));
	}
}
