use core_types::{Context, ContextModification, ProtoNodeIdentifier, SourceId, Type, concrete, item};
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, Reflection};
use graphene_compiler::ids::{Link, NetworkLocation, NodeId};
use graphene_compiler::preprocessor::Preprocessor;
use graphene_compiler::sink::{GraphSink, SinkError};
use graphene_compiler_adapter::type_handle;
use graphene_std::graphene_core::context_modification::context_modification;
use graphene_std::memo::memoize;
use graphene_std::platform_application_io::wgpu_executor;
use graphene_std::render_background::{composite_background_pipeline, render_background};
use graphene_std::render_cache::render_output_cache;
use graphene_std::render_node::{create_context, render, render_intermediate};
use graphene_std::render_pixel_preview::{pixel_preview_pipeline, render_pixel_preview};

/// Adds the render pipeline to `sink`'s root network, with the linked `document` as its content.
///
/// # Errors
/// The [`SinkError`] of the first sink call that fails, such as [`SinkError::NodeExists`] if the root network already contains one of the node IDs this function adds.
pub fn add_render_environment(sink: &mut (impl GraphSink + ?Sized), preprocessor: &Preprocessor, document: Link) -> Result<(), SinkError> {
	preprocessor.apply(sink, |sink| add_environment_nodes(sink, document))
}

fn add_environment_nodes(sink: &mut dyn GraphSink, document: Link) -> Result<(), SinkError> {
	let nodes = [
		node(ImplementationDescription::Linked { link: document, transparent: true }, Vec::new()),
		proto(&render_intermediate::IDENTIFIER, vec![reads(0)]),
		proto(
			&render::IDENTIFIER,
			vec![
				reads(1),
				scope(&wgpu_executor::IDENTIFIER),
				InputDescription::Scope("runtime".to_string()),
				reflected(Reflection::SourceId, &item!(SourceId)),
			],
		),
		proto(&render_output_cache::IDENTIFIER, vec![reads(2), scope(&wgpu_executor::IDENTIFIER)]),
		proto(&render_pixel_preview::IDENTIFIER, vec![reads(3), scope(&pixel_preview_pipeline::IDENTIFIER)]),
		proto(&render_background::IDENTIFIER, vec![reads(4), scope(&composite_background_pipeline::IDENTIFIER)]),
		proto(&memoize::IDENTIFIER, vec![reads(5)]),
		proto(
			&context_modification::IDENTIFIER,
			vec![reads(6), reflected(Reflection::ContextDependencies, &item!(ContextModification))],
		),
		proto(&create_context::IDENTIFIER, vec![reads(7)]),
	];

	for (id, node) in (0..).zip(nodes) {
		sink.add_node(NetworkLocation::Root, NodeId(id), node)?;
	}
	sink.set_export(NetworkLocation::Root, 0, Some(reads(8)))
}

fn node(implementation: ImplementationDescription, inputs: Vec<InputDescription>) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs,
		call_argument: type_handle(&concrete!(Context)),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn proto(identifier: &ProtoNodeIdentifier, inputs: Vec<InputDescription>) -> NodeDescription {
	node(ImplementationDescription::ProtoNode(identifier.as_str().to_string()), inputs)
}

fn reads(node: u64) -> InputDescription {
	InputDescription::Node { node: NodeId(node), output: 0 }
}

fn scope(identifier: &ProtoNodeIdentifier) -> InputDescription {
	InputDescription::Scope(identifier.as_str().to_string())
}

fn reflected(reflection: Reflection, ty: &Type) -> InputDescription {
	InputDescription::Reflection { reflection, ty: type_handle(ty) }
}
