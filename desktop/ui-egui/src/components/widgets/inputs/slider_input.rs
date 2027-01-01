mod drag;
mod frame;
mod interactions;
mod markers;
mod paint;
mod press;
mod state;
mod style;

pub(crate) use style::style;

use crate::components::editor::{keep_state, take_state};
use crate::components::layout::flex::FlexItem;
use crate::theme;
use egui::widget_style::WidgetState;
use egui::{Id, Rect, Response, Sense, Ui, Widget, WidgetInfo, pos2, vec2};
use frame::Frame;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{SliderInput as Props, SliderInputUpdate};
use markers::{dashed_spans, diamond_positions, marker_spans, read_markers};
use state::State;
use style::{SliderStyle, classes, layout_style};

pub(crate) enum SliderInputEvent {
	StartHistoryTransaction,
	Update(SliderInputUpdate),
	Dragging(bool),
}

struct Instance<'a> {
	frame: Frame<'a>,
	state: State,
	outgoing: Vec<SliderInputEvent>,
}

pub(crate) fn flex(_ui: &Ui, props: &Props) -> FlexItem {
	FlexItem::grow(layout_style(props).marker_half_width)
}

pub(crate) fn height(_ui: &Ui, props: &Props, widget_height: f32) -> f32 {
	let style = layout_style(props);
	(style.padding_top + style.strip_margin_top + style.strip_height + style.lane_margin_top + style.marker_size).max(widget_height)
}

pub(crate) struct SliderInputOutput {
	pub response: Response,
	pub events: Vec<SliderInputEvent>,
}

pub(crate) struct SliderInput<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> SliderInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> SliderInputOutput {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let markers = read_markers(&props.markers);

		let state_id = id.with("state");
		let mut state: State = take_state(ui, state_id).unwrap_or_default();

		let sent = (props.active_marker_index, props.active_marker_is_midpoint);
		if state.sent_active_marker != Some(sent) {
			state.sent_active_marker = Some(sent);
			(state.active_marker_index, state.active_marker_is_midpoint) = sent;
		}
		if props.allow_select {
			state.drag_index = state.active_marker_index.map(|index| index as usize);
			state.drag_is_midpoint = state.active_marker_is_midpoint;
		}

		let style = theme::style::<SliderStyle>(ui, &classes(props), WidgetState::Inactive);
		let strip = Rect::from_min_size(rect.min + vec2(0., style.padding_top + style.strip_margin_top), vec2(rect.width(), style.strip_height));
		let lane = Rect::from_min_size(
			pos2(rect.min.x + style.marker_half_width, strip.max.y + style.lane_margin_top),
			vec2(rect.width() - 2. * style.marker_half_width, style.marker_size),
		);

		let mut instance = Instance {
			frame: Frame {
				props,
				style: &style,
				markers: &markers,
				rect,
				strip,
				lane,
				strips: marker_spans(&markers, props.allow_wrap, |marker| marker.paired_with_next),
				dashes: dashed_spans(&markers, props.allow_wrap),
				midpoints: diamond_positions(&markers, props.show_midpoints, props.track_cyclic, props.track_interpolation),
				time: ui.input(|input| input.time),
			},
			state,
			outgoing: Vec::new(),
		};

		let response = ui.interact(rect, id, if props.disabled { Sense::hover() } else { Sense::drag() });
		let (pointer, hit) = instance.interactions(ui, &response);

		instance.paint(ui, id, pointer, hit, response.hovered());
		let active_marker = instance.state.active_marker_index.and_then(|index| markers.get(index as usize));
		response.widget_info(|| WidgetInfo::slider(!props.disabled, active_marker.map_or(0., |marker| marker.position), ""));
		keep_state(ui, state_id, instance.state);
		SliderInputOutput { response, events: instance.outgoing }
	}
}

impl Widget for SliderInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

#[cfg(test)]
mod tests {
	use super::markers::Marker;
	use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MarkerOverlap;

	pub(super) fn marker(position: f64) -> Marker {
		Marker {
			position,
			midpoint: 0.5,
			handle_color_css: String::new(),
			paired_with_next: false,
			dashed_to_next: false,
			between_neighbors: false,
			overlap_next: MarkerOverlap::Never,
		}
	}
}
