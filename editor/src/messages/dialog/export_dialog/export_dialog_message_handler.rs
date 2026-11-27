use crate::messages::frontend::utility_types::{ExportBounds, FileType};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::prelude::*;

#[derive(ExtractField)]
pub struct ExportDialogMessageContext<'a> {
	pub portfolio: &'a PortfolioMessageHandler,
}

/// A dialog to allow users to customize their file export.
#[derive(Debug, Clone, ExtractField)]
pub struct ExportDialogMessageHandler {
	pub file_type: FileType,
	pub scale_factor: f64,
	pub bounds: ExportBounds,
	/// Exports text as the outlines of its glyphs, rather than as text that stays editable with its fonts embedded.
	pub text_as_outlines: bool,
	pub artboards: HashMap<LayerNodeIdentifier, String>,
	pub has_selection: bool,
}

impl Default for ExportDialogMessageHandler {
	fn default() -> Self {
		Self {
			file_type: Default::default(),
			scale_factor: 1.,
			bounds: Default::default(),
			text_as_outlines: false,
			artboards: Default::default(),
			has_selection: false,
		}
	}
}

#[message_handler_data]
impl MessageHandler<ExportDialogMessage, ExportDialogMessageContext<'_>> for ExportDialogMessageHandler {
	fn process_message(&mut self, message: ExportDialogMessage, responses: &mut VecDeque<Message>, context: ExportDialogMessageContext) {
		let ExportDialogMessageContext { portfolio } = context;

		match message {
			ExportDialogMessage::FileType { file_type } => self.file_type = file_type,
			ExportDialogMessage::ScaleFactor { factor } => self.scale_factor = factor,
			ExportDialogMessage::ExportBounds { bounds } => self.bounds = bounds,
			ExportDialogMessage::TextAsOutlines { outlines } => self.text_as_outlines = outlines,

			ExportDialogMessage::Submit => {
				// Fall back to "All Artwork" if "Selection" was chosen but nothing is currently selected
				let bounds = if !self.has_selection && self.bounds == ExportBounds::Selection {
					ExportBounds::AllArtwork
				} else {
					self.bounds
				};

				let artboard_name = match bounds {
					ExportBounds::Artboard(layer) => self.artboards.get(&layer).cloned(),
					_ => None,
				};
				responses.add_front(PortfolioMessage::SubmitDocumentExport {
					name: portfolio.active_document().map(|document| document.name.clone()).unwrap_or_default(),
					file_type: self.file_type,
					scale_factor: self.scale_factor,
					bounds,
					text_as_outlines: self.text_as_outlines,
					artboard_name,
					artboard_count: self.artboards.len(),
				})
			}
		}

		self.send_dialog_to_frontend(responses);
	}

	advertise_actions!(ExportDialogUpdate;
	);
}

impl DialogLayoutHolder for ExportDialogMessageHandler {
	const ICON: &'static str = "File";
	const TITLE: &'static str = "Export";

	fn layout_buttons(&self) -> Layout {
		let widgets = vec![
			TextButton::new("Export")
				.emphasized(true)
				.on_update(|_| {
					DialogMessage::CloseAndThen {
						followups: vec![ExportDialogMessage::Submit.into()],
					}
					.into()
				})
				.widget_instance(),
			TextButton::new("Cancel").on_update(|_| DialogMessage::Close.into()).widget_instance(),
		];

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

impl LayoutHolder for ExportDialogMessageHandler {
	fn layout(&self) -> Layout {
		// The vector types, then the raster ones
		let file_types = [
			vec![(FileType::Svg, "SVG"), (FileType::Pdf, "PDF")],
			vec![
				(FileType::Png, "PNG"),
				(FileType::Jpg, "JPG"),
				(FileType::Webp, "WEBP"),
				(FileType::Tiff, "TIFF"),
				(FileType::Bmp, "BMP"),
				(FileType::Tga, "TGA"),
				(FileType::Ico, "ICO"),
			],
		];
		let selected_index = file_types.iter().flatten().position(|(file_type, _)| *file_type == self.file_type);
		let entries = file_types
			.into_iter()
			.map(|section| {
				section
					.into_iter()
					.map(|(file_type, name)| {
						MenuListEntry::new(format!("{file_type:?}"))
							.label(name)
							.on_commit(move |_| ExportDialogMessage::FileType { file_type }.into())
					})
					.collect()
			})
			.collect();

		let file_type_description =
			"SVG and PDF keep vector shapes resolution independent, though any raster images are embedded at their own resolution. The other formats are raster images rendered at the scale factor.";
		let export_type = vec![
			TextLabel::new("File Type")
				.tooltip_label("File Type")
				.tooltip_description(file_type_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			DropdownInput::new(entries)
				.selected_index(selected_index.map(|index| index as u32))
				.tooltip_label("File Type")
				.tooltip_description(file_type_description)
				.sizing(WidgetSizing::default().min_width(200))
				.widget_instance(),
		];

		let scale_factor_description = match self.file_type {
			FileType::Pdf => "Resolution of the images of effects and other content a PDF can't draw itself, where 1 is 300 DPI.",
			_ => "Multiplies the pixel width and height of a raster export, where 1 gives one pixel per document unit.",
		};
		let resolution = vec![
			TextLabel::new("Scale Factor")
				.tooltip_label("Scale Factor")
				.tooltip_description(scale_factor_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			NumberInput::new(Some(self.scale_factor))
				.unit("")
				.min(0.)
				.max((1_u64 << f64::MANTISSA_DIGITS) as f64)
				.increment_step(0.5)
				.disabled(self.file_type == FileType::Svg)
				.tooltip_label("Scale Factor")
				.tooltip_description(scale_factor_description)
				.on_update(|number_input: &NumberInput| ExportDialogMessage::ScaleFactor { factor: number_input.value.unwrap() }.into())
				.sizing(WidgetSizing::default().min_width(200))
				.widget_instance(),
		];

		let standard_bounds = vec![
			(ExportBounds::AllArtwork, "All Artwork".to_string(), false),
			(ExportBounds::Selection, "Selection".to_string(), !self.has_selection),
		];
		let artboards = self.artboards.iter().map(|(&layer, name)| (ExportBounds::Artboard(layer), name.to_string(), false)).collect();
		let choices = [standard_bounds, artboards];

		// Fall back to "All Artwork" if "Selection" was chosen but nothing is currently selected
		let current_bounds = if !self.has_selection && self.bounds == ExportBounds::Selection {
			ExportBounds::AllArtwork
		} else {
			self.bounds
		};
		let index = choices.iter().flatten().position(|(bounds, _, _)| *bounds == current_bounds).unwrap_or(0);

		let mut entries = choices
			.into_iter()
			.map(|choice| {
				choice
					.into_iter()
					.map(|(bounds, name, disabled)| {
						MenuListEntry::new(format!("{bounds:?}"))
							.label(name)
							.on_commit(move |_| ExportDialogMessage::ExportBounds { bounds }.into())
							.disabled(disabled)
					})
					.collect::<Vec<_>>()
			})
			.collect::<Vec<_>>();

		if entries[1].is_empty() {
			entries.remove(1);
		}

		let bounds_description = "The area that gets exported. All Artwork and Selection grow to include strokes and effects reaching past the layers, while an artboard exports exactly its own area.";
		let export_area = vec![
			TextLabel::new("Bounds")
				.tooltip_label("Bounds")
				.tooltip_description(bounds_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			DropdownInput::new(entries)
				.selected_index(Some(index as u32))
				.tooltip_label("Bounds")
				.tooltip_description(bounds_description)
				.widget_instance(),
		];

		// Only vector formats keep text as text, which raster formats draw as pixels either way
		let keeps_text = self.file_type.is_vector();
		let text = vec![
			TextLabel::new("Text").table_align(true).sizing(WidgetSizing::fixed(100)).widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			RadioInput::new(vec![
				RadioEntryData::new("Editable")
					.label("Editable")
					.tooltip_label("Editable")
					.tooltip_description("Keeps text as text, with the fonts it uses embedded, so it stays editable and selectable.")
					.on_update(|_| ExportDialogMessage::TextAsOutlines { outlines: false }.into()),
				RadioEntryData::new("Outlines")
					.label("Outlines")
					.tooltip_label("Outlines")
					.tooltip_description("Converts text into the paths of its glyphs, which look the same anywhere without needing its fonts.")
					.on_update(|_| ExportDialogMessage::TextAsOutlines { outlines: true }.into()),
			])
			.selected_index(Some(self.text_as_outlines as u32))
			.disabled(!keeps_text)
			.widget_instance(),
		];

		Layout(vec![LayoutGroup::row(export_type), LayoutGroup::row(resolution), LayoutGroup::row(export_area), LayoutGroup::row(text)])
	}
}
