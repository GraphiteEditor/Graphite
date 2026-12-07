use super::*;
use crate::compile::{CompileError, CompileErrorKind, InstancePathId};
use crate::description::Reflection;
use crate::registry::{NodeMetadataDescription, NullificationDescription, ReflectedSource};

const MEMOIZE: &str = "Memoize";
const CONTEXT_MODIFICATION: &str = "ContextModification";

fn generic_function(name: &str) -> TypeDescription {
	context_function(TypeDescription::Generic(name.to_string()))
}

fn wrapper_signatures() -> [SignatureDescription; 2] {
	[
		SignatureDescription {
			identifier: MEMOIZE.to_string(),
			call_argument: concrete("Context"),
			inputs: vec![generic_function("T")],
			output: TypeDescription::Generic("T".to_string()),
		},
		SignatureDescription {
			identifier: CONTEXT_MODIFICATION.to_string(),
			call_argument: concrete("Context"),
			inputs: vec![generic_function("T"), context_function(concrete("Modification"))],
			output: TypeDescription::Generic("T".to_string()),
		},
	]
}

fn modification(features: &[&str], _sources: &[ReflectedSource]) -> ValueDescription {
	let features = features.join(",");
	ValueDescription {
		ty: concrete("Modification"),
		hash: ContentHash::of(&features),
		payload: Arc::new(features),
		constant: None,
	}
}

fn reading(identifier: &str, metadata: CompileMetadataDescription) -> NodeMetadataDescription {
	NodeMetadataDescription {
		identifier: identifier.to_string(),
		compile_metadata: metadata,
		adapter: None,
	}
}

fn nullifying_registry(with_wrapper_signatures: bool) -> RegistryDescription {
	let mut registry = test_registry();
	registry.signatures.extend((0..=2).map(|input_count| generic_signature("Indexed", input_count)));
	if with_wrapper_signatures {
		registry.signatures.extend(wrapper_signatures());
	}

	let names = |name: &str| vec![name.to_string()];
	registry.nodes = vec![
		reading(
			"Source",
			CompileMetadataDescription {
				reads: names("footprint"),
				..Default::default()
			},
		),
		reading(
			"Indexed",
			CompileMetadataDescription {
				reads: names("index"),
				..Default::default()
			},
		),
		reading(
			"Offset",
			CompileMetadataDescription {
				binds: names("footprint"),
				..Default::default()
			},
		),
	];
	registry.nullification = Some(NullificationDescription {
		memoize: MEMOIZE.to_string(),
		context_modification: CONTEXT_MODIFICATION.to_string(),
		modification: Arc::new(modification),
	});
	registry
}

#[derive(Debug, PartialEq)]
enum Read {
	Direct(String),
	Nullified { memoized: String, kept_features: String },
	Value,
}

fn read(compiled: &CompiledGraph, input: IrNodeId) -> Read {
	let Some(identifier) = proto_identifier(compiled, input) else { return Read::Value };
	if identifier != CONTEXT_MODIFICATION {
		return Read::Direct(identifier.to_string());
	}

	let [memoize, modification] = compiled.inputs(input) else {
		panic!("the nullification reads the memoized input and the modification")
	};
	assert_eq!(proto_identifier(compiled, *memoize), Some(MEMOIZE));
	let IrNodeKind::Constant(constant) = compiled.node(*modification).kind else {
		panic!("the modification is a constant")
	};
	Read::Nullified {
		memoized: proto_identifier(compiled, compiled.inputs(*memoize)[0]).unwrap().to_string(),
		kept_features: compiled.constant(constant).downcast_ref::<String>().unwrap().clone(),
	}
}

fn exported_reads(store: &mut Store, registry: &RegistryDescription) -> Vec<Read> {
	compiled_with(store, &mut CompileCache::new(registry), |compiled| {
		assert_eq!(compiled.errors, []);
		let export = compiled.exports[0].unwrap();
		compiled.inputs(export).iter().map(|&input| read(compiled, input)).collect()
	})
}

fn double_reading(inputs: &[(u64, &str)]) -> Store {
	let mut store = Store::default();
	for &(id, identifier) in inputs {
		store.add_node(ROOT, NodeId(id), proto_node(identifier, vec![])).unwrap();
	}
	store.add_node(ROOT, NodeId(9), proto_node("Double", inputs.iter().map(|&(id, _)| reads(id)).collect())).unwrap();
	store.set_export(ROOT, 0, Some(reads(9))).unwrap();
	store
}

fn nullified(memoized: &str, kept_features: &str) -> Read {
	Read::Nullified {
		memoized: memoized.to_string(),
		kept_features: kept_features.to_string(),
	}
}

#[test]
fn only_the_branch_depending_on_less_is_nullified() {
	let reads = exported_reads(&mut double_reading(&[(1, "Source"), (2, "Number")]), &nullifying_registry(true));

	assert_eq!(reads, [Read::Direct("Source".to_string()), nullified("Number", "")]);
}

#[test]
fn each_branch_keeps_only_the_features_it_depends_on() {
	let reads = exported_reads(&mut double_reading(&[(1, "Source"), (2, "Indexed")]), &nullifying_registry(true));

	assert_eq!(reads, [nullified("Source", "footprint"), nullified("Indexed", "index")]);
}

#[test]
fn an_input_is_nullified_where_its_reader_introduces_a_feature() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Number", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Source", vec![reads(1)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let reads = exported_reads(&mut store, &nullifying_registry(true));

	assert_eq!(reads, [nullified("Number", "")]);
}

#[test]
fn a_node_supplying_a_feature_its_inputs_read_is_read_through_a_nullification() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Offset", vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Double", vec![reads(2)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();

	let reads = exported_reads(&mut store, &nullifying_registry(true));

	assert_eq!(reads, [nullified("Offset", "")]);
}

#[test]
fn values_are_never_nullified() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Double", vec![reads(1), number(1.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let reads = exported_reads(&mut store, &nullifying_registry(true));

	assert_eq!(reads, [Read::Direct("Source".to_string()), Read::Value]);
}

fn context_dependencies() -> InputDescription {
	InputDescription::Reflection {
		reflection: Reflection::ContextDependencies,
		ty: concrete("Modification"),
	}
}

#[test]
fn a_placed_nullification_reflects_the_dependencies_of_what_it_reads_and_is_not_wrapped_again() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node(MEMOIZE, vec![reads(1)])).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node(CONTEXT_MODIFICATION, vec![reads(2), context_dependencies()])).unwrap();
	store.set_export(ROOT, 0, Some(reads(3))).unwrap();

	let exported = compiled_with(&mut store, &mut CompileCache::new(&nullifying_registry(true)), |compiled| {
		assert_eq!(compiled.errors, []);
		read(compiled, compiled.exports[0].unwrap())
	});

	assert_eq!(exported, nullified("Source", "footprint"));
}

#[test]
fn the_reflected_dependencies_include_the_reads_of_the_reading_node() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(2), proto_node("Indexed", vec![reads(1), context_dependencies()])).unwrap();
	store.set_export(ROOT, 0, Some(reads(2))).unwrap();

	let reflected = compiled_with(&mut store, &mut CompileCache::new(&nullifying_registry(true)), |compiled| {
		assert_eq!(compiled.errors, []);
		let IrNodeKind::Constant(constant) = compiled.node(compiled.inputs(compiled.exports[0].unwrap())[1]).kind else {
			panic!("the reflected dependencies are a constant")
		};
		compiled.constant(constant).downcast_ref::<String>().unwrap().clone()
	});

	assert_eq!(reflected, "footprint,index");
}

#[test]
fn a_nullification_without_an_implementation_is_reported_on_the_reader() {
	let mut store = double_reading(&[(1, "Source"), (2, "Number")]);

	let errors = compiled_with(&mut store, &mut CompileCache::new(&nullifying_registry(false)), |compiled| compiled.errors.clone());

	assert_eq!(
		errors,
		[CompileError {
			document: DOCUMENT,
			instance: InstancePathId::ROOT,
			network: ROOT,
			reading_node: Some(NodeId(9)),
			kind: CompileErrorKind::NoNullificationImplementation,
		}]
	);
}
