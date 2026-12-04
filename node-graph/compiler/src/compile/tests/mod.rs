mod caching;
mod lowering;
mod scopes;
mod translation;

use super::{CompileCache, CompiledGraph, compile};
use crate::Store;
use crate::content_hash::ContentHash;
use crate::description::{CompileMetadataDescription, ConstantDescription, ImplementationDescription, InputDescription, NodeDescription, TypeDescription, ValueDescription};
use crate::ids::{DocumentId, NetworkId, NetworkLocation, NodeId};
use crate::ir::{IrNodeId, IrNodeKind};
use crate::link::{NoLinks, SingleDocument};
use crate::sink::GraphSink;
use std::sync::Arc;

const DOCUMENT: DocumentId = DocumentId(1);
const ROOT: NetworkLocation = NetworkLocation::Root;
const DEFINITION_ID: NetworkId = NetworkId(7);
const DEFINITION: NetworkLocation = NetworkLocation::Definition(DEFINITION_ID);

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
	compiled_with(store, &mut CompileCache::default(), inspect)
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
		IrNodeKind::Proto { identifier } => Some(compiled.identifier(identifier)),
		IrNodeKind::Parameter { .. } | IrNodeKind::Constant { .. } | IrNodeKind::Reflection { .. } => None,
	}
}
