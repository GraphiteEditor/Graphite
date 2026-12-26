use crate::components::editor::Cx;
use crate::components::layout::atoms;
use crate::components::widgets::labels::icon_label;
use crate::icons;
use crate::theme::{self, *};
use crate::utility_functions::colors::color32_from_css;
use egui::class::{Classes, HasClasses};
use egui::epaint::Vertex;
use egui::text::LayoutJob;
use egui::widget_style::{AtomLayoutStyle, StyleArgs, TextVisuals, WidgetState, WidgetStyle};
use egui::{
	Align2, Atom, AtomExt, Color32, ContainerAtom, FontId, Frame, Galley, IdSalt, Margin, Mesh, Painter, Pos2, Rect, Shape, Stroke, TextFormat, TextWrapMode, Ui, Vec2, WidgetText, pos2, vec2,
};
use graphite_editor::messages::portfolio::document::node_graph::utility_types::FrontendRemoteCursor;
use std::sync::Arc;

const ARROW_SIZE: Vec2 = vec2(12., 18.);
const ARROW: [Pos2; 7] = [pos2(0., 0.), pos2(0., 15.), pos2(4., 11.5), pos2(7., 17.5), pos2(9.5, 16.5), pos2(6.5, 10.5), pos2(11., 10.5)];
const ARROW_TRIANGLES: [[u32; 3]; 5] = [[0, 1, 2], [0, 2, 5], [0, 5, 6], [2, 3, 4], [2, 4, 5]];
const LABEL_OFFSET: Vec2 = vec2(12., -2.);
const LABEL_PADDING: Vec2 = vec2(4., 1.);
const LABEL_FONT_SIZE: f32 = 12.;
const LABEL_LINE_HEIGHT: f32 = 16.;
const LABEL_GAP: f32 = 4.;
const LABEL_RADIUS: u8 = 2;
const TOOL_ICON_SIZE: f32 = 16.;

const ANONYMOUS: &str = "anonymous";
const LIGHT: &str = "light";
const TOOL: &str = "tool";

#[derive(Clone, Debug)]
pub(crate) struct RemoteCursorStyle {
	pub arrow: Stroke,
	pub label: AtomLayoutStyle,
	pub label_offset: Vec2,
	pub line_height: f32,
	pub tool_icon: Vec2,
}

impl WidgetStyle for RemoteCursorStyle {}

pub(crate) fn style(args: &StyleArgs<'_>) -> RemoteCursorStyle {
	cascade(|class| args.classes.has_class(class))
}

fn cascade(has: impl Fn(&str) -> bool) -> RemoteCursorStyle {
	let color = if has(LIGHT) { Color32::BLACK } else { Color32::WHITE };
	RemoteCursorStyle {
		arrow: Stroke::new(1., Color32::WHITE),
		label: AtomLayoutStyle {
			align2: Some(Align2::LEFT_TOP),
			min_size: Vec2::ZERO,
			gap: LABEL_GAP,
			frame: Frame::new().corner_radius(LABEL_RADIUS).inner_margin(Margin::symmetric(LABEL_PADDING.x as i8, LABEL_PADDING.y as i8)),
			text_style: TextVisuals {
				font_id: FontId::new(LABEL_FONT_SIZE, family(false, has(ANONYMOUS))),
				color,
			},
			image_tint: color,
		},
		label_offset: LABEL_OFFSET,
		line_height: LABEL_LINE_HEIGHT,
		tool_icon: Vec2::splat(TOOL_ICON_SIZE),
	}
}

fn label<'a>(style: &RemoteCursorStyle, color: Color32, tool: bool, name: Arc<Galley>) -> ContainerAtom<'a> {
	let layout = &style.label;
	let mut container = ContainerAtom::new(())
		.gap(layout.gap)
		.frame(layout.frame.fill(color))
		.min_size(layout.min_size)
		.fallback_text_color(layout.text_style.color)
		.wrap_mode(TextWrapMode::Extend);
	if let Some(align2) = layout.align2 {
		container = container.align2(align2);
	}
	if tool {
		container.push_right(Atom::custom(IdSalt::new(TOOL), style.tool_icon).atom_align(Align2::LEFT_TOP));
	}
	container.push_right(Atom::from(WidgetText::Galley(name)).atom_align(Align2::LEFT_TOP));
	container
}

pub(crate) fn show(ui: &mut Ui, cx: &mut Cx) {
	let viewport = ui.max_rect();
	let cursors = std::mem::take(&mut cx.stores.document.remote_cursors);
	ui.shrink_clip_rect(viewport);
	for cursor in &cursors {
		paint(ui, viewport.min, cursor);
	}
	cx.stores.document.remote_cursors = cursors;
}

fn paint(ui: &Ui, origin: Pos2, cursor: &FrontendRemoteCursor) {
	let top_left = origin + vec2(cursor.x as f32, cursor.y as f32);
	let color = color32_from_css(&cursor.color);
	let classes = Classes::default().with_class_if(ANONYMOUS, cursor.anonymous).with_class_if(LIGHT, light(&cursor.color));
	let style: RemoteCursorStyle = theme::style(ui, &classes, WidgetState::Noninteractive);

	let arrow = Rect::from_min_size(top_left, ARROW_SIZE);
	paint_arrow(&ui.painter().with_clip_rect(ui.clip_rect().intersect(arrow)), top_left, color, style.arrow);

	let tool_icon = cursor.tool.as_deref().and_then(icons::icon);
	let text = &style.label.text_style;
	let mut job = LayoutJob::single_section(
		cursor.name.clone(),
		TextFormat {
			font_id: text.font_id.clone(),
			color: text.color,
			line_height: Some(style.line_height),
			..Default::default()
		},
	);
	job.wrap.max_rows = 1;
	let galley = ui.ctx().fonts_mut(|fonts| fonts.layout_job(job));

	let container = || label(&style, color, tool_icon.is_some(), Arc::clone(&galley));
	let min = top_left + vec2(style.label_offset.x, ARROW_SIZE.y + style.label_offset.y);
	let rect = Rect::from_min_size(min, atoms::natural_size(ui, container()));
	let custom = container().measure(ui, rect.size()).paint_at(ui, rect);
	if let Some(icon) = tool_icon
		&& let Some(slot) = atoms::custom_rect(&custom, IdSalt::new(TOOL))
	{
		let (fill, tint) = icon_label::fill(icon, style.label.image_tint, false, false);
		icon_label::paint_sized(ui.painter(), icon.svg, slot, fill, tint, 0);
	}
}

fn paint_arrow(painter: &Painter, top_left: Pos2, color: Color32, outline: Stroke) {
	let points = ARROW.map(|point| top_left + point.to_vec2());
	let mut mesh = Mesh::default();
	mesh.vertices.extend(points.iter().map(|&pos| Vertex {
		pos,
		uv: egui::epaint::WHITE_UV,
		color,
	}));
	for [a, b, c] in ARROW_TRIANGLES {
		mesh.add_triangle(a, b, c);
	}
	painter.add(Shape::mesh(mesh));
	painter.add(Shape::closed_line(points.to_vec(), outline));
}

fn light(background: &str) -> bool {
	let channel = |start: usize| background.get(start..start + 2).and_then(|hex| u8::from_str_radix(hex, 16).ok());
	matches!((channel(1), channel(3), channel(5)), (Some(red), Some(green), Some(blue)) if 0.299 * f32::from(red) + 0.587 * f32::from(green) + 0.114 * f32::from(blue) > 128.)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::editor;
	use crate::components::panels::document;
	use crate::stores::Stores;
	use egui::Id;
	use egui::UiBuilder;
	use egui::epaint::ClippedShape;

	const VIEWPORT: Rect = Rect::from_min_max(pos2(40., 30.), pos2(840., 630.));
	const PANEL_BODY: Rect = Rect::from_min_max(pos2(0., 0.), pos2(1000., 700.));

	fn cursor(color: &str, tool: Option<&str>) -> FrontendRemoteCursor {
		FrontendRemoteCursor {
			x: 100.,
			y: 50.,
			name: "Ada".into(),
			anonymous: false,
			color: color.into(),
			tool: tool.map(Into::into),
		}
	}

	fn passes(mut stores: Stores, draw: impl Fn(&mut Ui, &mut Cx)) -> (Vec<ClippedShape>, Option<Rect>) {
		let ctx = egui::Context::default();
		ctx.set_fonts(font_definitions());
		register(&ctx);
		let mut commands = Vec::new();
		let mut shapes = Vec::new();
		for _ in 0..2 {
			let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
				let mut cx = Cx {
					stores: &mut stores,
					commands: &mut commands,
				};
				draw(ui, &mut cx);
			});
			output.textures_delta.clear();
			shapes = output.shapes;
		}
		(shapes, editor::frame(&ctx, |frame| frame.viewport))
	}

	fn drawn(cursors: &[FrontendRemoteCursor]) -> Vec<ClippedShape> {
		let mut stores = Stores::default();
		stores.document.remote_cursors = cursors.to_vec();
		passes(stores, |ui, cx| show(&mut ui.new_child(UiBuilder::new().max_rect(VIEWPORT)), cx)).0
	}

	fn drawn_over_the_graph(cursors: Vec<FrontendRemoteCursor>, read_only: bool) -> (Vec<ClippedShape>, Rect) {
		let mut stores = Stores::default();
		stores.document.graph_view_overlay_open = true;
		stores.document.remote_cursors = cursors;
		stores.node_graph.read_only = read_only;
		let (shapes, viewport) = passes(stores, |ui, cx| document::show(&mut ui.new_child(UiBuilder::new().max_rect(PANEL_BODY)), cx, Id::unique("document")));
		(shapes, viewport.expect("the panel lays out a viewport"))
	}

	fn meshes_of(shapes: &[ClippedShape], color: Color32) -> Vec<Rect> {
		shapes
			.iter()
			.filter_map(|ClippedShape { clip_rect, shape, .. }| match shape {
				Shape::Mesh(mesh) if mesh.vertices.iter().all(|vertex| vertex.color == color) => Some(mesh.calc_bounds().intersect(*clip_rect)),
				Shape::Rect(rect) if rect.fill == color => Some(rect.rect.intersect(*clip_rect)),
				_ => None,
			})
			.collect()
	}

	#[test]
	fn the_label_is_black_on_light_colors_and_white_on_dark_or_unreadable_ones() {
		let label_color = |background: &str| cascade(|class| class == LIGHT && light(background)).label.text_style.color;
		assert_eq!(label_color("#ffd84d"), Color32::BLACK);
		assert_eq!(label_color("#3050c0"), Color32::WHITE);
		assert_eq!(label_color("red"), Color32::WHITE);
	}

	#[test]
	fn the_arrow_points_at_the_position_from_the_viewport_and_the_label_hangs_below_it() {
		let color = Color32::from_rgb(0x30, 0x50, 0xc0);
		let shapes = drawn(&[cursor("#3050c0", None)]);
		let filled = meshes_of(&shapes, color);
		assert_eq!(filled.len(), 2, "the arrow and the label");
		let tip = pos2(140., 80.);
		assert_eq!(filled[0], Rect::from_min_size(tip, vec2(11., 17.5)));
		assert_eq!(filled[1].min, tip + vec2(12., 16.));
		assert_eq!(filled[1].height(), 18.);
	}

	#[test]
	fn a_known_tool_widens_the_label_by_its_icon_and_an_unknown_one_is_left_out() {
		let label_width = |tool| meshes_of(&drawn(&[cursor("#3050c0", tool)]), Color32::from_rgb(0x30, 0x50, 0xc0))[1].width();
		let plain = label_width(None);
		assert_eq!(label_width(Some("GeneralSelectTool")), plain + 20.);
		assert_eq!(label_width(Some("NoSuchToolFromAnotherBuild")), plain);
	}

	#[test]
	fn over_the_open_graph_each_cursor_is_drawn_once_and_nothing_of_it_outside_the_viewport() {
		let (_, viewport) = drawn_over_the_graph(Vec::new(), false);
		let at_the_corner = FrontendRemoteCursor {
			x: f64::from(viewport.width()) - 30.,
			y: f64::from(viewport.height()) - 20.,
			..cursor("#ffd84d", None)
		};
		let (shapes, _) = drawn_over_the_graph(vec![cursor("#3050c0", None), at_the_corner], false);
		for color in [Color32::from_rgb(0x30, 0x50, 0xc0), Color32::from_rgb(0xff, 0xd8, 0x4d)] {
			let shown = meshes_of(&shapes, color);
			assert_eq!(shown.len(), 2, "the arrow and the label");
			assert!(shown.iter().all(|rect| viewport.contains_rect(*rect)), "{shown:?} within {viewport:?}");
		}
	}

	#[test]
	fn the_cursors_are_drawn_over_the_read_only_banner_of_the_graph() {
		let (shapes, viewport) = drawn_over_the_graph(vec![cursor("#3050c0", None)], true);
		let banner = shapes
			.iter()
			.position(|shape| matches!(&shape.shape, Shape::Rect(rect) if rect.fill == COLOR_3_DARKGRAY && viewport.contains_rect(rect.rect)));
		let arrow = shapes
			.iter()
			.position(|shape| matches!(&shape.shape, Shape::Mesh(mesh) if mesh.vertices.iter().all(|vertex| vertex.color == Color32::from_rgb(0x30, 0x50, 0xc0))));
		assert!(banner.expect("the banner is drawn") < arrow.expect("the cursor is drawn"));
	}
}
