use super::utility_types::MouseCursorIcon;

const DARK: CursorColors = CursorColors { fill: "black", outline: "white" };
const LIGHT: CursorColors = CursorColors { fill: "white", outline: "black" };

/// How each interface shows a cursor.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CursorAppearance {
	/// Nothing if the cursor is one of the platform's.
	pub drawing: Option<CursorDrawing>,
	/// The CSS name of the platform's cursor, shown if there isn't a drawing or it can't be.
	#[serde(rename = "platformCursor")]
	pub platform_cursor: &'static str,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct CursorDrawing {
	pub svg: String,
	/// The drawing in the style of a Mac's own cursors, where that's another one.
	#[serde(rename = "svgMac")]
	pub svg_mac: Option<String>,
	/// The width and height of the drawing.
	pub size: u32,
	/// The place in the drawing that points.
	pub hotspot: (u32, u32),
}

impl MouseCursorIcon {
	pub fn appearance(&self) -> CursorAppearance {
		CursorAppearance {
			drawing: self.drawing(),
			platform_cursor: self.platform_cursor(),
		}
	}

	/// Sends the web how to show the cursor, which is all it needs of it.
	pub(super) fn serialize_appearance<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		serde::Serialize::serialize(&self.appearance(), serializer)
	}

	fn platform_cursor(&self) -> &'static str {
		match self {
			Self::None => "none",
			Self::ZoomIn => "zoom-in",
			Self::ZoomOut => "zoom-out",
			Self::Grabbing => "grabbing",
			Self::Text => "text",
			Self::Rotate { .. } => "alias",
			Self::Resize { degrees } | Self::Shear { degrees } => ["ew-resize", "nwse-resize", "ns-resize", "nesw-resize"][(f64::from(*degrees) / 45.).round() as usize % 4],
			Self::Crosshair => "crosshair",
			Self::Default | Self::SelectLayers | Self::Move => "default",
		}
	}

	/// Dark for the Select tool, and in the platform's style for the transform cage.
	fn drawing(&self) -> Option<CursorDrawing> {
		let is_dark = matches!(self, Self::SelectLayers | Self::Move);
		let is_for_cage = matches!(self, Self::Resize { .. } | Self::Shear { .. } | Self::Rotate { .. });

		let (content, size, hotspot) = self.draw(if is_dark { DARK } else { LIGHT })?;
		let svg = |content: String| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" width="{size}" height="{size}">{content}</svg>"#);
		let dark_for_cage = if is_for_cage { self.draw(DARK) } else { None };

		Some(CursorDrawing {
			svg: svg(content),
			svg_mac: dark_for_cage.map(|(content, ..)| svg(content)),
			size,
			hotspot,
		})
	}

	/// The inside of the SVG with its size and hotspot.
	fn draw(&self, colors: CursorColors) -> Option<(String, u32, (u32, u32))> {
		let turned = |arrows: &str, degrees: i32| Some((format!(r#"<path d="{arrows}" transform="rotate({degrees} 12 12)" {} />"#, colors.outlined()), 28, (12, 12)));

		match self {
			Self::Default | Self::None | Self::ZoomIn | Self::ZoomOut | Self::Grabbing | Self::Crosshair | Self::Text => None,
			// The pointer's hotspot is at its tip
			Self::SelectLayers => Some((colors.pointer(""), 28, (2, 2))),
			Self::Move => Some((colors.pointer(&colors.four_way_arrow()), 32, (2, 2))),
			// A double arrow, and a pair of half arrows sliding past each other, both drawn pointing right
			Self::Resize { degrees } => turned("M2 12L6.5 9.2V11H17.5V9.2L22 12L17.5 14.8V13H6.5V14.8Z", *degrees),
			Self::Shear { degrees } => turned("M3 10V8H15.5V5.2L21 10ZM21 14V16H8.5V18.8L3 14Z", *degrees),
			// A curved double arrow, drawn facing up and turned to face out through the handle it turns the cage by
			Self::Rotate { degrees } => turned(
				"M2.65 10.6L4.21 11.5A9 9 0 0 1 19.79 11.5L21.35 10.6L21.18 15.9L16.5 13.4L18.06 12.5A7 7 0 0 0 5.94 12.5L7.5 13.4L2.82 15.9Z",
				*degrees + 90,
			),
		}
	}
}

#[derive(Clone, Copy)]
struct CursorColors {
	fill: &'static str,
	outline: &'static str,
}

impl CursorColors {
	fn outlined(self) -> String {
		let Self { fill, outline } = self;
		format!(r#"fill="{fill}" stroke="{outline}" stroke-width="2" stroke-linejoin="round" paint-order="stroke""#)
	}

	/// The tool icons' pointer, with what it acts on beneath.
	fn pointer(self, beneath: &str) -> String {
		format!(r#"<path d="M2 2V19L7 14H14Z" {} />{beneath}"#, self.outlined())
	}

	/// Its notches are filled in by a diamond behind it.
	fn four_way_arrow(self) -> String {
		let Self { fill, outline } = self;
		let arrows = "M13 15L16 18H14V21H17V19L20 22L17 25V23H14V26H16L13 29L10 26H12V23H9V25L6 22L9 19V21H12V18H10Z";
		format!(r#"<path d="M13 15L20 22L13 29L6 22Z" fill="{outline}" stroke="{outline}" stroke-width="2" stroke-linejoin="round" /><path d="{arrows}" fill="{fill}" />"#)
	}
}
