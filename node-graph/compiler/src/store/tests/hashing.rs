use super::*;
use crate::ids::{DocumentId, Link};
use crate::link::{LinkedHashes, NoLinks};

const ROOT: NetworkLocation = NetworkLocation::Root;
const DEFINITION: NetworkLocation = NetworkLocation::Definition(NetworkId(7));

fn root_hash(store: &mut Store) -> ContentHash {
	store.snapshot(&NoLinks).root_hash()
}

fn node_hash(store: &mut Store, location: NetworkLocation, id: u64) -> ContentHash {
	store.snapshot(&NoLinks).store.graph.node(location, NodeId(id)).unwrap().cone_hash.unwrap()
}

#[test]
fn identical_content_hashes_identically_in_any_insertion_order() {
	let mut forward = Store::default();
	forward.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	forward.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	forward.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let mut backward = Store::default();
	backward.set_export(ROOT, 0, Some(reads(2))).unwrap();
	backward.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	backward.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();

	assert_eq!(root_hash(&mut forward), root_hash(&mut backward));
}

#[test]
fn reverting_a_value_restores_the_root_hash() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	let original = root_hash(&mut store);

	store.set_input(ROOT, NodeId(1), 0, number(2.)).unwrap();
	let edited = root_hash(&mut store);
	store.set_input(ROOT, NodeId(1), 0, number(1.)).unwrap();
	let reverted = root_hash(&mut store);

	assert_ne!(edited, original);
	assert_eq!(reverted, original);
}

#[test]
fn an_edit_leaves_upstream_hashes_unchanged() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	let upstream = node_hash(&mut store, ROOT, 1);
	let downstream = node_hash(&mut store, ROOT, 2);

	store.set_visibility(ROOT, NodeId(2), false).unwrap();

	assert_eq!(node_hash(&mut store, ROOT, 1), upstream);
	assert_ne!(node_hash(&mut store, ROOT, 2), downstream);
}

#[test]
fn an_edit_inside_a_definition_reaches_its_implementer() {
	let mut store = Store::default();
	store.add_network(NetworkId(7)).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), network_node(NetworkId(7))).unwrap();
	let implementer = node_hash(&mut store, ROOT, 2);

	store.set_input(DEFINITION, NodeId(1), 0, number(2.)).unwrap();

	assert_ne!(node_hash(&mut store, ROOT, 2), implementer);
}

#[test]
fn a_scope_injection_reaches_its_implementer() {
	let mut store = Store::default();
	store.add_network(NetworkId(7)).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.add_node(DEFINITION, NodeId(2), proto_node("Value", vec![number(2.)])).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(NetworkId(7))).unwrap();
	let injection = |node| ScopeInjection {
		node: NodeId(node),
		ty: TypeDescription::Concrete("f64".to_string()),
	};
	store.set_scope_injection(DEFINITION, "number".to_string(), Some(injection(1))).unwrap();
	let implementer = node_hash(&mut store, ROOT, 3);

	store.set_scope_injection(DEFINITION, "number".to_string(), Some(injection(2))).unwrap();

	assert_ne!(node_hash(&mut store, ROOT, 3), implementer);
}

struct FixedLinkedHash(ContentHash);

impl LinkedHashes for FixedLinkedHash {
	fn network_hash(&self, _link: Link) -> Option<ContentHash> {
		Some(self.0)
	}
}

#[test]
fn a_changed_link_target_reaches_the_linking_node_once_announced() {
	let link = Link {
		document: DocumentId(9),
		network: ROOT,
	};
	let mut store = Store::default();
	let linked = NodeDescription {
		implementation: ImplementationDescription::Linked(link),
		..proto_node("", vec![])
	};
	store.add_node(ROOT, NodeId(1), linked).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let original = store.snapshot(&FixedLinkedHash(ContentHash([1, 0]))).root_hash();

	let unannounced = store.snapshot(&FixedLinkedHash(ContentHash([2, 0]))).root_hash();
	store.link_target_changed(link);
	let announced = store.snapshot(&FixedLinkedHash(ContentHash([2, 0]))).root_hash();

	assert_eq!(store.links().collect::<Vec<_>>(), [link]);
	assert_eq!(unannounced, original);
	assert_ne!(announced, original);
}

#[test]
fn adding_a_missing_upstream_node_changes_its_consumer() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	let dangling = node_hash(&mut store, ROOT, 2);

	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();

	assert_ne!(node_hash(&mut store, ROOT, 2), dangling);
}

#[test]
fn a_cycle_settles_to_a_hash() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Add", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();

	root_hash(&mut store);
}
