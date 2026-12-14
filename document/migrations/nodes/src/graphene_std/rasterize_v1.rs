use migration_core::{Declaration, Graph, InputConnector, Inputs, MigrationError, NewNode, Node, NodeInput, OutputConnector, Upstream, decl, encode, literal, literal_of, migration};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const FOOTPRINT: u32 = 1;
const RASTERIZE: Declaration = decl!("graphene_std::platform_application_io::RasterizeNode"@1);

/// Matched at any version, since naming one would order this migration after the one turning 'Footprint Value' into it, which must come after.
const PASSTHROUGH: &str = "graphene_core::ops::PassthroughNode";

/// The default area, a square 1000 px across centered at (500, 500), and its resolution of one pixel per px.
const DEFAULT_TRANSFORM: [f64; 6] = [1000., 0., 0., 1000., 500., 500.];
const DEFAULT_RESOLUTION: [f64; 2] = [1000., 1000.];

/// A translation by half a unit, which moves a unit square anchored at its corner to one centered on the origin.
const CORNER_TO_CENTER: [f64; 6] = [1., 0., 0., 1., 0.5, 0.5];

/// Frozen mirror of the `TaggedValue` variants this migration reads and writes.
#[derive(Serialize, Deserialize)]
enum Tagged {
	DVec2([f64; 2]),
	DAffine2([f64; 6]),
	Footprint(Footprint),
}

/// Frozen mirror of the removed `Footprint` value, leaving out the render quality 'Rasterize' ignored.
#[derive(Serialize, Deserialize)]
struct Footprint {
	transform: [f64; 6],
	resolution: [u32; 2],
}

/// 'Rasterize' takes its footprint's area as a transform placing a unit square centered on its origin, rather than anchored at its corner,
/// then its resolution. A 'Footprint Value' node feeding it, directly or through reroutes, hands over its own inputs and goes once nothing
/// else reads it. Any other wire can't be read before it runs, so it leaves the defaults, shown in the graph.
#[migration("graphene_std::platform_application_io::RasterizeNode"@1 => @2)]
pub fn rasterize_v1(node: &Node, graph: &Graph, inputs: &mut Inputs, upstream: &mut Upstream) -> Result<(), MigrationError> {
	let Some(footprint) = node.inputs().get(FOOTPRINT as usize) else {
		return Err(MigrationError::invariant("Rasterize has a Footprint input"));
	};
	let footprint = through_reroutes(*graph, &footprint.input);

	let (transform, resolution) = match footprint {
		NodeInput::Value { exposed, .. } => match literal_of::<Tagged>(footprint) {
			Some(Tagged::Footprint(footprint)) => (
				value(Tagged::DAffine2(centered(footprint.transform)), *exposed),
				value(Tagged::DVec2(footprint.resolution.map(f64::from)), *exposed),
			),
			_ => defaults(*exposed),
		},
		NodeInput::Node { id, index: 0 } if graph.declaration(*id) == Some(decl!("math_nodes::FootprintValueNode"@1)) => {
			let parameters = graph.node(*id).map(|footprint_value| footprint_value.inputs()).and_then(|slots| Some((slots.get(1)?, slots.get(2)?)));
			let Some((transform, resolution)) = parameters else {
				return Err(MigrationError::invariant("Footprint Value has Transform and Resolution inputs"));
			};

			// Each Rasterize node it feeds takes over its inputs, so it's only needed by whatever else reads it
			let readers = graph.consumers(OutputConnector { node: *id, output: 0 });
			let only_feeds_rasterize = readers
				.iter()
				.all(|reader| matches!(reader, InputConnector::Node { node, input: FOOTPRINT } if graph.declaration(*node) == Some(RASTERIZE)));
			if only_feeds_rasterize {
				upstream.remove_node(*id);
			}

			let multiply = decl!("math_nodes::MultiplyNode"@1);
			(centered_transform_input(&transform.input, multiply, upstream), resolution.input.clone())
		}
		_ => defaults(true),
	};

	inputs.set(FOOTPRINT, transform);
	inputs.insert(FOOTPRINT + 1, resolution);
	Ok(())
}

/// Where `input` reads from past any 'Passthrough' nodes rerouting it, which pass their content along unchanged.
fn through_reroutes<'a>(graph: Graph<'a>, mut input: &'a NodeInput) -> &'a NodeInput {
	let mut visited = HashSet::new();

	// A cycle of reroutes leads nowhere else, so revisiting one ends the walk
	while let NodeInput::Node { id, index: 0 } = input
		&& visited.insert(*id)
		&& graph.declaration(*id).is_some_and(|declaration| declaration.identifier == PASSTHROUGH)
		&& let Some(content) = graph.node(*id).and_then(|node| node.inputs().first())
	{
		input = &content.input;
	}

	input
}

/// The area transform from a 'Footprint Value' node's transform input, through a `multiply` node centering its unit square if it's wired.
fn centered_transform_input(transform: &NodeInput, multiply: Declaration, upstream: &mut Upstream) -> NodeInput {
	match transform {
		NodeInput::Value { exposed, .. } => match literal_of::<Tagged>(transform) {
			Some(Tagged::DAffine2(transform)) => value(Tagged::DAffine2(centered(transform)), *exposed),
			_ => value(Tagged::DAffine2(DEFAULT_TRANSFORM), *exposed),
		},
		wire => {
			let multiply = upstream.add_node(NewNode {
				declaration: multiply,
				inputs: vec![wire.clone(), literal(Tagged::DAffine2(CORNER_TO_CENTER))],
			});
			NodeInput::Node { id: multiply, index: 0 }
		}
	}
}

/// The transform placing a unit square centered on its origin over the one `transform` places anchored at its corner, which is `transform`
/// followed by a translation of half a unit, computed in the order a `DAffine2` product computes it.
fn centered([x_axis_x, x_axis_y, y_axis_x, y_axis_y, translation_x, translation_y]: [f64; 6]) -> [f64; 6] {
	[
		x_axis_x,
		x_axis_y,
		y_axis_x,
		y_axis_y,
		x_axis_x * 0.5 + y_axis_x * 0.5 + translation_x,
		x_axis_y * 0.5 + y_axis_y * 0.5 + translation_y,
	]
}

fn defaults(exposed: bool) -> (NodeInput, NodeInput) {
	(value(Tagged::DAffine2(DEFAULT_TRANSFORM), exposed), value(Tagged::DVec2(DEFAULT_RESOLUTION), exposed))
}

fn value(value: Tagged, exposed: bool) -> NodeInput {
	NodeInput::Value { value: encode(&value), exposed }
}

#[cfg(test)]
mod tests {
	use super::*;
	use migration_runner::testing::{Fixture, SourceContract, check_commutation, check_undo};

	const FOOTPRINT_VALUE: Declaration = decl!("math_nodes::FootprintValueNode"@1);

	fn contract() -> SourceContract {
		SourceContract::new(3, |random, slot| match slot {
			1 => literal(Tagged::Footprint(Footprint {
				transform: [random.below(10) as f64, 0., 0., random.below(10) as f64, random.below(10) as f64, random.below(10) as f64],
				resolution: [random.below(10) as u32, random.below(10) as u32],
			})),
			_ => literal(random.below(10) as f64),
		})
	}

	/// Rasterize's inputs with `footprint` between its artwork and its executor.
	fn rasterize_inputs(footprint: NodeInput) -> Vec<NodeInput> {
		vec![literal(0.), footprint, NodeInput::Scope("wgpu-executor".into())]
	}

	/// Rasterize's migrated inputs with `transform` and `resolution` between its artwork and its executor.
	fn migrated_inputs(transform: NodeInput, resolution: NodeInput) -> Vec<NodeInput> {
		vec![literal(0.), transform, resolution, NodeInput::Scope("wgpu-executor".into())]
	}

	fn footprint_value_inputs(transform: NodeInput, resolution: NodeInput) -> Vec<NodeInput> {
		vec![literal(()), transform, resolution]
	}

	#[test]
	fn rewrites_history() {
		check_commutation(&RasterizeV1, &contract());
		check_undo(&RasterizeV1, &contract());
	}

	#[test]
	fn a_footprint_becomes_the_transform_centered_on_its_area_and_its_resolution() {
		// The 64 by 32 pixel footprint over the 500 by 250 px rectangle from (-20, 40)
		let footprint = Footprint {
			transform: [500., 0., 0., 250., -20., 40.],
			resolution: [64, 32],
		};

		let mut fixture = Fixture::new(&RasterizeV1);
		let rasterize = fixture.add(RASTERIZE, rasterize_inputs(literal(Tagged::Footprint(footprint))));
		let migrated = fixture.migrate(&RasterizeV1).unwrap();

		let expected = migrated_inputs(literal(Tagged::DAffine2([500., 0., 0., 250., 230., 165.])), literal(Tagged::DVec2([64., 32.])));
		assert_eq!(fixture.declaration_of(&migrated, rasterize), Some(decl!("graphene_std::platform_application_io::RasterizeNode"@2)));
		assert_eq!(fixture.inputs(&migrated, rasterize), expected);
	}

	#[test]
	fn the_default_footprint_becomes_the_default_area_and_resolution() {
		let footprint = Footprint {
			transform: [1000., 0., 0., 1000., 0., 0.],
			resolution: [1000, 1000],
		};

		let mut fixture = Fixture::new(&RasterizeV1);
		let rasterize = fixture.add(RASTERIZE, rasterize_inputs(literal(Tagged::Footprint(footprint))));
		let migrated = fixture.migrate(&RasterizeV1).unwrap();

		let (transform, resolution) = defaults(false);
		assert_eq!(fixture.inputs(&migrated, rasterize), migrated_inputs(transform, resolution));
	}

	#[test]
	fn a_footprint_value_node_hands_over_its_inputs_and_goes() {
		let transform = literal(Tagged::DAffine2([300., 0., 0., 200., 10., 20.]));
		let mut fixture = Fixture::new(&RasterizeV1);
		let resolution_source = fixture.add(decl!("migration_testing::consumer"@1), Vec::new());
		let resolution = NodeInput::Node { id: resolution_source, index: 0 };
		let footprint_value = fixture.add(FOOTPRINT_VALUE, footprint_value_inputs(transform, resolution.clone()));
		let first = fixture.add(RASTERIZE, rasterize_inputs(NodeInput::Node { id: footprint_value, index: 0 }));
		let second = fixture.add(RASTERIZE, rasterize_inputs(NodeInput::Node { id: footprint_value, index: 0 }));
		let migrated = fixture.migrate(&RasterizeV1).unwrap();

		let expected = migrated_inputs(literal(Tagged::DAffine2([300., 0., 0., 200., 160., 120.])), resolution);
		assert_eq!(fixture.inputs(&migrated, first), expected);
		assert_eq!(fixture.inputs(&migrated, second), expected);
		assert_eq!(fixture.declaration_of(&migrated, footprint_value), None, "nothing else reads the Footprint Value node");
	}

	#[test]
	fn a_footprint_value_node_hands_over_its_inputs_through_reroutes() {
		let transform = literal(Tagged::DAffine2([300., 0., 0., 200., 10., 20.]));
		let resolution = literal(Tagged::DVec2([30., 20.]));
		let mut fixture = Fixture::new(&RasterizeV1);
		let footprint_value = fixture.add(FOOTPRINT_VALUE, footprint_value_inputs(transform, resolution.clone()));
		let first_reroute = fixture.add(decl!("graphene_core::ops::PassthroughNode"@1), vec![NodeInput::Node { id: footprint_value, index: 0 }]);
		let second_reroute = fixture.add(decl!("graphene_core::ops::PassthroughNode"@2), vec![NodeInput::Node { id: first_reroute, index: 0 }]);
		let rasterize = fixture.add(RASTERIZE, rasterize_inputs(NodeInput::Node { id: second_reroute, index: 0 }));
		let migrated = fixture.migrate(&RasterizeV1).unwrap();

		let expected = migrated_inputs(literal(Tagged::DAffine2([300., 0., 0., 200., 160., 120.])), resolution);
		assert_eq!(fixture.inputs(&migrated, rasterize), expected);
		assert_eq!(
			fixture.declaration_of(&migrated, footprint_value),
			Some(FOOTPRINT_VALUE),
			"the reroute still reads the Footprint Value node"
		);
	}

	#[test]
	fn a_wired_footprint_value_transform_reaches_the_area_through_a_multiply_node() {
		let mut fixture = Fixture::new(&RasterizeV1);
		let transform_source = fixture.add(decl!("migration_testing::consumer"@1), Vec::new());
		let wire = NodeInput::Node { id: transform_source, index: 0 };
		let footprint_value = fixture.add(FOOTPRINT_VALUE, footprint_value_inputs(wire.clone(), literal(Tagged::DVec2([30., 20.]))));
		let rasterize = fixture.add(RASTERIZE, rasterize_inputs(NodeInput::Node { id: footprint_value, index: 0 }));
		let migrated = fixture.migrate(&RasterizeV1).unwrap();

		let inputs = fixture.inputs(&migrated, rasterize);
		let NodeInput::Node { id: multiply, index: 0 } = inputs[1] else {
			panic!("the area should be wired from a Multiply node");
		};
		assert_eq!(inputs, migrated_inputs(NodeInput::Node { id: multiply, index: 0 }, literal(Tagged::DVec2([30., 20.]))));
		assert_eq!(fixture.declaration_of(&migrated, multiply), Some(decl!("math_nodes::MultiplyNode"@1)));
		assert_eq!(fixture.inputs(&migrated, multiply), [wire, literal(Tagged::DAffine2(CORNER_TO_CENTER))]);
	}

	#[test]
	fn a_footprint_value_node_read_elsewhere_stays() {
		let mut fixture = Fixture::new(&RasterizeV1);
		let footprint_value = fixture.add(FOOTPRINT_VALUE, footprint_value_inputs(literal(Tagged::DAffine2(CORNER_TO_CENTER)), literal(Tagged::DVec2([1., 1.]))));
		fixture.add(RASTERIZE, rasterize_inputs(NodeInput::Node { id: footprint_value, index: 0 }));
		fixture.export(NodeInput::Node { id: footprint_value, index: 0 });
		let migrated = fixture.migrate(&RasterizeV1).unwrap();

		assert_eq!(fixture.declaration_of(&migrated, footprint_value), Some(FOOTPRINT_VALUE));
	}

	#[test]
	fn any_other_wire_leaves_the_defaults_shown_in_the_graph() {
		let mut fixture = Fixture::new(&RasterizeV1);
		let source = fixture.add(decl!("migration_testing::consumer"@1), Vec::new());
		let rasterize = fixture.add(RASTERIZE, rasterize_inputs(NodeInput::Node { id: source, index: 0 }));
		let migrated = fixture.migrate(&RasterizeV1).unwrap();

		let (transform, resolution) = defaults(true);
		assert_eq!(fixture.inputs(&migrated, rasterize), migrated_inputs(transform, resolution));
	}
}
