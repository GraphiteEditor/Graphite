use crate::utility::sanitize_path;
use convert_case::{Case, Casing};
use graph_craft::proto::NodeMetadata;
use graphene_std::core_types::ProtoNodeIdentifier;
use graphene_std::registry::{NODE_METADATA, category_sort_key, is_development_category, is_hidden_category};
use std::collections::HashMap;

/// A category of the node catalog and its nodes.
pub struct Category {
	/// The category's name, such as `Raster: Filter`.
	pub name: &'static str,
	/// The category's folder in the website's node catalog, such as `raster/filter`.
	pub folder: String,
	/// The category's nodes, ordered by display name.
	pub nodes: Vec<(ProtoNodeIdentifier, NodeMetadata)>,
}

/// Reads the node catalog's categories from the node registry in the catalog's order, leaving out the hidden nodes and the developer tools that production builds don't list.
pub fn read_categories() -> Vec<Category> {
	let mut nodes_by_category: HashMap<&'static str, Vec<(ProtoNodeIdentifier, NodeMetadata)>> = HashMap::new();
	for (identifier, metadata) in NODE_METADATA.lock().unwrap().iter() {
		if is_hidden_category(metadata.category) || is_development_category(metadata.category) {
			continue;
		}

		// A Passthrough is placed as a redirect dot on a wire, so the editor doesn't offer it as a node
		if *identifier == graphene_std::ops::passthrough::IDENTIFIER {
			continue;
		}

		nodes_by_category.entry(metadata.category).or_default().push((identifier.clone(), metadata.clone()));
	}

	let mut categories: Vec<Category> = nodes_by_category
		.into_iter()
		.map(|(name, mut nodes)| {
			nodes.sort_by_key(|(_, metadata)| metadata.display_name);
			let folder = category_folder(name);

			Category { name, folder, nodes }
		})
		.collect();
	categories.sort_by(|a, b| category_sort_key(a.name).cmp(&category_sort_key(b.name)));

	categories
}

/// The folder of a category in the website's node catalog, nested for each part of its name, such as `raster/filter` for `Raster: Filter`.
pub fn category_folder(category: &str) -> String {
	category.split(": ").map(|part| sanitize_path(&part.to_case(Case::Kebab))).collect::<Vec<_>>().join("/")
}
