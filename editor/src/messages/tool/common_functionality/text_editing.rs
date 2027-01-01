use crate::consts::COLOR_OVERLAY_BLUE_40;
use crate::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use glam::{DAffine2, DVec2};
use graph_craft::application_io::resource::{Resource, ResourceHash};
use graphene_std::text::{FALLBACK_FONT_RESOURCE, TextContext, TypesettingConfig, for_each_styled_glyph_run};
use kurbo::{Affine, BezPath, Rect, Shape};
use parley::{Affinity, AlignmentOptions, BoundingBox, Cursor, Layout, Selection};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::pen::PathStyle;
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};
use std::ops::Range;

/// How long the caret is shown and then hidden for as it blinks.
const CARET_BLINK_MILLISECONDS: u64 = 500;

/// Text laid out as it is in the artwork, so it stays in place when its editing starts and ends.
#[derive(Clone)]
struct LaidOutText {
	pub text: String,
	font: ResourceHash,
	typesetting: TypesettingConfig,
	pub layout: Layout<()>,
	/// The outlines of the glyphs that the artwork draws.
	pub outlines: Vec<BezPath>,
}

impl std::fmt::Debug for LaidOutText {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("LaidOutText").field("text", &self.text).field("typesetting", &self.typesetting).finish_non_exhaustive()
	}
}

impl LaidOutText {
	pub fn new(text: &str, font: &Resource, typesetting: TypesettingConfig) -> Self {
		let mut layout = TextContext::with_thread_local(|context| {
			let layout = context.layout_text(text, font, typesetting);
			layout.or_else(|| context.layout_text(text, &FALLBACK_FONT_RESOURCE, typesetting)).unwrap_or_default()
		});
		let outlines = glyph_outlines(&layout, text, typesetting);

		// The artwork aligns the last line of each paragraph as it draws it, so the caret and the selection need that in the layout
		if let Some(last_line_alignment) = typesetting.align.last_line_correction() {
			let options = AlignmentOptions {
				last_line_alignment: Some(last_line_alignment),
				..Default::default()
			};
			layout.align(typesetting.align.into(), options);
		}

		Self {
			text: text.to_string(),
			font: font.hash(),
			typesetting,
			layout,
			outlines,
		}
	}

	pub fn is_of(&self, text: &str, font: &Resource, typesetting: TypesettingConfig) -> bool {
		self.text == text && self.font == font.hash() && self.typesetting == typesetting
	}

	pub fn size(&self) -> DVec2 {
		// The height of a layout leaves out an empty last line
		let lines_bottom = self.layout.lines().last().map_or(0., |line| line.metrics().block_max_coord);
		let width = self.typesetting.max_width.unwrap_or_else(|| self.layout.full_width().into());
		let height = self.typesetting.max_height.unwrap_or_else(|| self.layout.height().max(lines_bottom).into());
		DVec2::new(width, height)
	}

	/// Whether a line is within the maximum height, past which lines aren't drawn.
	pub fn shows_line(&self, index: usize) -> bool {
		let Some(max_height) = self.typesetting.max_height else { return true };
		self.layout.get(index).is_none_or(|line| f64::from(line.metrics().baseline) <= max_height)
	}

	/// The ends of the underline on each line of text being composed with an input method.
	pub fn underlines(&self, composed: &Selection) -> Vec<[DVec2; 2]> {
		let shown = composed.geometry(&self.layout).into_iter().filter(|(_, line)| self.shows_line(*line));
		shown
			.filter_map(|(bounds, line)| {
				let baseline = f64::from(self.layout.get(line)?.metrics().baseline);
				Some([bounds.x0, bounds.x1].map(|x| DVec2::new(x, baseline.midpoint(bounds.y1))))
			})
			.collect()
	}

	pub fn shows_caret(&self, caret: &BoundingBox) -> bool {
		let middle = ((caret.y0 + caret.y1) / 2.) as f32;
		let line = self.layout.lines().position(|line| middle < line.metrics().block_max_coord);
		line.is_none_or(|index| self.shows_line(index))
	}

	/// The selection with its ends at these byte indices, which keeps what more is known of it if they're where it already was.
	pub fn selection_between(&self, selection: Selection, anchor: usize, focus: usize) -> Selection {
		let selection = selection.refresh(&self.layout);
		if (selection.anchor().index(), selection.focus().index()) == (anchor, focus) {
			return selection;
		}

		// The caret stays beside what was typed at the end of a line, unless that began a new line
		let cursor = |index: usize| {
			let affinity = if self.text[..index].ends_with('\n') { Affinity::Downstream } else { Affinity::Upstream };
			Cursor::from_byte_index(&self.layout, index, affinity)
		};
		Selection::new(cursor(anchor), cursor(focus))
	}

	/// The selection after a key that moves the caret.
	pub fn moved_selection(&self, selection: Selection, key: CaretKey, modifiers: ModifierKeys, is_mac: bool) -> Selection {
		let layout = &self.layout;
		let extend = modifiers.contains(ModifierKeys::SHIFT);
		let control = modifiers.contains(ModifierKeys::CONTROL);
		let mac_command = is_mac && modifiers.contains(ModifierKeys::META_OR_COMMAND);

		let by_word = modifiers.contains(ModifierKeys::ALT) || control;
		let by_paragraph = if is_mac { modifiers.contains(ModifierKeys::ALT) } else { control };
		let move_to = |index: usize| {
			let cursor = Cursor::from_byte_index(layout, index, Affinity::Downstream);
			if extend { selection.extend(cursor) } else { cursor.into() }
		};

		match key {
			CaretKey::Left if by_word => selection.previous_visual_word(layout, extend),
			CaretKey::Left if mac_command => selection.line_start(layout, extend),
			CaretKey::Left => selection.previous_visual(layout, extend),
			CaretKey::Right if by_word => selection.next_visual_word(layout, extend),
			CaretKey::Right if mac_command => selection.line_end(layout, extend),
			CaretKey::Right => selection.next_visual(layout, extend),
			CaretKey::Up if mac_command => move_to(0),
			CaretKey::Up if by_paragraph => move_to(self.previous_paragraph(selection.focus().index())),
			CaretKey::Up => selection.previous_line(layout, extend),
			CaretKey::Down if mac_command => move_to(usize::MAX),
			CaretKey::Down if by_paragraph => move_to(self.next_paragraph(selection.focus().index(), is_mac)),
			CaretKey::Down => selection.next_line(layout, extend),
			CaretKey::Home if control => move_to(0),
			CaretKey::Home => selection.line_start(layout, extend),
			CaretKey::End if control => move_to(usize::MAX),
			CaretKey::End => selection.line_end(layout, extend),
		}
	}

	/// The start of the paragraph, or of the one before it from there.
	fn previous_paragraph(&self, index: usize) -> usize {
		let before = self.text.get(..index).unwrap_or_default();
		let before = before.strip_suffix('\n').unwrap_or(before);
		before.rfind('\n').map_or(0, |line_break| line_break + 1)
	}

	/// The start of the next paragraph. On macOS, it's instead the end of the paragraph, or of the one after it from there.
	fn next_paragraph(&self, index: usize, is_mac: bool) -> usize {
		let after = self.text.get(index..).unwrap_or_default();
		let passed = usize::from(is_mac && after.starts_with('\n'));
		let line_break = after[passed..].find('\n').map(|line_break| index + passed + line_break);
		line_break.map_or(self.text.len(), |line_break| if is_mac { line_break } else { line_break + 1 })
	}

	/// The selection after a press at a point of the layout, by how many presses in a row it's the last of, and how dragging from there extends it.
	pub fn pressed_selection(&self, selection: Selection, point: DVec2, count: u32, extend: bool) -> (Selection, SelectionDrag) {
		let (layout, x, y) = (&self.layout, point.x as f32, point.y as f32);
		if extend {
			return (selection.shift_click_extension(layout, x, y), SelectionDrag::CharactersOrWords);
		}

		match count {
			0 | 1 => (Selection::from_point(layout, x, y), SelectionDrag::CharactersOrWords),
			2 => (Selection::word_from_point(layout, x, y), SelectionDrag::CharactersOrWords),
			_ => {
				let paragraph = Selection::hard_line_from_point(layout, x, y);
				let drag = SelectionDrag::Paragraph {
					start: paragraph.anchor(),
					end: paragraph.focus(),
				};
				(paragraph, drag)
			}
		}
	}

	pub fn dragged_selection(&self, selection: Selection, drag: SelectionDrag, point: DVec2) -> Selection {
		let (layout, x, y) = (&self.layout, point.x as f32, point.y as f32);
		match drag {
			SelectionDrag::CharactersOrWords => selection.extend_to_point(layout, x, y),
			SelectionDrag::Paragraph { start, end } => {
				let target = Selection::hard_line_from_point(layout, x, y);
				if target.anchor().index() < start.index() {
					Selection::new(end.refresh(layout), target.anchor())
				} else {
					Selection::new(start.refresh(layout), target.focus())
				}
			}
		}
	}
}

/// A key that moves the caret.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CaretKey {
	Left,
	Right,
	Up,
	Down,
	Home,
	End,
}

#[derive(Clone, Copy, Debug)]
enum SelectionDrag {
	CharactersOrWords,
	// Parley extends a hard-line selection by wrapped lines. Keep both ends of the original paragraph to allow reversing direction.
	Paragraph { start: Cursor, end: Cursor },
}

/// Text being edited where the Text tool draws it and handles the pointer. A hidden field in the frontend takes what's typed, which is kept in step with this.
#[derive(Clone, Debug)]
pub struct TextEditor {
	laid_out: LaidOutText,
	selection: Selection,
	/// How a selection is being dragged out, and where to so far.
	drag: Option<(SelectionDrag, DVec2)>,
	/// The bytes of the text being composed with an input method.
	composition: Option<Range<usize>>,
	focused: bool,
	/// When the caret was last put somewhere, which it starts blinking from.
	caret_placed_at: u64,
	caret_drawn: bool,
}

impl TextEditor {
	/// Starts with all of the text selected.
	pub fn new(text: &str, font: &Resource, typesetting: TypesettingConfig, time: u64) -> Self {
		let laid_out = LaidOutText::new(text, font, typesetting);
		let selection = laid_out.selection_between(Selection::default(), 0, text.len());

		Self {
			laid_out,
			selection,
			drag: None,
			composition: None,
			focused: true,
			caret_placed_at: time,
			caret_drawn: false,
		}
	}

	/// Lays the text out again if its font or typesetting changed.
	pub fn restyle(&mut self, font: &Resource, typesetting: TypesettingConfig) {
		if !self.laid_out.is_of(&self.laid_out.text, font, typesetting) {
			self.laid_out = LaidOutText::new(&self.laid_out.text, font, typesetting);
			self.selection = self.selection.refresh(&self.laid_out.layout);
		}
	}

	/// Takes what the hidden field has, with its positions counted in UTF-16 code units.
	pub fn set_field(&mut self, text: &str, [anchor, focus]: [u32; 2], composition: Option<[u32; 2]>, font: &Resource, typesetting: TypesettingConfig, time: u64) {
		let before = self.field_selection();
		if !self.laid_out.is_of(text, font, typesetting) {
			self.laid_out = LaidOutText::new(text, font, typesetting);
		}

		self.selection = self.laid_out.selection_between(self.selection, byte_index(text, anchor), byte_index(text, focus));
		self.composition = composition.map(|[start, end]| byte_index(text, start)..byte_index(text, end)).filter(|range| !range.is_empty());
		if self.field_selection() != before {
			self.caret_placed_at = time;
		}
	}

	/// The anchor and focus of the selection, counted in UTF-16 code units as the hidden field does.
	pub fn field_selection(&self) -> [u32; 2] {
		let text = &self.laid_out.text;
		[self.selection.anchor(), self.selection.focus()].map(|cursor| text.get(..cursor.index()).unwrap_or(text).encode_utf16().count() as u32)
	}

	pub fn set_focused(&mut self, focused: bool, time: u64) {
		self.focused = focused;
		self.caret_placed_at = time;
	}

	pub fn move_caret(&mut self, key: CaretKey, modifiers: ModifierKeys, is_mac: bool, time: u64) {
		self.selection = self.laid_out.moved_selection(self.selection, key, modifiers, is_mac);
		self.caret_placed_at = time;
	}

	pub fn size(&self) -> DVec2 {
		self.laid_out.size()
	}

	/// Whether the text's box contains a point in the space of its layout.
	pub fn contains(&self, point: DVec2) -> bool {
		point.cmpge(DVec2::ZERO).all() && point.cmple(self.size()).all()
	}

	pub fn press(&mut self, point: DVec2, count: u32, extend: bool, time: u64) {
		let (selection, drag) = self.laid_out.pressed_selection(self.selection, point, count, extend);
		self.selection = selection;
		self.composition = None;
		self.drag = Some((drag, point));
		self.caret_placed_at = time;
	}

	/// Returns whether that drags out the selection, which it doesn't without moving.
	pub fn drag_to(&mut self, point: DVec2, time: u64) -> bool {
		let Some((drag, dragged_to)) = self.drag else { return false };
		if point == dragged_to {
			return false;
		}

		self.drag = Some((drag, point));
		self.selection = self.laid_out.dragged_selection(self.selection, drag, point);
		self.caret_placed_at = time;
		true
	}

	pub fn end_drag(&mut self) {
		self.drag = None;
	}

	fn caret_visible(&self, time: u64) -> bool {
		self.focused && self.selection.is_collapsed() && (time.saturating_sub(self.caret_placed_at) / CARET_BLINK_MILLISECONDS).is_multiple_of(2)
	}

	/// Whether the caret has blinked since it was drawn.
	pub fn needs_blink(&self, time: u64) -> bool {
		self.caret_visible(time) != self.caret_drawn
	}

	/// The bounds of the caret, and its top and bottom, in the space of the layout.
	fn caret(&self) -> (BoundingBox, [DVec2; 2]) {
		self.caret_at(self.selection.focus())
	}

	fn caret_at(&self, cursor: Cursor) -> (BoundingBox, [DVec2; 2]) {
		let caret = cursor.geometry(&self.laid_out.layout, 0.);
		(caret, [DVec2::new(caret.x0, caret.y0), DVec2::new(caret.x0, caret.y1)])
	}

	/// Where the hidden field goes to have its caret at this one, which is where input methods open their window, or to have what's being composed begin where it does here.
	/// Gives the top left corner and the height of the caret there, kept within the viewport since browsers scroll to a caret that's out of view.
	pub fn field_placement(&self, transform: DAffine2, viewport_size: DVec2) -> (DVec2, f64) {
		let cursor = match &self.composition {
			Some(composition) => Cursor::from_byte_index(&self.laid_out.layout, composition.start, Affinity::Downstream),
			None => self.selection.focus(),
		};
		let [start, end] = self.caret_at(cursor).1.map(|point| transform.transform_point2(point));
		let limit = (viewport_size - 1.).max(DVec2::ZERO);
		let position = start.min(end).clamp(DVec2::ZERO, limit);
		let bottom = start.y.max(end.y).clamp(position.y + 1., viewport_size.y.max(position.y + 1.));
		(position, bottom - position.y)
	}

	pub fn draw(&mut self, context: &mut OverlayContext, transform: DAffine2, color: &str, time: u64) {
		let layout = &self.laid_out.layout;

		let mut selected = BezPath::new();
		for (bounds, line) in self.selection.geometry(layout) {
			if self.laid_out.shows_line(line) {
				selected.extend(Rect::new(bounds.x0, bounds.y0, bounds.x1, bounds.y1).path_elements(0.));
			}
		}
		if !self.selection.is_collapsed() && self.composition.is_none() {
			context.fill_path_unsnapped(&selected, transform, COLOR_OVERLAY_BLUE_40);
		}

		let glyphs: BezPath = self.laid_out.outlines.iter().flat_map(|outline| outline.elements().iter().copied()).collect();
		context.fill_path_unsnapped(&glyphs, transform, color);

		if let Some(composition) = &self.composition {
			// The part being converted is selected
			let composed = self.laid_out.selection_between(Selection::default(), composition.start, composition.end);
			for (underlined, thickness) in [(&composed, 1.), (&self.selection, 2.)] {
				for underline in self.laid_out.underlines(underlined) {
					let [start, end] = underline.map(|point| transform.transform_point2(point));
					context.line(start, end, Some(color), Some(thickness));
				}
			}
		}

		self.caret_drawn = self.caret_visible(time);
		let (caret, ends) = self.caret();
		if self.caret_drawn && self.laid_out.shows_caret(&caret) {
			let [start, end] = ends.map(|point| transform.transform_point2(point));
			context.line(start, end, Some(color), None);
		}
	}
}

/// The byte index of a position counted in UTF-16 code units, or of the character that it's within.
fn byte_index(text: &str, position: u32) -> usize {
	let mut passed = 0;
	for (index, character) in text.char_indices() {
		passed += character.len_utf16() as u32;
		if passed > position {
			return index;
		}
	}
	text.len()
}

#[derive(Default)]
struct OutlinePath(BezPath);

impl OutlinePen for OutlinePath {
	fn move_to(&mut self, x: f32, y: f32) {
		self.0.move_to((x, y));
	}

	fn line_to(&mut self, x: f32, y: f32) {
		self.0.line_to((x, y));
	}

	fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
		self.0.quad_to((x1, y1), (x, y));
	}

	fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
		self.0.curve_to((x1, y1), (x2, y2), (x, y));
	}

	fn close(&mut self) {
		self.0.close_path();
	}
}

/// The outlines of the glyphs that the artwork draws for laid out text, in the space of its layout.
fn glyph_outlines(layout: &Layout<()>, text: &str, typesetting: TypesettingConfig) -> Vec<BezPath> {
	let mut outlines = Vec::new();
	for_each_styled_glyph_run(layout, text, typesetting, |glyph_run, x_offset, space_extra| {
		let run = glyph_run.run();
		let font = run.font();
		let Ok(face) = FontRef::from_index(font.data.as_ref(), font.index) else { return };
		let glyphs = face.outline_glyphs();
		let coordinates: Vec<_> = run.normalized_coords().iter().map(|coordinate| NormalizedCoord::from_bits(coordinate.to_bits())).collect();

		let synthesized_tilt = run.synthesis().skew().map_or(0., |angle| f64::from(angle.to_radians().tan()));
		let tilt = typesetting.letter_tilt.to_radians().tan() + synthesized_tilt;

		let mut x = glyph_run.offset() + x_offset;
		for glyph in glyph_run.glyphs() {
			let (glyph_x, glyph_y) = (f64::from(x + glyph.x), f64::from(glyph_run.baseline() - glyph.y));
			x += glyph.advance;

			let Some(glyph_outline) = glyphs.get(GlyphId::from(glyph.id)) else { continue };
			let mut outline = OutlinePath::default();
			// This path style is the one scaled in floating point, where the fixed point of the default overflows at huge font sizes
			let settings = DrawSettings::unhinted(Size::new(run.font_size()), LocationRef::new(&coordinates)).with_path_style(PathStyle::HarfBuzz);
			if glyph_outline.draw(settings, &mut outline).is_err() {
				continue;
			}

			if !outline.0.is_empty() {
				outlines.push(Affine::new([1., 0., tilt, -1., glyph_x, glyph_y]) * outline.0);
			} else if glyph.advance > 0. {
				x += space_extra;
			}
		}
	});
	outlines
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphene_std::text::TextAlign;

	fn laid_out(text: &str, typesetting: TypesettingConfig) -> LaidOutText {
		LaidOutText::new(text, &FALLBACK_FONT_RESOURCE, typesetting)
	}

	fn within(text: &str, max_width: f64, align: TextAlign) -> LaidOutText {
		let typesetting = TypesettingConfig {
			font_size: 20.,
			max_width: Some(max_width),
			align,
			..Default::default()
		};
		laid_out(text, typesetting)
	}

	fn caret_x(laid_out: &LaidOutText, index: usize) -> f64 {
		Cursor::from_byte_index(&laid_out.layout, index, Affinity::Upstream).geometry(&laid_out.layout, 0.).x0
	}

	/// The bounds of each letter of the text, set in 100 pixel type.
	fn letters(text: &str, typesetting: TypesettingConfig) -> Vec<Rect> {
		let laid_out = laid_out(text, TypesettingConfig { font_size: 100., ..typesetting });
		laid_out.outlines.iter().map(|outline| outline.bounding_box()).collect()
	}

	fn editor(text: &str) -> TextEditor {
		TextEditor::new(text, &FALLBACK_FONT_RESOURCE, TypesettingConfig::default(), 0)
	}

	fn move_caret(editor: &mut TextEditor, key: CaretKey, modifiers: ModifierKeys) -> [u32; 2] {
		editor.move_caret(key, modifiers, false, 0);
		editor.field_selection()
	}

	#[test]
	fn letters_stand_on_the_baselines_of_their_lines() {
		let bounds = letters("LH\nT I", TypesettingConfig::default());
		assert_eq!(bounds.len(), 4, "the space has no outline");
		assert!((bounds[0].y1 - bounds[1].y1).abs() < 1.);
		assert!((bounds[2].y1 - bounds[0].y1 - 120.).abs() < 1., "a line of 1.2 times the font size lower");
		assert!(bounds[0].x1 < bounds[1].x0 && bounds[2].x1 < bounds[3].x0);
	}

	#[test]
	fn letters_are_tilted_about_their_baseline() {
		let tilted = TypesettingConfig {
			letter_tilt: 45.,
			..Default::default()
		};
		let (upright, tilted) = (letters("I", TypesettingConfig::default())[0], letters("I", tilted)[0]);
		assert!((tilted.x0 - upright.x0).abs() < 1.);
		assert!((tilted.x1 - upright.x1 - upright.height()).abs() < 1.);
	}

	#[test]
	fn letters_keep_their_shape_at_a_huge_font_size() {
		let typesetting = TypesettingConfig {
			font_size: 1_024_000.,
			..Default::default()
		};
		let height = laid_out("I", typesetting).outlines[0].bounding_box().height();
		let expected = letters("I", TypesettingConfig::default())[0].height() * 10_240.;
		assert!((height / expected - 1.).abs() < 0.01, "{height} tall, not {expected}");
	}

	#[test]
	fn the_caret_follows_the_alignment_of_the_last_line() {
		let text = "Lake Hut";
		let end = |align| caret_x(&within(text, 300., align), text.len());

		let left = end(TextAlign::JustifyLeft);
		assert!(left < 200.);
		for align in [TextAlign::AlignRight, TextAlign::JustifyRight, TextAlign::JustifyAll] {
			assert!((end(align) - 300.).abs() < 0.1, "{align:?}");
		}
		for align in [TextAlign::AlignCenter, TextAlign::JustifyCenter] {
			assert!((end(align) - (300. + left) / 2.).abs() < 0.1, "{align:?}");
		}
	}

	#[test]
	fn the_space_a_line_breaks_at_doesnt_move_an_aligned_line() {
		let text = "Lake Hut";
		let width = caret_x(&within(text, 300., TextAlign::AlignLeft), "Lake".len()) + 1.;
		let wrapped = within(text, width, TextAlign::AlignRight);
		assert_eq!(wrapped.layout.len(), 2);
		assert!((caret_x(&wrapped, "Lake".len()) - width).abs() < 0.1);
	}

	#[test]
	fn positions_are_exchanged_with_the_field_in_utf_16() {
		// The emoji is 4 bytes but 2 UTF-16 code units, and "é" is 2 bytes but 1
		let text = "a😀é b";
		let mut editor = editor(text);
		assert_eq!(editor.field_selection(), [0, 6], "all of the text starts out selected");

		editor.set_field(text, [3, 1], None, &FALLBACK_FONT_RESOURCE, TypesettingConfig::default(), 0);
		assert_eq!((editor.selection.anchor().index(), editor.selection.focus().index()), (5, 1));
		assert_eq!(editor.field_selection(), [3, 1]);
		assert_eq!(byte_index(text, 2), 1, "within the emoji");
		assert_eq!(byte_index(text, 100), text.len());
	}

	#[test]
	fn the_selection_follows_text_that_gets_shorter() {
		let mut editor = editor("Lake Hut");
		editor.set_field("é", [1, 1], None, &FALLBACK_FONT_RESOURCE, TypesettingConfig::default(), 0);
		assert_eq!(editor.field_selection(), [1, 1]);
		editor.set_field("", [0, 0], None, &FALLBACK_FONT_RESOURCE, TypesettingConfig::default(), 0);
		assert_eq!(editor.field_selection(), [0, 0]);
	}

	#[test]
	fn arrow_keys_move_the_caret_by_the_lines_of_the_artwork() {
		let mut editor = editor("Lake\nHut");
		assert_eq!(move_caret(&mut editor, CaretKey::Left, ModifierKeys::empty()), [0, 0]);
		assert_eq!(move_caret(&mut editor, CaretKey::Down, ModifierKeys::empty()), [5, 5]);
		assert_eq!(move_caret(&mut editor, CaretKey::End, ModifierKeys::SHIFT), [5, 8]);
		assert_eq!(move_caret(&mut editor, CaretKey::Home, ModifierKeys::CONTROL), [0, 0]);
		assert_eq!(move_caret(&mut editor, CaretKey::Right, ModifierKeys::CONTROL | ModifierKeys::SHIFT), [0, 4]);
	}

	#[test]
	fn a_press_without_a_drag_selects_no_further() {
		let mut editor = editor("Lake Cabin");
		let size = editor.size();
		let start = DVec2::new(1., size.y / 2.);
		editor.press(start, 2, false, 0);
		editor.end_drag();
		assert_eq!(editor.field_selection(), [0, 4]);

		let within_word = DVec2::new(size.x * 0.75, size.y / 2.);
		editor.press(within_word, 1, true, 0);
		let [_, focus] = editor.field_selection();
		assert!((6..10).contains(&focus), "{focus}");
		assert!(!editor.drag_to(within_word, 0));
		assert_eq!(editor.field_selection(), [0, focus]);
	}

	#[test]
	fn arrow_keys_move_the_caret_by_paragraphs() {
		let positions = |key, modifiers, is_mac: bool, from: usize| {
			let laid_out = laid_out("Lake\n\nHut\nCabin", TypesettingConfig::default());
			let mut index = from;
			std::iter::from_fn(|| {
				let selection = laid_out.selection_between(Selection::default(), index, index);
				let next = laid_out.moved_selection(selection, key, modifiers, is_mac).focus().index();
				(std::mem::replace(&mut index, next) != next).then_some(next)
			})
			.collect::<Vec<_>>()
		};
		assert_eq!(positions(CaretKey::Down, ModifierKeys::CONTROL, false, 2), [5, 6, 10, 15]);
		assert_eq!(positions(CaretKey::Up, ModifierKeys::CONTROL, false, 12), [10, 6, 5, 0]);
		assert_eq!(positions(CaretKey::Down, ModifierKeys::ALT, true, 2), [4, 5, 9, 15]);
		assert_eq!(positions(CaretKey::Up, ModifierKeys::ALT, true, 12), [10, 6, 5, 0]);
		assert_eq!(positions(CaretKey::Down, ModifierKeys::META_OR_COMMAND, true, 2), [15]);
	}

	#[test]
	fn the_caret_blinks_from_when_it_was_placed() {
		let mut editor = editor("Lake");
		assert!(!editor.caret_visible(0), "a selection has no caret");
		editor.move_caret(CaretKey::End, ModifierKeys::empty(), false, 1_200);
		assert!(editor.caret_visible(1_200) && editor.caret_visible(1_699));
		assert!(!editor.caret_visible(1_700));
		assert!(editor.caret_visible(2_200));

		editor.set_focused(false, 2_200);
		assert!(!editor.caret_visible(2_200));
	}

	#[test]
	fn the_field_is_at_the_caret_but_never_out_of_view() {
		let mut editor = editor("Lake");
		editor.move_caret(CaretKey::Home, ModifierKeys::empty(), false, 0);
		let viewport = DVec2::new(800., 600.);
		let placed = |transform| editor.field_placement(transform, viewport);

		let (_, line_height) = placed(DAffine2::from_translation(DVec2::new(100., 50.)));
		let (position, height) = placed(DAffine2::from_scale_angle_translation(DVec2::splat(2.), 0., DVec2::new(100., 50.)));
		assert!(position.abs_diff_eq(DVec2::new(100., 50.), 2.), "{position}");
		assert!((height - 2. * line_height).abs() < 1e-3, "twice the height of the line, {line_height}, not {height}");

		for far in [-1e6, 1e6] {
			let (position, height) = placed(DAffine2::from_translation(DVec2::splat(far)));
			assert!(position.cmpge(DVec2::ZERO).all() && position.cmplt(viewport).all(), "{position}");
			assert!(height >= 1. && position.y + height <= viewport.y);
		}
		let (_, height) = placed(DAffine2::from_scale(DVec2::splat(1e5)));
		assert!(height <= viewport.y);
	}
}
