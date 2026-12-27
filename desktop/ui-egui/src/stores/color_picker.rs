use crate::utility_functions::widgets::patch_layout;
use egui::Id;
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::FillChoice;
use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::layout::utility_types::layout_widget::{Layout, LayoutTarget, WidgetDiff};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ColorPickerEvent {
	ColorChanged(FillChoice<SRGBA8>),
	StartHistoryTransaction,
	CommitHistoryTransaction,
}

pub(crate) const EYEDROPPER_CONFIRMATION_TIMEOUT: f32 = 0.25;

#[derive(Default)]
pub(crate) struct ColorPickerStore {
	pub pickers_and_gradient: Layout,
	pub details: Layout,
	pub is_dragging: bool,
	/// Whether the eyedropper is sampling a color from the viewport, when using the pointer there leaves the popover open.
	pub eyedropper_active: bool,
	/// Lets the cursor change in the frame of the click, though the editor can turn the click down.
	pub eyedropper_clicked_at: Option<f64>,
	/// Whether the pointer hasn't been back over the popover since it went to sample, so being far from it doesn't count as straying.
	pub awaiting_pointer_return: bool,
	pub eyedropper_preview_hidden: bool,
	pub events: Vec<ColorPickerEvent>,
	pub owner: Option<Id>,
	pub awaiting_layouts_since: Option<f64>,
	pub focus_text_input: bool,
}

impl ColorPickerStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		let event = match message {
			FrontendMessage::ColorPickerColorChanged { value } => ColorPickerEvent::ColorChanged(value),
			FrontendMessage::ColorPickerStartHistoryTransaction => ColorPickerEvent::StartHistoryTransaction,
			FrontendMessage::ColorPickerCommitHistoryTransaction => ColorPickerEvent::CommitHistoryTransaction,
			FrontendMessage::UpdateColorPickerEyedropper { active } => {
				self.eyedropper_active = active;
				self.eyedropper_clicked_at = None;
				self.awaiting_pointer_return |= active;
				return None;
			}
			message => return Some(message),
		};
		if self.owner.is_some() {
			self.events.push(event);
		}
		None
	}

	/// Whether the eyedropper is in use, or was just clicked and has yet to be confirmed by the editor.
	pub(crate) fn eyedropper_starting_or_active(&self, time: f64) -> bool {
		let starting = self.eyedropper_clicked_at.is_some_and(|clicked_at| time - clicked_at < f64::from(EYEDROPPER_CONFIRMATION_TIMEOUT));
		self.eyedropper_active || starting
	}

	pub(crate) fn apply_layout(&mut self, target: LayoutTarget, diff: Vec<WidgetDiff>) -> Result<(), Vec<WidgetDiff>> {
		let layout = match target {
			LayoutTarget::ColorPickerPickersAndGradient => &mut self.pickers_and_gradient,
			LayoutTarget::ColorPickerDetails => &mut self.details,
			_ => return Err(diff),
		};
		patch_layout(layout, diff);
		self.awaiting_layouts_since = None;
		Ok(())
	}

	pub(crate) fn set_callbacks(&mut self, owner: Id, time: f64) {
		self.owner = Some(owner);
		self.awaiting_layouts_since = Some(time);
		self.focus_text_input = true;
		self.events.clear();
	}

	pub(crate) fn clear_callbacks(&mut self, expected: Id) {
		self.is_dragging = false;
		self.awaiting_pointer_return = false;
		self.eyedropper_clicked_at = None;
		if self.owner == Some(expected) {
			self.owner = None;
			self.awaiting_layouts_since = None;
			self.focus_text_input = false;
			self.events.clear();
		}
	}
}
