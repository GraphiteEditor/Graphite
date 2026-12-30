use super::Instance;
use super::frame::{Frame, Hit};
use super::markers::{MarkerShape, Span, marker_shape};
use crate::components::widgets::labels::icon_label;
use crate::icons::{IconFill, svg};
use crate::theme::{disabled_hover_opacity, with_alpha};
use crate::utility_functions::colors::{color32_from_css, gradient_stops, paint_gradient_stops, paint_transparent_checkered};
use egui::{CornerRadius, Id, Painter, Pos2, Rect, Ui, pos2, vec2};

static WHOLE_FILL: &[u8] = svg!(
	"0 0 12 12",
	r##"<path fill="#fff" d="M10,11.5H2c-0.8,0-1.5-0.7-1.5-1.5V6.8c0-0.4,0.2-0.8,0.4-1.1L6,0.7l5.1,5.1c0.3,0.3,0.4,0.7,0.4,1.1V10C11.5,10.8,10.8,11.5,10,11.5z"/>"##
);
static WHOLE_BORDER: &[u8] = svg!(
	"0 0 12 12",
	r##"<path fill="#fff" d="M6,1.4L1.3,6.1C1.1,6.3,1,6.6,1,6.8V10c0,0.6,0.4,1,1,1h8c0.6,0,1-0.4,1-1V6.8c0-0.3-0.1-0.5-0.3-0.7L6,1.4M6,0l5.4,5.4C11.8,5.8,12,6.3,12,6.8V10c0,1.1-0.9,2-2,2H2c-1.1,0-2-0.9-2-2V6.8c0-0.5,0.2-1,0.6-1.4L6,0z"/>"##
);
static LEFT_FILL: &[u8] = svg!("0 0 12 12", r##"<path fill="#fff" d="M6,0.7V11.5H2c-0.8,0-1.5-0.7-1.5-1.5V6.8c0-0.4,0.2-0.8,0.4-1.1z"/>"##);
static LEFT_BORDER: &[u8] = svg!(
	"0 0 12 12",
	r##"<path fill="#fff" d="M6,0V12H2c-1.1,0-2-0.9-2-2V6.8c0-0.5,0.2-1,0.6-1.4L6,0zM5,2.4L1.3,6.1C1.1,6.3,1,6.6,1,6.8V10c0,0.6,0.4,1,1,1h3z"/>"##
);
static RIGHT_FILL: &[u8] = svg!("0 0 12 12", r##"<path fill="#fff" d="M6,0.7V11.5h4c0.8,0,1.5-0.7,1.5-1.5V6.8c0-0.4-0.2-0.8-0.4-1.1z"/>"##);
static RIGHT_BORDER: &[u8] = svg!(
	"0 0 12 12",
	r##"<path fill="#fff" d="M6,0l5.4,5.4C11.8,5.8,12,6.3,12,6.8V10c0,1.1-0.9,2-2,2H6zM7,2.4V11h3c0.6,0,1-0.4,1-1V6.8c0-0.3-0.1-0.5-0.3-0.7z"/>"##
);
static SPLIT_LINE: &[u8] = svg!("0 0 12 12", r##"<rect fill="#fff" x="5.5" y="1.4" width="1" height="9.6"/>"##);

const HALO_MARGIN: f32 = 6.;
static WHOLE_HALO: &[u8] = svg!(
	"-6 -6 24 24",
	r##"<path fill="#fff" filter="drop-shadow(0 0 1px #fff) drop-shadow(0 0 1px #fff)" d="M10,11.5H2c-0.8,0-1.5-0.7-1.5-1.5V6.8c0-0.4,0.2-0.8,0.4-1.1L6,0.7l5.1,5.1c0.3,0.3,0.4,0.7,0.4,1.1V10C11.5,10.8,10.8,11.5,10,11.5z"/>"##
);
static LEFT_HALO: &[u8] = svg!(
	"-6 -6 24 24",
	r##"<path fill="#fff" filter="drop-shadow(0 0 1px #fff) drop-shadow(0 0 1px #fff)" d="M6,0.7V11.5H2c-0.8,0-1.5-0.7-1.5-1.5V6.8c0-0.4,0.2-0.8,0.4-1.1z"/>"##
);
static RIGHT_HALO: &[u8] = svg!(
	"-6 -6 24 24",
	r##"<path fill="#fff" filter="drop-shadow(0 0 1px #fff) drop-shadow(0 0 1px #fff)" d="M6,0.7V11.5h4c0.8,0,1.5-0.7,1.5-1.5V6.8c0-0.4-0.2-0.8-0.4-1.1z"/>"##
);
static SPLIT_LINE_HALO: &[u8] = svg!(
	"-6 -6 24 24",
	r##"<rect fill="#fff" filter="drop-shadow(0 0 1px #fff) drop-shadow(0 0 1px #fff)" x="5.5" y="1.4" width="1" height="9.6"/>"##
);

static MIDPOINT_FILL: &[u8] = svg!("0 0 8 8", r##"<polygon fill="#fff" points="0,4 4,0 8,4 4,8"/>"##);
static MIDPOINT_STROKE: &[u8] = svg!("0 0 8 8", r##"<polygon fill="none" stroke="#fff" points="0,4 4,0 8,4 4,8"/>"##);

impl Instance<'_> {
	pub(super) fn paint(&self, ui: &Ui, id: Id, pointer: Option<Pos2>, hit: Option<Hit>, hovered: bool) {
		let (frame, state) = (&self.frame, &self.state);
		let props = frame.props;
		let painter = ui.painter().with_clip_rect(frame.rect.expand(HALO_MARGIN));

		frame.paint_strip(&painter, id, hovered);

		let highlighted = state.highlighted_run();
		let is_active = |index: usize| highlighted.is_some_and(|(first, last)| index >= first && index <= last);
		let is_span_active = |index: usize| highlighted.is_some_and(|(first, last)| index >= first && index < last);

		let paint_midpoints = |active: bool| {
			let style = frame.part_style(ui, active, false);
			for (index, &midpoint) in frame.midpoints.iter().enumerate() {
				if (0. ..=1.).contains(&midpoint) && state.is_midpoint_active(index) == active {
					let rect = frame.midpoint_box(midpoint);
					icon_label::paint_sized(&painter, MIDPOINT_FILL, rect, IconFill::Tintable, style.midpoint_fill, 0);
					icon_label::paint_sized(&painter, MIDPOINT_STROKE, rect, IconFill::Tintable, style.midpoint_stroke, 0);
				}
			}
		};

		paint_midpoints(false);

		for dash in &frame.dashes {
			frame.paint_dash(ui, &painter, dash, is_span_active(dash.index));
		}

		for (strip_index, strip) in frame.strips.iter().enumerate() {
			frame.paint_pair_strip(ui, &painter, strip, is_span_active(strip.index), hit == Some(Hit::Strip(strip_index)));
		}

		paint_midpoints(true);

		for active_pass in [false, true] {
			for index in 0..frame.markers.len() {
				let active = is_active(index) && !props.disabled;
				if active != active_pass {
					continue;
				}
				let over_shape = hit == Some(Hit::Marker(index)) && pointer.is_some_and(|pointer| frame.over_marker_shape(index, pointer));
				frame.paint_marker(ui, &painter, index, active, over_shape);
			}
		}
	}
}

impl Frame<'_> {
	fn paint_strip(&self, painter: &Painter, id: Id, hovered: bool) {
		let (props, style) = (self.props, self.style);
		let mut painter = painter.clone();
		painter.set_opacity(disabled_hover_opacity(painter.ctx(), id.with("disabled_hover"), props.disabled && hovered));

		let radius = style.strip_radius;
		if let Some(fill) = style.strip_fill {
			painter.rect_filled(self.strip, radius, fill);
			return;
		}

		paint_transparent_checkered(&painter, self.strip, radius);
		let start_cap = self.strip.with_max_x(self.strip.min.x + style.marker_half_width);
		let end_cap = self.strip.with_min_x(self.strip.max.x - style.marker_half_width);
		painter.rect_filled(start_cap, CornerRadius { nw: radius, sw: radius, ne: 0, se: 0 }, color32_from_css(&props.track_start_css));
		painter.rect_filled(end_cap, CornerRadius { ne: radius, se: radius, nw: 0, sw: 0 }, color32_from_css(&props.track_end_css));

		let gradient = self.strip.shrink2(vec2(style.marker_half_width, 0.));
		paint_gradient_stops(&painter, gradient, 0, &gradient_stops(&props.track_samples));
	}

	fn paint_dash(&self, ui: &Ui, painter: &Painter, dash: &Span, active: bool) {
		let style = self.part_style(ui, active, false);
		let band = self.span_rect(dash);
		let clip = painter.with_clip_rect(band);
		let y = band.center().y;
		let mut x = self.lane.min.x;
		while x < band.max.x {
			if x + style.dash_length > band.min.x {
				clip.rect_filled(Rect::from_min_size(pos2(x, y), vec2(style.dash_length, style.dash.width)), 0, style.dash.color);
			}
			x += 2. * style.dash_length;
		}
	}

	fn paint_pair_strip(&self, ui: &Ui, painter: &Painter, strip: &Span, active: bool, hovered: bool) {
		let style = self.part_style(ui, active, hovered);
		let rect = self.span_rect(strip);

		painter.rect_filled(rect, 0, with_alpha(color32_from_css(&self.markers[strip.index].handle_color_css), style.pair_strip_opacity));
		if let Some(overlay) = style.disabled_overlay {
			painter.rect_filled(rect, 0, overlay);
		}

		let border = style.pair_strip_border;
		painter.rect_filled(rect.with_max_y(rect.min.y + border.width), 0, border.color);
		painter.rect_filled(rect.with_min_y(rect.max.y - border.width), 0, border.color);
	}

	fn paint_marker(&self, ui: &Ui, painter: &Painter, index: usize, active: bool, over_shape: bool) {
		let Some(hit_box) = self.marker_hit_box(index) else { return };
		let style = self.part_style(ui, active, over_shape);
		let marker = &self.markers[index];
		let shape = marker_shape(self.markers, index);

		let rect = self.marker_box(index);
		let halo_rect = rect.expand(HALO_MARGIN);
		let (fill, border, halo) = match shape {
			MarkerShape::Left => (LEFT_FILL, LEFT_BORDER, LEFT_HALO),
			MarkerShape::Right => (RIGHT_FILL, RIGHT_BORDER, RIGHT_HALO),
			_ => (WHOLE_FILL, WHOLE_BORDER, WHOLE_HALO),
		};
		let painter = match shape {
			MarkerShape::Left | MarkerShape::Right => painter.with_clip_rect(hit_box),
			_ => painter.clone(),
		};

		if let Some(halo_color) = style.marker_halo {
			icon_label::paint_sized(&painter, halo, halo_rect, IconFill::Tintable, halo_color, 0);
		}
		icon_label::paint_sized(&painter, fill, rect, IconFill::Tintable, color32_from_css(&marker.handle_color_css), 0);
		if let Some(overlay) = style.disabled_overlay {
			icon_label::paint_sized(&painter, fill, rect, IconFill::Tintable, overlay, 0);
		}

		icon_label::paint_sized(&painter, border, rect, IconFill::Tintable, style.marker_border, 0);

		if shape == MarkerShape::Joined {
			if let Some(halo_color) = style.marker_halo {
				icon_label::paint_sized(&painter, SPLIT_LINE_HALO, halo_rect, IconFill::Tintable, halo_color, 0);
			}
			icon_label::paint_sized(&painter, SPLIT_LINE, rect, IconFill::Tintable, style.marker_border, 0);
		}
	}
}
