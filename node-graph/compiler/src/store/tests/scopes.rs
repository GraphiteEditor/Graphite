use super::*;
use crate::link::NoLinks;

const ROOT: NetworkLocation = NetworkLocation::Root;

fn injection(node: u64) -> ScopeInjection {
	ScopeInjection {
		node: NodeId(node),
		ty: TypeDescription::Concrete("f64".to_string()),
	}
}

fn store_injecting_node_2() -> Store {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![number(1.)])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Number", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Unrelated", vec![number(1.)])).unwrap();
	store.set_scope_injection(ROOT, "number".to_string(), Some(injection(2))).unwrap();
	store
}

fn injections_changed_since_last_snapshot(store: &mut Store, edit: impl FnOnce(&mut Store)) -> bool {
	let seen = store.snapshot(&NoLinks).injections_changed_at();
	edit(store);
	store.snapshot(&NoLinks).injections_changed_at() > seen
}

#[test]
fn setting_or_removing_an_injection_marks_injections_changed() {
	let mut store = store_injecting_node_2();

	let retargeted = injections_changed_since_last_snapshot(&mut store, |store| store.set_scope_injection(ROOT, "number".to_string(), Some(injection(3))).unwrap());
	let removed = injections_changed_since_last_snapshot(&mut store, |store| store.set_scope_injection(ROOT, "number".to_string(), None).unwrap());

	assert!(retargeted);
	assert!(removed);
}

#[test]
fn editing_the_cone_of_an_injected_node_marks_injections_changed() {
	let mut store = store_injecting_node_2();

	assert!(injections_changed_since_last_snapshot(&mut store, |store| store.set_visibility(ROOT, NodeId(1), false).unwrap()));
	assert!(injections_changed_since_last_snapshot(&mut store, |store| store.remove_node(ROOT, NodeId(2)).unwrap()));
}

#[test]
fn value_edits_and_unrelated_edits_leave_injections_unchanged() {
	let mut store = store_injecting_node_2();

	assert!(!injections_changed_since_last_snapshot(&mut store, |store| store.set_input(ROOT, NodeId(1), 0, number(2.)).unwrap()));
	assert!(!injections_changed_since_last_snapshot(&mut store, |store| store.set_visibility(ROOT, NodeId(3), false).unwrap()));
}
