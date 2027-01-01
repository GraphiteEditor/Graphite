use super::tool_prelude::*;

#[derive(Default, ExtractField)]
pub struct NavigateTool {
	fsm_state: NavigateToolFsmState,
	tool_data: NavigateToolData,
}

#[impl_message(Message, ToolMessage, Navigate)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Eq, Clone, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum NavigateToolMessage {
	// Standard messages
	Abort,

	// Tool-specific messages
	PointerUp { zoom_in: bool },
	PointerMove { snap: Key },
	TiltCanvasBegin,
	ZoomCanvasBegin,
	End,
}

impl ToolMetadata for NavigateTool {
	fn icon_name(&self) -> String {
		"GeneralNavigateTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Navigate Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Moves the view. Click to zoom in at a point, drag to zoom continuously, and hold a modifier to pan or tilt the view.".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Navigate
	}
}

impl ToolEditTarget for NavigateTool {
	fn edit_target(&self) -> EditTarget {
		EditTarget::Nothing
	}
}

impl ToolGuideGrabbing for NavigateTool {}

impl ToolContextMenu for NavigateTool {
	fn context_menu_available(&self) -> bool {
		matches!(self.fsm_state, NavigateToolFsmState::Ready { .. })
	}
}

impl LayoutHolder for NavigateTool {
	fn layout(&self) -> Layout {
		Layout::default()
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for NavigateTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		self.fsm_state.process_event(message, &mut self.tool_data, context, &(), responses, true);
	}

	fn actions(&self) -> ActionList {
		match self.fsm_state {
			NavigateToolFsmState::Ready { .. } => actions!(NavigateToolMessageDiscriminant;
				TiltCanvasBegin,
				ZoomCanvasBegin,
				PointerMove,
			),
			NavigateToolFsmState::Tilting | NavigateToolFsmState::Zooming => actions!(NavigateToolMessageDiscriminant;
				PointerMove,
			),
			NavigateToolFsmState::ZoomOrClickZooming { .. } => actions!(NavigateToolMessageDiscriminant;
				PointerUp,
				PointerMove,
			),
		}
	}
}

impl ToolTransition for NavigateTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			tool_abort: Some(NavigateToolMessage::Abort.into()),
			..Default::default()
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavigateToolFsmState {
	Ready {
		/// Whether Shift is held, which makes a click zoom out.
		zooms_out: bool,
	},
	Tilting,
	ZoomOrClickZooming {
		zooms_out: bool,
	},
	Zooming,
}

impl Default for NavigateToolFsmState {
	fn default() -> Self {
		Self::Ready { zooms_out: false }
	}
}

#[derive(Clone, Debug, Default)]
struct NavigateToolData {
	drag_start: Option<DVec2>,
}

impl Fsm for NavigateToolFsmState {
	type ToolData = NavigateToolData;
	type ToolOptions = ();

	fn transition(
		self,
		message: ToolMessage,
		tool_data: &mut Self::ToolData,
		ToolActionMessageContext { input, .. }: &mut ToolActionMessageContext,
		_tool_options: &Self::ToolOptions,
		responses: &mut VecDeque<Message>,
	) -> Self {
		let ToolMessage::Navigate(navigate) = message else { return self };
		let ready = NavigateToolFsmState::Ready {
			zooms_out: input.keyboard.key(Key::Shift),
		};

		match navigate {
			NavigateToolMessage::PointerUp { zoom_in } => {
				if matches!(self, NavigateToolFsmState::ZoomOrClickZooming { .. }) {
					// Mouse has not moved from pointerdown to pointerup
					if tool_data.drag_start == Some(input.mouse.position) {
						responses.add_front(if zoom_in {
							NavigationMessage::CanvasZoomIncrease { center_on_mouse: true }
						} else {
							NavigationMessage::CanvasZoomDecrease { center_on_mouse: true }
						});
					}
				} else {
					responses.add_front(NavigationMessage::EndCanvasPTZ { abort_transform: false });
				}

				tool_data.drag_start = None;
				ready
			}
			NavigateToolMessage::PointerMove { snap } => match self {
				NavigateToolFsmState::Ready { .. } => ready,
				// Sent for Shift being pressed or released too, which leaves it a click
				NavigateToolFsmState::ZoomOrClickZooming { .. } if tool_data.drag_start == Some(input.mouse.position) => NavigateToolFsmState::ZoomOrClickZooming {
					zooms_out: input.keyboard.key(Key::Shift),
				},
				NavigateToolFsmState::ZoomOrClickZooming { .. } => {
					responses.add_front(NavigationMessage::BeginCanvasZoom { artwork_behind_graph: false });
					NavigateToolFsmState::Zooming
				}
				NavigateToolFsmState::Tilting | NavigateToolFsmState::Zooming => {
					responses.add_front(NavigationMessage::PointerMove { snap });
					self
				}
			},
			NavigateToolMessage::TiltCanvasBegin => {
				responses.add_front(NavigationMessage::BeginCanvasTilt { was_dispatched_from_menu: false });
				NavigateToolFsmState::Tilting
			}
			NavigateToolMessage::ZoomCanvasBegin => {
				// Wait to decide between zooming and click zooming based on whether the next event is a PointerMove or PointerUp
				tool_data.drag_start = Some(input.mouse.position);
				NavigateToolFsmState::ZoomOrClickZooming {
					zooms_out: input.keyboard.key(Key::Shift),
				}
			}
			NavigateToolMessage::End => {
				tool_data.drag_start = None;
				ready
			}
			NavigateToolMessage::Abort => {
				responses.add_front(NavigationMessage::EndCanvasPTZ { abort_transform: false });
				tool_data.drag_start = None;
				ready
			}
		}
	}

	fn update_hints(&self, _document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let hint_data = match self {
			NavigateToolFsmState::Ready { .. } | NavigateToolFsmState::ZoomOrClickZooming { .. } => HintData(vec![
				HintGroup(vec![
					HintInfo::mouse(MouseMotion::MmbDrag, ""),
					HintInfo::keys_and_mouse([Key::Space], MouseMotion::LmbDrag, "Pan").prepend_slash(),
				]),
				HintGroup(vec![HintInfo::keys_and_mouse([Key::Alt], MouseMotion::LmbDrag, "Tilt")]),
				HintGroup(vec![HintInfo::mouse(MouseMotion::LmbDrag, "Zoom"), HintInfo::keys([Key::Shift], "Increments").prepend_plus()]),
				HintGroup(vec![HintInfo::mouse(MouseMotion::Lmb, "Zoom In"), HintInfo::keys([Key::Shift], "Zoom Out").prepend_plus()]),
			]),
			NavigateToolFsmState::Tilting => HintData(vec![
				HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
				HintGroup(vec![HintInfo::keys([Key::Shift], "15° Increments")]),
			]),
			NavigateToolFsmState::Zooming => HintData(vec![
				HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
				HintGroup(vec![HintInfo::keys([Key::Shift], "Increments")]),
			]),
		};

		hint_data.send_layout(responses);
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		let cursor = match *self {
			NavigateToolFsmState::Ready { zooms_out: true } | NavigateToolFsmState::ZoomOrClickZooming { zooms_out: true } => MouseCursorIcon::ZoomOut,
			NavigateToolFsmState::Ready { .. } | NavigateToolFsmState::ZoomOrClickZooming { .. } | NavigateToolFsmState::Zooming => MouseCursorIcon::ZoomIn,
			NavigateToolFsmState::Tilting => MouseCursorIcon::Default,
		};

		responses.add(FrontendMessage::UpdateMouseCursor { cursor });
	}
}

#[cfg(test)]
mod test_navigate_tool {
	use crate::messages::frontend::utility_types::MouseCursorIcon;
	use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
	pub use crate::test_utils::test_prelude::*;

	/// The last cursor shown because of the message, if it changed.
	fn cursor_after(editor: &mut EditorTestUtils, message: InputPreprocessorMessage) -> Option<MouseCursorIcon> {
		editor.dispatch(message).into_iter().rev().find_map(|message| match message {
			FrontendMessage::UpdateMouseCursor { cursor } => Some(cursor),
			_ => None,
		})
	}

	fn shift(down: bool) -> InputPreprocessorMessage {
		let (key, key_repeat, time) = (Key::Shift, false, None);
		if down {
			let modifier_keys = ModifierKeys::SHIFT;
			InputPreprocessorMessage::KeyDown { key, modifier_keys, key_repeat, time }
		} else {
			let modifier_keys = ModifierKeys::empty();
			InputPreprocessorMessage::KeyUp { key, modifier_keys, key_repeat, time }
		}
	}

	fn pointer(y: f64, mouse_keys: MouseKeys) -> EditorPointerState {
		EditorPointerState {
			editor_position: DVec2::new(200., y),
			mouse_keys,
			..Default::default()
		}
	}

	async fn navigating() -> EditorTestUtils {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		editor.select_tool(ToolType::Navigate).await;
		editor.move_mouse(200., 200., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor
	}

	#[tokio::test]
	async fn the_cursor_tells_which_way_a_click_zooms_as_shift_is_held() {
		let mut editor = navigating().await;
		let zoom = |editor: &EditorTestUtils| editor.active_document().document_ptz.zoom();
		let before = zoom(&editor);

		assert_eq!(cursor_after(&mut editor, shift(true)), Some(MouseCursorIcon::ZoomOut));
		assert_eq!(cursor_after(&mut editor, shift(false)), Some(MouseCursorIcon::ZoomIn));

		// Pressing Shift during a click makes it zoom out, rather than starting a drag
		editor.mousedown(pointer(200., MouseKeys::LEFT), ModifierKeys::empty()).await;
		assert_eq!(cursor_after(&mut editor, shift(true)), Some(MouseCursorIcon::ZoomOut));
		editor.mouseup(pointer(200., MouseKeys::empty()), ModifierKeys::SHIFT).await;
		assert!(zoom(&editor) < before);
	}

	#[tokio::test]
	async fn the_cursor_tells_which_way_a_drag_has_zoomed() {
		let mut editor = navigating().await;
		editor.mousedown(pointer(200., MouseKeys::LEFT), ModifierKeys::empty()).await;
		let mut drag_to = |y| {
			let message = InputPreprocessorMessage::PointerMove {
				editor_mouse_state: pointer(y, MouseKeys::LEFT),
				modifier_keys: ModifierKeys::empty(),
				earlier: Vec::new(),
			};
			cursor_after(&mut editor, message)
		};

		drag_to(199.);
		assert_eq!(drag_to(190.), None, "still zooming in");
		assert_eq!(drag_to(260.), Some(MouseCursorIcon::ZoomOut));
		assert_eq!(drag_to(270.), None, "still zooming out");
		assert_eq!(drag_to(150.), Some(MouseCursorIcon::ZoomIn));
	}
}
