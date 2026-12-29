use crate::UpdateError;
use crate::release::{Download, version_today};
use aws_lc_rs::digest::{Context, SHA256};
use reqwest::blocking::Client;
use semver::Version;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The one thing an update replaces, which is also the only entry in its archive.
#[cfg(target_os = "windows")]
const PAYLOAD_NAME: &str = "Graphite.exe";
#[cfg(target_os = "macos")]
const PAYLOAD_NAME: &str = "Graphite.app";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const PAYLOAD_NAME: &str = "graphite";

/// What the workspace holds after an update, until the new version has shown its interface.
const PREVIOUS: &str = "previous";
/// Counts the launches of a new version that haven't shown its interface, to roll it back after [`FAILURES_ALLOWED`] of them. It's deleted once one does.
const LAUNCHES: &str = "launches";
/// Names a version that was rolled back, so it isn't installed again.
const SKIPPED: &str = "skipped";
/// Names that version and the day it was rolled back, until the update server has been told.
const UNREPORTED: &str = "unreported";
/// Names the version to stay on. No version writes this yet, but ones that let the user go back to an earlier version rely on that version knowing it.
const HELD: &str = "held";
/// Counts how often other copies launched this one instead of themselves since it last showed its interface.
const HANDOVERS: &str = "handovers";
const FAILED: &str = "failed";
const FAILURES_ALLOWED: u32 = 2;

const UNPACKED: &str = "unpacked";
/// Names the unpacked version once it's checked and can be swapped in.
const READY: &str = "ready";

const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// How long another version gets to answer while the user waits for the app to open.
const ANSWER_TIMEOUT_AT_LAUNCH: Duration = Duration::from_secs(5);
/// Antivirus software can take a while to look through a new executable.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// Antivirus software can hold a new executable open for a moment.
const RENAME_ATTEMPTS: u32 = 20;
const RENAME_RETRY_INTERVAL: Duration = Duration::from_millis(100);

/// The running copy of the app: its executable, or its bundle on Mac.
#[derive(Clone, PartialEq)]
pub struct Installation {
	path: PathBuf,
}

impl Installation {
	/// Has to be called before an update is installed, since Linux then reports the replaced file.
	pub(crate) fn find() -> io::Result<Self> {
		let executable = std::env::current_exe()?;

		#[cfg(target_os = "macos")]
		if let Some(bundle) = executable.ancestors().nth(3)
			&& bundle.extension().is_some_and(|extension| extension == "app")
		{
			return Ok(Self { path: bundle.to_path_buf() });
		}

		Ok(Self { path: executable })
	}

	/// Where this user can always install the app, for when the running copy can't be replaced.
	pub(crate) fn in_home_folder() -> Option<Self> {
		#[cfg(target_os = "macos")]
		let folder = dirs::home_dir()?.join("Applications");
		// NOTICE: keep in sync with where `desktop/bundle/installer/windows.iss` installs it
		#[cfg(target_os = "windows")]
		let folder = dirs::data_local_dir()?.join("Programs").join("Graphite");
		#[cfg(not(any(target_os = "macos", target_os = "windows")))]
		let folder = dirs::data_local_dir()?.join("graphite").join("app");

		Some(Self { path: folder.join(PAYLOAD_NAME) })
	}

	/// Whether this copy won't last, since Windows runs an app opened from inside a zip file as a copy in the temporary folder.
	pub(crate) fn is_temporary(&self) -> bool {
		let paths = self.path.canonicalize().ok().zip(std::env::temp_dir().canonicalize().ok());
		cfg!(target_os = "windows") && paths.is_some_and(|(path, temporary_folder)| path.starts_with(temporary_folder))
	}

	/// Whether this copy should be launched instead of the running one, as it's newer and hasn't kept failing to start.
	fn takes_over(&self, running: &Self, current: &Version) -> bool {
		if self.path == running.path || !self.path.exists() {
			return false;
		}
		let Ok(workspace) = self.workspace() else { return false };
		let Some(version) = ask_version(&self.path, ANSWER_TIMEOUT_AT_LAUNCH).filter(|version| version > current) else {
			return false;
		};
		workspace.join(PREVIOUS).exists() || count_handover(&workspace, &version)
	}

	/// Where updates are kept, unless someone else could plant files or links there.
	/// It's beside the app, so the app can be swapped by renaming, and named after it, so copies in the same folder don't share one.
	fn workspace(&self) -> io::Result<PathBuf> {
		let name = self.path.file_name().unwrap_or_default().to_string_lossy();
		let workspace = self.path.with_file_name(format!(".{name}.update"));
		let refuse = |reason: &str| Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} {reason}", workspace.display())));

		#[cfg(unix)]
		if let Some(folder) = self.path.parent()
			&& let Ok(metadata) = fs::metadata(folder)
			&& std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o002 != 0
		{
			return refuse("is in a folder everyone can write to");
		}
		if workspace.is_symlink() {
			return refuse("leads to another folder");
		}
		Ok(workspace)
	}

	/// Gives what to launch instead of this version, if anything, after swapping it in if needed.
	/// That's a newer copy in the home folder, an update left ready by the last launch, or the previous version if this one keeps failing to start.
	/// Has to be called at each launch, before anything that could fail.
	pub fn swap_before_launch() -> Option<Self> {
		if !crate::updates_itself() {
			return None;
		}
		let installation = Self::find().ok()?;
		let version = Version::parse(env!("CARGO_PKG_VERSION")).ok()?;

		let is_held = installation.is_held(&version);

		let newer_copy = Self::in_home_folder().filter(|copy| !is_held && copy.takes_over(&installation, &version));
		if newer_copy.is_some() {
			return newer_copy;
		}

		let swapped = (!is_held && installation.install_ready(&version)) || installation.roll_back_if_failing(&version);
		swapped.then_some(installation)
	}

	fn install_ready(&self, current: &Version) -> bool {
		let Ok(workspace) = self.workspace() else { return false };
		let staged = workspace.join(UNPACKED).join(PAYLOAD_NAME);
		let Some(ready) = read_version(&workspace.join(READY)).filter(|ready| ready > current) else {
			return false;
		};
		if ask_version(&staged, ANSWER_TIMEOUT_AT_LAUNCH) != Some(ready) {
			return false;
		}
		let installed = self.replace_with(&staged);
		installed.inspect_err(|error| tracing::error!("Failed to install the update: {error}")).is_ok()
	}

	fn roll_back_if_failing(&self, current: &Version) -> bool {
		let rolled_back = self.count_launch(current);
		rolled_back.inspect_err(|error| tracing::error!("Failed to go back to the previous version: {error}")).unwrap_or(false)
	}

	fn count_launch(&self, current: &Version) -> io::Result<bool> {
		let workspace = self.workspace()?;
		let previous = workspace.join(PREVIOUS);
		if !previous.exists() {
			return Ok(false);
		}

		// Launches of another version don't count, as this one was then manually installed over it
		let count = read_count(&workspace.join(LAUNCHES), current);
		if count < FAILURES_ALLOWED {
			fs::write(workspace.join(LAUNCHES), format!("{current} {}", count + 1))?;
			return Ok(false);
		}

		tracing::error!("Graphite {current} keeps failing to start, so going back to the previous version");
		fs::write(workspace.join(SKIPPED), current.to_string())?;
		self.swap(&previous, &workspace.join(FAILED))?;
		remove(&workspace.join(LAUNCHES))?;

		if let Err(error) = fs::write(workspace.join(UNREPORTED), version_today(current)) {
			tracing::warn!("Failed to record which version failed: {error}");
		}
		Ok(true)
	}

	/// Lets go of the previous version, now that this one has shown its interface.
	pub fn launch_succeeded() {
		let Ok(installation) = Self::find() else { return };
		let Ok(workspace) = installation.workspace() else { return };
		if workspace.join(PREVIOUS).exists() || workspace.join(HANDOVERS).exists() {
			std::thread::spawn(move || forget_previous(&workspace));
		}
	}

	/// The version that was rolled back and the day it was, if the update server hasn't been told.
	pub(crate) fn unreported_failure(&self) -> Option<String> {
		fs::read_to_string(self.workspace().ok()?.join(UNREPORTED)).ok()
	}

	pub(crate) fn failure_was_reported(&self) {
		if let Err(error) = self.workspace().and_then(|workspace| remove(&workspace.join(UNREPORTED))) {
			tracing::warn!("Failed to record that the update server was told which version failed: {error}");
		}
	}

	pub(crate) fn is_held(&self, current: &Version) -> bool {
		self.workspace().is_ok_and(|workspace| read_version(&workspace.join(HELD)).as_ref() == Some(current))
	}

	pub(crate) fn skips(&self, version: &Version) -> bool {
		self.workspace().is_ok_and(|workspace| read_version(&workspace.join(SKIPPED)).as_ref() == Some(version))
	}

	/// Downloads, checks, and unpacks an update, giving the path that's ready to be swapped in.
	pub(crate) fn stage(&self, client: &Client, version: &Version, download: &Download) -> Result<PathBuf, UpdateError> {
		// Renaming the app takes permission to write to the app itself, which another account may own
		#[cfg(target_os = "macos")]
		if self.path.exists() && !Command::new("/bin/test").arg("-w").arg(&self.path).status()?.success() {
			return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
		}

		let workspace = self.workspace()?;
		fs::create_dir_all(&workspace)?;

		// Kept until it's installed, so an update that has to be unpacked again isn't downloaded again
		let archive = workspace.join(format!("{version}.tar.xz"));
		remove_leftovers(&workspace, Some(&archive))?;
		if !matches_hash(&archive, download) {
			fetch(client, download, &archive)?;
		}

		let unpacked = workspace.join(UNPACKED);
		let reader = lzma_rust2::XzReader::new(BufReader::new(File::open(&archive)?), false);
		tar::Archive::new(reader).unpack(&unpacked)?;

		let staged = unpacked.join(PAYLOAD_NAME);
		check_runs(&staged, version)?;
		if let Err(error) = flush_to_disk(&staged) {
			tracing::warn!("Failed to flush the update to disk: {error}");
		}
		Ok(staged)
	}

	/// Lets the next launch install the staged update, in case this one ends without getting to.
	pub(crate) fn mark_ready(&self, version: &Version) -> io::Result<()> {
		fs::write(self.workspace()?.join(READY), version.to_string())
	}

	/// Installs a staged update here, though another copy is the one running.
	pub(crate) fn install_beside(&self, running: &Self, staged: &Path) -> io::Result<()> {
		let workspace = self.workspace()?;
		// The running version is known to start, so it's what to go back to, rather than a copy that may already be here
		let previous = workspace.join(PREVIOUS);
		remove(&previous)?;
		copy_app(&running.path, &previous).inspect_err(|_| {
			let _ = remove(&previous);
		})?;
		remove(&workspace.join(LAUNCHES))?;

		if self.path.exists() {
			self.swap(staged, &workspace.join(FAILED))
		} else {
			rename(staged, &self.path)
		}
	}

	/// Swaps in a staged update. The running app keeps working, since its files are only moved aside.
	pub(crate) fn replace_with(&self, staged: &Path) -> io::Result<()> {
		let workspace = self.workspace()?;
		// If this version hasn't shown its interface either, the one before it stays the one to go back to
		let aside = if workspace.join(PREVIOUS).exists() { FAILED } else { PREVIOUS };
		for name in [READY, LAUNCHES] {
			remove(&workspace.join(name))?;
		}
		self.swap(staged, &workspace.join(aside))
	}

	fn swap(&self, new: &Path, aside: &Path) -> io::Result<()> {
		remove(aside)?;
		rename(&self.path, aside)?;
		rename(new, &self.path).inspect_err(|_| {
			if let Err(error) = rename(aside, &self.path) {
				tracing::error!("Failed to put the app back: {error}");
			}
		})
	}

	pub(crate) fn clean_up(&self) {
		let Ok(workspace) = self.workspace() else { return };
		if !workspace.exists() {
			return;
		}
		if let Err(error) = remove_leftovers(&workspace, None) {
			tracing::warn!("Failed to remove what an update left behind: {error}");
		}
		// Only succeeds if nothing else is in it
		let _ = fs::remove_dir(workspace);
	}

	pub fn launch(&self, files: &[PathBuf]) {
		// Opening the bundle, rather than running its executable, makes the system read the new version's details
		let mut command = if cfg!(target_os = "macos") && self.path.is_dir() {
			let mut open = Command::new("/usr/bin/open");
			open.arg("-n").arg("-a").arg(&self.path);
			open
		} else {
			Command::new(&self.path)
		};
		if let Err(error) = command.args(files).spawn() {
			tracing::error!("Failed to start the app again: {error}");
		}
	}

	/// The registry key that Windows lists this copy of the app by, or none if the installer didn't put it here.
	#[cfg(target_os = "windows")]
	pub(crate) fn installer_entry(&self) -> Option<windows_registry::Key> {
		// NOTICE: keep in sync with the `AppId` in `desktop/bundle/installer/windows.iss`
		const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\art.graphite.Graphite_is1";

		let key = windows_registry::CURRENT_USER.options().read().write().open(UNINSTALL_KEY).ok()?;
		let location = key.get_string("InstallLocation").ok()?;
		(self.path.parent() == Some(Path::new(&location))).then_some(key)
	}

	/// Keeps the version listed in Windows' installed apps current, since updating doesn't run the installer again.
	#[cfg(target_os = "windows")]
	pub(crate) fn record_version(&self, version: &Version) {
		const DISPLAY_VERSION: &str = "DisplayVersion";

		let version = version.to_string();
		if let Some(key) = self.installer_entry()
			&& key.get_string(DISPLAY_VERSION).ok().as_ref() != Some(&version)
			&& let Err(error) = key.set_string(DISPLAY_VERSION, &version)
		{
			tracing::warn!("Failed to record the installed version: {error}");
		}
	}
}

/// How many times something was recorded for a version, and not for any other.
fn read_count(path: &Path, version: &Version) -> u32 {
	let recorded = fs::read_to_string(path).unwrap_or_default();
	let mut recorded = recorded.split_whitespace();
	let is_same = recorded.next() == Some(version.to_string().as_str());
	if is_same { recorded.next().and_then(|count| count.parse().ok()).unwrap_or(0) } else { 0 }
}

/// Counts a launch of this copy in place of another, and refuses once it keeps not getting as far as showing its interface.
fn count_handover(workspace: &Path, version: &Version) -> bool {
	let path = workspace.join(HANDOVERS);
	let count = read_count(&path, version);
	if count >= FAILURES_ALLOWED {
		return false;
	}
	let recorded = fs::create_dir_all(workspace).and_then(|()| fs::write(path, format!("{version} {}", count + 1)));
	recorded.inspect_err(|error| tracing::warn!("Failed to count the launch: {error}")).is_ok()
}

/// Later versions can add to these files after the version, since they may leave them for this one.
fn read_version(path: &Path) -> Option<Version> {
	Version::parse(fs::read_to_string(path).ok()?.split_whitespace().next()?).ok()
}

/// Runs a copy of the app only to ask its version, which also shows that it can start on this machine.
fn ask_version(app: &Path, timeout: Duration) -> Option<Version> {
	let executable = if app.is_dir() { app.join("Contents/MacOS/Graphite") } else { app.to_path_buf() };
	let mut process = Command::new(executable)
		.arg("--version")
		.stdin(Stdio::null())
		.stdout(Stdio::piped())
		.stderr(Stdio::null())
		.spawn()
		.ok()?;

	let deadline = Instant::now() + timeout;
	let status = loop {
		match process.try_wait() {
			Ok(Some(status)) => break status,
			Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
			_ => {
				let _ = process.kill();
				let _ = process.wait();
				return None;
			}
		}
	};

	// Anything the app started may still hold its output open, so reading it can't be waited on for good
	let mut output = process.stdout.take()?;
	let (sender, answer) = std::sync::mpsc::channel();
	std::thread::spawn(move || {
		let mut answer = [0; 256];
		let _ = output.read(&mut answer).map(|length| sender.send(String::from_utf8_lossy(&answer[..length]).into_owned()));
	});
	let answer = answer.recv_timeout(deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(500))).ok()?;
	// Such as "graphite 1.0.0"
	let version = answer.split_whitespace().nth(1)?;
	if status.success() { Version::parse(version).ok() } else { None }
}

fn copy_app(from: &Path, to: &Path) -> io::Result<()> {
	if from.is_file() {
		return fs::copy(from, to).map(drop);
	}
	let copied = Command::new("/usr/bin/ditto").arg("--noqtn").args([from, to]).status()?;
	mark_trusted(to);
	if copied.success() { Ok(()) } else { Err(io::Error::other("the app couldn't be copied")) }
}

/// Mac marks what the app downloads or copies as untrusted, which gets the user a warning and keeps the app from updating.
fn mark_trusted(app: &Path) {
	if cfg!(target_os = "macos") {
		let _ = Command::new("/usr/bin/xattr").args(["-dr", "com.apple.quarantine"]).arg(app).status();
	}
}

/// Keeps a power cut from leaving an app that's only partly there.
fn flush_to_disk(path: &Path) -> io::Result<()> {
	if path.is_symlink() {
		return Ok(());
	}
	if path.is_dir() {
		return fs::read_dir(path)?.try_for_each(|entry| flush_to_disk(&entry?.path()));
	}
	// Windows only flushes files that were opened for writing
	OpenOptions::new().read(true).write(cfg!(target_os = "windows")).open(path)?.sync_all()
}

fn forget_previous(workspace: &Path) {
	// Without a previous version, this one wasn't just installed, and may be what an update was rolled back to
	let names = if workspace.join(PREVIOUS).exists() {
		&[HANDOVERS, LAUNCHES, SKIPPED, FAILED, PREVIOUS][..]
	} else {
		&[HANDOVERS]
	};

	for name in names {
		if let Err(error) = remove(&workspace.join(name)) {
			tracing::warn!("Failed to remove what the update left behind: {error}");
		}
	}
}

/// Removes all but the given archive and what rolling back needs.
fn remove_leftovers(workspace: &Path, archive: Option<&Path>) -> io::Result<()> {
	// First, so it can't outlast part of what it says is ready
	remove(&workspace.join(READY))?;

	for entry in fs::read_dir(workspace)? {
		let entry = entry?;
		let is_kept = [PREVIOUS, LAUNCHES, SKIPPED, UNREPORTED, HELD, HANDOVERS].iter().any(|name| entry.file_name() == *name) || Some(entry.path().as_path()) == archive;
		if !is_kept {
			remove(&entry.path())?;
		}
	}
	Ok(())
}

fn remove(path: &Path) -> io::Result<()> {
	let result = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
	match result {
		Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
		result => result,
	}
}

fn matches_hash(path: &Path, download: &Download) -> bool {
	let Ok(file) = File::open(path) else { return false };
	copy_checked(file, io::sink(), download).is_ok()
}

fn fetch(client: &Client, download: &Download, destination: &Path) -> Result<(), UpdateError> {
	let fetch_from = |url: &String| {
		let response = client.get(url).timeout(DOWNLOAD_TIMEOUT).send()?.error_for_status()?;
		copy_checked(response, File::create(destination)?, download)
	};

	let mut result = Err(UpdateError::Release("It has nowhere to download from".to_string()));
	for url in &download.urls {
		result = fetch_from(url);
		match &result {
			Ok(()) => break,
			Err(error) => tracing::warn!("Failed to download the update from {url}: {error}"),
		}
	}
	result
}

/// Copies no more than the signed size, then refuses anything but the signed contents.
fn copy_checked(from: impl Read, mut to: impl Write, download: &Download) -> Result<(), UpdateError> {
	let mut from = from.take(download.size.saturating_add(1));
	let mut hasher = Context::new(&SHA256);
	let mut buffer = vec![0; 1024 * 1024];
	let mut copied = 0;

	loop {
		let count = from.read(&mut buffer)?;
		if count == 0 {
			break;
		}
		hasher.update(&buffer[..count]);
		to.write_all(&buffer[..count])?;
		copied += count as u64;
	}
	to.flush()?;

	let sha256: String = hasher.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
	if copied != download.size || !sha256.eq_ignore_ascii_case(&download.sha256) {
		return Err(UpdateError::Contents);
	}
	Ok(())
}

/// Makes sure the update can start on this machine before it replaces the version that can.
fn check_runs(staged: &Path, version: &Version) -> Result<(), UpdateError> {
	mark_trusted(staged);
	let answer = ask_version(staged, ANSWER_TIMEOUT);
	if answer.as_ref() != Some(version) {
		return Err(UpdateError::Unusable(format!("asked for its version, it answered {answer:?}")));
	}
	Ok(())
}

fn is_held_open(error: &io::Error) -> bool {
	const ERROR_SHARING_VIOLATION: i32 = 32;
	cfg!(target_os = "windows") && (error.kind() == io::ErrorKind::PermissionDenied || error.raw_os_error() == Some(ERROR_SHARING_VIOLATION))
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
	let mut attempt = 1;
	loop {
		match fs::rename(from, to) {
			Err(error) if is_held_open(&error) && attempt < RENAME_ATTEMPTS => {
				attempt += 1;
				std::thread::sleep(RENAME_RETRY_INTERVAL);
			}
			result => return result,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn download_of(contents: &[u8]) -> Download {
		let sha256 = aws_lc_rs::digest::digest(&SHA256, contents).as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
		Download {
			urls: Vec::new(),
			size: contents.len() as u64,
			sha256,
		}
	}

	#[test]
	fn only_the_signed_contents_are_accepted() {
		let download = download_of(b"update");
		assert!(copy_checked(&b"update"[..], io::sink(), &download).is_ok());
		assert!(copy_checked(&b"upDate"[..], io::sink(), &download).is_err());
		assert!(copy_checked(&b"upda"[..], io::sink(), &download).is_err());
		assert!(copy_checked(&b"update and more"[..], io::sink(), &download).is_err());
	}

	/// An app at version 1, with what version 2 would be swapped in from.
	fn installed(folder: &tempfile::TempDir) -> (Installation, PathBuf, PathBuf) {
		let installation = Installation { path: folder.path().join("app") };
		let workspace = installation.workspace().unwrap();
		let staged = workspace.join(UNPACKED).join(PAYLOAD_NAME);
		fs::create_dir_all(workspace.join(UNPACKED)).unwrap();
		fs::write(&installation.path, "1").unwrap();
		fs::write(&staged, "2").unwrap();
		(installation, workspace, staged)
	}

	fn running(installation: &Installation) -> String {
		fs::read_to_string(&installation.path).unwrap()
	}

	const ONE: Version = Version::new(1, 0, 0);
	const TWO: Version = Version::new(2, 0, 0);
	const THREE: Version = Version::new(3, 0, 0);

	#[test]
	fn an_update_replaces_the_app_and_is_cleaned_up_after() {
		let folder = tempfile::tempdir().unwrap();
		let (installation, workspace, staged) = installed(&folder);

		installation.replace_with(&staged).unwrap();
		assert_eq!(running(&installation), "2");

		installation.clean_up();
		assert!(workspace.join(PREVIOUS).exists(), "it can still be rolled back");
		forget_previous(&workspace);
		installation.clean_up();
		assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
	}

	#[test]
	fn the_app_stays_in_place_when_the_update_is_gone() {
		let folder = tempfile::tempdir().unwrap();
		let (installation, workspace, _) = installed(&folder);
		assert!(installation.replace_with(&workspace.join("missing")).is_err());
		assert_eq!(running(&installation), "1");
	}

	#[test]
	fn an_update_left_ready_has_to_answer_before_it_is_installed() {
		let folder = tempfile::tempdir().unwrap();
		let (installation, _, _) = installed(&folder);
		installation.mark_ready(&TWO).unwrap();
		assert!(!installation.install_ready(&ONE));
		assert_eq!(running(&installation), "1");
	}

	#[test]
	fn installing_beside_the_running_copy_goes_back_to_that_one() {
		let folder = tempfile::tempdir().unwrap();
		let (installation, _, staged) = installed(&folder);
		let elsewhere = Installation {
			path: folder.path().join("elsewhere"),
		};
		fs::write(&elsewhere.path, "running").unwrap();

		installation.install_beside(&elsewhere, &staged).unwrap();
		assert_eq!(running(&installation), "2");
		assert!(!installation.roll_back_if_failing(&TWO));
		assert!(!installation.roll_back_if_failing(&TWO));
		assert!(installation.roll_back_if_failing(&TWO));
		assert_eq!(running(&installation), "running");
	}

	#[test]
	fn copies_in_the_same_folder_keep_their_updates_apart() {
		let folder = tempfile::tempdir().unwrap();
		let [one, other] = ["one", "other"].map(|name| Installation { path: folder.path().join(name) });
		assert_ne!(one.workspace().unwrap(), other.workspace().unwrap());
	}

	#[test]
	fn a_version_that_fails_to_start_twice_is_rolled_back_and_skipped() {
		let folder = tempfile::tempdir().unwrap();
		let (installation, workspace, staged) = installed(&folder);
		assert!(!installation.roll_back_if_failing(&ONE), "nothing was updated yet");

		installation.replace_with(&staged).unwrap();
		assert!(!installation.roll_back_if_failing(&TWO));
		assert!(!installation.roll_back_if_failing(&TWO));
		assert_eq!(running(&installation), "2");

		assert!(installation.roll_back_if_failing(&TWO));
		assert_eq!(running(&installation), "1");
		installation.clean_up();
		assert!(installation.skips(&TWO) && !installation.skips(&THREE));
		assert!(!installation.roll_back_if_failing(&ONE), "there's nothing left to go back to");

		assert!(count_handover(&workspace, &ONE));
		forget_previous(&workspace);
		assert!(installation.skips(&TWO), "it's still skipped once the version before it has shown its interface");
	}

	#[test]
	fn a_rolled_back_version_is_reported_once() {
		let folder = tempfile::tempdir().unwrap();
		let (installation, _, staged) = installed(&folder);
		installation.replace_with(&staged).unwrap();
		assert!(!installation.roll_back_if_failing(&TWO) && !installation.roll_back_if_failing(&TWO));
		assert_eq!(installation.unreported_failure(), None);

		assert!(installation.roll_back_if_failing(&TWO));
		installation.clean_up();
		assert!(installation.unreported_failure().unwrap().starts_with("2.0.0_20"));

		installation.failure_was_reported();
		assert_eq!(installation.unreported_failure(), None);
	}

	#[test]
	fn only_the_version_that_is_held_stays() {
		let folder = tempfile::tempdir().unwrap();
		let (installation, workspace, _) = installed(&folder);
		assert!(!installation.is_held(&ONE));

		fs::write(workspace.join(HELD), format!("{ONE} added later")).unwrap();
		forget_previous(&workspace);
		installation.clean_up();
		assert!(installation.is_held(&ONE) && !installation.is_held(&TWO));
	}

	#[test]
	fn a_version_installed_over_a_failing_one_starts_with_a_clean_record() {
		let folder = tempfile::tempdir().unwrap();
		let (installation, _, staged) = installed(&folder);
		installation.replace_with(&staged).unwrap();
		assert!(!installation.roll_back_if_failing(&TWO));
		assert!(!installation.roll_back_if_failing(&TWO));

		fs::write(&installation.path, "3").unwrap();
		assert!(!installation.roll_back_if_failing(&THREE));
		assert_eq!(running(&installation), "3");
		assert!(!installation.skips(&THREE));
	}

	#[test]
	fn a_copy_that_does_not_answer_is_not_launched_instead() {
		let folder = tempfile::tempdir().unwrap();
		let running = Installation { path: folder.path().join("running") };
		let copy = Installation { path: folder.path().join("copy") };
		assert!(!copy.takes_over(&running, &ONE), "there's no copy");
		fs::write(&copy.path, "not an app").unwrap();
		assert!(!copy.takes_over(&running, &ONE));
	}

	#[test]
	fn a_copy_that_keeps_failing_to_start_stops_being_launched_instead() {
		let folder = tempfile::tempdir().unwrap();
		let workspace = folder.path().join("workspace");
		assert!(count_handover(&workspace, &TWO) && count_handover(&workspace, &TWO));
		assert!(!count_handover(&workspace, &TWO));
		assert!(count_handover(&workspace, &THREE), "another version gets its own chances");

		forget_previous(&workspace);
		assert!(count_handover(&workspace, &TWO), "it started after all");
	}

	#[cfg(unix)]
	#[test]
	fn a_workspace_that_someone_else_could_prepare_is_refused() {
		use std::os::unix::fs::{PermissionsExt, symlink};

		let folder = tempfile::tempdir().unwrap();
		let installation = Installation { path: folder.path().join("app") };
		symlink(folder.path(), folder.path().join(".app.update")).unwrap();
		assert!(installation.workspace().is_err());

		fs::remove_file(folder.path().join(".app.update")).unwrap();
		assert!(installation.workspace().is_ok());
		fs::set_permissions(folder.path(), fs::Permissions::from_mode(0o777)).unwrap();
		assert!(installation.workspace().is_err());
	}
}
