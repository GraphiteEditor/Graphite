use super::utility_types::MouseCursorIcon;
use crate::messages::layout::utility_types::widget_prelude::GradientSample;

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
			Self::Crosshair | Self::Eyedropper { .. } => "crosshair",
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
			Self::Eyedropper { samples } => Some((colors.eyedropper(samples), 28, (3, 23))),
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

	/// The Eyedropper tool icon with its hollow barrel cut out and filled with what it samples, its hotspot at the tip.
	fn eyedropper(self, samples: &[GradientSample]) -> String {
		let Self { fill, outline } = self;
		let bulb = concat!(
			"M19.78,7.76l2.49-2.49c0.96-0.96,0.98-2.52,0.04-3.5l0,0c-0.97-1.01-2.58-1.03-3.57-0.04l-2.49,2.49l-1.06-1.06",
			"c-0.39-0.39-1.02-0.39-1.41,0l-1.46,1.46l7.07,7.07l1.46-1.46c0.39-0.39,0.39-1.02,0-1.41L19.78,7.76z",
		);
		let barrel = concat!(
			"M15.63,9.93L5.9,19.65c-0.12,0.08-0.59,0.15-0.9,0.2c-0.32,0.05-0.68,0.1-1.05,0.2c0.09-0.38,0.15-0.73,0.2-1.05",
			"c0.05-0.31,0.12-0.78,0.18-0.88l9.74-9.74l-0.99-0.99c0,0-8.88,8.88-9.74,9.74c-0.86,0.86-0.24,2.89-1.66,4.31l0.88,0.88c1.41-1.41,3.45-0.8,4.31-1.66s9.74-9.74,9.74-9.74L15.63,9.93z",
		);
		let hollow = "M15.63 9.93L14.07 8.38L4.33 18.12L3.95 20.05L5.9 19.65Z";

		let cutout =
			format!(r#"<mask id="cutout" maskUnits="userSpaceOnUse" x="-1" y="-1" width="28" height="28"><path d="M-1 -1H27V27H-1Z" fill="white" /><path d="{hollow}" fill="black" /></mask>"#);
		let beneath = format!(r#"<path d="{bulb}{barrel}{hollow}" fill="{outline}" stroke="{outline}" stroke-width="2" stroke-linejoin="round" mask="url(#cutout)" />"#);
		let paint = painted(hollow, samples, r#"x1="4.5" y1="19.5" x2="14.85" y2="9.15""#);

		format!(r#"<g transform="translate(1 1)">{cutout}{beneath}{paint}<path d="{bulb}{barrel}" fill="{fill}" /></g>"#)
	}
}

/// The path in the colors of a paint along the line, over white.
fn painted(path: &str, samples: &[GradientSample], line: &str) -> String {
	let stops = samples.iter().map(|sample| {
		let GradientSample { position, color, alpha } = sample;
		format!(r#"<stop offset="{position}" stop-color="{color}" stop-opacity="{alpha}" />"#)
	});
	let stops = stops.collect::<String>();

	format!(r#"<linearGradient id="paint" gradientUnits="userSpaceOnUse" {line}>{stops}</linearGradient><path d="{path}" fill="white" /><path d="{path}" fill="url(#paint)" />"#)
}
