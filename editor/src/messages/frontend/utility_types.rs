use std::path::PathBuf;

use crate::messages::layout::utility_types::widget_prelude::GradientSample;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::utility_types::WorkspacePanelLayout;
use crate::messages::prelude::*;
use glam::DVec2;

#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DocumentInfo {
	pub id: DocumentId,
	pub name: String,
	#[serde(default)]
	pub path: Option<PathBuf>,
	pub is_saved: bool,
	/// `None` when not shared.
	#[serde(default)]
	pub session: Option<SessionStatus>,
	/// The session the document is in or joining, so opening its link again selects it.
	#[serde(default)]
	pub session_token: Option<String>,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SessionStatus {
	Connected,
	/// The transport is down or the document isn't mounted. It reconnects on mount.
	Disconnected,
}

/// How far a document joining a session got, shown over its canvas until the host's state is rendered.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum JoinStage {
	Connecting,
	/// Another window of the same browser holds the document and is sending it.
	ConnectingToWindow,
	/// The host's state is arriving. Larger integers than `u32` reach the frontend as BigInts.
	Receiving {
		received: u32,
		total: u32,
	},
	Building,
	/// The session runs an older build and was offered to reload.
	AwaitingUpdate,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct JoiningDocument {
	pub document_id: DocumentId,
	pub stage: JoinStage,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PersistedState {
	pub documents: Vec<DocumentInfo>,
	pub current_document: Option<DocumentId>,
	#[serde(default)]
	pub workspace_layout: Option<WorkspacePanelLayout>,
	/// The document being opened, written before any of it is read. Still being here at the next launch means opening it crashed the editor.
	#[serde(default)]
	pub opening_document: Option<DocumentId>,
	/// Documents that crashed the editor when opened, which stay closed until the user tries one again.
	#[serde(default)]
	pub crashed_documents: Vec<DocumentId>,
	/// What the previous session's crash printed, filled in as the state is read.
	#[serde(default, skip_serializing)]
	pub crash_log: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum MouseCursorIcon {
	#[default]
	Default,
	None,
	ZoomIn,
	ZoomOut,
	Grabbing,
	Crosshair,
	Text,
	Move,
	/// Resizing both ways along a direction in the viewport, as degrees clockwise from pointing right, below 180.
	Resize {
		degrees: i32,
	},
	/// Shearing by sliding an edge both ways along its direction in the viewport, as degrees clockwise from pointing right, below 180.
	Shear {
		degrees: i32,
	},
	/// Turning the transform cage, facing out from its center through the handle it turns by, as degrees clockwise from pointing right in the viewport.
	Rotate {
		degrees: i32,
	},
	/// Selecting layers, with nothing in particular to act on under the pointer.
	SelectLayers,
	/// Sampling the paint under the pointer, with its colors along the tube from the tip, or none to show the tube white.
	Eyedropper {
		samples: Vec<GradientSample>,
	},
}

impl MouseCursorIcon {
	/// The cursor for resizing along the direction in the viewport.
	pub fn resize_along(direction: DVec2) -> Self {
		Self::Resize { degrees: axis_degrees(direction) }
	}

	/// The cursor for shearing an edge that runs in the direction in the viewport.
	pub fn shear_along(direction: DVec2) -> Self {
		Self::Shear { degrees: axis_degrees(direction) }
	}
}

/// The angle of the line through the direction, to a whole degree from 0 up to 180, since a cursor pointing both ways looks the same turned halfway around.
fn axis_degrees(direction: DVec2) -> i32 {
	(direction.y.atan2(direction.x).to_degrees().round() as i32).rem_euclid(180)
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum RenderStatus {
	#[default]
	Rendering,
	Error,
	Panic,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FileType {
	#[default]
	Png,
	Jpg,
	Webp,
	Tiff,
	Bmp,
	Tga,
	Ico,
	Svg,
	Pdf,
}

impl FileType {
	pub fn extension(self) -> &'static str {
		match self {
			FileType::Png => "png",
			FileType::Jpg => "jpg",
			FileType::Webp => "webp",
			FileType::Tiff => "tiff",
			FileType::Bmp => "bmp",
			FileType::Tga => "tga",
			FileType::Ico => "ico",
			FileType::Svg => "svg",
			FileType::Pdf => "pdf",
		}
	}

	/// Whether the file holds vector content rather than an image of the export's area.
	pub fn is_vector(self) -> bool {
		matches!(self, FileType::Svg | FileType::Pdf)
	}

	pub fn file_filter(self) -> FileFilter {
		let name = match self {
			FileType::Png => "PNG Image",
			FileType::Jpg => "JPEG Image",
			FileType::Webp => "WEBP Image",
			FileType::Tiff => "TIFF Image",
			FileType::Bmp => "BMP Image",
			FileType::Tga => "TGA Image",
			FileType::Ico => "ICO Image",
			FileType::Svg => "SVG Image",
			FileType::Pdf => "PDF Document",
		};
		FileFilter {
			name: name.into(),
			extensions: vec![self.extension().into()],
			mime_types: Vec::new(),
		}
	}

	/// Encodes 8-bit RGBA pixels with straight alpha as a file of this raster type.
	pub fn encode(self, width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>, String> {
		use image::buffer::ConvertBuffer;
		use image::{ImageFormat, RgbImage, RgbaImage};

		let Some(mut image) = RgbaImage::from_raw(width, height, rgba) else {
			return Err("Failed to create image buffer for export".to_string());
		};

		let format = match self {
			FileType::Png => ImageFormat::Png,
			FileType::Jpg => ImageFormat::Jpeg,
			FileType::Webp => ImageFormat::WebP,
			FileType::Tiff => ImageFormat::Tiff,
			FileType::Bmp => ImageFormat::Bmp,
			FileType::Tga => ImageFormat::Tga,
			FileType::Ico => ImageFormat::Ico,
			FileType::Svg | FileType::Pdf => return Err(format!("{} cannot be exported from an image buffer", self.extension().to_uppercase())),
		};
		if self == FileType::Ico && (width > 256 || height > 256) {
			return Err("An ICO image can be at most 256 pixels wide and tall. Lower the scale factor or choose a smaller export area.".to_string());
		}

		let mut encoded = Vec::new();
		let mut cursor = std::io::Cursor::new(&mut encoded);

		let result = if self == FileType::Jpg {
			// Composite onto a white background since JPG doesn't support transparency
			for pixel in image.pixels_mut() {
				let [r, g, b, a] = pixel.0;
				let alpha = a as f32 / 255.;
				let blend = |channel: u8| (channel as f32 * alpha + 255. * (1. - alpha)).round() as u8;
				*pixel = image::Rgba([blend(r), blend(g), blend(b), 255]);
			}

			let image: RgbImage = image.convert();
			image.write_to(&mut cursor, format)
		} else if self == FileType::Tga {
			// Left uncompressed because the image crate's compressed runs continue from one row into the next, which many readers reject
			image.write_with_encoder(image::codecs::tga::TgaEncoder::new(&mut cursor).disable_rle())
		} else {
			image.write_to(&mut cursor, format)
		};
		result.map_err(|error| format!("Failed to encode {self:?}: {error}"))?;

		Ok(encoded)
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ExportBounds {
	#[default]
	AllArtwork,
	Selection,
	/// Each artboard as its own page, for a file type that holds pages.
	AllArtboards,
	Artboard(LayerNodeIdentifier),
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify), tsify(large_number_types_as_bigints))]
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct EyedropperPreviewImage {
	pub data: serde_bytes::ByteBuf,
	pub width: u32,
	pub height: u32,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct FileFilter {
	pub name: String,
	pub extensions: Vec<String>,
	#[serde(rename = "mimeTypes")]
	pub mime_types: Vec<String>,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, Default, Eq, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct FileDialogOptions {
	pub filters: Vec<FileFilter>,
	pub multiple: bool,
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphene_std::raster::PixelGrid;

	#[test]
	fn every_raster_file_type_encodes_an_image_that_reads_back() {
		// Opaque red, then fully transparent
		let pixels = vec![255, 0, 0, 255, 0, 0, 0, 0];

		for file_type in [FileType::Png, FileType::Jpg, FileType::Webp, FileType::Tiff, FileType::Bmp, FileType::Tga, FileType::Ico] {
			let encoded = file_type.encode(2, 1, pixels.clone()).unwrap_or_else(|error| panic!("{file_type:?}: {error}"));
			let decoded = PixelGrid::from_encoded(&encoded).unwrap_or_else(|error| panic!("{file_type:?} should read back: {error}"));
			assert_eq!((decoded.width, decoded.height), (2, 1), "{file_type:?}");

			// Only JPG lacks transparency, so it lands on white
			let transparent = decoded.to_flat_u8().0[4..8].to_vec();
			if file_type == FileType::Jpg {
				assert!(transparent.iter().all(|&channel| channel > 250), "{transparent:?}");
			} else {
				assert_eq!(transparent[3], 0, "{file_type:?}");
			}
		}
	}

	#[test]
	fn tga_is_written_uncompressed() {
		// One color throughout, which a compressing encoder would write as a single run across the row break
		let encoded = FileType::Tga.encode(2, 2, [255, 0, 0, 255].repeat(4)).unwrap();

		// The header's third byte is the image type: 2 for uncompressed true-color, 10 for its compressed form
		assert_eq!(encoded[2], 2);
	}

	#[test]
	fn file_types_that_cannot_hold_the_image_say_so() {
		assert!(FileType::Svg.encode(1, 1, vec![0; 4]).is_err());
		assert!(FileType::Pdf.encode(1, 1, vec![0; 4]).is_err());
		assert!(FileType::Png.encode(2, 2, vec![0; 4]).is_err());

		let too_large = FileType::Ico.encode(257, 1, vec![0; 257 * 4]).unwrap_err();
		assert!(too_large.contains("256 pixels"), "{too_large}");
		assert!(FileType::Ico.encode(256, 1, vec![0; 256 * 4]).is_ok());
	}
}
