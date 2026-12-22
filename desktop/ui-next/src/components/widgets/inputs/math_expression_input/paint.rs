use super::Instance;
use egui::emath::GuiRounding;
use egui::text::CCursorRange;
use egui::{Rect, Shape, Stroke, Ui, UiBuilder, pos2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{MathExpressionRole, MathExpressionToken};

impl Instance<'_> {
	pub(super) fn paint_text(&mut self, ui: &Ui, cursor_range: Option<CCursorRange>) {
		let origin = self.text_origin();
		self.layout();
		let layout = self.layout.as_ref().expect("the layout was just made");
		let mut shapes = Vec::new();

		if let Some(rendered) = &self.state.rendered {
			let matched: Vec<&MathExpressionToken> = self
				.state
				.matched
				.into_iter()
				.flat_map(|(bracket, partner)| [bracket, partner])
				.filter_map(|token| rendered.tokens.get(token))
				.collect();
			for (index, found) in layout.chars.iter().enumerate() {
				let unit = layout.units[index];
				if !matched.iter().any(|token| token.start as usize <= unit && unit < token.end as usize) {
					continue;
				}
				let (top, bottom) = layout.content_area(found);
				let rect = Rect::from_min_max(pos2(found.left, top), pos2(found.glyph_right, bottom)).expand(self.look.matched_bracket_expansion);
				shapes.push(Shape::rect_filled(rect.translate(origin.to_vec2()), 0, self.look.matched_bracket));
			}
		}

		if self.state.focused
			&& let Some(range) = cursor_range.filter(|range| !range.is_empty())
		{
			let galley = &layout.galley;
			let [min, max] = range.sorted_cursors();
			let (min, max) = (galley.layout_from_cursor(min), galley.layout_from_cursor(max));
			for row in min.row..=max.row {
				let Some(placed) = galley.rows.get(row) else { continue };
				let left = if row == min.row { placed.row.x_offset(min.column) } else { 0. };
				let right = if row == max.row {
					placed.row.x_offset(max.column)
				} else {
					placed.row.size.x + if placed.ends_with_newline { placed.row.size.y * 0.5 } else { 0. }
				};
				let rect = Rect::from_min_max(pos2(left, 0.), pos2(right, placed.row.size.y)).translate(placed.pos.to_vec2() + origin.to_vec2());
				shapes.push(Shape::rect_filled(rect, 0, self.look.selection));
			}
		}

		shapes.push(Shape::galley(origin, layout.galley.clone(), self.look.layout.text_style.color));

		if let Some(rendered) = &self.state.rendered {
			let mut run: Option<(usize, f32, f32)> = None;
			let mut runs = Vec::new();
			for (index, character) in rendered.text.chars().enumerate() {
				let unit = layout.units[index];
				let error_token = rendered
					.tokens
					.iter()
					.any(|token| token.role == MathExpressionRole::Error && token.start as usize <= unit && unit < token.end as usize);
				let pointed_at = rendered.errors.iter().any(|error| error.start as usize <= unit && unit < error.end as usize);
				let invalid = character != '\n' && (error_token || pointed_at);
				match (invalid, layout.chars.get(index)) {
					(true, Some(found)) => match &mut run {
						Some((row, _, right)) if *row == found.row => *right = found.right,
						_ => runs.extend(run.replace((found.row, found.left, found.right))),
					},
					_ => runs.extend(run.take()),
				}
			}
			runs.extend(run);
			for (row, left, right) in runs {
				let (row_top, _) = layout.row_span(row);
				let bottom = row_top + layout.baseline + (layout.font_size - layout.ascent) + 2.;
				shapes.push(squiggle(origin.x + left, origin.x + right, origin.y + bottom - 4., self.look.squiggle));
			}
		}

		ui.painter().add(Shape::Vec(shapes));
	}

	pub(super) fn paint_caret(&mut self, ui: &mut Ui, cursor_range: Option<CCursorRange>) {
		if !self.state.focused || self.props.disabled {
			return;
		}
		let Some(range) = cursor_range.filter(|range| range.is_empty()) else { return };
		let origin = self.text_origin();
		let pixels_per_point = ui.pixels_per_point();
		let layout = self.layout();
		let x = origin.x + layout.galley.pos_from_cursor(range.primary).min.x;
		let (row_top, _) = layout.row_span(layout.galley.layout_from_cursor(range.primary).row);
		let top = origin.y + row_top + layout.baseline - layout.ascent;
		let bottom = top + layout.font_size;

		let x = x.round_to_pixel_center(pixels_per_point);
		let rect = Rect::from_min_max(pos2(x, top), pos2(x, bottom));
		let mut caret_ui = ui.new_child(UiBuilder::new().id_salt(self.id.with("caret")).max_rect(self.field));
		caret_ui.visuals_mut().text_cursor.stroke = self.look.caret;
		let painter = ui.painter().with_clip_rect(self.field.expand(1.));
		egui::text_selection::visuals::paint_text_cursor(&caret_ui, &painter, rect, self.now - self.state.last_interaction);
	}
}

fn squiggle(left: f32, right: f32, top: f32, stroke: Stroke) -> Shape {
	let mut points = Vec::new();
	let mut x = left;
	while x <= right {
		let phase = (x - left) % 6.;
		let t = (phase % 3.) / 3.;
		let y = if phase < 3. { 2. - 4. * t + 4. * t * t } else { 2. + 4. * t - 4. * t * t };
		points.push(pos2(x, top + y));
		x += 0.5;
	}
	Shape::line(points, stroke)
}
