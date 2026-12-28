use crate::components::editor::{self, Cx, TooltipExt};
use crate::components::layout::atoms;
use crate::components::widgets::labels::icon_label;
use crate::components::widgets::widget_layout::{self, SpanStyle};
use crate::stores::tooltip::TooltipContent;
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, Color32, ContainerAtom, Frame, IdSalt, Margin, Rect, Sense, TextWrapMode, Ui, Vec2, pos2, vec2};
use graphite_editor::messages::app_window::app_window_message_handler::AppWindowPlatform;
use graphite_editor::messages::input_mapper::utility_types::misc::ActionShortcut;
use graphite_editor::messages::layout::utility_types::layout_widget::LayoutTarget;
use graphite_wasm_wrapper::EditorCommand;

const HEIGHT: f32 = 28.;
const WINDOWS_HOVER: Color32 = Color32::from_rgb(0x2d, 0x2d, 0x2d);
const WINDOWS_CLOSE_HOVER: Color32 = Color32::from_rgb(0xc4, 0x2b, 0x1c);

const FULLSCREEN: &str = "fullscreen";
const WINDOWS: &str = "windows";
const LINUX: &str = "linux";
const LAST: &str = "last";
const BUTTON: &str = "button";
const ICON: &str = "icon";

#[derive(Clone, Debug)]
pub(crate) struct TitleBarStyle {
	pub layout: AtomLayoutStyle,
}

impl WidgetStyle for TitleBarStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> TitleBarStyle {
	TitleBarStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::RIGHT_TOP),
			min_size: vec2(0., HEIGHT),
			..Default::default()
		},
	}
}

#[derive(Clone, Debug)]
pub(crate) struct WindowButtonStyle {
	pub layout: AtomLayoutStyle,
}

impl WidgetStyle for WindowButtonStyle {}

pub(crate) fn window_button_style(args: &StyleArgs<'_>) -> WindowButtonStyle {
	let has = |class: &str| args.classes.has_class(class);
	let (background, icon) = window_button_colors(has, args.state == WidgetState::Hovered);
	let padding = if has(FULLSCREEN) {
		8
	} else if has(WINDOWS) {
		17
	} else {
		12
	};
	let radius: u8 = if has(LINUX) && !has(FULLSCREEN) { 2 } else { 0 };
	WindowButtonStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::CENTER_CENTER),
			frame: Frame::new()
				.fill(background.unwrap_or(Color32::TRANSPARENT))
				.corner_radius(radius)
				.inner_margin(Margin::symmetric(padding, 0)),
			image_tint: icon,
			..Default::default()
		},
	}
}

fn window_button_colors(has: impl Fn(&str) -> bool, hovered: bool) -> (Option<Color32>, Color32) {
	if !hovered {
		return (None, COLOR_E_NEARWHITE);
	}
	let windows = has(WINDOWS) && !has(FULLSCREEN);
	let background = if windows && has(LAST) {
		WINDOWS_CLOSE_HOVER
	} else if windows {
		WINDOWS_HOVER
	} else {
		COLOR_6_LOWERGRAY
	};
	(Some(background), COLOR_F_WHITE)
}

fn themed(ui: &Ui, cx: &Cx) -> TitleBarStyle {
	let mut style: TitleBarStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
	if cx.stores.app_window.platform == AppWindowPlatform::Mac {
		style.layout.min_size.y /= cx.stores.app_window.ui_scale as f32;
	}
	style
}

pub(crate) fn height(ui: &Ui, cx: &Cx) -> f32 {
	themed(ui, cx).layout.min_size.y
}

struct WindowButton {
	icon: &'static str,
	tooltip: &'static str,
	shortcut: Option<ActionShortcut>,
	command: EditorCommand,
}

fn window_buttons<'a>(style: &AtomLayoutStyle, height: f32, button_widths: &[f32]) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	for (index, width) in button_widths.iter().enumerate() {
		container.push_right(Atom::custom(IdSalt::new((BUTTON, index)), vec2(*width, height)).atom_align(Align2::LEFT_TOP));
	}
	container
}

fn button_container<'a>(icon: &str, style: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = style.align2 {
		container = container.align2(align2);
	}
	container.push_right(Atom::custom(IdSalt::new(ICON), Vec2::splat(icon_label::icon_size(icon))));
	container
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx) {
	let rect = ui.max_rect();
	let platform = cx.stores.app_window.platform;
	let is_fullscreen = cx.stores.app_window.fullscreen;
	let maximized = cx.stores.app_window.maximized;
	let show_fullscreen_button = platform == AppWindowPlatform::Web || is_fullscreen;
	let style = themed(ui, cx);

	let mut menu_width = 0.;
	if platform != AppWindowPlatform::Mac {
		let span = SpanStyle {
			row_height: rect.height(),
			widget_height: rect.height(),
			..Default::default()
		};
		menu_width = cx.with_layout(
			|stores| &mut stores.menu_bar_layout,
			|cx, layout| widget_layout::show_row_of_natural_width(ui, cx, rect.left_top(), layout, LayoutTarget::MenuBar, span),
		);
	}

	let buttons: Vec<WindowButton> = if platform == AppWindowPlatform::Mac {
		Vec::new()
	} else if show_fullscreen_button {
		vec![WindowButton {
			icon: if is_fullscreen { "FullscreenExit" } else { "FullscreenEnter" },
			tooltip: if is_fullscreen { "Exit Fullscreen" } else { "Enter Fullscreen" },
			shortcut: cx.stores.tooltip.fullscreen_shortcut.clone(),
			command: EditorCommand::AppWindowFullscreen {},
		}]
	} else {
		vec![
			WindowButton {
				icon: "WindowButtonWinMinimize",
				tooltip: "Minimize",
				shortcut: None,
				command: EditorCommand::AppWindowMinimize {},
			},
			WindowButton {
				icon: if maximized { "WindowButtonWinRestoreDown" } else { "WindowButtonWinMaximize" },
				tooltip: match (maximized, platform) {
					(true, AppWindowPlatform::Windows) => "Restore Down",
					(true, _) => "Unmaximize",
					(false, _) => "Maximize",
				},
				shortcut: None,
				command: EditorCommand::AppWindowMaximize {},
			},
			WindowButton {
				icon: "WindowButtonWinClose",
				tooltip: "Close",
				shortcut: None,
				command: EditorCommand::AppWindowClose {},
			},
		]
	};

	let button_count = buttons.len();
	let button_style = |ui: &Ui, index: usize, state: WidgetState| {
		let classes = Classes::default()
			.with_class_if(FULLSCREEN, show_fullscreen_button)
			.with_class_if(WINDOWS, platform == AppWindowPlatform::Windows)
			.with_class_if(LINUX, platform == AppWindowPlatform::Linux)
			.with_class_if(LAST, index + 1 == button_count);
		theme::style::<WindowButtonStyle>(ui, &classes, state).layout
	};
	let button_widths: Vec<f32> = buttons
		.iter()
		.enumerate()
		.map(|(index, button)| atoms::natural_size(ui, button_container(button.icon, &button_style(ui, index, WidgetState::Inactive))).x)
		.collect();

	let custom = window_buttons(&style.layout, rect.height(), &button_widths).measure(ui, rect.size()).paint_at(ui, rect);
	let buttons_start = custom.first().map_or(rect.max.x, |(_, button)| button.min.x);

	// There's no window to move in fullscreen, so the bar between the menus and the buttons is only background
	let window_frame_start = if is_fullscreen { buttons_start } else { (rect.min.x + menu_width).min(buttons_start) };
	let window_frame = rect.with_min_x(window_frame_start);
	editor::frame(ui.ctx(), |frame| frame.window_frame = Some(window_frame));

	for (index, button) in buttons.into_iter().enumerate() {
		let Some(button_rect) = atoms::custom_rect(&custom, IdSalt::new((BUTTON, index))) else {
			continue;
		};
		let response = ui.interact(button_rect, ui.scope_id().with(("window-button", index)), Sense::click());
		let state = if response.hovered() { WidgetState::Hovered } else { WidgetState::Inactive };
		let button_layout = button_style(ui, index, state);
		let slots = button_container(button.icon, &button_layout).measure(ui, button_rect.size()).paint_at(ui, button_rect);
		if let Some(icon) = atoms::custom_rect(&slots, IdSalt::new(ICON)) {
			icon_label::paint(ui, button.icon, icon, button_layout.image_tint, false);
		}
		let response = response.on_hover_tooltip(|| TooltipContent::new(button.tooltip, "", &button.shortcut));
		if response.clicked() {
			cx.send(button.command);
		}
	}

	let frame = Rect::from_min_max(pos2(rect.min.x + menu_width, rect.min.y), pos2(buttons_start, rect.max.y));
	if frame.is_positive() {
		let response = ui.interact(frame, ui.scope_id().with("window-frame"), Sense::click_and_drag());
		if response.is_pointer_button_down_on() && ui.input(|input| input.pointer.any_pressed()) && !is_fullscreen {
			cx.send(EditorCommand::AppWindowDrag {});
		}
		if response.double_clicked() && !is_fullscreen {
			cx.send(EditorCommand::AppWindowMaximize {});
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_hovered_button_has_the_native_colors_only_on_windows_outside_fullscreen() {
		let colors = |classes: &[&str], hovered| window_button_colors(|class| classes.contains(&class), hovered);
		assert_eq!(colors(&[WINDOWS, LAST], false), (None, COLOR_E_NEARWHITE));
		assert_eq!(colors(&[WINDOWS], true), (Some(WINDOWS_HOVER), COLOR_F_WHITE));
		assert_eq!(colors(&[WINDOWS, LAST], true), (Some(WINDOWS_CLOSE_HOVER), COLOR_F_WHITE));
		assert_eq!(colors(&[WINDOWS, FULLSCREEN, LAST], true), (Some(COLOR_6_LOWERGRAY), COLOR_F_WHITE));
		assert_eq!(colors(&[LINUX, LAST], true), (Some(COLOR_6_LOWERGRAY), COLOR_F_WHITE));
	}
}
