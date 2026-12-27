//! Resizing a shape by the parameters of the node that generates it, rather than by scaling what it generates.

use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::gizmos::shape_gizmos::handles::is_path_edited;
use crate::messages::tool::common_functionality::graph_modification_utils::NodeGraphLayer;
use glam::{DAffine2, DVec2};
use graph_craft::ProtoNodeIdentifier;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graphene_std::ParameterRef;
use graphene_std::vector::generator_nodes::{circle, ellipse, rectangle, regular_polygon, star};
use std::collections::VecDeque;

/// The direction in a shape's own space that one of its parameters sizes it along.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Along {
	X,
	Y,
	Both,
}

#[derive(Clone, Debug)]
struct SizeParameter {
	parameter: ParameterRef,
	value: f64,
	along: Along,
	/// Whether its input is shown on the node to be wired.
	is_exposed: bool,
}

/// The parameters that a shape gets its size from, as they were before resizing it.
#[derive(Clone, Debug)]
pub struct ShapeSize {
	node: NodeId,
	parameters: Vec<SizeParameter>,
	/// Whether the shape looks the same mirrored across either axis.
	is_symmetric: bool,
	/// Whether the parameters have been changed so far.
	resized: bool,
}

impl ShapeSize {
	/// The size of the layer's shape, if changing it looks the same as scaling the layer would, apart from a rectangle's corners keeping their radii.
	pub fn of(layer: LayerNodeIdentifier, document: &DocumentMessageHandler) -> Option<Self> {
		let network_interface = &document.network_interface;
		let layer_flow = NodeGraphLayer::new(layer, network_interface);
		let shapes: [(ProtoNodeIdentifier, Vec<(ParameterRef, Along)>); 5] = [
			(rectangle::IDENTIFIER, vec![(rectangle::WidthInput.into(), Along::X), (rectangle::HeightInput.into(), Along::Y)]),
			(ellipse::IDENTIFIER, vec![(ellipse::RadiusXInput.into(), Along::X), (ellipse::RadiusYInput.into(), Along::Y)]),
			(circle::IDENTIFIER, vec![(circle::RadiusInput.into(), Along::Both)]),
			(regular_polygon::IDENTIFIER, vec![(regular_polygon::RadiusInput.into(), Along::Both)]),
			(star::IDENTIFIER, vec![(star::Radius1Input.into(), Along::Both), (star::Radius2Input.into(), Along::Both)]),
		];
		let proto_node = |identifier: ProtoNodeIdentifier| DefinitionIdentifier::ProtoNode(identifier);
		let identifiers = shapes.each_ref().map(|(identifier, _)| identifier.clone());
		let (index, node) = layer_flow.first_upstream_node_of(&identifiers)?;
		let (identifier, parameters) = shapes.into_iter().nth(index)?;

		// Other layers made from the same node would be resized along with this one
		if network_interface.downstream_layers(&node, &[]).into_iter().any(|other| other != layer.to_node()) {
			return None;
		}

		// Anything else along the way might depend on the layer's scale, as would the placement of a gradient
		let transform = proto_node(graphene_std::transform_nodes::transform::IDENTIFIER);
		let path = proto_node(graphene_std::vector::path::IDENTIFIER);
		let paints = [graphene_std::vector_nodes::fill::IDENTIFIER, graphene_std::vector_nodes::stroke::IDENTIFIER].map(proto_node);
		let mut reached_transform = false;
		for upstream in layer_flow.horizontal_layer_flow().skip(1).take_while(|&upstream| upstream != node) {
			let reference = network_interface.reference(&upstream, &[])?;
			if reference == transform && !reached_transform {
				reached_transform = true;
			} else if paints.contains(&reference) && !reached_transform {
				let paint = network_interface.document_network().nodes.get(&upstream)?.inputs.get(1)?.as_value()?;
				if !matches!(paint, TaggedValue::Color(_) | TaggedValue::None) {
					return None;
				}
			} else if reference != path {
				return None;
			}
		}
		if !reached_transform || is_path_edited(layer, document) {
			return None;
		}

		let values = layer_flow.find_node_parameters(identifier.clone())?;
		let with_value = |(parameter, along): (ParameterRef, Along)| {
			let &TaggedValue::Number(value) = values.value(parameter.clone())? else { return None };
			let input = network_interface.input_from_connector(&InputConnector::node(node, parameter.clone()), &[]);
			let is_exposed = input.is_some_and(|input| input.is_exposed());
			Some(SizeParameter { parameter, value, along, is_exposed })
		};
		let parameters = parameters.into_iter().map(with_value).collect::<Option<Vec<_>>>()?;

		let is_symmetric = if identifier == rectangle::IDENTIFIER {
			let radii = values.value(rectangle::CornersInput);
			matches!(radii, Some(TaggedValue::BoxCorners(radii)) if radii.iter().all(|&radius| radius == radii[0]))
		} else {
			identifier == ellipse::IDENTIFIER || identifier == circle::IDENTIFIER
		};

		Some(Self {
			node,
			parameters,
			is_symmetric,
			resized: false,
		})
	}

	/// Resizes the shape so it looks as if its layer's transform went from the original to the scaled one, or if that takes more than a resize, scales the layer.
	pub fn resize(&mut self, layer: LayerNodeIdentifier, original: DAffine2, scaled: DAffine2, responses: &mut VecDeque<Message>) {
		const TOLERANCE: f64 = 1e-6;
		let change = original.inverse() * scaled;
		let scale = DVec2::new(change.matrix2.x_axis.x, change.matrix2.y_axis.y);
		let largest = scale.abs().max_element();

		let is_skewed = change.matrix2.x_axis.y.abs().max(change.matrix2.y_axis.x.abs()) > TOLERANCE * largest;
		let is_even = (scale.x.abs() - scale.y.abs()).abs() <= TOLERANCE * largest;
		let needs_even = self.parameters.iter().any(|size| size.along == Along::Both);
		let is_resize = change.is_finite() && !is_skewed && (is_even || !needs_even) && (self.is_symmetric || scale.min_element() > 0.);

		let factors = if is_resize { scale.abs() } else { DVec2::ONE };
		if is_resize || self.resized {
			for size in &self.parameters {
				let factor = if size.along == Along::Y { factors.y } else { factors.x };
				responses.add(NodeGraphMessage::SetInput {
					input_connector: InputConnector::node(self.node, size.parameter.clone()),
					input: NodeInput::value(TaggedValue::Number(size.value * factor), size.is_exposed),
				});
			}
		}
		self.resized = is_resize;

		// Shapes are centered on their layer's origin, so what's left once they're resized is where that has moved to
		let transform = if is_resize { original * DAffine2::from_translation(change.translation) } else { scaled };
		responses.add(GraphOperationMessage::TransformSet {
			layer,
			transform,
			transform_in: TransformIn::Local,
			skip_rerender: false,
		});
	}
}
