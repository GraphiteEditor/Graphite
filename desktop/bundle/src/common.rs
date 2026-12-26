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

#[cfg(feature = "cef")]
pub(crate) fn cef_path() -> PathBuf {
	PathBuf::from(env!("CEF_PATH"))
}

pub(crate) fn build_bin(package: &str, bin: Option<&str>, features: Option<&str>) -> Result<PathBuf, Box<dyn Error>> {
	let mut args = vec!["build", "--package", package, "--profile", profile_name()];
	if let Some(bin) = bin {
		args.push("--bin");
		args.push(bin);
	}
	if let Some(features) = features {
		args.push("--features");
		args.push(features);
	}
	if cfg!(not(feature = "cef")) {
		args.extend(["--no-default-features", "--features", "ui_egui"]);
	}
	if cfg!(feature = "hide_experimental") {
		args.extend(["--features", "hide_experimental"]);
	}
	run_command("cargo", &args)?;
	let profile_path = profile_path();
	let mut bin_path = if let Some(bin) = bin { profile_path.join(bin) } else { profile_path.join(APP_BIN) };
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

#[cfg(feature = "cef")]
pub(crate) fn copy_dir(src: &Path, dst: &Path) {
	fs::create_dir_all(dst).unwrap();
	for entry in fs::read_dir(src).unwrap() {
		let entry = entry.unwrap();
		let dst_path = dst.join(entry.file_name());
		if entry.file_type().unwrap().is_dir() {
			copy_dir(&entry.path(), &dst_path);
		} else {
			fs::copy(entry.path(), &dst_path).unwrap();
		}
	}
}
