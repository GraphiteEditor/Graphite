use super::*;
use crate::ids::ValueSlot;

#[test]
fn adding_a_node_twice_is_rejected() {
	let mut store = Store::default();
	store.add_node(NetworkLocation::Root, NodeId(1), proto_node("Add", vec![])).unwrap();

	let result = store.add_node(NetworkLocation::Root, NodeId(1), proto_node("Add", vec![]));

	assert!(matches!(result, Err(SinkError::NodeExists { node: NodeId(1), .. })));
}

#[test]
fn a_node_in_a_missing_network_is_rejected() {
	let mut store = Store::default();
	let missing = NetworkLocation::Definition(NetworkId(7));

	let result = store.add_node(missing, NodeId(1), proto_node("Add", vec![]));

	assert!(matches!(result, Err(SinkError::NetworkMissing(location)) if location == missing));
}

#[test]
fn a_node_implemented_by_a_missing_network_is_rejected() {
	let mut store = Store::default();

	let result = store.add_node(NetworkLocation::Root, NodeId(1), network_node(NetworkId(7)));

	assert!(matches!(result, Err(SinkError::ImplementationMissing(NetworkId(7)))));
}

#[test]
fn a_rejected_node_leaves_no_values_behind() {
	let mut store = Store::default();
	let missing = NetworkLocation::Definition(NetworkId(7));
	store.add_node(missing, NodeId(1), proto_node("Add", vec![number(1.)])).unwrap_err();

	store.add_node(NetworkLocation::Root, NodeId(2), proto_node("Add", vec![number(2.)])).unwrap();

	assert_eq!(store.graph.node(NetworkLocation::Root, NodeId(2)).unwrap().inputs, [Input::Value(ValueSlot(0))]);
}

#[test]
fn replacing_a_node_frees_its_previous_values() {
	let mut store = Store::default();
	store.add_node(NetworkLocation::Root, NodeId(1), proto_node("Add", vec![number(1.)])).unwrap();

	store.replace_node(NetworkLocation::Root, NodeId(1), proto_node("Add", vec![number(2.)])).unwrap();

	assert!(store.graph.value(ValueSlot(0)).is_none());
	assert!(store.graph.value(ValueSlot(1)).is_some());
}

#[test]
fn setting_an_input_past_the_end_is_rejected() {
	let mut store = Store::default();
	store.add_node(NetworkLocation::Root, NodeId(1), proto_node("Add", vec![number(1.)])).unwrap();

	let result = store.set_input(NetworkLocation::Root, NodeId(1), 1, number(2.));

	assert!(matches!(result, Err(SinkError::InputMissing { index: 1, .. })));
}

#[test]
fn exports_are_appended_overwritten_and_removed() {
	let mut store = Store::default();

	let root_exports = |store: &Store| store.graph.network(NetworkLocation::Root).unwrap().exports.clone();

	store.set_export(NetworkLocation::Root, 0, Some(import(0))).unwrap();
	store.set_export(NetworkLocation::Root, 1, Some(import(1))).unwrap();
	assert_eq!(root_exports(&store), [Input::Import { index: 0 }, Input::Import { index: 1 }]);

	store.set_export(NetworkLocation::Root, 0, Some(import(2))).unwrap();
	assert_eq!(root_exports(&store), [Input::Import { index: 2 }, Input::Import { index: 1 }]);

	store.set_export(NetworkLocation::Root, 0, None).unwrap();
	assert_eq!(root_exports(&store), [Input::Import { index: 1 }]);
}

#[test]
fn an_export_past_the_end_is_rejected() {
	let mut store = Store::default();

	let result = store.set_export(NetworkLocation::Root, 1, Some(import(0)));

	assert!(matches!(result, Err(SinkError::ExportMissing { index: 1, .. })));
}

#[test]
fn a_network_implementing_a_node_cannot_be_removed() {
	let mut store = Store::default();
	store.add_network(NetworkId(7), PathReporting::Own).unwrap();
	store.add_node(NetworkLocation::Root, NodeId(1), network_node(NetworkId(7))).unwrap();

	let result = store.remove_network(NetworkId(7));

	assert!(matches!(result, Err(SinkError::NetworkInUse(NetworkId(7)))));
}

#[test]
fn removing_a_node_frees_its_values() {
	let mut store = Store::default();
	store.add_node(NetworkLocation::Root, NodeId(1), proto_node("Add", vec![number(1.)])).unwrap();

	store.remove_node(NetworkLocation::Root, NodeId(1)).unwrap();

	assert!(store.graph.value(ValueSlot(0)).is_none());
}
