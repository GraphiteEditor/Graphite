use cargo_run::Error;
use cargo_run::cmd::prelude::*;
use notify::event::{EventKind, ModifyKind};
use notify::{Config, RecursiveMode};
use notify_debouncer_full::{DebounceEventHandler, Debouncer, NoCache, new_debouncer_opt, notify::RecommendedWatcher};
use std::collections::HashSet;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

const EXCLUDED_DIRECTORIES: &[&str] = &[
	"target",
	".git",
	"frontend/node_modules",
	"frontend/dist",
	"frontend/wrapper/pkg",
	"frontend/wrapper/pkg-native",
	"tools",
];
const INCLUDED_EXTENSIONS: &[&str] = &["rs"];

const DEBOUNCE: Duration = Duration::from_millis(500);

fn main() -> ExitCode {
	let release = std::env::args().skip(1).any(|argument| argument == "release");
	let hide_experimental = std::env::args().skip(1).any(|argument| argument == "hide-experimental");

	let _guard = match watch(cargo_run::frontend::build_wasm_steps(release, false, hide_experimental)) {
		Ok(guard) => guard,
		Err(e) => {
			eprintln!("Error setting up file watcher: {e}");
			return ExitCode::FAILURE;
		}
	};
	loop {
		std::thread::park();
	}
}

struct WatchGuard {
	_debouncer: Debouncer<RecommendedWatcher, NoCache>,
}

fn watch(steps: impl IntoIterator<Item = Expression>) -> Result<WatchGuard, Error> {
	let steps: Vec<Expression> = steps.into_iter().collect();
	let root = std::env::current_dir()
		.and_then(|p| p.canonicalize())
		.map_err(|e| Error::Io(e, "Failed to resolve root for file watcher".into()))?;
	let root_clone = root.clone();

	let mut current: Option<Sequence> = None;

	let mut debouncer = debouncer(DEBOUNCE, move |result: notify_debouncer_full::DebounceEventResult| match result {
		Ok(events) => {
			let mut seen = HashSet::new();
			let mut triggered = false;
			for ev in events {
				if !matches!(
					&ev.event.kind,
					EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Name(_) | ModifyKind::Any)
				) {
					continue;
				}
				for path in &ev.event.paths {
					if is_excluded(path, &root) {
						continue;
					}
					if seen.insert(path.clone()) {
						triggered = true;
					}
				}
			}
			if triggered {
				if let Some(c) = current.take() {
					c.kill();
				}
				current = Some(sequence(steps.clone()));
			}
		}
		Err(errors) => {
			for e in errors {
				eprintln!("watch: {e}");
			}
		}
	})
	.map_err(|e| Error::Io(std::io::Error::other(e.to_string()), "file watcher".into()))?;

	debouncer
		.watch(&root_clone, RecursiveMode::Recursive)
		.map_err(|e| Error::Io(std::io::Error::other(e.to_string()), "file watcher".into()))?;

	Ok(WatchGuard { _debouncer: debouncer })
}

/// A debouncer without the default cache of file IDs, which only pairs up the two halves of a rename.
/// Filling it opens every file in the repo first, taking minutes with nested checkouts' build artifacts there.
fn debouncer(debounce: Duration, handler: impl DebounceEventHandler) -> notify::Result<Debouncer<RecommendedWatcher, NoCache>> {
	new_debouncer_opt(debounce, None, handler, NoCache::new(), Config::default())
}

fn is_excluded(path: &Path, root: &Path) -> bool {
	if !path.extension().and_then(|e| e.to_str()).is_some_and(|e| INCLUDED_EXTENSIONS.contains(&e)) {
		return true;
	}

	let Ok(relative_path) = path.strip_prefix(root) else { return false };
	EXCLUDED_DIRECTORIES.iter().any(|directory| relative_path.starts_with(directory)) || is_in_nested_checkout(relative_path, root)
}

/// Whether the file is in another checkout kept inside this one, such as a worktree of another branch, which isn't part of what's built here.
fn is_in_nested_checkout(relative_path: &Path, root: &Path) -> bool {
	let mut directories = relative_path.ancestors().skip(1).filter(|directory| !directory.as_os_str().is_empty());
	directories.any(|directory| root.join(directory).join(".git").exists())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_changes_outside_nested_checkouts_and_excluded_directories_are_reported() {
		let directory = std::env::temp_dir().join(format!("cargo-run-watch-{}", std::process::id()));
		for inside in ["editor", "target", "worktrees/other/editor"] {
			std::fs::create_dir_all(directory.join(inside)).unwrap();
		}
		std::fs::create_dir_all(directory.join(".git")).unwrap();
		std::fs::write(directory.join("worktrees/other/.git"), "gitdir: elsewhere").unwrap();
		let root = directory.canonicalize().unwrap();

		let (sender, receiver) = std::sync::mpsc::channel();
		let mut debouncer = debouncer(Duration::from_millis(100), move |result: notify_debouncer_full::DebounceEventResult| {
			let _ = sender.send(result);
		})
		.unwrap();
		debouncer.watch(&root, RecursiveMode::Recursive).unwrap();

		for (file, expected) in [("target/a.rs", false), ("worktrees/other/editor/a.rs", false), ("editor/a.txt", false), ("editor/a.rs", true)] {
			std::fs::write(directory.join(file), "").unwrap();
			let mut events = receiver.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
			while let Ok(more) = receiver.recv_timeout(Duration::from_millis(500)) {
				events.extend(more.unwrap());
			}
			let reported = events.iter().flat_map(|event| &event.event.paths).any(|path| !is_excluded(path, &root));
			assert_eq!(reported, expected, "{file} in {root:?} was seen as {events:?}");
		}

		drop(debouncer);
		let _ = std::fs::remove_dir_all(&directory);
	}
}
