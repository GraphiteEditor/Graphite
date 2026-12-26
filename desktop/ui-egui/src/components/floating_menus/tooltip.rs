use crate::components::editor::{self, Cx};
use crate::components::layout::atoms;
use crate::components::layout::flex::{self, FlexItem};
use crate::components::layout::floating_menu::{FloatingMenu, MenuType};
use crate::components::widgets::labels::shortcut_label::{self, KEY_LABEL_HEIGHT, ShortcutStyle};
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use crate::utility_functions::markdown::{self, SpanStyle, parse_markdown};
use egui::class::Classes;
use egui::text::LayoutJob;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, Direction, Frame, Galley, Id, IdSalt, Margin, Rect, Sense, TextWrapMode, Ui, Vec2, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use std::sync::Arc;

const SHORTCUT_MARGIN_LEFT: f32 = 8.;
const CODE_PADDING_LEFT: f32 = 8.;
const DESCRIPTION_MARGIN_TOP: f32 = 4.;
const PRE_MARGIN_TOP: f32 = 4.;
const PRE_PADDING: Vec2 = vec2(4., 2.);
const HR_MARGIN: f32 = 8.;
const HR_HEIGHT: f32 = 1.;

const HEADER: &str = "header";
const SHORTCUT: &str = "shortcut";

#[derive(Clone, Debug)]
pub(crate) struct TooltipStyle {
	pub max_width: f32,
	pub label: Color32,
	pub shortcut_margin_left: f32,
	pub code: Color32,
	pub code_strong: Color32,
	pub code_frame: Frame,
	pub description: Color32,
	pub description_margin_top: f32,
	pub pre: Frame,
	pub rule: Frame,
	pub rule_height: f32,
}

impl WidgetStyle for TooltipStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> TooltipStyle {
	TooltipStyle {
		max_width: max_width(args.ctx.content_rect().width()),
		label: COLOR_E_NEARWHITE,
		shortcut_margin_left: SHORTCUT_MARGIN_LEFT,
		code: COLOR_B_LIGHTGRAY,
		code_strong: COLOR_E_NEARWHITE,
		code_frame: Frame::new().inner_margin(Margin {
			left: CODE_PADDING_LEFT as i8,
			..Margin::ZERO
		}),
		description: COLOR_B_LIGHTGRAY,
		description_margin_top: DESCRIPTION_MARGIN_TOP,
		pre: Frame::new()
			.fill(COLOR_3_DARKGRAY)
			.inner_margin(Margin::symmetric(PRE_PADDING.x as i8, PRE_PADDING.y as i8))
			.outer_margin(Margin {
				top: PRE_MARGIN_TOP as i8,
				..Margin::ZERO
			}),
		rule: Frame::new().fill(COLOR_5_DULLGRAY).outer_margin(Margin::symmetric(0, HR_MARGIN as i8)),
		rule_height: HR_HEIGHT,
	}
}

pub(crate) fn show(ui: &Ui, cx: &mut Cx) {
	let Some(position) = cx.stores.tooltip.visible_at else { return };
	let Some(content) = editor::frame(ui.ctx(), |frame| frame.tooltip.take()) else { return };
	let menu = FloatingMenu::new(Id::unique("tooltip"), Rect::from_min_size(position, Vec2::ZERO), MenuType::Tooltip, MenuDirection::Bottom);
	show_menu(ui, &content, menu);
	editor::frame(ui.ctx(), |frame| frame.tooltip = Some(content));
}

pub(crate) fn show_given(ui: &Ui, id: Id, content: &TooltipContent, bounds: Rect) {
	show_menu(ui, content, given_menu(id, bounds));
}

fn given_menu(id: Id, bounds: Rect) -> FloatingMenu {
	let position = pos2(bounds.min.x, bounds.center().y);
	FloatingMenu::new(id, Rect::from_min_size(position, Vec2::ZERO), MenuType::Tooltip, MenuDirection::Bottom)
		.start_aligned()
		.gap(bounds.height() / 2.)
}

fn show_menu(ui: &Ui, content: &TooltipContent, menu: FloatingMenu) {
	let style = theme::style::<TooltipStyle>(ui, &Classes::default(), WidgetState::Noninteractive);
	let mut fonts = |job| ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));
	let shortcut_width = content.shortcut.as_ref().map(|shortcut| shortcut_label::width(ui, shortcut, ShortcutStyle::Default));
	let header = Header::new(content, &style, shortcut_width, &mut fonts);
	let header_width = atoms::natural_size(ui, header.container(&style)).x;
	let Some(layout) = Layout::new(content, &style, header, header_width, fonts) else { return };

	menu.show(ui, &mut true, |ui| {
		let (rect, _) = ui.allocate_exact_size(atoms::natural_size(ui, layout.container(ui, &style)), Sense::hover());
		let custom = layout.container(ui, &style).measure(ui, rect.size()).paint_at(ui, rect);
		let Some(header) = atoms::custom_rect(&custom, IdSalt::new(HEADER)) else { return };
		let custom = layout.header.container(&style).measure(ui, header.size()).paint_at(ui, header);
		if let Some(shortcut) = &content.shortcut
			&& let Some(slot) = atoms::custom_rect(&custom, IdSalt::new(SHORTCUT))
		{
			shortcut_label::paint(ui, shortcut, slot.left_center(), ShortcutStyle::Default);
		}
	});
}

fn max_width(window_width: f32) -> f32 {
	(window_width / 2.).min(400.)
}

enum Block {
	Text(Arc<Galley>),
	Code(Arc<Galley>),
	Rule,
}

struct HeaderText {
	spans: Vec<(String, SpanStyle)>,
	color: Color32,
	strong_color: Color32,
	monospace: bool,
}

impl HeaderText {
	fn new(text: &str, color: Color32, strong_color: Color32, monospace: bool) -> Self {
		let spans = parse_markdown(text.trim())
			.into_iter()
			.flat_map(|block| match block {
				markdown::Block::Paragraph(spans) => spans,
				_ => Vec::new(),
			})
			.collect();
		Self {
			spans,
			color,
			strong_color,
			monospace,
		}
	}

	fn is_empty(&self) -> bool {
		self.spans.is_empty()
	}

	fn job(&self, width: f32) -> LayoutJob {
		markdown::job(&self.spans, self.color, self.strong_color, self.monospace, width)
	}

	fn lay_out(&self, width: f32, layout: &mut impl FnMut(LayoutJob) -> Arc<Galley>) -> Arc<Galley> {
		let mut galley = layout(self.job(width));
		markdown::decorate(&mut galley, &self.spans, self.monospace);
		galley
	}

	fn natural_width(&self, layout: &mut impl FnMut(LayoutJob) -> Arc<Galley>) -> f32 {
		if self.is_empty() { 0. } else { layout(self.job(f32::INFINITY)).size().x }
	}
}

struct Header {
	label: Option<(Arc<Galley>, f32)>,
	shortcut: Option<f32>,
	code: Option<(Arc<Galley>, f32)>,
}

impl Header {
	fn new(content: &TooltipContent, style: &TooltipStyle, shortcut: Option<f32>, layout: &mut impl FnMut(LayoutJob) -> Arc<Galley>) -> Self {
		let label = HeaderText::new(&content.label, style.label, style.label, false);
		let code = HeaderText::new(&content.code, style.code, style.code_strong, true);

		let shortcut_margin = if shortcut.is_some() && !label.is_empty() { style.shortcut_margin_left } else { 0. };
		let code_margin = if code.is_empty() { 0. } else { style.code_frame.total_margin().sum().x };
		let items = [
			FlexItem::hug(label.natural_width(layout)),
			FlexItem {
				margin_left: shortcut_margin,
				..FlexItem::fixed(shortcut.unwrap_or(0.))
			},
			FlexItem {
				margin_left: code_margin,
				..FlexItem::hug(code.natural_width(layout))
			},
		];

		// The label and the code each shrink and wrap where they don't fit beside each other
		let natural_width: f32 = items.iter().map(|item| item.margin_left + item.natural()).sum();
		let (label_width, code_width) = if natural_width > style.max_width {
			let widths = flex::resolve(&items, style.max_width);
			(widths[0], widths[2])
		} else {
			(items[0].basis, items[2].basis)
		};

		let mut wrapped = |text: &HeaderText, width: f32| (!text.is_empty()).then(|| (text.lay_out(width, layout), width));
		Self {
			label: wrapped(&label, label_width),
			shortcut,
			code: wrapped(&code, code_width),
		}
	}

	fn container<'a>(&self, style: &TooltipStyle) -> ContainerAtom<'a> {
		let row = || ContainerAtom::new(()).gap(0.).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
		let text = |galley: &Arc<Galley>, width: f32| Atom::from(galley.clone()).atom_size(vec2(width, galley.size().y)).atom_align(Align2::LEFT_TOP);

		let mut container = row().fallback_text_color(style.label);
		if let Some((label, width)) = &self.label {
			container.push_right(text(label, *width));
		}
		if let Some(width) = self.shortcut {
			if self.label.is_some() {
				container.push_right(Atom::default().atom_size(vec2(style.shortcut_margin_left, 0.)));
			}
			container.push_right(Atom::custom(IdSalt::new(SHORTCUT), vec2(width, KEY_LABEL_HEIGHT)));
		}
		if let Some((code, width)) = &self.code {
			container.push_right(Atom::grow());
			let mut end = row().frame(style.code_frame).fallback_text_color(style.code);
			end.push_right(text(code, *width));
			container.push_right(Atom::container(end));
		}
		container
	}
}

struct Layout {
	header: Header,
	blocks: Vec<Block>,
	width: f32,
}

impl Layout {
	fn new(content: &TooltipContent, style: &TooltipStyle, header: Header, header_width: f32, mut layout: impl FnMut(LayoutJob) -> Arc<Galley>) -> Option<Self> {
		let description = parse_markdown(content.description.trim());
		if header.label.is_none() && description.is_empty() {
			return None;
		}

		let pre_margin = style.pre.total_margin().sum().x;
		let mut width = header_width;
		for block in &description {
			width = width.max(match block {
				markdown::Block::Paragraph(spans) => layout(markdown::job(spans, style.description, style.description, false, f32::INFINITY)).size().x,
				markdown::Block::Code(code) => layout(markdown::code_job(code.clone(), style.description, f32::INFINITY)).size().x + pre_margin,
				markdown::Block::Rule => 0.,
			});
		}
		let width = width.min(style.max_width);

		let blocks = description
			.into_iter()
			.map(|block| match block {
				markdown::Block::Paragraph(spans) => {
					let mut galley = layout(markdown::job(&spans, style.description, style.description, false, width));
					markdown::decorate(&mut galley, &spans, false);
					Block::Text(galley)
				}
				markdown::Block::Code(code) => Block::Code(layout(markdown::code_job(code, style.description, width - pre_margin))),
				markdown::Block::Rule => Block::Rule,
			})
			.collect();

		Some(Self { header, blocks, width })
	}

	fn container<'a>(&self, ui: &Ui, style: &TooltipStyle) -> ContainerAtom<'a> {
		let mut container = ContainerAtom::new(())
			.direction(Direction::TopDown)
			.gap(style.description_margin_top)
			.align2(Align2::LEFT_TOP)
			.wrap_mode(TextWrapMode::Extend);
		let header = self.header.container(style);
		if !header.is_empty() {
			let size = vec2(self.width, atoms::natural_size(ui, header).y);
			container.push_right(Atom::custom(IdSalt::new(HEADER), size).atom_align(Align2::LEFT_TOP));
		}
		if !self.blocks.is_empty() {
			container.push_right(Atom::container(self.description(style)));
		}
		container
	}

	fn description<'a>(&self, style: &TooltipStyle) -> ContainerAtom<'a> {
		let column = || {
			ContainerAtom::new(())
				.direction(Direction::TopDown)
				.gap(0.)
				.align2(Align2::LEFT_TOP)
				.wrap_mode(TextWrapMode::Extend)
				.min_size(vec2(self.width, 0.))
				.fallback_text_color(style.description)
		};
		let text = |galley: &Arc<Galley>, width: f32| Atom::from(galley.clone()).atom_size(vec2(width, galley.size().y)).atom_align(Align2::LEFT_TOP);
		let mut container = column();
		for block in &self.blocks {
			match block {
				Block::Text(galley) => container.push_right(text(galley, self.width)),
				Block::Code(galley) => {
					let mut pre = column().frame(style.pre);
					pre.push_right(text(galley, self.width - style.pre.total_margin().sum().x));
					container.push_right(Atom::container(pre));
				}
				Block::Rule => {
					let mut rule = column().frame(style.rule);
					rule.push_right(Atom::default().atom_size(vec2(0., style.rule_height)));
					container.push_right(Atom::container(rule));
				}
			}
		}
		container
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Context, Pos2, RawInput};
	use epaint::text::{Fonts, TextOptions};

	fn style() -> TooltipStyle {
		let ctx = Context::default();
		theme::register(&ctx);
		let mut style = None;
		ctx.run_ui(RawInput::default(), |ui| {
			style = Some(theme::style::<TooltipStyle>(ui, &Classes::default(), WidgetState::Noninteractive))
		})
		.textures_delta
		.clear();
		TooltipStyle { max_width: 400., ..style.unwrap() }
	}

	#[test]
	fn a_tooltip_is_as_wide_as_its_description_which_stays_on_one_row() {
		let style = style();
		let mut fonts = Fonts::new(TextOptions::default(), crate::theme::font_definitions());
		for pixels_per_point in [1., 1.25, 1.5, 2.] {
			let mut fonts = fonts.with_pixels_per_point(pixels_per_point);
			for description in ["Show Node Graph", "Select layers or nodes to inspect them", "Pin them for quick access"] {
				let natural = fonts.layout_job(LayoutJob::simple_singleline(description.into(), FONT, Color32::WHITE)).size().x;
				let content = TooltipContent::new("", description, &None);
				let header = Header::new(&content, &style, None, &mut |job| fonts.layout_job(job));
				let layout = Layout::new(&content, &style, header, 0., |job| fonts.layout_job(job)).unwrap();
				let [Block::Text(galley)] = layout.blocks.as_slice() else { panic!("one paragraph") };
				assert_eq!(galley.rows.len(), 1, "{description:?} at {pixels_per_point}");
				assert_eq!(layout.width, natural, "{description:?} at {pixels_per_point}");
			}
		}
	}

	#[test]
	fn a_title_and_the_code_beside_it_wrap_where_both_do_not_fit() {
		let mut fonts = Fonts::new(TextOptions::default(), crate::theme::font_definitions());
		let mut fonts = fonts.with_pixels_per_point(1.);
		let content = TooltipContent {
			label: "Spherical Linear Interpolation".into(),
			code: "slerp(a, b, t) → values".into(),
			..TooltipContent::default()
		};
		let mut header = |max_width: f32| {
			let style = TooltipStyle { max_width, ..style() };
			let header = Header::new(&content, &style, None, &mut |job| fonts.layout_job(job));
			(header.label.unwrap(), header.code.unwrap())
		};

		let ((label, _), (code, _)) = header(400.);
		assert_eq!((label.rows.len(), code.rows.len()), (1, 1), "in a wide window");

		let ((label, label_width), (code, code_width)) = header(220.);
		assert!(label.rows.len() > 1 && code.rows.len() > 1, "in a narrow window");
		assert!(label.size().x <= label_width + 0.5 && code.size().x <= code_width + 0.5, "each keeps to its own part");
		assert!((label_width + CODE_PADDING_LEFT + code_width - 220.).abs() < 0.5, "both together fill the tooltip");
	}

	#[test]
	fn a_given_tooltip_stands_below_its_bounds_from_their_left_or_above_them() {
		let window = Rect::from_min_size(Pos2::ZERO, vec2(800., 600.));
		let size = vec2(100., 50.);
		let place = |top: f32| given_menu(Id::NULL, Rect::from_min_max(pos2(100., top), pos2(200., top + 20.))).place(size, window).0;
		assert_eq!(place(50.), pos2(99., 70.), "below, moved by the -1px margin");
		assert_eq!(place(560.), pos2(99., 510.), "above, where there's no room below");
	}
}
