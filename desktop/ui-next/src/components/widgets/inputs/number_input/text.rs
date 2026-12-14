use super::{Instance, NumberInputEvent};
use crate::components::widgets::inputs::field_input::FieldInputOutput;
use crate::utility_functions::decimal::parse_decimal;
use crate::utility_functions::numbers::{math_round, number_to_string, round_away_float_noise, to_fixed};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::NumberInput as Props;

pub(super) fn display_text(props: &Props, display_value: Option<f64>) -> String {
	let Some(display_value) = display_value else { return "-".to_string() };

	let decimal_places = props.display_decimal_places as usize;
	let rounding_power = 10_f64.powf(props.display_decimal_places as f64);

	let effective_value = if display_value.abs() < 1e-12_f64.min(0.5 / rounding_power) {
		0.
	} else {
		round_away_float_noise(display_value)
	};
	let unitless_display_value = math_round(effective_value * rounding_power) / rounding_power;
	let unit = un_pluralize(&props.unit, display_value);

	if unitless_display_value != effective_value {
		let sign = if unitless_display_value == 0. && effective_value < 0. { "-" } else { "" };
		return format!("{sign}{}{unit}", to_fixed(unitless_display_value, decimal_places));
	}

	format!("{}{unit}", number_text(unitless_display_value))
}

fn number_text(number: f64) -> String {
	if number.is_infinite() {
		return if number < 0. { "-∞" } else { "∞" }.to_string();
	}
	number_to_string(number)
}

fn un_pluralize(unit: &str, quantity: f64) -> &str {
	if quantity != 1. { unit } else { unit.strip_suffix('s').unwrap_or(unit) }
}

impl Instance<'_> {
	pub(super) fn text_when_focused(&self) -> String {
		if let Some(exact) = self.exact {
			return exact.text.to_string();
		}
		let Some(value) = self.props.value else { return String::new() };

		let no_floating_imprecision_text = number_text(round_away_float_noise(value));
		if self.props.unit_is_hidden_when_editing {
			no_floating_imprecision_text
		} else {
			format!("{no_floating_imprecision_text}{}", un_pluralize(&self.props.unit, value))
		}
	}

	fn on_text_changed(&mut self, text: String) {
		if let Some(exact) = self.exact {
			if let Some(typed) = parse_decimal(&text) {
				self.update_exact(typed, Some(text.trim()));
			} else {
				self.events.push(NumberInputEvent::CommitText(text));
				self.state.text = exact.text.to_string();
			}
			return;
		}

		self.events.push(NumberInputEvent::CommitText(text));

		self.state.text = display_text(self.props, self.props.value);
	}

	fn on_text_change_canceled(&mut self) {
		if let Some(exact) = self.exact {
			self.state.text = exact.text.to_string();
			return;
		}

		self.update_value(None);

		let value_or_zero = self.props.value.unwrap_or(0.);
		self.state.range_slider_value = value_or_zero;
		self.state.range_slider_value_as_rendered = value_or_zero;
	}

	pub(super) fn after_field(&mut self, output: &FieldInputOutput) {
		self.state.editing = output.editing;
		if output.editing {
			self.state.text = output.text.clone();
		}
		if let Some(text) = &output.text_changed {
			self.on_text_changed(text.clone());
		}
		if output.text_change_canceled {
			self.on_text_change_canceled();
		}
		self.state.edit_ended = output.text_changed.is_some() || output.text_change_canceled;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn text(value: f64, configure: impl FnOnce(&mut Props)) -> String {
		let mut props = Props::default();
		configure(&mut props);
		display_text(&props, Some(value))
	}

	#[test]
	fn displays_like_the_frontend() {
		assert_eq!(display_text(&Props::default(), None), "-");
		assert_eq!(text(0., |_| {}), "0");
		assert_eq!(text(-0., |_| {}), "0");
		assert_eq!(text(1.5, |_| {}), "1.5");
		assert_eq!(text(3.1, |props| props.display_decimal_places = 2), "3.1");
		assert_eq!(text(3.14259, |_| {}), "3.14");
		assert_eq!(text(3.1049, |_| {}), "3.10");
		assert_eq!(text(0.001, |_| {}), "0.00");
		assert_eq!(text(-0.001, |_| {}), "-0.00");
		assert_eq!(text(1e-13, |_| {}), "0");
		assert_eq!(text(0.1 + 0.2, |_| {}), "0.3");
		assert_eq!(text(f64::INFINITY, |_| {}), "∞");
		assert_eq!(text(f64::NEG_INFINITY, |_| {}), "-∞");
		assert_eq!(text(100., |props| props.unit = "%".to_string()), "100%");
		assert_eq!(text(1., |props| props.unit = " pixels".to_string()), "1 pixel");
		assert_eq!(text(2., |props| props.unit = " pixels".to_string()), "2 pixels");
		assert_eq!(text(2.5, |props| props.display_decimal_places = 0), "3");
	}
}
