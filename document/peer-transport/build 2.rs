use std::process::Command;

/// Compiles in the commit that peers compare in their handshake.
fn main() {
	println!("cargo:rerun-if-env-changed=GRAPHITE_GIT_COMMIT_HASH");
	println!("cargo:rerun-if-env-changed=GRAPHITE_GIT_COMMIT_TIME");
	// A checkout moves these, which would otherwise leave the previous commit compiled in
	for reference in ["HEAD", "packed-refs"].into_iter().map(String::from).chain(git(&["rev-parse", "--symbolic-full-name", "HEAD"])) {
		if let Some(path) = git(&["rev-parse", "--git-path", &reference]).filter(|path| std::path::Path::new(path).exists()) {
			println!("cargo:rerun-if-changed={path}");
		}
	}

	let hash = environment_or_git("GRAPHITE_GIT_COMMIT_HASH", &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".to_string());
	let time = environment_or_git("GRAPHITE_GIT_COMMIT_TIME", &["log", "-1", "--format=%ct"]).unwrap_or_else(|| "0".to_string());
	println!("cargo:rustc-env=GRAPHITE_GIT_COMMIT_HASH={hash}");
	println!("cargo:rustc-env=GRAPHITE_GIT_COMMIT_TIME={time}");
}

fn environment_or_git(key: &str, git_args: &[&str]) -> Option<String> {
	let from_environment = std::env::var(key).ok().map(|value| value.trim().to_string()).filter(|value| !value.is_empty());
	from_environment.or_else(|| git(git_args))
}

fn git(args: &[&str]) -> Option<String> {
	let output = Command::new("git").args(args).output().ok()?;
	let value = String::from_utf8(output.stdout).ok()?.trim().to_string();
	(output.status.success() && !value.is_empty()).then_some(value)
}
