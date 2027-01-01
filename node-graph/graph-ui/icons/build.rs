// TODO(Timon): Replace with generalized icon crate

use std::fmt::Write;
use std::path::PathBuf;

const FOLDERS: [(&str, Option<u32>, &str); 8] = [
	("ui-graphics", None, ""),
	("ui-icons/12x12-ui-general", Some(12), ""),
	("ui-icons/16x16-node-categories", Some(16), ""),
	("ui-icons/16x16-nodes", Some(16), ""),
	("ui-icons/16x16-ui-general", Some(16), ""),
	("ui-icons/16x16-ui-input-devices", Some(16), ""),
	("ui-icons/24x24-node-categories", Some(24), "24px"),
	("ui-icons/24x24-tools", Some(24), ""),
];

fn main() {
	let branding = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../../branding");

	let mut sources = Vec::new();
	println!("cargo:rerun-if-changed={}", branding.join("ui-icons").display());
	println!("cargo:rerun-if-changed={}", branding.join("ui-graphics").display());
	if branding.is_dir() {
		for (folder, size, suffix) in FOLDERS {
			for entry in std::fs::read_dir(branding.join(folder)).unwrap() {
				let path = entry.unwrap().path();
				if path.extension().is_some_and(|extension| extension == "svg") {
					sources.push((icon_name(&path.file_stem().unwrap().to_string_lossy()) + suffix, path, size));
				}
			}
		}
	} else {
		println!("cargo:warning=No branding folder, icons will be missing");
	}
	sources.sort();

	let mut table = String::from("static SOURCES: &[(&str, Icon)] = &[\n");
	for (name, path, size) in &sources {
		writeln!(table, "\t({name:?}, Icon {{ svg: include_str!({:?}), size: {size:?} }}),", path.display().to_string()).unwrap();
	}
	table.push_str("];\n");
	std::fs::write(PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icons.rs"), table).unwrap();
}

fn icon_name(file_stem: &str) -> String {
	let capitalized = |word: &str| word[..1].to_uppercase() + &word[1..];
	file_stem.split('-').filter(|word| !word.is_empty()).map(capitalized).collect()
}
