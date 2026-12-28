use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::document_node_definitions::{self, DefinitionIdentifier};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{FlowType, InputConnector, NodeNetworkInterface, NodeTemplate, OutputConnector};
use crate::messages::prelude::*;
use glam::{DAffine2, DVec2};
use graph_craft::ProtoNodeIdentifier;
use graph_craft::application_io::resource::ResourceId;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNode, NodeId, NodeInput};
use graphene_std::Color;
use graphene_std::raster::BlendMode;
use graphene_std::text::TypesettingConfig;
use graphene_std::vector::misc::ManipulatorPointId;
use graphene_std::vector::style::{FillChoice, PaintOrder, StrokeAlign, StrokeCap, StrokeJoin, initial_gradient_transform_for_bounding_box};
use graphene_std::vector::{Gradient, GradientForm, GradientRamp, GradientSettings, PointId, SegmentId, VectorModificationType};
use graphene_std::{NodeParameter, ParameterRef};
use std::collections::VecDeque;
use std::sync::Arc;

/// The edits the message makes to a layer's paths, or the message itself if it isn't one that does.
pub fn vector_edits(message: Message) -> Result<(LayerNodeIdentifier, Vec<VectorModificationType>), Message> {
	match message {
		Message::Portfolio(PortfolioMessage::Document(DocumentMessage::GraphOperation(GraphOperationMessage::Vector { layer, modification_type }))) => Ok((layer, vec![modification_type])),
		Message::Portfolio(PortfolioMessage::Document(DocumentMessage::GraphOperation(GraphOperationMessage::VectorEdits { layer, modification_types }))) => Ok((layer, modification_types)),
		message => Err(message),
	}
}

/// Makes one message of the edits to each layer's paths wherever there's a run of those, which spares storing and submitting the whole path again for every edit.
pub fn batch_vector_edits(messages: &mut VecDeque<Message>) {
	// Edits to different layers come out the same in either order, so a run is sorted by layer
	let mut run: Vec<(LayerNodeIdentifier, Vec<VectorModificationType>)> = Vec::new();
	let end_run = |run: &mut Vec<(LayerNodeIdentifier, Vec<VectorModificationType>)>, batched: &mut VecDeque<Message>| {
		for (layer, modification_types) in run.drain(..) {
			batched.add(GraphOperationMessage::VectorEdits { layer, modification_types });
		}
	};

	let mut batched = VecDeque::with_capacity(messages.len());
	for message in messages.drain(..) {
		let (layer, edits) = match vector_edits(message) {
			Ok(edits) => edits,
			Err(message) => {
				end_run(&mut run, &mut batched);
				batched.push_back(message);
				continue;
			}
		};
		match run.iter_mut().find(|(edited, _)| *edited == layer) {
			Some((_, earlier)) => earlier.extend(edits),
			None => run.push((layer, edits)),
		}
	}
	end_run(&mut run, &mut batched);

	*messages = batched;
}

/// Returns the ID of the first Spline node in the horizontal flow which is not followed by a `Path` node, or `None` if none exists.
pub fn find_spline(document: &DocumentMessageHandler, layer: LayerNodeIdentifier) -> Option<NodeId> {
	document
		.network_interface
		.upstream_flow_back_from_nodes([layer.to_node()].to_vec(), &[], FlowType::HorizontalFlow)
		.map(|node_id| (document.network_interface.reference(&node_id, &[]), node_id))
		.take_while(|(reference, _)| {
			reference
				.as_ref()
				.is_some_and(|node_ref| node_ref != &DefinitionIdentifier::ProtoNode(graphene_std::vector::path::IDENTIFIER))
		})
		.find(|(reference, _)| {
			reference
				.as_ref()
				.is_some_and(|node_ref| *node_ref == DefinitionIdentifier::ProtoNode(graphene_std::vector::spline::IDENTIFIER))
		})
		.map(|node| node.1)
}

/// Merge `second_layer` to the `first_layer`.
pub fn merge_layers(document: &DocumentMessageHandler, first_layer: LayerNodeIdentifier, second_layer: LayerNodeIdentifier, responses: &mut VecDeque<Message>) {
	// Skip layers that are children of each other (or the same)
	if first_layer.ancestors(document.metadata()).any(|l| l == second_layer) || second_layer.ancestors(document.metadata()).any(|l| l == first_layer) {
		return;
	}
	// Calculate the downstream transforms in order to bring the other vector geometry into the same layer space
	let first_layer_transform = document.metadata().downstream_transform_to_document(first_layer);
	let second_layer_transform = document.metadata().downstream_transform_to_document(second_layer);

	// Represents the change in position that would occur if the other layer was moved below the current layer
	let transform_delta = first_layer_transform * second_layer_transform.inverse();
	let offset = transform_delta.inverse();
	responses.add(GraphOperationMessage::TransformChange {
		layer: second_layer,
		transform: offset,
		transform_in: TransformIn::Local,
		skip_rerender: false,
	});

	let mut current_and_other_layer_is_spline = false;

	if let (Some(current_layer_spline), Some(other_layer_spline)) = (find_spline(document, first_layer), find_spline(document, second_layer)) {
		responses.add(NodeGraphMessage::DeleteNodes {
			node_ids: [current_layer_spline, other_layer_spline].to_vec(),
			delete_children: false,
		});
		current_and_other_layer_is_spline = true;
	}

	// Move the `second_layer` below the `first_layer` for positioning purposes
	let Some(first_layer_parent) = first_layer.parent(document.metadata()) else { return };
	let Some(first_layer_index) = first_layer_parent.children(document.metadata()).position(|child| child == first_layer) else {
		return;
	};
	responses.add(NodeGraphMessage::MoveLayerToStack {
		layer: second_layer,
		parent: first_layer_parent,
		insert_index: first_layer_index + 1,
	});

	// Merge the inputs of the two layers
	let merge_node_id = NodeId::new();
	let merge_node = document_node_definitions::resolve_network_node_type("Merge")
		.expect("Failed to create merge node")
		.default_node_template();
	responses.add(NodeGraphMessage::InsertNode {
		node_id: merge_node_id,
		node_template: Box::new(merge_node),
	});
	responses.add(NodeGraphMessage::SetToNodeOrLayer {
		node_id: merge_node_id,
		is_layer: false,
	});
	responses.add(NodeGraphMessage::MoveNodeToChainStart {
		node_id: merge_node_id,
		parent: first_layer,
	});
	responses.add(NodeGraphMessage::ConnectUpstreamOutputToInput {
		downstream_input: InputConnector::layer_secondary_input(second_layer.to_node()),
		input_connector: InputConnector::layer_secondary_input(merge_node_id),
	});
	responses.add(NodeGraphMessage::DeleteNodes {
		node_ids: vec![second_layer.to_node()],
		delete_children: false,
	});

	// Add a Combine Paths node after the merge
	let combine_paths_node_id = NodeId::new();
	let combine_paths_node = document_node_definitions::resolve_proto_node_type(graphene_std::vector::combine_paths::IDENTIFIER)
		.expect("Failed to create combine paths node")
		.default_node_template();
	responses.add(NodeGraphMessage::InsertNode {
		node_id: combine_paths_node_id,
		node_template: Box::new(combine_paths_node),
	});
	responses.add(NodeGraphMessage::MoveNodeToChainStart {
		node_id: combine_paths_node_id,
		parent: first_layer,
	});

	// Add a path node after the combine paths node
	let path_node_id = NodeId::new();
	let path_node = document_node_definitions::resolve_proto_node_type(graphene_std::vector::path::IDENTIFIER)
		.expect("Failed to create path node")
		.default_node_template();
	responses.add(NodeGraphMessage::InsertNode {
		node_id: path_node_id,
		node_template: Box::new(path_node),
	});
	responses.add(NodeGraphMessage::MoveNodeToChainStart {
		node_id: path_node_id,
		parent: first_layer,
	});

	// Add a Spline node after the Path node if both the layers we are merging is spline.
	if current_and_other_layer_is_spline {
		let spline_node_id = NodeId::new();
		let spline_node = document_node_definitions::resolve_proto_node_type(graphene_std::vector::spline::IDENTIFIER)
			.expect("Failed to create Spline node")
			.default_node_template();
		responses.add(NodeGraphMessage::InsertNode {
			node_id: spline_node_id,
			node_template: Box::new(spline_node),
		});
		responses.add(NodeGraphMessage::MoveNodeToChainStart {
			node_id: spline_node_id,
			parent: first_layer,
		});
	}

	// Add a transform node to ensure correct tooling modifications
	let transform_node_id = NodeId::new();
	let transform_node = document_node_definitions::resolve_proto_node_type(graphene_std::transform_nodes::transform::IDENTIFIER)
		.expect("Failed to create transform node")
		.default_node_template();
	responses.add(NodeGraphMessage::InsertNode {
		node_id: transform_node_id,
		node_template: Box::new(transform_node),
	});
	responses.add(NodeGraphMessage::MoveNodeToChainStart {
		node_id: transform_node_id,
		parent: first_layer,
	});

	responses.add(NodeGraphMessage::RunDocumentGraph);
	responses.add(DeferMessage::AfterGraphRun {
		messages: vec![PenToolMessage::RecalculateLatestPointsPosition.into()],
	});
}

/// Merge the `first_endpoint` with `second_endpoint`.
pub fn merge_points(document: &DocumentMessageHandler, layer: LayerNodeIdentifier, first_endpoint: PointId, second_endpoint: PointId, responses: &mut VecDeque<Message>) {
	let transform = document.metadata().transform_to_document(layer);
	let Some(vector) = document.network_interface.compute_modified_vector(layer) else { return };

	let segment = vector.segment_iter().find(|(_, _, start, end)| *end == second_endpoint || *start == second_endpoint);
	let Some((segment, _, mut segment_start_point, mut segment_end_point)) = segment else {
		log::error!("Could not get the segment for second_endpoint.");
		return;
	};

	let mut handles = [None; 2];
	if let Some(handle_position) = vector.position_of(ManipulatorPointId::PrimaryHandle(segment)) {
		let anchor_position = vector.position_of(ManipulatorPointId::Anchor(segment_start_point)).unwrap();
		let handle_position = transform.transform_point2(handle_position);
		let anchor_position = transform.transform_point2(anchor_position);
		let anchor_to_handle = handle_position - anchor_position;
		handles[0] = Some(anchor_to_handle);
	}
	if let Some(handle_position) = vector.position_of(ManipulatorPointId::EndHandle(segment)) {
		let anchor_position = vector.position_of(ManipulatorPointId::Anchor(segment_end_point)).unwrap();
		let handle_position = transform.transform_point2(handle_position);
		let anchor_position = transform.transform_point2(anchor_position);
		let anchor_to_handle = handle_position - anchor_position;
		handles[1] = Some(anchor_to_handle);
	}

	// The segment keeps its direction, with whichever end sat on the merged-away point moving to the point it merges into
	if segment_start_point == second_endpoint {
		segment_start_point = first_endpoint;
	} else {
		segment_end_point = first_endpoint;
	}

	let modification_type = VectorModificationType::RemovePoint { id: second_endpoint };
	responses.add(GraphOperationMessage::Vector { layer, modification_type });
	let modification_type = VectorModificationType::RemoveSegment { id: segment };
	responses.add(GraphOperationMessage::Vector { layer, modification_type });

	let points = [segment_start_point, segment_end_point];
	let id = SegmentId::generate();
	let modification_type = VectorModificationType::InsertSegment { id, points, handles };
	responses.add(GraphOperationMessage::Vector { layer, modification_type });

	// The replacement takes over as the beginning of the path that the removed segment began
	if vector.path_beginnings().contains(&segment) {
		let modification_type = VectorModificationType::SetPathBreak { segment: id, breaks: true };
		responses.add(GraphOperationMessage::Vector { layer, modification_type });
	}
}

/// Create a new bitmap layer.
pub fn new_image_layer(data: Arc<[u8]>, id: NodeId, parent: LayerNodeIdentifier, responses: &mut VecDeque<Message>) -> LayerNodeIdentifier {
	let insert_index = 0;
	responses.add(GraphOperationMessage::NewBitmapLayer { id, data, parent, insert_index });
	LayerNodeIdentifier::new_unchecked(id)
}

/// Create a new group layer from an SVG string, optionally naming it.
pub fn new_svg_layer(svg: String, name: Option<String>, transform: glam::DAffine2, center: bool, id: NodeId, parent: LayerNodeIdentifier, responses: &mut VecDeque<Message>) -> LayerNodeIdentifier {
	let insert_index = 0;
	responses.add(GraphOperationMessage::NewSvg {
		id,
		svg,
		name,
		transform,
		parent,
		insert_index,
		center,
	});
	LayerNodeIdentifier::new_unchecked(id)
}

/// Create the locked, solid white "Background" layer that an infinite canvas document begins with, at the given index of the root stack.
pub fn new_background_layer(insert_index: usize, responses: &mut VecDeque<Message>) {
	let node_id = NodeId::new();

	responses.add(GraphOperationMessage::NewColorFillLayer {
		node_id,
		color: Color::WHITE,
		parent: LayerNodeIdentifier::ROOT_PARENT,
		insert_index,
	});
	responses.add(NodeGraphMessage::SetDisplayNameImpl {
		node_id,
		network_path: Vec::new(),
		alias: "Background".to_string(),
	});
	responses.add(NodeGraphMessage::SetLocked {
		node_id,
		network_path: Vec::new(),
		locked: true,
	});
}

pub fn new_custom(id: NodeId, nodes: Vec<(NodeId, NodeTemplate)>, parent: LayerNodeIdentifier, responses: &mut VecDeque<Message>) -> LayerNodeIdentifier {
	responses.add(GraphOperationMessage::NewCustomLayer { id, nodes, parent, insert_index: 0 });
	responses.add(GraphOperationMessage::SetUpstreamToChain {
		layer: LayerNodeIdentifier::new_unchecked(id),
	});
	responses.add(NodeGraphMessage::SelectedNodesSet { nodes: vec![id] });
	LayerNodeIdentifier::new_unchecked(id)
}

/// Locate the origin of the "Transform" node.
pub fn get_origin(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<DVec2> {
	use graphene_std::transform_nodes::transform::*;

	if let TaggedValue::DVec2(origin) = NodeGraphLayer::new(layer, network_interface).parameter_value(TranslationInput)? {
		Some(*origin)
	} else {
		None
	}
}

pub fn get_viewport_origin(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> DVec2 {
	let origin = get_origin(layer, network_interface).unwrap_or_default();
	network_interface.document_metadata().downstream_transform_to_viewport(layer).transform_point2(origin)
}

/// Get the closest Fill node's ID to the provided layer, if any.
pub fn get_fill_node_id_with_direct_fill_input(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	let fill_node_id = NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector::fill::IDENTIFIER))?;
	let fill_node = network_interface.document_network().nodes.get(&fill_node_id)?;
	matches!(fill_node.input(graphene_std::vector::fill::PaintInput)?, NodeInput::Value { .. }).then_some(fill_node_id)
}

/// Determine the input connector where the gradient chain enters the layer.
/// Returns Fill's fill input if the layer has a "Fill" node, otherwise returns the layer's content input.
pub fn gradient_chain_target_input(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> InputConnector {
	if let Some(fill_node_id) = NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector::fill::IDENTIFIER)) {
		InputConnector::node(fill_node_id, graphene_std::vector::fill::PaintInput)
	} else {
		InputConnector::layer_secondary_input(layer.to_node())
	}
}

/// Try to find the paint value node feeding a 'Fill' node, or a layer directly.
fn get_upstream_paint_value_node_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface, identifier: ProtoNodeIdentifier) -> Option<NodeId> {
	let target_input = gradient_chain_target_input(layer, network_interface);
	let walk_from = network_interface.upstream_output_connector(&target_input, &[])?.node_id()?;
	let reference = DefinitionIdentifier::ProtoNode(identifier);

	network_interface
		.upstream_flow_back_from_nodes(vec![walk_from], &[], FlowType::HorizontalFlow)
		.take_while(|node_id| !network_interface.is_layer(node_id, &[]))
		.find(|node_id| network_interface.reference(node_id, &[]).as_ref() == Some(&reference))
}

/// Try to find a 'Gradient' node that is connected to a 'Fill' node, or to a layer directly.
pub fn get_upstream_gradient_value_node_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	get_upstream_paint_value_node_id(layer, network_interface, graphene_std::math_nodes::gradient::IDENTIFIER)
}

/// A whole-expanse paint to clear off a 'Merge' layer so a paint tool can start its own chain there.
pub struct ReplaceablePaintChain {
	/// Where the fresh paint attaches, which is also the link severed to reach it.
	pub attachment_input: InputConnector,
	/// The paint's nodes, ordered downstream to upstream, empty when there is nothing to clear away.
	pub nodes: Vec<NodeId>,
}

/// The whole-expanse paint on a 'Merge' layer that a paint tool may take over, or `None`
/// when the layer isn't one or its chain holds anything the tools didn't put there.
/// Nodes from the first one the rest of the graph also draws from are detached rather than deleted, so those other
/// consumers see no change, and the walk passes through 'Transform' nodes so a swap keeps the layer's placement.
pub fn replaceable_paint_chain(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<ReplaceablePaintChain> {
	if !network_interface.is_merge(&layer.to_node(), &[]) {
		return None;
	}

	// A generator discards its primary input, so the chain ends at whichever one is reached
	let generators = [graphene_std::math_nodes::color::IDENTIFIER, graphene_std::math_nodes::gradient::IDENTIFIER];
	let setters = [
		graphene_std::math_nodes::gradient_curvature::IDENTIFIER,
		graphene_std::math_nodes::gradient_spread::IDENTIFIER,
		graphene_std::math_nodes::gradient_positions::IDENTIFIER,
		graphene_std::math_nodes::gradient_midpoints::IDENTIFIER,
	];

	let mut nodes = Vec::new();
	let mut input = InputConnector::layer_secondary_input(layer.to_node());
	// Trails the walk over the 'Transform' nodes that survive, then holds still once the paint to clear away begins
	let mut attachment_input = input;
	// Everything upstream of a shared node is shared too, so it's kept, though it must still be paint for the layer to count as blank
	let mut shared = false;

	while let Some(upstream) = network_interface.upstream_output_connector(&input, &[]) {
		let node_id = upstream.node_id()?;

		// Arriving here means this layer consumes the node, so a further consumer makes it shared
		shared = shared
			|| network_interface
				.with_outward_wires(&[], |outward_wires| outward_wires.get(&OutputConnector::primary_output(node_id)).is_some_and(|inputs| inputs.len() > 1))
				.unwrap_or(true);

		let Some(DefinitionIdentifier::ProtoNode(identifier)) = network_interface.reference(&node_id, &[]) else {
			return None;
		};

		if identifier == graphene_std::transform_nodes::transform::IDENTIFIER {
			input = InputConnector::primary_input(node_id);
			if nodes.is_empty() && !shared {
				attachment_input = input;
			}
			continue;
		}

		let generator = generators.contains(&identifier);
		if !generator && !setters.contains(&identifier) {
			return None;
		}

		if !shared {
			nodes.push(node_id);
		}

		if generator {
			break;
		}

		input = InputConnector::primary_input(node_id);
	}

	Some(ReplaceablePaintChain { attachment_input, nodes })
}

/// Try to find a 'Color' node that is connected to a 'Fill' node, or to a layer directly.
pub fn get_upstream_color_value_node_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	get_upstream_paint_value_node_id(layer, network_interface, graphene_std::math_nodes::color::IDENTIFIER)
}

/// Get the node connected to Fill's fill input, if any.
pub fn get_fill_input_node_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	let fill_node_id = NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector::fill::IDENTIFIER))?;
	let fill_node = network_interface.document_network().nodes.get(&fill_node_id)?;
	let NodeInput::Node { node_id, .. } = fill_node.input(graphene_std::vector::fill::PaintInput)? else {
		return None;
	};
	Some(*node_id)
}

/// The ramp held by the 'Gradient' node feeding a layer's chain, which carries the whole-ramp settings.
fn get_chain_source_gradient_ramp(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<&GradientRamp> {
	let gradient_value_node = network_interface.document_network().nodes.get(&get_upstream_gradient_value_node_id(layer, network_interface)?)?;
	let TaggedValue::GradientRamp(ramp) = gradient_value_node.input(graphene_std::math_nodes::gradient::GradientInput)?.as_value()? else {
		return None;
	};
	Some(ramp)
}

/// The whole-ramp settings baked into the 'Gradient' node feeding a layer's chain.
pub fn get_chain_source_gradient_settings(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<GradientSettings> {
	Some(get_chain_source_gradient_ramp(layer, network_interface)?.into())
}

/// The start and end curvatures a 'Gradient Curvature' node holds as values, or `None` when either is fed from the graph or exposed.
pub fn gradient_curvature_values(node: &DocumentNode) -> Option<[f64; 2]> {
	use graphene_std::math_nodes::gradient_curvature::{EndCurvatureInput, StartCurvatureInput};

	let value = |input: Option<&NodeInput>| match input?.as_non_exposed_value()? {
		&TaggedValue::Number(value) => Some(value),
		_ => None,
	};
	Some([value(node.input(StartCurvatureInput))?, value(node.input(EndCurvatureInput))?])
}

/// Get the gradient stops of a layer, if any.
pub fn get_gradient_stops(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<Gradient> {
	// Try to find the gradient stops value that is created by a Fill node first
	if let Some(fill_node_id) = get_fill_node_id_with_direct_fill_input(layer, network_interface) {
		return network_interface
			.document_network()
			.nodes
			.get(&fill_node_id)
			.and_then(|node| node.input(graphene_std::vector::fill::PaintInput))
			.and_then(|input| input.as_value())
			.and_then(|value| if let TaggedValue::GradientRamp(ramp) = value { Some(Gradient::from(ramp)) } else { None });
	}

	let gradient_value_node = network_interface.document_network().nodes.get(&get_upstream_gradient_value_node_id(layer, network_interface)?)?;
	let TaggedValue::GradientRamp(ramp) = gradient_value_node.input(graphene_std::math_nodes::gradient::GradientInput)?.as_value()? else {
		return None;
	};
	let mut stops = Gradient::from(ramp);

	// The chain's stop placement comes from the closest-to-layer 'Gradient Positions'/'Gradient Midpoints' nodes,
	// matching the runtime where each later node overwrites the whole attribute
	let target_input = gradient_chain_target_input(layer, network_interface);
	let walk_from = network_interface.upstream_output_connector(&target_input, &[])?.node_id()?;
	let positions_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_positions::IDENTIFIER);
	let midpoints_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient_midpoints::IDENTIFIER);

	let (mut positions_pending, mut midpoints_pending) = (true, true);
	for node_id in network_interface
		.upstream_flow_back_from_nodes(vec![walk_from], &[], FlowType::HorizontalFlow)
		.take_while(|node_id| !network_interface.is_layer(node_id, &[]))
	{
		let Some(reference) = network_interface.reference(&node_id, &[]) else { continue };
		let node = network_interface.document_network().nodes.get(&node_id);

		if positions_pending && reference == positions_reference {
			positions_pending = false;
			if let Some(TaggedValue::Numbers(positions)) = node
				.and_then(|node| node.input(graphene_std::math_nodes::gradient_positions::PositionsInput))
				.and_then(|input| input.as_value())
			{
				stops.set_positions(positions);
			}
		} else if midpoints_pending && reference == midpoints_reference {
			midpoints_pending = false;
			if let Some(TaggedValue::Numbers(midpoints)) = node
				.and_then(|node| node.input(graphene_std::math_nodes::gradient_midpoints::MidpointsInput))
				.and_then(|input| input.as_value())
			{
				stops.set_midpoints(midpoints);
			}
		}
	}

	Some(stops)
}

/// Compute the transform from a gradient's local space to viewport space for the given layer. For a `List<Gradient>`
/// layer this is the layer's incoming footprint transform; for a Fill-owned gradient value it composes the layer's viewport
/// transform with the [0,1]² → bounding-box mapping.
pub fn gradient_to_viewport_transform(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> glam::DAffine2 {
	use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;

	let metadata = network_interface.document_metadata();
	let is_gradient_list = is_layer_fed_by_node_of_name(layer, network_interface, &DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient::IDENTIFIER));
	if is_gradient_list {
		return metadata
			.upstream_footprints
			.get(&layer.to_node())
			.map(|footprint| footprint.transform)
			.unwrap_or(metadata.document_to_viewport);
	}

	metadata.transform_to_viewport(layer)
}

/// Tooltip description for a "Reverse Direction" gradient button, phrased for the given Gradient Form.
pub fn reverse_direction_tooltip_description(gradient_form: GradientForm) -> &'static str {
	match gradient_form {
		GradientForm::Radial => "Reverse which end the gradient radiates from.",
		GradientForm::Linear => "Swap the start and end points of the gradient line.",
	}
}

/// True when start→end (mapped through `transform` into viewport space) points predominantly rightward. For purely
/// vertical lines we fall back to a stable tiebreaker on (x + y) so the choice doesn't flicker between equal alternatives.
pub fn gradient_orientation_rightward(transform: glam::DAffine2) -> bool {
	let viewport_start = transform.transform_point2(DVec2::ZERO);
	let viewport_end = transform.transform_point2(DVec2::X);
	if (viewport_end.x - viewport_start.x).abs() > f64::EPSILON * 1e6 {
		viewport_end.x > viewport_start.x
	} else {
		(viewport_start.x + viewport_start.y) < (viewport_end.x + viewport_end.y)
	}
}

/// Get the current fill of a layer from the closest "Fill" node.
pub fn get_fill_color(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<Color> {
	let TaggedValue::Color(color) = NodeGraphLayer::new(layer, network_interface).parameter_value(graphene_std::vector::fill::PaintInput)? else {
		return None;
	};
	Some(*color)
}

/// Get the current blend mode of a layer from the closest upstream "Blend Mode" node.
pub fn get_blend_mode(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<BlendMode> {
	let inputs = NodeGraphLayer::new(layer, network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::blending_nodes::blend_mode::IDENTIFIER))?;
	let TaggedValue::BlendMode(blend_mode) = inputs.get(1)?.as_value()? else {
		return None;
	};
	Some(*blend_mode)
}

/// Get the current opacity of a layer from the closest upstream "Opacity" node, only when the node's `has_opacity` checkbox is enabled.
/// This may differ from the actual opacity contained within the data type reaching this layer, because that actual opacity may be:
/// - Multiplied with additional Opacity nodes earlier in the chain
/// - Set by an Opacity node with an exposed input value driven by another node
/// - Already factored into the pixel alpha channel of an image
/// - The default value of 100% if no Opacity node has its checkbox enabled (this function returns `None` in that case)
///
/// With those limitations in mind, the intention of this function is to show just the value already present in an upstream Opacity node so that value can be directly edited.
pub fn get_opacity(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<f64> {
	let inputs = NodeGraphLayer::new(layer, network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::blending_nodes::opacity::IDENTIFIER))?;
	let TaggedValue::Bool(true) = inputs.get(1)?.as_value()? else {
		return None;
	};
	let TaggedValue::Number(opacity) = inputs.get(2)?.as_value()? else {
		return None;
	};
	Some(*opacity)
}

pub fn get_clip_mode(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<bool> {
	let inputs = NodeGraphLayer::new(layer, network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::blending_nodes::clipping_mask::IDENTIFIER))?;
	let TaggedValue::Bool(clip) = inputs.get(1)?.as_value()? else {
		return None;
	};
	Some(*clip)
}

/// Get the current fill of a layer from the closest upstream "Opacity" node, only when the node's `has_fill` checkbox is enabled.
pub fn get_fill(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<f64> {
	let inputs = NodeGraphLayer::new(layer, network_interface).find_node_inputs(&DefinitionIdentifier::ProtoNode(graphene_std::blending_nodes::opacity::IDENTIFIER))?;
	let TaggedValue::Bool(true) = inputs.get(3)?.as_value()? else {
		return None;
	};
	let TaggedValue::Number(fill) = inputs.get(4)?.as_value()? else {
		return None;
	};
	Some(*fill)
}

pub fn get_fill_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::fill::IDENTIFIER))
}

pub fn get_circle_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::circle::IDENTIFIER))
}

pub fn get_ellipse_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::ellipse::IDENTIFIER))
}

pub fn get_line_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::line::IDENTIFIER))
}

pub fn get_polygon_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::regular_polygon::IDENTIFIER))
}

pub fn get_rectangle_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::rectangle::IDENTIFIER))
}

pub fn get_star_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::star::IDENTIFIER))
}

pub fn get_arc_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::arc::IDENTIFIER))
}

pub fn get_arrow_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::arrow::IDENTIFIER))
}

pub fn get_spiral_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector_nodes::spiral::IDENTIFIER))
}

pub fn get_text_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::text::text::IDENTIFIER))
}

pub fn get_grid_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector::generator_nodes::grid::IDENTIFIER))
}

/// Whether the layer's 'Text' node has text of its own, rather than getting it through a wire.
pub fn has_editable_text(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> bool {
	use graphene_std::text::text;
	let parameters = NodeGraphLayer::new(layer, network_interface).find_node_parameters(text::IDENTIFIER);
	parameters.is_some_and(|parameters| matches!(parameters.value(text::TextInput), Some(TaggedValue::String(_))))
}

/// Read the Text node's properties, keeping its resource ID even for fonts without a catalog name.
pub fn get_text(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<(&String, Option<ResourceId>, TypesettingConfig)> {
	use graphene_std::text::text;
	let parameters = NodeGraphLayer::new(layer, network_interface).find_node_parameters(text::IDENTIFIER)?;

	let Some(TaggedValue::String(text)) = parameters.value(text::TextInput) else { return None };
	let font_id = match parameters.value(text::FontInput) {
		Some(TaggedValue::Resource(id)) => Some(*id),
		_ => None,
	};
	let Some(&TaggedValue::Number(font_size)) = parameters.value(text::SizeInput) else { return None };
	let Some(&TaggedValue::Number(line_height_ratio)) = parameters.value(text::LineHeightInput) else {
		return None;
	};
	let Some(&TaggedValue::Number(letter_spacing)) = parameters.value(text::LetterSpacingInput) else {
		return None;
	};
	let Some(&TaggedValue::Bool(has_max_width)) = parameters.value(text::HasMaxWidthInput) else {
		return None;
	};
	let Some(&TaggedValue::Number(max_width)) = parameters.value(text::MaxWidthInput) else {
		return None;
	};
	let Some(&TaggedValue::Bool(has_max_height)) = parameters.value(text::HasMaxHeightInput) else {
		return None;
	};
	let Some(&TaggedValue::Number(max_height)) = parameters.value(text::MaxHeightInput) else {
		return None;
	};
	let Some(&TaggedValue::Number(letter_tilt)) = parameters.value(text::LetterTiltInput) else {
		return None;
	};
	let Some(&TaggedValue::TextAlign(align)) = parameters.value(text::AlignInput) else { return None };

	let typesetting = TypesettingConfig {
		font_size,
		line_height_ratio,
		letter_spacing,
		letter_tilt,
		max_width: has_max_width.then_some(max_width),
		max_height: has_max_height.then_some(max_height),
		align,
	};
	Some((text, font_id, typesetting))
}

pub fn get_stroke_width(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<f64> {
	if let TaggedValue::Number(width) = NodeGraphLayer::new(layer, network_interface).parameter_value(graphene_std::vector::stroke::WeightInput)? {
		Some(*width)
	} else {
		None
	}
}

/// Subset of Stroke node inputs read for the control bar's stroke options popover.
#[derive(Debug, Clone, PartialEq)]
pub struct StrokeOptionsState {
	pub align: StrokeAlign,
	pub cap: StrokeCap,
	pub join: StrokeJoin,
	pub miter_limit: f64,
	pub paint_order: PaintOrder,
	pub dash_lengths: Vec<f64>,
	pub dash_offset: f64,
}

/// Reads the non-color stroke option inputs from a layer's Stroke proto node. Returns `None` when the layer has no Stroke node.
/// Inputs that aren't a static value (e.g. wired to another node) fall back to per-field defaults so the layer still participates in the sync.
pub fn get_stroke_options(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<StrokeOptionsState> {
	use graphene_std::vector::stroke;
	let parameters = NodeGraphLayer::new(layer, network_interface).find_node_parameters(stroke::IDENTIFIER)?;

	let align = match parameters.value(stroke::AlignInput) {
		Some(TaggedValue::StrokeAlign(value)) => *value,
		_ => StrokeAlign::default(),
	};
	let cap = match parameters.value(stroke::CapInput) {
		Some(TaggedValue::StrokeCap(value)) => *value,
		_ => StrokeCap::default(),
	};
	let join = match parameters.value(stroke::JoinInput) {
		Some(TaggedValue::StrokeJoin(value)) => *value,
		_ => StrokeJoin::default(),
	};
	let miter_limit = match parameters.value(stroke::MiterLimitInput) {
		Some(TaggedValue::Number(value)) => *value,
		_ => 4.,
	};
	let paint_order = get_stroke_paint_order(layer, network_interface);
	let dash_lengths = match parameters.value(stroke::DashPatternInput) {
		Some(TaggedValue::DashPattern(lengths)) => lengths.clone(),
		_ => Vec::new(),
	};
	let dash_offset = match parameters.value(stroke::DashOffsetInput) {
		Some(TaggedValue::Number(value)) => *value,
		_ => 0.,
	};

	Some(StrokeOptionsState {
		align,
		cap,
		join,
		miter_limit,
		paint_order,
		dash_lengths,
		dash_offset,
	})
}

/// Returns the node ID of a layer's upstream Stroke proto node, if one exists.
pub fn get_stroke_id(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<NodeId> {
	NodeGraphLayer::new(layer, network_interface).upstream_node_id_from_name(&DefinitionIdentifier::ProtoNode(graphene_std::vector::stroke::IDENTIFIER))
}

/// Whether the paint order swap can act on the layer: exactly one Fill and one Stroke node in its chain,
/// wired directly together. Extra paint nodes make the swap unreliable, since a cover replaced in place
/// keeps the slot in the paint order that its upstream sibling established.
pub fn stroke_paint_order_applicable(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> bool {
	let stroke_reference = DefinitionIdentifier::ProtoNode(graphene_std::vector::stroke::IDENTIFIER);
	let fill_reference = DefinitionIdentifier::ProtoNode(graphene_std::vector::fill::IDENTIFIER);

	let mut strokes = Vec::new();
	let mut fills = Vec::new();
	let node_graph_layer = NodeGraphLayer::new(layer, network_interface);
	for node_id in node_graph_layer
		.horizontal_layer_flow()
		.take_while(|&node_id| node_id == layer.to_node() || !network_interface.is_layer(&node_id, &[]))
	{
		let reference = network_interface.reference(&node_id, &[]);
		if reference.as_ref() == Some(&stroke_reference) {
			strokes.push(node_id);
		} else if reference.as_ref() == Some(&fill_reference) {
			fills.push(node_id);
		}
	}
	let (&[stroke_node_id], &[fill_node_id]) = (strokes.as_slice(), fills.as_slice()) else {
		return false;
	};

	let primary_source = |node_id: NodeId| match network_interface.input_from_connector(&InputConnector::node_at_index(node_id, 0), &[]) {
		Some(NodeInput::Node { node_id, output_index: 0, .. }) => Some(*node_id),
		_ => None,
	};
	primary_source(stroke_node_id) == Some(fill_node_id) || primary_source(fill_node_id) == Some(stroke_node_id)
}

/// The paint order of a layer's stroke, read from the chain topology: both the Fill and Stroke nodes append
/// their cover, so the more downstream of the two paints on top, following the painter's algorithm.
pub fn get_stroke_paint_order(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> PaintOrder {
	let stroke_reference = DefinitionIdentifier::ProtoNode(graphene_std::vector::stroke::IDENTIFIER);
	let fill_reference = DefinitionIdentifier::ProtoNode(graphene_std::vector::fill::IDENTIFIER);

	// The flow iterates downstream to upstream, so the first of the pair encountered is the one painting on top
	let mut stroke_position = None;
	let mut fill_position = None;
	let node_graph_layer = NodeGraphLayer::new(layer, network_interface);
	for (position, node_id) in node_graph_layer
		.horizontal_layer_flow()
		.take_while(|&node_id| node_id == layer.to_node() || !network_interface.is_layer(&node_id, &[]))
		.enumerate()
	{
		let reference = network_interface.reference(&node_id, &[]);
		if reference.as_ref() == Some(&stroke_reference) {
			stroke_position.get_or_insert(position);
		} else if reference.as_ref() == Some(&fill_reference) {
			fill_position.get_or_insert(position);
		}
	}

	match stroke_position.zip(fill_position) {
		Some((stroke_position, fill_position)) if fill_position < stroke_position => PaintOrder::StrokeBelow,
		_ => PaintOrder::StrokeAbove,
	}
}

/// Writes the weight back to every selected non-artboard layer's stroke. Layers with an existing stroke just have their
/// `WeightInput` updated; layers without one get a fresh stroke node added (defaulting to a black stroke with the new
/// weight) only when the new weight is nonzero, so changing back to 0 doesn't keep adding empty strokes.
pub fn set_stroke_weight_for_selected_layers(weight: f64, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	for layer in paintable_selected_layers(document) {
		if let Some(node_id) = get_stroke_id(layer, &document.network_interface) {
			responses.add(NodeGraphMessage::SetInputValue {
				node_id,
				input_index: graphene_std::vector::stroke::WeightInput::INDEX,
				value: TaggedValue::Number(weight).into(),
			});
		} else if weight > 0. {
			let color = Some(Color::BLACK);
			let stroke = graphene_std::vector::style::Stroke::default().with_weight(weight);
			responses.add(GraphOperationMessage::StrokeSet { layer, color, stroke });
		}
	}
}

/// A Fill node's curvatures, unless the graph feeds either or exposes it, read like [`gradient_curvature_values`] reads a 'Gradient Curvature' node's.
pub fn fill_node_curvatures(fill_node: &DocumentNode) -> Option<[f64; 2]> {
	use graphene_std::vector::fill::{EndCurvatureInput, StartCurvatureInput};

	let value = |input: Option<&NodeInput>| match input?.as_non_exposed_value()? {
		&TaggedValue::Number(value) => Some(value),
		_ => None,
	};
	Some([value(fill_node.input(StartCurvatureInput))?, value(fill_node.input(EndCurvatureInput))?])
}

/// A Fill node's decoded gradient inputs, with the transform kept in its raw form (not yet baked into `start`/`end`).
pub struct FillNodeGradient {
	pub stops: Gradient,
	/// Its curvatures, unless the graph feeds them, as [`fill_node_curvatures`] reads them.
	pub curvatures: Option<[f64; 2]>,
	/// The form its curvatures make, which is linear for any that make neither.
	pub gradient_form: GradientForm,
	pub settings: GradientSettings,
	pub transform: DAffine2,
	/// Whether the transform input holds a plain value (so it may be written to) rather than a wire.
	pub transform_is_value: bool,
}

/// Decode a Fill node's gradient metadata inputs, resolving an unset transform to the default over `bounding_box`. Returns `None` when the fill input isn't a gradient value.
pub fn read_fill_node_gradient(fill_node: &DocumentNode, bounding_box: impl FnOnce() -> [DVec2; 2]) -> Option<FillNodeGradient> {
	use graphene_std::vector::fill;

	let TaggedValue::GradientRamp(ramp) = fill_node.input(fill::PaintInput)?.as_value()? else {
		return None;
	};
	let settings = GradientSettings::from(ramp);
	let stops = Gradient::from(ramp);
	let curvatures = fill_node_curvatures(fill_node);
	let gradient_form = curvatures.and_then(GradientForm::from_curvatures).unwrap_or_default();
	let has_transform = matches!(fill_node.input(fill::HasTransformInput).and_then(|input| input.as_value()), Some(&TaggedValue::Bool(true)));
	let transform_input = fill_node.input(fill::TransformInput).and_then(|input| input.as_value());
	let transform = match (has_transform, transform_input) {
		(true, Some(&TaggedValue::DAffine2(value))) => value,
		(false, _) => initial_gradient_transform_for_bounding_box(bounding_box()),
		_ => DAffine2::IDENTITY,
	};

	Some(FillNodeGradient {
		stops,
		curvatures,
		gradient_form,
		settings,
		transform,
		transform_is_value: transform_input.is_some(),
	})
}
/// Returns the stroke color from a layer's upstream Stroke node.
pub fn get_stroke_color(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> Option<Option<Color>> {
	let tagged = NodeGraphLayer::new(layer, network_interface).parameter_value(graphene_std::vector::stroke::PaintInput)?;
	match tagged {
		TaggedValue::Color(color) => Some(Some(*color)),
		value if value.is_no_paint() => Some(None),
		_ => None,
	}
}

/// Aggregated fill state across all selected non-artboard layers.
pub struct SelectedFillState {
	/// `None` means mixed values between selected layers.
	pub enabled: Option<bool>,
	/// `None` means mixed values between selected layers.
	pub fill_choice: Option<FillChoice>,
}

/// Aggregated stroke state across all selected non-artboard layers.
pub struct SelectedStrokeState {
	/// `None` means mixed values between selected layers.
	pub enabled: Option<bool>,
	/// `None` means mixed values between selected layers.
	pub optional_color: Option<Option<Color>>,
}

/// The selected layers (artboards excluded) whose chains can host Fill and Stroke nodes.
/// The tool options bar's paint widgets treat these as the whole selection, so other layers act as if unselected.
pub fn paintable_selected_layers(document: &DocumentMessageHandler) -> Vec<LayerNodeIdentifier> {
	let selected_nodes = document.network_interface.selected_nodes();
	selected_nodes
		.selected_layers_except_artboards(&document.network_interface)
		.filter(|layer| document.network_interface.layer_hosts_paint_nodes(&layer.to_node(), &[]))
		.collect()
}

/// Reads the fill state across all selected non-artboard layers, including whether their enabled states or colors differ.
/// "Enabled" tracks node attachment: a layer counts as enabled whenever a Fill node is attached, even when that fill's value is the no-paint choice.
/// Unticked means there is no Fill node. Returns `None` only when no paintable layer is selected.
pub fn selected_fill_state(document: &DocumentMessageHandler) -> Option<SelectedFillState> {
	let mut per_layer = paintable_selected_layers(document).into_iter().map(|layer| {
		let Some(fill_node_id) = get_fill_id(layer, &document.network_interface) else {
			return (false, FillChoice::None);
		};

		let fill_choice = (|| {
			let fill_node = document.network_interface.document_network().nodes.get(&fill_node_id)?;

			match fill_node.input(graphene_std::vector::fill::PaintInput)?.as_value()? {
				TaggedValue::Color(color) => Some(FillChoice::Solid(*color)),
				TaggedValue::GradientRamp(ramp) => Some(FillChoice::Gradient(ramp.clone())),
				value if value.is_no_paint() => Some(FillChoice::None),
				_ => None,
			}
		})()
		.unwrap_or(FillChoice::None);

		(true, fill_choice)
	});

	let (initial_enabled, initial_choice) = per_layer.next()?;
	let mut enabled_mixed = false;
	let mut color_mixed = false;
	let mut comparison_enabled = initial_enabled;
	let mut comparison_choice = initial_choice;
	for (enabled, fill_choice) in per_layer {
		if enabled != initial_enabled {
			enabled_mixed = true;
		}
		if enabled {
			if comparison_enabled {
				if fill_choice != comparison_choice {
					color_mixed = true;
				}
			} else {
				comparison_enabled = true;
				comparison_choice = fill_choice;
			}
		}
	}

	Some(SelectedFillState {
		enabled: (!enabled_mixed).then_some(initial_enabled),
		fill_choice: (!color_mixed).then_some(comparison_choice),
	})
}

/// Reads the stroke state across all selected non-artboard layers, including whether their enabled states or colors differ.
/// "Enabled" tracks node attachment: a layer counts as enabled whenever a Stroke node is attached, even when that stroke's color is `None`.
/// Unticked means there is no Stroke node. Returns `None` only when no layer is selected.
pub fn selected_stroke_state(document: &DocumentMessageHandler) -> Option<SelectedStrokeState> {
	let mut per_layer = paintable_selected_layers(document).into_iter().map(|layer| {
		if get_stroke_id(layer, &document.network_interface).is_none() {
			return (false, None);
		}
		let color = get_stroke_color(layer, &document.network_interface).flatten();
		(true, color)
	});

	let (initial_enabled, initial_color) = per_layer.next()?;
	let mut enabled_mixed = false;
	let mut color_mixed = false;
	let mut comparison_enabled = initial_enabled;
	let mut comparison_color = initial_color;
	for (enabled, color) in per_layer {
		if enabled != initial_enabled {
			enabled_mixed = true;
		}
		if enabled {
			if comparison_enabled {
				if color != comparison_color {
					color_mixed = true;
				}
			} else {
				comparison_enabled = true;
				comparison_color = color;
			}
		}
	}

	Some(SelectedStrokeState {
		enabled: (!enabled_mixed).then_some(initial_enabled),
		optional_color: (!color_mixed).then_some(comparison_color),
	})
}

/// Sets the fill on all selected non-artboard layers, preserving gradient transform data when the layer already has a gradient fill.
pub fn set_fill_for_selected_layers(fill_choice: FillChoice, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	for layer in paintable_selected_layers(document) {
		match &fill_choice {
			FillChoice::None => responses.add(GraphOperationMessage::FillColorSet { layer, color: None }),
			FillChoice::Solid(color) => responses.add(GraphOperationMessage::FillColorSet { layer, color: Some(*color) }),
			FillChoice::Gradient(ramp) => {
				use graphene_std::vector::fill;
				let fill_parameters = NodeGraphLayer::new(layer, &document.network_interface).find_node_parameters(fill::IDENTIFIER);

				let has_transform = matches!(fill_parameters.as_ref().and_then(|parameters| parameters.value(fill::HasTransformInput)), Some(TaggedValue::Bool(true)));
				let transform = match (has_transform, fill_parameters.as_ref().and_then(|parameters| parameters.value(fill::TransformInput))) {
					(true, Some(TaggedValue::DAffine2(value))) => *value,
					(false, _) => initial_gradient_transform_for_bounding_box(document.network_interface.document_metadata().nonzero_bounding_box(layer)),
					_ => DAffine2::IDENTITY,
				};

				responses.add(GraphOperationMessage::FillGradientSet {
					layer,
					gradient: Gradient::from(ramp),
					gradient_form: None,
					gradient_settings: ramp.into(),
					transform: Some(transform),
				});
			}
		}
	}
}

/// Sets the stroke color on all selected non-artboard layers. Layers without an existing Stroke node get one created using
/// the provided `weight`, so picking any color (including `None`) from an unticked stroke control bar entry both attaches
/// the Stroke node and applies the chosen color.
pub fn set_stroke_color_for_selected_layers(color: Option<Color>, weight: f64, document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	for layer in paintable_selected_layers(document) {
		if let Some(node_id) = get_stroke_id(layer, &document.network_interface) {
			responses.add(NodeGraphMessage::SetInputValue {
				node_id,
				input_index: graphene_std::vector::stroke::PaintInput::INDEX,
				value: color.map_or_else(TaggedValue::no_paint, TaggedValue::Color).into(),
			});
		} else {
			let stroke = graphene_std::vector::style::Stroke::new(weight);
			responses.add(GraphOperationMessage::StrokeSet { layer, color, stroke });
		}
	}
}

/// Swaps the fill and stroke of each selected layer as one step of history, whether it has each included, so one with only a fill ends up with only a stroke of its color.
/// Strokes only take solid colors, so a fill of any other paint becomes a stroke with no color.
pub fn swap_fill_and_stroke_for_selected_layers(document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	let network_interface = &document.network_interface;
	let painted = |layer: &LayerNodeIdentifier| get_fill_id(*layer, network_interface).is_some() || get_stroke_id(*layer, network_interface).is_some();
	let layers: Vec<LayerNodeIdentifier> = paintable_selected_layers(document).into_iter().filter(painted).collect();
	if layers.is_empty() {
		return;
	}

	responses.add(DocumentMessage::AddTransaction);
	let delete = |node_id: NodeId| NodeGraphMessage::DeleteNodes {
		node_ids: vec![node_id],
		delete_children: true,
	};
	for layer in layers {
		let (fill_node, stroke_node) = (get_fill_id(layer, network_interface), get_stroke_id(layer, network_interface));
		let (fill_color, stroke_color) = (get_fill_color(layer, network_interface), get_stroke_color(layer, network_interface).flatten());

		match (fill_node, stroke_node) {
			(None, Some(stroke_node)) => {
				responses.add(GraphOperationMessage::FillColorSet { layer, color: stroke_color });
				responses.add(delete(stroke_node));
			}
			(Some(fill_node), None) => {
				let stroke = graphene_std::vector::style::Stroke::new(crate::consts::DEFAULT_STROKE_WIDTH);
				responses.add(GraphOperationMessage::StrokeSet { layer, color: fill_color, stroke });
				responses.add(delete(fill_node));
			}
			(Some(_), Some(node_id)) => {
				responses.add(GraphOperationMessage::FillColorSet { layer, color: stroke_color });
				let input_index = graphene_std::vector::stroke::PaintInput::INDEX;
				let value = fill_color.map_or_else(TaggedValue::no_paint, TaggedValue::Color).into();
				responses.add(NodeGraphMessage::SetInputValue { node_id, input_index, value });
			}
			(None, None) => {}
		}
	}
	responses.add(NodeGraphMessage::RunDocumentGraph);
	responses.add(NodeGraphMessage::SendGraph);
}

/// Removes the Fill node from all selected non-artboard layers.
pub fn remove_fill_for_selected_layers(document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	for layer in paintable_selected_layers(document) {
		if let Some(node_id) = get_fill_id(layer, &document.network_interface) {
			responses.add(NodeGraphMessage::DeleteNodes {
				node_ids: vec![node_id],
				delete_children: true,
			});
		}
	}
	responses.add(NodeGraphMessage::RunDocumentGraph);
	responses.add(NodeGraphMessage::SendGraph);
}

/// Removes the Stroke node from all selected non-artboard layers.
pub fn remove_stroke_for_selected_layers(document: &DocumentMessageHandler, responses: &mut VecDeque<Message>) {
	for layer in paintable_selected_layers(document) {
		if let Some(node_id) = get_stroke_id(layer, &document.network_interface) {
			responses.add(NodeGraphMessage::DeleteNodes {
				node_ids: vec![node_id],
				delete_children: true,
			});
		}
	}
	responses.add(NodeGraphMessage::RunDocumentGraph);
	responses.add(NodeGraphMessage::SendGraph);
}

/// Writes a value to the given parameter on its proto node for every selected non-artboard layer that has one.
/// Used by tool control bars to push per-shape parameter changes back onto all selected layers of that shape.
/// The parameter symbol locates the node, so the value can never land on the right index of the wrong node.
pub fn set_parameter_for_selected_layers(document: &DocumentMessageHandler, parameter: impl Into<ParameterRef>, value: TaggedValue, responses: &mut VecDeque<Message>) {
	let parameter = parameter.into();
	let identifier = DefinitionIdentifier::ProtoNode(parameter.node_identifier.clone());

	let layers: Vec<_> = document.network_interface.selected_nodes().selected_layers_except_artboards(&document.network_interface).collect();

	for layer in layers {
		let Some(node_id) = NodeGraphLayer::new(layer, &document.network_interface).upstream_node_id_from_name(&identifier) else {
			continue;
		};
		responses.add(NodeGraphMessage::SetInputValue {
			node_id,
			input_index: parameter.input_index,
			value: value.clone().into(),
		});
	}
}

/// Checks if a specified layer uses an upstream node matching the given name.
pub fn is_layer_fed_by_node_of_name(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface, identifier: &DefinitionIdentifier) -> bool {
	NodeGraphLayer::new(layer, network_interface).find_node_inputs(identifier).is_some()
}

/// The layer a paint tool's click on `layer` should paint. A Boolean Operation's children draw only as its combined result,
/// so a click on one paints the outermost boolean layer containing it, where the color is seen.
pub fn paint_target_layer(layer: LayerNodeIdentifier, network_interface: &NodeNetworkInterface) -> LayerNodeIdentifier {
	let boolean_operation = DefinitionIdentifier::ProtoNode(graphene_std::path_bool_nodes::boolean_operation::IDENTIFIER);

	layer
		.ancestors(network_interface.document_metadata())
		.filter(|&ancestor| ancestor != LayerNodeIdentifier::ROOT_PARENT)
		.filter(|&ancestor| {
			NodeGraphLayer::new(ancestor, network_interface)
				.upstream_visible_node_id_from_name_in_layer(&boolean_operation)
				.is_some()
		})
		.last()
		.unwrap_or(layer)
}

/// An immutable reference to a layer within the document node graph for easy access.
pub struct NodeGraphLayer<'a> {
	network_interface: &'a NodeNetworkInterface,
	layer_node: NodeId,
}

impl<'a> NodeGraphLayer<'a> {
	/// Get the layer node from the document
	pub fn new(layer: LayerNodeIdentifier, network_interface: &'a NodeNetworkInterface) -> Self {
		debug_assert!(layer != LayerNodeIdentifier::ROOT_PARENT, "Cannot create new NodeGraphLayer from ROOT_PARENT");
		Self {
			network_interface,
			layer_node: layer.to_node(),
		}
	}

	/// Return an iterator up the horizontal flow of the layer
	pub fn horizontal_layer_flow(&self) -> impl Iterator<Item = NodeId> + use<'a> {
		self.network_interface.upstream_flow_back_from_nodes(vec![self.layer_node], &[], FlowType::HorizontalFlow)
	}

	/// Node id of a node if it exists in this specific layer's primary flow, stopping at the next layer upstream so a group doesn't incorrectly match its children's nodes.
	pub fn upstream_node_id_from_name(&self, identifier: &DefinitionIdentifier) -> Option<NodeId> {
		self.horizontal_layer_flow()
			.take_while(|&node_id| node_id == self.layer_node || !self.network_interface.is_layer(&node_id, &[]))
			.find(|node_id| self.network_interface.reference(node_id, &[]).is_some_and(|reference| reference == *identifier))
	}

	/// The first of the proto nodes, in the order they're given, that exists in this specific layer's primary flow as [`Self::upstream_node_id_from_name`] finds it,
	/// with its index among them. It takes one walk along the flow for all of them.
	pub fn first_upstream_node_of(&self, identifiers: &[ProtoNodeIdentifier]) -> Option<(usize, NodeId)> {
		let within_layer = self
			.horizontal_layer_flow()
			.take_while(|&node_id| node_id == self.layer_node || !self.network_interface.is_layer(&node_id, &[]));
		let found = within_layer.filter_map(|node_id| {
			let DefinitionIdentifier::ProtoNode(reference) = self.network_interface.reference(&node_id, &[])? else {
				return None;
			};
			Some((identifiers.iter().position(|identifier| *identifier == reference)?, node_id))
		});
		found.min_by_key(|&(index, _)| index)
	}

	/// Node id of a visible node if it exists in the layer's primary flow until another layer
	pub fn upstream_visible_node_id_from_name_in_layer(&self, identifier: &DefinitionIdentifier) -> Option<NodeId> {
		// `.skip(1)` is used to skip self
		self.horizontal_layer_flow()
			.skip(1)
			.take_while(|node_id| !self.network_interface.is_layer(node_id, &[]))
			.filter(|node_id| self.network_interface.is_visible(node_id, &[]))
			.find(|node_id| self.network_interface.reference(node_id, &[]).is_some_and(|reference| reference == *identifier))
	}

	/// Node id of a protonode if it exists in the layer's primary flow
	pub fn upstream_node_id_from_protonode(&self, protonode_identifier: ProtoNodeIdentifier) -> Option<NodeId> {
		self.horizontal_layer_flow()
			// Take until a different layer is reached
			.take_while(|&node_id| node_id == self.layer_node || !self.network_interface.is_layer(&node_id, &[]))
			.find(|node_id| {
				self.network_interface
					.implementation(node_id, &[])
					.is_some_and(|implementation| *implementation == graph_craft::document::DocumentNodeImplementation::ProtoNode(protonode_identifier.clone()))
			})
	}

	/// Find all of the inputs of a specific node within the layer's primary flow, up until the next layer is reached.
	pub fn find_node_inputs(&self, identifier: &DefinitionIdentifier) -> Option<&'a Vec<NodeInput>> {
		// `.skip(1)` is used to skip self
		self.horizontal_layer_flow()
			.skip(1)
			.take_while(|node_id| !self.network_interface.is_layer(node_id, &[]))
			.find(|node_id| self.network_interface.reference(node_id, &[]).is_some_and(|reference| reference == *identifier))
			.and_then(|node_id| self.network_interface.document_network().nodes.get(&node_id).map(|node| &node.inputs))
	}

	/// Find a specific input of a node within the layer's primary flow.
	/// Prefer [`Self::parameter_value`] where the input is statically known; this remains for network nodes and runtime-chosen indices.
	pub fn find_input(&self, identifier: &DefinitionIdentifier, index: usize) -> Option<&'a TaggedValue> {
		self.find_node_inputs(identifier)?.get(index)?.as_value()
	}

	/// The stored value of the given parameter on the matching proto node in the layer's primary flow, if that node exists and the input holds a value.
	/// The parameter symbol names both the node and the input, so the two can never disagree.
	/// For reading several parameters of the same node, prefer [`Self::find_node_parameters`] so the upstream flow is walked only once.
	pub fn parameter_value(&self, parameter: impl Into<ParameterRef>) -> Option<&'a TaggedValue> {
		let parameter = parameter.into();
		self.find_input(&DefinitionIdentifier::ProtoNode(parameter.node_identifier), parameter.input_index)
	}

	/// Find a proto node in the layer's primary flow and return its inputs for reading by parameter symbol, walking upstream only once.
	pub fn find_node_parameters(&self, identifier: ProtoNodeIdentifier) -> Option<ProtoNodeParameters<'a>> {
		let inputs = self.find_node_inputs(&DefinitionIdentifier::ProtoNode(identifier.clone()))?;
		Some(ProtoNodeParameters { identifier, inputs })
	}

	/// Check if a layer is a raster layer
	pub fn is_raster_layer(layer: LayerNodeIdentifier, network_interface: &mut NodeNetworkInterface) -> bool {
		let layer_input_type = network_interface.input_type(&InputConnector::layer_secondary_input(layer.to_node()), &[]);

		matches!(layer_input_type.compiled_element_name().as_deref(), Some("Image" | "Brushwork"))
	}
}

/// The inputs of a proto node located by [`NodeGraphLayer::find_node_parameters`], read by parameter symbol without re-walking the layer's upstream flow per read.
pub struct ProtoNodeParameters<'a> {
	identifier: ProtoNodeIdentifier,
	inputs: &'a [NodeInput],
}

impl<'a> ProtoNodeParameters<'a> {
	/// Reads the inputs of a node of that kind.
	pub fn new(identifier: ProtoNodeIdentifier, inputs: &'a [NodeInput]) -> Self {
		Self { identifier, inputs }
	}

	/// The input slot of the given parameter, or `None` if the parameter belongs to a different node than this view was built from.
	pub fn input(&self, parameter: impl Into<ParameterRef>) -> Option<&'a NodeInput> {
		let parameter = parameter.into();

		// A mismatched symbol would otherwise read whatever sits at that index on the wrong node, so crash under tests but only log and read nothing in the running app
		if parameter.node_identifier != self.identifier {
			let message = format!("A parameter of {} was read from the inputs of {}", parameter.node_identifier, self.identifier);
			if cfg!(test) {
				panic!("{message}")
			}
			log::error!("{message}");
			return None;
		}

		self.inputs.get(parameter.input_index)
	}

	/// The stored value of the given parameter, if that input currently holds a value rather than a wire.
	pub fn value(&self, parameter: impl Into<ParameterRef>) -> Option<&'a TaggedValue> {
		self.input(parameter)?.as_value()
	}
}

#[cfg(test)]
mod test_batch_vector_edits {
	use super::*;
	use graphene_std::vector::PointId;

	#[test]
	fn a_run_of_edits_becomes_one_message_for_each_layer_in_place() {
		let [first, second] = [NodeId(1), NodeId(2)].map(LayerNodeIdentifier::new_unchecked);
		let ids: Vec<PointId> = (0..5).map(|_| PointId::generate()).collect();
		let remove = |point: usize| VectorModificationType::RemovePoint { id: ids[point] };
		let edit = |layer, point| GraphOperationMessage::Vector {
			layer,
			modification_type: remove(point),
		};
		let batch = |layer, points: &[usize]| GraphOperationMessage::VectorEdits {
			layer,
			modification_types: points.iter().map(|&point| remove(point)).collect(),
		};

		let mut messages = VecDeque::new();
		messages.add(DocumentMessage::StartTransaction);
		messages.add(edit(first, 0));
		messages.add(edit(second, 1));
		messages.add(batch(first, &[2, 3]));
		messages.add(OverlaysMessage::Draw);
		messages.add(edit(first, 4));
		batch_vector_edits(&mut messages);

		let mut expected = VecDeque::new();
		expected.add(DocumentMessage::StartTransaction);
		expected.add(batch(first, &[0, 2, 3]));
		expected.add(batch(second, &[1]));
		expected.add(OverlaysMessage::Draw);
		expected.add(batch(first, &[4]));
		assert_eq!(messages, expected);
	}
}
