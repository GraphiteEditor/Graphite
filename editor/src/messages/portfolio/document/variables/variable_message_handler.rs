use crate::messages::portfolio::document::utility_types::network_interface::NodeNetworkInterface;
use crate::messages::portfolio::document::utility_types::network_interface::{VariableMut, VariablePaletteMut};
use crate::messages::prelude::*;
use graph_craft::document::NodeInput;
use graph_craft::document::value::TaggedValue;
use variable_types::{PaletteId, VariableId, parse_color_palette::ParsedPalette};

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize, ExtractField)]
pub struct VariableMessageHandler {
	#[serde(skip)]
	pub palette_message_handler: PaletteMessageHandler,
}

#[derive(ExtractField)]
pub struct VariableMessageContext<'a> {
	pub network_interface: &'a mut NodeNetworkInterface,
	pub palette_open: bool,
}

#[message_handler_data]
impl MessageHandler<VariableMessage, VariableMessageContext<'_>> for VariableMessageHandler {
	fn process_message(&mut self, message: VariableMessage, responses: &mut VecDeque<Message>, context: VariableMessageContext) {
		let VariableMessageContext { network_interface, palette_open } = context;
		match message {
			VariableMessage::Palette(message) => {
				let context = PaletteMessageContext {
					palette_open,
					values: network_interface.variables(),
				};
				self.palette_message_handler.process_message(message, responses, context)
			}

			VariableMessage::AddVariable { id, entry } => modify_variables(responses, || network_interface.add_variable(id, entry)),
			VariableMessage::SetVariableValue { id, value } => modify_variable(id, responses, network_interface, |mut variable| variable.set_value(value)),
			VariableMessage::SetVariableName { id, name } => modify_variable(id, responses, network_interface, |mut variable| variable.set_name(name)),
			VariableMessage::SetVariablePosition { id, position } => modify_variable(id, responses, network_interface, |mut variable| variable.set_position(position)),
			VariableMessage::RemoveVariable { id } => modify_variables(responses, || network_interface.remove_variable(id)),

			VariableMessage::AddPalette { id, entry } => modify_variables(responses, || network_interface.add_variable_palette(id, entry)),
			VariableMessage::SetPaletteName { id, name } => modify_palette(id, responses, network_interface, |mut palette| palette.set_name(name)),
			VariableMessage::SetPaletteDescription { id, description } => modify_palette(id, responses, network_interface, |mut palette| palette.set_description(description)),
			VariableMessage::SetPaletteColumns { id, columns } => modify_palette(id, responses, network_interface, |mut palette| palette.set_columns(columns)),
			VariableMessage::SetPalettePosition { id, position } => modify_palette(id, responses, network_interface, |mut palette| palette.set_position(position)),
			VariableMessage::RemovePalette { id } => modify_variables(responses, || network_interface.remove_variable_palette(id)),

			VariableMessage::LoadPalette { palette } => load_palette(palette, responses, network_interface),
		}
		debug_assert!(!self.invalid_references(network_interface));
	}

	fn actions(&self) -> ActionList {
		actions!(VariableMessageDiscriminant;)
	}
}

impl VariableMessageHandler {
	/// Unordered graph updates may mean that variables are used before being defined or cleared before all references are removed.
	pub fn invalid_references(&self, network_interface: &NodeNetworkInterface) -> bool {
		let is_unreferenced_variable = |input: &NodeInput| {
			let Some(&TaggedValue::Variable(id)) = input.as_value() else { return false };
			!network_interface.variables().is_defined(id)
		};
		network_interface.all_inputs().filter(|(_, _, input)| is_unreferenced_variable(input)).next().is_some()
	}
}

fn modify_variable(id: VariableId, responses: &mut VecDeque<Message>, network_interface: &mut NodeNetworkInterface, f: impl FnOnce(VariableMut<'_>)) {
	match network_interface.variable_mut(id) {
		Some(variable) => f(variable),
		None => warn!("Attempt to modify non-existant variable {id:?}"),
	}
	refresh_ui(responses);
}

fn modify_palette(id: PaletteId, responses: &mut VecDeque<Message>, network_interface: &mut NodeNetworkInterface, f: impl FnOnce(VariablePaletteMut<'_>)) {
	match network_interface.variable_palette_mut(id) {
		Some(palette) => f(palette),
		None => warn!("Attempt to modify non-existant palette {id:?}"),
	}
	refresh_ui(responses);
}

fn modify_variables(responses: &mut VecDeque<Message>, f: impl FnOnce()) {
	f();
	refresh_ui(responses);
}

fn load_palette(palette: ParsedPalette, responses: &mut VecDeque<Message>, network_interface: &mut NodeNetworkInterface) {
	let id = PaletteId::new();
	let position = network_interface.variables().variables.values().filter_map(|palette| palette.position).max().unwrap_or(1);
	let (palette, variables) = palette.inner(id, position);
	network_interface.add_variable_palette(id, palette);
	for variable in variables {
		network_interface.add_variable(VariableId::new(), variable);
	}
	responses.add(DocumentMessage::AddTransaction);
	responses.add(PaletteMessage::ActivePaletteChanged { id });
	refresh_ui(responses);
}

fn refresh_ui(responses: &mut VecDeque<Message>) {
	responses.add(InspectorMessage::Refresh);
	responses.add(PaletteMessage::Refresh);
	responses.add(NodeGraphMessage::RunDocumentGraph);
}

#[cfg(test)]
mod variable_tests {
	use super::*;
	use crate::messages::portfolio::document::node_graph::document_node_definitions;
	use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, OutputConnector};
	use crate::node_graph_executor::{Observation, ObservedConnector};
	use crate::test_utils::test_prelude::*;
	use core_types::ContextOverrides;
	use core_types::list::Item;
	use core_types::uuid::NodeId;
	use graph_craft::document::NodeInput;
	use variable_types::VariableEntry;

	const VARIABLE_ID: VariableId = VariableId(42);

	fn observe_color_output(editor: &mut EditorTestUtils, node_path: Vec<NodeId>) -> Color {
		let connector = ObservedConnector::Output;
		let overrides = ContextOverrides::default();
		let observed = editor.runtime.observe(Observation { node_path, connector, overrides });
		*observed.expect("read output of value node").downcast::<Item<Color>>().expect("downcast as color").element()
	}

	async fn color_value_from_variable(editor: &mut EditorTestUtils, variable_id: VariableId) -> NodeId {
		let node_id = NodeId::new();
		let value_definition = document_node_definitions::resolve_proto_node_type(graphene_std::math_nodes::color_value::IDENTIFIER).expect("create color value");
		let node_template = Box::new(value_definition.node_template_input_override([None, Some(NodeInput::value(TaggedValue::Variable(variable_id), false))]));
		editor.handle_message(NodeGraphMessage::InsertNode { node_id, node_template }).await;

		let input_connector = InputConnector::Export(0);
		let output_connector = OutputConnector::node(node_id, 0);
		editor.handle_message(NodeGraphMessage::CreateWire { output_connector, input_connector }).await;
		node_id
	}

	#[tokio::test]
	async fn reads_latest_set() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let value = TaggedValue::Color(Color::RED);
		let entry = VariableEntry::from_value(value);
		editor.handle_message(VariableMessage::AddVariable { id: VARIABLE_ID, entry }).await;

		let node_id = color_value_from_variable(&mut editor, VARIABLE_ID).await;
		assert!(observe_color_output(&mut editor, vec![node_id]) == Color::RED);

		let value = TaggedValue::Color(Color::BLUE);
		editor.handle_message(VariableMessage::SetVariableValue { id: VARIABLE_ID, value }).await;
		assert!(observe_color_output(&mut editor, vec![node_id]) == Color::BLUE);
	}

	#[tokio::test]
	async fn clear_preserves_last_value() {
		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		let value = TaggedValue::Color(Color::RED);
		let entry = VariableEntry::from_value(value);
		editor.handle_message(VariableMessage::AddVariable { id: VARIABLE_ID, entry }).await;

		let node_id = color_value_from_variable(&mut editor, VARIABLE_ID).await;
		assert!(observe_color_output(&mut editor, vec![node_id]) == Color::RED);

		editor.handle_message(VariableMessage::RemoveVariable { id: VARIABLE_ID }).await;
		assert!(observe_color_output(&mut editor, vec![node_id]) == Color::RED);
	}
}
