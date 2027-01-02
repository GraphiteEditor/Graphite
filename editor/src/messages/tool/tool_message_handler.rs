use super::common_functionality::pivot::PivotGizmo;
use super::common_functionality::shape_editor::ShapeState;
use super::common_functionality::shapes::shape_utility::ShapeType::{Ellipse, Line, Rectangle};
use super::common_functionality::snap_session::SnapSession;
use super::utility_types::{LayerSections, ToolActionMessageContext, ToolFsmState, tool_message_to_tool_type};
use crate::application::{Environment, generate_uuid};
use crate::messages::layout::utility_types::menu_sections::*;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::overlays::utility_types::OverlayProvider;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::edit_target::EditTarget;
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::guide_drag::guide_drag_message_handler::{GUIDE_DRAG_OVERLAY_PROVIDER, GuideDragMessageContext};
use crate::messages::tool::transform_layer::transform_layer_message_handler::TransformLayerMessageContext;
use crate::messages::tool::utility_types::{HintData, ToolType};
use crate::node_graph_executor::NodeGraphExecutor;
use graphene_std::color::SRGBA8;
use graphene_std::raster::color::Color;

const ARTBOARD_OVERLAY_PROVIDER: OverlayProvider = |context| DocumentMessage::DrawArtboardOverlays { context }.into();
const SNAPPING_OVERLAY_PROVIDER: OverlayProvider = |context| ToolMessage::DrawSnappingOverlays { context }.into();

#[derive(ExtractField)]
pub struct ToolMessageContext<'a> {
	pub document_id: DocumentId,
	pub document: &'a mut DocumentMessageHandler,
	pub input: &'a InputPreprocessorMessageHandler,
	pub fonts: &'a FontsMessageHandler,
	pub resource_storage: &'a ResourceStorageMessageHandler,
	pub environment: Environment,
	pub node_graph: &'a NodeGraphExecutor,
	pub preferences: &'a PreferencesMessageHandler,
	pub viewport: &'a ViewportMessageHandler,
}

#[derive(Debug, Default, ExtractField)]
pub struct ToolMessageHandler {
	pub tool_state: ToolFsmState,
	pub transform_layer_handler: TransformLayerMessageHandler,
	pub guide_drag_handler: GuideDragMessageHandler,
	pub shape_editor: ShapeState,
	pub snap_session: SnapSession,
	pub pivot_gizmo: PivotGizmo,
	/// Whether the snapping session is being sent a tick on every animation frame, which it only asks for while the pointer rests on something it could wake.
	snapping_ticks: bool,
	pub tool_is_active: bool,
	/// What the active tool would edit in the selected layers, as last shown in the Layers panel.
	pub edit_target: EditTarget,
}

impl ToolMessageHandler {
	fn handle_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: ToolMessageContext) {
		let ToolMessageContext {
			resource_storage,
			environment,
			document_id,
			document,
			input,
			fonts,
			node_graph,
			preferences,
			viewport,
		} = context;
		let gives_way = self.transform_layer_handler.is_transforming() || self.guide_drag_handler.is_dragging();

		match message {
			// Messages
			ToolMessage::TransformLayer(message) => {
				let context = TransformLayerMessageContext {
					document,
					document_id,
					input,
					tool_data: &self.tool_state.tool_data,
					shape_editor: &mut self.shape_editor,
					snap_session: &mut self.snap_session,
					pivot_gizmo: &mut self.pivot_gizmo,
					viewport,
					awaits_change: node_graph.is_rendering_change(document_id),
				};
				self.transform_layer_handler.process_message(message, responses, context);

				self.keep_snapping_ticks_as_wanted(responses);
			}
			ToolMessage::GuideDrag(message) => {
				let active_tool = self.tool_state.tool_data.active_tool();
				let context = GuideDragMessageContext {
					document,
					document_id,
					input,
					viewport,
					tool_at_rest: self.tool_at_rest(),
					tool_grabs_guides: active_tool.grabs_guides(),
					tool_handle_under_pointer: active_tool.handle_under_pointer(),
					snap_session: &mut self.snap_session,
				};
				self.guide_drag_handler.process_message(message, responses, context);

				self.keep_snapping_ticks_as_wanted(responses);
			}

			ToolMessage::ActivateToolSelect => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Select }),
			ToolMessage::ActivateToolArtboard => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Artboard }),
			ToolMessage::ActivateToolNavigate => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Navigate }),
			ToolMessage::ActivateToolEyedropper => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Eyedropper }),
			ToolMessage::ActivateToolText => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Text }),
			ToolMessage::ActivateToolFill => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Fill }),
			ToolMessage::ActivateToolGradient => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Gradient }),

			ToolMessage::ActivateToolPath => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Path }),
			ToolMessage::ActivateToolPen => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Pen }),
			ToolMessage::ActivateToolFreehand => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Freehand }),
			ToolMessage::ActivateToolSpline => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Spline }),
			ToolMessage::ActivateToolShape => {
				if self.tool_state.tool_data.active_shape_type.is_some() {
					self.tool_state.tool_data.active_shape_type = None;
					self.tool_state.tool_data.active_tool_type = ToolType::Shape;

					// This doesn't count as a switch of tools, but it ends a transform begun by keys all the same
					if self.transform_layer_handler.is_transforming() {
						responses.add(TransformLayerMessage::CancelTransformOperation);
					}
				}
				responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Shape });
				// Sync current_shape with the dropdown selection (options.shape_type)
				responses.add(ShapeToolMessage::SyncShapeWithOptions);
				responses.add(ShapeToolMessage::HideShapeTypeWidget { hide: false })
			}
			ToolMessage::ActivateToolBrush => responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Brush }),
			ToolMessage::ActivateToolShapeLine | ToolMessage::ActivateToolShapeRectangle | ToolMessage::ActivateToolShapeEllipse => {
				let shape = match message {
					ToolMessage::ActivateToolShapeLine => Line,
					ToolMessage::ActivateToolShapeRectangle => Rectangle,
					ToolMessage::ActivateToolShapeEllipse => Ellipse,
					_ => unreachable!(),
				};

				// Which of these is active doesn't count as a switch of tools, but it ends a transform begun by keys all the same
				let active_shape_type = Some(shape.tool_type());
				if self.transform_layer_handler.is_transforming() && self.tool_state.tool_data.active_shape_type != active_shape_type {
					responses.add(TransformLayerMessage::CancelTransformOperation);
				}

				self.tool_state.tool_data.active_shape_type = active_shape_type;
				responses.add_front(ToolMessage::ActivateTool { tool_type: ToolType::Shape });
				responses.add(ShapeToolMessage::HideShapeTypeWidget { hide: true });
				responses.add(ShapeToolMessage::SetShape { shape });
			}
			ToolMessage::ActivateTool { tool_type } => {
				let tool_data = &mut self.tool_state.tool_data;
				let old_tool = tool_data.active_tool_type.get_tool();
				let tool_type = tool_type.get_tool();

				responses.add(ToolMessage::RefreshToolOptions);
				responses.add(ToolMessage::RefreshToolShelf);

				// Do nothing if switching to the same tool
				if self.tool_is_active && tool_type == old_tool {
					return;
				}

				// While the old tool is still the active one, a transform begun in it by keys is canceled, and an option still being changed is kept as it is
				if self.transform_layer_handler.is_transforming() || document.network_interface.has_widget_step() {
					responses.add(TransformLayerMessage::CancelTransformOperation);
					responses.add(DocumentMessage::EndWidgetTransaction);
					responses.add(ToolMessage::ActivateTool { tool_type });
					return;
				}

				if tool_type != ToolType::Shape {
					tool_data.active_shape_type = None;
				}

				self.tool_is_active = true;

				// Send the old and new tools a transition to their FSM Abort states
				let mut send_abort_to_tool = |tool_type: ToolType, update_hints_and_cursor: bool| {
					if let Some(tool) = tool_data.tools.get_mut(&tool_type) {
						let mut data = ToolActionMessageContext {
							resource_storage,
							environment,
							gives_way,
							document,
							document_id,
							global_tool_data: &self.tool_state.document_tool_data,
							input,
							shape_editor: &mut self.shape_editor,
							snap_session: &mut self.snap_session,
							pivot_gizmo: &mut self.pivot_gizmo,
							node_graph,
							preferences,
							viewport,
							fonts,
						};

						// Text being typed is kept rather than discarded
						if tool.uncommitted_text().is_some() {
							tool.process_message(ToolMessage::Text(TextToolMessage::FinishEditing), responses, &mut data);
						} else if let Some(tool_abort_message) = tool.event_to_message_map().tool_abort {
							tool.process_message(tool_abort_message, responses, &mut data);
						}

						if update_hints_and_cursor {
							tool.process_message(ToolMessage::UpdateHints, responses, &mut data);
							tool.process_message(ToolMessage::UpdateCursor, responses, &mut data);
						}
					}
				};

				// The old tool goes first so it can finish its edit before the new tool's abort, which also leaves the new tool's hints and cursor showing
				send_abort_to_tool(old_tool, false);
				send_abort_to_tool(tool_type, true);

				// Both have ended any drag of theirs, so a step still open is done, only with nothing rendered since, like while a font downloads
				if !document.graph_view_overlay_open {
					responses.add(DocumentMessage::EndTransaction);
				}

				// Tell the old tool it's being switched away from, which its abort alone can't signal
				if tool_type != old_tool
					&& let Some(tool) = tool_data.tools.get_mut(&old_tool)
					&& let Some(switched_message) = tool.event_to_message_map().switched_to_another_tool
				{
					let mut data = ToolActionMessageContext {
						resource_storage,
						environment,
						gives_way,
						document,
						document_id,
						global_tool_data: &self.tool_state.document_tool_data,
						input,
						shape_editor: &mut self.shape_editor,
						snap_session: &mut self.snap_session,
						pivot_gizmo: &mut self.pivot_gizmo,
						node_graph,
						preferences,
						viewport,
						fonts,
					};
					tool.process_message(switched_message, responses, &mut data);
				}

				// Nothing a tool was snapping, or had woken, carries over to the next tool
				self.snap_session.end_gesture();
				self.snap_session.sleep_all();

				// Unsubscribe old tool from the broadcaster
				tool_data.tools.get(&old_tool).unwrap().deactivate(responses);

				// Store the new active tool
				tool_data.active_tool_type = tool_type;

				// Subscribe new tool
				tool_data.tools.get(&tool_type).unwrap().activate(responses);

				// Re-add the artboard overlay provider when tools are reactivated
				responses.add(OverlaysMessage::AddProvider { provider: ARTBOARD_OVERLAY_PROVIDER });
				responses.add(OverlaysMessage::AddProvider { provider: SNAPPING_OVERLAY_PROVIDER });

				// `DeactivateTools` also stopped the transforms by keys following events
				follow_transforms(true, responses);

				// The new tool may pick up guides differently, so what a press would pick up is found again
				follow_guide_drag(true, responses);
				responses.add(GuideDragMessage::Refresh);

				// Send the SelectionChanged message to the active tool, this will ensure the selection is updated
				responses.add(EventMessage::SelectionChanged);

				// Update the working colors for the active tool
				responses.add(EventMessage::WorkingColorChanged);

				// Send tool options to the frontend
				responses.add(ToolMessage::RefreshToolOptions);
			}
			ToolMessage::DeactivateTools => {
				let tool_data = &mut self.tool_state.tool_data;
				tool_data.tools.get(&tool_data.active_tool_type).unwrap().deactivate(responses);
				self.release_snapping(responses);

				follow_transforms(false, responses);

				responses.add(OverlaysMessage::RemoveProvider { provider: ARTBOARD_OVERLAY_PROVIDER });
				responses.add(OverlaysMessage::RemoveProvider { provider: SNAPPING_OVERLAY_PROVIDER });
				responses.add(GuideDragMessage::Abort);
				follow_guide_drag(false, responses);

				HintData::clear_layout(responses);
				responses.add(FrontendMessage::UpdateMouseCursor { cursor: Default::default() });

				self.tool_is_active = false;
			}
			ToolMessage::InitTools => {
				follow_transforms(true, responses);

				self.tool_is_active = true;
				self.release_snapping(responses);

				let tool_data = &mut self.tool_state.tool_data;
				let document_data = &self.tool_state.document_tool_data;
				let active_tool = &tool_data.active_tool_type;

				// Subscribe tool to broadcast messages
				tool_data.tools.get(active_tool).unwrap().activate(responses);

				// Register initial properties
				tool_data.tools.get(active_tool).unwrap().refresh_options(responses);

				// Notify the frontend about the initial active tool
				tool_data.send_layout(responses, LayoutTarget::ToolShelf, preferences.brush_tool_enabled());

				// Notify the frontend about the initial working colors
				document_data.update_working_colors(responses);

				let mut data = ToolActionMessageContext {
					resource_storage,
					environment,
					gives_way,
					document,
					document_id,
					global_tool_data: &self.tool_state.document_tool_data,
					input,
					shape_editor: &mut self.shape_editor,
					snap_session: &mut self.snap_session,
					pivot_gizmo: &mut self.pivot_gizmo,
					node_graph,
					preferences,
					viewport,
					fonts,
				};

				// Set initial hints and cursor
				tool_data.active_tool_mut().process_message(ToolMessage::UpdateHints, responses, &mut data);
				tool_data.active_tool_mut().process_message(ToolMessage::UpdateCursor, responses, &mut data);

				responses.add(OverlaysMessage::AddProvider { provider: ARTBOARD_OVERLAY_PROVIDER });
				responses.add(OverlaysMessage::AddProvider { provider: SNAPPING_OVERLAY_PROVIDER });
				follow_guide_drag(true, responses);
			}
			ToolMessage::DrawSnappingOverlays { mut context } => self.snap_session.draw_overlays(document, &mut context),
			ToolMessage::SnappingTick => {
				if self.snap_session.tick(input.time) {
					responses.add(OverlaysMessage::Draw);
				}
				self.keep_snapping_ticks_as_wanted(responses);
			}
			ToolMessage::RefreshToolOptions => {
				let tool_data = &mut self.tool_state.tool_data;

				tool_data.tools.get(&tool_data.active_tool_type).unwrap().refresh_options(responses);
			}
			ToolMessage::RefreshToolShelf => {
				let tool_data = &mut self.tool_state.tool_data;
				tool_data.send_layout(responses, LayoutTarget::ToolShelf, preferences.brush_tool_enabled());
			}
			ToolMessage::OpenContextMenu => {
				if !self.tool_at_rest() {
					return;
				}

				let tool_data = &mut self.tool_state.tool_data;
				let Some(tool) = tool_data.tools.get_mut(&tool_data.active_tool_type) else { return };
				let mut data = ToolActionMessageContext {
					resource_storage,
					environment,
					gives_way,
					document,
					document_id,
					global_tool_data: &self.tool_state.document_tool_data,
					input,
					shape_editor: &mut self.shape_editor,
					snap_session: &mut self.snap_session,
					pivot_gizmo: &mut self.pivot_gizmo,
					node_graph,
					preferences,
					viewport,
					fonts,
				};

				let sections = tool.context_menu_sections(&mut data, responses);
				let layer_sections = tool.context_menu_layer_sections();

				// Waits for any selection the tool made for the right-click, so the layer sections reflect it
				responses.add(ToolMessage::ShowContextMenu { sections, layer_sections });
			}
			ToolMessage::ShowContextMenu { mut sections, layer_sections } => {
				let availability = MenuAvailability::from_document(document);
				match layer_sections {
					LayerSections::All => {
						sections.extend(selected_layers_sections(&availability));
						sections.push(select_all_section(&availability));
					}
					LayerSections::Clipboard => sections.push(clipboard_section(&availability)),
				}

				responses.add(ContextMenuMessage::Show {
					sections,
					search: None,
					on_close: None,
				});
			}
			ToolMessage::MovePivotWithLayers { offset } => self.pivot_gizmo.pivot.move_with_layers(offset),
			ToolMessage::ResetColors => {
				let document_data = &mut self.tool_state.document_tool_data;

				document_data.primary_color = Color::BLACK;
				document_data.secondary_color = Color::WHITE;

				document_data.update_working_colors(responses); // TODO: Make this an event
			}
			ToolMessage::SelectRandomPrimaryColor | ToolMessage::SelectRandomSecondaryColor => {
				// Select a random working color (RGBA) based on an UUID
				let document_data = &mut self.tool_state.document_tool_data;

				let random_number = generate_uuid();
				let r = (random_number >> 16) as u8;
				let g = (random_number >> 8) as u8;
				let b = random_number as u8;
				let random_color = Color::from(SRGBA8::new(r, g, b, 255));

				if matches!(message, ToolMessage::SelectRandomPrimaryColor) {
					document_data.primary_color = random_color;
				} else {
					document_data.secondary_color = random_color;
				}

				document_data.update_working_colors(responses); // TODO: Make this an event
			}
			ToolMessage::SelectWorkingColor { color, primary } => {
				let document_data = &mut self.tool_state.document_tool_data;

				if primary {
					document_data.primary_color = color;
				} else {
					document_data.secondary_color = color;
				}

				document_data.update_working_colors(responses); // TODO: Make this an event
			}
			ToolMessage::ToggleSelectVsPath => {
				// If we have the select tool active, toggle to the path tool and vice versa
				let tool_data = &mut self.tool_state.tool_data;
				let active_tool_type = tool_data.active_tool_type;
				if active_tool_type == ToolType::Select {
					responses.add(ToolMessage::ActivateTool { tool_type: ToolType::Path });
				} else {
					responses.add(ToolMessage::ActivateTool { tool_type: ToolType::Select });
				}
			}
			ToolMessage::SwapColors => {
				let document_data = &mut self.tool_state.document_tool_data;

				std::mem::swap(&mut document_data.primary_color, &mut document_data.secondary_color);

				document_data.update_working_colors(responses); // TODO: Make this an event
			}
			// The paint stays as it is partway through a drag, which has a step of history under way
			ToolMessage::SwapFillAndStroke if !input.mouse.mouse_keys.is_empty() => {}

			// Sub-messages
			tool_message => {
				let tool_type = match &tool_message {
					ToolMessage::UpdateCursor | ToolMessage::UpdateHints | ToolMessage::SwapFillAndStroke => self.tool_state.tool_data.active_tool_type,
					tool_message => tool_message_to_tool_type(tool_message),
				};
				// A released sample sets its color even if another tool became active before it was read back
				let released_sample = matches!(&tool_message, ToolMessage::Eyedropper(EyedropperToolMessage::PreviewImage { set_color_choice: Some(_), .. }));

				// Each selected layer swaps its own fill and stroke, before the tool swaps its swatches, except with the Fill tool,
				// which paints what's under the pointer rather than what's selected
				if matches!(tool_message, ToolMessage::SwapFillAndStroke) && tool_type != ToolType::Fill {
					graph_modification_utils::swap_fill_and_stroke_for_selected_layers(document, responses);
				}
				let tool_data = &mut self.tool_state.tool_data;

				if let Some(tool) = tool_data.tools.get_mut(&tool_type) {
					let graph_view_overlay_open = document.graph_view_overlay_open();

					if tool_type == tool_data.active_tool_type || released_sample {
						let mut data = ToolActionMessageContext {
							resource_storage,
							environment,
							gives_way,
							document,
							document_id,
							global_tool_data: &self.tool_state.document_tool_data,
							input,
							shape_editor: &mut self.shape_editor,
							snap_session: &mut self.snap_session,
							pivot_gizmo: &mut self.pivot_gizmo,
							node_graph,
							preferences,
							viewport,
							fonts,
						};
						if matches!(tool_message, ToolMessage::UpdateHints) {
							if graph_view_overlay_open {
								// When graph view is open, forward the hint update to the node graph handler
								responses.add(NodeGraphMessage::UpdateHints);
							} else if self.transform_layer_handler.is_transforming() {
								self.transform_layer_handler.hints(data.document, responses);
							} else if self.guide_drag_handler.is_dragging() {
								self.guide_drag_handler.hints(data.document, responses);
							} else {
								tool.process_message(ToolMessage::UpdateHints, responses, &mut data)
							}
						} else if let ToolMessage::UpdateCursor = tool_message
							&& let Some(cursor) = self.guide_drag_handler.cursor(data.document, viewport)
						{
							// A guide that's hovered or dragged shows its own cursor in place of the tool's
							responses.add(FrontendMessage::UpdateMouseCursor { cursor });
						} else {
							tool.process_message(tool_message, responses, &mut data);
						}
					}
				}

				self.keep_snapping_ticks_as_wanted(responses);
			}
		}
	}

	/// Whether the active tool and any transform are at rest, so a right-click opens the tool's context menu and a press may go to a guide or the rulers.
	fn tool_at_rest(&self) -> bool {
		self.tool_is_active && !self.transform_layer_handler.is_transforming() && self.tool_state.tool_data.active_tool().context_menu_available()
	}

	/// Updates the node the Layers panel outlines as edited by the active tool, which changes with the tool and its state.
	fn refresh_edit_target(&mut self, responses: &mut VecDeque<Message>) {
		// Tools are deactivated while the graph is open, so they edit nothing then
		let edit_target = if self.tool_is_active {
			self.tool_state.tool_data.active_tool().edit_target()
		} else {
			EditTarget::Nothing
		};

		if edit_target != self.edit_target {
			self.edit_target = edit_target;
			responses.add(NodeGraphMessage::UpdateLayerPanel);
		}
	}
}

#[message_handler_data]
impl MessageHandler<ToolMessage, ToolMessageContext<'_>> for ToolMessageHandler {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: ToolMessageContext) {
		// Any message may switch the tool or change its state, so the refresh follows every one, even those handled with an early return
		self.handle_message(message, responses, context);
		self.refresh_edit_target(responses);

		graph_modification_utils::batch_vector_edits(responses);
	}

	fn actions(&self) -> ActionList {
		// A guide drag takes every press and key it uses, so none of them reach the tool or its shortcuts partway through
		if self.guide_drag_handler.is_dragging() {
			return self.guide_drag_handler.actions();
		}

		let mut list = actions!(ToolMessageDiscriminant;
			ActivateToolSelect,
			ActivateToolArtboard,
			ActivateToolNavigate,
			ActivateToolEyedropper,
			ActivateToolFill,
			ActivateToolGradient,

			ActivateToolPath,
			ActivateToolPen,
			ActivateToolFreehand,
			ActivateToolSpline,
			ActivateToolShapeLine,
			ActivateToolShapeRectangle,
			ActivateToolShapeEllipse,
			ActivateToolShape,
			ActivateToolText,

			ToggleSelectVsPath,

			SelectRandomPrimaryColor,
			SelectRandomSecondaryColor,
			ResetColors,
			SwapColors,
		);
		// Left out during a G/R/S transform, where Shift can be held while X constrains it to an axis
		if !self.transform_layer_handler.is_transforming() {
			list.extend(actions!(ToolMessageDiscriminant; SwapFillAndStroke));
		}
		if self.tool_at_rest() {
			list.extend(actions!(ToolMessageDiscriminant; OpenContextMenu));
		}
		list.extend(self.tool_state.tool_data.active_tool().actions());
		list.extend(self.transform_layer_handler.actions());
		list.extend(self.guide_drag_handler.actions());

		list
	}
}

/// Starts or stops the transforms by keys following the selection, and ending for anything that ends a tool's drag.
fn follow_transforms(follow: bool, responses: &mut VecDeque<Message>) {
	let followed = [
		(EventMessage::SelectionChanged, TransformLayerMessage::SelectionChanged),
		(EventMessage::ToolAbort, TransformLayerMessage::CancelTransformOperation),
		(EventMessage::ToolFinishDrag, TransformLayerMessage::ApplyTransformOperation { final_transform: true }),
	];
	subscribe(followed.map(|(on, send)| (on, send.into())), follow, responses);
}

/// Starts or stops the guide drag following the pointer and keys, stopping for anything that aborts the tools, and drawing what it drags.
fn follow_guide_drag(follow: bool, responses: &mut VecDeque<Message>) {
	let followed = [(EventMessage::InputChanged, GuideDragMessage::Hover), (EventMessage::ToolAbort, GuideDragMessage::Abort)];
	subscribe(followed.map(|(on, send)| (on, send.into())), follow, responses);

	let provider = GUIDE_DRAG_OVERLAY_PROVIDER;
	if follow {
		responses.add(OverlaysMessage::AddProvider { provider });
	} else {
		responses.add(OverlaysMessage::RemoveProvider { provider });
	}
}

/// Has each message sent for its event from now on, or no longer.
fn subscribe(followed: impl IntoIterator<Item = (EventMessage, Message)>, follow: bool, responses: &mut VecDeque<Message>) {
	for (on, send) in followed {
		let send = Box::new(send);
		responses.add(match follow {
			true => BroadcastMessage::SubscribeEvent { on, send },
			false => BroadcastMessage::UnsubscribeEvent { on, send },
		});
	}
}

impl ToolMessageHandler {
	/// The icon of the active tool, or of the selected shape while the Shape tool is active.
	pub fn active_tool_icon(&self) -> String {
		let tool_data = &self.tool_state.tool_data;
		match tool_data.active_shape_type {
			Some(ToolType::Line) => Line.icon_name(),
			Some(ToolType::Rectangle) => Rectangle.icon_name(),
			Some(ToolType::Ellipse) => Ellipse.icon_name(),
			_ => tool_data.tools.get(&tool_data.active_tool_type).map(|tool| tool.icon_name()).unwrap_or_default(),
		}
	}

	/// Lets go of what the snapping session holds and has woken, so none of it carries over while the tools are off or into another document.
	fn release_snapping(&mut self, responses: &mut VecDeque<Message>) {
		self.snap_session.end_gesture();
		self.snap_session.sleep_all();
		self.keep_snapping_ticks_as_wanted(responses);
	}

	/// Starts or stops the ticks sent to the snapping session on each animation frame, to match whether it has any use for them.
	fn keep_snapping_ticks_as_wanted(&mut self, responses: &mut VecDeque<Message>) {
		let wanted = self.snap_session.wants_ticks();
		if wanted == self.snapping_ticks {
			return;
		}
		self.snapping_ticks = wanted;

		let (on, send) = (EventMessage::AnimationFrame, Box::new(ToolMessage::SnappingTick.into()));
		if wanted {
			responses.add(BroadcastMessage::SubscribeEvent { on, send });
		} else {
			responses.add(BroadcastMessage::UnsubscribeEvent { on, send });
		}
	}

	pub fn actions_with_preferences(&self, preferences: &PreferencesMessageHandler) -> ActionList {
		let mut list = self.actions();

		if preferences.brush_tool_enabled() && !self.guide_drag_handler.is_dragging() {
			list.extend(actions!(ToolMessageDiscriminant;
				ActivateToolBrush,
			));
		}

		list
	}
}

#[cfg(test)]
mod test_drawing_ahead_of_the_graph {
	use crate::messages::input_mapper::utility_types::pointer::{EditorPointerState, MouseKeys};
	use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
	use crate::test_utils::test_prelude::*;
	use glam::{DAffine2, DVec2};

	const DRAWING_TOOLS: [ToolType; 6] = [ToolType::Rectangle, ToolType::Ellipse, ToolType::Line, ToolType::Shape, ToolType::Spline, ToolType::Freehand];

	/// The inputs that draw something with the tool.
	fn gesture(tool: ToolType) -> Vec<InputPreprocessorMessage> {
		let modifier_keys = ModifierKeys::empty();
		let pointer = |editor_position: DVec2, mouse_keys: MouseKeys| EditorPointerState {
			editor_position,
			mouse_keys,
			..Default::default()
		};
		let pointer_move = |position, mouse_keys| InputPreprocessorMessage::PointerMove {
			editor_mouse_state: pointer(position, mouse_keys),
			modifier_keys,
			earlier: Vec::new(),
		};
		let press = |position| InputPreprocessorMessage::PointerDown {
			editor_mouse_state: pointer(position, MouseKeys::LEFT),
			modifier_keys,
		};
		let release = |position| InputPreprocessorMessage::PointerUp {
			editor_mouse_state: pointer(position, MouseKeys::empty()),
			modifier_keys,
		};

		// The Spline tool places a point with each click, and the others draw with one drag
		let [start, middle, end] = [DVec2::new(120., 110.), DVec2::new(170., 180.), DVec2::new(260., 190.)];
		if tool == ToolType::Spline {
			let clicks = [start, middle, end].into_iter();
			let clicks = clicks.flat_map(|position| [pointer_move(position, MouseKeys::empty()), press(position), release(position)]);
			let confirm = InputPreprocessorMessage::KeyDown {
				key: Key::Enter,
				modifier_keys,
				key_repeat: false,
				time: None,
			};
			clicks.chain([confirm]).collect()
		} else {
			let hover = pointer_move(start, MouseKeys::empty());
			vec![hover, press(start), pointer_move(middle, MouseKeys::LEFT), pointer_move(end, MouseKeys::LEFT), release(end)]
		}
	}

	/// Evaluates the graph and returns the anchors of what was drawn, in the document.
	async fn drawn_anchors(editor: &mut EditorTestUtils, tool: ToolType) -> Vec<DVec2> {
		editor.eval_graph_until_finished().await.expect("The graph should evaluate");

		let document = editor.active_document();
		assert!(document.metadata().placed_layers.is_empty(), "{tool:?} left its layer's transform unread from the render");
		let mut drawn = document
			.metadata()
			.all_layers()
			.filter(|layer| !document.network_interface.is_artboard(&layer.to_node(), &[]))
			.filter_map(|layer| {
				let to_document = document.metadata().transform_to_document_if_feeds(layer, &document.network_interface);
				let vector = document.network_interface.compute_modified_vector(layer)?;
				Some(vector.anchor_positions().into_iter().map(|anchor| to_document.transform_point2(anchor)).collect::<Vec<_>>())
			});
		let anchors = drawn.next().unwrap_or_default();
		assert!(anchors.len() > 1, "{tool:?} should have drawn a path, not {anchors:?}");
		anchors
	}

	/// Draws something with the tool, evaluating the graph after each input if `settled`, or else leaving it for later.
	async fn draw(tool: ToolType, zoom_factor: f64, artboard_transform: Option<DAffine2>, settled: bool) -> EditorTestUtils {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		if let Some(transform) = artboard_transform {
			editor.drag_tool(ToolType::Artboard, 60., 40., 500., 500., ModifierKeys::empty()).await;
			let layer = editor.active_document().metadata().all_layers().next().unwrap();
			let transform_in = TransformIn::Local;
			let skip_rerender = false;
			editor
				.handle_message(GraphOperationMessage::TransformSet {
					layer,
					transform,
					transform_in,
					skip_rerender,
				})
				.await;
		}

		editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor }).await;
		editor.select_tool(tool).await;

		for input in gesture(tool) {
			if settled {
				editor.input(input).await;
			} else {
				editor.dispatch(Message::InputPreprocessor(input));
			}
		}
		editor
	}

	fn assert_same_anchors(tool: ToolType, settled: Vec<DVec2>, hurried: Vec<DVec2>) {
		let matches = settled.len() == hurried.len() && settled.iter().zip(&hurried).all(|(a, b)| a.abs_diff_eq(*b, 1e-6));
		assert!(matches, "{tool:?} settled at {settled:?} but hurried at {hurried:?}");
	}

	async fn assert_hurried_matches_settled(zoom_factor: f64, artboard_transform: Option<DAffine2>) {
		for tool in DRAWING_TOOLS {
			let settled = drawn_anchors(&mut draw(tool, zoom_factor, artboard_transform, true).await, tool).await;
			let hurried = drawn_anchors(&mut draw(tool, zoom_factor, artboard_transform, false).await, tool).await;
			assert_same_anchors(tool, settled, hurried);
		}
	}

	#[tokio::test]
	async fn two_paths_drawn_in_an_artboard_before_any_is_evaluated_both_land_where_the_pointer_went() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let modifier_keys = ModifierKeys::empty();
		let pointer = |position: (f64, f64), mouse_keys: MouseKeys| EditorPointerState {
			editor_position: position.into(),
			mouse_keys,
			..Default::default()
		};
		let drags = [
			(ToolType::Artboard, (60., 40.), (500., 400.)),
			(ToolType::Freehand, (100., 100.), (150., 180.)),
			(ToolType::Freehand, (300., 120.), (380., 260.)),
		];
		for (tool_type, start, end) in drags {
			editor.dispatch(ToolMessage::ActivateTool { tool_type });
			editor.dispatch(InputPreprocessorMessage::PointerDown {
				editor_mouse_state: pointer(start, MouseKeys::LEFT),
				modifier_keys,
			});
			editor.dispatch(InputPreprocessorMessage::PointerMove {
				editor_mouse_state: pointer(end, MouseKeys::LEFT),
				modifier_keys,
				earlier: Vec::new(),
			});
			editor.dispatch(InputPreprocessorMessage::PointerUp {
				editor_mouse_state: pointer(end, MouseKeys::empty()),
				modifier_keys,
			});
		}
		editor.eval_graph_until_finished().await.expect("The graph should evaluate");

		let metadata = editor.active_document().metadata();
		let bounds: Vec<_> = metadata.all_layers().filter_map(|layer| metadata.bounding_box_viewport(layer)).collect();
		for (_, start, end) in drags {
			let expected = [DVec2::from(start), DVec2::from(end)];
			let is_there = bounds.iter().any(|bounds| bounds.iter().zip(&expected).all(|(a, b)| a.abs_diff_eq(*b, 1e-6)));
			assert!(is_there, "nothing is at {expected:?} among {bounds:?}");
		}
	}

	#[tokio::test]
	async fn what_is_drawn_stays_put_as_the_view_moves_during_its_first_render() {
		for tool in DRAWING_TOOLS {
			let settled = drawn_anchors(&mut draw(tool, 1., None, true).await, tool).await;

			let mut editor = draw(tool, 1., None, false).await;
			editor.render_without_applying().await;
			editor.dispatch(NavigationMessage::CanvasPan { delta: DVec2::new(40., -25.) });
			editor.dispatch(NavigationMessage::CanvasZoomSet { zoom_factor: 2. });
			assert_same_anchors(tool, settled, drawn_anchors(&mut editor, tool).await);
		}
	}

	#[tokio::test]
	async fn a_drag_with_any_tool_ends_with_its_step_of_history() {
		for tool in [ToolType::Select, ToolType::Artboard, ToolType::Text, ToolType::Gradient, ToolType::Brush] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			editor.draw_rect(100., 100., 300., 300.).await;
			editor.select_tool(tool).await;
			editor.move_mouse(150., 150., ModifierKeys::empty(), MouseKeys::empty()).await;
			editor.left_mousedown(150., 150., ModifierKeys::empty()).await;
			for x in [170., 200.] {
				editor.move_mouse(x, 180., ModifierKeys::empty(), MouseKeys::LEFT).await;
			}

			// The text box is only a preview until it's let go of
			let has_step = editor.active_document().network_interface.has_gesture_step();
			assert_eq!(has_step, tool != ToolType::Text, "{tool:?}");

			// A command begins a step of its own, after which the pointer changes nothing
			editor.handle_message(DocumentMessage::AddTransaction).await;
			let network = |editor: &EditorTestUtils| editor.active_document().network_interface.document_network().clone();
			let before = network(&editor);
			editor.move_mouse(260., 240., ModifierKeys::empty(), MouseKeys::LEFT).await;
			if has_step {
				editor.left_mouseup(260., 240., ModifierKeys::empty()).await;
			}
			assert!(network(&editor) == before, "{tool:?}");
			assert!(!editor.active_document().network_interface.has_gesture_step(), "{tool:?}");
		}
	}

	#[tokio::test]
	async fn an_edit_undone_before_the_first_render_stays_undone() {
		let tool = ToolType::Rectangle;
		let settled = drawn_anchors(&mut draw(tool, 1., None, true).await, tool).await;

		let mut editor = draw(tool, 1., None, false).await;
		let placed_at = |editor: &EditorTestUtils| {
			let placed: Vec<_> = editor.active_document().metadata().placed_layers.values().map(|placed| placed.to_document.translation).collect();
			placed[0]
		};
		let drawn_at = placed_at(&editor);
		editor.dispatch(DocumentMessage::NudgeSelectedLayers {
			delta_x: 10.,
			delta_y: 0.,
			resize: Key::Alt,
			resize_opposite: Key::Control,
		});
		assert!(placed_at(&editor).abs_diff_eq(drawn_at + DVec2::new(10., 0.), 1e-6), "the nudge should have moved the rectangle");
		editor.dispatch(DocumentMessage::Undo);
		assert_same_anchors(tool, settled, drawn_anchors(&mut editor, tool).await);
	}

	#[tokio::test]
	async fn what_is_drawn_before_the_graph_keeps_up_lands_where_the_pointer_went() {
		assert_hurried_matches_settled(1., None).await;
	}

	#[tokio::test]
	async fn what_is_drawn_in_a_zoomed_view_before_the_graph_keeps_up_lands_where_the_pointer_went() {
		assert_hurried_matches_settled(2.5, Some(DAffine2::IDENTITY)).await;
	}

	#[tokio::test]
	async fn what_is_drawn_in_a_transformed_artboard_before_the_graph_keeps_up_lands_where_the_pointer_went() {
		let transform = DAffine2::from_scale_angle_translation(DVec2::new(1.5, 0.8), 0.3, DVec2::new(10., -5.));
		assert_hurried_matches_settled(1., Some(transform)).await;
	}
}
