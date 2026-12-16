use super::*;
use crate::compile::ProtoInstance;
use rustc_hash::FxHashMap;

struct Lookup<'a> {
	cache: &'a CompileCache,
	document: SingleDocument<'a>,
}

impl Lookup<'_> {
	fn proto_paths(&self) -> FxHashMap<IrNodeId, Vec<Box<[NodeId]>>> {
		let instances = self.cache.proto_instances(&self.document, DOCUMENT, DOCUMENT);
		let visible_path = |proto: &ProtoInstance| self.cache.visible_path(proto.instance, Some(proto.node)).unwrap_or_default().into_boxed_slice();
		instances.into_iter().map(|(output, protos)| (output, protos.iter().map(visible_path).collect())).collect()
	}

	fn output(&self, path: &[u64]) -> Option<IrNodeId> {
		self.cache.output_at(&self.document, DOCUMENT, DOCUMENT, &node_path(path), 0)
	}

	fn input(&self, path: &[u64], index: u32) -> Option<IrNodeId> {
		self.cache.input_at(&self.document, DOCUMENT, DOCUMENT, &node_path(path), index)
	}
}

fn node_path(path: &[u64]) -> Vec<NodeId> {
	path.iter().copied().map(NodeId).collect()
}

fn looked_up<Result>(store: &mut Store, cache: &mut CompileCache, inspect: impl FnOnce(&Lookup) -> Result) -> Result {
	compiled_with(store, cache, |_| ());
	let lookup = Lookup {
		cache,
		document: SingleDocument {
			id: DOCUMENT,
			snapshot: store.snapshot(&NoLinks),
		},
	};
	inspect(&lookup)
}

fn two_instances_of_a_definition() -> Store {
	let mut store = Store::default();
	store.add_network(DEFINITION_ID, PathReporting::Own).unwrap();
	store.add_node(DEFINITION, NodeId(1), proto_node("Double", vec![InputDescription::Import { index: 0 }])).unwrap();
	store.add_node(DEFINITION, NodeId(2), proto_node("Double", vec![reads(1)])).unwrap();
	store.set_export(DEFINITION, 0, Some(reads(2))).unwrap();
	store.add_node(ROOT, NodeId(3), proto_node("Source", vec![])).unwrap();
	store.add_node(ROOT, NodeId(4), network_node(DEFINITION_ID, vec![reads(3)])).unwrap();
	store.add_node(ROOT, NodeId(5), network_node(DEFINITION_ID, vec![reads(4)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(5))).unwrap();
	store
}

#[test]
fn a_network_node_outputs_what_its_export_reads() {
	let mut store = two_instances_of_a_definition();

	let (network, export) = looked_up(&mut store, &mut test_cache(), |lookup| (lookup.output(&[4]), lookup.output(&[4, 2])));

	assert!(network.is_some());
	assert_eq!(network, export);
}

#[test]
fn each_instance_of_a_definition_has_its_own_outputs() {
	let mut store = two_instances_of_a_definition();

	let (first, second) = looked_up(&mut store, &mut test_cache(), |lookup| (lookup.output(&[4, 2]), lookup.output(&[5, 2])));

	assert!(first.is_some() && second.is_some());
	assert_ne!(first, second);
}

#[test]
fn an_input_is_the_output_of_its_source() {
	let mut store = two_instances_of_a_definition();

	looked_up(&mut store, &mut test_cache(), |lookup| {
		assert_eq!(lookup.input(&[5], 0), lookup.output(&[4]));
		assert_eq!(lookup.input(&[4, 2], 0), lookup.output(&[4, 1]));
		assert_eq!(lookup.input(&[5, 1], 0), lookup.output(&[4]));
	});
}

#[test]
fn a_value_on_a_network_node_is_what_its_import_reads() {
	let mut store = two_instances_of_a_definition();
	store.set_input(ROOT, NodeId(4), 0, number(2.)).unwrap();

	looked_up(&mut store, &mut test_cache(), |lookup| {
		assert!(lookup.input(&[4], 0).is_some());
		assert_eq!(lookup.input(&[4], 0), lookup.input(&[4, 1], 0));
	});
}

#[test]
fn a_value_on_a_proto_node_is_the_parameter_it_reads() {
	let mut store = Store::default();
	store.add_node(ROOT, NodeId(1), proto_node("Offset", vec![number(1.)])).unwrap();
	store.set_export(ROOT, 0, Some(reads(1))).unwrap();
	let mut cache = test_cache();

	let input = looked_up(&mut store, &mut cache, |lookup| lookup.input(&[1], 0));
	let parameter = compiled_with(&mut store, &mut cache, |compiled| {
		let offset = compiled.exports[0]?;
		compiled.inputs(offset).first().copied().filter(|&input| matches!(compiled.node(input).kind, IrNodeKind::Parameter(_)))
	});

	assert!(parameter.is_some());
	assert_eq!(input, parameter);
}

#[test]
fn the_ir_node_of_each_proto_maps_back_to_its_path_but_not_to_network_nodes() {
	let mut store = two_instances_of_a_definition();

	looked_up(&mut store, &mut test_cache(), |lookup| {
		let paths = lookup.proto_paths();
		for proto in [&[3][..], &[4, 1], &[4, 2], &[5, 1], &[5, 2]] {
			let output = lookup.output(proto).expect("the proto is compiled");
			assert_eq!(paths.get(&output).map(Vec::as_slice), Some(&[node_path(proto).into_boxed_slice()][..]));
		}
	});
}

#[test]
fn a_hidden_node_outputs_its_first_input() {
	let mut store = two_instances_of_a_definition();
	store.set_visibility(DEFINITION, NodeId(2), false).unwrap();

	looked_up(&mut store, &mut test_cache(), |lookup| {
		let hidden = lookup.output(&[4, 2]);
		assert!(hidden.is_some());
		assert_eq!(hidden, lookup.output(&[4, 1]));
	});
}

#[test]
fn a_hidden_network_node_has_no_nested_outputs() {
	let mut store = two_instances_of_a_definition();
	let mut cache = test_cache();
	looked_up(&mut store, &mut cache, |lookup| assert!(lookup.output(&[4, 2]).is_some()));

	store.set_visibility(ROOT, NodeId(4), false).unwrap();

	looked_up(&mut store, &mut cache, |lookup| assert_eq!(lookup.output(&[4, 2]), None));
}

#[test]
fn a_lookup_sees_the_outputs_of_the_latest_compile() {
	let mut cache = test_cache();
	let mut store = two_instances_of_a_definition();
	let before = looked_up(&mut store, &mut cache, |lookup| lookup.output(&[5]));

	store.set_input(ROOT, NodeId(5), 0, reads(3)).unwrap();

	looked_up(&mut store, &mut cache, |lookup| {
		assert_ne!(lookup.output(&[5]), before);
		assert_eq!(lookup.output(&[5]), lookup.output(&[4]));
	});
}

#[test]
fn paths_through_missing_or_proto_nodes_find_nothing() {
	let mut store = two_instances_of_a_definition();

	looked_up(&mut store, &mut test_cache(), |lookup| {
		assert_eq!(lookup.output(&[9]), None);
		assert_eq!(lookup.output(&[3, 1]), None);
		assert_eq!(lookup.output(&[]), None);
		assert_eq!(lookup.input(&[3], 0), None);
	});
}

#[test]
fn a_removed_instance_maps_none_of_its_protos_back_to_its_path() {
	let mut store = two_instances_of_a_definition();
	let mut cache = test_cache();
	looked_up(&mut store, &mut cache, |_| ());

	store.set_export(ROOT, 0, Some(reads(4))).unwrap();
	store.remove_node(ROOT, NodeId(5)).unwrap();
	let mut reported: Vec<Vec<u64>> = looked_up(&mut store, &mut cache, |lookup| {
		let paths = lookup.proto_paths();
		paths.values().flatten().map(|path| path.iter().map(|node| node.0).collect()).collect()
	});
	reported.sort();
	assert_eq!(reported, [vec![3], vec![4, 1], vec![4, 2]]);
}
