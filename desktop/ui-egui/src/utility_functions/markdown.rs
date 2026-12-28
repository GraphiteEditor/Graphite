use crate::components::widgets::labels::text_label::{LINE_HEIGHT, MONOSPACE_FONT};
use crate::theme::*;
use egui::emath::GuiRounding;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Color32, FontId, Galley, Mesh, Rect, pos2, vec2};
use std::sync::Arc;

const CODE_LINE_HEIGHT: f32 = 18.72;
const INLINE_CODE_PADDING: f32 = 2.;

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct SpanStyle {
	bold: bool,
	italic: bool,
	code: bool,
}

pub(crate) enum Block {
	Paragraph(Vec<(String, SpanStyle)>),
	Code(String),
	Rule,
}

const ESCAPED_BACKSLASH: char = '\u{e000}';
const ESCAPED_ASTERISK: char = '\u{e001}';
const ESCAPED_BACKTICK: char = '\u{e002}';
const CODE_PLACEHOLDER: char = '\u{e003}';

fn unescape(text: &str) -> String {
	text.replace(ESCAPED_BACKSLASH, "\\").replace(ESCAPED_ASTERISK, "*").replace(ESCAPED_BACKTICK, "`")
}

fn backtick_run(characters: &[char], start: usize) -> usize {
	characters[start..].iter().take_while(|&&character| character == '`').count()
}

pub(crate) fn parse_markdown(markdown: &str) -> Vec<Block> {
	let characters: Vec<char> = markdown.chars().collect();
	let mut blocks = Vec::new();
	let mut text = String::new();
	let mut codes = Vec::new();
	let flush = |text: &mut String, codes: &mut Vec<String>, blocks: &mut Vec<Block>| {
		if !text.is_empty() {
			blocks.push(Block::Paragraph(format_spans(&std::mem::take(text), &std::mem::take(codes))));
		}
	};

	let mut index = 0;
	while index < characters.len() {
		let character = characters[index];
		let at_line_start = index == 0 || characters[index - 1] == '\n';

		if character == '\\'
			&& let Some(escaped) = characters.get(index + 1).and_then(|next| match next {
				'\\' => Some(ESCAPED_BACKSLASH),
				'*' => Some(ESCAPED_ASTERISK),
				'`' => Some(ESCAPED_BACKTICK),
				_ => None,
			}) {
			text.push(escaped);
			index += 2;
			continue;
		}

		if character == '-' && at_line_start {
			let line_end = characters[index..].iter().position(|&character| character == '\n').map_or(characters.len(), |end| index + end);
			let line: String = characters[index..line_end].iter().collect();
			let trimmed = line.trim_end_matches([' ', '\t']);
			if trimmed.len() >= 3 && trimmed.chars().all(|character| character == '-') {
				if text.ends_with('\n') {
					text.pop();
				}
				flush(&mut text, &mut codes, &mut blocks);
				blocks.push(Block::Rule);
				index = (line_end + 1).min(characters.len());
				continue;
			}
		}

		if character == '`' {
			let fence_length = backtick_run(&characters, index);
			let fence_end = index + fence_length;

			if at_line_start && fence_length >= 3 && characters.get(fence_end) == Some(&'\n') {
				let content_start = fence_end + 1;
				let mut line_start = content_start;
				let mut closing = None;
				while line_start <= characters.len() {
					let line_end = characters[line_start..]
						.iter()
						.position(|&character| character == '\n')
						.map_or(characters.len(), |end| line_start + end);
					let run = characters[line_start..line_end].iter().take_while(|&&character| character == '`').count();
					if run >= fence_length && run == line_end - line_start {
						closing = Some((line_start, line_end));
						break;
					}
					line_start = line_end + 1;
				}
				let (content_end, block_end) = match closing {
					Some((start, end)) => (start.saturating_sub(1).max(content_start), (end + 1).min(characters.len())),
					None => (characters.len(), characters.len()),
				};

				if text.ends_with('\n') {
					text.pop();
				}
				flush(&mut text, &mut codes, &mut blocks);
				blocks.push(Block::Code(characters[content_start..content_end].iter().collect()));
				index = block_end;
				continue;
			}

			let mut closing = None;
			let mut search = fence_end;
			while let Some(start) = characters[search..].iter().position(|&character| character == '`').map(|offset| search + offset) {
				let run = backtick_run(&characters, start);
				if run == fence_length {
					closing = Some(start);
					break;
				}
				search = start + run;
			}
			let Some(closing) = closing else {
				text.extend(&characters[index..fence_end]);
				index = fence_end;
				continue;
			};

			let mut code: String = characters[fence_end..closing].iter().collect();
			if code.starts_with(' ') && code.ends_with(' ') && code.chars().any(|character| character != ' ') {
				code = code[1..code.len() - 1].to_string();
			}
			codes.push(code);
			text.push(CODE_PLACEHOLDER);
			index = closing + fence_length;
			continue;
		}

		text.push(character);
		index += 1;
	}
	flush(&mut text, &mut codes, &mut blocks);
	blocks
}

fn format_spans(text: &str, codes: &[String]) -> Vec<(String, SpanStyle)> {
	let mut bold_runs = Vec::new();
	let mut rest = text;
	while let Some(start) = rest.find("**") {
		let after = &rest[start + 2..];
		match after.find("**").filter(|&end| end > 0 && !after[..end].contains('\n')) {
			Some(end) => {
				bold_runs.push((&rest[..start], false));
				bold_runs.push((&after[..end], true));
				rest = &after[end + 2..];
			}
			None => {
				bold_runs.push((&rest[..start + 1], false));
				rest = &rest[start + 1..];
			}
		}
	}
	bold_runs.push((rest, false));
	let characters: Vec<(char, bool)> = bold_runs.into_iter().flat_map(|(run, bold)| run.chars().map(move |character| (character, bold))).collect();

	let mut spans: Vec<(String, SpanStyle)> = Vec::new();
	let mut push = |text: &str, style: SpanStyle| {
		if text.is_empty() {
			return;
		}
		match spans.last_mut() {
			Some((last, last_style)) if *last_style == style => last.push_str(text),
			_ => spans.push((text.to_string(), style)),
		}
	};

	let mut code = codes.iter();
	let mut index = 0;
	while index < characters.len() {
		let closing = if characters[index].0 == '*' {
			characters[index + 1..].iter().position(|&(character, _)| character == '*').filter(|&end| end > 0)
		} else {
			None
		};
		let (italic, run) = match closing {
			Some(end) => (true, index + 1..index + 1 + end),
			None => (false, index..index + 1),
		};
		index = run.end + usize::from(italic);
		for &(character, bold) in &characters[run] {
			let style = SpanStyle { bold, italic, code: false };
			if character == CODE_PLACEHOLDER {
				push(code.next().map_or("", String::as_str), SpanStyle { code: true, ..style });
			} else {
				push(character.encode_utf8(&mut [0; 4]), style);
			}
		}
	}
	spans.into_iter().map(|(text, style)| (if style.code { text } else { unescape(&text) }, style)).collect()
}

pub(crate) fn job(spans: &[(String, SpanStyle)], color: Color32, strong_color: Color32, monospace: bool, wrap_width: f32) -> LayoutJob {
	let mut job = LayoutJob::default();
	job.wrap.max_width = wrap_width;
	let mut after_code: Option<TextFormat> = None;
	for (text, style) in spans {
		let font_id = if monospace || style.code {
			MONOSPACE_FONT
		} else {
			FontId::new(FONT_SIZE, family(style.bold, style.italic))
		};
		let inline_code = style.code && !monospace;
		let format = TextFormat {
			font_id,
			color: if style.bold { strong_color } else { color },
			line_height: Some(if inline_code { CODE_LINE_HEIGHT } else { LINE_HEIGHT }),
			valign: Align::TOP,
			..Default::default()
		};
		let padding = if after_code.is_some() { INLINE_CODE_PADDING } else { 0. } + if inline_code { INLINE_CODE_PADDING } else { 0. };
		after_code = inline_code.then(|| format.clone());
		job.append(text, padding, format);
	}
	if let Some(format) = after_code {
		job.append("", INLINE_CODE_PADDING, format);
	}
	job
}

pub(crate) fn code_job(code: String, color: Color32, wrap_width: f32) -> LayoutJob {
	let mut job = LayoutJob::simple(code, MONOSPACE_FONT, color, wrap_width);
	job.sections[0].format.line_height = Some(CODE_LINE_HEIGHT);
	job
}

/// Draws what the fonts and the layout leave out of a paragraph, given what its job was made from: the weight of bold code and the boxes behind inline code.
pub(crate) fn decorate(galley: &mut Arc<Galley>, spans: &[(String, SpanStyle)], monospace: bool) {
	embolden(galley, spans, monospace);
	if !monospace {
		paint_code_backgrounds(galley, spans);
	}
}

/// Thickens the bold text that's in the code font, which has no bold weight.
fn embolden(galley: &mut Arc<Galley>, spans: &[(String, SpanStyle)], monospace: bool) {
	let bold: Vec<bool> = spans.iter().flat_map(|(text, style)| text.chars().map(|_| style.bold && (monospace || style.code))).collect();
	if !bold.contains(&true) {
		return;
	}
	let galley = Arc::make_mut(galley);
	let mut first_char = 0;
	for placed in &mut galley.rows {
		let ends_with_newline = placed.ends_with_newline;
		let row = Arc::make_mut(&mut placed.row);
		let count = row.glyphs.len();
		for column in 0..count {
			let glyph = row.glyphs[column];
			if !bold.get(first_char + column).copied().unwrap_or(false) || glyph.uv_rect.is_nothing() {
				continue;
			}
			let mesh = &mut row.visuals.mesh;
			let first = glyph.first_vertex as usize;
			if first + 4 > mesh.vertices.len() {
				continue;
			}
			let base = mesh.vertices.len();
			mesh.vertices.extend_from_within(first..first + 4);
			for vertex in &mut mesh.vertices[base..] {
				vertex.pos.x += 0.5;
			}
			let base = base as u32;
			mesh.indices.extend([base, base + 1, base + 2, base + 2, base + 1, base + 3]);
		}
		row.visuals.mesh_bounds = row.visuals.mesh.calc_bounds();
		first_char += count + usize::from(ends_with_newline);
	}
}

fn paint_code_backgrounds(galley: &mut Arc<Galley>, spans: &[(String, SpanStyle)]) {
	let code: Vec<bool> = spans.iter().flat_map(|(text, style)| text.chars().map(|_| style.code)).collect();
	if !code.contains(&true) {
		return;
	}
	let pixels_per_point = galley.pixels_per_point;
	let galley = Arc::make_mut(galley);
	let mut first_char = 0;
	for placed in &mut galley.rows {
		let ends_with_newline = placed.ends_with_newline;
		let row = Arc::make_mut(&mut placed.row);
		let mut boxes: Vec<Rect> = Vec::new();
		let mut in_code = false;
		for (column, glyph) in row.glyphs.iter().enumerate() {
			let is_code = code.get(first_char + column).copied().unwrap_or(false);
			if is_code {
				let rect = Rect::from_min_size(pos2(glyph.pos.x, glyph.pos.y - glyph.font_ascent), vec2(glyph.advance_width, glyph.font_height));
				match boxes.last_mut() {
					Some(last) if in_code => *last = last.union(rect),
					_ => boxes.push(rect),
				}
			}
			in_code = is_code;
		}
		first_char += row.glyphs.len() + usize::from(ends_with_newline);
		if boxes.is_empty() {
			continue;
		}

		let mut mesh = Mesh::default();
		for rect in boxes {
			mesh.add_colored_rect(rect.expand2(vec2(INLINE_CODE_PADDING, 0.)).round_to_pixels(pixels_per_point), COLOR_3_DARKGRAY);
		}
		let (vertices, indices) = (mesh.vertices.len(), mesh.indices.len());
		for glyph in &mut row.glyphs {
			glyph.first_vertex += vertices as u32;
		}
		let visuals = &mut row.visuals;
		visuals.glyph_index_start += indices;
		visuals.glyph_vertex_range = visuals.glyph_vertex_range.start + vertices..visuals.glyph_vertex_range.end + vertices;
		mesh.append(std::mem::take(&mut visuals.mesh));
		visuals.mesh = mesh;
		visuals.mesh_bounds = visuals.mesh.calc_bounds();
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use epaint::text::{Fonts, TextOptions};

	fn spans(markdown: &str) -> Vec<(String, bool, bool, bool)> {
		match parse_markdown(markdown).into_iter().next() {
			Some(Block::Paragraph(spans)) => spans.into_iter().map(|(text, style)| (text, style.bold, style.italic, style.code)).collect(),
			_ => Vec::new(),
		}
	}

	fn blocks(markdown: &str) -> Vec<String> {
		parse_markdown(markdown)
			.iter()
			.map(|block| match block {
				Block::Paragraph(spans) => spans.iter().map(|(text, _)| text.as_str()).collect(),
				Block::Code(code) => format!("code {code}"),
				Block::Rule => "rule".to_string(),
			})
			.collect()
	}

	#[test]
	fn spans_take_the_tooltip_subset() {
		assert_eq!(
			spans("a **b** c"),
			[("a ".into(), false, false, false), ("b".into(), true, false, false), (" c".into(), false, false, false)]
		);
		assert_eq!(
			spans("*x* `**y**`"),
			[("x".into(), false, true, false), (" ".into(), false, false, false), ("**y**".into(), false, false, true)]
		);
		assert_eq!(spans(r"\*not\* italic"), [("*not* italic".into(), false, false, false)]);
		assert_eq!(spans(r"a \\ b"), [(r"a \ b".into(), false, false, false)]);
		assert_eq!(spans(r"\`not code\`"), [("`not code`".into(), false, false, false)]);
		assert_eq!(
			spans("*a **b** c*"),
			[("a ".into(), false, true, false), ("b".into(), true, true, false), (" c".into(), false, true, false)],
			"italic around bold"
		);
	}

	#[test]
	fn code_within_bold_text_is_thickened() {
		let mut fonts = Fonts::new(TextOptions::default(), font_definitions());
		let mut fonts = fonts.with_pixels_per_point(1.);
		let mut vertices = |markdown: &str| {
			let Some(Block::Paragraph(spans)) = parse_markdown(markdown).into_iter().next() else {
				panic!("one paragraph")
			};
			let mut galley = fonts.layout_job(job(&spans, Color32::WHITE, Color32::WHITE, false, f32::INFINITY));
			decorate(&mut galley, &spans, false);
			galley.rows[0].visuals.mesh.vertices.len()
		};
		assert_eq!(vertices("**`x` y**"), vertices("`x` y") + 4, "the code is drawn twice, and the rest is in a bold font");
	}

	#[test]
	fn code_spans_close_on_a_run_of_the_same_length() {
		assert_eq!(spans("``a`b``"), [("a`b".into(), false, false, true)]);
		assert_eq!(spans("`` `a` ``"), [("`a`".into(), false, false, true)], "one space is trimmed from each end");
		assert_eq!(spans("`  `"), [("  ".into(), false, false, true)], "only spaces aren't trimmed");
		assert_eq!(spans("a `b"), [("a `b".into(), false, false, false)], "an unclosed run stays as it is");
		assert_eq!(
			spans("**a\nb**"),
			[("*".into(), false, false, false), ("a\nb".into(), false, true, false), ("*".into(), false, false, false)],
			"bold stays on one line, where italic doesn't"
		);
	}

	#[test]
	fn blocks_split_at_code_blocks_and_dividers() {
		assert_eq!(blocks("Above\n```\n[1 2]\n```\nBelow\n---\nAfter"), ["Above", "code [1 2]", "Below", "rule", "After"]);
		assert_eq!(blocks("A\n----  \nB"), ["A", "rule", "B"], "a divider may have more hyphens and trailing spaces");
		assert_eq!(blocks("A\n-- B"), ["A\n-- B"]);
		assert_eq!(blocks("````\na\n```\nb"), ["code a\n```\nb"], "only a fence at least as long closes a block, or else the end");
	}
}
