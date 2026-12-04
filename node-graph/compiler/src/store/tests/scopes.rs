use super::*;
use crate::link::NoLinks;

const ROOT: NetworkLocation = NetworkLocation::Root;
const PARENT_ID: NetworkId = NetworkId(7);
const PARENT: NetworkLocation = NetworkLocation::Definition(PARENT_ID);
const CHILD_ID: NetworkId = NetworkId(8);
const CHILD: NetworkLocation = NetworkLocation::Definition(CHILD_ID);
const GRANDCHILD_ID: NetworkId = NetworkId(9);
const GRANDCHILD: NetworkLocation = NetworkLocation::Definition(GRANDCHILD_ID);

fn scope(key: &str) -> InputDescription {
	InputDescription::Scope(key.to_string())
}

fn injection(node: u64) -> ScopeInjection {
	ScopeInjection {
		node: NodeId(node),
		ty: TypeDescription::Concrete("f64".to_string()),
	}
}

fn node_hash(store: &mut Store, location: NetworkLocation, id: u64) -> ContentHash {
	store.snapshot(&NoLinks).store.graph.node(location, NodeId(id)).unwrap().cone_hash.unwrap()
}

fn free_scope_keys(store: &mut Store, location: NetworkLocation) -> Vec<String> {
	let snapshot = store.snapshot(&NoLinks);
	let network = snapshot.store.graph.network(location).unwrap();
	network.free_scope_keys.iter().map(|&key| snapshot.identifier(key).to_string()).collect()
}

fn instance_of(location: NetworkLocation, node: u64, definition: NetworkId, store: &mut Store) {
	store.add_node(location, NodeId(node), network_node(definition)).unwrap();
	store.set_export(location, 0, Some(reads(node))).unwrap();
}

fn store_with_reader_below_parent(reader_location: NetworkLocation) -> Store {
	let mut store = Store::default();
	for id in [GRANDCHILD_ID, CHILD_ID, PARENT_ID] {
		store.add_network(id).unwrap();
	}

	store.add_node(reader_location, NodeId(1), proto_node("Reader", vec![scope("number")])).unwrap();
	store.set_export(reader_location, 0, Some(reads(1))).unwrap();
	if reader_location == GRANDCHILD {
		instance_of(CHILD, 2, GRANDCHILD_ID, &mut store);
	}
	instance_of(PARENT, 3, CHILD_ID, &mut store);
	instance_of(ROOT, 4, PARENT_ID, &mut store);

	store.add_node(ROOT, NodeId(5), proto_node("RootNumber", vec![])).unwrap();
	store.set_scope_injection(ROOT, "number".to_string(), Some(injection(5))).unwrap();
	store.add_node(PARENT, NodeId(6), proto_node("ParentNumber", vec![])).unwrap();
	store
}

#[test]
fn editing_an_injected_node_rehashes_its_readers() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Number", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Reader", vec![scope("number")])).unwrap();
	store.set_scope_injection(ROOT, "number".to_string(), Some(injection(1))).unwrap();
	let reader = node_hash(&mut store, ROOT, 2);

	store.set_visibility(ROOT, NodeId(1), false).unwrap();

	assert_ne!(node_hash(&mut store, ROOT, 2), reader);
}

#[test]
fn free_scope_keys_pass_through_networks_without_the_injection() {
	let mut store = store_with_reader_below_parent(GRANDCHILD);

	assert_eq!(free_scope_keys(&mut store, GRANDCHILD), ["number"]);
	assert_eq!(free_scope_keys(&mut store, CHILD), ["number"]);
	assert_eq!(free_scope_keys(&mut store, PARENT), ["number"]);
	assert_eq!(free_scope_keys(&mut store, ROOT), Vec::<String>::new());
}

#[test]
fn an_injection_added_to_the_parent_rebinds_a_reader_one_level_down() {
	rebinding_to_the_parent_injection_and_back(CHILD);
}

#[test]
fn an_injection_added_to_the_parent_rebinds_a_reader_two_levels_down() {
	rebinding_to_the_parent_injection_and_back(GRANDCHILD);
}

fn rebinding_to_the_parent_injection_and_back(reader_location: NetworkLocation) {
	let mut store = store_with_reader_below_parent(reader_location);
	let root_bound = node_hash(&mut store, PARENT, 3);
	let root_hash = store.snapshot(&NoLinks).root_hash();

	store.set_scope_injection(PARENT, "number".to_string(), Some(injection(6))).unwrap();
	let parent_bound = node_hash(&mut store, PARENT, 3);

	assert_ne!(parent_bound, root_bound);
	assert_eq!(free_scope_keys(&mut store, PARENT), Vec::<String>::new());

	store.set_scope_injection(PARENT, "number".to_string(), None).unwrap();

	assert_eq!(node_hash(&mut store, PARENT, 3), root_bound);
	assert_eq!(free_scope_keys(&mut store, PARENT), ["number"]);
	assert_eq!(store.snapshot(&NoLinks).root_hash(), root_hash);
}

#[test]
fn editing_the_parent_injection_rehashes_the_instance_reading_it() {
	let mut store = store_with_reader_below_parent(GRANDCHILD);
	store.set_scope_injection(PARENT, "number".to_string(), Some(injection(6))).unwrap();
	let instance = node_hash(&mut store, PARENT, 3);

	store.set_visibility(PARENT, NodeId(6), false).unwrap();

	assert_ne!(node_hash(&mut store, PARENT, 3), instance);
}

#[test]
fn a_reader_added_deep_inside_reaches_the_free_keys_of_every_enclosing_network() {
	let mut store = store_with_reader_below_parent(GRANDCHILD);
	store.remove_node(GRANDCHILD, NodeId(1)).unwrap();
	store.set_export(GRANDCHILD, 0, None).unwrap();
	assert_eq!(free_scope_keys(&mut store, PARENT), Vec::<String>::new());

	store.add_node(GRANDCHILD, NodeId(1), proto_node("Reader", vec![scope("number")])).unwrap();

	assert_eq!(free_scope_keys(&mut store, PARENT), ["number"]);
}

#[test]
fn a_network_containing_itself_settles_its_free_keys() {
	let mut store = Store::default();
	store.add_network(PARENT_ID).unwrap();
	store.add_node(PARENT, NodeId(1), network_node(PARENT_ID)).unwrap();
	store.add_node(PARENT, NodeId(2), proto_node("Reader", vec![scope("number")])).unwrap();
	assert_eq!(free_scope_keys(&mut store, PARENT), ["number"]);

	store.remove_node(PARENT, NodeId(2)).unwrap();

	assert_eq!(free_scope_keys(&mut store, PARENT), Vec::<String>::new());
}
