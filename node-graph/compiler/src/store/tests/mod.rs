mod hashing;
mod randomized;
mod scopes;
mod sink;

use super::*;
use crate::content_hash::ContentHash;
use crate::description::ValueDescription;
use crate::link::LinkedNetwork;
use crate::types::TypeHandle;
use std::sync::{Arc, LazyLock};

fn proto_node(identifier: &str, inputs: Vec<InputDescription>) -> NodeDescription {
	NodeDescription {
		implementation: ImplementationDescription::ProtoNode(identifier.to_string()),
		inputs,
		call_argument: TypeHandle::concrete("Context"),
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
		ty: TypeHandle::concrete("f64"),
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

fn linked_network_with_hash(hash: ContentHash) -> LinkedNetwork {
	static LINKED_STORE: LazyLock<StoreId> = LazyLock::new(StoreId::unique);

	LinkedNetwork {
		hash,
		store: *LINKED_STORE,
		rehashed_at: Generation::default(),
	}
}
