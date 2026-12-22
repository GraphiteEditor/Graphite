use std::process::Command;

/// Compiles in the commit that peers compare in their handshake.
fn main() {
	println!("cargo:rerun-if-env-changed=GRAPHITE_GIT_COMMIT_HASH");
	println!("cargo:rerun-if-env-changed=GRAPHITE_GIT_COMMIT_TIME");

	let hash = environment_or_git("GRAPHITE_GIT_COMMIT_HASH", &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
	let time = environment_or_git("GRAPHITE_GIT_COMMIT_TIME", &["log", "-1", "--format=%ct"]).unwrap_or_else(|| "0".to_string());
	println!("cargo:rustc-env=GRAPHITE_GIT_COMMIT_HASH={hash}");
	println!("cargo:rustc-env=GRAPHITE_GIT_COMMIT_TIME={time}");
}

fn environment_or_git(key: &str, git_args: &[&str]) -> Option<String> {
	let from_environment = std::env::var(key).ok();
	let value = from_environment.or_else(|| {
		let output = Command::new("git").args(git_args).output().ok()?;
		output.status.success().then(|| String::from_utf8(output.stdout).ok()).flatten()
	})?;
	Some(value.trim().to_string()).filter(|value| !value.is_empty())
}
