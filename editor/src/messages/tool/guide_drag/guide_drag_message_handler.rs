use crate::application::generate_uuid;
use crate::consts::{COLOR_OVERLAY_BLACK_75, COLOR_OVERLAY_GOLD, COLOR_OVERLAY_WHITE, DRAG_THRESHOLD};
use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::input_mapper::utility_types::keyboard::{Key, MouseMotion};
use crate::messages::portfolio::document::guides::utility_types::{Guide, GuideDirection, GuideFocus, GuideId};
use crate::messages::portfolio::document::overlays::document_view::DocumentView;
use crate::messages::portfolio::document::overlays::utility_types::{OverlayContext, OverlayProvider, Pivot};
use crate::messages::portfolio::document::rulers::{Ruler, RulerPart, ruler_interval};
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::shapes::shape_utility::format_rounded;
use crate::messages::tool::common_functionality::snap_session::{Moving, PointOptions, SnapSession, SnapView, snapping_hints};
use crate::messages::tool::utility_types::{HintData, HintGroup, HintInfo};
use glam::{DAffine2, DVec2};

pub const GUIDE_DRAG_OVERLAY_PROVIDER: OverlayProvider = |context| GuideDragMessage::Overlays { context }.into();

// TODO: Get these from the input mapper
/// Held to pick up a guide with a tool that would otherwise start drawing on it.
const GRAB_WITH_ANY_TOOL_KEY: Key = Key::Accel;
/// Held to pan the view, which a press does then instead.
const PAN_KEY: Key = Key::Space;

/// How far right of and below the pointer the label of what's being dragged is drawn, in viewport pixels.
const LABEL_OFFSET: DVec2 = DVec2::new(14., 14.);

#[derive(ExtractField)]
pub struct GuideDragMessageContext<'a> {
	pub document: &'a DocumentMessageHandler,
	pub document_id: DocumentId,
	pub input: &'a InputPreprocessorMessageHandler,
	pub viewport: &'a ViewportMessageHandler,
	pub snap_session: &'a mut SnapSession,
	/// Whether the active tool and any transform are at rest, so a press may go to a guide or the rulers.
	pub tool_at_rest: bool,
	/// Whether the active tool picks up a guide with a plain press, where others need [`GRAB_WITH_ANY_TOOL_KEY`] held.
	pub tool_grabs_guides: bool,
	/// Whether a press would take hold of one of the active tool's own handles, which comes ahead of a guide under it.
	pub tool_handle_under_pointer: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct GuideBeingDragged {
	/// The guide where it's shown, which is where it would land.
	guide: Guide,
	/// Where the guide was before the drag, or `None` if the drag brought it out of a ruler.
	original: Option<f64>,
	/// How far across the guide the pointer took hold of it, so the guide doesn't jump over to the pointer.
	grip: f64,
	/// Whether letting go now would delete it, as it would over the ruler running along it.
	deleting: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RulerOriginBeingDragged {
	/// Where the zero coordinate of the rulers was, which it stays at if dragged out and let go outside the viewport.
	previous: DVec2,
	/// Where it's shown, which is where it would be let go.
	at: DVec2,
	/// Where the corner was pressed, in viewport space.
	pressed: DVec2,
	/// Whether the pointer has moved past the drag threshold, since a press let go before then is a click that resets the zero coordinate.
	dragged: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Drag {
	#[default]
	None,
	Guide(GuideBeingDragged),
	RulerOrigin(RulerOriginBeingDragged),
}

/// Drags guides, and the zero coordinate of the rulers, with the shared snapping session, as an interaction of its own ahead of the active tool's.
#[derive(Debug, Default, ExtractField)]
pub struct GuideDragMessageHandler {
	drag: Drag,
	/// The guide a press would pick up.
	hovered: Option<GuideId>,
	/// Whether the pointer is over the square where the rulers meet, which shows where their zero coordinate lies.
	ruler_corner_hovered: bool,
}

#[message_handler_data]
impl MessageHandler<GuideDragMessage, GuideDragMessageContext<'_>> for GuideDragMessageHandler {
	fn process_message(&mut self, message: GuideDragMessage, responses: &mut VecDeque<Message>, context: GuideDragMessageContext) {
		match message {
			GuideDragMessage::RulerPressed { part } => {
				let document = context.document;
				let can_start = context.tool_at_rest && !document.navigation_handler.is_navigating() && document.rulers_visible && !document.graph_view_overlay_open();
				if self.drag != Drag::None || !can_start {
					return;
				}

				self.drag = match part {
					RulerPart::Corner => Drag::RulerOrigin(RulerOriginBeingDragged {
						previous: document.ruler_origin,
						at: document.ruler_origin,
						pressed: context.input.mouse.position,
						dragged: false,
					}),
					RulerPart::Top | RulerPart::Left => {
						let ruler = if part == RulerPart::Top { Ruler::Top } else { Ruler::Left };
						let direction = GuideDirection::along_axis(ruler.measured_axis(&document.document_ptz).axis);
						let pointer = DocumentView::of(document, context.viewport)
							.document_to_viewport
							.inverse()
							.transform_point2(context.input.mouse.position);
						let guide = Guide {
							id: GuideId(generate_uuid()),
							direction,
							position: pointer.dot(direction.across()),
						};
						Drag::Guide(GuideBeingDragged {
							guide,
							original: None,
							grip: 0.,
							deleting: true,
						})
					}
				};
				self.begin(context, responses);
			}
			GuideDragMessage::PointerDown => {
				// What's hovered was found again as the press landed, before it was mapped here
				let Some(guide) = self.hovered.and_then(|id| context.document.guides.guide(id)).copied() else {
					return;
				};
				if self.drag != Drag::None {
					return;
				}

				let pointer = DocumentView::of(context.document, context.viewport)
					.document_to_viewport
					.inverse()
					.transform_point2(context.input.mouse.position);
				self.drag = Drag::Guide(GuideBeingDragged {
					guide,
					original: Some(guide.position),
					grip: pointer.dot(guide.direction.across()) - guide.position,
					deleting: false,
				});
				self.begin(context, responses);
			}
			GuideDragMessage::PointerMove => self.follow_pointer(context, responses),
			GuideDragMessage::PointerUp => {
				match self.drag {
					Drag::None => return,
					Drag::Guide(drag) if drag.deleting => {
						// One just brought out of a ruler was never stored, so there's nothing to delete
						if drag.original.is_some() {
							responses.add(GuideMessage::Delete { id: drag.guide.id });
						}
					}
					Drag::Guide(drag) => {
						if Some(drag.guide.position) != drag.original {
							responses.add(GuideMessage::Place { guide: drag.guide });
						}
					}
					Drag::RulerOrigin(drag) => {
						// A click in the corner, rather than a drag out of it, resets the zero coordinate to the document's origin
						let origin = if drag.dragged { drag.at } else { DVec2::ZERO };
						if origin != drag.previous {
							responses.add(DocumentMessage::SetRulerOrigin { origin });
						}
					}
				}
				self.end(context.snap_session, responses);
			}
			GuideDragMessage::RulerCornerHovered { hovered } => {
				if self.ruler_corner_hovered != hovered {
					self.ruler_corner_hovered = hovered;
					responses.add(OverlaysMessage::Draw);
				}
			}
			GuideDragMessage::Abort => {
				if self.drag == Drag::None {
					self.hovered = None;
					if matches!(context.document.guides.focus(), Some(GuideFocus::Hovered(_))) {
						responses.add(GuideMessage::SetFocus { focus: None });
					}
					return;
				}
				self.end(context.snap_session, responses);
			}
			GuideDragMessage::DeleteDragged => {
				let Drag::Guide(drag) = self.drag else { return };
				if drag.original.is_some() {
					responses.add(GuideMessage::Delete { id: drag.guide.id });
				}
				self.end(context.snap_session, responses);
			}
			GuideDragMessage::Hover => {
				if self.drag == Drag::None {
					self.hover(context, responses);
				}
			}
			GuideDragMessage::Refresh => {
				if self.drag == Drag::None {
					self.hover(context, responses);
				} else {
					self.follow_pointer(context, responses);
				}
			}
			GuideDragMessage::Overlays { context: mut overlay_context } => self.draw_overlays(&context, &mut overlay_context),
		}
	}

	fn actions(&self) -> ActionList {
		match self.drag {
			Drag::Guide(_) => actions!(GuideDragMessageDiscriminant; PointerMove, PointerUp, Abort, DeleteDragged),
			Drag::RulerOrigin(_) => actions!(GuideDragMessageDiscriminant; PointerMove, PointerUp, Abort),
			Drag::None if self.hovered.is_some() => actions!(GuideDragMessageDiscriminant; PointerDown),
			Drag::None => Vec::new(),
		}
	}
}

impl GuideDragMessageHandler {
	/// Whether a guide or the zero coordinate of the rulers is being dragged, which takes every press and key that the drag uses.
	pub fn is_dragging(&self) -> bool {
		self.drag != Drag::None
	}

	/// The cursor while a guide is hovered or anything is dragged, which the active tool's own cursor gives way to.
	pub fn cursor(&self, document: &DocumentMessageHandler, viewport: &ViewportMessageHandler) -> Option<MouseCursorIcon> {
		let guide = match self.drag {
			Drag::RulerOrigin(_) => return Some(MouseCursorIcon::Crosshair),
			Drag::Guide(drag) => drag.guide,
			Drag::None => *self.hovered.and_then(|id| document.guides.guide(id))?,
		};

		let on_screen = DocumentView::of(document, viewport).document_to_viewport.transform_vector2(guide.direction.along());
		Some(if on_screen.x.abs() >= on_screen.y.abs() {
			MouseCursorIcon::NSResize
		} else {
			MouseCursorIcon::EWResize
		})
	}

	/// The hints while a guide or the zero coordinate of the rulers is being dragged.
	pub fn hints(&self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let mut groups = vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])];
		if matches!(self.drag, Drag::Guide(_)) {
			groups.push(HintGroup(vec![HintInfo::keys([Key::Backspace], "Delete Guide")]));
		}
		groups.push(snapping_hints(document));
		HintData(groups).send_layout(responses);
	}

	/// The guide a press would pick up: one under the pointer, unless the press would go to something else first.
	fn grabbable<'a>(&self, context: &GuideDragMessageContext<'a>) -> Option<&'a Guide> {
		let (document, input, viewport) = (context.document, context.input, context.viewport);

		let busy = !context.tool_at_rest || document.navigation_handler.is_navigating() || context.tool_handle_under_pointer;
		let keyed = context.tool_grabs_guides || input.keyboard.get(GRAB_WITH_ANY_TOOL_KEY as usize);
		let drawn = !document.graph_view_overlay_open() && document.overlays_visibility_settings.all();
		if busy || !keyed || input.keyboard.get(PAN_KEY as usize) || !drawn {
			return None;
		}

		document.guides.grabbable_at(&DocumentView::of(document, viewport), input.mouse.position)
	}

	/// Finds again the guide a press would pick up, and shows it.
	fn hover(&mut self, context: GuideDragMessageContext, responses: &mut VecDeque<Message>) {
		let was_hovering = self.hovered.is_some();
		self.hovered = self.grabbable(&context).map(|guide| guide.id);

		let focus = self.hovered.map(GuideFocus::Hovered);
		if context.document.guides.focus() != focus {
			responses.add(GuideMessage::SetFocus { focus });
		}

		// Sent on every move, since the tool sets its own cursor as the pointer moves
		match self.cursor(context.document, context.viewport) {
			Some(cursor) => responses.add(FrontendMessage::UpdateMouseCursor { cursor }),
			None if was_hovering => responses.add(ToolMessage::UpdateCursor),
			None => {}
		}
	}

	fn begin(&mut self, context: GuideDragMessageContext, responses: &mut VecDeque<Message>) {
		self.hovered = None;

		// The snapping session waits for the pointer to move past the drag threshold, so a click on a guide leaves it where it was
		context
			.snap_session
			.begin_gesture(SnapView::new(context.document, context.document_id, context.input), Moving::default());

		if let Some(cursor) = self.cursor(context.document, context.viewport) {
			responses.add(FrontendMessage::UpdateMouseCursor { cursor });
		}
		self.hints(context.document, responses);
		self.follow_pointer(context, responses);
	}

	/// Moves what's being dragged to where the pointer takes it.
	fn follow_pointer(&mut self, context: GuideDragMessageContext, responses: &mut VecDeque<Message>) {
		let GuideDragMessageContext {
			document,
			document_id,
			input,
			viewport,
			snap_session,
			..
		} = context;
		let view = DocumentView::of(document, viewport);
		let pointer = input.mouse.position;
		let pointer_in_document = view.document_to_viewport.inverse().transform_point2(pointer);
		let snap_view = SnapView::new(document, document_id, input);

		// One someone else deleted while it was being moved is let go
		if let Drag::Guide(drag) = self.drag
			&& drag.original.is_some()
			&& document.guides.guide(drag.guide.id).is_none()
		{
			self.end(snap_session, responses);
			return;
		}

		match &mut self.drag {
			Drag::None => return,
			Drag::RulerOrigin(drag) => {
				drag.dragged |= pointer.distance(drag.pressed) > DRAG_THRESHOLD;

				// Outside the viewport, such as back over the rulers, it stays where it was
				drag.at = if view.contains(pointer) {
					snap_session.snap_point(snap_view, pointer_in_document, PointOptions::default())
				} else {
					snap_session.forget();
					drag.previous
				};
				responses.add(DocumentMessage::PreviewRulerOrigin { origin: Some(drag.at) });
			}
			Drag::Guide(drag) => {
				let (along, across) = (drag.guide.direction.along(), drag.guide.direction.across());
				let free = pointer_in_document.dot(across) - drag.grip;

				// Over the ruler running along it, letting go deletes it, while over the ruler measuring its position, it lands on that ruler's marks
				let ruler = ruler_under(document, &view, pointer);
				let measuring = ruler.filter(|ruler| ruler.measured_axis(&document.document_ptz).axis == across);
				drag.deleting = ruler.is_some() && measuring.is_none();

				// The snap is named on the guide beside the pointer
				let position_of = |position: f64| along * pointer_in_document.dot(along) + across * position;
				drag.guide.position = match measuring {
					Some(ruler) => {
						let ptz = &document.document_ptz;
						let spacing = ruler.mark_spacing(ptz, ruler_interval(document.navigation_handler.snapped_zoom(ptz.zoom())));
						snap_session.snap_to_marks(snap_view, across, free, document.ruler_origin.dot(across), spacing, position_of)
					}
					None if drag.deleting => {
						snap_session.forget();
						free
					}
					None => snap_session.snap_guide_position(snap_view, across, free, view.corners.0, position_of),
				};

				let focus = GuideFocus::Dragged {
					guide: drag.guide,
					deleting: drag.deleting,
				};
				responses.add(GuideMessage::SetFocus { focus: Some(focus) });
			}
		}

		// The position label and what it snapped to move with the pointer
		responses.add(OverlaysMessage::Draw);
	}

	fn end(&mut self, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
		match std::mem::take(&mut self.drag) {
			Drag::None => return,
			Drag::Guide(_) => responses.add(GuideMessage::SetFocus { focus: None }),
			Drag::RulerOrigin(_) => responses.add(DocumentMessage::PreviewRulerOrigin { origin: None }),
		}
		snap_session.end_gesture();

		responses.add(ToolMessage::UpdateCursor);
		responses.add(ToolMessage::UpdateHints);
		responses.add(OverlaysMessage::Draw);
		responses.add(GuideDragMessage::Refresh);
	}

	fn draw_overlays(&self, context: &GuideDragMessageContext, overlay_context: &mut OverlayContext) {
		let document = context.document;
		let pointer = context.input.mouse.position;

		match self.drag {
			// Its position as the rulers measure it
			Drag::Guide(drag) if !drag.deleting => {
				let axis = match drag.guide.direction {
					GuideDirection::Horizontal => "Y",
					GuideDirection::Vertical => "X",
				};
				let measured = drag.guide.position - document.ruler_origin.dot(drag.guide.direction.across());
				draw_label_beside_pointer(overlay_context, &format!("{axis}: {}", format_rounded(measured, 2)), pointer);
			}
			// Where the zero coordinate of the rulers will be, with its position in the document
			Drag::RulerOrigin(drag) => {
				draw_ruler_origin_crosshair(document, context.viewport, drag.at, overlay_context);

				let label = format!("X: {}, Y: {}", format_rounded(drag.at.x, 2), format_rounded(drag.at.y, 2));
				draw_label_beside_pointer(overlay_context, &label, pointer);
			}
			// Where the zero coordinate of the rulers lies now, while the corner it's dragged out of is hovered
			Drag::None if self.ruler_corner_hovered && document.rulers_visible => {
				draw_ruler_origin_crosshair(document, context.viewport, document.ruler_origin, overlay_context);
			}
			_ => {}
		}
	}
}

/// Draws dashed lines along both of the document's axes through `origin`, in document space, across the whole view.
fn draw_ruler_origin_crosshair(document: &DocumentMessageHandler, viewport: &ViewportMessageHandler, origin: DVec2, overlay_context: &mut OverlayContext) {
	let view = DocumentView::of(document, viewport);
	for direction in [DVec2::X, DVec2::Y] {
		let [start, end] = view.line_across_view(origin, direction);
		overlay_context.dashed_line(start, end, Some(COLOR_OVERLAY_GOLD), None, Some(5.), Some(5.), Some(0.5));
	}
}

/// The ruler that a point in viewport space is over, or past on the far side from the canvas, while the rulers are shown.
fn ruler_under(document: &DocumentMessageHandler, view: &DocumentView, point: DVec2) -> Option<Ruler> {
	if !document.rulers_visible {
		return None;
	}

	match (point.x < 0., point.y < 0.) {
		(false, true) if point.x < view.size.x => Some(Ruler::Top),
		(true, false) if point.y < view.size.y => Some(Ruler::Left),
		_ => None,
	}
}

/// Draws a label beside the pointer, kept in the viewport while the pointer is over a ruler.
fn draw_label_beside_pointer(overlay_context: &mut OverlayContext, label: &str, pointer: DVec2) {
	let beside = DAffine2::from_translation((pointer + LABEL_OFFSET).max(DVec2::ZERO));
	overlay_context.text(label, COLOR_OVERLAY_WHITE, Some(COLOR_OVERLAY_BLACK_75), beside, 4., [Pivot::Start, Pivot::Start]);
}
