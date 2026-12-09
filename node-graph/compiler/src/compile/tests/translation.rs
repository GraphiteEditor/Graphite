use super::*;
use crate::types::TypeHandle;

fn list_of(element: &str) -> TypeDescription {
	TypeDescription::List(Box::new(TypeDescription::Concrete(element.to_string())))
}

fn node_with_call_argument(call_argument: TypeDescription) -> NodeDescription {
	NodeDescription {
		call_argument,
		..proto_node("Node", Vec::new())
	}
}

fn call_argument(store: &mut Store, node: u64) -> TypeHandle {
	let snapshot = store.snapshot(&NoLinks);
	snapshot.node(ROOT, NodeId(node)).unwrap().attributes.call_argument
}

#[test]
fn equal_types_from_different_stores_share_one_handle() {
	let mut first = Store::default();
	first.add_node(ROOT, NodeId(1), node_with_call_argument(list_of("f64"))).unwrap();
	let mut second = Store::default();
	second.add_node(ROOT, NodeId(1), node_with_call_argument(list_of("Color"))).unwrap();
	second.add_node(ROOT, NodeId(2), node_with_call_argument(list_of("f64"))).unwrap();

	assert_eq!(call_argument(&mut first, 1), call_argument(&mut second, 2));
	assert_ne!(call_argument(&mut second, 1), call_argument(&mut second, 2));
}
