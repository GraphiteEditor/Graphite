use super::tool_prelude::*;
use crate::consts::{BOUNDS_SELECT_THRESHOLD, COLOR_OVERLAY_WHITE, DRAG_THRESHOLD, SNAP_POINT_TOLERANCE};
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::tool::common_functionality::auto_panning::AutoPanning;
use crate::messages::tool::common_functionality::color_selector::{
	DrawingToolState, apply_fill_color_pick, apply_fill_enabled, apply_stroke_color_pick, apply_stroke_enabled, apply_working_colors, has_paintable_selection, reset_colors_on_deactivation,
	swap_fill_and_stroke, sync_color_options, sync_drawing_state,
};
use crate::messages::tool::common_functionality::gizmos::gizmo_manager::GizmoManager;
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::resize::Resize;
use crate::messages::tool::common_functionality::shapes::arc_shape::Arc;
use crate::messages::tool::common_functionality::shapes::arrow_shape::Arrow;
use crate::messages::tool::common_functionality::shapes::circle_shape::{Circle, clicks_same_point};
use crate::messages::tool::common_functionality::shapes::grid_shape::Grid;
use crate::messages::tool::common_functionality::shapes::heart_shape::Heart;
use crate::messages::tool::common_functionality::shapes::line_shape::LineToolData;
use crate::messages::tool::common_functionality::shapes::polygon_shape::Polygon;
use crate::messages::tool::common_functionality::shapes::shape_utility::{ShapeToolModifierKey, ShapeType, anchor_overlays, clicked_on_shape_endpoints, transform_cage_overlays};
use crate::messages::tool::common_functionality::shapes::spiral_shape::Spiral;
use crate::messages::tool::common_functionality::shapes::star_shape::Star;
use crate::messages::tool::common_functionality::shapes::{Ellipse, Line, Rectangle};
use crate::messages::tool::common_functionality::snap_session::{Drawn, Moving, PointOptions, SnapSession, SnapView, snapping_hints};
use crate::messages::tool::common_functionality::stroke_options::{StrokeOptionsUpdate, apply_stroke_option, create_stroke_options_popover_widget};
use crate::messages::tool::common_functionality::transformation_cage::{BoundingBoxManager, EdgeBool};
use crate::messages::tool::common_functionality::utility_functions::{closest_point, resize_bounds, rotate_bounds, skew_bounds, transforming_transform_cage};
use crate::messages::tool::utility_types::DocumentToolData;
use graph_craft::document::NodeId;
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::algorithms::shapes::HEART_SIZE;
use graphene_std::vector::misc::{ArcType, GridType, SpiralType};
use graphene_std::vector::style::FillChoice;
use graphene_std::{Color, ParameterRef};
use std::vec;

#[derive(Default, ExtractField)]
pub struct ShapeTool {
	fsm_state: ShapeToolFsmState,
	tool_data: ShapeToolData,
	options: ShapeToolOptions,
}

pub struct ShapeToolOptions {
	drawing: DrawingToolState,
	/// Per-shape-mode default for whether the fill checkbox is ticked when no layer is selected. Initialized from
	/// [`ShapeType::defaults_to_fill`] and updated when the user toggles the fill checkbox while nothing is selected,
	/// so the preference for each mode persists across mode switches and selection changes.
	shape_fill_defaults: std::collections::HashMap<ShapeType, bool>,
	/// Per-shape-mode default for whether the stroke checkbox is ticked when no layer is selected.
	/// Initialized to `true` for every mode and updated when the user toggles the stroke checkbox while nothing is selected.
	shape_stroke_defaults: std::collections::HashMap<ShapeType, bool>,
	/// Per-shape-mode value of the fill/stroke swap flag (mirrors `drawing.colors_swapped` for the current shape mode).
	/// Updated whenever the user toggles swap; read back when changing shape modes so each alias remembers its own routing.
	shape_colors_swapped: std::collections::HashMap<ShapeType, bool>,
	vertices: u32,
	shape_type: ShapeType,
	arc_type: ArcType,
	grid_type: GridType,
	spiral_type: SpiralType,
	turns: f64,
	arrow_shaft_width: f64,
	arrow_head_width: f64,
	arrow_head_length: f64,
}

impl Default for ShapeToolOptions {
	fn default() -> Self {
		let shape_fill_defaults = ShapeType::ALL.iter().map(|&shape| (shape, shape.defaults_to_fill())).collect();
		let shape_stroke_defaults = ShapeType::ALL.iter().map(|&shape| (shape, true)).collect();
		let shape_colors_swapped = ShapeType::ALL.iter().map(|&shape| (shape, false)).collect();

		Self {
			drawing: DrawingToolState::new(true),
			shape_fill_defaults,
			shape_stroke_defaults,
			shape_colors_swapped,
			vertices: 5,
			shape_type: ShapeType::Polygon,
			arc_type: ArcType::Open,
			spiral_type: SpiralType::Archimedean,
			turns: 5.,
			grid_type: GridType::Rectangular,
			arrow_shaft_width: 14.,
			arrow_head_width: 32.,
			arrow_head_length: 28.,
		}
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ShapeOptionsUpdate {
	FillColor(FillChoice),
	FillEnabled(bool),
	StrokeOption(StrokeOptionsUpdate),
	StrokeColor(Option<Color>),
	StrokeEnabled(bool),
	SwapFillAndStroke,
	WorkingColorsChanged,
	Vertices(u32),
	ShapeType(ShapeType),
	ArcType(ArcType),
	SpiralType(SpiralType),
	Turns(f64),
	GridType(GridType),
	ArrowShaftWidth(f64),
	ArrowHeadWidth(f64),
	ArrowHeadLength(f64),
}

#[impl_message(Message, ToolMessage, Shape)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ShapeToolMessage {
	// Standard messages
	Overlays { context: OverlayContext },
	Abort,
	SelectionChanged,
	SwitchedToAnotherTool,
	WorkingColorChanged,

	// Tool-specific messages
	DragStart,
	DragStop,
	StartPlacing,
	HideShapeTypeWidget { hide: bool },
	PointerMove { modifier: ShapeToolModifierKey },
	PointerOutsideViewport { modifier: ShapeToolModifierKey },
	UpdateOptions { options: ShapeOptionsUpdate },
	SetShape { shape: ShapeType },
	SyncShapeWithOptions,

	IncreaseSides,
	DecreaseSides,

	NudgeSelectedLayers { delta_x: f64, delta_y: f64, resize: Key, resize_opposite: Key },
}

fn create_sides_widget(vertices: u32) -> WidgetInstance {
	NumberInput::new(Some(vertices as f64))
		.label("Sides")
		.tooltip_label("Sides")
		.tooltip_description("How many corners a polygon has, or how many points a star has. Also changes selected shapes of the same kind, and the [ and ] keys step it.")
		.int()
		.min(3.)
		.max(1000.)
		.mode(NumberInputMode::Increment)
		.on_update(|number_input: &NumberInput| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::Vertices(number_input.value.unwrap() as u32),
			}
			.into()
		})
		.on_commit(|_| DocumentMessage::StartTransaction.into())
		.widget_instance()
}

fn create_turns_widget(turns: f64) -> WidgetInstance {
	NumberInput::new(Some(turns))
		.label("Turns")
		.tooltip_label("Turns")
		.tooltip_description("How many times the spiral winds around between its inner and outer radius. Also changes the selected spirals, and the [ and ] keys step it.")
		.min(0.5)
		.mode(NumberInputMode::Increment)
		.on_update(|number_input: &NumberInput| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::Turns(number_input.value.unwrap()),
			}
			.into()
		})
		.on_commit(|_| DocumentMessage::StartTransaction.into())
		.widget_instance()
}

fn create_shape_option_widget(shape_type: ShapeType) -> WidgetInstance {
	let entries = vec![vec![
		MenuListEntry::new("Polygon").label("Polygon").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(ShapeType::Polygon),
			}
			.into()
		}),
		MenuListEntry::new("Star").label("Star").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(ShapeType::Star),
			}
			.into()
		}),
		MenuListEntry::new("Heart").label("Heart").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(ShapeType::Heart),
			}
			.into()
		}),
		MenuListEntry::new("Circle").label("Circle").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(ShapeType::Circle),
			}
			.into()
		}),
		MenuListEntry::new("Arc").label("Arc").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(ShapeType::Arc),
			}
			.into()
		}),
		MenuListEntry::new("Spiral").label("Spiral").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(ShapeType::Spiral),
			}
			.into()
		}),
		MenuListEntry::new("Grid").label("Grid").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(ShapeType::Grid),
			}
			.into()
		}),
		MenuListEntry::new("Arrow").label("Arrow").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(ShapeType::Arrow),
			}
			.into()
		}),
	]];
	DropdownInput::new(entries)
		.selected_index(Some(shape_type as u32))
		.tooltip_label("Shape")
		.tooltip_description("The kind of shape that dragging in the canvas draws. Changing it leaves existing shapes as they are.")
		.widget_instance()
}

fn create_arc_type_widget(arc_type: ArcType) -> WidgetInstance {
	let entries = RadioEntryData::list_from_choice_type(|arc_type| {
		ShapeToolMessage::UpdateOptions {
			options: ShapeOptionsUpdate::ArcType(arc_type),
		}
		.into()
	});
	RadioInput::new(entries).selected_index(Some(arc_type as u32)).widget_instance()
}

fn create_arrow_shaft_width_widget(shaft_width: f64) -> WidgetInstance {
	NumberInput::new(Some(shaft_width))
		.unit(" px")
		.label("Shaft")
		.tooltip_label("Shaft Width")
		.tooltip_description("How thick the body of the arrow is. Also changes the selected arrows.")
		.min(0.1)
		.max(1000.)
		.on_update(|number_input: &NumberInput| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ArrowShaftWidth(number_input.value.unwrap()),
			}
			.into()
		})
		.on_commit(|_| DocumentMessage::StartTransaction.into())
		.widget_instance()
}

fn create_arrow_head_width_widget(head_width: f64) -> WidgetInstance {
	NumberInput::new(Some(head_width))
		.unit(" px")
		.label("Head W")
		.tooltip_label("Head Width")
		.tooltip_description("How wide the arrowhead is across its base. When narrower than the shaft, it pinches inward instead of flaring out. Also changes the selected arrows.")
		.min(0.1)
		.max(1000.)
		.on_update(|number_input: &NumberInput| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ArrowHeadWidth(number_input.value.unwrap()),
			}
			.into()
		})
		.on_commit(|_| DocumentMessage::StartTransaction.into())
		.widget_instance()
}

fn create_arrow_head_length_widget(head_length: f64) -> WidgetInstance {
	NumberInput::new(Some(head_length))
		.unit(" px")
		.label("Head L")
		.tooltip_label("Head Length")
		.tooltip_description("How far the arrowhead reaches back from the tip. Also changes the selected arrows.")
		.min(0.1)
		.max(1000.)
		.on_update(|number_input: &NumberInput| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ArrowHeadLength(number_input.value.unwrap()),
			}
			.into()
		})
		.on_commit(|_| DocumentMessage::StartTransaction.into())
		.widget_instance()
}

fn create_spiral_type_widget(spiral_type: SpiralType) -> WidgetInstance {
	let entries = vec![vec![
		MenuListEntry::new("Archimedean").label("Archimedean").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::SpiralType(SpiralType::Archimedean),
			}
			.into()
		}),
		MenuListEntry::new("Logarithmic").label("Logarithmic").on_commit(move |_| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::SpiralType(SpiralType::Logarithmic),
			}
			.into()
		}),
	]];
	DropdownInput::new(entries)
		.selected_index(Some(spiral_type as u32))
		.tooltip_label("Spiral Type")
		.tooltip_description("Whether the spiral's rings are evenly spaced or spread farther apart as they grow. Also changes the selected spirals.")
		.widget_instance()
}

fn create_grid_type_widget(grid_type: GridType) -> WidgetInstance {
	let entries = MenuListEntry::sections_from_choice_type(|grid_type| {
		ShapeToolMessage::UpdateOptions {
			options: ShapeOptionsUpdate::GridType(grid_type),
		}
		.into()
	});
	DropdownInput::new(entries)
		.selected_index(Some(grid_type as u32))
		.tooltip_label("Grid Type")
		.tooltip_description("How the grid's points are arranged, in rectangular rows and columns or in one of the isometric layouts. Also changes the selected grids.")
		.widget_instance()
}

/// Mirrors the per-shape parameters (and `shape_type` itself) from the first selected non-artboard layer into the
/// control bar's option state. Detects the layer's shape by trying each generator's proto node, then reads only the
/// inputs relevant to that shape. Returns whether anything in `options` (or `tool_data.current_shape`) changed.
/// The caller decides whether to dispatch a layout refresh.
fn sync_shape_options_from_selection(options: &mut ShapeToolOptions, tool_data: &mut ShapeToolData, document: &DocumentMessageHandler) -> bool {
	use graphene_std::vector::generator_nodes::*;

	let Some(layer) = document.network_interface.selected_nodes().selected_layers_except_artboards(&document.network_interface).next() else {
		return false;
	};
	let layer_view = graph_modification_utils::NodeGraphLayer::new(layer, &document.network_interface);
	let proto = DefinitionIdentifier::ProtoNode;

	// Map each generator's proto node to the corresponding `ShapeType`.
	// First match wins. Only includes modes from the Shape tool's mode dropdown.
	let Some(shape_type) = [
		(regular_polygon::IDENTIFIER, ShapeType::Polygon),
		(star::IDENTIFIER, ShapeType::Star),
		(heart::IDENTIFIER, ShapeType::Heart),
		(circle::IDENTIFIER, ShapeType::Circle),
		(arc::IDENTIFIER, ShapeType::Arc),
		(spiral::IDENTIFIER, ShapeType::Spiral),
		(grid::IDENTIFIER, ShapeType::Grid),
		(arrow::IDENTIFIER, ShapeType::Arrow),
	]
	.into_iter()
	.find_map(|(id, shape)| layer_view.upstream_node_id_from_name(&proto(id)).map(|_| shape)) else {
		return false;
	};

	let mut changed = false;

	if options.shape_type != shape_type {
		options.shape_type = shape_type;
		if !tool_data.hide_shape_option_widget {
			tool_data.current_shape = shape_type;
		}
		changed = true;
	}

	// Only the shapes whose control bar exposes per-shape parameters need a sync below.
	// The rest (Ellipse, Rectangle, Line) just keep `shape_type` in step and rely on the shared Stroke/Fill controls.
	match shape_type {
		ShapeType::Polygon | ShapeType::Star => {
			// Both `regular_polygon` and `star` take their side count as an `i64`, which the control bar tracks as a `u32`, so a negative count clamps to zero
			let sides_parameter = if shape_type == ShapeType::Polygon {
				ParameterRef::from(regular_polygon::SidesInput)
			} else {
				ParameterRef::from(star::SidesInput)
			};
			if let Some(&TaggedValue::Integer(sides)) = layer_view.parameter_value(sides_parameter)
				&& options.vertices != sides.max(0) as u32
			{
				options.vertices = sides.max(0) as u32;
				changed = true;
			}
		}
		ShapeType::Arc => {
			if let Some(&TaggedValue::ArcType(arc_type)) = layer_view.parameter_value(arc::ArcTypeInput)
				&& options.arc_type != arc_type
			{
				options.arc_type = arc_type;
				changed = true;
			}
		}
		ShapeType::Spiral => {
			if let Some(&TaggedValue::SpiralType(spiral_type)) = layer_view.parameter_value(spiral::SpiralTypeInput)
				&& options.spiral_type != spiral_type
			{
				options.spiral_type = spiral_type;
				changed = true;
			}
			if let Some(&TaggedValue::Number(turns)) = layer_view.parameter_value(spiral::TurnsInput)
				&& options.turns != turns
			{
				options.turns = turns;
				changed = true;
			}
		}
		ShapeType::Grid => {
			if let Some(&TaggedValue::GridType(grid_type)) = layer_view.parameter_value(grid::LatticeInput)
				&& options.grid_type != grid_type
			{
				options.grid_type = grid_type;
				changed = true;
			}
		}
		ShapeType::Arrow => {
			if let Some(&TaggedValue::Number(shaft)) = layer_view.parameter_value(arrow::ShaftWidthInput)
				&& options.arrow_shaft_width != shaft
			{
				options.arrow_shaft_width = shaft;
				changed = true;
			}
			if let Some(&TaggedValue::Number(head_w)) = layer_view.parameter_value(arrow::HeadWidthInput)
				&& options.arrow_head_width != head_w
			{
				options.arrow_head_width = head_w;
				changed = true;
			}
			if let Some(&TaggedValue::Number(head_l)) = layer_view.parameter_value(arrow::HeadLengthInput)
				&& options.arrow_head_length != head_l
			{
				options.arrow_head_length = head_l;
				changed = true;
			}
		}
		ShapeType::Ellipse | ShapeType::Rectangle | ShapeType::Line | ShapeType::Circle | ShapeType::Heart => {}
	}

	changed
}

/// Shared logic for handling a shape-mode change from either the `SetShape` alias (FSM-driven) or the `ShapeType` dropdown.
/// Loads the new mode's persistent swap flag, resets the displayed fill/stroke colors back to the (now routed) working colors,
/// and re-syncs from the selection using the new mode's natural fill/stroke defaults. The caller is responsible for updating
/// `options.shape_type` and `tool_data.current_shape` beforehand if needed.
fn handle_shape_mode_change(options: &mut ShapeToolOptions, new_shape: ShapeType, prev_shape: ShapeType, global: &DocumentToolData, document: &DocumentMessageHandler) {
	if new_shape != prev_shape {
		options.drawing.colors_swapped = *options.shape_colors_swapped.get(&new_shape).unwrap_or(&false);
		reset_colors_on_deactivation(&mut options.drawing, global);
	}
	let natural_fill_enabled = *options.shape_fill_defaults.get(&new_shape).unwrap_or(&new_shape.defaults_to_fill());
	let natural_stroke_enabled = *options.shape_stroke_defaults.get(&new_shape).unwrap_or(&true);
	// Treat the shape change as a real selection change so the new mode's natural defaults apply when nothing matches on the selection.
	sync_color_options(&mut options.drawing, natural_fill_enabled, natural_stroke_enabled, global, document, true);
}

impl LayoutHolder for ShapeTool {
	fn layout(&self) -> Layout {
		let mut widgets = vec![];

		// Fill / Stroke / Weight (Shared across all shape modes. Line shows no Fill)
		if self.options.shape_type != ShapeType::Line {
			widgets.append(&mut self.options.drawing.fill.create_widgets(
				"Fill:",
				|checkbox: &CheckboxInput| {
					ShapeToolMessage::UpdateOptions {
						options: ShapeOptionsUpdate::FillEnabled(checkbox.checked),
					}
					.into()
				},
				|color: &ColorInput| {
					ShapeToolMessage::UpdateOptions {
						options: ShapeOptionsUpdate::FillColor(FillChoice::from(&color.value)),
					}
					.into()
				},
			));

			widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
			widgets.push(
				IconButton::new("SwapHorizontal", 16)
					.tooltip_label("Swap Fill/Stroke Colors")
					.tooltip_description(
						"Swaps the fill and stroke colors of the selected layers and of new shapes. A gradient fill leaves the stroke with no color, since strokes only take solid colors.",
					)
					.on_update(|_| {
						ShapeToolMessage::UpdateOptions {
							options: ShapeOptionsUpdate::SwapFillAndStroke,
						}
						.into()
					})
					.widget_instance(),
			);
			widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
		}

		widgets.append(&mut self.options.drawing.stroke.create_widgets(
			"Stroke:",
			|checkbox: &CheckboxInput| {
				ShapeToolMessage::UpdateOptions {
					options: ShapeOptionsUpdate::StrokeEnabled(checkbox.checked),
				}
				.into()
			},
			|color: &ColorInput| {
				ShapeToolMessage::UpdateOptions {
					options: ShapeOptionsUpdate::StrokeColor(color.value.as_solid().map(Color::from)),
				}
				.into()
			},
		));
		let weight_disabled = self.options.drawing.stroke.enabled == Some(false);
		widgets.push(create_stroke_options_popover_widget(&self.options.drawing, weight_disabled, |update| {
			ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::StrokeOption(update),
			}
			.into()
		}));

		// Shape-mode dropdown and per-shape parameters
		if !self.tool_data.hide_shape_option_widget {
			widgets.push(Separator::new(SeparatorStyle::Section).widget_instance());
			widgets.push(create_shape_option_widget(self.options.shape_type));

			if self.options.shape_type == ShapeType::Polygon || self.options.shape_type == ShapeType::Star {
				widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
				widgets.push(create_sides_widget(self.options.vertices));
			}

			if self.options.shape_type == ShapeType::Arc {
				widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
				widgets.push(create_arc_type_widget(self.options.arc_type));
			}

			if self.options.shape_type == ShapeType::Spiral {
				widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
				widgets.push(create_spiral_type_widget(self.options.spiral_type));
				widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());
				widgets.push(create_turns_widget(self.options.turns));
			}

			if self.options.shape_type == ShapeType::Grid {
				widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
				widgets.push(create_grid_type_widget(self.options.grid_type));
			}

			if self.options.shape_type == ShapeType::Arrow {
				widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
				widgets.push(create_arrow_shaft_width_widget(self.options.arrow_shaft_width));
				widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());
				widgets.push(create_arrow_head_width_widget(self.options.arrow_head_width));
				widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());
				widgets.push(create_arrow_head_length_widget(self.options.arrow_head_length));
			}
		}

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for ShapeTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		use graphene_std::vector::generator_nodes::*;

		// Switching to another tool resets the fill/stroke colors so the next activation starts from the working colors (the swap state persists)
		if matches!(&message, ToolMessage::Shape(ShapeToolMessage::SwitchedToAnotherTool)) {
			reset_colors_on_deactivation(&mut self.options.drawing, context.global_tool_data);
			return;
		}

		if matches!(&message, ToolMessage::Shape(ShapeToolMessage::Abort)) && matches!(self.fsm_state, ShapeToolFsmState::Ready(_)) {
			// Escape with nothing under way puts back to sleep whatever resting the pointer had woken
			context.snap_session.sleep_all();
			responses.add(OverlaysMessage::Draw);
		}

		if matches!(&message, ToolMessage::Shape(ShapeToolMessage::SelectionChanged)) {
			if !matches!(self.fsm_state, ShapeToolFsmState::Ready(_)) {
				return;
			}

			// The natural fill/stroke defaults depend on the shape type (Spiral/Grid/Line have no fill by default).
			let current_shape = self.tool_data.current_shape;
			let natural_fill_enabled = *self.options.shape_fill_defaults.get(&current_shape).unwrap_or(&current_shape.defaults_to_fill());
			let natural_stroke_enabled = *self.options.shape_stroke_defaults.get(&current_shape).unwrap_or(&true);
			let mut needs_refresh = sync_drawing_state(&mut self.options.drawing, natural_fill_enabled, natural_stroke_enabled, context.global_tool_data, context.document);

			// Detect which shape the first selected layer is by checking for each generator's proto node, then mirror
			// the control bar's `shape_type` into that and pull the shape's parameters into the matching control bar fields.
			needs_refresh |= sync_shape_options_from_selection(&mut self.options, &mut self.tool_data, context.document);

			if self.tool_data.current_shape != current_shape {
				update_dynamic_hints(&self.fsm_state, context.document, responses, &self.tool_data);
			}

			if needs_refresh {
				self.send_layout(responses, LayoutTarget::ToolOptions);
			}
			return;
		}

		// SetShape changes the active shape mode, which can change the natural fill default (e.g. Line/Spiral/Grid have no fill).
		// Trigger a re-sync afterward so the controls reflect either the current selection or the new natural default.
		// Note: the `UpdateOptions { ShapeType(_) }` variant matches the `let else` below and is handled by the `ShapeType` arm,
		// so it can't reach the `else` block where this flag is read — only `SetShape` (the FSM-routed alias) can.
		let is_set_shape = matches!(&message, ToolMessage::Shape(ShapeToolMessage::SetShape { .. }));
		let shape_before = self.tool_data.current_shape;

		let ToolMessage::Shape(ShapeToolMessage::UpdateOptions { options }) = message else {
			let previous_state = self.fsm_state;
			let hints_requested = matches!(message, ToolMessage::UpdateHints);
			self.fsm_state.process_event(message, &mut self.tool_data, context, &self.options, responses, true);

			if hints_requested || self.fsm_state != previous_state {
				update_dynamic_hints(&self.fsm_state, context.document, responses, &self.tool_data);
			}

			// However one of these drags ends, its snapping gesture ends with it
			let in_gesture = matches!(
				previous_state,
				ShapeToolFsmState::Drawing(_)
					| ShapeToolFsmState::Placing(_)
					| ShapeToolFsmState::ResizingBounds
					| ShapeToolFsmState::RotatingBounds
					| ShapeToolFsmState::SkewingBounds { .. }
					| ShapeToolFsmState::DraggingLineEndpoints
					| ShapeToolFsmState::ModifyingGizmo
			);
			if in_gesture && self.fsm_state != previous_state && !matches!(self.fsm_state, ShapeToolFsmState::Placing(_)) {
				if let Some(bounds) = &mut self.tool_data.bounding_box_manager {
					(bounds.turning, bounds.skewing) = (None, None);
				}
				context.snap_session.end_gesture();
				responses.add(OverlaysMessage::Draw);
			}

			// A shape's own key pressed mid-drag leaves the drag as it is
			if is_set_shape && matches!(self.fsm_state, ShapeToolFsmState::Ready(_)) {
				handle_shape_mode_change(&mut self.options, self.tool_data.current_shape, shape_before, context.global_tool_data, context.document);
				self.send_layout(responses, LayoutTarget::ToolOptions);
			}
			return;
		};
		match options {
			ShapeOptionsUpdate::FillColor(fill_choice) => {
				apply_fill_color_pick(&mut self.options.drawing, fill_choice, context.document, responses);
			}
			ShapeOptionsUpdate::FillEnabled(enabled) => {
				// When toggled with no paintable selection, persist the new state as the current shape mode's default
				if !has_paintable_selection(context.document) {
					self.options.shape_fill_defaults.insert(self.tool_data.current_shape, enabled);
				}
				apply_fill_enabled(&mut self.options.drawing, enabled, context.global_tool_data, context.document, responses);
			}
			ShapeOptionsUpdate::StrokeOption(update) => {
				apply_stroke_option(&mut self.options.drawing, update, context.document, responses);
			}
			ShapeOptionsUpdate::StrokeColor(color) => {
				apply_stroke_color_pick(&mut self.options.drawing, color, context.document, responses);
			}
			ShapeOptionsUpdate::StrokeEnabled(enabled) => {
				// When toggled with no paintable selection, persist the new state as the current shape mode's default
				if !has_paintable_selection(context.document) {
					self.options.shape_stroke_defaults.insert(self.tool_data.current_shape, enabled);
				}
				apply_stroke_enabled(&mut self.options.drawing, enabled, context.global_tool_data, context.document, responses);
			}
			ShapeOptionsUpdate::SwapFillAndStroke => {
				swap_fill_and_stroke(&mut self.options.drawing, context.document, responses);
				// Persist the new swap state as the current shape mode's default
				self.options.shape_colors_swapped.insert(self.tool_data.current_shape, self.options.drawing.colors_swapped);
			}
			ShapeOptionsUpdate::WorkingColorsChanged => {
				apply_working_colors(&mut self.options.drawing, context.global_tool_data, context.document);
			}
			ShapeOptionsUpdate::ShapeType(shape) => {
				self.options.shape_type = shape;
				self.fsm_state = switch_shape(self.fsm_state, shape, &mut self.tool_data, context.document, context.snap_session, responses);
				handle_shape_mode_change(&mut self.options, shape, shape_before, context.global_tool_data, context.document);
			}
			ShapeOptionsUpdate::Vertices(vertices) => {
				self.options.vertices = vertices;
				// Push to whichever sides-bearing shape (Polygon or Star) the control bar's `shape_type` currently targets.
				// `set_parameter_for_selected_layers` skips selected layers without that proto node, making it a no-op.
				let sides_parameter = match self.options.shape_type {
					ShapeType::Polygon => ParameterRef::from(regular_polygon::SidesInput),
					ShapeType::Star => ParameterRef::from(star::SidesInput),
					_ => return,
				};
				graph_modification_utils::set_parameter_for_selected_layers(context.document, sides_parameter, TaggedValue::Integer(vertices as i64), responses);
			}
			ShapeOptionsUpdate::ArcType(arc_type) => {
				self.options.arc_type = arc_type;
				graph_modification_utils::set_parameter_for_selected_layers(context.document, arc::ArcTypeInput, TaggedValue::ArcType(arc_type), responses);
			}
			ShapeOptionsUpdate::SpiralType(spiral_type) => {
				self.options.spiral_type = spiral_type;
				graph_modification_utils::set_parameter_for_selected_layers(context.document, spiral::SpiralTypeInput, TaggedValue::SpiralType(spiral_type), responses);
			}
			ShapeOptionsUpdate::Turns(turns) => {
				self.options.turns = turns;
				graph_modification_utils::set_parameter_for_selected_layers(context.document, spiral::TurnsInput, TaggedValue::Number(turns), responses);
			}
			ShapeOptionsUpdate::GridType(grid_type) => {
				self.options.grid_type = grid_type;
				graph_modification_utils::set_parameter_for_selected_layers(context.document, grid::LatticeInput, TaggedValue::GridType(grid_type), responses);
			}
			ShapeOptionsUpdate::ArrowShaftWidth(shaft_width) => {
				self.options.arrow_shaft_width = shaft_width;
				graph_modification_utils::set_parameter_for_selected_layers(context.document, arrow::ShaftWidthInput, TaggedValue::Number(shaft_width), responses);
			}
			ShapeOptionsUpdate::ArrowHeadWidth(head_width) => {
				self.options.arrow_head_width = head_width;
				graph_modification_utils::set_parameter_for_selected_layers(context.document, arrow::HeadWidthInput, TaggedValue::Number(head_width), responses);
			}
			ShapeOptionsUpdate::ArrowHeadLength(head_length) => {
				self.options.arrow_head_length = head_length;
				graph_modification_utils::set_parameter_for_selected_layers(context.document, arrow::HeadLengthInput, TaggedValue::Number(head_length), responses);
			}
		}

		update_dynamic_hints(&self.fsm_state, context.document, responses, &self.tool_data);
		self.send_layout(responses, LayoutTarget::ToolOptions);
	}

	fn actions(&self) -> ActionList {
		match self.fsm_state {
			ShapeToolFsmState::Ready(_) | ShapeToolFsmState::Placing(_) => actions!(ShapeToolMessageDiscriminant;
				DragStart,
				PointerMove,
				SetShape,
				Abort,
				HideShapeTypeWidget,
				IncreaseSides,
				DecreaseSides,
				NudgeSelectedLayers,
			),
			ShapeToolFsmState::Drawing(_)
			| ShapeToolFsmState::ResizingBounds
			| ShapeToolFsmState::DraggingLineEndpoints
			| ShapeToolFsmState::RotatingBounds
			| ShapeToolFsmState::ModifyingGizmo
			| ShapeToolFsmState::SkewingBounds { .. } => {
				actions!(ShapeToolMessageDiscriminant;
					DragStop,
					Abort,
					PointerMove,
					SetShape,
					HideShapeTypeWidget,
					IncreaseSides,
					DecreaseSides,
					NudgeSelectedLayers,
				)
			}
		}
	}
}

impl ToolMetadata for ShapeTool {
	fn icon_name(&self) -> String {
		"VectorPolygonTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Shape Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Draws a parametric shape picked in the control bar, such as a polygon, star, spiral, grid, or arrow. Its proportions stay editable afterward as node parameters.".into()
	}
	fn tool_type(&self) -> ToolType {
		ToolType::Shape
	}
}

impl ToolEditTarget for ShapeTool {
	fn edit_target(&self) -> EditTarget {
		let gizmo_shapes = || {
			[
				graphene_std::vector_nodes::star::IDENTIFIER,
				graphene_std::vector::generator_nodes::heart::IDENTIFIER,
				graphene_std::vector_nodes::regular_polygon::IDENTIFIER,
				graphene_std::vector_nodes::arc::IDENTIFIER,
				graphene_std::vector_nodes::circle::IDENTIFIER,
				graphene_std::vector::generator_nodes::grid::IDENTIFIER,
				graphene_std::vector_nodes::spiral::IDENTIFIER,
			]
			.map(|identifier| EditTarget::proto_node(identifier, Insertion::Never))
		};
		let endpoint_shapes = || [graphene_std::vector_nodes::line::IDENTIFIER, graphene_std::vector_nodes::arrow::IDENTIFIER].map(|identifier| EditTarget::proto_node(identifier, Insertion::Never));

		match self.fsm_state {
			ShapeToolFsmState::ModifyingGizmo => EditTarget::FirstApplicable(gizmo_shapes().into()),
			ShapeToolFsmState::DraggingLineEndpoints => EditTarget::FirstApplicable(endpoint_shapes().into()),
			ShapeToolFsmState::ResizingBounds | ShapeToolFsmState::RotatingBounds | ShapeToolFsmState::SkewingBounds { .. } => EditTarget::transform(),
			// A shape node with a gizmo or endpoints takes the shape-specific edits, while any other layer only has its transform cage
			ShapeToolFsmState::Ready(_) | ShapeToolFsmState::Drawing(_) | ShapeToolFsmState::Placing(_) => {
				EditTarget::FirstApplicable(gizmo_shapes().into_iter().chain(endpoint_shapes()).chain([EditTarget::transform()]).collect())
			}
		}
	}
}

impl ToolGuideGrabbing for ShapeTool {}

impl ToolContextMenu for ShapeTool {
	fn context_menu_available(&self) -> bool {
		matches!(self.fsm_state, ShapeToolFsmState::Ready(_))
	}
}

impl ToolTransition for ShapeTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			overlay_provider: Some(|context| ShapeToolMessage::Overlays { context }.into()),
			tool_abort: Some(ShapeToolMessage::Abort.into()),
			switched_to_another_tool: Some(ShapeToolMessage::SwitchedToAnotherTool.into()),
			selection_changed: Some(ShapeToolMessage::SelectionChanged.into()),
			graph_changed: Some(ShapeToolMessage::SelectionChanged.into()),
			working_color_changed: Some(ShapeToolMessage::WorkingColorChanged.into()),
			..Default::default()
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeToolFsmState {
	Ready(ShapeType),
	Drawing(ShapeType),
	// Drawing with the button up, until the next click
	Placing(ShapeType),

	// Gizmos
	DraggingLineEndpoints,
	ModifyingGizmo,

	// Transform cage
	ResizingBounds,
	RotatingBounds,
	SkewingBounds { skew: Key },
}

impl Default for ShapeToolFsmState {
	fn default() -> Self {
		ShapeToolFsmState::Ready(ShapeType::default())
	}
}

#[derive(Clone, Debug, Default)]
pub struct ShapeToolData {
	pub data: Resize,
	auto_panning: AutoPanning,

	// In document space
	press_position: DVec2,
	dragged: bool,

	// In viewport space
	pub last_mouse_position: DVec2,

	// Hide the dropdown menu when using Line, Rectangle, or Ellipse aliases
	pub hide_shape_option_widget: bool,

	// Shape-specific data
	pub line_data: LineToolData,

	// Used for by transform cage
	pub bounding_box_manager: Option<BoundingBoxManager>,
	layers_dragging: Vec<LayerNodeIdentifier>,
	skew_edge: EdgeBool,
	cursor: MouseCursorIcon,

	// Current shape which is being drawn
	current_shape: ShapeType,

	// In document space
	pub circle_second_point: Option<DVec2>,

	// Gizmos
	gizmo_manager: GizmoManager,
}

impl ShapeToolData {
	fn transform_cage_mouse_icon(&mut self, input: &InputPreprocessorMessageHandler) -> MouseCursorIcon {
		let dragging_bounds = self
			.bounding_box_manager
			.as_mut()
			.and_then(|bounding_box| bounding_box.check_selected_edges(input.mouse.position))
			.is_some();

		self.bounding_box_manager.as_ref().map_or(MouseCursorIcon::Crosshair, |bounds| {
			let cursor_icon = bounds.get_cursor(input, true, dragging_bounds, Some(self.skew_edge));
			if cursor_icon == MouseCursorIcon::Default { MouseCursorIcon::Crosshair } else { cursor_icon }
		})
	}

	fn viewport_press_position(&self, document: &DocumentMessageHandler) -> DVec2 {
		document.metadata().document_to_viewport.transform_point2(self.press_position)
	}

	/// Places the next point of a circle drawn through points, returning whether the circle awaits another.
	fn place_circle_point(&mut self, document: &DocumentMessageHandler, input: &InputPreprocessorMessageHandler, snap_session: &SnapSession) -> bool {
		if self.current_shape != ShapeType::Circle || (self.circle_second_point.is_none() && !input.keyboard.key(Key::Alt)) {
			return false;
		}
		let Some(point) = snap_session.shown_position() else { return false };

		let to_viewport = document.metadata().document_to_viewport;
		let repeats = |placed: DVec2| clicks_same_point(to_viewport.transform_point2(placed), to_viewport.transform_point2(point));
		let repeats_first = repeats(self.data.drag_start);

		match self.circle_second_point {
			None if !repeats_first => {
				self.circle_second_point = Some(point);
				true
			}
			Some(second) => repeats_first && !repeats(second),
			None => false,
		}
	}

	fn shape_tool_modifier_keys() -> [Key; 3] {
		[Key::Alt, Key::Shift, Key::Control]
	}

	/// Whether the pointer is over an end of a selected line or arrow, going by where the latest overlay pass found them.
	fn hovering_over_line_endpoint(&self, document: &DocumentMessageHandler, input: &InputPreprocessorMessageHandler) -> bool {
		self.line_data.selected_layers_with_position.iter().any(|(layer, endpoints)| {
			let transform = document.metadata().transform_to_viewport(*layer);
			endpoints
				.iter()
				.any(|&local_pos| (transform.transform_point2(local_pos) - input.mouse.position).length_squared() < BOUNDS_SELECT_THRESHOLD.powi(2))
		})
	}

	fn decrease_or_increase_sides(&self, document: &DocumentMessageHandler, shape_type: ShapeType, responses: &mut VecDeque<Message>, decrease: bool) {
		if let Some(layer) = self.data.layer {
			match shape_type {
				ShapeType::Star | ShapeType::Polygon => Polygon::decrease_or_increase_sides(decrease, layer, document, responses),
				ShapeType::Spiral => Spiral::update_turns(decrease, layer, document, responses),
				_ => {}
			}
		}

		responses.add(NodeGraphMessage::RunDocumentGraph);
	}
}

impl Fsm for ShapeToolFsmState {
	type ToolData = ShapeToolData;
	type ToolOptions = ShapeToolOptions;

	fn transition(
		self,
		event: ToolMessage,
		tool_data: &mut Self::ToolData,
		ToolActionMessageContext {
			document,
			document_id,
			global_tool_data,
			input,
			shape_editor,
			snap_session,
			viewport,
			..
		}: &mut ToolActionMessageContext,
		tool_options: &Self::ToolOptions,
		responses: &mut VecDeque<Message>,
	) -> Self {
		let all_selected_layers_line_or_arrow = document
			.network_interface
			.selected_nodes()
			.selected_visible_and_unlocked_layers(&document.network_interface)
			.all(|layer| graph_modification_utils::get_line_id(layer, &document.network_interface).is_some() || graph_modification_utils::get_arrow_id(layer, &document.network_interface).is_some());

		let ToolMessage::Shape(event) = event else { return self };

		if matches!(event, ShapeToolMessage::PointerMove { .. } | ShapeToolMessage::DragStop) {
			tool_data.dragged |= tool_data.viewport_press_position(document).distance(input.mouse.position) > DRAG_THRESHOLD;
		}

		let placing = matches!(event, ShapeToolMessage::StartPlacing);

		match (self, event) {
			(_, ShapeToolMessage::Overlays { context: mut overlay_context }) => {
				let mouse_position = snap_session
					.shown_position()
					.map(|pos| document.metadata().document_to_viewport.transform_point2(pos))
					.unwrap_or(input.mouse.position);

				if matches!(self, Self::Ready(_)) && !input.keyboard.key(Key::Control) {
					tool_data.gizmo_manager.handle_actions(mouse_position, document, responses);
					tool_data.gizmo_manager.overlays(document, input, shape_editor, mouse_position, &mut overlay_context);
				}

				if matches!(self, ShapeToolFsmState::ModifyingGizmo) && !input.keyboard.key(Key::Control) {
					tool_data.gizmo_manager.dragging_overlays(document, input, shape_editor, mouse_position, &mut overlay_context);
					let cursor = tool_data.gizmo_manager.mouse_cursor_icon().unwrap_or(MouseCursorIcon::Crosshair);
					tool_data.cursor = cursor;
					responses.add(FrontendMessage::UpdateMouseCursor { cursor });
				}

				let modifying_transform_cage = matches!(self, ShapeToolFsmState::ResizingBounds | ShapeToolFsmState::RotatingBounds | ShapeToolFsmState::SkewingBounds { .. });
				let hovering_over_gizmo = tool_data.gizmo_manager.hovering_over_gizmo();

				let hovering_over_endpoint = tool_data.hovering_over_line_endpoint(document, input);

				if modifying_transform_cage && !matches!(self, ShapeToolFsmState::ModifyingGizmo) {
					transform_cage_overlays(document, tool_data, &mut overlay_context);
					responses.add(FrontendMessage::UpdateMouseCursor { cursor: tool_data.cursor });
				}

				if input.keyboard.key(Key::Control) && matches!(self, ShapeToolFsmState::Ready(_)) {
					anchor_overlays(document, &mut overlay_context);
					responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::Crosshair });
				} else if matches!(self, ShapeToolFsmState::Ready(_)) {
					Line::overlays(document, tool_data, input.mouse.position, &mut overlay_context);
					Arrow::overlays(document, tool_data, input.mouse.position, &mut overlay_context);

					if all_selected_layers_line_or_arrow {
						// Lines, arrows, and an empty selection have no cage, so an earlier selection's cage mustn't stay behind to catch presses
						tool_data.bounding_box_manager = None;

						let cursor = if hovering_over_endpoint { MouseCursorIcon::Default } else { MouseCursorIcon::Crosshair };
						tool_data.cursor = cursor;
						responses.add(FrontendMessage::UpdateMouseCursor { cursor });
						return self;
					}

					if !hovering_over_gizmo {
						transform_cage_overlays(document, tool_data, &mut overlay_context);
					}

					let dragging_bounds = tool_data
						.bounding_box_manager
						.as_mut()
						.and_then(|bounding_box| bounding_box.check_selected_edges(input.mouse.position))
						.is_some();

					if let Some(bounds) = tool_data.bounding_box_manager.as_mut() {
						let edges = bounds.check_selected_edges(input.mouse.position);
						let is_skewing = matches!(self, ShapeToolFsmState::SkewingBounds { .. });
						let is_near_square = edges.is_some_and(|hover_edge| bounds.over_extended_edge_midpoint(input.mouse.position, hover_edge));
						if is_skewing || (dragging_bounds && is_near_square && !hovering_over_gizmo) {
							bounds.render_skew_gizmos(&mut overlay_context, tool_data.skew_edge);
						}
						if dragging_bounds
							&& !is_skewing
							&& !hovering_over_gizmo
							&& let Some(edges) = edges
						{
							tool_data.skew_edge = bounds.get_closest_edge(edges, input.mouse.position);
						}
					}

					let cursor = tool_data
						.gizmo_manager
						.mouse_cursor_icon()
						.or_else(|| hovering_over_endpoint.then_some(MouseCursorIcon::Default))
						.unwrap_or_else(|| tool_data.transform_cage_mouse_icon(input));

					tool_data.cursor = cursor;
					responses.add(FrontendMessage::UpdateMouseCursor { cursor });
				}

				if matches!(self, ShapeToolFsmState::Drawing(_) | ShapeToolFsmState::Placing(_) | ShapeToolFsmState::DraggingLineEndpoints) {
					Line::overlays(document, tool_data, input.mouse.position, &mut overlay_context);
					Arrow::overlays(document, tool_data, input.mouse.position, &mut overlay_context);

					if let Some(second_point) = tool_data.circle_second_point {
						for point in [tool_data.data.drag_start, second_point] {
							overlay_context.square(document.metadata().document_to_viewport.transform_point2(point), Some(6.), Some(COLOR_OVERLAY_WHITE), None);
						}
					}

					if tool_options.shape_type == ShapeType::Circle {
						tool_data.gizmo_manager.overlays(document, input, shape_editor, mouse_position, &mut overlay_context);
					}
				}

				self
			}
			(ShapeToolFsmState::Ready(_), ShapeToolMessage::IncreaseSides) => {
				if matches!(tool_options.shape_type, ShapeType::Star | ShapeType::Polygon) {
					responses.add(ShapeToolMessage::UpdateOptions {
						options: ShapeOptionsUpdate::Vertices(tool_options.vertices + 1),
					});
				}

				if matches!(tool_options.shape_type, ShapeType::Spiral) {
					responses.add(ShapeToolMessage::UpdateOptions {
						options: ShapeOptionsUpdate::Turns(tool_options.turns + 1.),
					});
				}

				self
			}
			(ShapeToolFsmState::Ready(_), ShapeToolMessage::DecreaseSides) => {
				if matches!(tool_options.shape_type, ShapeType::Star | ShapeType::Polygon) {
					responses.add(ShapeToolMessage::UpdateOptions {
						options: ShapeOptionsUpdate::Vertices((tool_options.vertices - 1).max(3)),
					});
				}

				if matches!(tool_options.shape_type, ShapeType::Spiral) {
					responses.add(ShapeToolMessage::UpdateOptions {
						options: ShapeOptionsUpdate::Turns((tool_options.turns - 1.).max(1.)),
					});
				}
				self
			}
			(
				ShapeToolFsmState::Ready(_),
				ShapeToolMessage::NudgeSelectedLayers {
					delta_x,
					delta_y,
					resize,
					resize_opposite,
				},
			) => {
				responses.add(DocumentMessage::NudgeSelectedLayers {
					delta_x,
					delta_y,
					resize,
					resize_opposite,
				});

				self
			}
			(ShapeToolFsmState::Drawing(_) | ShapeToolFsmState::Placing(_), ShapeToolMessage::NudgeSelectedLayers { .. }) => {
				let increase = input.keyboard.key(Key::ArrowUp);
				let decrease = input.keyboard.key(Key::ArrowDown);

				if increase {
					responses.add(ShapeToolMessage::IncreaseSides);
					return self;
				}

				if decrease {
					responses.add(ShapeToolMessage::DecreaseSides);
					return self;
				}
				self
			}
			(ShapeToolFsmState::Drawing(_) | ShapeToolFsmState::Placing(_), ShapeToolMessage::IncreaseSides) => {
				tool_data.decrease_or_increase_sides(document, tool_options.shape_type, responses, false);
				self
			}
			(ShapeToolFsmState::Drawing(_) | ShapeToolFsmState::Placing(_), ShapeToolMessage::DecreaseSides) => {
				tool_data.decrease_or_increase_sides(document, tool_options.shape_type, responses, true);
				self
			}
			(ShapeToolFsmState::Placing(_), ShapeToolMessage::DragStart) => {
				// A tap may come without the pointer having moved there first
				responses.add(ShapeToolMessage::PointerMove {
					modifier: ShapeToolData::shape_tool_modifier_keys(),
				});
				responses.add(ShapeToolMessage::DragStop);
				self
			}
			(ShapeToolFsmState::Ready(_), ShapeToolMessage::DragStart | ShapeToolMessage::StartPlacing) => {
				tool_data.press_position = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);
				tool_data.dragged = false;
				tool_data.line_data.drag_start = input.mouse.position;

				// Snapped position in viewport space
				let mouse_pos = snap_session
					.shown_position()
					.map(|pos| document.metadata().document_to_viewport.transform_point2(pos))
					.unwrap_or(input.mouse.position);

				tool_data.line_data.drag_current = mouse_pos;

				// The modifiers are checked first in these, as the gizmo and line end checks mark what they find as being dragged
				if !placing && !input.keyboard.key(Key::Accel) && tool_data.gizmo_manager.handle_click() {
					// A handle is held from where the pointer pressed it, since a snap shown before the handle was found under the pointer may lie elsewhere
					tool_data.data.drag_start = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);
					snap_session.begin_gesture(SnapView::new(document, *document_id, input), Moving::default());
					responses.add(DocumentMessage::StartTransaction);

					let cursor = tool_data.gizmo_manager.mouse_cursor_icon().unwrap_or(MouseCursorIcon::Crosshair);
					tool_data.cursor = cursor;
					responses.add(FrontendMessage::UpdateMouseCursor { cursor });
					// Send a PointerMove message to refresh the cursor icon
					responses.add(ShapeToolMessage::PointerMove {
						modifier: ShapeToolData::shape_tool_modifier_keys(),
					});

					responses.add(DocumentMessage::StartTransaction);

					return ShapeToolFsmState::ModifyingGizmo;
				}

				// If clicked on endpoints of a selected line or arrow, drag its endpoints
				if !placing
					&& !input.keyboard.key(Key::Control)
					&& let Some((layer, _, _)) = closest_point(
						document,
						mouse_pos,
						SNAP_POINT_TOLERANCE,
						document.network_interface.selected_nodes().selected_visible_and_unlocked_layers(&document.network_interface),
						|_| false,
					)
					&& clicked_on_shape_endpoints(layer, document, input, tool_data)
				{
					responses.add(DocumentMessage::StartTransaction);
					responses.add(DocumentMessage::NameInteraction { action: "Moved a Line End".into() });

					let moving = Moving {
						layers: vec![layer],
						..Default::default()
					};
					snap_session.begin_gesture(SnapView::new(document, *document_id, input), moving);

					return ShapeToolFsmState::DraggingLineEndpoints;
				}

				// The overlay pass that clears it may not have run since the selection changed
				if all_selected_layers_line_or_arrow {
					tool_data.bounding_box_manager = None;
				}

				let (resize, rotate, skew) = if placing {
					(false, false, false)
				} else {
					transforming_transform_cage(document, &mut tool_data.bounding_box_manager, input, responses, &mut tool_data.layers_dragging, None)
				};

				if !input.keyboard.key(Key::Control) {
					// Helper function to update cursor and send pointer move message
					let update_cursor_and_pointer = |tool_data: &mut ShapeToolData, responses: &mut VecDeque<Message>| {
						let cursor = tool_data.transform_cage_mouse_icon(input);
						tool_data.cursor = cursor;
						responses.add(FrontendMessage::UpdateMouseCursor { cursor });
						responses.add(ShapeToolMessage::PointerMove {
							modifier: ShapeToolData::shape_tool_modifier_keys(),
						});
					};

					match (resize, rotate, skew) {
						(true, false, false) => {
							let moving = Moving {
								layers: tool_data.layers_dragging.clone(),
								..Default::default()
							};
							snap_session.begin_gesture(SnapView::new(document, *document_id, input), moving);
							update_cursor_and_pointer(tool_data, responses);

							return ShapeToolFsmState::ResizingBounds;
						}
						(false, true, false) => {
							tool_data.data.drag_start = input.mouse.position;
							if let Some(bounds) = &mut tool_data.bounding_box_manager {
								bounds.begin_turning(SnapView::new(document, *document_id, input), snap_session, &tool_data.layers_dragging);
							}
							update_cursor_and_pointer(tool_data, responses);

							return ShapeToolFsmState::RotatingBounds;
						}
						(false, false, true) => {
							if let Some(bounds) = &mut tool_data.bounding_box_manager {
								bounds.begin_skewing(SnapView::new(document, *document_id, input), snap_session, &tool_data.layers_dragging);
							}
							update_cursor_and_pointer(tool_data, responses);

							return ShapeToolFsmState::SkewingBounds { skew: Key::Control };
						}
						_ => {}
					}
				};

				// The shape starts on whatever the pointer was shown snapping to before the press
				let parent = document.new_layer_bounding_artboard(input, viewport);
				let drawn = Drawn { parent, artboard: false };
				tool_data.data.start(snap_session, SnapView::new(document, *document_id, input), drawn);

				responses.add(DocumentMessage::StartTransaction);
				let shape = format!("{:?}", tool_data.current_shape);
				let article = if shape.starts_with(['A', 'E', 'I', 'O', 'U']) { "an" } else { "a" };
				responses.add(DocumentMessage::NameInteraction {
					action: format!("Drew {article} {shape}"),
				});

				let node = match tool_data.current_shape {
					ShapeType::Polygon => Polygon::create_node(tool_options.vertices),
					ShapeType::Star => Star::create_node(tool_options.vertices),
					ShapeType::Heart => Heart::create_node(),
					ShapeType::Circle => Circle::create_node(),
					ShapeType::Arc => Arc::create_node(tool_options.arc_type),
					ShapeType::Spiral => Spiral::create_node(tool_options.spiral_type, tool_options.turns),
					ShapeType::Grid => Grid::create_node(tool_options.grid_type),
					ShapeType::Arrow => Arrow::create_node(tool_options.arrow_shaft_width, tool_options.arrow_head_width, tool_options.arrow_head_length),
					ShapeType::Line => Line::create_node(),
					ShapeType::Rectangle => Rectangle::create_node(),
					ShapeType::Ellipse => Ellipse::create_node(),
				};

				let nodes = vec![(NodeId(0), node)];
				let layer = graph_modification_utils::new_custom(NodeId::new(), nodes, parent, responses);

				match tool_data.current_shape {
					ShapeType::Polygon | ShapeType::Star | ShapeType::Heart | ShapeType::Circle | ShapeType::Arc | ShapeType::Spiral | ShapeType::Grid | ShapeType::Rectangle | ShapeType::Ellipse => {
						// A heart's size is in its transform, so it starts out as a dot until the drag scales it up
						let scale = if tool_data.current_shape == ShapeType::Heart { DVec2::splat(1. / HEART_SIZE) } else { DVec2::ONE };
						responses.add(GraphOperationMessage::TransformSet {
							layer,
							transform: DAffine2::from_scale_angle_translation(scale, 0., input.mouse.position),
							transform_in: TransformIn::Viewport,
							skip_rerender: false,
						});

						tool_options.drawing.apply_fill_to_new_layer(layer, global_tool_data, responses);
						tool_options.drawing.apply_stroke_to_new_layer(layer, global_tool_data, responses);
						tool_options.drawing.apply_stroke_order_to_new_layer(layer, responses);
					}
					ShapeType::Arrow => {
						let viewport_drag_start = tool_data.data.viewport_drag_start(document);
						responses.add(GraphOperationMessage::TransformSet {
							layer,
							transform: DAffine2::from_scale_angle_translation(DVec2::ONE, 0., viewport_drag_start),
							transform_in: TransformIn::Viewport,
							skip_rerender: false,
						});

						tool_data.line_data.weight = tool_options.drawing.effective_line_weight();
						tool_data.line_data.editing_layer = Some(layer);
						tool_options.drawing.apply_fill_to_new_layer(layer, global_tool_data, responses);
						tool_options.drawing.apply_stroke_to_new_layer(layer, global_tool_data, responses);
						tool_options.drawing.apply_stroke_order_to_new_layer(layer, responses);
					}
					ShapeType::Line => {
						let viewport_drag_start = tool_data.data.viewport_drag_start(document);
						responses.add(GraphOperationMessage::TransformSet {
							layer,
							transform: DAffine2::from_scale_angle_translation(DVec2::ONE, 0., viewport_drag_start),
							transform_in: TransformIn::Viewport,
							skip_rerender: false,
						});

						tool_data.line_data.weight = tool_options.drawing.effective_line_weight();
						tool_data.line_data.editing_layer = Some(layer);
						tool_options.drawing.apply_stroke_to_new_layer(layer, global_tool_data, responses);
					}
				}

				tool_data.data.layer = Some(layer);

				responses.add(NodeGraphMessage::RunDocumentGraph);

				if placing {
					tool_data.data.centered_by_default = tool_data.current_shape.centered_when_clicked();
					ShapeToolFsmState::Placing(tool_data.current_shape)
				} else {
					ShapeToolFsmState::Drawing(tool_data.current_shape)
				}
			}
			(ShapeToolFsmState::Drawing(shape) | ShapeToolFsmState::Placing(shape), ShapeToolMessage::PointerMove { modifier }) => {
				let layer_exists = |layer: &LayerNodeIdentifier| document.network_interface.document_network().nodes.contains_key(&layer.to_node());
				let Some(layer) = tool_data.data.layer.filter(layer_exists) else {
					cancel_drag(tool_data, snap_session, responses);
					return ShapeToolFsmState::Ready(shape);
				};

				let view = SnapView::new(document, *document_id, input);
				match tool_data.current_shape {
					ShapeType::Polygon => Polygon::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Star => Star::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Heart => Heart::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Circle => Circle::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Arc => Arc::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Spiral => Spiral::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Grid => Grid::update_shape(view, snap_session, layer, tool_options.grid_type, tool_data, modifier, responses),
					ShapeType::Arrow => Arrow::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Line => Line::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Rectangle => Rectangle::update_shape(view, snap_session, layer, tool_data, modifier, responses),
					ShapeType::Ellipse => Ellipse::update_shape(view, snap_session, layer, tool_data, modifier, responses),
				}

				if matches!(self, ShapeToolFsmState::Placing(_)) {
					return self;
				}

				// Auto-panning
				let messages = [ShapeToolMessage::PointerOutsideViewport { modifier }.into(), ShapeToolMessage::PointerMove { modifier }.into()];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				self
			}
			(
				ShapeToolFsmState::DraggingLineEndpoints
				| ShapeToolFsmState::ResizingBounds
				| ShapeToolFsmState::RotatingBounds
				| ShapeToolFsmState::SkewingBounds { .. }
				| ShapeToolFsmState::ModifyingGizmo,
				ShapeToolMessage::PointerMove { .. },
			) if !tool_data.dragged => self,
			(ShapeToolFsmState::DraggingLineEndpoints, ShapeToolMessage::PointerMove { modifier }) => {
				let Some(layer) = tool_data.line_data.editing_layer else {
					return ShapeToolFsmState::Ready(tool_data.current_shape);
				};

				if graph_modification_utils::get_arrow_id(layer, &document.network_interface).is_some() {
					Arrow::update_shape(SnapView::new(document, *document_id, input), snap_session, layer, tool_data, modifier, responses);
				} else {
					Line::update_shape(SnapView::new(document, *document_id, input), snap_session, layer, tool_data, modifier, responses);
				}

				// Auto-panning
				let messages = [ShapeToolMessage::PointerOutsideViewport { modifier }.into(), ShapeToolMessage::PointerMove { modifier }.into()];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				self
			}
			(ShapeToolFsmState::ModifyingGizmo, ShapeToolMessage::PointerMove { .. }) => {
				let drag_start = tool_data.data.viewport_drag_start(document);
				tool_data.gizmo_manager.handle_update(drag_start, SnapView::new(document, *document_id, input), snap_session, responses);

				responses.add(OverlaysMessage::Draw);

				ShapeToolFsmState::ModifyingGizmo
			}
			(ShapeToolFsmState::ResizingBounds, ShapeToolMessage::PointerMove { modifier }) => {
				if let Some(bounds) = &mut tool_data.bounding_box_manager {
					let messages = [ShapeToolMessage::PointerOutsideViewport { modifier }.into(), ShapeToolMessage::PointerMove { modifier }.into()];
					resize_bounds(
						SnapView::new(document, *document_id, input),
						snap_session,
						responses,
						bounds,
						&mut tool_data.layers_dragging,
						input.keyboard.key(modifier[0]),
						input.keyboard.key(modifier[1]),
						ToolType::Shape,
					);
					tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);
				}

				responses.add(OverlaysMessage::Draw);
				ShapeToolFsmState::ResizingBounds
			}
			(ShapeToolFsmState::RotatingBounds, ShapeToolMessage::PointerMove { modifier }) => {
				if let Some(bounds) = &mut tool_data.bounding_box_manager {
					rotate_bounds(
						SnapView::new(document, *document_id, input),
						snap_session,
						responses,
						bounds,
						&mut tool_data.layers_dragging,
						tool_data.data.drag_start,
						input.keyboard.key(modifier[1]),
						ToolType::Shape,
					);
				}

				ShapeToolFsmState::RotatingBounds
			}
			(ShapeToolFsmState::SkewingBounds { skew }, ShapeToolMessage::PointerMove { .. }) => {
				if let Some(bounds) = &mut tool_data.bounding_box_manager {
					skew_bounds(
						SnapView::new(document, *document_id, input),
						snap_session,
						responses,
						bounds,
						input.keyboard.key(skew),
						&mut tool_data.layers_dragging,
						ToolType::Shape,
					);
				}

				ShapeToolFsmState::SkewingBounds { skew }
			}

			(_, ShapeToolMessage::PointerMove { .. }) => {
				let dragging_bounds = tool_data
					.bounding_box_manager
					.as_mut()
					.and_then(|bounding_box| bounding_box.check_selected_edges(input.mouse.position))
					.is_some();

				let cursor = tool_data.bounding_box_manager.as_ref().map_or(MouseCursorIcon::Crosshair, |bounds| {
					let cursor = bounds.get_cursor(input, true, dragging_bounds, Some(tool_data.skew_edge));
					if cursor == MouseCursorIcon::Default { MouseCursorIcon::Crosshair } else { cursor }
				});

				if tool_data.cursor != cursor {
					tool_data.cursor = cursor;
					responses.add(FrontendMessage::UpdateMouseCursor { cursor });
				}

				// Shows where a press would start a shape, unless the press would do something else instead.
				// Accel makes a press pass over a gizmo, and Control over the transform cage and a selected line's ends, as in `DragStart`.
				let press_drags_gizmo = !input.keyboard.key(Key::Accel) && tool_data.gizmo_manager.hovering_over_gizmo();
				let rotating_bounds = tool_data.bounding_box_manager.as_ref().is_some_and(|bounds| bounds.check_rotate(input.mouse.position));
				let press_edits_selection = !input.keyboard.key(Key::Control) && (dragging_bounds || rotating_bounds || tool_data.hovering_over_line_endpoint(document, input));
				if press_drags_gizmo || press_edits_selection {
					snap_session.forget();
				} else {
					let pointer = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);
					snap_session.snap_point(SnapView::new(document, *document_id, input), pointer, PointOptions::default());
				}

				responses.add(OverlaysMessage::Draw);
				self
			}
			(ShapeToolFsmState::ResizingBounds | ShapeToolFsmState::SkewingBounds { .. }, ShapeToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning
				if let Some(shift) = tool_data.auto_panning.shift_viewport(input, viewport, responses)
					&& let Some(bounds) = &mut tool_data.bounding_box_manager
				{
					bounds.center_of_transformation += shift;
					bounds.original_bound_transform.translation += shift;
				}

				self
			}
			(ShapeToolFsmState::Ready(_) | ShapeToolFsmState::Placing(_), ShapeToolMessage::PointerOutsideViewport { modifier }) => {
				let messages = [ShapeToolMessage::PointerOutsideViewport { modifier }.into(), ShapeToolMessage::PointerMove { modifier }.into()];
				tool_data.auto_panning.stop(&messages, responses);

				self
			}
			(_, ShapeToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning
				let _ = tool_data.auto_panning.shift_viewport(input, viewport, responses);
				self
			}
			(ShapeToolFsmState::Drawing(shape), ShapeToolMessage::DragStop) if !tool_data.dragged => {
				tool_data.data.centered_by_default = shape.centered_when_clicked();
				ShapeToolFsmState::Placing(shape)
			}
			(ShapeToolFsmState::Drawing(shape) | ShapeToolFsmState::Placing(shape), ShapeToolMessage::DragStop) => {
				if tool_data.place_circle_point(document, input, snap_session) {
					responses.add(ToolMessage::UpdateHints);
					return ShapeToolFsmState::Placing(shape);
				}

				finish_drag(tool_data, document, input, snap_session, responses);
				ShapeToolFsmState::Ready(shape)
			}
			(
				ShapeToolFsmState::DraggingLineEndpoints
				| ShapeToolFsmState::ResizingBounds
				| ShapeToolFsmState::RotatingBounds
				| ShapeToolFsmState::SkewingBounds { .. }
				| ShapeToolFsmState::ModifyingGizmo,
				ShapeToolMessage::DragStop,
			) => {
				if tool_data.dragged {
					finish_drag(tool_data, document, input, snap_session, responses);
				} else {
					cancel_drag(tool_data, snap_session, responses);
					responses.add(ShapeToolMessage::StartPlacing);
				}

				ShapeToolFsmState::Ready(tool_data.current_shape)
			}
			(
				ShapeToolFsmState::Drawing(_)
				| ShapeToolFsmState::Placing(_)
				| ShapeToolFsmState::DraggingLineEndpoints
				| ShapeToolFsmState::ResizingBounds
				| ShapeToolFsmState::RotatingBounds
				| ShapeToolFsmState::SkewingBounds { .. }
				| ShapeToolFsmState::ModifyingGizmo,
				ShapeToolMessage::Abort,
			) => {
				cancel_drag(tool_data, snap_session, responses);
				ShapeToolFsmState::Ready(tool_data.current_shape)
			}
			(_, ShapeToolMessage::WorkingColorChanged) => {
				responses.add(ShapeToolMessage::UpdateOptions {
					options: ShapeOptionsUpdate::WorkingColorsChanged,
				});
				self
			}
			// The Line, Rectangle, and Ellipse tools set their own shape (without updating options.shape_type)
			(_, ShapeToolMessage::SetShape { shape }) => switch_shape(self, shape, tool_data, document, snap_session, responses),
			// Returning to the Shape tool from one of those draws the dropdown's shape again
			(_, ShapeToolMessage::SyncShapeWithOptions) => switch_shape(self, tool_options.shape_type, tool_data, document, snap_session, responses),
			(_, ShapeToolMessage::HideShapeTypeWidget { hide }) => {
				tool_data.hide_shape_option_widget = hide;
				responses.add(ToolMessage::RefreshToolOptions);
				self
			}
			_ => self,
		}
	}

	fn update_hints(&self, _document: &DocumentMessageHandler, _responses: &mut VecDeque<Message>) {
		// Moved logic to update_dynamic_hints
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::Crosshair });
	}
}

/// Ends a drag without keeping anything it changed.
fn cancel_drag(tool_data: &mut ShapeToolData, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
	responses.add(DocumentMessage::AbortTransaction);
	clean_up_drag(tool_data, snap_session, responses);
}

/// Ends a drag keeping what it changed, unless it ended where it was pressed.
fn finish_drag(tool_data: &mut ShapeToolData, document: &DocumentMessageHandler, input: &InputPreprocessorMessageHandler, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
	input.mouse.finish_transaction(tool_data.viewport_press_position(document), responses);
	clean_up_drag(tool_data, snap_session, responses);
}

fn clean_up_drag(tool_data: &mut ShapeToolData, snap_session: &mut SnapSession, responses: &mut VecDeque<Message>) {
	tool_data.circle_second_point = None;
	tool_data.data.cleanup();
	snap_session.end_gesture();
	responses.add(OverlaysMessage::Draw);
	tool_data.line_data.dragging_endpoint = None;
	tool_data.line_data.editing_layer = None;

	tool_data.gizmo_manager.handle_cleanup();

	if let Some(bounds) = &mut tool_data.bounding_box_manager {
		bounds.original_transforms.clear();
	}

	tool_data.cursor = MouseCursorIcon::Crosshair;
	responses.add(FrontendMessage::UpdateMouseCursor { cursor: MouseCursorIcon::Crosshair });
}

/// Switches to drawing another shape. Mid-drag, this cancels the drag as changing tools does, unless the shape is the one already being drawn, whose key is ignored as other tools ignore their own.
fn switch_shape(
	state: ShapeToolFsmState,
	shape: ShapeType,
	tool_data: &mut ShapeToolData,
	document: &DocumentMessageHandler,
	snap_session: &mut SnapSession,
	responses: &mut VecDeque<Message>,
) -> ShapeToolFsmState {
	if !matches!(state, ShapeToolFsmState::Ready(_)) {
		if shape == tool_data.current_shape {
			return state;
		}
		cancel_drag(tool_data, snap_session, responses);
	}

	tool_data.current_shape = shape;
	update_dynamic_hints(&ShapeToolFsmState::Ready(shape), document, responses, tool_data);
	ShapeToolFsmState::Ready(shape)
}

fn update_dynamic_hints(state: &ShapeToolFsmState, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>, tool_data: &ShapeToolData) {
	let hint_data = match state {
		ShapeToolFsmState::Ready(_) => {
			let mut hint_groups = match tool_data.current_shape {
				ShapeType::Polygon | ShapeType::Star => vec![
					HintGroup(vec![
						HintInfo::mouse(MouseMotion::LmbDrag, "Draw Polygon"),
						HintInfo::keys([Key::Shift], "Constrain Regular").prepend_plus(),
						HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
					]),
					HintGroup(vec![HintInfo::multi_keys([[Key::BracketLeft], [Key::BracketRight]], "Decrease/Increase Sides")]),
				],
				ShapeType::Heart => vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Draw Heart"),
					HintInfo::keys([Key::Shift], "Constrain Regular").prepend_plus(),
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
				])],
				ShapeType::Circle => vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Draw Circle"),
					HintInfo::keys([Key::Alt], "Through Points").prepend_plus(),
				])],
				ShapeType::Arc => vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Draw Arc"),
					HintInfo::keys([Key::Shift], "Constrain Arc").prepend_plus(),
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
				])],
				ShapeType::Spiral => vec![
					HintGroup(vec![
						HintInfo::mouse(MouseMotion::LmbDrag, "Draw Spiral"),
						HintInfo::keys([Key::Shift], "Constrain Regular").prepend_plus(),
						HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
					]),
					HintGroup(vec![HintInfo::multi_keys([[Key::BracketLeft], [Key::BracketRight]], "Decrease/Increase Turns")]),
				],
				ShapeType::Grid => vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Draw Grid"),
					HintInfo::keys([Key::Shift], "Constrain Regular").prepend_plus(),
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
				])],
				ShapeType::Arrow => vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Draw Arrow"),
					HintInfo::keys([Key::Shift], "15° Increments").prepend_plus(),
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
					HintInfo::keys([Key::Control], "Lock Angle").prepend_plus(),
				])],
				ShapeType::Line => vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Draw Line"),
					HintInfo::keys([Key::Shift], "15° Increments").prepend_plus(),
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
					HintInfo::keys([Key::Control], "Lock Angle").prepend_plus(),
				])],
				ShapeType::Rectangle => vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Draw Rectangle"),
					HintInfo::keys([Key::Shift], "Constrain Square").prepend_plus(),
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
				])],
				ShapeType::Ellipse => vec![HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Draw Ellipse"),
					HintInfo::keys([Key::Shift], "Constrain Circular").prepend_plus(),
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
				])],
			};
			hint_groups.push(HintGroup(vec![HintInfo::mouse(MouseMotion::Lmb, "Draw in Two Clicks")]));
			hint_groups.push(snapping_hints(document));
			HintData(hint_groups)
		}
		ShapeToolFsmState::Drawing(shape) | ShapeToolFsmState::Placing(shape) => {
			let mut common_hint_group = vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])];
			let placing = matches!(state, ShapeToolFsmState::Placing(_));
			let places_third_point = tool_data.circle_second_point.is_some();
			if places_third_point {
				common_hint_group.push(HintGroup(vec![
					HintInfo::mouse(MouseMotion::Lmb, "Place Third Point"),
					HintInfo::mouse(MouseMotion::Lmb, "Second Point Again: Use as Diameter"),
				]));
			} else if placing {
				common_hint_group.push(HintGroup(vec![HintInfo::mouse(MouseMotion::Lmb, "Place Point")]));
			}

			let center_label = if placing && shape.centered_when_clicked() { "From Corner" } else { "From Center" };
			let tool_hint_group = match shape {
				ShapeType::Polygon | ShapeType::Star | ShapeType::Heart | ShapeType::Arc | ShapeType::Spiral | ShapeType::Grid => {
					HintGroup(vec![HintInfo::keys([Key::Shift], "Constrain Regular"), HintInfo::keys([Key::Alt], center_label)])
				}
				ShapeType::Circle if places_third_point => HintGroup(vec![]),
				ShapeType::Circle => HintGroup(vec![HintInfo::keys([Key::Alt], "Through Points")]),
				ShapeType::Arrow => HintGroup(vec![
					HintInfo::keys([Key::Shift], "15° Increments"),
					HintInfo::keys([Key::Alt], "From Center"),
					HintInfo::keys([Key::Control], "Lock Angle"),
				]),
				ShapeType::Line => HintGroup(vec![
					HintInfo::keys([Key::Shift], "15° Increments"),
					HintInfo::keys([Key::Alt], "From Center"),
					HintInfo::keys([Key::Control], "Lock Angle"),
				]),
				ShapeType::Rectangle => HintGroup(vec![HintInfo::keys([Key::Shift], "Constrain Square"), HintInfo::keys([Key::Alt], "From Center")]),
				ShapeType::Ellipse => HintGroup(vec![HintInfo::keys([Key::Shift], "Constrain Circular"), HintInfo::keys([Key::Alt], "From Center")]),
			};

			if !tool_hint_group.0.is_empty() {
				common_hint_group.push(tool_hint_group);
			}

			if matches!(shape, ShapeType::Polygon | ShapeType::Star) {
				common_hint_group.push(HintGroup(vec![HintInfo::multi_keys([[Key::BracketLeft], [Key::BracketRight]], "Decrease/Increase Sides")]));
			}

			if matches!(shape, ShapeType::Spiral) {
				common_hint_group.push(HintGroup(vec![HintInfo::multi_keys([[Key::BracketLeft], [Key::BracketRight]], "Decrease/Increase Turns")]));
			}

			common_hint_group.push(snapping_hints(document));
			HintData(common_hint_group)
		}
		ShapeToolFsmState::DraggingLineEndpoints => HintData(vec![
			HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
			HintGroup(vec![
				HintInfo::keys([Key::Shift], "15° Increments"),
				HintInfo::keys([Key::Alt], "From Center"),
				HintInfo::keys([Key::Control], "Lock Angle"),
			]),
			snapping_hints(document),
		]),
		ShapeToolFsmState::ResizingBounds => HintData(vec![
			HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
			HintGroup(vec![HintInfo::keys([Key::Alt], "From Pivot"), HintInfo::keys([Key::Shift], "Preserve Aspect Ratio")]),
			snapping_hints(document),
		]),
		ShapeToolFsmState::RotatingBounds => HintData(vec![
			HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
			HintGroup(vec![HintInfo::keys([Key::Shift], "15° Increments")]),
			snapping_hints(document),
		]),
		ShapeToolFsmState::SkewingBounds { .. } => HintData(vec![
			HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
			HintGroup(vec![HintInfo::keys([Key::Control], "Unlock Slide")]),
			snapping_hints(document),
		]),
		ShapeToolFsmState::ModifyingGizmo => HintData(vec![
			HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
			snapping_hints(document),
		]),
	};
	hint_data.send_layout(responses);
}

#[cfg(test)]
mod test_shape_tool {
	use super::ShapeOptionsUpdate;
	use crate::consts::{HEART_ANGLE_HANDLE_DISTANCE, HEART_SLIDER_DRAG_DISTANCE};
	use crate::messages::layout::utility_types::layout_widget::LayoutTarget;
	use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
	use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
	use crate::messages::portfolio::document::utility_types::misc::{GridSnapping, GridType};
	use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
	use crate::messages::tool::common_functionality::graph_modification_utils::{self, get_arc_id};
	use crate::messages::tool::common_functionality::shapes::shape_utility::{
		ShapeType, arc_end_points, extract_arc_parameters, extract_circle_radius, extract_heart_parameters, extract_spiral_parameters, extract_star_parameters, regular_polygon_points,
		star_vertex_position,
	};
	use crate::messages::tool::common_functionality::shapes::spiral_shape::calculate_spiral_endpoints;
	use crate::messages::tool::common_functionality::snap_session::Kind;
	use crate::test_utils::test_prelude::*;
	use glam::DAffine2;
	use graph_craft::document::NodeInput;
	use graph_craft::document::value::TaggedValue;
	use graphene_std::vector::algorithms::shapes::{SpiralCurve, heart_bezpath};
	use graphene_std::vector::generator_nodes::arc;
	use graphene_std::vector::misc::{SpiralType, point_to_dvec2};
	use kurbo::{Affine, CubicBez, ParamCurve, PathEl, PathSeg};
	use std::f64::consts::{PI, TAU};

	/// The anchors a layer draws, in document space, counting the one a closed path returns to only once.
	fn drawn_anchors(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> Vec<DVec2> {
		let metadata = editor.active_document().metadata();
		let to_document = metadata.transform_to_document_as_rendered(layer);
		let anchor = |element: &PathEl| match *element {
			PathEl::MoveTo(point) | PathEl::LineTo(point) => Some(to_document.transform_point2(DVec2::new(point.x, point.y))),
			_ => None,
		};

		let mut anchors: Vec<DVec2> = Vec::new();
		for position in metadata.layer_outline(layer).flat_map(|path| path.elements().iter().filter_map(anchor).collect::<Vec<_>>()) {
			if !anchors.iter().any(|anchor| anchor.distance(position) < 1e-9) {
				anchors.push(position);
			}
		}
		anchors
	}

	fn assert_has_anchor_at(anchors: &[DVec2], expected: DVec2) {
		let nearest = anchors.iter().map(|anchor| anchor.distance(expected)).reduce(f64::min);
		assert!(
			nearest.is_some_and(|nearest| nearest < 1e-6),
			"no anchor at {expected}, the nearest being {nearest:?} away among {anchors:?}"
		);
	}

	/// Presses the Shape tool at a viewport position, set to draw a shape.
	async fn press_drawing(editor: &mut EditorTestUtils, shape: ShapeType, position: DVec2, modifier_keys: ModifierKeys) {
		editor.select_tool(ToolType::Shape).await;
		editor
			.handle_message(ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::ShapeType(shape),
			})
			.await;
		editor.move_mouse(position.x, position.y, modifier_keys, MouseKeys::empty()).await;
		editor.left_mousedown(position.x, position.y, modifier_keys).await;
	}

	/// Draws a shape, and checks before letting go that the points it snapped by are where its anchors are drawn. Returns the shape's layer.
	async fn draw_checking_shape_points(editor: &mut EditorTestUtils, shape: ShapeType, from: DVec2, to: DVec2, modifier_keys: ModifierKeys, point_count: usize) -> LayerNodeIdentifier {
		press_drawing(editor, shape, from, modifier_keys).await;
		editor.move_mouse(to.x, to.y, modifier_keys, MouseKeys::LEFT).await;

		let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
		let shown = session.shown().expect("drawing should have tried to snap");
		let predicted = shown.features[..point_count].to_vec();
		let layer = editor.get_selected_layer().await.expect("the shape being drawn should be selected");

		let anchors = drawn_anchors(editor, layer);
		assert_eq!(anchors.len(), point_count, "the shape draws {anchors:?}");
		for point in predicted {
			assert_has_anchor_at(&anchors, point);
		}

		editor.left_mouseup(to.x, to.y, modifier_keys).await;
		layer
	}

	#[tokio::test]
	async fn a_rectangle_resized_by_the_corner_of_its_cage_to_near_a_corner_of_another_meets_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 200., 180.).await;
		editor.draw_rect(300., 300., 360., 350.).await;
		let layer = editor.get_selected_layer().await.expect("the rectangle drawn last should be selected");

		// Drawing the overlays lays the cage around the rectangle, and its top left corner is brought a few pixels from the other's bottom right corner
		editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;
		let (corner, pointer) = (DVec2::new(300., 300.), DVec2::new(203., 178.));
		editor.move_mouse(corner.x, corner.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(corner.x, corner.y, ModifierKeys::empty()).await;
		editor.move_mouse(pointer.x, pointer.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;

		let [min, max] = editor.active_document().metadata().bounding_box_viewport(layer).expect("the rectangle should have a bounding box");
		let expected = [DVec2::new(200., 180.), DVec2::new(360., 350.)];
		assert!(
			min.distance(expected[0]) < 1e-6 && max.distance(expected[1]) < 1e-6,
			"the rectangle spans {min} to {max} rather than {expected:?}"
		);
	}

	#[tokio::test]
	async fn the_points_a_polygon_snaps_by_are_where_its_vertices_are_drawn_however_it_is_dragged() {
		for (from, to, modifier_keys) in [
			(DVec2::new(300., 300.), DVec2::new(380., 340.), ModifierKeys::empty()),
			(DVec2::new(380., 340.), DVec2::new(300., 300.), ModifierKeys::empty()),
			(DVec2::new(340., 320.), DVec2::new(380., 345.), ModifierKeys::ALT),
		] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			draw_checking_shape_points(&mut editor, ShapeType::Polygon, from, to, modifier_keys, 5).await;
		}
	}

	#[tokio::test]
	async fn the_points_a_star_snaps_by_are_where_its_points_are_drawn_however_it_is_dragged() {
		for (from, to, modifier_keys) in [
			(DVec2::new(300., 300.), DVec2::new(380., 340.), ModifierKeys::empty()),
			(DVec2::new(380., 340.), DVec2::new(300., 300.), ModifierKeys::empty()),
			(DVec2::new(340., 320.), DVec2::new(380., 345.), ModifierKeys::ALT),
		] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			draw_checking_shape_points(&mut editor, ShapeType::Star, from, to, modifier_keys, 10).await;
		}
	}

	#[tokio::test]
	async fn an_odd_polygon_or_star_dragged_upward_is_drawn_flipped_to_point_down() {
		for (shape, point_count) in [(ShapeType::Polygon, 5), (ShapeType::Star, 10)] {
			for (from, to, flipped) in [(DVec2::new(300., 300.), DVec2::new(380., 380.), false), (DVec2::new(300., 380.), DVec2::new(380., 300.), true)] {
				let mut editor = EditorTestUtils::create();
				editor.new_document().await;
				let layer = draw_checking_shape_points(&mut editor, shape, from, to, ModifierKeys::empty(), point_count).await;

				// The tip of an upright shape is in the middle of the top of its box, and a flipped one's is in the middle of the bottom
				let tip = DVec2::new(340., if flipped { 380. } else { 300. });
				assert_has_anchor_at(&drawn_anchors(&editor, layer), tip);
			}
		}
	}

	/// Where the second vertex of a pentagon dragged out from `start` lands for a pointer at `pointer`, in the viewport.
	fn second_vertex(start: DVec2, pointer: DVec2) -> DVec2 {
		let vertex = regular_polygon_points(5)[1];
		start + (pointer - start) * (DVec2::ONE + vertex) / 2.
	}

	#[tokio::test]
	async fn a_polygon_drawn_with_a_vertex_near_a_corner_of_a_rectangle_puts_that_vertex_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(500., 200., 560., 260.).await;

		// The pointer is put where the pentagon's second vertex comes a few pixels from the rectangle's top left corner
		let (start, corner) = (DVec2::new(300., 100.), DVec2::new(500., 200.));
		let vertex = regular_polygon_points(5)[1];
		let pointer = start + (corner + DVec2::new(3., -2.) - start) * 2. / (DVec2::ONE + vertex);
		assert!(second_vertex(start, pointer).distance(corner + DVec2::new(3., -2.)) < 1e-9);

		let layer = draw_checking_shape_points(&mut editor, ShapeType::Polygon, start, pointer, ModifierKeys::empty(), 5).await;

		assert_has_anchor_at(&drawn_anchors(&editor, layer), corner);
	}

	#[tokio::test]
	async fn a_polygon_drawn_with_only_the_corner_of_its_box_near_a_corner_of_a_rectangle_does_not_snap() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(500., 200., 560., 260.).await;

		// The box around the pentagon is not drawn, so its corner a few pixels from the rectangle's top left corner catches nothing
		let (start, pointer) = (DVec2::new(400., 110.), DVec2::new(503., 198.));
		let layer = draw_checking_shape_points(&mut editor, ShapeType::Polygon, start, pointer, ModifierKeys::empty(), 5).await;

		let anchors = drawn_anchors(&editor, layer);
		let (center, half_size) = ((start + pointer) / 2., (pointer - start) / 2.);
		for vertex in regular_polygon_points(5) {
			assert_has_anchor_at(&anchors, center + vertex * half_size);
		}
	}

	#[tokio::test]
	async fn on_the_grid_the_box_a_polygon_is_drawn_in_has_its_corners_on_grid_points() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.grid_snapping = true;

		press_drawing(&mut editor, ShapeType::Polygon, DVec2::new(300.3, 300.7), ModifierKeys::empty()).await;
		editor.move_mouse(357.3, 343.7, ModifierKeys::empty(), MouseKeys::LEFT).await;
		let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
		let far_corner = session.shown_position().expect("drawing should have tried to snap");
		let layer = editor.get_selected_layer().await.expect("the polygon being drawn should be selected");
		editor.left_mouseup(357.3, 343.7, ModifierKeys::empty()).await;

		// The vertices of a regular polygon average out to its center, which is halfway between the corners of its box
		let anchors = drawn_anchors(&editor, layer);
		let center = anchors.iter().sum::<DVec2>() / anchors.len() as f64;
		let near_corner = center * 2. - far_corner;

		let document = editor.active_document();
		let state = &document.snapping_state;
		let GridType::Rectangular { spacing } = state.grid.grid_type else {
			panic!("the default grid should be rectangular")
		};
		let spacing = GridSnapping::compute_rectangle_spacing(spacing, &document.document_ptz).expect("the default grid should be usable");
		for corner in [near_corner, far_corner] {
			let steps = (corner - state.grid.origin) / spacing;
			assert!((steps - steps.round()).abs().max_element() < 1e-6, "the corner at {corner} is {steps} grid steps");
		}
	}

	/// Takes hold of the cage of the selected layer, once drawing the overlays has laid it out, and drags it between two viewport positions.
	async fn drag_cage(editor: &mut EditorTestUtils, from: DVec2, to: DVec2) {
		editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;
		editor.move_mouse(from.x, from.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(from.x, from.y, ModifierKeys::empty()).await;
		editor.move_mouse(to.x, to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(to.x, to.y, ModifierKeys::empty()).await;
	}

	fn assert_bounds(editor: &EditorTestUtils, layer: LayerNodeIdentifier, expected: [DVec2; 2]) {
		let [min, max] = editor.active_document().metadata().bounding_box_viewport(layer).expect("the rectangle should have a bounding box");
		assert!(
			min.distance(expected[0]) < 1e-6 && max.distance(expected[1]) < 1e-6,
			"the rectangle spans {min} to {max} rather than {expected:?}"
		);
	}

	#[tokio::test]
	async fn a_rectangle_turned_by_its_cage_until_its_corner_nears_an_anchor_in_its_path_lands_with_the_corner_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(312., 446., 322., 456.).await;
		editor.draw_rect(290., 270., 410., 430.).await;
		let layer = editor.get_selected_layer().await.expect("the rectangle drawn last should be selected");

		// The turn with a cosine of 0.6 and a sine of 0.8 carries the bottom right corner onto the other's top right corner, and the pointer stops two degrees short
		let (middle, grip) = (DVec2::new(350., 350.), DVec2::new(424., 444.));
		let pointer = middle + DVec2::from_angle(DVec2::new(0.6, 0.8).to_angle() - 2_f64.to_radians()).rotate(grip - middle);
		drag_cage(&mut editor, grip, pointer).await;

		// The turned corners lie a hundred from the middle to either side, and 96 above and below
		assert_bounds(&editor, layer, [DVec2::new(250., 254.), DVec2::new(450., 446.)]);
	}

	#[tokio::test]
	async fn a_rectangle_skewed_by_its_cage_until_a_corner_nears_a_corner_of_another_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(480., 260., 520., 300.).await;
		editor.draw_rect(300., 300., 420., 380.).await;
		let layer = editor.get_selected_layer().await.expect("the rectangle drawn last should be selected");

		// The skew handle beside the middle of the top edge brings the top right corner to three pixels short of the other's bottom left corner
		let handle = DVec2::new(370.5, 300.);
		drag_cage(&mut editor, handle, handle + DVec2::new(57., 5.)).await;

		assert_bounds(&editor, layer, [DVec2::new(300., 300.), DVec2::new(480., 380.)]);
	}

	#[tokio::test]
	async fn pressing_semicolon_while_drawing_says_what_pressing_it_again_would_do() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		press_drawing(&mut editor, ShapeType::Ellipse, DVec2::new(100., 100.), ModifierKeys::empty()).await;
		editor.move_mouse(200., 200., ModifierKeys::empty(), MouseKeys::LEFT).await;

		for label in ["Enable Snapping", "Disable Snapping"] {
			let (key, modifier_keys, key_repeat, time) = (Key::Semicolon, ModifierKeys::empty(), false, None);
			let sent = editor.handle_message(InputPreprocessorMessage::KeyDown { key, modifier_keys, key_repeat, time }).await;
			let latest_hints = sent.iter().rev().find_map(|message| match message {
				FrontendMessage::UpdateLayout {
					layout_target: LayoutTarget::StatusBarHints,
					diff,
				} => Some(format!("{diff:?}")),
				_ => None,
			});
			assert!(latest_hints.is_some_and(|hints| hints.contains(label)), "the hints should say {label}");

			editor.key_up(key, modifier_keys).await;
		}
	}

	/// Draws a shape between two viewport positions, and returns its layer.
	async fn draw_shape(editor: &mut EditorTestUtils, shape: ShapeType, from: DVec2, to: DVec2) -> LayerNodeIdentifier {
		press_drawing(editor, shape, from, ModifierKeys::empty()).await;
		editor.move_mouse(to.x, to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(to.x, to.y, ModifierKeys::empty()).await;
		editor.get_selected_layer().await.expect("the shape drawn should be selected")
	}

	/// Takes hold of a gizmo's handle at a viewport position, once drawing the overlays has found it under the pointer, and drags it along a path without letting go.
	async fn drag_gizmo_handle(editor: &mut EditorTestUtils, handle: DVec2, path: &[DVec2]) {
		editor.move_mouse(handle.x, handle.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;
		editor.left_mousedown(handle.x, handle.y, ModifierKeys::empty()).await;
		for position in path {
			editor.move_mouse(position.x, position.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		}
	}

	fn engaged_kinds(editor: &EditorTestUtils) -> Vec<Kind> {
		let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
		let shown = session.shown().expect("the gizmo should have tried to snap");
		shown.outcome.engaged_candidates().map(|candidate| candidate.key.kind).collect()
	}

	#[tokio::test]
	async fn an_arc_with_its_end_dragged_to_a_few_degrees_from_a_right_angle_sweeps_a_right_angle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;

		// The end of the arc, which sweeps 270° from its start, is carried around the center by way of 180° to 93°
		let document = editor.active_document();
		let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
		let center = document.metadata().transform_to_viewport(layer).transform_point2(DVec2::ZERO);
		let at_sweep = |degrees: f64| center + DVec2::from_angle(degrees.to_radians()) * end.distance(center);
		drag_gizmo_handle(&mut editor, end, &[at_sweep(180.), at_sweep(93.)]).await;

		let (_, _, sweep, _) = extract_arc_parameters(Some(layer), editor.active_document()).expect("the arc should have its parameters");
		assert!((sweep - 90.).abs() < 1e-9, "the arc sweeps {sweep}°");
		assert_eq!(engaged_kinds(&editor), vec![Kind::RightAngle]);

		editor.left_mouseup(at_sweep(93.).x, at_sweep(93.).y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_star_with_its_inner_radius_dragged_near_the_one_giving_right_angled_tips_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Star, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;

		let document = editor.active_document();
		let (sides, outer_radius, inner_radius) = extract_star_parameters(Some(layer), document).expect("the star should have its parameters");
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let handle = star_vertex_position(to_viewport, 1, sides, outer_radius, inner_radius);

		// A tip is right-angled where the inner vertices on either side lie at right angles from it, which takes this inner radius
		let half_point = PI / sides as f64;
		let right_angled = outer_radius / (half_point.sin() + half_point.cos());

		// The inner vertex is drawn out along its spoke to a radius one and a half short of that
		let spoke = star_vertex_position(DAffine2::IDENTITY, 1, sides, 1., 1.);
		let pointer = to_viewport.transform_point2(spoke * (right_angled - 1.5));
		drag_gizmo_handle(&mut editor, handle, &[pointer]).await;

		let (_, _, dragged) = extract_star_parameters(Some(layer), editor.active_document()).expect("the star should have its parameters");
		assert!((dragged - right_angled).abs() < 1e-9, "the inner radius is {dragged} rather than {right_angled}");
		assert_eq!(engaged_kinds(&editor), vec![Kind::RightAngle]);

		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_circle_with_its_radius_dragged_near_that_of_another_circle_comes_to_the_same_radius() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let other = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(140., 140.), DVec2::new(180., 140.)).await;
		let layer = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(330., 330.), DVec2::new(360., 330.)).await;

		// The rim of the smaller circle is taken hold of on its right and drawn out to one and a half short of the other's radius
		let document = editor.active_document();
		let radius_of = |layer: LayerNodeIdentifier, document: &DocumentMessageHandler| extract_circle_radius(layer, document).expect("the circle should have a radius");
		let (radius, other_radius) = (radius_of(layer, document), radius_of(other, document));
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let (rim, pointer) = (to_viewport.transform_point2(DVec2::X * radius), to_viewport.transform_point2(DVec2::X * (other_radius - 1.5)));
		drag_gizmo_handle(&mut editor, rim, &[pointer]).await;

		let dragged = radius_of(layer, editor.active_document());
		assert!((dragged - other_radius).abs() < 1e-9, "the radius is {dragged} rather than {other_radius}");
		assert_eq!(engaged_kinds(&editor), vec![Kind::EqualRadius]);

		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_spiral_with_its_end_turned_to_just_short_of_a_whole_number_of_turns_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Spiral, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;

		let document = editor.active_document();
		let turns_of = |document: &DocumentMessageHandler| extract_spiral_parameters(layer, document).expect("the spiral should have its parameters").4;
		let turns = turns_of(document);
		let whole = turns.floor() + 1.;
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let end = calculate_spiral_endpoints(layer, document, to_viewport, TAU).expect("the spiral should have an end");
		let center = to_viewport.transform_point2(DVec2::ZERO);

		// The end is carried around the center in four steps to a hundredth of a turn short of the next whole number of turns
		let step = (whole - 0.01 - turns) * 360. / 4.;
		let path: Vec<DVec2> = (1..=4).map(|i| center + DVec2::from_angle(-(step * i as f64).to_radians()).rotate(end - center)).collect();
		drag_gizmo_handle(&mut editor, end, &path).await;

		let dragged = turns_of(editor.active_document());
		assert!((dragged - whole).abs() < 1e-9, "the spiral has {dragged} turns rather than {whole}");
		assert_eq!(engaged_kinds(&editor), vec![Kind::WholeValue]);

		let last = path.last().copied().unwrap_or(end);
		editor.left_mouseup(last.x, last.y, ModifierKeys::empty()).await;
	}

	/// Takes hold of a spiral's start and draws the pointer out to 100 pixels from the center, then around it by a number of turns, which the start takes away.
	/// Returns where the pointer ends up, still pressed.
	async fn turn_spiral_start(editor: &mut EditorTestUtils, layer: LayerNodeIdentifier, turns_taken_away: f64) -> DVec2 {
		let document = editor.active_document();
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let start = calculate_spiral_endpoints(layer, document, to_viewport, 0.).expect("the spiral should have a start");
		let center = to_viewport.transform_point2(DVec2::ZERO);
		let out = center + (start - center).normalize_or(DVec2::X) * 100.;

		let step = turns_taken_away * 360. / 4.;
		let mut path = vec![out];
		path.extend((1..=4).map(|i| center + DVec2::from_angle(-(step * i as f64).to_radians()).rotate(out - center)));
		drag_gizmo_handle(editor, start, &path).await;

		path.last().copied().unwrap_or(out)
	}

	#[tokio::test]
	async fn a_spiral_with_its_start_turned_well_short_of_a_half_turn_keeps_the_turns_it_was_turned_to() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Spiral, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;
		let turns_of = |document: &DocumentMessageHandler| extract_spiral_parameters(layer, document).expect("the spiral should have its parameters").4;
		let turns = turns_of(editor.active_document());

		// A fifth of a turn from the nearest half turn is far beyond reach for a pointer circling 100 pixels out
		let free = turns.floor() - 0.3;
		let last = turn_spiral_start(&mut editor, layer, turns - free).await;

		let dragged = turns_of(editor.active_document());
		assert!((dragged - free).abs() < 1e-6, "the spiral has {dragged} turns rather than {free}");
		assert!(engaged_kinds(&editor).is_empty());

		editor.left_mouseup(last.x, last.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_spiral_with_its_start_turned_to_just_past_a_whole_number_of_turns_lands_on_it_and_marks_the_start_where_it_went() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Spiral, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;
		let turns_of = |document: &DocumentMessageHandler| extract_spiral_parameters(layer, document).expect("the spiral should have its parameters").4;
		let turns = turns_of(editor.active_document());

		let whole = turns.ceil() - 1.;
		let last = turn_spiral_start(&mut editor, layer, turns - (whole + 0.01)).await;

		let document = editor.active_document();
		let dragged = turns_of(document);
		assert!((dragged - whole).abs() < 1e-9, "the spiral has {dragged} turns rather than {whole}");
		assert_eq!(engaged_kinds(&editor), vec![Kind::WholeValue]);

		let to_viewport = document.metadata().transform_to_viewport(layer);
		let start = calculate_spiral_endpoints(layer, document, to_viewport, 0.).expect("the spiral should have a start");
		let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
		let marked = document.metadata().document_to_viewport.transform_point2(session.shown_position().expect("the snap should be shown"));
		assert!(marked.distance(start) < 1e-6, "the snap is marked at {marked} rather than at the start, {start}");

		editor.left_mouseup(last.x, last.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn on_a_flipped_canvas_an_arc_end_dragged_near_a_half_turn_sweeps_one_and_is_marked_where_it_went() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;
		editor.handle_message(NavigationMessage::CanvasFlip).await;

		// The end is carried around the arc in its own space, which the flip mirrors on screen
		let document = editor.active_document();
		let (radius, start_angle, _, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let at_sweep = |degrees: f64| to_viewport.transform_point2(DVec2::from_angle((start_angle + degrees).to_radians()) * radius);
		let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
		drag_gizmo_handle(&mut editor, end, &[at_sweep(225.), at_sweep(183.)]).await;

		// A half turn is no right angle
		let document = editor.active_document();
		let (_, _, sweep, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
		assert!((sweep - 180.).abs() < 1e-9, "the arc sweeps {sweep}°");
		assert_eq!(engaged_kinds(&editor), vec![Kind::AngleStep]);

		let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
		let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
		let marked = document.metadata().document_to_viewport.transform_point2(session.shown_position().expect("the snap should be shown"));
		assert!(marked.distance(end) < 1e-6, "the snap is marked at {marked} rather than at the end, {end}");

		editor.left_mouseup(at_sweep(183.).x, at_sweep(183.).y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_circle_with_its_radius_dragged_near_the_rim_of_a_stretched_arc_meets_that_rim_in_the_direction_it_is_pulled() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// Drawn twice as wide as it is tall, the arc reaches twice as far from its center across as it does up and down
		let arc = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(100., 100.), DVec2::new(300., 200.)).await;

		// With the arc left selected, the Shape tool would go on drawing arcs
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		let layer = draw_shape(&mut editor, ShapeType::Circle, DVec2::new(430., 430.), DVec2::new(460., 430.)).await;

		let document = editor.active_document();
		let (arc_radius, ..) = extract_arc_parameters(Some(arc), document).expect("the arc should have its parameters");
		let arc_to_document = document.metadata().transform_to_document(arc);
		let arc_rim = arc_to_document.transform_vector2(DVec2::X * arc_radius).length();

		// The circle's rim is taken hold of on its right and drawn out to one and a half short of how far the arc reaches across
		let radius = extract_circle_radius(layer, document).expect("the circle should have a radius");
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let (rim, pointer) = (to_viewport.transform_point2(DVec2::X * radius), to_viewport.transform_point2(DVec2::X * (arc_rim - 1.5)));
		drag_gizmo_handle(&mut editor, rim, &[pointer]).await;

		let dragged = extract_circle_radius(layer, editor.active_document()).expect("the circle should have a radius");
		assert!((dragged - arc_rim).abs() < 1e-9, "the radius is {dragged} rather than {arc_rim}");
		assert_eq!(engaged_kinds(&editor), vec![Kind::EqualRadius]);

		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_stretched_arc_with_its_end_dragged_a_few_degrees_from_a_half_turn_where_it_crosses_the_screen_slowest_sweeps_one() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(500., 400.)).await;

		let document = editor.active_document();
		let (radius, start_angle, _, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let at_sweep = |degrees: f64| to_viewport.transform_point2(DVec2::from_angle((start_angle + degrees).to_radians()) * radius);
		let (_, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");

		// Seven degrees short of a half turn, the end lies a hundred pixels from the center but only six pixels from where a half turn takes it
		drag_gizmo_handle(&mut editor, end, &[at_sweep(200.), at_sweep(173.)]).await;

		let (_, _, sweep, _) = extract_arc_parameters(Some(layer), editor.active_document()).expect("the arc should have its parameters");
		assert!((sweep - 180.).abs() < 1e-9, "the arc sweeps {sweep}°");
		assert_eq!(engaged_kinds(&editor), vec![Kind::AngleStep]);

		editor.left_mouseup(at_sweep(173.).x, at_sweep(173.).y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn an_arc_with_its_start_dragged_to_just_inside_a_larger_snap_angle_grows_to_it_and_keeps_its_far_end() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_shape(&mut editor, ShapeType::Arc, DVec2::new(300., 300.), DVec2::new(400., 400.)).await;

		// The arc sweeps two degrees short of a three-quarter turn
		let node_id = get_arc_id(layer, &editor.active_document().network_interface).expect("the arc should have its node");
		editor
			.handle_message(NodeGraphMessage::SetInput {
				input_connector: InputConnector::node(node_id, arc::SweepAngleInput),
				input: NodeInput::value(TaggedValue::Number(268.), false),
			})
			.await;
		editor.handle_message(NodeGraphMessage::RunDocumentGraph).await;

		let document = editor.active_document();
		let (radius, start_angle, _, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
		let (start, end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let at_angle = |degrees: f64| to_viewport.transform_point2(DVec2::from_angle((start_angle + degrees).to_radians()) * radius);

		// The start is carried along the arc and back to two degrees on, which shrinks the sweep to four short of the three-quarter turn
		drag_gizmo_handle(&mut editor, start, &[at_angle(30.), at_angle(2.)]).await;

		let document = editor.active_document();
		let (_, _, sweep, _) = extract_arc_parameters(Some(layer), document).expect("the arc should have its parameters");
		assert!((sweep - 270.).abs() < 1e-9, "the arc sweeps {sweep}°");
		assert_eq!(engaged_kinds(&editor), vec![Kind::RightAngle]);

		let (_, dragged_end) = arc_end_points(Some(layer), document).expect("the arc should have two ends");
		assert!(dragged_end.distance(end) < 1e-6, "the far end moved from {end} to {dragged_end}");

		editor.left_mouseup(at_angle(2.).x, at_angle(2.).y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_logarithmic_spiral_with_a_turn_taken_off_its_start_winds_as_tightly_as_before() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Shape).await;
		editor
			.handle_message(ShapeToolMessage::UpdateOptions {
				options: ShapeOptionsUpdate::SpiralType(SpiralType::Logarithmic),
			})
			.await;
		let layer = draw_shape(&mut editor, ShapeType::Spiral, DVec2::new(240., 240.), DVec2::new(360., 360.)).await;

		let turns_and_growth_factor_of = |document: &DocumentMessageHandler| {
			let (spiral_type, start_angle, inner_radius, outer_radius, turns, _) = extract_spiral_parameters(layer, document).expect("the spiral should have its parameters");
			(turns, SpiralCurve::new(spiral_type, inner_radius, outer_radius, turns, start_angle.to_radians()).growth_factor)
		};
		let end_of = |document: &DocumentMessageHandler| {
			let to_viewport = document.metadata().transform_to_viewport(layer);
			calculate_spiral_endpoints(layer, document, to_viewport, TAU).expect("the spiral should have an end")
		};
		let (turns, growth_factor) = turns_and_growth_factor_of(editor.active_document());
		let end = end_of(editor.active_document());

		// The start lands on a whole turn fewer, and the inner radius grows so the rest of the spiral stays where it was
		let whole = turns.ceil() - 1.;
		let last = turn_spiral_start(&mut editor, layer, turns - (whole + 0.01)).await;

		let (dragged, dragged_growth_factor) = turns_and_growth_factor_of(editor.active_document());
		assert!((dragged - whole).abs() < 1e-9, "the spiral has {dragged} turns rather than {whole}");
		assert!(
			(dragged_growth_factor - growth_factor).abs() < 1e-9,
			"the growth factor is {dragged_growth_factor} rather than {growth_factor}"
		);

		let dragged_end = end_of(editor.active_document());
		assert!(dragged_end.distance(end) < 1e-6, "the far end moved from {end} to {dragged_end}");

		editor.left_mouseup(last.x, last.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn grids_and_spirals_fill_the_box_they_are_dragged_out_to_which_snaps_to_even_proportions() {
		let (none, regular, center) = (ModifierKeys::empty(), ModifierKeys::SHIFT, ModifierKeys::ALT);
		let from = DVec2::new(300., 300.);
		let drags = [
			((400., 350.), none, [(300., 300.), (400., 350.)]),
			((200., 250.), none, [(200., 250.), (300., 300.)]),
			((400., 394.), none, [(300., 300.), (397., 397.)]),
			((400., 350.), regular, [(300., 300.), (400., 400.)]),
			((400., 350.), center, [(200., 250.), (400., 350.)]),
			((400., 394.), center, [(203., 203.), (397., 397.)]),
		];

		for shape in [ShapeType::Grid, ShapeType::Spiral] {
			for (to, modifier_keys, expected) in drags {
				let mut editor = EditorTestUtils::create();
				editor.new_document().await;
				press_drawing(&mut editor, shape, from, modifier_keys).await;
				editor.move_mouse(to.0, to.1, modifier_keys, MouseKeys::LEFT).await;
				editor.left_mouseup(to.0, to.1, modifier_keys).await;
				let layer = editor.get_selected_layer().await.expect("the shape drawn should be selected");

				// A spiral only winds out to the ellipse in the box, so that's measured by its radius
				let document = editor.active_document();
				let [min, max] = if shape == ShapeType::Spiral {
					let to_viewport = document.metadata().transform_to_viewport(layer);
					let radius = extract_spiral_parameters(layer, document).expect("the spiral should have its parameters").3;
					[-radius, radius].map(|radius| to_viewport.transform_point2(DVec2::splat(radius)))
				} else {
					document.metadata().bounding_box_viewport(layer).expect("the grid should have a bounding box")
				};
				let [expected_min, expected_max] = expected.map(DVec2::from);
				let matches = min.distance(expected_min) < 1. && max.distance(expected_max) < 1.;
				assert!(matches, "a {shape:?} dragged to {to:?} with {modifier_keys:?} spans {min} to {max}");
			}
		}
	}

	#[tokio::test]
	async fn a_heart_drawn_fills_the_box_it_is_dragged_out_to() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
		let layer = draw_shape(&mut editor, ShapeType::Heart, from, to).await;

		let [min, max] = editor.active_document().metadata().bounding_box_viewport(layer).expect("the heart should have a bounding box");
		assert!(min.distance(from) < 1e-6 && max.distance(to) < 1e-6, "the heart spans {min} to {max}");
	}

	/// A heart's segments in the viewport, clockwise from the cleft: the right lobe, the right side, the left side, and the left lobe.
	fn heart_segments(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> Vec<CubicBez> {
		let document = editor.active_document();
		let proportions = extract_heart_parameters(layer, document).expect("the heart should have its parameters");
		let to_viewport = Affine::new(document.metadata().transform_to_viewport(layer).to_cols_array());

		heart_bezpath(&proportions)
			.segments()
			.map(|segment| match segment {
				PathSeg::Cubic(cubic) => to_viewport * cubic,
				_ => panic!("every heart segment should be a cubic"),
			})
			.collect()
	}

	/// Draws a heart filling a 100 pixel box in a new document.
	async fn draw_heart(editor: &mut EditorTestUtils) -> LayerNodeIdentifier {
		editor.new_document().await;
		draw_shape(editor, ShapeType::Heart, DVec2::new(300., 300.), DVec2::new(400., 400.)).await
	}

	async fn drag_gizmo_handle_and_let_go(editor: &mut EditorTestUtils, handle: DVec2, pointer: DVec2) {
		drag_gizmo_handle(editor, handle, &[pointer]).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_hearts_cleft_dragged_down_follows_the_pointer() {
		let mut editor = EditorTestUtils::create();
		let layer = draw_heart(&mut editor).await;

		let cleft = point_to_dvec2(heart_segments(&editor, layer)[0].p0);
		let pointer = cleft + DVec2::new(0., 10.);
		drag_gizmo_handle_and_let_go(&mut editor, cleft, pointer).await;

		let dragged = point_to_dvec2(heart_segments(&editor, layer)[0].p0);
		assert!(dragged.distance(pointer) < 1e-6, "the cleft is at {dragged} rather than {pointer}");
	}

	#[tokio::test]
	async fn a_hearts_left_widest_point_dragged_up_raises_both_to_the_pointer() {
		let mut editor = EditorTestUtils::create();
		let layer = draw_heart(&mut editor).await;

		let widest = point_to_dvec2(heart_segments(&editor, layer)[3].p0);
		let pointer = widest - DVec2::new(0., 5.);
		drag_gizmo_handle_and_let_go(&mut editor, widest, pointer).await;

		let segments = heart_segments(&editor, layer);
		for dragged in [segments[0].p3, segments[3].p0] {
			assert!((dragged.y - pointer.y).abs() < 1e-6, "a widest point is at a height of {} rather than {}", dragged.y, pointer.y);
		}
	}

	#[tokio::test]
	async fn a_hearts_tip_tangent_turned_to_45_degrees_opens_the_tip_to_a_right_angle() {
		let mut editor = EditorTestUtils::create();
		let layer = draw_heart(&mut editor).await;

		let side = heart_segments(&editor, layer)[1];
		let tip = point_to_dvec2(side.p3);
		let handle = tip + (point_to_dvec2(side.p2) - tip).normalize() * HEART_ANGLE_HANDLE_DISTANCE;
		let pointer = tip + DVec2::new(1., -1.).normalize() * HEART_ANGLE_HANDLE_DISTANCE;
		drag_gizmo_handle_and_let_go(&mut editor, handle, pointer).await;

		let tip_angle = extract_heart_parameters(layer, editor.active_document()).expect("the heart should have its parameters").tip_angle;
		assert!((tip_angle.to_degrees() - 90.).abs() < 1e-9, "the tip opens to {}°", tip_angle.to_degrees());
	}

	#[tokio::test]
	async fn a_hearts_cleft_tangent_turned_points_where_it_was_turned_to() {
		let mut editor = EditorTestUtils::create();
		let layer = draw_heart(&mut editor).await;

		// The cleft's tangent is turned 10° flatter
		let elevation_of = |lobe: CubicBez| (-(lobe.p1.y - lobe.p0.y)).atan2(lobe.p1.x - lobe.p0.x);
		let lobe = heart_segments(&editor, layer)[0];
		let (cleft, elevation) = (point_to_dvec2(lobe.p0), elevation_of(lobe));
		let along = |elevation: f64| cleft + DVec2::new(elevation.cos(), -elevation.sin()) * HEART_ANGLE_HANDLE_DISTANCE;
		let turned = elevation - 10_f64.to_radians();
		drag_gizmo_handle_and_let_go(&mut editor, along(elevation), along(turned)).await;

		let dragged = elevation_of(heart_segments(&editor, layer)[0]);
		assert!(
			(dragged - turned).abs() < 1e-6,
			"the cleft's tangent rises {}° rather than {}°",
			dragged.to_degrees(),
			turned.to_degrees()
		);
	}

	#[tokio::test]
	async fn a_hearts_left_lobe_dragged_outward_leans_both_lobes_out_at_the_set_rate() {
		let mut editor = EditorTestUtils::create();
		let layer = draw_heart(&mut editor).await;

		let lobe = heart_segments(&editor, layer)[3];
		let top = (0..=1000)
			.map(|i| point_to_dvec2(lobe.eval(i as f64 / 1000.)))
			.min_by(|a, b| a.y.total_cmp(&b.y))
			.expect("the lobe should have points");
		drag_gizmo_handle_and_let_go(&mut editor, top, top - DVec2::new(50., 0.)).await;

		// Lobe Lean spans from -100% to 100%
		let lobe_lean = extract_heart_parameters(layer, editor.active_document()).expect("the heart should have its parameters").lobe_lean;
		let expected = 50. / HEART_SLIDER_DRAG_DISTANCE * 2.;
		assert!((lobe_lean - expected).abs() < 1e-9, "the lobes lean {lobe_lean} rather than {expected}");
	}

	#[tokio::test]
	async fn a_hearts_side_dragged_away_from_its_chord_fills_out_at_the_set_rate() {
		let mut editor = EditorTestUtils::create();
		let layer = draw_heart(&mut editor).await;

		let side = heart_segments(&editor, layer)[1];
		let (middle, chord) = (point_to_dvec2(side.eval(0.5)), point_to_dvec2(side.p3) - point_to_dvec2(side.p0));
		let outward = DVec2::new(chord.y, -chord.x).normalize();
		drag_gizmo_handle_and_let_go(&mut editor, middle, middle + outward * 40.).await;

		let side_fullness = extract_heart_parameters(layer, editor.active_document()).expect("the heart should have its parameters").side_fullness;
		let expected = 0.5 + 40. / HEART_SLIDER_DRAG_DISTANCE;
		assert!((side_fullness - expected).abs() < 1e-9, "the side fullness is {side_fullness} rather than {expected}");
	}

	#[tokio::test]
	async fn a_drag_from_where_a_cage_was_draws_once_the_selection_has_no_cage() {
		for leave_cage in [DocumentMessage::Undo, DocumentMessage::DeselectAllLayers] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			editor.draw_rect(300., 300., 400., 380.).await;
			editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;

			editor.handle_message(leave_cage).await;
			editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;

			editor.draw_rect(400., 380., 480., 440.).await;
			let layer = editor.get_selected_layer().await.expect("the drag should draw a rectangle");
			assert_bounds(&editor, layer, [DVec2::new(400., 380.), DVec2::new(480., 440.)]);
		}
	}

	#[tokio::test]
	async fn a_drag_from_where_a_cage_was_draws_before_the_overlays_next_update() {
		for leave_cage in [DocumentMessage::Undo, DocumentMessage::DeselectAllLayers, DocumentMessage::DeleteSelectedLayers] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			editor.draw_rect(300., 300., 400., 380.).await;
			editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;

			// The press comes within the same frame, or with overlays hidden, so no overlay pass clears the cage first
			editor.handle_message(leave_cage).await;

			editor.draw_rect(400., 380., 480., 440.).await;
			let layer = editor.get_selected_layer().await.expect("the drag should draw a rectangle");
			assert_bounds(&editor, layer, [DVec2::new(400., 380.), DVec2::new(480., 440.)]);
		}
	}

	#[tokio::test]
	async fn a_drag_from_where_a_cage_was_draws_once_only_a_line_is_selected() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(300., 300., 400., 380.).await;
		editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;

		editor.drag_tool(ToolType::Line, 100., 100., 200., 100., ModifierKeys::empty()).await;
		let line = editor.get_selected_layer().await.expect("the line drawn should be selected");
		let line_bounds = editor.active_document().metadata().bounding_box_viewport(line);
		editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;

		editor.draw_rect(400., 380., 480., 440.).await;
		let layer = editor.get_selected_layer().await.expect("the drag should draw a rectangle");
		assert_ne!(layer, line, "the drag should draw a new layer rather than change the line");
		assert_bounds(&editor, layer, [DVec2::new(400., 380.), DVec2::new(480., 440.)]);
		assert_eq!(editor.active_document().metadata().bounding_box_viewport(line), line_bounds, "the line should be left as it was");
	}

	/// Presses at one viewport position, drags halfway to another, sends a tool key's message, then finishes the drag.
	async fn drag_pressing_mid_way(editor: &mut EditorTestUtils, from: DVec2, to: DVec2, key_message: ToolMessage) {
		let halfway = from.midpoint(to);
		editor.move_mouse(from.x, from.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(from.x, from.y, ModifierKeys::empty()).await;
		editor.move_mouse(halfway.x, halfway.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.handle_message(key_message).await;
		editor.move_mouse(to.x, to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(to.x, to.y, ModifierKeys::empty()).await;
	}

	fn layer_count(editor: &EditorTestUtils) -> usize {
		editor.active_document().metadata().all_layers().count()
	}

	#[tokio::test]
	async fn the_shape_tools_own_key_mid_drag_is_ignored_and_leaves_nothing_to_undo_later() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Shape).await;
		drag_pressing_mid_way(&mut editor, DVec2::new(300., 300.), DVec2::new(400., 380.), ToolMessage::ActivateToolShape).await;

		// The pentagon reaches nearly the right of the drag's box, as its side vertices sit at 95% of the box's half width
		let layer = editor.get_selected_layer().await.expect("the pentagon drawn should be selected");
		let [_, max] = editor.active_document().metadata().bounding_box_viewport(layer).expect("the pentagon should have a bounding box");
		assert!(max.x > 395., "the pentagon reaches only {max} rather than the release");

		// Switching to another of the Shape tool's modes finds no drawing left to cancel
		let count = layer_count(&editor);
		editor.select_tool(ToolType::Ellipse).await;
		assert_eq!(layer_count(&editor), count, "the pentagon should survive switching to the Ellipse tool");
	}

	#[tokio::test]
	async fn switching_to_the_shape_tool_mid_drag_cancels_the_rectangle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Rectangle).await;
		let count = layer_count(&editor);
		drag_pressing_mid_way(&mut editor, DVec2::new(300., 300.), DVec2::new(400., 380.), ToolMessage::ActivateToolShape).await;

		assert_eq!(layer_count(&editor), count, "switching tools mid-drag should cancel the rectangle");
	}

	#[tokio::test]
	async fn a_line_ctrl_dragged_from_a_selected_lines_start_runs_from_the_press_to_the_release() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Line, 100., 100., 300., 100., ModifierKeys::empty()).await;

		// Ctrl is let go once the press starts a new line, so its angle isn't locked
		editor.move_mouse(100., 100., ModifierKeys::CONTROL, MouseKeys::empty()).await;
		editor.left_mousedown(100., 100., ModifierKeys::CONTROL).await;
		editor.move_mouse(100., 300., ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(100., 300., ModifierKeys::empty()).await;

		let layer = editor.get_selected_layer().await.expect("the new line should be selected");
		let document = editor.active_document();
		let Some(&TaggedValue::DVec2(line_to)) = graph_modification_utils::NodeGraphLayer::new(layer, &document.network_interface)
			.find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::line::IDENTIFIER))
			.and_then(|inputs| inputs[1].as_value())
		else {
			panic!("the new layer should be a line")
		};
		let to_viewport = document.metadata().transform_to_viewport(layer);
		let (start, end) = (to_viewport.transform_point2(DVec2::ZERO), to_viewport.transform_point2(line_to));
		assert!(
			start.distance(DVec2::new(100., 100.)) < 1e-6 && end.distance(DVec2::new(100., 300.)) < 1e-6,
			"the line runs from {start} to {end}"
		);
	}

	async fn click(editor: &mut EditorTestUtils, position: DVec2, modifier_keys: ModifierKeys) {
		editor.left_mousedown(position.x, position.y, modifier_keys).await;
		editor.left_mouseup(position.x, position.y, modifier_keys).await;
	}

	async fn click_drawing(editor: &mut EditorTestUtils, shape: ShapeType, position: DVec2) {
		press_drawing(editor, shape, position, ModifierKeys::empty()).await;
		editor.left_mouseup(position.x, position.y, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn two_clicks_draw_a_rectangle_from_its_corner_and_a_circle_and_polygon_from_their_center() {
		let (first, second) = (DVec2::new(300., 300.), DVec2::new(330., 340.));
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		for (shape, bounds) in [
			(ShapeType::Rectangle, Some([first, second])),
			(ShapeType::Circle, Some([DVec2::splat(250.), DVec2::splat(350.)])),
			(ShapeType::Polygon, None),
		] {
			click_drawing(&mut editor, shape, first).await;
			click(&mut editor, second, ModifierKeys::empty()).await;
			editor.move_mouse(500., 500., ModifierKeys::empty(), MouseKeys::empty()).await;

			let layer = editor.get_selected_layer().await.expect("the drawn shape should be selected");
			if let Some(bounds) = bounds {
				assert_bounds(&editor, layer, bounds);
			} else {
				let center = editor.active_document().metadata().transform_to_viewport(layer).translation;
				assert!(center.distance(first) < 1e-6, "the {shape:?} is centered on {center}");
			}

			editor.handle_message(DocumentMessage::Undo).await;
			assert_eq!(layer_count(&editor), 0, "one undo should take away the whole {shape:?}");
		}
	}

	#[tokio::test]
	async fn a_second_click_in_place_or_escape_or_another_shape_cancels_drawing_with_clicks() {
		let position = DVec2::new(300., 300.);
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.handle_message(NavigationMessage::CanvasPan { delta: DVec2::new(70., 40.) }).await;

		click_drawing(&mut editor, ShapeType::Rectangle, position).await;
		assert_eq!(layer_count(&editor), 1);
		click(&mut editor, position, ModifierKeys::empty()).await;
		assert_eq!(layer_count(&editor), 0);

		click_drawing(&mut editor, ShapeType::Rectangle, position).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		assert_eq!(layer_count(&editor), 0);

		click_drawing(&mut editor, ShapeType::Rectangle, position).await;
		let options = ShapeOptionsUpdate::ShapeType(ShapeType::Star);
		editor.handle_message(ShapeToolMessage::UpdateOptions { options }).await;
		assert_eq!(layer_count(&editor), 0);
	}

	#[tokio::test]
	async fn a_circle_through_points_takes_a_third_or_the_second_again_as_its_diameter() {
		let second = DVec2::new(400., 300.);

		for (third, snaps) in [(DVec2::new(350., 350.), vec![]), (second + DVec2::new(1., 2.), vec![Kind::Diameter])] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			click_drawing(&mut editor, ShapeType::Circle, DVec2::new(300., 300.)).await;
			click(&mut editor, second, ModifierKeys::ALT).await;

			editor.move_mouse(350., 420., ModifierKeys::empty(), MouseKeys::empty()).await;
			editor.move_mouse(third.x, third.y, ModifierKeys::empty(), MouseKeys::empty()).await;
			assert_eq!(engaged_kinds(&editor), snaps);
			click(&mut editor, third, ModifierKeys::empty()).await;

			let layer = editor.get_selected_layer().await.expect("the circle should be selected");
			assert_bounds(&editor, layer, [DVec2::new(300., 250.), DVec2::new(400., 350.)]);
		}
	}

	#[tokio::test]
	async fn clicking_a_corner_of_the_selected_rectangles_cage_draws_from_it_and_leaves_the_rectangle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(100., 100., 200., 180.).await;
		let existing = editor.get_selected_layer().await.expect("the rectangle should be selected");
		editor.handle_message(ShapeToolMessage::Overlays { context: OverlayContext::default() }).await;

		click(&mut editor, DVec2::new(202., 181.), ModifierKeys::empty()).await;
		click(&mut editor, DVec2::new(330., 260.), ModifierKeys::empty()).await;

		let drawn = editor.get_selected_layer().await.expect("the new rectangle should be selected");
		assert_bounds(&editor, drawn, [DVec2::new(200., 180.), DVec2::new(330., 260.)]);
		assert_bounds(&editor, existing, [DVec2::new(100., 100.), DVec2::new(200., 180.)]);
	}
}
