use crate::application::{DEFAULT_ENVIRONMENT, Editor};
use crate::builder::{Builder, EditorBuilder, RuntimeBuilder};
use crate::messages::frontend::utility_types::RenderStatus;
use crate::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use crate::messages::input_mapper::utility_types::pointer::{EditorPointerState, MouseKeys};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::NodeTemplate;
use crate::messages::portfolio::document_locks::{DocumentLocks, LockFuture, MemoryLockManager, MemoryLocks};
use crate::messages::portfolio::ingest::utility_types::{DataTransfer, IngestAction, TransferData};
use crate::messages::portfolio::local_rooms::LocalRooms;
use crate::messages::prelude::*;
use crate::messages::tool::tool_messages::tool_prelude::Key;
use crate::messages::tool::utility_types::ToolType;
use crate::node_graph_executor::Instrumented;
use crate::node_graph_executor::{EvaluationErrors, NodeRuntime};
use crate::task::{Spawn, Task};
use crate::test_utils::test_prelude::LayerNodeIdentifier;
use document_container::store::{DocumentKey, DocumentStore, MemoryStore, StoreFuture};
use document_container::{AnyContainer, ContainerError};
use glam::{DVec2, UVec2};
use graph_craft::application_io::resource::HashMapResourceStorage;
use graph_craft::application_io::{ApplicationIo, PlatformApplicationIo};
use graphene_std::raster::color::Color;
use graphene_std::uuid::NodeId;
use peer_transport::MemoryRooms;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::task::{Context, Poll, Waker};

/// A set of utility functions to make the writing of editor test more declarative
pub struct EditorTestUtils {
	pub editor: Editor,
	pub runtime: NodeRuntime,
	woken: Arc<AtomicBool>,
}

impl EditorTestUtils {
	pub fn create() -> Self {
		Self::create_with_spawner(BlockingSpawner)
	}

	/// An editor whose async work waits in the returned spawner until [`Self::run_queued_task`] runs it.
	pub fn create_with_queued_tasks(document_store: Arc<MemoryStore>) -> (Self, QueuedSpawner) {
		Self::create_window(document_store, Arc::new(MemoryLockManager::default().window()), Arc::new(MemoryRooms::default()))
	}

	/// One of several editor windows sharing `document_store`, the lock manager behind `locks` and `rooms`.
	/// Its async work waits in the returned spawner until [`Self::run_queued_task`] or [`Self::step_queued_task`] runs it.
	pub fn create_window(document_store: Arc<dyn DocumentStore>, locks: Arc<dyn DocumentLocks>, rooms: Arc<dyn LocalRooms>) -> (Self, QueuedSpawner) {
		let spawner = QueuedSpawner::default();
		let mut editor = Self::create_with(spawner.clone(), document_store, locks, rooms);
		while editor.run_queued_task(&spawner).is_some() {}
		(editor, spawner)
	}

	fn create_with_spawner(spawner: impl Spawn + Send + Sync + 'static) -> Self {
		Self::create_with_store_and_spawner(Arc::new(MemoryStore::default()), spawner)
	}

	/// An editor whose async work runs inline, over a document store other test editors may use too. Its locks are its own, so it
	/// doesn't coordinate with them, which [`Self::create_window`] does.
	pub fn create_with_store(document_store: Arc<dyn DocumentStore>) -> Self {
		Self::create_with_store_and_spawner(document_store, BlockingSpawner)
	}

	fn create_with_store_and_spawner(document_store: Arc<dyn DocumentStore>, spawner: impl Spawn + Send + Sync + 'static) -> Self {
		Self::create_with(spawner, document_store, Arc::new(MemoryLockManager::default().window()), Arc::new(MemoryRooms::default()))
	}

	fn create_with(spawner: impl Spawn + Send + Sync + 'static, document_store: Arc<dyn DocumentStore>, document_locks: Arc<dyn DocumentLocks>, rooms: Arc<dyn LocalRooms>) -> Self {
		init_test_logger();
		if !graphene_std::uuid::thread_uuids_seeded() {
			graphene_std::uuid::seed_thread_uuids(0);
		}

		let woken = Arc::new(AtomicBool::new(false));
		let wake = woken.clone();
		let (editor, runtime) = Builder::new()
			.with_editor(
				EditorBuilder::new()
					.with_wake(move || wake.store(true, Ordering::Relaxed))
					.with_environment(DEFAULT_ENVIRONMENT)
					.with_resource_storage(Arc::new(HashMapResourceStorage::new()))
					.with_document_store(document_store)
					.with_document_locks(document_locks)
					.with_local_rooms(rooms),
			)
			.with_runtime(RuntimeBuilder::new().with_wake(|| {}).with_application_io(gpu_application_io()))
			.with_spawner(spawner)
			.with_random_seed(0)
			.build();
		let mut editor = Self { editor, runtime, woken };

		editor.dispatch(PortfolioMessage::Init);

		editor
	}

	/// Runs the oldest runnable task until it finishes or waits. Returns `None` when none is runnable.
	pub fn run_queued_task(&mut self, spawner: &QueuedSpawner) -> Option<Vec<FrontendMessage>> {
		let index = spawner.runnable().first().copied()?;
		self.run_queued_task_at(spawner, index)
	}

	/// Runs the queued task at `index` until it finishes or waits. Returns `None` when there is none.
	pub fn run_queued_task_at(&mut self, spawner: &QueuedSpawner, index: usize) -> Option<Vec<FrontendMessage>> {
		let mut queued = spawner.take(index)?;
		if drive(&mut queued.task, &queued.woken).is_pending() {
			spawner.put_back(index, queued);
		}
		Some(self.dispatch(Message::NoOp))
	}

	/// Polls the queued task at `index` once and dispatches its result if it finished. A task still pending stays queued at `index`
	/// and is runnable again once it is woken.
	pub fn step_queued_task(&mut self, spawner: &QueuedSpawner, index: usize) -> Poll<Vec<FrontendMessage>> {
		let Some(mut queued) = spawner.take(index) else { return Poll::Pending };
		queued.woken.0.store(false, Ordering::Relaxed);
		let waker = Waker::from(queued.woken.clone());
		if queued.task.as_mut().poll(&mut Context::from_waker(&waker)).is_pending() {
			spawner.put_back(index, queued);
			return Poll::Pending;
		}
		Poll::Ready(self.dispatch(Message::NoOp))
	}

	pub fn dispatch(&mut self, message: impl Into<Message>) -> Vec<FrontendMessage> {
		let mut responses = self.editor.handle_message(message);
		while self.woken.swap(false, Ordering::Relaxed) {
			responses.extend(self.editor.handle_message(Message::Wake));
		}

		// The frontend answers that no text is selected
		let asked = responses
			.iter()
			.find_map(|response| if let FrontendMessage::TriggerSelectionRead { cut } = response { Some(*cut) } else { None });
		if let Some(cut) = asked {
			responses.extend(self.dispatch(ClipboardMessage::ReadSelection { content: None, cut }));
		}
		responses
	}

	/// Submit an evaluation to the executor, run the runtime, and process the results.
	///
	/// If a deferred message triggers a second graph run, this will not occur. See [`Self::eval_graph_until_finished`] for this behaviour.
	async fn eval_graph_once(&mut self) -> Result<Instrumented, TestGraphError> {
		let portfolio = &mut self.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let (executor, documents) = (&mut portfolio.executor, &mut portfolio.documents);
		let document = documents.get_mut(&document_id).unwrap();

		let instrumented = match executor.update_node_graph_instrumented(document) {
			Ok(instrumented) => instrumented,
			Err(e) => return Err(TestGraphError::Other(format!("update_node_graph_instrumented failed\n\n{e}"))),
		};

		if let Err(e) = executor.submit_current_node_graph_evaluation(document, document_id, UVec2::ONE, 1., Default::default(), DVec2::ZERO, None) {
			return Err(TestGraphError::Other(format!("submit_current_node_graph_evaluation failed\n\n{e}")));
		}
		self.runtime.update();
		self.runtime.run().await;

		let frontend_messages = self.dispatch(Message::Wake);
		let evaluation_errors = self.portfolio_message_handler_mut().executor.take_evaluation_errors();
		if evaluation_errors.is_none() && frontend_messages.contains(&FrontendMessage::UpdateRenderStatus { status: RenderStatus::Error }) {
			return Err(TestGraphError::Render);
		}
		if let Some(errors) = evaluation_errors {
			return Err(TestGraphError::Evaluation(errors));
		}

		self.check_node_graph_errors();

		Ok(instrumented)
	}

	pub async fn render_without_applying(&mut self) {
		let portfolio = &mut self.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let (executor, documents) = (&mut portfolio.executor, &mut portfolio.documents);
		let document = documents.get_mut(&document_id).unwrap();
		executor
			.submit_current_node_graph_evaluation(document, document_id, UVec2::ONE, 1., Default::default(), DVec2::ZERO, None)
			.unwrap();
		self.runtime.update();
		self.runtime.run().await;
	}

	fn check_node_graph_errors(&self) {
		let document = self.active_document();
		if !document.graph_view_overlay_open {
			return;
		}
		let errors = document.node_graph_handler.node_graph_errors(&document.network_interface, document.breadcrumb_network_path());
		if !errors.is_empty() {
			panic!("errors: {errors:?}");
		}
	}

	/// Repeatedly calls [`Self::eval_graph_once`] until no more runs are triggered by deferred messages.
	pub async fn eval_graph_until_finished(&mut self) -> Result<Instrumented, TestGraphError> {
		const MAX_ITERATIONS: usize = 16;
		for _iteration in 0..MAX_ITERATIONS {
			let execution_id = self.portfolio_message_handler().executor.current_execution_id();
			let result = self.eval_graph_once().await?;
			// If there have been no other executions queued (other than the one we just queued ourselves above) then finish
			if execution_id + 1 >= self.portfolio_message_handler().executor.current_execution_id() {
				return Ok(result);
			}
		}
		Err(TestGraphError::Other(format!("eval_graph_until_finished exceeded {MAX_ITERATIONS} graph executions; stopping")))
	}

	/// Handles a message that copies to the clipboard, returning what was last written once the runtime has rendered the copied layers.
	pub async fn copy_to_clipboard(&mut self, message: impl Into<Message>) -> Option<DataTransfer> {
		if let Err(e) = self.eval_graph_until_finished().await {
			panic!("Failed to evaluate graph: {e}");
		}

		let mut frontend_messages = self.dispatch(message);
		self.runtime.update();
		self.runtime.run().await;
		frontend_messages.extend(self.dispatch(Message::Wake));

		frontend_messages
			.into_iter()
			.filter_map(|message| match message {
				FrontendMessage::TriggerClipboardWrite { content } => Some(content),
				_ => None,
			})
			.last()
	}

	pub async fn paste_from_clipboard(&mut self, content: DataTransfer) -> Vec<FrontendMessage> {
		self.handle_message(IngestMessage::Ingest { content, action: IngestAction::Paste }).await
	}

	pub async fn handle_message(&mut self, message: impl Into<Message>) -> Vec<FrontendMessage> {
		let frontend_messages_from_msg = self.dispatch(message);

		// Required to process any buffered messages
		if let Err(e) = self.eval_graph_until_finished().await {
			panic!("Failed to evaluate graph: {e}");
		}

		// Sweep the network interface's structural invariants so any desync fails at the message that caused it
		let violations = self.active_document().network_interface.validate_invariants();
		assert!(violations.is_empty(), "Network interface invariant violations:\n{}", violations.join("\n"));

		frontend_messages_from_msg
	}

	pub async fn new_document(&mut self) {
		self.handle_message(Message::Portfolio(PortfolioMessage::NewDocumentWithName { name: String::from("Test document") }))
			.await;
	}

	pub async fn draw_rect(&mut self, x1: f64, y1: f64, x2: f64, y2: f64) {
		self.drag_tool(ToolType::Rectangle, x1, y1, x2, y2, ModifierKeys::default()).await;
	}

	pub async fn draw_polygon(&mut self, x1: f64, y1: f64, x2: f64, y2: f64) {
		self.drag_tool(ToolType::Shape, x1, y1, x2, y2, ModifierKeys::default()).await;
	}

	pub async fn draw_ellipse(&mut self, x1: f64, y1: f64, x2: f64, y2: f64) {
		self.drag_tool(ToolType::Ellipse, x1, y1, x2, y2, ModifierKeys::default()).await;
	}

	pub async fn click_tool(&mut self, typ: ToolType, button: MouseKeys, position: DVec2, modifier_keys: ModifierKeys) {
		self.select_tool(typ).await;

		self.move_mouse(position.x, position.y, modifier_keys, MouseKeys::empty()).await;

		self.mousedown(
			EditorPointerState {
				editor_position: position,
				mouse_keys: button,
				..Default::default()
			},
			modifier_keys,
		)
		.await;

		self.mouseup(
			EditorPointerState {
				editor_position: position,
				..Default::default()
			},
			modifier_keys,
		)
		.await;
	}

	pub async fn drag_tool(&mut self, typ: ToolType, x1: f64, y1: f64, x2: f64, y2: f64, modifier_keys: ModifierKeys) {
		self.select_tool(typ).await;

		self.move_mouse(x1, y1, modifier_keys, MouseKeys::empty()).await;

		self.left_mousedown(x1, y1, modifier_keys).await;

		self.move_mouse(x2, y2, modifier_keys, MouseKeys::LEFT).await;

		self.mouseup(
			EditorPointerState {
				editor_position: (x2, y2).into(),
				mouse_keys: MouseKeys::empty(),
				..Default::default()
			},
			modifier_keys,
		)
		.await;
	}

	pub async fn drag_tool_cancel_rmb(&mut self, typ: ToolType) {
		self.select_tool(typ).await;

		self.move_mouse(50., 50., ModifierKeys::default(), MouseKeys::empty()).await;

		self.left_mousedown(50., 50., ModifierKeys::default()).await;

		self.move_mouse(100., 100., ModifierKeys::default(), MouseKeys::LEFT).await;

		self.mousedown(
			EditorPointerState {
				editor_position: (100., 100.).into(),
				mouse_keys: MouseKeys::LEFT | MouseKeys::RIGHT,
				..Default::default()
			},
			ModifierKeys::default(),
		)
		.await;
	}

	/// The context menu that's showing, if any, as the button whose menu holds its entries.
	pub fn context_menu(&self) -> Option<(WidgetId, &TextButton)> {
		let layout = self.editor.dispatcher.message_handlers.layout_message_handler.layout(LayoutTarget::ContextMenu);
		layout.iter().find_map(|instance| match &*instance.widget {
			Widget::TextButton(button) => Some((instance.widget_id, button)),
			_ => None,
		})
	}

	/// The values of the showing context menu's top-level entries, in order, with empty when no menu shows.
	pub fn context_menu_values(&self) -> Vec<String> {
		self.context_menu()
			.map(|(_, button)| button.menu_list_children.iter().flatten().map(|entry| entry.value.clone()).collect())
			.unwrap_or_default()
	}

	/// Picks an entry of the showing context menu by the values leading to it, then closes the menu, as the frontend does.
	pub async fn pick_context_menu_entry(&mut self, value_path: &[&str]) {
		let (widget_id, _) = self.context_menu().expect("A context menu should be showing");
		let value = serde_json::Value::Array(value_path.iter().map(|value| serde_json::Value::String(value.to_string())).collect());
		self.handle_message(LayoutMessage::WidgetValueCommit {
			layout_target: LayoutTarget::ContextMenu,
			widget_id,
			value: value.clone(),
		})
		.await;
		self.handle_message(LayoutMessage::WidgetValueUpdate {
			layout_target: LayoutTarget::ContextMenu,
			widget_id,
			value,
		})
		.await;
		// The frontend's pick also ends any transaction the entry opened, before it closes the menu
		self.handle_message(DocumentMessage::EndTransaction).await;
		self.handle_message(ContextMenuMessage::Close).await;
	}

	pub fn viewport(&self) -> &ViewportMessageHandler {
		&self.editor.dispatcher.message_handlers.viewport_message_handler
	}

	pub fn portfolio_message_handler(&self) -> &PortfolioMessageHandler {
		&self.editor.dispatcher.message_handlers.portfolio_message_handler
	}

	pub fn portfolio_message_handler_mut(&mut self) -> &mut PortfolioMessageHandler {
		&mut self.editor.dispatcher.message_handlers.portfolio_message_handler
	}

	pub fn active_document(&self) -> &DocumentMessageHandler {
		self.portfolio_message_handler().active_document().unwrap()
	}

	pub fn active_document_mut(&mut self) -> &mut DocumentMessageHandler {
		self.portfolio_message_handler_mut().active_document_mut().unwrap()
	}

	pub async fn move_mouse(&mut self, x: f64, y: f64, modifier_keys: ModifierKeys, mouse_keys: MouseKeys) {
		self.move_mouse_through(&[], DVec2::new(x, y), modifier_keys, mouse_keys).await;
	}

	/// Moves the pointer in one event that also reports the `earlier` positions it passed through, as after a slow frame.
	pub async fn move_mouse_through(&mut self, earlier: &[DVec2], position: DVec2, modifier_keys: ModifierKeys, mouse_keys: MouseKeys) {
		let state = |editor_position: DVec2| EditorPointerState {
			editor_position,
			mouse_keys,
			..Default::default()
		};
		self.input(InputPreprocessorMessage::PointerMove {
			editor_mouse_state: state(position),
			modifier_keys,
			earlier: earlier.iter().copied().map(state).collect(),
		})
		.await;
	}

	pub async fn mousedown(&mut self, editor_mouse_state: EditorPointerState, modifier_keys: ModifierKeys) {
		self.input(InputPreprocessorMessage::PointerDown { editor_mouse_state, modifier_keys }).await;
	}

	pub async fn mouseup(&mut self, editor_mouse_state: EditorPointerState, modifier_keys: ModifierKeys) {
		self.handle_message(InputPreprocessorMessage::PointerUp { editor_mouse_state, modifier_keys }).await;
	}

	pub async fn press(&mut self, key: Key, modifier_keys: ModifierKeys) {
		self.key_down(key, modifier_keys).await;
		self.key_up(key, modifier_keys).await;
	}

	/// Puts a key down and leaves it held until `key_up`.
	pub async fn key_down(&mut self, key: Key, modifier_keys: ModifierKeys) {
		let key_repeat = false;
		self.handle_message(InputPreprocessorMessage::KeyDown {
			key,
			modifier_keys,
			key_repeat,
			time: None,
		})
		.await;
	}

	pub async fn key_up(&mut self, key: Key, modifier_keys: ModifierKeys) {
		let key_repeat = false;
		self.handle_message(InputPreprocessorMessage::KeyUp {
			key,
			modifier_keys,
			key_repeat,
			time: None,
		})
		.await;
	}

	/// Sets the clock to a time in milliseconds and runs one animation frame, as the frontend does on each `requestAnimationFrame`.
	pub async fn animation_frame(&mut self, timestamp: u64) {
		self.handle_message(animation_frame_batch(timestamp)).await;
	}

	pub fn dispatch_animation_frame(&mut self, timestamp: u64) {
		self.dispatch(animation_frame_batch(timestamp));
	}

	pub async fn left_mousedown(&mut self, x: f64, y: f64, modifier_keys: ModifierKeys) {
		self.mousedown(
			EditorPointerState {
				editor_position: (x, y).into(),
				mouse_keys: MouseKeys::LEFT,
				..Default::default()
			},
			modifier_keys,
		)
		.await;
	}

	pub async fn left_mouseup(&mut self, x: f64, y: f64, modifier_keys: ModifierKeys) {
		self.mouseup(
			EditorPointerState {
				editor_position: (x, y).into(),
				mouse_keys: MouseKeys::empty(),
				..Default::default()
			},
			modifier_keys,
		)
		.await;
	}

	pub async fn input(&mut self, message: InputPreprocessorMessage) {
		self.handle_message(Message::InputPreprocessor(message)).await;
	}

	pub async fn select_tool(&mut self, tool_type: ToolType) {
		match tool_type {
			ToolType::Line => self.handle_message(Message::Tool(ToolMessage::ActivateToolShapeLine)).await,
			ToolType::Rectangle => self.handle_message(Message::Tool(ToolMessage::ActivateToolShapeRectangle)).await,
			ToolType::Ellipse => self.handle_message(Message::Tool(ToolMessage::ActivateToolShapeEllipse)).await,
			_ => self.handle_message(Message::Tool(ToolMessage::ActivateTool { tool_type })).await,
		};
	}

	pub async fn select_primary_color(&mut self, color: Color) {
		self.handle_message(Message::Tool(ToolMessage::SelectWorkingColor { color, primary: true })).await;
	}

	pub async fn select_secondary_color(&mut self, color: Color) {
		self.handle_message(Message::Tool(ToolMessage::SelectWorkingColor { color, primary: false })).await;
	}

	pub async fn create_raster_image(&mut self, image: graphene_std::raster::PixelGrid<Color>, mouse: Option<(f64, f64)>) {
		self.handle_message(IngestMessage::Ingest {
			content: TransferData::Raster {
				format: image::ImageFormat::Png,
				data: image.to_png(),
			}
			.into(),
			action: mouse.map_or(IngestAction::Paste, |mouse| IngestAction::DropOnCanvas { mouse }),
		})
		.await;
	}
	pub async fn draw_spline(&mut self, points: &[DVec2]) {
		self.select_tool(ToolType::Spline).await;

		for &point in points {
			self.click_tool(ToolType::Spline, MouseKeys::LEFT, point, ModifierKeys::empty()).await;
		}

		self.press(Key::Enter, ModifierKeys::empty()).await;
	}

	pub async fn get_selected_layer(&mut self) -> Option<LayerNodeIdentifier> {
		self.active_document().network_interface.selected_nodes().selected_layers(self.active_document().metadata()).next()
	}

	pub async fn double_click(&mut self, position: DVec2) {
		self.handle_message(InputPreprocessorMessage::DoubleClick {
			editor_mouse_state: EditorPointerState {
				editor_position: position,
				mouse_keys: MouseKeys::LEFT,
				..Default::default()
			},
			modifier_keys: ModifierKeys::empty(),
		})
		.await;
	}

	/// Drags straight between the first two corners with Ctrl held and clicks at the rest.
	/// Finishes by double-clicking the last one with Ctrl still held, or by letting go of Ctrl elsewhere.
	pub async fn draw_polygonal_lasso(&mut self, corners: &[DVec2], double_click: bool) {
		let control = ModifierKeys::CONTROL;
		self.drag_path(&corners[..2], control).await;
		for corner in &corners[2..] {
			self.move_mouse(corner.x, corner.y, control, MouseKeys::empty()).await;
			self.left_mousedown(corner.x, corner.y, control).await;
			self.left_mouseup(corner.x, corner.y, control).await;
		}
		if double_click {
			let last = corners[corners.len() - 1];
			self.left_mousedown(last.x, last.y, control).await;
			self.left_mouseup(last.x, last.y, control).await;
			self.handle_message(InputPreprocessorMessage::DoubleClick {
				editor_mouse_state: EditorPointerState {
					editor_position: last,
					mouse_keys: MouseKeys::LEFT,
					..Default::default()
				},
				modifier_keys: control,
			})
			.await;
			return;
		}

		let elsewhere = corners[0] + DVec2::new(3., 7.);
		self.move_mouse(elsewhere.x, elsewhere.y, control, MouseKeys::empty()).await;
		self.key_up(Key::Control, ModifierKeys::empty()).await;
	}

	pub async fn drag_path(&mut self, points: &[DVec2], modifier_keys: ModifierKeys) {
		if points.is_empty() {
			return;
		}

		let first_point = points[0];
		self.move_mouse(first_point.x, first_point.y, modifier_keys, MouseKeys::empty()).await;
		self.left_mousedown(first_point.x, first_point.y, modifier_keys).await;

		for &point in &points[1..] {
			self.move_mouse(point.x, point.y, modifier_keys, MouseKeys::LEFT).await;
		}

		self.mouseup(
			EditorPointerState {
				editor_position: points[points.len() - 1],
				mouse_keys: MouseKeys::empty(),
				..Default::default()
			},
			modifier_keys,
		)
		.await;
	}

	/// Necessary for doing snapping since snaps outside of the viewport are discarded
	pub async fn set_viewport_size(&mut self, top_left: DVec2, bottom_right: DVec2) {
		self.set_viewport_beside_rulers(top_left, bottom_right, DVec2::ZERO).await;
	}

	/// Sizes the viewport within the window, where rulers take up the inset to its left and above it.
	pub async fn set_viewport_beside_rulers(&mut self, top_left: DVec2, bottom_right: DVec2, inset: DVec2) {
		self.handle_message(ViewportMessage::Update {
			x: top_left.x,
			y: top_left.y,
			width: bottom_right.x - top_left.x,
			height: bottom_right.y - top_left.y,
			scale: 1.,
			inset: inset.into(),
		})
		.await;
	}

	pub async fn create_node_by_name(&mut self, node_type: DefinitionIdentifier) -> NodeId {
		self.create_node(node_type, None).await
	}

	/// Opens the subnetwork of `node_id` in the graph with its contents made editable.
	pub async fn enter_editable_network(&mut self, node_id: NodeId) {
		self.handle_message(DocumentMessage::EnterNestedNetwork { node_id }).await;
		self.handle_message(DocumentMessage::MakeNetworkEditable).await;
	}

	pub async fn create_node_by_name_at(&mut self, node_type: DefinitionIdentifier, x: i32, y: i32) -> NodeId {
		self.create_node(node_type, Some((x, y))).await
	}

	/// Adds an empty subgraph at the grid position and selects it.
	pub async fn create_empty_subgraph_at(&mut self, x: i32, y: i32) -> NodeId {
		let node_id = NodeId::new();
		self.handle_message(DocumentMessage::AddTransaction).await;
		self.handle_message(NodeGraphMessage::InsertNode {
			node_id,
			node_template: Box::new(NodeTemplate::empty_subgraph()),
		})
		.await;
		self.handle_message(NodeGraphMessage::ShiftNodePosition { node_id, x, y }).await;
		self.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![node_id] }).await;
		self.handle_message(NodeGraphMessage::SendGraph).await;
		node_id
	}

	async fn create_node(&mut self, node_type: DefinitionIdentifier, xy: Option<(i32, i32)>) -> NodeId {
		let node_id = NodeId::new();
		self.handle_message(NodeGraphMessage::CreateNodeFromContextMenu {
			node_id: Some(node_id),
			node_type,
			xy,
			add_transaction: true,
		})
		.await;
		node_id
	}
}

fn animation_frame_batch(timestamp: u64) -> Message {
	let messages = Box::new([
		InputPreprocessorMessage::CurrentTime { timestamp }.into(),
		AnimationMessage::IncrementFrameCounter.into(),
		BroadcastMessage::TriggerEvent(EventMessage::AnimationFrame).into(),
	]);
	Message::Batched { messages }
}

#[derive(Debug)]
pub enum TestGraphError {
	Evaluation(EvaluationErrors),
	Render,
	Other(String),
}

impl std::fmt::Display for TestGraphError {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Evaluation(errors) => write!(f, "Graph evaluation failed:\n{errors}"),
			Self::Render => write!(f, "Graph should render"),
			Self::Other(message) => write!(f, "{message}"),
		}
	}
}

thread_local! {
	static CAPTURED_ERRORS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

/// Prints like `env_logger`, and also records the errors logged on a thread while [`capture_logged_errors`] runs on it.
struct TestLogger {
	printer: env_logger::Logger,
}

impl log::Log for TestLogger {
	fn enabled(&self, metadata: &log::Metadata) -> bool {
		metadata.level() == log::Level::Error || self.printer.enabled(metadata)
	}

	fn log(&self, record: &log::Record) {
		if record.level() == log::Level::Error {
			CAPTURED_ERRORS.with_borrow_mut(|captured| {
				if let Some(captured) = captured {
					captured.push(record.args().to_string());
				}
			});
		}

		self.printer.log(record);
	}

	fn flush(&self) {
		self.printer.flush();
	}
}

/// Installs the logger shared by every test in the process, since only one can be installed.
fn init_test_logger() {
	static INSTALL: std::sync::Once = std::sync::Once::new();
	INSTALL.call_once(|| {
		let printer = env_logger::builder().is_test(true).build();
		let max_level = printer.filter().max(log::LevelFilter::Error);
		if log::set_boxed_logger(Box::new(TestLogger { printer })).is_ok() {
			log::set_max_level(max_level);
		}
	});
}

/// The GPU executor shared by every test in the process, since creating a device and its pipelines for each test is slow.
/// Panics if no adapter is found, since tests render on the GPU like the app does.
pub fn gpu_executor() -> <PlatformApplicationIo as ApplicationIo>::Executor {
	static GPU_EXECUTOR: LazyLock<Option<<PlatformApplicationIo as ApplicationIo>::Executor>> = LazyLock::new(|| futures::executor::block_on(PlatformApplicationIo::new()).gpu_executor().cloned());
	GPU_EXECUTOR.clone().expect(
		"Editor tests need a GPU adapter. Without a hardware GPU, install Mesa's lavapipe software Vulkan driver and point `VK_ADD_DRIVER_FILES` at its `lvp_icd.<arch>.json` (the Nix dev shell does this).",
	)
}

/// Creates application IO with the GPU executor every test shares (see [`gpu_executor`]).
fn gpu_application_io() -> PlatformApplicationIo {
	PlatformApplicationIo::new_with_executor(gpu_executor())
}

/// Runs `operation`, returning its result along with the errors it logged.
pub fn capture_logged_errors<T>(operation: impl FnOnce() -> T) -> (T, Vec<String>) {
	init_test_logger();

	CAPTURED_ERRORS.set(Some(Vec::new()));
	let result = operation();
	let errors = CAPTURED_ERRORS.take().unwrap_or_default();

	(result, errors)
}

/// Runs each task as it is spawned, dropping one that waits on something outside it.
struct BlockingSpawner;
impl Spawn for BlockingSpawner {
	fn spawn(&self, mut task: Task) {
		let _ = drive(&mut task, &Arc::new(WakeFlag(AtomicBool::new(true))));
	}
}

/// Polls `task` for as long as it wakes itself.
fn drive(task: &mut Task, woken: &Arc<WakeFlag>) -> Poll<()> {
	let waker = Waker::from(woken.clone());
	loop {
		woken.0.store(false, Ordering::Relaxed);
		if task.as_mut().poll(&mut Context::from_waker(&waker)).is_ready() {
			return Poll::Ready(());
		}
		if !woken.0.load(Ordering::Relaxed) {
			return Poll::Pending;
		}
	}
}

/// Holds spawned tasks until the test runs them, so tests can interleave async completions with other messages.
#[derive(Clone, Default)]
pub struct QueuedSpawner {
	tasks: Arc<std::sync::Mutex<std::collections::VecDeque<QueuedTask>>>,
}

struct QueuedTask {
	task: Task,
	woken: Arc<WakeFlag>,
}

/// Set when a stepped task is woken, so it is polled again only once it can make progress.
struct WakeFlag(AtomicBool);

impl std::task::Wake for WakeFlag {
	fn wake(self: Arc<Self>) {
		self.0.store(true, Ordering::Relaxed);
	}
}

impl QueuedSpawner {
	pub fn pending(&self) -> usize {
		self.tasks.lock().unwrap().len()
	}

	/// The indices of the queued tasks that were woken since they were last polled.
	pub fn runnable(&self) -> Vec<usize> {
		let tasks = self.tasks.lock().unwrap();
		(0..tasks.len()).filter(|&index| tasks[index].woken.0.load(Ordering::Relaxed)).collect()
	}

	fn take(&self, index: usize) -> Option<QueuedTask> {
		self.tasks.lock().unwrap().remove(index)
	}

	fn put_back(&self, index: usize, queued: QueuedTask) {
		self.tasks.lock().unwrap().insert(index, queued);
	}
}

/// A document store whose operations each wait for one more poll, so stepped tasks of several windows interleave at every store access.
pub struct SteppedStore(pub Arc<dyn DocumentStore>);

impl DocumentStore for SteppedStore {
	fn list(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Box::pin(async move {
			YieldOnce::default().await;
			self.0.list().await
		})
	}

	fn open(&self, key: DocumentKey) -> StoreFuture<'_, AnyContainer> {
		Box::pin(async move {
			YieldOnce::default().await;
			self.0.open(key).await
		})
	}

	fn open_existing(&self, key: DocumentKey) -> StoreFuture<'_, Option<AnyContainer>> {
		Box::pin(async move {
			YieldOnce::default().await;
			self.0.open_existing(key).await
		})
	}

	fn begin_removal(&self, key: DocumentKey) -> StoreFuture<'_, ()> {
		Box::pin(async move {
			YieldOnce::default().await;
			self.0.begin_removal(key).await
		})
	}

	fn remove(&self, key: DocumentKey) -> StoreFuture<'_, ()> {
		Box::pin(async move {
			YieldOnce::default().await;
			self.0.remove(key).await
		})
	}

	fn list_removing(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Box::pin(async move {
			YieldOnce::default().await;
			self.0.list_removing().await
		})
	}
}

/// A document store whose every operation fails, like a browser that won't store files.
pub struct UnavailableStore;

impl UnavailableStore {
	fn refuse<T: Send + 'static>() -> StoreFuture<'static, T> {
		Box::pin(async { Err(ContainerError::Backend("unavailable".into())) })
	}
}

impl DocumentStore for UnavailableStore {
	fn list(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Self::refuse()
	}

	fn open(&self, _key: DocumentKey) -> StoreFuture<'_, AnyContainer> {
		Self::refuse()
	}

	fn open_existing(&self, _key: DocumentKey) -> StoreFuture<'_, Option<AnyContainer>> {
		Self::refuse()
	}

	fn begin_removal(&self, _key: DocumentKey) -> StoreFuture<'_, ()> {
		Self::refuse()
	}

	fn remove(&self, _key: DocumentKey) -> StoreFuture<'_, ()> {
		Self::refuse()
	}

	fn list_removing(&self) -> StoreFuture<'_, Vec<DocumentKey>> {
		Self::refuse()
	}
}

/// One window's locks, each claim waiting for one more poll like a browser's lock request does.
pub struct SteppedLocks(pub MemoryLocks);

impl DocumentLocks for SteppedLocks {
	fn claim(&self, document_id: DocumentId) -> LockFuture<bool> {
		let claim = self.0.claim(document_id);
		Box::pin(async move {
			YieldOnce::default().await;
			claim.await
		})
	}

	fn claim_when_free(&self, document_id: DocumentId) -> LockFuture<bool> {
		let claim = self.0.claim_when_free(document_id);
		Box::pin(async move {
			YieldOnce::default().await;
			claim.await
		})
	}

	fn release(&self, document_id: DocumentId) {
		self.0.release(document_id);
	}

	fn hold_tab(&self) -> LockFuture<()> {
		self.0.hold_tab()
	}

	fn other_tabs_open(&self) -> LockFuture<bool> {
		self.0.other_tabs_open()
	}

	fn abandon_claim(&self, document_id: DocumentId) {
		self.0.abandon_claim(document_id);
	}
}

#[derive(Default)]
struct YieldOnce {
	yielded: bool,
}

impl Future for YieldOnce {
	type Output = ();

	fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
		if self.yielded {
			return Poll::Ready(());
		}
		self.yielded = true;
		context.waker().wake_by_ref();
		Poll::Pending
	}
}

/// What the hidden field of the text being edited on the canvas sends once it holds this text, with the caret at its end.
#[cfg(test)]
pub fn typed_text(text: &str) -> TextToolMessage {
	let end = text.encode_utf16().count() as u32;
	TextToolMessage::EditText {
		text: text.into(),
		selection: [end, end],
		composition: None,
	}
}

impl Spawn for QueuedSpawner {
	fn spawn(&self, task: Task) {
		let woken = Arc::new(WakeFlag(AtomicBool::new(true)));
		self.tasks.lock().unwrap().push_back(QueuedTask { task, woken });
	}
}

#[cfg(test)]
pub mod test_prelude {
	pub use crate::application::Editor;
	pub use crate::float_eq;
	pub use crate::messages::input_mapper::utility_types::keyboard::{Key, ModifierKeys};
	pub use crate::messages::input_mapper::utility_types::pointer::MouseKeys;
	pub use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
	pub use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
	pub use crate::messages::portfolio::ingest::utility_types::{DataTransfer, DataTransferItem, TransferData};
	pub use crate::messages::prelude::*;
	pub use crate::messages::tool::common_functionality::graph_modification_utils::{NodeGraphLayer, is_layer_fed_by_node_of_name};
	pub use crate::messages::tool::utility_types::ToolType;
	pub use crate::node_graph_executor::NodeRuntime;
	pub use crate::test_utils::{EditorTestUtils, TestGraphError, typed_text};
	pub use core::f64;
	pub use glam::{DVec2, IVec2};
	pub use graph_craft::document::DocumentNode;
	pub use graphene_std::raster::{Color, PixelGrid};
	pub use graphene_std::transform::Footprint;

	#[macro_export]
	macro_rules! float_eq {
		($left:expr, $right:expr $(,)?) => {
			match (&$left, &$right) {
				(left_val, right_val) => {
					if (*left_val - *right_val).abs() > 1e-10 {
						panic!("assertion `left == right` failed\n  left: {}\n right: {}", *left_val, *right_val)
					}
				}
			}
		};
	}
}
