#[derive(clap::Parser)]
#[clap(name = "graphite", version)]
pub struct Cli {
	#[arg(help = "Files to open on startup", value_parser = |path: &str| std::path::absolute(path))]
	pub files: Vec<std::path::PathBuf>,
	/// Lets the installer do this before the app is first opened.
	#[cfg(target_os = "windows")]
	#[arg(long, hide = true)]
	pub register_file_types: bool,
}
