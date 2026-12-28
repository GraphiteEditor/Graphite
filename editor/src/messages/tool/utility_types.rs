#![allow(clippy::too_many_arguments)]

use super::common_functionality::pivot::PivotGizmo;
use super::common_functionality::shape_editor::ShapeState;
use super::common_functionality::snap_session::SnapSession;
use super::tool_messages::*;
use crate::application::Environment;
use crate::messages::broadcast::BroadcastMessage;
use crate::messages::broadcast::event::EventMessage;
use crate::messages::input_mapper::utility_types::keyboard::{Key, KeysGroup, LabeledKeyOrMouseMotion, LabeledShortcut, MouseMotion};
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::input_mapper::utility_types::misc::ActionShortcut;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::overlays::utility_types::OverlayProvider;
use crate::messages::preferences::PreferencesMessageHandler;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::edit_target::EditTarget;
use crate::messages::tool::common_functionality::shapes::shape_utility::ShapeType;
use crate::node_graph_executor::NodeGraphExecutor;
use graph_craft::document::NodeId;
use graphene_std::color::SRGBA8;
use graphene_std::raster::color::Color;
use std::borrow::Cow;
use std::fmt::{self, Debug};

#[derive(ExtractField)]
pub struct ToolActionMessageContext<'a> {
	pub document: &'a mut DocumentMessageHandler,
	pub document_id: DocumentId,
	pub global_tool_data: &'a DocumentToolData,
	pub input: &'a InputPreprocessorMessageHandler,
	pub fonts: &'a FontsMessageHandler,
	pub resource_storage: &'a ResourceStorageMessageHandler,
	pub environment: Environment,
	pub shape_editor: &'a mut ShapeState,
	pub snap_session: &'a mut SnapSession,
	pub pivot_gizmo: &'a mut PivotGizmo,
	pub node_graph: &'a NodeGraphExecutor,
	pub preferences: &'a PreferencesMessageHandler,
	pub viewport: &'a ViewportMessageHandler,
	/// Whether the pointer is grabbing, rotating, or scaling the selection, or dragging a guide or the rulers' origin, which show a cursor and hints of their own.
	pub gives_way: bool,
}

pub trait ToolCommon:
	for<'a, 'b> MessageHandler<ToolMessage, &'b mut ToolActionMessageContext<'a>> + ToolRefreshOptions + ToolTransition + ToolMetadata + ToolEditTarget + ToolContextMenu + ToolGuideGrabbing
{
}
impl<T> ToolCommon for T where
	T: for<'a, 'b> MessageHandler<ToolMessage, &'b mut ToolActionMessageContext<'a>> + ToolRefreshOptions + ToolTransition + ToolMetadata + ToolEditTarget + ToolContextMenu + ToolGuideGrabbing
{
}

type Tool = dyn ToolCommon + Send + Sync;

pub trait ToolRefreshOptions {
	fn refresh_options(&self, responses: &mut VecDeque<Message>);
}

impl<T: LayoutHolder> ToolRefreshOptions for T {
	fn refresh_options(&self, responses: &mut VecDeque<Message>) {
		self.send_layout(responses, LayoutTarget::ToolOptions);
	}
}

/// The FSM (finite state machine) is a flowchart between different operating states that a specific tool might be in.
/// It is the central "core" logic area of each tool which is in charge of maintaining the state of the tool and responding to events coming from outside (like user input).
/// For example, a tool might be `Ready` or `Drawing` depending on if the user is idle or actively drawing with the mouse held down.
/// The FSM keeps track of what the tool is doing and allows the tool to take action when events are directed at the FSM.
/// Every tool, which implements this trait, must implement the `transition()` function.
/// That is where new events are sent, and where the flowchart transition logic occurs to respond to events and end in a new state.
pub trait Fsm {
	/// The implementing tool must set this to a struct designed to store the internal values stored in the tool.
	/// For example, it might be used to store the starting location of a point when a drag began so the displacement distance can be calculated.
	type ToolData;
	/// The implementing tool must set this to a struct (or `()` if none) designed to store the values of the tool options set by the user in the tool controls portion on the left of the control bar.
	type ToolOptions;

	/// Implementing this mandatory trait function lets a specific tool react accordingly (and potentially change its state or internal variables) upon receiving an event to do something.
	/// Based on its current state, and what the event is, the FSM (finite state machine) should direct the tool to an appropriate outcome.
	/// For example, if the tool's FSM is in a `Ready` state and receives a `DragStart` message as its event, it may decide to send some messages,
	/// update some internal tool variables, and end by transitioning to a `Drawing` state.
	#[must_use]
	fn transition(self, message: ToolMessage, tool_data: &mut Self::ToolData, transition_data: &mut ToolActionMessageContext, options: &Self::ToolOptions, responses: &mut VecDeque<Message>) -> Self;

	/// Implementing this trait function lets a specific tool provide a list of hints (user input actions presently available) to draw in the footer bar.
	fn update_hints(&self, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>);
	/// Implementing this trait function lets a specific tool set the current mouse cursor icon.
	fn update_cursor(&self, responses: &mut VecDeque<Message>);

	/// If this message is a standard tool message, process it and return true. Standard tool messages are those which are common across every tool.
	fn standard_tool_messages(&self, message: &ToolMessage, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) -> bool {
		// Check for standard hits or cursor events
		match message {
			ToolMessage::UpdateHints => {
				self.update_hints(document, responses);
				true
			}
			ToolMessage::UpdateCursor => {
				self.update_cursor(responses);
				true
			}
			_ => false,
		}
	}

	/// When an event makes the tool change or do something, it is processed here to perform a step (transition) on the tool's finite state machine (FSM).
	/// This function is called by the specific tool's message handler when the dispatcher routes a message to the active tool.
	fn process_event(
		&mut self,
		message: ToolMessage,
		tool_data: &mut Self::ToolData,
		transition_data: &mut ToolActionMessageContext,
		options: &Self::ToolOptions,
		responses: &mut VecDeque<Message>,
		update_cursor_on_transition: bool,
	) where
		Self: PartialEq + Sized + Copy,
	{
		// If this message is one of the standard tool messages, process it and exit early
		if self.standard_tool_messages(&message, transition_data.document, responses) {
			return;
		}

		// Transition the tool
		let new_state = self.transition(message, tool_data, transition_data, options, responses);

		// Update state
		if *self != new_state {
			*self = new_state;
			self.update_hints(transition_data.document, responses);
			if update_cursor_on_transition {
				self.update_cursor(responses);
			}
		}
	}
}

#[derive(Debug, Clone)]
pub struct DocumentToolData {
	pub primary_color: Color,
	pub secondary_color: Color,
}

impl DocumentToolData {
	pub fn update_working_colors(&self, responses: &mut VecDeque<Message>) {
		let layout = Layout(vec![
			LayoutGroup::row(vec![WorkingColorsInput::new(SRGBA8::from(self.primary_color), SRGBA8::from(self.secondary_color)).widget_instance()]),
			LayoutGroup::row(vec![
				IconButton::new("SwapVertical", 16)
					.tooltip_label("Swap Working Colors")
					.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::SwapColors))
					.on_update(|_| ToolMessage::SwapColors.into())
					.widget_instance(),
				IconButton::new("WorkingColors", 16)
					.tooltip_label("Reset to Black and White")
					.tooltip_description("Sets the primary working color to black and the secondary to white.")
					.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::ResetColors))
					.on_update(|_| ToolMessage::ResetColors.into())
					.widget_instance(),
			]),
		]);

		responses.add(LayoutMessage::SendLayout {
			layout,
			layout_target: LayoutTarget::WorkingColors,
		});

		responses.add(BroadcastMessage::TriggerEvent(EventMessage::WorkingColorChanged));
	}
}

#[derive(Clone, Debug, Default)]
pub struct EventToMessageMap {
	pub canvas_transformed: Option<ToolMessage>,
	pub selection_changed: Option<ToolMessage>,
	/// Tools whose control bar mirrors the selection's node chains map this to the same message as
	/// `selection_changed`, so a graph edit re-syncs the widgets the same way reselecting would.
	pub graph_changed: Option<ToolMessage>,
	pub tool_abort: Option<ToolMessage>,
	/// Sent when something else begins a step of history partway through a drag that has one under way, to finish that where it is.
	pub tool_finish_drag: Option<ToolMessage>,
	/// Sent when the user switches from this tool to another, unlike `tool_abort`, which Esc also sends.
	pub switched_to_another_tool: Option<ToolMessage>,
	pub working_color_changed: Option<ToolMessage>,
	pub overlay_provider: Option<OverlayProvider>,
}

pub trait ToolTransition {
	fn event_to_message_map(&self) -> EventToMessageMap;

	fn activate(&self, responses: &mut VecDeque<Message>) {
		let mut subscribe_message = |broadcast_to_tool_mapping: Option<ToolMessage>, event: EventMessage| {
			if let Some(mapping) = broadcast_to_tool_mapping {
				responses.add(BroadcastMessage::SubscribeEvent {
					on: event,
					send: Box::new(mapping.into()),
				});
			}
		};

		let event_to_tool_map = self.event_to_message_map();
		subscribe_message(event_to_tool_map.canvas_transformed, EventMessage::CanvasTransformed);
		subscribe_message(event_to_tool_map.tool_abort, EventMessage::ToolAbort);
		subscribe_message(event_to_tool_map.tool_finish_drag, EventMessage::ToolFinishDrag);
		subscribe_message(event_to_tool_map.selection_changed, EventMessage::SelectionChanged);
		subscribe_message(event_to_tool_map.graph_changed, EventMessage::GraphChanged);
		subscribe_message(event_to_tool_map.working_color_changed, EventMessage::WorkingColorChanged);
		if let Some(overlay_provider) = event_to_tool_map.overlay_provider {
			responses.add(OverlaysMessage::AddProvider { provider: overlay_provider });
		}
	}

	fn deactivate(&self, responses: &mut VecDeque<Message>) {
		let mut unsubscribe_message = |broadcast_to_tool_mapping: Option<ToolMessage>, event: EventMessage| {
			if let Some(mapping) = broadcast_to_tool_mapping {
				responses.add(BroadcastMessage::UnsubscribeEvent {
					on: event,
					send: Box::new(mapping.into()),
				});
			}
		};

		let event_to_tool_map = self.event_to_message_map();
		unsubscribe_message(event_to_tool_map.canvas_transformed, EventMessage::CanvasTransformed);
		unsubscribe_message(event_to_tool_map.tool_abort, EventMessage::ToolAbort);
		unsubscribe_message(event_to_tool_map.tool_finish_drag, EventMessage::ToolFinishDrag);
		unsubscribe_message(event_to_tool_map.selection_changed, EventMessage::SelectionChanged);
		unsubscribe_message(event_to_tool_map.graph_changed, EventMessage::GraphChanged);
		unsubscribe_message(event_to_tool_map.working_color_changed, EventMessage::WorkingColorChanged);
		if let Some(overlay_provider) = event_to_tool_map.overlay_provider {
			responses.add(OverlaysMessage::RemoveProvider { provider: overlay_provider });
		}
	}
}

pub trait ToolMetadata {
	fn icon_name(&self) -> String;
	fn tooltip_label(&self) -> String;
	fn tooltip_description(&self) -> String;
	fn tool_type(&self) -> ToolType;
}

/// What a right-click in the viewport offers while the tool is active, above the sections every tool shares.
pub trait ToolContextMenu {
	/// Whether the tool is at rest, so a right-click opens its menu. Mid-interaction, a right-click goes to the tool instead, which usually cancels what it's doing.
	fn context_menu_available(&self) -> bool;

	/// The tool's own entries, for what's under the pointer or selected. A tool may first change its selection to what was right-clicked, so the entries act on it.
	fn context_menu_sections(&mut self, _context: &mut ToolActionMessageContext, _responses: &mut VecDeque<Message>) -> MenuListEntrySections {
		Vec::new()
	}

	/// Which of the sections for the selected layers follow the tool's own, since some act on layers in a way that a tool working on something else would contradict.
	fn context_menu_layer_sections(&self) -> LayerSections {
		LayerSections::All
	}
}

/// How the tool shares presses with the guide lines, which can be picked up whichever tool is active.
pub trait ToolGuideGrabbing {
	/// Whether a plain press picks up a guide under the pointer. Other tools need Ctrl or Cmd held for that, so they can start drawing on a guide.
	fn grabs_guides(&self) -> bool {
		false
	}

	/// Whether a press would take hold of one of the tool's own handles under the pointer, which comes ahead of any guide lying there.
	fn handle_under_pointer(&self) -> bool {
		false
	}
}

/// The sections for the selected layers that a tool's context menu includes after its own entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LayerSections {
	/// Everything the Layers panel's menu offers, plus selecting.
	All,
	/// Only Cut, Copy and Paste, which act on what the tool is editing.
	Clipboard,
}

/// Required of every tool, so the Layers panel can outline the node the tool edits in each selected layer.
pub trait ToolEditTarget {
	/// What the tool edits in its current state, which may change between its modes and interactions.
	fn edit_target(&self) -> EditTarget;

	/// The text being typed on the canvas, which the document doesn't have until the edit is committed, and the 'Text' node it's for unless that's yet to be added.
	fn uncommitted_text(&self) -> Option<(Option<NodeId>, &str)> {
		None
	}

	/// The font of the text being edited on the canvas.
	#[cfg(test)]
	fn edited_font(&self) -> Option<graph_craft::application_io::resource::ResourceHash> {
		None
	}
}

pub struct ToolData {
	pub active_tool_type: ToolType,
	pub active_shape_type: Option<ToolType>,
	pub tools: HashMap<ToolType, Box<Tool>>,
}

impl fmt::Debug for ToolData {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("ToolData").field("active_tool_type", &self.active_tool_type).field("tool_options", &"[…]").finish()
	}
}

impl ToolData {
	pub fn active_tool_mut(&mut self) -> &mut Box<Tool> {
		self.tools.get_mut(&self.active_tool_type).expect("The active tool is not initialized")
	}

	pub fn active_tool(&self) -> &Tool {
		self.tools.get(&self.active_tool_type).map(|x| x.as_ref()).expect("The active tool is not initialized")
	}
}

impl ToolData {
	pub fn send_layout(&self, responses: &mut VecDeque<Message>, layout_target: LayoutTarget, brush_tool: bool) {
		responses.add(LayoutMessage::SendLayout {
			layout: self.layout(brush_tool),
			layout_target,
		});
	}

	fn layout(&self, brush_tool: bool) -> Layout {
		let active_tool = self.active_shape_type.unwrap_or(self.active_tool_type);

		let tool_groups_layout = list_tools_in_groups()
			.iter()
			.map(|tool_group| {
				tool_group
					.iter()
					.filter_map(|tool_availability| {
						if !brush_tool
							&& let ToolRole::Normal(tool) = tool_availability
							&& tool.tool_type() == ToolType::Brush
						{
							return None;
						}

						Some(match tool_availability {
							ToolRole::Normal(tool) => ToolEntry::new(tool.tool_type(), tool.icon_name())
								.tooltip_label(tool.tooltip_label())
								.tooltip_description(tool.tooltip_description())
								.tooltip_shortcut(action_shortcut!(tool_type_to_activate_tool_message(tool.tool_type()))),
							ToolRole::Shape(shape) => ToolEntry::new(shape.tool_type(), shape.icon_name())
								.tooltip_label(shape.tooltip_label())
								.tooltip_description(shape.tooltip_description())
								.tooltip_shortcut(action_shortcut!(tool_type_to_activate_tool_message(shape.tool_type()))),
						})
					})
					.collect::<Vec<_>>()
			})
			.filter(|group| !group.is_empty())
			.flat_map(|group| {
				let separator = std::iter::once(Separator::new(SeparatorStyle::Section).direction(SeparatorDirection::Vertical).widget_instance());
				let buttons = group.into_iter().map(
					|ToolEntry {
					     tooltip_label,
					     tooltip_description,
					     tooltip_shortcut,
					     tool_type,
					     icon_name,
					 }| {
						IconButton::new(icon_name, 32)
							.disabled(false)
							.emphasized(match tool_type {
								ToolType::Line | ToolType::Ellipse | ToolType::Rectangle => self.active_shape_type.is_some() && active_tool == tool_type,
								_ => active_tool == tool_type,
							})
							.tooltip_label(tooltip_label.clone())
							.tooltip_description(tooltip_description)
							.tooltip_shortcut(tooltip_shortcut)
							.on_update(move |_| {
								match tool_type {
									ToolType::Line => ToolMessage::ActivateToolShapeLine.into(),
									ToolType::Rectangle => ToolMessage::ActivateToolShapeRectangle.into(),
									ToolType::Ellipse => ToolMessage::ActivateToolShapeEllipse.into(),
									ToolType::Shape => ToolMessage::ActivateToolShape.into(),
									_ => ToolMessage::ActivateTool { tool_type }.into(),
									// _ => if !tooltip_description.contains("Coming soon.") { ToolMessage::ActivateTool { tool_type }.into() } else { Message::NoOp },
								}
							})
							.widget_instance()
					},
				);

				separator.chain(buttons)
			})
			// Skip the initial separator
			.skip(1)
			.collect();

		Layout(vec![LayoutGroup::row(tool_groups_layout)])
	}
}

#[derive(Debug, Clone, Default, WidgetBuilder)]
#[widget_builder(not_widget_instance)]
pub struct ToolEntry {
	#[widget_builder(constructor)]
	pub tool_type: ToolType,
	#[widget_builder(constructor)]
	pub icon_name: String,
	pub tooltip_label: String,
	pub tooltip_description: String,
	pub tooltip_shortcut: Option<ActionShortcut>,
}

#[derive(Debug)]
pub struct ToolFsmState {
	pub document_tool_data: DocumentToolData,
	pub tool_data: ToolData,
}

impl Default for ToolFsmState {
	fn default() -> Self {
		Self {
			tool_data: ToolData {
				active_tool_type: ToolType::Select,
				active_shape_type: None,
				tools: list_tools_in_groups()
					.into_iter()
					.flatten()
					.filter_map(|tool| match tool {
						ToolRole::Normal(tool) => Some((tool.tool_type(), tool)),
						ToolRole::Shape(_) => None,
					})
					.collect(),
			},
			document_tool_data: DocumentToolData {
				primary_color: Color::BLACK,
				secondary_color: Color::WHITE,
			},
		}
	}
}

impl ToolFsmState {
	pub fn new() -> Self {
		Self::default()
	}
}

#[repr(usize)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, Default)]
pub enum ToolType {
	// General tool group
	#[default]
	Select,
	Artboard,
	Navigate,
	Eyedropper,
	Fill,
	Gradient,

	// Vector tool group
	Path,
	Pen,
	Freehand,
	Spline,
	Shape,
	Line,      // Shape tool alias
	Rectangle, // Shape tool alias
	Ellipse,   // Shape tool alias
	Text,

	// Raster tool group
	Brush,
	Heal,
	Clone,
	Patch,
	Detail,
	Relight,
}

impl ToolType {
	pub fn get_shape(&self) -> Option<Self> {
		match self {
			Self::Rectangle | Self::Line | Self::Ellipse => Some(*self),
			_ => None,
		}
	}

	pub fn get_tool(self) -> Self {
		if self.get_shape().is_some() { ToolType::Shape } else { self }
	}
}

enum ToolRole {
	Normal(Box<Tool>),
	Shape(ShapeType),
}

/// List of all the tools in their conventional ordering and grouping.
fn list_tools_in_groups() -> Vec<Vec<ToolRole>> {
	vec![
		vec![
			// General tool group
			ToolRole::Normal(Box::<select_tool::SelectTool>::default()),
			ToolRole::Normal(Box::<artboard_tool::ArtboardTool>::default()),
			ToolRole::Normal(Box::<navigate_tool::NavigateTool>::default()),
			ToolRole::Normal(Box::<eyedropper_tool::EyedropperTool>::default()),
			ToolRole::Normal(Box::<fill_tool::FillTool>::default()),
			ToolRole::Normal(Box::<gradient_tool::GradientTool>::default()),
		],
		vec![
			// Vector tool group
			ToolRole::Normal(Box::<path_tool::PathTool>::default()),
			ToolRole::Normal(Box::<pen_tool::PenTool>::default()),
			ToolRole::Normal(Box::<freehand_tool::FreehandTool>::default()),
			ToolRole::Normal(Box::<spline_tool::SplineTool>::default()),
			ToolRole::Shape(ShapeType::Line),
			ToolRole::Shape(ShapeType::Rectangle),
			ToolRole::Shape(ShapeType::Ellipse),
			ToolRole::Normal(Box::<shape_tool::ShapeTool>::default()),
			ToolRole::Normal(Box::<text_tool::TextTool>::default()),
		],
		vec![
			// Raster tool group
			ToolRole::Normal(Box::<brush_tool::BrushTool>::default()),
			// ToolRole::Normal(
			// 	ToolEntry::new(ToolType::Heal, "RasterHealTool")
			// 		.tooltip_label("Heal Tool")
			// 		.tooltip_shortcut(action_shortcut_manual!(Key::KeyJ)),
			// ),
			// ToolRole::Normal(
			// 	ToolEntry::new(ToolType::Clone, "RasterCloneTool")
			// 		.tooltip_label("Clone Tool")
			// 		.tooltip_shortcut(action_shortcut_manual!(Key::KeyC)),
			// ),
			// ToolRole::Normal(ToolEntry::new(ToolType::Patch, "RasterPatchTool")
			// 		.tooltip_label("Patch Tool"),
			// ),
			// ToolRole::Normal(
			// 	ToolEntry::new(ToolType::Detail, "RasterDetailTool")
			// 		.tooltip_label("Detail Tool")
			// 		.tooltip_shortcut(action_shortcut_manual!(Key::KeyD)),
			// ),
			// ToolRole::Normal(
			// 	ToolEntry::new(ToolType::Relight, "RasterRelightTool")
			// 		.tooltip_label("Relight Tool")
			// 		.tooltip_shortcut(action_shortcut_manual!(Key::KeyO)),
			// ),
		],
	]
}

pub fn tool_message_to_tool_type(tool_message: &ToolMessage) -> ToolType {
	match tool_message {
		// General tool group
		ToolMessage::Select(_) => ToolType::Select,
		ToolMessage::Artboard(_) => ToolType::Artboard,
		ToolMessage::Navigate(_) => ToolType::Navigate,
		ToolMessage::Eyedropper(_) => ToolType::Eyedropper,
		ToolMessage::Fill(_) => ToolType::Fill,
		ToolMessage::Gradient(_) => ToolType::Gradient,

		// Vector tool group
		ToolMessage::Path(_) => ToolType::Path,
		ToolMessage::Pen(_) => ToolType::Pen,
		ToolMessage::Freehand(_) => ToolType::Freehand,
		ToolMessage::Spline(_) => ToolType::Spline,
		ToolMessage::Shape(_) => ToolType::Shape, // Includes the Line, Rectangle, and Ellipse aliases
		ToolMessage::Text(_) => ToolType::Text,

		// Raster tool group
		ToolMessage::Brush(_) => ToolType::Brush,
		// ToolMessage::Heal(_) => ToolType::Heal,
		// ToolMessage::Clone(_) => ToolType::Clone,
		// ToolMessage::Patch(_) => ToolType::Patch,
		// ToolMessage::Detail(_) => ToolType::Detail,
		// ToolMessage::Relight(_) => ToolType::Relight,
		_ => panic!("Conversion from ToolMessage to ToolType impossible because the given ToolMessage does not have a matching ToolType. Got: {tool_message:?}"),
	}
}

pub fn tool_type_to_activate_tool_message(tool_type: ToolType) -> ToolMessageDiscriminant {
	match tool_type {
		// General tool group
		ToolType::Select => ToolMessageDiscriminant::ActivateToolSelect,
		ToolType::Artboard => ToolMessageDiscriminant::ActivateToolArtboard,
		ToolType::Navigate => ToolMessageDiscriminant::ActivateToolNavigate,
		ToolType::Eyedropper => ToolMessageDiscriminant::ActivateToolEyedropper,
		ToolType::Fill => ToolMessageDiscriminant::ActivateToolFill,
		ToolType::Gradient => ToolMessageDiscriminant::ActivateToolGradient,

		// Vector tool group
		ToolType::Path => ToolMessageDiscriminant::ActivateToolPath,
		ToolType::Pen => ToolMessageDiscriminant::ActivateToolPen,
		ToolType::Freehand => ToolMessageDiscriminant::ActivateToolFreehand,
		ToolType::Spline => ToolMessageDiscriminant::ActivateToolSpline,
		ToolType::Line => ToolMessageDiscriminant::ActivateToolShapeLine,           // Shape tool alias
		ToolType::Rectangle => ToolMessageDiscriminant::ActivateToolShapeRectangle, // Shape tool alias
		ToolType::Ellipse => ToolMessageDiscriminant::ActivateToolShapeEllipse,     // Shape tool alias
		ToolType::Shape => ToolMessageDiscriminant::ActivateToolShape,
		ToolType::Text => ToolMessageDiscriminant::ActivateToolText,

		// Raster tool group
		ToolType::Brush => ToolMessageDiscriminant::ActivateToolBrush,
		// ToolType::Heal => ToolMessageDiscriminant::ActivateToolHeal,
		// ToolType::Clone => ToolMessageDiscriminant::ActivateToolClone,
		// ToolType::Patch => ToolMessageDiscriminant::ActivateToolPatch,
		// ToolType::Detail => ToolMessageDiscriminant::ActivateToolDetail,
		// ToolType::Relight => ToolMessageDiscriminant::ActivateToolRelight,
		_ => panic!("Conversion from ToolType to ToolMessage impossible because the given ToolType does not have a matching ToolMessage. Got: {tool_type:?}"),
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HintData(pub Vec<HintGroup>);

impl HintData {
	pub fn to_layout(&self) -> Layout {
		let mut widgets = Vec::new();

		for (index, hint_group) in self.0.iter().enumerate() {
			if index > 0 {
				widgets.push(Separator::new(SeparatorStyle::Section).widget_instance());
			}
			for hint in &hint_group.0 {
				if hint.plus {
					widgets.push(TextLabel::new("+").bold(true).widget_instance());
				}
				if hint.slash {
					widgets.push(TextLabel::new("/").bold(true).widget_instance());
				}

				for shortcut in &hint.key_groups {
					widgets.push(ShortcutLabel::new(Some(ActionShortcut::Keys(shortcut.clone()))).widget_instance());
				}
				if let Some(mouse_movement) = hint.mouse {
					let mouse_movement = LabeledShortcut(vec![LabeledKeyOrMouseMotion::MouseMotion(mouse_movement)]);
					let shortcut = ActionShortcut::Shortcut(mouse_movement);
					widgets.push(ShortcutLabel::new(Some(shortcut)).widget_instance());
				}

				if !hint.label.is_empty() {
					widgets.push(TextLabel::new(hint.label.clone()).widget_instance());
				}
			}
		}

		Layout(vec![LayoutGroup::row(widgets)])
	}

	pub fn send_layout(&self, responses: &mut VecDeque<Message>) {
		responses.add(LayoutMessage::SendLayout {
			layout: self.to_layout(),
			layout_target: LayoutTarget::StatusBarHints,
		});
	}

	pub fn clear_layout(responses: &mut VecDeque<Message>) {
		responses.add(LayoutMessage::SendLayout {
			layout: Layout::default(),
			layout_target: LayoutTarget::StatusBarHints,
		});
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HintGroup(pub Vec<HintInfo>);

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HintInfo {
	/// A `KeysGroup` specifies all the keys pressed simultaneously to perform an action (like "Ctrl C" to copy).
	/// Usually at most one is given, but less commonly, multiple can be used to describe additional hotkeys not used simultaneously (like the four different arrow keys to nudge a layer).
	#[serde(rename = "keyGroups")]
	pub key_groups: Vec<KeysGroup>,
	/// `None` means that the regular `key_groups` should be used for all platforms, `Some` is an override for a Mac-only input hint.
	#[serde(rename = "keyGroupsMac")]
	pub key_groups_mac: Option<Vec<KeysGroup>>,
	/// An optional `MouseMotion` that can indicate the mouse action, like which mouse button is used and whether a drag occurs.
	/// No such icon is shown if `None` is given, and it can be combined with `key_groups` if desired.
	pub mouse: Option<MouseMotion>,
	/// The text describing what occurs with this input combination.
	pub label: Cow<'static, str>,
	/// Draws a prepended "+" symbol which indicates that this is a refinement upon a previous hint in the group.
	pub plus: bool,
	/// Draws a prepended "/" symbol which indicates that this is an alternative to a previous hint in the group.
	pub slash: bool,
}

impl HintInfo {
	/// Used for a hint where a single key or key stroke is used to perform one action.
	/// Examples:
	/// - The Escape key can be used to cancel an action
	/// - The Ctrl+C key stroke can be used to copy
	pub fn keys(keys: impl IntoIterator<Item = Key>, label: impl Into<Cow<'static, str>>) -> Self {
		let keys = keys.into_iter().collect();
		Self {
			key_groups: vec![KeysGroup(keys)],
			key_groups_mac: None,
			mouse: None,
			label: label.into(),
			plus: false,
			slash: false,
		}
	}

	/// Used for a hint where multiple different individual keys can be used to perform variations of the same action. These keys are represented with a slight separation between them compared to [`Self::keys`].
	/// Examples:
	/// - The four arrow keys can be used to nudge a layer in different directions
	/// - The G, R, and S keys can be used to enter GRS transformation mode
	pub fn multi_keys(multi_keys: impl IntoIterator<Item = impl IntoIterator<Item = Key>>, label: impl Into<Cow<'static, str>>) -> Self {
		let key_groups = multi_keys.into_iter().map(|keys| KeysGroup(keys.into_iter().collect())).collect();
		Self {
			key_groups,
			key_groups_mac: None,
			mouse: None,
			label: label.into(),
			plus: false,
			slash: false,
		}
	}

	pub fn mouse(mouse_motion: MouseMotion, label: impl Into<Cow<'static, str>>) -> Self {
		Self {
			key_groups: vec![],
			key_groups_mac: None,
			mouse: Some(mouse_motion),
			label: label.into(),
			plus: false,
			slash: false,
		}
	}

	pub fn label(label: impl Into<Cow<'static, str>>) -> Self {
		Self {
			key_groups: vec![],
			key_groups_mac: None,
			mouse: None,
			label: label.into(),
			plus: false,
			slash: false,
		}
	}

	pub fn keys_and_mouse(keys: impl IntoIterator<Item = Key>, mouse_motion: MouseMotion, label: impl Into<Cow<'static, str>>) -> Self {
		let keys = keys.into_iter().collect();
		Self {
			key_groups: vec![KeysGroup(keys)],
			key_groups_mac: None,
			mouse: Some(mouse_motion),
			label: label.into(),
			plus: false,
			slash: false,
		}
	}

	pub fn multi_keys_and_mouse(multi_keys: impl IntoIterator<Item = impl IntoIterator<Item = Key>>, mouse_motion: MouseMotion, label: impl Into<Cow<'static, str>>) -> Self {
		let key_groups = multi_keys.into_iter().map(|keys| KeysGroup(keys.into_iter().collect())).collect();
		Self {
			key_groups,
			key_groups_mac: None,
			mouse: Some(mouse_motion),
			label: label.into(),
			plus: false,
			slash: false,
		}
	}

	pub fn arrow_keys(label: impl Into<Cow<'static, str>>) -> Self {
		let multi_keys = [[Key::ArrowUp], [Key::ArrowRight], [Key::ArrowDown], [Key::ArrowLeft]];
		Self::multi_keys(multi_keys, label)
	}

	pub fn prepend_plus(mut self) -> Self {
		self.plus = true;
		self
	}

	pub fn prepend_slash(mut self) -> Self {
		self.slash = true;
		self
	}

	pub fn add_mac_keys(mut self, keys: impl IntoIterator<Item = Key>) -> Self {
		let mac_keys = keys.into_iter().collect();
		self.key_groups_mac = Some(vec![KeysGroup(mac_keys)]);
		self
	}
}
