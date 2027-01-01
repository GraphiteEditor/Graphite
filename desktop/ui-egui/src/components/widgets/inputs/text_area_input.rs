use super::field_input::{self, FieldInput, FieldInputProps};
use crate::components::layout::flex::FlexItem;
use crate::stores::tooltip::TooltipContent;
use egui::{Id, Response, Ui, Widget};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::TextAreaInput as Props;

pub(crate) fn flex(ui: &Ui, _props: &Props) -> FlexItem {
	FlexItem::grow(field_input::textarea_natural_size(ui).x)
}

pub(crate) fn height(ui: &Ui, id: Id) -> f32 {
	field_input::textarea_height(ui, id, field_input::textarea_natural_size(ui).y)
}

pub(crate) struct TextAreaInput<'a> {
	id: Id,
	props: &'a Props,
	text: &'a mut String,
	fills_panel: bool,
}

impl<'a> TextAreaInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props, text: &'a mut String) -> Self {
		Self { id, props, text, fills_panel: false }
	}

	pub(crate) fn fills_panel(mut self, fills_panel: bool) -> Self {
		self.fills_panel = fills_panel;
		self
	}
}

impl Widget for TextAreaInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props, text, fills_panel } = self;
		let output = FieldInput::new(
			id,
			FieldInputProps {
				value: &props.value,
				label: props.label.as_deref(),
				disabled: props.disabled,
				monospace: props.monospace,
				textarea: true,
				fills_panel,
				tooltip: TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut),
				..Default::default()
			},
		)
		.show(ui);

		let mut response = output.response;
		if let Some(changed) = output.text_changed {
			*text = changed;
			response.mark_changed();
		}
		response
	}
}
