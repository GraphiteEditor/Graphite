use core_types::memo::MemoHash;
use core_types::registry::{DestructureFieldMetadata, DestructureMetadata, FieldMetadata, NodeFlags, NodeMetadata, RegistryValueSource, RegistryWidgetOverride};
use core_types::{Context, ContextFeature, NodeIOTypes, ProtoNodeIdentifier, Type, concrete, item};
use graph_craft::document::value::TaggedValue;
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, PathReporting, ScopeInjection};
use graphene_compiler::ids::{DocumentId, Link, NetworkId, NetworkLocation, NodeId};
use graphene_compiler::preprocessor::PreprocessorBuilder;
use graphene_compiler::sink::{GraphSink, SinkError};
use graphene_compiler_adapter::{add_registry_rules, type_handle, value_input};
use std::collections::HashSet;

const MEMOIZED: ProtoNodeIdentifier = ProtoNodeIdentifier::new("test::Memoized");
const HIDDEN_PRIMARY: ProtoNodeIdentifier = ProtoNodeIdentifier::new("test::HiddenPrimary");
const VISIBLE_PRIMARY: ProtoNodeIdentifier = ProtoNodeIdentifier::new("test::VisiblePrimary");
const FIRST_EXTRACTOR: ProtoNodeIdentifier = ProtoNodeIdentifier::new("test::FirstExtractor");
const SECOND_EXTRACTOR: ProtoNodeIdentifier = ProtoNodeIdentifier::new("test::SecondExtractor");
const PADDED: ProtoNodeIdentifier = ProtoNodeIdentifier::new("test::Padded");
const ANNOTATED: ProtoNodeIdentifier = ProtoNodeIdentifier::new("test::Annotated");
const UNKNOWN: ProtoNodeIdentifier = ProtoNodeIdentifier::new("test::Unknown");

#[derive(Default)]
struct RecordingSink {
	networks: HashSet<NetworkId>,
	operations: Vec<String>,
}

impl GraphSink for RecordingSink {
	fn add_network(&mut self, network: NetworkId, path_reporting: PathReporting) -> Result<(), SinkError> {
		if !self.networks.insert(network) {
			self.operations.push(format!("add_network {network:?} exists"));
			return Err(SinkError::NetworkExists(network));
		}
		self.operations.push(format!("add_network {network:?} {path_reporting:?}"));
		Ok(())
	}

	fn remove_network(&mut self, network: NetworkId) -> Result<(), SinkError> {
		self.networks.remove(&network);
		self.operations.push(format!("remove_network {network:?}"));
		Ok(())
	}

	fn add_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		self.operations.push(format!("add_node {network:?} {node:?} {}", node_rendering(&description)));
		Ok(())
	}

	fn replace_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		self.operations.push(format!("replace_node {network:?} {node:?} {}", node_rendering(&description)));
		Ok(())
	}

	fn remove_node(&mut self, network: NetworkLocation, node: NodeId) -> Result<(), SinkError> {
		self.operations.push(format!("remove_node {network:?} {node:?}"));
		Ok(())
	}

	fn set_input(&mut self, network: NetworkLocation, node: NodeId, index: u32, input: InputDescription) -> Result<(), SinkError> {
		self.operations.push(format!("set_input {network:?} {node:?} {index} {}", input_rendering(&input)));
		Ok(())
	}

	fn set_export(&mut self, network: NetworkLocation, index: u32, export: Option<InputDescription>) -> Result<(), SinkError> {
		let export = export.as_ref().map_or_else(|| "none".to_string(), input_rendering);
		self.operations.push(format!("set_export {network:?} {index} {export}"));
		Ok(())
	}

	fn set_scope_injection(&mut self, network: NetworkLocation, key: String, injection: Option<ScopeInjection>) -> Result<(), SinkError> {
		self.operations.push(format!("set_scope_injection {network:?} {key} {}", injection.is_some()));
		Ok(())
	}

	fn set_visibility(&mut self, network: NetworkLocation, node: NodeId, visible: bool) -> Result<(), SinkError> {
		self.operations.push(format!("set_visibility {network:?} {node:?} {visible}"));
		Ok(())
	}
}

fn node_rendering(description: &NodeDescription) -> String {
	let implementation = match &description.implementation {
		ImplementationDescription::ProtoNode(identifier) => format!("proto {identifier}"),
		ImplementationDescription::Network(network) => format!("network {network:?}"),
		ImplementationDescription::Linked { link, transparent } => format!("linked {link:?} {transparent}"),
	};
	let inputs: Vec<String> = description.inputs.iter().map(input_rendering).collect();
	let CompileMetadataDescription {
		reads,
		binds,
		forbidden_reads,
		forwards_input,
		constant_inputs,
	} = &description.compile_metadata;

	format!(
		"{implementation} inputs [{}] call {:?} visible {} reads {reads:?} binds {binds:?} forbidden {forbidden_reads:?} forwards {forwards_input} constant {constant_inputs}",
		inputs.join(", "),
		description.call_argument,
		description.visible,
	)
}

fn input_rendering(input: &InputDescription) -> String {
	match input {
		InputDescription::Node { node, output } => format!("node {} output {output}", node.0),
		InputDescription::Value(value) => {
			let payload = value.payload.downcast_ref::<MemoHash<TaggedValue>>().map(|value| format!("{:?}", **value));
			format!("value {:?} {:?} {}", value.ty, payload, value.constant.is_some())
		}
		InputDescription::Import { index } => format!("import {index}"),
		InputDescription::Scope(key) => format!("scope {key}"),
		InputDescription::Reflection { reflection, ty } => format!("reflection {reflection:?} {ty:?}"),
	}
}

fn field(value_source: RegistryValueSource, default_type: Option<Type>, constant: bool) -> FieldMetadata {
	FieldMetadata {
		name: "field",
		description: "",
		internal: false,
		exposed: true,
		widget_override: RegistryWidgetOverride::None,
		value_source,
		default_colors: None,
		default_type,
		number_soft_min: None,
		number_soft_max: None,
		number_hard_min: None,
		number_hard_max: None,
		number_mode_range: false,
		number_display_decimal_places: None,
		number_step: None,
		unit: None,
		multiline: false,
		progression: false,
		constant,
		baked: false,
	}
}

fn node_metadata(fields: Vec<FieldMetadata>, flags: NodeFlags, context_features: Vec<ContextFeature>, output_fields: Option<DestructureMetadata>) -> NodeMetadata {
	NodeMetadata {
		display_name: "Test",
		category: "",
		icon: None,
		fields,
		description: "",
		inspector: None,
		context_features,
		flags,
		version: 1,
		output_fields,
	}
}

fn destructured(has_primary: bool, extractors: &[ProtoNodeIdentifier]) -> DestructureMetadata {
	DestructureMetadata {
		fields: extractors
			.iter()
			.map(|extractor| DestructureFieldMetadata {
				name: "output",
				description: "",
				extractor: extractor.clone(),
				ty: item!(f64),
				mapped_ty: item!(f64),
			})
			.collect(),
		has_primary,
		mapped_type: concrete!(f64),
	}
}

fn signatures() -> Vec<(ProtoNodeIdentifier, NodeIOTypes)> {
	let signature = |call_argument: Type, inputs: Vec<Type>| NodeIOTypes::new(call_argument, concrete!(f64), inputs);

	vec![
		(MEMOIZED, signature(concrete!(Context), vec![concrete!(f64), concrete!(f64)])),
		(MEMOIZED, signature(concrete!(f64), vec![concrete!(f64), concrete!(f64)])),
		(HIDDEN_PRIMARY, signature(concrete!(Context), vec![concrete!(f64)])),
		(VISIBLE_PRIMARY, signature(concrete!(Context), vec![concrete!(f64)])),
		(
			PADDED,
			signature(concrete!(Context), vec![concrete!(f64), concrete!(f64), concrete!(u32), concrete!(String), concrete!(f64)]),
		),
		(ANNOTATED, signature(concrete!(Context), vec![concrete!(String), concrete!(f64)])),
	]
}

fn registry_metadata() -> Vec<(ProtoNodeIdentifier, NodeMetadata)> {
	let memoize = NodeFlags {
		memoize: true,
		..NodeFlags::default()
	};
	let default_number = || field(RegistryValueSource::Default("3"), None, false);

	let padded_fields = vec![
		field(RegistryValueSource::Default("2"), None, false),
		field(RegistryValueSource::Scope("key"), None, false),
		field(RegistryValueSource::SourceId, None, false),
		field(RegistryValueSource::NodePath, None, false),
		field(RegistryValueSource::None, Some(item!(f64)), false),
	];
	let annotated = NodeFlags {
		footprint_invariant: true,
		forwards_input: true,
		..NodeFlags::default()
	};

	vec![
		(MEMOIZED, node_metadata(vec![default_number(), default_number()], memoize, Vec::new(), None)),
		(
			HIDDEN_PRIMARY,
			node_metadata(
				vec![default_number()],
				NodeFlags::default(),
				Vec::new(),
				Some(destructured(false, &[FIRST_EXTRACTOR, SECOND_EXTRACTOR])),
			),
		),
		(
			VISIBLE_PRIMARY,
			node_metadata(vec![default_number()], NodeFlags::default(), Vec::new(), Some(destructured(true, &[FIRST_EXTRACTOR]))),
		),
		(FIRST_EXTRACTOR, node_metadata(Vec::new(), NodeFlags::default(), vec![ContextFeature::ExtractIndex], None)),
		(PADDED, node_metadata(padded_fields, NodeFlags::default(), Vec::new(), None)),
		(
			ANNOTATED,
			node_metadata(
				vec![field(RegistryValueSource::None, None, true), default_number()],
				annotated,
				vec![ContextFeature::ExtractFootprint, ContextFeature::InjectRealTime],
				None,
			),
		),
		(
			graphene_core::memo::memoize::IDENTIFIER,
			node_metadata(Vec::new(), NodeFlags::default(), vec![ContextFeature::ExtractVarArgs], None),
		),
	]
}

fn node(identifier: &ProtoNodeIdentifier, input_count: usize) -> NodeDescription {
	NodeDescription {
		implementation: ImplementationDescription::ProtoNode(identifier.as_str().to_string()),
		inputs: (0..input_count).map(|index| value_input(TaggedValue::String(index.to_string()))).collect(),
		call_argument: type_handle(&concrete!(Context)),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn edits(sink: &mut dyn GraphSink) -> Result<(), SinkError> {
	let root = NetworkLocation::Root;

	sink.add_node(root, NodeId(10), node(&MEMOIZED, 1))?;
	sink.add_node(root, NodeId(11), node(&MEMOIZED, 2))?;
	sink.replace_node(root, NodeId(11), node(&MEMOIZED, 3))?;
	sink.add_node(root, NodeId(12), node(&HIDDEN_PRIMARY, 1))?;
	sink.add_node(root, NodeId(13), node(&VISIBLE_PRIMARY, 1))?;
	sink.add_node(root, NodeId(14), node(&graphene_core::ops::passthrough::IDENTIFIER, 1))?;
	sink.add_node(root, NodeId(15), node(&PADDED, 1))?;
	sink.replace_node(root, NodeId(15), node(&PADDED, 7))?;
	sink.add_node(root, NodeId(16), node(&ANNOTATED, 2))?;

	let preset = CompileMetadataDescription {
		forwards_input: true,
		..CompileMetadataDescription::default()
	};
	sink.add_node(
		root,
		NodeId(17),
		NodeDescription {
			compile_metadata: preset,
			..node(&ANNOTATED, 0)
		},
	)?;
	sink.add_node(root, NodeId(18), node(&UNKNOWN, 1))?;
	sink.add_node(root, NodeId(19), node(&FIRST_EXTRACTOR, 0))?;

	let network = NodeDescription {
		implementation: ImplementationDescription::Network(NetworkId(7)),
		..node(&MEMOIZED, 0)
	};
	sink.add_node(root, NodeId(20), network)?;
	let link = Link {
		document: DocumentId(1),
		network: root,
	};
	let linked = NodeDescription {
		implementation: ImplementationDescription::Linked { link, transparent: true },
		..node(&PADDED, 0)
	};
	sink.replace_node(root, NodeId(21), linked)?;

	sink.set_input(root, NodeId(15), 0, InputDescription::Import { index: 0 })?;
	sink.set_export(root, 0, Some(InputDescription::Node { node: NodeId(10), output: 0 }))?;
	sink.set_visibility(root, NodeId(16), false)?;
	sink.remove_node(root, NodeId(18))?;
	sink.add_network(NetworkId(7), PathReporting::Own)?;
	sink.remove_network(NetworkId(7))
}

fn recorded_operations() -> Vec<String> {
	let (signatures, metadata) = (signatures(), registry_metadata());
	let preprocessor = add_registry_rules(
		PreprocessorBuilder::default(),
		signatures.iter().map(|(identifier, types)| (identifier, types)),
		metadata.iter().map(|(identifier, metadata)| (identifier, metadata)),
	)
	.build();

	let mut sink = RecordingSink::default();
	preprocessor.apply(&mut sink, edits).expect("the edits apply");
	sink.operations
}

const EXPECTED: &[&str] = &[
	r#"add_network NetworkId(8141470149077305110) Collapsed"#,
	r#"add_node Definition(NetworkId(8141470149077305110)) NodeId(0) proto test::Memoized inputs [import 0, import 1] call D visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Definition(NetworkId(8141470149077305110)) NodeId(1) proto graphene_core::memo::MemoizeNode inputs [node 0 output 0] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads ["varargs"] binds [] forbidden [] forwards false constant 0"#,
	r#"set_export Definition(NetworkId(8141470149077305110)) 0 node 1 output 0"#,
	r#"add_node Root NodeId(10) network NetworkId(8141470149077305110) inputs [value Item<alloc::string::String> Some("String(\"0\")") false, value Item<f64> Some("Number(3.0)") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_network NetworkId(8141470149077305110) exists"#,
	r#"add_node Root NodeId(11) network NetworkId(8141470149077305110) inputs [value Item<alloc::string::String> Some("String(\"0\")") false, value Item<alloc::string::String> Some("String(\"1\")") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_network NetworkId(8141470149077305110) exists"#,
	r#"replace_node Root NodeId(11) network NetworkId(8141470149077305110) inputs [value Item<alloc::string::String> Some("String(\"0\")") false, value Item<alloc::string::String> Some("String(\"1\")") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_network NetworkId(87542293025648660) Collapsed"#,
	r#"add_node Definition(NetworkId(87542293025648660)) NodeId(0) proto test::HiddenPrimary inputs [import 0] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Definition(NetworkId(87542293025648660)) NodeId(1) proto graphene_core::memo::MemoizeNode inputs [node 0 output 0] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads ["varargs"] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Definition(NetworkId(87542293025648660)) NodeId(2) proto test::FirstExtractor inputs [node 1 output 0] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads ["index"] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Definition(NetworkId(87542293025648660)) NodeId(3) proto test::SecondExtractor inputs [node 1 output 0] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"set_export Definition(NetworkId(87542293025648660)) 0 node 1 output 0"#,
	r#"set_export Definition(NetworkId(87542293025648660)) 1 node 2 output 0"#,
	r#"set_export Definition(NetworkId(87542293025648660)) 2 node 3 output 0"#,
	r#"add_node Root NodeId(12) network NetworkId(87542293025648660) inputs [value Item<alloc::string::String> Some("String(\"0\")") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_network NetworkId(15957570549558262057) Collapsed"#,
	r#"add_node Definition(NetworkId(15957570549558262057)) NodeId(0) proto test::VisiblePrimary inputs [import 0] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Definition(NetworkId(15957570549558262057)) NodeId(1) proto graphene_core::memo::MemoizeNode inputs [node 0 output 0] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads ["varargs"] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Definition(NetworkId(15957570549558262057)) NodeId(2) proto test::FirstExtractor inputs [node 1 output 0] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads ["index"] binds [] forbidden [] forwards false constant 0"#,
	r#"set_export Definition(NetworkId(15957570549558262057)) 0 node 2 output 0"#,
	r#"add_node Root NodeId(13) network NetworkId(15957570549558262057) inputs [value Item<alloc::string::String> Some("String(\"0\")") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_network NetworkId(3177797839312041666) Collapsed"#,
	r#"set_export Definition(NetworkId(3177797839312041666)) 0 import 0"#,
	r#"add_node Root NodeId(14) network NetworkId(3177797839312041666) inputs [value Item<alloc::string::String> Some("String(\"0\")") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Root NodeId(15) proto test::Padded inputs [value Item<alloc::string::String> Some("String(\"0\")") false, scope key, reflection SourceId Item<core_types::runtime::SourceId>, reflection NodePath Item<core_types::list::NodeIdPath>, value Item<f64> Some("Number(0.0)") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"replace_node Root NodeId(15) proto test::Padded inputs [value Item<alloc::string::String> Some("String(\"0\")") false, value Item<alloc::string::String> Some("String(\"1\")") false, value Item<alloc::string::String> Some("String(\"2\")") false, value Item<alloc::string::String> Some("String(\"3\")") false, value Item<alloc::string::String> Some("String(\"4\")") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Root NodeId(16) proto test::Annotated inputs [value Item<alloc::string::String> Some("String(\"0\")") false, value Item<alloc::string::String> Some("String(\"1\")") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads ["footprint"] binds ["real_time"] forbidden ["footprint"] forwards true constant 1"#,
	r#"add_node Root NodeId(17) proto test::Annotated inputs [value Item<alloc::string::String> Some("String(\"\")") false, value Item<f64> Some("Number(3.0)") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards true constant 0"#,
	r#"add_node Root NodeId(18) proto test::Unknown inputs [value Item<alloc::string::String> Some("String(\"0\")") false] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Root NodeId(19) proto test::FirstExtractor inputs [] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads ["index"] binds [] forbidden [] forwards false constant 0"#,
	r#"add_node Root NodeId(20) network NetworkId(7) inputs [] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"replace_node Root NodeId(21) linked Link { document: DocumentId(1), network: Root } true inputs [] call core::option::Option<alloc::sync::Arc<core_types::context::OwnedContextImpl>> visible true reads [] binds [] forbidden [] forwards false constant 0"#,
	r#"set_input Root NodeId(15) 0 import 0"#,
	r#"set_export Root 0 node 10 output 0"#,
	r#"set_visibility Root NodeId(16) false"#,
	r#"remove_node Root NodeId(18)"#,
	r#"add_network NetworkId(7) Own"#,
	r#"remove_network NetworkId(7)"#,
];

#[test]
fn preprocessing_emits_the_recorded_operations() {
	// Arc has a different type name with some versions of rustc
	let arc = std::any::type_name::<std::sync::Arc<()>>().strip_suffix("<()>").unwrap();
	let expected_reformatted: Vec<_> = EXPECTED.iter().map(|line| line.replace("alloc::sync::Arc", arc)).collect();

	assert_eq!(recorded_operations(), expected_reformatted);
}
