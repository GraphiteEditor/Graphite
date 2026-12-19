use super::document_view::DocumentView;
use super::grid_overlays::faded_color;
use super::utility_types::OverlayContext;
use crate::messages::portfolio::document::guides::GuideMessageHandler;
use glam::DAffine2;

/// How opaque a guide is drawn while it isn't hovered or dragged, as a fraction of the guide color's opacity.
pub const GUIDE_RESTING_OPACITY: f64 = 0.7;

/// Draws the guide lines across the view, in full only while hovered or dragged.
pub fn guide_overlays(guides: &GuideMessageHandler, document_to_viewport: DAffine2, overlay_context: &mut OverlayContext) {
	let view = DocumentView::new(document_to_viewport, overlay_context.viewport.size().into());
	let color = &guides.settings.color;
	let faded = faded_color(color, GUIDE_RESTING_OPACITY);

	for (guide, active) in guides.drawn_guides() {
		let [start, end] = guide.ends_in_view(&view);
		overlay_context.line(start, end, Some(if active { color } else { &faded }), None);
	}
}
