use super::field_input;
use super::number_input::{self, NumberInputEvent};
use crate::components::layout::flex::FlexItem;
use crate::components::layout::place;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::emath::GuiRounding;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Color32, Id, Rect, Response, Sense, Shape, Ui, Vec2, Widget, vec2};
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::{CornerRadiusInput as Props, CornerRadiusInputUpdate, NumberInput};

const CORNERS: [(&str, Align2); 4] = [
	("Top Left Radius", Align2::LEFT_TOP),
	("Top Right Radius", Align2::RIGHT_TOP),
	("Bottom Right Radius", Align2::RIGHT_BOTTOM),
	("Bottom Left Radius", Align2::LEFT_BOTTOM),
];

const FOCUSED: &str = "focused";

#[derive(Clone, Debug)]
pub(crate) struct CornerRadiusInputStyle {
	pub gap: Vec2,
	pub text_margin: f32,
	pub circle_size: f32,
	pub circle_offset: f32,
	pub circle: Color32,
}

impl WidgetStyle for CornerRadiusInputStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> CornerRadiusInputStyle {
	CornerRadiusInputStyle {
		gap: vec2(4., 8.),
		text_margin: 4.,
		circle_size: 6.,
		circle_offset: 1.,
		circle: if args.classes.has_class(FOCUSED) { COLOR_E_NEARWHITE } else { COLOR_5_DULLGRAY },
	}
}

fn corner_style(ui: &Ui, focused: bool) -> CornerRadiusInputStyle {
	theme::style(ui, &Classes::default().with_class_if(FOCUSED, focused), WidgetState::Inactive)
}

pub(crate) fn flex(_ui: &Ui, _props: &Props) -> FlexItem {
	FlexItem::grow(0.)
}

pub(crate) fn height(ui: &Ui, field_height: f32, two_rows: bool) -> f32 {
	if two_rows { 2. * field_height + corner_style(ui, false).gap.y } else { field_height }
}

fn field_rect(rect: Rect, index: usize, two_rows: bool, gap: Vec2) -> Rect {
	let (count, cell) = if two_rows {
		let corner = CORNERS[index].1;
		(Vec2::splat(2.), vec2(corner.x().to_factor(), corner.y().to_factor()))
	} else {
		(vec2(CORNERS.len() as f32, 1.), vec2(index as f32, 0.))
	};
	let size = (rect.size() - gap * (count - Vec2::splat(1.))) / count;
	Rect::from_min_size(rect.min + cell * (size + gap), size)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum CornerRadiusInputEvent {
	Update(CornerRadiusInputUpdate),
	StartHistoryTransaction,
	CommitHistoryTransaction,
	PointerLock,
}

fn corner_event(corner: usize, event: NumberInputEvent) -> Option<CornerRadiusInputEvent> {
	let corner = corner as u32;
	match event {
		NumberInputEvent::Value(radius) => Some(CornerRadiusInputEvent::Update(CornerRadiusInputUpdate::Radius { corner, radius })),
		NumberInputEvent::CommitText(text) => Some(CornerRadiusInputEvent::Update(CornerRadiusInputUpdate::RadiusText { corner, text })),
		NumberInputEvent::StartHistoryTransaction => Some(CornerRadiusInputEvent::StartHistoryTransaction),
		NumberInputEvent::CommitHistoryTransaction => Some(CornerRadiusInputEvent::CommitHistoryTransaction),
		NumberInputEvent::PointerLock => Some(CornerRadiusInputEvent::PointerLock),
		NumberInputEvent::ExactValue(_) | NumberInputEvent::Digit(_) | NumberInputEvent::IncrementCallback(_) => None,
	}
}

pub(crate) struct CornerRadiusInputOutput {
	pub response: Response,
	pub events: Vec<CornerRadiusInputEvent>,
}

pub(crate) struct CornerRadiusInput<'a> {
	id: Id,
	props: &'a Props,
	two_rows: bool,
}

impl<'a> CornerRadiusInput<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props, two_rows: false }
	}

	pub(crate) fn two_rows(self, two_rows: bool) -> Self {
		Self { two_rows, ..self }
	}

	pub(crate) fn show(self, ui: &mut Ui) -> CornerRadiusInputOutput {
		let Self { id, props, two_rows } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let style = corner_style(ui, false);
		let inset = style.text_margin - field_input::FIELD_MARGIN;

		let mut events = Vec::new();
		let response = ui.interact(rect, id, Sense::hover());
		for (index, (label, corner)) in CORNERS.into_iter().enumerate() {
			let field = field_rect(rect, index, two_rows, style.gap).round_to_pixels(ui.pixels_per_point());
			let field_id = id.with(index);
			let circle = ui.painter().add(Shape::Noop);

			let number = NumberInput::new(Some(props.radii[index])).min(0.).unit(" px").disabled(props.disabled).tooltip_label(label);
			let output = place(ui, field, |ui| number_input::NumberInput::new(field_id, &number).inset((inset, inset)).show(ui));

			let style = corner_style(ui, field_input::has_focus(ui.ctx(), field_id));
			let dot = corner.align_size_within_rect(Vec2::splat(style.circle_size), field.expand(style.circle_offset));
			ui.painter().set(circle, Shape::circle_filled(dot.center(), dot.width() / 2., style.circle));

			events.extend(output.events.into_iter().filter_map(|event| corner_event(index, event)));
		}

		CornerRadiusInputOutput { response, events }
	}
}

impl Widget for CornerRadiusInput<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		self.show(ui).response
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::epaint::ClippedShape;
	use egui::{Pos2, Role, pos2};
	use egui_kittest::Harness;
	use egui_kittest::kittest::Queryable;

	fn input<'a>() -> Harness<'a, Props> {
		Harness::builder()
			.with_size(vec2(400., 64.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				|ui, props: &mut Props| {
					place(ui, Rect::from_min_size(pos2(20., 20.), vec2(360., 24.)), |ui| {
						ui.add(CornerRadiusInput::new(Id::unique("corners"), props))
					});
				},
				Props::new([1., 2., 3., 4.]),
			)
	}

	fn circles(harness: &Harness<Props>, fill: Color32) -> Vec<Pos2> {
		harness
			.output()
			.shapes
			.iter()
			.filter_map(|ClippedShape { shape, .. }| match shape {
				Shape::Circle(circle) if circle.fill == fill => Some(circle.center),
				_ => None,
			})
			.collect()
	}

	#[test]
	fn the_focused_fields_circle_lights_up_around_the_corner_it_rounds() {
		let mut harness = input();
		assert_eq!((circles(&harness, COLOR_5_DULLGRAY).len(), circles(&harness, COLOR_E_NEARWHITE).len()), (4, 0));
		harness.get_by_label("Top Right Radius").click();
		harness.run();
		let field = harness.get_by_role_and_label(Role::SpinButton, "Top Right Radius").rect();
		assert_eq!(circles(&harness, COLOR_E_NEARWHITE), [pos2(field.max.x - 2., field.min.y + 2.)]);
		assert_eq!(circles(&harness, COLOR_5_DULLGRAY).len(), 3);
	}

	#[test]
	fn a_corner_fields_text_keeps_4px_from_its_edges() {
		let mut harness = input();
		harness.get_by_label("Top Left Radius").click();
		harness.run();
		let field = harness.get_by_role_and_label(Role::SpinButton, "Top Left Radius").rect();
		let text = harness.get_by_role_and_label(Role::TextInput, "Top Left Radius").rect();
		assert_eq!((text.min.x, text.max.x), (field.min.x + 4., field.max.x - 4.));
	}
}
