use crate::common::*;
use std::fs;
use std::path::{Path, PathBuf};

pub fn main() -> Result<(), Box<dyn std::error::Error>> {
	let app_bin = build_bin("graphite-desktop-platform-linux")?;
	let app_bin = bundle(&profile_path(), &app_bin)?;

	// TODO: Consider adding more useful cli
	let args: Vec<String> = std::env::args().collect();
	if let Some(pos) = args.iter().position(|a| a == "open") {
		let extra_args: Vec<&str> = args[pos + 1..].iter().map(|s| s.as_str()).collect();
		run_command(&app_bin.to_string_lossy(), &extra_args).expect("failed to open app");
	} else {
		eprintln!("Binary built and placed at {}", app_bin.to_string_lossy());
		eprintln!("You can still start the app with the `open` subcommand. `cargo run -p graphite-desktop-bundle -- open`");
	}

	Ok(())
}

/// Puts the executable in a folder to unpack. It adds itself to the app menu when it first runs.
fn bundle(out_dir: &Path, app_bin: &Path) -> std::io::Result<PathBuf> {
	let app_dir = out_dir.join(APP_NAME);
	clean_dir(&app_dir);

	let bin_path = app_dir.join(APP_BIN);
	fs::copy(app_bin, &bin_path)?;
	Ok(bin_path)
}
