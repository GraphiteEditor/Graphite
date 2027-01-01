use super::field_input::{self, FieldInput, FieldInputProps};
use crate::components::layout::flex::FlexItem;
use crate::stores::tooltip::TooltipContent;
use egui::{Id, Response, Ui, Widget};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::TextInput as Props;

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let width = field_input::natural_width(
		ui,
		&FieldInputProps {
			value: &props.value,
			label: props.label.as_deref(),
			placeholder: props.placeholder.as_deref(),
			..Default::default()
		},
	);
	FlexItem { shrink: 0., ..FlexItem::grow(width) }.with_sizing(&props.sizing)
}

pub(crate) struct TextInput<'a> {
	id: Id,
	props: &'a Props,
	text: &'a mut String,
}

impl<'a> TextInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props, text: &'a mut String) -> Self {
		Self { id, props, text }
	}
}

impl Widget for TextInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props, text } = self;
		let output = FieldInput::new(
			id,
			FieldInputProps {
				value: &props.value,
				editing_value: Some(&props.value),
				label: props.label.as_deref(),
				placeholder: props.placeholder.as_deref(),
				disabled: props.disabled,
				narrow: props.narrow,
				centered: props.centered,
				select_all: true,
				tooltip: TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut),
				..Default::default()
			},
		)
		.show(ui);

		let mut response = output.response;
		if let Some(changed) = output.text_changed
			&& changed != props.value
		{
			*text = changed;
			response.mark_changed();
		}
		response
	}
}
