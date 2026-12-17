use graph_craft::concrete;
use graph_craft::document::value;
use graph_craft::proto::{NodeMetadata, RegistryValueSource};
use graphene_std::NodeCompileMetadata;
use graphene_std::core_types::registry::NODE_REGISTRY;
use graphene_std::core_types::{self, NodeIOTypes, ProtoNodeIdentifier, Type};
use std::collections::HashSet;

/// The types and parameters a node accepts and produces, as shown on its page in the website's node catalog.
pub struct NodeInterface {
	/// The primary input and output types of each of the node's implementations, such as `Raster → Raster`.
	pub possible_types: Vec<String>,
	/// A Markdown table of the context data the node reads and sets, or empty if it uses none.
	pub context: String,
	/// A Markdown table of the node's parameters, or empty if it has none.
	pub inputs: String,
	/// A Markdown table of the node's output.
	pub outputs: String,
}

pub fn node_interface(identifier: &ProtoNodeIdentifier, metadata: &NodeMetadata) -> NodeInterface {
	let node_registry = NODE_REGISTRY.lock().unwrap();
	let implementations = node_registry.get(identifier).map(Vec::as_slice).unwrap_or_default();

	// Each parameter's types across all implementations
	let mut valid_input_types = vec![Vec::new(); metadata.fields.len()];
	for (_, node_io) in implementations {
		for (i, ty) in node_io.inputs.iter().enumerate() {
			valid_input_types[i].push(ty.nested_type().clone());
		}
	}
	for types in valid_input_types.iter_mut() {
		*types = dedupe(std::mem::take(types));
	}

	let valid_primary_outputs = implementations.iter().map(|(_, node_io)| node_io.return_value.nested_type().clone()).collect::<Vec<_>>();

	NodeInterface {
		possible_types: possible_types(implementations.iter().map(|(_, node_io)| node_io)),
		context: context_table(metadata.context_features.as_slice().into()),
		inputs: inputs_table(&valid_input_types, metadata),
		outputs: outputs_table(&valid_primary_outputs),
	}
}

fn possible_types<'a>(implementations: impl Iterator<Item = &'a NodeIOTypes>) -> Vec<String> {
	let possible_types = implementations.map(|node_io| {
		let input = node_io
			.inputs
			.first()
			.map(|ty| ty.nested_type())
			.filter(|&ty| ty != &concrete!(()))
			.map(ToString::to_string)
			.unwrap_or_default();
		let output = node_io.return_value.nested_type().to_string();

		format!("{input} → {output}").trim_start().to_string()
	});

	dedupe(possible_types.collect())
}

fn context_table(context_dependencies: NodeCompileMetadata) -> String {
	let extract = context_dependencies.extract;
	let inject = context_dependencies.inject;
	if extract.is_empty() && inject.is_empty() {
		return String::new();
	}

	let mut table = "| | |\n|:-|:-|".to_string();
	if !extract.is_empty() {
		let names = extract.iter().map(|ty| format!("`{}`", ty.name())).collect::<Vec<_>>().join("<br />");
		table.push_str(&format!("\n| **Reads** | {names} |"));
	}
	if !inject.is_empty() {
		let names = inject.iter().map(|ty| format!("`{}`", ty.name())).collect::<Vec<_>>().join("<br />");
		table.push_str(&format!("\n| **Sets** | {names} |"));
	}

	table
}

fn inputs_table(valid_input_types: &[Vec<Type>], metadata: &NodeMetadata) -> String {
	let rows = metadata
		.fields
		.iter()
		.enumerate()
		.filter(|(_, field)| !field.internal)
		.map(|(index, field)| {
			// Parameter
			let parameter = field.name;

			// Possible types
			let possible_types_list = valid_input_types.get(index).cloned().unwrap_or_default();
			if index == 0 && possible_types_list.as_slice() == [concrete!(())] {
				return "| - | *No Primary Input* | - |".to_string();
			}
			let mut possible_types = possible_types_list.iter().map(|ty| format!("`{ty}`")).collect::<Vec<_>>();
			possible_types.sort();
			possible_types.dedup();
			let mut possible_types = possible_types.join("<br />");
			if possible_types.is_empty() {
				possible_types = "*Any Type*".to_string();
			}

			// Details: description
			let mut details = field
				.description
				.trim()
				.split('\n')
				.filter(|line| !line.is_empty())
				.map(|line| format!("<p>{}</p>", line.trim()))
				.collect::<Vec<_>>();

			// Details: primary input
			if index == 0 {
				details.push("<p>*Primary Input*</p>".to_string());
			}

			// Details: exposed by default
			if field.exposed {
				details.push("<p>*Exposed to the Graph by Default*</p>".to_string());
			}

			// Details: sourced from scope
			if let RegistryValueSource::Scope(scope_name) = &field.value_source {
				details.push(format!("<p>*Sourced From Scope: `{scope_name}`*</p>"));
			}

			// Details: default value
			let default_value = match &field.value_source {
				RegistryValueSource::Default(default_value) => Some(default_value.to_string().replace(" :: ", "::")),
				_ => field
					.default_type
					.as_ref()
					.or(match possible_types_list.as_slice() {
						[single] => Some(single),
						_ => None,
					})
					.and_then(|ty| value::TaggedValue::from_type(ty.nested_type()))
					.map(|ty| ty.to_debug_string()),
			};
			if index > 0
				&& !field.exposed
				&& let Some(default_value) = default_value
			{
				let default_value = default_value.trim_end_matches('.').trim_end_matches(".0"); // Display whole-number floats as integers

				let default_value = match field.default_colors {
					Some(colors) => color_swatch(colors),
					None => format!("`{default_value}{}`", field.unit.unwrap_or_default()),
				};

				details.push(format!("<p>*Default:*&nbsp;{default_value}</p>"));
			}

			// Construct the table row
			let details = details.join("");
			format!("| {parameter} | {details} | {possible_types} |")
		})
		.collect::<Vec<_>>();

	if rows.is_empty() {
		return String::new();
	}
	format!("| Parameter | Details | Possible Types |\n|:-|:-|:-|\n{}", rows.join("\n"))
}

/// A bordered swatch painted with one color, or with several as the stops of a left-to-right gradient.
fn color_swatch(colors: &[core_types::Color]) -> String {
	let hex: Vec<String> = colors.iter().map(|&color| format!("#{}", core_types::color::SRGBA8::from(color).to_rgba_hex())).collect();
	let background = match hex.as_slice() {
		[single] => single.clone(),
		multiple => format!("linear-gradient(to right, {})", multiple.join(", ")),
	};

	format!(r#"<span style="padding-right: 100px; border: 2px solid var(--color-fog); background: {background}"></span>"#)
}

fn outputs_table(valid_primary_outputs: &[Type]) -> String {
	let mut possible_types = dedupe(valid_primary_outputs.iter().map(|ty| format!("`{ty}`")).collect()).join("<br />");
	if possible_types.is_empty() {
		possible_types = "*Any Type*".to_string();
	}

	format!("| Product | Details | Possible Types |\n|:-|:-|:-|\n| Result | <p>The value produced by the node operation.</p><p>*Primary Output*</p> | {possible_types} |")
}

/// Removes repeated items, keeping the first of each in its place.
fn dedupe<T: Clone + Eq + std::hash::Hash>(items: Vec<T>) -> Vec<T> {
	let mut found = HashSet::new();
	items.into_iter().filter(|item| found.insert(item.clone())).collect()
}
