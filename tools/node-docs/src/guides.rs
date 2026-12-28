use crate::catalog::Category;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// The website's folder of node catalog pages, relative to the repository root.
pub const GUIDES_FOLDER: &str = "website/content/learn/node-catalog";

/// Guides allowed without a node in the registry, for the nodes the editor defines as networks rather than functions.
const EDITOR_DEFINED_NODES: &[&str] = &[
	"compositing/merge",
	"compositing/artboard",
	"vector/deform/blend",
	"vector/path/origins_to_polyline",
	"image/load_image",
	"text/regex/regex_find",
];

/// The folders that contain a folder, such as `vector` for `vector/deform`.
fn parent_folders(folder: &str) -> impl Iterator<Item = &str> {
	folder.match_indices('/').map(|(index, _)| &folder[..index])
}

/// Lists the ways the node catalog's guide pages don't match the nodes in the registry. Each node needs a guide named for its function and filed in its category's folder, and every guide and folder needs a node.
pub fn check_guides(categories: &[Category], guides_directory: &Path) -> Vec<String> {
	let mut problems = Vec::new();

	// The guides the registry's nodes call for, by category folder
	let mut expected: BTreeMap<&str, BTreeMap<&str, &str>> = BTreeMap::new();
	let mut functions: HashMap<&str, &str> = HashMap::new();
	let mut folders: HashMap<&str, &str> = HashMap::new();
	for category in categories {
		if let Some(other) = folders.insert(&category.folder, category.name) {
			problems.push(format!(
				"The categories \"{other}\" and \"{}\" would share the folder `{GUIDES_FOLDER}/{}`, so one needs a more distinct name",
				category.name, category.folder
			));
		}

		let guides = expected.entry(&category.folder).or_default();
		for (_, metadata) in &category.nodes {
			guides.insert(metadata.function_name, metadata.display_name);

			if let Some(other) = functions.insert(metadata.function_name, metadata.display_name) {
				problems.push(format!(
					"The nodes \"{other}\" and \"{}\" are both defined by a function named `{}`, but each needs a unique name for its guide",
					metadata.display_name, metadata.function_name
				));
			}
		}
	}

	// Folders that group subcategories, such as `vector` for `vector/deform`, which may also be categories themselves
	let group_folders: BTreeSet<&str> = expected.keys().flat_map(|folder| parent_folders(folder)).collect();

	// Each category and group folder needs an index page
	let required_front_matter = "`template = \"book.html\"` and a `description` of the category";
	for folder in expected.keys().chain(group_folders.iter()).collect::<BTreeSet<_>>() {
		let index_path = format!("{GUIDES_FOLDER}/{folder}/_index.md");
		let Ok(index) = std::fs::read_to_string(guides_directory.join(folder).join("_index.md")) else {
			problems.push(format!("`{index_path}` is missing, which needs {required_front_matter} in its `+++` front matter"));
			continue;
		};

		let front_matter: toml::Table = toml::from_str(index.split("+++").nth(1).unwrap_or_default()).unwrap_or_default();
		let value_of = |key: &str| front_matter.get(key).and_then(toml::Value::as_str);
		let has_description = value_of("description").is_some_and(|description| !description.trim().is_empty());
		let has_template = value_of("template") == Some("book.html");
		if !has_description || !has_template {
			problems.push(format!("`{index_path}` needs {required_front_matter} in its `+++` front matter"));
		}
	}

	// Each category folder needs a guide for each node
	for (folder, guides) in &expected {
		for (function_name, display_name) in guides {
			if !guides_directory.join(folder).join(format!("{function_name}.md")).is_file() {
				problems.push(format!(
					"The node \"{display_name}\" needs a guide at `{GUIDES_FOLDER}/{folder}/{function_name}.md`, which may be empty except for its `+++` front matter lines"
				));
			}
		}
	}

	// Every folder and guide present needs a category or node
	let editor_defined: BTreeSet<&str> = EDITOR_DEFINED_NODES.iter().copied().collect();
	let editor_defined_folders: BTreeSet<&str> = EDITOR_DEFINED_NODES
		.iter()
		.filter_map(|path| path.rsplit_once('/'))
		.flat_map(|(folder, _)| parent_folders(folder).chain([folder]))
		.collect();
	let mut folders_to_read = vec![String::new()];
	while let Some(folder) = folders_to_read.pop() {
		let Ok(entries) = std::fs::read_dir(guides_directory.join(&folder)) else {
			problems.push(format!("The `{GUIDES_FOLDER}/{folder}` folder couldn't be read"));
			continue;
		};

		for entry in entries.flatten() {
			let name = entry.file_name().to_string_lossy().to_string();
			let path = if folder.is_empty() { name.clone() } else { format!("{folder}/{name}") };

			if entry.path().is_dir() {
				let is_category = expected.contains_key(path.as_str()) || group_folders.contains(path.as_str()) || editor_defined_folders.contains(path.as_str());
				if is_category {
					folders_to_read.push(path);
				} else {
					problems.push(format!(
						"`{GUIDES_FOLDER}/{path}` isn't named for any node category (folders nest for each part of a category's name, like `raster/filter` for \"Raster: Filter\"), so rename it to match its category or remove it"
					));
				}
				continue;
			}

			if name == "_index.md" {
				continue;
			}
			if folder.is_empty() {
				problems.push(format!("`{GUIDES_FOLDER}/{name}` belongs in a category folder"));
				continue;
			}

			let Some(function_name) = name.strip_suffix(".md") else { continue };
			let has_node = expected.get(folder.as_str()).is_some_and(|guides| guides.contains_key(function_name));
			if !has_node && !editor_defined.contains(format!("{folder}/{function_name}").as_str()) {
				problems.push(format!(
					"`{GUIDES_FOLDER}/{path}` isn't named for any node in its folder's category, so rename it after its node's function, move it to its node's category folder, or remove it"
				));
			}
		}
	}

	// An editor-defined node that becomes a function no longer needs its exception
	for path in EDITOR_DEFINED_NODES {
		if let Some((folder, function_name)) = path.rsplit_once('/')
			&& expected.get(folder).is_some_and(|guides| guides.contains_key(function_name))
		{
			problems.push(format!("The node registry now lists `{path}`, so remove it from `EDITOR_DEFINED_NODES`"));
		}
	}

	problems
}
