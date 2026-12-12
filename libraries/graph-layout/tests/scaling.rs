//! Timing sweeps checking how `with_room_made_below` scales, run with `cargo test --release -p graph-layout --test scaling -- --ignored --nocapture`.
//! Hypothesis: it costs one full layout for each shared node it puts back, so O(h × n) for h such nodes in a graph of n.

mod common;

use common::{CHAINED, at, layer, node, stacked, tall_node, wire};
use glam::IVec2;
use graph_layout::{CHAIN_WIDTH, Graph, Layout, Placement, with_room_made_below};
use std::hint::black_box;
use std::time::{Duration, Instant};

const BESIDE: Placement = Placement::Relative(IVec2::new(-CHAIN_WIDTH, 0));
const RUNS: u32 = 3;

/// A layer with tall content and, stacked below it, a layer whose chain node reads `shared` nodes that a node outside the stack also reads.
/// Making room below the top layer pushes the lower stack down and puts each shared node back, alongside a line of `padding` unrelated nodes.
fn stack_with_shared_content(shared: u32, padding: u32) -> Graph {
	let top_layer = layer(Placement::Absolute(IVec2::ZERO));
	let tall_content = tall_node(CHAINED, 30);
	let lower_layer = layer(stacked(0));
	let chain_node = node(CHAINED);
	let outside_reader = node(Placement::Absolute(IVec2::new(-50, 1_000_000)));
	let mut nodes = vec![top_layer, tall_content, lower_layer, chain_node, outside_reader];
	let mut wires = vec![wire(1, 0, 1), wire(2, 0, 0), wire(3, 2, 1)];

	let first_shared = 5;
	for index in 0..shared {
		nodes.push(node(Placement::Relative(IVec2::new(-CHAIN_WIDTH, 3 * index.cast_signed()))));
		wires.push(wire(first_shared + index, 3, index + 1));
		wires.push(wire(first_shared + index, 4, index));
	}

	let first_padding = first_shared + shared;
	for index in 0..padding {
		nodes.push(node(if index == 0 { Placement::Absolute(IVec2::new(1_000, 0)) } else { BESIDE }));
		if index > 0 {
			wires.push(wire(first_padding + index, first_padding + index - 1, 0));
		}
	}

	Graph { nodes, wires }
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

/// Times one configuration, printing it in units of one full layout so the count of layouts it takes shows directly.
fn time_making_room(shared: u32, padding: u32) -> Duration {
	let graph = stack_with_shared_content(shared, padding);
	let one_layout = fastest_of_runs(|| {
		black_box(Layout::new(black_box(&graph)));
	});
	let making_room = fastest_of_runs(|| {
		black_box(with_room_made_below(black_box(&graph), &[at(0)]));
	});

	let layouts = making_room.as_secs_f64() / one_layout.as_secs_f64();
	println!(
		"{shared:6} shared | {:7} nodes | layout {:>10.3?} | making room {:>10.3?} | {layouts:7.1} layouts",
		graph.nodes.len(),
		one_layout,
		making_room
	);
	making_room
}

#[test]
fn making_room_puts_every_shared_node_back_where_it_was_drawn() {
	let shared = 20;
	let graph = stack_with_shared_content(shared, 10);
	let before = Layout::new(&graph);
	let after = Layout::new(&with_room_made_below(&graph, &[at(0)]));

	assert_ne!(after.node(at(2)).position, before.node(at(2)).position, "The lower layer should be pushed down");
	assert_ne!(after.node(at(3)).position, before.node(at(3)).position, "Its chain node should go with it");
	for index in 5..5 + shared {
		assert_eq!(after.node(at(index)).position, before.node(at(index)).position, "Shared node {index} should go back");
	}
}

#[test]
#[ignore = "Timing sweep, run explicitly in release"]
fn making_room_scales_with_shared_nodes_times_graph_size() {
	println!("\nVarying the shared nodes h with the graph size fixed (expect slope 1 if O(h × n)):");
	let by_shared: Vec<(f64, Duration)> = [50, 100, 200, 400, 800].map(|shared| (f64::from(shared), time_making_room(shared, 10_000))).to_vec();
	println!("slope over h: {:.2}", log_log_slope(&by_shared));

	println!("\nVarying the graph size n with the shared nodes fixed (expect slope 1 if O(h × n)):");
	let by_padding: Vec<(f64, Duration)> = [2_500, 5_000, 10_000, 20_000, 40_000].map(|padding| (f64::from(padding), time_making_room(200, padding))).to_vec();
	println!("slope over n: {:.2}", log_log_slope(&by_padding));

	println!("\nGrowing both together, h = n / 50 (expect slope 2 if O(h × n)):");
	let by_both: Vec<(f64, Duration)> = [2_500, 5_000, 10_000, 20_000, 40_000]
		.map(|padding| (f64::from(padding), time_making_room(padding / 50, padding)))
		.to_vec();
	println!("slope over n: {:.2}", log_log_slope(&by_both));
}
