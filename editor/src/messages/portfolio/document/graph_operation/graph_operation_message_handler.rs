use super::transform_utils;
use super::utility_types::{ModifyInputsContext, set_stroke_paint_order};
use crate::consts::{LAYER_INDENT_OFFSET, STACK_VERTICAL_GAP};
use crate::messages::portfolio::document::graph_operation::utility_types::TransformIn;
use crate::messages::portfolio::document::node_graph::document_node_definitions::{BLEND_PATH_INPUT_INDEX, DefinitionIdentifier, resolve_proto_node_type};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{InputConnector, NodeNetworkInterface, OutputConnector};
use crate::messages::portfolio::document::utility_types::nodes::CollapsedLayers;
use crate::messages::portfolio::fonts::FALLBACK_FONT_RESOURCE;
use crate::messages::prelude::*;
use crate::messages::tool::common_functionality::graph_modification_utils::{get_clip_mode, new_background_layer};
use glam::{DAffine2, DVec2, IVec2};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graph_craft::list;
use graphene_std::choice_type::choice_from_name;
use graphene_std::raster::{BlendMode, PixelGrid};
use graphene_std::renderer::convert_usvg_path::convert_usvg_path;
use graphene_std::text::{Font, TypesettingConfig};
use graphene_std::vector::style::{
	Gradient, GradientForm, GradientHueDirection, GradientInterpolation, GradientSettings, GradientSpace, GradientSpread, GradientStop, Stroke, StrokeAlign, StrokeCap, StrokeJoin,
};
use graphene_std::{Artboard, Color};
use std::sync::Arc;

#[derive(ExtractField)]
pub struct GraphOperationMessageContext<'a> {
	pub network_interface: &'a mut NodeNetworkInterface,
	pub collapsed: &'a mut CollapsedLayers,
	pub node_graph: &'a mut NodeGraphMessageHandler,
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize, ExtractField)]
pub struct GraphOperationMessageHandler {}

// GraphOperationMessageHandler always modified the document network. This is so changes to the Layers panel will only affect the document network.
// For changes to the selected network, use NodeGraphMessageHandler. No NodeGraphMessage's should be added here, since they will affect the selected nested network.
#[message_handler_data]
impl MessageHandler<GraphOperationMessage, GraphOperationMessageContext<'_>> for GraphOperationMessageHandler {
	fn process_message(&mut self, message: GraphOperationMessage, responses: &mut VecDeque<Message>, context: GraphOperationMessageContext) {
		let GraphOperationMessageContext { network_interface, .. } = context;

		match message {
			GraphOperationMessage::FillColorSet { layer, color } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.fill_color_set(color);
				}
			}
			GraphOperationMessage::ColorValueSet { layer, color } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.color_value_set(color);
				}
			}
			GraphOperationMessage::FillGradientSet {
				layer,
				gradient,
				gradient_form,
				gradient_settings,
				transform,
			} => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.fill_gradient_set(gradient, gradient_form, gradient_settings, transform);
				}
			}
			GraphOperationMessage::BlendingFillSet { layer, fill } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.opacity_fill_set(fill);
				}
			}
			GraphOperationMessage::GradientStopsSet { layer, stops } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_stops_set(stops);
				}
			}
			GraphOperationMessage::GradientPositionsSet { layer, positions } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_positions_set(positions);
				}
			}
			GraphOperationMessage::GradientMidpointsSet { layer, midpoints } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_midpoints_set(midpoints);
				}
			}
			GraphOperationMessage::GradientTransformSet { layer, transform } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_transform_set(transform);
				}
			}
			GraphOperationMessage::GradientFormSet { layer, gradient_form } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_form_set(gradient_form);
				}
			}
			GraphOperationMessage::GradientSpreadSet { layer, gradient_spread } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_spread_set(gradient_spread);
				}
			}
			GraphOperationMessage::GradientSpaceSet { layer, gradient_space } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_space_set(gradient_space);
				}
			}
			GraphOperationMessage::GradientCyclicSet { layer, gradient_cyclic } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_cyclic_set(gradient_cyclic);
				}
			}
			GraphOperationMessage::GradientHueDirectionSet { layer, gradient_hue_direction } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_hue_direction_set(gradient_hue_direction);
				}
			}
			GraphOperationMessage::GradientInterpolationSet { layer, gradient_interpolation } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.gradient_interpolation_set(gradient_interpolation);
				}
			}
			GraphOperationMessage::OpacitySet { layer, opacity } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.opacity_set(opacity);
				}
			}
			GraphOperationMessage::BlendModeSet { layer, blend_mode } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.blend_mode_set(blend_mode);
				}
			}
			GraphOperationMessage::ClipModeToggle { layer } => {
				let clip = !get_clip_mode(layer, network_interface).unwrap_or(false);
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.clip_mode_set(clip);
				}
			}
			GraphOperationMessage::ClipModeSet { layer, clip } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.clip_mode_set(clip);
				}
			}
			GraphOperationMessage::StrokeSet { layer, color, stroke } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.stroke_set(color, stroke);
				}
			}
			GraphOperationMessage::StrokeOrderSet { layer, paint_order } => {
				let stroke_reference = DefinitionIdentifier::ProtoNode(graphene_std::vector::stroke::IDENTIFIER);
				let Some(stroke_node_id) = ModifyInputsContext::locate_node_in_layer_chain(&stroke_reference, layer, network_interface) else {
					return;
				};
				if set_stroke_paint_order(network_interface, &[], stroke_node_id, paint_order) {
					responses.add(InspectorMessage::Refresh);
					responses.add(NodeGraphMessage::RunDocumentGraph);
					responses.add(NodeGraphMessage::SendGraph);
				}
			}
			GraphOperationMessage::TransformChange {
				layer,
				transform,
				transform_in,
				skip_rerender,
			} => {
				let parent_transform = network_interface.document_metadata().downstream_transform_to_viewport(layer);
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.transform_change_with_parent(transform, transform_in, parent_transform, skip_rerender);
				}
			}
			GraphOperationMessage::TransformSet {
				layer,
				transform,
				transform_in,
				skip_rerender,
			} => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.transform_set(transform, transform_in, skip_rerender);
				}
			}
			GraphOperationMessage::SettlePlacedLayer { layer } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.settle_placed_layer();
				}
			}
			GraphOperationMessage::ForgetPlacedLayer { layer } => network_interface.forget_placed_layer(layer),
			GraphOperationMessage::Vector { layer, modification_type } => {
				if layer == LayerNodeIdentifier::ROOT_PARENT {
					log::error!("Cannot run Vector on ROOT_PARENT");
					return;
				}
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.vector_modify(&[modification_type]);
				}
			}
			GraphOperationMessage::VectorEdits { layer, modification_types } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.vector_modify(&modification_types);
				}
			}
			GraphOperationMessage::NewBrushGroupLayer {
				id,
				strokes_node_id,
				parent,
				insert_index,
				color,
				diameter,
				hardness,
				flow,
			} => {
				let layer = ModifyInputsContext::new(network_interface, responses).create_layer(id);
				insert_brush_strokes_chain(network_interface, layer, strokes_node_id, color, diameter, hardness, flow);

				responses.add(NodeGraphMessage::MoveLayerToStack { layer, parent, insert_index });
				responses.add(GraphOperationMessage::SetUpstreamToChain { layer });
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			GraphOperationMessage::NewBrushStrokesNode {
				layer,
				strokes_node_id,
				color,
				diameter,
				hardness,
				flow,
			} => {
				insert_brush_strokes_chain(network_interface, layer, strokes_node_id, color, diameter, hardness, flow);

				responses.add(GraphOperationMessage::SetUpstreamToChain { layer });
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			GraphOperationMessage::SetUpstreamToChain { layer } => {
				let Some(OutputConnector::Node { node_id: first_chain_node, .. }) = network_interface.upstream_output_connector(&InputConnector::layer_secondary_input(layer.to_node()), &[]) else {
					return;
				};

				network_interface.force_set_upstream_to_chain(&first_chain_node, &[]);
			}
			GraphOperationMessage::NewArtboard {
				id,
				location,
				dimensions,
				background,
				clip,
			} => {
				let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);

				let artboard_layer = modify_inputs.create_artboard(id, location, dimensions, background, clip);
				network_interface.move_layer_to_stack(artboard_layer, LayerNodeIdentifier::ROOT_PARENT, 0, &[]);

				// If there is a non artboard feeding into the primary input of the artboard, move it to the secondary input
				let Some(artboard) = network_interface.document_network().nodes.get(&id) else {
					log::error!("Artboard not created");
					return;
				};
				let document_metadata = network_interface.document_metadata();

				let primary_input = artboard.inputs.first().expect("Artboard should have a primary input").clone();
				if let NodeInput::Node { node_id, .. } = &primary_input {
					if network_interface.is_artboard(node_id, &[]) {
						// Nothing to do here: we have a stack full of artboards!
					} else if network_interface.is_layer(node_id, &[]) {
						// We have a stack of non-layer artboards.
						for (insert_index, layer) in LayerNodeIdentifier::ROOT_PARENT.children(document_metadata).filter(|&layer| layer != artboard_layer).enumerate() {
							// Parent the layer to our new artboard (retaining ordering)
							responses.add(NodeGraphMessage::MoveLayerToStack {
								layer,
								parent: artboard_layer,
								insert_index,
							});
							// Apply a translation to prevent the content from shifting
							responses.add(GraphOperationMessage::TransformChange {
								layer,
								transform: DAffine2::from_translation(-location),
								transform_in: TransformIn::Local,
								skip_rerender: true,
							});
						}

						// Set the bottom input of the artboard back to artboard
						let bottom_input = NodeInput::type_default(list!(Artboard), true);
						network_interface.set_input(&InputConnector::primary_input(artboard_layer.to_node()), bottom_input, &[]);
					} else {
						// We have some non layers (e.g. just a rectangle node). We disconnect the bottom input and connect it to the left input.
						network_interface.disconnect_input(&InputConnector::primary_input(artboard_layer.to_node()), &[]);
						network_interface.set_input(&InputConnector::layer_secondary_input(artboard_layer.to_node()), primary_input, &[]);

						// Set the bottom input of the artboard back to artboard
						let bottom_input = NodeInput::type_default(list!(Artboard), true);
						network_interface.set_input(&InputConnector::primary_input(artboard_layer.to_node()), bottom_input, &[]);
					}
				}
				responses.add_front(NodeGraphMessage::SelectedNodesSet { nodes: vec![id] });
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			GraphOperationMessage::NewBitmapLayer { id, data, parent, insert_index } => {
				let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);
				let layer = modify_inputs.create_layer(id);
				modify_inputs.insert_image_data(data, layer);
				network_interface.move_layer_to_stack(layer, parent, insert_index, &[]);
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			GraphOperationMessage::NewInterpolationLayer {
				id,
				control_path_id,
				parent,
				insert_index,
				blend_count,
			} => {
				let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);
				let layer = modify_inputs.create_layer(id);

				// Insert the main chain node (Blend or Morph) depending on whether a blend count is provided, referencing
				// its control path input by the Blend template's named position or the Morph proto node's parameter symbol
				let (path_input_connector, layer_alias, path_alias) = if let Some(count) = blend_count {
					let blend_node_id = modify_inputs.insert_blend_data(layer, count as i64);
					(InputConnector::node_at_index(blend_node_id, BLEND_PATH_INPUT_INDEX), "Blend", "Blend Path")
				} else {
					let morph_node_id = modify_inputs.insert_morph_data(layer);
					(InputConnector::node(morph_node_id, graphene_std::vector::morph::PathInput), "Morph", "Morph Path")
				};

				// Create the control path layer (Path → Smooth Anchors → Origins to Polyline)
				let control_path_layer = modify_inputs.create_layer(control_path_id);
				let path_node_id = modify_inputs.insert_control_path_data(control_path_layer);

				network_interface.move_layer_to_stack(control_path_layer, parent, insert_index, &[]);
				network_interface.move_layer_to_stack(layer, parent, insert_index + 1, &[]);

				// Connect the Path node's output to the chain node's control path input.
				// Done after move_layer_to_stack so chain nodes have correct positions when converted to absolute.
				network_interface.set_input(&path_input_connector, NodeInput::node(path_node_id, 0), &[]);

				responses.add(NodeGraphMessage::SetDisplayNameImpl {
					node_id: id,
					network_path: Vec::new(),
					alias: layer_alias.to_string(),
				});
				responses.add(NodeGraphMessage::SetDisplayNameImpl {
					node_id: control_path_id,
					network_path: Vec::new(),
					alias: path_alias.to_string(),
				});
			}
			GraphOperationMessage::ConnectInterpolationControlPathToChildren {
				interpolation_layer_id,
				control_path_id,
			} => {
				// Find the chain node (Blend or Morph, first in chain of the layer)
				let Some(OutputConnector::Node { node_id: chain_node, .. }) = network_interface.upstream_output_connector(&InputConnector::layer_secondary_input(interpolation_layer_id), &[]) else {
					log::error!("Could not find chain node for layer {interpolation_layer_id}");
					return;
				};

				// Get what feeds into the chain node's primary input (the children stack)
				let Some(OutputConnector::Node { node_id: children_id, output_index }) = network_interface.upstream_output_connector(&InputConnector::primary_input(chain_node), &[]) else {
					log::error!("Could not find children stack feeding chain node {chain_node}");
					return;
				};

				// Find the deepest node in the control path layer's chain (Origins to Polyline)
				let mut deepest_chain_node = None;
				let mut current_connector = InputConnector::layer_secondary_input(control_path_id);
				while let Some(OutputConnector::Node { node_id, .. }) = network_interface.upstream_output_connector(&current_connector, &[]) {
					deepest_chain_node = Some(node_id);
					current_connector = InputConnector::primary_input(node_id);
				}

				// Connect children to the deepest chain node's input 0 (or the layer's input 1 if no chain)
				let target_connector = match deepest_chain_node {
					Some(node_id) => InputConnector::primary_input(node_id),
					None => InputConnector::layer_secondary_input(control_path_id),
				};
				network_interface.set_input(&target_connector, NodeInput::node(children_id, output_index), &[]);

				// Shift the child stack (topmost child only, the rest follow) down 3 and left 10
				network_interface.shift_node(&children_id, IVec2::new(-10, 3), &[]);
			}
			GraphOperationMessage::NewBooleanOperationLayer { id, operation, parent, insert_index } => {
				let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);
				let layer = modify_inputs.create_layer(id);
				modify_inputs.insert_boolean_data(operation, layer);
				network_interface.move_layer_to_stack(layer, parent, insert_index, &[]);
				responses.add(NodeGraphMessage::SetDisplayNameImpl {
					node_id: id,
					network_path: Vec::new(),
					alias: "Boolean Operation".to_string(),
				});
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			GraphOperationMessage::NewCustomLayer { id, nodes, parent, insert_index } => {
				let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);
				let layer = modify_inputs.create_layer(id);

				if !nodes.is_empty() {
					// Add the nodes to the network
					let new_ids: HashMap<_, _> = nodes.iter().map(|(id, _)| (*id, NodeId::new())).collect();
					// Since all the new nodes are already connected, just connect the input of the layer to first new node
					let first_new_node_id = new_ids[&NodeId(0)];
					responses.add(NodeGraphMessage::AddNodes { nodes, new_ids });

					responses.add(NodeGraphMessage::SetInput {
						input_connector: InputConnector::layer_secondary_input(layer.to_node()),
						input: NodeInput::node(first_new_node_id, 0),
					});
				}
				// Move the layer and all nodes to the correct position in the network
				responses.add(NodeGraphMessage::MoveLayerToStack { layer, parent, insert_index });
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			GraphOperationMessage::NewColorFillLayer { node_id, color, parent, insert_index } => {
				let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);
				let layer = modify_inputs.create_layer(node_id);
				modify_inputs.insert_color_value(color, layer, InputConnector::layer_secondary_input(layer.to_node()));
				network_interface.move_layer_to_stack(layer, parent, insert_index, &[]);
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			GraphOperationMessage::NewTextLayer {
				id,
				text,
				font,
				typesetting,
				parent,
				insert_index,
			} => {
				let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);
				let layer = modify_inputs.create_layer(id);
				modify_inputs.insert_text(text, font, typesetting, layer);
				network_interface.move_layer_to_stack(layer, parent, insert_index, &[]);
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			GraphOperationMessage::ResizeArtboard { layer, location, dimensions } => {
				if let Some(mut modify_inputs) = ModifyInputsContext::new_with_layer(layer, network_interface, responses) {
					modify_inputs.resize_artboard(location, dimensions);
				}
			}
			GraphOperationMessage::RemoveArtboards => {
				if network_interface.all_artboards().is_empty() {
					return;
				}

				// Each artboard becomes one plain layer in its place, so the root stack keeps this many layers
				let root_layer_count = LayerNodeIdentifier::ROOT_PARENT.children(network_interface.document_metadata()).count();

				responses.add(DocumentMessage::AddTransaction);
				responses.add(NodeGraphMessage::DeleteNodes {
					node_ids: network_interface.all_artboards().iter().map(|layer_node| layer_node.to_node()).collect(),
					delete_children: false,
				});

				let mut artboard_data: HashMap<NodeId, ArtboardInfo> = HashMap::new();

				// Go through all artboards and create merge nodes
				for artboard in network_interface.all_artboards() {
					let node_id = NodeId::new();
					let Some(document_node) = network_interface.document_network().nodes.get(&artboard.to_node()) else {
						log::error!("Artboard not created");
						responses.add(DocumentMessage::AbortTransaction);
						return;
					};

					artboard_data.insert(
						artboard.to_node(),
						ArtboardInfo {
							input_node: NodeInput::node(document_node.inputs[1].as_node().unwrap_or_default(), 0),
							output_nodes: network_interface
								.outward_wires(&[])
								.and_then(|outward_wires| outward_wires.get(&OutputConnector::primary_output(artboard.to_node())))
								.cloned()
								.unwrap_or_default(),
							merge_node: node_id,
						},
					);

					let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);
					modify_inputs.create_layer(node_id);

					responses.add(NodeGraphMessage::SetDisplayName {
						node_id,
						network_path: Vec::new(),
						alias: network_interface.display_name(&artboard.to_node(), &[]),
						skip_adding_history_step: true,
					});

					// Shift node positions in the graph
					let (x, y) = network_interface.position(&artboard.to_node(), &[]).unwrap_or_default().into();
					responses.add(NodeGraphMessage::ShiftNodePosition { node_id, x, y });
				}

				// Go through all artboards and connect them to the merge nodes
				for artboard in &artboard_data {
					// Modify downstream connections
					responses.add(NodeGraphMessage::SetInput {
						input_connector: InputConnector::layer_secondary_input(artboard.1.merge_node),
						input: NodeInput::node(artboard.1.input_node.as_node().unwrap_or_default(), 0),
					});

					// Modify upstream connections
					for outward_wire in &artboard.1.output_nodes {
						let input = NodeInput::node(artboard_data[artboard.0].merge_node, 0);
						let input_connector = match artboard_data.get(&outward_wire.node_id().unwrap_or_default()) {
							Some(artboard_info) => InputConnector::node_at_index(artboard_info.merge_node, outward_wire.input_index()),
							_ => *outward_wire,
						};
						responses.add(NodeGraphMessage::SetInput { input_connector, input });
					}

					// Apply a transformation to the newly created layers to match the original artboard position
					let offset = network_interface
						.document_metadata()
						.bounding_box_document(LayerNodeIdentifier::new_unchecked(*artboard.0))
						.map(|p| p[0])
						.unwrap_or_default();
					responses.add(GraphOperationMessage::TransformChange {
						layer: LayerNodeIdentifier::new_unchecked(artboard.1.merge_node),
						transform: DAffine2::from_translation(offset),
						transform_in: TransformIn::Local,
						skip_rerender: false,
					});
				}

				// Like a new infinite canvas document, the artwork sits on a white background instead of transparency
				new_background_layer(root_layer_count, responses);

				responses.add(NodeGraphMessage::RunDocumentGraph);
				responses.add(NodeGraphMessage::SelectedNodesUpdated);
				responses.add(NodeGraphMessage::SendGraph);
			}
			GraphOperationMessage::NewSvg {
				id,
				svg,
				name,
				transform,
				parent,
				insert_index,
				center,
			} => {
				let tree = match parse_imported_svg(&svg) {
					Ok(t) => t,
					Err(e) => {
						responses.add(DialogMessage::DisplayDialogError {
							title: "SVG parsing failed".to_string(),
							description: e.to_string(),
						});
						return;
					}
				};
				let mut modify_inputs = ModifyInputsContext::new(network_interface, responses);

				// The placement transform positions the root group in document space.
				// When centering (paste at cursor/viewport), shift so the SVG is centered at the transform origin.
				// When not centering (file-open flow), content stays at viewport coordinates (usvg's viewBox mapping
				// already places it in [0, width] × [0, height]); the artboard's X/Y handles the viewBox origin offset.
				let mut placement_transform = if center {
					// Center on the actual rendered content bounds rather than the viewbox size.
					// An SVG may have a viewbox larger than its content, so using viewport_size/2 would place the cursor
					// in that empty region instead of on the content.
					let bounds = tree.root().abs_bounding_box();
					let visual_center = bounds.map_or(DVec2::ZERO, |bounds| {
						DVec2::new((bounds.left() + bounds.right()) as f64 / 2., (bounds.top() + bounds.bottom()) as f64 / 2.)
					});
					transform * DAffine2::from_translation(-visual_center)
				} else {
					transform
				};
				placement_transform.translation = placement_transform.translation.round();

				let gradient_info = SvgGradientInfo {
					graphite_gradients: extract_graphite_gradient_stops(&svg),
					spaces: extract_gradient_spaces(&svg),
				};

				// Pass identity so each leaf layer receives only its SVG-native transform from `abs_transform`.
				// The placement offset is then applied once to the root group layer below.
				import_usvg_node(&mut modify_inputs, &usvg::Node::Group(Box::new(tree.root().clone())), id, parent, insert_index, &gradient_info);

				// After import, `layer_node` is set to the root group. Apply the placement transform to it
				// (skipped automatically when identity, so file-open with content at origin creates no Transform node).
				modify_inputs.transform_set(placement_transform, TransformIn::Local, false);

				if let Some(name) = name {
					network_interface.set_display_name(&id, name, &[]);
				}
			}
		}
	}

	fn actions(&self) -> ActionList {
		actions!(GraphOperationMessage;)
	}
}

#[derive(Debug, Clone)]
struct ArtboardInfo {
	input_node: NodeInput,
	output_nodes: Vec<InputConnector>,
	merge_node: NodeId,
}

/// Parses an SVG to import, where the bundled fallback font stands in for every font family.
/// usvg drops any `<text>` it has no font to lay out with, and it has none by default.
pub fn parse_imported_svg(svg: &str) -> Result<usvg::Tree, usvg::Error> {
	let fonts = usvg::FontdbResolver::new(|| {
		let mut font_database = usvg::fontdb::Database::new();
		font_database.load_font_data(FALLBACK_FONT_RESOURCE.to_vec());

		// usvg falls back to the serif family when none of a text's families match
		let fallback_family = font_database.faces().next().and_then(|face| face.families.first().cloned());
		if let Some((family, _)) = fallback_family {
			font_database.set_serif_family(family);
		}

		font_database
	});

	let resolvers = usvg::Resolvers {
		font: &fonts,
		// Files the SVG only links to are left out, since their contents would end up inside the document
		image_href: usvg::ImageHrefResolver {
			resolve_string: Box::new(|_, _, _| None),
			..Default::default()
		},
	};
	usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers)
}

fn usvg_color(c: usvg::Color, a: f32) -> Color {
	// `usvg::Color` channels are u8 sRGB display values (gamma-encoded); lift to linear-light for the internal `Color`
	Color::from_gamma_srgb_channels(c.red as f32 / 255., c.green as f32 / 255., c.blue as f32 / 255., a)
}

fn usvg_transform(c: usvg::Transform) -> DAffine2 {
	DAffine2::from_cols_array(&[c.sx as f64, c.ky as f64, c.kx as f64, c.sy as f64, c.tx as f64, c.ty as f64])
}

const GRAPHITE_NAMESPACE: &str = "https://graphite.art";

/// Gradient information pre-parsed from the raw SVG XML, carrying what usvg's simplified tree drops.
struct SvgGradientInfo {
	/// Real stops and recorded settings, keyed by gradient element `id`, for gradients Graphite exported with midpoint curve data.
	graphite_gradients: HashMap<String, GraphiteGradient>,
	/// Gradient spaces, keyed by gradient element `id`, resolved from the `color-interpolation` property.
	spaces: HashMap<String, GradientSpace>,
}

/// Pre-parses the raw SVG XML to resolve each gradient's inherited `color-interpolation` property, which usvg's
/// tree does not carry. Only `linearRGB` selects the linear space; `auto` and `sRGB` (browsers treat the
/// user-agent-defined `auto` as `sRGB`) mean gamma, as does any unrecognized value.
fn extract_gradient_spaces(svg: &str) -> HashMap<String, GradientSpace> {
	let mut result = HashMap::new();

	// Quick check: gradients in an SVG that never mentions `color-interpolation` all take the sRGB default
	if !svg.contains("color-interpolation") {
		return result;
	}

	let doc = match usvg::roxmltree::Document::parse(svg) {
		Ok(doc) => doc,
		Err(_) => return result,
	};

	// The document's `<style>` blocks apply to every element, so parse them once up front
	let mut stylesheet = simplecss::StyleSheet::new();
	for style_element in doc.descendants().filter(|node| node.tag_name().name() == "style") {
		if !matches!(style_element.attribute("type"), None | Some("") | Some("text/css")) {
			continue;
		}
		for text in style_element.children().filter(|child| child.is_text()).filter_map(|child| child.text()) {
			stylesheet.parse_more(text);
		}
	}

	for node in doc.descendants() {
		match node.tag_name().name() {
			"linearGradient" | "radialGradient" => {}
			_ => continue,
		}

		if let Some(gradient_id) = node.attribute("id")
			&& let Some(gradient_space) = resolve_color_interpolation(node, &stylesheet)
		{
			result.insert(gradient_id.to_string(), gradient_space);
		}
	}

	result
}

/// The `color-interpolation` in effect for an element: the nearest self-or-ancestor declaration, taking each
/// element's own winning declaration per [`declared_color_interpolation`]'s cascade order.
fn resolve_color_interpolation(element: usvg::roxmltree::Node, stylesheet: &simplecss::StyleSheet) -> Option<GradientSpace> {
	let mut next = Some(element);

	while let Some(element) = next {
		match declared_color_interpolation(element, stylesheet) {
			Some("linearRGB") => return Some(GradientSpace::RgbLinear),
			// `inherit` defers to the ancestors like an undeclared element
			Some("inherit") | None => {}
			Some(_) => return Some(GradientSpace::RgbGamma),
		}

		next = element.parent_element();
	}

	None
}

/// The winning `color-interpolation` declaration on a single element per the CSS cascade: `!important` declarations
/// beat normal ones, the inline `style` beats the `<style>` rules (already specificity-sorted, so their last match
/// wins), and the presentation attribute yields to them all. Later declarations win priority ties.
fn declared_color_interpolation<'a>(element: usvg::roxmltree::Node<'a, '_>, stylesheet: &simplecss::StyleSheet<'a>) -> Option<&'a str> {
	let mut winner: Option<(u8, &'a str)> = None;
	let mut consider = |priority: u8, value: &'a str| {
		if winner.is_none_or(|(existing, _)| priority >= existing) {
			winner = Some((priority, value));
		}
	};

	if let Some(value) = element.attribute("color-interpolation") {
		consider(0, value.trim());
	}

	for rule in stylesheet.rules.iter().filter(|rule| rule.selector.matches(&CssElement(element))) {
		for declaration in rule.declarations.iter().filter(|declaration| declaration.name == "color-interpolation") {
			consider(if declaration.important { 3 } else { 1 }, declaration.value);
		}
	}

	if let Some(style) = element.attribute("style") {
		for declaration in simplecss::DeclarationTokenizer::from(style).filter(|declaration| declaration.name == "color-interpolation") {
			consider(if declaration.important { 4 } else { 2 }, declaration.value);
		}
	}

	winner.map(|(_, value)| value)
}

/// Adapts a roxmltree element to simplecss's selector-matching interface.
struct CssElement<'a, 'input>(usvg::roxmltree::Node<'a, 'input>);

impl simplecss::Element for CssElement<'_, '_> {
	fn parent_element(&self) -> Option<Self> {
		self.0.parent_element().map(CssElement)
	}

	fn prev_sibling_element(&self) -> Option<Self> {
		self.0.prev_sibling_element().map(CssElement)
	}

	fn has_local_name(&self, local_name: &str) -> bool {
		self.0.tag_name().name() == local_name
	}

	fn attribute_matches(&self, local_name: &str, operator: simplecss::AttributeOperator) -> bool {
		self.0.attribute(local_name).is_some_and(|value| operator.matches(value))
	}

	fn pseudo_class_matches(&self, class: simplecss::PseudoClass) -> bool {
		matches!(class, simplecss::PseudoClass::FirstChild) && self.0.prev_sibling_element().is_none()
	}
}

/// A gradient Graphite exported, recovered from its real stops and the settings it recorded in `graphite:` attributes.
struct GraphiteGradient {
	gradient: Gradient,
	/// Absent in files exported before the settings were recorded.
	space: Option<GradientSpace>,
	interpolation: GradientInterpolation,
	hue_direction: GradientHueDirection,
	cyclic: bool,
	/// Only `Clear` is recorded, as `spreadMethod` carries the other spreads.
	clear_spread: bool,
}

/// Pre-parses the raw SVG XML to extract gradient stops that have `graphite:midpoint` attributes.
/// Graphite exports gradients with midpoint curve data by writing interpolated approximation stops
/// alongside the real stops. Real stops are tagged with `graphite:midpoint` attributes.
/// Returns a map from gradient element `id` to the gradient of only the real stops, with its recorded settings.
fn extract_graphite_gradient_stops(svg: &str) -> HashMap<String, GraphiteGradient> {
	let mut result = HashMap::new();

	// Quick check: if the SVG doesn't reference `graphite:midpoint` at all, skip parsing
	if !svg.contains("graphite:midpoint") {
		return result;
	}

	let doc = match usvg::roxmltree::Document::parse(svg) {
		Ok(doc) => doc,
		Err(_) => return result,
	};

	for node in doc.descendants() {
		match node.tag_name().name() {
			"linearGradient" | "radialGradient" => {}
			_ => continue,
		}

		let gradient_id = match node.attribute("id") {
			Some(id) => id.to_string(),
			None => continue,
		};

		let mut real_stops = Vec::new();
		let mut has_any_midpoint = false;

		for child in node.children() {
			if child.tag_name().name() != "stop" {
				continue;
			}

			let midpoint = child.attribute((GRAPHITE_NAMESPACE, "midpoint")).and_then(|v| v.parse::<f64>().ok());

			if let Some(midpoint) = midpoint {
				has_any_midpoint = true;

				let offset = child.attribute("offset").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
				let opacity = child.attribute("stop-opacity").and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.);
				let color = child.attribute("stop-color").and_then(|hex| parse_hex_stop_color(hex, opacity)).unwrap_or(Color::BLACK);

				real_stops.push(GradientStop { position: offset, midpoint, color });
			}
		}

		if has_any_midpoint && !real_stops.is_empty() {
			let setting = |name: &str| node.attribute((GRAPHITE_NAMESPACE, name));
			let graphite_gradient = GraphiteGradient {
				gradient: Gradient::new(real_stops),
				space: setting("space").and_then(choice_from_name),
				interpolation: setting("interpolation").and_then(choice_from_name).unwrap_or_default(),
				hue_direction: setting("hue-direction").and_then(choice_from_name).unwrap_or_default(),
				cyclic: setting("cyclic") == Some("true"),
				clear_spread: setting("spread") == Some("Clear"),
			};
			result.insert(gradient_id, graphite_gradient);
		}
	}

	result
}

fn parse_hex_stop_color(hex: &str, opacity: f32) -> Option<Color> {
	let hex = hex.strip_prefix('#')?;
	if hex.len() != 6 {
		return None;
	}
	let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.;
	let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.;
	let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.;
	Some(Color::from_gamma_srgb_channels(r, g, b, opacity))
}

/// Import a usvg node as the root of an SVG import operation.
///
/// The root layer uses the full `move_layer_to_stack` (with push/collision logic) to correctly
/// interact with any existing layers in the parent stack. All descendant layers use a lightweight
/// O(n) import path that skips collision detection and instead calculates positions directly from
/// the known tree structure.
fn import_usvg_node(modify_inputs: &mut ModifyInputsContext, node: &usvg::Node, id: NodeId, parent: LayerNodeIdentifier, insert_index: usize, gradient_info: &SvgGradientInfo) {
	let layer = modify_inputs.create_layer(id);

	modify_inputs.network_interface.move_layer_to_stack(layer, parent, insert_index, &[]);
	modify_inputs.layer_node = Some(layer);
	if let Some(upstream_layer) = layer.next_sibling(modify_inputs.network_interface.document_metadata()) {
		modify_inputs.network_interface.shift_node(&upstream_layer.to_node(), IVec2::new(0, STACK_VERTICAL_GAP), &[]);
	}

	match node {
		usvg::Node::Group(group) => {
			// Collect child extents for O(n) position calculation
			let mut child_extents_svg_order: Vec<u32> = Vec::new();
			let mut group_extents_map: HashMap<LayerNodeIdentifier, Vec<u32>> = HashMap::new();

			// Enable import mode: skips expensive is_acyclic checks and per-node cache invalidation
			// during wiring since we're building a known tree structure where cycles are impossible
			modify_inputs.import = true;

			for child in group.children() {
				if let Some(extent) = import_usvg_node_inner(modify_inputs, child, NodeId::new(), layer, 0, gradient_info, &mut group_extents_map) {
					child_extents_svg_order.push(extent);
				}
			}

			modify_inputs.import = false;
			modify_inputs.layer_node = Some(layer);
			apply_usvg_group_compositing(modify_inputs, group);

			// Rebuild the layer tree once now that all wiring is complete
			modify_inputs.network_interface.load_structure();

			// Set positions for all imported descendants in a single O(n) pass
			set_import_child_positions(modify_inputs.network_interface, layer, &child_extents_svg_order, &group_extents_map);

			// The layers below the imported group make room for its content, which it was inserted without
			modify_inputs.network_interface.make_room_below(&[layer.to_node()], &[]);
		}
		usvg::Node::Path(path) => {
			import_usvg_path(modify_inputs, node, path, layer, gradient_info);
		}
		usvg::Node::Image(image) => {
			import_usvg_image(modify_inputs, image, layer);
		}
		usvg::Node::Text(text) => {
			import_usvg_text(modify_inputs, node, text, layer, gradient_info);
		}
	}
}

/// Recursively import a usvg node as a descendant of the root import layer.
/// Uses lightweight wiring (no push/collision) and returns the subtree extent for position calculation, or `None` when the node makes no layer.
///
/// The subtree extent represents the additional vertical grid units that this node's descendants
/// occupy below the node's position. This is used to calculate correct y_offsets between siblings.
fn import_usvg_node_inner(
	modify_inputs: &mut ModifyInputsContext,
	node: &usvg::Node,
	id: NodeId,
	parent: LayerNodeIdentifier,
	insert_index: usize,
	gradient_info: &SvgGradientInfo,
	group_extents_map: &mut HashMap<LayerNodeIdentifier, Vec<u32>>,
) -> Option<u32> {
	if !usvg_node_makes_layer(node) {
		warn!("Hidden text or an image that is hidden or holds an SVG of its own was left out of the import");
		return None;
	}

	let layer = modify_inputs.create_layer(id);
	modify_inputs.network_interface.move_layer_to_stack_for_import(layer, parent, insert_index, &[]);
	modify_inputs.layer_node = Some(layer);

	match node {
		usvg::Node::Group(group) => {
			let mut child_extents: Vec<u32> = Vec::new();
			for child in group.children() {
				if let Some(extent) = import_usvg_node_inner(modify_inputs, child, NodeId::new(), layer, 0, gradient_info, group_extents_map) {
					child_extents.push(extent);
				}
			}
			modify_inputs.layer_node = Some(layer);
			apply_usvg_group_compositing(modify_inputs, group);

			let n = child_extents.len();
			let total_extent = if n == 0 {
				0
			} else {
				(2 * STACK_VERTICAL_GAP as u32) * n as u32 - STACK_VERTICAL_GAP as u32 + child_extents.iter().sum::<u32>()
			};
			group_extents_map.insert(layer, child_extents);
			Some(total_extent)
		}
		usvg::Node::Path(path) => {
			import_usvg_path(modify_inputs, node, path, layer, gradient_info);
			Some(0)
		}
		usvg::Node::Image(image) => {
			import_usvg_image(modify_inputs, image, layer);
			Some(0)
		}
		usvg::Node::Text(text) => {
			import_usvg_text(modify_inputs, node, text, layer, gradient_info);
			Some(0)
		}
	}
}

/// Whether importing a node gives it a layer, which hidden text and an image that's hidden or holds an SVG don't get, nor a group of nothing else (as usvg wraps each image in one).
/// O(1) for most groups, as the search ends at the first child that gets a layer.
fn usvg_node_makes_layer(node: &usvg::Node) -> bool {
	match node {
		usvg::Node::Group(group) => group.children().iter().any(usvg_node_makes_layer),
		usvg::Node::Image(image) => image.is_visible() && usvg_raster_image_data(image).is_some(),
		usvg::Node::Text(text) => text.chunks().iter().flat_map(|chunk| chunk.spans()).any(|span| span.is_visible()),
		usvg::Node::Path(_) => true,
	}
}

/// The encoded file of an image in a raster format, or `None` for an image holding an SVG.
fn usvg_raster_image_data(image: &usvg::Image) -> Option<&Arc<Vec<u8>>> {
	match image.kind() {
		usvg::ImageKind::JPEG(data) | usvg::ImageKind::PNG(data) | usvg::ImageKind::GIF(data) | usvg::ImageKind::WEBP(data) => Some(data),
		usvg::ImageKind::SVG(_) => None,
	}
}

/// Helper to make a layer show a raster image, sized and placed as the SVG draws it.
fn import_usvg_image(modify_inputs: &mut ModifyInputsContext, image: &usvg::Image, layer: LayerNodeIdentifier) {
	let Some(data) = usvg_raster_image_data(image) else { return };
	modify_inputs.insert_image_data(data.as_slice().into(), layer);

	// An image layer draws its image across the unit square, which its transform stretches to the image's size
	let size = DVec2::new(image.size().width() as f64, image.size().height() as f64);
	let pixels = PixelGrid::encoded_size(data).map_or(size, |(width, height)| DVec2::new(width as f64, height as f64));
	let transform = usvg_transform(image.abs_transform()) * PixelGrid::upright_placement(size, pixels);
	if let Some(transform_node_id) = modify_inputs.existing_proto_node_id(graphene_std::transform_nodes::transform::IDENTIFIER, false) {
		transform_utils::update_transform(modify_inputs.network_interface, &transform_node_id, transform);
	}
}

/// Gives a group's layer the group's opacity and blend mode, which usvg moves from each element onto a group wrapping it.
fn apply_usvg_group_compositing(modify_inputs: &mut ModifyInputsContext, group: &usvg::Group) {
	let opacity = group.opacity().get() as f64;
	if opacity < 1. {
		modify_inputs.opacity_set(opacity);
	}

	let blend_mode = match group.blend_mode() {
		usvg::BlendMode::Normal => BlendMode::Normal,
		usvg::BlendMode::Multiply => BlendMode::Multiply,
		usvg::BlendMode::Screen => BlendMode::Screen,
		usvg::BlendMode::Overlay => BlendMode::Overlay,
		usvg::BlendMode::Darken => BlendMode::Darken,
		usvg::BlendMode::Lighten => BlendMode::Lighten,
		usvg::BlendMode::ColorDodge => BlendMode::ColorDodge,
		usvg::BlendMode::ColorBurn => BlendMode::ColorBurn,
		usvg::BlendMode::HardLight => BlendMode::HardLight,
		usvg::BlendMode::SoftLight => BlendMode::SoftLight,
		usvg::BlendMode::Difference => BlendMode::Difference,
		usvg::BlendMode::Exclusion => BlendMode::Exclusion,
		usvg::BlendMode::Hue => BlendMode::Hue,
		usvg::BlendMode::Saturation => BlendMode::Saturation,
		usvg::BlendMode::Color => BlendMode::Color,
		usvg::BlendMode::Luminosity => BlendMode::Luminosity,
		// Adds the colors, like Linear Dodge, though it adds their coverage too
		usvg::BlendMode::PlusLighter => BlendMode::LinearDodge,
	};
	if blend_mode != BlendMode::Normal {
		modify_inputs.blend_mode_set(blend_mode);
	}
}

fn insert_brush_strokes_chain(network_interface: &mut NodeNetworkInterface, layer: LayerNodeIdentifier, strokes_node_id: NodeId, color: Color, diameter: f64, hardness: f64, flow: f64) {
	let Some(strokes_node_type) = resolve_proto_node_type(graphene_std::brush::brush_strokes::IDENTIFIER) else {
		log::error!("Brush strokes node does not exist");
		return;
	};
	let strokes_node = strokes_node_type.node_template_input_override([
		Some(NodeInput::value(TaggedValue::Strokes(Vec::new()), false)),
		Some(NodeInput::value(TaggedValue::Color(color), false)),
		Some(NodeInput::value(TaggedValue::Number(diameter), false)),
		Some(NodeInput::value(TaggedValue::Number(hardness), false)),
		Some(NodeInput::value(TaggedValue::Number(flow), false)),
	]);
	network_interface.insert_node(strokes_node_id, strokes_node, &[]);
	network_interface.set_input(&InputConnector::node_at_index(layer.to_node(), 1), NodeInput::node(strokes_node_id, 0), &[]);
}

/// Helper to apply path data (vector geometry, fill, stroke, transform) to a layer.
fn import_usvg_path(modify_inputs: &mut ModifyInputsContext, node: &usvg::Node, path: &usvg::Path, layer: LayerNodeIdentifier, gradient_info: &SvgGradientInfo) {
	let bezpath = convert_usvg_path(path);

	// Skip creating a Transform node entirely when the SVG-native transform is identity.
	let node_transform = usvg_transform(node.abs_transform());
	let has_transform = node_transform != DAffine2::IDENTITY;

	let stroke_below_fill = path.paint_order() == usvg::PaintOrder::StrokeAndFill;
	modify_inputs.insert_vector(bezpath, layer, has_transform, path.fill().is_some(), path.stroke().is_some(), stroke_below_fill);

	if has_transform && let Some(transform_node_id) = modify_inputs.existing_proto_node_id(graphene_std::transform_nodes::transform::IDENTIFIER, false) {
		transform_utils::update_transform(modify_inputs.network_interface, &transform_node_id, node_transform);
	}

	if let Some(fill) = path.fill() {
		apply_usvg_fill(fill, modify_inputs, gradient_info);
	}
	if let Some(stroke) = path.stroke() {
		apply_usvg_stroke(stroke, modify_inputs, node_transform, gradient_info);
	}
}

/// Helper to make a text layer in the default font from text, placed where its first chunk starts and sized and filled like its first span.
fn import_usvg_text(modify_inputs: &mut ModifyInputsContext, node: &usvg::Node, text: &usvg::Text, layer: LayerNodeIdentifier, gradient_info: &SvgGradientInfo) {
	// Hidden parts are left out
	let visible_spans = |chunk: &usvg::TextChunk| chunk.spans().iter().filter(|span| span.is_visible()).cloned().collect::<Vec<_>>();
	let chunks: Vec<_> = text.chunks().iter().map(|chunk| (chunk, visible_spans(chunk))).filter(|(_, spans)| !spans.is_empty()).collect();
	let first_span = chunks.first().and_then(|(_, spans)| spans.first());
	let content = chunks.iter().flat_map(|(chunk, spans)| spans.iter().filter_map(|span| chunk.text().get(span.start()..span.end())));

	let font = Font::new(graphene_std::consts::DEFAULT_FONT_FAMILY.to_string(), graphene_std::consts::DEFAULT_FONT_STYLE.to_string());
	let font_size = first_span.map_or(TypesettingConfig::default().font_size, |span| span.font_size().get() as f64);
	let typesetting = TypesettingConfig { font_size, ..Default::default() };
	modify_inputs.insert_text(content.collect(), font, typesetting, layer);

	// The SVG places the first baseline, which the default font puts about one em below the top of a text layer
	let start = chunks
		.first()
		.map_or(DVec2::ZERO, |(chunk, _)| DVec2::new(chunk.x().unwrap_or_default() as f64, chunk.y().unwrap_or_default() as f64));
	let text_placement = DAffine2::from_translation(start - DVec2::new(0., font_size));
	let transform = usvg_transform(node.abs_transform()) * text_placement;
	if let Some(transform_node_id) = modify_inputs.existing_proto_node_id(graphene_std::transform_nodes::transform::IDENTIFIER, false) {
		transform_utils::update_transform(modify_inputs.network_interface, &transform_node_id, transform);
	}

	let Some(fill) = first_span.and_then(|span| span.fill()) else {
		modify_inputs.fill_color_set(None);
		return;
	};
	apply_usvg_fill(fill, modify_inputs, gradient_info);

	// A gradient is placed in the SVG's space, which the text layer's own space is offset from by its placement
	if !matches!(fill.paint(), usvg::Paint::Color(_))
		&& let Some(fill_node_id) = modify_inputs.existing_proto_node_id(graphene_std::vector_nodes::fill::IDENTIFIER, false)
		&& let Some(&TaggedValue::DAffine2(gradient_transform)) = modify_inputs
			.network_interface
			.document_network()
			.nodes
			.get(&fill_node_id)
			.and_then(|fill_node| fill_node.input(graphene_std::vector::fill::TransformInput))
			.and_then(|input| input.as_value())
	{
		let input_connector = InputConnector::node(fill_node_id, graphene_std::vector::fill::TransformInput);
		let gradient_transform = text_placement.inverse() * gradient_transform;
		modify_inputs.set_input_with_refresh(input_connector, NodeInput::value(TaggedValue::DAffine2(gradient_transform), false), false);
	}
}

/// Set correct positions for all imported layers in a single top-down O(n) pass.
///
/// For each group's child stack:
/// - The top-of-stack child (last SVG child) sits `(-LAYER_INDENT_OFFSET, STACK_VERTICAL_GAP)` from its parent, so it moves with the parent.
/// - All other children get `LayerPosition::stacked(y_offset)` where `y_offset` accounts for the subtree extent of the sibling above them in the stack, ensuring no overlap.
fn set_import_child_positions(network_interface: &mut NodeNetworkInterface, group: LayerNodeIdentifier, child_extents_svg_order: &[u32], group_extents_map: &HashMap<LayerNodeIdentifier, Vec<u32>>) {
	use crate::messages::portfolio::document::utility_types::network_interface::LayerPosition;

	let layer_children: Vec<_> = group.children(network_interface.document_metadata()).collect();
	let n = child_extents_svg_order.len();

	if n == 0 || layer_children.is_empty() {
		return;
	}

	// Children in the layer tree are in stack order (top to bottom), which is the REVERSE of SVG order.
	// SVG order:   [s_0,     s_1,     ..., s_{n-1}] with extents [e_0, e_1, ..., e_{n-1}]
	// Stack order: [s_{n-1}, s_{n-2}, ..., s_0    ] (top to bottom)
	//
	// For stack child at index i:
	//   - SVG index = n - 1 - i
	//   - Previous stack sibling's SVG index = n - i
	//   - y_offset = extent_of_previous_sibling + STACK_VERTICAL_GAP

	for (i, child_layer) in layer_children.iter().enumerate() {
		if i == 0 {
			let below_the_group = IVec2::new(-LAYER_INDENT_OFFSET, STACK_VERTICAL_GAP);
			network_interface.set_layer_position_for_import(&child_layer.to_node(), LayerPosition::Relative(below_the_group), &[]);
		} else {
			let prev_sibling_svg_index = n - i;
			let y_offset = child_extents_svg_order[prev_sibling_svg_index] + STACK_VERTICAL_GAP as u32;
			network_interface.set_layer_position_for_import(&child_layer.to_node(), LayerPosition::stacked(y_offset), &[]);
		}

		// Recurse into group children to set their descendants' positions
		if let Some(grandchild_extents) = group_extents_map.get(child_layer) {
			set_import_child_positions(network_interface, *child_layer, grandchild_extents, group_extents_map);
		}
	}
}

fn apply_usvg_stroke(stroke: &usvg::Stroke, modify_inputs: &mut ModifyInputsContext, transform: DAffine2, gradient_info: &SvgGradientInfo) {
	let color = match stroke.paint() {
		usvg::Paint::Color(color) => Some(usvg_color(*color, stroke.opacity().get())),
		// A gradient replaces this placeholder below, once the Stroke node has its other settings
		usvg::Paint::LinearGradient(_) | usvg::Paint::RadialGradient(_) => None,
		usvg::Paint::Pattern(_) => {
			warn!("SVG patterns are not currently supported");
			Some(usvg_color(usvg::Color::black(), stroke.opacity().get()))
		}
	};

	modify_inputs.stroke_set(
		color,
		Stroke {
			weight: stroke.width().get() as f64,
			dash_lengths: stroke.dasharray().as_ref().map(|lengths| lengths.iter().map(|&length| length as f64).collect()).unwrap_or_default(),
			dash_offset: stroke.dashoffset() as f64,
			cap: match stroke.linecap() {
				usvg::LineCap::Butt => StrokeCap::Butt,
				usvg::LineCap::Round => StrokeCap::Round,
				usvg::LineCap::Square => StrokeCap::Square,
			},
			join: match stroke.linejoin() {
				usvg::LineJoin::Miter => StrokeJoin::Miter,
				usvg::LineJoin::MiterClip => StrokeJoin::Miter,
				usvg::LineJoin::Round => StrokeJoin::Round,
				usvg::LineJoin::Bevel => StrokeJoin::Bevel,
			},
			join_miter_limit: stroke.miterlimit().get() as f64,
			align: StrokeAlign::Center,
			transform,
		},
	);

	if let Some(gradient) = usvg_gradient(stroke.paint(), stroke.opacity().get(), gradient_info) {
		modify_inputs.stroke_gradient_set(gradient.gradient, gradient.form, gradient.settings, gradient.transform);
	}
}

fn convert_gradient_spread(spread_method: usvg::SpreadMethod) -> GradientSpread {
	match spread_method {
		usvg::SpreadMethod::Pad => GradientSpread::Pad,
		usvg::SpreadMethod::Reflect => GradientSpread::Reflect,
		usvg::SpreadMethod::Repeat => GradientSpread::Repeat,
	}
}

/// An SVG gradient paint as Graphite paints it, with the transform placing its unit span in the shape's space.
struct ImportedGradient {
	gradient: Gradient,
	form: GradientForm,
	settings: GradientSettings,
	transform: DAffine2,
}

/// Converts a gradient paint, keeping all of its transform so a stretched or sheared gradient comes in as drawn.
/// Each stop's opacity is multiplied by the fill's or stroke's `opacity`.
fn usvg_gradient(paint: &usvg::Paint, opacity: f32, gradient_info: &SvgGradientInfo) -> Option<ImportedGradient> {
	// The unit span from (0, 0) to (1, 0) maps to the gradient's line, or to its circle's radius, before its own transform
	let (base, form, unit_span): (&usvg::BaseGradient, _, _) = match paint {
		usvg::Paint::LinearGradient(linear) => {
			let start = DVec2::new(linear.x1() as f64, linear.y1() as f64);
			let direction = DVec2::new(linear.x2() as f64, linear.y2() as f64) - start;
			(linear, GradientForm::Linear, DAffine2::from_cols(direction, direction.perp(), start))
		}
		usvg::Paint::RadialGradient(radial) => {
			let center = DVec2::new(radial.cx() as f64, radial.cy() as f64);
			(radial, GradientForm::Radial, DAffine2::from_scale_angle_translation(DVec2::splat(radial.r().get() as f64), 0., center))
		}
		usvg::Paint::Color(_) | usvg::Paint::Pattern(_) => return None,
	};

	let spread = convert_gradient_spread(base.spread_method());
	// SVG interpolates between stops in gamma sRGB unless `color-interpolation` opts into linearRGB, carried explicitly rather than as the linear default
	let svg_space = gradient_info.spaces.get(base.id()).copied().unwrap_or(GradientSpace::RgbGamma);

	let (mut gradient, settings) = match gradient_info.graphite_gradients.get(base.id()) {
		Some(graphite) => (
			graphite.gradient.clone(),
			GradientSettings {
				spread: if graphite.clear_spread { GradientSpread::Clear } else { spread },
				cyclic: graphite.cyclic,
				space: graphite.space.unwrap_or(svg_space),
				hue_direction: graphite.hue_direction,
				interpolation: graphite.interpolation,
			},
		),
		None => {
			let stops = base.stops().iter().map(|stop| GradientStop {
				position: stop.offset().get() as f64,
				midpoint: 0.5,
				color: usvg_color(stop.color(), stop.opacity().get()),
			});
			(
				Gradient::new(stops),
				GradientSettings {
					spread,
					space: svg_space,
					..Default::default()
				},
			)
		}
	};

	for index in 0..gradient.len() {
		if let Some(color) = gradient.color(index) {
			gradient.set_color(index, color.with_alpha(color.a() * opacity));
		}
	}

	Some(ImportedGradient {
		gradient,
		form,
		settings,
		transform: usvg_transform(base.transform()) * unit_span,
	})
}

fn apply_usvg_fill(fill: &usvg::Fill, modify_inputs: &mut ModifyInputsContext, gradient_info: &SvgGradientInfo) {
	match fill.paint() {
		usvg::Paint::Color(color) => modify_inputs.fill_color_set(Some(usvg_color(*color, fill.opacity().get()))),
		usvg::Paint::Pattern(_) => warn!("SVG patterns are not currently supported"),
		paint => {
			if let Some(gradient) = usvg_gradient(paint, fill.opacity().get(), gradient_info) {
				modify_inputs.fill_gradient_set(gradient.gradient, Some(gradient.form), gradient.settings, Some(gradient.transform));
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[tokio::test]
	async fn stroke_order_set_reorders_the_fill_and_stroke_nodes() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_stroke_paint_order;
		use crate::test_utils::test_prelude::*;
		use graphene_std::vector::style::PaintOrder;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;

		let document = editor.active_document();
		let layer = document.metadata().all_layers().next().unwrap();
		let paint_order = get_stroke_paint_order(layer, &document.network_interface);
		assert_eq!(paint_order, PaintOrder::StrokeAbove, "a fresh shape should stroke above its fill");

		editor
			.handle_message(GraphOperationMessage::StrokeOrderSet {
				layer,
				paint_order: PaintOrder::StrokeBelow,
			})
			.await;
		let paint_order = get_stroke_paint_order(layer, &editor.active_document().network_interface);
		assert_eq!(paint_order, PaintOrder::StrokeBelow, "the rewrite should move the stroke downstream of the fill");

		editor
			.handle_message(GraphOperationMessage::StrokeOrderSet {
				layer,
				paint_order: PaintOrder::StrokeAbove,
			})
			.await;
		let paint_order = get_stroke_paint_order(layer, &editor.active_document().network_interface);
		assert_eq!(paint_order, PaintOrder::StrokeAbove, "the rewrite should move the stroke back upstream of the fill");
	}

	#[tokio::test]
	async fn stroke_order_set_keeps_the_layer_chain_in_place() {
		use crate::test_utils::test_prelude::*;
		use graphene_std::vector::style::PaintOrder;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		let layer = editor.active_document().metadata().all_layers().next().unwrap();

		// Each node of the layer's chain from the layer outward, with its offset from the layer if it is chain-positioned
		let chain_layout = |editor: &EditorTestUtils| {
			let interface = &editor.active_document().network_interface;
			let layer_position = interface.position(&layer.to_node(), &[]).unwrap_or_default();
			interface
				.layer_chain_nodes(layer.to_node(), &[])
				.into_iter()
				.map(|node_id| {
					let offset = interface.is_chain(&node_id, &[]).then(|| interface.position(&node_id, &[]).unwrap_or_default() - layer_position);
					(interface.display_name(&node_id, &[]), offset)
				})
				.collect::<Vec<_>>()
		};
		let original = chain_layout(&editor);
		assert!(
			original.iter().all(|(_, offset)| offset.is_some()),
			"a fresh shape's nodes should all be chain-positioned: {original:?}"
		);

		editor
			.handle_message(GraphOperationMessage::StrokeOrderSet {
				layer,
				paint_order: PaintOrder::StrokeBelow,
			})
			.await;

		// Only the Fill and Stroke nodes trade places, so the chain keeps every slot
		let swap_name = |name: &str| match name {
			"Fill" => "Stroke".to_string(),
			"Stroke" => "Fill".to_string(),
			other => other.to_string(),
		};
		let expected = original.iter().map(|(name, offset)| (swap_name(name), *offset)).collect::<Vec<_>>();
		assert_eq!(chain_layout(&editor), expected, "the swap should leave the layer's chain intact");
	}

	#[tokio::test]
	async fn a_node_inserted_between_the_fill_and_stroke_makes_the_order_swap_inapplicable() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::resolve_proto_node_type;
		use crate::messages::tool::common_functionality::graph_modification_utils::stroke_paint_order_applicable;
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;

		let layer = editor.active_document().metadata().all_layers().next().unwrap();
		assert!(
			stroke_paint_order_applicable(layer, &editor.active_document().network_interface),
			"a fresh shape's adjacent Fill and Stroke pair should be swappable"
		);

		let stroke_reference = DefinitionIdentifier::ProtoNode(graphene_std::vector::stroke::IDENTIFIER);
		let stroke_node_id = ModifyInputsContext::locate_node_in_layer_chain(&stroke_reference, layer, &editor.active_document().network_interface).unwrap();

		let node_template = Box::new(resolve_proto_node_type(graphene_std::ops::passthrough::IDENTIFIER).unwrap().default_node_template());
		let passthrough_node_id = NodeId::new();
		editor
			.handle_message(NodeGraphMessage::InsertNode {
				node_id: passthrough_node_id,
				node_template,
			})
			.await;
		editor
			.handle_message(NodeGraphMessage::InsertNodeBetween {
				node_id: passthrough_node_id,
				input_connector: InputConnector::node_at_index(stroke_node_id, 0),
				insert_node_input_index: 0,
			})
			.await;

		assert!(
			!stroke_paint_order_applicable(layer, &editor.active_document().network_interface),
			"a node between the pair should gray the order radio out"
		);
	}

	#[test]
	fn hidden_text_and_linked_files_are_left_out_of_an_svg_import() {
		let makes_layer = |content: &str| {
			let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{content}</svg>"#);
			let tree = parse_imported_svg(&svg).unwrap();
			tree.root().children().iter().any(usvg_node_makes_layer)
		};
		let linked_file = std::env::temp_dir().join(format!("graphite-linked-from-an-svg-{}.png", std::process::id()));
		image::RgbaImage::new(1, 1).save(&linked_file).unwrap();
		let linked = makes_layer(&format!(r#"<image href="{}" width="10" height="10"/>"#, linked_file.display()));
		std::fs::remove_file(&linked_file).unwrap();

		assert!(!linked, "the linked file's contents would be saved in the document");
		assert!(!makes_layer(r#"<text x="20" y="50" visibility="hidden">Hidden</text>"#));
		assert!(makes_layer(r#"<text x="20" y="50">Shown</text>"#));
	}

	#[tokio::test]
	async fn svg_text_imports_as_a_text_layer_in_any_font_family() {
		use crate::messages::portfolio::fonts::utility_types::FontCatalogFamily;
		use crate::messages::tool::common_functionality::graph_modification_utils::{NodeGraphLayer, get_fill_color, get_fill_id};
		use crate::test_utils::test_prelude::*;
		use graph_craft::application_io::resource::ResourceHash;
		use graphene_std::text::text;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;

		// The default font's data, which the editor would otherwise fetch over the network that tests lack
		let catalog = vec![FontCatalogFamily {
			name: "Unused".into(),
			styles: Vec::new(),
		}];
		editor.handle_message(FontsMessage::CatalogLoaded { catalog: catalog.into() }).await;
		let data: Arc<[u8]> = Arc::from(FALLBACK_FONT_RESOURCE.as_ref());
		let hash = ResourceHash::from(data.as_ref());
		editor.handle_message(ResourceStorageMessage::Store { data }).await;
		editor.handle_message(FontsMessage::ResourceResolved { font: Font::default(), hash }).await;

		// The second text's gradient runs across where it's drawn, from (100, 200) to (300, 200) in the SVG's space
		let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
			<linearGradient id="fade" gradientUnits="userSpaceOnUse" x1="100" y1="200" x2="300" y2="200"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient>
			<text x="24" y="66" font-family="Arial" font-size="48" fill="#ff0000">Hello</text>
			<text x="100" y="200" font-size="40" fill="url(#fade)">Faded</text>
		</svg>"##;
		editor
			.handle_message(GraphOperationMessage::NewSvg {
				id: NodeId::new(),
				svg: svg.to_string(),
				name: None,
				transform: DAffine2::IDENTITY,
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
				center: false,
			})
			.await;

		let network_interface = &editor.active_document().network_interface;
		let text_layer = |content: &str| {
			network_interface
				.document_metadata()
				.all_layers()
				.find(|&layer| {
					let parameters = NodeGraphLayer::new(layer, network_interface).find_node_parameters(text::IDENTIFIER);
					parameters.is_some_and(|parameters| parameters.value(text::TextInput) == Some(&TaggedValue::String(content.to_string())))
				})
				.unwrap_or_else(|| panic!("\"{content}\" should come in as a text layer, though no font named Arial is available"))
		};

		let hello = text_layer("Hello");
		let parameters = NodeGraphLayer::new(hello, network_interface).find_node_parameters(text::IDENTIFIER).unwrap();
		assert_eq!(parameters.value(text::SizeInput), Some(&TaggedValue::Number(48.)), "the text should keep its font size");
		let red = Color::from_gamma_srgb_channels(1., 0., 0., 1.);
		assert_eq!(get_fill_color(hello, network_interface), Some(red), "the text should keep its fill");

		// The text layer's own space starts one em above the baseline at (100, 200), so the gradient starts at (0, 40) there
		let fill_node_id = get_fill_id(text_layer("Faded"), network_interface).expect("the gradient text should have a Fill node");
		let fill_node = network_interface.document_network().nodes.get(&fill_node_id).unwrap();
		let Some(TaggedValue::DAffine2(gradient_transform)) = fill_node.input(graphene_std::vector::fill::TransformInput).and_then(|input| input.as_value()) else {
			panic!("the gradient should be placed by a transform value");
		};
		assert!(
			gradient_transform.translation.abs_diff_eq(DVec2::new(0., 40.), 1e-6),
			"the gradient starts at {}",
			gradient_transform.translation
		);
		assert!(
			gradient_transform.matrix2.x_axis.abs_diff_eq(DVec2::new(200., 0.), 1e-6),
			"the gradient runs {}",
			gradient_transform.matrix2.x_axis
		);
	}

	#[tokio::test]
	async fn svg_images_import_as_image_layers() {
		use crate::messages::tool::common_functionality::graph_modification_utils::NodeGraphLayer;
		use crate::test_utils::test_prelude::*;
		use graphene_std::raster_nodes::std_nodes::image;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		// A 1 by 1 PNG, embedded once as a raster and once as a nested SVG, which can't become an image layer
		let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
		let nested = "PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxIiBoZWlnaHQ9IjEiPjxyZWN0IHdpZHRoPSIxIiBoZWlnaHQ9IjEiLz48L3N2Zz4=";
		let svg = format!(
			r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image x="10" y="20" width="40" height="30" href="data:image/png;base64,{png}"/><image width="10" height="10" href="data:image/svg+xml;base64,{nested}"/></svg>"#
		);
		editor
			.handle_message(GraphOperationMessage::NewSvg {
				id: NodeId::new(),
				svg,
				name: None,
				transform: DAffine2::IDENTITY,
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
				center: false,
			})
			.await;

		let document = editor.active_document();
		let network_interface = &document.network_interface;
		let leaves = document
			.metadata()
			.all_layers()
			.filter(|layer| layer.children(document.metadata()).next().is_none())
			.collect::<Vec<_>>();
		let image_layers = leaves
			.iter()
			.filter(|&&layer| NodeGraphLayer::new(layer, network_interface).find_node_parameters(image::IDENTIFIER).is_some())
			.count();
		assert_eq!(image_layers, 1, "the PNG should come in as an image layer");
		assert_eq!(leaves.len(), 1, "the PNG's layer should be the only leaf, with no empty layer left for the nested SVG");
	}

	#[test]
	fn color_interpolation_resolves_per_gradient_with_inheritance_and_style_priority() {
		let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" color-interpolation="linearRGB">
			<defs>
				<linearGradient id="inherited"/>
				<linearGradient id="attribute" color-interpolation="sRGB"/>
				<linearGradient id="styled" color-interpolation="sRGB" style="fill: red; color-interpolation: linearRGB"/>
				<radialGradient id="auto" color-interpolation="auto"/>
			</defs>
		</svg>"##;

		let spaces = extract_gradient_spaces(svg);
		assert_eq!(spaces.get("inherited"), Some(&GradientSpace::RgbLinear), "an undeclared gradient should inherit from its ancestors");
		assert_eq!(spaces.get("attribute"), Some(&GradientSpace::RgbGamma), "an sRGB declaration should beat the inherited linearRGB");
		assert_eq!(spaces.get("styled"), Some(&GradientSpace::RgbLinear), "the inline style should beat the presentation attribute");
		assert_eq!(
			spaces.get("auto"),
			Some(&GradientSpace::RgbGamma),
			"auto should mean gamma like browsers treat it, not defer to ancestors"
		);
	}

	/// Imports an SVG into a new document and returns the editor with the imported layers that have no children.
	async fn import_svg(svg: &str) -> (crate::test_utils::EditorTestUtils, Vec<LayerNodeIdentifier>) {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor
			.handle_message(GraphOperationMessage::NewSvg {
				id: NodeId::new(),
				svg: svg.to_string(),
				name: None,
				transform: DAffine2::IDENTITY,
				parent: LayerNodeIdentifier::ROOT_PARENT,
				insert_index: 0,
				center: false,
			})
			.await;

		let metadata = editor.active_document().metadata();
		let leaves = metadata.all_layers().filter(|layer| layer.children(metadata).next().is_none()).collect();
		(editor, leaves)
	}

	#[tokio::test]
	async fn svg_opacity_and_blend_modes_import_onto_layers() {
		use crate::messages::tool::common_functionality::graph_modification_utils::{get_blend_mode, get_opacity};

		let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10" opacity="0.5"/><rect width="10" height="10" style="mix-blend-mode: multiply"/></svg>"#;
		let (editor, _) = import_svg(svg).await;
		let network_interface = &editor.active_document().network_interface;
		let layers = editor.active_document().metadata().all_layers().collect::<Vec<_>>();

		assert!(layers.iter().any(|&layer| get_opacity(layer, network_interface) == Some(50.)), "a layer should be at 50% opacity");
		assert!(
			layers.iter().any(|&layer| get_blend_mode(layer, network_interface) == Some(BlendMode::Multiply)),
			"a layer should be in Multiply"
		);
	}

	#[tokio::test]
	async fn svg_stroke_painted_first_imports_below_its_fill() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_stroke_paint_order;
		use graphene_std::vector::style::PaintOrder;

		let svg =
			r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10" fill="red" stroke="blue" paint-order="stroke"/><rect width="10" height="10" fill="red" stroke="blue"/></svg>"#;
		let (editor, leaves) = import_svg(svg).await;
		let network_interface = &editor.active_document().network_interface;

		let orders = leaves.iter().map(|&layer| get_stroke_paint_order(layer, network_interface)).collect::<Vec<_>>();
		assert!(orders.contains(&PaintOrder::StrokeBelow), "the stroke painted first should be below its fill");
		assert!(orders.contains(&PaintOrder::StrokeAbove), "an ordinary stroke should stay above its fill");
	}

	#[tokio::test]
	async fn svg_gradients_import_with_their_whole_transform() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_fill_id;
		use graphene_std::vector::fill;

		// The radial gradient fills a 200 by 100 box, which stretches its circle into an ellipse
		let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><radialGradient id="glow"><stop offset="0" stop-color="white"/><stop offset="1" stop-color="blue"/></radialGradient><rect width="200" height="100" fill="url(#glow)"/></svg>"#;
		let (editor, leaves) = import_svg(svg).await;
		let network_interface = &editor.active_document().network_interface;

		let fill_node_id = get_fill_id(leaves[0], network_interface).expect("the rectangle should have a Fill node");
		let fill_node = network_interface.document_network().nodes.get(&fill_node_id).unwrap();
		let Some(TaggedValue::DAffine2(transform)) = fill_node.input(fill::TransformInput).and_then(|input| input.as_value()) else {
			panic!("the gradient should be placed by a transform value");
		};
		assert!(transform.matrix2.x_axis.abs_diff_eq(DVec2::new(100., 0.), 1e-6), "the ellipse should reach 100 across");
		assert!(transform.matrix2.y_axis.abs_diff_eq(DVec2::new(0., 50.), 1e-6), "the ellipse should reach 50 down");
		assert!(transform.translation.abs_diff_eq(DVec2::new(100., 50.), 1e-6), "the ellipse should be centered in the box");
	}

	#[tokio::test]
	async fn svg_gradient_strokes_import_as_gradient_paint() {
		use crate::messages::portfolio::document::utility_types::network_interface::FlowType;
		use crate::messages::tool::common_functionality::graph_modification_utils::{get_stroke_id, get_stroke_width};
		use graphene_std::vector::stroke;

		let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><linearGradient id="fade"><stop offset="0" stop-color="red"/><stop offset="1" stop-color="blue"/></linearGradient><rect width="200" height="100" fill="none" stroke="url(#fade)" stroke-width="16"/></svg>"#;
		let (editor, leaves) = import_svg(svg).await;
		let network_interface = &editor.active_document().network_interface;

		assert_eq!(get_stroke_width(leaves[0], network_interface), Some(16.), "the stroke should keep its width");
		let stroke_node_id = get_stroke_id(leaves[0], network_interface).expect("the rectangle should have a Stroke node");
		let paint = network_interface.document_network().nodes.get(&stroke_node_id).unwrap().input(stroke::PaintInput).unwrap();
		let paint_source = paint.as_node().expect("the stroke's paint should be wired from the gradient");

		// The paint's source chain runs back from the 'Transform' node placing the gradient to the 'Gradient' node holding it
		let gradient_reference = DefinitionIdentifier::ProtoNode(graphene_std::math_nodes::gradient::IDENTIFIER);
		let feeds_gradient = network_interface
			.upstream_flow_back_from_nodes(vec![paint_source], &[], FlowType::HorizontalFlow)
			.any(|node_id| network_interface.reference(&node_id, &[]).as_ref() == Some(&gradient_reference));
		assert!(feeds_gradient, "a 'Gradient' node should feed the stroke");
	}

	#[tokio::test]
	async fn svg_fill_opacity_reaches_the_stops_of_any_gradient() {
		use crate::messages::tool::common_functionality::graph_modification_utils::get_gradient_stops;

		// The same gradient twice, once tagged as exported by Graphite, each filling a shape at half opacity
		let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:graphite="https://graphite.art">
			<linearGradient id="graphite" graphite:space="OkLab"><stop stop-color="#ff0000" graphite:midpoint="0.5"/><stop offset="1" stop-color="#0000ff" graphite:midpoint="0.5"/></linearGradient>
			<linearGradient id="plain"><stop stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient>
			<rect width="10" height="10" fill="url(#graphite)" fill-opacity="0.5"/>
			<rect width="10" height="10" fill="url(#plain)" fill-opacity="0.5"/>
		</svg>"##;
		let (editor, leaves) = import_svg(svg).await;
		let network_interface = &editor.active_document().network_interface;

		assert_eq!(leaves.len(), 2);
		for layer in leaves {
			let gradient = get_gradient_stops(layer, network_interface).expect("the shape should be filled with a gradient");
			let alphas = (0..gradient.len()).filter_map(|index| gradient.color(index)).map(|color| color.a()).collect::<Vec<_>>();
			assert_eq!(alphas, vec![0.5, 0.5], "each stop should be at the fill's opacity");
		}
	}

	#[test]
	fn graphite_gradient_settings_are_read_back() {
		let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:graphite="https://graphite.art">
			<linearGradient id="recorded" graphite:space="OkLab" graphite:interpolation="Smooth" graphite:spread="Clear">
				<stop stop-color="#000000" graphite:midpoint="0.5" />
				<stop offset="1" stop-color="#ffffff" graphite:midpoint="0.5" />
			</linearGradient>
			<linearGradient id="unrecorded">
				<stop stop-color="#000000" graphite:midpoint="0.5" />
			</linearGradient>
		</svg>"##;

		let gradients = extract_graphite_gradient_stops(svg);
		let recorded = gradients.get("recorded").unwrap();
		assert_eq!(recorded.space, Some(GradientSpace::OkLab));
		assert_eq!(recorded.interpolation, GradientInterpolation::Smooth);
		assert_eq!(recorded.hue_direction, GradientHueDirection::default());
		assert!(recorded.clear_spread && !recorded.cyclic);
		assert_eq!(gradients.get("unrecorded").unwrap().space, None, "an older export recorded no space");
	}

	#[test]
	fn graphite_stop_extraction_keeps_real_stops_and_linearizes_their_colors() {
		let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:graphite="https://graphite.art">
			<defs>
				<linearGradient id="ramp">
					<stop stop-color="#000000" graphite:midpoint="0.3" />
					<stop offset="0.25" stop-color="#404040" />
					<stop offset="0.5" stop-color="#808080" stop-opacity="0.5" graphite:midpoint="0.5" />
					<stop offset="1" stop-color="#ffffff" graphite:midpoint="0.5" />
				</linearGradient>
			</defs>
		</svg>"##;

		let gradients = extract_graphite_gradient_stops(svg);
		let gradient = &gradients.get("ramp").expect("the tagged gradient should be recovered").gradient;

		// The untagged stop is baked approximation residue, not authored data
		assert_eq!(gradient.len(), 3, "only stops tagged with a midpoint should survive");
		assert_eq!(gradient.positions(false), vec![0., 0.5, 1.]);
		assert_eq!(gradient.midpoints(), vec![0.3, 0.5, 0.5]);

		// Hex stop bytes are gamma-encoded, so the recovered color must lift them to linear light
		assert_eq!(gradient.color(1), Some(Color::from_gamma_srgb_channels(128. / 255., 128. / 255., 128. / 255., 0.5)));
	}

	#[test]
	fn color_interpolation_reads_style_blocks_with_selector_specificity() {
		let svg = r##"<svg xmlns="http://www.w3.org/2000/svg">
			<style>
				linearGradient { color-interpolation: linearRGB }
				.classy { color-interpolation: sRGB }
				#exact { color-interpolation: linearRGB }
			</style>
			<defs>
				<linearGradient id="from-type-rule"/>
				<linearGradient id="from-class-rule" class="classy"/>
				<linearGradient id="exact" class="classy"/>
				<linearGradient id="inline-beats-rules" class="classy" style="color-interpolation: linearRGB"/>
				<linearGradient id="rule-beats-attribute" class="classy" color-interpolation="linearRGB"/>
			</defs>
		</svg>"##;

		let spaces = extract_gradient_spaces(svg);
		assert_eq!(spaces.get("from-type-rule"), Some(&GradientSpace::RgbLinear), "a type rule in a style block should reach the gradient");
		assert_eq!(
			spaces.get("from-class-rule"),
			Some(&GradientSpace::RgbGamma),
			"the class rule should outrank the type rule by specificity"
		);
		assert_eq!(spaces.get("exact"), Some(&GradientSpace::RgbLinear), "the ID rule should outrank the class rule");
		assert_eq!(spaces.get("inline-beats-rules"), Some(&GradientSpace::RgbLinear), "the inline style should beat every style block rule");
		assert_eq!(
			spaces.get("rule-beats-attribute"),
			Some(&GradientSpace::RgbGamma),
			"a style block rule should beat the presentation attribute"
		);
	}

	#[test]
	fn repeated_and_important_declarations_resolve_by_cascade_order() {
		let svg = r##"<svg xmlns="http://www.w3.org/2000/svg">
			<style>.forced { color-interpolation: linearRGB !important }</style>
			<linearGradient id="last-declaration-wins" style="color-interpolation: sRGB; color-interpolation: linearRGB"/>
			<linearGradient id="important-beats-later" style="color-interpolation: linearRGB !important; color-interpolation: sRGB"/>
			<linearGradient id="important-rule-beats-inline" class="forced" style="color-interpolation: sRGB"/>
		</svg>"##;

		let spaces = extract_gradient_spaces(svg);
		assert_eq!(
			spaces.get("last-declaration-wins"),
			Some(&GradientSpace::RgbLinear),
			"the last of repeated inline declarations should win"
		);
		assert_eq!(
			spaces.get("important-beats-later"),
			Some(&GradientSpace::RgbLinear),
			"an `!important` declaration should beat a later normal one"
		);
		assert_eq!(
			spaces.get("important-rule-beats-inline"),
			Some(&GradientSpace::RgbLinear),
			"an `!important` style block rule should beat the inline style"
		);
	}

	#[test]
	fn color_interpolation_yields_nothing_when_never_declared() {
		let svg = r##"<svg xmlns="http://www.w3.org/2000/svg"><linearGradient id="plain"/></svg>"##;

		assert!(
			extract_gradient_spaces(svg).is_empty(),
			"gradients without any declaration should fall back to the caller's gamma default"
		);
	}
}
