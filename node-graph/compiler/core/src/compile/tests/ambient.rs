use super::*;
use crate::compile::{CompileError, CompileErrorKind};
use crate::description::{Reflection, ScopeInjection};
use crate::registry::{AdapterDescription, AdapterKind, ImplicitInputDescription, NodeMetadataDescription};

fn item(element: &str) -> TypeHandle {
	TypeHandle::item(concrete(element))
}

fn signature(identifier: &str, inputs: Vec<TypeHandle>, output: TypeHandle) -> SignatureDescription {
	SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: concrete("Context"),
		inputs: inputs.into_iter().map(context_function).collect(),
		output,
	}
}

fn item_number(value: f64) -> ValueDescription {
	ValueDescription {
		ty: item("f64"),
		hash: ContentHash([value.to_bits(), 1]),
		payload: Arc::new(value),
		constant: None,
	}
}

fn ambient_cache() -> CompileCache {
	let upload = NodeMetadataDescription {
		identifier: "Upload".to_string(),
		compile_metadata: CompileMetadataDescription::default(),
		adapter: Some(AdapterDescription {
			kind: AdapterKind::Conversion,
			secondary_inputs: vec![
				ImplicitInputDescription::Scope("executor".to_string()),
				ImplicitInputDescription::Value(item_number(0.5)),
				ImplicitInputDescription::Reflection {
					reflection: Reflection::SourceId,
					ty: item("SourceId"),
				},
			],
		}),
	};

	CompileCache::new(&RegistryDescription {
		context: concrete("Context"),
		signatures: vec![
			signature("Blur", vec![item("Gpu")], item("Gpu")),
			signature("Upload", vec![item("f64"), item("Executor"), item("f64"), item("SourceId")], item("Gpu")),
			signature("Executor", vec![], item("Executor")),
			signature("OtherExecutor", vec![], item("Executor")),
			signature("Number", vec![], item("f64")),
		],
		nodes: vec![upload],
		nullification: None,
		global_injections: Vec::new(),
	})
}

fn inject_executor(store: &mut Store, location: NetworkLocation, node: u64) {
	let injection = ScopeInjection::Node {
		node: NodeId(node),
		ty: item("Executor"),
	};
	store.set_scope_injection(location, "executor".to_string(), Some(injection)).unwrap();
}

fn store_with_blur_in(location: NetworkLocation) -> Store {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Executor", vec![])).unwrap();
	inject_executor(&mut store, ROOT, 1);

	let blur_input = if location == ROOT {
		InputDescription::Value(item_number(2.))
	} else {
		InputDescription::Import { index: 0 }
	};
	if location != ROOT {
		store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
		store.add_node(ROOT, NodeId(4), network_node(DEFINITION_ID, vec![InputDescription::Value(item_number(2.))])).unwrap();
	}
	store.add_node(location, NodeId(3), proto_node("Blur", vec![blur_input])).unwrap();
	store.set_export(location, 0, Some(reads(3))).unwrap();
	if location != ROOT {
		store.set_export(ROOT, 0, Some(reads(4))).unwrap();
	}
	store
}

struct Upload {
	executor: Option<String>,
	quality_is_constant: bool,
	source: Option<(Reflection, Vec<NodeId>, Option<u32>)>,
}

fn uploaded(store: &mut Store, cache: &mut CompileCache) -> Result<Upload, Vec<CompileError>> {
	compiled_with(store, cache, |compiled| {
		if !compiled.errors.is_empty() {
			return Err(compiled.errors.clone());
		}

		let blur = compiled.exports[0].expect("the blur lowers");
		let upload = compiled.inputs(blur)[0];
		let [_, executor, quality, source] = compiled.inputs(upload) else {
			panic!("the upload has four inputs")
		};
		let source = match compiled.node(*source).kind {
			IrNodeKind::Reflection(id) => {
				let reflected = compiled.reflection(id);
				compiled
					.visible_path(reflected.instance, reflected.node)
					.map(|path| (reflected.reflection, path, reflected.adapted_input))
			}
			_ => None,
		};

		Ok(Upload {
			executor: proto_identifier(compiled, *executor).map(str::to_string),
			quality_is_constant: matches!(compiled.node(*quality).kind, IrNodeKind::Constant(constant) if compiled.constant(constant).downcast_ref::<f64>() == Some(&0.5)),
			source,
		})
	})
}

#[test]
fn an_adapter_binds_its_secondary_inputs() {
	let mut store = store_with_blur_in(ROOT);

	let upload = uploaded(&mut store, &mut ambient_cache()).unwrap();

	assert_eq!(upload.executor.as_deref(), Some("Executor"));
	assert!(upload.quality_is_constant);
	assert_eq!(upload.source, Some((Reflection::SourceId, vec![NodeId(3)], Some(0))));
}

#[test]
fn replacing_the_injected_node_reaches_a_reused_reader() {
	let mut cache = ambient_cache();
	let mut store = store_with_blur_in(ROOT);
	uploaded(&mut store, &mut cache).unwrap();

	store.replace_node(ROOT, NodeId(1), proto_node("OtherExecutor", vec![])).unwrap();

	assert_eq!(uploaded(&mut store, &mut cache).unwrap().executor.as_deref(), Some("OtherExecutor"));
}

#[test]
fn replacing_the_injected_node_reaches_a_reused_instance() {
	let mut cache = ambient_cache();
	let mut store = store_with_blur_in(DEFINITION);
	uploaded(&mut store, &mut cache).unwrap();
	uploaded(&mut store, &mut cache).unwrap();

	store.replace_node(ROOT, NodeId(1), proto_node("OtherExecutor", vec![])).unwrap();

	assert_eq!(uploaded(&mut store, &mut cache).unwrap().executor.as_deref(), Some("OtherExecutor"));
}

#[test]
fn an_adapter_without_its_scope_binding_is_reported() {
	let mut store = store_with_blur_in(ROOT);
	store.set_scope_injection(ROOT, "executor".to_string(), None).unwrap();

	let errors = uploaded(&mut store, &mut ambient_cache()).err().unwrap();

	assert_eq!(
		errors,
		[CompileError {
			document: DOCUMENT,
			instance: root_instance(),
			network: ROOT,
			reading_node: Some(NodeId(3)),
			kind: CompileErrorKind::UnresolvedScope,
		}]
	);
}

#[test]
fn an_adapter_whose_scope_binding_has_another_type_than_it_declares_is_reported() {
	let mut store = store_with_blur_in(ROOT);
	store.replace_node(ROOT, NodeId(1), proto_node("Number", vec![])).unwrap();
	let injection = ScopeInjection::Node { node: NodeId(1), ty: item("f64") };
	store.set_scope_injection(ROOT, "executor".to_string(), Some(injection)).unwrap();

	let errors = uploaded(&mut store, &mut ambient_cache()).err();

	assert_eq!(
		errors,
		Some(vec![CompileError {
			document: DOCUMENT,
			instance: root_instance(),
			network: ROOT,
			reading_node: Some(NodeId(3)),
			kind: CompileErrorKind::MismatchedAdapterInput { input: 0 },
		}])
	);
}

fn downstream_executor(store: &mut Store, cache: &mut CompileCache) -> Option<String> {
	compiled_with(store, cache, |compiled| {
		assert_eq!(compiled.errors, []);

		let outer_blur = compiled.exports[0]?;
		let inner_blur = compiled.inputs(outer_blur)[0];
		let upload = compiled.inputs(inner_blur)[0];
		proto_identifier(compiled, compiled.inputs(upload)[1]).map(str::to_string)
	})
}

#[test]
fn replacing_the_injected_node_reaches_a_reused_downstream_node() {
	let mut cache = ambient_cache();
	let mut store = store_with_blur_in(ROOT);
	store.add_node(ROOT, NodeId(5), proto_node("Blur", vec![reads(3)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(5))).unwrap();
	downstream_executor(&mut store, &mut cache);

	store.replace_node(ROOT, NodeId(1), proto_node("OtherExecutor", vec![])).unwrap();

	assert_eq!(downstream_executor(&mut store, &mut cache).as_deref(), Some("OtherExecutor"));
}
