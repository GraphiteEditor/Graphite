use super::tool_prelude::*;
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::overlays::utility_functions::{WIREFRAME_OPACITY, layer_wireframes};
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::tool::common_functionality::auto_panning::AutoPanning;
use crate::messages::tool::common_functionality::color_selector::{
	DrawingToolState, apply_fill_color_pick, apply_fill_enabled, apply_stroke_color_pick, apply_stroke_enabled, apply_working_colors, has_paintable_selection, reset_colors_on_deactivation,
	swap_fill_and_stroke_swatches, sync_color_options, sync_drawing_state,
};
use crate::messages::tool::common_functionality::gizmos::gizmo_manager::GizmoManager;
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::resize::Resize;
use crate::messages::tool::common_functionality::shapes::arc_shape::Arc;
use crate::messages::tool::common_functionality::shapes::arrow_shape::Arrow;
use crate::messages::tool::common_functionality::shapes::circle_shape::Circle;
use crate::messages::tool::common_functionality::shapes::grid_shape::Grid;
use crate::messages::tool::common_functionality::shapes::heart_shape::Heart;
use crate::messages::tool::common_functionality::shapes::polygon_shape::Polygon;
use crate::messages::tool::common_functionality::shapes::shape_utility::{ShapeToolModifierKey, ShapeType};
use crate::messages::tool::common_functionality::shapes::spiral_shape::Spiral;
use crate::messages::tool::common_functionality::shapes::star_shape::Star;
use crate::messages::tool::common_functionality::shapes::{Ellipse, Line, Rectangle};
use crate::messages::tool::common_functionality::snap_session::{Drawn, PointOptions, SnapSession, SnapView, snapping_hints};
use crate::messages::tool::common_functionality::stroke_options::{StrokeOptionsUpdate, apply_stroke_option, create_stroke_options_popover_widget};
use crate::messages::tool::common_functionality::utility_functions::begin_gesture_step;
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
		.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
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
		.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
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
		.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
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
		.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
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
		.on_commit(|_| DocumentMessage::StartWidgetTransaction.into())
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
		tool_data.current_shape = shape_type;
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
					.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::SwapFillAndStroke))
					.on_update(|_| ToolMessage::SwapFillAndStroke.into())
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

		if matches!(&message, ToolMessage::SwapFillAndStroke) {
			swap_fill_and_stroke_swatches(&mut self.options.drawing, context.document);
			// Persist the new swap state as the current shape mode's default
			self.options.shape_colors_swapped.insert(self.tool_data.current_shape, self.options.drawing.colors_swapped);
			self.send_layout(responses, LayoutTarget::ToolOptions);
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
			let in_gesture = matches!(previous_state, ShapeToolFsmState::Drawing(_));
			if in_gesture && self.fsm_state != previous_state {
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

			ShapeOptionsUpdate::WorkingColorsChanged => {
				apply_working_colors(&mut self.options.drawing, context.global_tool_data, context.document);
			}
			ShapeOptionsUpdate::ShapeType(shape) => {
				self.options.shape_type = shape;
				self.tool_data.current_shape = shape;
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
			ShapeToolFsmState::Ready(_) => actions!(ShapeToolMessageDiscriminant;
				DragStart,
				PointerMove,
				SetShape,
				Abort,
				HideShapeTypeWidget,
				IncreaseSides,
				DecreaseSides,
				NudgeSelectedLayers,
			),
			ShapeToolFsmState::Drawing(_) => {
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
		GizmoManager::edit_target()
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
			tool_finish_drag: Some(ShapeToolMessage::DragStop.into()),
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

	// Hide the dropdown menu when using Line, Rectangle, or Ellipse aliases
	pub hide_shape_option_widget: bool,

	/// The angle of the line or arrow being drawn, which locking it keeps.
	pub line_angle: f64,

	// Current shape which is being drawn
	current_shape: ShapeType,
}

impl ShapeToolData {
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
			snap_session,
			viewport,
			..
		}: &mut ToolActionMessageContext,
		tool_options: &Self::ToolOptions,
		responses: &mut VecDeque<Message>,
	) -> Self {
		let ToolMessage::Shape(event) = event else { return self };

		match (self, event) {
			(_, ShapeToolMessage::Overlays { context: mut overlay_context }) => {
				// What's drawn is selected without being shown as such, since it's the Select tool that manipulates it, but its paths and anchors can be drawn from
				let network_interface = &document.network_interface;
				let selected_nodes = network_interface.selected_nodes();
				let layers = selected_nodes.selected_visible_and_unlocked_layers(network_interface);
				let layers = layers.filter(|layer| !network_interface.is_artboard(&layer.to_node(), &[]));
				layer_wireframes(document, layers, WIREFRAME_OPACITY, &mut overlay_context);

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
			(ShapeToolFsmState::Drawing(_), ShapeToolMessage::NudgeSelectedLayers { .. }) => {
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
			(ShapeToolFsmState::Drawing(_), ShapeToolMessage::IncreaseSides) => {
				tool_data.decrease_or_increase_sides(document, tool_options.shape_type, responses, false);
				self
			}
			(ShapeToolFsmState::Drawing(_), ShapeToolMessage::DecreaseSides) => {
				tool_data.decrease_or_increase_sides(document, tool_options.shape_type, responses, true);
				self
			}
			(ShapeToolFsmState::Ready(_), ShapeToolMessage::DragStart) => {
				// The shape starts on whatever the pointer was shown snapping to before the press
				let parent = document.new_layer_bounding_artboard(input, viewport);
				let drawn = Drawn { parent, artboard: false };
				tool_data.data.start(snap_session, SnapView::new(document, *document_id, input), drawn);

				begin_gesture_step(responses);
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

						tool_options.drawing.apply_stroke_to_new_layer(layer, global_tool_data, responses);
					}
				}

				tool_data.data.layer = Some(layer);

				responses.add(NodeGraphMessage::RunDocumentGraph);

				ShapeToolFsmState::Drawing(tool_data.current_shape)
			}
			(ShapeToolFsmState::Drawing(shape), ShapeToolMessage::PointerMove { modifier }) => {
				let Some(layer) = tool_data.data.layer else {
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

				// Auto-panning
				let messages = [ShapeToolMessage::PointerOutsideViewport { modifier }.into(), ShapeToolMessage::PointerMove { modifier }.into()];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				self
			}
			(_, ShapeToolMessage::PointerMove { .. }) => {
				// Shows where a press would start a shape
				let pointer = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);
				snap_session.snap_point(SnapView::new(document, *document_id, input), pointer, PointOptions::default());

				responses.add(OverlaysMessage::Draw);
				self
			}
			(ShapeToolFsmState::Ready(_), ShapeToolMessage::PointerOutsideViewport { modifier }) => {
				let messages = [ShapeToolMessage::PointerOutsideViewport { modifier }.into(), ShapeToolMessage::PointerMove { modifier }.into()];
				tool_data.auto_panning.stop(&messages, responses);

				self
			}
			(_, ShapeToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning
				let _ = tool_data.auto_panning.shift_viewport(input, viewport, responses);
				self
			}
			(ShapeToolFsmState::Drawing(_), ShapeToolMessage::DragStop) => {
				input.mouse.finish_transaction(tool_data.data.drag_start, responses);
				tool_data.data.cleanup();
				snap_session.end_gesture();
				responses.add(OverlaysMessage::Draw);

				ShapeToolFsmState::Ready(tool_data.current_shape)
			}
			(ShapeToolFsmState::Drawing(_), ShapeToolMessage::Abort) => {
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
	tool_data.data.cleanup();
	snap_session.end_gesture();
	responses.add(OverlaysMessage::Draw);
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
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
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
			hint_groups.push(snapping_hints(document));
			HintData(hint_groups)
		}
		ShapeToolFsmState::Drawing(shape) => {
			let mut common_hint_group = vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])];
			let tool_hint_group = match shape {
				ShapeType::Polygon | ShapeType::Star | ShapeType::Heart | ShapeType::Arc | ShapeType::Spiral | ShapeType::Grid => {
					HintGroup(vec![HintInfo::keys([Key::Shift], "Constrain Regular"), HintInfo::keys([Key::Alt], "From Center")])
				}
				ShapeType::Circle => HintGroup(vec![HintInfo::keys([Key::Alt], "From Center")]),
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
	};
	hint_data.send_layout(responses);
}

#[cfg(test)]
pub(crate) mod test_shape_tool {
	use super::ShapeOptionsUpdate;
	use crate::messages::layout::utility_types::layout_widget::LayoutTarget;
	use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
	use crate::messages::portfolio::document::utility_types::misc::{GridSnapping, GridType};
	use crate::messages::tool::common_functionality::graph_modification_utils;
	use crate::messages::tool::common_functionality::shapes::shape_utility::{ShapeType, extract_spiral_parameters, regular_polygon_points};
	use crate::test_utils::test_prelude::*;
	use graph_craft::document::value::TaggedValue;
	use kurbo::PathEl;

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

	pub(crate) fn assert_bounds(editor: &EditorTestUtils, layer: LayerNodeIdentifier, expected: [DVec2; 2]) {
		let [min, max] = editor.active_document().metadata().bounding_box_viewport(layer).expect("the rectangle should have a bounding box");
		assert!(
			min.distance(expected[0]) < 1e-6 && max.distance(expected[1]) < 1e-6,
			"the rectangle spans {min} to {max} rather than {expected:?}"
		);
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
	pub(crate) async fn draw_shape(editor: &mut EditorTestUtils, shape: ShapeType, from: DVec2, to: DVec2) -> LayerNodeIdentifier {
		press_drawing(editor, shape, from, ModifierKeys::empty()).await;
		editor.move_mouse(to.x, to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(to.x, to.y, ModifierKeys::empty()).await;
		editor.get_selected_layer().await.expect("the shape drawn should be selected")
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

	#[tokio::test]
	async fn the_shape_tools_draw_from_where_the_select_tool_has_a_gizmo() {
		for shape in [
			ShapeType::Circle,
			ShapeType::Arc,
			ShapeType::Spiral,
			ShapeType::Star,
			ShapeType::Polygon,
			ShapeType::Heart,
			ShapeType::Grid,
		] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let layer = draw_shape(&mut editor, shape, DVec2::new(200., 200.), DVec2::new(400., 400.)).await;
			let bounds = editor.active_document().metadata().bounding_box_viewport(layer);

			// The pointer is swept over the shape until the Select tool finds a gizmo there
			editor.select_tool(ToolType::Select).await;
			let mut gizmo = None;
			for x in (200..=400).step_by(4) {
				for y in (200..=400).step_by(4) {
					editor.move_mouse(x as f64, y as f64, ModifierKeys::empty(), MouseKeys::empty()).await;
					let select_tool = editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.tool_data.tools.get(&ToolType::Select);
					let over_layer_or_nothing = select_tool.is_none_or(|tool| !tool.handle_under_pointer());
					// The cage around it is taken hold of too, but only at its edges
					if !over_layer_or_nothing && (208..=392).contains(&x) && (208..=392).contains(&y) {
						gizmo.get_or_insert(DVec2::new(x as f64, y as f64));
					}
				}
			}
			let gizmo = gizmo.unwrap_or_else(|| panic!("{shape:?} should have a gizmo"));

			let other = draw_shape(&mut editor, ShapeType::Circle, gizmo, gizmo + DVec2::new(150., 150.)).await;
			assert!(other != layer && layer_count(&editor) == 2, "{shape:?}");
			assert_eq!(editor.active_document().metadata().bounding_box_viewport(layer), bounds, "{shape:?}");
		}
	}

	#[tokio::test]
	async fn the_edges_corners_and_inside_of_a_selected_rectangle_are_free_to_draw_from() {
		for start in [DVec2::new(300., 160.), DVec2::new(300., 220.), DVec2::new(200., 160.)] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			editor.draw_rect(100., 100., 300., 220.).await;
			let first = editor.get_selected_layer().await.unwrap();

			editor.draw_rect(start.x, start.y, start.x + 150., start.y + 130.).await;
			let second = editor.get_selected_layer().await.expect("the drag should draw a rectangle");
			assert!(second != first && layer_count(&editor) == 2);
			assert_bounds(&editor, first, [DVec2::new(100., 100.), DVec2::new(300., 220.)]);
			assert_bounds(&editor, second, [start, start + DVec2::new(150., 130.)]);
		}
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
}
