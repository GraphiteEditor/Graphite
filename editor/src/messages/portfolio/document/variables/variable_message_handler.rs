use crate::messages::portfolio::document::utility_types::network_interface::NodeNetworkInterface;
use crate::messages::portfolio::document::utility_types::network_interface::{VariableMut, VariablePaletteMut};
use crate::messages::prelude::*;
use graph_craft::document::NodeInput;
use graph_craft::document::value::TaggedValue;
use variable_types::{PaletteId, VariableId};

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize, ExtractField)]
pub struct VariableMessageHandler {}

#[derive(ExtractField)]
pub struct VariableMessageContext<'a> {
	pub network_interface: &'a mut NodeNetworkInterface,
}

#[message_handler_data]
impl MessageHandler<VariableMessage, VariableMessageContext<'_>> for VariableMessageHandler {
	fn process_message(&mut self, message: VariableMessage, responses: &mut VecDeque<Message>, context: VariableMessageContext) {
		let VariableMessageContext { network_interface } = context;
		match message {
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
		}

		responses.add(InspectorMessage::Refresh);
		responses.add(NodeGraphMessage::RunDocumentGraph);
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

fn modify_variable(id: VariableId, _responses: &mut VecDeque<Message>, network_interface: &mut NodeNetworkInterface, f: impl FnOnce(VariableMut<'_>)) {
	match network_interface.variable_mut(id) {
		Some(variable) => f(variable),
		None => warn!("Attempt to modify non-existant variable {id:?}"),
	}
}

fn modify_palette(id: PaletteId, _responses: &mut VecDeque<Message>, network_interface: &mut NodeNetworkInterface, f: impl FnOnce(VariablePaletteMut<'_>)) {
	match network_interface.variable_palette_mut(id) {
		Some(palette) => f(palette),
		None => warn!("Attempt to modify non-existant palette {id:?}"),
	}
}

fn modify_variables(_responses: &mut VecDeque<Message>, f: impl FnOnce()) {
	f();
}
