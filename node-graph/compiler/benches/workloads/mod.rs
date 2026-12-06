use graphene_compiler::Store;
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, TypeDescription, ValueDescription};
use graphene_compiler::ids::{DocumentId, NetworkId, NetworkLocation, NodeId};
use graphene_compiler::registry::{AdapterDescription, AdapterKind, NodeMetadataDescription, RegistryDescription, SignatureDescription};
use graphene_compiler::sink::GraphSink;
use std::sync::Arc;

pub const DOCUMENT: DocumentId = DocumentId(0);
pub const DEFINITION_LENGTH: u64 = 64;

const ROOT: NetworkLocation = NetworkLocation::Root;
const DEFINITION_ID: NetworkId = NetworkId(1);
const DEFINITION: NetworkLocation = NetworkLocation::Definition(DEFINITION_ID);

pub struct Workload {
	pub name: String,
	pub lowered_nodes: u64,
	pub store: Store,
}

impl Workload {
	pub fn chain(length: u64) -> Self {
		Self {
			name: format!("chain {length}"),
			lowered_nodes: length,
			store: chain(length, "f64"),
		}
	}

	pub fn adapted_chain(length: u64) -> Self {
		Self {
			name: format!("adapted chain {length}"),
			lowered_nodes: length,
			store: chain(length, "String"),
		}
	}

	pub fn lattice(side: u64) -> Self {
		Self {
			name: format!("lattice {side}x{side}"),
			lowered_nodes: side * side,
			store: lattice(side, side),
		}
	}

	pub fn instances(count: u64) -> Self {
		Self {
			name: format!("instances {count}x{DEFINITION_LENGTH}"),
			lowered_nodes: count * (DEFINITION_LENGTH + 1),
			store: instances(count),
		}
	}
}

pub fn registry() -> RegistryDescription {
	RegistryDescription {
		context: concrete("Context"),
		signatures: vec![
			signature("Combine", vec![wire(item("f64")), wire(item("f64"))], item("f64")),
			signature("Offset", vec![wire(item("f64")), wire(item("f64"))], item("f64")),
			signature("Parse", vec![wire(item("String"))], item("f64")),
		],
		nodes: vec![NodeMetadataDescription {
			identifier: "Parse".to_string(),
			compile_metadata: CompileMetadataDescription::default(),
			adapter: Some(AdapterDescription {
				kind: AdapterKind::Conversion,
				secondary_inputs: Vec::new(),
			}),
		}],
		nullification: None,
	}
}

fn concrete(name: &str) -> TypeDescription {
	TypeDescription::Concrete(name.to_string())
}

fn item(element: &str) -> TypeDescription {
	TypeDescription::Item(Box::new(concrete(element)))
}

fn wire(output: TypeDescription) -> TypeDescription {
	TypeDescription::Function {
		argument: Box::new(concrete("Context")),
		output: Box::new(output),
	}
}

fn signature(identifier: &str, inputs: Vec<TypeDescription>, output: TypeDescription) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: concrete("Context"),
		inputs,
		output,
	}
}

fn value(ty: TypeDescription, content: u64) -> InputDescription {
	InputDescription::Value(ValueDescription {
		ty,
		hash: ContentHash([content, 0]),
		payload: Arc::new(content),
		constant: None,
	})
}

fn reads(node: u64) -> InputDescription {
	InputDescription::Node { node: NodeId(node), output: 0 }
}

fn node(implementation: ImplementationDescription, inputs: Vec<InputDescription>) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs,
		call_argument: concrete("Context"),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn proto(identifier: &str, inputs: Vec<InputDescription>) -> NodeDescription {
	node(ImplementationDescription::ProtoNode(identifier.to_string()), inputs)
}

fn previous_or_value(index: u64) -> InputDescription {
	if index == 0 { value(item("f64"), 0) } else { reads(index - 1) }
}

fn chain(length: u64, offset_type: &str) -> Store {
	let mut store = Store::default();
	for index in 0..length {
		let offset = value(item(offset_type), index);
		store.add_node(ROOT, NodeId(index), proto("Offset", vec![previous_or_value(index), offset])).unwrap();
	}
	store.set_export(ROOT, 0, Some(reads(length - 1))).unwrap();
	store
}

fn lattice(width: u64, depth: u64) -> Store {
	let mut store = Store::default();
	let id = |layer: u64, column: u64| layer * width + column;
	for column in 0..width {
		store
			.add_node(ROOT, NodeId(id(0, column)), proto("Offset", vec![value(item("f64"), column), value(item("f64"), 1)]))
			.unwrap();
	}
	for layer in 1..depth {
		for column in 0..width {
			let inputs = vec![reads(id(layer - 1, column)), reads(id(layer - 1, (column + 1) % width))];
			store.add_node(ROOT, NodeId(id(layer, column)), proto("Combine", inputs)).unwrap();
		}
	}
	for column in 0..width {
		store.set_export(ROOT, u32::try_from(column).unwrap(), Some(reads(id(depth - 1, column)))).unwrap();
	}
	store
}

fn instances(count: u64) -> Store {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID).unwrap();
	for index in 0..DEFINITION_LENGTH {
		let previous = if index == 0 { InputDescription::Import { index: 0 } } else { reads(index - 1) };
		store.add_node(DEFINITION, NodeId(index), proto("Offset", vec![previous, value(item("f64"), index)])).unwrap();
	}
	store.set_export(DEFINITION, 0, Some(reads(DEFINITION_LENGTH - 1))).unwrap();

	for instance in 0..count {
		let id = DEFINITION_LENGTH + instance;
		let input = if instance == 0 { value(item("f64"), 0) } else { reads(id - 1) };
		store.add_node(ROOT, NodeId(id), node(ImplementationDescription::Network(DEFINITION_ID), vec![input])).unwrap();
	}
	store.set_export(ROOT, 0, Some(reads(DEFINITION_LENGTH + count - 1))).unwrap();
	store
}
