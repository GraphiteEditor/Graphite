use super::*;
use crate::ids::{DocumentId, HashTarget, Link, ValueCell};
use crate::link::{LinkedNetwork, LinkedTargets, NoLinks};
use crate::store::value_log::VALUE_LOG_CAPACITY;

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
fn a_parameter_value_edit_leaves_the_root_hash_unchanged() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();
	let original = root_hash(&mut store);

	store.set_input(ROOT, NodeId(1), 0, number(2.)).unwrap();

	assert_eq!(root_hash(&mut store), original);
}

#[test]
fn a_same_type_value_edit_only_records_its_cell() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	let seen = generation(&mut store);

	store.set_input(ROOT, NodeId(1), 0, number(2.)).unwrap();

	assert!(store.graph.is_refreshed());
	assert_eq!(values_changed_since(&mut store, seen), Some(vec![input_cell(1, 0)]));
	assert!(!rehashed_since(&mut store, HashTarget::Node(ROOT, NodeId(1)), seen));
}

fn input_cell(node: u64, index: u32) -> ValueCell {
	ValueCell::Input {
		network: ROOT,
		node: NodeId(node),
		index,
	}
}

fn generation(store: &mut Store) -> Generation {
	store.snapshot(&NoLinks).generation()
}

fn values_changed_since(store: &mut Store, seen: Generation) -> Option<Vec<ValueCell>> {
	store.snapshot(&NoLinks).values_changed_since(seen).map(Iterator::collect)
}

fn rehashed_since(store: &mut Store, target: HashTarget, seen: Generation) -> bool {
	store.snapshot(&NoLinks).rehashed_since(target, seen)
}

#[test]
fn replacing_a_node_records_its_changed_values() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	let seen = generation(&mut store);

	store.replace_node(ROOT, NodeId(1), proto_node("Value", vec![number(2.)])).unwrap();

	assert_eq!(values_changed_since(&mut store, seen), Some(vec![input_cell(1, 0)]));
}

#[test]
fn an_export_value_edit_records_its_cell() {
	let mut store = Store::default();
	store.set_export(ROOT, 0, Some(number(1.))).unwrap();
	let seen = generation(&mut store);

	store.set_export(ROOT, 0, Some(number(2.))).unwrap();

	assert_eq!(values_changed_since(&mut store, seen), Some(vec![ValueCell::Export { network: ROOT, index: 0 }]));
}

#[test]
fn changes_up_to_the_seen_generation_are_not_reported() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.set_input(ROOT, NodeId(1), 0, number(2.)).unwrap();

	let seen = generation(&mut store);

	assert_eq!(values_changed_since(&mut store, seen), Some(Vec::new()));
	assert!(!rehashed_since(&mut store, HashTarget::Node(ROOT, NodeId(1)), seen));
}

#[test]
fn an_unchanged_value_records_no_cell() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	let seen = generation(&mut store);

	store.set_input(ROOT, NodeId(1), 0, number(1.)).unwrap();

	assert_eq!(values_changed_since(&mut store, seen), Some(Vec::new()));
}

#[test]
fn an_overflowing_value_log_asks_for_a_full_rescan() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	let seen = generation(&mut store);

	for edit in 0..=u32::try_from(VALUE_LOG_CAPACITY).unwrap() {
		store.set_input(ROOT, NodeId(1), 0, number(f64::from(edit) + 2.)).unwrap();
	}
	let current = generation(&mut store);

	assert_eq!(values_changed_since(&mut store, seen), None);
	assert_eq!(values_changed_since(&mut store, current), Some(Vec::new()));
}

#[test]
fn a_value_set_after_a_node_input_records_its_cell() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Value", vec![number(3.)])).unwrap();
	let seen = generation(&mut store);

	store.set_input(ROOT, NodeId(1), 0, reads(2)).unwrap();
	store.set_input(ROOT, NodeId(1), 0, number(2.)).unwrap();

	assert_eq!(values_changed_since(&mut store, seen), Some(vec![input_cell(1, 0)]));
}

#[test]
fn a_node_added_again_with_another_value_records_its_cell() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	let seen = generation(&mut store);

	store.remove_node(ROOT, NodeId(1)).unwrap();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(2.)])).unwrap();

	assert_eq!(values_changed_since(&mut store, seen), Some(vec![input_cell(1, 0)]));
}

#[test]
fn an_export_value_set_after_a_node_export_records_its_cell() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![])).unwrap();
	store.set_export(ROOT, 0, Some(number(1.))).unwrap();
	let seen = generation(&mut store);

	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	store.set_export(ROOT, 0, Some(number(2.))).unwrap();

	assert_eq!(values_changed_since(&mut store, seen), Some(vec![ValueCell::Export { network: ROOT, index: 0 }]));
}

#[test]
fn rewiring_an_export_to_an_equal_shaped_node_reports_the_network() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Value", vec![number(2.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let original = root_hash(&mut store);
	let seen = generation(&mut store);

	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	assert_eq!(root_hash(&mut store), original);
	assert!(rehashed_since(&mut store, HashTarget::Network(ROOT), seen));
	assert!(!rehashed_since(&mut store, HashTarget::Node(ROOT, NodeId(1)), seen));
	assert!(!rehashed_since(&mut store, HashTarget::Node(ROOT, NodeId(2)), seen));
}

#[test]
fn readding_a_node_reports_it_as_rehashed() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let seen = generation(&mut store);

	store.remove_node(ROOT, NodeId(1)).unwrap();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(5.)])).unwrap();

	assert!(rehashed_since(&mut store, HashTarget::Node(ROOT, NodeId(1)), seen));
}

#[test]
fn a_removed_node_reports_as_rehashed() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	let seen = generation(&mut store);

	store.remove_node(ROOT, NodeId(1)).unwrap();

	assert!(rehashed_since(&mut store, HashTarget::Node(ROOT, NodeId(1)), seen));
}

#[test]
fn a_same_type_edit_of_a_constant_input_is_structural() {
	let mut store = Store::default();
	let mut constant_reader = proto_node("ReadVararg", vec![number(1.)]);
	constant_reader.compile_metadata.constant_inputs = 1;
	store.add_node(ROOT, NodeId(1), constant_reader).unwrap();
	let seen = generation(&mut store);

	store.set_input(ROOT, NodeId(1), 0, number(2.)).unwrap();

	assert!(!store.graph.is_refreshed());
	assert!(rehashed_since(&mut store, HashTarget::Node(ROOT, NodeId(1)), seen));
}

#[test]
fn a_value_edit_changing_the_type_is_structural() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	root_hash(&mut store);

	store.set_input(ROOT, NodeId(1), 0, import(0)).unwrap();

	assert!(!store.graph.is_refreshed());
}

fn instance_reading_its_import_constantly(between: Option<NodeDescription>) -> Store {
	let mut store = Store::default();
	store.add_network(NetworkId(7), PathReporting::Own).unwrap();
	let read = match between {
		Some(node) => {
			store.add_node(DEFINITION, NodeId(2), node).unwrap();
			reads(2)
		}
		None => import(0),
	};
	let mut constant_reader = proto_node("ReadVararg", vec![read]);
	constant_reader.compile_metadata.constant_inputs = 1;
	store.add_node(DEFINITION, NodeId(1), constant_reader).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();

	let instance = NodeDescription {
		inputs: vec![number(1.)],
		..network_node(NetworkId(7))
	};
	store.add_node(ROOT, NodeId(3), instance).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();
	store
}

#[test]
fn a_value_an_instance_passes_to_a_constant_input_is_part_of_the_root_hash() {
	let mut forwarding = proto_node("Passthrough", vec![import(0)]);
	forwarding.compile_metadata.forwards_input = true;
	let hidden = NodeDescription {
		visible: false,
		..proto_node("Add", vec![import(0)])
	};

	for between in [None, Some(forwarding), Some(hidden)] {
		let mut store = instance_reading_its_import_constantly(between);
		let original = root_hash(&mut store);

		store.set_input(ROOT, NodeId(3), 0, number(2.)).unwrap();

		assert_ne!(root_hash(&mut store), original);
	}
}

#[test]
fn reverting_a_constant_input_value_restores_the_root_hash() {
	let mut store = Store::default();
	let mut constant_reader = proto_node("ReadVararg", vec![number(1.)]);
	constant_reader.compile_metadata.constant_inputs = 1;
	store.add_node(ROOT, NodeId(1), constant_reader).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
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
	store.add_network(NetworkId(7), PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Value", vec![number(1.)])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(1))).unwrap();
	store.add_node(ROOT, NodeId(2), network_node(NetworkId(7))).unwrap();
	let implementer = node_hash(&mut store, ROOT, 2);

	store.set_visibility(DEFINITION, NodeId(1), false).unwrap();

	assert_ne!(node_hash(&mut store, ROOT, 2), implementer);
}

#[test]
fn a_scope_injection_reaches_its_implementer() {
	let mut store = Store::default();
	store.add_network(NetworkId(7), PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("First", vec![])).unwrap();
	store.add_node(DEFINITION, NodeId(2), proto_node("Second", vec![])).unwrap();
	store.add_node(ROOT, NodeId(3), network_node(NetworkId(7))).unwrap();
	let injection = |node| ScopeInjection::Node {
		node: NodeId(node),
		ty: TypeHandle::concrete("f64"),
	};
	store.set_scope_injection(DEFINITION, "number".to_string(), Some(injection(1))).unwrap();
	let implementer = node_hash(&mut store, ROOT, 3);

	store.set_scope_injection(DEFINITION, "number".to_string(), Some(injection(2))).unwrap();

	assert_ne!(node_hash(&mut store, ROOT, 3), implementer);
}

struct FixedLinkedHash(ContentHash);

impl LinkedTargets for FixedLinkedHash {
	fn linked_network(&self, _link: Link) -> Option<LinkedNetwork> {
		Some(linked_network_with_hash(self.0))
	}
}

#[test]
fn a_changed_link_target_reaches_the_linking_node() {
	let link = Link {
		document: DocumentId(9),
		network: ROOT,
	};
	let mut store = Store::default();
	let linked = NodeDescription {
		implementation: ImplementationDescription::Linked { link, transparent: false },
		..proto_node("", vec![])
	};
	store.add_node(ROOT, NodeId(1), linked).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let original = store.snapshot(&FixedLinkedHash(ContentHash([1, 0]))).root_hash();

	let changed = store.snapshot(&FixedLinkedHash(ContentHash([2, 0]))).root_hash();
	let unchanged = store.snapshot(&FixedLinkedHash(ContentHash([2, 0]))).root_hash();

	assert_eq!(store.links().collect::<Vec<_>>(), [link]);
	assert_ne!(changed, original);
	assert_eq!(unchanged, changed);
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
fn a_cycle_hashes_the_same_in_any_insertion_order() {
	let mut forward = Store::default();
	forward.add_node(ROOT, NodeId(1), proto_node("Add", vec![reads(2)])).unwrap();
	forward.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	forward.set_export(ROOT, 0, Some(reads(1))).unwrap();

	let mut backward = Store::default();
	backward.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	backward.add_node(ROOT, NodeId(1), proto_node("Add", vec![reads(2)])).unwrap();
	backward.set_export(ROOT, 0, Some(reads(1))).unwrap();

	assert_eq!(root_hash(&mut forward), root_hash(&mut backward));
}

#[test]
fn breaking_a_cycle_by_an_edit_matches_a_store_that_never_had_it() {
	let mut edited = Store::default();
	edited.add_node(ROOT, NodeId(1), proto_node("Add", vec![reads(2)])).unwrap();
	edited.add_node(ROOT, NodeId(2), proto_node("Add", vec![import(0)])).unwrap();
	edited.set_export(ROOT, 0, Some(reads(1))).unwrap();
	root_hash(&mut edited);
	edited.set_input(ROOT, NodeId(2), 0, reads(1)).unwrap();
	root_hash(&mut edited);
	edited.set_input(ROOT, NodeId(2), 0, import(0)).unwrap();

	let mut fresh = Store::default();
	fresh.add_node(ROOT, NodeId(1), proto_node("Add", vec![reads(2)])).unwrap();
	fresh.add_node(ROOT, NodeId(2), proto_node("Add", vec![import(0)])).unwrap();
	fresh.set_export(ROOT, 0, Some(reads(1))).unwrap();

	assert_eq!(root_hash(&mut edited), root_hash(&mut fresh));
}

#[test]
fn only_nodes_downstream_of_a_cycle_hash_as_the_cycle() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Add", vec![reads(2), reads(3)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Upstream", vec![])).unwrap();
	store.add_node(ROOT, NodeId(4), proto_node("Downstream", vec![reads(1)])).unwrap();

	let cycle_member = node_hash(&mut store, ROOT, 1);

	assert_eq!(node_hash(&mut store, ROOT, 4), cycle_member);
	assert_ne!(node_hash(&mut store, ROOT, 3), cycle_member);
}

#[test]
fn a_node_linking_to_a_cycle_hashes_as_the_cycle() {
	let link = Link {
		document: DocumentId(9),
		network: ROOT,
	};
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Add", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1)])).unwrap();
	let cycle_member = node_hash(&mut store, ROOT, 1);
	let linked = NodeDescription {
		implementation: ImplementationDescription::Linked { link, transparent: false },
		..proto_node("", vec![])
	};
	store.add_node(ROOT, NodeId(3), linked).unwrap();

	let snapshot = store.snapshot(&FixedLinkedHash(cycle_member));

	assert_eq!(snapshot.store.graph.node(ROOT, NodeId(3)).unwrap().cone_hash, Some(cycle_member));
}

#[test]
fn readding_a_linking_node_after_its_target_changed_uses_the_new_target() {
	let link = Link {
		document: DocumentId(9),
		network: ROOT,
	};
	let linked = || NodeDescription {
		implementation: ImplementationDescription::Linked { link, transparent: false },
		..proto_node("", vec![])
	};
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), linked()).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	store.snapshot(&FixedLinkedHash(ContentHash([1, 0])));

	store.remove_node(ROOT, NodeId(1)).unwrap();
	store.snapshot(&FixedLinkedHash(ContentHash([1, 0])));
	store.add_node(ROOT, NodeId(1), linked()).unwrap();
	let readded = store.snapshot(&FixedLinkedHash(ContentHash([2, 0]))).root_hash();

	let mut fresh = Store::default();
	fresh.add_node(ROOT, NodeId(1), linked()).unwrap();
	fresh.set_export(ROOT, 0, Some(reads(1))).unwrap();

	assert_eq!(readded, fresh.snapshot(&FixedLinkedHash(ContentHash([2, 0]))).root_hash());
}

#[test]
fn reverting_an_edit_next_to_a_cycle_restores_the_root_hash() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Add", vec![reads(2)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Add", vec![reads(1), reads(3)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Value", vec![])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let original = root_hash(&mut store);

	store.set_visibility(ROOT, NodeId(3), false).unwrap();
	root_hash(&mut store);
	store.set_visibility(ROOT, NodeId(3), true).unwrap();

	assert_eq!(root_hash(&mut store), original);
}
