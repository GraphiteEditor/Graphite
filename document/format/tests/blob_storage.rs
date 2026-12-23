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
