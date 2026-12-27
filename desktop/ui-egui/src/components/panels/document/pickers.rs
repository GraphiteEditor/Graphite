use super::style::DocumentStyle;
use crate::components::editor::Cx;
use crate::components::floating_menus::color_picker::{self, ColorPickerProps};
use crate::components::floating_menus::eyedropper_preview::{self, EyedropperPreviewProps};
use crate::stores::color_picker::ColorPickerEvent;
use crate::utility_functions::colors;
use egui::{Color32, Id, Rect, Ui, Vec2, vec2};
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::FillChoice;
use graphite_editor::messages::frontend::utility_types::EyedropperPreviewImage;
use graphite_editor::messages::layout::utility_types::widgets::button_widgets::MenuDirection;
use graphite_editor::messages::tool::tool_messages::eyedropper_tool::PrimarySecondary;
use graphite_wasm_wrapper::EditorCommand;

pub(super) fn show_gradient_stop_picker(ui: &Ui, cx: &mut Cx, id: Id) {
	let Some((color, position)) = cx.stores.document.gradient_stop_picker else { return };
	let viewport = ui.max_rect();
	let id = id.with("gradient-stop-picker");
	let at = vec2(position.0 as f32, position.1 as f32);

	let size = color_picker::content_size(ui, id);
	let room_right = at.x + size.x - viewport.width();
	let room_below = at.y + size.y - viewport.height();
	let direction = if room_below <= 0. || room_right > room_below {
		MenuDirection::Bottom
	} else {
		MenuDirection::Right
	};

	let fill = FillChoice::Solid(color);
	let props = ColorPickerProps {
		color_or_gradient: &fill,
		allow_none: false,
		disabled: false,
		direction,
	};
	let mut open = true;
	for event in color_picker::show(ui, cx, id, Rect::from_min_size(viewport.min + at, Vec2::ZERO), &props, &mut open) {
		match event {
			ColorPickerEvent::ColorChanged(choice) => {
				if let Some(color) = colors::fill_choice_color(&choice) {
					cx.send(EditorCommand::UpdateGradientStopColor { color });
				}
			}
			ColorPickerEvent::StartHistoryTransaction => cx.send(EditorCommand::StartGradientStopColorTransaction {}),
			ColorPickerEvent::CommitHistoryTransaction => cx.send(EditorCommand::CommitGradientStopColorTransaction {}),
		}
	}
	if !open {
		cx.send(EditorCommand::CloseGradientStopColorPicker {});
		cx.stores.document.gradient_stop_picker = None;
	}
}

pub(super) fn show_eyedropper_preview(ui: &Ui, cx: &mut Cx, id: Id, style: &DocumentStyle) {
	for (image, choice) in std::mem::take(&mut cx.stores.document.eyedropper_picks) {
		let Some(color) = center_color(&over_canvas(&image, style)) else { continue };
		cx.send(match choice {
			PrimarySecondary::Primary => EditorCommand::UpdatePrimaryColor { color },
			PrimarySecondary::Secondary => EditorCommand::UpdateSecondaryColor { color },
		});
	}

	let Some(sampling) = &cx.stores.document.eyedropper else { return };
	let Some(image) = &sampling.image else { return };
	let preview = over_canvas(image, style);

	let props = EyedropperPreviewProps {
		image: Some(&preview),
		// There's nothing to pick where there's no artwork
		color_choice: center_color(&preview).filter(|_| sampling.over_artwork).map_or(Color32::TRANSPARENT, colors::color32),
		primary_color: colors::color32_from_css(&sampling.primary_color),
		secondary_color: colors::color32_from_css(&sampling.secondary_color),
		position: ui.max_rect().min + vec2(sampling.mouse_position.0 as f32, sampling.mouse_position.1 as f32),
	};
	eyedropper_preview::show(ui, id.with("eyedropper-preview"), &props);
}

/// The sampled image as it looks on the canvas, whose background shows through where the artwork is transparent.
fn over_canvas(image: &EyedropperPreviewImage, style: &DocumentStyle) -> EyedropperPreviewImage {
	let mut blended = image.clone();
	for pixel in blended.data.as_chunks_mut::<4>().0 {
		let alpha = f32::from(pixel[3]) / 255.;
		for (channel, background) in pixel[..3].iter_mut().zip(style.canvas.to_array()) {
			*channel = (f32::from(*channel) * alpha + f32::from(background) * (1. - alpha)).round() as u8;
		}
		pixel[3] = 255;
	}
	blended
}

fn center_color(image: &EyedropperPreviewImage) -> Option<SRGBA8> {
	let index = ((image.height / 2 * image.width + image.width / 2) * 4) as usize;
	image.data.get(index..index + 3).map(|rgb| SRGBA8 {
		red: rgb[0],
		green: rgb[1],
		blue: rgb[2],
		alpha: 255,
	})
}
