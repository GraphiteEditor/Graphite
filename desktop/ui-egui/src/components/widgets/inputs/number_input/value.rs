use super::state::RangeSliderClickDragState;
use super::text::display_text;
use super::{Instance, NumberInputEvent};
use crate::utility_functions::decimal::{Decimal, Digit, clamped_digit, compare_decimal, format_decimal, parse_decimal};
use crate::utility_functions::numbers::number_to_string;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::NumberInput as Props;
use std::cmp::Ordering;

pub(super) fn within_limits(props: &Props, value: f64) -> f64 {
	let value = props.min.map_or(value, |min| value.max(min));
	props.max.map_or(value, |max| value.min(max))
}

impl Instance<'_> {
	pub(super) fn watch_value(&mut self) {
		if self.state.range_slider_click_drag_state == RangeSliderClickDragState::Dragging {
			return;
		}

		if self.exact.is_some() {
			return;
		}

		let Some(value) = self.props.value else {
			self.state.text = "-".to_string();
			return;
		};

		self.state.range_slider_value = value;
		self.state.range_slider_value_as_rendered = value;

		self.state.text = display_text(self.props, Some(within_limits(self.props, value)));
	}

	pub(super) fn update_value(&mut self, new_value: Option<f64>) -> Option<f64> {
		let old_value = self.props.value.map(|value| if self.props.is_integer { value.round() } else { value });
		let mut new_value_validated = new_value.or(old_value);

		if let Some(validated) = &mut new_value_validated {
			*validated = within_limits(self.props, *validated);

			if self.props.is_integer {
				*validated = validated.round();
			}

			self.state.range_slider_value = *validated;
			self.state.range_slider_value_as_rendered = *validated;
		}

		self.state.text = display_text(self.props, new_value_validated);

		if new_value.is_some()
			&& let Some(validated) = new_value_validated
		{
			self.events.push(NumberInputEvent::Value(validated));
			self.state.changed_value = Some(validated);
		}

		new_value_validated
	}

	pub(super) fn update_exact(&mut self, decimal: Decimal, written: Option<&str>) -> Decimal {
		let bound = |limit: Option<f64>| limit.and_then(|limit| parse_decimal(&number_to_string(limit)));

		let mut held = decimal.clone();
		if let Some(lower) = bound(self.props.min)
			&& compare_decimal(&held, &lower) == Ordering::Less
		{
			held = lower;
		}
		if let Some(upper) = bound(self.props.max)
			&& compare_decimal(&held, &upper) == Ordering::Greater
		{
			held = upper;
		}

		let exact = self.exact.map(|exact| exact.text);
		let equals_held = |other: &Decimal| compare_decimal(&held, other) == Ordering::Equal;
		self.state.text = if let Some(written) = written.filter(|_| equals_held(&decimal)) {
			written.to_string()
		} else if let Some(exact) = exact.filter(|exact| parse_decimal(exact).is_some_and(|current| equals_held(&current))) {
			exact.to_string()
		} else {
			format_decimal(&held)
		};

		if Some(self.state.text.as_str()) != exact {
			self.events.push(NumberInputEvent::ExactValue(self.state.text.clone()));
		}
		held
	}

	pub(super) fn use_shown_digit(&mut self) -> Digit {
		let shown = clamped_digit(&self.state.text, self.digit());
		if shown != self.digit() {
			self.events.push(NumberInputEvent::Digit(shown));
		}
		shown
	}
}
