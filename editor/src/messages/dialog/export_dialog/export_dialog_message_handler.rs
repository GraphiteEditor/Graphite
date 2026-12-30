use crate::messages::frontend::utility_types::{ExportBounds, FileType};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document_export::utility_types::{ExportConfig, ExportFrames};
use crate::messages::prelude::*;
use graphene_std::renderer::pdf::{DEFAULT_PIXELS_PER_INCH, DEFERRED_IMAGE_DPI};

#[derive(ExtractField)]
pub struct ExportDialogMessageContext<'a> {
	pub portfolio: &'a PortfolioMessageHandler,
}

/// A dialog to allow users to customize their file export.
#[derive(Debug, Clone, ExtractField)]
pub struct ExportDialogMessageHandler {
	pub file_type: FileType,
	/// How many pixels a raster export gives each document unit.
	pub scale_factor: f64,
	/// How many of the document's pixels span an inch of paper in a PDF export.
	pub page_resolution: f64,
	/// The resolution, in pixels per inch of paper, of the images in a PDF export.
	pub raster_resolution: f64,
	pub bounds: ExportBounds,
	/// Whether the bounds were picked in the dialog, rather than left at the default of the file type, which a change of file type replaces.
	pub bounds_chosen: bool,
	/// Exports text as the outlines of its glyphs, rather than as text that stays editable with its fonts embedded.
	pub text_as_outlines: bool,
	/// The moment of the animation to export from, in seconds from its start.
	pub start_time: f64,
	/// How many seconds of the animation to export, where zero exports only the moment it starts from.
	pub duration: f64,
	/// How many frames to export for each second of the duration.
	pub frame_rate: f64,
	/// Whether the advanced options are shown.
	pub advanced_expanded: bool,
	/// Each artboard with its name, from the top of the Layers panel down.
	pub artboards: Vec<(LayerNodeIdentifier, String)>,
	pub has_selection: bool,
}

impl Default for ExportDialogMessageHandler {
	fn default() -> Self {
		Self {
			file_type: Default::default(),
			scale_factor: 1.,
			page_resolution: DEFAULT_PIXELS_PER_INCH,
			raster_resolution: DEFERRED_IMAGE_DPI,
			bounds: Default::default(),
			bounds_chosen: false,
			text_as_outlines: false,
			start_time: 0.,
			duration: 0.,
			frame_rate: 30.,
			advanced_expanded: false,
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
			ExportDialogMessage::FileType { file_type } => {
				self.file_type = file_type;
				if !self.bounds_chosen {
					self.bounds = self.default_bounds();
				}
			}
			ExportDialogMessage::ScaleFactor { factor } => self.scale_factor = factor,
			ExportDialogMessage::PageResolution { pixels_per_inch } => self.page_resolution = pixels_per_inch,
			ExportDialogMessage::RasterResolution { pixels_per_inch } => self.raster_resolution = pixels_per_inch,
			ExportDialogMessage::ExportBounds { bounds } => {
				self.bounds = bounds;
				self.bounds_chosen = true;
			}
			ExportDialogMessage::TextAsOutlines { outlines } => self.text_as_outlines = outlines,
			ExportDialogMessage::StartTime { seconds } => self.start_time = seconds,
			ExportDialogMessage::Duration { seconds } => self.duration = seconds,
			ExportDialogMessage::FrameRate { frames_per_second } => self.frame_rate = frames_per_second,
			ExportDialogMessage::ToggleAdvanced => self.advanced_expanded = !self.advanced_expanded,

			ExportDialogMessage::Submit => {
				let bounds = self.current_bounds();

				let artboard_name = match bounds {
					ExportBounds::Artboard(layer) => self.artboards.iter().find(|(artboard, _)| *artboard == layer).map(|(_, name)| name.clone()),
					_ => None,
				};

				// The dialog closes before the export runs, so a dialog reporting that the export failed stays open
				responses.add(DialogMessage::Close);
				let config = ExportConfig {
					name: portfolio.active_document().map(|document| document.name.clone()).unwrap_or_default(),
					file_type: self.file_type,
					scale_factor: match self.file_type {
						FileType::Pdf => self.raster_resolution / DEFERRED_IMAGE_DPI,
						FileType::Svg => 1.,
						_ => self.scale_factor,
					},
					page_resolution: (self.file_type == FileType::Pdf).then_some(self.page_resolution),
					bounds,
					text_as_outlines: self.text_as_outlines,
					frames: self.frames(),
					artboard_name,
					// Counting the artboards that aren't offered too, so which are hidden doesn't change the file's name
					artboard_count: portfolio.active_document().map_or(0, |document| document.artboard_names().len()),
				};
				responses.add(DocumentExportMessage::Submit { config });
				return;
			}
		}

		self.send_dialog_to_frontend(responses);
	}

	advertise_actions!(ExportDialogUpdate;
	);
}

impl ExportDialogMessageHandler {
	/// The bounds a file type starts with: each artboard as its own page for a PDF, or otherwise all the artwork.
	pub fn default_bounds(&self) -> ExportBounds {
		if self.file_type == FileType::Pdf { ExportBounds::AllArtboards } else { ExportBounds::AllArtwork }
	}

	fn frames(&self) -> ExportFrames {
		ExportFrames::sequence(self.start_time, self.duration, self.frame_rate)
	}

	/// The chosen bounds, falling back to the default and then "All Artwork" in place of a choice that isn't currently available.
	fn current_bounds(&self) -> ExportBounds {
		let available = |bounds: &ExportBounds| match bounds {
			ExportBounds::Selection => self.has_selection,
			ExportBounds::AllArtboards => self.file_type == FileType::Pdf && !self.artboards.is_empty(),
			ExportBounds::AllArtwork | ExportBounds::Artboard(_) => true,
		};
		[self.bounds, self.default_bounds()].into_iter().find(available).unwrap_or(ExportBounds::AllArtwork)
	}
}

impl DialogLayoutHolder for ExportDialogMessageHandler {
	const ICON: &'static str = "File";
	const TITLE: &'static str = "Export";

	fn layout_buttons(&self) -> Layout {
		let widgets = vec![
			TextButton::new("Export").emphasized(true).on_update(|_| ExportDialogMessage::Submit.into()).widget_instance(),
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

		let (resolution_label, resolution_description) = match self.file_type {
			FileType::Pdf => (
				"Raster Resolution",
				"How finely effects and other content a PDF can't draw itself are rendered, in pixels per inch of paper. Shapes and text stay sharp at any size, and the size of the page doesn't change.",
			),
			_ => ("Scale Factor", "Multiplies the pixel width and height of a raster export, where 1 gives one pixel per document unit."),
		};
		let resolution_input = match self.file_type {
			FileType::Pdf => NumberInput::new(Some(self.raster_resolution))
				.unit(" PPI")
				.min(1.)
				.increment_step(50.)
				.on_update(|number_input: &NumberInput| {
					ExportDialogMessage::RasterResolution {
						pixels_per_inch: number_input.value.unwrap(),
					}
					.into()
				}),
			_ => NumberInput::new(Some(self.scale_factor))
				.unit("")
				.min(0.)
				.increment_step(0.5)
				.disabled(self.file_type == FileType::Svg)
				.on_update(|number_input: &NumberInput| ExportDialogMessage::ScaleFactor { factor: number_input.value.unwrap() }.into()),
		};
		let resolution = vec![
			TextLabel::new(resolution_label)
				.tooltip_label(resolution_label)
				.tooltip_description(resolution_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			resolution_input
				.max((1_u64 << f64::MANTISSA_DIGITS) as f64)
				.tooltip_label(resolution_label)
				.tooltip_description(resolution_description)
				.sizing(WidgetSizing::default().min_width(200))
				.widget_instance(),
		];

		let page_resolution_description = "How many of the document's pixels span an inch of paper, which sets the size the page prints at. At 96 PPI, 960 pixels are 10 inches wide.";
		let page_resolution = vec![
			TextLabel::new("Page Resolution")
				.tooltip_label("Page Resolution")
				.tooltip_description(page_resolution_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			NumberInput::new(Some(self.page_resolution))
				.unit(" PPI")
				.min(1.)
				.max(100_000.)
				.tooltip_label("Page Resolution")
				.tooltip_description(page_resolution_description)
				.on_update(|number_input: &NumberInput| {
					ExportDialogMessage::PageResolution {
						pixels_per_inch: number_input.value.unwrap_or(DEFAULT_PIXELS_PER_INCH),
					}
					.into()
				})
				.sizing(WidgetSizing::default().min_width(200))
				.widget_instance(),
		];

		let standard_bounds = vec![
			(ExportBounds::AllArtwork, "All Artwork".to_string(), false),
			(ExportBounds::Selection, "Selection".to_string(), !self.has_selection),
		];
		// Only a PDF can hold every artboard, each as its own page
		let all_artboards = (!self.artboards.is_empty()).then(|| (ExportBounds::AllArtboards, "All Artboards".to_string(), self.file_type != FileType::Pdf));
		let artboards = self.artboards.iter().map(|(layer, name)| (ExportBounds::Artboard(*layer), name.to_string(), false));
		let choices = [standard_bounds, all_artboards.into_iter().chain(artboards).collect()];

		let current_bounds = self.current_bounds();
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

		let bounds_description = "The area that gets exported. All Artwork and Selection grow to include strokes and effects reaching past the layers, while an artboard exports exactly its own area. All Artboards puts each on its own page of a PDF.";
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

		let advanced = vec![
			TextLabel::new("").table_align(true).sizing(WidgetSizing::fixed(100)).widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			ParameterChainToggle::new("Advanced")
				.expanded(self.advanced_expanded)
				.tooltip_label("Advanced")
				.tooltip_description("Shows or hides the less common export options.")
				.on_update(|_| ExportDialogMessage::ToggleAdvanced.into())
				.widget_instance(),
		];

		let outline_text_description = "
			Converts text in an SVG or PDF into the paths of its letters, which look the same anywhere without needing the font. Otherwise, text stays editable and selectable, with its fonts embedded.\n\
			\n\
			Text only stays editable if the graph doesn't already convert it to vector shapes. New text layers do that with a 'Text to Vector' node, so remove it from a layer to export its text as editable.
			"
		.trim();
		let checkbox_id = CheckboxId::new();
		let outline_text = vec![
			TextLabel::new("Outline Text")
				.tooltip_label("Outline Text")
				.tooltip_description(outline_text_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.for_checkbox(checkbox_id)
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			CheckboxInput::new(self.text_as_outlines)
				// Only vector formats keep text as text, which raster formats draw as pixels either way
				.disabled(!self.file_type.is_vector())
				.tooltip_label("Outline Text")
				.tooltip_description(outline_text_description)
				.on_update(|checkbox_input: &CheckboxInput| ExportDialogMessage::TextAsOutlines { outlines: checkbox_input.checked }.into())
				.for_label(checkbox_id)
				.widget_instance(),
		];

		let start_time_description = "The moment of the animation to export from, counted from its start. This only matters for artwork that changes as the animation plays.";
		let start_time = vec![
			TextLabel::new("Start Time")
				.tooltip_label("Start Time")
				.tooltip_description(start_time_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			NumberInput::new(Some(self.start_time))
				.unit(" s")
				.min(0.)
				.tooltip_label("Start Time")
				.tooltip_description(start_time_description)
				.on_update(|number_input: &NumberInput| {
					ExportDialogMessage::StartTime {
						seconds: number_input.value.unwrap_or_default(),
					}
					.into()
				})
				.sizing(WidgetSizing::default().min_width(200))
				.widget_instance(),
		];

		let duration_description = "Length of the animation to export as an image sequence, rounded to whole frames.";
		let duration = vec![
			TextLabel::new("Duration")
				.tooltip_label("Duration")
				.tooltip_description(duration_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			NumberInput::new(Some(self.duration))
				.unit(" s")
				.min(0.)
				.max(86_400.)
				.tooltip_label("Duration")
				.tooltip_description(duration_description)
				.on_update(|number_input: &NumberInput| {
					ExportDialogMessage::Duration {
						seconds: number_input.value.unwrap_or_default(),
					}
					.into()
				})
				.sizing(WidgetSizing::default().min_width(200))
				.widget_instance(),
		];

		let frame_rate_description = "How many frames to export for each second of the duration.";
		let frame_rate = vec![
			TextLabel::new("Frame Rate")
				.tooltip_label("Frame Rate")
				.tooltip_description(frame_rate_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			NumberInput::new(Some(self.frame_rate))
				.unit(" FPS")
				.min(0.01)
				.max(1000.)
				.display_decimal_places(3)
				.disabled(self.duration <= 0.)
				.tooltip_label("Frame Rate")
				.tooltip_description(frame_rate_description)
				.on_update(|number_input: &NumberInput| {
					ExportDialogMessage::FrameRate {
						frames_per_second: number_input.value.unwrap_or_default(),
					}
					.into()
				})
				.sizing(WidgetSizing::default().min_width(200))
				.widget_instance(),
		];

		let frames_description =
			"The number of frames to export and the moment of the animation the last one shows. The end of the duration itself is left out, so an animation that loops doesn't repeat a frame.";
		let last_time = (self.frames().last_time() * 1000.).round() / 1000.;
		let exports_still = self.frames().count() == 1;
		let frames = vec![
			TextLabel::new("Total Frames")
				.tooltip_label("Total Frames")
				.tooltip_description(frames_description)
				.table_align(true)
				.sizing(WidgetSizing::fixed(100))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			TextLabel::new(format!("{} (Final at {last_time} s)", self.frames().count()))
				.disabled(exports_still)
				.tooltip_label("Total Frames")
				.tooltip_description(frames_description)
				.widget_instance(),
		];

		let mut rows = vec![LayoutGroup::row(export_type)];
		if self.file_type == FileType::Pdf {
			rows.push(LayoutGroup::row(page_resolution));
		}
		rows.extend([resolution, export_area, advanced].map(LayoutGroup::row));
		if self.advanced_expanded {
			rows.push(LayoutGroup::row(outline_text));
			rows.extend([start_time, duration, frame_rate, frames].map(LayoutGroup::row));
		} else if !exports_still {
			// A sequence isn't exported without saying so
			rows.push(LayoutGroup::row(frames));
		}

		Layout(rows)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::test_utils::EditorTestUtils;
	use graphene_std::uuid::NodeId;

	#[test]
	fn a_pdf_keeps_its_resolution_apart_from_the_scale_factor() {
		let editor = EditorTestUtils::create();
		let portfolio = editor.portfolio_message_handler();
		let mut dialog = ExportDialogMessageHandler::default();

		let mut exported_scale_factor = |messages: Vec<ExportDialogMessage>| {
			let mut responses = VecDeque::new();
			for message in messages.into_iter().chain([ExportDialogMessage::Submit]) {
				dialog.process_message(message, &mut responses, ExportDialogMessageContext { portfolio });
			}
			responses.into_iter().find_map(|message| match message {
				Message::Portfolio(PortfolioMessage::DocumentExport(DocumentExportMessage::Submit { config })) => Some(config.scale_factor),
				_ => None,
			})
		};

		let file_type = |file_type| ExportDialogMessage::FileType { file_type };
		assert_eq!(exported_scale_factor(vec![ExportDialogMessage::ScaleFactor { factor: 3. }, file_type(FileType::Pdf)]), Some(1.));
		assert_eq!(exported_scale_factor(vec![ExportDialogMessage::RasterResolution { pixels_per_inch: 600. }]), Some(2.));
		assert_eq!(exported_scale_factor(vec![file_type(FileType::Png)]), Some(3.));
	}

	#[test]
	fn only_a_pdf_has_a_page_resolution() {
		let editor = EditorTestUtils::create();
		let portfolio = editor.portfolio_message_handler();
		let mut dialog = ExportDialogMessageHandler::default();

		let mut exported_page_resolution = |messages: Vec<ExportDialogMessage>| {
			let mut responses = VecDeque::new();
			for message in messages.into_iter().chain([ExportDialogMessage::Submit]) {
				dialog.process_message(message, &mut responses, ExportDialogMessageContext { portfolio });
			}
			responses.into_iter().find_map(|message| match message {
				Message::Portfolio(PortfolioMessage::DocumentExport(DocumentExportMessage::Submit { config })) => Some(config.page_resolution),
				_ => None,
			})
		};

		let file_type = |file_type| ExportDialogMessage::FileType { file_type };
		assert_eq!(exported_page_resolution(vec![ExportDialogMessage::PageResolution { pixels_per_inch: 300. }]), Some(None));
		assert_eq!(exported_page_resolution(vec![file_type(FileType::Pdf)]), Some(Some(300.)));
	}

	#[test]
	fn an_export_is_one_frame_at_the_start_of_the_animation_unless_times_are_chosen() {
		let editor = EditorTestUtils::create();
		let portfolio = editor.portfolio_message_handler();
		let mut dialog = ExportDialogMessageHandler::default();

		let mut exported_frames = |messages: Vec<ExportDialogMessage>| {
			let mut responses = VecDeque::new();
			for message in messages.into_iter().chain([ExportDialogMessage::Submit]) {
				dialog.process_message(message, &mut responses, ExportDialogMessageContext { portfolio });
			}
			responses.into_iter().find_map(|message| match message {
				Message::Portfolio(PortfolioMessage::DocumentExport(DocumentExportMessage::Submit { config })) => Some((config.frames.count(), config.frames.time(0), config.frames.last_time())),
				_ => None,
			})
		};

		assert_eq!(exported_frames(vec![]), Some((1, 0., 0.)));
		assert_eq!(exported_frames(vec![ExportDialogMessage::StartTime { seconds: 2.5 }]), Some((1, 2.5, 2.5)));

		// The end of the duration is left out, and the duration is the nearest it can be in whole frames
		let frame_rate = ExportDialogMessage::FrameRate { frames_per_second: 4. };
		assert_eq!(exported_frames(vec![ExportDialogMessage::Duration { seconds: 2. }, frame_rate]), Some((8, 2.5, 4.25)));
		assert_eq!(exported_frames(vec![ExportDialogMessage::Duration { seconds: 0.6 }]), Some((2, 2.5, 2.75)));
		assert_eq!(exported_frames(vec![ExportDialogMessage::Duration { seconds: 0.01 }]), Some((1, 2.5, 2.5)));
	}

	#[test]
	fn a_pdf_defaults_to_every_artboard_as_a_page() {
		let editor = EditorTestUtils::create();
		let portfolio = editor.portfolio_message_handler();
		let mut dialog = ExportDialogMessageHandler {
			artboards: vec![(LayerNodeIdentifier::new_unchecked(NodeId(1)), "Artboard".to_string())],
			has_selection: true,
			..Default::default()
		};
		let send = |dialog: &mut ExportDialogMessageHandler, message: ExportDialogMessage| dialog.process_message(message, &mut VecDeque::new(), ExportDialogMessageContext { portfolio });

		// Bounds left at the default follow the file type between PDF and a single image
		send(&mut dialog, ExportDialogMessage::FileType { file_type: FileType::Pdf });
		assert_eq!(dialog.current_bounds(), ExportBounds::AllArtboards);
		send(&mut dialog, ExportDialogMessage::FileType { file_type: FileType::Png });
		assert_eq!(dialog.current_bounds(), ExportBounds::AllArtwork);

		// A choice of other bounds stays through a change of file type
		send(&mut dialog, ExportDialogMessage::ExportBounds { bounds: ExportBounds::Selection });
		send(&mut dialog, ExportDialogMessage::FileType { file_type: FileType::Pdf });
		assert_eq!(dialog.current_bounds(), ExportBounds::Selection);

		// Even a choice of the bounds another file type defaults to
		send(&mut dialog, ExportDialogMessage::ExportBounds { bounds: ExportBounds::AllArtwork });
		send(&mut dialog, ExportDialogMessage::FileType { file_type: FileType::Png });
		send(&mut dialog, ExportDialogMessage::FileType { file_type: FileType::Pdf });
		assert_eq!(dialog.current_bounds(), ExportBounds::AllArtwork);

		// Without artboards, a PDF falls back to one page of all the artwork
		send(&mut dialog, ExportDialogMessage::ExportBounds { bounds: ExportBounds::AllArtboards });
		dialog.artboards.clear();
		assert_eq!(dialog.current_bounds(), ExportBounds::AllArtwork);
	}
}

#[cfg(test)]
mod test {
	use super::*;
	use crate::test_utils::test_prelude::*;

	#[tokio::test]
	async fn exporting_nothing_leaves_the_message_saying_so_open() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Click the dialog's Export button
		let Layout(groups) = ExportDialogMessageHandler::default().layout_buttons();
		let export_button = groups
			.iter()
			.find_map(|group| match group {
				LayoutGroup::Row(row) => row.widgets.iter().find_map(|instance| match instance.widget.as_ref() {
					Widget::TextButton(button) if button.label == "Export" => Some(button.clone()),
					_ => None,
				}),
				_ => None,
			})
			.expect("the export dialog should have an Export button");
		let messages = editor.handle_message((export_button.on_update.callback)(&export_button)).await;

		let Some(error) = messages.iter().position(|message| format!("{message:?}").contains("Unable to export document")) else {
			panic!("exporting an empty document should report it can't")
		};
		let displayed = messages[error..].iter().any(|message| matches!(message, FrontendMessage::DisplayDialog { .. }));
		let closed = messages[error..].iter().any(|message| matches!(message, FrontendMessage::DialogClose));
		assert!(displayed && !closed, "the error dialog should open after the export dialog closes, rather than being closed with it");
	}
}
