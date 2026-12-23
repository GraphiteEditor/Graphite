use document_container::backends::memory::MemoryBackend;
use document_container::{AnyContainer, Container};
use document_format::layout::Layout;
use document_format::{GddV1, GddV1Layout};
use document_graph_storage::blob::{BLOB_THRESHOLD, decode_blob};
use document_graph_storage::{BlobHash, Implementation, Network, Node, NodeId, NodeInput, PeerId, ROOT_NETWORK, RegistryDelta, ResourceId, UserId, Value};

const NODE: NodeId = NodeId(1);
const FRAMES: usize = 20;

fn document(peer: u64) -> (GddV1, MemoryBackend) {
	let files = MemoryBackend::new();
	let container = AnyContainer::Memory(files.clone());
	let gdd = GddV1::create_in(container, GddV1Layout, PeerId(peer), UserId(peer), 1, "editor".into(), "stdlib".into()).expect("create");
	(gdd, files)
}

fn value(version: usize) -> Value {
	Value::Str(format!("{version:04}{}", "a".repeat(BLOB_THRESHOLD)))
}

fn add_node(gdd: &mut GddV1) {
	let mut node = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(1)), 1);
	node.inputs_mut()[0].input = NodeInput::Value { value: value(0), exposed: false };
	let network = Network::default();
	gdd.stage_ops([RegistryDelta::AddNetwork { id: ROOT_NETWORK, network }, RegistryDelta::AddNode { id: NODE, node }])
		.expect("add");
	gdd.retire_pending_interaction().expect("retire");
}

fn drag(gdd: &mut GddV1, versions: std::ops::Range<usize>) {
	for version in versions {
		let new_input = NodeInput::Value {
			value: value(version),
			exposed: false,
		};
		gdd.stage_ops([RegistryDelta::ChangeNodeInput { id: NODE, index: 0, new_input }]).expect("drag");
	}
	gdd.end_interaction().expect("end");
}

fn current_blob(gdd: &GddV1) -> BlobHash {
	gdd.registry().node_instances[&NODE].inputs()[0].input.blob().expect("the value is a blob")
}

fn current_value(gdd: &GddV1) -> Value {
	decode_blob(&gdd.blobs()[&current_blob(gdd)]).expect("decode")
}

fn blob_files(files: &MemoryBackend) -> Vec<String> {
	Container::list(files, GddV1Layout.blobs_dir()).unwrap_or_default()
}

fn reopen(files: &MemoryBackend) -> GddV1 {
	futures::executor::block_on(GddV1::open_in(AnyContainer::Memory(files.clone()), GddV1Layout)).expect("reopen")
}

#[test]
fn a_drag_writes_and_holds_only_its_result() {
	let (mut gdd, files) = document(1);
	add_node(&mut gdd);
	drag(&mut gdd, 1..FRAMES);
	assert_eq!(blob_files(&files).len(), 1, "no frame is written before the drag retires");

	gdd.retire_pending_interaction().expect("retire");
	assert_eq!(blob_files(&files).len(), 2);
	assert_eq!(gdd.blobs().len(), 2, "the frames between are dropped from memory");
	assert_eq!(current_value(&gdd), value(FRAMES - 1));

	let record = Container::read(&files, &GddV1Layout.blob_path(&current_blob(&gdd))).expect("read");
	assert_eq!(record.as_slice()[0], 1, "the result is a delta");
	assert!(record.as_slice().len() < 100, "the delta is small, got {} bytes", record.as_slice().len());

	let mut reopened = reopen(&files);
	assert_eq!(current_value(&reopened), value(FRAMES - 1));
	reopened.undo().expect("undo");
	assert_eq!(current_value(&reopened), value(0));
	reopened.redo().expect("redo");
	assert_eq!(current_value(&reopened), value(FRAMES - 1));
}

#[test]
fn a_drag_taken_back_can_be_redone_after_others_retire() {
	let (mut gdd, files) = document(1);
	add_node(&mut gdd);
	drag(&mut gdd, 1..FRAMES);

	let ops = gdd.retract_interaction().expect("retract").expect("the drag is still hot");
	gdd.retire_pending_interaction().expect("retire");
	assert_eq!(current_value(&gdd), value(0));

	gdd.restage_ops(ops).expect("restage");
	gdd.retire_pending_interaction().expect("retire");
	assert_eq!(current_value(&gdd), value(FRAMES - 1));
	assert_eq!(current_value(&reopen(&files)), value(FRAMES - 1));
}

#[test]
fn reopening_after_a_crash_drops_the_unretired_drag() {
	let (mut gdd, files) = document(1);
	add_node(&mut gdd);
	drag(&mut gdd, 1..FRAMES);
	drop(gdd);

	let reopened = reopen(&files);
	assert_eq!(current_value(&reopened), value(0));
	assert!(reopened.session().hot_log().is_empty());
	assert_eq!(reopen(&files).session().hot_log().len(), 0, "the dropped ops stay dropped");
}

#[test]
fn reopening_after_a_crash_keeps_no_wire_to_a_node_that_was_not_stored() {
	const UPSTREAM: NodeId = NodeId(2);
	const DOWNSTREAM: NodeId = NodeId(3);
	let node = |input: NodeInput| {
		let mut node = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(1)), 1);
		node.inputs_mut()[0].input = input;
		node
	};
	let downstream = node(NodeInput::Node { id: UPSTREAM, index: 0 });
	let upstream = node(NodeInput::Value { value: value(1), exposed: false });

	// The upstream node is stored with its value left unwritten, or not at all as when an earlier reopen dropped only that node
	for stored_upstream in [true, false] {
		let (mut gdd, files) = document(1);
		add_node(&mut gdd);
		let mut ops = vec![RegistryDelta::AddNode {
			id: DOWNSTREAM,
			node: downstream.clone(),
		}];
		if stored_upstream {
			ops.push(RegistryDelta::AddNode { id: UPSTREAM, node: upstream.clone() });
		}
		gdd.stage_ops(ops).expect("add");
		drop(gdd);

		let reopened = reopen(&files);
		let nodes: Vec<_> = reopened.registry().node_instances.keys().copied().collect();
		assert_eq!(nodes, [NODE], "the upstream node was stored: {stored_upstream}");
		assert!(reopened.session().hot_log().is_empty());
	}
}

#[test]
fn reopening_after_a_crash_keeps_the_finished_interactions_before_an_incomplete_one() {
	let small = |text: &str| Value::Str(text.into());
	let change = |value: Value| RegistryDelta::ChangeNodeInput {
		id: NODE,
		index: 0,
		new_input: NodeInput::Value { value, exposed: false },
	};

	// One finished, then one begun with a small value and left with a large one that was never written
	let (mut gdd, files) = document(1);
	add_node(&mut gdd);
	gdd.stage_ops([change(small("finished"))]).expect("change");
	gdd.end_interaction().expect("end");
	gdd.stage_ops([change(small("begun"))]).expect("change");
	gdd.stage_ops([change(value(1))]).expect("change");
	drop(gdd);

	let reopened = reopen(&files);
	let NodeInput::Value { value, .. } = &reopened.registry().node_instances[&NODE].inputs()[0].input else {
		panic!("the input should hold a small value")
	};
	assert_eq!(*value, small("finished"));
}

#[test]
fn reopening_keeps_another_peers_wire_to_a_node_that_has_yet_to_arrive() {
	const UPSTREAM: NodeId = NodeId(2);
	const DOWNSTREAM: NodeId = NodeId(3);
	let node = |input: NodeInput| {
		let mut node = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(1)), 1);
		node.inputs_mut()[0].input = input;
		node
	};

	let small = || NodeInput::Value {
		value: Value::Str("small".into()),
		exposed: false,
	};
	let wire = || NodeInput::Node { id: UPSTREAM, index: 0 };
	let add = |id: NodeId, input: NodeInput| RegistryDelta::AddNode { id, node: node(input) };
	let rewire = RegistryDelta::ChangeNodeInput {
		id: DOWNSTREAM,
		index: 0,
		new_input: wire(),
	};

	// The wire was drawn onto a node already there, or came along with a node that's added wired up
	let drawn = vec![add(UPSTREAM, small()), add(DOWNSTREAM, small()), rewire];
	let added = vec![add(UPSTREAM, small()), add(DOWNSTREAM, wire())];
	for (ops, is_kept) in [(drawn, true), (added, false)] {
		let (mut other, _) = document(2);
		add_node(&mut other);
		let ops = other.stage_ops(ops).expect("stage");
		let (awaited, arrived) = ops.split_first().unwrap();

		// It arrives after a drag here begins, which a crash leaves stored only in part
		let (mut gdd, files) = document(1);
		add_node(&mut gdd);
		drag(&mut gdd, 1..FRAMES);
		for op in arrived {
			gdd.apply_hot_op(op.clone()).expect("apply");
		}
		drop(gdd);

		// The document couldn't be read with a node added that way, so it's left to arrive again
		drop(reopen(&files));
		let mut reopened = reopen(&files);
		assert_eq!(current_value(&reopened), value(0), "the unfinished drag is dropped");
		assert_eq!(reopened.registry().node_instances.contains_key(&DOWNSTREAM), is_kept);

		for op in [awaited].into_iter().chain(arrived.iter().filter(|_| !is_kept)) {
			reopened.apply_hot_op(op.clone()).expect("apply");
		}
		let nodes = &reopened.registry().node_instances;
		assert!(nodes.contains_key(&UPSTREAM));
		assert_eq!(nodes[&DOWNSTREAM].inputs()[0].input, wire());
	}
}

#[test]
fn reopening_drops_another_peers_wire_to_a_node_of_this_peer_that_is_gone_for_good() {
	const ADDED: NodeId = NodeId(2);
	let (mut gdd, files) = document(1);
	add_node(&mut gdd);

	// The node's value is too large to be written before it retires, and the crash comes first
	let mut node = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(1)), 1);
	node.inputs_mut()[0].input = NodeInput::Value { value: value(1), exposed: false };
	let added = gdd.stage_ops([RegistryDelta::AddNode { id: ADDED, node }]).expect("add");

	let (mut other, _) = document(2);
	add_node(&mut other);
	for op in added {
		other.apply_hot_op(op).expect("apply");
	}
	let wire = RegistryDelta::ChangeNodeInput {
		id: NODE,
		index: 0,
		new_input: NodeInput::Node { id: ADDED, index: 0 },
	};
	for op in other.stage_ops([wire]).expect("wire") {
		gdd.apply_hot_op(op).expect("apply");
	}
	drop(gdd);

	let reopened = reopen(&files);
	assert!(!reopened.registry().node_instances.contains_key(&ADDED));
	assert_eq!(current_value(&reopened), value(0), "the wire would lead to nothing");
	assert!(reopened.session().hot_log().is_empty());
}

#[test]
fn reopening_keeps_an_unretired_node_removal_that_leaves_a_wire() {
	const REMOVED: NodeId = NodeId(2);
	let (mut gdd, files) = document(1);
	add_node(&mut gdd);
	let removed = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(1)), 1);
	let wire = RegistryDelta::ChangeNodeInput {
		id: NODE,
		index: 0,
		new_input: NodeInput::Node { id: REMOVED, index: 0 },
	};
	gdd.stage_ops([RegistryDelta::AddNode { id: REMOVED, node: removed.clone() }]).expect("add");
	gdd.stage_ops([wire]).expect("wire");
	gdd.retire_pending_interaction().expect("retire");
	gdd.stage_ops([RegistryDelta::RemoveNode { id: REMOVED, snapshot: removed }]).expect("remove");
	drop(gdd);

	let reopened = reopen(&files);
	assert!(!reopened.registry().node_instances.contains_key(&REMOVED));
	assert!(!reopened.session().hot_log().is_empty());
}

#[test]
fn opening_removes_the_blob_files_nothing_names() {
	let (mut gdd, files) = document(1);
	add_node(&mut gdd);
	drop(gdd);

	let unnamed = BlobHash::of(b"a frame of an old drag");
	let record = [&[0][..], b"a frame of an old drag"].concat();
	Container::write(&files, &GddV1Layout.blob_path(&unnamed), &record).expect("write");
	assert_eq!(blob_files(&files).len(), 2);

	let opened = reopen(&files);
	assert_eq!(blob_files(&files).len(), 1);
	assert_eq!(current_value(&opened), value(0));
}

#[test]
fn opening_rebases_a_result_stored_on_a_frame_older_versions_left_behind() {
	let (mut gdd, files) = document(1);
	add_node(&mut gdd);
	drag(&mut gdd, 1..FRAMES);
	gdd.retire_pending_interaction().expect("retire");

	let result = current_blob(&gdd);
	let result_bytes = gdd.blobs()[&result].clone();
	drop(gdd);

	let frame_bytes = b"a frame of an old drag".to_vec();
	let frame = BlobHash::of(&frame_bytes);
	Container::write(&files, &GddV1Layout.blob_path(&frame), &[&[0][..], &frame_bytes].concat()).expect("write");
	Container::write(&files, &GddV1Layout.blob_path(&result), &delta_inserting(frame, &result_bytes)).expect("write");

	assert_eq!(current_value(&reopen(&files)), value(FRAMES - 1));
	assert_eq!(blob_files(&files).len(), 2, "the frame is removed");
	assert_eq!(current_value(&reopen(&files)), value(FRAMES - 1), "the result no longer needs the frame");
}

fn delta_inserting(base: BlobHash, bytes: &[u8]) -> Vec<u8> {
	let mut record = vec![1];
	record.extend_from_slice(&<[u8; 32]>::from(&base.0));
	record.push(1);

	let mut length = bytes.len();
	while length >= 0x80 {
		record.push(length as u8 | 0x80);
		length >>= 7;
	}
	record.push(length as u8);

	record.extend_from_slice(bytes);
	record
}

#[cfg(feature = "zip")]
#[test]
fn an_export_holds_the_blobs_of_a_drag_that_has_not_retired() {
	use document_format::export::{ExportFormat, ExportOptions};

	let (mut gdd, _) = document(1);
	add_node(&mut gdd);
	drag(&mut gdd, 1..FRAMES);

	let archive = futures::executor::block_on(gdd.export_to_bytes(ExportFormat::Zip, ExportOptions::default(), &gdd, None)).expect("export");
	let unpacked = MemoryBackend::new();
	document_container::archive::open_auto(&archive, &mut AnyContainer::Memory(unpacked.clone())).expect("unpack");

	assert_eq!(current_value(&reopen(&unpacked)), value(FRAMES - 1));
}

#[cfg(feature = "network")]
mod shared {
	use super::*;
	use peer_transport::mock::MockNetwork;

	fn settle(network: &mut MockNetwork, peers: &mut [&mut GddV1]) {
		for _ in 0..16 {
			for peer in peers.iter_mut() {
				peer.poll_peers();
			}
			network.deliver_all();
		}
	}

	#[test]
	fn a_guest_that_crashes_during_the_hosts_drag_gets_it_again_and_takes_none_of_it_back() {
		let ((mut host, _), (mut guest, guest_files)) = (document(1), document(2));
		let mut network = MockNetwork::new(1);
		let (host_endpoint, guest_endpoint) = (network.endpoint(), network.endpoint());
		let (host_id, guest_id) = (host_endpoint.id(), guest_endpoint.id());
		host.share(host_endpoint, UserId(1)).expect("share");
		guest.connect(guest_endpoint, UserId(2)).expect("connect");
		network.connect(host_id);
		network.connect(guest_id);
		settle(&mut network, &mut [&mut host, &mut guest]);

		add_node(&mut host);
		settle(&mut network, &mut [&mut host, &mut guest]);
		drag(&mut host, 1..FRAMES);
		settle(&mut network, &mut [&mut host, &mut guest]);
		assert_eq!(current_value(&guest), value(FRAMES - 1));

		network.disconnect(guest_id);
		drop(guest);
		let mut guest = reopen(&guest_files);
		let guest_endpoint = network.endpoint();
		let guest_id = guest_endpoint.id();
		guest.connect(guest_endpoint, UserId(2)).expect("connect");
		network.connect(guest_id);
		settle(&mut network, &mut [&mut host, &mut guest]);

		assert_eq!(current_value(&host), value(FRAMES - 1), "the host keeps its own drag");
		assert_eq!(current_value(&guest), value(FRAMES - 1));
	}

	#[test]
	fn a_guest_that_crashes_gets_back_its_own_edits_built_on_a_node_that_was_not_stored() {
		const ADDED: NodeId = NodeId(2);
		let ((mut host, _), (mut guest, guest_files)) = (document(1), document(2));
		let mut network = MockNetwork::new(1);
		let (host_endpoint, guest_endpoint) = (network.endpoint(), network.endpoint());
		let (host_id, guest_id) = (host_endpoint.id(), guest_endpoint.id());
		host.share(host_endpoint, UserId(1)).expect("share");
		guest.connect(guest_endpoint, UserId(2)).expect("connect");
		network.connect(host_id);
		network.connect(guest_id);
		settle(&mut network, &mut [&mut host, &mut guest]);
		add_node(&mut host);
		settle(&mut network, &mut [&mut host, &mut guest]);

		// The host adds a node holding a large value, which the guest wires up and then drags a value of its own
		let mut added = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(1)), 1);
		added.inputs_mut()[0].input = NodeInput::Value { value: value(1), exposed: false };
		host.stage_ops([RegistryDelta::AddNode { id: ADDED, node: added }]).expect("add");
		settle(&mut network, &mut [&mut host, &mut guest]);
		let wire = NodeInput::Node { id: ADDED, index: 0 };
		let rewire = RegistryDelta::ChangeNodeInput {
			id: NODE,
			index: 0,
			new_input: wire.clone(),
		};
		guest.stage_ops([rewire]).expect("wire");
		guest.end_interaction().expect("end");
		settle(&mut network, &mut [&mut host, &mut guest]);

		network.disconnect(guest_id);
		drop(guest);
		drop(reopen(&guest_files));
		let mut guest = reopen(&guest_files);
		assert!(!guest.registry().node_instances.contains_key(&ADDED), "the node wasn't stored in full");
		let guest_endpoint = network.endpoint();
		let guest_id = guest_endpoint.id();
		guest.connect(guest_endpoint, UserId(2)).expect("connect");
		network.connect(guest_id);
		settle(&mut network, &mut [&mut host, &mut guest]);

		for gdd in [&host, &guest] {
			let nodes = &gdd.registry().node_instances;
			assert!(nodes.contains_key(&ADDED));
			assert_eq!(nodes[&NODE].inputs()[0].input, wire);
		}
	}

	#[test]
	fn a_guest_writes_only_the_result_of_its_drag_once_the_host_retires_it() {
		let ((mut host, host_files), (mut guest, guest_files)) = (document(1), document(2));
		let mut network = MockNetwork::new(1);
		let (host_endpoint, guest_endpoint) = (network.endpoint(), network.endpoint());
		let (host_id, guest_id) = (host_endpoint.id(), guest_endpoint.id());
		host.share(host_endpoint, UserId(1)).expect("share");
		guest.connect(guest_endpoint, UserId(2)).expect("connect");
		network.connect(host_id);
		network.connect(guest_id);
		settle(&mut network, &mut [&mut host, &mut guest]);

		add_node(&mut guest);
		drag(&mut guest, 1..FRAMES);
		settle(&mut network, &mut [&mut host, &mut guest]);
		assert!(blob_files(&guest_files).is_empty(), "a guest writes nothing before the host retires");
		assert!(blob_files(&host_files).is_empty());

		host.retire_pending_interaction().expect("retire");
		settle(&mut network, &mut [&mut host, &mut guest]);

		for (gdd, files) in [(&host, &host_files), (&guest, &guest_files)] {
			assert_eq!(blob_files(files).len(), 2);
			assert_eq!(gdd.blobs().len(), 2, "the frames between are dropped from memory");
			assert_eq!(current_value(gdd), value(FRAMES - 1));
			assert_eq!(current_value(&reopen(files)), value(FRAMES - 1));
		}
	}
}
