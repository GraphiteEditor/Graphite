use migration_core::attr::node::VISIBLE;
use migration_core::attr::node::ui::POSITION;
use migration_core::{Attributes, CHAIN_WIDTH, Downstream, NewNode, Node, NodeInput, OutputConnector, Position, decl, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Number(f64),
	Bool(bool),
}

/// 'Noise Pattern' writes its value as the gray at that gamma-encoded level rather than as linear light, so whatever read it reads it through a
/// 'Gamma Correction' at its default gamma of 2.2, which turns the new gray back into about the old one.
#[migration("raster_nodes::std_nodes::NoisePatternNode"@1 => @2)]
pub fn noise_pattern_v1(node: &Node, downstream: &mut Downstream, attributes: &mut Attributes) {
	let consumers = downstream.consumers(0);
	if consumers.is_empty() {
		return;
	}

	let gamma_correction = downstream.add_node(NewNode {
		declaration: decl!("raster_nodes::adjustments::GammaCorrectionNode"@1),
		inputs: vec![NodeInput::Node { id: node.id(), index: 0 }, literal(Tagged::Number(2.2)), literal(Tagged::Bool(false))],
	});
	for consumer in consumers {
		downstream.connect(OutputConnector { node: gamma_correction, output: 0 }, consumer);
	}

	// A disabled pattern passes its primary input through, so its Gamma Correction is disabled too
	if !node.attributes().get_or(VISIBLE, true) {
		attributes.set(gamma_correction, VISIBLE, &false);
	}

	// The Gamma Correction takes the pattern's place, with the pattern before it
	if let Some(stored) = node.attributes().get_typed::<Position>(POSITION) {
		attributes.set(gamma_correction, POSITION, &stored);
	}
	attributes.set(node.id(), POSITION, &Position::Relative([-CHAIN_WIDTH, 0]));
}

#[cfg(test)]
mod tests {
	use super::*;
	use document_graph_storage::{Implementation, Network, NetworkId, NodeId, ROOT_NETWORK, TimeStamp};
	use migration_core::Declaration;
	use migration_core::attr::node::ui::IS_LAYER;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const NOISE_PATTERN: Declaration = decl!("raster_nodes::std_nodes::NoisePatternNode"@1);
	const GAMMA_CORRECTION: Declaration = decl!("raster_nodes::adjustments::GammaCorrectionNode"@1);
	const CONSUMER: Declaration = decl!("migration_testing::consumer"@1);

	fn contract() -> SourceContract {
		SourceContract::new(15, |random, _| literal(Tagged::Number(random.below(10) as f64)))
	}

	fn noise_inputs() -> Vec<NodeInput> {
		(0..15).map(|slot| literal(Tagged::Number(slot as f64))).collect()
	}

	fn wire(id: NodeId) -> NodeInput {
		NodeInput::Node { id, index: 0 }
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&NoisePatternV1, &contract());
		check_undo(&NoisePatternV1, &contract());
	}

	#[test]
	fn every_reader_reads_the_pattern_through_one_gamma_correction() {
		let mut fixture = Fixture::new(&NoisePatternV1);
		let noise = fixture.add(NOISE_PATTERN, noise_inputs());
		let both_slots = fixture.add(CONSUMER, vec![wire(noise), wire(noise)]);
		let second_slot = fixture.add(CONSUMER, vec![literal(Tagged::Number(0.)), wire(noise)]);
		fixture.export(wire(noise));
		let migrated = fixture.migrate(&NoisePatternV1).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, noise), Some(decl!("raster_nodes::std_nodes::NoisePatternNode"@2)));
		assert_eq!(fixture.inputs(&migrated, noise), noise_inputs());

		let NodeInput::Node { id: gamma_correction, .. } = fixture.inputs(&migrated, second_slot)[1] else {
			panic!("the consumer should read a node")
		};
		assert_eq!(fixture.declaration_of(&migrated, gamma_correction), Some(GAMMA_CORRECTION));
		assert_eq!(fixture.inputs(&migrated, gamma_correction), [wire(noise), literal(Tagged::Number(2.2)), literal(Tagged::Bool(false))]);

		assert_eq!(fixture.inputs(&migrated, both_slots), [wire(gamma_correction), wire(gamma_correction)]);
		assert_eq!(fixture.inputs(&migrated, second_slot)[0], literal(Tagged::Number(0.)));
		assert_eq!(migrated.networks[&ROOT_NETWORK].exports[0].target, Some(wire(gamma_correction)));
		assert_eq!(migrated.node_instances.len(), 4);
	}

	#[test]
	fn a_disabled_pattern_is_read_through_a_disabled_gamma_correction() {
		let visibility_of_gamma_correction = |visible: bool| {
			let mut fixture = Fixture::new(&NoisePatternV1);
			let noise = fixture.add(NOISE_PATTERN, noise_inputs());
			if !visible {
				let attributes = fixture.registry.node_instances.get_mut(&noise).unwrap().attributes_mut();
				attributes.set_serialized(VISIBLE, &false, TimeStamp::ORIGIN).unwrap();
			}
			let consumer = fixture.add(CONSUMER, vec![wire(noise)]);
			let migrated = fixture.migrate(&NoisePatternV1).unwrap();

			let NodeInput::Node { id: gamma_correction, .. } = fixture.inputs(&migrated, consumer)[0] else {
				panic!("the consumer should read a node")
			};
			migrated.node_instances[&gamma_correction].attributes().get_typed::<bool>(VISIBLE)
		};

		// Visible is the default, so only a disabled pattern writes it
		assert_eq!(visibility_of_gamma_correction(false), Some(false));
		assert_eq!(visibility_of_gamma_correction(true), None);
	}

	#[test]
	fn an_unread_pattern_gains_no_gamma_correction() {
		let mut fixture = Fixture::new(&NoisePatternV1);
		let noise = fixture.add(NOISE_PATTERN, noise_inputs());
		let migrated = fixture.migrate(&NoisePatternV1).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, noise), Some(decl!("raster_nodes::std_nodes::NoisePatternNode"@2)));
		assert_eq!(migrated.node_instances.len(), 1);
	}

	#[test]
	fn a_pattern_in_a_subgraph_is_read_through_a_gamma_correction_inside_it() {
		let mut fixture = Fixture::new(&NoisePatternV1);

		// A custom subgraph exporting the pattern, read by the root network's export
		let (subgraph, instance) = (NetworkId(100), NodeId(100));
		fixture.registry.networks.insert(subgraph, Network::default());
		let instance_node = document_graph_storage::Node::new(ROOT_NETWORK, Implementation::Network(subgraph), 0);
		fixture.registry.node_instances.insert(instance, instance_node);
		let noise = fixture.add_in(subgraph, NOISE_PATTERN, noise_inputs());
		fixture.export_from(subgraph, wire(noise));
		fixture.export(wire(instance));

		let migrated = fixture.migrate(&NoisePatternV1).unwrap();

		let Some(NodeInput::Node { id: gamma_correction, .. }) = migrated.networks[&subgraph].exports[0].target else {
			panic!("the subgraph's export should read a node")
		};
		assert_eq!(fixture.declaration_of(&migrated, gamma_correction), Some(GAMMA_CORRECTION));
		assert_eq!(migrated.node_instances[&gamma_correction].network(), subgraph);
		assert_eq!(fixture.inputs(&migrated, gamma_correction)[0], wire(noise));
		assert_eq!(migrated.networks[&ROOT_NETWORK].exports[0].target, Some(wire(instance)));
	}

	/// The positions of the pattern and its Gamma Correction after migrating a pattern at `position`, read by a layer's chain or by another node.
	fn placed_gamma_correction(position: Position, read_by_layer: bool) -> [Option<Position>; 2] {
		let mut fixture = Fixture::new(&NoisePatternV1);
		let noise = fixture.add(NOISE_PATTERN, noise_inputs());
		let attributes = fixture.registry.node_instances.get_mut(&noise).unwrap().attributes_mut();
		attributes.set_serialized(POSITION, &position, TimeStamp::ORIGIN).unwrap();

		let (reader, slot) = if read_by_layer {
			let layer = fixture.add(decl!("graphic_nodes::layer"@1), vec![literal(Tagged::Number(0.)), wire(noise)]);
			let attributes = fixture.registry.node_instances.get_mut(&layer).unwrap().attributes_mut();
			attributes.set_serialized(IS_LAYER, &true, TimeStamp::ORIGIN).unwrap();
			(layer, 1)
		} else {
			(fixture.add(CONSUMER, vec![wire(noise)]), 0)
		};

		let migrated = fixture.migrate(&NoisePatternV1).unwrap();
		let NodeInput::Node { id: gamma_correction, .. } = fixture.inputs(&migrated, reader)[slot] else {
			panic!("slot {slot} of the reader should read a node")
		};
		assert_eq!(fixture.declaration_of(&migrated, gamma_correction), Some(GAMMA_CORRECTION));

		[noise, gamma_correction].map(|node| migrated.node_instances[&node].attributes().get_typed::<Position>(POSITION))
	}

	#[test]
	fn the_gamma_correction_takes_the_place_of_a_chained_or_placed_pattern() {
		let chained = Position::Relative([-CHAIN_WIDTH, 0]);
		for (position, read_by_layer) in [(chained, true), (Position::Absolute([5, 5]), false)] {
			assert_eq!(placed_gamma_correction(position, read_by_layer), [Some(chained), Some(position)]);
		}
	}
}
