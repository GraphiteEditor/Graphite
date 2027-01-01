use crate::components::editor::TooltipExt;
use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, Frame, Id, IdSalt, Mesh, Rect, Response, Role, Sense, Shape, Stroke, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};
use graphene_std::transform::ReferencePoint;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::ReferencePointInput as Props;

const SIZE: f32 = 24.;
const POINT_SIZE: f32 = 5.;
const FIRST_POINT: f32 = 3.;
const POINT_SPACING: f32 = 7.;
const CONNECTOR_LENGTH: f32 = 2.;

const DISABLED: &str = "disabled";
const ACTIVE: &str = "active";
const GRID: &str = "grid";

const POINTS: [[ReferencePoint; 3]; 3] = [
	[ReferencePoint::TopLeft, ReferencePoint::TopCenter, ReferencePoint::TopRight],
	[ReferencePoint::CenterLeft, ReferencePoint::Center, ReferencePoint::CenterRight],
	[ReferencePoint::BottomLeft, ReferencePoint::BottomCenter, ReferencePoint::BottomRight],
];

#[derive(Clone, Debug)]
pub(crate) struct ReferencePointInputStyle {
	pub layout: AtomLayoutStyle,
	pub point: Frame,
	pub connector: Stroke,
}

impl WidgetStyle for ReferencePointInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> ReferencePointInputStyle {
	let (fill, border, connector) = colors(|class| args.classes.has_class(class), args.state == WidgetState::Hovered);
	ReferencePointInputStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			..Default::default()
		},
		point: Frame::new().fill(fill).stroke(Stroke::new(1., border)),
		connector: Stroke::new(1., connector),
	}
}

fn colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Color32, Color32, Color32) {
	let disabled = has(DISABLED);
	let border = if disabled { COLOR_4_DIMGRAY } else { COLOR_5_DULLGRAY };
	if has(ACTIVE) {
		(if disabled { COLOR_8_UPPERGRAY } else { COLOR_E_NEARWHITE }, Color32::TRANSPARENT, border)
	} else if hovered && !disabled {
		(COLOR_6_LOWERGRAY, Color32::TRANSPARENT, border)
	} else {
		(COLOR_1_NEARBLACK, border, border)
	}
}

fn container<'a>(style: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	container.push_right(Atom::custom(IdSalt::new(GRID), Vec2::splat(SIZE)).atom_align(Align2::LEFT_TOP));
	container
}

pub(crate) fn flex(ui: &Ui, props: &Props) -> FlexItem {
	let classes = Classes::default().with_class_if(DISABLED, props.disabled);
	let style = theme::style::<ReferencePointInputStyle>(ui, &classes, WidgetState::Inactive);
	FlexItem::fixed(atoms::natural_size(ui, container(&style.layout)).x)
}

pub(crate) struct ReferencePointInput<'a> {
	id: Id,
	props: &'a Props,
	value: &'a mut ReferencePoint,
}

impl<'a> ReferencePointInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props, value: &'a mut ReferencePoint) -> Self {
		Self { id, props, value }
	}
}

impl Widget for ReferencePointInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props, value } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let classes = Classes::default().with_class_if(DISABLED, props.disabled);
		let style = theme::style::<ReferencePointInputStyle>(ui, &classes, WidgetState::Inactive);
		let custom = container(&style.layout).measure(ui, rect.size()).paint_at(ui, rect);
		let Some(grid) = atoms::custom_rect(&custom, IdSalt::new(GRID)) else {
			return ui.interact(rect, id, Sense::hover());
		};

		let origin = grid.min.round_to_pixels(ui.pixels_per_point());
		let mut mesh = Mesh::default();
		let mut changed = false;

		for (row, points) in POINTS.iter().enumerate() {
			for (column, point) in points.iter().enumerate() {
				let min = origin + vec2(FIRST_POINT + column as f32 * POINT_SPACING, FIRST_POINT + row as f32 * POINT_SPACING);
				let square = Rect::from_min_size(min, vec2(POINT_SIZE, POINT_SIZE));

				let response = ui.interact(square.expand(1.), id.with((row, column)), if props.disabled { Sense::hover() } else { Sense::click() });

				if column < 2 {
					let connector = Rect::from_min_size(pos2(square.max.x, square.min.y + 2.), vec2(CONNECTOR_LENGTH, style.connector.width));
					mesh.add_colored_rect(connector, style.connector.color);
				}
				if row < 2 {
					let connector = Rect::from_min_size(pos2(square.min.x + 2., square.max.y), vec2(style.connector.width, CONNECTOR_LENGTH));
					mesh.add_colored_rect(connector, style.connector.color);
				}

				let active = props.value == *point;
				let state = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
				let frame = theme::style::<ReferencePointInputStyle>(ui, &classes.clone().with_class_if(ACTIVE, active), state).point;
				if frame.stroke.is_empty() {
					mesh.add_colored_rect(square, frame.fill);
				} else {
					mesh.add_colored_rect(square, frame.stroke.color);
					mesh.add_colored_rect(square.shrink(frame.stroke.width), frame.fill);
				}

				if response.clicked() {
					*value = *point;
					changed = true;
				}
			}
		}

		ui.painter().add(Shape::mesh(mesh));

		let mut hover = ui.interact(Rect::from_min_size(origin, grid.size()), id, Sense::hover());
		if changed {
			hover.mark_changed();
		}
		hover.widget_info(|| WidgetInfo::labeled(Role::RadioGroup, !props.disabled, &props.tooltip_label));
		hover.on_hover_tooltip(|| TooltipContent::new(&props.tooltip_label, &props.tooltip_description, &props.tooltip_shortcut))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn classed(classes: &[&str], hovered: bool) -> (Color32, Color32, Color32) {
		colors(|class| classes.contains(&class), hovered)
	}

	#[test]
	fn colors_follow_the_cascade() {
		assert_eq!(classed(&[], false), (COLOR_1_NEARBLACK, COLOR_5_DULLGRAY, COLOR_5_DULLGRAY));
		assert_eq!(classed(&[], true), (COLOR_6_LOWERGRAY, Color32::TRANSPARENT, COLOR_5_DULLGRAY));
		assert_eq!(classed(&[ACTIVE], true), (COLOR_E_NEARWHITE, Color32::TRANSPARENT, COLOR_5_DULLGRAY));
		assert_eq!(classed(&[DISABLED], true), (COLOR_1_NEARBLACK, COLOR_4_DIMGRAY, COLOR_4_DIMGRAY));
		assert_eq!(classed(&[ACTIVE, DISABLED], true), (COLOR_8_UPPERGRAY, Color32::TRANSPARENT, COLOR_4_DIMGRAY));
	}
}
