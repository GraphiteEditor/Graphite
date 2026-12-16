mod catalog;
#[cfg(test)]
mod guides;
mod node_interface;
mod utility;
mod website_data;

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
	let output_directory = std::env::args_os().nth(1).map(PathBuf::from).ok_or("Usage: node-docs <output-directory>")?;

	website_data::write_website_data(&catalog::read_categories(), &output_directory)?;

	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::path::Path;

	fn guides_directory() -> PathBuf {
		Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(guides::GUIDES_FOLDER)
	}

	#[test]
	fn every_node_has_a_guide() {
		let problems = guides::check_guides(&catalog::read_categories(), &guides_directory());
		assert!(problems.is_empty(), "The node catalog's guides don't match the node registry:\n- {}", problems.join("\n- "));
	}

	/// Writes the website's node catalog data to the folder named by `WEBSITE_GENERATED_DIRECTORY`, which lets CI reuse the build it made for the tests.
	#[test]
	fn write_website_generated_files() {
		let Some(output_directory) = std::env::var_os("WEBSITE_GENERATED_DIRECTORY").filter(|directory| !directory.is_empty()) else {
			return;
		};

		website_data::write_website_data(&catalog::read_categories(), Path::new(&output_directory)).unwrap();
	}
}
