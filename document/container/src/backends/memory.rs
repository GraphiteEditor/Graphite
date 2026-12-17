//! In-memory backend. Useful for tests and as the deserialize target for archive codecs.

use crate::{ByteHolder, Container, ContainerError, Result, directories_under, files_under, validate_path, validate_prefix};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub struct MemoryBackend {
	files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

impl MemoryBackend {
	pub fn new() -> Self {
		Self::default()
	}
}

impl Container for MemoryBackend {
	fn read(&self, path: &str) -> Result<ByteHolder> {
		validate_path(path)?;
		self.files
			.lock()
			.unwrap()
			.get(path)
			.map(|bytes| ByteHolder::Owned(bytes.clone()))
			.ok_or_else(|| ContainerError::NotFound(path.to_string()))
	}

	fn write(&self, path: &str, bytes: &[u8]) -> Result<()> {
		validate_path(path)?;
		self.files.lock().unwrap().insert(path.to_string(), bytes.to_vec());
		Ok(())
	}

	fn append(&self, path: &str, bytes: &[u8]) -> Result<()> {
		validate_path(path)?;
		self.files.lock().unwrap().entry(path.to_string()).or_default().extend_from_slice(bytes);
		Ok(())
	}

	fn list(&self, prefix: &str) -> Result<Vec<String>> {
		validate_prefix(prefix)?;
		let files = self.files.lock().unwrap();
		// A prefix that is itself a stored key names a file, not a directory.
		if files.contains_key(prefix) {
			return Err(ContainerError::NotADirectory(prefix.to_string()));
		}

		Ok(files_under(files.keys(), prefix))
	}

	fn list_dirs(&self, prefix: &str) -> Result<Vec<String>> {
		validate_prefix(prefix)?;
		let files = self.files.lock().unwrap();
		if files.contains_key(prefix) {
			return Err(ContainerError::NotADirectory(prefix.to_string()));
		}

		Ok(directories_under(files.keys(), prefix))
	}

	fn exists(&self, path: &str) -> bool {
		validate_path(path).is_ok() && self.files.lock().unwrap().contains_key(path)
	}

	fn remove(&self, path: &str) -> Result<()> {
		validate_path(path)?;
		// Idempotent: removing a missing path is not an error.
		self.files.lock().unwrap().remove(path);
		Ok(())
	}
}
