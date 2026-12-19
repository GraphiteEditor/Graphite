use crate::content_hash::ContentHash;
use crate::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, PathReporting, ScopeInjection};
use crate::ids::{NetworkId, NetworkLocation, NodeId};
use crate::sink::{GraphSink, SinkError};
use crate::types::TypeHandle;
use rustc_hash::FxHashMap;

#[derive(Clone)]
pub struct Subnetwork {
	nodes: Vec<NodeDescription>,
	exports: Vec<InputDescription>,
}

impl Subnetwork {
	pub fn build<Exports: IntoIterator<Item: Into<InputDescription>>>(define: impl FnOnce(&mut SubnetworkBuilder) -> Exports) -> Self {
		let mut builder = SubnetworkBuilder { nodes: Vec::new() };
		let exports = define(&mut builder).into_iter().map(Into::into).collect();

		Self { nodes: builder.nodes, exports }
	}
}

pub struct SubnetworkBuilder {
	nodes: Vec<NodeDescription>,
}

impl SubnetworkBuilder {
	pub fn node(&mut self, identifier: &str, call_argument: TypeHandle, inputs: impl IntoIterator<Item: Into<InputDescription>>) -> SubnetworkNode {
		let id = NodeId(self.nodes.len() as u64);
		self.nodes.push(NodeDescription {
			implementation: ImplementationDescription::ProtoNode(identifier.to_string()),
			inputs: inputs.into_iter().map(Into::into).collect(),
			call_argument,
			visible: true,
			compile_metadata: CompileMetadataDescription::default(),
		});

		SubnetworkNode(id)
	}

	#[must_use]
	pub fn import(&self, index: u32) -> InputDescription {
		InputDescription::Import { index }
	}

	pub fn imports(&self, count: u32) -> impl Iterator<Item = InputDescription> + use<> {
		(0..count).map(|index| InputDescription::Import { index })
	}
}

#[derive(Clone, Copy)]
pub struct SubnetworkNode(NodeId);

impl SubnetworkNode {
	#[must_use]
	pub fn output(self, output: u32) -> InputDescription {
		InputDescription::Node { node: self.0, output }
	}
}

impl From<SubnetworkNode> for InputDescription {
	fn from(node: SubnetworkNode) -> Self {
		node.output(0)
	}
}

#[derive(Clone)]
pub enum Substitute {
	ProtoNode(String),
	Network(Subnetwork),
}

impl From<Subnetwork> for Substitute {
	fn from(subnetwork: Subnetwork) -> Self {
		Self::Network(subnetwork)
	}
}

#[derive(Default)]
struct RuleEntry {
	declared_inputs: Option<Vec<InputDescription>>,
	compile_metadata: Option<CompileMetadataDescription>,
	substitute: Option<Substitute>,
}

#[derive(Default)]
pub struct PreprocessorBuilder {
	entries: FxHashMap<String, RuleEntry>,
}

impl PreprocessorBuilder {
	pub fn substitute(&mut self, identifier: &str, substitute: impl Into<Substitute>) -> &mut Self {
		self.entry(identifier).substitute = Some(substitute.into());
		self
	}

	pub fn declared_inputs(&mut self, identifier: &str, inputs: Vec<InputDescription>) -> &mut Self {
		self.entry(identifier).declared_inputs = Some(inputs);
		self
	}

	pub fn compile_metadata(&mut self, identifier: &str, metadata: CompileMetadataDescription) -> &mut Self {
		self.entry(identifier).compile_metadata = Some(metadata);
		self
	}

	#[must_use]
	pub fn build(self) -> Preprocessor {
		let rules = self.entries.iter().map(|(identifier, entry)| (identifier.clone(), self.rule(identifier, entry))).collect();

		Preprocessor { rules }
	}

	fn entry(&mut self, identifier: &str) -> &mut RuleEntry {
		self.entries.entry(identifier.to_string()).or_default()
	}

	fn rule(&self, identifier: &str, entry: &RuleEntry) -> Rule {
		let (replacement, compile_metadata) = match &entry.substitute {
			None => (None, entry.compile_metadata.clone()),
			Some(Substitute::ProtoNode(substitute)) => (Some(Replacement::ProtoNode(substitute.clone())), self.compile_metadata_of(substitute)),
			Some(Substitute::Network(subnetwork)) => {
				let network = NetworkId(ContentHash::of(&("Expansion", identifier)).0[0]);
				let subnetwork = self.annotated(subnetwork);
				(Some(Replacement::Network { network, subnetwork }), None)
			}
		};

		Rule {
			declared_inputs: entry.declared_inputs.clone(),
			replacement,
			compile_metadata,
		}
	}

	fn annotated(&self, subnetwork: &Subnetwork) -> Subnetwork {
		let mut annotated = subnetwork.clone();
		for node in &mut annotated.nodes {
			if let ImplementationDescription::ProtoNode(identifier) = &node.implementation
				&& let Some(compile_metadata) = self.compile_metadata_of(identifier)
			{
				node.compile_metadata = compile_metadata;
			}
		}
		annotated
	}

	fn compile_metadata_of(&self, identifier: &str) -> Option<CompileMetadataDescription> {
		self.entries.get(identifier)?.compile_metadata.clone()
	}
}

enum Replacement {
	ProtoNode(String),
	Network { network: NetworkId, subnetwork: Subnetwork },
}

struct Rule {
	declared_inputs: Option<Vec<InputDescription>>,
	replacement: Option<Replacement>,
	compile_metadata: Option<CompileMetadataDescription>,
}

pub struct Preprocessor {
	rules: FxHashMap<String, Rule>,
}

impl Preprocessor {
	pub fn apply<Output>(&self, sink: &mut (impl GraphSink + ?Sized), edit: impl FnOnce(&mut dyn GraphSink) -> Output) -> Output {
		edit(&mut Preprocessing { sink, preprocessor: self })
	}
}

struct Preprocessing<'a, Sink: ?Sized> {
	sink: &'a mut Sink,
	preprocessor: &'a Preprocessor,
}

impl<Sink: GraphSink + ?Sized> Preprocessing<'_, Sink> {
	fn preprocessed(&mut self, mut description: NodeDescription) -> Result<NodeDescription, SinkError> {
		let ImplementationDescription::ProtoNode(identifier) = &description.implementation else {
			return Ok(description);
		};
		let Some(rule) = self.preprocessor.rules.get(identifier) else { return Ok(description) };

		if let Some(declared_inputs) = &rule.declared_inputs {
			if let Some(missing) = declared_inputs.get(description.inputs.len()..) {
				description.inputs.extend_from_slice(missing);
			}
			description.inputs.truncate(declared_inputs.len());
		}

		match &rule.replacement {
			Some(Replacement::Network { network, subnetwork }) => {
				self.add_subnetwork(*network, subnetwork)?;
				description.implementation = ImplementationDescription::Network(*network);
				return Ok(description);
			}
			Some(Replacement::ProtoNode(substitute)) => description.implementation = ImplementationDescription::ProtoNode(substitute.clone()),
			None => {}
		}

		if let Some(compile_metadata) = &rule.compile_metadata
			&& description.compile_metadata == CompileMetadataDescription::default()
		{
			description.compile_metadata = compile_metadata.clone();
		}
		Ok(description)
	}

	fn add_subnetwork(&mut self, network: NetworkId, subnetwork: &Subnetwork) -> Result<(), SinkError> {
		match self.sink.add_network(network, PathReporting::Collapsed) {
			Err(SinkError::NetworkExists(_)) => return Ok(()),
			added => added?,
		}

		let location = NetworkLocation::Definition(network);
		for (id, node) in (0..).zip(&subnetwork.nodes) {
			self.sink.add_node(location, NodeId(id), node.clone())?;
		}
		for (index, export) in (0..).zip(&subnetwork.exports) {
			self.sink.set_export(location, index, Some(export.clone()))?;
		}
		Ok(())
	}
}

impl<Sink: GraphSink + ?Sized> GraphSink for Preprocessing<'_, Sink> {
	fn add_network(&mut self, network: NetworkId, path_reporting: PathReporting) -> Result<(), SinkError> {
		self.sink.add_network(network, path_reporting)
	}

	fn remove_network(&mut self, network: NetworkId) -> Result<(), SinkError> {
		self.sink.remove_network(network)
	}

	fn add_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		let description = self.preprocessed(description)?;
		self.sink.add_node(network, node, description)
	}

	fn replace_node(&mut self, network: NetworkLocation, node: NodeId, description: NodeDescription) -> Result<(), SinkError> {
		let description = self.preprocessed(description)?;
		self.sink.replace_node(network, node, description)
	}

	fn remove_node(&mut self, network: NetworkLocation, node: NodeId) -> Result<(), SinkError> {
		self.sink.remove_node(network, node)
	}

	fn set_input(&mut self, network: NetworkLocation, node: NodeId, index: u32, input: InputDescription) -> Result<(), SinkError> {
		self.sink.set_input(network, node, index, input)
	}

	fn set_export(&mut self, network: NetworkLocation, index: u32, export: Option<InputDescription>) -> Result<(), SinkError> {
		self.sink.set_export(network, index, export)
	}

	fn set_scope_injection(&mut self, network: NetworkLocation, key: String, injection: Option<ScopeInjection>) -> Result<(), SinkError> {
		self.sink.set_scope_injection(network, key, injection)
	}

	fn set_visibility(&mut self, network: NetworkLocation, node: NodeId, visible: bool) -> Result<(), SinkError> {
		self.sink.set_visibility(network, node, visible)
	}
}
