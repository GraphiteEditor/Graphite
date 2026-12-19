mod ambient;
mod caching;
mod constants;
mod context;
mod globals;
mod lookup;
mod lowering;
mod nullification;
mod registry;
mod reporting;
mod scopes;
mod translation;
mod typing;

use super::instance_tree::{InstanceTarget, InstanceTree, LinkTransparency};
use super::{CompileCache, CompiledGraph, InstancePathId, compile};
use crate::Store;
use crate::content_hash::ContentHash;
use crate::description::{CompileMetadataDescription, ConstantDescription, ImplementationDescription, InputDescription, NodeDescription, PathReporting, ValueDescription};
use crate::ids::{DocumentId, NetworkId, NetworkLocation, NodeId};
use crate::ir::{IrNodeId, IrNodeKind};
use crate::link::{NoLinks, SingleDocument};
use crate::registry::{RegistryDescription, SignatureDescription};
use crate::sink::GraphSink;
use crate::types::TypeHandle;
use std::sync::Arc;

const DOCUMENT: DocumentId = DocumentId(1);
const ROOT: NetworkLocation = NetworkLocation::Root;
const DEFINITION_ID: NetworkId = NetworkId(7);
const DEFINITION: NetworkLocation = NetworkLocation::Definition(DEFINITION_ID);
const TEST_IDENTIFIERS: [&str; 18] = [
	"Double",
	"EditedNumber",
	"First",
	"Inner",
	"Monitor",
	"Node",
	"Number",
	"Offset",
	"ParentNumber",
	"Reader",
	"ReadVararg",
	"Render",
	"RootNumber",
	"Second",
	"Source",
	"Triple",
	"Unrelated",
	"Value",
];

fn concrete(name: &str) -> TypeHandle {
	TypeHandle::concrete(name)
}

fn context_function(output: TypeHandle) -> TypeHandle {
	TypeHandle::function(concrete("Context"), output)
}

fn generic_signature(identifier: &str, input_count: usize) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: concrete("Context"),
		inputs: (0..input_count).map(|index| context_function(TypeHandle::generic(&format!("T{index}")))).collect(),
		output: concrete("Number"),
	}
}

fn test_registry() -> RegistryDescription {
	let signatures = TEST_IDENTIFIERS
		.iter()
		.flat_map(|identifier| (0..=2).map(|input_count| generic_signature(identifier, input_count)))
		.collect();
	RegistryDescription {
		context: concrete("Context"),
		signatures,
		nodes: Vec::new(),
		nullification: None,
		global_injections: Vec::new(),
	}
}

fn test_cache() -> CompileCache {
	CompileCache::new(&test_registry())
}

fn node(implementation: ImplementationDescription, inputs: Vec<InputDescription>) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs,
		call_argument: concrete("Context"),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn proto_node(identifier: &str, inputs: Vec<InputDescription>) -> NodeDescription {
	node(ImplementationDescription::ProtoNode(identifier.to_string()), inputs)
}

fn network_node(network: NetworkId, inputs: Vec<InputDescription>) -> NodeDescription {
	node(ImplementationDescription::Network(network), inputs)
}

fn number(value: f64) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: concrete("f64"),
		hash: ContentHash([value.to_bits(), 0]),
		payload: Arc::new(value),
		constant: None,
	})
}

fn text_constant(text: &str) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: concrete("String"),
		hash: ContentHash::of(&text),
		payload: Arc::new(text.to_string()),
		constant: Some(ConstantDescription::Text(text.to_string())),
	})
}

fn scope(key: &str) -> InputDescription {
	InputDescription::Scope(key.to_string())
}

fn reads(node: u64) -> InputDescription {
	InputDescription::Node { node: NodeId(node), output: 0 }
}

fn reads_output(node: u64, output: u32) -> InputDescription {
	InputDescription::Node { node: NodeId(node), output }
}

fn compiled<Result>(store: &mut Store, inspect: impl FnOnce(&CompiledGraph) -> Result) -> Result {
	compiled_with(store, &mut test_cache(), inspect)
}

fn compiled_with<Result>(store: &mut Store, cache: &mut CompileCache, inspect: impl FnOnce(&CompiledGraph) -> Result) -> Result {
	let document = SingleDocument {
		id: DOCUMENT,
		snapshot: store.snapshot(&NoLinks),
	};
	inspect(&compile(DOCUMENT, &document, cache))
}

fn proto_identifier<'graph>(compiled: &'graph CompiledGraph, id: IrNodeId) -> Option<&'graph str> {
	match compiled.node(id).kind {
		IrNodeKind::Proto { identifier, .. } => Some(compiled.identifier(identifier)),
		IrNodeKind::Parameter(_) | IrNodeKind::Constant(_) | IrNodeKind::Reflection(_) => None,
	}
}

fn root_instance() -> InstancePathId {
	InstanceTree::default().root(InstanceTarget::reporting_own_paths(DOCUMENT, ROOT))
}

fn instance_at(compiled: &CompiledGraph, path: &[(u64, NetworkId)]) -> Option<InstancePathId> {
	path.iter().try_fold(root_instance(), |parent, &(node, network)| {
		let target = InstanceTarget::reporting_own_paths(DOCUMENT, NetworkLocation::Definition(network));
		compiled.instance_tree.find_child(parent, NodeId(node), target, LinkTransparency::Opaque)
	})
}
