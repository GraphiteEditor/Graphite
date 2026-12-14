mod containers;
mod docking;
mod drag;
mod style;
mod tab_bar;

use crate::components::editor::{self, Cx, Unmount, keep_mounted};
use crate::components::layout::atoms;
use crate::components::panels::{collaboration, data, document, history, inspector, layers, palette, welcome};
use crate::theme;
use containers::{layout, panel_column};
use docking::show_docking_ghost;
use egui::class::{Classes, HasClasses};
use egui::widget_style::WidgetState;
use egui::{ContainerAtom, Id, IdSalt, Rect, Ui, UiBuilder};
use graphite_editor::messages::frontend::utility_types::SessionStatus;
use graphite_editor::messages::portfolio::utility_types::{DockingSplitDirection, PanelType};
use style::{PanelStyle, Styles};
use tab_bar::show_tab_bar;

pub(crate) use style::{session_button_style, style, tab_bar_style, tab_style};

pub(crate) const BODY_PADDING_BOTTOM: f32 = 4.;
pub(crate) const RADIUS: u8 = 6;

const DOCUMENT_PANEL: &str = "document-panel";
const WELCOME_PANEL: &str = "welcome-panel";
const DISCONNECTED: &str = "disconnected";
const TAB_BAR: &str = "tab-bar";
const BODY: &str = "body";
const TAB: &str = "tab";
const TEXT: &str = "text";
const INPUT: &str = "input";
const SESSION: &str = "session";
const CLOSE: &str = "close";

#[derive(Clone, Debug, Default)]
pub(crate) struct TabLabel {
	/// Needed only for tabs that can be renamed, since their order may change while one is being renamed.
	pub id: Option<u64>,
	pub name: String,
	pub unsaved: bool,
	pub session: Option<SessionStatus>,
	pub tooltip_label: String,
	pub tooltip_description: String,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct PanelActions {
	pub click: bool,
	pub close: bool,
	pub reorder: bool,
	pub rename: bool,
	pub empty_space: bool,
	pub session: bool,
	pub cross_panel_drop: bool,
	pub group_drop: bool,
	pub split_drop: bool,
	pub context_menu: bool,
}

pub(crate) struct PanelProps {
	pub panel_id: u64,
	pub is_document_panel: bool,
	pub panel_types: Vec<PanelType>,
	pub tab_labels: Vec<TabLabel>,
	pub tab_active_index: usize,
	pub tab_close_buttons: bool,
	pub tab_min_widths: bool,
	pub begin_rename: Option<usize>,
	pub actions: PanelActions,
}

#[derive(Default)]
pub(crate) struct PanelOutput {
	pub clicked: Option<usize>,
	pub closed: Option<usize>,
	pub reordered: Option<(usize, usize)>,
	pub renamed: Option<(usize, String)>,
	pub empty_space_activated: bool,
	pub session_clicked: Option<usize>,
	pub cross_panel_dropped: Option<(u64, usize)>,
	pub group_dropped: Option<(u64, usize)>,
	pub split_dropped: Option<(u64, DockingSplitDirection, Vec<PanelType>, usize)>,
	pub context_menu_requested: Option<usize>,
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, props: PanelProps) -> PanelOutput {
	let rect = ui.max_rect();
	let mut output = PanelOutput::default();
	let id = Id::unique(("panel", props.panel_id));
	keep_mounted(ui, id, Mount(props.panel_id));

	let active = props.panel_types.get(props.tab_active_index).copied();
	let classes = Classes::default()
		.with_class_if(DOCUMENT_PANEL, props.is_document_panel)
		.with_class_if(WELCOME_PANEL, active == Some(PanelType::Welcome));
	let style: PanelStyle = theme::style(ui, &classes, WidgetState::Noninteractive);
	let styles = Styles::of(ui, &props);
	let bar = &styles.tab_bar.layout;

	let custom = panel_column(bar).measure(ui, rect.size()).paint_at(ui, rect);
	let part = |salt| atoms::custom_rect(&custom, IdSalt::new(salt)).unwrap_or(Rect::NOTHING);
	let (tab_bar, body) = (part(TAB_BAR), part(BODY));
	layout(bar).measure(ui, tab_bar.size()).paint_at(ui, tab_bar);

	show_tab_bar(ui, cx, rect, tab_bar, id, &props, &styles, &mut output);

	if let Some(panel) = active {
		let mut body_ui = ui.new_child(UiBuilder::new().id_salt(id.with("body")).max_rect(body));
		body_ui.shrink_clip_rect(body);
		body_ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
		ContainerAtom::new(()).frame(style.body).measure(ui, body.size()).paint_at(ui, body);

		if matches!(panel, PanelType::Welcome | PanelType::Document) {
			editor::frame(ui.ctx(), |frame| frame.drop_area = Some(body));
		}

		let body_id = id.with(panel);
		match panel {
			PanelType::Welcome => welcome::show(&mut body_ui, cx, body_id),
			PanelType::Document => document::show(&mut body_ui, cx, body_id),
			PanelType::Layers => layers::show(&mut body_ui, cx, body_id),
			PanelType::Inspector => inspector::show(&mut body_ui, cx, body_id),
			PanelType::Data => data::show(&mut body_ui, cx, body_id),
			PanelType::Palette => palette::show(&mut body_ui, cx, body_id),
			PanelType::History => history::show(&mut body_ui, cx, body_id),
			PanelType::Collaboration => collaboration::show(&mut body_ui, cx, body_id),
		}
	}

	show_docking_ghost(ui, cx, id, rect, &props, &style);
	output
}

#[derive(Clone)]
struct Mount(u64);

impl Unmount for Mount {
	fn unmount(self, _: &Ui, cx: &mut Cx, _: Id) {
		let store = &mut cx.stores.panel_drag;
		if store.drag.as_ref().is_some_and(|drag| drag.source_panel_id == self.0) {
			store.end_cross_panel_drag();
		}
	}
}
