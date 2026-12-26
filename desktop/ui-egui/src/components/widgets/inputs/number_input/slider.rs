use super::state::RangeSliderClickDragState;
use super::style::NumberInputStyle;
use super::{Instance, NumberInputEvent};
use crate::utility_functions::numbers::math_round;
use egui::{Id, Key, Modifiers, PointerButton, Rect, Sense, Ui, Vec2, pos2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{NumberInput as Props, NumberInputMode};

fn sanitized_slider_value(props: &Props, value: f64) -> f64 {
	let (minimum, maximum) = slider_range(props);
	let in_range = value.min(maximum).max(minimum);
	if !props.is_integer {
		return in_range;
	}

	let step = if props.step > 0. { props.step } else { 1. };
	let aligned = minimum + math_round((in_range - minimum) / step) * step;
	if aligned > maximum { aligned - step } else { aligned }
}

fn slider_range(props: &Props) -> (f64, f64) {
	let minimum = props.range_min.unwrap_or(0.);
	let maximum = props.range_max.unwrap_or(1.);
	(minimum, maximum.max(minimum))
}

pub(super) fn slider_fraction(props: &Props, value: f64) -> f64 {
	let (minimum, maximum) = slider_range(props);
	if maximum <= minimum { 0. } else { ((value - minimum) / (maximum - minimum)).clamp(0., 1.) }
}

fn slider_thumb_center(rect: Rect, fraction: f64, style: &NumberInputStyle) -> f32 {
	rect.min.x + style.thumb_width / 2. + fraction as f32 * (rect.width() - style.thumb_width)
}

pub(super) fn slider_thumb_rect(rect: Rect, fraction: f64, style: &NumberInputStyle) -> Rect {
	let center = slider_thumb_center(rect, fraction, style);
	let margin = style.thumb.outer_margin;
	Rect::from_min_max(
		pos2(center - style.thumb_width / 2., rect.min.y + margin.topf()),
		pos2(center + style.thumb_width / 2., rect.max.y - margin.bottomf()),
	)
}

impl Instance<'_> {
	fn on_slider_input(&mut self, ctrl_key_down: bool) {
		const ROUNDING_MAGNITUDE: f64 = 10_000.;
		let rounded_value = math_round(self.state.range_slider_value * ROUNDING_MAGNITUDE) / ROUNDING_MAGNITUDE;

		if let Some(value) = self.current_value()
			&& (value - rounded_value).abs() < 1. / ROUNDING_MAGNITUDE
		{
			return;
		}

		let snapped_value = if ctrl_key_down || self.props.is_integer { rounded_value.round() } else { rounded_value };

		if self.state.range_slider_click_drag_state == RangeSliderClickDragState::Ready {
			self.state.range_slider_click_drag_state = RangeSliderClickDragState::Deciding;

			self.state.range_slider_value_as_rendered = self.props.value.unwrap_or(0.);
			self.state.initial_value_before_dragging = self.props.value;

			return;
		}

		if self.state.range_slider_click_drag_state == RangeSliderClickDragState::Deciding {
			self.state.range_slider_click_drag_state = RangeSliderClickDragState::Dragging;
			self.start_dragging();
		}

		self.state.range_slider_value_as_rendered = snapped_value;
		self.update_value(Some(snapped_value));
	}

	fn on_slider_pointer_up(&mut self) {
		if self.state.range_slider_click_drag_state == RangeSliderClickDragState::Deciding {
			self.state.range_slider_value = self.state.range_slider_value_as_rendered;
			self.state.focus_requested = true;
		}

		self.state.range_slider_click_drag_state = RangeSliderClickDragState::Ready;
		self.state.slider_held = false;
		self.state.changed_value = None;

		self.commit_transaction_if_in_progress();
	}

	pub(super) fn start_dragging(&mut self) {
		self.events.push(NumberInputEvent::StartHistoryTransaction);
		self.state.transaction_in_progress = true;
	}

	fn slider_abort(&mut self) {
		self.state.slider_held = false;

		if let Some(initial) = self.state.initial_value_before_dragging {
			self.state.range_slider_value_as_rendered = initial;
			self.update_value(Some(initial));
		}

		self.state.range_slider_click_drag_state = RangeSliderClickDragState::Aborted;
	}

	fn slide_to(&mut self, rect: Rect, x: f32, ctrl: bool, thumb_width: f32) {
		let fraction = f64::from(((x - rect.min.x - thumb_width / 2.) / (rect.width() - thumb_width)).clamp(0., 1.));
		let (minimum, maximum) = slider_range(self.props);
		let value = sanitized_slider_value(self.props, minimum + fraction * (maximum - minimum));
		if value != sanitized_slider_value(self.props, self.state.range_slider_value) {
			self.state.range_slider_value = value;
			self.on_slider_input(ctrl);
		}
	}

	pub(super) fn thumb_fraction(&self) -> f64 {
		slider_fraction(self.props, sanitized_slider_value(self.props, self.state.range_slider_value))
	}

	pub(super) fn slider_interactions(&mut self, ui: &Ui, rect: Rect, id: Id) -> bool {
		let (primary_pressed, primary_down, primary_released, secondary_down, secondary_pressed, any_down, moved, pointer, ctrl) = ui.input(|input| {
			(
				input.pointer.primary_pressed(),
				input.pointer.primary_down(),
				input.pointer.primary_released(),
				input.pointer.secondary_down(),
				input.pointer.button_pressed(PointerButton::Secondary),
				input.pointer.any_down(),
				input.pointer.delta() != Vec2::ZERO,
				input.pointer.latest_pos(),
				input.modifiers.ctrl,
			)
		});

		let slider_state = self.state.range_slider_click_drag_state;
		if matches!(slider_state, RangeSliderClickDragState::Deciding | RangeSliderClickDragState::Dragging) {
			let right_click = if slider_state == RangeSliderClickDragState::Dragging { secondary_down } else { secondary_pressed };
			if ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) || right_click {
				self.slider_abort();
			}
		}

		if self.state.range_slider_click_drag_state == RangeSliderClickDragState::Aborted && !any_down {
			self.state.range_slider_click_drag_state = RangeSliderClickDragState::Ready;
			self.state.changed_value = None;
			self.commit_transaction_if_in_progress();
		}

		if self.props.mode != NumberInputMode::Range || !self.present() || self.state.editing || self.props.disabled {
			return false;
		}

		let response = ui.interact(rect, id.with("slider"), Sense::click_and_drag());
		let aborted = self.state.range_slider_click_drag_state == RangeSliderClickDragState::Aborted;
		let style = self.style(ui, response.hovered());

		let mut just_pressed = false;
		if primary_pressed && response.hovered() && !aborted && !self.state.slider_held {
			self.state.slider_held = true;
			just_pressed = true;
			self.state.changed_value = None;

			if let Some(pointer) = pointer
				&& !slider_thumb_rect(rect, self.thumb_fraction(), &style).contains(pointer)
			{
				self.slide_to(rect, pointer.x, ctrl, style.thumb_width);
			}
		}

		if self.state.slider_held {
			if moved
				&& !just_pressed
				&& let Some(pointer) = pointer
			{
				self.slide_to(rect, pointer.x, ctrl, style.thumb_width);
			}
			if primary_released || !primary_down {
				self.on_slider_pointer_up();
				ui.ctx().request_repaint();
			}
		}

		response.hovered() || self.state.slider_held
	}
}

#[cfg(test)]
mod tests {
	use super::super::tests::instance;
	use super::*;

	#[test]
	fn slider_snaps_to_steps_for_integers() {
		let props = Props {
			range_min: Some(0.),
			range_max: Some(10.),
			is_integer: true,
			step: 3.,
			..Default::default()
		};
		assert_eq!(sanitized_slider_value(&props, 4.4), 3.);
		assert_eq!(sanitized_slider_value(&props, 10.), 9.);
		assert_eq!(sanitized_slider_value(&props, -5.), 0.);
		assert_eq!(sanitized_slider_value(&Props { step: 0., ..props }, 4.4), 4.);
	}

	#[test]
	fn a_slider_press_waits_to_drag_or_edit() {
		let props = Props {
			value: Some(0.2),
			mode: NumberInputMode::Range,
			..Default::default()
		};
		let mut instance = instance(&props);

		instance.state.range_slider_value = 0.8;
		instance.on_slider_input(false);
		instance.on_slider_pointer_up();
		assert!(instance.events.is_empty());
		assert!(instance.state.focus_requested);
		assert_eq!(instance.state.range_slider_value, 0.2);

		instance.state.range_slider_value = 0.8;
		instance.on_slider_input(false);
		instance.state.range_slider_value = 0.9;
		instance.on_slider_input(false);
		instance.on_slider_pointer_up();
		assert_eq!(
			instance.events,
			[NumberInputEvent::StartHistoryTransaction, NumberInputEvent::Value(0.9), NumberInputEvent::CommitHistoryTransaction]
		);
	}
}
