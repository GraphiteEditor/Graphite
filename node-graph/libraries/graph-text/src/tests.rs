use super::*;
use crate::resolve::blank_field;
use core_types::registry::{FieldMetadata, GraphInputSource, GraphNodeImplementation, GraphValue, NodeFlags, RegistryValueSource};
use core_types::{Type, concrete};

fn parameter(identifier: &'static str, default_type: Type) -> FieldMetadata {
	FieldMetadata {
		name: identifier,
		identifier,
		description: "From the node.",
		default_type: Some(default_type),
		..blank_field()
	}
}

fn proto_node(fields: Vec<FieldMetadata>) -> NodeMetadata {
	NodeMetadata {
		display_name: "",
		category: "",
		icon: None,
		fields,
		description: "",
		inspector: None,
		context_features: Vec::new(),
		flags: NodeFlags::default(),
		version: 1,
		output_fields: None,
	}
}

/// `test_nodes::Group(content)`, `test_nodes::Extend(base, new)`, and `test_nodes::Scale(value, factor, label)`.
fn proto_nodes() -> HashMap<ProtoNodeIdentifier, NodeMetadata> {
	let list = || Type::List(Box::new(concrete!(f64)));
	let number = || Type::Item(Box::new(concrete!(f64)));

	let mut factor = parameter("factor", number());
	factor.unit = Some(" px");
	factor.value_source = RegistryValueSource::Default("2.");

	HashMap::from([
		(ProtoNodeIdentifier::new("test_nodes::GroupNode"), proto_node(vec![parameter("content", list())])),
		(
			ProtoNodeIdentifier::new("test_nodes::ExtendNode"),
			proto_node(vec![parameter("base", list()), parameter("new", list())]),
		),
		(
			ProtoNodeIdentifier::new("test_nodes::ScaleNode"),
			proto_node(vec![parameter("value", number()), factor, parameter("label", Type::Item(Box::new(concrete!(String))))]),
		),
	])
}

fn source(text: &'static str) -> GraphSource {
	GraphSource {
		module_path: "test_graphs",
		file: "test_graphs.rs",
		line: 1,
		column: 1,
		text,
	}
}

fn resolve_texts(texts: &[&'static str]) -> (Vec<GraphMetadata>, Vec<GraphTextError>) {
	let sources: Vec<GraphSource> = texts.iter().map(|text| source(text)).collect();
	resolve_sources(&sources, &proto_nodes())
}

fn resolve_one(text: &'static str) -> GraphMetadata {
	let (mut graphs, errors) = resolve_texts(&[text]);
	assert!(errors.is_empty(), "the graph should resolve: {}", errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"));
	graphs.remove(0)
}

fn error_message(text: &'static str) -> String {
	let (graphs, errors) = resolve_texts(&[text]);
	assert!(graphs.is_empty(), "the graph should be rejected");
	errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

const MERGE: &str = r#"
	#![syntax(1)]
	use test_nodes::{extend@1, group@1};

	/// Merges content.
	#[category("Test"), layer]
	fn merge@1(
		/// The stack below.
		base,
		#[expose]
		content,
	) -> (out) {
		base >> extend(new = content >> group())
	}
"#;

#[test]
fn resolves_nodes_wires_and_layout() {
	let graph = resolve_one(MERGE);

	assert_eq!(graph.identifier, "Merge");
	assert_eq!(graph.path, "test_graphs::merge");
	assert_eq!(graph.description, "Merges content.");
	assert!(graph.layer);

	let implementations: Vec<_> = graph.nodes.iter().map(|node| node.implementation.clone()).collect();
	assert_eq!(
		implementations,
		[
			GraphNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("test_nodes::GroupNode")),
			GraphNodeImplementation::ProtoNode(ProtoNodeIdentifier::new("test_nodes::ExtendNode")),
		]
	);
	assert!(matches!(
		graph.nodes[1].inputs.as_slice(),
		[(1, GraphInputSource::Node { node: 0, output: 0 }), (0, GraphInputSource::Import { index: 0, .. })]
	));
	assert!(matches!(graph.exports[0].source, GraphInputSource::Node { node: 1, output: 0 }));

	let positions: Vec<_> = graph.nodes.iter().map(|node| node.position).collect();
	assert_eq!(positions, [(-7, 1), (0, 0)]);
}

#[test]
fn imports_inherit_from_the_input_they_feed_unless_overridden() {
	let graph = resolve_one(
		r#"
		#![syntax(1)]
		use test_nodes::scale@1;

		#[category("Test")]
		fn scaled@1(value, factor, #[unit("%")] #[default(10)] other) -> (out) {
			let first = value >> scale(factor);
			first >> scale(factor = other)
		}
		"#,
	);

	let [value, factor, other] = graph.imports.as_slice() else {
		panic!("the graph should have three imports")
	};
	assert_eq!(value.name, "Value");
	assert_eq!(factor.unit, Some(" px"));
	assert_eq!(factor.description, "From the node.");
	assert!(matches!(factor.value_source, RegistryValueSource::Default("2.")));

	assert_eq!(other.unit, Some("%"));
	assert!(matches!(other.value_source, RegistryValueSource::Default("10")));
	assert_eq!(other.default_type, Some(concrete!(i64)));
	assert!(matches!(&graph.nodes[1].inputs[0].1, GraphInputSource::Import { index: 2, ty } if *ty == Type::Item(Box::new(concrete!(i64)))));
}

#[test]
fn an_import_inherits_from_the_parameter_of_its_own_name_first() {
	let graph = resolve_one(
		r#"
		#![syntax(1)]
		use test_nodes::scale@1;

		#[category("Test")]
		fn scaled@1(value, label) -> (out) {
			let first = value >> scale(factor = 1., label = value);
			first >> scale(label)
		}
		"#,
	);

	assert_eq!(graph.imports[0].default_type, Some(Type::Item(Box::new(concrete!(f64)))));
	assert_eq!(graph.imports[1].default_type, Some(Type::Item(Box::new(concrete!(String)))));
}

#[test]
fn values_keep_the_type_they_are_written_with() {
	let graph = resolve_one(
		r#"
		#![syntax(1)]
		use test_nodes::scale@1;

		#[category("Test")]
		fn values@1(value) -> (out) {
			value >> scale(factor = 2, #[exposed] label = "text")
		}
		"#,
	);

	let inputs = &graph.nodes[0].inputs;
	assert!(matches!(
		&inputs[0].1,
		GraphInputSource::Value {
			value: GraphValue::Integer(2),
			exposed: None
		}
	));
	assert!(matches!(&inputs[1].1, GraphInputSource::Value { value: GraphValue::String(text), exposed: Some(true) } if text == "text"));
}

#[test]
fn a_graph_resolves_after_a_graph_it_uses_and_chooses_its_outputs_by_name() {
	let outer = r#"
		#![syntax(1)]
		use test_graphs::pair@1;
		use test_nodes::group@1;

		#[category("Test")]
		fn outer@1(content) -> (out) {
			content >> pair().second >> group()
		}
	"#;
	let pair = r#"
		#![syntax(1)]
		use test_nodes::group@1;

		#[category("Test")]
		fn pair@1(content) -> (first, second) {
			let grouped = content >> group();
			(grouped, grouped >> group())
		}
	"#;

	let (graphs, errors) = resolve_texts(&[outer, pair]);
	assert!(errors.is_empty(), "both graphs should resolve");

	let outer = graphs.iter().find(|graph| graph.identifier == "Outer").expect("the outer graph should resolve");
	assert_eq!(outer.nodes[0].implementation, GraphNodeImplementation::Graph("Pair"));
	assert!(matches!(outer.nodes[1].inputs[0].1, GraphInputSource::Node { node: 0, output: 1 }));
}

#[test]
fn rejects_names_that_dont_resolve() {
	let unknown_parameter = error_message(
		r#"
		#![syntax(1)]
		use test_nodes::group@1;
		#[category("Test")]
		fn bad@1(content) -> (out) { content >> group(weight = 2) }
		"#,
	);
	assert!(unknown_parameter.contains("`group` has no parameter named `weight`"), "{unknown_parameter}");

	let unknown_node = error_message(
		r#"
		#![syntax(1)]
		use test_nodes::missing@1;
		#[category("Test")]
		fn bad@1(content) -> (out) { content >> missing() }
		"#,
	);
	assert!(unknown_node.contains("No node or graph is named `test_nodes::missing`"), "{unknown_node}");

	let not_used = error_message(
		r#"
		#![syntax(1)]
		#[category("Test")]
		fn bad@1(content) -> (out) { content >> group() }
		"#,
	);
	assert!(not_used.contains("`group` isn't used"), "{not_used}");
}

#[test]
fn rejects_wrong_versions_and_unused_entries() {
	let wrong_version = error_message(
		r#"
		#![syntax(1)]
		use test_nodes::group@2;
		#[category("Test")]
		fn bad@1(content) -> (out) { content >> group() }
		"#,
	);
	assert!(wrong_version.contains("is at version 1, not 2"), "{wrong_version}");

	let unused = error_message(
		r#"
		#![syntax(1)]
		use test_nodes::{extend@1, group@1};
		#[category("Test")]
		fn bad@1(content) -> (out) { content >> group() }
		"#,
	);
	assert!(unused.contains("`extend` is used but never called"), "{unused}");
}

#[test]
fn rejects_wiring_mistakes() {
	let primary_twice = error_message(
		r#"
		#![syntax(1)]
		use test_nodes::group@1;
		#[category("Test")]
		fn bad@1(content) -> (out) { content >> group(content) }
		"#,
	);
	assert!(primary_twice.contains("is already fed"), "{primary_twice}");

	let looped = error_message(
		r#"
		#![syntax(1)]
		use test_nodes::group@1;
		#[category("Test")]
		fn bad@1(content) -> (out) {
			let node = group();
			node >> node
		}
		"#,
	);
	assert!(looped.contains("makes a loop"), "{looped}");

	let export_from_import = error_message(
		r#"
		#![syntax(1)]
		#[category("Test")]
		fn bad@1(content) -> (out) { content }
		"#,
	);
	assert!(export_from_import.contains("straight from an import"), "{export_from_import}");
}

#[test]
fn errors_name_where_the_graph_is_written() {
	let (_, errors) = resolve_texts(&["#![syntax(1)] #[category(\"Test\")] fn bad@1(content) -> (out) { content >> missing() }"]);
	let error = errors.first().expect("the graph should be rejected");

	assert_eq!((error.file, error.line, error.column), ("test_graphs.rs", 1, 1));
	assert!(error.excerpt.starts_with("missing()"), "{}", error.excerpt);
}
