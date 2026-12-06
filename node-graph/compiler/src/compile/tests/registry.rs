use super::*;
use crate::compile::registry::AdapterEdge;
use crate::registry::{AdapterDescription, AdapterKind, NodeMetadataDescription};

fn item(element: &str) -> TypeDescription {
	TypeDescription::Item(Box::new(concrete(element)))
}

fn adapter_row(identifier: &str, from: TypeDescription, to: TypeDescription) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: concrete("Context"),
		inputs: vec![context_function(from)],
		output: to,
	}
}

fn adapter_node(identifier: &str, kind: AdapterKind) -> NodeMetadataDescription {
	NodeMetadataDescription {
		identifier: identifier.to_string(),
		compile_metadata: CompileMetadataDescription::default(),
		adapter: Some(AdapterDescription { kind, secondary_inputs: Vec::new() }),
	}
}

fn edges_from(cache: &mut CompileCache, wire: &TypeDescription) -> Vec<(AdapterKind, String)> {
	let wire = cache.builder.interner_mut().intern_description(wire);
	let edges: Vec<AdapterEdge> = cache.registry.adapter_edges_from(wire).to_vec();
	edges.into_iter().map(|edge| (edge.kind, cache.builder.interner().identifier(edge.identifier).to_string())).collect()
}

fn lossy_by_conversion(cache: &mut CompileCache, wire: &TypeDescription) -> Vec<(String, bool)> {
	let wire = cache.builder.interner_mut().intern_description(wire);
	let mut conversions: Vec<(String, bool)> = cache
		.registry
		.adapter_edges_from(wire)
		.iter()
		.map(|edge| (cache.builder.interner().identifier(edge.identifier).to_string(), edge.lossy))
		.collect();
	conversions.sort();
	conversions
}

#[test]
fn conversions_on_a_cycle_are_lossy_and_others_lose_purity() {
	let mut cache = CompileCache::new(&RegistryDescription {
		context: concrete("Context"),
		signatures: vec![
			adapter_row("Truncate", item("f64"), item("i64")),
			adapter_row("Widen", item("i64"), item("f64")),
			adapter_row("Format", item("f64"), item("String")),
		],
		nodes: ["Truncate", "Widen", "Format"].map(|identifier| adapter_node(identifier, AdapterKind::Conversion)).into(),
		nullification: None,
		global_injections: Vec::new(),
	});

	assert_eq!(lossy_by_conversion(&mut cache, &item("f64")), [("Format".to_string(), false), ("Truncate".to_string(), true)]);
	assert_eq!(lossy_by_conversion(&mut cache, &item("i64")), [("Widen".to_string(), true)]);
}

#[test]
fn adapter_rows_are_indexed_by_the_wire_they_adapt() {
	let mut cache = CompileCache::new(&RegistryDescription {
		context: concrete("Context"),
		signatures: vec![
			adapter_row("ToText", item("f64"), item("String")),
			adapter_row("ToText", item("String"), item("String")),
			adapter_row("Raise", item("f64"), TypeDescription::List(Box::new(concrete("f64")))),
			adapter_row("Ordinary", item("f64"), item("Color")),
		],
		nodes: vec![adapter_node("ToText", AdapterKind::Conversion), adapter_node("Raise", AdapterKind::Rank)],
		nullification: None,
		global_injections: Vec::new(),
	});

	let mut from_number = edges_from(&mut cache, &item("f64"));
	from_number.sort_by(|first, second| first.1.cmp(&second.1));

	assert_eq!(from_number, [(AdapterKind::Rank, "Raise".to_string()), (AdapterKind::Conversion, "ToText".to_string())]);
	assert_eq!(edges_from(&mut cache, &item("String")), []);
}
