use clap::Parser;
use std::env::current_dir;
use std::path::PathBuf;
use std::process::ExitCode;

mod capture_logs;
mod git_utilities;
mod images;
mod run_graphite;
mod run_resvg;
mod walk_svgs;

#[macro_use]
extern crate log;

/// Program to generate a report on SVG import compatibility
#[derive(Parser, Debug)]
struct Args {
	/// Where to produce the output html
	#[arg(default_value = "target/svg-import-tests/report.html")]
	output: String,
	/// Directory to store cached data (e.g. downloaded test suites)
	#[arg(long, default_value = "target/svg-import-tests/cache")]
	cache_dir: String,
	/// Filter for tests to execute
	#[arg(long)]
	filter: Option<String>,
	/// Render with vello (rather than SVG export to resvg)
	#[arg(long)]
	vello: bool,
}

#[derive(Debug, thiserror::Error)]
enum ExecutionError {
	#[error("IO error whilst {0}: {1}")]
	Io(&'static str, std::io::Error),
	#[error("git error cloning {0}: {1}")]
	Clone(&'static str, git_utilities::CheckoutError),
	#[error("could not render template: {0}")]
	Template(minijinja::Error),
}

/// Output of a run which is used to populate `template.html`
#[derive(serde::Serialize, Debug, Default)]
struct RunResult {
	name: String,
	content: String,
	content_base64: String,
	graphite: Option<Result<String, String>>,
	graphite_logs: String,
	resvg: Option<Result<String, String>>,
	resvg_logs: String,
	difference: Option<images::ImageDifference>,
	pass: bool,
}

/// Execute Graphite and resvg imports
async fn run_file(walk_svgs::LoadedSvg { relative_path: name, content }: walk_svgs::LoadedSvg, vello: bool) -> RunResult {
	info!("Running {name}");
	let mut result = RunResult { name, content, ..Default::default() };
	result.content_base64 = base64::Engine::encode(&base64::prelude::BASE64_STANDARD, result.content.as_bytes());
	let graphite_logs = capture_logs::start_capture();
	let graphite = run_graphite::run(&result.content, !vello).await;
	result.graphite_logs = graphite_logs.end().unwrap_or_default().join("\n");
	result.graphite = Some(graphite.as_ref().map(images::Pixmap::base64_png).map_err(ToString::to_string));
	let resvg_logs = capture_logs::start_capture();
	let resvg = run_resvg::run(&result.content);
	result.resvg_logs = resvg_logs.end().unwrap_or_default().join("\n");
	result.resvg = Some(resvg.as_ref().map(images::Pixmap::base64_png).map_err(ToString::to_string));

	if let (Ok(graphite), Ok(resvg)) = (&graphite, &resvg) {
		let difference = images::ImageDifference::new(graphite, resvg);
		result.pass = difference.root_mean_square < images::MAX_ROOT_MEAN_SQUARED_ERROR;
		result.difference = Some(difference);
	}
	result
}

async fn run_all(files: impl IntoIterator<Item = walk_svgs::LoadedSvg>, vello: bool) -> Vec<RunResult> {
	use futures::stream::StreamExt;
	futures::stream::iter(files.into_iter().map(|file| run_file(file, vello))).buffered(10).collect().await
}

/// Use minijinja to render the `template.html` using the results given.
fn render_template(output: PathBuf, results: Vec<RunResult>) -> Result<(), ExecutionError> {
	let mut env = minijinja::Environment::new();
	env.add_template("template.html", include_str!("template.html")).map_err(ExecutionError::Template)?;
	let tmpl = env.get_template("template.html").map_err(ExecutionError::Template)?;
	let mut f = std::fs::File::create(&output).map_err(|error| ExecutionError::Io("create output file", error))?;

	tmpl.render_captured_to(
		minijinja::context! {
			all_count => results.len(),
			passed_count => results.iter().filter(|result|result.pass).count(),
			failed_count => results.iter().filter(|result|!result.pass).count(),
			results => minijinja::value::Serde(results),
		},
		&mut f,
	)
	.map_err(ExecutionError::Template)?;
	info!("Rendered to {output:?}");
	Ok(())
}

async fn run(args: Args) -> Result<(), ExecutionError> {
	// Set up directory structure
	let current_dir = current_dir().map_err(|error| ExecutionError::Io("get current directory", error))?;
	let output = current_dir.join(args.output);
	let cache = current_dir.join(args.cache_dir);
	std::fs::create_dir_all(&cache).map_err(|error| ExecutionError::Io("create cache dir", error))?;
	if let Some(parent) = output.parent() {
		std::fs::create_dir_all(parent).map_err(|error| ExecutionError::Io("create output dir", error))?;
	}

	// Checkout the git repositories
	let directories = [
		git_utilities::checkout(&cache, "https://github.com/linebender/resvg-test-suite.git", "resvg-test-suite", &["/tests"]).map_err(|error| ExecutionError::Clone("resvg", error))?,
		git_utilities::checkout(&cache, "https://github.com/web-platform-tests/wpt.git", "wpt", &["/svg"]).map_err(|error| ExecutionError::Clone("wpt", error))?,
		git_utilities::checkout(&cache, "https://gitlab.com/inkscape/inkscape.git", "inkscape", &["/testfiles/rendering_tests"]).map_err(|error| ExecutionError::Clone("inkscape", error))?,
	];

	// Run all readable UTF8 files in the directory (skip non-utf8 since that will never be supported by usvg)
	let files = directories.iter().flat_map(walk_svgs::WalkSvgsIter::new).flatten().flatten();
	let filtered = files.filter(|file| args.filter.as_ref().is_none_or(|filter| file.relative_path.contains(filter)));
	render_template(output, run_all(filtered, args.vello).await)?;
	Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
	let args = Args::parse();
	let _ = capture_logs::setup_logger();

	match run(args).await {
		Ok(()) => ExitCode::SUCCESS,
		Err(error) => {
			eprintln!("Error: {error}");
			ExitCode::FAILURE
		}
	}
}
