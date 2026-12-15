use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::graph_modification_utils;
use glam::UVec2;
use graph_craft::document::NodeId;
use graphene_std::Color;

/// A dialog to allow users to set some initial options about a new document.
#[derive(Debug, Clone, Default, ExtractField)]
pub struct NewDocumentDialogMessageHandler {
	pub name: String,
	pub infinite: bool,
	pub dimensions: UVec2,
}

#[message_handler_data]
impl MessageHandler<NewDocumentDialogMessage, ()> for NewDocumentDialogMessageHandler {
	fn process_message(&mut self, message: NewDocumentDialogMessage, responses: &mut VecDeque<Message>, _: ()) {
		match message {
			NewDocumentDialogMessage::Name { name } => self.name = name,
			NewDocumentDialogMessage::Infinite { infinite } => self.infinite = infinite,
			NewDocumentDialogMessage::DimensionsX { width } => self.dimensions.x = width as u32,
			NewDocumentDialogMessage::DimensionsY { height } => self.dimensions.y = height as u32,
			NewDocumentDialogMessage::Submit => {
				responses.add(PortfolioMessage::NewDocumentWithName { name: self.name.clone() });

				if self.infinite {
					// Infinite canvas: add a locked white background layer
					graph_modification_utils::new_background_layer(0, responses);
				} else if self.dimensions.x > 0 && self.dimensions.y > 0 {
					// Finite canvas: create an artboard with the specified dimensions
					responses.add(GraphOperationMessage::NewArtboard {
						id: NodeId::new(),
						location: glam::DVec2::ZERO,
						dimensions: self.dimensions.as_dvec2(),
						background: Color::WHITE,
						clip: true,
					});
					responses.add(NavigationMessage::CanvasPan { delta: self.dimensions.as_dvec2() });
				}

				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(ViewportMessage::RepropagateUpdate);

				responses.add(DocumentMessage::DeselectAllLayers);

				responses.add(DeferMessage::AfterNavigationReady {
					messages: vec![DocumentMessage::ZoomCanvasToFitAll.into(), PortfolioMessage::AutoSaveActiveDocument.into()],
				});

				responses.add(DocumentMessage::MarkAsSaved);
			}
		}

		self.send_dialog_to_frontend(responses);
	}

	advertise_actions!(NewDocumentDialogUpdate;
	);
}

impl DialogLayoutHolder for NewDocumentDialogMessageHandler {
	const ICON: &'static str = "File";
	const TITLE: &'static str = "New Document";

	fn layout_buttons(&self) -> Layout {
		let widgets = vec![
			TextButton::new("OK")
				.emphasized(true)
				.on_update(|_| {
					DialogMessage::CloseAndThen {
						followups: vec![NewDocumentDialogMessage::Submit.into()],
					}
					.into()
				})
				.widget_instance(),
			TextButton::new("Cancel").on_update(|_| DialogMessage::Close.into()).widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for NewDocumentDialogMessageHandler {
	fn layout(&self) -> Layout {
		let name_description = "Shown on the document's tab and used as its file name when saved. If left blank, it's named \"Untitled Document\", with a number added if that's taken.";
		let name = vec![
			TextLabel::new("Name")
				.tooltip_label("Name")
				.tooltip_description(name_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(90))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			TextInput::new(&self.name)
				.tooltip_label("Name")
				.tooltip_description(name_description)
				.on_update(|text_input: &TextInput| NewDocumentDialogMessage::Name { name: text_input.value.clone() }.into())
				// Matches the 100px of both NumberInputs below plus the 4px of the Related-type separator between them
				.sizing(WidgetSizing::default().min_width(204))
				.widget_instance(),
		];

		let checkbox_id = CheckboxId::new();
		let infinite_description = "Starts with no artboard, just a locked white background layer, so the artwork isn't confined to fixed dimensions.";
		let infinite = vec![
			TextLabel::new("Infinite Canvas")
				.tooltip_label("Infinite Canvas")
				.tooltip_description(infinite_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(90))
				.for_checkbox(checkbox_id)
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			CheckboxInput::new(self.infinite)
				.tooltip_label("Infinite Canvas")
				.tooltip_description(infinite_description)
				.on_update(|checkbox_input: &CheckboxInput| NewDocumentDialogMessage::Infinite { infinite: checkbox_input.checked }.into())
				.for_label(checkbox_id)
				.widget_instance(),
		];

		let dimensions_description = "Width and height of the artboard the document starts with. If either is 0, no artboard is made.";
		let scale = vec![
			TextLabel::new("Dimensions")
				.tooltip_label("Dimensions")
				.tooltip_description(dimensions_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(90))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			NumberInput::new(Some(self.dimensions.x as f64))
				.label("W")
				.unit(" px")
				.tooltip_label("Dimensions")
				.tooltip_description(dimensions_description)
				.min(0.)
				.max((1_u64 << f64::MANTISSA_DIGITS) as f64)
				.is_integer(true)
				.disabled(self.infinite)
				.sizing(WidgetSizing::default().min_width(100))
				.on_update(|number_input: &NumberInput| NewDocumentDialogMessage::DimensionsX { width: number_input.value.unwrap() }.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			NumberInput::new(Some(self.dimensions.y as f64))
				.label("H")
				.unit(" px")
				.tooltip_label("Dimensions")
				.tooltip_description(dimensions_description)
				.min(0.)
				.max((1_u64 << f64::MANTISSA_DIGITS) as f64)
				.is_integer(true)
				.disabled(self.infinite)
				.sizing(WidgetSizing::default().min_width(100))
				.on_update(|number_input: &NumberInput| NewDocumentDialogMessage::DimensionsY { height: number_input.value.unwrap() }.into())
				.widget_instance(),
		];

		Layout(vec![LayoutGroup::row(name), LayoutGroup::row(infinite), LayoutGroup::row(scale)])
	}
}
