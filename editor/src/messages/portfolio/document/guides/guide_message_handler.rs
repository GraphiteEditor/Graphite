use super::utility_types::{Guide, GuideFocus, GuideId, GuideSettings, StoredGuide};
use crate::consts::SELECTION_TOLERANCE;
use crate::messages::portfolio::document::overlays::document_view::DocumentView;
use crate::messages::portfolio::document::overlays::grid_overlays::faded_color;
use crate::messages::portfolio::document::overlays::guide_overlays::{GUIDE_RESTING_OPACITY, guide_overlays};
use crate::messages::portfolio::document::rulers::{FrontendRulerGuide, Ruler};
use crate::messages::portfolio::document::utility_types::misc::PTZ;
use crate::messages::prelude::*;
use document_graph_storage::{AttributeDelta, Registry, ValueError};
use glam::{DAffine2, DVec2};

#[derive(ExtractField)]
pub struct GuideMessageContext {
	/// How the document lies in the viewport, as its current pan, tilt, and zoom show it.
	pub document_to_viewport: DAffine2,
	/// Whether overlays are drawn, which they aren't over the node graph or with every overlay turned off.
	pub overlays_shown: bool,
}

/// The guide lines dragged out of the rulers. They're stored in the document, so collaborators share them, and edited through steps in its history.
#[derive(Debug, Clone, Default, ExtractField)]
pub struct GuideMessageHandler {
	/// The guides as the document's storage holds them, in order of their IDs.
	pub lines: Vec<Guide>,
	/// Each person's own choices about the guides, kept with their view settings.
	pub settings: GuideSettings,
	/// The guide being hovered or dragged.
	focus: Option<GuideFocus>,
}

#[message_handler_data]
impl MessageHandler<GuideMessage, GuideMessageContext> for GuideMessageHandler {
	fn process_message(&mut self, message: GuideMessage, responses: &mut VecDeque<Message>, context: GuideMessageContext) {
		match message {
			GuideMessage::Place { guide } => {
				let action = if self.guide(guide.id).is_some() { "Moved a Guide" } else { "Added a Guide" };
				let stored = StoredGuide {
					direction: guide.direction,
					position: guide.position,
				};
				commit([(guide.id, Some(stored))], action, responses);

				// One brought out of a ruler while they're hidden is shown, rather than vanishing as it's let go
				if !self.settings.visible {
					responses.add(GuideMessage::ToggleVisibility);
				}
			}
			GuideMessage::Delete { id } => {
				if self.guide(id).is_some() {
					commit([(id, None)], "Deleted a Guide", responses);
				}
			}
			GuideMessage::DeleteAll => {
				if !self.lines.is_empty() {
					commit(self.lines.iter().map(|guide| (guide.id, None)), "Cleared the Guides", responses);
				}
			}
			GuideMessage::SetFocus { focus } => {
				if self.focus != focus {
					self.focus = focus;
					redraw_guides(responses);
				}
			}
			GuideMessage::SetColor { color } => {
				self.settings.color = color;
				redraw_guides(responses);
				responses.add(PortfolioMessage::UpdateDocumentWidgets);
			}
			GuideMessage::ToggleVisibility => {
				self.settings.visible = !self.settings.visible;
				guides_changed(responses);
			}
			GuideMessage::ToggleLocked => {
				self.settings.locked = !self.settings.locked;
				guides_changed(responses);
			}
			GuideMessage::Overlays { context: mut overlay_context } => {
				if context.overlays_shown {
					guide_overlays(self, context.document_to_viewport, &mut overlay_context);
				}
			}
		}
	}

	fn actions(&self) -> ActionList {
		actions!(GuideMessageDiscriminant; ToggleVisibility, ToggleLocked)
	}
}

impl GuideMessageHandler {
	pub fn guide(&self, id: GuideId) -> Option<&Guide> {
		self.lines.iter().find(|guide| guide.id == id)
	}

	pub fn focus(&self) -> Option<GuideFocus> {
		self.focus
	}

	/// The guide being dragged, as it's shown while it's moved.
	fn dragged(&self) -> Option<Guide> {
		match self.focus {
			Some(GuideFocus::Dragged { guide, .. }) => Some(guide),
			_ => None,
		}
	}

	/// The guides that things snap to: all those shown, apart from one being dragged.
	pub fn snapped_to(&self) -> impl Iterator<Item = &Guide> {
		let dragged = self.dragged().map(|guide| guide.id);
		let shown = if self.settings.visible { self.lines.as_slice() } else { &[] };
		shown.iter().filter(move |guide| Some(guide.id) != dragged)
	}

	/// The shown guide nearest a point in viewport space, within reach of a press, locked or not.
	pub fn guide_at(&self, view: &DocumentView, point: DVec2) -> Option<&Guide> {
		if !self.settings.visible || !view.contains(point) {
			return None;
		}

		let distance = |guide: &&Guide| guide.distance_in_viewport(view, point);
		self.lines
			.iter()
			.filter(|guide| distance(guide) <= SELECTION_TOLERANCE)
			.min_by(|a, b| distance(a).total_cmp(&distance(b)))
	}

	/// The guide a press at a point in viewport space would pick up, which can't be a locked one.
	pub fn grabbable_at(&self, view: &DocumentView, point: DVec2) -> Option<&Guide> {
		self.guide_at(view, point).filter(|_| !self.settings.locked)
	}

	/// The guide that a press would pick up, or that's being dragged, which is drawn in full.
	pub fn active(&self) -> Option<GuideId> {
		match self.focus {
			Some(GuideFocus::Hovered(id)) => Some(id),
			Some(GuideFocus::Dragged { guide, .. }) => Some(guide.id),
			None => None,
		}
	}

	/// The guides to draw, each with whether it's drawn in full, with one being dragged shown where it would land.
	/// While they're hidden, only a guide being brought out of a ruler is drawn.
	pub fn drawn_guides(&self) -> impl Iterator<Item = (Guide, bool)> {
		let shown = if self.settings.visible { self.lines.as_slice() } else { &[] };
		let dragged = match self.focus {
			Some(GuideFocus::Dragged { guide, deleting }) => Some((guide, deleting)),
			_ => None,
		};
		let active = self.active();

		let stored = shown.iter().filter(move |guide| dragged.is_none_or(|(dragged, _)| dragged.id != guide.id)).copied();
		let dragged = dragged.filter(|(_, deleting)| !deleting).map(|(guide, _)| guide);
		stored.chain(dragged).map(move |guide| (guide, Some(guide.id) == active))
	}

	/// The guides that `ruler` marks where they cross it, which are those whose position the axis it measures gives.
	pub fn ruler_marks(&self, ruler: Ruler, ptz: &PTZ, document_to_viewport: DAffine2, overlays_shown: bool) -> Vec<FrontendRulerGuide> {
		if !overlays_shown {
			return Vec::new();
		}

		let measured = ruler.measured_axis(ptz).axis;
		let color = &self.settings.color;
		let faded = faded_color(color, GUIDE_RESTING_OPACITY);

		self.drawn_guides()
			.filter(|(guide, _)| guide.direction.across() == measured)
			.map(|(guide, active)| FrontendRulerGuide {
				point: document_to_viewport.transform_point2(guide.direction.across() * guide.position).into(),
				color: if active { color.clone() } else { faded.clone() },
			})
			.collect()
	}

	/// Takes up the guides that `registry` holds, as after an undo or an edit by someone else, and returns whether they changed.
	pub fn read_from(&mut self, registry: &Registry) -> bool {
		let stored = stored_guides(registry);
		if stored == self.lines {
			return false;
		}
		self.lines = stored;
		true
	}

	/// Swaps in other guides in place of these, as for showing the document at a step in its history.
	pub fn swap_lines(&mut self, lines: &mut Vec<Guide>) {
		std::mem::swap(&mut self.lines, lines);
	}

	/// A fingerprint of the guides, for telling whether they've changed since the document was saved.
	pub fn hash_into(&self, state: &mut impl std::hash::Hasher) {
		use std::hash::Hash;

		for guide in &self.lines {
			(guide.id, guide.direction, guide.position.to_bits()).hash(state);
		}
	}
}

/// The guides that `registry` holds, in order of their IDs.
pub fn stored_guides(registry: &Registry) -> Vec<Guide> {
	let mut stored: Vec<Guide> = registry
		.attributes
		.live()
		.filter_map(|(key, attribute)| {
			let id = GuideId::from_attribute_key(key)?;
			let stored: StoredGuide = document_graph_storage::from_value(&attribute.value)
				.inspect_err(|error| log::error!("Reading guide {} failed: {error}", id.0))
				.ok()?;
			Some(Guide {
				id,
				direction: stored.direction,
				position: stored.position,
			})
		})
		.collect();
	stored.sort_by_key(|guide| guide.id);
	stored
}

/// Stores the guides given with where they lie, and deletes those given with `None`, in one step named `action` in the history.
fn commit(changes: impl IntoIterator<Item = (GuideId, Option<StoredGuide>)>, action: &str, responses: &mut VecDeque<Message>) {
	let deltas: Result<Vec<AttributeDelta>, ValueError> = changes
		.into_iter()
		.map(|(id, stored)| {
			let value = stored.map(|stored| document_graph_storage::to_value(&stored)).transpose()?;
			Ok(AttributeDelta { key: id.attribute_key(), value })
		})
		.collect();

	match deltas {
		Ok(deltas) => responses.add(DocumentMessage::CommitDocumentAttributes { deltas, action: action.to_string() }),
		Err(error) => log::error!("Storing the guides failed: {error}"),
	}
}

/// Draws the guides again, both as lines over the canvas and as marks on the rulers.
pub(crate) fn redraw_guides(responses: &mut VecDeque<Message>) {
	responses.add(OverlaysMessage::Draw);
	responses.add(DocumentMessage::RenderRulers);
}

/// Shows that the guides changed, or were shown, hidden, locked, or unlocked, which can change what a press would pick up and what the View menu offers.
pub(crate) fn guides_changed(responses: &mut VecDeque<Message>) {
	redraw_guides(responses);
	responses.add(MenuBarMessage::SendLayout);
	responses.add(GuideDragMessage::Refresh);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::messages::portfolio::document::guides::utility_types::{GUIDE_ATTRIBUTE_PREFIX, GuideDirection};

	fn guide(id: u64, direction: GuideDirection, position: f64) -> Guide {
		Guide { id: GuideId(id), direction, position }
	}

	#[test]
	fn a_dragged_guide_is_drawn_where_it_would_land_and_left_out_while_it_would_be_deleted() {
		let mut guides = GuideMessageHandler {
			lines: vec![guide(1, GuideDirection::Horizontal, 10.), guide(2, GuideDirection::Vertical, 20.)],
			..Default::default()
		};
		let drawn = |guides: &GuideMessageHandler| guides.drawn_guides().collect::<Vec<_>>();

		let moved = guide(1, GuideDirection::Horizontal, 15.);
		guides.focus = Some(GuideFocus::Dragged { guide: moved, deleting: false });
		assert_eq!(drawn(&guides), vec![(guide(2, GuideDirection::Vertical, 20.), false), (moved, true)]);

		guides.focus = Some(GuideFocus::Dragged { guide: moved, deleting: true });
		assert_eq!(drawn(&guides), vec![(guide(2, GuideDirection::Vertical, 20.), false)]);

		// While hidden, only a guide being dragged is drawn
		guides.settings.visible = false;
		guides.focus = Some(GuideFocus::Dragged { guide: moved, deleting: false });
		assert_eq!(drawn(&guides), vec![(moved, true)]);
	}

	#[test]
	fn a_ruler_marks_the_guides_whose_position_it_measures() {
		let guides = GuideMessageHandler {
			lines: vec![guide(1, GuideDirection::Horizontal, 10.), guide(2, GuideDirection::Vertical, 20.)],
			..Default::default()
		};
		let ptz = PTZ::default();

		// Untilted, the top ruler measures X, which gives a vertical guide's position
		let top = guides.ruler_marks(Ruler::Top, &ptz, DAffine2::IDENTITY, true);
		assert_eq!(top.len(), 1);
		assert_eq!(top[0].point, (20., 0.));

		let left = guides.ruler_marks(Ruler::Left, &ptz, DAffine2::IDENTITY, true);
		assert_eq!(left.len(), 1);
		assert_eq!(left[0].point, (0., 10.));

		assert!(guides.ruler_marks(Ruler::Top, &ptz, DAffine2::IDENTITY, false).is_empty());
	}

	#[test]
	fn guides_are_read_from_their_document_attributes_in_order_of_id() {
		let mut registry = Registry::default();
		for (id, position) in [(3, 30.), (1, 10.)] {
			let stored = StoredGuide {
				direction: GuideDirection::Horizontal,
				position,
			};
			registry
				.attributes
				.set(&GuideId(id).attribute_key(), document_graph_storage::to_value(&stored).unwrap(), Default::default());
		}
		registry
			.attributes
			.set(&format!("{GUIDE_ATTRIBUTE_PREFIX}not a number"), document_graph_storage::Value::Bool(true), Default::default());

		let mut guides = GuideMessageHandler::default();
		assert!(guides.read_from(&registry));
		assert_eq!(guides.lines, vec![guide(1, GuideDirection::Horizontal, 10.), guide(3, GuideDirection::Horizontal, 30.)]);
		assert!(!guides.read_from(&registry), "nothing changed the second time");
	}
}
