use crate::components::editor;
use egui::{Context, Event, PointerButton, Pos2, Rect, Ui};

pub(crate) fn opens_at(ctx: &Context, position: Pos2) -> bool {
	editor::last_frame(ctx, |last| !last.abortable_drag && !last.in_text_field(position))
}

pub(crate) fn pressed_in(ui: &Ui, rect: Rect) -> bool {
	let presses: Vec<Pos2> = ui.input(|input| {
		input
			.events
			.iter()
			.filter_map(|event| match event {
				Event::PointerButton {
					pos,
					button: PointerButton::Secondary,
					pressed: true,
					..
				} => Some(*pos),
				_ => None,
			})
			.collect()
	});
	presses
		.into_iter()
		.any(|position| rect.contains(position) && ui.ctx().layer_id_at(position) == Some(ui.layer_id()) && opens_at(ui.ctx(), position))
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Area, Id, Modifiers, Order, Sense, pos2, vec2};
	use egui_kittest::Harness;

	const AREA: Rect = Rect::from_min_max(pos2(100., 100.), pos2(300., 300.));
	const COVER: Rect = Rect::from_min_max(pos2(200., 100.), pos2(300., 300.));
	const FIELD: Rect = Rect::from_min_max(pos2(100., 100.), pos2(200., 120.));

	#[derive(Default)]
	struct Pressing {
		text_field: bool,
		dragging: bool,
		pressed: bool,
	}

	fn area_harness<'a>() -> Harness<'a, Pressing> {
		Harness::builder().with_size(vec2(600., 400.)).build_ui_state(
			|ui, pressing: &mut Pressing| {
				Area::new(Id::unique("cover"))
					.order(Order::Foreground)
					.fixed_pos(COVER.min)
					.show(ui.ctx(), |ui| ui.allocate_rect(COVER, Sense::hover()));
				editor::frame(ui.ctx(), |frame| {
					frame.abortable_drag |= pressing.dragging;
					frame.text_field_rects.extend(pressing.text_field.then_some(FIELD));
				});
				pressing.pressed |= pressed_in(ui, AREA);
			},
			Pressing::default(),
		)
	}

	fn right_press(harness: &mut Harness<Pressing>, position: Pos2) -> bool {
		harness.state_mut().pressed = false;
		harness.event(Event::PointerButton {
			pos: position,
			button: PointerButton::Secondary,
			pressed: true,
			modifiers: Modifiers::NONE,
		});
		harness.run();
		harness.state().pressed
	}

	#[test]
	fn a_right_press_opens_an_area_menu_only_on_the_area_layer() {
		let mut harness = area_harness();
		harness.run();
		assert!(right_press(&mut harness, pos2(150., 200.)));
		assert!(!right_press(&mut harness, pos2(250., 200.)), "under another layer");
		assert!(!right_press(&mut harness, pos2(400., 200.)), "beside the area");
	}

	#[test]
	fn a_right_press_in_a_text_field_opens_no_area_menu() {
		let mut harness = area_harness();
		harness.state_mut().text_field = true;
		harness.run();
		assert!(!right_press(&mut harness, FIELD.center()));
		assert!(right_press(&mut harness, pos2(150., 200.)), "beside the field");
	}

	#[test]
	fn a_right_press_aborting_a_drag_opens_no_area_menu() {
		let mut harness = area_harness();
		harness.state_mut().dragging = true;
		harness.run();
		harness.state_mut().dragging = false;
		assert!(!right_press(&mut harness, pos2(150., 200.)), "the press that aborts the drag");
		assert!(right_press(&mut harness, pos2(150., 200.)));
	}
}
