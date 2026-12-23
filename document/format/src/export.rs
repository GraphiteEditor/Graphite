//! Export: walking the working copy through an archive codec, keeping payloads as-is.
//!
//! [`ExportFormat`] / [`ExportOptions`] are the public settings; the [`Gdd`] export methods drive a
//! [`ExportSink`] (folder / zip / xz) through the manifest → registry → history → resources sequence.

#[cfg(not(target_family = "wasm"))]
use std::path::Path;

use graphene_resource::{LoadResource, Resource, ResourceHash};

use crate::SessionState;
use crate::error::Error;
use crate::layout::Layout;
use crate::{Gdd, MANIFEST_CODEC, METADATA_CODEC, encode_facts, io, restore_cursor};
use document_graph_storage::{Session, Sorted};

/// Export wrapping. Payloads keep the working copy's recorded per-payload codecs (see
/// [`crate::manifest::PayloadCodecs`]); export does not re-encode.
#[derive(Copy, Clone, Debug)]
pub enum ExportFormat {
	/// Copy the working copy to a destination folder.
	Folder,
	/// Wrap as a `.gdd.zip` archive.
	#[cfg(feature = "zip")]
	Zip,
	/// Wrap as a `.gdd.tar.xz` archive (whole-archive xz via `lzma-rust2`).
	#[cfg(feature = "xz")]
	Xz,
}

#[derive(Copy, Clone, Debug)]
pub struct ExportOptions {
	/// Whether to include the registry snapshot. `false` produces a history-only export, useful
	/// for VCS workflows where the diffable `history.jsonl` is the interesting payload and the
	/// registry would rewrite whole-file on every retirement. Consumers replay history from an
	/// empty registry.
	pub include_registry: bool,
	/// Whether to include history + hot-log. `false` produces a flat snapshot (registry only),
	/// useful for sharing without revealing edit history and for cutting file size.
	pub include_history: bool,
	/// Materialize every non-`DataSource::Embedded` resource into `resources/<hash>` for portability.
	/// Does not mutate the in-memory `Gdd`.
	pub embed_all_resources: bool,
}

impl ExportOptions {
	/// Returns an error description if the combination is incoherent.
	pub fn validate(&self) -> Result<(), &'static str> {
		if !self.include_registry && !self.include_history {
			return Err("export must include at least one of: registry, history");
		}
		Ok(())
	}
}

impl Default for ExportOptions {
	fn default() -> Self {
		Self {
			include_registry: true,
			include_history: true,
			embed_all_resources: false,
		}
	}
}

impl<L: Layout> Gdd<L> {
	/// Stream the working copy to `dest` as a folder/zip/xz archive, keeping payload codecs as-is.
	/// Does not mutate `self` and does not buffer the export. Native-only (writes a filesystem path).
	///
	/// # Errors
	/// [`Error::InvalidExportOptions`] for incoherent options, [`Error::MissingResource`] if an
	/// embedded resource's bytes are absent from `byte_store`.
	#[cfg(not(target_family = "wasm"))]
	pub async fn export(&self, dest: &Path, format: ExportFormat, options: ExportOptions, byte_store: &dyn LoadResource, legacy_document: Option<&[u8]>) -> Result<(), Error> {
		options.validate().map_err(Error::InvalidExportOptions)?;

		match format {
			ExportFormat::Folder => {
				let mut folder = document_container::backends::folder::FolderBackend::create(dest)?;
				let mut sink = FolderSink { folder: &mut folder };
				self.stream_entries(options, byte_store, &mut sink).await?;
				if let Some(legacy) = legacy_document {
					sink.write_entry(self.layout.legacy_path(), legacy)?;
				}
			}
			#[cfg(feature = "zip")]
			ExportFormat::Zip => {
				let file = std::fs::File::create(dest).map_err(document_container::ContainerError::Io)?;
				self.export_archive::<document_container::archive::Zip, _>(file, options, byte_store, legacy_document).await?;
			}
			#[cfg(feature = "xz")]
			ExportFormat::Xz => {
				let file = std::fs::File::create(dest).map_err(document_container::ContainerError::Io)?;
				self.export_archive::<document_container::archive::Xz, _>(file, options, byte_store, legacy_document).await?;
			}
		}

		Ok(())
	}

	/// In-memory variant of [`export`](Self::export) returning the archive bytes. Available on every
	/// target (no `std::fs`) but buffers the whole archive. `legacy_document` is embedded verbatim at
	/// [`Layout::legacy_path`]. `ExportFormat::Folder` has no single-file form and is rejected.
	#[cfg(any(feature = "zip", feature = "xz"))]
	pub async fn export_to_bytes(&self, format: ExportFormat, options: ExportOptions, byte_store: &dyn LoadResource, legacy_document: Option<&[u8]>) -> Result<Vec<u8>, Error> {
		options.validate().map_err(Error::InvalidExportOptions)?;

		let cursor = std::io::Cursor::new(Vec::new());
		let buffer = match format {
			ExportFormat::Folder => return Err(Error::InvalidExportOptions("folder export has no single-file byte form")),
			#[cfg(feature = "zip")]
			ExportFormat::Zip => self.export_archive::<document_container::archive::Zip, _>(cursor, options, byte_store, legacy_document).await?,
			#[cfg(feature = "xz")]
			ExportFormat::Xz => self.export_archive::<document_container::archive::Xz, _>(cursor, options, byte_store, legacy_document).await?,
		};

		Ok(buffer.into_inner())
	}

	/// Stream entries into a fresh `A` archive over `output`, append the optional legacy blob, then
	/// finalize and hand back the inner sink. The shared body of both archive export paths.
	#[cfg(any(feature = "zip", feature = "xz"))]
	async fn export_archive<A, W>(&self, output: W, options: ExportOptions, byte_store: &dyn LoadResource, legacy_document: Option<&[u8]>) -> Result<W, Error>
	where
		A: document_container::archive::Archive,
		W: std::io::Write + std::io::Seek + Send,
		A::Writer<W>: ExportSink + document_container::archive::ArchiveWriter<Sink = W>,
	{
		use document_container::archive::ArchiveWriter;

		let mut writer = A::writer(output)?;
		self.stream_entries(options, byte_store, &mut writer).await?;
		if let Some(legacy) = legacy_document {
			ExportSink::write_entry(&mut writer, self.layout.legacy_path(), legacy)?;
		}
		Ok(writer.finish_into()?)
	}

	/// Drive a sink through manifest → session → registry → history → resources, one entry at a time,
	/// keeping each payload's recorded codec.
	async fn stream_entries(&self, options: ExportOptions, byte_store: &dyn LoadResource, sink: &mut dyn ExportSink) -> Result<(), Error> {
		use document_container::AsyncContainer;

		let codecs = self.manifest.codecs;
		sink.write_entry(&io::path_for(self.layout.manifest_basename(), MANIFEST_CODEC), &MANIFEST_CODEC.write_single(&self.manifest)?)?;

		let working_copy_hashes: std::collections::HashSet<ResourceHash> = self.resource_hashes().await?.into_iter().collect();

		// Resources to embed as bytes: every `Embedded` entry, plus link-only ones when
		// `embed_all_resources`. Bytes already in the working copy are written by the copy-through pass
		// below, so only the gap is loaded from the byte store here.
		let mut export_session = self.session.clone();
		let mut hashes_from_store: Vec<ResourceHash> = Vec::new();
		let mut links_to_promote: Vec<document_graph_storage::ResourceId> = Vec::new();
		for (id, entry) in &export_session.registry().resources {
			let Some(hash) = entry.hash else { continue };
			let embed = entry.has_embedded_source() || options.embed_all_resources;
			if !embed {
				continue;
			}
			if !entry.has_embedded_source() {
				links_to_promote.push(*id);
			}
			if !working_copy_hashes.contains(&hash) {
				hashes_from_store.push(hash);
			}
		}

		hashes_from_store.sort_unstable();
		hashes_from_store.dedup();
		links_to_promote.sort_unstable();

		// Fail fast if an embedded resource is missing, then promote link-only sources on the clone so
		// the exported registry and history stay consistent. The live `Gdd` is untouched.
		let mut embedded_bytes: Vec<(ResourceHash, Resource)> = Vec::new();
		for hash in hashes_from_store {
			let Some(resource) = byte_store.load(hash).await else {
				return Err(Error::MissingResource(hash));
			};
			embedded_bytes.push((hash, resource));
		}
		export_session.embed_resource_sources(links_to_promote)?;

		// If the export includes history, also embed every resource referenced by the history.
		if options.include_history {
			let current: std::collections::HashSet<ResourceHash> = export_session.registry().resources.values().filter_map(|entry| entry.hash).collect();
			for hash in export_session.all_referenced_resource_hashes() {
				if current.contains(&hash) || working_copy_hashes.contains(&hash) {
					continue;
				}
				if let Some(resource) = byte_store.load(hash).await {
					embedded_bytes.push((hash, resource));
				}
			}
		}

		// Carry the per-peer cursor + view settings so a `.gdd` reopened elsewhere restores the viewport.
		let mut session_state = self.exported_session_state(&export_session);

		// Without history, open rebuilds the whole document from the registry, tombstones gone, as a history of its own.
		// The copy holds that rebuilt document, so reopening and saving it again writes the same bytes. Rebuilding
		// restamps the registry and a reopen rebuilds from the restamped one, so the copy is built from that too.
		let flat = if options.include_history {
			None
		} else {
			let (peer, user) = (self.session.peer(), self.session.user());
			let restamped = Session::bootstrap_from_registry(peer, user, export_session.registry().without_tombstones())?.registry().clone();
			let mut flat = Session::bootstrap_from_registry(peer, user, restamped)?;
			restore_cursor(&mut flat, &session_state);
			session_state = self.exported_session_state(&flat);
			Some(flat)
		};

		sink.write_entry(&io::path_for(self.layout.session_basename(), codecs.session), &codecs.session.write_single(&Sorted(&session_state))?)?;
		// The facts name revs, so a copy without the history carries none.
		if options.include_history && !self.metadata.is_empty() {
			sink.write_entry(&io::path_for(self.layout.metadata_basename(), METADATA_CODEC), &encode_facts(self.metadata.facts())?)?;
		}

		if options.include_registry {
			// With history, the persisted snapshot is the retired registry and the hot log layers on top (mirrors `Session::load`).
			let snapshot = match &flat {
				Some(flat) => flat.registry(),
				None => export_session.retired_registry(),
			};
			sink.write_entry(&io::path_for(self.layout.registry_basename(), codecs.registry), &codecs.registry.write_single(&Sorted(snapshot))?)?;
		}

		if options.include_history {
			let mut buffer = Vec::new();
			for delta in export_session.history() {
				codecs.history.append(&mut buffer, delta)?;
			}
			if !buffer.is_empty() {
				sink.write_entry(&io::path_for(self.layout.history_basename(), codecs.history), &buffer)?;
			}

			// Carry the un-retired hot ops alongside history so a document exported mid-interaction (e.g. a save
			// during a tool drag) isn't shipped with its pending edits dropped. `open` replays them on top of
			// the retired snapshot, same as the working copy does.
			let mut hot_buffer = Vec::new();
			for hot_op in export_session.hot_log() {
				codecs.hot_log.append(&mut hot_buffer, hot_op)?;
			}
			if !hot_buffer.is_empty() {
				sink.write_entry(&io::path_for(self.layout.hot_log_basename(), codecs.hot_log), &hot_buffer)?;
			}
		}

		// Every resource and blob record in path order. The archive is the same wherever the bytes are stored.
		// `None` marks bytes the working copy already holds.
		let mut entries: std::collections::BTreeMap<String, Option<Resource>> = std::collections::BTreeMap::new();
		let directories = self.working.list_dirs("").await?;
		let has_directory = |directory: &str| directories.iter().any(|name| name == directory);
		if flat.is_none() && has_directory(self.layout.resources_dir()) {
			entries.extend(self.working.list(self.layout.resources_dir()).await?.into_iter().map(|path| (path, None)));
		}
		for (hash, resource) in embedded_bytes {
			entries.entry(self.layout.resource_path(&hash)).or_insert(Some(resource));
		}

		match &flat {
			Some(flat) => {
				let named = flat.registry().resources.values().filter_map(|entry| entry.hash);
				for hash in named.filter(|hash| working_copy_hashes.contains(hash)) {
					entries.insert(self.layout.resource_path(&hash), None);
				}
				for hash in flat.registry().blob_hashes() {
					let record = self.blobs.full_record(&hash).ok_or(Error::MissingResource(hash.into()))?;
					entries.insert(self.layout.blob_path(&hash), Some(Resource::new_unchecked(record, hash.into())));
				}
			}
			None => {
				if has_directory(self.layout.blobs_dir()) {
					entries.extend(self.working.list(self.layout.blobs_dir()).await?.into_iter().map(|path| (path, None)));
				}
				let unwritten_records = self.blobs.unwritten_records(export_session.all_blob_hashes());
				for (hash, record) in unwritten_records {
					entries.insert(self.layout.blob_path(&hash), Some(Resource::new_unchecked(record, hash.into())));
				}
			}
		}

		for (path, resource) in entries {
			if let Some(resource) = resource {
				sink.write_entry(&path, resource.as_ref())?;
				continue;
			}
			let holder = self.working.read(&path).await?;

			// Native `External` (mmap'd) holders copy CoW via a source path; others write bytes.
			#[cfg(not(target_family = "wasm"))]
			match holder.source_path() {
				Some(src_path) => sink.write_entry_from_path(&path, src_path)?,
				None => sink.write_entry(&path, holder.as_slice())?,
			}
			#[cfg(target_family = "wasm")]
			sink.write_entry(&path, holder.as_slice())?;
		}

		Ok(())
	}

	/// The cursor and view settings `session` would persist. A copy does not join the room on its own.
	fn exported_session_state(&self, session: &Session) -> SessionState {
		SessionState {
			peer_id: session.peer(),
			user_id: session.user(),
			head_rev: session.head_rev(),
			last_broadcast_rev: session.last_broadcast_rev(),
			redo_stack: session.redo_stack().to_vec(),
			next_node_counter: session.next_node_counter(),
			last_hot_sequence: session.last_hot_sequence(),
			retired_marks: session.retired_marks().clone(),
			clock_counter: session.clock_counter(),
			shared: false,
			view_settings: self.view_settings.clone(),
			network_view_settings: self.network_view_settings.clone(),
		}
	}
}

/// Sink an export streams entries into, so one async loop drives folder/zip/xz writes. Archive sinks
/// work on every target; the folder sink and `write_entry_from_path` are native-only. `Send` because
/// `stream_entries` holds `&mut dyn ExportSink` across `.await`s.
pub(crate) trait ExportSink: Send {
	fn write_entry(&mut self, path: &str, bytes: &[u8]) -> Result<(), Error>;

	/// Copy a file from disk into the sink. Default reads it into memory; the folder sink overrides to
	/// `fs::copy` (CoW). Native-only: only reachable for an `External` (mmap'd) holder.
	#[cfg(not(target_family = "wasm"))]
	fn write_entry_from_path(&mut self, path: &str, src: &std::path::Path) -> Result<(), Error> {
		let bytes = std::fs::read(src).map_err(document_container::ContainerError::Io)?;
		self.write_entry(path, &bytes)
	}
}

#[cfg(not(target_family = "wasm"))]
struct FolderSink<'a> {
	folder: &'a mut document_container::backends::folder::FolderBackend,
}

#[cfg(not(target_family = "wasm"))]
impl ExportSink for FolderSink<'_> {
	fn write_entry(&mut self, path: &str, bytes: &[u8]) -> Result<(), Error> {
		document_container::Container::write(self.folder, path, bytes)?;
		Ok(())
	}

	fn write_entry_from_path(&mut self, path: &str, src: &std::path::Path) -> Result<(), Error> {
		document_container::validate_path(path)?;
		let dest = self.folder.root().join(path);
		if let Some(parent) = dest.parent() {
			std::fs::create_dir_all(parent).map_err(document_container::ContainerError::Io)?;
		}
		std::fs::copy(src, &dest).map_err(document_container::ContainerError::Io)?;
		Ok(())
	}
}

#[cfg(feature = "zip")]
impl<W: std::io::Write + std::io::Seek + Send> ExportSink for document_container::archive::ZipWriter<W> {
	fn write_entry(&mut self, path: &str, bytes: &[u8]) -> Result<(), Error> {
		use document_container::archive::ArchiveWriter;
		ArchiveWriter::write_entry(self, path, bytes)?;
		Ok(())
	}
}

#[cfg(feature = "xz")]
impl<W: std::io::Write + std::io::Seek + Send> ExportSink for document_container::archive::XzWriter<W> {
	fn write_entry(&mut self, path: &str, bytes: &[u8]) -> Result<(), Error> {
		use document_container::archive::ArchiveWriter;
		ArchiveWriter::write_entry(self, path, bytes)?;
		Ok(())
	}
}
