use document_graph_storage::blob::BlobBytes;
use document_graph_storage::{Declarations, Implementation, Registry, ResourceId};
use graph_craft::Type;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId as RuntimeNodeId, NodeNetwork};
use graphene_std::platform_application_io::ResourceHash;
use migration_core::{Compiler, DeclarationResolver, MigrationHost, Node, ValueType};
use preprocessor::{LegacyPreprocessorEnvironment, Preprocessor};
use std::collections::HashMap;
use std::sync::OnceLock;
use variable_types::VariableId;

/// A value type from the live node registry.
struct LiveType(Type);

impl ValueType for LiveType {
	fn element_name(&self) -> Option<&str> {
		let element = match &self.0 {
			Type::Item(element) | Type::List(element) => &**element,
			other => other,
		};
		match element {
			Type::Concrete(descriptor) => Some(&descriptor.name),
			_ => None,
		}
	}
}

/// One state of a document, as the compiler sees it.
struct StateCompiler<'a> {
	inlined: NodeNetwork,
	resource_hashes: HashMap<ResourceId, ResourceHash>,
	variable_values: HashMap<VariableId, TaggedValue>,
	preprocessor: &'a Preprocessor,
}

impl Compiler for StateCompiler<'_> {
	fn input_type(&self, node: &Node, slot: usize) -> Option<Box<dyn ValueType>> {
		let local_id = RuntimeNodeId(node.id().0);
		let environment = LegacyPreprocessorEnvironment {
			resolve_resource: &|resource| self.resource_hashes.get(&resource).copied(),
			resolve_variable: &|variable| self.variable_values.get(&variable).cloned(),
		};

		let value_type = self.preprocessor.input_type(&self.inlined, local_id, slot, &environment)?;
		Some(Box::new(LiveType(value_type)))
	}
}

/// Offers migrations the compiler. Building it costs nothing, and only a document with a migration asking for it pays for what comes after.
#[derive(Default)]
pub struct CompilerHost {
	preprocessor: OnceLock<Preprocessor>,
}

impl MigrationHost for CompilerHost {
	fn compiler(&self, state: &Registry, resolver: &dyn DeclarationResolver) -> Option<Box<dyn Compiler + '_>> {
		let mut declarations = Declarations::new();
		for node in state.node_instances.values() {
			if let Implementation::ProtoNode(resource) = node.implementation()
				&& let Some(proto) = resolver.proto(*resource)
			{
				declarations.insert(*resource, proto);
			}
		}

		// A state that doesn't convert answers nothing, so each migration asking takes its fallback.
		// Node migrations only see states with resolved blobs, so no blobs are needed.
		let (mut inlined, _, _, _) = state.to_runtime_with_full_metadata(&declarations, &BlobBytes::new()).ok()?;
		inlined.inline_definitions().ok()?;

		Some(Box::new(StateCompiler {
			inlined,
			resource_hashes: state.resources.iter().filter_map(|(id, entry)| Some((*id, entry.hash?))).collect(),
			variable_values: state.variables.iter().filter_map(|(id, entry)| Some((VariableId(id.0), entry.tagged_value()?))).collect(),
			preprocessor: self.preprocessor.get_or_init(Preprocessor::new),
		}))
	}
}
