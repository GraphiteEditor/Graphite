use crate::components::editor::TooltipExt;
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::labels::text_label;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::Classes;
use egui::epaint::RectShape;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, AtomExt, ContainerAtom, CursorIcon, Id, IdSalt, Rect, Response, Role, Sense, Shape, Stroke, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::ParameterChainToggle as Props;

const UNDERLINE_OFFSET: f32 = 1.;

const NAME: &str = "name";

#[derive(Clone, Debug)]
pub(crate) struct ParameterChainToggleStyle {
	pub layout: AtomLayoutStyle,
	pub underline: Stroke,
	pub underline_offset: f32,
}

impl WidgetStyle for ParameterChainToggleStyle {}

pub(crate) fn style(_args: &StyleArgs<'_>) -> ParameterChainToggleStyle {
	ParameterChainToggleStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			text_style: TextVisuals {
				font_id: FONT,
				color: COLOR_E_NEARWHITE,
			},
			..Default::default()
		},
		underline: Stroke::new(1., COLOR_E_NEARWHITE),
		underline_offset: UNDERLINE_OFFSET,
	}
}

fn marker(props: &Props) -> &'static str {
	if props.expanded { " [−]" } else { " [+]" }
}

fn container<'a>(props: &Props, style: &AtomLayoutStyle, name_max_width: f32) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	let line = |text: &str| text_label::line_atom(text, style.text_style.font_id.clone(), style.text_style.color);
	container.push_right(line(&props.name).atom_max_width(name_max_width).atom_id(IdSalt::new(NAME)));
	container.push_right(line(marker(props)));
	container
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let style = theme::style::<ParameterChainToggleStyle>(ui, &Classes::default(), WidgetState::Inactive);
	FlexItem::hug(atoms::natural_size(ui, container(props, &style.layout, f32::INFINITY)).x)
}

pub(crate) struct ParameterChainToggle<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> ParameterChainToggle<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}
}

impl Widget for ParameterChainToggle<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);

		let state = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
		let style = theme::style::<ParameterChainToggleStyle>(ui, &Classes::default(), state);
		let underline = ui.painter().add(Shape::Noop);
		let natural = container(props, &style.layout, f32::INFINITY).measure(ui, Vec2::INFINITY);
		let marker_width = natural.last().map_or(0., |atom| atom.size.x);
		let sized = container(props, &style.layout, (rect.width() - marker_width).max(1.)).measure(ui, Vec2::INFINITY);
		let name = sized.iter_texts().next().cloned();
		let custom = sized.paint_at(ui, rect);
		if let Some(name) = name
			&& let Some(name_rect) = atoms::custom_rect(&custom, IdSalt::new(NAME))
			&& let Some(baseline) = name.rows.first().and_then(|row| row.glyphs.first()).map(|glyph| glyph.pos.y)
		{
			let line = Rect::from_min_size(pos2(name_rect.min.x, name_rect.min.y + baseline + style.underline_offset), vec2(name.size().x, style.underline.width));
			ui.painter().set(underline, RectShape::filled(line, 0, style.underline.color));
		}

		response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &props.name));
		response.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut))
	}
}
