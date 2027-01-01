fn main() {
	println!("cargo:rerun-if-changed=src");

	let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
	if std::env::var("CARGO_FEATURE_DESKTOP").is_ok() {
		let _ = std::fs::remove_file(manifest_dir.join("desktop.hash"));
	} else {
		let _ = std::fs::remove_file(manifest_dir.join("web.hash"));
	}
}
