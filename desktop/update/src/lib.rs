//! Keeps the desktop app up to date by swapping in each new release whole, so every update also replaces the updater.

mod installation;
mod public_keys;
mod release;

pub use installation::Installation;
use release::Release;
use reqwest::blocking::Client;
use semver::Version;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub(crate) enum UpdateError {
	#[error("{0}")]
	Network(#[from] reqwest::Error),
	#[error("{0}")]
	File(#[from] std::io::Error),
	#[error("The release's description can't be read: {0}")]
	Release(String),
	#[error("The release isn't signed with both halves of a trusted key")]
	Signature,
	#[error("The download isn't what the release describes")]
	Contents,
	#[error("The update doesn't work on this machine: {0}")]
	Unusable(String),
}

/// How a newer version the user should hear about gets installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Install {
	/// It's ready, and swapped in when the app next closes.
	OnClose,
	/// It's ready, but this copy can't be replaced, so restarting puts it in the user's home folder instead.
	InHomeFolder,
	/// The user has to download it from the given URL.
	Manually { link: String },
}

/// What this app was built from, which a development build has in place of a version.
#[derive(Clone, Copy)]
pub struct Commit {
	pub hash: &'static str,
	/// In RFC 3339.
	pub date: &'static str,
}

struct Staged {
	path: PathBuf,
	/// The copy of the app it replaces.
	installation: Installation,
}

pub struct Updater {
	installation: Option<Installation>,
	staged: Arc<Mutex<Option<Staged>>>,
}

impl Updater {
	/// Looks for a newer version on another thread and gets it ready to install.
	/// The history of these checks is kept in the given file. If there's a newer version that the user should hear about, the callback is given it.
	pub fn start(commit: Commit, history_file: PathBuf, on_offer: impl FnOnce(Version, Install) + Send + 'static) -> Self {
		let installation = Installation::find().inspect_err(|error| tracing::error!("Failed to find the running app: {error}")).ok();
		let staged = Arc::new(Mutex::new(None));

		if let Some(source) = source() {
			let installation = installation.clone();
			let staged = staged.clone();
			let spawned = std::thread::Builder::new()
				.name("updater".to_string())
				.spawn(move || match check(source, commit, installation.as_ref(), &staged, &history_file) {
					Ok(Some((version, install))) => on_offer(version, install),
					Ok(None) => {}
					Err(error) => tracing::warn!("Failed to check for updates: {error}"),
				});
			if let Err(error) = spawned {
				tracing::error!("Failed to start checking for updates: {error}");
			}
		}

		Self { installation, staged }
	}

	/// Installs the update that's ready, if any, as the app closes or restarts. The user is asked first if it goes in their home folder instead of here.
	pub fn install(&mut self, in_home_folder: bool) {
		let staged = self.staged.lock().ok().and_then(|mut staged| staged.take());
		let (Some(Staged { path, installation }), Some(running)) = (staged, &self.installation) else {
			return;
		};

		let installed = if installation == *running {
			installation.replace_with(&path)
		} else if in_home_folder {
			installation.install_beside(running, &path)
		} else {
			return;
		};
		match installed {
			Ok(()) => self.installation = Some(installation),
			Err(error) => tracing::error!("Failed to install the update: {error}"),
		}
	}

	/// Starts the installed version of the app, which is the new one after an update.
	pub fn launch(&self) {
		if let Some(installation) = &self.installation {
			installation.launch(&[]);
		}
	}
}

/// Whether the installer put this copy of the app here, unlike a development build or an update being tried out.
pub fn is_installed() -> bool {
	#[cfg(target_os = "windows")]
	return Installation::find().is_ok_and(|installation| installation.installer_entry().is_some());
	#[cfg(not(target_os = "windows"))]
	false
}

/// Whether this is a download that installs its own updates, unlike a development build or one from a package manager.
pub fn updates_itself() -> bool {
	source().is_some_and(|source| source.distribution == Distribution::Direct && source.package != Package::Flatpak)
}

/// Where this copy of the app came from, like a direct download, development build, app store, or package manager.
#[derive(Clone, Copy)]
pub(crate) struct Source {
	pub(crate) distribution: Distribution,
	pub(crate) package: Package,
}

/// Who distributed this copy of the app. Builds are given its name as `GRAPHITE_DISTRIBUTION`.
#[derive(Clone, Copy, PartialEq, Eq)]
// Catches one that's missing from `from_name`, since nothing else would construct it
#[deny(dead_code)]
pub(crate) enum Distribution {
	/// Our own downloads, unlike ones from somewhere like an app store, which are updated by whoever distributes them.
	Direct,
	/// Our builds of commits that aren't releases, which only say when there's a newer release to download.
	Dev,
}

impl Distribution {
	fn from_name(name: &str) -> Option<Self> {
		[Self::Direct, Self::Dev].into_iter().find(|distribution| distribution.name() == name)
	}

	pub(crate) fn name(self) -> &'static str {
		// NOTICE: the update server must reflect any changes to these names
		match self {
			Self::Direct => "direct",
			Self::Dev => "dev",
		}
	}
}

/// The format that this copy of the app came in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Package {
	/// Installed on Windows by our setup wizard.
	Setup,
	/// The executable on its own on Windows.
	Portable,
	/// The bundle on Mac.
	App,
	/// The executable on its own on Linux.
	Elf,
	Flatpak,
}

impl Package {
	pub(crate) fn name(self) -> &'static str {
		// NOTICE: the update server must reflect any changes to these names
		match self {
			Self::Setup => "setup",
			Self::Portable => "portable",
			Self::App => "app",
			Self::Elf => "elf",
			Self::Flatpak => "flatpak",
		}
	}
}

/// Gives none for a build that didn't come from us or a distributor, which doesn't look for updates.
fn source() -> Option<Source> {
	let is_flatpak = cfg!(target_os = "linux") && Path::new("/.flatpak-info").exists();

	let mut distribution = option_env!("GRAPHITE_DISTRIBUTION").and_then(Distribution::from_name);
	// Only the Release workflow sets a version
	if env!("CARGO_PKG_VERSION") == "0.0.0" {
		distribution = distribution.filter(|&distribution| distribution == Distribution::Dev);
	} else if is_flatpak {
		// Nix builds our Flatpak without the workflow's variables
		distribution = distribution.or(Some(Distribution::Direct));
	}
	let distribution = distribution?;

	let package = if cfg!(target_os = "windows") {
		if is_installed() { Package::Setup } else { Package::Portable }
	} else if cfg!(target_os = "macos") {
		Package::App
	} else if is_flatpak {
		Package::Flatpak
	} else {
		Package::Elf
	};

	Some(Source { distribution, package })
}

fn check(source: Source, commit: Commit, installation: Option<&Installation>, staged: &Mutex<Option<Staged>>, history_file: &Path) -> Result<Option<(Version, Install)>, UpdateError> {
	let current = Version::parse(env!("CARGO_PKG_VERSION")).map_err(|error| UpdateError::Release(error.to_string()))?;
	let updates_itself = updates_itself();

	#[cfg(target_os = "windows")]
	if updates_itself && let Some(installation) = installation {
		installation.record_version(&current);
	}

	let client = Client::builder().user_agent(format!("Graphite/{current}")).connect_timeout(CONNECT_TIMEOUT).build()?;

	if source.distribution == Distribution::Dev {
		// As short as the About dialog shows it
		let hash = commit.hash.get(..8).unwrap_or(commit.hash);
		let release = Release::fetch_latest(&client, hash, source, None, None)?;
		return Ok(release
			.filter(|release| release.is_later_than(commit.date))
			.map(|release| (release.version, Install::Manually { link: release.download_page })));
	}

	let Some(release) = Release::fetch_latest(&client, &current.to_string(), source, installation, Some(history_file))? else {
		return Ok(None);
	};

	// Older releases are refused, so nobody can bring back a flaw by serving one that was signed before
	if release.version <= current || installation.is_some_and(|installation| installation.is_held(&current) || installation.skips(&release.version)) {
		if updates_itself && let Some(installation) = installation {
			installation.clean_up();
		}
		return Ok(None);
	}

	let mut offer = Install::Manually { link: release.download_page };
	let (Some(installation), true) = (installation, updates_itself) else {
		return Ok(Some((release.version, offer)));
	};

	// Windows needs shortcuts and a way to uninstall it too, which only the installer from the download page makes
	let in_home_folder = Installation::in_home_folder().filter(|in_home_folder| !cfg!(target_os = "windows") && in_home_folder != installation);
	let in_place = Some(installation.clone()).filter(|installation| !installation.is_temporary());
	let options = [
		in_place.map(|installation| (installation, Install::OnClose)),
		in_home_folder.map(|installation| (installation, Install::InHomeFolder)),
	];
	for (installation, install) in options.into_iter().flatten() {
		if installation.skips(&release.version) {
			return Ok(None);
		}
		match installation.stage(&client, &release.version, &release.download) {
			Ok(path) => {
				if install == Install::OnClose
					&& let Err(error) = installation.mark_ready(&release.version)
				{
					tracing::warn!("Only closing normally will install the update: {error}");
				}
				if let Ok(mut staged) = staged.lock() {
					*staged = Some(Staged { path, installation });
					offer = install;
				}
				break;
			}
			// The home folder allows it
			Err(UpdateError::File(error)) if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => tracing::warn!("This copy can't be updated here: {error}"),
			Err(error) => {
				tracing::error!("Failed to prepare the update: {error}");
				break;
			}
		}
	}
	Ok(Some((release.version, offer)))
}
