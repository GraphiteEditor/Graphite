//! Resolves parsed graph text against the registered nodes and graphs, producing the graph's `GraphMetadata`.

use crate::layout::{LayoutNode, layout};
use crate::syntax::{Attribute, Expression, GraphItem, Import, Source, StateKind, Use, ValueKind, doc_comment};
use convert_case::{Case, Casing};
use core_types::registry::{
	FieldMetadata, GraphExportMetadata, GraphInputSource, GraphMetadata, GraphNodeImplementation, GraphNodeMetadata, GraphValue, NodeMetadata, RegistryValueSource, RegistryWidgetOverride,
};
use core_types::{ProtoNodeIdentifier, Type, concrete, generic};
use proc_macro2::Span;
use std::collections::{HashMap, HashSet};
use syn::ext::IdentExt;
use syn::parse::{ParseStream, Parser};
use syn::{Error, Ident, LitBool, LitInt, LitStr, Token};

/// The registered nodes and the graphs resolved so far, which graph text can use.
pub struct Context<'a> {
	pub proto_nodes: &'a HashMap<ProtoNodeIdentifier, NodeMetadata>,
	pub graphs: &'a [GraphMetadata],
}

pub enum ResolveError {
	/// A used name matches nothing yet, which may be a graph that resolves later.
	Unresolved(Error),
	Invalid(Error),
}

impl From<Error> for ResolveError {
	fn from(error: Error) -> Self {
		Self::Invalid(error)
	}
}

/// What a used name refers to.
#[derive(Clone, Copy)]
enum Target<'a> {
	ProtoNode(&'a ProtoNodeIdentifier, &'a NodeMetadata),
	Graph(&'a GraphMetadata),
}

impl<'a> Target<'a> {
	fn parameters(&self) -> &'a [FieldMetadata] {
		match self {
			Self::ProtoNode(_, metadata) => &metadata.fields,
			Self::Graph(graph) => &graph.imports,
		}
	}

	fn implementation(&self) -> GraphNodeImplementation {
		match self {
			Self::ProtoNode(identifier, _) => GraphNodeImplementation::ProtoNode((*identifier).clone()),
			Self::Graph(graph) => GraphNodeImplementation::Graph(graph.identifier),
		}
	}
}

/// What feeds an input or export while the body is read.
#[derive(Clone)]
enum Feed {
	/// A node's output, chosen by name, or else its primary output.
	Node {
		node: usize,
		output: Option<usize>,
	},
	Import(usize),
	Value {
		value: GraphValue,
		exposed: Option<bool>,
	},
	Scope(String),
	NodePath,
	SourceId,
}

struct Node<'a> {
	target: Target<'a>,
	name: Ident,
	inputs: Vec<(usize, Feed)>,
	states: Vec<StateKind>,
}

struct Resolver<'a> {
	context: &'a Context<'a>,
	graph_path: String,
	uses: HashMap<String, &'a Use>,
	used: HashSet<String>,
	imports: &'a [Import],
	bindings: HashMap<String, Feed>,
	nodes: Vec<Node<'a>>,
	/// The parameters of the inner inputs each import feeds, in the order they're written.
	import_consumers: Vec<Vec<FieldMetadata>>,
}

/// Resolves a parsed graph text, given the module path its graph is defined in.
pub fn resolve(source: &Source, module_path: &str, context: &Context) -> Result<GraphMetadata, ResolveError> {
	let graph = &source.graph;
	let graph_path = format!("{module_path}::{}", graph.name);

	let mut uses = HashMap::new();
	for entry in &source.uses {
		let local_name = entry.local_name();
		if uses.insert(local_name.to_string(), entry).is_some() {
			return Err(Error::new(local_name.span(), format!("`{local_name}` is used twice. Rename one with `as`")).into());
		}
	}

	let mut resolver = Resolver {
		context,
		graph_path,
		uses,
		used: HashSet::new(),
		imports: &graph.imports,
		bindings: HashMap::new(),
		nodes: Vec::new(),
		import_consumers: vec![Vec::new(); graph.imports.len()],
	};

	for binding in &graph.bindings {
		let name = binding.name.to_string();
		if resolver.bindings.contains_key(&name) || resolver.import_index(&binding.name).is_some() {
			return Err(Error::new(binding.name.span(), format!("`{name}` is already the name of a binding or import")).into());
		}
		let feed = resolver.read(&binding.value)?;
		resolver.bindings.insert(name, feed);
	}

	let export_feeds = resolver.read_exports(&graph.result, graph.exports.len())?;

	if let Some(unused) = source.uses.iter().find(|entry| !resolver.used.contains(&entry.local_name().to_string())) {
		return Err(Error::new(unused.local_name().span(), format!("`{}` is used but never called", unused.local_name())).into());
	}

	resolver.build(graph, module_path, export_feeds)
}

impl<'a> Resolver<'a> {
	fn import_index(&self, name: &Ident) -> Option<usize> {
		self.imports.iter().position(|import| import.name.as_ref() == Some(name))
	}

	fn read(&mut self, expression: &'a Expression) -> Result<Feed, ResolveError> {
		match expression {
			Expression::Name(name) => {
				if let Some(feed) = self.bindings.get(&name.to_string()) {
					return Ok(feed.clone());
				}
				if let Some(index) = self.import_index(name) {
					return Ok(Feed::Import(index));
				}
				Err(Error::new(name.span(), format!("`{name}` isn't a binding or import. Call a node with parentheses, like `{name}()`")).into())
			}
			Expression::Value(value) => Ok(Feed::Value {
				value: match &value.kind {
					ValueKind::Integer(integer) => GraphValue::Integer(*integer),
					ValueKind::Number(number) => GraphValue::Number(*number),
					ValueKind::Bool(boolean) => GraphValue::Bool(*boolean),
					ValueKind::String(string) => GraphValue::String(string.clone()),
					ValueKind::Vec2(x, y) => GraphValue::vec2(*x, *y),
				},
				exposed: None,
			}),
			Expression::Call(call) => self.read_call(call),
			Expression::Feed { upstream, downstream, span } => {
				let upstream_feed = self.read(upstream)?;
				let Feed::Node { node, output } = self.read(downstream)? else {
					return Err(Error::new(downstream.span(), "The right side of `>>` is a node, like `fill()`, or a binding naming one").into());
				};

				if let Feed::Node { node: upstream_node, .. } = upstream_feed
					&& self.is_fed_by(upstream_node, node)
				{
					return Err(Error::new(*span, "This wire makes a loop, since the node on the right already feeds the left side").into());
				}

				let entry = &self.nodes[node];
				if entry.target.parameters().is_empty() {
					return Err(Error::new(entry.name.span(), format!("`{}` has no parameters, so `>>` has no input to feed", entry.name)).into());
				}
				if entry.inputs.iter().any(|(index, _)| *index == 0) {
					let primary = &entry.target.parameters()[0];
					let message = format!("The primary input of `{}`, `{}`, is already fed, so `>>` can't feed it too", entry.name, primary.identifier);
					return Err(Error::new(*span, message).into());
				}

				self.connect(node, 0, upstream_feed);
				Ok(Feed::Node { node, output })
			}
			Expression::Output { node, output } => {
				let Feed::Node { node, output: None } = self.read(node)? else {
					return Err(Error::new(output.span(), "Only a node has outputs to choose from, and only one can be chosen").into());
				};
				let Target::Graph(graph) = self.nodes[node].target else {
					return Err(Error::new(output.span(), "Only a graph's outputs can be chosen by name").into());
				};
				let name = output.unraw().to_string();
				let Some(index) = graph.exports.iter().position(|export| export.identifier == name) else {
					return Err(Error::new(output.span(), format!("`{}` has no output named `{name}`", self.nodes[node].name)).into());
				};
				Ok(Feed::Node { node, output: Some(index) })
			}
			Expression::Tuple { span, .. } => Err(Error::new(*span, "A tuple only gives a graph's exports, as its final expression").into()),
		}
	}

	fn read_exports(&mut self, result: &'a Expression, export_count: usize) -> Result<Vec<Feed>, ResolveError> {
		let values: Vec<&Expression> = match result {
			Expression::Tuple { elements, .. } => elements.iter().collect(),
			single => vec![single],
		};
		if values.len() != export_count {
			return Err(Error::new(result.span(), format!("The graph names {export_count} exports, but ends with {} values", values.len())).into());
		}

		values
			.into_iter()
			.map(|value| match self.read(value)? {
				Feed::Import(_) | Feed::Scope(_) => Err(Error::new(value.span(), "An export can't come straight from an import or scope yet, so pass it through a node first").into()),
				feed => Ok(feed),
			})
			.collect()
	}

	/// Whether `node` is `source` or feeds it through any chain of wires.
	fn is_fed_by(&self, node: usize, source: usize) -> bool {
		let mut visited = vec![false; self.nodes.len()];
		let mut stack = vec![node];

		while let Some(current) = stack.pop() {
			if current == source {
				return true;
			}
			if std::mem::replace(&mut visited[current], true) {
				continue;
			}
			stack.extend(self.nodes[current].inputs.iter().filter_map(|(_, feed)| match feed {
				Feed::Node { node, .. } => Some(*node),
				_ => None,
			}));
		}

		false
	}

	fn connect(&mut self, node: usize, input: usize, feed: Feed) {
		if let Feed::Import(import) = feed {
			let parameter = self.nodes[node].target.parameters()[input].clone();
			self.import_consumers[import].push(parameter);
		}
		self.nodes[node].inputs.push((input, feed));
	}

	fn read_call(&mut self, call: &'a crate::syntax::Call) -> Result<Feed, ResolveError> {
		let name = call.name.to_string();
		if let Some(feed) = self.read_value_helper(call)? {
			return Ok(feed);
		}

		let target = self.target(&call.name)?;
		self.used.insert(name);

		let mut inputs = Vec::new();
		for argument in &call.arguments {
			let parameter = match (&argument.parameter, &argument.value) {
				(Some(parameter), _) => parameter,
				(None, Expression::Name(shorthand)) => shorthand,
				(None, value) => return Err(Error::new(value.span(), "Name each argument, like `weight = 6`, or write a bare name for the shorthand").into()),
			};

			let Some(index) = target.parameters().iter().position(|field| parameter == field.identifier) else {
				return Err(Error::new(parameter.span(), format!("`{}` has no parameter named `{parameter}`", call.name)).into());
			};
			if inputs.iter().any(|(existing, _)| *existing == index) {
				return Err(Error::new(parameter.span(), format!("`{parameter}` is already set in this call")).into());
			}

			let mut feed = self.read(&argument.value)?;
			for attribute in &argument.attributes {
				if attribute.name != "exposed" {
					return Err(Error::new(attribute.name.span(), format!("Unknown argument attribute `#[{}]`", attribute.name)).into());
				}
				attribute.flag()?;
				let Feed::Value { exposed, .. } = &mut feed else {
					return Err(Error::new(attribute.name.span(), "Only a value can be exposed").into());
				};
				*exposed = Some(true);
			}

			inputs.push((index, feed));
		}

		self.nodes.push(Node {
			target,
			name: call.name.clone(),
			inputs: Vec::new(),
			states: call.states.iter().map(|state| state.kind.clone()).collect(),
		});
		let node = self.nodes.len() - 1;
		for (index, feed) in inputs {
			self.connect(node, index, feed);
		}

		Ok(Feed::Node { node, output: None })
	}

	/// Reads a call to `rgb`, `rgba`, `scope`, or `reflect`, which build values and input sources rather than nodes.
	fn read_value_helper(&self, call: &crate::syntax::Call) -> Result<Option<Feed>, ResolveError> {
		let name = call.name.to_string();
		if !matches!(name.as_str(), "rgb" | "rgba" | "scope" | "reflect") {
			return Ok(None);
		}

		let [argument] = call.arguments.as_slice() else {
			return Err(Error::new(call.name.span(), format!("`{name}(...)` takes one argument")).into());
		};
		if let Some(state) = call.states.first() {
			return Err(Error::new(state.span, format!("`{name}(...)` is a value, so it has no node state")).into());
		}
		if argument.parameter.is_some() || !argument.attributes.is_empty() {
			return Err(Error::new(call.name.span(), format!("`{name}(...)` takes a plain argument")).into());
		}

		let value = &argument.value;
		let feed = match (name.as_str(), value) {
			("rgb", Expression::Value(crate::syntax::Value { kind: ValueKind::Integer(hex), .. })) if (0..=0xFF_FFFF).contains(hex) => Feed::Value {
				value: GraphValue::rgb(*hex as u32),
				exposed: None,
			},
			("rgb", _) => return Err(Error::new(value.span(), "`rgb(...)` takes six hex digits, like `rgb(0xE85D75)`. Use `rgba(...)` to give an alpha too").into()),
			("rgba", Expression::Value(crate::syntax::Value { kind: ValueKind::Integer(hex), .. })) if (0..=0xFFFF_FFFF).contains(hex) => Feed::Value {
				value: GraphValue::rgba(*hex as u32),
				exposed: None,
			},
			("rgba", _) => return Err(Error::new(value.span(), "`rgba(...)` takes eight hex digits, like `rgba(0xE85D75FF)`").into()),
			("scope", Expression::Value(crate::syntax::Value { kind: ValueKind::String(key), .. })) => Feed::Scope(key.clone()),
			("scope", _) => return Err(Error::new(value.span(), "`scope(...)` takes the scope's key as a string").into()),
			(_, Expression::Name(reflected)) if reflected == "NodePath" => Feed::NodePath,
			(_, Expression::Name(reflected)) if reflected == "SourceId" => Feed::SourceId,
			_ => return Err(Error::new(value.span(), "Reflect `NodePath` or `SourceId`").into()),
		};
		Ok(Some(feed))
	}

	/// The node or graph a called name refers to, through the `use` section.
	fn target(&self, name: &Ident) -> Result<Target<'a>, ResolveError> {
		let Some(entry) = self.uses.get(&name.to_string()) else {
			return Err(Error::new(name.span(), format!("`{name}` isn't used. Add it to the `use` section, like `use path::{name}@1;`")).into());
		};
		let module_path = entry.module_path();

		let proto_identifier = ProtoNodeIdentifier::with_owned_string(format!("{module_path}::{}Node", entry.name.to_string().to_case(Case::Pascal)));
		if let Some((identifier, metadata)) = self.context.proto_nodes.get_key_value(&proto_identifier) {
			check_version(entry, metadata.version)?;
			return Ok(Target::ProtoNode(identifier, metadata));
		}

		let graph_path = format!("{module_path}::{}", entry.name);
		if graph_path == self.graph_path {
			return Err(Error::new(name.span(), "A graph can't contain itself").into());
		}
		if let Some(graph) = self.context.graphs.iter().find(|graph| graph.path == graph_path) {
			check_version(entry, graph.version)?;
			return Ok(Target::Graph(graph));
		}

		Err(ResolveError::Unresolved(Error::new(entry.name.span(), format!("No node or graph is named `{graph_path}`"))))
	}

	fn build(self, graph: &GraphItem, module_path: &str, export_feeds: Vec<Feed>) -> Result<GraphMetadata, ResolveError> {
		let attributes = GraphAttributes::read(&graph.attributes)?;

		let imports = graph
			.imports
			.iter()
			.zip(&self.import_consumers)
			.enumerate()
			.map(|(index, (import, consumers))| import_metadata(index, import, consumers))
			.collect::<syn::Result<Vec<_>>>()?;
		let import_types: Vec<Type> = imports.iter().map(import_wire_type).collect();

		let source = |feed: &Feed| match feed {
			Feed::Node { node, output } => GraphInputSource::Node {
				node: *node,
				output: output.unwrap_or(0),
			},
			Feed::Import(index) => GraphInputSource::Import {
				index: *index,
				ty: import_types[*index].clone(),
			},
			Feed::Value { value, exposed } => GraphInputSource::Value {
				value: value.clone(),
				exposed: *exposed,
			},
			Feed::Scope(key) => GraphInputSource::Scope(leak(key.clone())),
			Feed::NodePath => GraphInputSource::NodePath,
			Feed::SourceId => GraphInputSource::SourceId,
		};

		let layout_nodes: Vec<LayoutNode> = self
			.nodes
			.iter()
			.map(|node| {
				let upstream = |input: &(usize, Feed)| match input.1 {
					Feed::Node { node, .. } => Some(node),
					_ => None,
				};
				LayoutNode {
					primary: node.inputs.iter().filter(|input| input.0 == 0).find_map(upstream),
					secondaries: node.inputs.iter().filter(|input| input.0 != 0).filter_map(upstream).collect(),
					at: node.states.iter().find_map(|state| match state {
						StateKind::At(x, y) => Some((*x, *y)),
						_ => None,
					}),
					offset: node
						.states
						.iter()
						.find_map(|state| match state {
							StateKind::Offset(x, y) => Some((*x, *y)),
							_ => None,
						})
						.unwrap_or_default(),
				}
			})
			.collect();
		let roots: Vec<usize> = export_feeds
			.iter()
			.filter_map(|feed| match feed {
				Feed::Node { node, .. } => Some(*node),
				_ => None,
			})
			.collect();
		let positions = layout(&layout_nodes, &roots);

		let nodes = self
			.nodes
			.iter()
			.zip(positions)
			.map(|(node, position)| GraphNodeMetadata {
				implementation: node.target.implementation(),
				inputs: node.inputs.iter().map(|(index, feed)| (*index, source(feed))).collect(),
				position,
				layer: node.states.contains(&StateKind::Layer),
				display_name: node.states.iter().find_map(|state| match state {
					StateKind::Named(name) => Some(leak(name.clone())),
					_ => None,
				}),
				hidden: node.states.contains(&StateKind::Hidden),
				locked: node.states.contains(&StateKind::Locked),
				pinned: node.states.contains(&StateKind::Pinned),
			})
			.collect();

		let exports = graph
			.exports
			.iter()
			.zip(&export_feeds)
			.map(|(export, feed)| {
				let mut name = None;
				for attribute in &export.attributes {
					match attribute.name.to_string().as_str() {
						"doc" => {}
						"name" => set_once(&mut name, attribute, attribute.string()?)?,
						other => return Err(Error::new(attribute.name.span(), format!("Unknown export attribute `#[{other}]`"))),
					}
				}

				Ok(GraphExportMetadata {
					name: leak(name.unwrap_or_else(|| derived_display_name(&export.name))),
					identifier: leak(export.name.unraw().to_string()),
					description: leak(doc_comment(&export.attributes)),
					source: source(feed),
				})
			})
			.collect::<syn::Result<Vec<_>>>()?;

		let identifier = attributes.display_name.unwrap_or_else(|| graph.name.unraw().to_string().to_case(Case::Pascal).to_case(Case::Title));

		Ok(GraphMetadata {
			identifier: leak(identifier),
			path: leak(format!("{module_path}::{}", graph.name)),
			category: leak(attributes.category),
			icon: attributes.icon.map(leak),
			description: leak(doc_comment(&graph.attributes)),
			version: graph.version,
			layer: attributes.layer,
			imports,
			exports,
			nodes,
		})
	}
}

fn check_version(entry: &Use, version: u32) -> syn::Result<()> {
	if entry.version == version {
		return Ok(());
	}
	Err(Error::new(entry.name.span(), format!("`{}` is at version {version}, not {}", entry.name, entry.version)))
}

/// Strings in the registry's metadata live for the whole program, which holds for graphs resolved once at startup.
fn leak(string: String) -> &'static str {
	Box::leak(string.into_boxed_str())
}

/// The display name an identifier derives, in Title Case.
fn derived_display_name(ident: &Ident) -> String {
	ident.unraw().to_string().to_case(Case::Title).trim().to_string()
}

fn set_once<T>(slot: &mut Option<T>, attribute: &Attribute, value: T) -> syn::Result<()> {
	if slot.is_some() {
		return Err(Error::new(attribute.name.span(), format!("Multiple `{}` attributes are not allowed", attribute.name)));
	}
	*slot = Some(value);
	Ok(())
}

struct GraphAttributes {
	category: String,
	icon: Option<String>,
	display_name: Option<String>,
	layer: bool,
}

impl GraphAttributes {
	fn read(attributes: &[Attribute]) -> syn::Result<Self> {
		let (mut category, mut icon, mut display_name, mut layer) = (None, None, None, None);

		for attribute in attributes {
			match attribute.name.to_string().as_str() {
				"doc" => {}
				"category" => set_once(&mut category, attribute, attribute.string()?)?,
				"icon" => set_once(&mut icon, attribute, attribute.string()?)?,
				"name" => set_once(&mut display_name, attribute, attribute.string()?)?,
				"layer" => {
					attribute.flag()?;
					set_once(&mut layer, attribute, true)?;
				}
				other => {
					return Err(Error::new(
						attribute.name.span(),
						format!("Unknown graph attribute `#[{other}]`. Expected `category(\"…\")`, `icon(\"…\")`, `name(\"…\")`, or `layer`"),
					));
				}
			}
		}

		let Some(category) = category else {
			return Err(Error::new(Span::call_site(), "A graph needs a category, like `#[category(\"Vector: Deform\")]`"));
		};

		Ok(Self {
			category,
			icon,
			display_name,
			layer: layer.unwrap_or_default(),
		})
	}
}

/// A parameter description with nothing set, which an import starts from when it feeds no input.
pub(crate) fn blank_field() -> FieldMetadata {
	FieldMetadata {
		name: "",
		identifier: "",
		description: "",
		internal: false,
		exposed: false,
		widget_override: RegistryWidgetOverride::None,
		value_source: RegistryValueSource::None,
		default_colors: None,
		default_type: None,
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
		constant: false,
		labels: None,
		integer: false,
		blank_assist: true,
	}
}

/// An import's parameter description, inherited from an inner input it feeds and overridden by its own attributes.
/// That input is the one whose parameter has the import's name, or else the first one fed.
fn import_metadata(index: usize, import: &Import, consumers: &[FieldMetadata]) -> syn::Result<FieldMetadata> {
	let Some(name) = &import.name else {
		if let Some(attribute) = import.attributes.first() {
			return Err(Error::new(attribute.name.span(), "An unused primary import takes no attributes"));
		}
		return Ok(FieldMetadata {
			default_type: Some(concrete!(())),
			..blank_field()
		});
	};

	let identifier = name.unraw().to_string();
	let inherited = consumers.iter().find(|consumer| consumer.identifier == identifier).or(consumers.first());
	let mut field = FieldMetadata {
		identifier: leak(identifier.clone()),
		exposed: false,
		internal: index > 0 && identifier.starts_with('_'),
		constant: false,
		..inherited.cloned().unwrap_or_else(blank_field)
	};

	let mut display_name = None;
	let mut seen = HashSet::new();
	for attribute in &import.attributes {
		let attribute_name = attribute.name.to_string();
		if attribute_name != "doc" && !seen.insert(attribute_name.clone()) {
			return Err(Error::new(attribute.name.span(), format!("Multiple `{attribute_name}` attributes are not allowed")));
		}
		apply_import_attribute(&mut field, &mut display_name, attribute)?;
	}

	field.name = leak(display_name.unwrap_or_else(|| derived_display_name(name)));
	let description = doc_comment(&import.attributes);
	if !description.is_empty() {
		field.description = leak(description);
	}

	Ok(field)
}

fn apply_import_attribute(field: &mut FieldMetadata, display_name: &mut Option<String>, attribute: &Attribute) -> syn::Result<()> {
	let arguments = || attribute.list();

	match attribute.name.to_string().as_str() {
		"doc" => {}
		"name" => *display_name = Some(attribute.string()?),
		"expose" => {
			attribute.flag()?;
			field.exposed = true;
		}
		"default" => {
			let tokens = arguments()?;
			field.default_type = default_type(&tokens, field.default_type.take());
			field.value_source = RegistryValueSource::Default(leak(tokens.to_string()));
			field.default_colors = None;
		}
		"widget" => {
			field.widget_override = (|input: ParseStream| {
				let kind: Ident = input.parse()?;
				let text = || -> syn::Result<&'static str> {
					input.parse::<Token![=]>()?;
					Ok(leak(input.parse::<LitStr>()?.value()))
				};
				match kind.to_string().as_str() {
					"Hidden" => Ok(RegistryWidgetOverride::Hidden),
					"String" => Ok(RegistryWidgetOverride::String(text()?)),
					"Custom" => Ok(RegistryWidgetOverride::Custom(text()?)),
					_ => Err(Error::new(kind.span(), "A widget is `Hidden`, `String = \"…\"`, or `Custom = \"…\"`")),
				}
			})
			.parse2(arguments()?)?;
		}
		"unit" => field.unit = Some(leak(attribute.string()?)),
		"hard" => (field.number_hard_min, field.number_hard_max) = parse_bounds.parse2(arguments()?)?,
		"soft" => (field.number_soft_min, field.number_soft_max) = parse_bounds.parse2(arguments()?)?,
		"range" => {
			attribute.flag()?;
			field.number_mode_range = true;
		}
		"step" => field.number_step = Some(parse_number.parse2(arguments()?)?),
		"display_decimal_places" => field.number_display_decimal_places = Some(syn::parse2::<LitInt>(arguments()?)?.base10_parse()?),
		"multiline" => {
			attribute.flag()?;
			field.multiline = true;
		}
		"progression" => {
			attribute.flag()?;
			field.progression = true;
		}
		"integer" => {
			attribute.flag()?;
			field.integer = true;
		}
		"labels" => {
			field.labels = Some(
				(|input: ParseStream| {
					let x: LitStr = input.parse()?;
					input.parse::<Token![,]>()?;
					let y: LitStr = input.parse()?;
					Ok((leak(x.value()), leak(y.value())))
				})
				.parse2(arguments()?)?,
			);
		}
		"blank_assist" => field.blank_assist = syn::parse2::<LitBool>(arguments()?)?.value,
		other => return Err(Error::new(attribute.name.span(), format!("Unknown import attribute `#[{other}]`"))),
	}

	Ok(())
}

/// The type a `#[default(...)]` is parsed as: a literal's own type, or else the bare element of the inherited type.
fn default_type(tokens: &proc_macro2::TokenStream, inherited: Option<Type>) -> Option<Type> {
	if let Ok(literal) = syn::parse2::<crate::syntax::Value>(tokens.clone()) {
		return Some(match literal.kind {
			ValueKind::Integer(_) => concrete!(i64),
			ValueKind::Number(_) => concrete!(f64),
			ValueKind::Bool(_) => concrete!(bool),
			ValueKind::String(_) => concrete!(String),
			ValueKind::Vec2(..) => concrete!(glam::DVec2),
		});
	}

	match inherited {
		Some(Type::Item(element)) => Some(*element),
		other => other,
	}
}

/// The type an import's wire records, ranked as an `Item` when its default is a bare element.
fn import_wire_type(field: &FieldMetadata) -> Type {
	match &field.default_type {
		Some(ty @ (Type::Item(_) | Type::List(_) | Type::Fn(..) | Type::Generic(_))) => ty.clone(),
		Some(unit) if *unit == concrete!(()) => unit.clone(),
		Some(element) => Type::Item(Box::new(element.clone())),
		None => generic!(T),
	}
}

fn parse_number(input: ParseStream) -> syn::Result<f64> {
	let negative = input.peek(Token![-]);
	if negative {
		input.parse::<Token![-]>()?;
	}
	let magnitude: f64 = match input.parse::<syn::Lit>()? {
		syn::Lit::Int(integer) => integer.base10_parse()?,
		syn::Lit::Float(float) => float.base10_parse()?,
		other => return Err(Error::new(other.span(), "Expected a number")),
	};
	Ok(if negative { -magnitude } else { magnitude })
}

/// Reads `a..b`, where either end may be left out.
fn parse_bounds(input: ParseStream) -> syn::Result<(Option<f64>, Option<f64>)> {
	let start = if input.peek(Token![..]) { None } else { Some(parse_number(input)?) };
	input.parse::<Token![..]>()?;
	let end = if input.is_empty() { None } else { Some(parse_number(input)?) };
	Ok((start, end))
}
