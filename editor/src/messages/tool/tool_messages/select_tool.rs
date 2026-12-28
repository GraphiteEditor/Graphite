mod area_selection;
mod choosing;
mod layer_drag;
mod overlays;
mod pointer_target;
mod press;

use self::choosing::{LastClick, edit_layer_deepest_manipulation, edit_layer_shallowest_manipulation, shallowest_beside_selected};
use self::pointer_target::Hovered;
use self::press::{Press, PressKeys, panning_messages};
use super::tool_prelude::*;
use crate::consts::DRAG_THRESHOLD;
use crate::messages::input_mapper::utility_types::macros::action_shortcut;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::misc::{AlignAggregate, AlignAxis, FlipAxis, GroupFolderType};
use crate::messages::tool::common_functionality::auto_panning::AutoPanning;
use crate::messages::tool::common_functionality::color_selector::{
	DrawingToolState, apply_fill_color_pick, apply_fill_enabled, apply_stroke_color_pick, apply_stroke_enabled, apply_working_colors, has_paintable_selection, swap_fill_and_stroke_swatches,
	sync_drawing_state,
};
use crate::messages::tool::common_functionality::gizmos::gizmo_manager::GizmoManager;
use crate::messages::tool::common_functionality::pivot::{PivotControls, PivotGizmoType, pin_pivot_widget, pivot_options_widget, pivot_reference_point_widget};
use crate::messages::tool::common_functionality::stroke_options::{StrokeOptionsUpdate, apply_stroke_option, create_stroke_options_popover_widget};
use graphene_std::Color;
use graphene_std::transform::ReferencePoint;
use graphene_std::vector::misc::BooleanOperation;
use graphene_std::vector::style::FillChoice;
use std::fmt;

#[derive(ExtractField)]
pub struct SelectTool {
	tool_data: SelectToolData,
	drawing: DrawingToolState,
}

impl Default for SelectTool {
	fn default() -> Self {
		Self {
			tool_data: SelectToolData::default(),
			drawing: DrawingToolState::new(true),
		}
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum SelectOptionsUpdate {
	NestedSelectionBehavior(NestedSelectionBehavior),
	PivotGizmoType(PivotGizmoType),
	TogglePivotPinned,
	FillColor(FillChoice),
	FillEnabled(bool),
	StrokeColor(Option<Color>),
	StrokeEnabled(bool),
	StrokeOption(StrokeOptionsUpdate),
	WorkingColorsChanged,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Default, PartialEq, Eq, Clone, Copy, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum NestedSelectionBehavior {
	#[default]
	Shallowest,
	Deepest,
}

impl fmt::Display for NestedSelectionBehavior {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			NestedSelectionBehavior::Deepest => write!(f, "Deep Select"),
			NestedSelectionBehavior::Shallowest => write!(f, "Shallow Select"),
		}
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SelectToolPointerKeys {
	pub axis_align: Key,
	pub center: Key,
	pub duplicate: Key,
}

impl Default for SelectToolPointerKeys {
	fn default() -> Self {
		Self {
			axis_align: Key::Shift,
			center: Key::Alt,
			duplicate: Key::Alt,
		}
	}
}

#[impl_message(Message, ToolMessage, Select)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum SelectToolMessage {
	// Standard messages
	Abort,
	/// Ends a drag where it is, for a command given partway through it.
	FinishDrag,
	SelectionChanged,
	WorkingColorChanged,
	Overlays {
		context: OverlayContext,
	},
	/// Finds what's hovered while the overlays are hidden, which otherwise do that as they're drawn.
	FollowWithoutOverlays,

	// Tool-specific messages
	DragStart {
		extend_selection: Key,
		remove_from_selection: Key,
		select_deepest: Key,
		lasso_select: Key,
	},
	DragStop {
		remove_from_selection: Key,
	},
	EditLayer,
	EditLayerExec,
	Enter,
	/// Leaves a copy of the dragged layers where they are now.
	PlaceDuplicate,
	PointerMove {
		modifier_keys: SelectToolPointerKeys,
	},
	PointerOutsideViewport {
		modifier_keys: SelectToolPointerKeys,
	},
	SelectOptions {
		options: SelectOptionsUpdate,
	},
	SetPivot {
		position: ReferencePoint,
	},
}

impl ToolMetadata for SelectTool {
	fn icon_name(&self) -> String {
		"GeneralSelectTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Select Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Picks out whole layers to move, resize, and rotate them. Click a layer or drag a box around several, then drag them or their bounding box's handles. The Selection Mode decides whether a click reaches into groups.".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Select
	}
}

impl ToolEditTarget for SelectTool {
	fn edit_target(&self) -> EditTarget {
		match self.tool_data.press {
			Some(Press::Gizmo { .. }) => GizmoManager::edit_target(),
			_ => EditTarget::transform(),
		}
	}
}

impl ToolGuideGrabbing for SelectTool {
	fn grabs_guides(&self) -> bool {
		true
	}

	fn handle_under_pointer(&self) -> bool {
		self.tool_data.press.is_none() && self.tool_data.hovered.is_handle()
	}
}

impl ToolContextMenu for SelectTool {
	fn context_menu_available(&self) -> bool {
		self.tool_data.press.is_none()
	}

	fn context_menu_sections(&mut self, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) -> MenuListEntrySections {
		let ToolActionMessageContext { document, input, viewport, .. } = context;

		// Like a click, a right-click on a layer outside the selection selects it, so the menu acts on what was clicked, while one inside the selection keeps it
		if let Some(clicked) = document.click(input, viewport) {
			let metadata = document.metadata();
			let selected = document.network_interface.selected_nodes();
			let in_selection = clicked.ancestors(metadata).any(|layer| selected.selected_layers_contains(layer, metadata));

			if !in_selection {
				let layer = match self.tool_data.nested_selection_behavior {
					NestedSelectionBehavior::Deepest => document.find_deepest(&[clicked]),
					NestedSelectionBehavior::Shallowest => shallowest_beside_selected(clicked, document),
				}
				.unwrap_or(clicked);
				responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] });
			}
		}

		Vec::new()
	}
}

impl SelectTool {
	fn deep_selection_widget(&self) -> WidgetInstance {
		let layer_selection_behavior_entries = [NestedSelectionBehavior::Shallowest, NestedSelectionBehavior::Deepest]
			.iter()
			.map(|mode| {
				MenuListEntry::new(format!("{mode:?}")).label(mode.to_string()).on_commit(move |_| {
					SelectToolMessage::SelectOptions {
						options: SelectOptionsUpdate::NestedSelectionBehavior(*mode),
					}
					.into()
				})
			})
			.collect();

		DropdownInput::new(vec![layer_selection_behavior_entries])
			.selected_index(Some((self.tool_data.nested_selection_behavior == NestedSelectionBehavior::Deepest) as u32))
			.tooltip_label("Selection Mode")
			.tooltip_description(
				"Shallow Select: clicks initially select the least-nested layers and double clicks drill deeper into the folder hierarchy.\n\
				Deep Select: clicks directly select the most-nested layers in the folder hierarchy.",
			)
			.widget_instance()
	}

	fn alignment_widgets(&self, disabled: bool) -> impl Iterator<Item = WidgetInstance> + use<> {
		[AlignAxis::X, AlignAxis::Y]
			.into_iter()
			.flat_map(|axis| [(axis, AlignAggregate::Min), (axis, AlignAggregate::Center), (axis, AlignAggregate::Max)])
			.map(move |(axis, aggregate)| {
				let (icon, label) = match (axis, aggregate) {
					(AlignAxis::X, AlignAggregate::Min) => ("AlignLeft", "Align Left"),
					(AlignAxis::X, AlignAggregate::Center) => ("AlignHorizontalCenter", "Align Horizontal Center"),
					(AlignAxis::X, AlignAggregate::Max) => ("AlignRight", "Align Right"),
					(AlignAxis::Y, AlignAggregate::Min) => ("AlignTop", "Align Top"),
					(AlignAxis::Y, AlignAggregate::Center) => ("AlignVerticalCenter", "Align Vertical Center"),
					(AlignAxis::Y, AlignAggregate::Max) => ("AlignBottom", "Align Bottom"),
				};
				let description = match (axis, aggregate) {
					(AlignAxis::X, AlignAggregate::Min) => "Moves the selected layers so their left edges line up with the leftmost edge among them.",
					(AlignAxis::X, AlignAggregate::Center) => "Moves the selected layers left or right so their centers line up with the center of the whole selection.",
					(AlignAxis::X, AlignAggregate::Max) => "Moves the selected layers so their right edges line up with the rightmost edge among them.",
					(AlignAxis::Y, AlignAggregate::Min) => "Moves the selected layers so their top edges line up with the topmost edge among them.",
					(AlignAxis::Y, AlignAggregate::Center) => "Moves the selected layers up or down so their centers line up with the center of the whole selection.",
					(AlignAxis::Y, AlignAggregate::Max) => "Moves the selected layers so their bottom edges line up with the bottommost edge among them.",
				};
				IconButton::new(icon, 24)
					.tooltip_label(label)
					.tooltip_description(description)
					.on_update(move |_| DocumentMessage::AlignSelectedLayers { axis, aggregate }.into())
					.disabled(disabled)
					.widget_instance()
			})
	}

	fn flip_widgets(&self, disabled: bool) -> impl Iterator<Item = WidgetInstance> + use<> {
		[(FlipAxis::X, "FlipHorizontal", "Flip Horizontal"), (FlipAxis::Y, "FlipVertical", "Flip Vertical")]
			.into_iter()
			.map(move |(flip_axis, icon, label)| {
				let description = match flip_axis {
					FlipAxis::X => "Mirrors the selected layers left to right, around the center of the whole selection.",
					FlipAxis::Y => "Mirrors the selected layers top to bottom, around the center of the whole selection.",
				};
				IconButton::new(icon, 24)
					.tooltip_label(label)
					.tooltip_description(description)
					.on_update(move |_| DocumentMessage::FlipSelectedLayers { flip_axis }.into())
					.disabled(disabled)
					.widget_instance()
			})
	}

	fn boolean_widgets(&self, disabled: bool) -> Vec<WidgetInstance> {
		let list = <BooleanOperation as graphene_std::choice_type::ChoiceTypeStatic>::list();
		let mut buttons = list.iter().flat_map(|section| section.iter()).map(|(operation, info)| {
			IconButton::new(info.icon.unwrap(), 24)
				.tooltip_label(info.label)
				.tooltip_description(info.description.unwrap_or_default())
				.disabled(disabled)
				.on_update(move |_| {
					let group_folder_type = GroupFolderType::BooleanOperation(*operation);
					DocumentMessage::GroupSelectedLayers { group_folder_type }.into()
				})
				.widget_instance()
		});

		let mut toolbar = buttons.by_ref().take(4).collect::<Vec<_>>();
		toolbar.push(
			PopoverButton::new()
				.popover_layout(Layout(vec![LayoutGroup::row(buttons.collect())]))
				.tooltip_label("More Boolean Operations")
				.disabled(disabled)
				.widget_instance(),
		);
		toolbar
	}
}

impl LayoutHolder for SelectTool {
	fn layout(&self) -> Layout {
		let mut widgets = Vec::new();

		// Select mode (Deep/Shallow)
		widgets.push(self.deep_selection_widget());

		// Nine-position reference point of a custom pivot, then the choice of what to pivot about
		let pivot_controls = self.tool_data.pivot_controls;
		let is_custom_pivot = pivot_controls.state.is_pivot();
		widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
		widgets.push(pivot_reference_point_widget(
			self.tool_data.selected_layers_count == 0 || !is_custom_pivot,
			pivot_controls.reference_point,
		));
		widgets.push(pivot_options_widget(pivot_controls.state, pivot_controls.shown));

		// Pivot pin button
		let pin_active = is_custom_pivot && pivot_controls.pinned;
		let pin_enabled = is_custom_pivot && pivot_controls.reference_point == ReferencePoint::None;
		if pin_active || pin_enabled {
			widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());
			widgets.push(pin_pivot_widget(pin_active, pin_enabled));
		}

		// Fill/Stroke widget set (only shown when there's a paintable selection to apply edits to, so it goes after what's always there)
		if self.tool_data.paintable_layers_selected {
			widgets.push(Separator::new(SeparatorStyle::Section).widget_instance());

			widgets.append(&mut self.drawing.fill.create_widgets(
				"Fill:",
				|checkbox: &CheckboxInput| {
					SelectToolMessage::SelectOptions {
						options: SelectOptionsUpdate::FillEnabled(checkbox.checked),
					}
					.into()
				},
				|color: &ColorInput| {
					SelectToolMessage::SelectOptions {
						options: SelectOptionsUpdate::FillColor(FillChoice::from(&color.value)),
					}
					.into()
				},
			));

			widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
			widgets.push(
				IconButton::new("SwapHorizontal", 16)
					.tooltip_label("Swap Fill/Stroke Colors")
					.tooltip_description("Exchanges the fill and stroke colors of the selected layers. Strokes only take solid colors, so a gradient fill leaves the stroke with no color.")
					.tooltip_shortcut(action_shortcut!(ToolMessageDiscriminant::SwapFillAndStroke))
					.on_update(|_| ToolMessage::SwapFillAndStroke.into())
					.widget_instance(),
			);
			widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());

			widgets.append(&mut self.drawing.stroke.create_widgets(
				"Stroke:",
				|checkbox: &CheckboxInput| {
					SelectToolMessage::SelectOptions {
						options: SelectOptionsUpdate::StrokeEnabled(checkbox.checked),
					}
					.into()
				},
				|color: &ColorInput| {
					SelectToolMessage::SelectOptions {
						options: SelectOptionsUpdate::StrokeColor(color.value.as_solid().map(Color::from)),
					}
					.into()
				},
			));

			let weight_disabled = self.drawing.stroke.enabled == Some(false);
			widgets.push(create_stroke_options_popover_widget(&self.drawing, weight_disabled, |update| {
				SelectToolMessage::SelectOptions {
					options: SelectOptionsUpdate::StrokeOption(update),
				}
				.into()
			}));

			widgets.push(Separator::new(SeparatorStyle::Section).widget_instance());
		} else {
			widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
		}

		// Align
		let disabled = self.tool_data.selected_layers_count < 2;
		widgets.extend(self.alignment_widgets(disabled));

		// Flip
		let disabled = self.tool_data.selected_layers_count == 0;
		widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
		widgets.extend(self.flip_widgets(disabled));

		// Boolean
		widgets.push(Separator::new(SeparatorStyle::Unrelated).widget_instance());
		widgets.extend(self.boolean_widgets(disabled));

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for SelectTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		let mut drawing_options_changed = false;

		if matches!(&message, ToolMessage::SwapFillAndStroke) {
			swap_fill_and_stroke_swatches(&mut self.drawing, context.document);
			self.send_layout(responses, LayoutTarget::ToolOptions);
			return;
		}

		if matches!(&message, ToolMessage::Select(SelectToolMessage::SelectionChanged)) && sync_drawing_state(&mut self.drawing, true, true, context.global_tool_data, context.document) {
			self.send_layout(responses, LayoutTarget::ToolOptions);
		}

		if matches!(&message, ToolMessage::Select(SelectToolMessage::WorkingColorChanged)) {
			responses.add(SelectToolMessage::SelectOptions {
				options: SelectOptionsUpdate::WorkingColorsChanged,
			});
		}

		if let ToolMessage::Select(SelectToolMessage::SelectOptions { options: option_update }) = &message {
			match option_update {
				SelectOptionsUpdate::NestedSelectionBehavior(nested_selection_behavior) => {
					self.tool_data.nested_selection_behavior = *nested_selection_behavior;
					responses.add(ToolMessage::UpdateHints);
				}
				SelectOptionsUpdate::PivotGizmoType(gizmo_type) => {
					context.pivot_gizmo.state.choose(*gizmo_type);
					responses.add(ToolMessage::UpdateHints);
					responses.add(OverlaysMessage::Draw);
				}
				SelectOptionsUpdate::TogglePivotPinned => {
					context.pivot_gizmo.pivot.pinned = !context.pivot_gizmo.pivot.pinned;
					responses.add(ToolMessage::UpdateHints);
					responses.add(OverlaysMessage::Draw);
				}
				SelectOptionsUpdate::FillColor(fill_choice) => {
					apply_fill_color_pick(&mut self.drawing, fill_choice.clone(), context.document, responses);
					drawing_options_changed = true;
				}
				SelectOptionsUpdate::FillEnabled(enabled) => {
					apply_fill_enabled(&mut self.drawing, *enabled, context.global_tool_data, context.document, responses);
					drawing_options_changed = true;
				}
				SelectOptionsUpdate::StrokeColor(color) => {
					apply_stroke_color_pick(&mut self.drawing, *color, context.document, responses);
					drawing_options_changed = true;
				}
				SelectOptionsUpdate::StrokeEnabled(enabled) => {
					apply_stroke_enabled(&mut self.drawing, *enabled, context.global_tool_data, context.document, responses);
					drawing_options_changed = true;
				}
				SelectOptionsUpdate::StrokeOption(update) => {
					apply_stroke_option(&mut self.drawing, update.clone(), context.document, responses);
					drawing_options_changed = true;
				}
				SelectOptionsUpdate::WorkingColorsChanged => {
					apply_working_colors(&mut self.drawing, context.global_tool_data, context.document);
					drawing_options_changed = true;
				}
			}
		}

		let is_for_select_tool = matches!(message, ToolMessage::Select(_));
		let selection_changed = matches!(message, ToolMessage::Select(SelectToolMessage::SelectionChanged));
		let was_pressed = self.tool_data.press.is_some();
		let was_snapping = self.tool_data.press.as_ref().is_some_and(Press::snaps);

		match message {
			// Something else, like a transform, may have shown its own hints or cursor meanwhile
			ToolMessage::UpdateHints => {
				self.tool_data.hover(context);
				self.tool_data.show_hints(true, context.document, responses);
			}
			ToolMessage::UpdateCursor => {
				self.tool_data.hover(context);
				let cursor = self.tool_data.cursor();
				self.tool_data.cursor = cursor.clone();
				responses.add(FrontendMessage::UpdateMouseCursor { cursor });
			}
			ToolMessage::Select(message) => self.tool_data.follow(message, context, responses),
			_ => {}
		}
		let is_pressed = self.tool_data.press.is_some();

		// However a press ends, its snapping gesture ends with it
		if was_snapping && !is_pressed {
			context.snap_session.end_gesture();
			responses.add(OverlaysMessage::Draw);
		}

		// What's hovered can change with the selection and once a press ends, both right away and as that has rendered
		if !context.document.overlays_visibility_settings.all() && !is_pressed && (was_pressed || selection_changed) {
			responses.add(SelectToolMessage::FollowWithoutOverlays);
			if was_pressed {
				let messages = vec![SelectToolMessage::FollowWithoutOverlays.into()];
				responses.add(DeferMessage::AfterGraphRun { messages });
			}
		}

		// The hints keep up with what's selected and stacked under the pointer, except in place of a transform's or a pan's
		let shows_others_hints = context.gives_way || !context.input.mouse.mouse_keys.is_empty();
		if is_for_select_tool && (is_pressed || was_pressed || !shows_others_hints) {
			self.tool_data.show_hints(false, context.document, responses);
		}

		let pivot_controls = PivotControls::of(context.pivot_gizmo, context.document.overlays_visibility_settings.pivot);
		let pivot_controls_changed = pivot_controls != self.tool_data.pivot_controls;
		self.tool_data.pivot_controls = pivot_controls;

		if pivot_controls_changed || self.tool_data.selected_layers_changed || drawing_options_changed {
			// Send the layout containing the updated pivot position (a bit ugly to do it here rather than in the tool data, but that doesn't have the `SelectTool`)
			self.send_layout(responses, LayoutTarget::ToolOptions);
			self.tool_data.selected_layers_changed = false;
		}
	}

	fn actions(&self) -> ActionList {
		let mut common = actions!(SelectToolMessageDiscriminant;
			PointerMove,
			Abort,
			EditLayer,
			EditLayerExec,
			Enter,
		);

		let additional = match self.tool_data.press {
			None => actions!(SelectToolMessageDiscriminant; DragStart),
			Some(Press::Area(_)) => actions!(SelectToolMessageDiscriminant; DragStart, DragStop),
			Some(Press::Layers(_)) => actions!(SelectToolMessageDiscriminant; DragStop, PlaceDuplicate),
			Some(_) => actions!(SelectToolMessageDiscriminant; DragStop),
		};
		common.extend(additional);

		common
	}
}

impl ToolTransition for SelectTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			tool_abort: Some(SelectToolMessage::Abort.into()),
			tool_finish_drag: Some(SelectToolMessage::FinishDrag.into()),
			selection_changed: Some(SelectToolMessage::SelectionChanged.into()),
			graph_changed: Some(SelectToolMessage::SelectionChanged.into()),
			working_color_changed: Some(SelectToolMessage::WorkingColorChanged.into()),
			overlay_provider: Some(|context| SelectToolMessage::Overlays { context }.into()),
			..Default::default()
		}
	}
}

#[derive(Default)]
struct SelectToolData {
	/// The gesture under way, with all that only matters during it.
	press: Option<Press>,
	/// What's under the pointer as of the latest move or redraw at rest.
	hovered: Hovered,
	/// The handles that change the parameters of selected shapes, of which one may be hovered or dragged.
	gizmo_manager: GizmoManager,
	last_click: Option<LastClick>,
	/// Where the pointer was in the viewport as of the latest press or move, and whether it has moved since the press.
	followed_to: DVec2,
	has_moved: bool,
	/// The cursor last shown.
	cursor: MouseCursorIcon,
	/// The hints last shown, besides those of anything else that shows its own meanwhile.
	hints_shown: HintData,
	/// What the control bar last showed of the pivot.
	pivot_controls: PivotControls,
	nested_selection_behavior: NestedSelectionBehavior,
	selected_layers_count: usize,
	/// Whether any selected layer can take paint, controlling the visibility of the fill/stroke widget row.
	paintable_layers_selected: bool,
	selected_layers_changed: bool,
	auto_panning: AutoPanning,
}

impl SelectToolData {
	/// Finds what's under the pointer, unless a press has hold of something.
	fn hover(&mut self, context: &ToolActionMessageContext) {
		if self.press.is_none() {
			self.hovered = Hovered::find(&mut self.gizmo_manager, self.last_click.as_ref(), context);
		}
	}

	/// Finds what's under the pointer and shows the cursor for it, which after a drag waits for a render that has everything where it was left.
	fn follow_pointer(&mut self, context: &ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		self.hover(context);
		if !context.node_graph.is_rendering(context.document_id) && !context.gives_way {
			self.update_cursor(responses);
		}
	}

	/// Whether the pointer was let go somewhere that no move told of, which a press that's still a click only counts past a slip.
	fn lacks_last_move(&self, input: &InputPreprocessorMessageHandler) -> bool {
		let places_corners = matches!(&self.press, Some(Press::Area(area)) if area.is_polygonal());
		let slip = if self.has_moved { 0. } else { DRAG_THRESHOLD };
		self.press.is_some() && !places_corners && self.followed_to.distance(input.mouse.position) > slip
	}

	/// Takes in what the control bar goes by of the selection.
	fn note_selection(&mut self, document: &DocumentMessageHandler) {
		let selected_layers_count = document.network_interface.selected_nodes().selected_unlocked_layers(&document.network_interface).count();
		let paintable_layers_selected = has_paintable_selection(document);

		self.selected_layers_changed = selected_layers_count != self.selected_layers_count || paintable_layers_selected != self.paintable_layers_selected;
		self.selected_layers_count = selected_layers_count;
		self.paintable_layers_selected = paintable_layers_selected;
	}

	/// The cursor for the press under way or for what's hovered.
	fn cursor(&self) -> MouseCursorIcon {
		match &self.press {
			Some(press) => press.cursor().unwrap_or_else(|| self.cursor.clone()),
			None => self.hovered.cursor(&self.gizmo_manager),
		}
	}

	fn update_cursor(&mut self, responses: &mut VecDeque<Message>) {
		let cursor = self.cursor();
		if self.cursor != cursor {
			self.cursor = cursor.clone();
			responses.add(FrontendMessage::UpdateMouseCursor { cursor });
		}
	}

	/// Shows the hints for what's going on now if they've changed, or if they're to `replace` any that something else has shown.
	fn show_hints(&mut self, replace: bool, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		if let Some(hints) = self.hints(document)
			&& (replace || hints != self.hints_shown)
		{
			hints.send_layout(responses);
			self.hints_shown = hints;
		}
	}

	/// The hints for the press under way or for what's hovered, or `None` to leave those shown.
	fn hints(&self, document: &DocumentMessageHandler) -> Option<HintData> {
		if let Some(press) = &self.press {
			return press.hints(document);
		}

		let shallow = self.nested_selection_behavior == NestedSelectionBehavior::Shallowest;
		let mut select = vec![HintInfo::mouse(MouseMotion::Lmb, "Select Object"), HintInfo::keys([Key::Shift], "Extend").prepend_plus()];
		if self.hovered.cycles {
			select.push(HintInfo::keys([Key::Accel], "Cycle Overlapping").prepend_plus());
		} else if shallow {
			select.push(HintInfo::keys([Key::Accel], "Deepest").prepend_plus());
		}
		if shallow {
			select.push(HintInfo::mouse(MouseMotion::LmbDouble, "Deepen"));
		}

		Some(HintData(vec![
			HintGroup(select),
			HintGroup(vec![
				HintInfo::mouse(MouseMotion::LmbDrag, "Select Area"),
				HintInfo::keys([Key::Shift], "Extend").prepend_plus(),
				HintInfo::keys([Key::Alt], "Subtract").prepend_plus(),
				HintInfo::keys([Key::Control], "Lasso").prepend_plus(),
			]),
			// TODO: Make all the following hints only appear if there is at least one selected layer
			HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Drag Selected")]),
			HintGroup(vec![HintInfo::multi_keys([[Key::KeyG], [Key::KeyR], [Key::KeyS]], "Grab/Rotate/Scale Selected")]),
			HintGroup(vec![
				HintInfo::arrow_keys("Nudge Selected"),
				HintInfo::keys([Key::Shift], "10x").prepend_plus(),
				HintInfo::keys([Key::Alt], "Resize Corner").prepend_plus(),
				HintInfo::keys([Key::Control], "Other Corner").prepend_plus(),
			]),
			HintGroup(vec![
				HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Move Duplicate"),
				HintInfo::keys([Key::Control, Key::KeyD], "Duplicate").add_mac_keys([Key::Command, Key::KeyD]),
			]),
		]))
	}

	fn follow(&mut self, message: SelectToolMessage, context: &mut ToolActionMessageContext, responses: &mut VecDeque<Message>) {
		let input = context.input;
		let held = |key: Key| input.keyboard.key(key);

		match message {
			SelectToolMessage::Overlays { context: overlay_context } => self.draw_overlays(overlay_context, context, responses),
			SelectToolMessage::FollowWithoutOverlays => self.follow_pointer(context, responses),
			SelectToolMessage::DragStart {
				extend_selection,
				remove_from_selection,
				select_deepest,
				lasso_select,
			} => {
				let keys = PressKeys {
					extend: held(extend_selection),
					subtract: held(remove_from_selection),
					deepest: held(select_deepest),
					lasso: held(lasso_select),
				};
				match &mut self.press {
					Some(Press::Area(area)) => area.pressed_again(context, responses),
					Some(_) => {}
					None => {
						// The shapes, selection, or keys may have changed since the pointer last moved
						self.hover(context);
						let target = std::mem::take(&mut self.hovered).target;
						self.press = Some(Press::begin(target, keys, self.nested_selection_behavior, &mut self.gizmo_manager, context, responses));
						(self.followed_to, self.has_moved) = (input.mouse.position, false);
					}
				}
			}
			SelectToolMessage::PointerMove { modifier_keys } => {
				(self.followed_to, self.has_moved) = (input.mouse.position, true);
				if let Some(press) = self.press.take() {
					self.press = press.moved(modifier_keys, &mut self.gizmo_manager, &mut self.auto_panning, context, responses);
				} else {
					self.hover(context);
					responses.add(OverlaysMessage::Draw);
				}
				self.update_cursor(responses);
			}
			SelectToolMessage::PointerOutsideViewport { modifier_keys } => {
				if self.press.as_ref().is_some_and(Press::pans) {
					self.auto_panning.shift_viewport(input, context.viewport, responses);
				} else {
					self.auto_panning.stop(&panning_messages(modifier_keys), responses);
				}
			}
			SelectToolMessage::DragStop { .. } if self.lacks_last_move(input) => {
				responses.add(SelectToolMessage::PointerMove { modifier_keys: Default::default() });
				responses.add(message);
			}
			SelectToolMessage::DragStop { remove_from_selection } => {
				if let Some(press) = self.press.take() {
					self.press = press.released(held(remove_from_selection), &mut self.gizmo_manager, &mut self.last_click, context, responses);
				}
			}
			SelectToolMessage::PlaceDuplicate => {
				if let Some(Press::Layers(drag)) = &mut self.press
					&& !context.input.key_repeat
				{
					drag.place_duplicate(context.document, responses);
				}
			}
			SelectToolMessage::Enter => match self.press.take() {
				Some(press @ (Press::Area(_) | Press::Layers(_))) => self.press = press.finished(context, responses),
				Some(press) => self.press = press.released(false, &mut self.gizmo_manager, &mut self.last_click, context, responses),
				None => {
					// With a text layer alone selected, its text is edited
					let selected_nodes = context.document.network_interface.selected_nodes();
					let selected: Vec<_> = selected_nodes.selected_layers(context.document.metadata()).collect();
					if let [layer] = selected[..] {
						edit_layer_deepest_manipulation(layer, false, &context.document.network_interface, responses);
					}
				}
			},
			// A double-click finishes a polygonal lasso
			SelectToolMessage::EditLayer if matches!(&self.press, Some(Press::Area(area)) if area.is_polygonal()) => {
				self.press = self.press.take().and_then(|press| press.finished(context, responses));
			}
			// Two clicks for the deepest layer in a row are each their own click where they go down through layers
			SelectToolMessage::EditLayer if held(Key::Accel) && self.last_click.as_ref().is_some_and(|click| click.drilled_through) => {}
			SelectToolMessage::EditLayer => {
				responses.add(DeferMessage::AfterGraphRun {
					messages: vec![SelectToolMessage::EditLayerExec.into()],
				});
			}
			SelectToolMessage::EditLayerExec => {
				let document = &context.document;
				if let Some(clicked) = document.click(input, context.viewport) {
					match self.nested_selection_behavior {
						NestedSelectionBehavior::Shallowest => edit_layer_shallowest_manipulation(document, clicked, responses),
						NestedSelectionBehavior::Deepest => edit_layer_deepest_manipulation(clicked, true, &document.network_interface, responses),
					}
				}
			}
			SelectToolMessage::Abort => {
				if let Some(press) = self.press.take() {
					press.canceled(&mut self.gizmo_manager, context, responses);
				} else {
					responses.add(OverlaysMessage::Draw);

					// Escape with nothing under way puts back to sleep whatever resting the pointer had woken
					context.snap_session.sleep_all();
				}
			}
			SelectToolMessage::FinishDrag => {
				// A box or lasso has no step of history under way
				if let Some(press) = self.press.take_if(|press| !matches!(press, Press::Area(_))) {
					press.finished_partway(&mut self.gizmo_manager, context, responses);
				}
			}
			SelectToolMessage::SetPivot { position } => {
				context.pivot_gizmo.pivot.choose_reference_point(position);
				responses.add(OverlaysMessage::Draw);
			}
			SelectToolMessage::SelectionChanged => {
				self.note_selection(context.document);
				if let Some(press) = &mut self.press {
					press.let_go_of_deselected(&mut self.gizmo_manager, context.document);
				}
			}
			// These are for the control bar
			SelectToolMessage::WorkingColorChanged | SelectToolMessage::SelectOptions { .. } => {}
		}
	}
}

#[cfg(test)]
mod test_select_tool {
	use super::{NestedSelectionBehavior, PivotGizmoType, ReferencePoint, SelectOptionsUpdate, StrokeOptionsUpdate};
	use crate::messages::frontend::utility_types::MouseCursorIcon;
	use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
	use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
	use crate::messages::portfolio::document::overlays::utility_types::{OverlayContext, OverlaysType, RenderedLayers};
	use crate::messages::portfolio::document::utility_types::misc::{GridSnapping, GridType, GroupFolderType};
	use crate::messages::tool::common_functionality::shapes::shape_utility::ShapeType;
	use crate::messages::tool::common_functionality::snap_session::{SnapSession, WAKE_DWELL_ON_APPROACH};
	use crate::messages::tool::tool_messages::shape_tool::ShapeOptionsUpdate;
	use crate::test_utils::test_prelude::*;
	use glam::DAffine2;
	use snapping::{Awake, Engagement, Highlight, Kind};
	use std::f64::consts::FRAC_PI_2;

	/// Draws a rectangle between two viewport positions, which leaves it selected, and returns its layer.
	async fn draw_rectangle(editor: &mut EditorTestUtils, from: DVec2, to: DVec2) -> LayerNodeIdentifier {
		editor.draw_rect(from.x, from.y, to.x, to.y).await;
		let layer = editor.get_selected_layer().await.expect("the drawn rectangle should be selected");
		assert_bounds(editor, layer, [from, to]);
		layer
	}

	/// The least and greatest corners of a layer's bounding box in the viewport.
	fn bounds(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> [DVec2; 2] {
		editor.active_document().metadata().bounding_box_viewport(layer).expect("the layer should have a bounding box")
	}

	fn assert_bounds(editor: &EditorTestUtils, layer: LayerNodeIdentifier, expected: [DVec2; 2]) {
		let [min, max] = bounds(editor, layer);
		let [expected_min, expected_max] = expected;
		assert!(
			min.distance(expected_min) < 1e-6 && max.distance(expected_max) < 1e-6,
			"the layer spans {min} to {max} rather than {expected_min} to {expected_max}"
		);
	}

	#[tokio::test]
	async fn dragging_the_rulers_origin_over_the_cage_keeps_its_cursor() {
		use crate::messages::portfolio::document::rulers::RulerPart;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(300., 300., 500., 450.).await;
		editor.select_tool(ToolType::Select).await;
		editor.move_mouse(5., 5., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(GuideDragMessage::RulerPressed { part: RulerPart::Corner }).await;

		// Over the cage's left edge, then the rectangle
		for x in [100., 300., 400.] {
			editor.move_mouse(x, 380., ModifierKeys::empty(), MouseKeys::LEFT).await;
			let sent = editor.dispatch(SelectToolMessage::Overlays { context: OverlayContext::default() });
			assert!(!sent.iter().any(|message| matches!(message, FrontendMessage::UpdateMouseCursor { .. })), "at {x}");
		}
	}

	#[tokio::test]
	async fn swapping_fill_and_stroke_gives_each_selected_layer_its_own_colors_swapped_except_in_the_fill_tool() {
		use crate::messages::tool::common_functionality::graph_modification_utils::{get_fill_color, get_fill_id, get_stroke_color, get_stroke_id};

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let both = draw_rectangle(&mut editor, DVec2::new(0., 0.), DVec2::new(50., 50.)).await;
		let only_filled = draw_rectangle(&mut editor, DVec2::new(100., 0.), DVec2::new(150., 50.)).await;

		editor.handle_message(GraphOperationMessage::FillColorSet { layer: both, color: Some(Color::RED) }).await;
		let color = Some(Color::BLUE);
		editor.handle_message(GraphOperationMessage::FillColorSet { layer: only_filled, color }).await;
		let stroke_node = get_stroke_id(only_filled, &editor.active_document().network_interface).unwrap();
		let node_ids = vec![stroke_node];
		editor.handle_message(NodeGraphMessage::DeleteNodes { node_ids, delete_children: true }).await;

		// The fill and stroke of a layer, where the outer option is whether it has the node at all
		let paint = |editor: &EditorTestUtils, layer| {
			let network_interface = &editor.active_document().network_interface;
			let fill = get_fill_id(layer, network_interface).map(|_| get_fill_color(layer, network_interface));
			let stroke = get_stroke_id(layer, network_interface).map(|_| get_stroke_color(layer, network_interface).flatten());
			(fill, stroke)
		};
		let before = [both, only_filled].map(|layer| paint(&editor, layer));
		assert_eq!(before[0].0, Some(Some(Color::RED)));
		assert_eq!(before[1], (Some(Some(Color::BLUE)), None));
		let swapped = before.map(|(fill, stroke)| (stroke, fill));

		// The Navigate tool has no swatches of its own
		for tool in [ToolType::Select, ToolType::Rectangle, ToolType::Pen, ToolType::Path, ToolType::Navigate] {
			editor.select_tool(tool).await;
			editor.handle_message(DocumentMessage::SelectAllLayers).await;
			editor.press(Key::KeyX, ModifierKeys::SHIFT).await;
			assert_eq!([both, only_filled].map(|layer| paint(&editor, layer)), swapped, "{tool:?}");

			editor.handle_message(DocumentMessage::Undo).await;
			assert_eq!([both, only_filled].map(|layer| paint(&editor, layer)), before, "one undo restores both in {tool:?}");
		}

		// The Fill tool paints what's under the pointer, so what's selected is left alone
		editor.select_tool(ToolType::Fill).await;
		editor.handle_message(DocumentMessage::SelectAllLayers).await;
		editor.press(Key::KeyX, ModifierKeys::SHIFT).await;
		assert_eq!([both, only_filled].map(|layer| paint(&editor, layer)), before);
	}

	#[tokio::test]
	async fn x_swaps_the_working_colors_and_leaves_the_selected_layers_as_they_are() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_fill_color;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, DVec2::new(0., 0.), DVec2::new(50., 50.)).await;
		editor.select_tool(ToolType::Select).await;
		editor.select_primary_color(Color::RED).await;
		editor.select_secondary_color(Color::BLUE).await;
		let fill = get_fill_color(layer, &editor.active_document().network_interface);

		editor.press(Key::KeyX, ModifierKeys::empty()).await;
		let working_colors = &editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.document_tool_data;
		assert_eq!((working_colors.primary_color, working_colors.secondary_color), (Color::BLUE, Color::RED));
		assert_eq!(get_fill_color(layer, &editor.active_document().network_interface), fill);
	}

	/// Whether the status bar's hints list the label once the pointer has moved to a viewport position.
	async fn hints_list_at(editor: &mut EditorTestUtils, position: DVec2, label: &str) -> bool {
		use crate::messages::layout::utility_types::layout_widget::LayoutTarget;

		editor.move_mouse(position.x, position.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		let hints = editor.editor.dispatcher.message_handlers.layout_message_handler.layout(LayoutTarget::StatusBarHints);
		format!("{hints:?}").contains(&format!("\"{label}\""))
	}

	#[tokio::test]
	async fn control_clicking_the_same_spot_again_cycles_through_the_layers_there_in_either_mode_and_a_drag_moves_the_one_reached() {
		for mode in [NestedSelectionBehavior::Shallowest, NestedSelectionBehavior::Deepest] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let mut layers = Vec::new();
			for inset in [0., 10., 20.] {
				layers.push(draw_rectangle(&mut editor, DVec2::splat(100. + inset), DVec2::splat(200. - inset)).await);
			}

			// In a group, which only the shallow mode selects as a whole with a plain click
			editor.handle_message(DocumentMessage::SelectAllLayers).await;
			let group_folder_type = GroupFolderType::Layer;
			editor.handle_message(DocumentMessage::GroupSelectedLayers { group_folder_type }).await;
			editor.select_tool(ToolType::Select).await;
			let options = SelectOptionsUpdate::NestedSelectionBehavior(mode);
			editor.handle_message(SelectToolMessage::SelectOptions { options }).await;
			editor.handle_message(DocumentMessage::DeselectAllLayers).await;
			let [bottom, middle, top] = layers[..] else { panic!("Expected three rectangles") };

			let shallow = mode == NestedSelectionBehavior::Shallowest;
			let (here, elsewhere) = (DVec2::splat(150.), DVec2::splat(130.));
			assert!(!hints_list_at(&mut editor, here, "Cycle Overlapping").await);
			assert_eq!(hints_list_at(&mut editor, here, "Deepest").await, shallow);

			// A few pixels of jitter still count as the same spot
			for (jitter, expected) in [(0., top), (2., middle), (0., bottom), (3., top), (0., middle)] {
				editor.click_tool(ToolType::Select, MouseKeys::LEFT, DVec2::splat(150. + jitter), ModifierKeys::CONTROL).await;
				assert_eq!(editor.get_selected_layer().await, Some(expected));

				// The hint is for what the next click here does
				assert!(hints_list_at(&mut editor, here, "Cycle Overlapping").await);
				assert!(!hints_list_at(&mut editor, here, "Deepest").await);
			}

			// Elsewhere it's the topmost again
			assert!(!hints_list_at(&mut editor, elsewhere, "Cycle Overlapping").await);
			assert_eq!(hints_list_at(&mut editor, elsewhere, "Deepest").await, shallow);
			editor.click_tool(ToolType::Select, MouseKeys::LEFT, DVec2::splat(130.), ModifierKeys::CONTROL).await;
			assert_eq!(editor.get_selected_layer().await, Some(top));

			// Pressed there again, it's the one reached that's dragged, though another covers it
			editor.click_tool(ToolType::Select, MouseKeys::LEFT, DVec2::splat(130.), ModifierKeys::CONTROL).await;
			let left_of = |editor: &EditorTestUtils, layer| editor.active_document().metadata().bounding_box_viewport(layer).unwrap()[0].x;
			let before = [top, middle, bottom].map(|layer| left_of(&editor, layer));
			editor.drag_path(&[DVec2::splat(130.), DVec2::new(330., 130.)], ModifierKeys::CONTROL).await;
			let moved = [top, middle, bottom].map(|layer| left_of(&editor, layer));
			assert!(moved[0] == before[0] && moved[2] == before[2] && moved[1] > before[1] + 150., "{before:?} {moved:?}");
			assert_eq!(editor.get_selected_layer().await, Some(middle));
		}
	}

	#[tokio::test]
	async fn cycling_counts_from_the_same_place_on_the_artwork_and_leaves_the_hints_of_a_transform() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let mut layers = Vec::new();
		for inset in [0., 10.] {
			layers.push(draw_rectangle(&mut editor, DVec2::splat(100. + inset), DVec2::splat(200. - inset)).await);
		}
		editor.select_tool(ToolType::Select).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.click_tool(ToolType::Select, MouseKeys::LEFT, DVec2::splat(150.), ModifierKeys::CONTROL).await;
		assert_eq!(editor.get_selected_layer().await, Some(layers[1]));
		assert!(hints_list_at(&mut editor, DVec2::splat(150.), "Cycle Overlapping").await);

		// While it's being grabbed, the hints stay those of that
		editor.handle_message(TransformLayerMessage::BeginGrab).await;
		assert!(!hints_list_at(&mut editor, DVec2::splat(190.), "Select Object").await);
		editor.handle_message(TransformLayerMessage::CancelTransformOperation).await;

		// With the canvas moved, what's under the pointer is another place
		editor.handle_message(NavigationMessage::CanvasPan { delta: DVec2::new(30., 0.) }).await;
		assert!(!hints_list_at(&mut editor, DVec2::splat(150.), "Cycle Overlapping").await);
		editor.click_tool(ToolType::Select, MouseKeys::LEFT, DVec2::splat(150.), ModifierKeys::CONTROL).await;
		assert_eq!(editor.get_selected_layer().await, Some(layers[1]));
	}

	#[tokio::test]
	async fn what_is_under_a_still_pointer_follows_the_layers_and_the_view() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, DVec2::splat(100.), DVec2::splat(200.)).await;
		let under = |editor: &EditorTestUtils, pointer: DVec2| {
			let document = editor.active_document();
			document.click_based_on_position(document.metadata().document_to_viewport.inverse().transform_point2(pointer))
		};
		let shift = |by: f64| GraphOperationMessage::TransformChange {
			layer,
			transform: DAffine2::from_translation(DVec2::new(by, 0.)),
			transform_in: TransformIn::Viewport,
			skip_rerender: false,
		};

		let [inside, beside] = [DVec2::splat(150.), DVec2::new(250., 150.)];
		assert_eq!(
			[inside, inside, beside, beside, inside].map(|pointer| under(&editor, pointer)),
			[Some(layer), Some(layer), None, None, Some(layer)]
		);
		assert_eq!(under(&editor, beside), None);

		editor.handle_message(shift(100.)).await;
		assert_eq!(under(&editor, beside), Some(layer));
		editor.handle_message(shift(-100.)).await;
		assert_eq!(under(&editor, beside), None);

		editor.handle_message(NavigationMessage::CanvasPan { delta: DVec2::new(100., 0.) }).await;
		assert_eq!(under(&editor, beside), Some(layer));
		editor.handle_message(NodeGraphMessage::ToggleSelectedVisibility).await;
		assert_eq!(under(&editor, beside), None);
	}

	#[tokio::test]
	async fn hovering_a_selected_shape_squashed_flat_does_nothing() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, DVec2::splat(100.), DVec2::splat(200.)).await;
		let (transform, transform_in, skip_rerender) = (DAffine2::from_scale(DVec2::new(1., 0.)), TransformIn::Local, false);
		editor
			.handle_message(GraphOperationMessage::TransformChange {
				layer,
				transform,
				transform_in,
				skip_rerender,
			})
			.await;
		editor.select_tool(ToolType::Select).await;
		editor.move_mouse(150., 100., ModifierKeys::empty(), MouseKeys::empty()).await;

		let context = OverlayContext::default();
		editor.handle_message(SelectToolMessage::Overlays { context: context.clone() }).await;
		context.render(&RenderedLayers::default());
		assert_eq!(editor.get_selected_layer().await, Some(layer));
	}

	/// Presses the Select tool at a viewport position, which takes hold of the layer there.
	async fn press_at(editor: &mut EditorTestUtils, position: DVec2) {
		editor.select_tool(ToolType::Select).await;
		editor.move_mouse(position.x, position.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(position.x, position.y, ModifierKeys::empty()).await;
	}

	async fn move_to(editor: &mut EditorTestUtils, position: DVec2, modifier_keys: ModifierKeys) {
		editor.move_mouse(position.x, position.y, modifier_keys, MouseKeys::LEFT).await;
	}

	async fn drag(editor: &mut EditorTestUtils, from: DVec2, to: DVec2, modifier_keys: ModifierKeys) {
		press_at(editor, from).await;
		move_to(editor, to, modifier_keys).await;
		editor.left_mouseup(to.x, to.y, modifier_keys).await;
	}

	/// Takes hold of the transform cage at a viewport position, once drawing the overlays has laid it around the selected layers.
	async fn press_cage_at(editor: &mut EditorTestUtils, position: DVec2) {
		editor.select_tool(ToolType::Select).await;
		editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;
		editor.move_mouse(position.x, position.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(position.x, position.y, ModifierKeys::empty()).await;
	}

	async fn resize(editor: &mut EditorTestUtils, from: DVec2, to: DVec2, modifier_keys: ModifierKeys) {
		press_cage_at(editor, from).await;
		move_to(editor, to, modifier_keys).await;
		editor.left_mouseup(to.x, to.y, modifier_keys).await;
	}

	#[tokio::test]
	async fn the_pin_at_the_origin_moves_every_selected_layer_even_with_something_over_it_and_clicking_it_changes_nothing() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let selected = [
			draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(300., 220.)).await,
			draw_rectangle(&mut editor, DVec2::new(400., 100.), DVec2::new(500., 220.)).await,
		];

		// Another layer covers the origin of the first, in its middle
		let cover = draw_rectangle(&mut editor, DVec2::new(170., 130.), DVec2::new(230., 190.)).await;
		let nodes = selected.map(|layer| layer.to_node()).to_vec();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: nodes.clone() }).await;
		let selection = |editor: &EditorTestUtils| editor.active_document().network_interface.selected_nodes().selected_nodes().copied().collect::<HashSet<_>>();
		let origin = DVec2::new(200., 160.);

		press_at(&mut editor, origin).await;
		editor.left_mouseup(origin.x, origin.y, ModifierKeys::empty()).await;
		assert_eq!(selection(&editor), nodes.iter().copied().collect::<HashSet<_>>());

		// Far enough from everything not to snap
		drag(&mut editor, origin, origin + DVec2::new(37., 391.), ModifierKeys::empty()).await;
		assert_bounds(&editor, selected[0], [DVec2::new(137., 491.), DVec2::new(337., 611.)]);
		assert_bounds(&editor, selected[1], [DVec2::new(437., 491.), DVec2::new(537., 611.)]);
		assert_bounds(&editor, cover, [DVec2::new(170., 130.), DVec2::new(230., 190.)]);
	}

	#[tokio::test]
	async fn with_the_pivot_behind_an_origin_the_pin_moves_the_layer_and_the_crosshair_around_it_moves_the_pivot() {
		let origin = DVec2::new(200., 160.);
		let travel = DVec2::new(37., 391.);
		let corners = [DVec2::new(100., 100.), DVec2::new(300., 220.)];

		let beside = origin + DVec2::new(8., 0.);
		for (gizmo_type, press, moves_layer) in [
			(PivotGizmoType::Pivot, origin, true),
			(PivotGizmoType::Pivot, beside, false),
			(PivotGizmoType::Average, origin, true),
			(PivotGizmoType::Average, beside, false),
			(PivotGizmoType::Active, origin, false),
			(PivotGizmoType::Active, beside, true),
		] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let layer = draw_rectangle(&mut editor, corners[0], corners[1]).await;
			show_the_pivot(&mut editor).await;
			let options = SelectOptionsUpdate::PivotGizmoType(gizmo_type);
			editor.handle_message(SelectToolMessage::SelectOptions { options }).await;
			editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;

			drag(&mut editor, press, press + travel, ModifierKeys::empty()).await;
			let expected = if moves_layer { corners.map(|corner| corner + travel) } else { corners };
			assert_bounds(&editor, layer, expected);

			// Either way the pivot ends up there, since it goes along with the layer
			let pivot = pivot_in_document(&editor);
			assert!(pivot.distance(origin + travel) < 1e-6, "{gizmo_type:?} pressed at {press}: the pivot is at {pivot}");
		}
	}

	#[tokio::test]
	async fn with_individual_origins_the_cage_turns_layers_in_place_and_resizes_them_in_place_only_with_alt() {
		let boxes = [[DVec2::new(100., 100.), DVec2::new(200., 160.)], [DVec2::new(400., 100.), DVec2::new(500., 160.)]];
		let middles = boxes.map(|[min, max]| (min + max) / 2.);

		// The right edge is dragged by a quarter of the distance from the middle of the cage, and a turn is made from beyond its corner
		let edge = DVec2::new(500., 130.);
		let corner = DVec2::new(514., 174.);
		let widened = DVec2::new(125., 60.);
		for (press, release, modifier_keys, expected_middles, expected_size) in [
			(edge, edge + DVec2::new(50., 0.), ModifierKeys::ALT, middles, widened),
			(edge, edge + DVec2::new(100., 0.), ModifierKeys::empty(), [DVec2::new(162.5, 130.), DVec2::new(537.5, 130.)], widened),
			(corner, turned(corner, DVec2::new(300., 130.), FRAC_PI_2), ModifierKeys::SHIFT, middles, DVec2::new(60., 100.)),
		] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let first = draw_rectangle(&mut editor, boxes[0][0], boxes[0][1]).await;
			let second = draw_rectangle(&mut editor, boxes[1][0], boxes[1][1]).await;
			editor.select_tool(ToolType::Select).await;
			let options = SelectOptionsUpdate::PivotGizmoType(PivotGizmoType::Individual);
			editor.handle_message(SelectToolMessage::SelectOptions { options }).await;
			let nodes = vec![first.to_node(), second.to_node()];
			editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

			press_cage_at(&mut editor, press).await;
			move_to(&mut editor, release, modifier_keys).await;
			editor.left_mouseup(release.x, release.y, modifier_keys).await;
			for (layer, middle) in [first, second].into_iter().zip(expected_middles) {
				assert_bounds(&editor, layer, [middle - expected_size / 2., middle + expected_size / 2.]);
			}
		}
	}

	#[tokio::test]
	async fn shift_holds_a_layer_dragged_by_its_origin_to_the_nearer_of_its_own_axes() {
		// Turned 30°, its X axis points down and right, and its Y axis down and left
		let turn = 30_f64.to_radians();
		let axes = [DVec2::from_angle(turn), DVec2::from_angle(turn).perp()];
		let origin = DVec2::new(400., 400.);

		// Dragged by its artwork elsewhere, it's held to the viewport's axes
		for (press, travel, along) in [
			(origin, DVec2::new(90., 20.), axes[0]),
			(origin, DVec2::new(20., 90.), axes[1]),
			(origin + axes[0] * 60., DVec2::new(90., 20.), DVec2::X),
		] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let layer = draw_rectangle(&mut editor, origin - DVec2::new(100., 60.), origin + DVec2::new(100., 60.)).await;
			let transform = DAffine2::from_angle_translation(turn, origin);
			let transform_in = TransformIn::Viewport;
			let skip_rerender = false;
			editor
				.handle_message(GraphOperationMessage::TransformSet {
					layer,
					transform,
					transform_in,
					skip_rerender,
				})
				.await;

			drag(&mut editor, press, press + travel, ModifierKeys::SHIFT).await;
			let moved = editor.active_document().metadata().transform_to_viewport(layer).translation - origin;
			assert!(moved.distance(along * travel.dot(along)) < 1e-6, "moved {moved}, which isn't {travel} along {along}");
		}
	}

	#[tokio::test]
	async fn the_cage_keeps_a_rectangles_exposed_inputs_and_scales_one_that_another_layer_is_made_from_too() {
		use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, OutputConnector};
		use crate::messages::tool::common_functionality::graph_modification_utils::get_rectangle_id;
		use graph_craft::document::NodeInput;
		use graph_craft::document::value::TaggedValue;
		use graphene_std::vector::generator_nodes::rectangle;

		for is_shared in [false, true] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let other = draw_rectangle(&mut editor, DVec2::new(100., 400.), DVec2::new(300., 520.)).await;
			let layer = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(300., 220.)).await;
			let network_interface = &editor.active_document().network_interface;
			let [node, other_node] = [layer, other].map(|layer| get_rectangle_id(layer, network_interface).unwrap());
			let height = InputConnector::node(node, rectangle::HeightInput);

			let input = NodeInput::value(TaggedValue::Number(120.), true);
			editor
				.handle_message(NodeGraphMessage::SetInput {
					input_connector: height.clone(),
					input,
				})
				.await;
			if is_shared {
				let output = OutputConnector::primary_output(other_node);
				let reader = editor.active_document().network_interface.with_outward_wires(&[], |wires| wires[&output][0].clone()).unwrap();
				let input = NodeInput::node(node, 0);
				editor.handle_message(NodeGraphMessage::SetInput { input_connector: reader, input }).await;
			}
			editor.handle_message(NodeGraphMessage::RunDocumentGraph).await;

			resize(&mut editor, DVec2::new(300., 130.), DVec2::new(360., 130.), ModifierKeys::empty()).await;
			let network_interface = &editor.active_document().network_interface;
			let input = |connector: &InputConnector| network_interface.input_from_connector(connector, &[]).cloned().unwrap();
			let width = input(&InputConnector::node(node, rectangle::WidthInput));
			assert_eq!(width.as_value(), Some(&TaggedValue::Number(if is_shared { 200. } else { 260. })), "shared: {is_shared}");
			assert!(input(&height).is_exposed(), "shared: {is_shared}");
		}
	}

	#[tokio::test]
	async fn the_cage_resizes_a_rectangle_by_its_width_and_height_and_leaves_its_corner_radius() {
		use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
		use crate::messages::tool::common_functionality::graph_modification_utils::{NodeGraphLayer, get_rectangle_id};
		use graph_craft::document::NodeInput;
		use graph_craft::document::value::TaggedValue;
		use graphene_std::vector::generator_nodes::rectangle;

		let (side, stretched) = (DVec2::new(300., 130.), DVec2::new(360., 130.));
		let (corner, doubled) = (DVec2::new(300., 220.), DVec2::new(500., 340.));
		let no_keys = ModifierKeys::empty();

		for (radius, from, to, modifier_keys, size) in [
			(0., side, stretched, no_keys, DVec2::new(260., 120.)),
			(10., side, stretched, no_keys, DVec2::new(260., 120.)),
			(10., corner, doubled, ModifierKeys::SHIFT, DVec2::new(400., 240.)),
		] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let layer = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(300., 220.)).await;
			let network_interface = &editor.active_document().network_interface;
			let node = get_rectangle_id(layer, network_interface).unwrap();
			editor
				.handle_message(NodeGraphMessage::SetInput {
					input_connector: InputConnector::node(node, rectangle::CornersInput),
					input: NodeInput::value(TaggedValue::BoxCorners(vec![radius]), false),
				})
				.await;
			editor.handle_message(NodeGraphMessage::RunDocumentGraph).await;

			let rectangle_of = |editor: &EditorTestUtils| {
				let document = editor.active_document();
				let parameters = NodeGraphLayer::new(layer, &document.network_interface).find_node_parameters(rectangle::IDENTIFIER).unwrap();
				let number = |value: Option<&TaggedValue>| if let Some(&TaggedValue::Number(value)) = value { value } else { panic!("{value:?}") };
				let Some(TaggedValue::BoxCorners(radii)) = parameters.value(rectangle::CornersInput) else {
					panic!("the radii should be set")
				};
				let size = DVec2::new(number(parameters.value(rectangle::WidthInput)), number(parameters.value(rectangle::HeightInput)));
				(size, radii[0], document.metadata().transform_to_document(layer).to_scale_angle_translation().0)
			};

			resize(&mut editor, from, to, modifier_keys).await;
			let resized = rectangle_of(&editor);
			assert!(
				resized.0.distance(size) < 1e-6 && resized.1 == radius && resized.2.distance(DVec2::ONE) < 1e-6,
				"{resized:?} rather than {:?}",
				(size, radius)
			);
			let far_corner = if modifier_keys.is_empty() { DVec2::new(360., 220.) } else { doubled };
			assert_bounds(&editor, layer, [DVec2::new(100., 100.), far_corner]);

			editor.handle_message(DocumentMessage::Undo).await;
			assert_eq!(rectangle_of(&editor), (DVec2::new(200., 120.), radius, DVec2::ONE));
			assert_bounds(&editor, layer, [DVec2::new(100., 100.), DVec2::new(300., 220.)]);
		}
	}

	#[tokio::test]
	async fn a_rectangle_dragged_near_a_corner_of_another_lands_corner_to_corner() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;

		// Its top left corner is brought a few pixels from the other's bottom right corner
		let grab = DVec2::new(330., 320.);
		let to_the_corner = DVec2::new(200., 180.) - DVec2::new(300., 300.);
		drag(&mut editor, grab, grab + to_the_corner + DVec2::new(3., -2.), ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, [DVec2::new(200., 180.), DVec2::new(260., 230.)]);
	}

	#[tokio::test]
	async fn an_anchor_away_from_the_corners_and_middles_of_a_dragged_box_lands_on_a_corner_of_another() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		editor.draw_polygon(300., 300., 400., 400.).await;
		let polygon = editor.get_selected_layer().await.expect("the drawn polygon should be selected");

		let drawn_anchors = |editor: &EditorTestUtils| {
			let metadata = editor.active_document().metadata();
			let to_viewport = metadata.transform_to_viewport(polygon);
			let outline: Vec<_> = metadata.layer_outline(polygon).collect();
			let anchors = outline.iter().flat_map(crate::messages::tool::common_functionality::snap_session::anchor_positions);
			anchors.map(|anchor| to_viewport.transform_point2(anchor)).collect::<Vec<_>>()
		};

		// The pentagon's leftmost corner is partway down the left side of its box
		let leftmost = drawn_anchors(&editor).into_iter().min_by(|a, b| a.x.total_cmp(&b.x)).expect("the polygon should have anchors");
		let corner = DVec2::new(200., 180.);
		let grab = DVec2::new(350., 360.);
		drag(&mut editor, grab, grab + corner - leftmost + DVec2::new(3., -2.), ModifierKeys::empty()).await;

		assert!(drawn_anchors(&editor).iter().any(|anchor| anchor.distance(corner) < 1e-6), "no anchor landed on {corner}");
	}

	#[tokio::test]
	async fn a_rectangle_dragged_nearly_level_with_one_far_beside_it_lines_up_with_it_unasked() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(160., 160.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(400., 300.), DVec2::new(440., 380.)).await;

		// Its top comes four pixels below the other's top, with hundreds of pixels between them
		let grab = DVec2::new(420., 340.);
		drag(&mut editor, grab, grab + DVec2::new(7., -196.), ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, [DVec2::new(407., 100.), DVec2::new(447., 180.)]);
	}

	#[tokio::test]
	async fn a_rectangle_dragged_nearly_halfway_between_two_others_lands_with_the_same_gap_on_both_sides() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(160., 160.)).await;
		draw_rectangle(&mut editor, DVec2::new(300., 100.), DVec2::new(360., 160.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(200., 112.), DVec2::new(240., 148.)).await;

		// Halfway is ten further along, where the gap on either side comes to fifty
		let grab = DVec2::new(220., 130.);
		drag(&mut editor, grab, grab + DVec2::new(7., 0.), ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, [DVec2::new(210., 112.), DVec2::new(250., 148.)]);
	}

	#[tokio::test]
	async fn on_the_grid_the_corner_nearest_where_a_rectangle_was_grabbed_lands_on_a_grid_point() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(357.3, 343.7));
		let layer = draw_rectangle(&mut editor, from, to).await;
		editor.active_document_mut().snapping_state.grid_snapping = true;

		// Neither side length is a multiple of the grid spacing, so only one corner at a time can be on the grid
		let grab = to - DVec2::new(3.7, 6.1);
		drag(&mut editor, grab, grab + DVec2::new(41.3, 27.9), ModifierKeys::empty()).await;

		let document = editor.active_document();
		let state = &document.snapping_state;
		let GridType::Rectangular { spacing } = state.grid.grid_type else {
			panic!("the default grid should be rectangular")
		};
		let spacing = GridSnapping::compute_rectangle_spacing(spacing, &document.document_ptz).expect("the default grid should be usable");

		let bottom_right = document.metadata().document_to_viewport.inverse().transform_point2(bounds(&editor, layer)[1]);
		let steps = (bottom_right - state.grid.origin) / spacing;
		assert!(
			(steps - steps.round()).abs().max_element() < 1e-6,
			"the bottom right corner is at {bottom_right}, which is {steps} grid steps"
		);
	}

	#[tokio::test]
	async fn a_rectangle_dragged_with_shift_keeps_to_its_direction_and_stops_where_its_corner_meets_another_corner() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 300.), DVec2::new(160., 360.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

		// The pointer strays well below the line, where the top left corner stops three pixels short of the other's top right corner
		let grab = DVec2::new(330., 330.);
		drag(&mut editor, grab, grab + DVec2::new(-137., 20.), ModifierKeys::SHIFT).await;

		assert_bounds(&editor, layer, [DVec2::new(160., 300.), DVec2::new(220., 360.)]);
	}

	#[tokio::test]
	async fn an_alt_dragged_copy_lines_up_with_the_original_and_the_original_ends_where_it_began() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let original = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

		// The original is moved before Alt is pressed, which puts it back and drags a copy from there instead
		let grab = DVec2::new(330., 330.);
		press_at(&mut editor, grab).await;
		move_to(&mut editor, grab + DVec2::new(50., 0.), ModifierKeys::empty()).await;
		move_to(&mut editor, grab + DVec2::new(50., 0.), ModifierKeys::ALT).await;

		// The copy's top comes four pixels below the original's top
		let pointer = grab + DVec2::new(100., 4.);
		move_to(&mut editor, pointer, ModifierKeys::ALT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::ALT).await;

		let layers: Vec<_> = editor.active_document().metadata().all_layers().collect();
		assert_eq!(layers.len(), 2, "there should be the original and one copy");
		let copy = layers.into_iter().find(|&layer| layer != original).expect("the copy should be a layer of its own");

		assert_bounds(&editor, original, [DVec2::new(300., 300.), DVec2::new(360., 360.)]);
		assert_bounds(&editor, copy, [DVec2::new(400., 300.), DVec2::new(460., 360.)]);
	}

	#[tokio::test]
	async fn a_duplicate_placed_partway_through_a_drag_is_what_goes_on_following_the_pointer() {
		// Placing one, or two without moving on in between
		for (held, count) in [(ModifierKeys::empty(), 1), (ModifierKeys::ALT, 1), (ModifierKeys::empty(), 2)] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let first = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

			let grab = DVec2::new(330., 330.);
			press_at(&mut editor, grab).await;
			for offset in [DVec2::new(50., 20.), DVec2::new(97., 71.)] {
				move_to(&mut editor, grab + offset, held).await;
			}
			let placed = editor.get_selected_layer().await.expect("one layer should be dragged");
			assert_eq!(placed == first, held.is_empty());
			for _ in 0..count {
				editor.press(Key::KeyD, held).await;
			}

			// Slow enough that anything to snap to right where the duplicate began would hold it back
			for step in 1..=3 {
				move_to(&mut editor, grab + DVec2::new(97. + step as f64, 71.), held).await;
			}
			editor.left_mouseup(430., 401., held).await;

			let duplicate = editor.get_selected_layer().await.expect("the duplicate should be selected");
			assert_ne!(duplicate, placed);
			assert_bounds(&editor, placed, [DVec2::new(397., 371.), DVec2::new(457., 431.)]);
			assert_bounds(&editor, duplicate, [DVec2::new(400., 371.), DVec2::new(460., 431.)]);
		}
	}

	/// Every layer of the document along with where it is in the document.
	fn layers_in_document(editor: &EditorTestUtils) -> Vec<(LayerNodeIdentifier, [DVec2; 2])> {
		let metadata = editor.active_document().metadata();
		metadata.all_layers().map(|layer| (layer, metadata.bounding_box_document(layer).unwrap())).collect()
	}

	#[tokio::test]
	async fn a_command_partway_through_a_drag_is_a_step_of_history_after_that_of_the_drag() {
		let (start, size) = (DVec2::new(100., 100.), DVec2::splat(100.));
		for (key, modifier_keys) in [(Key::Delete, ModifierKeys::empty()), (Key::KeyG, ModifierKeys::CONTROL)] {
			for resizes in [false, true] {
				let mut editor = EditorTestUtils::create();
				editor.new_document().await;
				editor.active_document_mut().snapping_state.snapping_enabled = false;
				let layer = draw_rectangle(&mut editor, start, start + size).await;
				editor.select_tool(ToolType::Select).await;

				let travel = DVec2::new(60., 0.);
				let (from, dragged) = if resizes {
					(start + DVec2::new(100., 50.), [start, start + size + travel])
				} else {
					(start + 50., [start + travel, start + size + travel])
				};
				editor.move_mouse(from.x, from.y, ModifierKeys::empty(), MouseKeys::empty()).await;
				editor.left_mousedown(from.x, from.y, ModifierKeys::empty()).await;
				for travel in [travel / 2., travel] {
					editor.move_mouse(from.x + travel.x, from.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
				}
				assert_bounds(&editor, layer, dragged);

				let layers = |editor: &EditorTestUtils| editor.active_document().metadata().all_layers().count();
				editor.press(key, modifier_keys).await;
				assert_eq!(layers(&editor), if key == Key::Delete { 0 } else { 2 });

				// The drag is over, though the button is still held
				editor.move_mouse(from.x + 200., from.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
				editor.left_mouseup(from.x + 200., from.y, ModifierKeys::empty()).await;

				editor.handle_message(DocumentMessage::Undo).await;
				assert_eq!(layers(&editor), 1);
				assert_bounds(&editor, layer, dragged);
				editor.handle_message(DocumentMessage::Undo).await;
				assert_bounds(&editor, layer, [start, start + size]);
			}
		}
	}

	#[tokio::test]
	async fn a_drag_goes_on_after_an_option_with_a_step_of_history_that_never_ended() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		let (start, end) = (DVec2::new(100., 100.), DVec2::new(200., 200.));
		let layer = draw_rectangle(&mut editor, start, end).await;
		editor.select_tool(ToolType::Select).await;

		// As the menu of stroke options sends it
		editor.handle_message(DocumentMessage::StartWidgetTransaction).await;
		let options = SelectOptionsUpdate::StrokeOption(StrokeOptionsUpdate::LineWeight(7.));
		editor.handle_message(SelectToolMessage::SelectOptions { options }).await;

		let travel = DVec2::new(60., 0.);
		drag(&mut editor, start + 50., start + 50. + travel, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [start + travel, end + travel]);
		editor.handle_message(DocumentMessage::Undo).await;
		assert_bounds(&editor, layer, [start, end]);

		let weight = |editor: &EditorTestUtils| crate::messages::tool::common_functionality::graph_modification_utils::get_stroke_width(layer, &editor.active_document().network_interface);
		assert_eq!(weight(&editor), Some(7.));
		editor.handle_message(DocumentMessage::Undo).await;
		assert_ne!(weight(&editor), Some(7.));
	}

	#[tokio::test]
	async fn an_option_still_being_changed_is_kept_through_a_switch_of_tools_or_documents() {
		use crate::messages::tool::common_functionality::graph_modification_utils::{get_stroke_id, get_stroke_width};
		use graphene_std::NodeParameter;

		for switches_documents in [false, true] {
			for (from, to) in [(ToolType::Select, ToolType::Path), (ToolType::Path, ToolType::Select), (ToolType::Shape, ToolType::Select)] {
				let mut editor = EditorTestUtils::create();
				editor.new_document().await;
				let layer = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 200.)).await;
				let document_id = editor.portfolio_message_handler().active_document_id().unwrap();
				editor.select_tool(from).await;

				// As the weight's number input sends while it's dragged
				editor.handle_message(DocumentMessage::StartWidgetTransaction).await;
				let node = get_stroke_id(layer, &editor.active_document().network_interface).unwrap();
				let (node_id, input_index) = (node, graphene_std::vector::stroke::WeightInput::INDEX);
				let value = graph_craft::document::value::TaggedValue::Number(7.).into();
				editor.handle_message(NodeGraphMessage::SetInputValue { node_id, input_index, value }).await;

				if switches_documents {
					editor.new_document().await;
					editor.handle_message(PortfolioMessage::SelectDocument { document_id }).await;
				}
				editor.select_tool(to).await;
				let weight = |editor: &EditorTestUtils| get_stroke_width(layer, &editor.active_document().network_interface);
				assert_eq!(weight(&editor), Some(7.), "{from:?} to {to:?}, documents: {switches_documents}");

				// Nothing is left open for undo to wait for
				editor.handle_message(DocumentMessage::Undo).await;
				assert_ne!(weight(&editor), Some(7.), "{from:?} to {to:?}, documents: {switches_documents}");
				assert!(editor.active_document().metadata().layer_exists(layer));
			}
		}
	}

	#[tokio::test]
	async fn a_drag_takes_on_nothing_selected_partway_and_leaves_what_is_deselected_where_it_is() {
		for held in [ModifierKeys::empty(), ModifierKeys::ALT] {
			for selects in [0, 1, 2] {
				let mut editor = EditorTestUtils::create();
				editor.new_document().await;
				let (from, to) = (DVec2::new(600., 100.), DVec2::new(660., 160.));
				let other = draw_rectangle(&mut editor, from, to).await;
				let dragged = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

				// Far enough from everything not to snap
				let grab = DVec2::new(330., 330.);
				press_at(&mut editor, grab).await;
				for offset in [DVec2::new(-90., 137.), DVec2::new(-117., 171.)] {
					move_to(&mut editor, grab + offset, held).await;
				}
				let selection: Message = match selects {
					0 => DocumentMessage::SelectAllLayers.into(),
					1 => DocumentMessage::DeselectAllLayers.into(),
					_ => NodeGraphMessage::SelectedNodesSet { nodes: vec![other.to_node()] }.into(),
				};
				editor.handle_message(selection).await;
				move_to(&mut editor, grab + DVec2::new(-123., 183.), held).await;
				move_to(&mut editor, grab + DVec2::new(-123., 183.), ModifierKeys::empty()).await;
				let release = grab + DVec2::new(-143., 193.);
				move_to(&mut editor, release, ModifierKeys::empty()).await;
				editor.left_mouseup(release.x, release.y, ModifierKeys::empty()).await;

				// With everything selected, it goes on with just what it had, and any copy is gone once Alt is let go of
				let copies = usize::from(selects > 0 && !held.is_empty());
				assert_eq!(layers_in_document(&editor).len(), 2 + copies, "{held:?} {selects}");
				assert_bounds(&editor, other, [from, to]);
				let expected = match (selects, copies) {
					(0, _) => DVec2::new(157., 493.),
					(_, 0) => DVec2::new(183., 471.),
					_ => DVec2::new(300., 300.),
				};
				assert_bounds(&editor, dragged, [expected, expected + 60.]);
			}
		}
	}

	#[tokio::test]
	async fn a_drag_and_the_duplicates_placed_along_the_way_are_one_step_of_history() {
		for (held, count) in [(ModifierKeys::empty(), 2), (ModifierKeys::SHIFT, 2), (ModifierKeys::ALT, 3)] {
			for escape in [true, false] {
				let mut editor = EditorTestUtils::create();
				editor.new_document().await;
				draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;
				let before = layers_in_document(&editor);

				let grab = DVec2::new(330., 330.);
				press_at(&mut editor, grab).await;
				for offset in [50., 100.] {
					move_to(&mut editor, grab + DVec2::new(offset, 0.), held).await;
				}
				editor.press(Key::KeyD, held).await;
				let pointer = grab + DVec2::new(150., 0.);
				move_to(&mut editor, pointer, held).await;
				assert_eq!(layers_in_document(&editor).len(), count);

				if escape {
					editor.press(Key::Escape, ModifierKeys::empty()).await;
				}
				editor.left_mouseup(pointer.x, pointer.y, held).await;
				if !escape {
					assert_eq!(layers_in_document(&editor).len(), count);
					editor.handle_message(DocumentMessage::Undo).await;
				}
				assert_eq!(layers_in_document(&editor), before, "{held:?}, escaped {escape}");
			}
		}
	}

	#[tokio::test]
	async fn a_duplicate_yet_to_render_stays_under_the_pointer_through_a_zoom() {
		for held in [ModifierKeys::empty(), ModifierKeys::ALT] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let original = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;
			editor.active_document_mut().snapping_state.snapping_enabled = false;
			let start = layers_in_document(&editor)[0].1;

			let grab = DVec2::new(330., 320.);
			let to_document = |editor: &EditorTestUtils, position: DVec2| editor.active_document().metadata().document_to_viewport.inverse().transform_point2(position);
			let grab_in_document = to_document(&editor, grab);
			press_at(&mut editor, grab).await;
			move_to(&mut editor, DVec2::new(350., 330.), ModifierKeys::empty()).await;

			// Nothing from here to the release waits for a render
			editor.dispatch(SelectToolMessage::PlaceDuplicate);
			editor.dispatch(NavigationMessage::CanvasZoomSet { zoom_factor: 2. });
			for (position, modifier_keys) in [(DVec2::new(360., 340.), held), (DVec2::new(370., 350.), held)] {
				editor.dispatch(InputPreprocessorMessage::PointerMove {
					editor_mouse_state: EditorPointerState {
						editor_position: position,
						mouse_keys: MouseKeys::LEFT,
						..Default::default()
					},
					modifier_keys,
					earlier: Vec::new(),
				});
			}
			let moved = to_document(&editor, DVec2::new(370., 350.)) - grab_in_document;
			editor.left_mouseup(370., 350., held).await;

			// With Alt, the duplicate goes back to where the drag began and a copy of it follows the pointer
			let placed = start.map(|corner| corner + DVec2::new(20., 10.));
			let mut expected = vec![placed, start.map(|corner| corner + moved)];
			if !held.is_empty() {
				expected.push(start);
			}
			let layers = layers_in_document(&editor);
			assert_eq!(layers.len(), expected.len());
			for corners in expected {
				let is_there = |bounds: &[DVec2; 2]| bounds.iter().zip(corners).all(|(corner, expected)| corner.distance(expected) < 1e-6);
				assert!(layers.iter().any(|(_, bounds)| is_there(bounds)), "none of {layers:?} is at {corners:?} with {held:?}");
			}
			assert!(layers.iter().any(|&(layer, _)| layer == original));
		}
	}

	#[tokio::test]
	async fn a_drag_of_the_cage_leaves_a_layer_that_is_locked_hidden_or_deselected_partway_as_it_is() {
		let toggles = [DocumentMessage::ToggleSelectedLocked, DocumentMessage::ToggleSelectedVisibility, DocumentMessage::DeselectAllLayers];
		for toggle in toggles {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let (from, to) = (DVec2::new(300., 300.), DVec2::new(400., 410.));
			let layer = draw_rectangle(&mut editor, from, DVec2::new(360., 360.)).await;

			press_cage_at(&mut editor, DVec2::new(360., 360.)).await;
			move_to(&mut editor, to, ModifierKeys::empty()).await;
			editor.handle_message(toggle.clone()).await;
			move_to(&mut editor, DVec2::new(450., 470.), ModifierKeys::empty()).await;
			editor.left_mouseup(450., 470., ModifierKeys::empty()).await;

			if toggle != DocumentMessage::DeselectAllLayers {
				editor.handle_message(toggle).await;
			}
			assert_bounds(&editor, layer, [from, to]);
		}
	}

	/// Puts the selected layer in a group that's squashed flat to a height of 150 px, and selects the layer in it.
	async fn squash_into_a_group(editor: &mut EditorTestUtils, layer: LayerNodeIdentifier) {
		let group_folder_type = GroupFolderType::Layer;
		editor.handle_message(DocumentMessage::GroupSelectedLayers { group_folder_type }).await;
		let group = layer.parent(editor.active_document().metadata()).unwrap();
		let squash = GraphOperationMessage::TransformSet {
			layer: group,
			transform: DAffine2::from_scale_angle_translation(DVec2::new(1., 0.), 0., DVec2::new(0., 150.)),
			transform_in: TransformIn::Local,
			skip_rerender: false,
		};
		editor.handle_message(squash).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
	}

	#[tokio::test]
	async fn a_layer_in_a_group_squashed_flat_stays_as_it_is_when_dragged_or_stretched_by_an_arrow_key() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, DVec2::splat(100.), DVec2::splat(200.)).await;
		squash_into_a_group(&mut editor, layer).await;
		let before = bounds(&editor, layer);

		for (grab, pointer) in [(DVec2::new(170., 150.), DVec2::new(190., 230.)), (DVec2::new(203., 150.), DVec2::new(190., 230.))] {
			drag(&mut editor, grab, pointer, ModifierKeys::empty()).await;
			assert_bounds(&editor, layer, before);
		}
		editor.press(Key::ArrowRight, ModifierKeys::ALT).await;
		assert_bounds(&editor, layer, before);

		for begin in [TransformLayerMessage::BeginGrab, TransformLayerMessage::BeginRotate, TransformLayerMessage::BeginScale] {
			editor.move_mouse(170., 150., ModifierKeys::empty(), MouseKeys::empty()).await;
			editor.handle_message(begin).await;
			editor.move_mouse(230., 190., ModifierKeys::empty(), MouseKeys::empty()).await;
			editor.press(Key::Enter, ModifierKeys::empty()).await;
			assert_bounds(&editor, layer, before);
		}
	}

	#[tokio::test]
	async fn the_ends_of_a_line_in_a_group_squashed_flat_stay_as_they_are_when_dragged() {
		for shape in [ToolType::Line, ToolType::Shape] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			if shape == ToolType::Shape {
				let options = ShapeOptionsUpdate::ShapeType(ShapeType::Arrow);
				editor.select_tool(ToolType::Shape).await;
				editor.handle_message(ShapeToolMessage::UpdateOptions { options }).await;
			}
			editor.drag_tool(shape, 100., 150., 200., 150., ModifierKeys::empty()).await;
			let layer = editor.get_selected_layer().await.unwrap();
			squash_into_a_group(&mut editor, layer).await;
			let before = bounds(&editor, layer);
			let nodes = editor.active_document().network_interface.document_network().nodes.len();

			let end = DVec2::new(200., 150.);
			drag(&mut editor, end, DVec2::new(260., 190.), ModifierKeys::empty()).await;
			assert_bounds(&editor, layer, before);
			assert_eq!(editor.active_document().network_interface.document_network().nodes.len(), nodes);
		}
	}

	#[tokio::test]
	async fn a_rectangle_scaled_flat_can_be_resized_along_with_another() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		let other = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 200.)).await;
		let flat = draw_rectangle(&mut editor, DVec2::new(140., 120.), DVec2::new(160., 180.)).await;
		editor.select_tool(ToolType::Select).await;
		editor.handle_message(TransformLayerMessage::BeginScale).await;
		editor.handle_message(TransformLayerMessage::ConstrainX).await;
		editor.handle_message(TransformLayerMessage::TypeDigit { digit: 0 }).await;
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		assert_bounds(&editor, flat, [DVec2::new(150., 120.), DVec2::new(150., 180.)]);

		// The other is the topmost, which the cage is upright with
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![other.to_node()] }).await;
		editor.handle_message(DocumentMessage::SelectedLayersRaiseToFront).await;
		editor.handle_message(DocumentMessage::SelectAllLayers).await;
		resize(&mut editor, DVec2::new(200., 150.), DVec2::new(300., 150.), ModifierKeys::empty()).await;
		assert_bounds(&editor, other, [DVec2::new(100., 100.), DVec2::new(300., 200.)]);
		assert_bounds(&editor, flat, [DVec2::new(200., 120.), DVec2::new(200., 180.)]);
	}

	#[tokio::test]
	async fn a_drag_goes_all_the_way_to_where_it_is_let_go() {
		// An Alt+drag told of by a single move
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		let (from, to) = (DVec2::new(100., 100.), DVec2::new(130., 130.));
		draw_rectangle(&mut editor, from, to).await;
		let grab = DVec2::new(115., 107.);
		editor.select_tool(ToolType::Select).await;
		editor.move_mouse(grab.x, grab.y, ModifierKeys::ALT, MouseKeys::empty()).await;
		editor.left_mousedown(grab.x, grab.y, ModifierKeys::ALT).await;
		let travel = DVec2::new(100., 0.);
		move_to(&mut editor, grab + travel, ModifierKeys::ALT).await;
		editor.left_mouseup(grab.x + travel.x, grab.y, ModifierKeys::ALT).await;
		let mut places: Vec<_> = layers_in_document(&editor).into_iter().map(|(_, [min, _])| min.x).collect();
		places.sort_by(f64::total_cmp);
		assert_eq!(places.len(), 2);
		assert!((places[0] - 100.).abs() < 1e-6 && (places[1] - 200.).abs() < 1e-6, "{places:?}");

		// A box and a layer let go past the last move
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		press_at(&mut editor, DVec2::new(20., 20.)).await;
		move_to(&mut editor, DVec2::new(80., 80.), ModifierKeys::empty()).await;
		editor.left_mouseup(150., 150., ModifierKeys::empty()).await;
		let layer = editor.get_selected_layer().await.expect("the box should take in the rectangle");
		press_at(&mut editor, grab).await;
		move_to(&mut editor, grab + DVec2::new(0., 20.), ModifierKeys::empty()).await;
		editor.left_mouseup(grab.x, grab.y + 50., ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [from + DVec2::new(0., 50.), to + DVec2::new(0., 50.)]);
	}

	#[tokio::test]
	async fn a_dragged_pivot_keeps_to_a_layer_nudged_inside_a_scaled_and_turned_group() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.active_document_mut().snapping_state.snapping_enabled = false;
		let layer = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(160., 140.)).await;
		let group_folder_type = GroupFolderType::Layer;
		editor.handle_message(DocumentMessage::GroupSelectedLayers { group_folder_type }).await;
		let group = layer.parent(editor.active_document().metadata()).unwrap();
		let transform = DAffine2::from_scale_angle_translation(DVec2::splat(2.), FRAC_PI_2, DVec2::new(600., 0.));
		let (transform_in, skip_rerender) = (TransformIn::Local, false);
		let scale = GraphOperationMessage::TransformSet {
			layer: group,
			transform,
			transform_in,
			skip_rerender,
		};
		editor.handle_message(scale).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		show_the_pivot(&mut editor).await;
		let [min, max] = bounds(&editor, layer);
		let beside = DVec2::new(600., 250.);
		drag_pivot(&mut editor, (min + max) / 2. + ALONG_CROSSHAIR, beside + ALONG_CROSSHAIR).await;

		// Whether by itself or while it's being turned, which the nudge ends
		let nudge = DocumentMessage::NudgeSelectedLayers {
			delta_x: 7.,
			delta_y: 0.,
			resize: Key::Alt,
			resize_opposite: Key::Control,
		};
		editor.handle_message(nudge.clone()).await;
		editor.handle_message(TransformLayerMessage::BeginRotate).await;
		editor.handle_message(nudge).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		let nudged = DVec2::new(14., 0.);
		assert_bounds(&editor, layer, [min + nudged, max + nudged]);

		type_a_quarter_turn(&mut editor).await;
		assert_bounds(&editor, layer, turned_bounds([min + nudged, max + nudged], beside + nudged, FRAC_PI_2));
	}

	#[tokio::test]
	async fn a_drag_of_the_cage_stays_let_go_of_a_layer_selected_again_before_the_pointer_moves_on() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(400., 410.));
		let layer = draw_rectangle(&mut editor, from, DVec2::new(360., 360.)).await;
		press_cage_at(&mut editor, DVec2::new(360., 360.)).await;
		move_to(&mut editor, to, ModifierKeys::empty()).await;

		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		move_to(&mut editor, DVec2::new(450., 470.), ModifierKeys::empty()).await;
		editor.left_mouseup(450., 470., ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [from, to]);
	}

	#[tokio::test]
	async fn a_layer_let_go_of_by_the_cage_stays_so_though_the_pointer_goes_back_to_where_it_took_hold() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, grab, to) = (DVec2::new(300., 300.), DVec2::new(360., 360.), DVec2::new(400., 410.));
		let layer = draw_rectangle(&mut editor, from, grab).await;
		press_cage_at(&mut editor, grab).await;
		move_to(&mut editor, to, ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		move_to(&mut editor, grab, ModifierKeys::empty()).await;
		editor.left_mouseup(grab.x, grab.y, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [from, to]);

		editor.handle_message(DocumentMessage::Undo).await;
		assert_bounds(&editor, layer, [from, grab]);
	}

	#[tokio::test]
	async fn the_control_bar_hints_and_cursor_keep_up_with_overlays_hidden() {
		use crate::messages::layout::utility_types::layout_widget::LayoutTarget;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(300., 300.)).await;
		draw_rectangle(&mut editor, DVec2::new(120., 120.), DVec2::new(320., 320.)).await;
		editor.select_tool(ToolType::Select).await;
		let (visible, overlays_type) = (false, None);
		editor.handle_message(DocumentMessage::SetOverlaysVisibility { visible, overlays_type }).await;

		let shows = |editor: &EditorTestUtils, target: LayoutTarget, label: &str| {
			let layout = editor.editor.dispatcher.message_handlers.layout_message_handler.layout(target);
			format!("{layout:?}").contains(&format!("\"{label}\""))
		};
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		assert!(!shows(&editor, LayoutTarget::ToolOptions, "Swap Fill/Stroke Colors"));
		editor.handle_message(DocumentMessage::SelectAllLayers).await;
		assert!(shows(&editor, LayoutTarget::ToolOptions, "Swap Fill/Stroke Colors"));

		// A plain click counts as the first for cycling through those beneath it
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.click_tool(ToolType::Select, MouseKeys::LEFT, DVec2::new(170., 230.), ModifierKeys::empty()).await;
		assert!(shows(&editor, LayoutTarget::StatusBarHints, "Cycle Overlapping"));

		// Canceled with the pointer over open space, a resize takes its cursor along
		let edge = DVec2::new(320., 220.);
		press_cage_at(&mut editor, edge).await;
		move_to(&mut editor, DVec2::new(420., 220.), ModifierKeys::empty()).await;
		let sent = editor.handle_message(SelectToolMessage::Abort).await;
		let tool = &mut editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.tool_data;
		assert!(
			sent.iter()
				.all(|message| !matches!(message, FrontendMessage::UpdateMouseCursor { cursor } if *cursor != MouseCursorIcon::SelectLayers))
		);
		assert!(!tool.active_tool().handle_under_pointer());
	}

	#[tokio::test]
	async fn a_box_subtracts_the_layers_in_the_groups_it_takes_out() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let inside = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(150., 150.)).await;
		let group_folder_type = GroupFolderType::Layer;
		editor.handle_message(DocumentMessage::GroupSelectedLayers { group_folder_type }).await;
		let group = inside.parent(editor.active_document().metadata()).unwrap();
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		let kept = draw_rectangle(&mut editor, DVec2::new(400., 400.), DVec2::new(450., 450.)).await;
		let nodes = [inside, group, kept].map(|layer| layer.to_node()).to_vec();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

		editor.select_tool(ToolType::Select).await;
		editor.move_mouse(50., 50., ModifierKeys::ALT, MouseKeys::empty()).await;
		editor.left_mousedown(50., 50., ModifierKeys::ALT).await;
		move_to(&mut editor, DVec2::new(200., 200.), ModifierKeys::ALT).await;
		editor.left_mouseup(200., 200., ModifierKeys::ALT).await;
		assert_eq!(editor.get_selected_layer().await, Some(kept));
		assert_eq!(editor.active_document().network_interface.selected_nodes().0.len(), 1);
	}

	#[tokio::test]
	async fn a_shape_resized_with_shift_right_onto_its_opposite_corner_comes_to_a_point() {
		use crate::messages::tool::common_functionality::transformation_cage::CageGeometry;

		for (index, lean) in [0., 0., 0., 0.3, 0.7, -1.1].into_iter().enumerate() {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let size = DVec2::new(100., 80.) + index as f64 * DVec2::new(13.7, 9.3);
			editor.draw_polygon(300., 200., 300. + size.x, 200. + size.y).await;
			editor.active_document_mut().snapping_state.snapping_enabled = false;
			let layer = editor.get_selected_layer().await.unwrap();
			let skew = GraphOperationMessage::TransformChange {
				layer,
				transform: DAffine2::from_cols_array(&[1., 0., lean, 1., 0., 0.]),
				transform_in: TransformIn::Local,
				skip_rerender: false,
			};
			editor.handle_message(skew).await;

			let cage = CageGeometry::around_layers(&[layer], &editor.active_document().network_interface).unwrap();
			let [top_left, _, bottom_right, _] = cage.quad().0;
			resize(&mut editor, bottom_right, top_left, ModifierKeys::SHIFT).await;
			let [min, max] = bounds(&editor, layer);
			assert!((max - min).max_element() < 1e-3, "leaning by {lean}, it spans {min} to {max}");
		}
	}

	#[tokio::test]
	async fn letting_go_of_alt_puts_everything_in_a_selected_group_back_under_the_pointer_and_leaves_locked_layers_alone() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let locked = draw_rectangle(&mut editor, DVec2::new(500., 100.), DVec2::new(560., 160.)).await;
		let grouped = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;
		editor
			.handle_message(DocumentMessage::GroupSelectedLayers {
				group_folder_type: GroupFolderType::Layer,
			})
			.await;
		editor
			.handle_message(NodeGraphMessage::SetLocked {
				node_id: locked.to_node(),
				network_path: Vec::new(),
				locked: true,
			})
			.await;

		let group = grouped.parent(editor.active_document().metadata()).expect("the rectangle should be in a group");
		let nodes: Vec<_> = [group, grouped, locked].map(|layer| layer.to_node()).to_vec();
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: nodes.clone() }).await;

		// Far enough from everything not to snap
		let grab = DVec2::new(330., 330.);
		press_at(&mut editor, grab).await;
		move_to(&mut editor, grab + DVec2::new(-90., 137.), ModifierKeys::ALT).await;
		move_to(&mut editor, grab + DVec2::new(-117., 171.), ModifierKeys::ALT).await;
		move_to(&mut editor, grab + DVec2::new(-117., 171.), ModifierKeys::empty()).await;
		let release = grab + DVec2::new(-143., 193.);
		move_to(&mut editor, release, ModifierKeys::empty()).await;
		editor.left_mouseup(release.x, release.y, ModifierKeys::empty()).await;

		assert_bounds(&editor, grouped, [DVec2::new(157., 493.), DVec2::new(217., 553.)]);
		assert_bounds(&editor, locked, [DVec2::new(500., 100.), DVec2::new(560., 160.)]);

		let selected: HashSet<_> = editor.active_document().network_interface.selected_nodes().selected_nodes().copied().collect();
		assert_eq!(selected, nodes.into_iter().collect::<HashSet<_>>());
	}

	#[tokio::test]
	async fn a_second_drag_snaps_to_where_the_first_left_a_rectangle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let first = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(160., 160.)).await;
		let second = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

		drag(&mut editor, DVec2::new(330., 330.), DVec2::new(530., 130.), ModifierKeys::empty()).await;
		assert_bounds(&editor, second, [DVec2::new(500., 100.), DVec2::new(560., 160.)]);

		// The first rectangle, taken hold of without being selected, brings its bottom right corner a few pixels from the second's new top left corner
		let grab = DVec2::new(130., 130.);
		drag(&mut editor, grab, grab + DVec2::new(343., -62.), ModifierKeys::empty()).await;
		assert_bounds(&editor, first, [DVec2::new(440., 40.), DVec2::new(500., 100.)]);
	}

	#[tokio::test]
	async fn escape_during_a_drag_puts_the_rectangle_back_and_the_next_drag_still_snaps() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(160., 160.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

		let (grab, away) = (DVec2::new(330., 330.), DVec2::new(400., 420.));
		press_at(&mut editor, grab).await;
		move_to(&mut editor, away, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(370., 390.), DVec2::new(430., 450.)]);

		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(away.x, away.y, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(300., 300.), DVec2::new(360., 360.)]);

		// Its top left corner is brought a few pixels from the other's bottom right corner
		drag(&mut editor, grab, grab + DVec2::new(-137., -142.), ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(160., 160.), DVec2::new(220., 220.)]);
	}

	#[tokio::test]
	async fn on_a_zoomed_and_tilted_canvas_a_rectangle_still_lands_corner_to_corner() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let other = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;

		let document_bounds =
			|editor: &EditorTestUtils, layer: LayerNodeIdentifier| editor.active_document().metadata().bounding_box_document(layer).expect("the rectangle should have a bounding box");
		let [top_left, bottom_right] = document_bounds(&editor, layer);
		let corner = document_bounds(&editor, other)[1];
		let grab = editor.active_document().metadata().document_to_viewport.inverse().transform_point2(DVec2::new(330., 320.));

		editor.handle_message(NavigationMessage::CanvasTiltSet { angle_radians: 30_f64.to_radians() }).await;
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 2. }).await;

		// Its top left corner is brought a few pixels on screen from the other's bottom right corner
		let document_to_viewport = editor.active_document().metadata().document_to_viewport;
		let grab = document_to_viewport.transform_point2(grab);
		let pointer = grab + document_to_viewport.transform_vector2(corner - top_left) + DVec2::new(3., -2.);
		drag(&mut editor, grab, pointer, ModifierKeys::empty()).await;

		let [min, max] = document_bounds(&editor, layer);
		let expected = [corner, corner + bottom_right - top_left];
		assert!(
			min.distance(expected[0]) < 1e-6 && max.distance(expected[1]) < 1e-6,
			"the rectangle spans {min} to {max} in the document rather than {expected:?}"
		);
	}

	#[tokio::test]
	async fn a_rectangle_dragged_while_the_canvas_zooms_keeps_the_spot_it_was_grabbed_by_under_the_pointer() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(360., 350.));
		let layer = draw_rectangle(&mut editor, from, to).await;

		let grab = DVec2::new(330., 320.);
		press_at(&mut editor, grab).await;
		move_to(&mut editor, DVec2::new(250., 270.), ModifierKeys::empty()).await;
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 2. }).await;

		// The rectangle now appears twice as large around the spot it was grabbed by
		let pointer = DVec2::new(420., 380.);
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, [pointer + (from - grab) * 2., pointer + (to - grab) * 2.]);
	}

	#[tokio::test]
	async fn a_rectangle_resized_by_its_corner_to_near_a_corner_of_another_meets_it_while_the_opposite_corner_stays() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;

		// Its top left corner is brought a few pixels from the other's bottom right corner
		resize(&mut editor, DVec2::new(300., 300.), DVec2::new(203., 178.), ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, [DVec2::new(200., 180.), DVec2::new(360., 350.)]);
	}

	#[tokio::test]
	async fn a_pentagon_resized_by_its_corner_catches_a_corner_of_another_on_the_vertex_partway_down_its_side() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		editor.draw_polygon(300., 300., 400., 400.).await;
		let polygon = editor.get_selected_layer().await.expect("the drawn polygon should be selected");

		let drawn_anchors = |editor: &EditorTestUtils| {
			let metadata = editor.active_document().metadata();
			let to_viewport = metadata.transform_to_viewport(polygon);
			let outline: Vec<_> = metadata.layer_outline(polygon).collect();
			let anchors = outline.iter().flat_map(crate::messages::tool::common_functionality::snap_session::anchor_positions);
			anchors.map(|anchor| to_viewport.transform_point2(anchor)).collect::<Vec<_>>()
		};
		let leftmost = drawn_anchors(&editor).into_iter().min_by(|a, b| a.x.total_cmp(&b.x)).expect("the polygon should have anchors");
		let [top_left, bottom_right] = bounds(&editor, polygon);

		// The top left corner is dragged to where the stretch brings the leftmost vertex a few pixels from the other's bottom right corner
		let corner = DVec2::new(200., 180.);
		let scale = (corner + DVec2::new(3., -2.) - bottom_right) / (leftmost - bottom_right);
		resize(&mut editor, top_left, bottom_right + (top_left - bottom_right) * scale, ModifierKeys::empty()).await;

		assert!(drawn_anchors(&editor).iter().any(|anchor| anchor.distance(corner) < 1e-6), "no anchor landed on {corner}");
		assert!(bounds(&editor, polygon)[1].distance(bottom_right) < 1e-6);
	}

	#[tokio::test]
	async fn on_a_zoomed_and_tilted_canvas_a_rectangle_resized_by_its_corner_meets_a_corner_of_another() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let other = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;

		let document_bounds =
			|editor: &EditorTestUtils, layer: LayerNodeIdentifier| editor.active_document().metadata().bounding_box_document(layer).expect("the rectangle should have a bounding box");
		let [top_left, bottom_right] = document_bounds(&editor, layer);
		let corner = document_bounds(&editor, other)[1];

		editor.handle_message(NavigationMessage::CanvasTiltSet { angle_radians: 30_f64.to_radians() }).await;
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 2. }).await;

		// Its top left corner is brought a few pixels on screen from the other's bottom right corner
		let document_to_viewport = editor.active_document().metadata().document_to_viewport;
		let pointer = document_to_viewport.transform_point2(corner) + DVec2::new(3., -2.);
		resize(&mut editor, document_to_viewport.transform_point2(top_left), pointer, ModifierKeys::empty()).await;

		let [min, max] = document_bounds(&editor, layer);
		assert!(
			min.distance(corner) < 1e-6 && max.distance(bottom_right) < 1e-6,
			"the rectangle spans {min} to {max} in the document rather than {corner} to {bottom_right}"
		);
	}

	#[tokio::test]
	async fn a_corner_snapped_while_resizing_holds_on_as_the_pointer_strays_beyond_where_it_would_have_caught() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;
		let (near, further) = (DVec2::new(203., 178.), DVec2::new(208.4, 171.6));

		// Brought straight to the further place, the top left corner is too far from the other's bottom right corner, and the lines through it, to catch on them
		press_cage_at(&mut editor, DVec2::new(300., 300.)).await;
		move_to(&mut editor, further, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [further, DVec2::new(360., 350.)]);
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(further.x, further.y, ModifierKeys::empty()).await;

		// Caught on the way there, it stays caught
		press_cage_at(&mut editor, DVec2::new(300., 300.)).await;
		move_to(&mut editor, near, ModifierKeys::empty()).await;
		move_to(&mut editor, further, ModifierKeys::empty()).await;
		editor.left_mouseup(further.x, further.y, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(200., 180.), DVec2::new(360., 350.)]);
	}

	#[tokio::test]
	async fn a_rectangle_stretched_by_its_right_edge_to_nearly_the_width_of_one_beside_it_lands_on_that_width() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 200.), DVec2::new(170., 270.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 200.), DVec2::new(350., 250.)).await;

		// Seventy wide, as the other is, puts the right edge at 370, wherever the pointer is up or down
		resize(&mut editor, DVec2::new(350., 225.), DVec2::new(367., 231.), ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, [DVec2::new(300., 200.), DVec2::new(370., 250.)]);
	}

	#[tokio::test]
	async fn a_level_path_stretched_by_the_end_of_its_flat_cage_to_near_the_edge_of_a_rectangle_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(500., 250.), DVec2::new(560., 400.)).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		for x in [300., 400.] {
			editor.click_tool(ToolType::Pen, MouseKeys::LEFT, DVec2::new(x, 300.), ModifierKeys::empty()).await;
		}
		editor.press(Key::Enter, ModifierKeys::empty()).await;
		let path = editor.get_selected_layer().await.expect("the drawn path should be selected");

		// The box around the path has no height, so its end stretches only along it, to a few pixels short of the rectangle's left edge
		resize(&mut editor, DVec2::new(400., 300.), DVec2::new(497., 304.), ModifierKeys::empty()).await;

		assert_bounds(&editor, path, [DVec2::new(300., 300.), DVec2::new(500., 300.)]);
	}

	#[tokio::test]
	async fn a_horizontal_line_lengthened_by_its_end_to_near_the_edge_of_a_rectangle_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(500., 250.), DVec2::new(560., 400.)).await;
		editor.drag_tool(ToolType::Line, 300., 300., 400., 300., ModifierKeys::empty()).await;
		let line = editor.get_selected_layer().await.expect("the drawn line should be selected");

		// The handle on its end is dragged to a few pixels from the rectangle's left edge
		resize(&mut editor, DVec2::new(400., 300.), DVec2::new(497., 304.), ModifierKeys::empty()).await;

		assert_bounds(&editor, line, [DVec2::new(300., 300.), DVec2::new(500., 300.)]);
	}

	#[tokio::test]
	async fn a_rectangle_stretched_toward_one_beside_it_lands_where_its_gaps_on_either_side_are_equal() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		// The rectangle to stretch is drawn first, since drawing it beside the others would already even out its gaps
		let layer = draw_rectangle(&mut editor, DVec2::new(200., 110.), DVec2::new(242., 160.)).await;
		draw_rectangle(&mut editor, DVec2::new(80., 100.), DVec2::new(150., 170.)).await;
		draw_rectangle(&mut editor, DVec2::new(300., 100.), DVec2::new(360., 170.)).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		// The gap on the left is fifty, which the gap on the right comes to with the right edge at 250, short of where either width would put it
		resize(&mut editor, DVec2::new(242., 135.), DVec2::new(247., 135.), ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, [DVec2::new(200., 110.), DVec2::new(250., 160.)]);
	}

	#[tokio::test]
	async fn a_rectangle_resized_with_shift_keeps_its_proportions_and_stops_where_its_corner_meets_the_edge_of_another() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(420., 360.), DVec2::new(480., 460.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 345.)).await;

		// Twice the size puts the bottom right corner on the other's left edge, which the pointer stops a few pixels short of
		resize(&mut editor, DVec2::new(360., 345.), DVec2::new(417., 388.), ModifierKeys::SHIFT).await;

		assert_bounds(&editor, layer, [DVec2::new(300., 300.), DVec2::new(420., 390.)]);
	}

	#[tokio::test]
	async fn a_rectangle_resized_with_alt_stretches_about_its_center_and_its_corner_meets_a_corner_of_another() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(380., 380.), DVec2::new(440., 440.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

		// Its bottom right corner is brought a few pixels from the other's top left corner, and its top left corner goes as far the other way
		resize(&mut editor, DVec2::new(360., 360.), DVec2::new(377., 382.), ModifierKeys::ALT).await;

		assert_bounds(&editor, layer, [DVec2::new(280., 280.), DVec2::new(380., 380.)]);
	}

	#[tokio::test]
	async fn a_second_resize_snaps_to_where_the_first_left_a_rectangle() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(160., 160.)).await;
		let other = draw_rectangle(&mut editor, DVec2::new(420., 420.), DVec2::new(480., 480.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

		resize(&mut editor, DVec2::new(300., 300.), DVec2::new(163., 158.), ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(160., 160.), DVec2::new(360., 360.)]);

		// Once the resize is over, nothing is shown as snapped
		assert!(editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session.shown().is_none());

		// The other rectangle, selected by a click, has its top left corner brought a few pixels from the first one's bottom right corner
		let inside_the_other = DVec2::new(450., 450.);
		drag(&mut editor, inside_the_other, inside_the_other, ModifierKeys::empty()).await;
		resize(&mut editor, DVec2::new(420., 420.), DVec2::new(363., 358.), ModifierKeys::empty()).await;
		assert_bounds(&editor, other, [DVec2::new(360., 360.), DVec2::new(480., 480.)]);
	}

	#[tokio::test]
	async fn escape_during_a_resize_puts_the_rectangle_back_and_the_next_resize_still_snaps() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(160., 160.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 360.)).await;

		let away = DVec2::new(420., 430.);
		press_cage_at(&mut editor, DVec2::new(360., 360.)).await;
		move_to(&mut editor, away, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(300., 300.), away]);

		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(away.x, away.y, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(300., 300.), DVec2::new(360., 360.)]);

		// Its top left corner is brought a few pixels from the other's bottom right corner
		resize(&mut editor, DVec2::new(300., 300.), DVec2::new(163., 158.), ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(160., 160.), DVec2::new(360., 360.)]);
	}

	/// A rectangle turned about its middle by a press just beyond its bottom right corner, which is a hundred from the middle.
	const TURNED: [DVec2; 2] = [DVec2::new(290., 270.), DVec2::new(410., 430.)];
	const TURNED_MIDDLE: DVec2 = DVec2::new(350., 350.);
	const TURN_GRIP: DVec2 = DVec2::new(424., 444.);

	/// Where the turn with a cosine of 0.6 and a sine of 0.8 carries the bottom right corner of [`TURNED`].
	const ANCHOR_IN_THE_TURN: DVec2 = DVec2::new(322., 446.);

	/// The turn that carries the bottom right corner of [`TURNED`] onto [`ANCHOR_IN_THE_TURN`], in radians.
	fn onto_the_anchor() -> f64 {
		DVec2::new(0.6, 0.8).to_angle()
	}

	/// Where a turn about a pivot through an angle in radians carries a position.
	fn turned(position: DVec2, pivot: DVec2, angle: f64) -> DVec2 {
		pivot + DVec2::from_angle(angle).rotate(position - pivot)
	}

	/// The least and greatest corners of the box around a rectangle once turned about a pivot through an angle in radians.
	fn turned_bounds([from, to]: [DVec2; 2], pivot: DVec2, angle: f64) -> [DVec2; 2] {
		let corners = [from, DVec2::new(to.x, from.y), to, DVec2::new(from.x, to.y)].map(|corner| turned(corner, pivot, angle));
		[corners.into_iter().fold(DVec2::INFINITY, DVec2::min), corners.into_iter().fold(DVec2::NEG_INFINITY, DVec2::max)]
	}

	/// Draws a small rectangle with its top right corner at [`ANCHOR_IN_THE_TURN`], then the [`TURNED`] rectangle, which is left selected and returned.
	async fn draw_a_rectangle_to_turn_onto_an_anchor(editor: &mut EditorTestUtils) -> LayerNodeIdentifier {
		draw_rectangle(editor, ANCHOR_IN_THE_TURN - DVec2::new(10., 0.), ANCHOR_IN_THE_TURN + DVec2::new(0., 10.)).await;
		draw_rectangle(editor, TURNED[0], TURNED[1]).await
	}

	#[tokio::test]
	async fn a_rectangle_turned_until_its_corner_nears_an_anchor_in_its_path_lands_with_the_corner_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_a_rectangle_to_turn_onto_an_anchor(&mut editor).await;

		// Two degrees short of the anchor, the bottom right corner is a few pixels from it
		let pointer = turned(TURN_GRIP, TURNED_MIDDLE, onto_the_anchor() - 2_f64.to_radians());
		press_cage_at(&mut editor, TURN_GRIP).await;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;

		// The grip stays as far from the middle as it began, so the rectangle only turns
		let to_document = editor.active_document().metadata().document_to_viewport.inverse();
		let from_the_middle = |position: DVec2| position.distance(to_document.transform_point2(TURNED_MIDDLE));
		let session = &editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session;
		let grip = session.shown_position().expect("the turn should have tried to snap");
		assert!((from_the_middle(grip) - from_the_middle(to_document.transform_point2(TURN_GRIP))).abs() < 1e-9);

		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, turned_bounds(TURNED, TURNED_MIDDLE, onto_the_anchor()));
	}

	#[tokio::test]
	async fn a_rectangle_turned_with_shift_steps_to_a_multiple_of_the_angle_step_and_snaps_to_nothing() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_a_rectangle_to_turn_onto_an_anchor(&mut editor).await;

		// Where the corner would otherwise land on the anchor, the turn of about 51 degrees steps down to 45
		let pointer = turned(TURN_GRIP, TURNED_MIDDLE, onto_the_anchor() - 2_f64.to_radians());
		press_cage_at(&mut editor, TURN_GRIP).await;
		move_to(&mut editor, pointer, ModifierKeys::SHIFT).await;
		assert!(editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session.shown().is_none());
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::SHIFT).await;

		assert_bounds(&editor, layer, turned_bounds(TURNED, TURNED_MIDDLE, 45_f64.to_radians()));
	}

	#[tokio::test]
	async fn a_rectangle_turned_with_shift_steps_by_the_angle_step_the_document_sets() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, TURNED[0], TURNED[1]).await;
		editor.handle_message(DocumentMessage::SetSnappingAngleStep { degrees: 30. }).await;

		// The turn of about 51 degrees steps up to 60 rather than down to 45
		let pointer = turned(TURN_GRIP, TURNED_MIDDLE, onto_the_anchor() - 2_f64.to_radians());
		press_cage_at(&mut editor, TURN_GRIP).await;
		move_to(&mut editor, pointer, ModifierKeys::SHIFT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::SHIFT).await;

		assert_bounds(&editor, layer, turned_bounds(TURNED, TURNED_MIDDLE, 60_f64.to_radians()));
	}

	#[tokio::test]
	async fn a_rectangle_turned_with_the_grid_on_and_nothing_nearby_turns_as_far_as_the_pointer_asks() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, TURNED[0], TURNED[1]).await;
		editor.active_document_mut().snapping_state.grid_snapping = true;

		let angle = 23.7_f64.to_radians();
		let pointer = turned(TURN_GRIP, TURNED_MIDDLE, angle);
		press_cage_at(&mut editor, TURN_GRIP).await;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, turned_bounds(TURNED, TURNED_MIDDLE, angle));
	}

	#[tokio::test]
	async fn escape_during_a_turn_puts_the_rectangle_back_and_ends_the_snapping_gesture() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_a_rectangle_to_turn_onto_an_anchor(&mut editor).await;
		let shows_an_attempt = |editor: &EditorTestUtils| editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session.shown().is_some();

		let angle = 30_f64.to_radians();
		let pointer = turned(TURN_GRIP, TURNED_MIDDLE, angle);
		press_cage_at(&mut editor, TURN_GRIP).await;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, turned_bounds(TURNED, TURNED_MIDDLE, angle));
		assert!(shows_an_attempt(&editor));

		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, TURNED);
		assert!(!shows_an_attempt(&editor));
	}

	/// Where a press takes hold of the skew handle beside the middle of the top edge of a rectangle from (300, 300) to (420, 380).
	const TOP_SKEW_HANDLE: DVec2 = DVec2::new(370.5, 300.);

	#[tokio::test]
	async fn a_rectangle_skewed_by_its_top_edge_until_a_corner_nears_a_corner_of_another_lands_on_it_while_the_bottom_stays() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(480., 260.), DVec2::new(520., 300.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(420., 380.)).await;

		// The top right corner is slid to three pixels short of the other's bottom left corner, with the pointer straying downward
		let pointer = TOP_SKEW_HANDLE + DVec2::new(57., 5.);
		press_cage_at(&mut editor, TOP_SKEW_HANDLE).await;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;

		assert_bounds(&editor, layer, [DVec2::new(300., 300.), DVec2::new(480., 380.)]);
	}

	#[tokio::test]
	async fn a_rectangle_skewed_with_control_held_moves_its_top_edge_across_itself_as_well_as_along_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(420., 380.)).await;

		// The top edge goes thirty along and twenty up, while the bottom edge stays
		let pointer = TOP_SKEW_HANDLE + DVec2::new(30., -20.);
		press_cage_at(&mut editor, TOP_SKEW_HANDLE).await;
		move_to(&mut editor, pointer, ModifierKeys::CONTROL).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::CONTROL).await;

		assert_bounds(&editor, layer, [DVec2::new(300., 280.), DVec2::new(450., 380.)]);
	}

	#[tokio::test]
	async fn with_alt_held_a_skew_goes_about_the_pivot_or_each_layers_own_origin() {
		// The top edge is slid thirty along, and with nothing else chosen the pivot is in the middle, so the bottom edge goes as far the other way
		let pointer = TOP_SKEW_HANDLE + DVec2::new(30., 0.);
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(420., 380.)).await;
		press_cage_at(&mut editor, TOP_SKEW_HANDLE).await;
		move_to(&mut editor, pointer, ModifierKeys::ALT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::ALT).await;
		assert_bounds(&editor, layer, [DVec2::new(270., 300.), DVec2::new(450., 380.)]);

		// Two layers level with the pivot between them would lean by the same amount about it, but one above the other would slide apart unless each stays at its own origin
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let upper = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(420., 320.)).await;
		let lower = draw_rectangle(&mut editor, DVec2::new(300., 360.), DVec2::new(420., 380.)).await;
		editor.select_tool(ToolType::Select).await;
		let options = SelectOptionsUpdate::PivotGizmoType(PivotGizmoType::Individual);
		editor.handle_message(SelectToolMessage::SelectOptions { options }).await;
		let nodes = vec![upper.to_node(), lower.to_node()];
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;
		press_cage_at(&mut editor, TOP_SKEW_HANDLE).await;
		move_to(&mut editor, pointer, ModifierKeys::ALT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::ALT).await;

		// A lean of thirty over the forty up to the top edge is seven and a half over the ten from each layer's middle to its edges
		assert_bounds(&editor, upper, [DVec2::new(292.5, 300.), DVec2::new(427.5, 320.)]);
		assert_bounds(&editor, lower, [DVec2::new(292.5, 360.), DVec2::new(427.5, 380.)]);
	}

	/// Chooses the Select tool with its pivot shown, which starts in the middle of the selection.
	async fn show_the_pivot(editor: &mut EditorTestUtils) {
		editor.select_tool(ToolType::Select).await;
		let (visible, overlays_type) = (true, Some(OverlaysType::Pivot));
		editor.handle_message(DocumentMessage::SetOverlaysVisibility { visible, overlays_type }).await;
	}

	fn pivot_in_document(editor: &EditorTestUtils) -> DVec2 {
		let pivot_gizmo = &editor.editor.dispatcher.message_handlers.tool_message_handler.pivot_gizmo;
		pivot_gizmo.position_in_document(editor.active_document())
	}

	/// From the pivot to a place along its crosshair that isn't covered by the pin of an origin it's at.
	const ALONG_CROSSHAIR: DVec2 = DVec2::new(8., 0.);

	/// Drags the pivot, once drawing the overlays has placed it, from one viewport position to another.
	async fn drag_pivot(editor: &mut EditorTestUtils, from: DVec2, to: DVec2) {
		press_cage_at(editor, from).await;
		move_to(editor, to, ModifierKeys::empty()).await;
		editor.left_mouseup(to.x, to.y, ModifierKeys::empty()).await;
	}

	/// Turns the selected rectangle from (300, 300) to (420, 380) a quarter turn about a pivot, held by Shift to a whole number of steps.
	async fn turn_a_quarter_about(editor: &mut EditorTestUtils, pivot: DVec2) {
		let grip = DVec2::new(434., 394.);
		let pointer = turned(grip, pivot, FRAC_PI_2);
		press_cage_at(editor, grip).await;
		move_to(editor, pointer, ModifierKeys::SHIFT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::SHIFT).await;
	}

	#[tokio::test]
	async fn the_pivot_dragged_near_a_corner_of_its_layer_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
		let layer = draw_rectangle(&mut editor, from, to).await;
		show_the_pivot(&mut editor).await;

		// From the middle, the pivot is brought a few pixels from the top left corner, which a turn then goes about
		drag_pivot(&mut editor, DVec2::new(360., 340.) + ALONG_CROSSHAIR, from + DVec2::new(3., -2.) + ALONG_CROSSHAIR).await;
		turn_a_quarter_about(&mut editor, from).await;

		assert_bounds(&editor, layer, turned_bounds([from, to], from, FRAC_PI_2));
	}

	#[tokio::test]
	async fn the_pivot_dragged_near_the_middle_of_its_layer_lands_there() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
		let layer = draw_rectangle(&mut editor, from, to).await;
		show_the_pivot(&mut editor).await;

		// The pivot is taken out of the way, then brought back to a few pixels from the middle, which a turn then goes about
		let (middle, away) = (DVec2::new(360., 340.), DVec2::new(500., 220.));
		drag_pivot(&mut editor, middle + ALONG_CROSSHAIR, away + ALONG_CROSSHAIR).await;
		drag_pivot(&mut editor, away, middle + DVec2::new(2., -3.)).await;
		turn_a_quarter_about(&mut editor, middle).await;

		assert_bounds(&editor, layer, turned_bounds([from, to], middle, FRAC_PI_2));
	}

	#[tokio::test]
	async fn the_pivot_is_taken_hold_of_where_it_was_put_after_a_layer_drag_was_escaped() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
		let layer = draw_rectangle(&mut editor, from, to).await;
		show_the_pivot(&mut editor).await;

		press_cage_at(&mut editor, DVec2::new(320., 320.)).await;
		move_to(&mut editor, DVec2::new(350., 250.), ModifierKeys::empty()).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(350., 250., ModifierKeys::empty()).await;

		// Put down beside the layer, the pivot can be picked up from there and brought to the top left corner, which a turn then goes about
		let away = DVec2::new(500., 220.);
		drag_pivot(&mut editor, DVec2::new(360., 340.) + ALONG_CROSSHAIR, away + ALONG_CROSSHAIR).await;
		drag_pivot(&mut editor, away, from + DVec2::new(3., -2.)).await;
		turn_a_quarter_about(&mut editor, from).await;
		assert_bounds(&editor, layer, turned_bounds([from, to], from, FRAC_PI_2));
	}

	#[tokio::test]
	async fn a_hidden_pivot_shared_by_several_layers_can_be_dragged_which_makes_it_a_custom_one_that_shows() {
		for escape in [true, false] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let boxes = [[DVec2::new(300., 300.), DVec2::new(340., 340.)], [DVec2::new(380., 300.), DVec2::new(420., 340.)]];
			let first = draw_rectangle(&mut editor, boxes[0][0], boxes[0][1]).await;
			let second = draw_rectangle(&mut editor, boxes[1][0], boxes[1][1]).await;
			editor.select_tool(ToolType::Select).await;
			let options = SelectOptionsUpdate::PivotGizmoType(PivotGizmoType::Average);
			editor.handle_message(SelectToolMessage::SelectOptions { options }).await;
			let nodes = vec![first.to_node(), second.to_node()];
			editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

			// Midway between the layers' origins, the pivot is taken to somewhere beside them
			let (shared, beside) = (DVec2::new(360., 320.), DVec2::new(517., 231.));
			press_cage_at(&mut editor, shared).await;
			move_to(&mut editor, beside, ModifierKeys::empty()).await;
			if escape {
				editor.press(Key::Escape, ModifierKeys::empty()).await;
			}
			editor.left_mouseup(beside.x, beside.y, ModifierKeys::empty()).await;
			assert_eq!(editor.active_document().overlays_visibility_settings.pivot, !escape, "escaped {escape}");

			// A turn then goes about where it was put, or about where it was if that was escaped
			type_a_quarter_turn(&mut editor).await;
			let pivot = if escape { shared } else { beside };
			assert_bounds(&editor, first, turned_bounds(boxes[0], pivot, FRAC_PI_2));
			assert_bounds(&editor, second, turned_bounds(boxes[1], pivot, FRAC_PI_2));
		}
	}

	#[tokio::test]
	async fn a_hidden_pivot_dragged_away_and_back_stays_hidden_and_at_the_average_of_the_origins() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let first = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(340., 340.)).await;
		let second = draw_rectangle(&mut editor, DVec2::new(380., 300.), DVec2::new(420., 340.)).await;
		editor.select_tool(ToolType::Select).await;
		let options = SelectOptionsUpdate::PivotGizmoType(PivotGizmoType::Average);
		editor.handle_message(SelectToolMessage::SelectOptions { options }).await;
		let nodes = vec![first.to_node(), second.to_node()];
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

		let shared = DVec2::new(360., 320.);
		press_cage_at(&mut editor, shared).await;
		for position in [DVec2::new(517., 231.), shared] {
			move_to(&mut editor, position, ModifierKeys::empty()).await;
		}
		editor.left_mouseup(shared.x, shared.y, ModifierKeys::empty()).await;

		let pivot_type = editor.editor.dispatcher.message_handlers.tool_message_handler.pivot_gizmo.state.gizmo_type;
		assert_eq!((pivot_type, editor.active_document().overlays_visibility_settings.pivot), (PivotGizmoType::Average, false));
	}

	#[tokio::test]
	async fn a_typed_turn_after_escaping_a_pivot_drag_and_panning_goes_about_the_restored_pivot() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
		let layer = draw_rectangle(&mut editor, from, to).await;
		show_the_pivot(&mut editor).await;

		// The pivot is taken out of the way, put back in the middle by Esc, then followed by a pan of the view
		let middle = DVec2::new(360., 340.);
		press_cage_at(&mut editor, middle + ALONG_CROSSHAIR).await;
		move_to(&mut editor, DVec2::new(500., 220.), ModifierKeys::empty()).await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		editor.left_mouseup(500., 220., ModifierKeys::empty()).await;
		let pan = DVec2::new(40., -30.);
		editor.handle_message(NavigationMessage::CanvasPan { delta: pan }).await;
		editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;

		editor.move_mouse(600., 500., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(TransformLayerMessage::BeginRotate).await;
		for digit in [9, 0] {
			editor.handle_message(TransformLayerMessage::TypeDigit { digit }).await;
		}
		editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;

		assert_bounds(&editor, layer, turned_bounds([from + pan, to + pan], middle + pan, FRAC_PI_2));
	}

	#[tokio::test]
	async fn the_cursor_stays_as_it_is_while_a_layer_is_turned_with_the_pointer_passing_over_its_cage() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(500., 450.)).await;
		editor.select_tool(ToolType::Select).await;
		editor.move_mouse(400., 375., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;

		editor.handle_message(TransformLayerMessage::BeginGrab).await;
		editor.handle_message(TransformLayerMessage::ConstrainX).await;
		for y in [350., 300., 285., 250.] {
			editor.move_mouse(430., y, ModifierKeys::empty(), MouseKeys::empty()).await;
			let sent = editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;
			assert!(!sent.iter().any(|message| matches!(message, FrontendMessage::UpdateMouseCursor { .. })), "with the pointer at {y}");
		}
	}

	/// Turns the selected layers a quarter turn with the R key, about whatever they pivot about.
	async fn type_a_quarter_turn(editor: &mut EditorTestUtils) {
		editor.move_mouse(600., 500., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(TransformLayerMessage::BeginRotate).await;
		for digit in [9, 0] {
			editor.handle_message(TransformLayerMessage::TypeDigit { digit }).await;
		}
		editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;
	}

	#[tokio::test]
	async fn a_typed_turn_goes_about_the_layer_selected_last_however_it_was_selected() {
		let boxes = [[DVec2::new(300., 300.), DVec2::new(340., 340.)], [DVec2::new(380., 300.), DVec2::new(420., 340.)]];
		for box_selecting in [false, true] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let first = draw_rectangle(&mut editor, boxes[0][0], boxes[0][1]).await;
			let second = draw_rectangle(&mut editor, boxes[1][0], boxes[1][1]).await;
			editor.select_tool(ToolType::Select).await;
			editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![first.to_node()] }).await;
			let options = SelectOptionsUpdate::PivotGizmoType(PivotGizmoType::Active);
			editor.handle_message(SelectToolMessage::SelectOptions { options }).await;

			// The second layer is added to the selection by dragging a box over it, or as the Layers panel does
			if box_selecting {
				editor.drag_tool(ToolType::Select, 370., 290., 430., 350., ModifierKeys::SHIFT).await;
			} else {
				let nodes = vec![first.to_node(), second.to_node()];
				editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;
			}
			assert_eq!(
				editor.active_document().network_interface.selected_nodes().selected_layers(editor.active_document().metadata()).count(),
				2
			);

			type_a_quarter_turn(&mut editor).await;
			let active_origin = DVec2::new(400., 320.);
			assert_bounds(&editor, first, turned_bounds(boxes[0], active_origin, FRAC_PI_2));
			assert_bounds(&editor, second, turned_bounds(boxes[1], active_origin, FRAC_PI_2));
		}
	}

	#[tokio::test]
	async fn a_dragged_pivot_stays_on_the_artwork_as_the_view_is_panned_and_zoomed() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
		let layer = draw_rectangle(&mut editor, from, to).await;
		show_the_pivot(&mut editor).await;

		let beside = DVec2::new(500., 220.);
		drag_pivot(&mut editor, DVec2::new(360., 340.) + ALONG_CROSSHAIR, beside + ALONG_CROSSHAIR).await;
		let document_position = editor.active_document().metadata().document_to_viewport.inverse().transform_point2(beside);

		editor.handle_message(NavigationMessage::CanvasPan { delta: DVec2::new(40., -30.) }).await;
		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 2. }).await;
		editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;

		let before = bounds(&editor, layer);
		let pivot = editor.active_document().metadata().document_to_viewport.transform_point2(document_position);
		assert!(pivot.distance(beside) > 1., "the view should have moved");
		type_a_quarter_turn(&mut editor).await;
		assert_bounds(&editor, layer, turned_bounds(before, pivot, FRAC_PI_2));
	}

	#[tokio::test]
	async fn a_dragged_pivot_goes_along_with_a_layer_that_is_dragged_grabbed_or_nudged() {
		for way in ["drag", "grab", "nudge"] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
			let layer = draw_rectangle(&mut editor, from, to).await;
			show_the_pivot(&mut editor).await;
			let beside = DVec2::new(500., 220.);
			drag_pivot(&mut editor, DVec2::new(360., 340.) + ALONG_CROSSHAIR, beside + ALONG_CROSSHAIR).await;

			let (press, release) = (DVec2::new(320., 320.), DVec2::new(357., 371.));
			if way == "nudge" {
				// Any tool may be active for this one
				editor.select_tool(ToolType::Shape).await;
				editor
					.handle_message(DocumentMessage::NudgeSelectedLayers {
						delta_x: 37.,
						delta_y: 51.,
						resize: Key::Alt,
						resize_opposite: Key::Control,
					})
					.await;
				editor.select_tool(ToolType::Select).await;
			} else if way == "grab" {
				editor.move_mouse(press.x, press.y, ModifierKeys::empty(), MouseKeys::empty()).await;
				editor.handle_message(TransformLayerMessage::BeginGrab).await;
				editor.move_mouse(release.x, release.y, ModifierKeys::empty(), MouseKeys::empty()).await;
				editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;
			} else {
				press_cage_at(&mut editor, press).await;
				move_to(&mut editor, release, ModifierKeys::empty()).await;
				editor.left_mouseup(release.x, release.y, ModifierKeys::empty()).await;
			}

			let moved = bounds(&editor, layer);
			let pivot = beside + moved[0] - from;
			assert!(moved[0].distance(from) > 10., "the rectangle should have moved");
			type_a_quarter_turn(&mut editor).await;
			assert_bounds(&editor, layer, turned_bounds(moved, pivot, FRAC_PI_2));
		}
	}

	#[tokio::test]
	async fn canceling_a_turn_that_follows_a_grab_puts_a_dragged_pivot_back_along_with_the_layer() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
		let layer = draw_rectangle(&mut editor, from, to).await;
		show_the_pivot(&mut editor).await;
		let beside = DVec2::new(500., 220.);
		drag_pivot(&mut editor, DVec2::new(360., 340.) + ALONG_CROSSHAIR, beside + ALONG_CROSSHAIR).await;

		editor.move_mouse(320., 320., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(TransformLayerMessage::BeginGrab).await;
		editor.move_mouse(357., 371., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(TransformLayerMessage::BeginRotate).await;
		editor.move_mouse(400., 450., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(TransformLayerMessage::CancelTransformOperation).await;
		assert_bounds(&editor, layer, [from, to]);

		type_a_quarter_turn(&mut editor).await;
		assert_bounds(&editor, layer, turned_bounds([from, to], beside, FRAC_PI_2));
	}

	#[tokio::test]
	async fn a_pivot_dragged_after_a_turn_stays_there_through_a_switch_of_tools() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let (from, to) = (DVec2::new(300., 300.), DVec2::new(420., 380.));
		let layer = draw_rectangle(&mut editor, from, to).await;
		show_the_pivot(&mut editor).await;

		editor.move_mouse(320., 320., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.handle_message(TransformLayerMessage::BeginRotate).await;
		editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;
		let beside = DVec2::new(500., 220.);
		drag_pivot(&mut editor, DVec2::new(360., 340.) + ALONG_CROSSHAIR, beside + ALONG_CROSSHAIR).await;
		for tool in [ToolType::Rectangle, ToolType::Select] {
			editor.select_tool(tool).await;
		}

		type_a_quarter_turn(&mut editor).await;
		assert_bounds(&editor, layer, turned_bounds([from, to], beside, FRAC_PI_2));
	}

	#[tokio::test]
	async fn a_layer_scaled_to_zero_width_keeps_its_bounds_where_it_was_drawn() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(420., 380.)).await;

		editor.handle_message(TransformLayerMessage::BeginScale).await;
		editor.handle_message(TransformLayerMessage::ConstrainX).await;
		editor.handle_message(TransformLayerMessage::TypeDigit { digit: 0 }).await;
		editor.handle_message(TransformLayerMessage::ApplyTransformOperation { final_transform: true }).await;

		assert_bounds(&editor, layer, [DVec2::new(360., 300.), DVec2::new(360., 380.)]);
	}

	fn snap_session(editor: &EditorTestUtils) -> &SnapSession {
		&editor.editor.dispatcher.message_handlers.tool_message_handler.snap_session
	}

	/// What the latest attempt to snap engaged.
	fn engaged(editor: &EditorTestUtils) -> Engagement {
		let engagement = snap_session(editor).shown().and_then(|shown| shown.outcome.engagement());
		engagement.cloned().expect("the latest attempt to snap should have engaged something")
	}

	/// Moves the pointer, with no button down, to a viewport position.
	async fn hover(editor: &mut EditorTestUtils, position: DVec2) {
		editor.move_mouse(position.x, position.y, ModifierKeys::empty(), MouseKeys::empty()).await;
	}

	/// Rests the pointer at a viewport position from a time in milliseconds for as long as waking takes before any press, and returns the anchor this wakes.
	async fn wake_anchor(editor: &mut EditorTestUtils, position: DVec2, time: u64) -> Awake {
		let awake_before = snap_session(editor).awake().to_vec();
		editor.animation_frame(time).await;
		hover(editor, position).await;
		editor.animation_frame(time + WAKE_DWELL_ON_APPROACH).await;

		let latest = snap_session(editor).awake().last().copied();
		let Some(anchor @ Awake::Anchor { .. }) = latest.filter(|latest| !awake_before.contains(latest)) else {
			panic!("resting at {position} should have woken an anchor")
		};
		anchor
	}

	/// Checks that the latest attempt to snap lined the pointer up with a woken anchor, which put it at a viewport position.
	fn assert_aligned_with(editor: &EditorTestUtils, anchor: Awake, expected: DVec2) {
		let Awake::Anchor { layer, index } = anchor else { panic!("{anchor:?} should be an anchor") };
		let session = snap_session(editor);

		let lines_up = |candidate: &snapping::Candidate| candidate.key.kind == Kind::Alignment && candidate.highlight == Some(Highlight::Anchor { layer, index });
		assert!(
			session.shown().is_some_and(|shown| shown.outcome.engaged_candidates().any(lines_up)),
			"the pointer should be lined up with {anchor:?}"
		);

		let document_to_viewport = editor.active_document().metadata().document_to_viewport;
		let landed = session.shown_position().map(|position| document_to_viewport.transform_point2(position));
		assert!(
			landed.is_some_and(|landed| landed.abs_diff_eq(expected, 1e-6)),
			"the pointer landed at {landed:?} rather than {expected}"
		);
	}

	#[tokio::test]
	async fn pressing_semicolon_during_a_drag_lets_the_rectangle_follow_the_pointer_until_it_is_pressed_again() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;
		let on_the_corner = [DVec2::new(200., 180.), DVec2::new(260., 230.)];

		// Its top left corner is brought three pixels from the other's bottom right corner, where it snaps
		let grab = DVec2::new(330., 320.);
		let mut pointer = grab + DVec2::new(-97., -122.);
		press_at(&mut editor, grab).await;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, on_the_corner);

		// Pressing it lets go of the corner at once, and the rectangle then follows the pointer exactly
		editor.press(Key::Semicolon, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(203., 178.), DVec2::new(263., 228.)]);
		pointer += DVec2::X;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, [DVec2::new(204., 178.), DVec2::new(264., 228.)]);
		assert!(!snap_session(&editor).caught());

		// Pressing it again snaps the rectangle back onto the corner, where it stays as the pointer moves on
		editor.press(Key::Semicolon, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, on_the_corner);
		pointer += DVec2::X;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, on_the_corner);
		assert!(snap_session(&editor).caught());

		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, on_the_corner);
	}

	#[tokio::test]
	async fn a_click_during_which_semicolon_is_pressed_still_selects_only_the_layer_clicked() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		let clicked = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;
		editor.select_tool(ToolType::Select).await;
		let options = super::SelectOptionsUpdate::NestedSelectionBehavior(super::NestedSelectionBehavior::Deepest);
		editor.handle_message(SelectToolMessage::SelectOptions { options }).await;
		editor.handle_message(DocumentMessage::SelectAllLayers).await;

		let pointer = DVec2::new(330., 320.);
		press_at(&mut editor, pointer).await;
		editor.press(Key::Semicolon, ModifierKeys::empty()).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;

		let document = editor.active_document();
		let selected: Vec<_> = document.network_interface.selected_nodes().selected_layers(document.metadata()).collect();
		assert_eq!(selected, [clicked]);
	}

	#[tokio::test]
	async fn tapping_space_through_a_drag_steps_on_to_another_snap_within_reach_while_holding_it_does_not() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(360., 350.)).await;

		// Three pixels from the other's bottom right corner, the top left corner has that corner and the lines through it within reach
		let grab = DVec2::new(330., 320.);
		let mut pointer = grab + DVec2::new(-97., -122.);
		press_at(&mut editor, grab).await;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		let natural = engaged(&editor);
		assert!(natural.alternatives >= 2 && !natural.pinned, "there should be more than one snap to step through");

		// Space steps on once it comes back up, even if the pointer drifted a little
		editor.key_down(Key::Space, ModifierKeys::empty()).await;
		assert_eq!(engaged(&editor).key, natural.key);
		pointer += DVec2::X;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		assert_eq!(engaged(&editor).key, natural.key);
		editor.key_up(Key::Space, ModifierKeys::empty()).await;
		let stepped = engaged(&editor);
		assert_ne!(stepped.key, natural.key);
		assert!(stepped.pinned);

		// Another tap steps on again, and what it reaches holds as the pointer moves on
		editor.press(Key::Space, ModifierKeys::empty()).await;
		pointer += DVec2::X;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		let stepped_again = engaged(&editor);
		assert_ne!(stepped_again.key, stepped.key);
		assert!(stepped_again.pinned);

		// Held while the pointer goes away and comes back, Space steps no further
		editor.key_down(Key::Space, ModifierKeys::empty()).await;
		move_to(&mut editor, pointer + DVec2::splat(60.), ModifierKeys::empty()).await;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		let before_release = engaged(&editor);
		editor.key_up(Key::Space, ModifierKeys::empty()).await;
		assert_eq!(engaged(&editor).key, before_release.key);

		// Tapped with Shift held, it leaves the animation stopped until the drag is over
		let is_playing = |editor: &EditorTestUtils| {
			let handlers = &editor.editor.dispatcher.message_handlers;
			handlers.animation_message_handler.is_playing(handlers.portfolio_message_handler.active_document_id)
		};
		editor.key_down(Key::Shift, ModifierKeys::SHIFT).await;
		editor.press(Key::Space, ModifierKeys::SHIFT).await;
		assert!(!is_playing(&editor));
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::SHIFT).await;
		editor.press(Key::Space, ModifierKeys::SHIFT).await;
		assert!(is_playing(&editor));
		editor.key_up(Key::Shift, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_corner_rested_on_before_drawing_lines_the_pointer_up_from_afar_until_escape_puts_it_back_to_sleep() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		// With the Rectangle tool ready, the pointer drawing left on the corner is taken away, then rests beside the corner until it wakes
		hover(&mut editor, DVec2::new(600., 500.)).await;
		editor.animation_frame(1000).await;
		hover(&mut editor, DVec2::new(202., 182.)).await;
		editor.animation_frame(1000 + WAKE_DWELL_ON_APPROACH - 1).await;
		assert!(snap_session(&editor).awake().is_empty());
		editor.animation_frame(1000 + WAKE_DWELL_ON_APPROACH).await;
		let &[woken @ Awake::Anchor { .. }] = snap_session(&editor).awake() else {
			panic!("only the corner should be awake, not {:?}", snap_session(&editor).awake())
		};

		// Three hundred pixels away, the pointer lines up with it
		let (far_but_level, level) = (DVec2::new(500., 182.), DVec2::new(500., 180.));
		hover(&mut editor, far_but_level).await;
		assert_aligned_with(&editor, woken, level);

		// Drawing another rectangle elsewhere leaves it awake and still lined up with, as the next move shows
		editor.drag_path(&[DVec2::new(400., 300.), DVec2::new(460., 360.)], ModifierKeys::empty()).await;
		let drawn = editor.get_selected_layer().await.expect("the rectangle drawn last should be selected");
		assert_bounds(&editor, drawn, [DVec2::new(400., 300.), DVec2::new(460., 360.)]);
		hover(&mut editor, far_but_level).await;
		assert_eq!(snap_session(&editor).awake(), [woken]);
		assert_aligned_with(&editor, woken, level);

		// Escape with nothing under way puts it back to sleep
		editor.press(Key::Escape, ModifierKeys::empty()).await;
		assert!(snap_session(&editor).awake().is_empty());
		hover(&mut editor, far_but_level + DVec2::Y).await;
		assert!(!snap_session(&editor).caught());
	}

	#[tokio::test]
	async fn with_the_pen_tool_a_corner_rested_on_before_the_first_point_lines_the_pointer_up_from_afar() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.select_tool(ToolType::Pen).await;

		hover(&mut editor, DVec2::new(600., 500.)).await;
		editor.animation_frame(1000).await;
		hover(&mut editor, DVec2::new(202., 182.)).await;
		editor.animation_frame(1000 + WAKE_DWELL_ON_APPROACH).await;
		let &[woken @ Awake::Anchor { .. }] = snap_session(&editor).awake() else {
			panic!("only the corner should be awake, not {:?}", snap_session(&editor).awake())
		};

		let (far_but_level, level) = (DVec2::new(500., 182.), DVec2::new(500., 180.));
		hover(&mut editor, far_but_level).await;
		assert_aligned_with(&editor, woken, level);
	}

	#[tokio::test]
	async fn with_the_pen_tool_the_middle_of_an_edge_rested_on_before_the_first_point_lines_the_pointer_up_from_afar() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(200., 180.)).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.select_tool(ToolType::Pen).await;

		// Resting beside the middle of the top edge wakes that point, not the edge
		hover(&mut editor, DVec2::new(600., 500.)).await;
		editor.animation_frame(1000).await;
		hover(&mut editor, DVec2::new(152., 102.)).await;
		let resting_on: Vec<Kind> = snap_session(&editor).shown().unwrap().outcome.engaged_candidates().map(|candidate| candidate.key.kind).collect();
		assert_eq!(resting_on, vec![Kind::Midpoint]);
		editor.animation_frame(1000 + WAKE_DWELL_ON_APPROACH).await;
		let &[Awake::Position { position, .. }] = snap_session(&editor).awake() else {
			panic!("only the middle of the edge should be awake, not {:?}", snap_session(&editor).awake())
		};
		let document_to_viewport = editor.active_document().metadata().document_to_viewport;
		assert!(document_to_viewport.transform_point2(position).abs_diff_eq(DVec2::new(150., 100.), 1e-6));

		// Far below it, the pointer lines up with it
		hover(&mut editor, DVec2::new(153., 400.)).await;
		let kinds: Vec<Kind> = snap_session(&editor).shown().unwrap().outcome.engaged_candidates().map(|candidate| candidate.key.kind).collect();
		assert_eq!(kinds, vec![Kind::Alignment]);
		let landed = snap_session(&editor).shown_position().map(|position| document_to_viewport.transform_point2(position));
		assert!(landed.is_some_and(|landed| landed.abs_diff_eq(DVec2::new(150., 400.), 1e-6)), "the pointer landed at {landed:?}");
	}

	#[tokio::test]
	async fn a_lasso_begun_as_a_straight_line_selects_layers_between_the_corners_clicked_after_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let enclosed = draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(140., 140.)).await;
		draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(340., 340.)).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.select_tool(ToolType::Select).await;

		// The other rectangle is past the triangle's long side
		for double_click in [false, true] {
			editor.handle_message(DocumentMessage::DeselectAllLayers).await;
			editor.draw_polygonal_lasso(&[(60., 60.), (320., 60.), (60., 320.)].map(DVec2::from), double_click).await;

			let document = editor.active_document();
			let selected: Vec<_> = document.network_interface.selected_nodes().selected_layers(document.metadata()).collect();
			assert_eq!(selected, [enclosed]);
		}
	}

	#[tokio::test]
	async fn the_view_stops_panning_once_a_straight_lasso_dragged_past_its_edge_waits_for_more_corners() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.set_viewport_size(DVec2::ZERO, DVec2::new(800., 600.)).await;
		editor.select_tool(ToolType::Select).await;
		editor.animation_frame(1000).await;
		let control = ModifierKeys::CONTROL;
		let shown_at = |editor: &EditorTestUtils| editor.active_document().metadata().document_to_viewport.translation;

		editor.move_mouse(100., 100., control, MouseKeys::empty()).await;
		editor.left_mousedown(100., 100., control).await;
		editor.move_mouse(-50., 100., control, MouseKeys::LEFT).await;
		let before = shown_at(&editor);
		editor.animation_frame(1016).await;
		let panned = shown_at(&editor);
		assert_ne!(panned, before);

		editor.left_mouseup(-50., 100., control).await;
		for timestamp in [1032, 1048, 1064] {
			editor.animation_frame(timestamp).await;
		}
		assert_eq!(shown_at(&editor), panned);
	}

	#[tokio::test]
	async fn a_wobble_as_a_straight_lasso_begins_still_lets_more_corners_be_placed() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let enclosed = draw_rectangle(&mut editor, DVec2::new(110., 110.), DVec2::new(118., 118.)).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		editor.select_tool(ToolType::Select).await;

		let control = ModifierKeys::CONTROL;
		let first_side = [(100., 100.), (100., 104.), (120., 100.), (140., 100.)].map(DVec2::from);
		editor.drag_path(&first_side, control).await;
		editor.move_mouse(100., 140., control, MouseKeys::empty()).await;
		editor.left_mousedown(100., 140., control).await;
		editor.left_mouseup(100., 140., control).await;
		editor.key_up(Key::Control, ModifierKeys::empty()).await;
		assert_eq!(editor.get_selected_layer().await, Some(enclosed));
	}

	#[tokio::test]
	async fn a_sixth_corner_rested_on_puts_the_first_one_woken_back_to_sleep() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(100., 100.), DVec2::new(160., 140.)).await;
		draw_rectangle(&mut editor, DVec2::new(230., 190.), DVec2::new(310., 250.)).await;
		draw_rectangle(&mut editor, DVec2::new(390., 290.), DVec2::new(430., 370.)).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		// The top left and bottom right corners of each rectangle, none level with another, are rested on in turn from two pixels outside
		let beside_corners = [(98., 98.), (162., 142.), (228., 188.), (312., 252.), (388., 288.), (432., 372.)].map(DVec2::from);
		let [first_five @ .., sixth] = beside_corners;
		let mut woken = Vec::new();
		for (index, beside) in first_five.into_iter().enumerate() {
			woken.push(wake_anchor(&mut editor, beside, 1000 + index as u64 * 2000).await);
		}

		// Five stay awake, and the first still lines the pointer up from afar
		assert_eq!(snap_session(&editor).awake(), woken);
		hover(&mut editor, DVec2::new(600., 102.)).await;
		assert_aligned_with(&editor, woken[0], DVec2::new(600., 100.));

		// The sixth puts the first back to sleep, while the rest stay awake in the order they woke
		woken.push(wake_anchor(&mut editor, sixth, 11_000).await);
		assert_eq!(snap_session(&editor).awake(), &woken[1..]);
		hover(&mut editor, DVec2::new(600., 102.)).await;
		assert!(!snap_session(&editor).caught());
		hover(&mut editor, DVec2::new(600., 142.)).await;
		assert_aligned_with(&editor, woken[1], DVec2::new(600., 140.));
	}

	/// The cursor shown over a viewport position, having come there from where there's nothing.
	async fn cursor_at(editor: &mut EditorTestUtils, position: DVec2) -> MouseCursorIcon {
		editor.move_mouse(900., 700., ModifierKeys::empty(), MouseKeys::empty()).await;
		let pointer_move = InputPreprocessorMessage::PointerMove {
			editor_mouse_state: EditorPointerState {
				editor_position: position,
				..Default::default()
			},
			modifier_keys: ModifierKeys::empty(),
			earlier: Vec::new(),
		};
		last_cursor(editor.handle_message(pointer_move).await).unwrap_or(MouseCursorIcon::SelectLayers)
	}

	fn last_cursor(messages: Vec<FrontendMessage>) -> Option<MouseCursorIcon> {
		let cursors = messages.into_iter().filter_map(|message| match message {
			FrontendMessage::UpdateMouseCursor { cursor } => Some(cursor),
			_ => None,
		});
		cursors.last()
	}

	#[tokio::test]
	async fn shift_clicking_another_layer_after_escaping_a_drag_adds_it_to_the_selection() {
		for mode in [NestedSelectionBehavior::Shallowest, NestedSelectionBehavior::Deepest] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let dragged = draw_rectangle(&mut editor, DVec2::splat(100.), DVec2::splat(200.)).await;
			let other = draw_rectangle(&mut editor, DVec2::splat(300.), DVec2::splat(400.)).await;
			editor.select_tool(ToolType::Select).await;
			let options = SelectOptionsUpdate::NestedSelectionBehavior(mode);
			editor.handle_message(SelectToolMessage::SelectOptions { options }).await;
			let nodes = vec![dragged.to_node()];
			editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

			press_at(&mut editor, DVec2::splat(150.)).await;
			move_to(&mut editor, DVec2::new(170., 250.), ModifierKeys::empty()).await;
			editor.press(Key::Escape, ModifierKeys::empty()).await;
			editor.left_mouseup(170., 250., ModifierKeys::empty()).await;

			editor.click_tool(ToolType::Select, MouseKeys::LEFT, DVec2::splat(350.), ModifierKeys::SHIFT).await;
			let document = editor.active_document();
			let selected: HashSet<_> = document.network_interface.selected_nodes().selected_layers(document.metadata()).collect();
			assert_eq!(selected, HashSet::from([dragged, other]), "{mode:?}");
		}
	}

	#[tokio::test]
	async fn past_the_corner_of_the_cage_a_thick_stroke_is_turned_by_and_beside_its_edges_it_is_moved_by_as_the_cursor_shows() {
		let corners = [DVec2::splat(300.), DVec2::splat(400.)];
		let (past_corner, beside_edge) = (DVec2::splat(412.), DVec2::new(350., 415.));

		// The stroke reaches twenty past the path, which the cage is around
		for (press, turns) in [(past_corner, true), (beside_edge, false)] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let layer = draw_rectangle(&mut editor, corners[0], corners[1]).await;
			editor.select_tool(ToolType::Select).await;
			let options = SelectOptionsUpdate::StrokeOption(StrokeOptionsUpdate::LineWeight(40.));
			editor.handle_message(SelectToolMessage::SelectOptions { options }).await;

			let cursor = cursor_at(&mut editor, press).await;
			assert_eq!(cursor, if turns { MouseCursorIcon::Rotate { degrees: 45 } } else { MouseCursorIcon::SelectLayers });

			let middle = (corners[0] + corners[1]) / 2.;
			drag(&mut editor, press, turned(press, middle, FRAC_PI_2), ModifierKeys::empty()).await;
			let [min, max] = bounds(&editor, layer);
			assert_eq!(((min + max) / 2.).distance(middle) < 1., turns, "{press} left the layer from {min} to {max}");
		}
	}

	#[tokio::test]
	async fn the_cursor_shows_a_skew_at_each_edges_handles_even_with_the_cage_hidden() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(420., 380.)).await;
		editor.select_tool(ToolType::Select).await;
		let (visible, overlays_type) = (false, Some(OverlaysType::TransformCage));
		editor.handle_message(DocumentMessage::SetOverlaysVisibility { visible, overlays_type }).await;

		assert_eq!(cursor_at(&mut editor, TOP_SKEW_HANDLE).await, MouseCursorIcon::Shear { degrees: 0 });
		assert_eq!(cursor_at(&mut editor, DVec2::new(420., 350.5)).await, MouseCursorIcon::Shear { degrees: 90 });
		assert_eq!(cursor_at(&mut editor, DVec2::new(420., 340.)).await, MouseCursorIcon::Resize { degrees: 0 });
	}

	#[tokio::test]
	async fn what_is_under_a_resting_pointer_keeps_up_with_the_selection_and_a_switch_of_tools() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(420., 380.)).await;
		editor.select_tool(ToolType::Select).await;
		let on_edge = DVec2::new(420., 320.);
		assert_eq!(cursor_at(&mut editor, on_edge).await, MouseCursorIcon::Resize { degrees: 0 });
		let on_handle = |editor: &EditorTestUtils| {
			let tools = &editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.tool_data.tools;
			tools.get(&ToolType::Select).is_some_and(|tool| tool.handle_under_pointer())
		};
		assert!(on_handle(&editor));

		// Back from another tool, the cursor is that of the edge again
		editor.select_tool(ToolType::Path).await;
		let messages = editor.handle_message(ToolMessage::ActivateTool { tool_type: ToolType::Select }).await;
		assert_eq!(last_cursor(messages), Some(MouseCursorIcon::Resize { degrees: 0 }));

		// With nothing selected there's no edge, which leaves a press there to a guide
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		let messages = editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;
		assert_eq!(last_cursor(messages), Some(MouseCursorIcon::SelectLayers));
		assert!(!on_handle(&editor));
	}

	#[tokio::test]
	async fn a_box_drawn_while_the_canvas_pans_stays_where_it_began_on_the_artwork() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, DVec2::new(40., 150.), DVec2::new(80., 190.)).await;
		let enclosed = draw_rectangle(&mut editor, DVec2::new(150., 150.), DVec2::new(190., 190.)).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		press_at(&mut editor, DVec2::splat(100.)).await;
		move_to(&mut editor, DVec2::splat(120.), ModifierKeys::empty()).await;
		let delta = DVec2::new(200., 0.);
		editor.handle_message(NavigationMessage::CanvasPan { delta }).await;
		let release = DVec2::splat(210.) + delta;
		move_to(&mut editor, release, ModifierKeys::empty()).await;
		editor.left_mouseup(release.x, release.y, ModifierKeys::empty()).await;
		assert_eq!(editor.get_selected_layer().await, Some(enclosed));
	}

	#[tokio::test]
	async fn the_canvas_can_pan_partway_through_a_drag_of_the_cage() {
		let corners = [DVec2::new(300., 300.), DVec2::new(420., 380.)];
		let pan = DVec2::new(50., -20.);
		let middle = (corners[0] + corners[1]) / 2.;

		let past_corner = DVec2::new(434., 394.);
		let quarter_turn = turned(past_corner, middle, FRAC_PI_2);
		for (press, release, modifier_keys, expected) in [
			(DVec2::new(420., 320.), DVec2::new(470., 320.), ModifierKeys::empty(), [corners[0], DVec2::new(470., 380.)]),
			(TOP_SKEW_HANDLE, TOP_SKEW_HANDLE + DVec2::new(30., 0.), ModifierKeys::empty(), [corners[0], DVec2::new(450., 380.)]),
			(past_corner, quarter_turn, ModifierKeys::SHIFT, turned_bounds(corners, middle, FRAC_PI_2)),
		] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			let layer = draw_rectangle(&mut editor, corners[0], corners[1]).await;

			press_cage_at(&mut editor, press).await;
			move_to(&mut editor, press.midpoint(release), modifier_keys).await;
			editor.handle_message(NavigationMessage::CanvasPan { delta: pan }).await;
			move_to(&mut editor, release + pan, modifier_keys).await;
			editor.left_mouseup(release.x + pan.x, release.y + pan.y, modifier_keys).await;
			assert_bounds(&editor, layer, expected.map(|corner| corner + pan));
		}
	}

	#[tokio::test]
	async fn turned_about_a_pivot_away_from_its_middle_a_rectangle_lands_with_the_middle_on_an_anchor() {
		// The middle is as far from the top left corner as the bottom right corner is from the middle, so the same turn carries it the same way
		let anchor = turned(TURNED_MIDDLE, TURNED[0], onto_the_anchor());
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		draw_rectangle(&mut editor, anchor - DVec2::new(10., 0.), anchor + DVec2::new(0., 10.)).await;
		let layer = draw_rectangle(&mut editor, TURNED[0], TURNED[1]).await;
		editor.select_tool(ToolType::Select).await;
		let position = ReferencePoint::TopLeft;
		editor.handle_message(SelectToolMessage::SetPivot { position }).await;

		let pointer = turned(TURN_GRIP, TURNED[0], onto_the_anchor() - 2_f64.to_radians());
		press_cage_at(&mut editor, TURN_GRIP).await;
		move_to(&mut editor, pointer, ModifierKeys::empty()).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
		assert_bounds(&editor, layer, turned_bounds(TURNED, TURNED[0], onto_the_anchor()));
	}

	#[tokio::test]
	async fn the_pivot_is_in_the_middle_of_the_cage_with_an_artboard_selected_too() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Artboard, 100., 100., 700., 600., ModifierKeys::empty()).await;
		let artboard = editor.get_selected_layer().await.expect("the drawn artboard should be selected");
		let layer = draw_rectangle(&mut editor, DVec2::new(300., 300.), DVec2::new(420., 380.)).await;
		let nodes = vec![artboard.to_node(), layer.to_node()];
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes }).await;

		let pivot = pivot_in_document(&editor);
		assert!(pivot.abs_diff_eq(DVec2::new(360., 340.), 1e-6), "the pivot is at {pivot}");
	}
}
