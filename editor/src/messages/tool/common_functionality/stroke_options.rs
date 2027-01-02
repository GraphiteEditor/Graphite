use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::color_selector::{DrawingToolState, apply_line_weight, has_paintable_selection};
use crate::messages::tool::common_functionality::graph_modification_utils;
use graph_craft::document::value::TaggedValue;
use graphene_std::choice_type::ChoiceTypeStatic;
use graphene_std::core_types::misc::parse_f64;
use graphene_std::vector::style::{PaintOrder, StrokeAlign, StrokeCap, StrokeJoin};

/// All non-color stroke-related options surfaced in the control bar popover.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum StrokeOptionsUpdate {
	LineWeight(f64),
	Align(StrokeAlign),
	Cap(StrokeCap),
	Join(StrokeJoin),
	MiterLimit(f64),
	PaintOrder(PaintOrder),
	DashLengths(Vec<f64>),
	DashOffset(f64),
}

/// Builds the control-bar popover button that opens the stroke options panel (weight, align, caps, joins, miter limit, paint order, dash).
/// `to_message` adapts a [`StrokeOptionsUpdate`] into the calling tool's `UpdateOptions` message.
pub fn create_stroke_options_popover_widget<F>(drawing: &DrawingToolState, disabled: bool, to_message: F) -> WidgetInstance
where
	F: Fn(StrokeOptionsUpdate) -> Message + 'static + Send + Sync + Clone,
{
	PopoverButton::new()
		.popover_layout(Layout(build_popover_rows(drawing, to_message)))
		.disabled(disabled)
		.tooltip_label("Stroke Options")
		.tooltip_description("Weight, dashes, paint order, alignment, caps, and joins of the stroke. Edits apply to the selected layers, or with nothing selected, to new shapes.")
		.widget_instance()
}

/// Dispatches a [`StrokeOptionsUpdate`] to the matching apply helper and updates `drawing` in lockstep.
pub fn apply_stroke_option(drawing: &mut DrawingToolState, update: StrokeOptionsUpdate, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	match update {
		StrokeOptionsUpdate::LineWeight(weight) => apply_line_weight(drawing, weight, document, responses),
		StrokeOptionsUpdate::Align(align) => apply_stroke_align(drawing, align, document, responses),
		StrokeOptionsUpdate::Cap(cap) => apply_stroke_cap(drawing, cap, document, responses),
		StrokeOptionsUpdate::Join(join) => apply_stroke_join(drawing, join, document, responses),
		StrokeOptionsUpdate::MiterLimit(limit) => apply_miter_limit(drawing, limit, document, responses),
		StrokeOptionsUpdate::PaintOrder(order) => apply_paint_order(drawing, order, document, responses),
		StrokeOptionsUpdate::DashLengths(lengths) => apply_dash_lengths(drawing, lengths, document, responses),
		StrokeOptionsUpdate::DashOffset(offset) => apply_dash_offset(drawing, offset, document, responses),
	}

	// With nothing selected, the popover sets the defaults that new shapes get and deselecting returns to
	if !has_paintable_selection(document) {
		drawing.store_stroke_defaults();
	}
}

fn build_popover_rows<F>(drawing: &DrawingToolState, to_message: F) -> Vec<LayoutGroup>
where
	F: Fn(StrokeOptionsUpdate) -> Message + 'static + Send + Sync + Clone,
{
	// Miter limit only matters when the join is `Miter`; mixed (`None`) keeps the row visible so the user can still edit the value.
	let show_miter_limit = drawing.stroke_join != Some(StrokeJoin::Bevel) && drawing.stroke_join != Some(StrokeJoin::Round);
	// Mixed dash patterns (`None`) keep the offset row visible so the user can still edit the offset when at least some selected layers have dashes.
	let has_dash = drawing.dash_lengths.as_deref().is_none_or(|lengths| !lengths.is_empty());

	let mut rows = vec![
		LayoutGroup::row(vec![TextLabel::new("Stroke").bold(true).widget_instance()]),
		LayoutGroup::row(weight_row(drawing.line_weight, to_message.clone())),
		LayoutGroup::row(dash_lengths_row(drawing.dash_lengths.as_deref(), to_message.clone())),
	];
	if has_dash {
		rows.push(LayoutGroup::row(dash_offset_row(drawing.dash_offset, to_message.clone())));
	}
	// An inapplicable order (no Fill/Stroke pair to reorder) grays out and highlights no entry, since the synced value is only a fallback
	let paint_order = drawing.paint_order.filter(|_| drawing.paint_order_applicable);
	let order_description = "Whether the stroke draws on top of the fill or behind it, where the fill covers the part inside the shape.";
	rows.push(LayoutGroup::row(enum_radio_row::<PaintOrder, _>(
		"Order",
		order_description,
		paint_order,
		!drawing.paint_order_applicable,
		{
			let to_message = to_message.clone();
			move |value| to_message(StrokeOptionsUpdate::PaintOrder(value))
		},
	)));
	let align_description = "Whether the stroke straddles the path, or on closed shapes, sits entirely inside or outside it.";
	rows.push(LayoutGroup::row(enum_radio_row::<StrokeAlign, _>("Align", align_description, drawing.stroke_align, false, {
		let to_message = to_message.clone();
		move |value| to_message(StrokeOptionsUpdate::Align(value))
	})));
	let cap_description = "The shape of the stroke at the open ends of paths.";
	rows.push(LayoutGroup::row(enum_radio_row::<StrokeCap, _>("Cap", cap_description, drawing.stroke_cap, false, {
		let to_message = to_message.clone();
		move |value| to_message(StrokeOptionsUpdate::Cap(value))
	})));
	let join_description = "The shape of the stroke where the path bends at sharp corners.";
	rows.push(LayoutGroup::row(enum_radio_row::<StrokeJoin, _>("Join", join_description, drawing.stroke_join, false, {
		let to_message = to_message.clone();
		move |value| to_message(StrokeOptionsUpdate::Join(value))
	})));
	if show_miter_limit {
		rows.push(LayoutGroup::row(miter_limit_row(drawing.miter_limit, to_message)));
	}
	rows
}

fn weight_row<F>(weight: Option<f64>, to_message: F) -> Vec<WidgetInstance>
where
	F: Fn(StrokeOptionsUpdate) -> Message + 'static + Send + Sync,
{
	let weight_description = "How thick the stroke is, measured across the path.";
	vec![
		TextLabel::new("Weight")
			.table_align(true)
			.tooltip_label("Stroke Weight")
			.tooltip_description(weight_description)
			.widget_instance(),
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		NumberInput::new(weight)
			.unit(" px")
			.tooltip_label("Stroke Weight")
			.tooltip_description(weight_description)
			.min(0.)
			.max((1_u64 << f64::MANTISSA_DIGITS) as f64)
			.on_update(move |number: &NumberInput| number.value.map_or(Message::NoOp, |value| to_message(StrokeOptionsUpdate::LineWeight(value))))
			.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
			.widget_instance(),
	]
}

fn miter_limit_row<F>(limit: Option<f64>, to_message: F) -> Vec<WidgetInstance>
where
	F: Fn(StrokeOptionsUpdate) -> Message + 'static + Send + Sync,
{
	let limit_description = "How pointy a Miter join may get, as a ratio of the corner's length to the stroke weight, before it's cut off flat like a Bevel join.";
	vec![
		TextLabel::new("Limit")
			.table_align(true)
			.tooltip_label("Miter Limit")
			.tooltip_description(limit_description)
			.widget_instance(),
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		NumberInput::new(limit)
			.min(0.)
			.tooltip_label("Miter Limit")
			.tooltip_description(limit_description)
			.on_update(move |number: &NumberInput| number.value.map_or(Message::NoOp, |value| to_message(StrokeOptionsUpdate::MiterLimit(value))))
			.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
			.widget_instance(),
	]
}

fn enum_radio_row<E, F>(label_text: &str, description: &str, current: Option<E>, disabled: bool, to_message: F) -> Vec<WidgetInstance>
where
	E: ChoiceTypeStatic + 'static,
	F: Fn(E) -> Message + 'static + Send + Sync + Clone,
{
	let entries = RadioEntryData::list_from_choice_type(to_message)
		.into_iter()
		.map(|entry| entry.on_commit(|_| DocumentMessage::StartWidgetTransaction.into()))
		.collect();
	vec![
		TextLabel::new(label_text)
			.table_align(true)
			.tooltip_label(label_text)
			.tooltip_description(description)
			.widget_instance(),
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		RadioInput::new(entries).selected_index(current.map(|c| c.as_u32())).disabled(disabled).widget_instance(),
	]
}

fn dash_lengths_row<F>(current: Option<&[f64]>, to_message: F) -> Vec<WidgetInstance>
where
	F: Fn(StrokeOptionsUpdate) -> Message + 'static + Send + Sync,
{
	let text = current
		.map(|values| values.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(", "))
		.unwrap_or_else(|| "-".to_string());
	let dash_description = "Comma-separated dash and gap lengths. An odd count repeats with the dash and gap roles swapped, and leaving it empty draws a solid stroke.";
	vec![
		TextLabel::new("Dash")
			.table_align(true)
			.tooltip_label("Dash Pattern")
			.tooltip_description(dash_description)
			.widget_instance(),
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		TextInput::new(text)
			.centered(true)
			.tooltip_label("Dash Pattern")
			.tooltip_description(dash_description)
			.on_update(move |input: &TextInput| {
				let parsed = input.value.split(&[',', ' ']).filter(|piece| !piece.is_empty()).map(parse_f64).collect::<Option<Vec<_>>>();
				parsed.map_or(Message::NoOp, |lengths| to_message(StrokeOptionsUpdate::DashLengths(lengths)))
			})
			.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
			.widget_instance(),
	]
}

fn dash_offset_row<F>(offset: Option<f64>, to_message: F) -> Vec<WidgetInstance>
where
	F: Fn(StrokeOptionsUpdate) -> Message + 'static + Send + Sync,
{
	let offset_description = "How far into the dash pattern the stroke starts, which slides the dashes along the path.";
	vec![
		TextLabel::new("Offset")
			.table_align(true)
			.tooltip_label("Dash Offset")
			.tooltip_description(offset_description)
			.widget_instance(),
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		NumberInput::new(offset)
			.unit(" px")
			.tooltip_label("Dash Offset")
			.tooltip_description(offset_description)
			.on_update(move |number: &NumberInput| number.value.map_or(Message::NoOp, |value| to_message(StrokeOptionsUpdate::DashOffset(value))))
			.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
			.widget_instance(),
	]
}

// =============
// APPLY HELPERS
// =============

pub fn apply_stroke_align(drawing: &mut DrawingToolState, align: StrokeAlign, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	drawing.stroke_align = Some(align);
	graph_modification_utils::set_parameter_for_selected_layers(document, graphene_std::vector::stroke::AlignInput, TaggedValue::StrokeAlign(align), responses);
}

pub fn apply_stroke_cap(drawing: &mut DrawingToolState, cap: StrokeCap, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	drawing.stroke_cap = Some(cap);
	graph_modification_utils::set_parameter_for_selected_layers(document, graphene_std::vector::stroke::CapInput, TaggedValue::StrokeCap(cap), responses);
}

pub fn apply_stroke_join(drawing: &mut DrawingToolState, join: StrokeJoin, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	drawing.stroke_join = Some(join);
	graph_modification_utils::set_parameter_for_selected_layers(document, graphene_std::vector::stroke::JoinInput, TaggedValue::StrokeJoin(join), responses);
}

pub fn apply_miter_limit(drawing: &mut DrawingToolState, limit: f64, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	drawing.miter_limit = Some(limit);
	graph_modification_utils::set_parameter_for_selected_layers(document, graphene_std::vector::stroke::MiterLimitInput, TaggedValue::Number(limit), responses);
}

pub fn apply_paint_order(drawing: &mut DrawingToolState, order: PaintOrder, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	drawing.paint_order = Some(order);
	// A mixed selection only grays the radio out when no layer can take the swap, so skip the ones that can't
	for layer in graph_modification_utils::paintable_selected_layers(document) {
		if graph_modification_utils::stroke_paint_order_applicable(layer, &document.network_interface) {
			responses.add(GraphOperationMessage::StrokeOrderSet { layer, paint_order: order });
		}
	}
}

pub fn apply_dash_lengths(drawing: &mut DrawingToolState, lengths: Vec<f64>, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	drawing.dash_lengths = Some(lengths.clone());
	graph_modification_utils::set_parameter_for_selected_layers(document, graphene_std::vector::stroke::DashPatternInput, TaggedValue::DashPattern(lengths), responses);
}

pub fn apply_dash_offset(drawing: &mut DrawingToolState, offset: f64, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	drawing.dash_offset = Some(offset);
	graph_modification_utils::set_parameter_for_selected_layers(document, graphene_std::vector::stroke::DashOffsetInput, TaggedValue::Number(offset), responses);
}
