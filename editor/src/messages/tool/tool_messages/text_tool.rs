#![allow(clippy::too_many_arguments)]

use super::tool_prelude::*;
use crate::application::Environment;
use crate::consts::{COLOR_OVERLAY_RED, DOUBLE_CLICK_ALLOWED_TRAVEL, DOUBLE_CLICK_MILLISECONDS, DRAG_THRESHOLD};
use crate::messages::input_mapper::utility_types::keyboard::ModifierKeys;
use crate::messages::input_mapper::utility_types::pointer::MouseKeys;
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::utility_types::document_metadata::{DocumentMetadata, LayerNodeIdentifier};
use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
use crate::messages::portfolio::fonts::utility_types::{FontCatalog, FontCatalogStyle};
use crate::messages::tool::common_functionality::auto_panning::AutoPanning;
use crate::messages::tool::common_functionality::color_selector::{
	ToolColorOptions, apply_fill_only_color_pick, apply_fill_only_enabled, refresh_slot_working_color, selection_changed_since_last_sync, solid, sync_fill_only,
};
use crate::messages::tool::common_functionality::graph_modification_utils;
use crate::messages::tool::common_functionality::resize::{Resize, viewport_zoom, window_aligned_transform};
use crate::messages::tool::common_functionality::snap_session::{Drawn, Moving, PointOptions, SnapView, snapping_hints};
use crate::messages::tool::common_functionality::text_editing::{CaretKey, TextEditor};
use crate::messages::tool::common_functionality::transformation_cage::*;
use crate::messages::tool::common_functionality::utility_functions::text_bounding_box;
use crate::messages::tool::utility_types::ToolRefreshOptions;
use graph_craft::application_io::resource::{Resource, ResourceHash, ResourceId};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graphene_std::color::SRGBA8;
use graphene_std::renderer::Quad;
use graphene_std::text::{Font, TextAlign, TypesettingConfig, lines_clipping};
use graphene_std::vector::style::FillChoice;
use graphene_std::{Color, NodeParameter};

#[derive(Default, ExtractField)]
pub struct TextTool {
	fsm_state: TextToolFsmState,
	tool_data: TextToolData,
	options: TextOptions,
}

pub struct TextOptions {
	font: Font,
	font_size: f64,
	letter_spacing: f64,
	letter_tilt: f64,
	fill: ToolColorOptions,
	align: TextAlign,
	/// Set of layers we last synced from, used to detect real selection changes vs. internal node toggles.
	last_synced_selection: Vec<LayerNodeIdentifier>,
}

impl Default for TextOptions {
	fn default() -> Self {
		Self {
			font: Font::new(graphene_std::consts::DEFAULT_FONT_FAMILY.into(), graphene_std::consts::DEFAULT_FONT_STYLE.into()),
			font_size: 24.,
			letter_spacing: 0.,
			letter_tilt: 0.,
			fill: ToolColorOptions::new_enabled(),
			align: TextAlign::default(),
			last_synced_selection: Vec::new(),
		}
	}
}

#[impl_message(Message, ToolMessage, Text)]
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum TextToolMessage {
	// Standard messages
	Abort,
	SwitchedToAnotherTool,
	WorkingColorChanged,
	Overlays {
		context: OverlayContext,
	},

	// Tool-specific messages
	BlinkCaret,
	DragStart,
	DragStop,
	/// Draws the text being edited, which stays when other overlays are hidden.
	EditedTextOverlays {
		context: OverlayContext,
	},
	EditSelected {
		double_clicked: bool,
	},
	/// The hidden field that takes what's typed changed, with positions counted in UTF-16 code units.
	EditText {
		text: String,
		selection: [u32; 2],
		composition: Option<[u32; 2]>,
	},
	FinishEditing,
	FocusText {
		focused: bool,
	},
	Interact,
	MoveCaret {
		key: CaretKey,
		modifiers: ModifierKeys,
	},
	PointerMove {
		center: Key,
		lock_ratio: Key,
	},
	PointerOutsideViewport {
		center: Key,
		lock_ratio: Key,
	},
	SelectionChanged,
	TextChange {
		new_text: String,
		is_left_or_right_click: bool,
	},
	UpdateBounds {
		new_text: String,
	},
	UpdateOptions {
		options: TextOptionsUpdate,
	},
	RefreshEditingFontData {
		hash: ResourceHash,
	},
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum TextOptionsUpdate {
	FillColor(FillChoice),
	FillEnabled(bool),
	Font { font: Font },
	FontSize(f64),
	Align(TextAlign),
	WorkingColorsChanged,
}

impl ToolMetadata for TextTool {
	fn icon_name(&self) -> String {
		"VectorTextTool".into()
	}
	fn tooltip_label(&self) -> String {
		"Text Tool".into()
	}
	fn tooltip_description(&self) -> String {
		"Places and edits text. Click to type a line that grows as you write, or drag a box to wrap text within a fixed width.".into()
	}
	fn tool_type(&self) -> crate::messages::tool::utility_types::ToolType {
		ToolType::Text
	}
}

impl ToolEditTarget for TextTool {
	fn edit_target(&self) -> EditTarget {
		EditTarget::proto_node(graphene_std::text::text::IDENTIFIER, Insertion::Never)
	}

	fn uncommitted_text(&self) -> Option<(Option<NodeId>, &str)> {
		(self.fsm_state == TextToolFsmState::Editing).then_some((self.tool_data.text_node, &self.tool_data.new_text))
	}
}

impl ToolGuideGrabbing for TextTool {}

impl ToolContextMenu for TextTool {
	fn context_menu_available(&self) -> bool {
		matches!(self.fsm_state, TextToolFsmState::Ready)
	}
}

fn create_text_widgets(tool: &TextTool, font_catalog: &FontCatalog, document: &DocumentMessageHandler) -> Vec<WidgetInstance> {
	let text_node_id = can_edit_selected(document).and_then(|layer| graph_modification_utils::get_text_id(layer, &document.network_interface));

	let apply_font = move |font: Font| -> Message {
		match text_node_id {
			Some(node_id) => {
				let resource_id = ResourceId::new();
				Message::Batched {
					messages: Box::new([
						DocumentMessage::Resource(ResourceMessage::AddFont { resource_id, font }).into(),
						NodeGraphMessage::SetInputValue {
							node_id,
							input_index: graphene_std::text::text::FontInput::INDEX,
							value: TaggedValue::Resource(resource_id).into(),
						}
						.into(),
					]),
				}
			}
			None => TextToolMessage::UpdateOptions {
				options: TextOptionsUpdate::Font { font },
			}
			.into(),
		}
	};
	let commit_font = move |new_font: Font| -> Message {
		match text_node_id {
			Some(_) => DeferMessage::AfterGraphRun {
				messages: vec![apply_font(new_font), DocumentMessage::AddTransaction.into()],
			}
			.into(),
			None => apply_font(new_font),
		}
	};

	let font = DropdownInput::new(vec![
		font_catalog
			.iter()
			.map(|family| {
				let current_font = &tool.options.font;
				let FontCatalogStyle { weight, italic, .. } = FontCatalogStyle::from_named_style(&current_font.font_style, "");
				let new_font = Font::new(family.name.clone(), family.closest_style(weight, italic).to_named_style());
				let commit_only_font = new_font.clone();

				MenuListEntry::new(family.name.clone())
					.label(family.name.clone())
					.font(family.closest_style(400, false).preview_url(&family.name))
					.on_update(move |_| apply_font(new_font.clone()))
					.on_commit(move |_| commit_font(commit_only_font.clone()))
			})
			.collect::<Vec<_>>(),
	])
	.selected_index(font_catalog.iter().position(|family| family.name == tool.options.font.font_family).map(|i| i as u32))
	.virtual_scrolling(true)
	.tooltip_label("Font Family")
	.tooltip_description("The typeface for new text. With a single text layer selected, it changes that layer too.")
	.widget_instance();

	let style = DropdownInput::new({
		font_catalog
			.iter()
			.find(|family| family.name == tool.options.font.font_family)
			.map(|family| {
				let build_entry = |style: &FontCatalogStyle| {
					let font_style = style.to_named_style();
					let new_font = Font::new(tool.options.font.font_family.clone(), font_style.clone());

					let new_font_for_commit = new_font.clone();

					MenuListEntry::new(font_style.clone())
						.label(font_style)
						.on_update(move |_| apply_font(new_font.clone()))
						.on_commit(move |_| commit_font(new_font_for_commit.clone()))
				};

				vec![
					family.styles.iter().filter(|style| !style.italic).map(build_entry).collect::<Vec<_>>(),
					family.styles.iter().filter(|style| style.italic).map(build_entry).collect::<Vec<_>>(),
				]
			})
			.filter(|styles| !styles.is_empty())
			.unwrap_or_default()
	})
	.selected_index(
		font_catalog
			.iter()
			.find(|family| family.name == tool.options.font.font_family)
			.and_then(|family| {
				let not_italic = family.styles.iter().filter(|style| !style.italic);
				let italic = family.styles.iter().filter(|style| style.italic);
				not_italic
					.chain(italic)
					.position(|style| Some(style) == font_catalog.find_font_style_in_catalog(&tool.options.font).as_ref())
			})
			.map(|i| i as u32),
	)
	.tooltip_label("Font Style")
	.tooltip_description("The weight and italic variant of the font family. With a single text layer selected, it changes that layer too.")
	.widget_instance();

	let size = NumberInput::new(Some(tool.options.font_size))
		.unit(" px")
		.label("Size")
		.tooltip_label("Font Size")
		.tooltip_description("How large the text is, measured as the font's em size in document units. With a single text layer selected, it changes that layer too.")
		.int()
		.min(1.)
		.max((1_u64 << f64::MANTISSA_DIGITS) as f64)
		.on_update(|number_input: &NumberInput| {
			TextToolMessage::UpdateOptions {
				options: TextOptionsUpdate::FontSize(number_input.value.unwrap()),
			}
			.into()
		})
		.widget_instance();
	let align_entries = RadioEntryData::list_from_choice_type(|align| {
		TextToolMessage::UpdateOptions {
			options: TextOptionsUpdate::Align(align),
		}
		.into()
	});
	let align = RadioInput::new(align_entries).selected_index(Some(tool.options.align as u32)).widget_instance();
	vec![
		font,
		Separator::new(SeparatorStyle::Related).widget_instance(),
		style,
		Separator::new(SeparatorStyle::Related).widget_instance(),
		size,
		Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		align,
	]
}

impl ToolRefreshOptions for TextTool {
	fn refresh_options(&self, responses: &mut VecDeque<Message>) {
		// Defer to the SelectionChanged handler which has document context, required for the font/style
		// dropdowns to bind to the selected text layer's node graph inputs
		responses.add(TextToolMessage::SelectionChanged);
	}
}

impl TextTool {
	fn send_layout(&self, responses: &mut VecDeque<Message>, layout_target: LayoutTarget, font_catalog: &FontCatalog, document: &DocumentMessageHandler) {
		responses.add(LayoutMessage::SendLayout {
			layout: self.layout(font_catalog, document),
			layout_target,
		});
	}

	fn layout(&self, font_catalog: &FontCatalog, document: &DocumentMessageHandler) -> Layout {
		let mut widgets = vec![
			ColorInput::new(FillChoice::<SRGBA8>::from(self.options.fill.fill_choice.as_ref().unwrap_or(&FillChoice::None)))
				.mixed(self.options.fill.fill_choice.is_none())
				.narrow(true)
				.tooltip_label("Text Color")
				.tooltip_description("Fills the selected layers with this color, or with nothing selected, sets the primary working color used for new text.")
				.on_update(|color: &ColorInput| {
					TextToolMessage::UpdateOptions {
						options: TextOptionsUpdate::FillColor(FillChoice::from(&color.value)),
					}
					.into()
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
		];

		widgets.extend(create_text_widgets(self, font_catalog, document));

		Layout(vec![LayoutGroup::row(widgets)])
	}
}

#[message_handler_data]
impl<'a> MessageHandler<ToolMessage, &mut ToolActionMessageContext<'a>> for TextTool {
	fn process_message(&mut self, message: ToolMessage, responses: &mut VecDeque<Message>, context: &mut ToolActionMessageContext<'a>) {
		// Switching to another tool resets the fill color so the next activation starts from the working color
		if matches!(&message, ToolMessage::Text(TextToolMessage::SwitchedToAnotherTool)) {
			self.options.fill.fill_choice = Some(solid(context.global_tool_data.primary_color));
			return;
		}

		if context.fonts.font_catalog.is_empty() {
			responses.add_front(FontsMessage::LoadCatalog);
		}

		let options = match message {
			ToolMessage::Text(TextToolMessage::UpdateOptions { options }) => options,
			ToolMessage::Text(TextToolMessage::SelectionChanged) => {
				if let Some(layer) = can_edit_selected(context.document)
					&& let Some((_, font_id, typesetting)) = graph_modification_utils::get_text(layer, &context.document.network_interface)
				{
					self.options.align = typesetting.align;
					self.options.font_size = typesetting.font_size;
					self.options.font = font_id.and_then(|id| context.fonts.id_font(&context.document.resources, id)).unwrap_or_default();
					if self.fsm_state == TextToolFsmState::Editing
						&& self.tool_data.new_layer.is_none()
						&& self.tool_data.layer == layer
						&& let Some(editing_text) = self.tool_data.editing_text.as_mut()
					{
						editing_text.typesetting.align = typesetting.align;
						editing_text.typesetting.font_size = typesetting.font_size;
						if let Some(editor) = &mut self.tool_data.editor {
							editor.restyle(&editing_text.font, editing_text.typesetting);
							responses.add(OverlaysMessage::Draw);
						}
						if let Some(hash) = font_id.and_then(|id| context.document.resources.registry.hash(&id))
							&& hash != editing_text.font.hash()
						{
							responses.add(TextToolMessage::RefreshEditingFontData { hash });
						}
					}
				}

				// The font may only have a known download once the catalog has loaded, which refreshes the tool's options
				if self.fsm_state == TextToolFsmState::Editing
					&& let Some(new_layer) = &self.tool_data.new_layer
				{
					responses.add(FontsMessage::Load { font: new_layer.font.clone() });
				}

				// Only sync from a text selection; reading a non-text layer's fill would pollute the swatch
				let selection_changed = selection_changed_since_last_sync(&mut self.options.last_synced_selection, context.document);
				if can_edit_selected(context.document).is_some() {
					sync_fill_only(&mut self.options.fill, true, context.global_tool_data.primary_color, context.document, selection_changed);
				} else if selection_changed {
					self.options.fill.fill_choice = Some(solid(context.global_tool_data.primary_color));
					self.options.fill.tracks_working_color = true;
				}
				// Text tool has no fill checkbox; keep enabled so new text never starts with `None`
				self.options.fill.enabled = Some(true);

				self.send_layout(responses, LayoutTarget::ToolOptions, &context.fonts.font_catalog, context.document);
				return;
			}
			_ => {
				let previous_state = self.fsm_state;
				self.fsm_state.process_event(message, &mut self.tool_data, context, &self.options, responses, true);

				// However a placement or a resize ends, its snapping gesture ends with it
				let in_gesture = matches!(previous_state, TextToolFsmState::Placing | TextToolFsmState::ResizingBounds);
				if in_gesture && self.fsm_state != previous_state {
					context.snap_session.end_gesture();
					responses.add(OverlaysMessage::Draw);
				}

				// What the pointer woke on its way to the text is of no more use while it is edited
				if self.fsm_state == TextToolFsmState::Editing && previous_state != TextToolFsmState::Editing {
					context.snap_session.sleep_all();
					responses.add(OverlaysMessage::Draw);
				}
				return;
			}
		};
		match options {
			TextOptionsUpdate::Font { font } => {
				// The control bar font/style menus go through `SetInputValue` directly when a text layer is selected, so this
				// arm only fires when no layer is selected (control bar font is just the default for the next-created text).
				self.options.font = font;
			}
			TextOptionsUpdate::FontSize(font_size) => {
				self.options.font_size = font_size;
				if let Some(editing_text) = self.tool_data.editing_text.as_mut() {
					editing_text.typesetting.font_size = font_size;
				}
				if let Some(layer) = can_edit_selected(context.document)
					&& let Some(node_id) = graph_modification_utils::get_text_id(layer, &context.document.network_interface)
				{
					responses.add(NodeGraphMessage::SetInputValue {
						node_id,
						input_index: graphene_std::text::text::SizeInput::INDEX,
						value: TaggedValue::Number(font_size).into(),
					});
				}
			}
			TextOptionsUpdate::Align(align) => {
				self.options.align = align;
				if let Some(editing_text) = self.tool_data.editing_text.as_mut() {
					editing_text.typesetting.align = align;
				}
				if let Some(layer) = can_edit_selected(context.document)
					&& let Some(node_id) = graph_modification_utils::get_text_id(layer, &context.document.network_interface)
				{
					responses.add(NodeGraphMessage::SetInputValue {
						node_id,
						input_index: graphene_std::text::text::AlignInput::INDEX,
						value: TaggedValue::TextAlign(align).into(),
					});
				}
			}
			TextOptionsUpdate::FillColor(fill_choice) => {
				// Text fill is bound to the primary working color (no swap concept).
				apply_fill_only_color_pick(&mut self.options.fill, fill_choice, true, context.document, responses);
			}
			TextOptionsUpdate::FillEnabled(enabled) => {
				apply_fill_only_enabled(&mut self.options.fill, enabled, context.global_tool_data.primary_color, context.document, responses);
			}
			TextOptionsUpdate::WorkingColorsChanged => {
				refresh_slot_working_color(&mut self.options.fill, context.global_tool_data.primary_color, context.document);
			}
		}

		self.send_layout(responses, LayoutTarget::ToolOptions, &context.fonts.font_catalog, context.document);
	}

	fn actions(&self) -> ActionList {
		match self.fsm_state {
			TextToolFsmState::Ready => actions!(TextToolMessageDiscriminant;
				DragStart,
				EditSelected,
				PointerOutsideViewport,
				PointerMove,
			),
			TextToolFsmState::Editing if self.tool_data.editor.is_some() => actions!(TextToolMessageDiscriminant;
				DragStart,
				DragStop,
				PointerMove,
				Abort,
			),
			TextToolFsmState::Editing => actions!(TextToolMessageDiscriminant;
				Abort,
			),
			TextToolFsmState::Placing | TextToolFsmState::Selecting => actions!(TextToolMessageDiscriminant;
				DragStop,
				Abort,
				PointerMove,
				PointerOutsideViewport,
			),
			TextToolFsmState::ResizingBounds => actions!(TextToolMessageDiscriminant;
				DragStop,
				Abort,
				PointerMove,
				PointerOutsideViewport,
			),
		}
	}
}

impl ToolTransition for TextTool {
	fn event_to_message_map(&self) -> EventToMessageMap {
		EventToMessageMap {
			canvas_transformed: None,
			selection_changed: Some(TextToolMessage::SelectionChanged.into()),
			graph_changed: None,
			tool_abort: Some(TextToolMessage::Abort.into()),
			switched_to_another_tool: Some(TextToolMessage::SwitchedToAnotherTool.into()),
			working_color_changed: Some(TextToolMessage::WorkingColorChanged.into()),
			overlay_provider: Some(|context| TextToolMessage::Overlays { context }.into()),
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum TextToolFsmState {
	/// The tool is ready to place or edit text.
	#[default]
	Ready,
	/// The user is typing into text on the canvas.
	Editing,
	/// The user is dragging to create a new text area.
	Placing,
	/// A press on existing text selects all on release or starts a range once dragged.
	Selecting,
	/// The user is dragging to resize the text area.
	ResizingBounds,
}

#[derive(Clone, Debug)]
pub struct EditingText {
	text: String,
	font: Resource,
	typesetting: TypesettingConfig,
	color: Option<Color>,
	transform: DAffine2,
}

#[derive(Clone, Debug, Copy)]
struct ResizingLayer {
	id: LayerNodeIdentifier,
	/// The value of the layer's Transform node at the start of the transformation.
	original_transform: DAffine2,
}

/// Where new text is being typed, which gets a layer once that's finished.
#[derive(Clone, Debug)]
struct NewTextLayer {
	font: Font,
	transform_to_document: DAffine2,
}

/// Counts the presses made in quick succession at one place, like those of a double-click.
#[derive(Clone, Copy, Debug, Default)]
struct RepeatedPresses {
	time: f64,
	position: DVec2,
	count: u32,
}

impl RepeatedPresses {
	fn next(self, input: &InputPreprocessorMessageHandler) -> Self {
		let (time, position) = (input.pointer_down_time(), input.mouse.position);
		let repeated = time - self.time <= DOUBLE_CLICK_MILLISECONDS as f64 && position.distance(self.position) <= DOUBLE_CLICK_ALLOWED_TRAVEL;
		let count = if repeated { self.count + 1 } else { 1 };
		Self { time, position, count }
	}
}

#[derive(Clone, Debug, Default)]
struct TextToolData {
	/// The document that the text being edited belongs to, which may be closed from another window.
	document_id: Option<DocumentId>,
	layer: LayerNodeIdentifier,
	/// The 'Text' node being edited, or none for a new layer. Someone else in the session may take it from the layer meanwhile.
	text_node: Option<NodeId>,
	/// Set while editing text that has yet to be given a layer.
	new_layer: Option<NewTextLayer>,
	editing_text: Option<EditingText>,
	new_text: String,
	/// Set while editing text on the web, where this tool draws it and handles the pointer. The desktop app's interface does both itself.
	editor: Option<TextEditor>,
	presses: RepeatedPresses,
	drag_start: DVec2,
	resize: Resize,
	auto_panning: AutoPanning,
	// Since the overlays must be drawn without knowledge of the inputs
	cached_resize_bounds: [DVec2; 2],
	bounding_box_manager: Option<BoundingBoxManager>,
	// TODO: Handle multiple layers in the future
	layer_dragging: Option<ResizingLayer>,
}

impl TextToolData {
	/// Whether what's being typed still has a place in the document.
	fn has_target(&self, document: &DocumentMessageHandler, document_id: DocumentId) -> bool {
		if self.document_id != Some(document_id) {
			return false;
		}
		if self.new_layer.is_some() {
			return true;
		}

		document.metadata().layer_exists(self.layer)
			&& self.text_node.is_some()
			&& graph_modification_utils::get_text_id(self.layer, &document.network_interface) == self.text_node
			&& graph_modification_utils::has_editable_text(self.layer, &document.network_interface)
	}

	/// The transform from the space of the text being edited to the viewport.
	fn editing_transform(&self, document: &DocumentMessageHandler) -> DAffine2 {
		let metadata = document.metadata();
		match &self.new_layer {
			Some(new_layer) => metadata.document_to_viewport * new_layer.transform_to_document,
			// The text is hidden while editing, so the layer's rendered transform metadata is absent; read the Transform node so the overlay tracks placement
			None => metadata.transform_to_viewport_with_first_transform_node_if_group(self.layer, &document.network_interface),
		}
	}

	/// Where the pointer is in the space of the text being edited.
	fn pointer_in_text(&self, document: &DocumentMessageHandler, position: DVec2) -> DVec2 {
		self.editing_transform(document).inverse().transform_point2(position)
	}

	/// Selects in the hidden field what's selected on the canvas.
	fn send_selection(&self, responses: &mut VecDeque<Message>) {
		if let Some(editor) = &self.editor {
			let [anchor, focus] = editor.field_selection();
			responses.add(FrontendMessage::UpdateCanvasTextFieldSelection { anchor, focus });
			responses.add(OverlaysMessage::Draw);
		}
	}

	/// Closes the text's editor and puts what was typed into the document as one undo step, or none if nothing changed.
	fn finish_editing(&mut self, document: &DocumentMessageHandler, document_id: DocumentId, responses: &mut VecDeque<Message>) -> TextToolFsmState {
		let has_target = self.has_target(document, document_id);
		self.remove_textbox(responses);
		if self.editor.take().is_some() {
			responses.add(BroadcastMessage::UnsubscribeEvent {
				on: EventMessage::AnimationFrame,
				send: Box::new(TextToolMessage::BlinkCaret.into()),
			});
			responses.add(OverlaysMessage::Draw);
		}

		let text = std::mem::take(&mut self.new_text);
		let new_layer = self.new_layer.take();
		let Some(editing_text) = self.editing_text.take() else { return TextToolFsmState::Ready };

		if let Some(new_layer) = new_layer {
			if has_target && !text.is_empty() {
				self.add_layer(text, new_layer, editing_text, document, responses);
			}
			return TextToolFsmState::Ready;
		}

		if let Some(text_id) = self.text_node.filter(|_| has_target)
			&& (text.is_empty() || text != editing_text.text)
		{
			responses.add(DocumentMessage::StartTransaction);
			responses.add(DocumentMessage::NameInteraction { action: "Edited Text".into() });
			if text.is_empty() {
				responses.add(NodeGraphMessage::DeleteNodes {
					node_ids: vec![self.layer.to_node()],
					delete_children: true,
				});
			} else {
				responses.add(NodeGraphMessage::SetInput {
					input_connector: InputConnector::node(text_id, graphene_std::text::text::TextInput),
					input: NodeInput::value(TaggedValue::String(text), false),
				});
			}
			responses.add(DocumentMessage::EndTransaction);
		}

		// Shows the artwork's text again
		responses.add(NodeGraphMessage::RunDocumentGraph);
		TextToolFsmState::Ready
	}

	fn add_layer(&mut self, text: String, new_layer: NewTextLayer, editing_text: EditingText, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
		self.layer = LayerNodeIdentifier::new_unchecked(NodeId::new());

		responses.add(DocumentMessage::StartTransaction);
		responses.add(DocumentMessage::NameInteraction { action: "Added Text".into() });
		responses.add(GraphOperationMessage::NewTextLayer {
			id: self.layer.to_node(),
			text,
			font: new_layer.font,
			typesetting: editing_text.typesetting,
			parent: document.new_layer_parent(true),
			insert_index: 0,
		});
		responses.add(GraphOperationMessage::FillColorSet {
			layer: self.layer,
			color: editing_text.color,
		});
		responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![self.layer.to_node()] });
		// The canvas may have been panned or zoomed while typing
		responses.add(GraphOperationMessage::TransformSet {
			layer: self.layer,
			transform: document.metadata().document_to_viewport * new_layer.transform_to_document,
			transform_in: TransformIn::Viewport,
			skip_rerender: false,
		});
		responses.add(DocumentMessage::EndTransaction);
		responses.add(NodeGraphMessage::RunDocumentGraph);
	}

	fn show_textbox(&mut self, selection_start: Option<DVec2>, environment: Environment, time: u64, responses: &mut VecDeque<Message>) {
		if let Some(editing_text) = self.editing_text.as_ref() {
			if environment.is_web() {
				self.editor = Some(TextEditor::new(&editing_text.text, &editing_text.font, editing_text.typesetting, time));
				responses.add(FrontendMessage::DisplayCanvasTextField { text: editing_text.text.clone() });
				responses.add(BroadcastMessage::SubscribeEvent {
					on: EventMessage::AnimationFrame,
					send: Box::new(TextToolMessage::BlinkCaret.into()),
				});
				self.send_selection(responses);
				return;
			}

			let font_data = editing_text.font.as_ref().to_vec().into();
			responses.add(FrontendMessage::DisplayEditableTextbox {
				text: editing_text.text.clone(),
				selection_start: selection_start.map(|point| point.to_array()),
				line_height_ratio: editing_text.typesetting.line_height_ratio,
				font_size: editing_text.typesetting.font_size,
				letter_spacing: editing_text.typesetting.letter_spacing,
				letter_tilt: editing_text.typesetting.letter_tilt,
				color: editing_text.color.unwrap_or(Color::BLACK).into(),
				font_data,
				transform: editing_text.transform.to_cols_array(),
				max_width: editing_text.typesetting.max_width,
				max_height: editing_text.typesetting.max_height,
				align: editing_text.typesetting.align,
			});
		}
	}

	fn remove_textbox(&self, responses: &mut VecDeque<Message>) {
		// Check if DisplayRemoveEditableTextbox is already in the responses queue
		let has_remove_textbox = responses.iter().any(|msg| matches!(msg, Message::Frontend(FrontendMessage::DisplayRemoveEditableTextbox)));
		responses.add(FrontendMessage::DisplayRemoveEditableTextbox);

		if has_remove_textbox {
			responses.add(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() });
		}
	}

	fn load_layer_text_node(
		&mut self,
		document: &DocumentMessageHandler,
		fonts: &FontsMessageHandler,
		resource_storage: &ResourceStorageMessageHandler,
		responses: &mut VecDeque<Message>,
	) -> Option<()> {
		let transform = document.metadata().transform_to_viewport(self.layer);
		let color = graph_modification_utils::get_fill_color(self.layer, &document.network_interface).unwrap_or(Color::BLACK);
		let (text, font_id, typesetting) = graph_modification_utils::get_text(self.layer, &document.network_interface)?;
		let font = fonts.get_resource_or_queue_load(font_id.and_then(|id| document.resources.registry.hash(&id)), resource_storage, responses);
		// Fields hold line breaks only in this form
		let text = text.replace("\r\n", "\n").replace('\r', "\n");
		self.new_text.clone_from(&text);
		self.editing_text = Some(EditingText {
			text,
			font,
			typesetting,
			color: Some(color),
			transform,
		});
		Some(())
	}

	fn start_editing_layer(
		&mut self,
		layer: LayerNodeIdentifier,
		selection_start: Option<DVec2>,
		document: &DocumentMessageHandler,
		document_id: DocumentId,
		fonts: &FontsMessageHandler,
		resource_storage: &ResourceStorageMessageHandler,
		environment: Environment,
		time: u64,
		responses: &mut VecDeque<Message>,
	) -> TextToolFsmState {
		if layer == LayerNodeIdentifier::ROOT_PARENT {
			log::error!("Cannot edit ROOT_PARENT in TextTooLData")
		}

		self.document_id = Some(document_id);
		self.layer = layer;
		self.text_node = graph_modification_utils::get_text_id(layer, &document.network_interface);
		self.new_layer = None;
		if self.load_layer_text_node(document, fonts, resource_storage, responses).is_none() {
			return TextToolFsmState::Ready;
		}

		self.show_textbox(selection_start, environment, time, responses);
		responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![self.layer.to_node()] });
		// Renders the artwork without this text while it's edited. The document keeps the text, so undo, saving, and others in the session never get it blank.
		responses.add(NodeGraphMessage::RunDocumentGraph);
		TextToolFsmState::Editing
	}

	fn new_text(
		&mut self,
		document: &DocumentMessageHandler,
		document_id: DocumentId,
		editing_text: EditingText,
		font: Font,
		environment: Environment,
		time: u64,
		responses: &mut VecDeque<Message>,
	) -> TextToolFsmState {
		self.document_id = Some(document_id);
		self.new_text = String::new();
		self.text_node = None;
		self.new_layer = Some(NewTextLayer {
			font: font.clone(),
			transform_to_document: document.metadata().document_to_viewport.inverse() * editing_text.transform,
		});
		self.editing_text = Some(editing_text);

		self.show_textbox(None, environment, time, responses);
		responses.add(FontsMessage::Load { font });
		TextToolFsmState::Editing
	}

	/// The same transformed frame governs the hover outline, snapping and which layer a press edits.
	fn text_at(document: &DocumentMessageHandler, position: DVec2) -> Option<(LayerNodeIdentifier, Quad)> {
		let metadata = document.metadata();
		let network = &document.network_interface;
		let hit = |layer, frame: DAffine2| {
			let quad = metadata.transform_to_viewport(layer) * frame * Quad::from_box([DVec2::ZERO, DVec2::ONE]);
			(quad.contains(position) && network.is_layer_visible(layer) && !network.selected_nodes().layer_locked(layer, network)).then_some((layer, quad))
		};

		// Only walk the layer tree to decide the stacking order of overlapping text frames.
		let mut hits = metadata.text_frames.iter().filter_map(|(&layer, &frame)| hit(layer, frame));
		let first = hits.next()?;
		if hits.next().is_none() {
			return Some(first);
		}
		metadata.all_layers().find_map(|layer| hit(layer, *metadata.text_frames.get(&layer)?))
	}
}

const TEXT_BOX_DASH: f64 = 7.;
const TEXT_BOX_DASH_GAP: f64 = 5.;

/// Outlines the box of text that's hovered, selected, being edited, or being dragged out.
fn outline_text_box(overlay_context: &mut OverlayContext, text_box: Quad) {
	overlay_context.dashed_quad(text_box, None, None, Some(TEXT_BOX_DASH), Some(TEXT_BOX_DASH_GAP), None);
}

/// Outlines the box of the text being edited, unless it's empty.
fn outline_edited_text(overlay_context: &mut OverlayContext, transform: DAffine2, size: DVec2) {
	if size.x != 0. && size.y != 0. {
		outline_text_box(overlay_context, transform * Quad::from_box([DVec2::ZERO, size]));
	}
}

fn can_edit_selected(document: &DocumentMessageHandler) -> Option<LayerNodeIdentifier> {
	let selected_nodes = document.network_interface.selected_nodes();
	let mut selected_layers = selected_nodes.selected_layers(document.metadata());
	let layer = selected_layers.next()?;

	// Check that only one layer is selected
	if selected_layers.next().is_some() {
		return None;
	}

	// Detect text layers by the presence of a Text proto node in the chain, not via `metadata().is_text_layer()` which is
	// populated lazily by the renderer after `RunDocumentGraph`. A freshly created text layer's `text_frames` entry isn't
	// available yet when SelectionChanged fires, so the metadata check would incorrectly classify it as non-text.
	graph_modification_utils::get_text_id(layer, &document.network_interface)?;

	Some(layer)
}

impl Fsm for TextToolFsmState {
	type ToolData = TextToolData;
	type ToolOptions = TextOptions;

	fn transition(
		self,
		event: ToolMessage,
		tool_data: &mut Self::ToolData,
		transition_data: &mut ToolActionMessageContext,
		tool_options: &Self::ToolOptions,
		responses: &mut VecDeque<Message>,
	) -> Self {
		let ToolActionMessageContext {
			document,
			document_id,
			global_tool_data,
			input,
			fonts,
			resource_storage,
			environment,
			viewport,
			snap_session,
			..
		} = transition_data;
		let (environment, time) = (*environment, input.time);

		let ToolMessage::Text(event) = event else { return self };
		match (self, event) {
			(TextToolFsmState::Editing, TextToolMessage::EditedTextOverlays { context: mut overlay_context }) => {
				if !tool_data.has_target(document, *document_id) {
					return tool_data.finish_editing(document, *document_id, responses);
				}

				let transform = tool_data.editing_transform(document);
				let Some(editor) = &mut tool_data.editor else {
					responses.add(FrontendMessage::DisplayEditableTextboxTransform { transform: transform.to_cols_array() });
					return self;
				};
				// The box goes beneath the text, since its edge would cover the caret at the end of the longest line
				if overlay_context.visibility_settings.all() {
					outline_edited_text(&mut overlay_context, transform, editor.size());
				}
				let color = tool_data.editing_text.as_ref().and_then(|editing_text| editing_text.color).unwrap_or(Color::BLACK);
				editor.draw(&mut overlay_context, transform, &SRGBA8::from(color).to_css_hex(), time);

				let (position, height) = editor.field_placement(transform, viewport.size().into_dvec2());
				responses.add(FrontendMessage::UpdateCanvasTextFieldPosition {
					position: position.to_array(),
					height,
				});
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::Overlays { context: mut overlay_context }) => {
				// The box is already drawn if this tool also draws the text
				if tool_data.editor.is_none()
					&& let Some(editing_text) = &tool_data.editing_text
				{
					let size = graphene_std::text::bounding_box(&tool_data.new_text, &editing_text.font, editing_text.typesetting, false);
					outline_edited_text(&mut overlay_context, tool_data.editing_transform(document), size);
				}

				TextToolFsmState::Editing
			}
			(_, TextToolMessage::Overlays { context: mut overlay_context }) => {
				if matches!(self, Self::Placing) {
					outline_text_box(&mut overlay_context, Quad::from_box(tool_data.cached_resize_bounds));
				}

				let hovered = if self == Self::Ready && overlay_context.visibility_settings.hover_outline() {
					TextToolData::text_at(document, input.mouse.position)
				} else {
					None
				};
				// TODO: implement bounding box for multiple layers
				let selected = document.network_interface.selected_nodes();
				let mut all_layers = selected.selected_visible_and_unlocked_layers(&document.network_interface);
				let layer = all_layers.find(|&layer| document.metadata().is_text_layer(layer));

				// The transform cage below has its own outline
				let hovered = hovered.filter(|&(hovered, _)| layer != Some(hovered) || !overlay_context.visibility_settings.transform_cage());
				if let Some((layer, frame)) = hovered {
					overlay_context.follow_layer(layer, document.metadata().transform_to_viewport(layer), move |context, movement| {
						outline_text_box(context, movement * frame);
					});
				}

				let bounds = layer.map(|layer| text_bounding_box(layer, document, fonts, resource_storage, responses));
				let layer_transform = layer.map(|layer| document.metadata().transform_to_viewport(layer)).unwrap_or(DAffine2::IDENTITY);

				if layer.is_none() || bounds.is_none() || layer_transform.matrix2.determinant() == 0. {
					tool_data.bounding_box_manager.take();
					return self;
				}

				if overlay_context.visibility_settings.transform_cage() {
					if let Some((layer, bounds)) = layer.zip(bounds) {
						let bounding_box_manager = tool_data.bounding_box_manager.get_or_insert(BoundingBoxManager::default());
						bounding_box_manager.bounds = [bounds.0[0], bounds.0[2]];
						bounding_box_manager.transform = layer_transform;

						let is_clipped = graph_modification_utils::get_text(layer, &document.network_interface).is_some_and(|(text, font_id, typesetting)| {
							let font_resource = fonts.get_resource_or_queue_load(font_id.and_then(|id| document.resources.registry.hash(&id)), resource_storage, responses);
							lines_clipping(text.as_str(), &font_resource, typesetting)
						});

						let cage = bounding_box_manager.clone();
						// Resizing changes the layer's position and the size of its text together, so both are taken from the render that's shown
						overlay_context.with_rendered_layers(move |context, rendered| {
							let (transform, bounds) = rendered.text_box(layer).unwrap_or((layer_transform, bounds));
							let text_box = transform * bounds;
							outline_text_box(context, text_box);
							// The bottom of the box is red if text is clipped
							if is_clipped {
								context.dashed_polygon_side(&text_box.0, 2, COLOR_OVERLAY_RED, 3., TEXT_BOX_DASH, TEXT_BOX_DASH_GAP);
							}
							let mut cage = BoundingBoxManager {
								bounds: [bounds.0[0], bounds.0[2]],
								transform,
								..cage.clone()
							};
							cage.render_overlays(context, false);
						});
					}
				} else {
					tool_data.bounding_box_manager.take();
				}

				self
			}
			(state, TextToolMessage::EditSelected { double_clicked }) => {
				if state == TextToolFsmState::Editing {
					let finished = tool_data.finish_editing(document, *document_id, responses);
					responses.add(TextToolMessage::EditSelected { double_clicked });
					return finished;
				}
				if let Some(layer) = can_edit_selected(document) {
					snap_session.forget();
					let started = tool_data.start_editing_layer(layer, None, document, *document_id, fonts, resource_storage, environment, time, responses);

					// A double-click made with another tool selects the word under it, and a further press selects the paragraph
					if double_clicked {
						tool_data.presses = RepeatedPresses {
							time: input.pointer_down_time(),
							position: input.mouse.position,
							count: 2,
						};
						let point = tool_data.pointer_in_text(document, input.mouse.position);
						if let Some(editor) = tool_data.editor.as_mut().filter(|editor| editor.contains(point)) {
							editor.press(point, 2, false, time);
							editor.end_drag();
							tool_data.send_selection(responses);
						}
					}
					return started;
				}

				state
			}
			(TextToolFsmState::Editing, TextToolMessage::DragStart) => {
				let point = tool_data.pointer_in_text(document, input.mouse.position);
				tool_data.presses = tool_data.presses.next(input);
				let Some(editor) = &mut tool_data.editor else { return self };
				if !editor.contains(point) {
					return tool_data.finish_editing(document, *document_id, responses);
				}

				editor.press(point, tool_data.presses.count, input.keyboard.key(Key::Shift), time);
				tool_data.send_selection(responses);
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::PointerMove { .. }) => {
				let point = tool_data.pointer_in_text(document, input.mouse.position);
				if let Some(editor) = &mut tool_data.editor {
					// Panning may have taken the release that ends the drag, or a touch may have been canceled
					if !input.mouse.mouse_keys.contains(MouseKeys::LEFT) {
						editor.end_drag();
					} else if editor.drag_to(point, time) {
						tool_data.send_selection(responses);
					}
				}
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::DragStop) => {
				let point = tool_data.pointer_in_text(document, input.mouse.position);
				if let Some(editor) = &mut tool_data.editor {
					let dragged = editor.drag_to(point, time);
					editor.end_drag();
					if dragged {
						tool_data.send_selection(responses);
					}
				}
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::EditText { text, selection, composition }) => {
				if !tool_data.has_target(document, *document_id) {
					return tool_data.finish_editing(document, *document_id, responses);
				}

				if let Some(editor) = &mut tool_data.editor
					&& let Some(editing_text) = &tool_data.editing_text
				{
					editor.set_field(&text, selection, composition, &editing_text.font, editing_text.typesetting, time);
					tool_data.new_text = text;
					responses.add(OverlaysMessage::Draw);
				}
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::MoveCaret { key, modifiers }) => {
				if let Some(editor) = &mut tool_data.editor {
					editor.move_caret(key, modifiers, environment.is_mac(), time);
					tool_data.send_selection(responses);
				}
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::FocusText { focused }) => {
				if let Some(editor) = &mut tool_data.editor {
					editor.set_focused(focused, time);
					responses.add(OverlaysMessage::Draw);
				}
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::BlinkCaret) => {
				if tool_data.editor.as_ref().is_some_and(|editor| editor.needs_blink(time)) {
					responses.add(OverlaysMessage::Draw);
				}
				self
			}
			(TextToolFsmState::Ready, TextToolMessage::DragStart) => {
				tool_data.drag_start = input.mouse.position;
				tool_data.presses = tool_data.presses.next(input);

				let dragging_bounds = tool_data.bounding_box_manager.as_mut().and_then(|bounding_box| {
					let edges = bounding_box.check_selected_edges(input.mouse.position);

					bounding_box.selected_edges = edges.map(|(top, bottom, left, right)| {
						let selected_edges = SelectedEdges::new(top, bottom, left, right, bounding_box.bounds);
						bounding_box.opposite_pivot = selected_edges.calculate_pivot();
						selected_edges
					});

					edges
				});

				if dragging_bounds.is_some() {
					let selected = document.network_interface.selected_nodes();
					let mut all_selected = selected.selected_visible_and_unlocked_layers(&document.network_interface);
					let selected = all_selected.find(|&layer| document.metadata().is_text_layer(layer));

					responses.add(DocumentMessage::StartTransaction);
					responses.add(DocumentMessage::NameInteraction { action: "Resized a Text Box".into() });

					// Set the original transform
					if let Some(id) = selected {
						let original_transform = DocumentMetadata::transform_node_value(id, &document.network_interface);
						tool_data.layer_dragging = Some(ResizingLayer { id, original_transform });
					}

					if let Some(bounds) = &mut tool_data.bounding_box_manager {
						bounds.original_bound_transform = bounds.transform;
						bounds.center_of_transformation = bounds.transform.transform_point2((bounds.bounds[0] + bounds.bounds[1]) / 2.);
					}

					let moving = Moving {
						layers: tool_data.layer_dragging.iter().map(|layer| layer.id).collect(),
						..Default::default()
					};
					snap_session.begin_gesture(SnapView::new(document, *document_id, input).with_text_boxes(), moving);

					return TextToolFsmState::ResizingBounds;
				} else if let Some((clicked_layer, _)) = TextToolData::text_at(document, input.mouse.position) {
					snap_session.forget();
					tool_data.layer = clicked_layer;
					return TextToolFsmState::Selecting;
				}

				// The text box starts on whatever the pointer was shown snapping to before the press
				let drawn = Drawn {
					parent: document.new_layer_parent(true),
					artboard: false,
				};
				tool_data.resize.start(snap_session, SnapView::new(document, *document_id, input).with_text_boxes(), drawn);
				tool_data.cached_resize_bounds = [tool_data.resize.viewport_drag_start(document); 2];

				TextToolFsmState::Placing
			}
			(TextToolFsmState::Ready, TextToolMessage::PointerMove { .. }) => {
				// This ensures the cursor only changes if a layer is selected
				let selected = document.network_interface.selected_nodes();
				let mut all_selected = selected.selected_visible_and_unlocked_layers(&document.network_interface);
				let layer = all_selected.find(|&layer| document.metadata().is_text_layer(layer));

				let mut cursor = tool_data
					.bounding_box_manager
					.as_ref()
					.map_or(MouseCursorIcon::Text, |bounds| bounds.get_cursor(input, false, false, None));
				if layer.is_none() || cursor == MouseCursorIcon::Default {
					cursor = MouseCursorIcon::Text;
				}

				// Shows where a press would start a text box, unless it would resize or edit text instead. O(t) in the text layers.
				let over_cage = tool_data
					.bounding_box_manager
					.as_ref()
					.is_some_and(|bounds| bounds.check_selected_edges(input.mouse.position).is_some());
				if over_cage || TextToolData::text_at(document, input.mouse.position).is_some() {
					snap_session.forget();
				} else {
					let pointer = document.metadata().document_to_viewport.inverse().transform_point2(input.mouse.position);
					snap_session.snap_point(SnapView::new(document, *document_id, input).with_text_boxes(), pointer, PointOptions::default());
				}

				responses.add(OverlaysMessage::Draw);
				responses.add(FrontendMessage::UpdateMouseCursor { cursor });

				TextToolFsmState::Ready
			}
			(TextToolFsmState::Placing, TextToolMessage::PointerMove { center, lock_ratio }) => {
				let view = SnapView::new(document, *document_id, input).with_text_boxes();
				tool_data.cached_resize_bounds = tool_data.resize.calculate_points_ignore_layer(snap_session, view, center, lock_ratio, false);

				responses.add(OverlaysMessage::Draw);

				// Auto-panning
				let messages = [
					TextToolMessage::PointerOutsideViewport { center, lock_ratio }.into(),
					TextToolMessage::PointerMove { center, lock_ratio }.into(),
				];
				tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);

				TextToolFsmState::Placing
			}
			(TextToolFsmState::Selecting, TextToolMessage::Abort) => TextToolFsmState::Ready,
			(TextToolFsmState::Selecting, event @ (TextToolMessage::PointerMove { .. } | TextToolMessage::DragStop)) => {
				let dragged = tool_data.drag_start.distance(input.mouse.position) > DRAG_THRESHOLD;
				if !dragged && !matches!(event, TextToolMessage::DragStop) {
					return self;
				}

				let selection_start = dragged.then_some(tool_data.drag_start);
				let started = tool_data.start_editing_layer(tool_data.layer, selection_start, document, *document_id, fonts, resource_storage, environment, time, responses);

				if dragged {
					let [from, to] = [tool_data.drag_start, input.mouse.position].map(|position| tool_data.pointer_in_text(document, position));
					if let Some(editor) = &mut tool_data.editor {
						editor.press(from, 1, false, time);
						editor.drag_to(to, time);
						if matches!(event, TextToolMessage::DragStop) {
							editor.end_drag();
						}
						tool_data.send_selection(responses);
					}
				}
				started
			}
			(TextToolFsmState::ResizingBounds, TextToolMessage::PointerMove { center, lock_ratio }) => {
				if let Some(bounds) = &mut tool_data.bounding_box_manager
					&& let Some(movement) = &mut bounds.selected_edges
				{
					let (centered, constrain) = (input.keyboard.key(center), input.keyboard.key(lock_ratio));
					let center_position = centered.then_some(bounds.center_of_transformation);

					let Some(dragging_layer) = tool_data.layer_dragging else { return TextToolFsmState::Ready };
					let Some(node_id) = graph_modification_utils::get_text_id(dragging_layer.id, &document.network_interface) else {
						warn!("Cannot get text node id");
						tool_data.layer_dragging.take();
						return TextToolFsmState::Ready;
					};

					let snap = Some(SizeSnapData {
						session: snap_session,
						view: SnapView::new(document, *document_id, input).with_text_boxes(),
					});

					let (position, size) = movement.new_size(input.mouse.position, bounds.original_bound_transform, center_position, constrain, snap);
					// Normalize so the size is always positive
					let (position, size) = (position.min(position + size), size.abs());

					// Compute the offset needed for the top left in bounds space
					let original_position = movement.bounds[0].min(movement.bounds[1]);
					let translation_bounds_space = position - original_position;

					// Compute a transformation from bounds->viewport->layer
					let transform_to_layer = document.metadata().transform_to_viewport(dragging_layer.id).inverse() * bounds.original_bound_transform;
					let size_layer = transform_to_layer.transform_vector2(size);

					// Find the translation necessary from the original position in viewport space
					let translation_viewport = bounds.original_bound_transform.transform_vector2(translation_bounds_space);

					let parent_to_viewport = document.metadata().downstream_transform_to_viewport(dragging_layer.id);

					// TODO: Don't set both max_width and max_height to true at the same time, only do one based on which edge is being dragged (or both if a corner is being dragged)
					responses.add(NodeGraphMessage::SetInput {
						input_connector: InputConnector::node(node_id, graphene_std::text::text::HasMaxWidthInput),
						input: NodeInput::value(TaggedValue::Bool(true), false),
					});
					responses.add(NodeGraphMessage::SetInput {
						input_connector: InputConnector::node(node_id, graphene_std::text::text::MaxWidthInput),
						input: NodeInput::value(TaggedValue::Number(size_layer.x), false),
					});
					responses.add(NodeGraphMessage::SetInput {
						input_connector: InputConnector::node(node_id, graphene_std::text::text::HasMaxHeightInput),
						input: NodeInput::value(TaggedValue::Bool(true), false),
					});
					responses.add(NodeGraphMessage::SetInput {
						input_connector: InputConnector::node(node_id, graphene_std::text::text::MaxHeightInput),
						input: NodeInput::value(TaggedValue::Number(size_layer.y), false),
					});
					responses.add(GraphOperationMessage::TransformSet {
						layer: dragging_layer.id,
						// Relative to the start since renders may not have caught up with the last change
						transform: parent_to_viewport.inverse() * DAffine2::from_translation(translation_viewport) * parent_to_viewport * dragging_layer.original_transform,
						transform_in: TransformIn::Local,
						skip_rerender: false,
					});
					responses.add(NodeGraphMessage::RunDocumentGraph);

					// Auto-panning
					let messages = [
						TextToolMessage::PointerOutsideViewport { center, lock_ratio }.into(),
						TextToolMessage::PointerMove { center, lock_ratio }.into(),
					];
					tool_data.auto_panning.setup_by_mouse_position(input, viewport, &messages, responses);
				}
				TextToolFsmState::ResizingBounds
			}
			(TextToolFsmState::Placing, TextToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning setup
				let _ = tool_data.auto_panning.shift_viewport(input, viewport, responses);

				TextToolFsmState::Placing
			}
			(TextToolFsmState::ResizingBounds, TextToolMessage::PointerOutsideViewport { .. }) => {
				// Auto-panning
				if let Some(shift) = tool_data.auto_panning.shift_viewport(input, viewport, responses)
					&& let Some(bounds) = &mut tool_data.bounding_box_manager
				{
					bounds.center_of_transformation += shift;
					bounds.original_bound_transform.translation += shift;
				}

				self
			}
			(state, TextToolMessage::PointerOutsideViewport { center, lock_ratio }) => {
				// Auto-panning stop
				let messages = [
					TextToolMessage::PointerOutsideViewport { center, lock_ratio }.into(),
					TextToolMessage::PointerMove { center, lock_ratio }.into(),
				];
				tool_data.auto_panning.stop(&messages, responses);

				state
			}
			(TextToolFsmState::ResizingBounds, TextToolMessage::DragStop) => {
				let drag_too_small = input.mouse.position.distance(tool_data.drag_start) < 10. * f64::EPSILON;
				let response = if drag_too_small { DocumentMessage::AbortTransaction } else { DocumentMessage::EndTransaction };
				responses.add(response);

				if let Some(bounds) = &mut tool_data.bounding_box_manager {
					bounds.original_transforms.clear();
				}

				TextToolFsmState::Ready
			}
			(TextToolFsmState::Placing, TextToolMessage::DragStop) => {
				let [start, end] = tool_data.cached_resize_bounds;
				let has_dragged = (start - end).length_squared() > DRAG_THRESHOLD * DRAG_THRESHOLD;

				// Check if the user has clicked (no dragging) on some existing text
				if !has_dragged && let Some((clicked_text_layer_path, _)) = TextToolData::text_at(document, input.mouse.position) {
					return tool_data.start_editing_layer(clicked_text_layer_path, None, document, *document_id, fonts, resource_storage, environment, time, responses);
				}

				// Otherwise create some new text. The window-aligned transform is in viewport space, so it carries the zoom.
				// A side that snapping has collapsed doesn't limit the text, which would be hidden
				let dragged_size = (start - end).abs();
				let constraint = |side: f64| (has_dragged && side >= 1.).then_some((side / viewport_zoom(document)).max(1.));
				let editing_text = EditingText {
					text: String::new(),
					transform: window_aligned_transform(document, if has_dragged { start.min(end) } else { start }, DVec2::ONE),
					typesetting: TypesettingConfig {
						font_size: tool_options.font_size,
						letter_spacing: tool_options.letter_spacing,
						letter_tilt: tool_options.letter_tilt,
						max_width: constraint(dragged_size.x),
						// Nor does a box that's too flat for a line
						max_height: constraint(dragged_size.y).filter(|&height| height >= tool_options.font_size),
						align: tool_options.align,
						..TypesettingConfig::default()
					},
					// A new layer has no resource ID until `NewTextLayer` runs
					font: fonts.get_resource_or_queue_load(fonts.cached_hash(&tool_options.font), resource_storage, responses),
					color: tool_options.fill.new_shape_paint(true, global_tool_data.primary_color).and_then(|paint| paint.as_solid()),
				};
				tool_data.new_text(document, *document_id, editing_text, tool_options.font.clone(), environment, time, responses)
			}
			(TextToolFsmState::Editing, TextToolMessage::RefreshEditingFontData { hash }) => {
				// An earlier request can finish after switching fonts or layers. Only apply the current layer's resource.
				let current = match &tool_data.new_layer {
					Some(new_layer) => fonts.cached_hash(&new_layer.font),
					None => graph_modification_utils::get_text(tool_data.layer, &document.network_interface).and_then(|(_, id, _)| document.resources.registry.hash(&id?)),
				};
				if current == Some(hash)
					&& let Some(editing) = &mut tool_data.editing_text
					&& editing.font.hash() != hash
				{
					let resource = fonts.get_resource_or_queue_load(Some(hash), resource_storage, responses);
					if resource.hash() == hash {
						editing.font = resource;
						if let Some(editor) = &mut tool_data.editor {
							editor.restyle(&editing.font, editing.typesetting);
						} else {
							responses.add(FrontendMessage::DisplayEditableTextboxUpdateFontData {
								font_data: editing.font.as_ref().to_vec().into(),
							});
						}
						responses.add(OverlaysMessage::Draw);
					}
				}
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::FinishEditing) => tool_data.finish_editing(document, *document_id, responses),
			(TextToolFsmState::Editing, TextToolMessage::TextChange { new_text, is_left_or_right_click }) => {
				tool_data.new_text = new_text;
				if is_left_or_right_click && !tool_data.new_text.is_empty() {
					responses.add(FrontendMessage::TriggerTextCommit);
					self
				} else {
					tool_data.finish_editing(document, *document_id, responses)
				}
			}
			(TextToolFsmState::Editing, TextToolMessage::UpdateBounds { new_text }) => {
				// The overlays also check this, but only once they're next drawn
				if !tool_data.has_target(document, *document_id) {
					return tool_data.finish_editing(document, *document_id, responses);
				}

				tool_data.new_text = new_text;
				responses.add(OverlaysMessage::Draw);
				TextToolFsmState::Editing
			}
			(_, TextToolMessage::WorkingColorChanged) => {
				responses.add(TextToolMessage::UpdateOptions {
					options: TextOptionsUpdate::WorkingColorsChanged,
				});
				self
			}
			(TextToolFsmState::Editing, TextToolMessage::Abort) => {
				// A right-click within the text leaves it be, while one elsewhere ends the editing like the keys do
				if let Some(editor) = &tool_data.editor
					&& input.mouse.mouse_keys.contains(MouseKeys::RIGHT)
					&& editor.contains(tool_data.pointer_in_text(document, input.mouse.position))
				{
					return self;
				}

				if tool_data.new_text.is_empty() || tool_data.editor.is_some() {
					return tool_data.finish_editing(document, *document_id, responses);
				}

				responses.add(FrontendMessage::TriggerTextCommit);
				TextToolFsmState::Editing
			}
			(state, TextToolMessage::Abort) => {
				if state == TextToolFsmState::ResizingBounds {
					responses.add(DocumentMessage::AbortTransaction);
					if let Some(bounds) = &mut tool_data.bounding_box_manager {
						bounds.original_transforms.clear();
					}
				} else {
					input.mouse.finish_transaction(tool_data.resize.viewport_drag_start(document), responses);
				}
				tool_data.resize.cleanup();
				responses.add(OverlaysMessage::Draw);

				TextToolFsmState::Ready
			}
			_ => self,
		}
	}

	fn update_hints(&self, responses: &mut VecDeque<Message>) {
		let hint_data = match self {
			TextToolFsmState::Ready => HintData(vec![
				HintGroup(vec![HintInfo::mouse(MouseMotion::Lmb, "Place Text")]),
				HintGroup(vec![
					HintInfo::mouse(MouseMotion::LmbDrag, "Place Text Box"),
					HintInfo::keys([Key::Shift], "Constrain Square").prepend_plus(),
					HintInfo::keys([Key::Alt], "From Center").prepend_plus(),
				]),
				HintGroup(vec![HintInfo::keys([Key::Enter], ""), HintInfo::mouse(MouseMotion::Lmb, "Edit Text").prepend_slash()]),
				snapping_hints(),
			]),
			TextToolFsmState::Editing => HintData(vec![HintGroup(vec![
				HintInfo::keys([Key::Control, Key::Enter], "").add_mac_keys([Key::Command, Key::Enter]),
				HintInfo::keys([Key::Escape], "Commit Changes").prepend_slash(),
			])]),
			TextToolFsmState::Placing => HintData(vec![
				HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
				HintGroup(vec![HintInfo::keys([Key::Shift], "Constrain Square"), HintInfo::keys([Key::Alt], "From Center")]),
				snapping_hints(),
			]),
			TextToolFsmState::Selecting => HintData(vec![HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()])]),
			TextToolFsmState::ResizingBounds => HintData(vec![
				HintGroup(vec![HintInfo::mouse(MouseMotion::Rmb, ""), HintInfo::keys([Key::Escape], "Cancel").prepend_slash()]),
				HintGroup(vec![HintInfo::keys([Key::Shift], "Lock Aspect Ratio"), HintInfo::keys([Key::Alt], "From Center")]),
				snapping_hints(),
			]),
		};

		hint_data.send_layout(responses);
	}

	fn update_cursor(&self, responses: &mut VecDeque<Message>) {
		let cursor = match self {
			TextToolFsmState::Placing => MouseCursorIcon::Crosshair,
			_ => MouseCursorIcon::Text,
		};
		responses.add(FrontendMessage::UpdateMouseCursor { cursor });
	}
}

#[cfg(test)]
mod test_text_tool {
	use crate::application::Platform;
	use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
	use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
	use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
	use crate::messages::portfolio::fonts::FALLBACK_FONT_RESOURCE;
	use crate::messages::portfolio::fonts::utility_types::FontCatalogFamily;
	use crate::messages::tool::common_functionality::graph_modification_utils;
	use crate::test_utils::test_prelude::*;
	use glam::DAffine2;
	use graph_craft::application_io::resource::{DataSource, ResourceHash, ResourceId};
	use graph_craft::document::NodeId;
	use graph_craft::document::value::TaggedValue;
	use graphene_std::NodeParameter;
	use graphene_std::renderer::Quad;
	use graphene_std::text::{Font, TypesettingConfig};
	use std::sync::Arc;

	/// Gives the editor a font catalog and the default font's data, which it would otherwise fetch over the network that tests lack.
	async fn provide_fonts(editor: &mut EditorTestUtils) {
		let catalog = vec![FontCatalogFamily {
			name: "Unused".into(),
			styles: Vec::new(),
		}];
		editor.handle_message(FontsMessage::CatalogLoaded { catalog: catalog.into() }).await;

		let data: Arc<[u8]> = Arc::from(FALLBACK_FONT_RESOURCE.as_ref());
		let hash = ResourceHash::from(data.as_ref());
		editor.handle_message(ResourceStorageMessage::Store { data }).await;
		editor.handle_message(FontsMessage::ResourceResolved { font: Font::default(), hash }).await;
	}

	/// The least and greatest corners of the text box of a text layer in the viewport.
	fn text_box(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> [DVec2; 2] {
		let metadata = editor.active_document().metadata();
		let frame = metadata.text_frames.get(&layer).copied().expect("the text layer should have a text frame");
		(metadata.transform_to_viewport(layer) * frame * Quad::from_box([DVec2::ZERO, DVec2::ONE])).bounding_box()
	}

	#[tokio::test]
	async fn a_word_longer_than_the_max_width_breaks_to_stay_within_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;

		let layer = LayerNodeIdentifier::new_unchecked(NodeId::new());
		let typesetting = TypesettingConfig {
			max_width: Some(100.),
			..Default::default()
		};
		editor
			.handle_message(GraphOperationMessage::NewTextLayer {
				id: layer.to_node(),
				text: "Supercalifragilisticexpialidocious".into(),
				font: Font::default(),
				typesetting,
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;

		let [min, max] = editor.active_document().metadata().bounding_box_document(layer).expect("the text should have bounds");
		assert!(max.x - min.x <= 100. + 1e-6, "the text is {} wide, wider than its max width of 100", max.x - min.x);
	}

	async fn commit_text(editor: &mut EditorTestUtils, text: &str) {
		editor
			.handle_message(TextToolMessage::TextChange {
				new_text: text.into(),
				is_left_or_right_click: false,
			})
			.await;
	}

	fn text(editor: &EditorTestUtils, layer: LayerNodeIdentifier) -> &str {
		let document = editor.active_document();
		super::graph_modification_utils::get_text(layer, &document.network_interface).unwrap().0
	}

	fn is_typing(editor: &EditorTestUtils) -> bool {
		let tools = &editor.editor.dispatcher.message_handlers.tool_message_handler;
		tools.tool_state.tool_data.active_tool().uncommitted_text().is_some()
	}

	/// Drags out a text box, types in it, and finishes, giving the layer that makes.
	async fn add_text(editor: &mut EditorTestUtils, text: &str) -> LayerNodeIdentifier {
		editor.drag_tool(ToolType::Text, 200., 200., 400., 300., ModifierKeys::empty()).await;
		commit_text(editor, text).await;
		editor.get_selected_layer().await.expect("the new text should be selected")
	}

	/// An editor as on the web, with the Text tool active and a layer reading "Lake Hut" at (200, 200).
	async fn web_editor_with_text() -> (EditorTestUtils, LayerNodeIdentifier) {
		let mut editor = EditorTestUtils::create();
		editor.editor.dispatcher.environment.platform = Platform::Web;
		editor.new_document().await;
		provide_fonts(&mut editor).await;

		let layer = LayerNodeIdentifier::new_unchecked(NodeId::new());
		editor
			.handle_message(GraphOperationMessage::NewTextLayer {
				id: layer.to_node(),
				text: "Lake Hut".into(),
				font: Font::default(),
				typesetting: TypesettingConfig { font_size: 40., ..Default::default() },
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer,
				transform: DAffine2::from_translation(DVec2::new(200., 200.)),
				transform_in: TransformIn::Viewport,
				skip_rerender: false,
			})
			.await;
		editor.select_tool(ToolType::Text).await;
		(editor, layer)
	}

	/// The selection that the messages last gave the hidden field.
	fn field_selection(messages: &[FrontendMessage]) -> Option<[u32; 2]> {
		messages.iter().rev().find_map(|message| match message {
			FrontendMessage::UpdateCanvasTextFieldSelection { anchor, focus } => Some([*anchor, *focus]),
			_ => None,
		})
	}

	/// Has the left button go from being held or not to being held or not at a position, or the pointer move there if that's no change. Gives any new selection.
	async fn point(editor: &mut EditorTestUtils, position: DVec2, was_held: bool, held: bool) -> Option<[u32; 2]> {
		let editor_mouse_state = EditorPointerState {
			editor_position: position,
			mouse_keys: if held { MouseKeys::LEFT } else { MouseKeys::empty() },
			..Default::default()
		};
		let modifier_keys = ModifierKeys::empty();
		let message = match (was_held, held) {
			(false, true) => InputPreprocessorMessage::PointerDown { editor_mouse_state, modifier_keys },
			(true, false) => InputPreprocessorMessage::PointerUp { editor_mouse_state, modifier_keys },
			_ => InputPreprocessorMessage::PointerMove {
				editor_mouse_state,
				modifier_keys,
				earlier: Vec::new(),
			},
		};
		field_selection(&editor.handle_message(message).await)
	}

	async fn click(editor: &mut EditorTestUtils, position: DVec2) -> Option<[u32; 2]> {
		let pressed = point(editor, position, false, true).await;
		point(editor, position, true, false).await.or(pressed)
	}

	#[tokio::test]
	async fn web_clicks_select_all_then_a_word_then_the_paragraph() {
		let (mut editor, layer) = web_editor_with_text().await;
		let [min, max] = text_box(&editor, layer);
		let within_hut = DVec2::new(max.x - 10., (min.y + max.y) / 2.);

		assert_eq!(click(&mut editor, within_hut).await, Some([0, 8]), "all of it at first");
		assert_eq!(click(&mut editor, within_hut).await, Some([5, 8]), "the word");
		assert_eq!(click(&mut editor, within_hut).await, Some([0, 8]), "the paragraph");
		assert!(is_typing(&editor));

		click(&mut editor, DVec2::new(600., 500.)).await;
		assert!(!is_typing(&editor), "a press elsewhere finishes the text");
		assert_eq!(text(&editor, layer), "Lake Hut");
	}

	#[tokio::test]
	async fn web_dragging_across_text_selects_from_the_press_and_goes_on_after_opening() {
		let (mut editor, layer) = web_editor_with_text().await;
		let [min, max] = text_box(&editor, layer);
		let middle = (min.y + max.y) / 2.;

		let along = |x: f64| DVec2::new(x, middle);
		assert_eq!(point(&mut editor, along(min.x + 1.), false, true).await, None);
		let partway = point(&mut editor, along(min.x + 40.), true, true).await;
		assert!(matches!(partway, Some([0, 1..8])), "{partway:?}");
		assert_eq!(point(&mut editor, along(max.x + 50.), true, true).await, Some([0, 8]));
		assert_eq!(point(&mut editor, along(max.x + 50.), true, false).await, None);
		assert_eq!(point(&mut editor, along(min.x), false, false).await, None, "the drag ended with the release");
	}

	#[tokio::test]
	async fn web_dragging_ends_at_the_release_or_once_the_button_is_no_longer_held() {
		let (mut editor, layer) = web_editor_with_text().await;
		let [min, max] = text_box(&editor, layer);
		let along = |x: f64| DVec2::new(x, (min.y + max.y) / 2.);

		point(&mut editor, along(min.x + 1.), false, true).await;
		point(&mut editor, along(min.x + 40.), true, true).await;
		assert_eq!(point(&mut editor, along(max.x + 50.), true, false).await, Some([0, 8]), "the release counts as part of the drag");

		// Another button's drag took the release
		point(&mut editor, along(min.x + 1.), false, true).await;
		point(&mut editor, along(min.x + 40.), true, true).await;
		assert_eq!(point(&mut editor, along(max.x), false, false).await, None);
		assert_eq!(point(&mut editor, along(min.x), true, true).await, None);
	}

	#[tokio::test]
	async fn web_typing_is_kept_by_the_keys_and_tool_switches_that_finish_it() {
		for finishes_with_key in [true, false] {
			let (mut editor, layer) = web_editor_with_text().await;
			editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
			let messages = editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
			assert!(messages.contains(&FrontendMessage::DisplayCanvasTextField { text: "Lake Hut".into() }));
			assert!(!messages.iter().any(|message| matches!(message, FrontendMessage::DisplayEditableTextbox { .. })));

			let edit = TextToolMessage::EditText {
				text: "Cabin".into(),
				selection: [5, 5],
				composition: None,
			};
			editor.handle_message(edit).await;
			assert_eq!(text(&editor, layer), "Lake Hut");

			if finishes_with_key {
				editor.press(Key::Escape, ModifierKeys::empty()).await;
			} else {
				editor.select_tool(ToolType::Select).await;
			}
			assert!(!is_typing(&editor));
			assert_eq!(text(&editor, layer), "Cabin");
		}
	}

	#[tokio::test]
	async fn text_edit_undo_skips_the_empty_frame_even_after_a_pause() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let document_id = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.drag_tool(ToolType::Text, 200., 200., 400., 300., ModifierKeys::empty()).await;
		assert!(editor.active_document().network_interface.document_network().nodes.is_empty(), "the layer comes with its text");
		editor.handle_message(PortfolioMessage::AutoSaveDocument { document_id }).await;
		editor.handle_message(HistoryMessage::RetirePending).await;
		commit_text(&mut editor, "Before").await;
		let layer = editor.get_selected_layer().await.unwrap();
		editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		editor.handle_message(TextToolMessage::UpdateBounds { new_text: "After".into() }).await;
		assert_eq!(text(&editor, layer), "Before", "the document keeps its text until the edit is finished");
		// Autosave stages what the document has, then the History panel closes idle steps
		editor.handle_message(PortfolioMessage::AutoSaveDocument { document_id }).await;
		editor.handle_message(HistoryMessage::RetirePending).await;
		commit_text(&mut editor, "After").await;

		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(text(&editor, layer), "Before");
		editor.handle_message(DocumentMessage::Redo).await;
		assert_eq!(text(&editor, layer), "After");
		editor.handle_message(DocumentMessage::Undo).await;
		editor.handle_message(DocumentMessage::Undo).await;
		assert!(!editor.active_document().metadata().layer_exists(layer));
	}

	#[tokio::test]
	async fn text_edit_undo_still_works_after_switching_tools_or_documents() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let other = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.new_document().await;
		let original = editor.portfolio_message_handler().active_document_id().unwrap();
		provide_fonts(&mut editor).await;

		editor.drag_tool(ToolType::Text, 200., 200., 400., 300., ModifierKeys::empty()).await;
		editor.handle_message(TextToolMessage::UpdateBounds { new_text: "Before".into() }).await;
		editor.select_tool(ToolType::Select).await;
		let layer = editor.get_selected_layer().await.unwrap();
		assert_eq!(text(&editor, layer), "Before");
		editor.select_tool(ToolType::Text).await;
		editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		editor.handle_message(TextToolMessage::UpdateBounds { new_text: "After".into() }).await;
		editor.handle_message(PortfolioMessage::SelectDocument { document_id: other }).await;
		editor.handle_message(PortfolioMessage::SelectDocument { document_id: original }).await;

		assert_eq!(text(&editor, layer), "After");
		editor.handle_message(DocumentMessage::Undo).await;
		assert_eq!(text(&editor, layer), "Before");
	}

	#[tokio::test]
	async fn text_is_only_hidden_from_the_artwork_while_its_edited() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text(&mut editor, "Lake").await;
		let shown = |editor: &EditorTestUtils| editor.active_document().metadata().text_frames.contains_key(&layer) && editor.active_document().metadata().bounding_box_document(layer).is_some();
		assert!(shown(&editor));

		editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		assert!(!shown(&editor), "the textbox shows the text instead");
		assert_eq!(text(&editor, layer), "Lake");

		commit_text(&mut editor, "Lake").await;
		assert!(shown(&editor));
		editor.handle_message(DocumentMessage::Undo).await;
		assert!(!editor.active_document().metadata().layer_exists(layer), "finishing without a change should add no undo step");
	}

	#[tokio::test]
	async fn placing_text_without_typing_leaves_the_document_and_redo_alone() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text(&mut editor, "Lake").await;
		editor.handle_message(DocumentMessage::Undo).await;

		editor.drag_tool(ToolType::Text, 200., 200., 400., 300., ModifierKeys::empty()).await;
		assert!(is_typing(&editor));
		editor.handle_message(TextToolMessage::Abort).await;
		assert!(!is_typing(&editor));
		assert!(editor.active_document().network_interface.document_network().nodes.is_empty());

		editor.handle_message(DocumentMessage::Redo).await;
		assert_eq!(text(&editor, layer), "Lake");
	}

	#[tokio::test]
	async fn undoing_while_typing_takes_back_what_was_typed() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text(&mut editor, "Before").await;
		editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		editor.handle_message(TextToolMessage::UpdateBounds { new_text: "After".into() }).await;

		editor.handle_message(DocumentMessage::Undo).await;
		assert!(!is_typing(&editor));
		assert_eq!(text(&editor, layer), "Before");
		editor.handle_message(DocumentMessage::Redo).await;
		assert_eq!(text(&editor, layer), "After");
	}

	#[tokio::test]
	async fn closing_a_saved_document_while_typing_asks_about_the_typed_text() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text(&mut editor, "Before").await;
		editor.handle_message(DocumentMessage::MarkAsSaved).await;
		let document_id = editor.portfolio_message_handler().active_document_id().unwrap();
		assert!(editor.active_document().is_saved());

		editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		editor.handle_message(TextToolMessage::UpdateBounds { new_text: "After".into() }).await;
		editor.handle_message(PortfolioMessage::CloseDocumentWithConfirmation { document_id }).await;

		assert_eq!(editor.portfolio_message_handler().active_document_id(), Some(document_id), "the document should stay open");
		assert_eq!(text(&editor, layer), "After");
		assert!(!editor.active_document().is_saved());
	}

	#[tokio::test]
	async fn leaving_the_page_while_typing_keeps_the_typed_text() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text(&mut editor, "Before").await;
		editor.handle_message(DocumentMessage::MarkAsSaved).await;
		let document_id = editor.portfolio_message_handler().active_document_id().unwrap();

		editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		editor.handle_message(TextToolMessage::UpdateBounds { new_text: "After".into() }).await;
		editor.handle_message(PortfolioMessage::AutoSaveDocumentBeforeUnload { document_id }).await;
		assert_eq!(text(&editor, layer), "After");
		assert!(!editor.active_document().is_saved(), "the page should warn about the unsaved text");
	}

	#[tokio::test]
	async fn text_frame_hover_includes_the_empty_part_of_an_unselected_box() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text(&mut editor, "A").await;
		editor.handle_message(DocumentMessage::DeselectAllLayers).await;

		let document = editor.active_document();
		let (hovered, frame) = super::TextToolData::text_at(document, DVec2::new(390., 290.)).unwrap();
		assert_eq!(hovered, layer);
		assert_eq!(frame.bounding_box(), text_box(&editor, layer));
		assert!(super::TextToolData::text_at(document, DVec2::new(410., 290.)).is_none());
	}

	#[tokio::test]
	async fn text_box_corners_match_the_drag_in_every_direction() {
		let min = DVec2::new(200., 200.);
		let max = DVec2::new(400., 300.);
		for from in [min, max, DVec2::new(min.x, max.y), DVec2::new(max.x, min.y)] {
			let mut editor = EditorTestUtils::create();
			editor.new_document().await;
			provide_fonts(&mut editor).await;
			let to = min + max - from;
			editor.drag_tool(ToolType::Text, from.x, from.y, to.x, to.y, ModifierKeys::empty()).await;
			commit_text(&mut editor, "Text").await;
			let layer = editor.get_selected_layer().await.unwrap();
			let [a, b] = text_box(&editor, layer);
			assert!(a.abs_diff_eq(min, 1e-6) && b.abs_diff_eq(max, 1e-6), "dragging from {from} to {to} gave {a} to {b}");
		}
	}

	// Keep the bundled font valid but give it a distinct content hash without adding a second font fixture.
	fn distinct_font() -> Arc<[u8]> {
		let mut bytes = FALLBACK_FONT_RESOURCE.as_ref().to_vec();
		bytes.extend_from_slice(&[0; 4]);
		bytes.into()
	}

	fn set_font(editor: &EditorTestUtils, layer: LayerNodeIdentifier, id: ResourceId) -> NodeGraphMessage {
		let node_id = super::graph_modification_utils::get_text_id(layer, &editor.active_document().network_interface).unwrap();
		NodeGraphMessage::SetInputValue {
			node_id,
			input_index: graphene_std::text::text::FontInput::INDEX,
			value: TaggedValue::Resource(id).into(),
		}
	}

	#[tokio::test]
	async fn restored_text_font_uses_the_layers_bytes_on_the_first_frame() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text(&mut editor, "1111111111").await;
		let id = ResourceId::new();
		let data = distinct_font();
		let hash = ResourceHash::from(data.as_ref());
		editor
			.handle_message(ResourceMessage::StoreFont {
				resource_id: id,
				font: Font::default(),
				data: data.clone(),
			})
			.await;
		editor.handle_message(set_font(&editor, layer, id)).await;

		let document_id = editor.portfolio_message_handler().active_document_id().unwrap();
		editor.handle_message(PortfolioMessage::AutoSaveDocument { document_id }).await;
		let mut state = editor.portfolio_message_handler().persisted_state_snapshot();
		state.opening_document = None;
		editor.dispatch(PortfolioMessage::DestroyAllDocuments);
		editor.portfolio_message_handler_mut().fonts = Default::default();
		editor.dispatch(PersistentStateMessage::LoadState { state });

		// Simulate a second document resolving a different file under the same family and style.
		provide_fonts(&mut editor).await;
		assert_eq!(editor.active_document().resources.registry.hash(&id), Some(hash));
		assert_eq!(editor.portfolio_message_handler().fonts.cached_hash(&Font::default()), Some(FALLBACK_FONT_RESOURCE.hash()));
		editor.select_tool(ToolType::Text).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		let messages = editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		assert!(
			messages
				.iter()
				.any(|message| matches!(message, FrontendMessage::DisplayEditableTextbox { font_data, text, .. } if text == "1111111111" && font_data.as_ref() == data.as_ref()))
		);
	}

	#[tokio::test]
	async fn editing_picks_up_its_font_when_the_bytes_arrive() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text(&mut editor, "Lake").await;
		editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		let (_, id, _) = super::graph_modification_utils::get_text(layer, &editor.active_document().network_interface).unwrap();
		let data = distinct_font();
		let hash = ResourceHash::from(data.as_ref());
		editor.handle_message(ResourceStorageMessage::Store { data: data.clone() }).await;
		let messages = editor
			.handle_message(ResourceMessage::Resolved {
				resource_id: id.unwrap(),
				source: DataSource::Embedded,
				hash,
			})
			.await;
		assert!(
			messages
				.iter()
				.any(|message| matches!(message, FrontendMessage::DisplayEditableTextboxUpdateFontData { font_data } if font_data.as_ref() == data.as_ref()))
		);

		// Changing to another stored resource without a family name must update the live textbox in place.
		let next = ResourceId::new();
		let original: Arc<[u8]> = Arc::from(FALLBACK_FONT_RESOURCE.as_ref());
		let unrelated = editor
			.handle_message(ResourceMessage::StoreEmbedded {
				resource_id: next,
				data: original.clone(),
			})
			.await;
		assert!(!unrelated.iter().any(|message| matches!(message, FrontendMessage::DisplayEditableTextboxUpdateFontData { .. })));
		let messages = editor.handle_message(set_font(&editor, layer, next)).await;
		assert!(!messages.iter().any(|message| matches!(message, FrontendMessage::DisplayEditableTextbox { .. })));
		assert!(
			messages
				.iter()
				.any(|message| matches!(message, FrontendMessage::DisplayEditableTextboxUpdateFontData { font_data } if font_data.as_ref() == original.as_ref()))
		);
		let late = editor.dispatch(TextToolMessage::RefreshEditingFontData { hash });
		assert!(!late.iter().any(|message| matches!(message, FrontendMessage::DisplayEditableTextboxUpdateFontData { .. })));
	}

	#[tokio::test]
	async fn drag_into_editing_leaves_the_text_frame_in_place() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = LayerNodeIdentifier::new_unchecked(NodeId::new());
		editor
			.handle_message(GraphOperationMessage::NewTextLayer {
				id: layer.to_node(),
				text: "Lake\nHut".into(),
				font: Font::default(),
				typesetting: TypesettingConfig { font_size: 40., ..Default::default() },
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		editor.select_tool(ToolType::Text).await;

		let [min, max] = text_box(&editor, layer);
		let from = min.lerp(max, 0.25);
		let to = min.lerp(max, 0.75);
		editor.move_mouse(from.x, from.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(from.x, from.y, ModifierKeys::empty()).await;
		editor.move_mouse(to.x, to.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(to.x, to.y, ModifierKeys::empty()).await;

		let text_node = super::graph_modification_utils::get_text_id(layer, &editor.active_document().network_interface);
		let tools = &editor.editor.dispatcher.message_handlers.tool_message_handler;
		assert_eq!(tools.tool_state.tool_data.active_tool().uncommitted_text(), Some((text_node, "Lake\nHut")));
		editor
			.handle_message(TextToolMessage::TextChange {
				new_text: "Lake\nHut".into(),
				is_left_or_right_click: false,
			})
			.await;
		assert_eq!(text_box(&editor, layer), [min, max]);
	}

	#[tokio::test]
	async fn the_inspector_shows_the_text_read_only_during_canvas_editing() {
		use crate::messages::layout::utility_types::layout_widget::{LayoutTarget, Widget};

		fn field(editor: &EditorTestUtils) -> (&str, bool) {
			let layout = editor.editor.dispatcher.message_handlers.layout_message_handler.layout(LayoutTarget::Inspector);
			layout
				.iter()
				.find_map(|instance| match &*instance.widget {
					Widget::TextAreaInput(input) => Some((input.value.as_str(), input.disabled)),
					_ => None,
				})
				.expect("the Text node's text area")
		}

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let id = NodeId::new();
		editor
			.handle_message(GraphOperationMessage::NewTextLayer {
				id,
				text: "Lake\nHut".into(),
				font: Font::default(),
				typesetting: TypesettingConfig::default(),
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![id] }).await;
		editor.select_tool(ToolType::Text).await;
		editor.handle_message(InspectorMessage::Refresh).await;
		assert_eq!(field(&editor), ("Lake\nHut", false));

		editor.handle_message(TextToolMessage::EditSelected { double_clicked: false }).await;
		editor.animation_frame(16).await;
		assert_eq!(field(&editor), ("Lake\nHut", true));
		editor
			.handle_message(TextToolMessage::TextChange {
				new_text: "Cabin".into(),
				is_left_or_right_click: false,
			})
			.await;
		editor.animation_frame(32).await;
		assert_eq!(field(&editor), ("Cabin", false));
	}

	/// Adds a text box by its top left corner and size, whose text fills little of it.
	async fn add_text_box(editor: &mut EditorTestUtils, corner: DVec2, size: DVec2) -> LayerNodeIdentifier {
		let layer = LayerNodeIdentifier::new_unchecked(NodeId::new());
		let typesetting = TypesettingConfig {
			max_width: Some(size.x),
			max_height: Some(size.y),
			..Default::default()
		};
		editor
			.handle_message(GraphOperationMessage::NewTextLayer {
				id: layer.to_node(),
				text: "Text".into(),
				font: Font::default(),
				typesetting,
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
			})
			.await;
		editor
			.handle_message(GraphOperationMessage::TransformSet {
				layer,
				transform: DAffine2::from_translation(corner),
				transform_in: TransformIn::Viewport,
				skip_rerender: false,
			})
			.await;
		layer
	}

	/// Drags out a new text box, types into it, and finishes.
	async fn drag_text_box(editor: &mut EditorTestUtils, press: DVec2, pointer: DVec2) {
		editor.move_mouse(press.x, press.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(press.x, press.y, ModifierKeys::empty()).await;
		editor.move_mouse(pointer.x, pointer.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;
		editor
			.handle_message(TextToolMessage::TextChange {
				new_text: "Hut".into(),
				is_left_or_right_click: false,
			})
			.await;
		editor.press(Key::Escape, ModifierKeys::empty()).await;
	}

	#[tokio::test]
	async fn a_text_box_stretched_beside_another_lines_up_with_its_box_rather_than_its_letters() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		add_text_box(&mut editor, DVec2::new(300., 100.), DVec2::new(200., 150.)).await;
		let layer = add_text_box(&mut editor, DVec2::new(300., 300.), DVec2::new(100., 50.)).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		editor.select_tool(ToolType::Text).await;
		editor.handle_message(TextToolMessage::Overlays { context: OverlayContext::default() }).await;
		let (edge, pointer) = (DVec2::new(400., 325.), DVec2::new(497., 330.));
		editor.move_mouse(edge.x, edge.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(edge.x, edge.y, ModifierKeys::empty()).await;
		editor.move_mouse(pointer.x, pointer.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;

		let [_, max] = text_box(&editor, layer);
		assert!(max.abs_diff_eq(DVec2::new(500., 350.), 1e-6), "the text box ends at {max}");
	}

	#[tokio::test]
	async fn a_text_box_dragged_out_beside_another_starts_on_its_corner_and_ends_in_line_with_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		add_text_box(&mut editor, DVec2::new(300., 100.), DVec2::new(200., 150.)).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() }).await;

		// From just past its bottom left corner to just short of its right edge
		editor.select_tool(ToolType::Text).await;
		drag_text_box(&mut editor, DVec2::new(297., 253.), DVec2::new(497., 400.)).await;

		let layer = editor.get_selected_layer().await.expect("the new text should be selected");
		let [min, max] = text_box(&editor, layer);
		assert!(min.abs_diff_eq(DVec2::new(300., 250.), 1e-6), "the text box starts at {min}");
		assert!((max.x - 500.).abs() < 1e-6, "the text box ends at {max}");
	}

	#[tokio::test]
	async fn a_text_box_stretched_by_its_top_left_corner_faster_than_it_renders_keeps_its_other_corner() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		let layer = add_text_box(&mut editor, DVec2::new(300., 300.), DVec2::new(100., 50.)).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		editor.select_tool(ToolType::Text).await;
		editor.handle_message(TextToolMessage::Overlays { context: OverlayContext::default() }).await;
		editor.move_mouse(300., 300., ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(300., 300., ModifierKeys::empty()).await;
		for offset in [10., 20., 30.] {
			let editor_mouse_state = EditorPointerState {
				editor_position: DVec2::splat(300. - offset),
				mouse_keys: MouseKeys::LEFT,
				..Default::default()
			};
			editor.dispatch(InputPreprocessorMessage::PointerMove {
				editor_mouse_state,
				modifier_keys: ModifierKeys::empty(),
				earlier: Vec::new(),
			});
		}
		editor.eval_graph_until_finished().await.expect("the graph should run");

		let [min, max] = text_box(&editor, layer);
		assert!(
			min.abs_diff_eq(DVec2::splat(270.), 1e-6) && max.abs_diff_eq(DVec2::new(400., 350.), 1e-6),
			"the text box spans {min} to {max}"
		);
	}

	#[tokio::test]
	async fn a_text_box_that_snapping_flattens_is_not_limited_in_height() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		add_text_box(&mut editor, DVec2::new(300., 100.), DVec2::new(200., 150.)).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() }).await;

		// Along its bottom edge, from one corner to the other
		editor.select_tool(ToolType::Text).await;
		drag_text_box(&mut editor, DVec2::new(297., 253.), DVec2::new(497., 254.)).await;
		let layer = editor.get_selected_layer().await.expect("the new text should be selected");
		let (_, _, typesetting) = graph_modification_utils::get_text(layer, &editor.active_document().network_interface).expect("the layer should have text");
		assert!(typesetting.max_width.is_some_and(|width| (width - 200.).abs() < 1e-6), "{typesetting:?}");
		assert_eq!(typesetting.max_height, None);

		// Too flat for a line without snapping
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: Vec::new() }).await;
		drag_text_box(&mut editor, DVec2::new(640., 500.), DVec2::new(777., 508.)).await;
		let layer = editor.get_selected_layer().await.expect("the new text should be selected");
		let (_, _, typesetting) = graph_modification_utils::get_text(layer, &editor.active_document().network_interface).expect("the layer should have text");
		assert!(typesetting.max_width.is_some() && typesetting.max_height.is_none(), "{typesetting:?}");
	}

	#[tokio::test]
	async fn a_text_box_stretched_by_its_right_edge_to_near_the_edge_of_a_rectangle_lands_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		editor.draw_rect(500., 250., 560., 400.).await;

		let layer = add_text_box(&mut editor, DVec2::new(300., 300.), DVec2::new(100., 50.)).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;
		let [min, max] = text_box(&editor, layer);
		assert!(
			min.abs_diff_eq(DVec2::new(300., 300.), 1e-6) && max.abs_diff_eq(DVec2::new(400., 350.), 1e-6),
			"the text box spans {min} to {max}"
		);

		// Drawing the overlays lays the cage around the text box, and its right edge is brought a few pixels from the rectangle's left edge
		editor.select_tool(ToolType::Text).await;
		editor.handle_message(TextToolMessage::Overlays { context: OverlayContext::default() }).await;
		let (edge, pointer) = (DVec2::new(400., 325.), DVec2::new(497., 330.));
		editor.move_mouse(edge.x, edge.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(edge.x, edge.y, ModifierKeys::empty()).await;
		editor.move_mouse(pointer.x, pointer.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(pointer.x, pointer.y, ModifierKeys::empty()).await;

		let [min, max] = text_box(&editor, layer);
		assert!(
			min.abs_diff_eq(DVec2::new(300., 300.), 1e-6) && max.abs_diff_eq(DVec2::new(500., 350.), 1e-6),
			"the text box spans {min} to {max}"
		);
	}

	#[tokio::test]
	async fn a_text_box_stretched_from_beside_a_corner_onto_that_corner_keeps_its_new_width() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		editor.draw_rect(405., 325., 465., 400.).await;

		let layer = add_text_box(&mut editor, DVec2::new(300., 300.), DVec2::new(100., 50.)).await;
		editor.handle_message(NodeGraphMessage::SelectedNodesSet { nodes: vec![layer.to_node()] }).await;

		// Its right edge is pressed a pixel short of the rectangle's top left corner, nearer that than the edge itself, and moved onto the corner
		editor.select_tool(ToolType::Text).await;
		editor.handle_message(TextToolMessage::Overlays { context: OverlayContext::default() }).await;
		let (press, corner) = (DVec2::new(404., 325.), DVec2::new(405., 325.));
		editor.move_mouse(press.x, press.y, ModifierKeys::empty(), MouseKeys::empty()).await;
		editor.left_mousedown(press.x, press.y, ModifierKeys::empty()).await;
		editor.move_mouse(corner.x, corner.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
		editor.left_mouseup(corner.x, corner.y, ModifierKeys::empty()).await;

		let [min, max] = text_box(&editor, layer);
		assert!(
			min.abs_diff_eq(DVec2::new(300., 300.), 1e-6) && max.abs_diff_eq(DVec2::new(405., 350.), 1e-6),
			"the text box spans {min} to {max}"
		);
	}

	#[tokio::test]
	async fn a_text_box_dragged_out_with_its_far_corner_near_a_corner_of_a_rectangle_ends_on_it() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		provide_fonts(&mut editor).await;
		editor.draw_rect(500., 400., 560., 460.).await;

		// The far corner of the text box is brought a few pixels from the rectangle's top left corner
		editor.drag_tool(ToolType::Text, 300., 300., 497., 397., ModifierKeys::empty()).await;
		commit_text(&mut editor, "Text").await;
		let layer = editor.get_selected_layer().await.expect("the new text should be selected");

		let [min, max] = text_box(&editor, layer);
		assert!(
			min.abs_diff_eq(DVec2::new(300., 300.), 1e-6) && max.abs_diff_eq(DVec2::new(500., 400.), 1e-6),
			"the text box spans {min} to {max}"
		);
	}
}
