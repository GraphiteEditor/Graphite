use crate::backends::memory::MemoryBackend;
use crate::{AnyContainer, Result};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DocumentKey(pub u64);

#[cfg(not(target_family = "wasm"))]
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
#[cfg(target_family = "wasm")]
pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + 'a>>;

pub trait DocumentStore: Send + Sync {
	/// The stored documents, leaving out any marked for removal.
	fn list(&self) -> StoreFuture<'_, Vec<DocumentKey>>;
	/// Opens the document's container, creating it if it doesn't exist.
	fn open(&self, key: DocumentKey) -> StoreFuture<'_, AnyContainer>;
	/// Opens the document's container only if it exists, for a reader that doesn't own the document.
	fn open_existing(&self, key: DocumentKey) -> StoreFuture<'_, Option<AnyContainer>>;
	/// Marks the document for removal, so storage left by a removal cut short is finished off rather than restored.
	fn begin_removal(&self, key: DocumentKey) -> StoreFuture<'_, ()>;
	/// Removes the document's storage, marking it first.
	fn remove(&self, key: DocumentKey) -> StoreFuture<'_, ()>;
	/// Documents marked for removal, with storage that may remain.
	fn list_removing(&self) -> StoreFuture<'_, Vec<DocumentKey>>;
}

fn directory_name(key: DocumentKey) -> String {
	format!("{:016x}", key.0)
}

fn parse_directory_name(name: &str) -> Option<DocumentKey> {
	(name.len() == 16 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
		.then(|| u64::from_str_radix(name, 16).ok().map(DocumentKey))
		.flatten()
}

/// A file beside a document's folder, written before the folder is removed. Keys are never reused, so a marked folder is never one to keep.
fn removal_marker_name(key: DocumentKey) -> String {
	format!("{}.removing", directory_name(key))
}

fn parse_removal_marker(name: &str) -> Option<DocumentKey> {
	parse_directory_name(name.strip_suffix(".removing")?)
}

#[derive(Default)]
pub struct MemoryStore {
	documents: Mutex<HashMap<DocumentKey, MemoryBackend>>,
}

impl DocumentStore for MemoryStore {
	fn list(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		let mut keys: Vec<_> = self.documents.lock().unwrap().keys().copied().collect();
		keys.sort();
		Box::pin(async move { Ok(keys) })
	}

	fn open(&self, key: DocumentKey) -> StoreFuture<'_, AnyContainer> {
		let backend = self.documents.lock().unwrap().entry(key).or_default().clone();
		Box::pin(async move { Ok(AnyContainer::Memory(backend)) })
	}

	fn open_existing(&self, key: DocumentKey) -> StoreFuture<'_, Option<AnyContainer>> {
		let backend = self.documents.lock().unwrap().get(&key).cloned();
		Box::pin(async move { Ok(backend.map(AnyContainer::Memory)) })
	}

	// Removal from memory can't be cut short
	fn begin_removal(&self, _key: DocumentKey) -> StoreFuture<'_, ()> {
		Box::pin(async { Ok(()) })
	}

	fn remove(&self, key: DocumentKey) -> StoreFuture<'_, ()> {
		self.documents.lock().unwrap().remove(&key);
		Box::pin(async { Ok(()) })
	}

	fn list_removing(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Box::pin(async { Ok(Vec::new()) })
	}
}

#[cfg(not(target_family = "wasm"))]
pub struct FolderStore {
	root: std::path::PathBuf,
}

#[cfg(not(target_family = "wasm"))]
impl FolderStore {
	pub fn new(root: impl Into<std::path::PathBuf>) -> Self {
		Self { root: root.into() }
	}

	/// The documents' folders, and the documents marked for removal.
	fn entries(&self) -> Result<(Vec<DocumentKey>, Vec<DocumentKey>)> {
		let entries = match std::fs::read_dir(&self.root) {
			Ok(entries) => entries,
			Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
			Err(error) => return Err(error.into()),
		};

		let (mut folders, mut removing) = (Vec::new(), Vec::new());
		for entry in entries.filter_map(|entry| entry.ok()) {
			let name = entry.file_name().to_string_lossy().into_owned();
			match entry.file_type() {
				Ok(file_type) if file_type.is_dir() => folders.extend(parse_directory_name(&name)),
				Ok(_) => removing.extend(parse_removal_marker(&name)),
				Err(_) => {}
			}
		}
		Ok((folders, removing))
	}
}

#[cfg(not(target_family = "wasm"))]
impl DocumentStore for FolderStore {
	fn list(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Box::pin(async {
			let (mut keys, removing) = self.entries()?;
			keys.retain(|key| !removing.contains(key));
			keys.sort();
			Ok(keys)
		})
	}

	fn open(&self, key: DocumentKey) -> StoreFuture<'_, AnyContainer> {
		Box::pin(async move {
			let backend = crate::backends::folder::FolderBackend::create(self.root.join(directory_name(key)))?;
			Ok(AnyContainer::Folder(backend))
		})
	}

	fn open_existing(&self, key: DocumentKey) -> StoreFuture<'_, Option<AnyContainer>> {
		Box::pin(async move {
			// A folder marked for removal is as good as gone
			if self.root.join(removal_marker_name(key)).exists() {
				return Ok(None);
			}
			// Opening, rather than creating, can't bring back a folder removed since it was listed
			let backend = crate::backends::folder::FolderBackend::open(self.root.join(directory_name(key))).ok();
			Ok(backend.map(AnyContainer::Folder))
		})
	}

	fn begin_removal(&self, key: DocumentKey) -> StoreFuture<'_, ()> {
		Box::pin(async move {
			if self.root.join(directory_name(key)).exists() {
				std::fs::write(self.root.join(removal_marker_name(key)), [])?;
			}
			Ok(())
		})
	}

	fn remove(&self, key: DocumentKey) -> StoreFuture<'_, ()> {
		Box::pin(async move {
			self.begin_removal(key).await?;

			let ignore_missing = |result: std::io::Result<()>| match result {
				Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
				_ => Ok(()),
			};
			ignore_missing(std::fs::remove_dir_all(self.root.join(directory_name(key))))?;
			ignore_missing(std::fs::remove_file(self.root.join(removal_marker_name(key))))?;
			Ok(())
		})
	}

	fn list_removing(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Box::pin(async { Ok(self.entries()?.1) })
	}
}

#[cfg(target_family = "wasm")]
pub struct OpfsStore {
	root: String,
}

#[cfg(target_family = "wasm")]
impl OpfsStore {
	pub fn new(root: impl Into<String>) -> Self {
		Self {
			root: root.into().trim_matches('/').to_string(),
		}
	}

	fn document_path(&self, key: DocumentKey) -> String {
		self.root_path(directory_name(key))
	}

	fn root_path(&self, name: String) -> String {
		if self.root.is_empty() { name } else { format!("{}/{name}", self.root) }
	}

	async fn removing(&self) -> Result<Vec<DocumentKey>> {
		let files = crate::backends::opfs::list_files(&self.root).await?;
		Ok(files.iter().filter_map(|path| parse_removal_marker(path.rsplit('/').next()?)).collect())
	}
}

#[cfg(target_family = "wasm")]
impl DocumentStore for OpfsStore {
	fn list(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Box::pin(async {
			let folders = crate::backends::opfs::list_directories(&self.root).await?;
			let mut keys: Vec<_> = folders.iter().filter_map(|path| parse_directory_name(path.rsplit('/').next()?)).collect();
			let removing = self.removing().await?;
			keys.retain(|key| !removing.contains(key));
			keys.sort();
			Ok(keys)
		})
	}

	fn open(&self, key: DocumentKey) -> StoreFuture<'_, AnyContainer> {
		Box::pin(async move {
			let backend = crate::backends::opfs::OpfsBackend::open(&self.document_path(key)).await?;
			Ok(AnyContainer::Opfs(backend))
		})
	}

	fn open_existing(&self, key: DocumentKey) -> StoreFuture<'_, Option<AnyContainer>> {
		Box::pin(async move {
			// A folder marked for removal is as good as gone
			if crate::backends::opfs::file_exists_at(&self.root_path(removal_marker_name(key))).await {
				return Ok(None);
			}
			let backend = crate::backends::opfs::OpfsBackend::open_existing(&self.document_path(key)).await?;
			Ok(backend.map(AnyContainer::Opfs))
		})
	}

	fn begin_removal(&self, key: DocumentKey) -> StoreFuture<'_, ()> {
		Box::pin(async move { crate::backends::opfs::write_file_at(&self.root_path(removal_marker_name(key)), &[]).await })
	}

	fn remove(&self, key: DocumentKey) -> StoreFuture<'_, ()> {
		Box::pin(async move {
			self.begin_removal(key).await?;
			crate::backends::opfs::remove_directory(&self.document_path(key)).await?;
			crate::backends::opfs::remove_file_at(&self.root_path(removal_marker_name(key))).await
		})
	}

	fn list_removing(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Box::pin(self.removing())
	}
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
	use super::*;
	use crate::AsyncContainer;

	#[test]
	fn a_removal_cut_short_is_hidden_until_finished() {
		let directory = tempfile::tempdir().unwrap();
		let store = FolderStore::new(directory.path());
		let (kept, removed) = (DocumentKey(1), DocumentKey(2));

		futures::executor::block_on(async {
			for key in [kept, removed] {
				store.open(key).await.unwrap().write("legacy.graphite", b"document").await.unwrap();
			}

			// Marked, but the tab went away before the folder was removed
			store.begin_removal(removed).await.unwrap();
			assert_eq!(store.list().await.unwrap(), [kept]);
			assert_eq!(store.list_removing().await.unwrap(), [removed]);
			assert!(store.open_existing(removed).await.unwrap().is_none(), "a marked document can't be opened");
			assert!(store.open_existing(kept).await.unwrap().is_some());
			assert!(store.open_existing(DocumentKey(3)).await.unwrap().is_none());
			assert!(!directory.path().join(directory_name(DocumentKey(3))).exists(), "checking for a document doesn't create it");

			for key in [removed, kept] {
				store.remove(key).await.unwrap();
			}
			assert!(store.list().await.unwrap().is_empty() && store.list_removing().await.unwrap().is_empty());
			assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0, "a finished removal leaves no marker");
		});
	}
}
