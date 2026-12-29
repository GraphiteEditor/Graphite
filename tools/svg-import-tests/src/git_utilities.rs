use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum GitError {
	#[error("Could not spawn git process")]
	SpawnProcess(#[source] std::io::Error),
	#[error("Could not read git output stream to UTF8")]
	OutputUTF8(#[source] std::string::FromUtf8Error),
	#[error("run git command `git {0}` exited with status {1}:\nStdout:\n{2}\nstderr:\n{3}")]
	Error(String, std::process::ExitStatus, String, String),
}

/// Run a git command and capture trimmed stdout.
fn git(args: &[&str], path: impl AsRef<Path>) -> Result<String, GitError> {
	let output = Command::new("git").current_dir(path).args(args).output().map_err(GitError::SpawnProcess)?;
	let stdout = String::from_utf8(output.stdout).map_err(GitError::OutputUTF8)?;
	let stderr = String::from_utf8(output.stderr).map_err(GitError::OutputUTF8)?;

	if !output.status.success() {
		return Err(GitError::Error(args.join(" "), output.status, stdout, stderr));
	}
	Ok(stdout.trim().to_string())
}

#[derive(Debug, thiserror::Error)]
pub enum CheckoutError {
	#[error("Could not open directory {0}")]
	Directory(PathBuf),
	#[error("Could not clone: {0}")]
	Clone(GitError),
	#[error("Could not sparse checkout: {0}")]
	SparseCheckout(GitError),
	#[error("Could not finish checkout: {0}")]
	Checkout(GitError),
}

/// Shallow check out a git repo (checking out only `subdirectory` if specified otherwise the entire repo)
pub fn checkout(parent: &PathBuf, url: &str, name: &str, subdirectory: &[&str]) -> Result<PathBuf, CheckoutError> {
	let output_directory = parent.join(name);
	let output_directory_str = output_directory.to_str().ok_or_else(|| CheckoutError::Directory(output_directory.clone()))?;
	if !output_directory.exists() {
		info!("Cloning into {output_directory_str}");
		git(&["clone", "--no-checkout", "--depth=1", "--filter=tree:0", url, output_directory_str], parent).map_err(CheckoutError::Clone)?;
	}
	if !subdirectory.is_empty() {
		git(&[&["sparse-checkout", "set", "--no-cone"], subdirectory].concat(), output_directory_str).map_err(CheckoutError::SparseCheckout)?;
	}
	git(&["checkout"], output_directory_str).map_err(CheckoutError::Checkout)?;

	Ok(output_directory)
}
