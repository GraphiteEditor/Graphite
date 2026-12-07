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

use super::{CompileCache, CompiledGraph, compile};
use crate::Store;
use crate::content_hash::ContentHash;
use crate::description::{CompileMetadataDescription, ConstantDescription, ImplementationDescription, InputDescription, NodeDescription, TypeDescription, ValueDescription};
use crate::ids::{DocumentId, NetworkId, NetworkLocation, NodeId};
use crate::ir::{IrNodeId, IrNodeKind};
use crate::link::{NoLinks, SingleDocument};
use crate::registry::{RegistryDescription, SignatureDescription};
use crate::sink::GraphSink;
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

fn concrete(name: &str) -> TypeDescription {
	TypeDescription::Concrete(name.to_string())
}

fn context_function(output: TypeDescription) -> TypeDescription {
	TypeDescription::Function {
		argument: Box::new(concrete("Context")),
		output: Box::new(output),
	}
}

fn generic_signature(identifier: &str, input_count: usize) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: concrete("Context"),
		inputs: (0..input_count).map(|index| context_function(TypeDescription::Generic(format!("T{index}")))).collect(),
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
		call_argument: TypeDescription::Concrete("Context".to_string()),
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
		ty: TypeDescription::Concrete("f64".to_string()),
		hash: ContentHash([value.to_bits(), 0]),
		payload: Arc::new(value),
		constant: None,
	})
}

fn text_constant(text: &str) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: TypeDescription::Concrete("String".to_string()),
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
