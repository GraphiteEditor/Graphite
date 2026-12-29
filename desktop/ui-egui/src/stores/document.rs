use crate::utility_functions::widgets::patch_layout;
use graphene_std::color::SRGBA8;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::frontend::utility_types::{EyedropperPreviewImage, MouseCursorIcon, RenderStatus};
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, WidgetDiff};
use graphite_editor::messages::portfolio::document::node_graph::utility_types::FrontendRemoteCursor;
use graphite_editor::messages::portfolio::document::rulers::FrontendRuler;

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
	pub color_choice: String,
}

/// The hidden field that takes what's typed into the text being edited on the canvas.
#[derive(Debug)]
pub(crate) struct CanvasTextField {
	/// What the text was when its editing began.
	pub text: String,
	/// Tells the field from those of earlier texts.
	pub generation: u64,
	/// A selection that the editor made and the field is yet to take, as its anchor and focus counted in UTF-16 code units.
	pub selection: Option<[u32; 2]>,
	/// Where the caret, or what's being composed, begins in the viewport and how tall it is there.
	pub caret: Option<([f64; 2], f64)>,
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
	/// Whether a drag would pan the canvas, so it shows an open hand in place of its cursor.
	pub open_hand_cursor: bool,
	pub eyedropper: Option<EyedropperSampling>,
	pub gradient_stop_picker: Option<(SRGBA8, (f64, f64))>,
	pub canvas_text_field: Option<CanvasTextField>,
	canvas_text_generation: u64,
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
			open_hand_cursor: false,
			eyedropper: None,
			gradient_stop_picker: None,
			canvas_text_field: None,
			canvas_text_generation: 0,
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
			FrontendMessage::UpdateOpenHandCursor { shown } => self.open_hand_cursor = shown,
			FrontendMessage::UpdateEyedropperSamplingState {
				image,
				mouse_position,
				primary_color,
				secondary_color,
				color_choice,
			} => {
				self.eyedropper = mouse_position.map(|position| EyedropperSampling {
					image,
					mouse_position: position,
					primary_color,
					secondary_color,
					color_choice,
				});
			}
			FrontendMessage::UpdateGradientStopColorPickerPosition { color, position, opening } => {
				// An update sent before the editor heard that the picker was dismissed doesn't bring it back
				if opening || self.gradient_stop_picker.is_some() {
					self.gradient_stop_picker = Some((color, position));
				}
			}
			FrontendMessage::DisplayCanvasTextField { text } => {
				self.canvas_text_generation += 1;
				self.canvas_text_field = Some(CanvasTextField {
					text,
					generation: self.canvas_text_generation,
					selection: None,
					caret: None,
				});
			}
			FrontendMessage::UpdateCanvasTextFieldSelection { anchor, focus } => {
				if let Some(field) = &mut self.canvas_text_field {
					field.selection = Some([anchor, focus]);
				}
			}
			FrontendMessage::UpdateCanvasTextFieldPosition { position, height } => {
				if let Some(field) = &mut self.canvas_text_field {
					field.caret = Some((position, height));
				}
			}
			FrontendMessage::DisplayRemoveCanvasTextField => self.canvas_text_field = None,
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

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_text_field_after_a_removed_one_is_a_new_one() {
		let display = || FrontendMessage::DisplayCanvasTextField { text: "Lake".into() };
		let mut store = DocumentStore::default();
		store.apply(display());
		let first = store.canvas_text_field.as_ref().map(|field| field.generation);
		store.apply(FrontendMessage::DisplayRemoveCanvasTextField);
		store.apply(display());
		assert_ne!(store.canvas_text_field.as_ref().map(|field| field.generation), first);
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
}
