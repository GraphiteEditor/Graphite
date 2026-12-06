use crate::GraphUiConfig;
use crate::inputs::{self, TaggedGraphUiValue, Thumbnails};
use crate::nodes::{
	draw_backdrop, draw_box_selection, draw_cards, draw_dots, draw_errors, draw_grid, draw_highlights, draw_layers, draw_loose_wires, draw_moving, draw_network_connectors, draw_raised,
	draw_reorder_bar, draw_thick_wires, draw_thumbnails, draw_wires, texture_layer,
};
use crate::scene::GraphUiScene;
use core_types::registry::{FieldMetadata, NODE_METADATA, RegistryValueSource};
use core_types::transform::Footprint;
use core_types::{ContextFeatures, NodeCompileMetadata, ProtoNodeIdentifier};
use glam::DAffine2;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, DocumentNodeImplementation, DocumentNodeMetadata, NodeId, NodeInput, NodeNetwork};
use graphene_std::application_io::{ExportFormat, RenderConfig};
use graphene_std::graphic::extend;
use graphene_std::ops::passthrough;
use graphene_std::platform_application_io::wgpu_executor;
use graphene_std::render_cache::render_output_cache;
use graphene_std::render_node::{create_context, render, render_intermediate};
use std::sync::Arc;

pub fn network(scene: &GraphUiScene, config: &GraphUiConfig, thumbnails: &Thumbnails) -> NodeNetwork {
	let layers = scene.settled().layers.iter().chain(&scene.moving().layers);
	let layer_thumbnails = layers.filter_map(|layer| Some((layer.look.key, thumbnails.get(&layer.look.key)?.clone())));
	let values = [
		(inputs::SETTLED, TaggedGraphUiValue::Rows(scene.settled().clone())),
		(inputs::MOVING, TaggedGraphUiValue::Rows(scene.moving().clone())),
		(inputs::NETWORK_CONNECTORS, TaggedGraphUiValue::NetworkConnectors(scene.network_connectors().clone())),
		(inputs::ERRORS, TaggedGraphUiValue::Errors(scene.errors().clone())),
		(inputs::THUMBNAILS, TaggedGraphUiValue::Thumbnails(Arc::new(layer_thumbnails.collect()))),
		(inputs::WIRE_IN_PROGRESS, TaggedGraphUiValue::WireInProgress(config.wire_in_progress)),
		(inputs::REORDER_BAR, TaggedGraphUiValue::ReorderBar(config.reorder_bar)),
		(inputs::BOX_SELECTION, TaggedGraphUiValue::BoxSelection(config.box_selection)),
		(inputs::FADE_ARTWORK, TaggedGraphUiValue::FadeArtwork(config.fade_artwork)),
		(inputs::WIRE_STYLE, TaggedGraphUiValue::WireStyle(config.wire_style)),
		(inputs::HIGHLIGHTS, TaggedGraphUiValue::Highlights(config.highlights)),
	];

	let mut network = NodeNetwork::default();
	for (scope, value) in values {
		let ty = value.ty();
		let id = add(&mut network, node(passthrough::IDENTIFIER, vec![NodeInput::value(TaggedValue::GraphUi(value), false)]));
		network.scope_injections.insert(scope.as_str().to_string(), (id, ty));
	}

	let [backdrop, above @ ..] = [
		drawn(&mut network, draw_backdrop::IDENTIFIER),
		drawn(&mut network, draw_grid::IDENTIFIER),
		tiled(&mut network, draw_thick_wires::IDENTIFIER, [draw_layers::IDENTIFIER]),
		drawn(&mut network, draw_thumbnails::IDENTIFIER),
		drawn(&mut network, draw_loose_wires::IDENTIFIER),
		tiled(&mut network, draw_wires::IDENTIFIER, [draw_cards::IDENTIFIER, draw_dots::IDENTIFIER, draw_raised::IDENTIFIER]),
		drawn(&mut network, draw_moving::IDENTIFIER),
		drawn(&mut network, draw_errors::IDENTIFIER),
		drawn(&mut network, draw_network_connectors::IDENTIFIER),
		drawn(&mut network, draw_highlights::IDENTIFIER),
		drawn(&mut network, draw_reorder_bar::IDENTIFIER),
		drawn(&mut network, draw_box_selection::IDENTIFIER),
	];
	let stack = stacked(&mut network, backdrop, above);
	let frame = rendered(&mut network, stack);
	// INDEX is never read; it forces a nullification and cache pair onto the render's wire, so its memo keys on the footprint and the render params only
	let compile_metadata = Some(NodeCompileMetadata {
		extract: ContextFeatures::VARARGS | ContextFeatures::INDEX,
		inject: ContextFeatures::REAL_TIME | ContextFeatures::ANIMATION_TIME | ContextFeatures::POINTER_POSITION | ContextFeatures::FOOTPRINT | ContextFeatures::VARARGS,
		..Default::default()
	});
	let create_context = DocumentNode {
		compile_metadata,
		..node(create_context::IDENTIFIER, vec![NodeInput::node(frame, 0)])
	};
	let output = add(&mut network, create_context);
	network.exports.push(NodeInput::node(output, 0));
	network
}

pub fn render_config(view: DAffine2, request: RenderConfig) -> RenderConfig {
	let translation = (view.translation * request.scale).round() / request.scale;
	let viewport = Footprint {
		transform: DAffine2 { translation, ..view },
		resolution: request.viewport.resolution,
		..Default::default()
	};
	RenderConfig {
		viewport,
		scale: request.scale,
		time: request.time,
		export_format: ExportFormat::Raster,
		..Default::default()
	}
}

fn node(identifier: ProtoNodeIdentifier, inputs: Vec<NodeInput>) -> DocumentNode {
	DocumentNode {
		implementation: DocumentNodeImplementation::ProtoNode(identifier),
		inputs,
		..Default::default()
	}
}

fn add(network: &mut NodeNetwork, node: DocumentNode) -> NodeId {
	let id = NodeId(u64::MAX - network.nodes.len() as u64);
	network.nodes.insert(id, node);
	id
}

fn drawn(network: &mut NodeNetwork, identifier: ProtoNodeIdentifier) -> NodeId {
	let scope = |field: &FieldMetadata| match &field.value_source {
		RegistryValueSource::Scope(scope) => Ok(NodeInput::scope(*scope)),
		source => Err(format!("The parameter {} of the drawing node {identifier} of the node graph reads {source:?}, not a scope", field.name)),
	};
	let scopes = NODE_METADATA
		.lock()
		.unwrap()
		.get(&identifier)
		.map(|metadata| metadata.fields.iter().map(scope).collect::<Result<Vec<_>, _>>());
	let scopes = scopes.unwrap_or_else(|| panic!("The drawing node {identifier} of the node graph is not registered"));
	let scopes = scopes.unwrap_or_else(|not_a_scope| panic!("{not_a_scope}"));
	add(network, node(identifier, scopes))
}

fn stacked(network: &mut NodeNetwork, bottom: NodeId, above: impl IntoIterator<Item = NodeId>) -> NodeId {
	let over = |below, layer| add(network, node(extend::IDENTIFIER, vec![NodeInput::node(below, 0), NodeInput::node(layer, 0)]));
	above.into_iter().fold(bottom, over)
}

fn rendered(network: &mut NodeNetwork, content: NodeId) -> NodeId {
	let intermediate = add(network, node(render_intermediate::IDENTIFIER, vec![NodeInput::node(content, 0)]));
	let inputs = vec![
		NodeInput::node(intermediate, 0),
		NodeInput::scope(wgpu_executor::IDENTIFIER),
		NodeInput::scope("runtime"),
		NodeInput::Reflection(DocumentNodeMetadata::SourceId),
	];
	add(network, node(render::IDENTIFIER, inputs))
}

fn tiled(network: &mut NodeNetwork, first: ProtoNodeIdentifier, rest: impl IntoIterator<Item = ProtoNodeIdentifier>) -> NodeId {
	let bottom = drawn(network, first);
	let above: Vec<NodeId> = rest.into_iter().map(|identifier| drawn(network, identifier)).collect();
	let bands = stacked(network, bottom, above);
	let region = rendered(network, bands);
	// The cache's signature names the time and the pointer, which would put both into its key; it reads only the footprint and the render params
	let compile_metadata = Some(NodeCompileMetadata {
		extract: ContextFeatures::FOOTPRINT | ContextFeatures::VARARGS,
		inject: ContextFeatures::VARARGS,
		..Default::default()
	});
	let cache = DocumentNode {
		compile_metadata,
		..node(render_output_cache::IDENTIFIER, vec![NodeInput::node(region, 0), NodeInput::scope(wgpu_executor::IDENTIFIER)])
	};
	let cached = add(network, cache);
	add(network, node(texture_layer::IDENTIFIER, vec![NodeInput::node(cached, 0)]))
}
