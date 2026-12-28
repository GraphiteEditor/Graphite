use super::text_layout::{TextLayout, layout_text};
use super::{Anchor, Bounds, Instance, Rendered, field_height};
use crate::stores::math_expression::MathExpressionAnalysis;
use egui::Pos2;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{MathExpressionRange, MathExpressionToken, MathExpressionTooltip};

impl Instance<'_> {
	pub(super) fn layout(&mut self) -> &TextLayout {
		self.layout.get_or_insert_with(|| {
			let (text, tokens) = match &self.state.rendered {
				Some(rendered) => (rendered.text.as_str(), rendered.tokens.as_slice()),
				None => (self.state.text.as_str(), &[][..]),
			};
			layout_text(&self.ctx, text, tokens, &self.look, self.width)
		})
	}

	pub(super) fn rendered_text(&self) -> Option<&str> {
		self.state.rendered.as_ref().map(|rendered| rendered.text.as_str())
	}

	pub(super) fn up_to_date(&self) -> bool {
		self.rendered_text() == Some(self.state.text.as_str())
	}

	fn line_edges(&mut self, row: usize) -> (f32, f32) {
		let field_height = self.field.height().max(self.content_height());
		let inset = self.look.text_inset();
		let (top, bottom) = self.layout().row_span(row);
		(top.max(0.), (bottom + inset.top + inset.bottom).min(field_height))
	}

	pub(super) fn content_height(&mut self) -> f32 {
		field_height(self.layout().galley.rows.len(), &self.look)
	}

	pub(super) fn anchor_at(&mut self, index: usize, last_row: usize) -> Anchor {
		let left = self.layout().char_left(index).unwrap_or(0.) + self.look.text_inset().left;
		Anchor {
			left: left.max(0.),
			bottom: self.line_edges(last_row).1,
		}
	}

	pub(super) fn bounds_around(&mut self, start: usize, last_row: usize) -> Bounds {
		let left = self.layout().char_left(start).unwrap_or(0.) + self.look.text_inset().left;
		let first_row = self.layout().char_row(start);
		Bounds {
			left,
			top: self.line_edges(first_row).0,
			bottom: self.line_edges(last_row).1,
		}
	}

	pub(super) fn watch_tokens(&mut self, analysis: Option<&MathExpressionAnalysis>) {
		let props = self.props;
		let own = props.value == self.state.text;
		let (known, known_tooltips): (&[MathExpressionToken], &[MathExpressionTooltip]) = if own {
			(&props.tokens, &props.tooltips)
		} else if let Some(analysis) = analysis.filter(|analysis| analysis.source == self.state.text) {
			(&analysis.tokens, &analysis.tooltips)
		} else {
			return;
		};
		let invalid: &[MathExpressionRange] = if own { &props.errors } else { &[] };

		let rendered = self.state.rendered.as_ref();
		let redraw = rendered.is_none_or(|rendered| rendered.text != self.state.text || rendered.tokens != known || rendered.errors != invalid);
		if !redraw && rendered.is_some_and(|rendered| rendered.tooltips == known_tooltips) {
			return;
		}

		let placed = (redraw && self.state.focused).then(|| self.state.pending.unwrap_or(self.current_selection()));
		self.state.rendered = Some(Rendered {
			text: self.state.text.clone(),
			tokens: known.to_vec(),
			tooltips: known_tooltips.to_vec(),
			errors: invalid.to_vec(),
		});
		if redraw {
			self.state.pending = None;
			self.layout = None;
			if let Some(placed) = placed {
				self.set_selection(placed);
			}
			self.highlight_brackets();
			self.update_signature();
			self.update_constant();
		}
	}

	pub(super) fn tooltip_of(&self, token: usize) -> Option<&MathExpressionTooltip> {
		let rendered = self.state.rendered.as_ref()?;
		rendered.tooltips.get(rendered.tokens.get(token)?.tooltip? as usize)
	}

	pub(super) fn token_at_point(&mut self, pointer: Pos2) -> Option<usize> {
		let origin = self.text_origin();
		let layout = self.layout();
		let unit = layout.units[layout.char_at_point(pointer - origin.to_vec2())?];
		let tokens = &self.state.rendered.as_ref()?.tokens;
		tokens.iter().position(|token| token.start as usize <= unit && unit < token.end as usize)
	}
}
