use super::PanelProps;
use super::style::PanelStyle;
use crate::components::editor::{Cx, keep_state, take_state};
use crate::stores::panel_drag::{DockingEdge, DragHover};
use crate::theme::ease;
use egui::{Area, Id, Order, Pos2, Rect, Sense, Ui};
use graphite_editor::messages::portfolio::utility_types::DockingSplitDirection;

const DOCKING_EDGE_THRESHOLD: f32 = 0.25;

#[derive(Clone, Copy)]
struct GhostTransition {
	edge: DockingEdge,
	from: Rect,
	start: f64,
}

pub(super) fn detect_docking_edge(pointer: Pos2, rect: Rect, center_allowed: bool) -> DockingEdge {
	let distance_left = pointer.x - rect.min.x;
	let distance_right = rect.max.x - pointer.x;
	let distance_top = pointer.y - rect.min.y;
	let distance_bottom = rect.max.y - pointer.y;

	let nearest = |left: f32, right: f32, top: f32, bottom: f32| {
		let min = left.min(right).min(top).min(bottom);
		let direction = if min == left {
			DockingSplitDirection::Left
		} else if min == right {
			DockingSplitDirection::Right
		} else if min == top {
			DockingSplitDirection::Top
		} else {
			DockingSplitDirection::Bottom
		};
		DockingEdge::Split(direction)
	};

	if !center_allowed {
		return nearest(
			distance_left / rect.width(),
			distance_right / rect.width(),
			distance_top / rect.height(),
			distance_bottom / rect.height(),
		);
	}

	let edge_threshold_x = rect.width() * DOCKING_EDGE_THRESHOLD;
	let edge_threshold_y = rect.height() * DOCKING_EDGE_THRESHOLD;
	if distance_left > edge_threshold_x && distance_right > edge_threshold_x && distance_top > edge_threshold_y && distance_bottom > edge_threshold_y {
		return DockingEdge::Center;
	}

	nearest(distance_left, distance_right, distance_top, distance_bottom)
}

pub(super) fn show_docking_ghost(ui: &Ui, cx: &Cx, id: Id, panel: Rect, props: &PanelProps, style: &PanelStyle) {
	let store = &cx.stores.panel_drag;
	let Some(DragHover::Docking { panel_id, edge }) = store.drag.as_ref().and(store.hover) else {
		return;
	};
	if panel_id != props.panel_id {
		return;
	}
	Area::new(id.with("pointer_events_none"))
		.order(Order::Middle)
		.fixed_pos(panel.min)
		.show(ui.ctx(), |ui| ui.allocate_rect(panel, Sense::hover()));

	let state_id = id.with("docking_ghost");
	let now = ui.input(|input| input.time);
	let (duration, center_inset) = (style.docking_ghost_transition, style.docking_ghost_center_inset);
	let shown = |transition: &GhostTransition| {
		let progress = ((now - transition.start) / duration).clamp(0., 1.) as f32;
		transition.from.lerp_towards(&ghost_rect(panel, transition.edge, center_inset), ease(progress))
	};

	let mut transition = take_state(ui, state_id).unwrap_or(GhostTransition {
		edge,
		from: ghost_rect(panel, edge, center_inset),
		start: now - duration,
	});
	if transition.edge != edge {
		transition = GhostTransition {
			edge,
			from: shown(&transition),
			start: now,
		};
	}

	if now - transition.start < duration {
		ui.ctx().request_repaint();
	}
	let ghost = style.docking_ghost;
	ui.painter().with_clip_rect(panel).rect_filled(shown(&transition), ghost.corner_radius, ghost.fill);
	keep_state(ui, state_id, transition);
}

fn ghost_rect(panel: Rect, edge: DockingEdge, center_inset: f32) -> Rect {
	let (left, right) = panel.split_left_right_at_fraction(0.5);
	let (top, bottom) = panel.split_top_bottom_at_fraction(0.5);
	match edge {
		DockingEdge::Split(DockingSplitDirection::Left) => left,
		DockingEdge::Split(DockingSplitDirection::Right) => right,
		DockingEdge::Split(DockingSplitDirection::Top) => top,
		DockingEdge::Split(DockingSplitDirection::Bottom) => bottom,
		DockingEdge::Center => panel.shrink(center_inset),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{pos2, vec2};

	#[test]
	fn the_docking_edge_follows_the_diagonals_without_a_center_and_the_nearest_edge_with_one() {
		let panel = Rect::from_min_size(Pos2::ZERO, vec2(400., 100.));
		assert_eq!(detect_docking_edge(pos2(40., 30.), panel, false), DockingEdge::Split(DockingSplitDirection::Left));
		assert_eq!(detect_docking_edge(pos2(40., 30.), panel, true), DockingEdge::Split(DockingSplitDirection::Top));
		assert_eq!(detect_docking_edge(pos2(200., 50.), panel, true), DockingEdge::Center);
		assert_eq!(detect_docking_edge(pos2(200., 90.), panel, true), DockingEdge::Split(DockingSplitDirection::Bottom));
	}
}
