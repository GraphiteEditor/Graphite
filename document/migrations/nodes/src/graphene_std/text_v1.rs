use migration_core::attr::node::VISIBLE;
use migration_core::attr::node::ui::POSITION;
use migration_core::{Attributes, CHAIN_WIDTH, Downstream, Graph, InputConnector, NewNode, Node, NodeInput, OutputConnector, Position, decl, literal, migration};
use serde::{Deserialize, Serialize};

/// Frozen mirror of the `TaggedValue` variants this migration writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	Number(f64),
	Bool(bool),
	Color(Color),
	GradientRamp(GradientRamp),
	DAffine2([f64; 6]),
}

#[derive(Serialize, Deserialize)]
struct Color {
	red: f32,
	green: f32,
	blue: f32,
	alpha: f32,
	linear: bool,
}

#[derive(Serialize, Deserialize)]
struct GradientRamp {
	stops: GradientStops,
	gradient_space: GradientSpace,
}

#[derive(Serialize, Deserialize)]
struct GradientStops {
	color: Vec<Color>,
}

#[derive(Serialize, Deserialize)]
enum GradientSpace {
	OkLab,
}

/// Text without an appearance once drew in black, where it now draws nothing, so whatever read the text reads it through a black 'Fill'.
/// The nodes converting it to vector content still read it directly, since that never took on the black.
#[migration("graphene_std::text::TextNode"@1 => @2)]
pub fn text_v1(node: &Node, graph: &Graph, downstream: &mut Downstream, attributes: &mut Attributes) {
	let converters = [decl!("graphene_std::text::TextToVectorNode"@1), decl!("graphene_std::text::TextToVectorGlyphsNode"@1)];
	let converts = |consumer: &InputConnector| match consumer {
		InputConnector::Node { node, .. } => graph.declaration(*node).is_some_and(|declaration| converters.contains(&declaration)),
		InputConnector::Export { .. } => false,
	};

	let mut consumers = downstream.consumers(0);
	consumers.retain(|consumer| !converts(consumer));
	if consumers.is_empty() {
		return;
	}

	let fill = downstream.add_node(NewNode {
		declaration: decl!("graphene_core::vector::FillNode"@2),
		inputs: fill_inputs(NodeInput::Node { id: node.id(), index: 0 }).to_vec(),
	});
	for consumer in consumers {
		downstream.connect(OutputConnector { node: fill, output: 0 }, consumer);
	}

	// Hidden text passes on its empty primary input, which a 'Fill' can't take
	if !node.attributes().get_or(VISIBLE, true) {
		attributes.set(fill, VISIBLE, &false);
	}

	// The Fill takes the text's place, with the text before it
	if let Some(stored) = node.attributes().get_typed::<Position>(POSITION) {
		attributes.set(fill, POSITION, &stored);
	}
	attributes.set(node.id(), POSITION, &Position::Relative([-CHAIN_WIDTH, 0]));
}

/// A black 'Fill' of the `content`, with the defaults its definition gives a new node.
fn fill_inputs(content: NodeInput) -> [NodeInput; 8] {
	let color = |value: f32, alpha: f32| Color {
		red: value,
		green: value,
		blue: value,
		alpha,
		linear: true,
	};
	let backup_gradient = GradientRamp {
		stops: GradientStops {
			color: vec![color(0., 1.), color(1., 1.)],
		},
		gradient_space: GradientSpace::OkLab,
	};

	[
		content,
		literal(Tagged::Color(color(0., 1.))),
		literal(Tagged::Color(color(0., 0.))),
		literal(Tagged::GradientRamp(backup_gradient)),
		literal(Tagged::Number(0.)),
		literal(Tagged::Number(0.)),
		literal(Tagged::Bool(false)),
		literal(Tagged::DAffine2([1., 0., 0., 1., 0., 0.])),
	]
}

#[cfg(test)]
mod tests {
	use super::*;
	use document_graph_storage::{NodeId, ROOT_NETWORK, Registry, TimeStamp};
	use migration_core::Declaration;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const TEXT: Declaration = decl!("graphene_std::text::TextNode"@1);
	const FILL: Declaration = decl!("graphene_core::vector::FillNode"@2);

	fn contract() -> SourceContract {
		SourceContract::new(12, |random, _| literal(Tagged::Number(random.below(10) as f64)))
	}

	fn text_inputs() -> Vec<NodeInput> {
		(0..12).map(|index| literal(Tagged::Number(f64::from(index)))).collect()
	}

	fn wire(id: NodeId) -> NodeInput {
		NodeInput::Node { id, index: 0 }
	}

	/// The node read by the first input of `node`.
	fn source_of(fixture: &Fixture, migrated: &Registry, node: NodeId) -> NodeId {
		let NodeInput::Node { id, .. } = fixture.inputs(migrated, node)[0] else {
			panic!("{node:?} should read a node")
		};
		id
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&TextV1, &contract());
		check_undo(&TextV1, &contract());
	}

	#[test]
	fn text_drawn_as_text_gains_a_black_fill() {
		let mut fixture = Fixture::new(&TextV1);
		let text = fixture.add(TEXT, text_inputs());
		let consumer = fixture.add(decl!("migration_testing::consumer"@1), vec![wire(text)]);
		fixture.export(wire(text));

		let position = Position::Relative([-7, 3]);
		let attributes = fixture.registry.node_instances.get_mut(&text).unwrap().attributes_mut();
		attributes.set_serialized(POSITION, &position, TimeStamp::ORIGIN).unwrap();

		let migrated = fixture.migrate(&TextV1).unwrap();

		let fill = source_of(&fixture, &migrated, consumer);
		assert_eq!(fixture.declaration_of(&migrated, fill), Some(FILL));
		assert_eq!(fixture.inputs(&migrated, fill), fill_inputs(wire(text)));
		assert_eq!(migrated.networks[&ROOT_NETWORK].exports[0].target, Some(wire(fill)));

		assert_eq!(fixture.declaration_of(&migrated, text), Some(decl!("graphene_std::text::TextNode"@2)));
		assert_eq!(fixture.inputs(&migrated, text), text_inputs());

		let position_of = |node: NodeId| migrated.node_instances[&node].attributes().get_typed::<Position>(POSITION);
		assert_eq!(position_of(fill), Some(position));
		assert_eq!(position_of(text), Some(Position::Relative([-CHAIN_WIDTH, 0])));
	}

	#[test]
	fn text_converted_to_vector_content_is_left_unpainted() {
		for converter in [decl!("graphene_std::text::TextToVectorNode"@1), decl!("graphene_std::text::TextToVectorGlyphsNode"@1)] {
			let mut fixture = Fixture::new(&TextV1);
			let text = fixture.add(TEXT, text_inputs());
			let converted = fixture.add(converter, vec![wire(text)]);
			let node_count = fixture.registry.node_instances.len();

			let migrated = fixture.migrate(&TextV1).unwrap();
			assert_eq!(source_of(&fixture, &migrated, converted), text);
			assert_eq!(migrated.node_instances.len(), node_count);

			// Only the readers that don't convert the text take the Fill
			let consumer = fixture.add(decl!("migration_testing::consumer"@1), vec![wire(text)]);
			let migrated = fixture.migrate(&TextV1).unwrap();
			assert_eq!(source_of(&fixture, &migrated, converted), text);
			assert_eq!(fixture.declaration_of(&migrated, source_of(&fixture, &migrated, consumer)), Some(FILL));
		}
	}

	#[test]
	fn hidden_text_gains_a_hidden_fill() {
		let mut fixture = Fixture::new(&TextV1);
		let text = fixture.add(TEXT, text_inputs());
		let consumer = fixture.add(decl!("migration_testing::consumer"@1), vec![wire(text)]);
		let attributes = fixture.registry.node_instances.get_mut(&text).unwrap().attributes_mut();
		attributes.set_serialized(VISIBLE, &false, TimeStamp::ORIGIN).unwrap();

		let migrated = fixture.migrate(&TextV1).unwrap();
		let fill = source_of(&fixture, &migrated, consumer);
		assert!(!migrated.node_instances[&fill].attributes().get_or(VISIBLE, true));
	}
}
