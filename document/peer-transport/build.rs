use std::process::Command;

/// Compiles in the commit hash that peers compare in their handshake.
fn main() {
	println!("cargo:rerun-if-env-changed=GRAPHITE_GIT_COMMIT_HASH");

	let from_environment = std::env::var("GRAPHITE_GIT_COMMIT_HASH").ok().filter(|hash| !hash.trim().is_empty());
	let hash = from_environment.or_else(git_commit_hash).unwrap_or_else(|| "unknown".to_string());
	println!("cargo:rustc-env=GRAPHITE_GIT_COMMIT_HASH={}", hash.trim());
}

fn git_commit_hash() -> Option<String> {
	let output = Command::new("git").args(["rev-parse", "HEAD"]).output().ok()?;
	let hash = String::from_utf8(output.stdout).ok()?;
	(output.status.success() && !hash.trim().is_empty()).then_some(hash)
}
