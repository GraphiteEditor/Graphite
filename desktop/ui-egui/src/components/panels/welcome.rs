mod snowfall;

use crate::components::editor::{Cx, keep_state, take_state};
use crate::components::layout::atoms;
use crate::components::widgets::labels::{icon_label, text_label};
use crate::components::widgets::widget_table::{self, TableStyle};
use crate::components::window::panel;
use crate::icons;
use crate::theme::{self, *};
use chrono::{Datelike, Local, NaiveDate};
use egui::class::{Classes, HasClasses};
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{Align2, Atom, AtomExt, AtomKind, ContainerAtom, Direction, FontId, Frame, Id, IdSalt, IntoSizedResult, Margin, SizedAtomKind, TextWrapMode, Ui, Vec2, vec2};
use graphite_editor::messages::layout::utility_types::layout_widget::{LayoutGroup, LayoutTarget};
use snowfall::{Snowfall, SnowfallStyle};

const MARGIN: i8 = 4;
const RADIUS: u8 = 2;
const TOP_SPACER: f32 = 48.;
const BOTTOM_MESSAGE: f32 = 48.;
const LOGOTYPE_HEIGHT: f32 = 120.;
const LOGOTYPE_ASPECT: f32 = 937. / 240.;
const LOGOTYPE_MARGIN_TOP: i8 = 8;
const WINTER_LOGOTYPE_HEIGHT: f32 = 144.;
const WINTER_LOGOTYPE_ASPECT: f32 = 937. / 288.;
const WINTER_LOGOTYPE_MARGIN_TOP: i8 = -16;
const LOGOTYPE_MARGIN_BOTTOM: i8 = 40;
const ACTIONS_MARGIN_BOTTOM: i8 = 8;
const TABLE_SPACING: f32 = 8.;
/// Shown at the bottom of the panel, if set.
const MESSAGE: Option<&str> = None; // Some("Message of the day");

const LOGOTYPE: &str = "logotype";
const TABLE: &str = "table";
const SNOWY: &str = "snowy";

#[derive(Clone, Debug)]
pub(crate) struct WelcomeStyle {
	pub layout: AtomLayoutStyle,
	pub top_spacer: f32,
	pub bottom_message: f32,
	pub logotype_height: f32,
	pub logotype_aspect: f32,
	pub logotype_margin: Margin,
	pub actions_margin: Margin,
	pub table_spacing: f32,
	pub message_margin: Margin,
	pub snowfall: SnowfallStyle,
}

impl WidgetStyle for WelcomeStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> WelcomeStyle {
	let snowy = args.classes.has_class(SNOWY);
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
		logotype_height: if snowy { WINTER_LOGOTYPE_HEIGHT } else { LOGOTYPE_HEIGHT },
		logotype_aspect: if snowy { WINTER_LOGOTYPE_ASPECT } else { LOGOTYPE_ASPECT },
		logotype_margin: Margin {
			top: if snowy { WINTER_LOGOTYPE_MARGIN_TOP } else { LOGOTYPE_MARGIN_TOP },
			bottom: LOGOTYPE_MARGIN_BOTTOM,
			..Margin::ZERO
		},
		actions_margin: Margin {
			bottom: ACTIONS_MARGIN_BOTTOM,
			..Margin::ZERO
		},
		table_spacing: TABLE_SPACING,
		message_margin: Margin::symmetric(FONT_SIZE as i8, 0),
		snowfall: snowfall::style(),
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
	container.push_right(Atom::custom(IdSalt::new(LOGOTYPE), vec2(style.logotype_height * style.logotype_aspect, style.logotype_height)).atom_align(Align2::CENTER_TOP));
	container.push_right(space(style.logotype_margin.bottomf()));
	for (index, size) in tables.iter().enumerate() {
		container.push_right(Atom::custom(IdSalt::new((TABLE, index)), *size).atom_align(Align2::CENTER_TOP));
	}
	container.push_right(space(style.actions_margin.bottomf()));
	container.push_right(Atom::grow());
	container.push_right(space(style.bottom_message));
	container
}

fn message_container<'a>(style: &WelcomeStyle, message: &str, wrapped: bool) -> ContainerAtom<'a> {
	let layout = &style.layout;
	let frame = Frame::new().outer_margin(layout.frame.outer_margin).inner_margin(layout.frame.inner_margin + style.message_margin);
	let align2 = if wrapped { Align2::LEFT_BOTTOM } else { Align2::CENTER_BOTTOM };
	let mut container = ContainerAtom::new(()).gap(layout.gap).frame(frame).align2(align2).wrap_mode(TextWrapMode::Wrap);
	container.push_right(
		text_label::line_atom(message, layout.text_style.font_id.clone(), layout.text_style.color)
			.atom_shrink(true)
			.atom_align(Align2::LEFT_TOP),
	);
	container
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx, id: Id) {
	show_on(ui, cx, id, || Local::now().date_naive());
}

fn show_on(ui: &mut Ui, cx: &mut Cx, id: Id, today: impl FnOnce() -> NaiveDate) {
	let body = ui.max_rect();
	let snowfall: Option<Snowfall> = take_state(ui, id).unwrap_or_else(|| {
		let today = today();
		matches!((today.month(), today.day()), (12, 15..) | (1, ..=15)).then(Snowfall::new)
	});
	let classes = Classes::default().with_class_if(SNOWY, snowfall.is_some());
	let mut style: WelcomeStyle = theme::style(ui, &classes, WidgetState::Noninteractive);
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

			if let Some(snowfall) = &snowfall {
				snowfall.show(ui, body - style.layout.frame.outer_margin, &style.snowfall);
			}

			if let Some(icon) = icons::icon(if snowfall.is_some() { "GraphiteLogotypeWinter" } else { "GraphiteLogotype" })
				&& let Some(logotype) = atoms::custom_rect(&custom, IdSalt::new(LOGOTYPE))
			{
				let (fill, color) = icon_label::fill(icon, style.layout.image_tint, false, false);
				icon_label::paint_sized(ui.painter(), icon.svg, logotype, fill, color, 0);
			}

			for (index, (table, table_style, _)) in tables.into_iter().enumerate() {
				if let Some(slot) = atoms::custom_rect(&custom, IdSalt::new((TABLE, index))) {
					widget_table::show_at(ui, cx, table, target, table_style, slot.min - Vec2::splat(style.table_spacing));
				}
			}
		},
	);

	if let Some(message) = MESSAGE {
		let wraps = message_container(&style, message, false).measure(ui, body.size()).iter_texts().any(|galley| galley.rows.len() > 1);
		message_container(&style, message, wraps).measure(ui, body.size()).paint_at(ui, body);
	}

	keep_state(ui, id, snowfall);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::icons::{IconFill, UiIcons};
	use crate::stores::Stores;
	use egui::{Color32, Rect, Shape, ViewportId};
	use egui_kittest::Harness;
	use graphite_editor::messages::prelude::Message;
	use std::time::Duration;

	struct Welcome {
		stores: Stores,
		commands: Vec<Message>,
		shown: bool,
	}

	fn date(year: i32, month: u32, day: u32) -> NaiveDate {
		NaiveDate::from_ymd_opt(year, month, day).unwrap()
	}

	fn welcome<'a>(today: NaiveDate) -> Harness<'a, Welcome> {
		Harness::builder()
			.with_size(vec2(800., 600.))
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui_state(
				move |ui, welcome: &mut Welcome| {
					if welcome.shown {
						let mut cx = Cx {
							stores: &mut welcome.stores,
							commands: &mut welcome.commands,
						};
						show_on(ui, &mut cx, Id::unique("welcome"), || today);
					}
				},
				Welcome {
					stores: Stores::default(),
					commands: Vec::new(),
					shown: true,
				},
			)
	}

	fn logotype(harness: &Harness<Welcome>) -> (&'static str, Rect, Color32) {
		let mesh = harness
			.output()
			.shapes
			.iter()
			.find_map(|clipped| match &clipped.shape {
				Shape::Mesh(mesh) => Some(mesh.clone()),
				_ => None,
			})
			.expect("the logotype is painted");
		let rect = mesh.calc_bounds();
		let painted = |name: &str| {
			let svg = icons::icon(name).unwrap().svg;
			harness
				.ctx
				.plugin_or_default::<UiIcons>()
				.lock()
				.texture(&harness.ctx, svg, rect.width() as u32, rect.height() as u32, IconFill::Tintable)
				== Some(mesh.texture_id)
		};
		let name = ["GraphiteLogotypeWinter", "GraphiteLogotype"]
			.into_iter()
			.find(|name| painted(name))
			.expect("one of the logotypes is painted");
		(name, rect, mesh.vertices[0].color)
	}

	fn snowflake_radii(harness: &Harness<Welcome>) -> Vec<f32> {
		harness
			.output()
			.shapes
			.iter()
			.filter_map(|clipped| match &clipped.shape {
				Shape::Circle(circle) => Some(circle.radius),
				_ => None,
			})
			.collect()
	}

	#[test]
	fn the_winter_logotype_is_shown_from_december_15_through_january_15_every_year() {
		for year in [2026, 2028] {
			assert_eq!(logotype(&welcome(date(year, 12, 14))).0, "GraphiteLogotype");
			assert_eq!(logotype(&welcome(date(year, 12, 15))).0, "GraphiteLogotypeWinter");
			assert_eq!(logotype(&welcome(date(year + 1, 1, 15))).0, "GraphiteLogotypeWinter");
			assert_eq!(logotype(&welcome(date(year + 1, 1, 16))).0, "GraphiteLogotype");
		}
	}

	#[test]
	fn the_winter_logotype_keeps_its_own_colors() {
		let (_, _, winter) = logotype(&welcome(date(2026, 12, 24)));
		let (_, _, plain) = logotype(&welcome(date(2027, 6, 1)));
		assert_eq!(winter, Color32::WHITE);
		assert_eq!(plain, COLOR_E_NEARWHITE);
	}

	#[test]
	fn the_taller_winter_logotype_keeps_the_letters_in_place() {
		let (_, winter, _) = logotype(&welcome(date(2026, 12, 24)));
		let (_, plain, _) = logotype(&welcome(date(2027, 6, 1)));
		assert_eq!(winter.height(), WINTER_LOGOTYPE_HEIGHT);
		assert_eq!(winter.with_min_y(winter.max.y - plain.height()), plain);
	}

	#[test]
	fn snowflakes_are_painted_behind_the_content_while_snowy_and_none_otherwise() {
		let painted = |today| {
			let harness = welcome(today);
			let shapes = &harness.output().shapes;
			let background = shapes.iter().position(|clipped| matches!(&clipped.shape, Shape::Rect(rect) if rect.fill == COLOR_2_MILDBLACK)).unwrap();
			let logotype = shapes.iter().position(|clipped| matches!(clipped.shape, Shape::Mesh(_))).unwrap();
			let Shape::Rect(panel) = &shapes[background].shape else { unreachable!() };
			let snowflakes: Vec<(usize, Rect)> = shapes
				.iter()
				.enumerate()
				.filter(|(_, clipped)| matches!(clipped.shape, Shape::Circle(_)))
				.map(|(index, clipped)| (index, clipped.clip_rect))
				.collect();
			assert!(snowflakes.iter().all(|&(index, clip_rect)| background < index && index < logotype && clip_rect == panel.rect));
			snowflakes.len()
		};
		assert_eq!(painted(date(2026, 12, 14)), 0);
		assert_eq!(painted(date(2026, 12, 15)), 55);
	}

	#[test]
	fn the_panel_asks_for_another_frame_while_snowy() {
		let asks = |today| {
			let mut harness = welcome(today);
			harness.step();
			harness.output().viewport_output[&ViewportId::ROOT].repaint_delay == Duration::ZERO
		};
		assert!(asks(date(2027, 1, 15)));
		assert!(!asks(date(2027, 1, 16)));
	}

	#[test]
	fn the_snowflakes_stay_while_the_panel_is_shown_and_are_drawn_anew_when_it_mounts_again() {
		let mut harness = welcome(date(2026, 12, 24));
		let mounted = snowflake_radii(&harness);
		harness.step();
		assert_eq!(snowflake_radii(&harness), mounted);
		harness.state_mut().shown = false;
		harness.step();
		harness.state_mut().shown = true;
		harness.step();
		assert_ne!(snowflake_radii(&harness), mounted);
	}
}
