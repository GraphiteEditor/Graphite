use super::*;
use crate::compile::translation::IdTranslation;
use crate::ir::{IrInterner, IrTypeId};

fn list_of(element: &str) -> TypeDescription {
	TypeDescription::List(Box::new(TypeDescription::Concrete(element.to_string())))
}

fn node_with_call_argument(call_argument: TypeDescription) -> NodeDescription {
	NodeDescription {
		call_argument,
		..proto_node("Node", Vec::new())
	}
}

fn translated_call_argument(store: &mut Store, node: u64, translation: &mut IdTranslation, interner: &mut IrInterner) -> IrTypeId {
	let snapshot = store.snapshot(&NoLinks);
	let call_argument = snapshot.node(ROOT, NodeId(node)).unwrap().attributes.call_argument;
	translation.ty(call_argument, &snapshot, interner)
}

#[test]
fn equal_types_from_different_stores_translate_to_one_ir_type() {
	let mut interner = IrInterner::default();
	let mut first = Store::default();
	first.add_node(ROOT, NodeId(1), node_with_call_argument(list_of("f64"))).unwrap();
	let mut second = Store::default();
	second.add_node(ROOT, NodeId(1), node_with_call_argument(list_of("Color"))).unwrap();
	second.add_node(ROOT, NodeId(2), node_with_call_argument(list_of("f64"))).unwrap();

	let from_first = translated_call_argument(&mut first, 1, &mut IdTranslation::default(), &mut interner);
	let from_second = translated_call_argument(&mut second, 2, &mut IdTranslation::default(), &mut interner);

	assert_eq!(from_first, from_second);
}
