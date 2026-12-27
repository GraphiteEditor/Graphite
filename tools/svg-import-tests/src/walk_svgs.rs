use std::path::{Path, PathBuf};

pub struct LoadedSvg {
	pub relative_path: String,
	pub content: String,
}

impl LoadedSvg {
	pub fn new(path: impl AsRef<Path>, base: impl AsRef<Path>) -> std::io::Result<Self> {
		let path = path.as_ref();
		let content = std::fs::read_to_string(&path)?;
		let relative_path = base.as_ref().parent().and_then(|parent| path.strip_prefix(&parent).ok()).unwrap_or(&path);
		let relative_path = relative_path.to_string_lossy().to_string();
		return Ok(Self { relative_path, content });
	}
}

pub struct WalkSvgsIter {
	base: PathBuf,
	stack: Vec<std::fs::ReadDir>,
}

impl WalkSvgsIter {
	pub fn new(path: impl AsRef<Path>) -> std::io::Result<Self> {
		let base = path.as_ref().to_path_buf();
		let stack = vec![std::fs::read_dir(path)?];
		Ok(Self { base, stack })
	}
}

impl Iterator for WalkSvgsIter {
	type Item = std::io::Result<LoadedSvg>;
	fn next(&mut self) -> Option<Self::Item> {
		while let Some(directory) = self.stack.last_mut() {
			let entry = match directory.next() {
				Some(Ok(entry)) => entry,
				Some(Err(error)) => return Some(Err(error)),
				None => {
					self.stack.pop();
					continue;
				}
			};
			let metadata = match entry.metadata() {
				Ok(entry) => entry,
				Err(error) => return Some(Err(error)),
			};
			if metadata.is_symlink() {
				continue;
			}
			let path = entry.path();
			if metadata.is_file() && path.extension().and_then(|s| s.to_str()).is_some_and(|extension| extension.eq_ignore_ascii_case("svg")) {
				return Some(LoadedSvg::new(&path, &self.base));
			}
			if metadata.is_dir() {
				match std::fs::read_dir(path) {
					Ok(entry) => self.stack.push(entry),
					Err(error) => return Some(Err(error)),
				}
			}
		}
		None
	}
}
