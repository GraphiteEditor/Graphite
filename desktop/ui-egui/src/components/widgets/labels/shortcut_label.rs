use crate::components::layout::atoms;
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::labels::{icon_label, text_label};
use crate::icons::{self, IconFill};
use crate::theme::{self, *};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, Color32, ContainerAtom, Frame, IdSalt, Margin, Pos2, Response, Role, Sense, TextWrapMode, Ui, Vec2, Widget, WidgetInfo, vec2};
use graphite_editor::messages::input_mapper::utility_types::keyboard::{Key, LabeledKey, LabeledKeyOrMouseMotion, MouseMotion};
use graphite_editor::messages::input_mapper::utility_types::misc::ActionShortcut;
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::ShortcutLabel as Props;

pub(crate) const KEY_LABEL_HEIGHT: f32 = 16.;
const KEY_LABEL_PADDING: f32 = 4.;
const KEY_LABEL_RADIUS: u8 = 4;
const KEY_ITEM_SPACING: f32 = 4.;

const MENU_ROW: &str = "menu-row";
const FIRST: &str = "first";
const LAST: &str = "last";
const GROUP: &str = "group";

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ShortcutStyle {
	Default,
	MenuRow,
}

#[derive(Clone, Debug)]
pub(crate) struct ShortcutLabelStyle {
	pub layout: AtomLayoutStyle,
	pub key_label: AtomLayoutStyle,
	pub key_label_height: f32,
	pub mouse_icon: Color32,
	pub mouse_icon_dim: Color32,
}

impl WidgetStyle for ShortcutLabelStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> ShortcutLabelStyle {
	let has = |class: &str| args.classes.has_class(class);
	let menu_row = has(MENU_ROW);
	let text = if menu_row { COLOR_8_UPPERGRAY } else { COLOR_B_LIGHTGRAY };
	ShortcutLabelStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			..Default::default()
		},
		key_label: AtomLayoutStyle {
			align2: Some(Align2::LEFT_CENTER),
			min_size: Vec2::ZERO,
			gap: KEY_ITEM_SPACING,
			frame: Frame::new()
				.fill(if menu_row { Color32::TRANSPARENT } else { COLOR_3_DARKGRAY })
				.corner_radius(KEY_LABEL_RADIUS)
				.inner_margin(key_label_padding(has)),
			text_style: TextVisuals { font_id: FONT, color: text },
			image_tint: text,
		},
		key_label_height: KEY_LABEL_HEIGHT,
		mouse_icon: COLOR_B_LIGHTGRAY,
		mouse_icon_dim: if menu_row { COLOR_5_DULLGRAY } else { COLOR_8_UPPERGRAY },
	}
}

fn key_label_padding(has: impl Fn(&str) -> bool) -> Margin {
	let side = |edge: &str| if has(MENU_ROW) && has(edge) { 0 } else { KEY_LABEL_PADDING as i8 };
	Margin {
		left: side(FIRST),
		right: side(LAST),
		top: 0,
		bottom: 0,
	}
}

fn classes(style: ShortcutStyle) -> Classes {
	Classes::default().with_class_if(MENU_ROW, style == ShortcutStyle::MenuRow)
}

fn group_style(ui: &Ui, style: ShortcutStyle, index: usize, count: usize) -> ShortcutLabelStyle {
	let classes = classes(style).with_class_if(FIRST, index == 0).with_class_if(LAST, index + 1 == count);
	theme::style(ui, &classes, WidgetState::Noninteractive)
}

#[derive(Debug, PartialEq)]
enum KeyItem {
	Label(String),
	Icon(&'static str),
}

#[derive(Debug, PartialEq)]
enum Group {
	Keys(Vec<KeyItem>),
	Mouse(Vec<&'static str>),
}

fn is_mac() -> bool {
	cfg!(target_os = "macos")
}

fn key_label(key: &LabeledKey) -> String {
	serde_json::to_value(key).ok().and_then(|value| value.get("label")?.as_str().map(str::to_string)).unwrap_or_default()
}

fn key_text_or_icon_list(keys: &[LabeledKeyOrMouseMotion]) -> Vec<Group> {
	let mut consolidated: Vec<Group> = Vec::new();
	for key in keys {
		match key {
			LabeledKeyOrMouseMotion::MouseMotion(motion) => match consolidated.last_mut() {
				Some(Group::Mouse(group)) => group.push(mouse_hint_icon(*motion)),
				_ => consolidated.push(Group::Mouse(vec![mouse_hint_icon(*motion)])),
			},
			LabeledKeyOrMouseMotion::Key(labeled) => {
				let item = match keyboard_hint_icon(labeled.key()) {
					Some(icon) => KeyItem::Icon(icon),
					None => KeyItem::Label(key_label(labeled)),
				};
				match (consolidated.last_mut(), item) {
					(Some(Group::Keys(group)), KeyItem::Label(label)) => match group.last_mut() {
						Some(KeyItem::Label(last)) if !label.is_empty() && !last.is_empty() => {
							last.push(' ');
							last.push_str(&label);
						}
						_ => group.push(KeyItem::Label(label)),
					},
					(Some(Group::Keys(group)), item) => group.push(item),
					(_, item) => consolidated.push(Group::Keys(vec![item])),
				}
			}
		}
	}
	consolidated
}

fn keyboard_hint_icon(key: Key) -> Option<&'static str> {
	match key {
		Key::ArrowDown => Some("KeyboardArrowDown"),
		Key::ArrowLeft => Some("KeyboardArrowLeft"),
		Key::ArrowRight => Some("KeyboardArrowRight"),
		Key::ArrowUp => Some("KeyboardArrowUp"),
		Key::Backspace => Some("KeyboardBackspace"),
		Key::Enter => Some("KeyboardEnter"),
		Key::Space => Some("KeyboardSpace"),
		Key::Tab => Some("KeyboardTab"),
		Key::Command | Key::Accel if is_mac() => Some("KeyboardCommand"),
		Key::Control if is_mac() => Some("KeyboardControl"),
		Key::Alt if is_mac() => Some("KeyboardOption"),
		Key::Shift if is_mac() => Some("KeyboardShift"),
		_ => None,
	}
}

fn mouse_hint_icon(motion: MouseMotion) -> &'static str {
	match motion {
		MouseMotion::None => "MouseHintNone",
		MouseMotion::Lmb => "MouseHintLmb",
		MouseMotion::Rmb => "MouseHintRmb",
		MouseMotion::Mmb => "MouseHintMmb",
		MouseMotion::ScrollUp => "MouseHintScrollUp",
		MouseMotion::ScrollDown => "MouseHintScrollDown",
		MouseMotion::Drag => "MouseHintDrag",
		MouseMotion::LmbDouble => "MouseHintLmbDouble",
		MouseMotion::LmbDrag => "MouseHintLmbDrag",
		MouseMotion::RmbDrag => "MouseHintRmbDrag",
		MouseMotion::RmbDouble => "MouseHintRmbDouble",
		MouseMotion::MmbDrag => "MouseHintMmbDrag",
	}
}

fn groups(shortcut: &ActionShortcut) -> Vec<Group> {
	match shortcut {
		ActionShortcut::Shortcut(labeled) => key_text_or_icon_list(&labeled.0),
		_ => Vec::new(),
	}
}

pub(crate) fn has_keys(shortcut: &ActionShortcut) -> bool {
	matches!(shortcut, ActionShortcut::Shortcut(labeled) if !labeled.0.is_empty())
}

fn container<'a>(style: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let container = ContainerAtom::new(()).gap(style.gap).frame(style.frame).min_size(style.min_size).wrap_mode(TextWrapMode::Extend);
	match style.align2 {
		Some(align2) => container.align2(align2),
		None => container,
	}
}

fn key_group<'a>(items: &[KeyItem], style: &AtomLayoutStyle) -> ContainerAtom<'a> {
	let mut key_group = container(style);
	for (index, item) in items.iter().enumerate() {
		key_group.push_right(match item {
			KeyItem::Label(label) => text_label::line_atom(label, style.text_style.font_id.clone(), style.text_style.color),
			KeyItem::Icon(icon) => Atom::custom(IdSalt::new(index), Vec2::splat(icon_label::icon_size(icon))),
		});
	}
	key_group
}

fn row<'a>(ui: &Ui, groups: &[Group], style: ShortcutStyle) -> ContainerAtom<'a> {
	let mut row = container(&theme::style::<ShortcutLabelStyle>(ui, &classes(style), WidgetState::Noninteractive).layout);
	for (index, group) in groups.iter().enumerate() {
		match group {
			Group::Keys(items) => {
				let group_style = group_style(ui, style, index, groups.len());
				let width = atoms::natural_size(ui, key_group(items, &group_style.key_label)).x;
				row.push_right(Atom::custom(IdSalt::new((GROUP, index)), vec2(width, group_style.key_label_height)));
			}
			Group::Mouse(names) => {
				for (position, name) in names.iter().enumerate() {
					row.push_right(Atom::custom(IdSalt::new((GROUP, index, position)), Vec2::splat(icon_label::icon_size(name))));
				}
			}
		}
	}
	row
}

pub(crate) fn width(ui: &Ui, shortcut: &ActionShortcut, style: ShortcutStyle) -> f32 {
	atoms::natural_size(ui, row(ui, &groups(shortcut), style)).x
}

pub(crate) fn paint(ui: &Ui, shortcut: &ActionShortcut, left_center: Pos2, style: ShortcutStyle) {
	let groups = groups(shortcut);
	let row = row(ui, &groups, style);
	let rect = Align2::LEFT_CENTER.anchor_size(left_center, atoms::natural_size(ui, row.clone()));
	let custom = row.measure(ui, rect.size()).paint_at(ui, rect);
	for (index, group) in groups.iter().enumerate() {
		let group_style = group_style(ui, style, index, groups.len());
		match group {
			Group::Keys(items) => {
				let Some(slot) = atoms::custom_rect(&custom, IdSalt::new((GROUP, index))) else {
					continue;
				};
				let key_slots = key_group(items, &group_style.key_label).measure(ui, slot.size()).paint_at(ui, slot);
				for (item_index, item) in items.iter().enumerate() {
					if let KeyItem::Icon(icon) = item
						&& let Some(icon_rect) = atoms::custom_rect(&key_slots, IdSalt::new(item_index))
					{
						icon_label::paint(ui, icon, icon_rect, group_style.key_label.image_tint, false);
					}
				}
			}
			Group::Mouse(names) => {
				let fill = IconFill::Dim {
					fill: group_style.mouse_icon,
					dim: group_style.mouse_icon_dim,
				};
				for (position, name) in names.iter().enumerate() {
					if let Some(icon) = icons::icon(name)
						&& let Some(slot) = atoms::custom_rect(&custom, IdSalt::new((GROUP, index, position)))
					{
						icon_label::paint_sized(ui.painter(), icon.svg, slot, fill, Color32::WHITE, 0);
					}
				}
			}
		}
	}
}

fn text(shortcut: &ActionShortcut) -> String {
	let labels: Vec<String> = groups(shortcut)
		.into_iter()
		.flat_map(|group| match group {
			Group::Keys(items) => items,
			Group::Mouse(_) => Vec::new(),
		})
		.filter_map(|item| match item {
			KeyItem::Label(label) => Some(label),
			KeyItem::Icon(_) => None,
		})
		.collect();
	labels.join(" ")
}

pub(crate) fn flex(ui: &Ui, label: &Props) -> FlexItem {
	let natural = label.shortcut.as_ref().map_or(0., |shortcut| width(ui, shortcut, ShortcutStyle::Default));
	FlexItem::grow(natural)
}

pub(crate) struct ShortcutLabel<'a> {
	props: &'a Props,
}

impl<'a> ShortcutLabel<'a> {
	pub(crate) fn new(props: &'a Props) -> Self {
		Self { props }
	}
}

impl Widget for ShortcutLabel<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { props: label } = self;
		let (id, rect) = ui.allocate_space(ui.available_size());
		if let Some(shortcut) = &label.shortcut {
			paint(ui, shortcut, rect.left_center(), ShortcutStyle::Default);
		}

		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo::labeled(Role::Label, true, label.shortcut.as_ref().map(text).unwrap_or_default()));
		response
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn labels_join_and_mouse_motions_group_apart() {
		let keys: Vec<LabeledKeyOrMouseMotion> = serde_json::from_value(serde_json::json!([
			{ "key": "KeyA", "label": "A" }, { "key": "KeyB", "label": "B" }, { "key": "ArrowUp", "label": "Up" }, { "key": "KeyC", "label": "C" },
			"Lmb", "Rmb", { "key": "KeyD", "label": "D" },
		]))
		.unwrap();
		let expected = vec![
			Group::Keys(vec![KeyItem::Label("A B".into()), KeyItem::Icon("KeyboardArrowUp"), KeyItem::Label("C".into())]),
			Group::Mouse(vec!["MouseHintLmb", "MouseHintRmb"]),
			Group::Keys(vec![KeyItem::Label("D".into())]),
		];
		assert_eq!(key_text_or_icon_list(&keys), expected);
	}

	#[test]
	fn a_menu_row_pads_its_key_labels_only_between_its_groups() {
		let padding = |classes: &[&str]| {
			let padding = key_label_padding(|class| classes.contains(&class));
			(padding.left, padding.right)
		};
		assert_eq!(padding(&[FIRST, LAST]), (4, 4));
		assert_eq!(padding(&[MENU_ROW]), (4, 4));
		assert_eq!(padding(&[MENU_ROW, FIRST]), (0, 4));
		assert_eq!(padding(&[MENU_ROW, LAST]), (4, 0));
		assert_eq!(padding(&[MENU_ROW, FIRST, LAST]), (0, 0));
	}
}
