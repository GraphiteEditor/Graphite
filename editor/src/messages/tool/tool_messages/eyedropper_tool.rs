use super::tool_prelude::*;
use crate::messages::frontend::utility_types::EyedropperPreviewImage;
use crate::messages::tool::utility_types::DocumentToolData;
use crate::messages::viewport::ToPhysical;
use crate::node_graph_executor::ArtworkSample;
use glam::UVec2;
use graphene_std::Color;
use graphene_std::color::SRGBA8;

#[derive(Default, ExtractField)]
pub struct EyedropperTool {
	fsm_state: EyedropperToolFsmState,
	data: EyedropperToolData,
}

#[impl_message(Message, ToolMessage, Eyedropper)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Eq, Clone, Debug, Hash, serde::Serialize, serde::Deserialize)]
pub enum EyedropperToolMessage {
	// Standard messages
	Abort,

	// Tool-specific messages
	SamplePrimaryColorBegin,
	SamplePrimaryColorEnd,
	PointerMove,
	SampleSecondaryColorBegin,
	SampleSecondaryColorEnd,
	/// Previews again what the pointer is over, after something other than the pointer changed.
	Refresh,

	PreviewImage {
		data: Vec<u8>,
		width: u32,
		height: u32,
		color: Option<SRGBA8>,
		set_color_choice: Option<EyedropperTarget>,
	},
}

impl ToolMetadata for EyedropperTool {
	fn icon_name(&self) -> String {
		"GeneralEyedropperTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Eyedropper Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Samples a color from anything shown in the viewport into the primary or secondary working color.".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Eyedropper
	}
}

impl ToolEditTarget for EyedropperTool {
	fn edit_target(&self) -> EditTarget {
		EditTarget::Nothing
	}
}

impl ToolGuideGrabbing for EyedropperTool {}

impl ToolContextMenu for EyedropperTool {
	fn context_menu_available(&self) -> bool {
		matches!(self.fsm_state, EyedropperToolFsmState::Ready)
	}
}

impl LayoutHolder for EyedropperTool {
	fn layout(&self) -> Layout {
		Layout::default()
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for EyedropperTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		if let ToolMessage::Eyedropper(EyedropperToolMessage::PreviewImage {
			data,
			width,
			height,
			color,
			set_color_choice,
		}) = message
		{
			if let Some(choice) = set_color_choice {
				if let Some(color) = color {
					let primary = choice == EyedropperTarget::Primary;
					responses.add(ToolMessage::SelectWorkingColor { color: color.into(), primary });
				}
				return;
			}

			// A preview can arrive after the sampling it was for has ended
			if self.data.preview {
				let image = EyedropperPreviewImage { data: data.into(), width, height };
				let pointer = self.data.pointer_in_viewport(context.viewport);
				let DocumentToolData { primary_color, secondary_color, .. } = *context.global_tool_data;
				show_cursor_preview(responses, image, color, pointer, [primary_color, secondary_color]);
			}
			return;
		}

		self.fsm_state.process_event(message, &mut self.data, context, &(), responses, true);
	}

	advertise_actions!(EyedropperToolMessageDiscriminant;
		SamplePrimaryColorBegin,
		SamplePrimaryColorEnd,
		SampleSecondaryColorBegin,
		SampleSecondaryColorEnd,
		PointerMove,
		Abort,
	);
}

impl ToolTransition for EyedropperTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			tool_abort: Some(EyedropperToolMessage::Abort.into()),
			canvas_transformed: Some(EyedropperToolMessage::Refresh.into()),
			working_color_changed: Some(EyedropperToolMessage::Refresh.into()),
			..Default::default()
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum EyedropperToolFsmState {
	#[default]
	Ready,
	SamplingPrimary,
	SamplingSecondary,
}

impl EyedropperToolFsmState {
	fn target(self) -> EyedropperTarget {
		match self {
			Self::Ready | Self::SamplingPrimary => EyedropperTarget::Primary,
			Self::SamplingSecondary => EyedropperTarget::Secondary,
		}
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
/// Where a color sampled from the viewport goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum EyedropperTarget {
	/// The primary working color, from the Eyedropper tool.
	#[default]
	Primary,
	/// The secondary working color, from the Eyedropper tool.
	Secondary,
	/// The open color picker, from its own eyedropper.
	ColorPicker,
}

/// The magnified preview that follows the pointer, for the Eyedropper tool and the color picker's eyedropper.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct EyedropperToolData {
	preview: bool,
	/// Where the pointer last was in the window, where it stays as the viewport's bounds change, like when the rulers are toggled.
	pointer_in_window: DVec2,
}

impl EyedropperToolData {
	pub(crate) fn follow_pointer(&mut self, input: &InputPreprocessorMessageHandler, viewport: &ViewportMessageHandler) {
		self.pointer_in_window = input.mouse.position + viewport.offset().into_dvec2();
	}

	pub(crate) fn pointer_in_viewport(&self, viewport: &ViewportMessageHandler) -> DVec2 {
		self.pointer_in_window - viewport.offset().into_dvec2()
	}

	fn pointer_over_viewport(&self, viewport: &ViewportMessageHandler) -> bool {
		viewport.is_in_bounds(viewport.logical(self.pointer_in_window))
	}

	pub(crate) fn is_previewing(&self) -> bool {
		self.preview
	}

	/// Previews what the pointer is over, or nothing when that's outside the viewport.
	pub(crate) fn update_preview(&mut self, responses: &mut VecDeque<Message>, viewport: &ViewportMessageHandler, target: EyedropperTarget) {
		if self.pointer_over_viewport(viewport) {
			request_cursor_preview(responses, self, viewport, target);
		} else {
			disable_cursor_preview(responses, self);
		}
	}

	/// Asks for the color under the pointer to be set, if the pointer is over the viewport.
	pub(crate) fn pick(&self, responses: &mut VecDeque<Message>, viewport: &ViewportMessageHandler, target: EyedropperTarget) {
		if self.pointer_over_viewport(viewport) {
			let sample = ArtworkSample {
				pixel: pixel_under_pointer(self.pointer_in_viewport(viewport), viewport),
				target,
				pick: true,
			};
			responses.add(PortfolioMessage::SampleArtwork { sample: Some(sample) });
		}
	}
}

impl Fsm for EyedropperToolFsmState {
	type ToolData = EyedropperToolData;
	type ToolOptions = ();

	fn transition(self, event: ToolMessage, tool_data: &mut Self::ToolData, tool_action_data: &mut ToolActionMessageContext, _tool_options: &(), responses: &mut VecDeque<Message>) -> Self {
		let ToolActionMessageContext { input, viewport, .. } = tool_action_data;

		let ToolMessage::Eyedropper(event) = event else { return self };
		match (self, event) {
			// Ready -> Sampling
			(EyedropperToolFsmState::Ready, mouse_down) if matches!(mouse_down, EyedropperToolMessage::SamplePrimaryColorBegin | EyedropperToolMessage::SampleSecondaryColorBegin) => {
				tool_data.follow_pointer(input, viewport);
				let sampling = if mouse_down == EyedropperToolMessage::SamplePrimaryColorBegin {
					EyedropperToolFsmState::SamplingPrimary
				} else {
					EyedropperToolFsmState::SamplingSecondary
				};
				request_cursor_preview(responses, tool_data, viewport, sampling.target());

				sampling
			}
			// Sampling -> Sampling
			(EyedropperToolFsmState::SamplingPrimary | EyedropperToolFsmState::SamplingSecondary, change @ (EyedropperToolMessage::PointerMove | EyedropperToolMessage::Refresh)) => {
				if change == EyedropperToolMessage::PointerMove {
					tool_data.follow_pointer(input, viewport);
				}

				tool_data.update_preview(responses, viewport, self.target());

				self
			}
			// Sampling -> Ready, into the color the press chose even if Shift has changed since, and only when released over the viewport
			(EyedropperToolFsmState::SamplingPrimary | EyedropperToolFsmState::SamplingSecondary, EyedropperToolMessage::SamplePrimaryColorEnd | EyedropperToolMessage::SampleSecondaryColorEnd) => {
				tool_data.follow_pointer(input, viewport);
				tool_data.pick(responses, viewport, self.target());
				disable_cursor_preview(responses, tool_data);

				EyedropperToolFsmState::Ready
			}
			// Any -> Ready
			(_, EyedropperToolMessage::Abort) => {
				disable_cursor_preview(responses, tool_data);

				EyedropperToolFsmState::Ready
			}
			// Ready -> Ready
			_ => self,
		}
	}

	fn update_hints(&self, _document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		let hint_data = match self {
			EyedropperToolFsmState::Ready => HintData(vec![HintGroup(vec![
				HintInfo::mouse(MouseMotion::Lmb, "Sample to Primary"),
				HintInfo::keys_and_mouse([Key::Shift], MouseMotion::Lmb, "Sample to Secondary"),
			])]),
			EyedropperToolFsmState::SamplingPrimary | EyedropperToolFsmState::SamplingSecondary => {
				HintData(vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])])
			}
		};

		hint_data.send_layout(responses);
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		let cursor = match *self {
			EyedropperToolFsmState::Ready => MouseCursorIcon::Eyedropper { samples: Vec::new() },
			EyedropperToolFsmState::SamplingPrimary | EyedropperToolFsmState::SamplingSecondary => MouseCursorIcon::None,
		};

		responses.add(FrontendMessage::UpdateMouseCursor { cursor });
	}
}

pub(crate) fn disable_cursor_preview(responses: &mut VecDeque<Message>, tool_data: &mut EyedropperToolData) {
	tool_data.preview = false;
	responses.add(PortfolioMessage::SampleArtwork { sample: None });
	hide_magnifier(responses);
}

pub(crate) fn hide_magnifier(responses: &mut VecDeque<Message>) {
	responses.add(FrontendMessage::UpdateEyedropperSamplingState {
		image: None,
		mouse_position: None,
		primary_color: "".into(),
		secondary_color: "".into(),
		color_choice: "".into(),
	});
}

fn request_cursor_preview(responses: &mut VecDeque<Message>, tool_data: &mut EyedropperToolData, viewport: &ViewportMessageHandler, target: EyedropperTarget) {
	tool_data.preview = true;

	// The artwork's pixels around the pointer return as `EyedropperToolMessage::PreviewImage`, or `ColorPickerMessage::EyedropperSample` for the color picker
	let sample = ArtworkSample {
		pixel: pixel_under_pointer(tool_data.pointer_in_viewport(viewport), viewport),
		target,
		pick: false,
	};
	responses.add(PortfolioMessage::SampleArtwork { sample: Some(sample) });
}

/// The physical pixel under a `position` in the viewport, the far edges of which count as its last pixels.
fn pixel_under_pointer(position: DVec2, viewport: &ViewportMessageHandler) -> UVec2 {
	let last_pixel = (viewport.size().to_physical().into_dvec2().round() - 1.).max(DVec2::ZERO);

	// Pointer positions are rounded in logical pixels, which can put one at a pixel's start a sliver before it
	const ROUNDING: f64 = 1e-3;
	(position * viewport.scale() + ROUNDING).floor().clamp(DVec2::ZERO, last_pixel).as_uvec2()
}

/// Shows the sampled `color` within a ring of two others, the first along its top and the second along its bottom.
pub(crate) fn show_cursor_preview(responses: &mut VecDeque<Message>, image: EyedropperPreviewImage, color: Option<SRGBA8>, pointer: DVec2, ring_colors: [Color; 2]) {
	let [primary_color, secondary_color] = ring_colors.map(|color| SRGBA8::from(color).to_css_hex());
	responses.add(FrontendMessage::UpdateEyedropperSamplingState {
		image: Some(image),
		mouse_position: Some(pointer.into()),
		primary_color,
		secondary_color,
		color_choice: color.unwrap_or(SRGBA8::TRANSPARENT).to_css_hex(),
	});
}

#[cfg(test)]
mod test_eyedropper {
	use super::pixel_under_pointer;
	use crate::messages::frontend::utility_types::{EyedropperPreviewImage, MouseCursorIcon};
	use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
	use crate::messages::layout::utility_types::widgets::input_widgets::GradientSample;
	use crate::test_utils::QueuedSpawner;
	pub use crate::test_utils::test_prelude::*;
	use document_container::store::MemoryStore;
	use graph_craft::document::NodeId;
	use graphene_std::color::SRGBA8;
	use graphene_std::vector::style::{FillChoice, RenderMode};
	use std::sync::Arc;
	use std::time::{Duration, Instant};

	const BLUE: [u8; 4] = [0, 0, 255, 255];
	const TRANSPARENT: [u8; 4] = [0; 4];

	/// Whether the color is one of the checkerboard's, which shows wherever there's no artwork.
	fn is_checkerboard(color: [u8; 4]) -> bool {
		[[255; 4], [204, 204, 204, 255]].contains(&color)
	}

	/// The working colors from before any is picked.
	const UNPICKED: SRGBA8 = SRGBA8::new(1, 2, 3, 255);

	/// The primary and secondary working colors.
	fn working_colors(editor: &EditorTestUtils) -> [SRGBA8; 2] {
		let colors = &editor.editor.dispatcher.message_handlers.tool_message_handler.tool_state.document_tool_data;
		[colors.primary_color, colors.secondary_color].map(SRGBA8::from)
	}

	/// Dispatched since the other ways of sending a message leave the viewport rendered at a single pixel.
	fn reset_working_colors(editor: &mut EditorTestUtils) {
		for primary in [true, false] {
			editor.dispatch(ToolMessage::SelectWorkingColor { color: UNPICKED.into(), primary });
		}
	}

	/// The Eyedropper tool over a viewport of 100 by 100 logical pixels, `scale` physical pixels each, showing a blue rectangle from (20, 20) to (60, 60).
	/// Pixel Preview is zoomed in, which it needs to show the document's pixels.
	async fn eyedropper_over_rectangle(scale: f64, render_mode: RenderMode) -> (EditorTestUtils, QueuedSpawner) {
		let (mut editor, spawner) = EditorTestUtils::create_with_queued_tasks(Arc::new(MemoryStore::default()));
		editor.new_document().await;
		editor.handle_message(DocumentMessage::SetRenderMode { render_mode }).await;
		let viewport = ViewportMessage::Update {
			x: 0.,
			y: 0.,
			width: 100.,
			height: 100.,
			scale,
			inset: (0., 0.),
		};
		editor.handle_message(viewport).await;
		if render_mode == RenderMode::PixelPreview {
			editor.handle_message(NavigationMessage::CanvasZoomSet { zoom_factor: 4. }).await;
		}

		let blue = Color::from_rgbaf32_unchecked(0., 0., 1., 1.);
		editor.select_primary_color(blue).await;
		editor.select_secondary_color(blue).await;
		editor.draw_rect(20., 20., 60., 60.).await;
		reset_working_colors(&mut editor);
		editor.select_tool(ToolType::Eyedropper).await;

		render_viewport(&mut editor, &spawner).await;
		(editor, spawner)
	}

	/// Renders the viewport at its physical size until no more renders are asked for, giving back the samples read back along the way.
	async fn render_viewport(editor: &mut EditorTestUtils, spawner: &QueuedSpawner) -> Vec<EyedropperPreviewImage> {
		const MAX_RENDERS: usize = 16;

		let mut samples = Vec::new();
		editor.dispatch(PortfolioMessage::SubmitActiveGraphRender);
		for _ in 0..MAX_RENDERS {
			let submitted = editor.portfolio_message_handler().executor.current_execution_id();
			samples.extend(finish_sampling(editor, spawner).await);
			if editor.portfolio_message_handler().executor.current_execution_id() == submitted {
				return samples;
			}
		}
		panic!("the viewport is still asking for renders after {MAX_RENDERS} of them");
	}

	/// Runs the runtime and the tasks it spawns until every requested sample is read back, giving them back.
	/// Other tasks can stay pending, like the one waiting for as long as the window is open to hear from other windows.
	async fn finish_sampling(editor: &mut EditorTestUtils, spawner: &QueuedSpawner) -> Vec<EyedropperPreviewImage> {
		let messages = finish_sampling_messages(editor, spawner).await;
		messages
			.into_iter()
			.filter_map(|message| match message {
				FrontendMessage::UpdateEyedropperSamplingState { image, .. } => image,
				_ => None,
			})
			.collect()
	}

	async fn finish_sampling_messages(editor: &mut EditorTestUtils, spawner: &QueuedSpawner) -> Vec<FrontendMessage> {
		const TIME_LIMIT: Duration = Duration::from_secs(20);
		let start = Instant::now();

		let mut messages = Vec::new();
		loop {
			editor.runtime.update();
			editor.runtime.run().await;
			messages.extend(editor.dispatch(Message::Wake));

			if !editor.runtime.is_sampling_artwork() {
				break;
			}
			assert!(start.elapsed() < TIME_LIMIT, "the samples weren't read back within {TIME_LIMIT:?}");

			match editor.run_queued_task(spawner) {
				Some(responses) => messages.extend(responses),
				None => std::thread::sleep(Duration::from_millis(1)),
			}
		}

		messages
	}

	/// The pixel at an offset from the center of a sampled image, which the frontend takes as the sampled color.
	fn pixel_from_center(image: &EyedropperPreviewImage, x: i32, y: i32) -> [u8; 4] {
		let (column, row) = (image.width as i32 / 2 + x, image.height as i32 / 2 + y);
		let start = (row * image.width as i32 + column) as usize * 4;
		image.data[start..start + 4].try_into().unwrap()
	}

	fn center(image: &EyedropperPreviewImage) -> [u8; 4] {
		pixel_from_center(image, 0, 0)
	}

	fn pointer_at(x: f64, y: f64, mouse_keys: MouseKeys) -> EditorPointerState {
		EditorPointerState {
			editor_position: (x, y).into(),
			mouse_keys,
			..Default::default()
		}
	}

	// The pointer events below are dispatched without running the runtime, which `finish_sampling` does

	fn press(editor: &mut EditorTestUtils, x: f64, y: f64, modifier_keys: ModifierKeys) {
		editor.dispatch(InputPreprocessorMessage::PointerDown {
			editor_mouse_state: pointer_at(x, y, MouseKeys::LEFT),
			modifier_keys,
		});
	}

	fn drag(editor: &mut EditorTestUtils, x: f64, y: f64) {
		editor.dispatch(InputPreprocessorMessage::PointerMove {
			earlier: Default::default(),
			editor_mouse_state: pointer_at(x, y, MouseKeys::LEFT),
			modifier_keys: ModifierKeys::empty(),
		});
	}

	fn release(editor: &mut EditorTestUtils, x: f64, y: f64, modifier_keys: ModifierKeys) {
		editor.dispatch(InputPreprocessorMessage::PointerUp {
			editor_mouse_state: pointer_at(x, y, MouseKeys::empty()),
			modifier_keys,
		});
	}

	/// Samples only a preview at a position, then lets go of the button.
	async fn preview_at(editor: &mut EditorTestUtils, spawner: &QueuedSpawner, x: f64, y: f64) -> EyedropperPreviewImage {
		press(editor, x, y, ModifierKeys::empty());
		let samples = finish_sampling(editor, spawner).await;

		// Canceled with the button still held, which has to come up before the next press
		editor.dispatch(EyedropperToolMessage::Abort);
		release(editor, x, y, ModifierKeys::empty());

		let [image] = &samples[..] else { panic!("expected one preview, got {}", samples.len()) };
		image.clone()
	}

	// Whether a batch of frontend messages hides the sampling preview, which ends a sample
	fn ends_sampling(messages: &[FrontendMessage]) -> bool {
		messages
			.iter()
			.any(|message| matches!(message, FrontendMessage::UpdateEyedropperSamplingState { mouse_position: None, .. }))
	}

	#[tokio::test]
	async fn changing_shift_mid_sample_still_ends_it_on_release() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.select_tool(ToolType::Eyedropper).await;

		for (press, release) in [(ModifierKeys::empty(), ModifierKeys::SHIFT), (ModifierKeys::SHIFT, ModifierKeys::empty())] {
			editor.left_mousedown(50., 50., press).await;
			let messages = editor
				.handle_message(InputPreprocessorMessage::PointerUp {
					editor_mouse_state: EditorPointerState {
						editor_position: (50., 50.).into(),
						mouse_keys: MouseKeys::empty(),
						..Default::default()
					},
					modifier_keys: release,
				})
				.await;
			assert!(
				ends_sampling(&messages),
				"releasing with Shift {press:?} at the press and {release:?} at the release should end the sample"
			);
		}
	}

	#[tokio::test]
	async fn pressing_again_before_the_sample_is_read_keeps_its_color() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;

		// The tool would draw with the selected rectangle's color rather than the working ones
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		let red = Color::from_rgbaf32_unchecked(1., 0., 0., 1.);
		editor.select_primary_color(red).await;
		editor.select_secondary_color(red).await;
		editor.draw_rect(70., 70., 90., 90.).await;
		reset_working_colors(&mut editor);
		editor.select_tool(ToolType::Eyedropper).await;
		render_viewport(&mut editor, &spawner).await;

		press(&mut editor, 40., 40., ModifierKeys::empty());
		release(&mut editor, 40., 40., ModifierKeys::empty());
		press(&mut editor, 80., 80., ModifierKeys::SHIFT);
		release(&mut editor, 80., 80., ModifierKeys::SHIFT);
		press(&mut editor, 40., 40., ModifierKeys::empty());

		finish_sampling(&mut editor, &spawner).await;
		assert_eq!(working_colors(&editor), [SRGBA8::new(0, 0, 255, 255), SRGBA8::new(255, 0, 0, 255)]);
	}

	/// The color picked at each position, or `None` where a click does nothing.
	async fn picked_at<const N: usize>(editor: &mut EditorTestUtils, spawner: &QueuedSpawner, positions: [f64; N]) -> [Option<SRGBA8>; N] {
		let mut picked = [None; N];
		for (picked, position) in picked.iter_mut().zip(positions) {
			reset_working_colors(editor);
			press(editor, position, position, ModifierKeys::empty());
			release(editor, position, position, ModifierKeys::empty());
			finish_sampling(editor, spawner).await;

			let [primary, secondary] = working_colors(editor);
			assert_eq!(secondary, UNPICKED);
			*picked = (primary != UNPICKED).then_some(primary);
		}
		picked
	}

	#[tokio::test]
	async fn transparency_is_picked_everywhere_but_around_artboards() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;
		let blue = Some(SRGBA8::new(0, 0, 255, 255));
		assert_eq!(picked_at(&mut editor, &spawner, [40., 80.]).await, [blue, Some(SRGBA8::TRANSPARENT)], "without artboards");

		// The artboard spans from (10, 10) to (80, 80)
		for background in [Color::TRANSPARENT, Color::WHITE] {
			let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;
			let document_to_viewport = editor.active_document().metadata().document_to_viewport;
			editor
				.handle_message(GraphOperationMessage::NewArtboard {
					id: NodeId::new(),
					location: document_to_viewport.inverse().transform_point2(DVec2::splat(10.)),
					dimensions: DVec2::splat(70.),
					background,
					clip: false,
				})
				.await;
			editor.select_tool(ToolType::Eyedropper).await;
			render_viewport(&mut editor, &spawner).await;
			assert_eq!(picked_at(&mut editor, &spawner, [70., 90.]).await, [Some(background.into()), None], "on a {background:?} artboard");
		}
	}

	#[tokio::test]
	async fn partly_transparent_artwork_is_picked_with_its_own_color_and_transparency() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;
		let faint_red = SRGBA8::new(255, 0, 0, 64);
		editor.select_primary_color(faint_red.into()).await;
		editor.select_secondary_color(faint_red.into()).await;
		editor.draw_rect(70., 70., 90., 90.).await;
		editor.select_tool(ToolType::Eyedropper).await;
		render_viewport(&mut editor, &spawner).await;

		// Drawing with so little alpha rounds the color a little
		let [Some(picked)] = picked_at(&mut editor, &spawner, [80.]).await else {
			panic!("no color was picked")
		};
		assert!(picked.red > 250 && picked.green < 5 && picked.blue < 5 && picked.alpha.abs_diff(64) <= 1, "{picked:?}");
	}

	#[tokio::test]
	async fn the_color_pickers_eyedropper_picks_in_place_of_using_the_active_tool() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;
		editor.select_tool(ToolType::Rectangle).await;
		render_viewport(&mut editor, &spawner).await;
		let layer_count = editor.active_document().metadata().all_layers().count();

		let hover = |editor: &mut EditorTestUtils, x: f64, y: f64| {
			editor.dispatch(InputPreprocessorMessage::PointerMove {
				earlier: Default::default(),
				editor_mouse_state: pointer_at(x, y, MouseKeys::empty()),
				modifier_keys: ModifierKeys::empty(),
			});
		};

		editor.dispatch(ColorPickerMessage::Open {
			initial_value: FillChoice::Solid(Color::RED),
			allow_none: false,
			disabled: false,
		});
		editor.dispatch(ColorPickerMessage::ToggleEyedropper);
		hover(&mut editor, 40., 40.);
		let messages = finish_sampling_messages(&mut editor, &spawner).await;
		let in_cursor = messages.iter().filter_map(|message| match message {
			FrontendMessage::UpdateMouseCursor {
				cursor: MouseCursorIcon::Eyedropper { samples },
			} => Some(samples.clone()),
			_ => None,
		});
		assert_eq!(in_cursor.collect::<Vec<_>>(), [vec![GradientSample::new(0., Color::BLUE)]]);
		let magnified = |message: &FrontendMessage| matches!(message, FrontendMessage::UpdateEyedropperSamplingState { image: Some(_), .. });
		assert!(!messages.iter().any(magnified), "the magnifier waits for a press");

		press(&mut editor, 40., 40., ModifierKeys::empty());
		let magnified = finish_sampling(&mut editor, &spawner).await;
		assert_eq!(magnified.iter().map(center).collect::<Vec<_>>(), [BLUE]);
		drag(&mut editor, 50., 50.);
		release(&mut editor, 50., 50., ModifierKeys::empty());
		finish_sampling(&mut editor, &spawner).await;
		let picked = editor.editor.dispatcher.message_handlers.color_picker_message_handler.current_color();
		assert_eq!(picked.map(SRGBA8::from), Some(SRGBA8::new(0, 0, 255, 255)));
		assert_eq!(working_colors(&editor), [UNPICKED; 2]);
		assert_eq!(editor.active_document().metadata().all_layers().count(), layer_count, "the Rectangle tool drew nothing");

		hover(&mut editor, 40., 40.);
		assert!(finish_sampling(&mut editor, &spawner).await.is_empty(), "the pointer is the tool's again");
	}

	#[tokio::test]
	async fn canceling_the_color_pickers_eyedropper_mid_press_keeps_the_release_from_the_tool() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;

		editor.dispatch(ColorPickerMessage::ToggleEyedropper);
		press(&mut editor, 40., 40., ModifierKeys::empty());
		editor.dispatch(ColorPickerMessage::EyedropperCancel);
		let takes_pointer = |editor: &EditorTestUtils| editor.editor.dispatcher.message_handlers.color_picker_message_handler.is_sampling();
		assert!(takes_pointer(&editor), "it waits for the release");
		release(&mut editor, 40., 40., ModifierKeys::empty());
		assert!(!takes_pointer(&editor));
		finish_sampling(&mut editor, &spawner).await;
		assert_eq!(working_colors(&editor), [UNPICKED; 2]);

		// The Eyedropper tool is back in use from the next press on
		press(&mut editor, 40., 40., ModifierKeys::empty());
		release(&mut editor, 40., 40., ModifierKeys::empty());
		finish_sampling(&mut editor, &spawner).await;
		assert_eq!(working_colors(&editor), [SRGBA8::new(0, 0, 255, 255), UNPICKED]);
	}

	#[tokio::test]
	async fn every_render_mode_and_scale_samples_the_displayed_pixels() {
		for render_mode in [RenderMode::Normal, RenderMode::SvgPreview, RenderMode::PixelPreview, RenderMode::Outline] {
			for scale in [1., 1.5, 2.] {
				let (mut editor, spawner) = eyedropper_over_rectangle(scale, render_mode).await;

				let case = format!("{render_mode:?} at {scale}x");

				let inside = center(&preview_at(&mut editor, &spawner, 40., 40.).await);
				// Outline mode draws the rectangle's edges alone
				let shows_fill = render_mode != RenderMode::Outline;
				assert!(if shows_fill { inside == BLUE } else { is_checkerboard(inside) }, "{case}, inside: {inside:?}");
				let outside = center(&preview_at(&mut editor, &spawner, 80., 40.).await);
				assert!(is_checkerboard(outside), "{case}, outside: {outside:?}");

				// Pixel Preview shows the edge within one of the document's pixels, at least half of which is covered from 2 pixels in
				let edge = if render_mode == RenderMode::PixelPreview { 22. } else { 20. };
				let on_edge = center(&preview_at(&mut editor, &spawner, edge, 40.).await);
				assert!(!is_checkerboard(on_edge), "{case}, on the edge: {on_edge:?}");

				// The preview is transparent past the viewport's edges
				for (corner, outward) in [(0., -1), (100., 1)] {
					let image = preview_at(&mut editor, &spawner, corner, corner).await;
					assert_eq!((image.width, image.height), (11, 11));
					assert!(is_checkerboard(center(&image)), "{case}, at the corner ({corner}, {corner})");
					assert_eq!(pixel_from_center(&image, 5 * outward, 5 * outward), TRANSPARENT, "{case}, past the corner ({corner}, {corner})");
				}
			}
		}
	}

	#[tokio::test]
	async fn samples_reach_the_viewports_last_pixels() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1.5, RenderMode::Normal).await;
		editor.draw_rect(-50., -50., 150., 150.).await;
		editor.select_tool(ToolType::Eyedropper).await;
		render_viewport(&mut editor, &spawner).await;

		for (corner, inward) in [(0., 1), (100., -1)] {
			let image = preview_at(&mut editor, &spawner, corner, corner).await;
			assert_eq!(center(&image), BLUE, "({corner}, {corner})");
			assert_eq!(pixel_from_center(&image, 5 * inward, 5 * inward), BLUE, "({corner}, {corner})");
			assert_eq!(pixel_from_center(&image, -inward, 0), TRANSPARENT, "({corner}, {corner})");
		}
	}

	#[tokio::test]
	async fn moving_during_a_readback_samples_only_the_latest_position_and_the_release() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;

		press(&mut editor, 80., 80., ModifierKeys::empty());
		editor.runtime.update();
		editor.runtime.run().await;
		let pending = spawner.pending();
		for step in 1..=10 {
			// Ends over the rectangle, at (40, 40)
			let position = 80. - 4. * step as f64;
			drag(&mut editor, position, position);
			editor.runtime.update();
			editor.runtime.run().await;
			assert_eq!(spawner.pending(), pending, "only one readback is in flight");
		}
		let previews = finish_sampling(&mut editor, &spawner).await;
		let previewed: Vec<_> = previews.iter().map(center).collect();
		assert!(is_checkerboard(previewed[0]) && previewed[1..] == [BLUE], "the first position, then the latest: {previewed:?}");

		// Released over the rectangle while a sample of the empty canvas is still being read back
		drag(&mut editor, 80., 80.);
		editor.runtime.update();
		editor.runtime.run().await;
		release(&mut editor, 40., 40., ModifierKeys::empty());

		assert!(finish_sampling(&mut editor, &spawner).await.is_empty(), "nothing is previewed after the release");
		assert_eq!(working_colors(&editor), [SRGBA8::new(0, 0, 255, 255), UNPICKED]);
	}

	#[tokio::test]
	async fn a_release_waiting_on_a_readback_samples_the_artwork_it_was_over() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;

		press(&mut editor, 80., 80., ModifierKeys::empty());
		editor.runtime.update();
		editor.runtime.run().await;
		release(&mut editor, 40., 40., ModifierKeys::empty());
		editor.runtime.update();

		// The rectangle leaves the released position before the first readback finishes
		editor.dispatch(NavigationMessage::CanvasPan { delta: DVec2::splat(50.) });
		assert!(render_viewport(&mut editor, &spawner).await.is_empty(), "nothing is previewed after the release");
		assert_eq!(working_colors(&editor), [SRGBA8::new(0, 0, 255, 255), UNPICKED]);
	}

	#[tokio::test]
	async fn a_release_sets_its_color_after_switching_tools() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;

		press(&mut editor, 40., 40., ModifierKeys::empty());
		release(&mut editor, 40., 40., ModifierKeys::empty());
		editor.dispatch(ToolMessage::ActivateToolSelect);

		assert!(finish_sampling(&mut editor, &spawner).await.is_empty(), "nothing is previewed after the release");
		assert_eq!(working_colors(&editor), [SRGBA8::new(0, 0, 255, 255), UNPICKED]);
	}

	#[tokio::test]
	async fn artwork_changing_under_a_held_pointer_is_sampled_again() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;

		press(&mut editor, 40., 40., ModifierKeys::empty());
		finish_sampling(&mut editor, &spawner).await;

		editor.dispatch(NavigationMessage::CanvasPan { delta: DVec2::splat(50.) });
		let samples = render_viewport(&mut editor, &spawner).await;
		assert!(samples.last().is_some_and(|image| is_checkerboard(center(image))));

		release(&mut editor, 40., 40., ModifierKeys::empty());
		finish_sampling(&mut editor, &spawner).await;
		assert!(render_viewport(&mut editor, &spawner).await.is_empty(), "nothing is sampled once released");
	}

	#[tokio::test]
	async fn toggling_the_rulers_under_a_still_pointer_keeps_sampling_beneath_it() {
		let (mut editor, spawner) = eyedropper_over_rectangle(1., RenderMode::Normal).await;

		press(&mut editor, 40., 40., ModifierKeys::empty());
		finish_sampling(&mut editor, &spawner).await;

		// Rulers and shelf taking up the viewport's left side leave the artwork in place in the window
		editor.dispatch(ViewportMessage::Update {
			x: 30.,
			y: 0.,
			width: 70.,
			height: 100.,
			scale: 1.,
			inset: (30., 0.),
		});
		let samples = render_viewport(&mut editor, &spawner).await;
		assert_eq!(samples.last().map(center), Some(BLUE));
	}

	#[tokio::test]
	async fn positions_map_to_the_physical_pixel_beneath_them() {
		let mut editor = EditorTestUtils::create();
		let mut pixel_at = |scale: f64, x: f64, y: f64| {
			editor.dispatch(ViewportMessage::Update {
				x: 30.,
				y: 40.,
				width: 100.,
				height: 60.,
				scale,
				inset: (0., 0.),
			});
			pixel_under_pointer(DVec2::new(x, y), editor.viewport()).to_array()
		};

		assert_eq!(pixel_at(1., 7., 9.), [7, 9]);
		assert_eq!(pixel_at(2., 7.5, 9.), [15, 18]);
		assert_eq!(pixel_at(1.5, 7., 9.), [10, 13]);

		// The viewport's far edges belong to its last pixels
		assert_eq!(pixel_at(1., 100., 60.), [99, 59]);
		assert_eq!(pixel_at(1.25, 100., 60.), [124, 74]);

		// Every pixel's start maps to it, though dividing by the scale rounds
		for scale in [1.1, 1.25, 1.75, 3.] {
			for pixel in 0..60 {
				let logical = (pixel as f64 / scale) as f32 as f64;
				assert_eq!(pixel_at(scale, logical, 0.), [pixel, 0], "at {scale}x");
			}
		}
	}
}
