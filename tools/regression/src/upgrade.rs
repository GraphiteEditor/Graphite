//! Rewrites `.graphite` files through the migrations this build links.

use crate::corpus::DOCUMENT_EXTENSION;
use document_container::archive::ArchiveFormat;
use document_format::{ExportFormat, ExportOptions};
use std::error::Error;
use std::path::{Path, PathBuf};

/// `paths`, with each directory replaced by the `.graphite` files directly in it.
pub(crate) fn expand(paths: &[PathBuf]) -> Result<Vec<PathBuf>, Box<dyn Error>> {
	let mut documents = Vec::new();
	for path in paths {
		if !path.is_dir() {
			documents.push(path.clone());
			continue;
		}

		let mut found: Vec<PathBuf> = std::fs::read_dir(path)?
			.filter_map(Result::ok)
			.map(|entry| entry.path())
			.filter(|path| path.extension().is_some_and(|extension| extension == DOCUMENT_EXTENSION))
			.collect();
		found.sort();
		documents.extend(found);
	}
	Ok(documents)
}

/// Open `path`, which migrates it, and save it back as a state-only archive in its own format if it needed migrating. Returns whether it did.
///
/// An archive's bytes aren't stable across a reopen, so the file is only rewritten when it changed. The embedded legacy `.graphite` is dropped, since it doesn't migrate and the editor would open it in place of the migrated state.
pub(crate) async fn upgrade(path: &Path) -> Result<bool, Box<dyn Error>> {
	let archive = std::fs::read(path)?;
	let gsd = document_loader::open_gsd(&archive).await?;
	if !gsd.migrated() {
		return Ok(false);
	}

	let options = ExportOptions {
		include_history: false,
		..Default::default()
	};
	let format = match ArchiveFormat::detect(&archive) {
		Some(ArchiveFormat::Zip) => ExportFormat::Zip,
		_ => ExportFormat::Xz,
	};
	let upgraded = gsd.export_to_bytes(format, options, &gsd, None).await?;
	std::fs::write(path, upgraded)?;
	Ok(true)
}
