mod compare;
mod corpus;
mod coverage;
mod ingest;
mod render;
mod upgrade;

use clap::{Parser, Subcommand};
use compare::Comparison;
use corpus::{Corpus, Entry};
use graphene_cli::GraphCompiler;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const CORPUS_VARIABLE: &str = "GRAPHITE_REGRESSION_CORPUS";

#[derive(Parser)]
#[clap(name = "regression", about = "Upgrade Graphite documents and check renders of the regression corpus against its references")]
struct App {
	/// The corpus directory, by default from the GRAPHITE_REGRESSION_CORPUS environment variable.
	#[clap(long, global = true)]
	corpus: Option<PathBuf>,

	#[clap(subcommand)]
	command: Command,
}

#[derive(Subcommand)]
enum Command {
	/// Rewrite .graphite files through the migrations of this build, as state-only documents.
	Upgrade {
		/// Documents, or directories whose .graphite files to upgrade.
		#[clap(required = true)]
		paths: Vec<PathBuf>,
	},
	/// Create the corpus layout in the corpus directory.
	Init,
	/// Move the documents in the corpus's ingest folder into the corpus and render their references.
	Ingest,
	/// Copy a document into the corpus and render its references.
	Add {
		document: PathBuf,
		/// Name in the corpus, by default the file name.
		#[clap(long)]
		name: Option<String>,
		/// Animation times in seconds to render, each to its own reference.
		#[clap(long, value_delimiter = ',', default_value = "0")]
		times: Vec<f64>,
		#[clap(long, default_value = "1")]
		scale: f64,
		/// Output size in pixels of a region at the document origin, as WIDTHxHEIGHT, instead of the artwork's bounds.
		#[clap(long, value_parser = parse_size)]
		size: Option<(u32, u32)>,
	},
	/// Render the references again, after an intended change in how documents look.
	Bless {
		/// Documents to render, by default all of them.
		names: Vec<String>,
	},
	/// Render the corpus and compare each image to its reference.
	Check {
		/// Documents to check, by default all of them.
		names: Vec<String>,
		/// Where to write the renders and diffs of mismatches.
		#[clap(long, default_value = "target/regression")]
		output: PathBuf,
		/// The compiler that turns each document into a runnable graph. References are always rendered with the default.
		#[clap(long, value_enum, default_value_t)]
		compiler: GraphCompiler,
	},
	/// Report how many of the registered nodes the corpus's documents use.
	Coverage {
		/// Also list the nodes no document uses.
		#[clap(long)]
		uncovered: bool,
		/// Also count the nodes in hidden categories, which the node catalog doesn't list.
		#[clap(long)]
		include_hidden: bool,
	},
}

#[tokio::main]
async fn main() -> ExitCode {
	let app = App::parse();
	init_logging();

	match run(app).await {
		Ok(true) => ExitCode::SUCCESS,
		Ok(false) => ExitCode::FAILURE,
		Err(error) => {
			eprintln!("Error: {error}");
			ExitCode::FAILURE
		}
	}
}

/// Whether every document passed.
async fn run(app: App) -> Result<bool, Box<dyn Error>> {
	let corpus_root = || {
		app.corpus
			.clone()
			.or_else(|| std::env::var_os(CORPUS_VARIABLE).map(PathBuf::from))
			.ok_or(format!("pass --corpus or set {CORPUS_VARIABLE}"))
	};

	match app.command {
		Command::Upgrade { paths } => {
			for path in upgrade::expand(&paths)? {
				let changed = upgrade::upgrade(&path).await.map_err(|error| format!("{}: {error}", path.display()))?;
				println!("{} {}", if changed { "Upgraded" } else { "Up to date" }, path.display());
			}
			Ok(true)
		}
		Command::Init => {
			let root = corpus_root()?;
			Corpus::init(&root)?;
			println!("Set up the corpus layout in {}", root.display());
			Ok(true)
		}
		Command::Ingest => ingest::ingest(&mut Corpus::open(&corpus_root()?)?).await,
		Command::Add { document, name, times, scale, size } => {
			let mut corpus = Corpus::open(&corpus_root()?)?;
			let name = match name {
				Some(name) => name,
				None => document.file_stem().and_then(|stem| stem.to_str()).ok_or("the document has no file name")?.to_string(),
			};

			add_document(&mut corpus, &document, Entry::new(name, times, scale, size)).await?;
			Ok(true)
		}
		Command::Bless { names } => {
			let corpus = Corpus::open(&corpus_root()?)?;
			for entry in corpus.select(&names)? {
				bless(&corpus, &entry).await?;
			}
			Ok(true)
		}
		Command::Check { names, output, compiler } => {
			let corpus = Corpus::open(&corpus_root()?)?;
			let mut passed = true;
			for entry in corpus.select(&names)? {
				passed &= check(&corpus, &entry, &output, compiler).await;
			}
			Ok(passed)
		}
		Command::Coverage { uncovered, include_hidden } => {
			coverage::coverage(&Corpus::open(&corpus_root()?)?, uncovered, include_hidden).await?;
			Ok(true)
		}
	}
}

/// Copy `document` into the corpus, render its references, and record it. A document that fails to render isn't left behind.
pub(crate) async fn add_document(corpus: &mut Corpus, document: &Path, entry: Entry) -> Result<(), Box<dyn Error>> {
	entry.validate()?;

	// Old documents are what the corpus is for, so adding never replaces one
	let destination = corpus.document(&entry.name);
	if destination.exists() || corpus.manifest.documents.iter().any(|existing| existing.name == entry.name) {
		return Err(format!("the corpus already has a document `{}`, so rename this one", entry.name).into());
	}

	create_parent(&destination)?;
	std::fs::copy(document, &destination)?;

	if let Err(error) = bless(corpus, &entry).await {
		let _ = std::fs::remove_file(&destination);
		return Err(error);
	}

	corpus.insert(entry);
	corpus.save()?;
	Ok(())
}

pub(crate) async fn bless(corpus: &Corpus, entry: &Entry) -> Result<(), Box<dyn Error>> {
	let images = render::render(&corpus.document(&entry.name), entry, GraphCompiler::default()).await?;
	for (time, image) in entry.times.iter().zip(images) {
		let reference = corpus.reference(&entry.name, *time);
		create_parent(&reference)?;
		image.save(&reference)?;
		println!("Rendered {}", reference.display());
	}
	Ok(())
}

/// Whether every time of `entry` matches its reference. Mismatches leave their render and diff in `output`.
async fn check(corpus: &Corpus, entry: &Entry, output: &Path, compiler: GraphCompiler) -> bool {
	let images = match render::render(&corpus.document(&entry.name), entry, compiler).await {
		Ok(images) => images,
		Err(error) => {
			println!("FAIL {}: rendering failed: {error}", entry.name);
			return false;
		}
	};

	let mut passed = true;
	for (time, actual) in entry.times.iter().zip(images) {
		let label = format!("{} at {time:.3}s", entry.name);
		let reference = match image::open(corpus.reference(&entry.name, *time)) {
			Ok(reference) => reference.into_rgba8(),
			Err(error) => {
				println!("FAIL {label}: no reference ({error}). Run `bless {}`", entry.name);
				passed = false;
				continue;
			}
		};

		let (reason, diff) = match compare::compare(&reference, &actual, entry.tolerance) {
			Comparison::Matches => {
				println!("ok   {label}");
				continue;
			}
			Comparison::SizeChanged { reference, actual } => (format!("the size changed from {reference:?} to {actual:?}"), None),
			Comparison::Differs { differing, total, diff } => (format!("{differing} of {total} pixels differ"), Some(diff)),
		};
		passed = false;

		let written = save_mismatch(output, &entry.name, *time, &actual, diff.as_ref());
		let location = written.map_or_else(|error| format!("writing the mismatch failed: {error}"), |directory| format!("see {}", directory.display()));
		println!("FAIL {label}: {reason}, {location}");
	}
	passed
}

fn save_mismatch(output: &Path, name: &str, time: f64, actual: &image::RgbaImage, diff: Option<&image::RgbaImage>) -> Result<PathBuf, Box<dyn Error>> {
	let directory = output.join(name);
	std::fs::create_dir_all(&directory)?;
	actual.save(directory.join(format!("{time:.3}s.actual.png")))?;
	if let Some(diff) = diff {
		diff.save(directory.join(format!("{time:.3}s.diff.png")))?;
	}
	Ok(directory)
}

fn parse_size(size: &str) -> Result<(u32, u32), String> {
	let (width, height) = size.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
	let dimension = |text: &str| text.parse::<u32>().map_err(|error| format!("{text}: {error}"));
	Ok((dimension(width)?, dimension(height)?))
}

fn create_parent(path: &Path) -> Result<(), Box<dyn Error>> {
	if let Some(parent) = path.parent() {
		std::fs::create_dir_all(parent)?;
	}
	Ok(())
}

/// Migration progress and errors, without the GPU stack's chatter.
fn init_logging() {
	let result = fern::Dispatch::new()
		.level(log::LevelFilter::Off)
		.level_for("document_format", log::LevelFilter::Info)
		.level_for("graphene_cli", log::LevelFilter::Warn)
		.format(|out, message, record| out.finish(format_args!("[{}] {message}", record.level())))
		.chain(std::io::stderr())
		.apply();
	if let Err(error) = result {
		eprintln!("Setting up logging failed: {error}");
	}
}
