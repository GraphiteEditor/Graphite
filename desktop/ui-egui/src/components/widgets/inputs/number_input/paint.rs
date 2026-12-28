use super::arrows::arrow_rect;
use super::slider::{slider_fraction, slider_thumb_rect};
use super::state::RangeSliderClickDragState;
use super::{IncrementDirection, Instance};
use egui::{Color32, Pos2, Rect, Shape, Stroke, Ui, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::NumberInputMode;

impl Instance<'_> {
	pub(super) fn underlay_shape(&self, ui: &Ui, rect: Rect, field_hovered: bool, arrow_hovered: Option<IncrementDirection>, slider_hovered: bool) -> Shape {
		let mut shapes = Vec::new();

		if self.arrows_shown(field_hovered) {
			for direction in [IncrementDirection::Decrease, IncrementDirection::Increase] {
				let style = self.arrow_style(ui, direction, arrow_hovered == Some(direction));
				let content = arrow_rect(ui, rect, &style) - style.arrow.total_margin();
				shapes.push(style.arrow.paint(content));
				let triangle = style.arrow_align.align_size_within_rect(style.triangle_size, content);
				shapes.push(arrow_triangle(triangle.min, style.triangle_size, direction, style.triangle_fill));
			}
		}

		if self.props.mode == NumberInputMode::Range && self.present() && !self.state.editing {
			let deciding = self.state.range_slider_click_drag_state == RangeSliderClickDragState::Deciding;
			let style = self.style(ui, slider_hovered);
			let progress_factor = slider_fraction(self.props, self.state.range_slider_value_as_rendered);

			let track = rect - style.progress.outer_margin;
			let progress_rect = Rect::from_min_size(track.min, vec2((progress_factor as f32 * track.width() - style.thumb_width / 2.).max(0.), track.height()));
			if progress_rect.width() > 0. {
				shapes.push(style.progress.paint(progress_rect));
			}

			let fraction = if deciding { progress_factor } else { self.thumb_fraction() };
			shapes.push(style.thumb.paint(slider_thumb_rect(rect, fraction, &style)));
		}

		Shape::Vec(shapes)
	}
}

fn arrow_triangle(origin: Pos2, size: Vec2, direction: IncrementDirection, color: Color32) -> Shape {
	let points = match direction {
		IncrementDirection::Decrease => vec![origin + vec2(0., size.y / 2.), origin + vec2(size.x, 0.), origin + size],
		IncrementDirection::Increase => vec![origin + vec2(size.x, size.y / 2.), origin + vec2(0., size.y), origin],
	};
	Shape::convex_polygon(points, color, Stroke::NONE)
}
