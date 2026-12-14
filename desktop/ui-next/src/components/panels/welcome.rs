use crate::components::editor::Cx;
use crate::components::layout::atoms;
use crate::components::widgets::labels::{icon_label, text_label};
use crate::components::widgets::widget_table::{self, TableStyle};
use crate::components::window::panel;
use crate::icons::{self, IconFill};
use crate::theme::{self, *};
use egui::class::Classes;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, AtomKind, ContainerAtom, Direction, FontId, Frame, IdSalt, IntoSizedResult, Margin, SizedAtomKind, TextWrapMode, Ui, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutGroup, LayoutTarget};

const MARGIN: i8 = 4;
const RADIUS: u8 = 2;
const TOP_SPACER: f32 = 48.;
const BOTTOM_MESSAGE: f32 = 48.;
const LOGOTYPE_HEIGHT: f32 = 120.;
const LOGOTYPE_ASPECT: f32 = 937. / 240.;
const LOGOTYPE_MARGIN_TOP: i8 = 8;
const LOGOTYPE_MARGIN_BOTTOM: i8 = 40;
const ACTIONS_MARGIN_BOTTOM: i8 = 8;
const TABLE_SPACING: f32 = 8.;
const MESSAGE: &str = "You are testing Release Candidate 6 of the 1.0 desktop release. Please regularly check Discord for the next testing build and report issues you encounter.";

const LOGOTYPE: &str = "logotype";
const TABLE: &str = "table";

#[derive(Clone, Debug)]
pub(crate) struct WelcomeStyle {
	pub layout: AtomLayoutStyle,
	pub top_spacer: f32,
	pub bottom_message: f32,
	pub logotype_height: f32,
	pub logotype_margin: Margin,
	pub actions_margin: Margin,
	pub table_spacing: f32,
	pub message_margin: Margin,
}

impl WidgetStyle for WelcomeStyle {}

pub(crate) fn style(_: &StyleArgs<'_>) -> WelcomeStyle {
	WelcomeStyle {
		layout: AtomLayoutStyle {
			align2: Some(Align2::CENTER_TOP),
			frame: Frame::new().fill(COLOR_2_MILDBLACK).corner_radius(RADIUS).outer_margin(Margin::same(MARGIN)),
			text_style: TextVisuals {
				font_id: FontId::new(FONT_SIZE, family(false, true)),
				color: COLOR_8_UPPERGRAY,
			},
			image_tint: COLOR_E_NEARWHITE,
			..Default::default()
		},
		top_spacer: TOP_SPACER,
		bottom_message: BOTTOM_MESSAGE,
		logotype_height: LOGOTYPE_HEIGHT,
		logotype_margin: Margin {
			top: LOGOTYPE_MARGIN_TOP,
			bottom: LOGOTYPE_MARGIN_BOTTOM,
			..Margin::ZERO
		},
		actions_margin: Margin {
			bottom: ACTIONS_MARGIN_BOTTOM,
			..Margin::ZERO
		},
		table_spacing: TABLE_SPACING,
		message_margin: Margin::symmetric(FONT_SIZE as i8, 0),
	}
}

fn space<'a>(height: f32) -> Atom<'a> {
	Atom::default().atom_size(vec2(0., height))
}

fn top_spacer<'a>(height: f32) -> Atom<'a> {
	AtomKind::closure(move |_, args| IntoSizedResult {
		intrinsic_size: vec2(0., height),
		sized: SizedAtomKind::Empty {
			size: Some(vec2(0., height.min(args.available_size.y).max(0.))),
		},
	})
	.atom_shrink(true)
}

fn column<'a>(style: &WelcomeStyle, tables: &[Vec2]) -> ContainerAtom<'a> {
	let layout = &style.layout;
	let mut container = ContainerAtom::new(())
		.direction(Direction::TopDown)
		.gap(layout.gap)
		.frame(layout.frame)
		.min_size(layout.min_size)
		.wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	container.push_right(top_spacer(style.top_spacer));
	container.push_right(Atom::grow());
	container.push_right(space(style.logotype_margin.topf()));
	container.push_right(Atom::custom(IdSalt::new(LOGOTYPE), vec2(style.logotype_height * LOGOTYPE_ASPECT, style.logotype_height)).atom_align(Align2::CENTER_TOP));
	container.push_right(space(style.logotype_margin.bottomf()));
	for (index, size) in tables.iter().enumerate() {
		container.push_right(Atom::custom(IdSalt::new((TABLE, index)), *size).atom_align(Align2::CENTER_TOP));
	}
	container.push_right(space(style.actions_margin.bottomf()));
	container.push_right(Atom::grow());
	container.push_right(space(style.bottom_message));
	container
}

fn message<'a>(style: &WelcomeStyle, wrapped: bool) -> ContainerAtom<'a> {
	let layout = &style.layout;
	let frame = Frame::new().outer_margin(layout.frame.outer_margin).inner_margin(layout.frame.inner_margin + style.message_margin);
	let align2 = if wrapped { Align2::LEFT_BOTTOM } else { Align2::CENTER_BOTTOM };
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(frame).align2(align2).wrap_mode(TextWrapMode::Wrap);
	container.push_right(
		text_label::line_atom(MESSAGE, layout.text_style.font_id.clone(), layout.text_style.color)
			.atom_shrink(true)
			.atom_align(Align2::LEFT_TOP),
	);
	container
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx) {
	let body = ui.max_rect();
	let mut style: WelcomeStyle = theme::style(ui, &Classes::default(), WidgetState::Noninteractive);
	style.layout.frame.inner_margin.bottom = panel::BODY_PADDING_BOTTOM as i8;

	cx.with_layout(
		|stores| &mut stores.portfolio.welcome_screen_buttons_layout,
		|cx, layout| {
			let target = LayoutTarget::WelcomeScreenButtons;
			let tables: Vec<_> = layout
				.0
				.iter()
				.filter_map(|group| match group {
					LayoutGroup::Table(table) => {
						let table_style = TableStyle {
							spacing: style.table_spacing,
							padding: Margin::ZERO,
							..TableStyle::of(ui, table)
						};
						Some((table, table_style, widget_table::size(ui, table, target, table_style)))
					}
					_ => None,
				})
				.collect();
			let slots: Vec<Vec2> = tables.iter().map(|(_, _, size)| *size - Vec2::splat(2. * style.table_spacing)).collect();

			let custom = column(&style, &slots).measure(ui, body.size()).paint_at(ui, body);

			if let Some(icon) = icons::icon("GraphiteLogotype")
				&& let Some(logotype) = atoms::custom_rect(&custom, IdSalt::new(LOGOTYPE))
			{
				icon_label::paint_sized(ui.painter(), icon.svg, logotype, IconFill::Tintable, style.layout.image_tint, 0);
			}

			for (index, (table, table_style, _)) in tables.into_iter().enumerate() {
				if let Some(slot) = atoms::custom_rect(&custom, IdSalt::new((TABLE, index))) {
					widget_table::show_at(ui, cx, table, target, table_style, slot.min - Vec2::splat(style.table_spacing));
				}
			}
		},
	);

	let wraps = message(&style, false).measure(ui, body.size()).iter_texts().any(|galley| galley.rows.len() > 1);
	message(&style, wraps).measure(ui, body.size()).paint_at(ui, body);
}
