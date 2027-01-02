//! Handles on both ends of a line or arrow, which move them.

use crate::messages::frontend::utility_types::MouseCursorIcon;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::gizmos::shape_gizmo::{GizmoDrag, GizmoHandle, HandleId, ShapeGizmo, ShapeSource};
use crate::messages::tool::common_functionality::shapes::line_shape::{generate_line, line_end};
use crate::messages::tool::common_functionality::shapes::{Arrow, Line};
use crate::messages::tool::common_functionality::snap_session::{SnapSession, SnapView};
use crate::messages::tool::tool_messages::tool_prelude::Key;
use glam::{DAffine2, DVec2};
use graphene_std::vector::generator_nodes::{arrow, line};

/// The end comes first, so where the ends meet it's the one taken hold of.
const END: HandleId = 0;
const START: HandleId = 1;

#[derive(Clone, Copy, Debug)]
pub struct LineEndsGizmo {
	is_arrow: bool,
	/// Where the end is from the start, which is at the layer's origin.
	end: DVec2,
	/// The line's direction from the end that stays put, once dragged, which locking the angle keeps.
	angle: Option<f64>,
}

impl LineEndsGizmo {
	pub fn of_line(source: &ShapeSource) -> Option<Self> {
		let end = line_end(source.parameters.value(line::LineToInput)?)?;
		Some(Self { is_arrow: false, end, angle: None })
	}

	pub fn of_arrow(source: &ShapeSource) -> Option<Self> {
		let end = line_end(source.parameters.value(arrow::ArrowToInput)?)?;
		Some(Self { is_arrow: true, end, angle: None })
	}
}

impl ShapeGizmo for LineEndsGizmo {
	fn handles(&self, to_viewport: DAffine2, _pointer: DVec2) -> Vec<GizmoHandle> {
		let ends = [(END, self.end), (START, DVec2::ZERO)];
		ends.map(|(id, end)| GizmoHandle::new(id, to_viewport.transform_point2(end), MouseCursorIcon::Move)).into()
	}

	fn drag(&mut self, drag: &GizmoDrag, view: SnapView, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) -> HandleId {
		let [center, snap_angle, lock_angle] = [Key::Alt, Key::Shift, Key::Control].map(|key| view.input.keyboard.key(key));
		let fixed = drag.to_document.transform_point2(if drag.handle == END { DVec2::ZERO } else { self.end });
		let held = drag.handle_start_in_document;

		// The end stays as far from the pointer as it was taken hold of
		let grab_offset = view.document.metadata().document_to_viewport.transform_vector2(held - drag.start);
		let angle = self.angle.get_or_insert((held - fixed).to_angle());
		let [fixed, moved] = generate_line(fixed, view.input.mouse.position + grab_offset, angle, snap_session, view, lock_angle, snap_angle, center);

		let ends = if drag.handle == END { [fixed, moved] } else { [moved, fixed] };
		if self.is_arrow {
			Arrow::set_ends(drag.layer, ends, view.document, responses);
		} else {
			Line::set_ends(drag.layer, ends, view.document, responses);
		}
		drag.handle
	}

	fn is_line(&self) -> bool {
		true
	}
}
