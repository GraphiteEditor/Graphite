use std::path::PathBuf;

pub mod archives;
pub mod assets;
pub mod branding;
pub mod cmd;
pub mod frontend;
pub mod requirements;

pub enum Action {
	Run,
	Build,
	Explore(Option<String>),
	Drive,
	Migration,
	Regression,
}

pub enum Target {
	Web,
	DesktopCef,
	DesktopEgui,
	Cli,
}

pub enum Profile {
	Default,
	Release,
	Debug,
}

pub struct Task {
	pub action: Action,
	pub target: Target,
	pub profile: Profile,
	pub hide_experimental: bool,
	pub args: Vec<String>,
}

impl Task {
	pub fn parse(args: &[&str]) -> Option<Self> {
		// Everything after `drive` belongs to the web editor driver, which has commands and options of its own
		if args.first() == Some(&"drive") {
			return Some(Task {
				action: Action::Drive,
				target: Target::Web,
				profile: Profile::Default,
				hide_experimental: false,
				args: args[1..].iter().map(|s| s.to_string()).collect(),
			});
		}

		// Everything after `migration` belongs to the format snapshot tool
		if args.first() == Some(&"migration") {
			return Some(Task {
				action: Action::Migration,
				target: Target::Web,
				profile: Profile::Default,
				hide_experimental: false,
				args: args[1..].iter().map(|s| s.to_string()).collect(),
			});
		}

		// Everything after `regression` belongs to the document regression tool
		if args.first() == Some(&"regression") {
			return Some(Task {
				action: Action::Regression,
				target: Target::Cli,
				profile: Profile::Default,
				hide_experimental: false,
				args: args[1..].iter().map(|s| s.to_string()).collect(),
			});
		}

		let split = args.iter().position(|a| *a == "--").unwrap_or(args.len());
		let passthru_args = args[split..].iter().skip(1).map(|s| s.to_string()).collect();
		let args = &args[..split];

		let (action, args) = match args.first() {
			Some(&"build") => (Action::Build, &args[1..]),
			Some(&"run") => (Action::Run, &args[1..]),
			Some(&"explore") => (Action::Explore(args.get(1).map(|s| s.to_string())), &[] as &[&str]),
			Some(&"help") => return None,
			_ => (Action::Run, args),
		};

		let (target, args) = match args.first() {
			Some(&"desktop" | &"desktop-egui") => (Target::DesktopEgui, &args[1..]),
			Some(&"desktop-cef") => (Target::DesktopCef, &args[1..]),
			Some(&"web") => (Target::Web, &args[1..]),
			Some(&"cli") => (Target::Cli, &args[1..]),
			_ => (Target::Web, args),
		};

		let (profile, args) = match args.first() {
			Some(&"release") => (Profile::Release, &args[1..]),
			Some(&"debug") => (Profile::Debug, &args[1..]),
			_ => (Profile::Default, args),
		};

		let hide_experimental = match args {
			[] => false,
			["hide-experimental"] if !matches!(target, Target::Cli) => true,
			_ => return None,
		};

		Some(Task {
			target,
			action,
			profile,
			hide_experimental,
			args: passthru_args,
		})
	}
}

pub fn workspace_dir() -> PathBuf {
	PathBuf::from(env!("CARGO_WORKSPACE_DIR"))
}

pub fn target_dir() -> PathBuf {
	match std::env::var_os("CARGO_TARGET_DIR") {
		Some(custom_dir) => workspace_dir().join(custom_dir),
		None => workspace_dir().join("target"),
	}
}

pub fn install_dir() -> PathBuf {
	target_dir().join("cargo-run")
}

pub fn bin_dir() -> PathBuf {
	install_dir().join("bin")
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
	#[error("One or more requirements were not met")]
	RequirementsNotMet,

	#[error("{1}: {0}")]
	Io(#[source] std::io::Error, String),
	/// Used by the duct-based `cmd` module; folds in `Command` once call sites are migrated.
	#[error("{0}")]
	Command(#[source] std::io::Error),
}

#[cfg(test)]
mod tests {
	use super::Task;

	#[test]
	fn hide_experimental_follows_any_target_that_builds_the_editor() {
		let hides_experimental = |args: &[&str]| Task::parse(args).map(|task| task.hide_experimental);

		for args in [&["hide-experimental"][..], &["desktop", "hide-experimental"], &["build", "web", "debug", "hide-experimental"]] {
			assert_eq!(hides_experimental(args), Some(true), "{args:?}");
		}
		for args in [&[][..], &["desktop"], &["build", "web", "debug"], &["desktop", "--", "hide-experimental"]] {
			assert_eq!(hides_experimental(args), Some(false), "{args:?}");
		}
		for args in [&["cli", "hide-experimental"][..], &["hide-experimental", "desktop"], &["desktop", "unknown"]] {
			assert_eq!(hides_experimental(args), None, "{args:?}");
		}
	}
}
