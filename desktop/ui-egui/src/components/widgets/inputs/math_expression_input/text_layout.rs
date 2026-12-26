use super::style::MathExpressionInputStyle;
use crate::utility_functions::math_expression::{MathStyle, math_glyph, operator_glyph};
use egui::emath::GuiRounding;
use egui::text::{CCursor, LayoutJob, TextFormat};
use egui::{Color32, Context, FontId, Galley, Pos2, Rect};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{MathExpressionRole, MathExpressionToken};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq)]
enum Brace {
	None,
	Opening,
	Closing,
}

#[derive(Clone, Copy)]
pub(super) struct CharStyle {
	size: f32,
	top: f32,
	brace: Brace,
}

impl CharStyle {
	fn letter_spacing(self) -> f32 {
		if self.brace == Brace::Opening { 0.2 * self.size } else { 0. }
	}

	fn margin_left(self) -> f32 {
		if self.brace == Brace::Closing { 0.2 * self.size } else { 0. }
	}
}

#[derive(Clone, Copy, Debug)]
pub(super) struct CharBox {
	pub(super) row: usize,
	pub(super) left: f32,
	pub(super) right: f32,
	pub(super) glyph_right: f32,
	size: f32,
	top: f32,
}

pub(super) struct TextLayout {
	pub(super) galley: Arc<Galley>,
	pub(super) chars: Vec<CharBox>,
	pub(super) units: Vec<usize>,
	pub(super) baseline: f32,
	pub(super) ascent: f32,
	pub(super) font_size: f32,
	line_height: f32,
}

impl TextLayout {
	fn char_of(&self, unit: usize) -> usize {
		self.units.partition_point(|&offset| offset <= unit).saturating_sub(1)
	}

	fn char_box(&self, unit: usize) -> Option<&CharBox> {
		self.chars.get(self.char_of(unit))
	}

	fn last_row(&self) -> usize {
		self.galley.rows.len().saturating_sub(1)
	}

	pub(super) fn char_row(&self, unit: usize) -> usize {
		self.char_box(unit).map_or(self.last_row(), |found| found.row)
	}

	pub(super) fn caret_row(&self, unit: usize) -> usize {
		let index = self.char_of(unit).into();
		self.galley.layout_from_cursor(CCursor { index, prefer_next_row: true }).row
	}

	pub(super) fn char_left(&self, unit: usize) -> Option<f32> {
		if let Some(found) = self.char_box(unit) {
			return Some(found.left);
		}
		(!self.chars.is_empty()).then(|| self.galley.pos_from_cursor(CCursor::new(self.chars.len())).min.x)
	}

	pub(super) fn row_span(&self, row: usize) -> (f32, f32) {
		self.galley
			.rows
			.get(row)
			.map_or((0., self.line_height), |placed| (placed.pos.y, placed.pos.y + placed.row.size.y.max(self.line_height)))
	}

	pub(super) fn content_area(&self, found: &CharBox) -> (f32, f32) {
		let (row_top, _) = self.row_span(found.row);
		let baseline = row_top + self.baseline + found.top;
		let ascent = (self.ascent / self.font_size * found.size).round();
		let descent = ((self.font_size - self.ascent) / self.font_size * found.size).round();
		(baseline - ascent, baseline + descent)
	}

	/// The caret's top and bottom, which are those of the character it follows, or at the start of a row, of the one after it.
	pub(super) fn caret_area(&self, cursor: CCursor) -> (f32, f32) {
		let row = self.galley.layout_from_cursor(cursor).row;
		let caret = cursor.index.0;
		let mut beside = [caret.checked_sub(1), Some(caret)].into_iter().flatten().filter_map(|index| self.chars.get(index));
		if let Some(found) = beside.find(|found| found.row == row) {
			return self.content_area(found);
		}

		let top = self.row_span(row).0 + self.baseline - self.ascent;
		(top, top + self.font_size)
	}

	pub(super) fn char_at_point(&self, point: Pos2) -> Option<usize> {
		self.chars.iter().position(|found| {
			let (top, bottom) = self.content_area(found);
			(found.left..found.right).contains(&point.x) && (top..bottom).contains(&point.y)
		})
	}
}

fn strut(ctx: &Context, look: &MathExpressionInputStyle) -> (f32, f32) {
	let font = &look.layout.text_style.font_id;
	let format = TextFormat {
		font_id: font.clone(),
		line_height: Some(look.line_height),
		..Default::default()
	};
	let galley = ctx.fonts_mut(|fonts| fonts.layout_job(LayoutJob::single_section("0".to_string(), format)));
	let ascent = galley.rows[0].row.glyphs[0].font_face_ascent.round();
	((look.line_height - font.size) / 2. + ascent, ascent)
}

fn role_color(role: Option<MathExpressionRole>, character: char, look: &MathExpressionInputStyle) -> Color32 {
	let inherited = look.layout.text_style.color;
	match role {
		Some(MathExpressionRole::Number) => look.tokens.number,
		Some(MathExpressionRole::Variable) => look.tokens.variable,
		Some(MathExpressionRole::Matrix | MathExpressionRole::MatrixLiteral) => look.tokens.matrix,
		Some(MathExpressionRole::Basis) => match character {
			'i' => look.tokens.basis_i,
			'j' => look.tokens.basis_j,
			'k' => look.tokens.basis_k,
			_ => inherited,
		},
		Some(MathExpressionRole::Function) => look.tokens.function,
		Some(MathExpressionRole::Operator | MathExpressionRole::Keyword) => look.tokens.operator,
		Some(MathExpressionRole::Bracket) => look.tokens.bracket,
		Some(MathExpressionRole::Error) => look.tokens.error,
		None => inherited,
	}
}

fn display_glyph(character: char, role: Option<MathExpressionRole>) -> char {
	match role {
		Some(MathExpressionRole::Matrix) => math_glyph(character, MathStyle::Bold),
		Some(MathExpressionRole::Variable | MathExpressionRole::Basis) => math_glyph(character, MathStyle::Italic),
		Some(MathExpressionRole::Operator) => operator_glyph(character),
		_ => character,
	}
}

fn char_style(character: char, index: usize, token: Option<&MathExpressionToken>, font_size: f32) -> CharStyle {
	let Some(token) = token else {
		return CharStyle {
			size: font_size,
			top: 0.,
			brace: Brace::None,
		};
	};

	let level = token.superscript.min(3) as i32;
	let subscript = i32::from(token.subscript.is_some_and(|subscript| index - token.start as usize >= subscript as usize));
	let relative = level > 0 || subscript > 0;

	let size = if relative {
		font_size * 0.8_f32.powi(level + subscript)
	} else if token.role == MathExpressionRole::Keyword {
		font_size * 0.8
	} else {
		font_size
	};
	let top = if relative {
		(-0.8 * size * (1.25_f32.powi(level) - 1.)) / 0.8_f32.powi(subscript) + 0.25 * size * subscript as f32
	} else {
		0.
	};
	let brace = match (token.role, character) {
		(MathExpressionRole::Bracket, '{') => Brace::Opening,
		(MathExpressionRole::Bracket, '}') => Brace::Closing,
		_ => Brace::None,
	};
	CharStyle { size, top, brace }
}

pub(super) fn text_job(text: &str, tokens: &[MathExpressionToken], look: &MathExpressionInputStyle, wrap_width: f32) -> (LayoutJob, Vec<CharStyle>) {
	let font = &look.layout.text_style.font_id;
	let mut job = LayoutJob::default();
	job.wrap.max_width = wrap_width;
	job.first_row_min_height = look.line_height;

	let format = |size: f32, color: Color32| TextFormat {
		font_id: FontId::new(size, font.family.clone()),
		color,
		line_height: Some(look.line_height),
		..Default::default()
	};

	let mut styles = Vec::with_capacity(text.len());
	let mut next = 0;
	let mut index = 0;
	let mut letter_spacing = 0.;
	for character in text.chars() {
		while next < tokens.len() && tokens[next].end as usize <= index {
			next += 1;
		}
		let token = tokens.get(next).filter(|token| token.start as usize <= index);
		let style = char_style(character, index, token, font.size);
		let role = token.map(|token| token.role);

		if character == '\n' {
			job.append("\n", 0., format(font.size, role_color(None, character, look)));
			letter_spacing = 0.;
		} else {
			let glyph = display_glyph(character, role);
			job.append(
				glyph.encode_utf8(&mut [0; 4]),
				letter_spacing + style.margin_left(),
				format(style.size, role_color(role, character, look)),
			);
			letter_spacing = style.letter_spacing();
		}

		styles.push(style);
		index += character.len_utf16();
	}
	(job, styles)
}

pub(super) fn layout_text(ctx: &Context, text: &str, tokens: &[MathExpressionToken], look: &MathExpressionInputStyle, width: f32) -> TextLayout {
	let font_size = look.layout.text_style.font_id.size;
	let (job, styles) = text_job(text, tokens, look, width);
	let mut galley = ctx.fonts_mut(|fonts| fonts.layout_job(job));
	let (baseline, ascent) = strut(ctx, look);
	let pixels_per_point = ctx.pixels_per_point();

	{
		let galley = Arc::make_mut(&mut galley);
		let mut first_char = 0;
		for placed in &mut galley.rows {
			let ends_with_newline = placed.ends_with_newline;
			let row = Arc::make_mut(&mut placed.row);
			let count = row.glyphs.len();
			for column in 0..count {
				let style = styles[first_char + column];
				let target = (baseline + style.top).round_to_pixels(pixels_per_point);
				let glyph = &mut row.glyphs[column];
				let shift = target - glyph.pos.y;
				glyph.pos.y = target;
				let (has_quad, first_vertex) = (!glyph.uv_rect.is_nothing(), glyph.first_vertex as usize);
				if shift != 0. && has_quad {
					for vertex in row.visuals.mesh.vertices.iter_mut().skip(first_vertex).take(4) {
						vertex.pos.y += shift;
					}
				}
			}
			row.visuals.mesh_bounds = row.visuals.mesh.calc_bounds();
			first_char += count + usize::from(ends_with_newline);
		}
		galley.mesh_bounds = galley
			.rows
			.iter()
			.fold(Rect::NOTHING, |bounds, placed| bounds.union(placed.row.visuals.mesh_bounds.translate(placed.pos.to_vec2())));
	}

	let mut chars = Vec::with_capacity(styles.len());
	for (row, placed) in galley.rows.iter().enumerate() {
		for glyph in &placed.row.glyphs {
			let style = styles[chars.len()];
			let left = placed.pos.x + glyph.pos.x;
			let glyph_right = left + glyph.advance_width;
			let right = glyph_right + style.letter_spacing();
			chars.push(CharBox {
				row,
				left,
				right,
				glyph_right,
				size: style.size,
				top: style.top,
			});
		}
		if placed.ends_with_newline {
			let x = placed.pos.x + placed.row.size.x;
			chars.push(CharBox {
				row,
				left: x,
				right: x,
				glyph_right: x,
				size: font_size,
				top: 0.,
			});
		}
	}

	let mut offsets = Vec::with_capacity(styles.len() + 1);
	let mut offset = 0;
	for character in text.chars() {
		offsets.push(offset);
		offset += character.len_utf16();
	}
	offsets.push(offset);

	TextLayout {
		galley,
		chars,
		units: offsets,
		baseline,
		ascent,
		font_size,
		line_height: look.line_height,
	}
}

#[cfg(test)]
mod tests {
	use super::super::style::look;
	use super::super::tests::themed;
	use super::*;

	#[test]
	fn characters_are_typeset_by_their_tokens() {
		let token = |role, superscript, subscript| MathExpressionToken {
			start: 0,
			end: 2,
			role,
			superscript,
			subscript,
			partner: None,
			separates: None,
			tooltip: None,
			literal: None,
		};
		let plain = char_style('x', 0, None, 16.);
		assert_eq!((plain.size, plain.top), (16., 0.));

		let keyword = char_style('o', 0, Some(&token(MathExpressionRole::Keyword, 0, None)), 16.);
		assert_eq!((keyword.size, keyword.top), (12.8, 0.));

		let exponent = char_style('2', 0, Some(&token(MathExpressionRole::Number, 1, None)), 16.);
		assert!((exponent.size - 12.8).abs() < 1e-4 && (exponent.top + 2.56).abs() < 1e-4);

		let deep = char_style('2', 0, Some(&token(MathExpressionRole::Number, 5, None)), 16.);
		let third = char_style('2', 0, Some(&token(MathExpressionRole::Number, 3, None)), 16.);
		assert_eq!((deep.size, deep.top), (third.size, third.top));

		let name = token(MathExpressionRole::Variable, 0, Some(1));
		assert_eq!(char_style('x', 0, Some(&name), 16.).size, 16.);
		let subscript = char_style('1', 1, Some(&name), 16.);
		assert!((subscript.size - 12.8).abs() < 1e-4 && (subscript.top - 3.2).abs() < 1e-4);

		assert_eq!(display_glyph('x', Some(MathExpressionRole::Variable)), '𝑥');
		assert_eq!(display_glyph('-', Some(MathExpressionRole::Operator)), '−');
		assert_eq!(display_glyph('-', None), '-');
	}

	#[test]
	fn every_character_has_a_box_and_a_caret_after_a_newline_starts_the_next_row() {
		let ctx = Context::default();
		ctx.set_fonts(crate::theme::font_definitions());
		crate::theme::register(&ctx);
		ctx.run_ui(egui::RawInput::default(), |ui| {
			let layout = layout_text(ui.ctx(), "𝑥+\n1", &[], &look(ui, false), f32::INFINITY);
			assert_eq!(layout.units, [0, 2, 3, 4, 5]);
			assert_eq!(layout.chars.len(), 4);
			assert_eq!(layout.char_of(1), 0, "inside a surrogate pair is its character");
			assert!(layout.char_box(5).is_none());
			assert_eq!((layout.char_row(2), layout.caret_row(3), layout.caret_row(4), layout.caret_row(99)), (0, 0, 1, 1));
		})
		.textures_delta
		.clear();
	}

	#[test]
	fn the_caret_is_as_tall_as_the_character_it_follows() {
		themed(|ui| {
			let exponent = MathExpressionToken {
				start: 1,
				end: 2,
				role: MathExpressionRole::Number,
				superscript: 1,
				subscript: None,
				partner: None,
				separates: None,
				tooltip: None,
				literal: None,
			};
			let layout = layout_text(ui.ctx(), "x2", &[exponent], &look(ui, false), f32::INFINITY);
			let empty = layout_text(ui.ctx(), "", &[], &look(ui, false), f32::INFINITY);

			let areas = [0, 1, 2].map(|caret| layout.caret_area(CCursor::new(caret)));
			assert_eq!((areas[0], areas[1]), (empty.caret_area(CCursor::new(0)), areas[0]));
			let (top, bottom) = areas[2];
			assert!(bottom - top < areas[1].1 - areas[1].0 && bottom < areas[1].1, "{areas:?}");
		});
	}

	#[test]
	fn each_role_has_its_color_and_the_rest_inherits_the_texts() {
		themed(|ui| {
			let rgb = Color32::from_rgb;
			let disabled = look(ui, true);
			let color = |role: MathExpressionRole, character: char| role_color(Some(role), character, &disabled);
			assert_eq!(color(MathExpressionRole::Number, '1'), rgb(0xee, 0xee, 0xee));
			assert_eq!(color(MathExpressionRole::Variable, 'x'), rgb(0xff, 0xf9, 0xa8));
			assert_eq!(color(MathExpressionRole::Matrix, 'A'), rgb(0xa0, 0x95, 0xff));
			assert_eq!(color(MathExpressionRole::MatrixLiteral, '['), rgb(0xa0, 0x95, 0xff));
			assert_eq!(color(MathExpressionRole::Basis, 'i'), rgb(0xff, 0x63, 0x63));
			assert_eq!(color(MathExpressionRole::Basis, 'j'), rgb(0x66, 0xc1, 0x4a));
			assert_eq!(color(MathExpressionRole::Basis, 'k'), rgb(0x76, 0xb6, 0xff));
			assert_eq!(color(MathExpressionRole::Function, 'f'), rgb(0xc9, 0xc2, 0xff));
			assert_eq!(color(MathExpressionRole::Operator, '+'), rgb(0xff, 0xff, 0xff));
			assert_eq!(color(MathExpressionRole::Keyword, 'o'), rgb(0xff, 0xff, 0xff));
			assert_eq!(color(MathExpressionRole::Bracket, '('), rgb(0xf2, 0xb5, 0x32));
			assert_eq!(color(MathExpressionRole::Error, '?'), rgb(0xff, 0x00, 0x00));

			assert_eq!(color(MathExpressionRole::Basis, 'e'), Color32::from_gray(0x88));
			assert_eq!(role_color(None, ' ', &disabled), Color32::from_gray(0x88));
			assert_eq!(role_color(None, ' ', &look(ui, false)), Color32::from_gray(0xee));
		});
	}
}
