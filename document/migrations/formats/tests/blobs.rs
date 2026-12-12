//! The step to version 4 moves large node input values into the same blobs that live staging makes.

use document_graph_storage::blob::{BLOB_THRESHOLD, BlobBytes, decode_blob};
use document_graph_storage::{Implementation, Network, Node, NodeId, NodeInput, PeerId, ROOT_NETWORK, RegistryDelta, ResourceId, Session, UserId, Value};
use migration_core::{DocumentPayloads, Payload, PayloadCodec};
use migration_formats::{v3, v4};
use serde::Serialize;
use serde::de::DeserializeOwned;

fn large_input(prefix: &str) -> NodeInput {
	NodeInput::Value {
		value: Value::Str(format!("{prefix}{}", "a".repeat(BLOB_THRESHOLD))),
		exposed: false,
	}
}

fn frozen_payload<Frozen: Serialize + DeserializeOwned>(live: &impl Serialize) -> Payload {
	let frozen: Frozen = serde_json::from_str(&serde_json::to_string(live).unwrap()).unwrap();
	Payload::encode(&frozen, PayloadCodec::Postcard).unwrap()
}

fn blob(input: &v4::NodeInput) -> Option<v4::BlobHash> {
	match input {
		v4::NodeInput::Value { value: v4::Value::Blob(hash), .. } => Some(*hash),
		_ => None,
	}
}

#[test]
fn version_four_moves_large_values_into_blobs_based_on_their_slot() {
	// Built from live records frozen as version 3, whose large values are still inline
	let id = NodeId(1);
	let mut session = Session::with_identity(PeerId(1), UserId(1));
	let mut node = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(1)), 1);
	node.inputs_mut()[0].input = large_input("");
	let network = RegistryDelta::AddNetwork {
		id: ROOT_NETWORK,
		network: Network::default(),
	};
	session.stage_computed_ops(vec![network, RegistryDelta::AddNode { id, node }]).unwrap();
	session
		.stage_computed_ops(vec![RegistryDelta::ChangeNodeInput {
			id,
			index: 0,
			new_input: large_input("b"),
		}])
		.unwrap();
	session.retire_all().unwrap();
	session
		.stage_computed_ops(vec![RegistryDelta::ChangeNodeInput {
			id,
			index: 0,
			new_input: large_input("c"),
		}])
		.unwrap();

	let mut document = DocumentPayloads {
		format_version: 3,
		registry: Some(frozen_payload::<v3::Registry>(session.retired_registry())),
		history: session.history().map(frozen_payload::<v3::Delta>).collect(),
		hot_log: session.hot_log().iter().map(frozen_payload::<v3::HotOp>).collect(),
		..Default::default()
	};
	let steps = migration_core::registered_format_migrations();
	let step = steps.iter().find(|step| step.migrates_from() == 3).expect("the step into version 4");
	document.registry = Some(step.migrate_registry(document.registry.as_ref().unwrap()).unwrap());
	document.history = document.history.iter().map(|record| step.migrate_delta(record).unwrap()).collect();
	document.hot_log = document.hot_log.iter().map(|record| step.migrate_hot_op(record).unwrap()).collect();
	step.migrate_document(&mut document).unwrap();

	// Both paths hash the same bytes, so the migrated blob equals the staged one
	let staged_blob = |input: NodeInput| {
		let mut input = input;
		input.move_into_blob(&mut BlobBytes::new());
		v4::BlobHash(input.blob().unwrap().0)
	};
	let [first, second, third] = [large_input(""), large_input("b"), large_input("c")].map(staged_blob);

	let history: Vec<v4::Delta> = document.history.iter().map(|record| record.decode().unwrap()).collect();
	let hot_log: Vec<v4::HotOp> = document.hot_log.iter().map(|record| record.decode().unwrap()).collect();
	let registry: v4::Registry = document.registry.as_ref().unwrap().decode().unwrap();
	let written = |op: &v4::RegistryDelta| match op {
		v4::RegistryDelta::AddNode { node, .. } => blob(&node.inputs[0].input),
		v4::RegistryDelta::ChangeNodeInput { new_input, .. } => blob(new_input),
		_ => None,
	};
	let retired: Vec<_> = history.iter().filter_map(|delta| written(&delta.kind)).collect();
	let hot: Vec<_> = hot_log.iter().filter_map(|hot_op| written(&hot_op.op)).collect();
	assert_eq!(retired, [first, second]);
	assert_eq!(hot, [third]);
	assert_eq!(blob(&registry.node_instances[&v4::NodeId(id.0)].inputs[0].input), Some(second));

	assert_eq!(document.blobs.len(), 3);
	let [first, second, third] = [first, second, third].map(|hash| hash.0);
	assert_eq!(decode_blob(&document.blobs[&third]).unwrap(), Value::Str(format!("c{}", "a".repeat(BLOB_THRESHOLD))));
	assert_eq!(document.blob_bases.get(&first), None, "the first value of a slot has nothing to be based on");
	assert_eq!(document.blob_bases.get(&second), Some(&first));
	assert_eq!(document.blob_bases.get(&third), Some(&second));
}
