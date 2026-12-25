use crate::components::widgets::widget_layout::SpanStyle;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Color32, Frame, Stroke, Ui, Vec2, vec2};

pub(super) const CHAIN_SLOT_WIDTH: f32 = 20.;
pub(super) const CHAIN_EXPAND_ARROW_WIDTH: f32 = 12.;
pub(super) const LAYER_ICON_WIDTH: f32 = 20.;

const CONTROL_BAR_HEIGHT: f32 = 32.;
const BOTTOM_BAR_HEIGHT: f32 = 24.;
const BOTTOM_BAR_PADDING_TOP: f32 = 4.;
const BAR_MARGIN: f32 = 4.;
const LIST_AREA_PADDING_TOP: f32 = 4.;
const ROW_MARGIN: f32 = 4.;
const ROW_CONTENT_HEIGHT: f32 = 32.;
const CHAIN_ROW_CONTENT_HEIGHT: f32 = 24.;
const VISIBILITY_WIDTH: f32 = 24.;
const INDENT_WIDTH: f32 = 16.;
const EXPAND_ARROW_WIDTH: f32 = 16.;
const EXPAND_ARROW_MARGIN_RIGHT: f32 = 4.;
const CLIPPED_MARGIN: f32 = 2.;
const THUMBNAIL_WIDTH: f32 = 36.;
const THUMBNAIL_HEIGHT: f32 = 24.;
const LOCK_WIDTH: f32 = VISIBILITY_WIDTH;
const NAME_MARGIN: f32 = 8.;
const NAME_INPUT_HEIGHT: f32 = 24.;
const NAME_INPUT_PADDING: f32 = 4.;
const SPACER_MIN_WIDTH: f32 = 4.;
const ICON_HEIGHT_IN_CHAIN: f32 = 24.;
const ICON_SIZE: f32 = 16.;

const CHIP_RADIUS: f32 = 2.;

pub(super) const CHAIN_NODE_ROW: &str = "chain-node-row";
pub(super) const SELECTED: &str = "selected";
pub(super) const SELECTED_BUT_NOT_IN_SELECTED_NETWORK: &str = "selected-but-not-in-selected-network";
pub(super) const DESCENDANT_OF_SELECTED: &str = "descendant-of-selected";
pub(super) const ANCESTOR_OF_SELECTED: &str = "ancestor-of-selected";
pub(super) const INSERT_FOLDER: &str = "insert-folder";
pub(super) const EXPANDED: &str = "expanded";
pub(super) const INHERITED: &str = "inherited";
pub(super) const HIDDEN: &str = "hidden";
pub(super) const TOOL_TARGET: &str = "tool-target";
pub(super) const TOOL_TARGET_INSERTION: &str = "tool-target-insertion";
pub(super) const EDIT_IN_PROGRESS: &str = "edit-in-progress";
pub(super) const LAYER_TYPE_ICON: &str = "layer-type-icon";
pub(super) const CHAIN_NODE_ICON: &str = "chain-node-icon";
pub(super) const DROPPABLE: &str = "droppable";
pub(super) const DISABLED: &str = "disabled";

#[derive(Clone, Debug)]
pub(crate) struct LayersStyle {
	pub bar_margin: f32,
	pub bar_gap: f32,
	pub bar_border: Stroke,
	pub control_bar_height: f32,
	pub control_bar_input_min_width: f32,
	pub control_bar_dropdown_shrink: f32,
	pub bottom_bar_height: f32,
	pub bottom_bar_padding_top: f32,
	pub list_padding_top: f32,
	pub row_margin: f32,
	pub insert_mark: Stroke,
	pub insert_mark_margin_top: f32,
	pub chain_insert_mark_inset: f32,
	pub chain_row_insert_mark_offset: f32,
}

impl WidgetStyle for LayersStyle {}

impl LayersStyle {
	pub(super) fn bottom_bar_span(&self) -> SpanStyle {
		SpanStyle {
			row_height: self.bottom_bar_height,
			..SpanStyle::DEFAULT
		}
	}
}

pub(crate) fn style(_: &StyleArgs<'_>) -> LayersStyle {
	LayersStyle {
		bar_margin: BAR_MARGIN,
		bar_gap: 0.,
		bar_border: Stroke::new(1., COLOR_2_MILDBLACK),
		control_bar_height: CONTROL_BAR_HEIGHT,
		control_bar_input_min_width: 64.,
		control_bar_dropdown_shrink: 10000.,
		bottom_bar_height: BOTTOM_BAR_HEIGHT,
		bottom_bar_padding_top: BOTTOM_BAR_PADDING_TOP,
		list_padding_top: LIST_AREA_PADDING_TOP,
		row_margin: ROW_MARGIN,
		insert_mark: Stroke::new(5., COLOR_E_NEARWHITE),
		insert_mark_margin_top: 1.,
		chain_insert_mark_inset: 4.,
		chain_row_insert_mark_offset: 3.,
	}
}

#[derive(Clone, Debug)]
pub(crate) struct LayerRowStyle {
	pub layout: AtomLayoutStyle,
	pub border: Stroke,
	pub dots: Option<Color32>,
	pub outline: Stroke,
	pub visibility: Vec2,
	pub indent: f32,
	pub expand_arrow: Vec2,
	pub expand_arrow_margin: f32,
	pub arrow: Vec2,
	pub clipped_margin: f32,
	pub thumbnail: Vec2,
	pub thumbnail_radius: f32,
	pub name_margin: f32,
	pub name_height: f32,
	pub name_input_padding: f32,
	pub placeholder_opacity: f32,
	pub spacer_min_width: f32,
	pub lock: Vec2,
	pub icon: Vec2,
	pub chain: LayerChainStyle,
}

#[derive(Clone, Debug)]
pub(crate) struct LayerChainStyle {
	pub slot: Vec2,
	pub arrow_width: f32,
	pub icon_width: f32,
	pub ellipsis_padding: Vec2,
	pub ellipsis: Vec2,
}

impl WidgetStyle for LayerRowStyle {}

impl LayerRowStyle {
	pub(super) fn content_height(&self) -> f32 {
		self.layout.min_size.y
	}

	pub(super) fn height(&self) -> f32 {
		self.layout.min_size.y + self.border.width
	}

	pub(super) fn radius(&self) -> f32 {
		f32::from(self.layout.frame.corner_radius.nw)
	}
}

pub(crate) fn row_style(args: &StyleArgs<'_>) -> LayerRowStyle {
	classed_row(|class| args.classes.has_class(class))
}

pub(super) fn classed_row(has: impl Fn(&str) -> bool) -> LayerRowStyle {
	let chain_node = has(CHAIN_NODE_ROW);
	let content_height = if chain_node { CHAIN_ROW_CONTENT_HEIGHT } else { ROW_CONTENT_HEIGHT };
	let fill = if has(SELECTED_BUT_NOT_IN_SELECTED_NETWORK) {
		with_alpha(COLOR_4_DIMGRAY, 0.5)
	} else if has(SELECTED) {
		COLOR_4_DIMGRAY
	} else {
		Color32::TRANSPARENT
	};
	LayerRowStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			min_size: vec2(0., content_height),
			gap: 0.,
			frame: Frame::new().fill(fill).corner_radius(CHIP_RADIUS),
			text_style: TextVisuals {
				font_id: FONT,
				color: COLOR_E_NEARWHITE,
			},
			image_tint: COLOR_E_NEARWHITE,
		},
		border: Stroke::new(1., COLOR_2_MILDBLACK),
		dots: (has(DESCENDANT_OF_SELECTED) && !has(SELECTED_BUT_NOT_IN_SELECTED_NETWORK)).then_some(COLOR_4_DIMGRAY),
		outline: if has(INSERT_FOLDER) { Stroke::new(3., COLOR_E_NEARWHITE) } else { Stroke::NONE },
		visibility: vec2(if chain_node { CHAIN_SLOT_WIDTH } else { VISIBILITY_WIDTH }, content_height),
		indent: INDENT_WIDTH,
		expand_arrow: vec2(EXPAND_ARROW_WIDTH, content_height),
		expand_arrow_margin: EXPAND_ARROW_MARGIN_RIGHT,
		arrow: Vec2::splat(8.),
		clipped_margin: CLIPPED_MARGIN,
		thumbnail: vec2(THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT),
		thumbnail_radius: CHIP_RADIUS,
		name_margin: NAME_MARGIN,
		name_height: if chain_node { content_height } else { NAME_INPUT_HEIGHT },
		name_input_padding: NAME_INPUT_PADDING,
		placeholder_opacity: 0.5,
		spacer_min_width: SPACER_MIN_WIDTH,
		lock: vec2(LOCK_WIDTH, content_height),
		icon: Vec2::splat(ICON_SIZE),
		chain: LayerChainStyle {
			slot: vec2(CHAIN_SLOT_WIDTH, ICON_HEIGHT_IN_CHAIN),
			arrow_width: CHAIN_EXPAND_ARROW_WIDTH,
			icon_width: LAYER_ICON_WIDTH,
			ellipsis_padding: vec2(4., 6.),
			ellipsis: Vec2::splat(12.),
		},
	}
}

#[derive(Clone, Debug)]
pub(crate) struct LayersButtonStyle {
	pub fill: Option<Color32>,
	pub corner_radius: f32,
	pub tint: Color32,
	pub dots: Option<Color32>,
	pub stripes: Option<Color32>,
	pub outline: Stroke,
	pub outline_offset: f32,
	pub slash: Stroke,
	pub slash_length: f32,
}

impl WidgetStyle for LayersButtonStyle {}

pub(crate) fn button_style(args: &StyleArgs<'_>) -> LayersButtonStyle {
	classed_button(|class| args.classes.has_class(class), args.state == WidgetState::Hovered)
}

fn classed_button(has: impl Fn(&str) -> bool, hovered: bool) -> LayersButtonStyle {
	let (fill, tint) = if has(DROPPABLE) {
		if hovered { (Some(COLOR_E_NEARWHITE), COLOR_2_MILDBLACK) } else { (None, COLOR_E_NEARWHITE) }
	} else if has(DISABLED) {
		(None, COLOR_8_UPPERGRAY)
	} else {
		let fill = if has(SELECTED) {
			Some(COLOR_6_LOWERGRAY)
		} else if hovered {
			Some(COLOR_5_DULLGRAY)
		} else {
			None
		};
		let faded = has(HIDDEN) || has(TOOL_TARGET_INSERTION);
		(fill, if faded { with_alpha(COLOR_E_NEARWHITE, 0.5) } else { COLOR_E_NEARWHITE })
	};
	let outline = if has(EDIT_IN_PROGRESS) {
		Stroke::new(1., COLOR_E_NEARWHITE)
	} else if has(TOOL_TARGET) || has(TOOL_TARGET_INSERTION) {
		Stroke::new(1., COLOR_8_UPPERGRAY)
	} else {
		Stroke::NONE
	};
	LayersButtonStyle {
		fill,
		corner_radius: CHIP_RADIUS,
		tint,
		dots: (has(ANCESTOR_OF_SELECTED) && !has(EXPANDED) && !hovered).then_some(COLOR_6_LOWERGRAY),
		stripes: has(INHERITED).then_some(COLOR_5_DULLGRAY),
		outline,
		outline_offset: if has(LAYER_TYPE_ICON) || has(CHAIN_NODE_ICON) { 1. } else { -1. },
		slash: if has(HIDDEN) { Stroke::new(1., COLOR_E_NEARWHITE) } else { Stroke::NONE },
		slash_length: ICON_SIZE * std::f32::consts::SQRT_2 - 2.,
	}
}

pub(super) struct Styles {
	pub(super) layers: LayersStyle,
	pub(super) layer: LayerRowStyle,
	pub(super) chain_node: LayerRowStyle,
}

impl Styles {
	pub(super) fn of(ui: &Ui) -> Self {
		let row = |classes: Classes| theme::style::<LayerRowStyle>(ui, &classes, WidgetState::Inactive);
		Self {
			layers: theme::style(ui, &Classes::default(), WidgetState::Inactive),
			layer: row(Classes::default()),
			chain_node: row(Classes::default().with_class(CHAIN_NODE_ROW)),
		}
	}
}

pub(super) fn hover_state(hovered: bool) -> WidgetState {
	if hovered { WidgetState::Hovered } else { WidgetState::Inactive }
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn row_backgrounds_follow_the_cascade() {
		let background = |classes: &[&str]| {
			let style = classed_row(|class| classes.contains(&class));
			(style.layout.frame.fill, style.dots)
		};
		assert_eq!(background(&[]), (Color32::TRANSPARENT, None));
		assert_eq!(background(&[SELECTED, DESCENDANT_OF_SELECTED]), (COLOR_4_DIMGRAY, Some(COLOR_4_DIMGRAY)));
		assert_eq!(
			background(&[SELECTED, DESCENDANT_OF_SELECTED, SELECTED_BUT_NOT_IN_SELECTED_NETWORK]),
			(with_alpha(COLOR_4_DIMGRAY, 0.5), None)
		);
		assert_eq!(background(&[CHAIN_NODE_ROW, SELECTED]), (COLOR_4_DIMGRAY, None));
	}

	#[test]
	fn button_looks_follow_the_cascade() {
		let classed = |classes: &[&str], hovered: bool| classed_button(|class| classes.contains(&class), hovered);
		assert_eq!(classed(&[], true).fill, Some(COLOR_5_DULLGRAY));
		assert_eq!(classed(&[SELECTED], true).fill, Some(COLOR_6_LOWERGRAY));
		assert_eq!(classed(&[ANCESTOR_OF_SELECTED], false).dots, Some(COLOR_6_LOWERGRAY));
		assert_eq!(classed(&[ANCESTOR_OF_SELECTED], true).dots, None);
		assert_eq!(classed(&[ANCESTOR_OF_SELECTED, EXPANDED], false).dots, None);
		let outline = |classes: &[&str]| (classed(classes, false).outline.color, classed(classes, false).outline_offset);
		assert_eq!(outline(&[TOOL_TARGET]), (COLOR_8_UPPERGRAY, -1.));
		assert_eq!(outline(&[TOOL_TARGET, EDIT_IN_PROGRESS, LAYER_TYPE_ICON]), (COLOR_E_NEARWHITE, 1.));
		assert_eq!((classed(&[DROPPABLE], true).fill, classed(&[DROPPABLE], true).tint), (Some(COLOR_E_NEARWHITE), COLOR_2_MILDBLACK));
		assert_eq!((classed(&[DISABLED], true).fill, classed(&[DISABLED], true).tint), (None, COLOR_8_UPPERGRAY));
	}
}
