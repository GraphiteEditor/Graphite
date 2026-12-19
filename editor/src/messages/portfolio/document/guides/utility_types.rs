use crate::consts::COLOR_OVERLAY_CYAN;
use crate::messages::portfolio::document::overlays::document_view::DocumentView;
use crate::messages::tool::common_functionality::snap_session::Locus;
use glam::DVec2;

/// Begins the key of each guide's own document attribute, which ends in its ID, so edits made together to different guides merge.
pub const GUIDE_ATTRIBUTE_PREFIX: &str = "guide::";

/// Identifies a guide for as long as it exists, through undo and edits by collaborators.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct GuideId(pub u64);

impl GuideId {
	/// The key of the document attribute that stores this guide.
	pub fn attribute_key(self) -> String {
		format!("{GUIDE_ATTRIBUTE_PREFIX}{}", self.0)
	}

	/// The guide that a document attribute stores, if the key is a guide's.
	pub fn from_attribute_key(key: &str) -> Option<Self> {
		key.strip_prefix(GUIDE_ATTRIBUTE_PREFIX)?.parse().ok().map(Self)
	}
}

/// Which way a guide runs in document space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum GuideDirection {
	/// Along the document's X axis, at one Y position.
	Horizontal,
	/// Along the document's Y axis, at one X position.
	Vertical,
}

impl GuideDirection {
	/// The direction of a guide running along `axis`, which is the document's X or Y axis.
	pub fn along_axis(axis: DVec2) -> Self {
		if axis.x.abs() >= axis.y.abs() { Self::Horizontal } else { Self::Vertical }
	}

	/// The unit direction the guide runs along, in document space.
	pub fn along(self) -> DVec2 {
		match self {
			Self::Horizontal => DVec2::X,
			Self::Vertical => DVec2::Y,
		}
	}

	/// The unit direction its position is measured along, in document space.
	pub fn across(self) -> DVec2 {
		match self {
			Self::Horizontal => DVec2::Y,
			Self::Vertical => DVec2::X,
		}
	}
}

/// A guide line, which runs endlessly across the document.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Guide {
	pub id: GuideId,
	pub direction: GuideDirection,
	/// Where it lies in document units: its Y position if it's horizontal, or its X position if it's vertical.
	pub position: f64,
}

impl Guide {
	/// The line it lies along, in document space.
	pub fn locus(&self) -> Option<Locus> {
		Locus::line(self.direction.across() * self.position, self.direction.along())
	}

	/// Its ends in viewport space, far enough apart to span the whole view.
	pub fn ends_in_view(&self, view: &DocumentView) -> [DVec2; 2] {
		view.line_across_view(self.direction.across() * self.position, self.direction.along())
	}

	/// How far it is from a point in viewport space, in viewport pixels.
	pub fn distance_in_viewport(&self, view: &DocumentView, point: DVec2) -> f64 {
		let [start, end] = self.ends_in_view(view);
		let Some(direction) = (end - start).try_normalize() else { return f64::INFINITY };
		(point - start).perp_dot(direction).abs()
	}
}

/// A guide as its document attribute holds it, with its ID in the attribute's key. New fields need defaults, so guides stored before them still read.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StoredGuide {
	pub direction: GuideDirection,
	pub position: f64,
}

/// The guide the pointer is working with, which is drawn in full and may be shown away from where it's stored.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum GuideFocus {
	/// A guide a press would pick up.
	Hovered(GuideId),
	/// A guide being dragged, shown where it would land, unless letting go would delete it.
	Dragged { guide: Guide, deleting: bool },
}

/// The choices about guides that each person viewing the document makes for themselves.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GuideSettings {
	pub visible: bool,
	/// Whether the guides stay put, so that pressing on one does nothing to it.
	pub locked: bool,
	/// The color the guides are drawn in, as CSS hex.
	pub color: String,
}

impl Default for GuideSettings {
	fn default() -> Self {
		Self {
			visible: true,
			locked: false,
			color: COLOR_OVERLAY_CYAN.to_string(),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_guide_is_the_line_at_its_position_across_the_document() {
		let horizontal = Guide {
			id: GuideId(1),
			direction: GuideDirection::Horizontal,
			position: 40.,
		};
		let Some(Locus::Line { point, direction }) = horizontal.locus() else {
			panic!("a guide should be a line")
		};
		assert_eq!(point.y, 40.);
		assert_eq!(direction.abs(), DVec2::X);

		let vertical = Guide {
			direction: GuideDirection::Vertical,
			position: -7.5,
			..horizontal
		};
		let Some(Locus::Line { point, direction }) = vertical.locus() else {
			panic!("a guide should be a line")
		};
		assert_eq!(point.x, -7.5);
		assert_eq!(direction.abs(), DVec2::Y);
	}

	#[test]
	fn a_guide_is_found_again_from_its_attribute_key() {
		let id = GuideId(42);
		assert_eq!(GuideId::from_attribute_key(&id.attribute_key()), Some(id));
		assert_eq!(GuideId::from_attribute_key("name"), None);
	}
}
