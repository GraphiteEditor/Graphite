use crate::components::editor::{self, FrameState, covers};
use egui::{Pos2, Rect, Ui};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutTarget, WidgetId};
use graphite_editor::messages::portfolio::ingest::utility_types::IngestAction;

/// What another application is dragging over the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IncomingDrag {
	pub position: Pos2,
	pub has_files: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DropTarget {
	Ingest(IngestAction),
	/// A widget that takes a dropped file. The editor knows what it does with the file.
	Widget {
		layout_target: LayoutTarget,
		widget_id: WidgetId,
	},
}

impl FrameState {
	/// Where the drag over the window would be dropped, or none where it's refused.
	pub(crate) fn drop_target(&self, graph_open: bool) -> Option<DropTarget> {
		let position = self.incoming_drag?.position;
		if self.claimed_drop.is_some() {
			return self.claimed_drop.clone();
		}

		let in_drop_area = self.drop_area.is_some_and(|area| covers(area, position)) && !self.in_floating_menu(position);
		if !in_drop_area {
			return None;
		}

		// The node graph covers the canvas while it's open
		let over_canvas = !graph_open && self.targets_canvas(position);
		Some(DropTarget::Ingest(if over_canvas {
			IngestAction::DropOnCanvas {
				mouse: (f64::from(position.x), f64::from(position.y)),
			}
		} else {
			IngestAction::Paste
		}))
	}
}

/// Whether files are dragged over the part of an area that's in view and uncovered.
pub(crate) fn files_over(ui: &Ui, area: Rect) -> bool {
	let drag = editor::frame(ui.ctx(), |frame| frame.incoming_drag).filter(|drag| drag.has_files);
	drag.is_some_and(|drag| covers(area.intersect(ui.clip_rect()), drag.position) && ui.ctx().layer_id_at(drag.position) == Some(ui.layer_id()))
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{pos2, vec2};

	fn dragged_over(x: f32, y: f32) -> FrameState {
		FrameState {
			viewport: Some(Rect::from_min_size(pos2(50., 100.), vec2(800., 600.))),
			drop_area: Some(Rect::from_min_size(pos2(0., 30.), vec2(900., 700.))),
			floating_menus: vec![Rect::from_min_size(pos2(300., 200.), vec2(200., 100.))],
			incoming_drag: Some(IncomingDrag {
				position: pos2(x, y),
				has_files: true,
			}),
			..Default::default()
		}
	}

	#[test]
	fn a_drop_on_the_canvas_goes_where_the_pointer_is() {
		let expected = DropTarget::Ingest(IngestAction::DropOnCanvas { mouse: (100., 150.) });
		assert_eq!(dragged_over(100., 150.).drop_target(false), Some(expected));
	}

	#[test]
	fn a_drop_on_the_document_panel_beside_the_canvas_or_on_the_node_graph_is_pasted() {
		let pasted = Some(DropTarget::Ingest(IngestAction::Paste));
		assert_eq!(dragged_over(20., 50.).drop_target(false), pasted, "beside the canvas");
		assert_eq!(dragged_over(100., 150.).drop_target(true), pasted, "on the node graph");
	}

	#[test]
	fn a_drop_on_a_floating_menu_or_outside_the_document_panel_is_refused() {
		assert_eq!(dragged_over(400., 250.).drop_target(false), None, "on a floating menu");
		assert_eq!(dragged_over(1000., 150.).drop_target(false), None, "outside the document panel");
	}

	#[test]
	fn a_claimed_drop_goes_to_what_claims_it() {
		let claimed = DropTarget::Widget {
			layout_target: LayoutTarget::Inspector,
			widget_id: WidgetId(1),
		};
		let mut frame = dragged_over(100., 150.);
		frame.claimed_drop = Some(claimed.clone());
		assert_eq!(frame.drop_target(false), Some(claimed));
	}

	#[test]
	fn nothing_has_a_drop_target_without_a_drag() {
		let mut frame = dragged_over(100., 150.);
		frame.incoming_drag = None;
		assert_eq!(frame.drop_target(false), None);
	}
}
