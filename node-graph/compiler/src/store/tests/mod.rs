mod hashing;
mod randomized;
mod scopes;
mod sink;

use super::*;
use crate::content_hash::ContentHash;
use crate::description::ValueDescription;
use std::sync::Arc;

fn proto_node(identifier: &str, inputs: Vec<InputDescription>) -> NodeDescription {
	NodeDescription {
		implementation: ImplementationDescription::ProtoNode(identifier.to_string()),
		inputs,
		call_argument: TypeDescription::Concrete("Context".to_string()),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn network_node(network: NetworkId) -> NodeDescription {
	NodeDescription {
		implementation: ImplementationDescription::Network(network),
		..proto_node("", vec![])
	}
}

fn number(value: f64) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty: TypeDescription::Concrete("f64".to_string()),
		hash: ContentHash([value.to_bits(), 0]),
		payload: Arc::new(value),
		constant: None,
	})
}

fn import(index: u32) -> InputDescription {
	InputDescription::Import { index }
}

fn reads(node: u64) -> InputDescription {
	InputDescription::Node { node: NodeId(node), output: 0 }
}
