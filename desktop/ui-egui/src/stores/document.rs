use crate::utility_functions::widgets::patch_layout;
use graphene_std::color::SRGBA8;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::frontend::utility_types::{EyedropperPreviewImage, MouseCursorIcon, RenderStatus};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, WidgetDiff};
use graphite_editor::messages::portfolio::document::node_graph::utility_types::FrontendRemoteCursor;
use graphite_editor::messages::portfolio::document::rulers::FrontendRuler;
use graphite_editor::messages::tool::tool_messages::eyedropper_tool::PrimarySecondary;
use std::hash::{Hash, Hasher};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Rulers {
	pub origin: (f64, f64),
	pub spacing: f64,
	pub interval: f64,
	pub rulers: [FrontendRuler; 2],
	pub selection_quad: Option<[(f64, f64); 4]>,
}

impl Default for Rulers {
	fn default() -> Self {
		let ruler = |measured_direction, cross_direction| FrontendRuler {
			measured_direction,
			sign: 1.,
			cross_direction,
			micro_divisions: 2,
			origin_moved: false,
			guides: Vec::new(),
		};
		Self {
			origin: (0., 0.),
			spacing: 0.,
			interval: 0.,
			rulers: [ruler((1., 0.), (0., 1.)), ruler((0., 1.), (1., 0.))],
			selection_quad: None,
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Scrollbars {
	pub position: (f64, f64),
	pub size: (f64, f64),
	pub multiplier: (f64, f64),
}

pub(crate) struct EyedropperSampling {
	pub image: Option<EyedropperPreviewImage>,
	pub mouse_position: (f64, f64),
	pub primary_color: String,
	pub secondary_color: String,
	pub over_artwork: bool,
}

#[derive(Debug)]
pub(crate) struct EditableTextbox {
	pub text: String,
	pub line_height_ratio: f64,
	pub font_size: f64,
	pub color: String,
	pub font_data: Vec<u8>,
	pub font_family: Option<String>,
	pub transform: [f64; 6],
	pub max_width: Option<f64>,
	pub max_height: Option<f64>,
	pub align: String,
	pub align_last: String,
	pub generation: u64,
	pub commit_requested: bool,
}

pub(crate) struct DocumentStore {
	pub tool_options_layout: Layout,
	pub document_bar_layout: Layout,
	pub tool_shelf_layout: Layout,
	pub node_shelf_layout: Layout,
	pub working_colors_layout: Layout,
	pub node_graph_control_bar_layout: Layout,
	pub graph_view_overlay_open: bool,
	pub render_status: RenderStatus,
	pub remote_cursors: Vec<FrontendRemoteCursor>,

	pub rulers: Rulers,
	pub rulers_visible: bool,
	pub scrollbars: Scrollbars,
	pub canvas_cursor: MouseCursorIcon,
	pub eyedropper: Option<EyedropperSampling>,
	/// The sampled images each release of the Eyedropper sets a working color from, oldest first, held apart from the preview since hiding that comes along with them.
	pub eyedropper_picks: Vec<(EyedropperPreviewImage, PrimarySecondary)>,
	pub gradient_stop_picker: Option<(SRGBA8, (f64, f64))>,
	pub editable_textbox: Option<EditableTextbox>,
	textbox_generation: u64,
}

impl Default for DocumentStore {
	fn default() -> Self {
		Self {
			tool_options_layout: Layout::default(),
			document_bar_layout: Layout::default(),
			tool_shelf_layout: Layout::default(),
			node_shelf_layout: Layout::default(),
			working_colors_layout: Layout::default(),
			node_graph_control_bar_layout: Layout::default(),
			graph_view_overlay_open: false,
			render_status: RenderStatus::Rendering,
			remote_cursors: Vec::new(),
			rulers: Rulers::default(),
			rulers_visible: true,
			scrollbars: Scrollbars {
				position: (0.5, 0.5),
				size: (0.5, 0.5),
				multiplier: (0., 0.),
			},
			canvas_cursor: MouseCursorIcon::Default,
			eyedropper: None,
			eyedropper_picks: Vec::new(),
			gradient_stop_picker: None,
			editable_textbox: None,
			textbox_generation: 0,
		}
	}
}

impl DocumentStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::UpdateGraphViewOverlay { open } => self.graph_view_overlay_open = open,
			FrontendMessage::UpdateRenderStatus { status } => self.render_status = status,
			FrontendMessage::UpdateRemoteCursors { cursors } => self.remote_cursors = cursors,
			FrontendMessage::UpdateDocumentRulers {
				origin,
				spacing,
				interval,
				visible,
				rulers,
				selection_quad,
			} => {
				self.rulers = Rulers {
					origin,
					spacing,
					interval,
					rulers,
					selection_quad,
				};
				self.rulers_visible = visible;
			}
			FrontendMessage::UpdateDocumentScrollbars { position, size, multiplier } => self.scrollbars = Scrollbars { position, size, multiplier },
			FrontendMessage::UpdateMouseCursor { cursor } => self.canvas_cursor = cursor,
			FrontendMessage::UpdateEyedropperSamplingState {
				image,
				mouse_position,
				primary_color,
				secondary_color,
				over_artwork,
				set_color_choice,
			} => {
				self.eyedropper_picks.extend(image.clone().zip(set_color_choice));
				self.eyedropper = mouse_position.map(|position| EyedropperSampling {
					image,
					mouse_position: position,
					primary_color,
					secondary_color,
					over_artwork,
				});
			}
			FrontendMessage::UpdateGradientStopColorPickerPosition { color, position, opening } => {
				// An update sent before the editor heard that the picker was dismissed doesn't bring it back
				if opening || self.gradient_stop_picker.is_some() {
					self.gradient_stop_picker = Some((color, position));
				}
			}
			FrontendMessage::TriggerTextCommit => {
				if let Some(textbox) = &mut self.editable_textbox {
					textbox.commit_requested = true;
				}
			}
			FrontendMessage::DisplayEditableTextbox {
				text,
				line_height_ratio,
				font_size,
				color,
				font_data,
				transform,
				max_width,
				max_height,
				align,
				align_last,
			} => {
				self.textbox_generation += 1;
				self.editable_textbox = Some(EditableTextbox {
					text,
					line_height_ratio,
					font_size,
					color,
					font_family: font_family(&font_data),
					font_data: font_data.into_vec(),
					transform,
					max_width,
					max_height,
					align,
					align_last,
					generation: self.textbox_generation,
					commit_requested: false,
				});
			}
			FrontendMessage::DisplayEditableTextboxUpdateFontData { font_data } => {
				if let Some(textbox) = &mut self.editable_textbox {
					textbox.font_family = font_family(&font_data);
					textbox.font_data = font_data.into_vec();
				}
			}
			FrontendMessage::DisplayEditableTextboxTransform { transform } => {
				if let Some(textbox) = &mut self.editable_textbox {
					textbox.transform = transform;
				}
			}
			FrontendMessage::DisplayRemoveEditableTextbox => self.editable_textbox = None,
			message => return Some(message),
		}
		None
	}

	pub(crate) fn apply_layout(&mut self, target: LayoutTarget, diff: Vec<WidgetDiff>) -> Result<(), Vec<WidgetDiff>> {
		let layout = match target {
			LayoutTarget::ToolOptions => &mut self.tool_options_layout,
			LayoutTarget::DocumentBar => &mut self.document_bar_layout,
			LayoutTarget::ToolShelf => &mut self.tool_shelf_layout,
			LayoutTarget::NodeShelf => &mut self.node_shelf_layout,
			LayoutTarget::WorkingColors => &mut self.working_colors_layout,
			LayoutTarget::NodeGraphControlBar => &mut self.node_graph_control_bar_layout,
			_ => return Err(diff),
		};
		patch_layout(layout, diff);
		Ok(())
	}
}

fn font_family(font_data: &[u8]) -> Option<String> {
	if font_data.is_empty() {
		return None;
	}
	let mut hasher = std::collections::hash_map::DefaultHasher::new();
	font_data.hash(&mut hasher);
	Some(format!("text-tool-{:x}", hasher.finish()))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn display_textbox() -> FrontendMessage {
		FrontendMessage::DisplayEditableTextbox {
			text: String::new(),
			line_height_ratio: 1.2,
			font_size: 24.,
			color: String::new(),
			font_data: Default::default(),
			transform: [1., 0., 0., 1., 0., 0.],
			max_width: None,
			max_height: None,
			align: "left".into(),
			align_last: "auto".into(),
		}
	}

	#[test]
	fn the_colors_a_released_eyedropper_picks_outlive_its_preview() {
		let sampling = |mouse_position, image, set_color_choice| FrontendMessage::UpdateEyedropperSamplingState {
			image,
			mouse_position,
			primary_color: String::new(),
			secondary_color: String::new(),
			over_artwork: true,
			set_color_choice,
		};
		let image = EyedropperPreviewImage::default();
		let mut store = DocumentStore::default();

		store.apply(sampling(Some((8., 8.)), Some(image.clone()), None));
		assert!(store.eyedropper.is_some() && store.eyedropper_picks.is_empty(), "only previewing");

		for choice in [PrimarySecondary::Primary, PrimarySecondary::Secondary] {
			store.apply(sampling(Some((8., 8.)), Some(image.clone()), Some(choice)));
			store.apply(sampling(None, None, None));
		}
		assert!(store.eyedropper.is_none());
		assert_eq!(store.eyedropper_picks, [(image.clone(), PrimarySecondary::Primary), (image, PrimarySecondary::Secondary)]);
	}

	#[test]
	fn a_textbox_after_a_removed_one_is_a_new_one() {
		let mut store = DocumentStore::default();
		store.apply(display_textbox());
		let first = store.editable_textbox.as_ref().map(|textbox| textbox.generation);
		store.apply(FrontendMessage::DisplayRemoveEditableTextbox);
		store.apply(display_textbox());
		assert_ne!(store.editable_textbox.as_ref().map(|textbox| textbox.generation), first);
	}

	#[test]
	fn a_late_update_does_not_reopen_the_dismissed_gradient_stop_picker() {
		let color = SRGBA8::new(255, 0, 0, 255);
		let update = |position, opening| FrontendMessage::UpdateGradientStopColorPickerPosition { color, position, opening };

		let mut store = DocumentStore::default();
		store.apply(update((10., 20.), true));
		store.apply(update((30., 20.), false));
		assert_eq!(store.gradient_stop_picker, Some((color, (30., 20.))), "it follows its stop while open");

		store.gradient_stop_picker = None;
		store.apply(update((50., 20.), false));
		assert_eq!(store.gradient_stop_picker, None);
		store.apply(update((50., 20.), true));
		assert_eq!(store.gradient_stop_picker, Some((color, (50., 20.))));
	}

	#[test]
	fn a_commit_without_a_textbox_is_dropped() {
		let mut store = DocumentStore::default();
		store.apply(FrontendMessage::TriggerTextCommit);
		store.apply(display_textbox());
		assert!(store.editable_textbox.is_some_and(|textbox| !textbox.commit_requested));
	}
}
