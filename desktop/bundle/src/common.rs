#![cfg_attr(target_os = "linux", allow(unused))] // TODO: Remove this when bundling for linux is implemented

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub(crate) const APP_NAME: &str = "Graphite";
pub(crate) const APP_BIN: &str = "graphite";

pub(crate) fn workspace_path() -> PathBuf {
	PathBuf::from(env!("CARGO_WORKSPACE_DIR"))
}

fn profile_name() -> &'static str {
	let mut profile = env!("CARGO_PROFILE");
	if profile == "debug" {
		profile = "dev";
	}
	profile
}

pub(crate) fn profile_path() -> PathBuf {
	workspace_path().join(format!("target/{}", env!("CARGO_PROFILE")))
}

pub(crate) fn build_bin(package: &str) -> Result<PathBuf, Box<dyn Error>> {
	let args = ["build", "--package", package, "--profile", profile_name()];
	run_command("cargo", &args)?;
	let mut bin_path = profile_path().join(APP_BIN);
	if cfg!(target_os = "windows") {
		bin_path.set_extension("exe");
	}
	Ok(bin_path)
}

pub(crate) fn run_command(program: &str, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
	let status = Command::new(program).args(args).stdout(Stdio::inherit()).stderr(Stdio::inherit()).status()?;
	if !status.success() {
		return Err(format!("Command '{}' with args {:?} failed with status: {}", program, args, status).into());
	}
	Ok(())
}

pub(crate) fn clean_dir(dir: &Path) {
	if dir.exists() {
		fs::remove_dir_all(dir).unwrap();
	}
	fs::create_dir_all(dir).unwrap();
}
