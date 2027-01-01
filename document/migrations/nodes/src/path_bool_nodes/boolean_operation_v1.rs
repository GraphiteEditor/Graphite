use migration_core::attr::node::VISIBLE;
use migration_core::attr::node::ui::IS_LAYER;
use migration_core::{Attributes, Downstream, Graph, Implementation, InputConnector, MigrationError, NewNode, Node, NodeInput, OutputConnector, decl, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variant this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Integer(i64),
}

/// Boolean Operation now gives a list of pieces, and every operation of version 1 gives exactly one. A layer's content takes the list, but anything else
/// reading it might need a single shape (even a node mapping over the list passes on a list, and any node with fitting inputs can be shown as a layer),
/// so each of those reads the one piece through 'Item at Index'.
/// A disabled operation passed its content through whole, and so does the 'Item at Index' after it, disabled too.
#[migration("path_bool_nodes::BooleanOperationNode"@1 => @2)]
pub fn boolean_operation_v1(node: &Node, graph: &Graph, downstream: &mut Downstream, attributes: &mut Attributes) -> Result<(), MigrationError> {
	const LAYER_CONTENT: u32 = 1;
	let is_layer = |id| {
		graph
			.node(id)
			.is_some_and(|node| node.attributes().get_or(IS_LAYER, false) && matches!(node.implementation(), Implementation::Network(_)))
	};
	let is_layer_content = |consumer: &InputConnector| match consumer {
		InputConnector::Node { node, input } => *input == LAYER_CONTENT && is_layer(*node),
		InputConnector::Export { .. } => false,
	};
	let single: Vec<InputConnector> = downstream.consumers(0).into_iter().filter(|consumer| !is_layer_content(consumer)).collect();
	if single.is_empty() {
		return Ok(());
	}

	let only_piece = downstream.add_node(NewNode {
		declaration: decl!("graphic_nodes::graphic::ItemAtIndexNode"@1),
		inputs: vec![NodeInput::Node { id: node.id(), index: 0 }, literal(Tagged::Integer(0))],
	});
	for consumer in single {
		downstream.connect(OutputConnector { node: only_piece, output: 0 }, consumer);
	}
	if !node.attributes().get_or(VISIBLE, true) {
		attributes.set(only_piece, VISIBLE, &false);
	}

	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use document_graph_storage::{ROOT_NETWORK, TimeStamp};
	use migration_core::Declaration;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const BOOLEAN_OPERATION: Declaration = decl!("path_bool_nodes::BooleanOperationNode"@1);
	const CONSUMER: Declaration = decl!("migration_testing::consumer"@1);
	const ITEM_AT_INDEX: Declaration = decl!("graphic_nodes::graphic::ItemAtIndexNode"@1);

	fn contract() -> SourceContract {
		SourceContract {
			reads_own_output: |slot| slot == 0,
			..SourceContract::new(2, |random, _| literal(random.below(4) as f64))
		}
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&BooleanOperationV1, &contract());
		check_undo(&BooleanOperationV1, &contract());
	}

	#[test]
	fn everything_but_a_layer_reads_the_one_piece_through_item_at_index() {
		let mut fixture = Fixture::new(&BooleanOperationV1);
		let anchor = fixture.add(BOOLEAN_OPERATION, vec![literal(0.), literal(0.)]);
		let primary = fixture.add(CONSUMER, vec![NodeInput::Node { id: anchor, index: 0 }, literal(0.)]);
		let secondary = fixture.add(CONSUMER, vec![literal(0.), NodeInput::Node { id: anchor, index: 0 }]);
		fixture.export(NodeInput::Node { id: anchor, index: 0 });
		let migrated = fixture.migrate(&BooleanOperationV1).unwrap();

		let NodeInput::Node { id: piece, .. } = fixture.inputs(&migrated, primary)[0].clone() else {
			panic!("the primary input reads a node")
		};
		assert_eq!(fixture.declaration_of(&migrated, piece), Some(ITEM_AT_INDEX));
		assert_eq!(fixture.inputs(&migrated, piece), vec![NodeInput::Node { id: anchor, index: 0 }, literal(Tagged::Integer(0))]);
		assert_eq!(fixture.inputs(&migrated, secondary)[1], NodeInput::Node { id: piece, index: 0 });

		let export = migrated.networks.get(&ROOT_NETWORK).and_then(|network| network.exports.first()).and_then(|slot| slot.target.clone());
		assert_eq!(export, Some(NodeInput::Node { id: piece, index: 0 }));
	}

	#[test]
	fn only_a_layer_takes_every_piece_as_its_content() {
		let mut fixture = Fixture::new(&BooleanOperationV1);
		let anchor = fixture.add(BOOLEAN_OPERATION, vec![literal(0.), literal(0.)]);
		let content = || vec![literal(0.), NodeInput::Node { id: anchor, index: 0 }];
		let (layer, _) = fixture.add_network(decl!(network "Merge"@1), content());
		let shown_as_layer = fixture.add(CONSUMER, content());
		for node in [layer, shown_as_layer] {
			let attributes = fixture.registry.node_instances.get_mut(&node).unwrap().attributes_mut();
			attributes.set_serialized(IS_LAYER, &true, TimeStamp::ORIGIN).unwrap();
		}
		let migrated = fixture.migrate(&BooleanOperationV1).unwrap();
		assert_eq!(fixture.inputs(&migrated, layer)[1], NodeInput::Node { id: anchor, index: 0 });

		// Any other node only looks like one
		let NodeInput::Node { id: piece, .. } = fixture.inputs(&migrated, shown_as_layer)[1].clone() else {
			panic!("the node shown as a layer reads a node")
		};
		assert_eq!(fixture.declaration_of(&migrated, piece), Some(ITEM_AT_INDEX));
	}

	#[test]
	fn a_disabled_operation_passes_its_content_through_a_disabled_item_at_index() {
		let mut fixture = Fixture::new(&BooleanOperationV1);
		let anchor = fixture.add(BOOLEAN_OPERATION, vec![literal(0.), literal(0.)]);
		let attributes = fixture.registry.node_instances.get_mut(&anchor).unwrap().attributes_mut();
		attributes.set_serialized(VISIBLE, &false, TimeStamp::ORIGIN).unwrap();
		let consumer = fixture.add(CONSUMER, vec![NodeInput::Node { id: anchor, index: 0 }]);
		let migrated = fixture.migrate(&BooleanOperationV1).unwrap();

		let NodeInput::Node { id: piece, .. } = fixture.inputs(&migrated, consumer)[0].clone() else {
			panic!("the consumer reads a node")
		};
		let disabled = migrated.node_instances.get(&piece).is_some_and(|node| !node.attributes().get_or(VISIBLE, true));
		assert!(disabled);
	}
}
