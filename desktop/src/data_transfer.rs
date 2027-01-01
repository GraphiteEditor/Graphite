use graphite_desktop_ui_egui::DropTarget;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use winit::data_transfer::{DataTransferId, DataTransferSend, DataTransferSendBuilder, SendData, TypeHint, TypedData};
use winit::error::FetchError;
use winit::event_loop::{ActiveEventLoop, AsyncRequestSerial};

use crate::wrapper::messages::{DataTransfer, DataTransferItem, DataType, DesktopWrapperMessage, DroppedFile, FileFilter, IngestAction, LayoutTarget, RawData, TransferData, WidgetId};

/// Where transferred data goes once it's read.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum TransferTarget {
	Ingest(IngestAction),
	/// A widget that takes a dropped file.
	Widget {
		layout_target: LayoutTarget,
		widget_id: WidgetId,
	},
}

impl From<DropTarget> for TransferTarget {
	fn from(target: DropTarget) -> Self {
		match target {
			DropTarget::Ingest(action) => Self::Ingest(action),
			DropTarget::Widget { layout_target, widget_id } => Self::Widget { layout_target, widget_id },
		}
	}
}

impl TransferTarget {
	pub(crate) fn receive(self, content: DataTransfer) -> Option<DesktopWrapperMessage> {
		match self {
			Self::Ingest(action) => Some(DesktopWrapperMessage::Ingest { content, action }),
			Self::Widget { layout_target, widget_id } => first_file(content).map(|file| DesktopWrapperMessage::DropOnWidget { layout_target, widget_id, file }),
		}
	}
}

fn first_file(content: DataTransfer) -> Option<DroppedFile> {
	let item = content.0.into_iter().find(|item| !matches!(item.data, TransferData::Text(_) | TransferData::ApplicationData(_)))?;
	let name = item.path.as_deref().and_then(|path| path.file_name());

	Some(DroppedFile {
		name: name.map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
		mime_type: String::new(),
		data: item.data.into_bytes(),
	})
}

fn type_hint(data_type: DataType) -> Option<TypeHint> {
	match data_type {
		DataType::Text => Some(TypeHint::Plaintext),
		DataType::Svg | DataType::Raster(_) => Some(TypeHint::Image {
			extension_hint: Some(data_type.extensions().first().copied()?),
		}),
		_ => None,
	}
}

fn data_type(hint: TypeHint) -> Option<DataType> {
	match hint {
		TypeHint::Plaintext => Some(DataType::Text),
		TypeHint::Image { extension_hint: Some(extension) } => match DataType::from_extension(extension) {
			data_type @ (DataType::Svg | DataType::Raster(_)) => Some(data_type),
			_ => None,
		},
		_ => None,
	}
}

pub(crate) fn send(content: DataTransfer) -> Box<dyn DataTransferSend> {
	let mut builder = DataTransferSendBuilder::new(());
	for item in content.0 {
		let Some((data_type, data)) = item.into_raw() else { continue };
		let Some(hint) = type_hint(data_type) else { continue };
		let data = match (hint, data) {
			(TypeHint::Plaintext, RawData::Text(text)) => SendData::String(text),
			(TypeHint::Plaintext, RawData::Bytes(_)) => continue,
			(_, data) => SendData::Bytes(data.into_bytes()),
		};
		builder.add_type(hint, move |_, _| Some(data.clone()));
	}
	builder.build()
}

/// The choices of file type in a dialog that opens files, which begins with the first: everything that's supported, then each type on its own, then any file.
pub(crate) fn selectable_file_types(mut filters: Vec<FileFilter>) -> Vec<FileFilter> {
	if filters.len() > 1 {
		let all_supported = FileFilter {
			name: "All Supported Types".into(),
			extensions: filters.iter().flat_map(|filter| filter.extensions.clone()).collect(),
			mime_types: filters.iter().flat_map(|filter| filter.mime_types.clone()).collect(),
		};
		filters.insert(0, all_supported);
	}

	// Mac dialogs have no such choice, and would take this as one more extension
	if !filters.is_empty() && !cfg!(target_os = "macos") {
		filters.push(FileFilter {
			name: "All Files".into(),
			extensions: vec!["*".into()],
			mime_types: Vec::new(),
		});
	}
	filters
}

pub(crate) fn read_files(paths: impl IntoIterator<Item = PathBuf>) -> Vec<DataTransferItem> {
	paths
		.into_iter()
		.filter_map(|path| match fs::read(&path) {
			Ok(data) => Some(DataTransferItem::from_file(path, None, data)),
			Err(e) => {
				tracing::error!("Failed to read file {}: {e}", path.display());
				None
			}
		})
		.collect()
}

pub(crate) fn rename_without_replacing(path: &Path, new_path: &Path) -> io::Result<()> {
	if fs::symlink_metadata(new_path).is_ok() {
		return Err(io::ErrorKind::AlreadyExists.into());
	}
	fs::rename(path, new_path)
}

#[derive(Default)]
pub(crate) struct TransferReads(Vec<TransferRead>);

struct TransferRead {
	target: TransferTarget,
	fetches: Vec<(AsyncRequestSerial, TypeHint)>,
	items: Vec<DataTransferItem>,
}

impl TransferReads {
	pub(crate) fn start(&mut self, event_loop: &dyn ActiveEventLoop, id: DataTransferId, target: TransferTarget) -> Result<(), FetchError> {
		let mut hints = Vec::new();
		for hint in event_loop.data_transfer(id)?.available_types().iter().filter_map(|transfer_type| transfer_type.hint()) {
			let readable = match target {
				TransferTarget::Ingest(IngestAction::PasteText) => hint == TypeHint::Plaintext,
				_ => hint == TypeHint::UriList || data_type(hint).is_some(),
			};
			if readable && !hints.contains(&hint) {
				hints.push(hint);
			}
		}

		let mut fetches = Vec::new();
		for hint in hints {
			fetches.push((event_loop.fetch_data_transfer(id, &hint)?, hint));
		}

		if !fetches.is_empty() {
			self.0.push(TransferRead { target, fetches, items: Vec::new() });
		}
		Ok(())
	}

	pub(crate) fn receive(&mut self, serial: AsyncRequestSerial, value: &dyn TypedData) -> Option<(DataTransfer, TransferTarget)> {
		let (index, fetch) = self
			.0
			.iter()
			.enumerate()
			.find_map(|(index, read)| Some((index, read.fetches.iter().position(|(fetch, _)| *fetch == serial)?)))?;
		let read = &mut self.0[index];
		let hint = read.fetches[fetch].1;

		let received = match hint {
			TypeHint::UriList => value.try_as_uris().map(|uris| {
				let paths = uris.iter().filter_map(|uri| url::Url::parse(uri).ok()?.to_file_path().ok());
				read.items.extend(read_files(paths));
			}),
			// Taken literally, even if it reads as the editor's own data
			TypeHint::Plaintext if matches!(read.target, TransferTarget::Ingest(IngestAction::PasteText)) => value.try_as_string().map(|text| {
				read.items.push(DataTransferItem {
					data: TransferData::Text(text),
					path: None,
				})
			}),
			TypeHint::Plaintext => value.try_as_string().map(|text| read.items.extend(DataTransferItem::from_raw(DataType::Text, RawData::Text(text)))),
			_ => value
				.try_as_bytes()
				.map(|bytes| read.items.extend(data_type(hint).and_then(|data_type| DataTransferItem::from_raw(data_type, RawData::Bytes(bytes))))),
		};
		match received {
			Err(e) if e.kind() == io::ErrorKind::WouldBlock => return None,
			Err(e) => tracing::error!("Failed to read transferred data: {e}"),
			Ok(()) => {}
		}
		read.fetches.remove(fetch);
		if !read.fetches.is_empty() {
			return None;
		}

		let read = self.0.remove(index);
		Some((DataTransfer(read.items), read.target))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn text(content: &str) -> DataTransferItem {
		DataTransferItem {
			data: TransferData::Text(content.into()),
			path: None,
		}
	}

	fn file(path: &str) -> DataTransferItem {
		DataTransferItem::from_file(path.into(), None, path.into())
	}

	#[test]
	fn a_widget_takes_only_the_first_of_the_dropped_files() {
		let content = DataTransfer(vec![text("first.cube"), file("folder/first.cube"), file("folder/second.cube")]);
		let expected = DroppedFile {
			name: "first.cube".into(),
			mime_type: String::new(),
			data: "folder/first.cube".into(),
		};
		assert_eq!(first_file(content), Some(expected));
	}

	#[test]
	fn a_widget_takes_nothing_from_dropped_text() {
		assert_eq!(first_file(DataTransfer(vec![text("words")])), None);
	}

	#[test]
	fn renaming_a_file_never_replaces_another() {
		let folder = std::env::temp_dir().join(format!("graphite-rename-{}", std::process::id()));
		fs::create_dir_all(&folder).unwrap();
		let (old, new) = (folder.join("drawing.graphite"), folder.join("drawing.gsd"));

		fs::write(&old, "old").unwrap();
		fs::write(&new, "new").unwrap();
		assert!(rename_without_replacing(&old, &new).is_err());
		assert_eq!((fs::read(&old).unwrap(), fs::read(&new).unwrap()), (b"old".to_vec(), b"new".to_vec()));

		fs::remove_file(&new).unwrap();
		rename_without_replacing(&old, &new).unwrap();
		assert!(!old.exists() && fs::read(&new).unwrap() == b"old");

		fs::remove_dir_all(&folder).unwrap();
	}

	#[test]
	fn a_dialog_for_several_types_begins_with_all_of_them() {
		let filter = |name: &str, extensions: &[&str]| FileFilter {
			name: name.into(),
			extensions: extensions.iter().map(|extension| extension.to_string()).collect(),
			mime_types: Vec::new(),
		};
		let (documents, images) = (filter("Graphite Document", &["graphite"]), filter("Image", &["svg", "png"]));

		let all_supported = filter("All Supported Types", &["graphite", "svg", "png"]);
		let choices = selectable_file_types(vec![documents.clone(), images.clone()]);
		assert_eq!(choices[..3], [all_supported, documents, images.clone()]);
		assert_eq!(selectable_file_types(vec![images.clone()])[0], images, "already everything");
		assert!(selectable_file_types(Vec::new()).is_empty());
	}
}
