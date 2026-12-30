use crate::messages::frontend::utility_types::FileFilter;

/// Returns `None` if the name has no safe filename characters left or matches a Windows reserved device name, so callers need a name to fall back to.
pub fn sanitize_filename_stem(name: &str) -> Option<String> {
	let replaced: String = name
		.chars()
		.map(|c| {
			if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
				'_'
			} else {
				c
			}
		})
		.collect();

	// Trim dots to avoid `.` / `..` resolving against the parent directory, and to dodge Windows' trailing-dot/space quirks
	let trimmed = replaced.trim().trim_matches('.').trim();
	if trimmed.is_empty() {
		return None;
	}

	// Windows rejects these regardless of extension; superscript digits are normalized equivalently by some path APIs
	let first_segment = trimmed.split('.').next().unwrap_or("").to_ascii_uppercase();
	if matches!(
		first_segment.as_str(),
		"CON"
			| "PRN"
			| "AUX"
			| "NUL"
			| "COM1"
			| "COM2"
			| "COM3"
			| "COM4"
			| "COM5"
			| "COM6"
			| "COM7"
			| "COM8"
			| "COM9"
			| "COM¹"
			| "COM²"
			| "COM³"
			| "LPT1"
			| "LPT2"
			| "LPT3"
			| "LPT4"
			| "LPT5"
			| "LPT6"
			| "LPT7"
			| "LPT8"
			| "LPT9"
			| "LPT¹"
			| "LPT²"
			| "LPT³"
	) {
		return None;
	}

	Some(trimmed.to_string())
}

pub fn zip_file_filter() -> FileFilter {
	FileFilter {
		name: "Zip Archive".into(),
		extensions: vec!["zip".into()],
		mime_types: Vec::new(),
	}
}

/// Bundles the named files into an uncompressed zip archive, letting go of each once it's copied in.
pub fn zip_file(files: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, String> {
	use std::io::{Cursor, Write};
	use zip::write::{SimpleFileOptions, ZipWriter};

	// Room for each file with the two headers naming it, so a large archive isn't copied to grow
	let capacity = files.iter().map(|(filename, content)| content.len() + 2 * filename.len() + 128).sum();
	let mut archive = Vec::<u8>::new();
	archive.try_reserve_exact(capacity).map_err(|e| format!("reserve: {e}"))?;

	let mut buffer = Cursor::new(archive);
	let mut writer = ZipWriter::new(&mut buffer);
	let options: SimpleFileOptions = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).unix_permissions(0o644);

	for (filename, content) in files {
		writer.start_file(filename, options).map_err(|e| format!("start_file: {e}"))?;
		writer.write_all(&content).map_err(|e| format!("write_all: {e}"))?;
	}

	writer.finish().map_err(|e| format!("finish: {e}"))?;
	Ok(buffer.into_inner())
}
