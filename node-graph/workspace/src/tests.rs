use super::*;
use graphene_compiler::compile::{CompileCache, CompileError, CompileErrorKind, compile};
use graphene_compiler::content_hash::ContentHash;
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, PathReporting, Reflection, ScopeInjection, ValueDescription};
use graphene_compiler::ids::{HashTarget, Link, NetworkId, NetworkLocation, NodeId, ValueCell};
use graphene_compiler::ir::{IrNodeId, IrNodeKind};
use graphene_compiler::registry::{NodeMetadataDescription, NullificationDescription, ReflectedSource, RegistryDescription, SignatureDescription};
use graphene_compiler::types::TypeHandle;
use std::sync::Arc;

const DEFINITION: NetworkLocation = NetworkLocation::Definition(NetworkId(7));

fn test_cache() -> CompileCache {
	let context = || TypeHandle::concrete("Context");
	let reads_one_input = |identifier: &str| SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: context(),
		inputs: vec![TypeHandle::function(context(), TypeHandle::generic("T"))],
		output: TypeHandle::concrete("Number"),
	};
	let reads_nothing = |identifier: &str| SignatureDescription {
		inputs: Vec::new(),
		..reads_one_input(identifier)
	};

	let signatures = ["Reader", "EditedReader"]
		.map(reads_one_input)
		.into_iter()
		.chain(["EditorApi", "EditedApi", "Unrelated", "First", "Second", "Value", "Number"].map(reads_nothing))
		.collect();
	CompileCache::new(&RegistryDescription {
		context: context(),
		signatures,
		nodes: Vec::new(),
		nullification: None,
		global_injections: Vec::new(),
	})
}

fn node(implementation: ImplementationDescription) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs: Vec::new(),
		call_argument: TypeHandle::concrete("Context"),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn link_network(workspace: &mut Workspace, linking: u64, target: u64, network: NetworkLocation) {
	let link = Link {
		document: DocumentId(target),
		network,
	};
	let linked = node(ImplementationDescription::Linked { link, transparent: false });
	workspace
		.edit_document(DocumentId(linking), |sink| sink.add_node(NetworkLocation::Root, NodeId(target), linked))
		.unwrap();
}

fn link_to(workspace: &mut Workspace, linking: u64, target: u64) {
	link_network(workspace, linking, target, NetworkLocation::Root);
}

fn add_proto_node(workspace: &mut Workspace, document: u64, network: NetworkLocation, id: u64, identifier: &str) {
	let proto_node = node(ImplementationDescription::ProtoNode(identifier.to_string()));
	workspace.edit_document(DocumentId(document), |sink| sink.add_node(network, NodeId(id), proto_node)).unwrap();
}

fn export_node(workspace: &mut Workspace, document: u64, network: NetworkLocation, node: u64) {
	let export = InputDescription::Node { node: NodeId(node), output: 0 };
	workspace.edit_document(DocumentId(document), |sink| sink.set_export(network, 0, Some(export))).unwrap();
}

fn position(order: &[DocumentId], id: u64) -> usize {
	order.iter().position(|&document| document == DocumentId(id)).unwrap()
}

fn root_hash(workspace: &mut Workspace, id: u64) -> ContentHash {
	workspace.refresh().document(DocumentId(id)).unwrap().root_hash()
}

fn add_scope_reader(workspace: &mut Workspace, document: u64, id: u64) {
	let mut reader = node(ImplementationDescription::ProtoNode("Reader".to_string()));
	reader.inputs.push(InputDescription::Scope("number".to_string()));
	workspace.edit_document(DocumentId(document), |sink| sink.add_node(NetworkLocation::Root, NodeId(id), reader)).unwrap();
}

fn inject_number(workspace: &mut Workspace, document: u64, node: u64) {
	let injection = ScopeInjection::Node {
		node: NodeId(node),
		ty: TypeHandle::concrete("f64"),
	};
	workspace
		.edit_document(DocumentId(document), |sink| sink.set_scope_injection(NetworkLocation::Root, "number".to_string(), Some(injection)))
		.unwrap();
}

struct Compiled {
	exported: Option<String>,
	first_input: Option<String>,
	errors: Vec<CompileError>,
	error_paths: Vec<Option<Vec<NodeId>>>,
}

fn compile_document(workspace: &mut Workspace, document: u64, cache: &mut CompileCache) -> Compiled {
	let snapshot = workspace.refresh();
	let compiled = compile(DocumentId(document), &snapshot, cache);

	let identifier = |id: IrNodeId| match compiled.node(id).kind {
		IrNodeKind::Proto { identifier, .. } => Some(compiled.identifier(identifier).to_string()),
		_ => None,
	};
	let export = compiled.exports.first().copied().flatten();
	Compiled {
		exported: export.and_then(identifier),
		first_input: export.and_then(|export| compiled.inputs(export).first().copied()).and_then(identifier),
		errors: compiled.errors.clone(),
		error_paths: compiled.errors.iter().map(|error| compiled.visible_path(error.instance, error.reading_node)).collect(),
	}
}

fn environment_with_linked_reader(workspace: &mut Workspace) {
	add_proto_node(workspace, 1, NetworkLocation::Root, 5, "EditorApi");
	inject_number(workspace, 1, 5);
	link_to(workspace, 1, 2);
	export_node(workspace, 1, NetworkLocation::Root, 2);
	add_proto_node(workspace, 2, NetworkLocation::Root, 8, "Unrelated");
	add_scope_reader(workspace, 2, 7);
	export_node(workspace, 2, NetworkLocation::Root, 7);
}

#[test]
fn a_linked_document_reads_the_injection_of_its_environment() {
	let mut workspace = Workspace::default();
	environment_with_linked_reader(&mut workspace);

	let compiled = compile_document(&mut workspace, 1, &mut test_cache());

	assert_eq!(compiled.errors, []);
	assert_eq!(compiled.exported.as_deref(), Some("Reader"));
	assert_eq!(compiled.first_input.as_deref(), Some("EditorApi"));
}

#[test]
fn editing_a_linked_document_reaches_the_next_compile() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	environment_with_linked_reader(&mut workspace);
	compile_document(&mut workspace, 1, &mut cache);

	let mut edited = node(ImplementationDescription::ProtoNode("EditedReader".to_string()));
	edited.inputs.push(InputDescription::Scope("number".to_string()));
	workspace.edit_document(DocumentId(2), |sink| sink.replace_node(NetworkLocation::Root, NodeId(7), edited)).unwrap();

	assert_eq!(compile_document(&mut workspace, 1, &mut cache).exported.as_deref(), Some("EditedReader"));
}

#[test]
fn editing_the_environment_injection_reaches_the_linked_reader() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	environment_with_linked_reader(&mut workspace);
	compile_document(&mut workspace, 1, &mut cache);

	let edited = node(ImplementationDescription::ProtoNode("EditedApi".to_string()));
	workspace.edit_document(DocumentId(1), |sink| sink.replace_node(NetworkLocation::Root, NodeId(5), edited)).unwrap();

	assert_eq!(compile_document(&mut workspace, 1, &mut cache).first_input.as_deref(), Some("EditedApi"));
}

#[test]
fn an_injection_added_inside_the_linked_document_rebinds_its_reader() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	environment_with_linked_reader(&mut workspace);
	compile_document(&mut workspace, 1, &mut cache);

	inject_number(&mut workspace, 2, 8);

	assert_eq!(compile_document(&mut workspace, 1, &mut cache).first_input.as_deref(), Some("Unrelated"));
}

#[test]
fn a_link_to_a_missing_document_is_reported() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 3);
	export_node(&mut workspace, 1, NetworkLocation::Root, 3);

	let compiled = compile_document(&mut workspace, 1, &mut test_cache());

	let located: Vec<_> = compiled.errors.iter().map(|error| (error.document, error.network, error.reading_node, error.kind)).collect();
	assert_eq!(located, [(DocumentId(1), NetworkLocation::Root, Some(NodeId(3)), CompileErrorKind::MissingLink)]);
	assert_eq!(compiled.error_paths, [Some(vec![NodeId(3)])]);
}

#[test]
fn documents_linking_each_other_report_a_cycle() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	link_to(&mut workspace, 2, 1);
	export_node(&mut workspace, 2, NetworkLocation::Root, 1);

	let compiled = compile_document(&mut workspace, 1, &mut test_cache());

	assert_eq!(compiled.errors.iter().map(|error| error.kind).collect::<Vec<_>>(), [CompileErrorKind::Cycle]);
}

#[test]
fn link_targets_refresh_before_their_linking_documents() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	link_to(&mut workspace, 2, 3);
	workspace.edit_document(DocumentId(3), |_| ());

	let order = workspace.refresh_order();

	assert!(position(&order, 3) < position(&order, 2));
	assert!(position(&order, 2) < position(&order, 1));
}

#[test]
fn documents_linking_each_other_each_refresh_once() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	link_to(&mut workspace, 2, 1);

	let order = workspace.refresh_order();

	assert_eq!(order.len(), 2);
}

#[test]
fn links_to_missing_documents_are_skipped() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);

	let order = workspace.refresh_order();

	assert_eq!(order, [DocumentId(1)]);
}

#[test]
fn editing_a_link_target_changes_its_linking_document() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 5, "First");
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 6, "Second");
	export_node(&mut workspace, 2, NetworkLocation::Root, 5);
	let original = root_hash(&mut workspace, 1);

	export_node(&mut workspace, 2, NetworkLocation::Root, 6);

	assert_ne!(root_hash(&mut workspace, 1), original);
}

fn add_reader_of_number(workspace: &mut Workspace, document: u64, id: u64, number: f64) {
	let mut reader = node(ImplementationDescription::ProtoNode("Reader".to_string()));
	reader.inputs.push(InputDescription::Value(ValueDescription {
		ty: TypeHandle::concrete("f64"),
		hash: ContentHash([number.to_bits(), 0]),
		payload: Arc::new(number),
		constant: None,
	}));
	workspace.edit_document(DocumentId(document), |sink| sink.add_node(NetworkLocation::Root, NodeId(id), reader)).unwrap();
}

fn parameter_cell_read_by_export(workspace: &mut Workspace, document: u64, cache: &mut CompileCache) -> Option<(DocumentId, ValueCell)> {
	let snapshot = workspace.refresh();
	let compiled = compile(DocumentId(document), &snapshot, cache);

	let export = compiled.exports.first().copied().flatten()?;
	let &input = compiled.inputs(export).first()?;
	let IrNodeKind::Parameter(parameter) = compiled.node(input).kind else { return None };
	let parameter = compiled.parameter(parameter);
	Some((parameter.document, parameter.cell))
}

#[test]
fn rewiring_a_link_target_to_an_equal_shaped_node_reads_its_cell() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	add_reader_of_number(&mut workspace, 2, 5, 1.);
	add_reader_of_number(&mut workspace, 2, 6, 2.);
	export_node(&mut workspace, 2, NetworkLocation::Root, 5);
	parameter_cell_read_by_export(&mut workspace, 1, &mut cache);

	export_node(&mut workspace, 2, NetworkLocation::Root, 6);

	let rewired_cell = ValueCell::Input {
		network: NetworkLocation::Root,
		node: NodeId(6),
		index: 0,
	};
	assert_eq!(parameter_cell_read_by_export(&mut workspace, 1, &mut cache), Some((DocumentId(2), rewired_cell)));
}

#[test]
fn editing_a_linked_definition_changes_its_linking_document() {
	let mut workspace = Workspace::default();
	workspace.edit_document(DocumentId(2), |sink| sink.add_network(NetworkId(7), PathReporting::Own)).unwrap();
	add_proto_node(&mut workspace, 2, DEFINITION, 5, "First");
	add_proto_node(&mut workspace, 2, DEFINITION, 6, "Second");
	export_node(&mut workspace, 2, DEFINITION, 5);
	link_network(&mut workspace, 1, 2, DEFINITION);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	let original = root_hash(&mut workspace, 1);

	export_node(&mut workspace, 2, DEFINITION, 6);

	assert_ne!(root_hash(&mut workspace, 1), original);
}

#[test]
fn removing_a_link_target_changes_its_linking_document() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 5, "First");
	export_node(&mut workspace, 2, NetworkLocation::Root, 5);
	let original = root_hash(&mut workspace, 1);

	workspace.remove_document(DocumentId(2));

	assert_ne!(root_hash(&mut workspace, 1), original);
}

#[test]
fn refreshing_an_unchanged_link_target_keeps_its_linking_node() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 5, "First");
	export_node(&mut workspace, 2, NetworkLocation::Root, 5);
	let seen = workspace.refresh().document(DocumentId(1)).unwrap().generation();

	let snapshot = workspace.refresh();

	let linking_node = HashTarget::Node(NetworkLocation::Root, NodeId(2));
	assert!(!snapshot.document(DocumentId(1)).unwrap().rehashed_since(linking_node, seen));
}

#[test]
fn refreshing_without_edits_keeps_every_hash() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 5, "First");
	export_node(&mut workspace, 2, NetworkLocation::Root, 5);
	let original = root_hash(&mut workspace, 1);

	assert_eq!(root_hash(&mut workspace, 1), original);
}

const HOST: u64 = 9;
const OTHER_HOST: u64 = 8;

fn host_injecting(workspace: &mut Workspace, host: u64, identifier: &str) {
	add_proto_node(workspace, host, NetworkLocation::Root, 5, identifier);
	inject_number(workspace, host, 5);
}

fn document_reading_the_scope(workspace: &mut Workspace) {
	add_scope_reader(workspace, 1, 7);
	export_node(workspace, 1, NetworkLocation::Root, 7);
}

#[test]
fn a_document_reads_a_node_injected_by_the_host() {
	let mut workspace = Workspace::default();
	host_injecting(&mut workspace, HOST, "EditorApi");
	document_reading_the_scope(&mut workspace);
	workspace.set_host(Some(DocumentId(HOST)));

	let compiled = compile_document(&mut workspace, 1, &mut test_cache());

	assert_eq!(compiled.errors, []);
	assert_eq!(compiled.first_input.as_deref(), Some("EditorApi"));
}

#[test]
fn a_document_reads_a_value_injected_by_the_host() {
	let mut workspace = Workspace::default();
	let number = graphene_compiler::description::ValueDescription {
		ty: TypeHandle::concrete("f64"),
		hash: ContentHash([2, 0]),
		payload: std::sync::Arc::new(2_f64),
		constant: None,
	};
	workspace
		.edit_document(DocumentId(HOST), |sink| {
			sink.set_scope_injection(NetworkLocation::Root, "number".to_string(), Some(ScopeInjection::Value(number)))
		})
		.unwrap();
	document_reading_the_scope(&mut workspace);
	workspace.set_host(Some(DocumentId(HOST)));

	let compiled = compile_document(&mut workspace, 1, &mut test_cache());

	assert_eq!(compiled.errors, []);
	assert_eq!(compiled.exported.as_deref(), Some("Reader"));
}

#[test]
fn an_injection_in_the_document_shadows_the_host() {
	let mut workspace = Workspace::default();
	host_injecting(&mut workspace, HOST, "EditorApi");
	document_reading_the_scope(&mut workspace);
	add_proto_node(&mut workspace, 1, NetworkLocation::Root, 8, "Unrelated");
	inject_number(&mut workspace, 1, 8);
	workspace.set_host(Some(DocumentId(HOST)));

	assert_eq!(compile_document(&mut workspace, 1, &mut test_cache()).first_input.as_deref(), Some("Unrelated"));
}

#[test]
fn editing_a_host_injection_reaches_the_reused_reader() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	host_injecting(&mut workspace, HOST, "EditorApi");
	document_reading_the_scope(&mut workspace);
	workspace.set_host(Some(DocumentId(HOST)));
	compile_document(&mut workspace, 1, &mut cache);

	let edited = node(ImplementationDescription::ProtoNode("EditedApi".to_string()));
	workspace.edit_document(DocumentId(HOST), |sink| sink.replace_node(NetworkLocation::Root, NodeId(5), edited)).unwrap();

	assert_eq!(compile_document(&mut workspace, 1, &mut cache).first_input.as_deref(), Some("EditedApi"));
}

#[test]
fn designating_another_host_rebinds_the_reused_reader() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	host_injecting(&mut workspace, HOST, "EditorApi");
	host_injecting(&mut workspace, OTHER_HOST, "EditedApi");
	document_reading_the_scope(&mut workspace);
	workspace.set_host(Some(DocumentId(HOST)));
	compile_document(&mut workspace, 1, &mut cache);

	workspace.set_host(Some(DocumentId(OTHER_HOST)));
	let other = compile_document(&mut workspace, 1, &mut cache);
	workspace.set_host(None);
	let without = compile_document(&mut workspace, 1, &mut cache);

	assert_eq!(other.first_input.as_deref(), Some("EditedApi"));
	assert_eq!(without.errors.iter().map(|error| error.kind).collect::<Vec<_>>(), [CompileErrorKind::UnresolvedScope]);
}

#[test]
fn replacing_the_host_store_rebinds_the_reused_reader() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	host_injecting(&mut workspace, HOST, "EditorApi");
	document_reading_the_scope(&mut workspace);
	workspace.set_host(Some(DocumentId(HOST)));
	compile_document(&mut workspace, 1, &mut cache);

	workspace.remove_document(DocumentId(HOST));
	host_injecting(&mut workspace, HOST, "EditedApi");

	assert_eq!(compile_document(&mut workspace, 1, &mut cache).first_input.as_deref(), Some("EditedApi"));
}

fn nullifying_cache() -> CompileCache {
	let context = || TypeHandle::concrete("Context");
	let generic = || TypeHandle::generic("T");
	let reading = |output: TypeHandle| TypeHandle::function(context(), output);
	let signature = |identifier: &str, inputs: Vec<TypeHandle>, output: TypeHandle| SignatureDescription {
		identifier: identifier.to_string(),
		call_argument: context(),
		inputs,
		output,
	};
	let features = |identifier: &str, read: &str| NodeMetadataDescription {
		identifier: identifier.to_string(),
		compile_metadata: CompileMetadataDescription {
			reads: vec![read.to_string()],
			..Default::default()
		},
		adapter: None,
	};
	let modification = |features: &[&str], _: &[ReflectedSource]| {
		let features = features.join(",");
		ValueDescription {
			ty: TypeHandle::concrete("Modification"),
			hash: ContentHash::of(&features),
			payload: Arc::new(features),
			constant: None,
		}
	};

	let number = || TypeHandle::concrete("Number");
	CompileCache::new(&RegistryDescription {
		context: context(),
		signatures: vec![
			signature("Footprint", Vec::new(), number()),
			signature("Index", Vec::new(), number()),
			signature("Unrelated", Vec::new(), number()),
			signature("Memoize", vec![reading(generic())], generic()),
			signature("ContextModification", vec![reading(generic()), reading(TypeHandle::concrete("Modification"))], generic()),
		],
		nodes: vec![features("Footprint", "footprint"), features("Index", "index")],
		nullification: Some(NullificationDescription {
			memoize: "Memoize".to_string(),
			context_modification: "ContextModification".to_string(),
			modification: Arc::new(modification),
		}),
		global_injections: Vec::new(),
	})
}

fn host_nullifying_linked_document(workspace: &mut Workspace) {
	let reads = |node: u64| InputDescription::Node { node: NodeId(node), output: 0 };
	let mut memoize = node(ImplementationDescription::ProtoNode("Memoize".to_string()));
	memoize.inputs.push(reads(2));
	let mut nullification = node(ImplementationDescription::ProtoNode("ContextModification".to_string()));
	nullification.inputs.extend([
		reads(3),
		InputDescription::Reflection {
			reflection: Reflection::ContextDependencies,
			ty: TypeHandle::concrete("Modification"),
		},
	]);

	link_to(workspace, 1, 2);
	workspace
		.edit_document(DocumentId(1), |sink| {
			sink.add_node(NetworkLocation::Root, NodeId(3), memoize)?;
			sink.add_node(NetworkLocation::Root, NodeId(4), nullification)?;
			sink.set_export(NetworkLocation::Root, 0, Some(reads(4)))
		})
		.unwrap();
	add_proto_node(workspace, 1, NetworkLocation::Root, 5, "Unrelated");
	workspace.edit_document(DocumentId(1), |sink| sink.set_export(NetworkLocation::Root, 1, Some(reads(5)))).unwrap();

	add_proto_node(workspace, 2, NetworkLocation::Root, 7, "Footprint");
	export_node(workspace, 2, NetworkLocation::Root, 7);
}

fn reflected_dependencies(workspace: &mut Workspace, cache: &mut CompileCache) -> (String, usize) {
	let snapshot = workspace.refresh();
	let compiled = compile(DocumentId(1), &snapshot, cache);
	assert_eq!(compiled.errors, []);

	let nullification = compiled.exports[0].unwrap();
	let IrNodeKind::Constant(constant) = compiled.node(compiled.inputs(nullification)[1]).kind else {
		panic!("the reflected dependencies are a constant")
	};
	(compiled.constant(constant).downcast_ref::<String>().unwrap().clone(), compiled.lowered_nodes)
}

#[test]
fn a_host_nullification_follows_the_dependencies_of_the_edited_linked_document() {
	let mut workspace = Workspace::default();
	let mut cache = nullifying_cache();
	host_nullifying_linked_document(&mut workspace);
	let (before, first_lowered_nodes) = reflected_dependencies(&mut workspace, &mut cache);

	let index = node(ImplementationDescription::ProtoNode("Index".to_string()));
	workspace.edit_document(DocumentId(2), |sink| sink.replace_node(NetworkLocation::Root, NodeId(7), index)).unwrap();
	let (after, lowered_nodes) = reflected_dependencies(&mut workspace, &mut cache);

	assert_eq!((before.as_str(), after.as_str()), ("footprint", "index"));
	assert_eq!((first_lowered_nodes, lowered_nodes), (5, 4), "only the edited node and the host path reading it lower again");
}

fn reflected_path_through_link(transparent: bool) -> Vec<NodeId> {
	let mut workspace = Workspace::default();
	let link = Link {
		document: DocumentId(2),
		network: NetworkLocation::Root,
	};
	let linked = node(ImplementationDescription::Linked { link, transparent });
	workspace.edit_document(DocumentId(1), |sink| sink.add_node(NetworkLocation::Root, NodeId(3), linked)).unwrap();
	export_node(&mut workspace, 1, NetworkLocation::Root, 3);

	let mut reader = node(ImplementationDescription::ProtoNode("Reader".to_string()));
	reader.inputs.push(InputDescription::Reflection {
		reflection: Reflection::NodePath,
		ty: TypeHandle::concrete("NodeIdPath"),
	});
	workspace.edit_document(DocumentId(2), |sink| sink.add_node(NetworkLocation::Root, NodeId(7), reader)).unwrap();
	export_node(&mut workspace, 2, NetworkLocation::Root, 7);

	let snapshot = workspace.refresh();
	let mut cache = test_cache();
	let compiled = compile(DocumentId(1), &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);
	let reader = compiled.exports[0].unwrap();
	let IrNodeKind::Reflection(reflection) = compiled.node(compiled.inputs(reader)[0]).kind else {
		panic!("the reader reads its node path")
	};
	let reflected = compiled.reflection(reflection);
	compiled.visible_path(reflected.instance, reflected.node).unwrap()
}

#[test]
fn only_an_opaque_link_adds_its_node_to_the_paths_inside_the_linked_document() {
	assert_eq!(reflected_path_through_link(false), [NodeId(3), NodeId(7)]);
	assert_eq!(reflected_path_through_link(true), [NodeId(7)]);
}

fn refresh_only(workspace: &mut Workspace, document: u64) {
	let targets: FxHashMap<Link, LinkedNetwork> = workspace
		.stores
		.values()
		.flat_map(Store::links)
		.filter_map(|link| Some((link, workspace.stores.get(&link.document)?.current_snapshot()?.linked_network(link.network)?)))
		.collect();

	let Some(store) = workspace.stores.get_mut(&DocumentId(document)) else { return };
	store.snapshot(&RefreshedTargets(&targets));
}

fn input_of_linked_reader(workspace: &Workspace, cache: &mut CompileCache) -> Option<String> {
	let compiled = compile(DocumentId(1), &workspace.refreshed(), cache);
	assert_eq!(compiled.errors, []);

	let reader = compiled.exports.first().copied().flatten()?;
	let &input = compiled.inputs(reader).first()?;
	match compiled.node(input).kind {
		IrNodeKind::Proto { identifier, .. } => Some(compiled.identifier(identifier).to_string()),
		_ => None,
	}
}

#[test]
fn new_imports_into_an_unedited_linked_document_lower_its_readers_again() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	workspace.edit_document(DocumentId(2), |sink| sink.add_network(NetworkId(7), PathReporting::Own)).unwrap();
	let mut reader = node(ImplementationDescription::ProtoNode("Reader".to_string()));
	reader.inputs.push(InputDescription::Import { index: 0 });
	workspace.edit_document(DocumentId(2), |sink| sink.add_node(DEFINITION, NodeId(5), reader)).unwrap();
	export_node(&mut workspace, 2, DEFINITION, 5);

	add_proto_node(&mut workspace, 1, NetworkLocation::Root, 3, "First");
	add_proto_node(&mut workspace, 1, NetworkLocation::Root, 4, "Second");
	let link = Link {
		document: DocumentId(2),
		network: DEFINITION,
	};
	let mut linked = node(ImplementationDescription::Linked { link, transparent: false });
	linked.inputs.push(InputDescription::Node { node: NodeId(3), output: 0 });
	workspace.edit_document(DocumentId(1), |sink| sink.add_node(NetworkLocation::Root, NodeId(2), linked)).unwrap();
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	workspace.refresh();
	let original = input_of_linked_reader(&workspace, &mut cache);

	let reads_second = InputDescription::Node { node: NodeId(4), output: 0 };
	workspace
		.edit_document(DocumentId(1), |sink| sink.set_input(NetworkLocation::Root, NodeId(2), 0, reads_second))
		.unwrap();
	refresh_only(&mut workspace, 1);

	assert_eq!(original.as_deref(), Some("First"));
	assert_eq!(input_of_linked_reader(&workspace, &mut cache).as_deref(), Some("Second"));
}

fn reads_node(node: u64) -> InputDescription {
	InputDescription::Node { node: NodeId(node), output: 0 }
}

fn link_transparently(workspace: &mut Workspace, id: u64, network: NetworkLocation, inputs: Vec<InputDescription>) {
	let link = Link { document: DocumentId(2), network };
	let mut linked = node(ImplementationDescription::Linked { link, transparent: true });
	linked.inputs = inputs;
	workspace.edit_document(DocumentId(1), |sink| sink.add_node(NetworkLocation::Root, NodeId(id), linked)).unwrap();
}

fn transparent_links_reading_different_nodes(workspace: &mut Workspace) {
	workspace.edit_document(DocumentId(2), |sink| sink.add_network(NetworkId(7), PathReporting::Own)).unwrap();
	let mut reader = node(ImplementationDescription::ProtoNode("Reader".to_string()));
	reader.inputs.push(InputDescription::Import { index: 0 });
	workspace.edit_document(DocumentId(2), |sink| sink.add_node(DEFINITION, NodeId(5), reader)).unwrap();
	export_node(workspace, 2, DEFINITION, 5);

	add_proto_node(workspace, 1, NetworkLocation::Root, 3, "First");
	add_proto_node(workspace, 1, NetworkLocation::Root, 4, "Second");
	link_transparently(workspace, 10, DEFINITION, vec![reads_node(3)]);
	link_transparently(workspace, 11, DEFINITION, vec![reads_node(4)]);
	workspace
		.edit_document(DocumentId(1), |sink| {
			sink.set_export(NetworkLocation::Root, 0, Some(reads_node(10)))?;
			sink.set_export(NetworkLocation::Root, 1, Some(reads_node(11)))
		})
		.unwrap();
}

#[test]
fn transparent_links_to_one_network_lower_and_look_up_with_their_own_imports() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	transparent_links_reading_different_nodes(&mut workspace);

	let snapshot = workspace.refresh();
	let compiled = compile(DocumentId(1), &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);
	let read_identifier = |export: Option<IrNodeId>| match compiled.node(compiled.inputs(export?)[0]).kind {
		IrNodeKind::Proto { identifier, .. } => Some(compiled.identifier(identifier).to_string()),
		_ => None,
	};
	let read = compiled.exports.iter().map(|&export| read_identifier(export)).collect::<Vec<_>>();
	let exports = compiled.exports.clone();

	let looked_up = [10, 11].map(|linking| cache.output_at(&snapshot, DocumentId(1), DocumentId(1), &[NodeId(linking), NodeId(5)], 0));

	assert_eq!(read, [Some("First".to_string()), Some("Second".to_string())]);
	assert_eq!(looked_up.to_vec(), exports);
}

#[test]
fn a_lookup_finds_the_nodes_of_a_document_reached_through_a_transparent_link() {
	let mut workspace = Workspace::default();
	let mut cache = test_cache();
	workspace.edit_document(DocumentId(2), |sink| sink.add_network(NetworkId(7), PathReporting::Own)).unwrap();
	add_proto_node(&mut workspace, 2, DEFINITION, 6, "First");
	export_node(&mut workspace, 2, DEFINITION, 6);
	workspace
		.edit_document(DocumentId(2), |sink| {
			sink.add_node(NetworkLocation::Root, NodeId(5), node(ImplementationDescription::Network(NetworkId(7))))
		})
		.unwrap();
	let mut reader = node(ImplementationDescription::ProtoNode("Reader".to_string()));
	reader.inputs.push(reads_node(5));
	workspace.edit_document(DocumentId(2), |sink| sink.add_node(NetworkLocation::Root, NodeId(8), reader)).unwrap();
	export_node(&mut workspace, 2, NetworkLocation::Root, 8);
	link_transparently(&mut workspace, 3, NetworkLocation::Root, Vec::new());
	export_node(&mut workspace, 1, NetworkLocation::Root, 3);

	let snapshot = workspace.refresh();
	let compiled = compile(DocumentId(1), &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);
	let reader = compiled.exports[0].unwrap();
	let read = compiled.inputs(reader)[0];

	let output_at = |path: &[u64]| cache.output_at(&snapshot, DocumentId(1), DocumentId(2), &path.iter().copied().map(NodeId).collect::<Vec<_>>(), 0);

	assert_eq!(output_at(&[8]), Some(reader));
	assert_eq!(output_at(&[5, 6]), Some(read));
}

fn add_path_reader(workspace: &mut Workspace, document: u64, id: u64) {
	let mut reader = node(ImplementationDescription::ProtoNode("Reader".to_string()));
	reader.inputs.push(InputDescription::Reflection {
		reflection: Reflection::NodePath,
		ty: TypeHandle::concrete("NodeIdPath"),
	});
	workspace.edit_document(DocumentId(document), |sink| sink.add_node(NetworkLocation::Root, NodeId(id), reader)).unwrap();
}

#[test]
fn reflections_of_equal_visible_paths_in_two_documents_are_one_node() {
	let mut workspace = Workspace::default();
	add_path_reader(&mut workspace, 2, 7);
	export_node(&mut workspace, 2, NetworkLocation::Root, 7);
	add_path_reader(&mut workspace, 1, 7);
	link_transparently(&mut workspace, 3, NetworkLocation::Root, Vec::new());
	workspace
		.edit_document(DocumentId(1), |sink| {
			sink.set_export(NetworkLocation::Root, 0, Some(reads_node(7)))?;
			sink.set_export(NetworkLocation::Root, 1, Some(reads_node(3)))
		})
		.unwrap();

	let snapshot = workspace.refresh();
	let mut cache = test_cache();
	let compiled = compile(DocumentId(1), &snapshot, &mut cache);
	assert_eq!(compiled.errors, []);
	let reflections: Vec<IrNodeId> = compiled.exports.iter().map(|export| compiled.inputs(export.unwrap())[0]).collect();
	let IrNodeKind::Reflection(reflection) = compiled.node(reflections[0]).kind else {
		panic!("the reader reads its node path")
	};
	let reflected = compiled.reflection(reflection);

	assert_eq!(reflections[0], reflections[1]);
	assert_eq!(compiled.visible_path(reflected.instance, reflected.node), Some(vec![NodeId(7)]));
}
