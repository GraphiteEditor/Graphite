use crate::catalog::Category;
use crate::node_interface::node_interface;
use crate::utility::node_description;
use serde_json::{Map, json};
use std::path::Path;

/// Writes the node catalog data that the website's templates read, keyed by each guide's path in the catalog such as `raster/filter/blur`.
/// Every book page's sidebar reads the outline's names and order, so the larger details are kept in a separate file.
pub fn write_website_data(categories: &[Category], output_directory: &Path) -> std::io::Result<()> {
	let mut category_outlines = Map::new();
	let mut node_outlines = Map::new();
	let mut node_details = Map::new();

	for (index, category) in categories.iter().enumerate() {
		let order = index + 1;
		let name_parts: Vec<&str> = category.name.split(": ").collect();
		let folder_parts: Vec<&str> = category.folder.split('/').collect();

		// The parent folders show the rest of the name, so a category is named by its last part, like `Filter`
		category_outlines.insert(category.folder.clone(), json!({ "name": name_parts.last(), "order": order }));

		// A folder that only groups subcategories, such as `data` for `Data: List`, takes its order from its first subcategory
		for depth in 1..folder_parts.len().min(name_parts.len()) {
			let group = json!({ "name": name_parts[depth - 1], "order": order });
			category_outlines.entry(folder_parts[..depth].join("/")).or_insert(group);
		}

		for (index, (identifier, metadata)) in category.nodes.iter().enumerate() {
			let key = format!("{}/{}", category.folder, metadata.function_name);
			let interface = node_interface(identifier, metadata);

			node_outlines.insert(key.clone(), json!({ "name": metadata.display_name, "order": index + 1 }));
			node_details.insert(
				key,
				json!({
					"description": node_description(metadata),
					"possible_types": interface.possible_types,
					"context": interface.context,
					"inputs": interface.inputs,
					"outputs": interface.outputs,
				}),
			);
		}
	}

	let outline = json!({ "categories": category_outlines, "nodes": node_outlines });

	std::fs::create_dir_all(output_directory)?;
	std::fs::write(output_directory.join("node-catalog-outline.json"), serde_json::to_string_pretty(&outline)?)?;
	std::fs::write(output_directory.join("node-catalog-details.json"), serde_json::to_string_pretty(&node_details)?)?;

	Ok(())
}
