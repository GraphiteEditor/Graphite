use crate::animation::{Animation, Curve, Glided, Glides};
use crate::card::{Card, Connector, DataType, Selection};
use crate::dashes::{border, dashed};
use crate::dot::Dot;
use crate::error_badge::{self, ErrorBadge};
use crate::geometry::{WireEnd, is_thick_wire, node_geometry, wire_ends};
use crate::highlights::{ConnectorKey, Highlight, Highlights};
use crate::inputs::{self, Thumbnails};
use crate::layer::{Layer, LayerButton};
use crate::look::{
	BACKDROP, BORDER, BOX_SELECTION, BOX_SELECTION_FILL_OPACITY, CARD_OPACITY, CIRCLE_TOLERANCE, CONNECTOR_OUTLINE, DISABLED_ICON, ERROR_OPACITY, ERROR_RED, ERROR_TEXT, GRID_DOT_OPACITY, HIDDEN_CARD,
	HIDDEN_TEXT, HOVERED_BUTTON, LAYER_IN_ACTIVE_SELECTION, LAYER_IN_INACTIVE_SELECTION, PLACING_OPACITY, PREVIEWED_BORDER, SELECTED_DOT_RING_OPACITY, SEPARATOR, STACK_INPUT_OUTLINE,
	STACK_INPUT_WIRE_END, STACK_OUTPUT_OUTLINE, STACK_OUTPUT_WIRE_END, TEXT, THUMBNAIL_BACKGROUND, WIRE_SPLIT, checkerboard, connector, data_type_colors, drawn_connector, icon, image, outlined,
	painted, rounded_rect, text,
};
use crate::metrics::{
	BORDER_WIDTH, CARD_ICON_LEFT, CARD_RADIUS, CARD_ROW_PADDING, CONNECTOR_GAP, CONNECTOR_SIZE, DOT_HOVERED_RING, DOT_OUTPUT_ARROW, DOT_PREVIEWED_RING_OFFSET, DOT_RADIUS, DOT_SELECTED_RING,
	ERROR_LINE_HEIGHT, ERROR_MAX_WIDTH, ERROR_RADIUS, GRID_COLLAPSE_SPACING, GRID_SIZE, HOVERED_CONNECTOR_SCALE, ICON_SIZE, LAYER_BUTTON_RADIUS, LAYER_BUTTON_SIZE, LAYER_GRIP_DOT_COUNT,
	LAYER_GRIP_DOT_RADIUS, LAYER_GRIP_DOT_SPACING, LAYER_GRIP_DOTS, LAYER_RADIUS, LAYER_THUMBNAIL_GAP, LAYER_THUMBNAIL_RADIUS, LIST_WIRE_WIDTH, THICK_WIRE_WIDTH, WIRE_DASHES, WIRE_WIDTH,
};
use crate::network_connector::{self, NetworkConnector, NetworkConnectorKey, NetworkConnectorKind};
use crate::placed::Placed;
use crate::replicated_map::ReplicatedMap;
use crate::router::{build_thick_wire_center_line, route};
use crate::scene::Rows;
use crate::text::{Labels, error_text_size, paragraph_outline};
use crate::wire::{InputKey, OutputKey, Wire, WireInProgress, WireKey, WireStyle};
use core_types::color::SRGBA8;
use core_types::list::{ATTR_GRADIENT_INTERPOLATION, ATTR_GRADIENT_SPREAD, ATTR_OPACITY, ATTR_TRANSFORM, Item, List};
use core_types::transform::ApplyTransform;
use core_types::uuid::NodeId;
use core_types::{Color, Ctx, ExtractFootprint, ExtractRealTime, ExtractVarArgs, Poll};
use glam::{DAffine2, DVec2};
use graph_craft::document::value::{RenderOutput, RenderOutputType};
use graphic_types::raster_types::Brushwork;
use graphic_types::{CoverPlacement, Coverage, Graphic, Vector, stamp_coverage};
use rendering::RenderParams;
use std::collections::{BTreeMap, BTreeSet};
use text_nodes::TextToVectorError;
use vector_types::vector::style::Stroke;
use vector_types::{Gradient, GradientInterpolation, GradientSpread, GradientStop};
use vello_gpu::kurbo::{BezPath, Circle, Rect, Shape, flatten};

const GRID_DOT_ROUNDING_BIAS: f64 = 1. / 64.;
const WIRE_FLATTENING_TOLERANCE: f64 = 0.02;
const ATTR_GLIDED: &str = "glided";

#[node_macro::node(transient)]
fn draw_backdrop(ctx: impl Ctx + ExtractFootprint + ExtractVarArgs, #[scope(inputs::FADE_ARTWORK)] fade_artwork: Item<f64>) -> List<Vector> {
	let (view, scale) = view_and_device_scale(&ctx);
	let viewport_size = ctx.footprint().resolution.as_dvec2() / scale;
	let opacity = fade_artwork.into_element() as f32;
	let mut backdrop = painted(rounded_rect(DVec2::ZERO, viewport_size, [0.; 4]), Coverage::new_fill(), Color::from(BACKDROP).with_alpha(opacity));
	backdrop.left_apply_transform(&view.inverse());
	List::new_from_item(backdrop)
}

fn view_and_device_scale(ctx: &(impl ExtractFootprint + ExtractVarArgs)) -> (DAffine2, f64) {
	let render_params: Option<&RenderParams> = ctx.vararg(0).ok().and_then(|render_params| render_params.downcast_ref());
	let scale = render_params.expect("The render params are the first vararg").scale;
	(DAffine2::from_scale(DVec2::splat(1. / scale)) * ctx.footprint().transform, scale)
}

#[node_macro::node(transient)]
fn draw_grid(ctx: impl Ctx + ExtractFootprint + ExtractVarArgs) -> List<Vector> {
	let (view, scale) = view_and_device_scale(&ctx);
	let viewport_size = ctx.footprint().resolution.as_dvec2() / scale;
	let mut dots = grid_dots(view, viewport_size, scale);
	dots.left_apply_transform(&view.inverse());
	dots
}

fn grid_dots(view: DAffine2, viewport_size: DVec2, scale: f64) -> List<Vector> {
	let zoom = view.matrix2.x_axis.length();
	let mut spacing = zoom * GRID_SIZE;
	if !spacing.is_finite() || spacing <= 0. {
		return List::new();
	}
	while spacing < GRID_COLLAPSE_SPACING {
		spacing *= 2.;
	}
	let radius = ((1. + (zoom - 0.5 + 0.001).floor() / 2.) * scale).ceil() as u32;
	let period = spacing * scale;
	let origin = (view.translation * scale - radius as f64).rem_euclid(DVec2::splat(period)) - period - GRID_DOT_ROUNDING_BIAS;

	let dot_color = Color::WHITE.with_alpha(GRID_DOT_OPACITY);
	let stop = |column: u32, color| GradientStop {
		position: column as f64 / period,
		midpoint: 0.5,
		color,
	};
	let mut dots = List::new();
	for ([top, bottom], runs) in disc_columns(radius) {
		let mut bands = BezPath::new();
		for row in 0..=((viewport_size.y * scale - origin.y) / period).ceil() as u32 {
			let y = (origin.y + row as f64 * period).round();
			bands.extend(Rect::new(0., (y + top as f64) / scale, viewport_size.x, (y + bottom as f64) / scale).path_elements(0.));
		}

		let start = runs[0][0];
		let stops = runs.iter().flat_map(|&[left, right]| [stop(left - start, dot_color), stop(right - start, Color::TRANSPARENT)]);
		let mut columns = Item::new_from_element(Gradient::new(stops));
		columns.set_attribute(ATTR_GRADIENT_SPREAD, GradientSpread::Repeat);
		columns.set_attribute(ATTR_GRADIENT_INTERPOLATION, GradientInterpolation::Stepped);
		columns.left_apply_transform(&DAffine2::from_scale_angle_translation(DVec2::splat(spacing), 0., DVec2::new((origin.x + start as f64) / scale, 0.)));

		let mut group = Vector::item_from_bezpath(&bands);
		stamp_coverage(&mut group, Coverage::new_fill(), Graphic::Gradient(columns), CoverPlacement::Above);
		dots.push(group);
	}
	dots
}

fn disc_columns(radius: u32) -> BTreeMap<[u32; 2], Vec<[u32; 2]>> {
	let lit = |column: u32, row: u32| (DVec2::new(column as f64, row as f64) + 0.5 - radius as f64).length() < radius as f64;
	let mut runs_by_rows = BTreeMap::<[u32; 2], Vec<[u32; 2]>>::new();
	for column in 0..2 * radius {
		let top = (0..radius).take_while(|&row| !lit(column, row)).count() as u32;
		let runs = runs_by_rows.entry([top, 2 * radius - top]).or_default();
		match runs.last_mut() {
			Some(run) if run[1] == column => run[1] += 1,
			_ => runs.push([column, column + 1]),
		}
	}
	runs_by_rows
}

#[node_macro::node(transient, memoize)]
fn draw_layers(_: impl Ctx, #[scope(inputs::SETTLED)] rows: Item<Rows>) -> Result<List<Vector>, TextToVectorError> {
	joined(layers(rows.element()))
}

fn layers(rows: &Rows) -> impl Iterator<Item = Result<(NodeId, List<Vector>), TextToVectorError>> {
	let mut labels = Labels::default();
	rows.layers.iter().map(move |layer| Ok((layer.look.key, draw_layer(layer, &mut labels)?)))
}

fn joined(rows: impl Iterator<Item = Result<(NodeId, List<Vector>), TextToVectorError>>) -> Result<List<Vector>, TextToVectorError> {
	let mut graphic = List::new();
	for row in rows {
		graphic.extend(row?.1);
	}
	Ok(graphic)
}

fn draw_layer(layer: &Placed<Layer>, labels: &mut Labels) -> Result<List<Vector>, TextToVectorError> {
	let mut graphic = List::new();
	let [min, max] = layer.body();
	let fill = match (layer.look.selection, layer.look.visible) {
		(Selection::Active, _) => LAYER_IN_ACTIVE_SELECTION.into(),
		(Selection::Inactive, _) => LAYER_IN_INACTIVE_SELECTION.into(),
		(Selection::None, true) => Color::BLACK,
		(Selection::None, false) => HIDDEN_CARD.into(),
	};
	graphic.push(painted(rounded_rect(min, max, [LAYER_RADIUS; 4]), Coverage::new_fill(), fill.with_alpha(CARD_OPACITY)));

	if !layer.look.renaming {
		let [name, name_end] = layer.name_box();
		let text_color = if layer.look.visible { TEXT } else { HIDDEN_TEXT };
		graphic.extend(text(&labels.label(&layer.look.name, name_end.x - name.x)?.outline, name, text_color));
	}

	let [thumbnail_min, thumbnail_max] = layer.thumbnail();
	let thumbnail = rounded_rect(thumbnail_min, thumbnail_max, [LAYER_THUMBNAIL_RADIUS; 4]);
	graphic.push(painted(thumbnail, Coverage::new_fill(), THUMBNAIL_BACKGROUND.into()));
	let thumbnail_border = Vector::item_from_bezpath(&border(thumbnail_min, thumbnail_max, LAYER_THUMBNAIL_RADIUS, &[], false));
	graphic.push(painted(thumbnail_border, Coverage::new_stroke(&Stroke::new(BORDER_WIDTH)), BORDER.into()));
	let [image_min, image_max] = layer.thumbnail_image();
	graphic.extend(checkerboard(image_min, image_max));

	if let Some(output) = &layer.look.primary_output {
		graphic.extend(stack_output(layer, output, Highlight::None, 0.));
	}
	match &layer.look.primary_input {
		Some(input) => graphic.extend(stack_input(layer, input, Highlight::None, 0.)),
		None => graphic.push(outlined(&STACK_INPUT_OUTLINE, layer.stack_input(), data_type_colors(DataType::General)[1])),
	}

	let [block_min, block_max] = layer.thumbnail_block();
	let mut gaps = vec![[block_min - LAYER_THUMBNAIL_GAP, block_max + LAYER_THUMBNAIL_GAP], layer.visibility()];
	gaps.extend(layer.left_input_wire().map(|wire| [wire - CONNECTOR_GAP / 2., wire + CONNECTOR_GAP / 2.]));
	let border = Vector::item_from_bezpath(&border(min, max, LAYER_RADIUS, &gaps, layer.look.previewed));
	let border_color = if layer.look.previewed { PREVIEWED_BORDER } else { BORDER };
	graphic.push(painted(border, Coverage::new_stroke(&Stroke::new(BORDER_WIDTH)), border_color.into()));
	Ok(faded_if(layer.look.placing, graphic))
}

/// Fades a new node that hasn't been placed yet.
fn faded_if(placing: bool, mut graphic: List<Vector>) -> List<Vector> {
	if placing {
		graphic.set_attribute_values(ATTR_OPACITY, vec![PLACING_OPACITY; graphic.len()]);
	}
	graphic
}

fn stack_output(layer: &Placed<Layer>, output: &Connector, highlight: Highlight, grown: f64) -> List<Vector> {
	let mut graphic = connector(&STACK_OUTPUT_OUTLINE, layer.stack_output(), output, highlight, grown);
	if output.connected && layer.look.primary_output_connected_to_layer && highlight != Highlight::WireSource {
		graphic.push(outlined(&STACK_OUTPUT_WIRE_END, layer.stack_output(), data_type_colors(output.data_type)[1]));
	}
	graphic
}

fn stack_input(layer: &Placed<Layer>, input: &Connector, highlight: Highlight, grown: f64) -> List<Vector> {
	let mut graphic = connector(&STACK_INPUT_OUTLINE, layer.stack_input(), input, highlight, grown);
	if input.connected && layer.look.primary_input_connected_to_layer && highlight != Highlight::WireSource {
		graphic.push(outlined(&STACK_INPUT_WIRE_END, layer.stack_input(), data_type_colors(input.data_type)[1]));
	}
	graphic
}

#[node_macro::node(transient)]
fn draw_thumbnails(_: impl Ctx, #[scope(inputs::THUMBNAILS)] thumbnails: Item<Thumbnails>, #[scope(inputs::SETTLED)] rows: Item<Rows>) -> List<Vector> {
	layer_thumbnails(thumbnails.element(), rows.element()).map(|(_, thumbnail)| thumbnail).collect()
}

fn layer_thumbnails<'a>(thumbnails: &'a Thumbnails, rows: &'a Rows) -> impl Iterator<Item = (NodeId, Item<Vector>)> + 'a {
	let thumbnails = thumbnails.iter().filter_map(|(key, thumbnail)| Some((rows.layers.get(key)?, thumbnail)));
	thumbnails.map(|(layer, thumbnail)| {
		let [min, max] = layer.thumbnail_image();
		(layer.look.key, image(thumbnail.clone(), DAffine2::from_scale_angle_translation(max - min, 0., min)))
	})
}

#[node_macro::node(transient)]
fn texture_layer(ctx: impl Ctx + ExtractFootprint, rendered: Item<RenderOutput>) -> Poll<List<Vector>> {
	let RenderOutputType::Texture(texture) = rendered.into_element().data else {
		return Poll::error("A layer of the node graph was not rendered into a texture");
	};
	let footprint = ctx.footprint();
	let viewport = footprint.transform.inverse() * DAffine2::from_scale(footprint.resolution.as_dvec2());
	let texture = Graphic::Brushwork(Item::new_from_element(Brushwork::new(texture)));
	Poll::Final(List::new_from_item(image(texture, viewport)))
}

#[node_macro::node(transient, memoize)]
fn draw_raised(_: impl Ctx, #[scope(inputs::SETTLED)] rows: Item<Rows>) -> List<Vector> {
	raised(rows.element()).flat_map(|(_, graphic)| graphic).collect()
}

fn raised(rows: &Rows) -> impl Iterator<Item = (NodeId, List<Vector>)> {
	let raised_parts_of_layers = rows.layers.iter().map(|layer| (layer.look.key, draw_raised_parts_of_layer(layer)));
	raised_parts_of_layers.chain(rows.cards.iter().map(|card| (card.look.key, draw_connectors_of_card(card))))
}

fn draw_raised_parts_of_layer(layer: &Placed<Layer>) -> List<Vector> {
	let mut graphic = List::new();
	if let Some(input) = &layer.look.secondary_input {
		graphic.extend(connector(&CONNECTOR_OUTLINE, layer.secondary_input_connector(), input, Highlight::None, 0.));
	}
	graphic.extend(grip(layer, false));
	for (_, place, icons) in layer_buttons(layer) {
		graphic.extend(layer_button(layer, place, icons, false, false));
	}
	faded_if(layer.look.placing, graphic)
}

fn grip(layer: &Placed<Layer>, hovered: bool) -> List<Vector> {
	let grip_color = match (hovered, layer.look.selection != Selection::None) {
		(true, _) => Some(Color::WHITE),
		(false, true) => Some(TEXT.into()),
		(false, false) => None,
	};
	let Some(grip_color) = grip_color else { return List::new() };
	let [grip, _] = layer.grip();
	let mut dots = BezPath::new();
	let [columns, rows] = LAYER_GRIP_DOT_COUNT;
	for (column, row) in (0..rows).flat_map(|row| (0..columns).map(move |column| (column, row))) {
		let center = grip + LAYER_GRIP_DOTS + DVec2::new(column as f64, row as f64) * LAYER_GRIP_DOT_SPACING;
		dots.extend(Circle::new((center.x, center.y), LAYER_GRIP_DOT_RADIUS).path_elements(CIRCLE_TOLERANCE));
	}
	List::new_from_item(painted(Vector::item_from_bezpath(&dots), Coverage::new_fill(), grip_color))
}

fn layer_buttons(layer: &Placed<Layer>) -> impl Iterator<Item = (LayerButton, [DVec2; 2], [&'static str; 2])> {
	let lock = layer.lock().map(|lock| (LayerButton::Lock, lock, ["PadlockLocked", "PadlockUnlocked"]));
	let eye = if layer.look.visible { ["EyeVisible", "EyeHide"] } else { ["EyeHidden", "EyeShow"] };
	lock.into_iter().chain([(LayerButton::Visibility, layer.visibility(), eye)])
}

fn layer_button(layer: &Placed<Layer>, [min, max]: [DVec2; 2], [resting, hover]: [&str; 2], hovered: bool, clicked: bool) -> List<Vector> {
	let mut graphic = List::new();
	if hovered {
		graphic.push(painted(rounded_rect(min, max, [LAYER_BUTTON_RADIUS; 4]), Coverage::new_fill(), HOVERED_BUTTON.into()));
	}
	let name = if hovered && !clicked { hover } else { resting };
	graphic.extend(icon(name, min + (LAYER_BUTTON_SIZE - ICON_SIZE) / 2., if layer.look.read_only { DISABLED_ICON } else { TEXT }));
	graphic
}

fn draw_connectors_of_card(card: &Placed<Card>) -> List<Vector> {
	let connectors = card.inputs().chain(card.outputs());
	let graphic = connectors.flat_map(|(top_left, input_or_output)| connector(&CONNECTOR_OUTLINE, top_left, input_or_output, Highlight::None, 0.));
	faded_if(card.look.placing, graphic.collect())
}

#[node_macro::node(transient, memoize)]
fn draw_thick_wires(_: impl Ctx, #[scope(inputs::SETTLED)] rows: Item<Rows>, #[scope(inputs::WIRE_STYLE)] wire_style: Item<WireStyle>) -> List<Vector> {
	settled_wires(rows.element(), wire_style.into_element(), true)
}

#[node_macro::node(transient, memoize)]
fn draw_wires(_: impl Ctx, #[scope(inputs::SETTLED)] rows: Item<Rows>, #[scope(inputs::WIRE_STYLE)] wire_style: Item<WireStyle>) -> List<Vector> {
	settled_wires(rows.element(), wire_style.into_element(), false)
}

fn settled_wires(rows: &Rows, wire_style: WireStyle, thick: bool) -> List<Vector> {
	let settled = [rows];
	let no_imports_or_exports = ReplicatedMap::default();
	let wires = wires_with_ends(&rows.wires, &settled, &no_imports_or_exports).filter(|(_, ends)| is_thick_wire(*ends) == thick);
	wires.flat_map(|(wire, ends)| draw_wire(wire, ends, wire_style)).collect()
}

#[node_macro::node(transient, memoize)]
fn draw_loose_wires(
	_: impl Ctx,
	#[scope(inputs::MOVING)] moving: Item<Rows>,
	#[scope(inputs::SETTLED)] settled: Item<Rows>,
	#[scope(inputs::NETWORK_CONNECTORS)] network_connectors: Item<ReplicatedMap<NetworkConnector>>,
	#[scope(inputs::WIRE_IN_PROGRESS)] wire_in_progress: Item<Option<WireInProgress>>,
	#[scope(inputs::WIRE_STYLE)] wire_style: Item<WireStyle>,
	#[scope(inputs::GLIDES)] glides: Item<Glides>,
) -> List<Vector> {
	let (wire_style, glides) = (wire_style.into_element(), glides.element());
	let rows = [moving.element(), settled.element()];
	let loose = wires_with_ends(&moving.element().wires, &rows, network_connectors.element()).filter(|(wire, _)| !glides_an_end(wire, glides));
	let mut graphic = wire_in_progress.into_element().map_or_else(List::new, draw_wire_in_progress);
	graphic.extend(loose.flat_map(|(wire, ends)| draw_wire(wire, ends, wire_style)).collect());
	graphic
}

#[node_macro::node(transient, memoize)]
fn draw_gliding_wires(
	ctx: impl Ctx + ExtractRealTime,
	#[scope(inputs::MOVING)] moving: Item<Rows>,
	#[scope(inputs::SETTLED)] settled: Item<Rows>,
	#[scope(inputs::NETWORK_CONNECTORS)] network_connectors: Item<ReplicatedMap<NetworkConnector>>,
	#[scope(inputs::WIRE_STYLE)] wire_style: Item<WireStyle>,
	#[scope(inputs::GLIDES)] glides: Item<Glides>,
) -> List<Vector> {
	let (wire_style, glides, time) = (wire_style.into_element(), glides.element(), ctx.try_real_time().unwrap_or_default());
	let rows = [moving.element(), settled.element()];
	let gliding = wires_with_ends(&moving.element().wires, &rows, network_connectors.element()).filter(|(wire, _)| glides_an_end(wire, glides));
	let glided = gliding.flat_map(|(wire, [mut from, mut to])| {
		from.position += glides.offset(wire.from, time);
		to.position += glides.offset(wire.to, time);
		draw_wire(wire, [from, to], wire_style)
	});
	glided.collect()
}

fn glides_an_end(wire: &Wire, glides: &Glides) -> bool {
	[Glided::from(wire.from), Glided::from(wire.to)].iter().any(|end| glides.rows.contains_key(end))
}

fn wires_with_ends<'a>(wires: &'a ReplicatedMap<Wire>, rows: &'a [&'a Rows], network_connectors: &'a ReplicatedMap<NetworkConnector>) -> impl Iterator<Item = (&'a Wire, [WireEnd; 2])> {
	wires.iter().filter_map(move |wire| Some((wire, wire_ends(wire, rows, network_connectors)?)))
}

fn draw_wire(wire: &Wire, ends: [WireEnd; 2], wire_style: WireStyle) -> List<Vector> {
	let [bright, dim] = data_type_colors(wire.data_type);
	let previewed = wire.key == WireKey::Preview;
	let color = if previewed || wire.insertion_target { bright } else { dim };
	let stroke = |path: &BezPath, width: f64, color: SRGBA8| painted(Vector::item_from_bezpath(path), Coverage::new_stroke(&Stroke::new(width)), color.into());
	let drawn = |path: &BezPath| if previewed { flattened(&dashed(path, WIRE_DASHES)) } else { flattened(path) };
	let path = drawn(&route(ends, wire_style));
	if is_thick_wire(ends) {
		let center_line = build_thick_wire_center_line(ends, wire_style);
		List::from_iter([stroke(&path, THICK_WIRE_WIDTH, color), stroke(&drawn(&center_line), WIRE_WIDTH, WIRE_SPLIT)])
	} else if wire.list {
		List::from_iter([stroke(&path, LIST_WIRE_WIDTH, color), stroke(&path, WIRE_WIDTH, WIRE_SPLIT)])
	} else {
		List::new_from_item(stroke(&path, WIRE_WIDTH, color))
	}
}

fn draw_wire_in_progress(wire: WireInProgress) -> List<Vector> {
	let path = route(wire.ends, WireStyle::Direct);
	if path.elements().len() != 4 {
		return List::new();
	}
	let [_, dim] = data_type_colors(wire.data_type);
	let path = flattened(&path);
	List::new_from_item(painted(Vector::item_from_bezpath(&path), Coverage::new_stroke(&Stroke::new(WIRE_WIDTH)), dim.into()))
}

fn flattened(path: &BezPath) -> BezPath {
	let mut lines = BezPath::new();
	flatten(path, WIRE_FLATTENING_TOLERANCE, |element| lines.push(element));
	lines
}

#[node_macro::node(transient, memoize)]
fn draw_cards(_: impl Ctx, #[scope(inputs::SETTLED)] rows: Item<Rows>) -> Result<List<Vector>, TextToVectorError> {
	joined(cards(rows.element()))
}

fn cards(rows: &Rows) -> impl Iterator<Item = Result<(NodeId, List<Vector>), TextToVectorError>> {
	let mut labels = Labels::default();
	rows.cards.iter().map(move |card| Ok((card.look.key, draw_card(card, &mut labels)?)))
}

fn draw_card(card: &Placed<Card>, labels: &mut Labels) -> Result<List<Vector>, TextToVectorError> {
	let mut graphic = List::new();
	let [min, max] = card.body();

	let (card_color, text_color) = if card.look.visible { (Color::BLACK, TEXT) } else { (HIDDEN_CARD.into(), HIDDEN_TEXT) };
	let body = rounded_rect(min, max, [CARD_RADIUS; 4]);
	graphic.push(painted(body, Coverage::new_fill(), card_color.with_alpha(CARD_OPACITY)));

	let (header_tint, rows_tint) = match card.look.selection {
		Selection::None => (0.05, 0.),
		Selection::Inactive => (0.15, 0.1),
		Selection::Active => (0.2, 0.15),
	};
	let header_bottom = if card.rows() == 1 { CARD_RADIUS } else { 0. };
	let header = rounded_rect(min, DVec2::new(max.x, min.y + GRID_SIZE), [CARD_RADIUS, CARD_RADIUS, header_bottom, header_bottom]);
	graphic.push(painted(header, Coverage::new_fill(), Color::WHITE.with_alpha(header_tint)));
	if card.look.selection != Selection::None && card.rows() > 1 {
		let rows = rounded_rect(DVec2::new(min.x, min.y + GRID_SIZE), max, [0., 0., CARD_RADIUS, CARD_RADIUS]);
		graphic.push(painted(rows, Coverage::new_fill(), Color::WHITE.with_alpha(rows_tint)));
	}
	graphic.extend(icon(card.look.icon, min + DVec2::new(CARD_ICON_LEFT, (GRID_SIZE - ICON_SIZE) / 2.), text_color));
	if !card.look.renaming {
		let [name, name_end] = card.name_box();
		graphic.extend(text(&labels.label(&card.look.name, name_end.x - name.x)?.outline, name, text_color));
	}

	let width = max.x - min.x;
	for row in 1..card.rows() as usize {
		let (input, output) = (card.look.secondary_inputs.get(row - 1), card.look.secondary_outputs.get(row - 1));
		let Some(connector) = input.or(output) else { continue };
		let name = labels.label(&connector.name, width - 2. * CARD_ROW_PADDING)?;
		let left = if input.is_some() { CARD_ROW_PADDING } else { width - CARD_ROW_PADDING - name.width };
		graphic.extend(text(&name.outline, min + DVec2::new(left, row as f64 * GRID_SIZE), text_color));
	}

	let border_color = if card.look.previewed { PREVIEWED_BORDER } else { BORDER };
	let gap = |edge: f64, (top_left, _): (DVec2, &Connector)| {
		let center = DVec2::new(edge, top_left.y + CONNECTOR_SIZE / 2.);
		[center - CONNECTOR_GAP / 2., center + CONNECTOR_GAP / 2.]
	};
	let gaps: Vec<[DVec2; 2]> = card.inputs().map(|input| gap(min.x, input)).chain(card.outputs().map(|output| gap(max.x, output))).collect();
	let border = Vector::item_from_bezpath(&border(min, max, CARD_RADIUS, &gaps, card.look.previewed));
	graphic.push(painted(border, Coverage::new_stroke(&Stroke::new(BORDER_WIDTH)), border_color.into()));
	Ok(faded_if(card.look.placing, graphic))
}

#[node_macro::node(transient, memoize)]
fn draw_dots(_: impl Ctx, #[scope(inputs::SETTLED)] rows: Item<Rows>) -> List<Vector> {
	dots(rows.element()).flat_map(|(_, graphic)| graphic).collect()
}

fn dots(rows: &Rows) -> impl Iterator<Item = (NodeId, List<Vector>)> {
	rows.dots.iter().map(|dot| (dot.look.key, draw_dot(dot, [Highlight::None; 2])))
}

#[node_macro::node(transient, memoize)]
fn draw_moving(_: impl Ctx, #[scope(inputs::MOVING)] moving: Item<Rows>, #[scope(inputs::THUMBNAILS)] thumbnails: Item<Thumbnails>) -> Result<List<Vector>, TextToVectorError> {
	let moving = moving.element();
	let keyed = |(key, graphic): (NodeId, List<Vector>)| tagged(graphic, key);
	let mut graphic = List::new();
	for row in layers(moving) {
		graphic.extend(keyed(row?));
	}
	for (key, thumbnail) in layer_thumbnails(thumbnails.element(), moving) {
		graphic.extend(keyed((key, List::new_from_item(thumbnail))));
	}
	for row in cards(moving) {
		graphic.extend(keyed(row?));
	}
	for row in dots(moving) {
		graphic.extend(keyed(row));
	}
	for row in raised(moving) {
		graphic.extend(keyed(row));
	}
	Ok(graphic)
}

#[node_macro::node(transient, memoize)]
fn glide(ctx: impl Ctx + ExtractRealTime, drawing: List<Vector>, #[scope(inputs::GLIDES)] glides: Item<Glides>) -> List<Vector> {
	let (glides, time) = (glides.element(), ctx.try_real_time().unwrap_or_default());
	let offset = |row: Option<Glided>| row.map_or(DVec2::ZERO, |row| glides.offset(row, time));
	let offsets: Vec<DVec2> = drawing.iter_attribute_values_or_default::<Option<Glided>>(ATTR_GLIDED).map(offset).collect();
	let mut glided = drawing;
	glided.remove_attribute(ATTR_GLIDED);
	for (transform, offset) in glided.iter_attribute_values_mut_or_default::<DAffine2>(ATTR_TRANSFORM).zip(offsets) {
		if offset != DVec2::ZERO {
			*transform = DAffine2::from_translation(offset) * *transform;
		}
	}
	glided
}

#[node_macro::node(transient, memoize)]
fn reveal(ctx: impl Ctx + ExtractRealTime, drawing: List<Vector>, #[scope(inputs::REVEAL)] reveal: Item<Option<Animation<f64>>>) -> List<Graphic> {
	let opacity = reveal.element().map_or(1., |reveal| reveal.at(ctx.try_real_time().unwrap_or_default(), Curve::Ease));
	let mut revealed = Item::new_from_element(Graphic::VectorList(drawing));
	revealed.set_attribute(ATTR_OPACITY, opacity);
	List::new_from_item(revealed)
}

fn tagged(mut graphic: List<Vector>, row: impl Into<Glided>) -> List<Vector> {
	graphic.set_attribute_values(ATTR_GLIDED, vec![Some(row.into()); graphic.len()]);
	graphic
}

fn draw_dot(dot: &Placed<Dot>, [highlight, output_highlight]: [Highlight; 2]) -> List<Vector> {
	let [wired, unwired] = data_type_colors(dot.look.data_type);
	let center = dot.center();
	let grown = highlight.is_grown();
	let scale = if grown { HOVERED_CONNECTOR_SCALE } else { 1. };
	let circle = |radius: f64| Vector::item_from_bezpath(&Circle::new((center.x, center.y), radius * scale).to_path(CIRCLE_TOLERANCE));
	let output_shown = output_highlight != Highlight::None;
	let fill = if dot.look.wired && !output_shown { wired } else { unwired };
	let mut graphic = List::new_from_item(painted(circle(DOT_RADIUS), Coverage::new_fill(), fill.into()));
	let resting = [highlight, output_highlight] == [Highlight::None; 2];

	if grown {
		let offset = if dot.look.previewed { DOT_PREVIEWED_RING_OFFSET } else { 0. };
		let ring = circle(DOT_RADIUS + offset + DOT_HOVERED_RING / 2.);
		graphic.push(painted(ring, Coverage::new_stroke(&Stroke::new(DOT_HOVERED_RING * scale)), unwired.into()));
	} else if resting && dot.look.previewed {
		let radius = DOT_RADIUS + DOT_PREVIEWED_RING_OFFSET + BORDER_WIDTH;
		let ring = Vector::item_from_bezpath(&border(center - radius, center + radius, radius, &[], true));
		graphic.push(painted(ring, Coverage::new_stroke(&Stroke::new(BORDER_WIDTH)), wired.into()));
	} else if resting && dot.look.selected {
		let ring = circle(DOT_RADIUS + DOT_SELECTED_RING / 2.);
		graphic.push(painted(ring, Coverage::new_stroke(&Stroke::new(DOT_SELECTED_RING)), Color::WHITE.with_alpha(SELECTED_DOT_RING_OPACITY)));
	}

	if output_shown {
		let grown = if output_highlight.is_grown() { 1. } else { 0. };
		graphic.extend(drawn_connector(&CONNECTOR_OUTLINE, center + DOT_OUTPUT_ARROW, dot.look.data_type, true, output_highlight, grown));
	}
	graphic
}

#[node_macro::node(transient, memoize)]
fn draw_errors(
	_: impl Ctx,
	#[scope(inputs::ERRORS)] errors: Item<ReplicatedMap<ErrorBadge>>,
	#[scope(inputs::MOVING)] moving: Item<Rows>,
	#[scope(inputs::SETTLED)] settled: Item<Rows>,
) -> Result<List<Vector>, TextToVectorError> {
	let rows = [moving.element(), settled.element()];
	badges_with_anchors(errors.element().iter(), rows)
		.map(|(error, anchor)| draw_error(error, anchor, false).map(|badge| badge.with_attribute(ATTR_GLIDED, Some(Glided::from(error.key)))))
		.collect()
}

fn badges_with_anchors<'a>(errors: impl Iterator<Item = &'a ErrorBadge>, rows: [&'a Rows; 2]) -> impl Iterator<Item = (&'a ErrorBadge, DVec2)> {
	errors.filter_map(move |error| Some((error, node_geometry(&rows, &error.key)?.error_badge_anchor())))
}

fn draw_error(error: &ErrorBadge, anchor: DVec2, hovered: bool) -> Result<Item<Vector>, TextToVectorError> {
	let text_size = error_text_size(&error.text);
	let [min, max] = error_badge::body(anchor, text_size);
	let mut badge = List::new_from_item(painted(rounded_rect(min, max, [ERROR_RADIUS; 4]), Coverage::new_fill(), ERROR_RED.into()));
	let corners = error_badge::tail(anchor);
	let mut tail = BezPath::new();
	tail.move_to((corners[0].x, corners[0].y));
	for corner in &corners[1..] {
		tail.line_to((corner.x, corner.y));
	}
	tail.close_path();
	badge.push(painted(Vector::item_from_bezpath(&tail), Coverage::new_fill(), ERROR_RED.into()));

	let outline = paragraph_outline(&error.text, ERROR_LINE_HEIGHT, ERROR_MAX_WIDTH)?;
	badge.extend(text(&outline, error_badge::text_top_left(anchor, text_size), ERROR_TEXT));

	let mut grouped = rounded_rect(min, corners.into_iter().fold(max, DVec2::max), [0.; 4]);
	stamp_coverage(&mut grouped, Coverage::new_fill(), Graphic::VectorList(badge), CoverPlacement::Above);
	if !hovered {
		grouped.set_attribute(ATTR_OPACITY, ERROR_OPACITY);
	}
	Ok(grouped)
}

#[node_macro::node(transient, memoize)]
fn draw_network_connectors(_: impl Ctx, #[scope(inputs::NETWORK_CONNECTORS)] network_connectors: Item<ReplicatedMap<NetworkConnector>>) -> Result<List<Vector>, TextToVectorError> {
	let mut labels = Labels::default();
	let mut graphic = List::new();
	for row in network_connectors.element() {
		graphic.extend(tagged(draw_network_connector(row, &mut labels)?, row.key));
	}
	Ok(graphic)
}

fn draw_network_connector(row: &NetworkConnector, labels: &mut Labels) -> Result<List<Vector>, TextToVectorError> {
	let mut graphic = row_connector(row, Highlight::None, 0.);
	let Some(entry) = &row.connector else { return Ok(graphic) };
	let name = labels.label(&entry.name, f64::INFINITY)?;
	if !row.renaming {
		let [top_left, _] = row.name_box(name.width);
		graphic.extend(text(&name.outline, top_left, TEXT));
	}
	if row.editable && row.key.index() < 2 {
		let [min, max] = row.separator(name.width);
		graphic.push(painted(rounded_rect(min, max, [0.; 4]), Coverage::new_fill(), SEPARATOR.into()));
	}
	Ok(graphic)
}

fn row_connector(row: &NetworkConnector, highlight: Highlight, grown: f64) -> List<Vector> {
	match &row.connector {
		Some(entry) => connector(&CONNECTOR_OUTLINE, row.connector_top_left(), entry, highlight, grown),
		None => drawn_connector(&CONNECTOR_OUTLINE, row.connector_top_left(), DataType::General, false, highlight, grown),
	}
}

#[node_macro::node(transient, memoize)]
fn draw_highlights(
	_: impl Ctx,
	#[scope(inputs::HIGHLIGHTS)] highlights: Item<Highlights>,
	#[scope(inputs::MOVING)] moving: Item<Rows>,
	#[scope(inputs::SETTLED)] settled: Item<Rows>,
	#[scope(inputs::NETWORK_CONNECTORS)] network_connectors: Item<ReplicatedMap<NetworkConnector>>,
	#[scope(inputs::ERRORS)] errors: Item<ReplicatedMap<ErrorBadge>>,
) -> Result<List<Vector>, TextToVectorError> {
	let highlights = highlights.element();
	let rows = [moving.element(), settled.element()];
	let mut graphic = List::new();
	for dot in rows.iter().flat_map(|rows| &rows.dots) {
		let looks = highlights.dot(dot.look.key);
		if looks != [Highlight::None; 2] {
			graphic.extend(tagged(draw_dot(dot, looks), dot.look.key));
		}
	}
	let connectors: BTreeSet<ConnectorKey> = highlights.connectors().filter(|key| !highlights.grows.contains_key(key)).collect();
	for key in connectors {
		let highlight = highlights.connector(key);
		if highlight == Highlight::None {
			continue;
		}
		let grown = if highlight.is_grown() { 1. } else { 0. };
		if let Some(drawn) = highlighted_connector(key, highlight, grown, rows, network_connectors.element()) {
			graphic.extend(tagged(drawn, key));
		}
	}
	for layer in rows.iter().flat_map(|rows| &rows.layers) {
		let key = layer.look.key;
		match highlights.layer_button(key) {
			Some(LayerButton::Grip) => graphic.extend(tagged(grip(layer, true), key)),
			Some(hovered) if !layer.look.read_only => {
				for (_, place, icons) in layer_buttons(layer).filter(|(button, ..)| *button == hovered) {
					graphic.extend(tagged(layer_button(layer, place, icons, true, highlights.clicked), key));
				}
			}
			_ => {}
		}
	}
	let hovered = errors.element().iter().filter(|error| highlights.badge_hovered(error.key));
	for (error, anchor) in badges_with_anchors(hovered, rows) {
		graphic.push(draw_error(error, anchor, true)?.with_attribute(ATTR_GLIDED, Some(Glided::from(error.key))));
	}
	Ok(graphic)
}

#[node_macro::node(transient, memoize)]
fn draw_grows(
	ctx: impl Ctx + ExtractRealTime,
	#[scope(inputs::HIGHLIGHTS)] highlights: Item<Highlights>,
	#[scope(inputs::MOVING)] moving: Item<Rows>,
	#[scope(inputs::SETTLED)] settled: Item<Rows>,
	#[scope(inputs::NETWORK_CONNECTORS)] network_connectors: Item<ReplicatedMap<NetworkConnector>>,
) -> List<Vector> {
	let (highlights, time) = (highlights.element(), ctx.try_real_time().unwrap_or_default());
	let rows = [moving.element(), settled.element()];
	let mut graphic = List::new();
	for &key in highlights.grows.keys() {
		let (highlight, grown) = (highlights.connector(key), highlights.grown(key, time));
		if highlight == Highlight::None && grown == 0. {
			continue;
		}
		if let Some(drawn) = highlighted_connector(key, highlight, grown, rows, network_connectors.element()) {
			graphic.extend(tagged(drawn, key));
		}
	}
	graphic
}

fn highlighted_connector(key: ConnectorKey, highlight: Highlight, grown: f64, rows: [&Rows; 2], network_connectors: &ReplicatedMap<NetworkConnector>) -> Option<List<Vector>> {
	let card = |node| rows.into_iter().find_map(|rows| rows.cards.get(&node));
	let layer = |node| rows.into_iter().find_map(|rows| rows.layers.get(&node));
	let indexed = |index: usize| move |found: &&Connector| found.index as usize == index;
	let on_card = |(top_left, found): (DVec2, &Connector)| connector(&CONNECTOR_OUTLINE, top_left, found, highlight, grown);
	match key {
		ConnectorKey::Input(InputKey::Node { node, index }) => {
			if let Some(card) = card(node) {
				return card.inputs().find(|(_, input)| indexed(index)(input)).map(on_card);
			}
			let layer = layer(node)?;
			if let Some(input) = layer.look.primary_input.as_ref().filter(indexed(index)) {
				return Some(stack_input(layer, input, highlight, grown));
			}
			let input = layer.look.secondary_input.as_ref().filter(indexed(index))?;
			Some(connector(&CONNECTOR_OUTLINE, layer.secondary_input_connector(), input, highlight, grown))
		}
		ConnectorKey::Output(OutputKey::Node { node, index }) => {
			if let Some(card) = card(node) {
				return card.outputs().find(|(_, output)| indexed(index)(output)).map(on_card);
			}
			let layer = layer(node)?;
			layer.look.primary_output.as_ref().filter(indexed(index)).map(|output| stack_output(layer, output, highlight, grown))
		}
		ConnectorKey::Input(InputKey::Export(index)) => Some(row_connector(network_connectors.get(&NetworkConnectorKey::Export(index))?, highlight, grown)),
		ConnectorKey::Output(OutputKey::Import(index)) => Some(row_connector(network_connectors.get(&NetworkConnectorKey::Import(index))?, highlight, grown)),
	}
}

#[node_macro::node(transient)]
fn draw_reorder_bar(_: impl Ctx, #[scope(inputs::REORDER_BAR)] reorder_bar: Item<Option<(NetworkConnectorKind, DVec2)>>) -> List<Vector> {
	let Some((kind, anchor)) = reorder_bar.into_element() else { return List::new() };
	let [min, max] = network_connector::reorder_bar(kind, anchor);
	List::new_from_item(painted(rounded_rect(min, max, [0.; 4]), Coverage::new_fill(), Color::WHITE))
}

#[node_macro::node(transient)]
fn draw_box_selection(ctx: impl Ctx + ExtractFootprint + ExtractVarArgs, #[scope(inputs::BOX_SELECTION)] box_selection: Item<Option<[DVec2; 2]>>) -> List<Vector> {
	let Some([start, end]) = box_selection.into_element() else { return List::new() };
	let min = start.min(end);
	let max = min + (end - start).abs() + 2. * BORDER_WIDTH;
	let fill = painted(rounded_rect(min, max, [0.; 4]), Coverage::new_fill(), Color::from(BOX_SELECTION).with_alpha(BOX_SELECTION_FILL_OPACITY));
	let [inner_min, inner_max] = [min + BORDER_WIDTH / 2., max - BORDER_WIDTH / 2.];
	let outline = Rect::new(inner_min.x, inner_min.y, inner_max.x, inner_max.y).to_path(0.);
	let border = painted(Vector::item_from_bezpath(&outline), Coverage::new_stroke(&Stroke::new(BORDER_WIDTH)), BOX_SELECTION.into());
	let (view, _) = view_and_device_scale(&ctx);
	let mut selection = List::from_iter([fill, border]);
	selection.left_apply_transform(&view.inverse());
	selection
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::geometry::NodeShape;
	use crate::metrics::CARD_GRID_WIDTH;
	use crate::replicated_map::Keyed;
	use glam::{IVec2, UVec2};

	const READER: NodeId = NodeId(3);

	fn map<T: Keyed + PartialEq>(items: impl IntoIterator<Item = T>) -> ReplicatedMap<T> {
		let mut edit = ReplicatedMap::default().edit();
		edit.replace_all(items);
		edit.finish().0
	}

	fn card(key: NodeId, cell: IVec2) -> Placed<Card> {
		let shape = NodeShape {
			size: UVec2::new(CARD_GRID_WIDTH, 2),
			exposed_inputs: [0].into(),
			outputs: 1,
			..Default::default()
		};
		let look = Card {
			key,
			shape,
			name: String::new(),
			renaming: false,
			icon: "",
			primary_input: None,
			primary_output: None,
			secondary_inputs: Vec::new(),
			secondary_outputs: Vec::new(),
			selection: Selection::None,
			visible: true,
			previewed: false,
			placing: false,
		};
		Placed { cell, look }
	}

	fn wire(from: NodeId, item: usize) -> Wire {
		let to = InputKey::Node { node: READER, index: 0 };
		Wire {
			key: WireKey::Input { input: to, item },
			from: OutputKey::Node { node: from, index: 0 },
			to,
			data_type: DataType::General,
			list: false,
			insertion_target: false,
		}
	}

	fn two_wires_into_one_input() -> Rows {
		Rows {
			cards: map([card(NodeId(1), IVec2::new(0, 0)), card(NodeId(2), IVec2::new(0, 4)), card(READER, IVec2::new(10, 2))]),
			wires: map([wire(NodeId(1), 0), wire(NodeId(2), 1)]),
			..Default::default()
		}
	}

	#[test]
	fn wires_into_one_input_end_on_its_port() {
		let rows = two_wires_into_one_input();
		let port = node_geometry(&[&rows], &READER).and_then(|reader| reader.input_end(0));

		let ends: Vec<Option<WireEnd>> = wires_with_ends(&rows.wires, &[&rows], &ReplicatedMap::default()).map(|(_, [_, to])| Some(to)).collect();

		assert_eq!(ends, [port, port]);
	}

	#[test]
	fn wires_into_one_input_are_each_routed() {
		let rows = two_wires_into_one_input();

		assert_eq!(settled_wires(&rows, WireStyle::Direct, false).len(), 2);
	}
}
