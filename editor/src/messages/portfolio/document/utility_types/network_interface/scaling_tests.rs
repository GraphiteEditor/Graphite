//! Timing sweeps and a position delta audit for the editor's fixed-point placement loops, run with
//! `cargo test -p graphite-editor --lib scaling_tests -- --ignored --nocapture --test-threads 1`.
//! Hypothesis: the loops in `try_set_upstream_to_chain` and `replace_inputs` look O(f²) for f feeders, but each write invalidates the cached
//! layout, so every following position query lays out the whole network again, making them O(f × n) for a network of n nodes.

use super::editor_delta::{EditorDelta, NodeMetadataChange};
use super::{InputConnector, NodeNetworkInterface, NodePersistentMetadata, NodePosition, NodeTemplate, NodeTypePersistentMetadata};
use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_document_node_type;
use crate::test_utils::test_prelude::*;
use graph_craft::document::NodeInput;
use graph_layout::{Layout, OnContact};
use graphene_std::uuid::NodeId;
use std::collections::HashMap;
use std::hint::black_box;
use std::time::{Duration, Instant};

const RUNS: u32 = 3;

fn fill_definition() -> DefinitionIdentifier {
	DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::fill::IDENTIFIER)
}

fn rectangle_definition() -> DefinitionIdentifier {
	DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::rectangle::IDENTIFIER)
}

fn merge_definition() -> DefinitionIdentifier {
	DefinitionIdentifier::Network("Merge".to_string())
}

fn relative(offset: IVec2) -> NodeTypePersistentMetadata {
	NodeTypePersistentMetadata::Node(NodePersistentMetadata::new(NodePosition::Relative(offset)))
}

/// A template of `definition` placed by `node_type`, reading the given nodes on the given inputs.
fn template(definition: &DefinitionIdentifier, node_type: NodeTypePersistentMetadata, inputs: &[(usize, NodeId)]) -> NodeTemplate {
	let mut template = resolve_document_node_type(definition).expect("the definition exists").default_node_template();
	template.node_type_metadata = node_type;
	for (index, upstream) in inputs {
		template.inputs[*index] = NodeInput::node(*upstream, 0);
	}
	template
}

/// Inserts every node at once, which is O(n) where wiring them one by one would lay out the network after each wire.
fn insert_all(network_interface: &mut NodeNetworkInterface, nodes: Vec<(NodeId, NodeTemplate)>) {
	let identity = nodes.iter().map(|(node_id, _)| (*node_id, *node_id)).collect();
	network_interface.insert_node_group(nodes, identity, &[]);
}

/// A line of `padding` unrelated nodes far from everything else, which only makes each layout of the network cost more.
fn padding_line(padding: u32) -> Vec<(NodeId, NodeTemplate)> {
	let node_ids: Vec<NodeId> = (0..padding).map(|_| NodeId::new()).collect();
	node_ids
		.iter()
		.enumerate()
		.map(|(index, node_id)| {
			let node_type = if index == 0 {
				NodeTypePersistentMetadata::node(IVec2::new(-1_000, -1_000))
			} else {
				relative(IVec2::new(-7, 0))
			};
			let reads_next = node_ids.get(index + 1).map(|next| vec![(0, *next)]).unwrap_or_default();
			(*node_id, template(&fill_definition(), node_type, &reads_next))
		})
		.collect()
}

struct ChainFixture {
	layer: NodeId,
	chain: Vec<NodeId>,
	feeders: Vec<NodeId>,
}

/// A layer whose chain of `chain_length` nodes sits one column left of where it snaps, each chain node also reading a feeder below it.
/// Snapping the chain moves it one column right, so the loop puts each of the `chain_length` feeders back where it was drawn.
async fn chain_with_feeders(chain_length: usize, padding: u32) -> (EditorTestUtils, ChainFixture) {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let fixture = ChainFixture {
		layer: NodeId::new(),
		chain: (0..chain_length).map(|_| NodeId::new()).collect(),
		feeders: (0..chain_length).map(|_| NodeId::new()).collect(),
	};

	let mut nodes = Vec::new();
	let first_link = fixture.chain[0];
	let layer_type = NodeTypePersistentMetadata::layer(IVec2::new(200, 0));
	nodes.push((fixture.layer, template(&merge_definition(), layer_type, &[(1, first_link)])));
	for (index, (link, feeder)) in fixture.chain.iter().zip(&fixture.feeders).enumerate() {
		let offset = if index == 0 { IVec2::new(-8, 0) } else { IVec2::new(-7, 0) };
		let mut inputs = vec![(1, *feeder)];
		if let Some(next_link) = fixture.chain.get(index + 1) {
			inputs.push((0, *next_link));
		}
		nodes.push((*link, template(&fill_definition(), relative(offset), &inputs)));
		nodes.push((*feeder, template(&rectangle_definition(), relative(IVec2::new(-7, 3)), &[])));
	}
	nodes.extend(padding_line(padding));

	insert_all(&mut editor.active_document_mut().network_interface, nodes);
	(editor, fixture)
}

struct RewireFixture {
	node: NodeId,
	new_upstream: [NodeId; 2],
}

/// A node reading two nodes that other readers further down also read, about to be rewired to read two other such nodes instead.
/// Both pairs change owner, so the loop places all four back where they were drawn.
async fn node_about_to_be_rewired(padding: u32) -> (EditorTestUtils, RewireFixture) {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;

	let node = NodeId::new();
	let old_upstream = [NodeId::new(), NodeId::new()];
	let new_upstream = [NodeId::new(), NodeId::new()];
	let lower_readers = [NodeId::new(), NodeId::new(), NodeId::new(), NodeId::new()];

	let mut nodes = vec![(
		node,
		template(&fill_definition(), NodeTypePersistentMetadata::node(IVec2::ZERO), &[(0, old_upstream[0]), (1, old_upstream[1])]),
	)];
	for (index, upstream) in old_upstream.iter().chain(&new_upstream).enumerate() {
		let y = 3 * index as i32;
		nodes.push((*upstream, template(&rectangle_definition(), relative(IVec2::new(-7, y)), &[])));
		let reader_position = IVec2::new(10 * index as i32, 40);
		nodes.push((lower_readers[index], template(&fill_definition(), NodeTypePersistentMetadata::node(reader_position), &[(0, *upstream)])));
	}
	nodes.extend(padding_line(padding));

	insert_all(&mut editor.active_document_mut().network_interface, nodes);
	(editor, RewireFixture { node, new_upstream })
}

/// How long a full layout of the root network takes, the unit the hypothesis counts in.
fn one_layout(network_interface: &NodeNetworkInterface) -> Duration {
	fastest_of_runs(|| {
		let (_, graph) = network_interface.layout_graph(&[]).expect("the root network lays out");
		black_box(Layout::new(&graph));
	})
}

fn fastest_of_runs(mut run: impl FnMut()) -> Duration {
	(0..RUNS)
		.map(|_| {
			let start = Instant::now();
			run();
			start.elapsed()
		})
		.min()
		.unwrap_or_default()
}

/// The least squares slope of log(time) over log(size), which is the exponent k of a cost growing as size^k.
fn log_log_slope(samples: &[(f64, Duration)]) -> f64 {
	let points: Vec<(f64, f64)> = samples.iter().map(|(size, time)| (size.ln(), time.as_secs_f64().ln())).collect();
	let count = points.len() as f64;
	let mean_x = points.iter().map(|(x, _)| x).sum::<f64>() / count;
	let mean_y = points.iter().map(|(_, y)| y).sum::<f64>() / count;

	let covariance: f64 = points.iter().map(|(x, y)| (x - mean_x) * (y - mean_y)).sum();
	let variance: f64 = points.iter().map(|(x, _)| (x - mean_x).powi(2)).sum();
	covariance / variance
}

/// What the position deltas of one operation wrote, and how much of it changed nothing in the end.
#[derive(Debug, Default)]
struct PositionWrites {
	writes: usize,
	nodes_written: usize,
	/// Writes beyond the first to the same node, which the final value supersedes.
	superseded: usize,
	/// Nodes written whose stored placement ends up as it began, so every write to them was a no-op overall.
	unchanged_in_the_end: usize,
}

impl std::fmt::Display for PositionWrites {
	fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
		let Self {
			writes,
			nodes_written,
			superseded,
			unchanged_in_the_end,
		} = self;
		write!(
			formatter,
			"{writes} position writes to {nodes_written} nodes, {superseded} superseded, {unchanged_in_the_end} nodes unchanged in the end"
		)
	}
}

fn stored_placements(network_interface: &NodeNetworkInterface) -> HashMap<NodeId, NodeTypePersistentMetadata> {
	let node_ids: Vec<NodeId> = network_interface.document_network().nodes.keys().copied().collect();
	node_ids
		.into_iter()
		.filter_map(|node_id| Some((node_id, network_interface.node_metadata(&node_id, &[])?.persistent_metadata.node_type_metadata.clone())))
		.collect()
}

/// Runs `operation` and audits the position deltas it records against the placements stored before and after it.
fn audit_position_writes(network_interface: &mut NodeNetworkInterface, operation: impl FnOnce(&mut NodeNetworkInterface)) -> PositionWrites {
	network_interface.take_deltas();
	let before = stored_placements(network_interface);

	operation(network_interface);

	let after = stored_placements(network_interface);
	let mut writes_per_node: HashMap<NodeId, usize> = HashMap::new();
	for delta in network_interface.take_deltas() {
		if let EditorDelta::NodeMetadata {
			node_id,
			change: NodeMetadataChange::Position(_) | NodeMetadataChange::NodeType(_),
			..
		} = delta
		{
			*writes_per_node.entry(node_id).or_default() += 1;
		}
	}

	PositionWrites {
		writes: writes_per_node.values().sum(),
		nodes_written: writes_per_node.len(),
		superseded: writes_per_node.values().map(|writes| writes - 1).sum(),
		unchanged_in_the_end: writes_per_node.keys().filter(|node_id| before.get(node_id) == after.get(node_id)).count(),
	}
}

async fn time_snapping_a_chain(chain_length: usize, padding: u32) -> Duration {
	let mut times = Vec::new();
	let mut layout_time = Duration::MAX;
	let mut audit = PositionWrites::default();
	let mut node_count = 0;

	for _ in 0..RUNS {
		let (mut editor, fixture) = chain_with_feeders(chain_length, padding).await;
		let network_interface = &mut editor.active_document_mut().network_interface;
		node_count = network_interface.document_network().nodes.len();
		layout_time = layout_time.min(one_layout(network_interface));

		let feeders_before = network_interface.positions(fixture.feeders.iter().copied(), &[]);
		audit = audit_position_writes(network_interface, |network_interface| {
			let start = Instant::now();
			network_interface.try_set_upstream_to_chain(&InputConnector::layer_secondary_input(fixture.layer), &[]);
			times.push(start.elapsed());
		});

		assert!(fixture.chain.iter().all(|link| network_interface.is_chain(link, &[])), "The whole chain should snap");
		assert_eq!(
			network_interface.positions(fixture.feeders.iter().copied(), &[]),
			feeders_before,
			"The feeders should stay where they were drawn"
		);
	}

	let snapping = times.into_iter().min().unwrap_or_default();
	let layouts = snapping.as_secs_f64() / layout_time.as_secs_f64();
	println!("{chain_length:5} feeders | {node_count:6} nodes | layout {layout_time:>10.3?} | snapping {snapping:>10.3?} | {layouts:7.1} layouts | {audit}");
	snapping
}

async fn time_rewiring(padding: u32) -> Duration {
	let mut times = Vec::new();
	let mut layout_time = Duration::MAX;
	let mut audit = PositionWrites::default();
	let mut node_count = 0;

	for _ in 0..RUNS {
		let (mut editor, fixture) = node_about_to_be_rewired(padding).await;
		let network_interface = &mut editor.active_document_mut().network_interface;
		node_count = network_interface.document_network().nodes.len();
		layout_time = layout_time.min(one_layout(network_interface));

		let mut rewired = network_interface.create_node_template(&fixture.node, &[]).expect("the node has a template");
		rewired.inputs[0] = NodeInput::node(fixture.new_upstream[0], 0);
		rewired.inputs[1] = NodeInput::node(fixture.new_upstream[1], 0);

		let rewired_nodes: Vec<NodeId> = network_interface.document_network().nodes.keys().copied().collect();
		let drawn_before = network_interface.positions(rewired_nodes.iter().copied(), &[]);
		audit = audit_position_writes(network_interface, |network_interface| {
			let start = Instant::now();
			network_interface.replace_inputs(&fixture.node, &[], &mut rewired);
			times.push(start.elapsed());
		});

		assert_eq!(
			network_interface.positions(rewired_nodes.iter().copied(), &[]),
			drawn_before,
			"Rewiring should leave every node where it was drawn"
		);
	}

	let rewiring = times.into_iter().min().unwrap_or_default();
	let layouts = rewiring.as_secs_f64() / layout_time.as_secs_f64();
	println!("    4 rewired | {node_count:6} nodes | layout {layout_time:>10.3?} | rewiring {rewiring:>10.3?} | {layouts:7.1} layouts | {audit}");
	rewiring
}

#[tokio::test]
#[ignore = "Timing sweep, run explicitly"]
async fn snapping_a_chain_scales_with_feeders_times_network_size() {
	println!("\nVarying the feeders f with the network fixed (expect slope 1 if each feeder costs a layout, 2 if the loop is O(f²) in layouts):");
	let mut by_feeders = Vec::new();
	for chain_length in [10, 20, 40, 80, 160] {
		by_feeders.push((chain_length as f64, time_snapping_a_chain(chain_length, 2_000).await));
	}
	println!("slope over f: {:.2}", log_log_slope(&by_feeders));

	println!("\nVarying the network size n with the feeders fixed (expect slope 1 if each feeder costs a layout):");
	let mut by_padding = Vec::new();
	for padding in [500, 1_000, 2_000, 4_000, 8_000] {
		by_padding.push((f64::from(padding), time_snapping_a_chain(40, padding).await));
	}
	println!("slope over n: {:.2}", log_log_slope(&by_padding));
}

#[tokio::test]
#[ignore = "Timing sweep, run explicitly"]
async fn rewiring_a_node_scales_with_network_size() {
	println!("\nVarying the network size n with 4 rewired nodes (expect slope 1, a few layouts per call):");
	let mut by_padding = Vec::new();
	for padding in [500, 1_000, 2_000, 4_000, 8_000] {
		by_padding.push((f64::from(padding), time_rewiring(padding).await));
	}
	println!("slope over n: {:.2}", log_log_slope(&by_padding));
}

#[tokio::test]
#[ignore = "Prints a position delta audit, run explicitly"]
async fn audit_position_writes_of_everyday_gestures() {
	let (mut editor, fixture) = chain_with_feeders(3, 0).await;
	let network_interface = &mut editor.active_document_mut().network_interface;
	let feeder = fixture.feeders[1];

	let snapping = audit_position_writes(network_interface, |network_interface| {
		network_interface.try_set_upstream_to_chain(&InputConnector::layer_secondary_input(fixture.layer), &[])
	});
	println!("\nsnapping a chain:              {snapping}");

	let snapping_again = audit_position_writes(network_interface, |network_interface| {
		network_interface.try_set_upstream_to_chain(&InputConnector::layer_secondary_input(fixture.layer), &[])
	});
	println!("snapping the same chain again: {snapping_again}");

	network_interface.selected_nodes_mut(&[]).expect("the root network has a selection").set_selected_nodes(vec![feeder]);
	let zero_drag = audit_position_writes(network_interface, |network_interface| {
		network_interface.drag_selected_nodes(IVec2::ZERO, OnContact::Push, &[]);
		network_interface.finish_drag(&[]);
	});
	println!("dragging nowhere:              {zero_drag}");

	let there_and_back = audit_position_writes(network_interface, |network_interface| {
		network_interface.shift_selected_nodes(IVec2::Y, &[]);
		network_interface.shift_selected_nodes(IVec2::NEG_Y, &[]);
	});
	println!("nudging down and back up:      {there_and_back}");

	network_interface
		.selected_nodes_mut(&[])
		.expect("the root network has a selection")
		.set_selected_nodes(vec![fixture.layer]);
	let layer_there_and_back = audit_position_writes(network_interface, |network_interface| {
		network_interface.shift_selected_nodes(IVec2::Y, &[]);
		network_interface.shift_selected_nodes(IVec2::NEG_Y, &[]);
	});
	println!("nudging the layer and back:    {layer_there_and_back}");
}
