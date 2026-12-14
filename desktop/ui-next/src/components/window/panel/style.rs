use super::{DISCONNECTED, DOCUMENT_PANEL, PanelProps, RADIUS, WELCOME_PANEL};
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Color32, CornerRadius, Frame, Margin, Stroke, Ui, vec2};

const TAB_BAR_HEIGHT: f32 = 28.;
const TAB_PADDING: f32 = 8.;
const TAB_GAP: f32 = 1.;
const TAB_GROUP_END_SPACE: f32 = 15.;
const TAB_MIN_WIDTH: f32 = 120.;
const TAB_MAX_WIDTH: f32 = 360.;
const CLOSE_BUTTON: f32 = 16.;
const CLOSE_BUTTON_MARGIN: f32 = 8.;
const SESSION_BUTTON: f32 = 6.;
const SESSION_BUTTON_MARGIN: f32 = 4.;
const SESSION_BUTTON_HOVER_RING: f32 = 2.;
const RENAME_INPUT_HEIGHT: f32 = 20.;
const RENAME_INPUT_PADDING: f32 = 4.;
const DOCKING_GHOST_TRANSITION: f64 = 0.2;

const MIN_WIDTHS: &str = "min-widths";
const ACTIVE: &str = "active";

#[derive(Clone, Debug)]
pub(crate) struct PanelStyle {
	pub body: Frame,
	pub docking_ghost: Frame,
	pub docking_ghost_center_inset: f32,
	pub docking_ghost_transition: f64,
}

impl WidgetStyle for PanelStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> PanelStyle {
	let body = body_background(|class| args.classes.has_class(class)).unwrap_or(Color32::TRANSPARENT);
	PanelStyle {
		body: Frame::new().fill(body).corner_radius(CornerRadius { nw: 0, ne: 0, sw: RADIUS, se: RADIUS }),
		docking_ghost: Frame::new().fill(with_alpha(COLOR_F_WHITE, 0.2)).corner_radius(6),
		docking_ghost_center_inset: 6.,
		docking_ghost_transition: DOCKING_GHOST_TRANSITION,
	}
}

fn body_background(has: impl Fn(&str) -> bool) -> Option<Color32> {
	(!has(DOCUMENT_PANEL) || has(WELCOME_PANEL)).then_some(COLOR_3_DARKGRAY)
}

#[derive(Clone, Debug)]
pub(crate) struct TabBarStyle {
	pub layout: AtomLayoutStyle,
	pub tab_gap: f32,
	pub end_space: f32,
	pub divider: Stroke,
	pub divider_height: f32,
	pub insertion_mark: Stroke,
	pub insertion_mark_inset: f32,
	pub insertion_mark_offset: f32,
}

impl WidgetStyle for TabBarStyle {}

pub(crate) fn tab_bar_style(_: &StyleArgs<'_>) -> TabBarStyle {
	TabBarStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			min_size: vec2(0., TAB_BAR_HEIGHT),
			frame: Frame::new().fill(COLOR_1_NEARBLACK).corner_radius(CornerRadius { nw: RADIUS, ne: RADIUS, sw: 0, se: 0 }),
			..Default::default()
		},
		tab_gap: TAB_GAP,
		end_space: TAB_GROUP_END_SPACE,
		divider: Stroke::new(1., COLOR_5_DULLGRAY),
		divider_height: 16.,
		insertion_mark: Stroke::new(3., COLOR_E_NEARWHITE),
		insertion_mark_inset: 4.,
		insertion_mark_offset: -2.,
	}
}

#[derive(Clone, Debug)]
pub(crate) struct TabStyle {
	pub layout: AtomLayoutStyle,
	pub min_width: f32,
	pub max_width: f32,
	pub fillet_radius: f32,
	pub close_button: f32,
	pub close_button_margin: f32,
	pub rename_input_height: f32,
	pub rename_input_padding: f32,
}

impl WidgetStyle for TabStyle {}

pub(crate) fn tab_style(args: &StyleArgs<'_>) -> TabStyle {
	let has = |class: &str| args.classes.has_class(class);
	let (fill, radius, fillet_radius) = if has(ACTIVE) { (COLOR_3_DARKGRAY, 6, 8.) } else { (Color32::TRANSPARENT, 0, 0.) };
	let (min_width, max_width) = if has(MIN_WIDTHS) { (TAB_MIN_WIDTH, TAB_MAX_WIDTH) } else { (0., f32::INFINITY) };
	TabStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			min_size: vec2(0., TAB_BAR_HEIGHT),
			gap: 0.,
			frame: Frame::new()
				.fill(fill)
				.corner_radius(CornerRadius { nw: radius, ne: radius, sw: 0, se: 0 })
				.inner_margin(Margin::symmetric(TAB_PADDING as i8, 0)),
			text_style: TextVisuals {
				font_id: FONT,
				color: COLOR_E_NEARWHITE,
			},
			image_tint: COLOR_E_NEARWHITE,
		},
		min_width,
		max_width,
		fillet_radius,
		close_button: CLOSE_BUTTON,
		close_button_margin: CLOSE_BUTTON_MARGIN,
		rename_input_height: RENAME_INPUT_HEIGHT,
		rename_input_padding: RENAME_INPUT_PADDING,
	}
}

#[derive(Clone, Debug)]
pub(crate) struct SessionButtonStyle {
	pub size: f32,
	pub margin: f32,
	pub fill: Color32,
	pub ring: Stroke,
}

impl WidgetStyle for SessionButtonStyle {}

pub(crate) fn session_button_style(args: &StyleArgs<'_>) -> SessionButtonStyle {
	SessionButtonStyle {
		size: SESSION_BUTTON,
		margin: SESSION_BUTTON_MARGIN,
		fill: if args.classes.has_class(DISCONNECTED) { COLOR_ERROR_RED } else { COLOR_SESSION_GREEN },
		ring: if args.state == WidgetState::Hovered {
			Stroke::new(SESSION_BUTTON_HOVER_RING, COLOR_5_DULLGRAY)
		} else {
			Stroke::NONE
		},
	}
}

pub(super) struct Styles {
	pub(super) tab_bar: TabBarStyle,
	pub(super) tab: TabStyle,
	pub(super) session: SessionButtonStyle,
}

impl Styles {
	pub(super) fn of(ui: &Ui, props: &PanelProps) -> Self {
		Self {
			tab_bar: theme::style(ui, &Classes::default(), WidgetState::Noninteractive),
			tab: theme::style(ui, &tab_classes(props, false), WidgetState::Inactive),
			session: theme::style(ui, &Classes::default(), WidgetState::Inactive),
		}
	}
}

pub(super) fn tab_classes(props: &PanelProps, active: bool) -> Classes {
	Classes::default().with_class_if(MIN_WIDTHS, props.tab_min_widths).with_class_if(ACTIVE, active)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_the_body_of_a_document_panel_that_is_not_the_welcome_panel_has_no_background() {
		let background = |classes: &[&str]| body_background(|class| classes.contains(&class));
		assert_eq!(background(&[]), Some(COLOR_3_DARKGRAY));
		assert_eq!(background(&[DOCUMENT_PANEL]), None);
		assert_eq!(background(&[DOCUMENT_PANEL, WELCOME_PANEL]), Some(COLOR_3_DARKGRAY));
	}
}
