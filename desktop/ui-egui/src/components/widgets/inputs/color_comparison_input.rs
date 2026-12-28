use crate::components::editor::TooltipExt;
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::layout::place;
use crate::components::widgets::buttons::icon_button;
use crate::components::widgets::labels::text_label;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use crate::utility_functions::colors::{color32_from_css, paint_color_none, paint_transparent_checkered};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, CornerRadius, FontId, Id, IdSalt, Painter, Rect, Response, Role, Sense, Stroke, StrokeKind, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, vec2};
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::IconButton;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::ColorComparisonInput as Props;

const HEIGHT: f32 = 32.;

const DISABLED: &str = "disabled";
const NEW: &str = "new";
const OLD: &str = "old";

#[derive(Clone, Debug)]
pub(crate) struct ColorComparisonInputStyle {
	pub height: f32,
	pub radius: u8,
	pub outline: Stroke,
	pub label_margin: Vec2,
	pub label_font: FontId,
	pub none_image_height: f32,
	pub none_label_shadow: Color32,
	pub swap_size: f32,
	pub swap_backdrop_radius: u8,
	pub swap_backdrop_opacity: f32,
}

impl WidgetStyle for ColorComparisonInputStyle {}

pub(crate) fn style(_args: &StyleArgs<'_>) -> ColorComparisonInputStyle {
	ColorComparisonInputStyle {
		height: HEIGHT,
		radius: 2,
		outline: Stroke::new(1., COLOR_0_BLACK),
		label_margin: vec2(8., 2.),
		label_font: FONT,
		none_image_height: 32.,
		none_label_shadow: Color32::WHITE,
		swap_size: 16.,
		swap_backdrop_radius: 2,
		swap_backdrop_opacity: 0.25,
	}
}

fn left_corners(radius: u8) -> CornerRadius {
	CornerRadius { nw: radius, sw: radius, ne: 0, se: 0 }
}

fn right_corners(radius: u8) -> CornerRadius {
	CornerRadius { ne: radius, se: radius, nw: 0, sw: 0 }
}

fn classes(props: &Props) -> Classes {
	Classes::default().with_class_if(DISABLED, props.disabled)
}

fn container<'a>(props: &Props, style: &ColorComparisonInputStyle, width: f32) -> ContainerAtom<'a> {
	let side = |name: &str, width: f32| Atom::custom(IdSalt::new(name), vec2(width, style.height));
	let mut container = ContainerAtom::new(()).gap(0.).align2(Align2::LEFT_TOP).wrap_mode(TextWrapMode::Extend);
	if props.differs {
		container.push_right(side(NEW, width / 2.));
		container.push_right(side(OLD, width / 2.));
	} else {
		container.push_right(side(NEW, width));
	}
	container
}

pub(crate) fn flex(_ui: &Ui, _props: &Props) -> FlexItem {
	FlexItem::grow(0.)
}

pub(crate) fn height(ui: &Ui, props: &Props) -> f32 {
	theme::style::<ColorComparisonInputStyle>(ui, &classes(props), WidgetState::Inactive).height
}

pub(crate) struct ColorComparisonInput<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> ColorComparisonInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}
}

impl Widget for ColorComparisonInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let style = theme::style::<ColorComparisonInputStyle>(ui, &classes(props), WidgetState::Inactive);
		let rect = Rect::from_min_size(rect.min, vec2(rect.width(), style.height));
		let mut response = ui.interact(rect, id, Sense::hover());

		let mut painter = ui.painter().clone();
		painter.set_opacity(disabled_hover_opacity(ui.ctx(), id.with("hover"), props.disabled && response.hovered()));

		let transparency = props.new_color.is_some_and(|color| color.alpha < 255) || props.old_color.is_some_and(|color| color.alpha < 255);
		if transparency {
			paint_transparent_checkered(&painter, rect, style.radius);
		}

		let new_contrasting = color32_from_css(&props.new_color_contrasting);
		let old_contrasting = color32_from_css(&props.old_color_contrasting);

		let custom = container(props, &style, rect.width()).measure(ui, rect.size()).paint_at(ui, rect);
		let side = |name: &str| atoms::custom_rect(&custom, IdSalt::new(name));
		if let (Some(new_rect), Some(old_rect)) = (side(NEW), side(OLD)) {
			paint_side(&painter, new_rect, left_corners(style.radius), props.is_none, &props.new_color_css, &style);
			paint_side(&painter, old_rect, right_corners(style.radius), props.old_is_none, &props.old_color_css, &style);
			paint_label(&painter, new_rect, "New", Align2::LEFT_TOP, new_contrasting, props.is_none, &style);
			paint_label(&painter, old_rect, "Old", Align2::RIGHT_TOP, old_contrasting, props.old_is_none, &style);
		} else if let Some(new_rect) = side(NEW) {
			paint_side(&painter, new_rect, CornerRadius::same(style.radius), props.is_none, &props.new_color_css, &style);
		}

		if props.differs && !props.disabled {
			let button = Rect::from_center_size(rect.center(), Vec2::splat(style.swap_size));
			paint_swap_button_background(&painter, button, new_contrasting, old_contrasting, &style);

			let swap = IconButton::new("SwapHorizontal", style.swap_size as u32).tooltip_label("Swap");
			if place(ui, button, |ui| ui.add(icon_button::IconButton::new(id.with("swap"), &swap))).clicked() {
				response.mark_changed();
			}
		}

		if props.outline_amount > 0.0001 {
			let outline = Stroke::new(style.outline.width, with_alpha(style.outline.color, props.outline_amount as f32));
			painter.rect_stroke(rect, style.radius, outline, StrokeKind::Inside);
		}

		let description = if props.differs {
			"Comparison between the present color choice (left) and the color before it was changed (right)."
		} else {
			"The present color choice."
		};
		response.widget_info(|| WidgetInfo {
			enabled: !props.disabled,
			..WidgetInfo::new(Role::ColorWell)
		});
		response.on_hover_tooltip(|| TooltipContent {
			description: description.to_string(),
			..Default::default()
		})
	}
}

fn paint_side(painter: &Painter, rect: Rect, corners: CornerRadius, none: bool, color_css: &str, style: &ColorComparisonInputStyle) {
	if none {
		paint_color_none(painter, rect, style.none_image_height, corners);
	} else if !color_css.is_empty() {
		painter.rect_filled(rect, corners, color32_from_css(color_css));
	}
}

fn paint_label(painter: &Painter, side: Rect, text: &str, align: Align2, color: Color32, none: bool, style: &ColorComparisonInputStyle) {
	let galley = painter.layout_job(text_label::job(text.to_string(), style.label_font.clone(), color));
	let position = align.align_size_within_rect(galley.size(), side.shrink2(style.label_margin)).min;

	if none {
		const STEPS: u8 = 12;
		for (distance, alpha) in [(3., 0.25), (2., 0.75), (1., 0.75)] {
			let shadow = with_alpha(style.none_label_shadow, alpha);
			for step in 0..STEPS {
				let angle = f32::from(step) * std::f32::consts::TAU / f32::from(STEPS);
				painter.galley_with_override_text_color(position + Vec2::angled(angle) * distance, galley.clone(), shadow);
			}
		}
	}

	painter.galley(position, galley, color);
}

fn paint_swap_button_background(painter: &Painter, button: Rect, new_contrasting: Color32, old_contrasting: Color32, style: &ColorComparisonInputStyle) {
	let (new_half, old_half) = button.split_left_right_at_fraction(0.5);
	let radius = style.swap_backdrop_radius;
	for (half, contrasting, corners) in [(new_half, new_contrasting, left_corners(radius)), (old_half, old_contrasting, right_corners(radius))] {
		let darkness = 1. - f32::from(contrasting.r()) / 255.;
		if darkness > 0. {
			painter.rect_filled(half, corners, with_alpha(Color32::BLACK, style.swap_backdrop_opacity * darkness));
		}
	}
}
