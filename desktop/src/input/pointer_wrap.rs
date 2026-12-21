use super::ViewportInfo;
use glam::DVec2;
use winit::dpi::PhysicalPosition;

#[derive(Default)]
pub(crate) struct PointerWrap {
	// Physical pixels added to the OS position before converting to editor units.
	offset: DVec2,
	warp: Warp,
}

#[derive(Default)]
enum Warp {
	#[default]
	Disabled,
	Ready,
	Pending {
		from: DVec2,
		to: DVec2,
		settled: bool,
	},
	Paused(DVec2),
	Resume(DVec2),
}

impl PointerWrap {
	pub(crate) fn reset(&mut self, enabled: bool) {
		self.offset = DVec2::ZERO;
		self.warp = if enabled { Warp::Ready } else { Warp::Disabled };
	}

	pub(crate) fn stop(&mut self) {
		self.warp = Warp::Disabled;
	}

	pub(crate) fn settle(&mut self) {
		if let Warp::Pending { settled, .. } = &mut self.warp {
			*settled = true;
		}
	}

	pub(super) fn active(&self) -> bool {
		!matches!(self.warp, Warp::Disabled)
	}

	pub(super) fn paused(&self) -> bool {
		matches!(self.warp, Warp::Paused(_))
	}

	pub(super) fn focus(&mut self, focused: bool, position: PhysicalPosition<f64>) {
		match self.warp {
			Warp::Paused(anchor) if focused => self.warp = Warp::Resume(anchor),
			Warp::Resume(anchor) if !focused => self.warp = Warp::Paused(anchor),
			Warp::Ready | Warp::Pending { .. } if !focused => self.warp = Warp::Paused(DVec2::new(position.x, position.y) + self.offset),
			_ => {}
		}
	}

	pub(super) fn editor_position(&self, position: PhysicalPosition<f64>) -> PhysicalPosition<f64> {
		PhysicalPosition::new(position.x + self.offset.x, position.y + self.offset.y)
	}

	pub(super) fn update(&mut self, position: PhysicalPosition<f64>, viewport: Option<&ViewportInfo>) -> Option<PhysicalPosition<f64>> {
		let point = DVec2::new(position.x, position.y);
		match self.warp {
			Warp::Disabled | Warp::Paused(_) => return None,
			Warp::Resume(anchor) => self.offset = anchor - point,
			Warp::Pending { from, to, settled } => {
				// Events queued before the warp still use the old coordinates.
				if point.distance_squared(from) < point.distance_squared(to) {
					if settled {
						self.stop();
					}
					return None;
				}
				self.offset += from - to;
			}
			Warp::Ready => {}
		}
		self.warp = Warp::Ready;
		let to = viewport?.wrap(point)?;
		self.warp = Warp::Pending { from: point, to, settled: false };
		Some(PhysicalPosition::new(to.x, to.y))
	}
}

impl ViewportInfo {
	fn wrap(&self, point: DVec2) -> Option<DVec2> {
		let start = DVec2::new(self.x, self.y);
		let size = DVec2::new(self.width, self.height);
		let outside = point.cmplt(start) | point.cmpgt(start + size);
		if !outside.any() || size.min_element() <= 2. {
			return None;
		}
		let wrapped = (point - start).rem_euclid(size).clamp(DVec2::ONE, size - 1.);
		Some(DVec2::select(outside, start + wrapped, point))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::input::{InputMessage, InputState};
	use winit::event::{ButtonSource, ElementState, MouseButton, PointerSource, WindowEvent};

	fn input() -> InputState {
		let mut input = InputState::new();
		input.set_viewport_info(100., 50., 200., 100., 2.);
		input.set_direct_input(true);
		input.pointer_wrap.reset(true);
		input
	}

	fn report(input: &mut InputState, x: f64, y: f64) -> (Option<(f64, f64)>, Option<DVec2>) {
		let event = WindowEvent::PointerMoved {
			device_id: None,
			position: (x, y).into(),
			primary: true,
			source: PointerSource::Mouse,
		};
		send(input, event)
	}

	fn send(input: &mut InputState, event: WindowEvent) -> (Option<(f64, f64)>, Option<DVec2>) {
		let mut editor = None;
		let capture = |message| {
			if let InputMessage::PointerMove { editor_mouse_state, .. } | InputMessage::PointerDown { editor_mouse_state, .. } = message {
				editor = Some(editor_mouse_state.editor_position);
			}
		};
		let target = input.process(&event, capture, |_| {});
		(target.map(Into::into), editor)
	}

	#[test]
	fn wraps_edges_and_corners_in_physical_pixels() {
		let mut input = input();
		assert_eq!(report(&mut input, 302., 50.), (Some((102., 50.)), Some(DVec2::new(151., 25.))));
		assert_eq!(report(&mut input, 305., 50.), (None, Some(DVec2::new(152.5, 25.))));
		assert_eq!(report(&mut input, 106., 50.), (None, Some(DVec2::new(153., 25.))));
		assert_eq!(report(&mut input, 98., 49.), (Some((298., 149.)), Some(DVec2::new(149., 24.5))));
		assert_eq!(report(&mut input, 297., 148.), (None, Some(DVec2::new(148.5, 24.))));
	}

	#[test]
	fn pauses_mid_warp_and_rebases_on_focus() {
		let mut input = input();
		let (_, anchor) = report(&mut input, 302., 80.);
		send(&mut input, WindowEvent::Focused(false));
		assert_eq!(report(&mut input, 103., 80.), (None, None));
		send(&mut input, WindowEvent::Focused(true));
		assert_eq!(report(&mut input, 120., 90.), (None, anchor));
		assert_eq!(report(&mut input, 98., 90.), (Some((298., 90.)), Some(DVec2::new(140., 40.))));
	}

	#[test]
	fn click_can_be_the_first_report_after_a_warp() {
		let mut input = input();
		report(&mut input, 302., 80.);
		let click = WindowEvent::PointerButton {
			device_id: None,
			state: ElementState::Pressed,
			position: (104., 80.).into(),
			primary: true,
			button: ButtonSource::Mouse(MouseButton::Left),
			is_macos_activation_click: false,
		};
		assert_eq!(send(&mut input, click), (None, Some(DVec2::new(152., 40.))));
	}

	#[test]
	fn ignored_warp_preserves_previous_offset_until_transform_ends() {
		let mut input = input();
		report(&mut input, 302., 80.);
		report(&mut input, 102., 80.);
		report(&mut input, 302., 80.);
		input.pointer_wrap.settle();
		assert_eq!(report(&mut input, 303., 80.), (None, Some(DVec2::new(251.5, 40.))));
		assert_eq!(report(&mut input, 320., 80.), (None, None));
		input.pointer_wrap.reset(false);
		assert_eq!(report(&mut input, 120., 80.), (None, Some(DVec2::new(60., 40.))));
	}
}
