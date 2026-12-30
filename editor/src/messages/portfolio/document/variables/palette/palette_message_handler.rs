use graph_craft::document::value::TaggedValue;
use graphene_std::Color;
use graphene_std::vector::style::FillChoice;
use variable_types::{PaletteEntry, PaletteId, VariableEntry, VariableId, VariableValues};

use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

#[derive(ExtractField)]
pub struct PaletteMessageContext<'a> {
	pub palette_open: bool,
	pub values: &'a VariableValues,
}

#[derive(Debug, Clone, PartialEq, Default, ExtractField)]
pub struct PaletteMessageHandler {
	// At any moment in time at least one palette should be open in the palette section
	pub active_palette: Option<PaletteId>,
}

#[message_handler_data]
impl MessageHandler<PaletteMessage, PaletteMessageContext<'_>> for PaletteMessageHandler {
	fn process_message(&mut self, message: PaletteMessage, responses: &mut VecDeque<Message>, context: PaletteMessageContext<'_>) {
		let PaletteMessageContext { palette_open, values } = context;
		match message {
			PaletteMessage::Refresh => {
				if !palette_open {
					return;
				}

				self.refresh_palette(values, responses);
			}
			PaletteMessage::ActivePaletteChanged { id } => {
				self.active_palette = Some(id);
				responses.add(PaletteMessage::Refresh);
			}
		}
	}

	fn actions(&self) -> ActionList {
		actions!(PaletteMessage;)
	}
}

fn untitled_variable() -> String {
	"Untitled color".to_string()
}

fn untitled_palette() -> String {
	"Untitled Palette".to_string()
}

impl PaletteMessageHandler {
	fn display_palette(values: &VariableValues, id: PaletteId, entry: &PaletteEntry) -> [LayoutGroup; 2] {
		let PaletteEntry { name, columns, .. } = entry;
		let header_row = vec![
			TextLabel::new(name.clone().unwrap_or_else(untitled_palette))
				.sizing(WidgetSizing::default().grow(true))
				.widget_instance(),
			TextInput::new(name.clone().unwrap_or_else(untitled_palette))
				.on_update(move |input: &TextInput| {
					VariableMessage::SetPaletteName {
						id: id,
						name: Some(input.value.clone()).filter(|name| !name.is_empty()),
					}
					.into()
				})
				.widget_instance(),
		];

		let mut members: Vec<_> = values
			.variables
			.iter()
			.filter_map(|(&id, entry)| match entry.value() {
				TaggedValue::Color(color) => Some((id, *color, entry)),
				_ => None,
			})
			.filter(|(_, _, entry)| entry.palette.is_none_or(|palette| palette == id))
			.collect();

		// Order by the position, falling back to the id to ensure consistency when several variables have the same position
		members.sort_by_key(|(id, _, entry)| (entry.position.unwrap_or(u64::MAX), *id));

		let columns = columns.unwrap_or(5) as _;
		let display_row = |data: &[(VariableId, Color, &VariableEntry)]| {
			let mut row = vec![Separator::new(SeparatorStyle::Related).widget_instance(); columns];
			for (index, &(id, color, entry)) in data.into_iter().enumerate() {
				row[index] = ColorInput::new(FillChoice::Solid(color.into()))
					.narrow(true)
					.tooltip_label(entry.name.clone().unwrap_or_else(untitled_variable))
					.on_update(move |input| {
						input.value.as_solid().map_or(Message::NoOp, |color| {
							let value = TaggedValue::Color(color.into());
							VariableMessage::SetVariableValue { id, value }.into()
						})
					})
					.widget_instance();
			}
			row
		};
		let table_rows: Vec<_> = members.chunks(columns).map(display_row).collect();

		[LayoutGroup::row(header_row), LayoutGroup::table(table_rows, true)]
	}
	fn refresh_palette(&self, values: &VariableValues, responses: &mut VecDeque<Message>) {
		let mut widgets = Vec::new();

		if let Some(id) = self.active_palette
			&& let Some(entry) = values.palettes.get(&id)
		{
			widgets.extend(Self::display_palette(values, id, entry));
		} else {
			widgets.push(LayoutGroup::row(vec![]));
			widgets.push(LayoutGroup::row(vec![
				Separator::new(SeparatorStyle::Unrelated).widget_instance(),
				TextLabel::new("Import your desired palettes to get started")
					.multiline(true)
					.center_align(true)
					.disabled(true)
					.widget_instance(),
				Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			]));
		}

		let mut ordered_palettes: Vec<_> = values.palettes.iter().collect();

		// Order by the position, falling back to the id to ensure consistency when several palettes have the same position
		ordered_palettes.sort_by_key(|&(&id, entry)| (entry.position.unwrap_or(u64::MAX), id));

		let available_palettes: Vec<MenuListEntry> = ordered_palettes
			.iter()
			.map(|&(&id, entry)| {
				MenuListEntry::new(id.to_string())
					.label(entry.name.clone().unwrap_or_else(untitled_palette))
					.on_commit(move |_| PaletteMessage::ActivePaletteChanged { id }.into())
			})
			.collect();

		let left_bottom_bar = LayoutGroup::row(vec![
			DropdownInput::new(vec![available_palettes])
				.selected_index(self.active_palette.and_then(|palette| ordered_palettes.iter().position(|&(&id, _)| palette == id)).map(|n| n as u32))
				.tooltip_label("Palette")
				.tooltip_description("Select a default entry or import a palette file to attach to the artwork")
				.menu_direction(Some(MenuDirection::Top))
				.widget_instance(),
		]);

		let right_bottom_bar = LayoutGroup::row(vec![
			IconButton::new("Add", 24)
				.tooltip_label("Add Palette")
				.on_update(|_| IngestMessage::ImportPalette.into())
				.widget_instance(),
		]);

		responses.add(LayoutMessage::SendLayout {
			layout: Layout(widgets),
			layout_target: LayoutTarget::Palette,
		});
		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![left_bottom_bar]),
			layout_target: LayoutTarget::PalettePanelBottomLeftBar,
		});
		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![right_bottom_bar]),
			layout_target: LayoutTarget::PalettePanelBottomRightBar,
		});
	}
}
