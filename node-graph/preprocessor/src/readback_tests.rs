//! The pixel-reading nodes reading back the GPU's render, opened from documents as version 1 stored them and fed lists of images.

use super::*;
use core_types::list::{Item, List};
use core_types::runtime::{AsyncRuntime, Spawn, Task};
use core_types::{ATTR_TRANSFORM, Color, Context, Ctx, OwnedContextImpl, Poll};
use glam::DAffine2;
use graph_craft::application_io::{PlatformApplicationIo, PlatformEditorApi};
use graph_craft::document::DocumentNodeMetadata;
use graph_craft::graphene_compiler::Compiler;
use graphene_std::raster::{CPU, Image, Raster};
use graphic_types::{Adjustment, Effect, EffectOperation, stamp_effect};
use interpreted_executor::dynamic_executor::DynamicExecutor;
use interpreted_executor::util::wrap_network_in_scope;
use std::sync::Arc;

/// A 2 by 2 black image, inverted by an effect if `inverted`, which reads back as white.
fn black_image(inverted: bool) -> Item<Raster<CPU>> {
	let mut image = Item::new_from_element(Raster::new_cpu(Image::new(2, 2, Color::BLACK))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(glam::DVec2::splat(2.)));
	if inverted {
		stamp_effect(&mut image, Effect::new(&EffectOperation::Adjustment(Adjustment::Invert)));
	}
	image
}

/// A black image and one inverted to white by its effect, as a list, like the output of Rasterize.
#[node_macro::node(category(""))]
fn black_and_inverted_images(_: impl Ctx, _primary: ()) -> List<Raster<CPU>> {
	[black_image(false), black_image(true)].into_iter().collect()
}

/// A black image inverted to white by its effect.
#[node_macro::node(category(""))]
fn inverted_image(_: impl Ctx, _primary: ()) -> Item<Raster<CPU>> {
	black_image(true)
}

/// Runs each task as soon as it's spawned.
struct BlockingSpawner;

impl Spawn for BlockingSpawner {
	fn spawn(&self, task: Task) {
		futures::executor::block_on(task);
	}
}

fn value(value: TaggedValue) -> NodeInput {
	NodeInput::value(value, false)
}

fn proto_node(identifier: ProtoNodeIdentifier, inputs: Vec<NodeInput>) -> DocumentNode {
	DocumentNode {
		inputs,
		implementation: DocumentNodeImplementation::ProtoNode(identifier),
		..Default::default()
	}
}

/// A document network of node 1 fed by `source` as node 0, with output `output_index` of node 1 exported.
fn network(source: ProtoNodeIdentifier, node: DocumentNode, output_index: usize) -> NodeNetwork {
	NodeNetwork {
		exports: vec![NodeInput::node(NodeId(1), output_index)],
		nodes: [(NodeId(0), proto_node(source, vec![value(TaggedValue::None)])), (NodeId(1), node)].into_iter().collect(),
		..Default::default()
	}
}

/// Saves the `network` as a legacy document and opens it again, as a document saved before the nodes read back their renders is opened.
fn saved_and_opened(network: &NodeNetwork, name: &str) -> NodeNetwork {
	let document = format!(
		r#"{{ "network_interface": {{ "network": {} }} }}"#,
		serde_json::to_string(network).expect("the network should serialize")
	);
	let path = std::env::temp_dir().join(format!("graphite-readback-{}-{}.graphite", name.replace("::", "-"), std::process::id()));
	std::fs::write(&path, document).expect("the document should be written");

	let opened = futures::executor::block_on(document_loader::open_document(&path));
	let _ = std::fs::remove_file(&path);
	opened.expect("the document should open").network
}

/// The `network` preprocessed and compiled with a GPU in scope, evaluated until its output is final, with the network after preprocessing.
/// `None` without a GPU.
fn evaluate(network: NodeNetwork) -> Option<(core_types::registry::Any, NodeNetwork)> {
	let executor = futures::executor::block_on(wgpu_executor::WgpuExecutor::for_tests())?;
	let editor_api = Arc::new(PlatformEditorApi {
		application_io: Some(Arc::new(PlatformApplicationIo::new_with_executor(executor))),
	});
	let runtime = AsyncRuntime::new(Arc::new(BlockingSpawner));

	let mut network = wrap_network_in_scope(network, editor_api, runtime.handle());
	Preprocessor::new().preprocess(&mut network, &|_| None).expect("preprocessing should succeed");
	let proto_network = Compiler {}.compile_single(network.clone()).expect("the network should compile").network;
	let mut dynamic_executor = DynamicExecutor::default();
	let (output, _) = dynamic_executor.update(proto_network).expect("the network should type check and build");
	runtime.update_sources(dynamic_executor.sources());

	// Each evaluation reads the generations the landed tasks bumped, as the editor's do
	for _ in 0..1000 {
		let context: Context = OwnedContextImpl::empty().with_generations(runtime.begin_evaluation()).into_context();
		match dynamic_executor.tree().evaluate(output.node(), &context).expect("the output should evaluate") {
			Poll::Final(value) => return Some((value, network)),
			Poll::Pending | Poll::Partial(_) => continue,
			Poll::Error(error) => panic!("the output failed: {error}"),
			Poll::Fallback(boxed) => panic!("the output failed: {}", boxed.1),
		}
	}
	panic!("the output never became final")
}

/// Evaluates the node `identifier` stored with the inputs version 1 gave it, its primary fed a list of a black image and one inverted to white, giving its output `output_index`.
fn evaluate_on_two_images<T: 'static>(identifier: ProtoNodeIdentifier, inputs: Vec<NodeInput>, output_index: usize) -> Option<T> {
	let network = saved_and_opened(
		&network(black_and_inverted_images::IDENTIFIER, proto_node(identifier.clone(), inputs), output_index),
		identifier.as_str(),
	);
	let (output, _) = evaluate(network)?;
	Some(*output.downcast::<T>().unwrap_or_else(|_| panic!("{} should output a list of each image's result", identifier.as_str())))
}

/// The first pixel of each image, as the gamma-encoded red channel and alpha.
fn first_pixels(images: &List<Raster<CPU>>) -> Vec<(f32, f32)> {
	images.iter_element_values().map(|image| (image.data[0].r(), image.data[0].a())).collect()
}

fn wire() -> NodeInput {
	NodeInput::node(NodeId(0), 0)
}

#[test]
fn image_to_channels_reads_back_each_image_of_a_list() {
	let Some(red) = evaluate_on_two_images::<List<Raster<CPU>>>(graphene_std::raster_nodes::adjustments::image_to_channels::IDENTIFIER, vec![wire()], 1) else {
		return;
	};
	assert_eq!(first_pixels(&red), [(0., 1.), (1., 1.)]);
}

#[test]
fn channels_to_image_reads_back_each_channel_of_a_list() {
	let absent = || value(TaggedValue::TypeDefault(graph_craft::item!(Raster<CPU>)));
	let inputs = vec![value(TaggedValue::None), wire(), absent(), absent(), absent()];
	let Some(images) = evaluate_on_two_images::<List<Raster<CPU>>>(graphene_std::raster_nodes::std_nodes::channels_to_image::IDENTIFIER, inputs, 0) else {
		return;
	};
	assert_eq!(first_pixels(&images), [(0., 1.), (1., 1.)]);
}

#[test]
fn median_filter_reads_back_each_image_of_a_list() {
	let inputs = vec![wire(), value(TaggedValue::Number(0.))];
	let Some(images) = evaluate_on_two_images::<List<Raster<CPU>>>(graphene_std::raster_nodes::filter::median_filter::IDENTIFIER, inputs, 0) else {
		return;
	};
	assert_eq!(first_pixels(&images), [(0., 1.), (1., 1.)]);
}

#[test]
fn dehaze_reads_back_each_image_of_a_list() {
	let inputs = vec![wire(), value(TaggedValue::Number(0.))];
	let Some(images) = evaluate_on_two_images::<List<Raster<CPU>>>(graphene_std::raster_nodes::dehaze::dehaze::IDENTIFIER, inputs, 0) else {
		return;
	};
	let sizes: Vec<_> = images.iter_element_values().map(|image| (image.width, image.height)).collect();
	assert_eq!(sizes, [(2, 2), (2, 2)]);
}

#[test]
fn image_color_palette_finds_each_image_of_a_list_its_own_colors() {
	let inputs = vec![wire(), value(TaggedValue::Integer(1))];
	let Some(colors) = evaluate_on_two_images::<List<Color>>(graphene_std::raster_nodes::image_color_palette::image_color_palette::IDENTIFIER, inputs, 0) else {
		return;
	};
	let colors: Vec<_> = colors.iter_element_values().map(|color| (color.r().round(), color.a())).collect();
	assert_eq!(colors, [(0., 1.), (1., 1.)], "one color for each image, in order");
}

#[test]
fn image_to_bytes_reads_back_each_image_of_a_list() {
	let Some(resources) = evaluate_on_two_images::<List<graphene_std::platform_application_io::Resource>>(graphene_std::platform_application_io::image_to_bytes::IDENTIFIER, vec![wire()], 0) else {
		return;
	};
	let bytes: Vec<Vec<u8>> = resources.iter_element_values().map(|resource| resource.as_ref().to_vec()).collect();
	assert_eq!(bytes, [[0, 0, 0, 255].repeat(4), [255, 255, 255, 255].repeat(4)]);
}

#[test]
fn extend_image_to_bounds_reads_back_each_image_of_a_list() {
	let inputs = vec![wire(), value(TaggedValue::DAffine2(DAffine2::from_scale(glam::DVec2::splat(2.))))];
	let Some(images) = evaluate_on_two_images::<List<Raster<CPU>>>(graphene_std::raster_nodes::std_nodes::extend_image_to_bounds::IDENTIFIER, inputs, 0) else {
		return;
	};
	assert_eq!(first_pixels(&images), [(0., 1.), (1., 1.)]);
}

/// Vectorize at version 1 stored its runtime and source ID inputs after its parameters, and the executor input it gained follows them.
#[test]
fn vectorize_from_version_1_keeps_its_inputs_and_wire_and_traces_the_read_back_image() {
	let parameters = [
		TaggedValue::Number(1.),
		TaggedValue::Number(1.),
		TaggedValue::Bool(false),
		TaggedValue::Bool(false),
		TaggedValue::Bool(true),
		TaggedValue::Bool(false),
		TaggedValue::Bool(true),
		TaggedValue::Bool(false),
		TaggedValue::Number(1000.),
		TaggedValue::Bool(false),
	];
	let mut inputs = vec![wire()];
	inputs.extend(parameters.into_iter().map(value));
	inputs.extend([NodeInput::scope("runtime"), NodeInput::Reflection(DocumentNodeMetadata::SourceId)]);
	let opened = saved_and_opened(
		&network(inverted_image::IDENTIFIER, proto_node(graphene_std::vectorize_nodes::vectorize::IDENTIFIER, inputs.clone()), 0),
		"vectorize",
	);

	let vectorize = &opened.nodes[&NodeId(1)];
	assert_eq!(vectorize.inputs, inputs, "the opened node keeps its wire and the inputs version 1 stored");

	let Some((traced, preprocessed)) = evaluate(opened) else { return };

	// The scope network wrapping the document holds it as node 0
	let DocumentNodeImplementation::Network(document) = &preprocessed.nodes[&NodeId(0)].implementation else {
		panic!("the document should be wrapped in the scope network")
	};
	let compiled_inputs = &document.nodes[&NodeId(1)].inputs;
	assert_eq!(compiled_inputs[..inputs.len()], inputs[..], "the stored inputs keep their places");
	assert_eq!(compiled_inputs[inputs.len()..], [NodeInput::scope(wgpu_executor::EXECUTOR_SCOPE)], "the executor input follows them");

	let traced = traced.downcast::<List<graphene_std::Graphic>>().expect("Vectorize should output graphics");
	assert!(!traced.is_empty(), "the white image read back should trace into a shape");
}
