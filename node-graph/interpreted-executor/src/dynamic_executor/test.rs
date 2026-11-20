use super::*;
use core_types::Context;
use core_types::list::{Item, List};
use core_types::{item, list};
use graph_craft::ProtoNodeIdentifier;
use graph_craft::document::value::TaggedValue;
use graphene_std::vector::Vector;

#[test]
fn push_node_sync() {
	let mut tree = BorrowTree::default();
	let val_1_protonode = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Integer(2_i64).into()), vec![]);
	let context = TypingContext::default();
	tree.push_node(NodeId(0), val_1_protonode, &context).unwrap();
	let _node = tree.get(NodeId(0)).unwrap();
	let result: Option<Item<i64>> = tree.eval(NodeId(0), &());
	assert_eq!(result.map(|item| *item.element()), Some(2_i64));
}

/// Builds a two-node network feeding the given value into Bounding Box, whose primary input registers both `Item<Vector>` and `List<Vector>` wire variants.
fn bounding_box_network(content: TaggedValue) -> ProtoNetwork {
	let value_node = ProtoNode::value(ConstructionArgs::Value(content.into()), vec![NodeId(0)]);

	let mut bounding_box_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	bounding_box_node.identifier = ProtoNodeIdentifier::new("core_types::vector::BoundingBoxNode");

	ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), value_node), (NodeId(1), bounding_box_node)],
	}
}

fn compile_bounding_box_network(content: TaggedValue) -> BorrowTree {
	let network = bounding_box_network(content);
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("The network should resolve against exactly one registered wire variant");
	BorrowTree::new(network, &typing_context).expect("The resolved variant's constructor should instantiate")
}

#[test]
fn item_wire_variant_resolves_and_executes() {
	let tree = compile_bounding_box_network(TaggedValue::TypeDefault(item!(Vector)));

	let context: Context = None;
	let result: Option<Item<Vector>> = tree.eval(NodeId(1), &context);
	assert!(result.is_some(), "The Item wire variant should downcast and execute end-to-end");

	let wrong_type: Option<List<Vector>> = tree.eval(NodeId(1), &context);
	assert!(wrong_type.is_none(), "An Item wire should not downcast as a List");
}

#[test]
fn item_wire_promotes_to_list_connector() {
	let value_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::TypeDefault(item!(f64)).into()), vec![NodeId(0)]);

	// Box Corners takes a `List<f64>` primary, so feeding it an `Item<f64>` wire exercises the singleton raise
	let mut box_corners_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	box_corners_node.identifier = graphene_std::vector::generator_nodes::box_corners::IDENTIFIER;

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), value_node), (NodeId(1), box_corners_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An Item wire should resolve a List connector via promotion");
	assert!(typing_context.promotions(NodeId(1)).is_some(), "The typing pass should record the promotion");
	let tree = BorrowTree::new(network, &typing_context).expect("The promotion adapter should instantiate");

	let context: Context = None;
	let result: Option<Item<graphene_std::vector::misc::BoxCorners>> = tree.eval(NodeId(1), &context);
	assert!(result.is_some(), "The promoted wire should execute end-to-end");
}

// The layer content path: a rank-0 content wire enters Into Group's `List` connector by singleton raise, and the
// grouped `Item<Graphic>` raises again at Extend's `List` connector, so layers accept rank-0 chains without new machinery
#[test]
fn rank_0_content_promotes_through_the_layer_coercion_path() {
	let content_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::TypeDefault(item!(Vector)).into()), vec![NodeId(0)]);

	let mut into_group_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	into_group_node.identifier = ProtoNodeIdentifier::new("graphic_nodes::graphic::IntoGroupNode");

	let base_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::TypeDefault(list!(graphene_std::Graphic)).into()), vec![NodeId(2)]);

	let mut extend_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(2), NodeId(1)]), vec![NodeId(3)]);
	extend_node.identifier = ProtoNodeIdentifier::new("graphic_nodes::graphic::ExtendNode");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(3),
		nodes: vec![(NodeId(0), content_node), (NodeId(1), into_group_node), (NodeId(2), base_node), (NodeId(3), extend_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("A rank-0 content wire should resolve the layer coercion path via promotion");
	assert!(typing_context.promotions(NodeId(1)).is_some(), "The rank-0 content should be raised at Into Group's List connector");
	assert!(typing_context.promotions(NodeId(3)).is_some(), "The grouped Item<Graphic> should be raised at Extend's List connector");
	let tree = BorrowTree::new(network, &typing_context).expect("The promotion adapters should instantiate");

	let context: Context = None;
	let result: Option<List<graphene_std::Graphic>> = tree.eval(NodeId(3), &context);
	let stack = result.expect("The layer coercion path should execute end-to-end");
	assert_eq!(stack.len(), 1, "The rank-0 content should contribute exactly one graphic to the stack");
}

/// Builds a network feeding the given content plus an f64 distance value into Offset Points, whose distance input is ranked `Item<f64>`.
fn offset_points_network(content: TaggedValue) -> ProtoNetwork {
	let content_node = ProtoNode::value(ConstructionArgs::Value(content.into()), vec![NodeId(0)]);
	let distance_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Number(10.).into()), vec![NodeId(1)]);

	let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(1)]), vec![NodeId(2)]);
	input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<f64>");

	let mut offset_points_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0), NodeId(2)]), vec![NodeId(3)]);
	offset_points_node.identifier = ProtoNodeIdentifier::new("core_types::vector::OffsetPointsNode");

	ProtoNetwork {
		inputs: vec![],
		output: NodeId(3),
		nodes: vec![(NodeId(0), content_node), (NodeId(1), distance_node), (NodeId(2), input_adapter_node), (NodeId(3), offset_points_node)],
	}
}

#[test]
fn mixed_rank_connectors_resolve_via_promotion() {
	let network = offset_points_network(TaggedValue::TypeDefault(list!(Vector)));
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context
		.update(&network)
		.expect("A List primary with an Item parameter should resolve the mapped variant via promotion");
	assert!(typing_context.promotions(NodeId(3)).is_some(), "The Item distance should be marked for promotion");
	let tree = BorrowTree::new(network, &typing_context).expect("Construction should wrap the promoted argument");

	let context: Context = None;
	let result: Option<List<Vector>> = tree.eval(NodeId(3), &context);
	assert!(result.is_some(), "The zipped mapped variant should execute end-to-end");
}

#[test]
fn all_item_connectors_resolve_without_promotion() {
	let network = offset_points_network(TaggedValue::TypeDefault(item!(Vector)));
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("All-Item connectors should resolve the rank-0 variant exactly");
	assert!(typing_context.promotions(NodeId(3)).is_none(), "No promotion should be needed at rank 0");
	let tree = BorrowTree::new(network, &typing_context).expect("The rank-0 variant should instantiate");

	let context: Context = None;
	let result: Option<Item<Vector>> = tree.eval(NodeId(3), &context);
	assert!(result.is_some(), "The rank-0 variant should execute and stay rank 0");
}

/// Builds a Transform network: content (node 0) plus four parameter values, each promoted onto Item wires as the preprocessor would.
fn transform_network(content: TaggedValue, rotation: TaggedValue) -> ProtoNetwork {
	let mut nodes = vec![(NodeId(0), ProtoNode::value(ConstructionArgs::Value(content.into()), vec![NodeId(0)]))];

	let parameters = [
		(TaggedValue::DVec2(glam::DVec2::new(5., 0.)), "DVec2"),
		(rotation, "f64"),
		(TaggedValue::DVec2(glam::DVec2::ONE), "DVec2"),
		(TaggedValue::DVec2(glam::DVec2::ZERO), "DVec2"),
	];
	let mut transform_inputs = vec![NodeId(0)];
	let mut next_id = 1;
	for (value, element) in parameters {
		let value_id = NodeId(next_id);
		let input_adapter_id = NodeId(next_id + 1);
		next_id += 2;

		nodes.push((value_id, ProtoNode::value(ConstructionArgs::Value(value.into()), vec![value_id])));
		let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![value_id]), vec![input_adapter_id]);
		input_adapter_node.identifier = ProtoNodeIdentifier::with_owned_string(format!("input_adapter<{element}>"));
		nodes.push((input_adapter_id, input_adapter_node));
		transform_inputs.push(input_adapter_id);
	}

	let output = NodeId(next_id);
	let mut transform_node = ProtoNode::value(ConstructionArgs::Nodes(transform_inputs), vec![output]);
	transform_node.identifier = graphene_std::transform_nodes::transform::IDENTIFIER;
	nodes.push((output, transform_node));

	ProtoNetwork { inputs: vec![], output, nodes }
}

#[test]
fn transform_composes_onto_item_wire() {
	use glam::{DAffine2, DVec2};

	let network = transform_network(TaggedValue::TypeDefault(item!(Vector)), TaggedValue::Number(0.));
	let output = network.output;
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("Transform should resolve its rank-0 variant");
	assert!(typing_context.promotions(output).is_none(), "All-Item connectors should need no promotion");
	let tree = BorrowTree::new(network, &typing_context).expect("Transform's rank-0 variant should instantiate");

	let context: Context = None;
	let result: Option<Item<Vector>> = tree.eval(output, &context);
	let item = result.expect("A rank-0 chain through Transform should stay rank 0");
	let transform = item.attribute_cloned_or_default::<DAffine2>(core_types::ATTR_TRANSFORM);
	assert_eq!(transform.translation, DVec2::new(5., 0.), "The translation should compose onto the item's transform attribute");
}

#[test]
fn transform_broadcasts_item_content_across_a_framed_parameter() {
	use glam::DAffine2;

	let network = transform_network(TaggedValue::TypeDefault(item!(Vector)), TaggedValue::Numbers(vec![0., 90.]));
	let output = network.output;
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context
		.update(&network)
		.expect("A framed rotation should resolve the mapped variant via promotion of the other connectors");
	assert!(typing_context.promotions(output).is_some(), "The Item-typed connectors should be raised into the frame");
	let tree = BorrowTree::new(network, &typing_context).expect("The mapped variant should instantiate");

	let context: Context = None;
	let result: Option<List<Vector>> = tree.eval(output, &context);
	let list = result.expect("The broadcast should produce a List");
	assert_eq!(list.len(), 2, "One output item per frame slot");

	let first: DAffine2 = list.attribute_cloned_or_default(core_types::ATTR_TRANSFORM, 0);
	let second: DAffine2 = list.attribute_cloned_or_default(core_types::ATTR_TRANSFORM, 1);
	assert!((first.matrix2.col(0).y - 0.).abs() < 1e-10, "Slot 0 should be unrotated");
	assert!((second.matrix2.col(0).y - 1.).abs() < 1e-10, "Slot 1 should be rotated 90 degrees");
}

#[test]
fn generator_frames_over_a_list_parameter() {
	// A `()` generator (Circle) fed a `List<f64>` radius should frame into one circle per slot
	let primary = ProtoNode::value(ConstructionArgs::Value(TaggedValue::None.into()), vec![NodeId(0)]);

	let radii = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Numbers(vec![10., 20., 30.]).into()), vec![NodeId(1)]);
	let mut radius_adapter = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(1)]), vec![NodeId(2)]);
	radius_adapter.identifier = ProtoNodeIdentifier::new("input_adapter<f64>");

	let mut circle_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0), NodeId(2)]), vec![NodeId(3)]);
	circle_node.identifier = graphene_std::vector_nodes::circle::IDENTIFIER;

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(3),
		nodes: vec![(NodeId(0), primary), (NodeId(1), radii), (NodeId(2), radius_adapter), (NodeId(3), circle_node)],
	};

	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("A List<f64> radius should resolve Circle's mapped generator variant");
	let tree = BorrowTree::new(network, &typing_context).expect("The mapped generator variant should instantiate");

	let context: Context = None;
	let result: Option<List<Vector>> = tree.eval(NodeId(3), &context);
	let list = result.expect("The generator frame should produce a List<Vector>");
	assert_eq!(list.len(), 3, "One circle per radius slot");
}

/// Builds the compiler's cache chain (child, then Memoize, then Context Modification) around a value, as `insert_context_nullification_node` does.
fn nullification_chain_network(value: TaggedValue) -> ProtoNetwork {
	let value_node = ProtoNode::value(ConstructionArgs::Value(value.into()), vec![NodeId(0)]);

	let mut memoize_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	memoize_node.identifier = graphene_core::memo::memoize::IDENTIFIER;

	let features_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::ContextModification(Default::default()).into()), vec![NodeId(2)]);

	let mut nullification_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(1), NodeId(2)]), vec![NodeId(3)]);
	nullification_node.identifier = graphene_core::context_modification::context_modification::IDENTIFIER;

	ProtoNetwork {
		inputs: vec![],
		output: NodeId(3),
		nodes: vec![(NodeId(0), value_node), (NodeId(1), memoize_node), (NodeId(2), features_node), (NodeId(3), nullification_node)],
	}
}

#[test]
fn the_nullification_chain_resolves_for_ranked_enum_wires() {
	use graphene_std::vector::style::StrokeAlign;

	// The Item form, as a wrapped input adapter's output presents to the chain
	let network = nullification_chain_network(TaggedValue::TypeDefault(item!(StrokeAlign)));
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An Item<StrokeAlign> wire should resolve through the compiler's cache chain");

	// The List form, as a whole-list enum wire presents to the chain
	let network = nullification_chain_network(TaggedValue::TypeDefault(list!(StrokeAlign)));
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("A List<StrokeAlign> wire should resolve through the compiler's cache chain");
}

#[test]
fn value_wires_materialize_as_items_at_resolution() {
	use glam::{DAffine2, DVec2};

	let values = [
		TaggedValue::DAffine2(DAffine2::IDENTITY),
		TaggedValue::DVec2(DVec2::new(7., 0.)),
		TaggedValue::Number(0.),
		TaggedValue::DVec2(DVec2::ONE),
		TaggedValue::DVec2(DVec2::ZERO),
	];
	let mut nodes: Vec<_> = values
		.into_iter()
		.enumerate()
		.map(|(index, value)| (NodeId(index as u64), ProtoNode::value(ConstructionArgs::Value(value.into()), vec![NodeId(index as u64)])))
		.collect();
	let mut transform_node = ProtoNode::value(ConstructionArgs::Nodes((0..5).map(NodeId).collect()), vec![NodeId(5)]);
	transform_node.identifier = graphene_std::transform_nodes::transform::IDENTIFIER;
	nodes.push((NodeId(5), transform_node));

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(5),
		nodes,
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("Value wires should materialize as Items and resolve the all-Item variant");
	assert!(typing_context.promotions(NodeId(5)).is_none(), "Already-Item value wires should need no promotion");
	let tree = BorrowTree::new(network, &typing_context).expect("The all-Item variant should instantiate");

	let context: Context = None;
	let result: Option<Item<DAffine2>> = tree.eval(NodeId(5), &context);
	let item = result.expect("A value matrix should flow through Transform as an Item");
	let transform = item.attribute_cloned_or_default::<DAffine2>(core_types::ATTR_TRANSFORM);
	assert_eq!(transform.translation, DVec2::new(7., 0.), "The translation should compose onto the gained transform attribute");
}

// A position's Item wire converts through the vector input adapter into a single-anchor path, which the ItemToList promotion can then raise at a List connector
#[test]
fn position_value_converts_through_the_vector_input_adapter() {
	let position_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::DVec2(glam::DVec2::new(3., 4.)).into()), vec![NodeId(0)]);

	let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<Vector>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), position_node), (NodeId(1), input_adapter_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An Item<DVec2> wire should resolve the adapter's element conversion row");
	let tree = BorrowTree::new(network, &typing_context).expect("The conversion constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<Vector>> = tree.eval(NodeId(1), &context);
	assert!(result.is_some(), "The position should arrive as an Item<Vector> single-anchor path");
}

// 'Into Group' reduces whole lists, so a rank-0 position reaches it by singleton raise rather than a row of its own
#[test]
fn position_value_raises_into_the_into_group_reducer() {
	use graphene_std::Graphic;

	let position_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::DVec2(glam::DVec2::new(3., 4.)).into()), vec![NodeId(0)]);

	let mut into_group_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	into_group_node.identifier = ProtoNodeIdentifier::new("graphic_nodes::graphic::IntoGroupNode");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), position_node), (NodeId(1), into_group_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An Item<DVec2> wire should raise into Into Group's List<DVec2> row");
	assert!(typing_context.promotions(NodeId(1)).is_some(), "The rank-0 position should be raised at Into Group's List connector");
	let tree = BorrowTree::new(network, &typing_context).expect("The reducer constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<Graphic>> = tree.eval(NodeId(1), &context);
	let grouped = result.expect("The position should arrive as an Item<Graphic>");

	let Graphic::VectorList(anchors) = grouped.element() else {
		panic!("expected a vector list graphic")
	};
	assert_eq!(anchors.len(), 1, "The single position should group as one anchor point");
}

// The 'Colors to Gradient' node turns an entire color wire into one gradient with those colors as its stops,
// reaching its `List<Graphic>` connector through the embedding adapter
#[test]
fn color_list_wraps_through_the_colors_to_gradient_node() {
	let color_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Color(graphene_std::Color::WHITE).into()), vec![NodeId(0)]);

	let mut raise_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	raise_node.identifier = ProtoNodeIdentifier::new("graphene_core::ops::ItemToListNode<Color>");

	let mut graphic_adapter = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(1)]), vec![NodeId(2)]);
	graphic_adapter.identifier = ProtoNodeIdentifier::new("input_adapter<Graphic>");

	let mut colors_to_gradient_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(2)]), vec![NodeId(3)]);
	colors_to_gradient_node.identifier = ProtoNodeIdentifier::new("graphic_nodes::graphic::ColorsToGradientNode");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(3),
		nodes: vec![(NodeId(0), color_node), (NodeId(1), raise_node), (NodeId(2), graphic_adapter), (NodeId(3), colors_to_gradient_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("A List<Color> wire should embed into the node's List<Graphic> connector");
	let tree = BorrowTree::new(network, &typing_context).expect("The node constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<graphene_std::vector::Gradient>> = tree.eval(NodeId(3), &context);
	let gradient = result.expect("The color list should arrive wrapped as a gradient");
	assert_eq!(gradient.element().len(), 1, "The single color should become the gradient's one stop");
}

// As Graphic asserts the type without changing rank, so a vector list arrives as one graphic per item rather than one group
#[test]
fn as_graphic_converts_a_vector_list_element_wise() {
	use graphene_std::Graphic;

	// Two radii frame the Circle generator into a two-element `List<Vector>`, the wire As Graphic then converts
	let primary = ProtoNode::value(ConstructionArgs::Value(TaggedValue::None.into()), vec![NodeId(0)]);
	let radii = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Numbers(vec![10., 20.]).into()), vec![NodeId(1)]);

	let mut radius_adapter = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(1)]), vec![NodeId(2)]);
	radius_adapter.identifier = ProtoNodeIdentifier::new("input_adapter<f64>");

	let mut circle_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0), NodeId(2)]), vec![NodeId(3)]);
	circle_node.identifier = graphene_std::vector_nodes::circle::IDENTIFIER;

	let mut graphic_adapter = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(3)]), vec![NodeId(4)]);
	graphic_adapter.identifier = ProtoNodeIdentifier::new("input_adapter<Graphic>");

	let mut as_graphic_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(4)]), vec![NodeId(5)]);
	as_graphic_node.identifier = ProtoNodeIdentifier::new("graphic_nodes::graphic::AsGraphicNode");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(5),
		nodes: vec![
			(NodeId(0), primary),
			(NodeId(1), radii),
			(NodeId(2), radius_adapter),
			(NodeId(3), circle_node),
			(NodeId(4), graphic_adapter),
			(NodeId(5), as_graphic_node),
		],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context
		.update(&network)
		.expect("A List<Vector> wire should resolve As Graphic's mapped variant through the embedding adapter");
	let tree = BorrowTree::new(network, &typing_context).expect("The mapped constructor should instantiate");

	let context: Context = None;
	let result: Option<List<Graphic>> = tree.eval(NodeId(5), &context);
	let graphics = result.expect("The vector list should arrive as a graphic list");

	assert_eq!(graphics.len(), 2, "Each vector should become its own graphic rather than collapsing into one group");
	assert!(
		graphics.iter_element_values().all(|graphic| matches!(graphic, Graphic::Vector(_))),
		"Each element should embed as the rank-0 vector variant that mirrors its wire"
	);
}

// A paint wire feeding a `Graphic` connector embeds whole, so the gradient's own attributes stay on the item inside the variant
#[test]
fn gradient_value_embeds_through_the_graphic_input_adapter() {
	use core_types::ATTR_GRADIENT_SPREAD;
	use graphene_std::Graphic;
	use graphene_std::vector::{Gradient, GradientRamp, GradientSpread};

	let ramp = GradientRamp {
		gradient_spread: GradientSpread::Reflect,
		..GradientRamp::from(Gradient::default())
	};
	let gradient_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::GradientRamp(ramp).into()), vec![NodeId(0)]);

	let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<Graphic>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), gradient_node), (NodeId(1), input_adapter_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An Item<Gradient> wire should resolve the adapter's embedding row");
	let tree = BorrowTree::new(network, &typing_context).expect("The embedding constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<Graphic>> = tree.eval(NodeId(1), &context);
	let embedded = result.expect("The gradient should arrive as an Item<Graphic>");

	assert!(embedded.attributes().iter_any().next().is_none(), "The fresh outer envelope describes the graphic, so it starts empty");
	let Graphic::Gradient(inner) = embedded.element() else { panic!("expected a gradient graphic") };
	assert_eq!(
		inner.attribute::<GradientSpread>(ATTR_GRADIENT_SPREAD),
		Some(&GradientSpread::Reflect),
		"The gradient's placement attributes should ride the item inside the variant, where the renderer reads them"
	);
}

// A scalar wire feeding a `DVec2` connector splats into both axes through the input adapter's `Convert` row
#[test]
fn number_value_splats_through_the_vec2_input_adapter() {
	let number_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Number(-60.).into()), vec![NodeId(0)]);

	let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<DVec2>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), number_node), (NodeId(1), input_adapter_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An f64 wire should resolve the adapter's splat conversion row");
	let tree = BorrowTree::new(network, &typing_context).expect("The splat constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<glam::DVec2>> = tree.eval(NodeId(1), &context);
	assert_eq!(result.map(|item| *item.element()), Some(glam::DVec2::splat(-60.)), "The scalar should splat into both axes");
}

// A scalar wire feeding a `String` connector formats as text through the input adapter's `Convert` row
#[test]
fn number_value_formats_through_the_string_input_adapter() {
	let number_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Number(42.).into()), vec![NodeId(0)]);

	let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<String>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), number_node), (NodeId(1), input_adapter_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An f64 wire should resolve the adapter's formatting conversion row");
	let tree = BorrowTree::new(network, &typing_context).expect("The formatting constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<String>> = tree.eval(NodeId(1), &context);
	assert_eq!(result.map(|item| item.element().clone()), Some("42".to_string()), "The number should format as its text representation");
}

// A boolean wire feeding a number connector embeds as exactly 0 or 1 through the input adapter's `Convert` row
#[test]
fn bool_value_embeds_through_the_number_input_adapter() {
	for (value, expected) in [(true, 1.), (false, 0.)] {
		let bool_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Bool(value).into()), vec![NodeId(0)]);

		let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
		input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<f64>");

		let network = ProtoNetwork {
			inputs: vec![],
			output: NodeId(1),
			nodes: vec![(NodeId(0), bool_node), (NodeId(1), input_adapter_node)],
		};
		let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
		typing_context.update(&network).expect("A bool wire should resolve the adapter's embedding conversion row");
		let tree = BorrowTree::new(network, &typing_context).expect("The embedding constructor should instantiate");

		let context: Context = None;
		let result: Option<Item<f64>> = tree.eval(NodeId(1), &context);
		assert_eq!(result.map(|item| *item.element()), Some(expected), "{value} should embed as exactly {expected}");
	}
}

// A boolean wire feeding a `String` connector formats as "true" or "false", not as its 0 or 1 number embedding
#[test]
fn bool_value_formats_through_the_string_input_adapter() {
	for (value, expected) in [(true, "true"), (false, "false")] {
		let bool_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Bool(value).into()), vec![NodeId(0)]);

		let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
		input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<String>");

		let network = ProtoNetwork {
			inputs: vec![],
			output: NodeId(1),
			nodes: vec![(NodeId(0), bool_node), (NodeId(1), input_adapter_node)],
		};
		let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
		typing_context.update(&network).expect("A bool wire should resolve the adapter's formatting conversion row");
		let tree = BorrowTree::new(network, &typing_context).expect("The formatting constructor should instantiate");

		let context: Context = None;
		let result: Option<Item<String>> = tree.eval(NodeId(1), &context);
		assert_eq!(result.map(|item| item.element().clone()), Some(expected.to_string()), "{value} should format as `{expected}`");
	}
}

// A `List` wire feeding a `ListDyn` connector erases its element type through the input adapter's `Into` row
#[test]
fn list_wire_erases_through_the_list_dyn_input_adapter() {
	use core_types::list::ListDyn;

	let list_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Numbers(vec![1., 2., 3.]).into()), vec![NodeId(0)]);

	let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<ListDyn>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), list_node), (NodeId(1), input_adapter_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("A List<f64> wire should resolve the ListDyn erasure row");
	let tree = BorrowTree::new(network, &typing_context).expect("The erasure constructor should instantiate");

	let context: Context = None;
	let result: Option<ListDyn> = tree.eval(NodeId(1), &context);
	let erased = result.expect("The erased list should arrive as a ListDyn");
	assert_eq!(erased.len(), 3, "The erased list should keep its row count");
}

#[test]
fn value_wire_passes_through_the_input_adapter_as_item() {
	let value_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Number(3.).into()), vec![NodeId(0)]);

	let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<f64>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), value_node), (NodeId(1), input_adapter_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An f64 value's Item wire should resolve the adapter's passthrough row");
	let tree = BorrowTree::new(network, &typing_context).expect("The passthrough constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<f64>> = tree.eval(NodeId(1), &context);
	assert_eq!(result.map(|item| *item.element()), Some(3.), "The value should arrive as an Item");
}

// Path Modify's ranked modification parameter: a `Box<VectorModification>` value rides the `Item` wire through its input adapter,
// exercising the nested-generic identifier round-trip between the registered `stringify!` name and the preprocessor's simplified name
#[test]
fn modification_value_rides_the_item_wire_through_its_input_adapter() {
	use graphene_std::vector::VectorModification;

	let modification = TaggedValue::VectorModification(Default::default());
	let value_node = ProtoNode::value(ConstructionArgs::Value(modification.into()), vec![NodeId(0)]);

	let mut input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<Box<VectorModification>>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), value_node), (NodeId(1), input_adapter_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("A modification value's Item wire should resolve the adapter's passthrough row");
	let tree = BorrowTree::new(network, &typing_context).expect("The passthrough constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<Box<VectorModification>>> = tree.eval(NodeId(1), &context);
	assert!(result.is_some(), "The modification should arrive as an Item");
}

// The Write Attribute value input: a value's Item wire boxes its element into a type-erased attribute value through the input adapter
#[test]
fn item_wire_boxes_into_the_attribute_value_connector() {
	use graphene_std::list::AttributeValueDyn;

	let value_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Number(3.).into()), vec![NodeId(0)]);
	let mut attribute_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	attribute_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<AttributeValueDyn>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), value_node), (NodeId(1), attribute_adapter_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("An Item<f64> wire should resolve the attribute value boxing row");
	assert!(typing_context.promotions(NodeId(1)).is_none(), "The already-Item value wire should need no promotion");
	let tree = BorrowTree::new(network, &typing_context).expect("The boxing constructor should instantiate");

	let context: Context = None;
	let result: Option<Item<AttributeValueDyn>> = tree.eval(NodeId(1), &context);
	let boxed = result.expect("The boxed attribute value should arrive as an Item");
	assert_eq!(
		boxed.element().0.as_any().downcast_ref::<f64>(),
		Some(&3.),
		"The stored value should be the bare element, not the whole Item"
	);
}

#[test]
fn list_wire_variant_resolves_and_executes() {
	let tree = compile_bounding_box_network(TaggedValue::TypeDefault(list!(Vector)));

	let context: Context = None;
	let result: Option<List<Vector>> = tree.eval(NodeId(1), &context);
	assert!(result.is_some(), "The mapped List wire variant should downcast and execute end-to-end");

	let wrong_type: Option<Item<Vector>> = tree.eval(NodeId(1), &context);
	assert!(wrong_type.is_none(), "A List wire should not downcast as an Item");
}

#[test]
fn expander_flattens_under_the_frame() {
	// A string value's Item wire feeds String Split's expander primary; its parameters ride Item wires through their input adapters
	let string_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::String("a,b".into()).into()), vec![NodeId(0)]);

	let delimiter_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::String(",".into()).into()), vec![NodeId(1)]);
	let mut delimiter_input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(1)]), vec![NodeId(2)]);
	delimiter_input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<String>");

	let escaping_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Bool(false).into()), vec![NodeId(3)]);
	let mut escaping_input_adapter_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(3)]), vec![NodeId(4)]);
	escaping_input_adapter_node.identifier = ProtoNodeIdentifier::new("input_adapter<bool>");

	let output = NodeId(5);
	let mut string_split_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0), NodeId(2), NodeId(4)]), vec![output]);
	string_split_node.identifier = graphene_std::text_nodes::string_split::IDENTIFIER;

	let network = ProtoNetwork {
		inputs: vec![],
		output,
		nodes: vec![
			(NodeId(0), string_node),
			(NodeId(1), delimiter_node),
			(NodeId(2), delimiter_input_adapter_node),
			(NodeId(3), escaping_node),
			(NodeId(4), escaping_input_adapter_node),
			(output, string_split_node),
		],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context
		.update(&network)
		.expect("All-Item connectors should resolve the expander's direct `Item -> List` variant");
	assert!(typing_context.promotions(output).is_none(), "No promotion should be needed when every connector is already an Item");
	let tree = BorrowTree::new(network, &typing_context).expect("The expander variant should instantiate");

	let context: Context = None;
	let result: Option<List<String>> = tree.eval(output, &context);
	let list = result.expect("An Item-wired expander should produce a List");
	assert_eq!(list.len(), 2, "Splitting \"a,b\" on the comma should expand into two rows");
	let substrings: Vec<_> = list.iter_element_values().map(|s| s.as_str()).collect();
	assert_eq!(substrings, ["a", "b"], "The rows should hold the split substrings");
}

#[test]
fn whole_list_switches_as_one_bundle() {
	// One bool selecting between two whole `List<f64>` stacks: each branch bundles into a rank-0 cell, and the result unbundles back to the flat stack
	let condition_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Bool(true).into()), vec![NodeId(0)]);
	let if_true_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Numbers(vec![1., 2., 3.]).into()), vec![NodeId(1)]);
	let if_false_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Numbers(vec![4., 5.]).into()), vec![NodeId(2)]);

	let mut switch_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0), NodeId(1), NodeId(2)]), vec![NodeId(3)]);
	switch_node.identifier = ProtoNodeIdentifier::new("math_nodes::SwitchNode");

	let mut unbundle_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(3)]), vec![NodeId(4)]);
	unbundle_node.identifier = ProtoNodeIdentifier::new("graphene_core::ops::UnbundleNode<f64>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(4),
		nodes: vec![
			(NodeId(0), condition_node),
			(NodeId(1), if_true_node),
			(NodeId(2), if_false_node),
			(NodeId(3), switch_node),
			(NodeId(4), unbundle_node),
		],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context
		.update(&network)
		.expect("A List<f64> branch should resolve the Item<Bundle<f64>> row via the bundle wrap");

	let promotions = typing_context.promotions(NodeId(3)).expect("The condition wrap and both branch bundles should be recorded");
	let branch_bundles = promotions
		.iter()
		.filter(|(index, adapter)| *index != 0 && matches!(adapter, graph_craft::proto::Promotion::Bundle(_)))
		.count();
	assert_eq!(branch_bundles, 2, "Both branches should bundle their whole list into one opaque cell");

	let tree = BorrowTree::new(network, &typing_context).expect("The bundle, wrap, and unbundle adapters should instantiate");
	let context: Context = None;
	let result: Option<List<f64>> = tree.eval(NodeId(4), &context);
	let list = result.expect("The whole stack should round-trip through the bundle switch back to a flat List<f64>");
	let values: Vec<f64> = list.iter_element_values().copied().collect();
	assert_eq!(values, [1., 2., 3.], "The taken branch's whole list should come through unchanged");
}

#[test]
fn a_bundle_unbundles_into_a_list_connector() {
	// A bundled wire (sourced here from a BundleNode, as a Switch branch produces one) feeding Extend's whole-`List` base connector
	let stack_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::TypeDefault(list!(graphene_std::Graphic)).into()), vec![NodeId(0)]);

	let mut bundle_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	bundle_node.identifier = ProtoNodeIdentifier::new("graphene_core::ops::BundleNode<Graphic>");

	let new_layers_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::TypeDefault(list!(graphene_std::Graphic)).into()), vec![NodeId(2)]);

	let mut extend_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(1), NodeId(2)]), vec![NodeId(3)]);
	extend_node.identifier = ProtoNodeIdentifier::new("graphic_nodes::graphic::ExtendNode");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(3),
		nodes: vec![(NodeId(0), stack_node), (NodeId(1), bundle_node), (NodeId(2), new_layers_node), (NodeId(3), extend_node)],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&network).expect("A bundled wire should feed Extend's List<Graphic> connector via the unbundle");

	let promotions = typing_context.promotions(NodeId(3)).expect("Extend's bundled base should be marked for unbundling");
	assert!(
		promotions.iter().any(|(index, adapter)| *index == 0 && matches!(adapter, graph_craft::proto::Promotion::Unbundle(_))),
		"The base connector should unbundle the whole list"
	);

	let tree = BorrowTree::new(network, &typing_context).expect("The unbundle adapter should instantiate");
	let context: Context = None;
	let result: Option<List<graphene_std::Graphic>> = tree.eval(NodeId(3), &context);
	assert!(result.is_some(), "The unbundled stack should flow into Extend as a List<Graphic>");
}

#[test]
fn a_whole_list_of_scalars_switches_as_one_bundle() {
	// A single bool selecting between two whole `List<f64>` values, covering a primitive element type and confirming the selected list survives intact
	let condition_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Bool(true).into()), vec![NodeId(0)]);
	let if_true_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Numbers(vec![1., 2.]).into()), vec![NodeId(1)]);
	let if_false_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::Numbers(vec![3., 4., 5.]).into()), vec![NodeId(2)]);

	let mut switch_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0), NodeId(1), NodeId(2)]), vec![NodeId(3)]);
	switch_node.identifier = ProtoNodeIdentifier::new("math_nodes::SwitchNode");

	let mut unbundle_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(3)]), vec![NodeId(4)]);
	unbundle_node.identifier = ProtoNodeIdentifier::new("graphene_core::ops::UnbundleNode<f64>");

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(4),
		nodes: vec![
			(NodeId(0), condition_node),
			(NodeId(1), if_true_node),
			(NodeId(2), if_false_node),
			(NodeId(3), switch_node),
			(NodeId(4), unbundle_node),
		],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context
		.update(&network)
		.expect("A List<f64> branch should resolve the Item<Bundle<f64>> row via the bundle wrap");

	let promotions = typing_context.promotions(NodeId(3)).expect("The condition wrap and both branch bundles should be recorded");
	let branch_bundles = promotions
		.iter()
		.filter(|(index, adapter)| *index != 0 && matches!(adapter, graph_craft::proto::Promotion::Bundle(_)))
		.count();
	assert_eq!(branch_bundles, 2, "Both scalar-list branches should bundle into one opaque cell");

	let tree = BorrowTree::new(network, &typing_context).expect("The bundle, wrap, and unbundle adapters should instantiate");
	let context: Context = None;
	let result: Option<List<f64>> = tree.eval(NodeId(4), &context);
	let list = result.expect("The whole scalar list should round-trip through the bundle switch");
	assert_eq!(list.len(), 2, "The true branch's whole list should be selected and preserved intact");
}

fn error_traced_through(indices: &[usize]) -> NodeError {
	let mut state = Poll::<()>::error("boom");
	for &index in indices {
		let status = core_types::Status::new();
		let Err(interrupt) = status.record(index, state) else { unreachable!() };
		state = status.bail(interrupt);
	}
	let Poll::Error(error) = state else { unreachable!() };
	*error
}

#[test]
fn a_trace_leads_to_the_node_that_raised_the_error() {
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(bounding_box_network(TaggedValue::TypeDefault(item!(Vector)))).unwrap();

	assert!(executor.trace_error(output.node(), &error_traced_through(&[])).is_empty());
	assert_eq!(*executor.trace_error(output.node(), &error_traced_through(&[0])), [NodeId(0)]);
	assert_eq!(*executor.trace_error(output.node(), &error_traced_through(&[0, 0])), [NodeId(0)], "a value node has no inputs");
	assert!(executor.trace_error(NodeId(0), &error_traced_through(&[])).is_empty());
	assert!(
		executor.trace_error(NodeId(0), &error_traced_through(&[0])).is_empty(),
		"an upstream trace starts at its parent's origin"
	);
}

#[test]
fn a_trace_steps_over_the_index_of_a_promotion_adapter() {
	let value_node = ProtoNode::value(ConstructionArgs::Value(TaggedValue::TypeDefault(item!(f64)).into()), vec![NodeId(0)]);
	let mut box_corners_node = ProtoNode::value(ConstructionArgs::Nodes(vec![NodeId(0)]), vec![NodeId(1)]);
	box_corners_node.identifier = graphene_std::vector::generator_nodes::box_corners::IDENTIFIER;
	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(1),
		nodes: vec![(NodeId(0), value_node), (NodeId(1), box_corners_node)],
	};
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(network).unwrap();

	assert_eq!(*executor.trace_error(output.node(), &error_traced_through(&[0, 0])), [NodeId(0)]);
}

#[test]
fn executor_panics_reach_the_host_with_the_original_payload() {
	struct Panics;
	impl core_types::Node<core_types::registry::AnyInput> for Panics {
		type Output = core_types::registry::Any;
		fn eval(&self, _: &core_types::registry::AnyInput) -> Poll<Self::Output> {
			std::panic::panic_any(42_u32);
		}
	}

	let mut executor = DynamicExecutor::default();
	let output = OutputHandle::default();
	let missing_output = executor.execute(&output, ()).unwrap_err();
	assert_eq!(missing_output.to_string(), "Output node not found in executor");

	executor.tree.store_node(ObservedNode::new(Box::new(Panics)), NodeId(0), Box::default(), Box::default());
	let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| executor.execute(&output, ()))).unwrap_err();
	assert_eq!(*payload.downcast::<u32>().unwrap(), 42);
}

#[test]
fn chained_fallbacks_both_reach_the_root() {
	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(4),
		nodes: [
			throw_error_inputs(),
			vec![(NodeId(3), throw_error_node([0, 1, 2, 1], 3)), (NodeId(4), throw_error_node([3, 1, 2, 1], 4))],
		]
		.concat(),
	};
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(network).unwrap();

	let context: Context = None;
	let Ok(Poll::Fallback(boxed)) = executor.execute(&output, context) else {
		panic!("Both nodes fall back, so the root should too")
	};
	let error = &boxed.1;
	assert!(executor.trace_error(output.node(), error).is_empty());
	let [upstream] = error.upstream() else {
		panic!("The second node's error should carry the first node's error")
	};
	assert_eq!(*executor.trace_error(NodeId(4), upstream), [NodeId(3)]);
}

#[test]
fn an_error_after_a_fallback_keeps_both() {
	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(5),
		nodes: [
			throw_error_inputs(),
			vec![
				(NodeId(3), throw_error_node([0, 1, 2, 1], 3)),
				value_node(4, TaggedValue::Bool(false)),
				(NodeId(5), throw_error_node([3, 1, 2, 4], 5)),
			],
		]
		.concat(),
	};
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(network).unwrap();

	let context: Context = None;
	let Ok(Poll::Error(error)) = executor.execute(&output, context) else {
		panic!("The failing node should stop the frame")
	};
	assert!(executor.trace_error(output.node(), &error).is_empty());
	let [upstream] = error.upstream() else {
		panic!("The failing node's error should carry the fallback before it")
	};
	assert_eq!(*executor.trace_error(NodeId(5), upstream), [NodeId(3)]);
}

#[test]
fn a_node_error_names_the_node_that_raised_it() {
	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(5),
		nodes: [
			throw_error_inputs(),
			vec![
				value_node(3, TaggedValue::Bool(false)),
				(NodeId(4), throw_error_node([0, 1, 2, 3], 4)),
				(NodeId(5), throw_error_node([4, 3, 2, 3], 5)),
			],
		]
		.concat(),
	};
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(network).expect("The Throw Error nodes should resolve");

	let context: Context = None;
	let Ok(Poll::Error(error)) = executor.execute(&output, context) else {
		panic!("The failing node should stop the frame")
	};
	let origin = executor.trace_error(output.node(), &error).last().copied();
	assert_eq!(origin, Some(NodeId(4)), "The error should name the failing node, not the root that forwarded it");
	let paths: Vec<_> = executor
		.tree()
		.source_map()
		.iter()
		.filter(|(_, (node, _))| Some(*node) == origin)
		.map(|(path, _)| path.to_vec())
		.collect();
	assert_eq!(paths, [vec![NodeId(4)]]);
}

fn value_node(id: u64, value: TaggedValue) -> (NodeId, ProtoNode) {
	(NodeId(id), ProtoNode::value(ConstructionArgs::Value(value.into()), vec![NodeId(id)]))
}

fn throw_error_inputs() -> Vec<(NodeId, ProtoNode)> {
	vec![
		value_node(0, TaggedValue::Number(1.)),
		value_node(1, TaggedValue::Bool(true)),
		value_node(2, TaggedValue::String("too small".to_string())),
	]
}

fn throw_error_node(inputs: [u64; 4], id: u64) -> ProtoNode {
	let mut node = ProtoNode::value(ConstructionArgs::Nodes(inputs.into_iter().map(NodeId).collect()), vec![NodeId(id)]);
	node.identifier = graphene_core::poll::throw_error::IDENTIFIER;
	node
}

fn handled_error_network(handler: ProtoNodeIdentifier, handler_inputs: &[u64], keep_value: bool) -> (DynamicExecutor, OutputHandle) {
	let mut handler_node = ProtoNode::value(ConstructionArgs::Nodes(handler_inputs.iter().copied().map(NodeId).collect()), vec![NodeId(6)]);
	handler_node.identifier = handler;

	let network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(6),
		nodes: [
			throw_error_inputs(),
			vec![
				value_node(3, TaggedValue::Bool(keep_value)),
				(NodeId(4), throw_error_node([0, 1, 2, 3], 4)),
				value_node(5, TaggedValue::Number(2.)),
				(NodeId(6), handler_node),
			],
		]
		.concat(),
	};
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(network).expect("The error handling nodes should resolve");
	(executor, output)
}

#[test]
fn a_caught_error_does_not_reach_the_output() {
	let context: Context = None;
	for keep_value in [false, true] {
		let (executor, output) = handled_error_network(graphene_core::poll::catch::IDENTIFIER, &[4, 5], keep_value);
		assert!(matches!(executor.execute(&output, context.clone()), Ok(Poll::Final(_))), "Catch should hide the error");
	}
}

#[test]
fn suppress_error_hides_only_an_error_with_a_value() {
	let context: Context = None;
	let (executor, output) = handled_error_network(graphene_core::poll::suppress_error::IDENTIFIER, &[4], true);
	assert!(
		matches!(executor.execute(&output, context.clone()), Ok(Poll::Final(_))),
		"Suppress Error should keep the value and hide the error"
	);
	let (executor, output) = handled_error_network(graphene_core::poll::suppress_error::IDENTIFIER, &[4], false);
	assert!(matches!(executor.execute(&output, context), Ok(Poll::Error(_))), "An error without a value should still stop the frame");
}

#[test]
fn a_fallback_keeps_the_error_on_the_node_that_raised_it() {
	let (executor, output) = handled_error_network(graphene_core::poll::fallback::IDENTIFIER, &[4, 5], false);
	let context: Context = None;
	let Ok(Poll::Fallback(boxed)) = executor.execute(&output, context) else {
		panic!("Fallback should keep the frame going with the error")
	};
	assert_eq!(boxed.1.to_string(), "too small");
	assert_eq!(*executor.trace_error(output.node(), &boxed.1), [NodeId(4)], "The error should stay on the Throw Error node");
}

#[test]
fn a_node_keeps_its_last_context_and_evaluates_again_with_another() {
	use core_types::context::{ExtractAnimationTime, ExtractFootprint, ExtractIndex};
	use core_types::transform::Footprint;
	use core_types::{OwnedContextImpl, Poll};

	let tree = compile_bounding_box_network(TaggedValue::TypeDefault(item!(Vector)));
	let frame: Context = OwnedContextImpl::empty().with_animation_time(1.).with_index(3).into_context();
	let _: Option<Item<Vector>> = tree.eval(NodeId(1), &frame);

	let last = tree.last_context(NodeId(1)).unwrap().flatten().unwrap();
	let normalized: Context = last.with_replaced_footprint_and_time(Some(Footprint::default()), Some(0.)).into_context();
	assert_eq!(normalized.try_animation_time(), Some(0.));
	assert!(normalized.try_footprint().is_none());
	assert_eq!(normalized.try_index().map(|index| index.collect::<Vec<_>>()), Some(vec![3]));

	// Neither the node nor the one upstream of it keeps the context it's evaluated with again
	assert!(matches!(tree.evaluate(NodeId(1), &normalized).unwrap(), Poll::Final(_)));
	for node in [NodeId(0), NodeId(1)] {
		let last_time = tree.last_context(node).unwrap().flatten().and_then(|context| context.try_animation_time());
		assert_eq!(last_time, Some(1.));
	}
}

#[test]
fn a_network_node_resolves_to_the_proto_node_its_export_is_wired_to() {
	use graph_craft::document::{DocumentNode, DocumentNodeImplementation, NodeInput};

	let bounding_box = ProtoNodeIdentifier::new("core_types::vector::BoundingBoxNode");
	let value = TaggedValue::TypeDefault(item!(Vector));

	// Document network 5 exports its inner node 1, read by document node 6. Its inner value node 0 is identical to the one
	// document node 7 reads, so the two compile into one proto node that's also used outside of network 5.
	let value_node = DocumentNode {
		inputs: vec![NodeInput::value(value.clone(), false)],
		implementation: DocumentNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("core_types::value::ClonedNode")),
		..Default::default()
	};
	let bounding_box_node = |input: NodeInput| DocumentNode {
		inputs: vec![input],
		implementation: DocumentNodeImplementation::ProtoNode(bounding_box.clone()),
		..Default::default()
	};
	let inner_network = NodeNetwork {
		exports: vec![NodeInput::node(NodeId(1), 0)],
		nodes: [(NodeId(0), value_node), (NodeId(1), bounding_box_node(NodeInput::node(NodeId(0), 0)))].into_iter().collect(),
		..Default::default()
	};
	let document_network = NodeNetwork {
		exports: vec![NodeInput::node(NodeId(6), 0)],
		nodes: [
			(
				NodeId(5),
				DocumentNode {
					implementation: DocumentNodeImplementation::Network(inner_network),
					..Default::default()
				},
			),
			(NodeId(6), bounding_box_node(NodeInput::node(NodeId(5), 0))),
			(NodeId(7), bounding_box_node(NodeInput::value(value.clone(), false))),
		]
		.into_iter()
		.collect(),
		..Default::default()
	};

	let value_proto_node = ProtoNode::value(ConstructionArgs::Value(value.into()), vec![NodeId(5), NodeId(0)]);
	let bounding_box_proto_node = |input: NodeId, path: Vec<NodeId>| {
		let mut node = ProtoNode::value(ConstructionArgs::Nodes(vec![input]), path);
		node.identifier = bounding_box.clone();
		node
	};
	let proto_network = ProtoNetwork {
		inputs: vec![],
		output: NodeId(2),
		nodes: vec![
			(NodeId(0), value_proto_node),
			(NodeId(1), bounding_box_proto_node(NodeId(0), vec![NodeId(5), NodeId(1)])),
			(NodeId(2), bounding_box_proto_node(NodeId(1), vec![NodeId(6)])),
			(NodeId(3), bounding_box_proto_node(NodeId(0), vec![NodeId(7)])),
		],
	};
	let mut typing_context = TypingContext::new(&crate::node_registry::NODE_REGISTRY);
	typing_context.update(&proto_network).unwrap();
	let tree = BorrowTree::new(proto_network, &typing_context).unwrap();

	assert_eq!(
		tree.output_node(&document_network, &[NodeId(5)]),
		Some(NodeId(1)),
		"Network 5 gives the output of what its export is wired to"
	);
	assert_eq!(tree.output_node(&document_network, &[NodeId(5), NodeId(0)]), Some(NodeId(0)));
	assert_eq!(tree.output_node(&document_network, &[NodeId(6)]), Some(NodeId(2)));
	assert_eq!(tree.output_node(&document_network, &[NodeId(8)]), None);
}

fn source_network(node: u64) -> ProtoNetwork {
	ProtoNetwork {
		inputs: vec![],
		output: NodeId(node),
		nodes: vec![value_node(node, TaggedValue::SourceId(SourceId(node)))],
	}
}

#[test]
fn networks_are_executed_side_by_side_by_their_handles() {
	let network = |node: u64| ProtoNetwork {
		inputs: vec![],
		output: NodeId(node),
		nodes: vec![value_node(node, TaggedValue::Number(node as f64))],
	};
	let mut executor = DynamicExecutor::default();
	let first = executor.insert(network(0)).unwrap();
	let second = executor.insert(network(1)).unwrap();

	let context: Context = None;
	assert_eq!(executor.execute(&first, context.clone()).unwrap(), Poll::Final(TaggedValue::Number(0.)));
	assert_eq!(executor.execute(&second, context).unwrap(), Poll::Final(TaggedValue::Number(1.)));
}

#[test]
fn an_unnamed_output_leaves_its_paths_naming_the_other_outputs_nodes() {
	let network = |node: u64| ProtoNetwork {
		inputs: vec![],
		output: NodeId(node),
		nodes: vec![(NodeId(node), ProtoNode::value(ConstructionArgs::Value(TaggedValue::Number(node as f64).into()), vec![NodeId(0)]))],
	};
	let mut executor = DynamicExecutor::default();
	let named = executor.insert(network(0)).unwrap();
	let unnamed = executor.insert_unnamed(network(1)).unwrap();

	let named_for_path = |executor: &DynamicExecutor| executor.tree().source_map().get([NodeId(0)].as_slice()).map(|(id, _)| *id);
	assert_eq!(named_for_path(&executor), Some(NodeId(0)), "the path still names the first output's node");
	let context: Context = None;
	assert_eq!(executor.execute(&unnamed, context).unwrap(), Poll::Final(TaggedValue::Number(1.)));

	drop(unnamed);
	executor.insert(source_network(2)).unwrap();
	assert!(executor.tree().get(NodeId(1)).is_none(), "the unnamed output's own node is freed with its handle");
	assert_eq!(named_for_path(&executor), Some(NodeId(0)), "freeing it leaves the path naming the first output's node");
	drop(named);
}

#[test]
fn an_output_that_is_already_held_shares_its_handle() {
	let mut executor = DynamicExecutor::default();
	let first = executor.insert(source_network(0)).unwrap();
	let second = executor.insert(source_network(0)).unwrap();
	let other = executor.insert(source_network(1)).unwrap();

	assert!(Arc::ptr_eq(&first.0, &second.0));
	assert!(!Arc::ptr_eq(&first.0, &other.0));
}

#[test]
fn a_handle_keeps_its_output_and_the_nodes_that_feed_it() {
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(bounding_box_network(TaggedValue::TypeDefault(item!(Vector)))).unwrap();
	let kept = |executor: &DynamicExecutor| [0, 1].map(|node| executor.tree().get(NodeId(node)).is_some());

	for _ in 0..3 {
		executor.insert(source_network(2)).unwrap();
	}
	assert_eq!(kept(&executor), [true; 2]);

	drop(output);
	executor.insert(source_network(2)).unwrap();
	assert_eq!(kept(&executor), [false; 2]);
}

#[test]
fn a_source_is_listed_for_as_long_as_its_node_lives() {
	let mut executor = DynamicExecutor::default();
	let output = executor.insert(source_network(0)).unwrap();
	let listed = |executor: &DynamicExecutor| executor.sources().any(|source| *source == SourceId(0));

	executor.insert(source_network(1)).unwrap();
	assert!(listed(&executor));

	drop(output);
	executor.insert(source_network(1)).unwrap();
	assert!(!listed(&executor));
}

fn changed_paths(executor: &mut DynamicExecutor) -> Option<[Vec<u64>; 2]> {
	let changes = executor.take_type_deltas()?;
	let added = changes.add.iter().map(|(path, _)| path[0].0);
	let removed = changes.remove.iter().map(|path| path[0].0);
	let mut paths = [added.collect::<Vec<_>>(), removed.collect()];
	paths.iter_mut().for_each(|paths| paths.sort_unstable());
	Some(paths)
}

#[test]
fn take_type_deltas_gives_the_paths_inserted_and_freed_since_the_last_take() {
	let mut executor = DynamicExecutor::default();
	let held = [executor.insert(source_network(0)).unwrap(), executor.insert(source_network(1)).unwrap()];
	assert_eq!(changed_paths(&mut executor), Some([vec![0, 1], vec![]]));
	assert_eq!(changed_paths(&mut executor), None);

	drop(held);
	executor.insert(source_network(2)).unwrap();
	assert_eq!(changed_paths(&mut executor), Some([vec![2], vec![0, 1]]));
}

#[test]
fn a_path_freed_and_inserted_again_between_two_takes_is_given_with_its_types() {
	let mut executor = DynamicExecutor::default();
	executor.insert(source_network(0)).unwrap();
	executor.take_type_deltas();

	executor.insert(source_network(1)).unwrap();
	executor.insert(source_network(0)).unwrap();
	let path: Path = [NodeId(0)].into();
	let types = executor.tree().source_map()[&path].1.clone();
	assert_eq!(executor.take_type_deltas().unwrap().add, [(path, types)]);
}

#[test]
fn a_path_typed_before_a_type_error_is_given() {
	let mut executor = DynamicExecutor::default();
	executor.insert(bounding_box_network(TaggedValue::Number(1.))).unwrap_err();
	assert_eq!(changed_paths(&mut executor), Some([vec![0], vec![]]));
}

#[test]
fn replace_frees_what_only_the_replaced_output_reached() {
	let mut executor = DynamicExecutor::default();
	let replaced = executor.insert(bounding_box_network(TaggedValue::TypeDefault(item!(Vector)))).unwrap();

	executor.replace(replaced, source_network(2)).unwrap();
	for node in [NodeId(0), NodeId(1)] {
		assert!(executor.tree().get(node).is_none());
		assert!(executor.typing_context.type_of(node).is_none());
	}
	let delta = executor.take_type_deltas().unwrap();
	let mut removed: Vec<_> = delta.remove.iter().map(|path| path.to_vec()).collect();
	removed.sort();
	assert_eq!(removed, [vec![NodeId(0)], vec![NodeId(1)]]);
	assert_eq!(executor.tree().source_map().keys().map(|path| path.to_vec()).collect::<Vec<_>>(), [vec![NodeId(2)]]);
}

#[test]
fn replace_keeps_what_the_new_network_or_another_output_still_reaches() {
	let content = TaggedValue::TypeDefault(item!(Vector));
	let value_network = |(output, node)| ProtoNetwork {
		inputs: vec![],
		output,
		nodes: vec![(output, node)],
	};
	let mut executor = DynamicExecutor::default();
	let _document = executor.insert(value_network(value_node(0, content.clone()))).unwrap();
	let replaced = executor.insert(offset_points_network(content)).unwrap();

	executor.replace(replaced, value_network(value_node(1, TaggedValue::Number(10.)))).unwrap();
	assert_eq!([0, 1, 2, 3].map(|node| executor.tree().get(NodeId(node)).is_some()), [true, true, false, false]);
}

#[test]
fn replace_frees_nothing_while_the_replaced_handle_is_held_elsewhere() {
	let mut executor = DynamicExecutor::default();
	let held = executor.insert(source_network(0)).unwrap();

	executor.replace(held.clone(), source_network(1)).unwrap();
	assert!(executor.tree().get(NodeId(0)).is_some());
}

#[test]
fn repeated_replacing_keeps_the_node_count_and_the_source_map_size_constant() {
	let mut executor = DynamicExecutor::default();
	let mut output = executor.insert(source_network(0)).unwrap();

	for node in 1..=4 {
		output = executor.replace(output, source_network(node)).unwrap();
		assert_eq!([executor.tree().nodes.len(), executor.tree().source_map().len()], [1, 1]);
	}
}
