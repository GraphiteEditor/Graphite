use std::process::ExitCode;

use cargo_run::cmd::prelude::*;
use cargo_run::*;

fn usage() {
	println!();
	println!("USAGE:");
	println!("  cargo run [<command>] [<target>] [<profile>] [hide-experimental] [-- [args]...]");
	println!();
	println!("COMMON USAGE:");
	println!("  cargo run            Run the web app");
	println!("  cargo run desktop    Run the desktop app");
	println!();
	println!("OPTIONS:");
	println!("<command>:");
	println!("  [run]        Run the selected target (default)");
	println!("  build        Build the selected target");
	println!("  explore      Open an assortment of tools for exploring the codebase");
	println!("  drive        Drive the web editor in an isolated browser (see `cargo run drive help`)");
	println!("  migration    Freeze the stored format or scaffold node migrations (see `cargo run migration help`)");
	println!("  regression   Upgrade documents and check renders of the regression corpus (see `cargo run regression help`)");
	println!("  help         Show this message");
	println!("<target>:");
	println!("  [web]        Web app (default)");
	println!("  desktop      Desktop app, same as desktop-egui");
	println!("  desktop-egui Desktop app with the egui frontend");
	println!("  desktop-cef  Desktop app with the CEF frontend");
	println!("  cli          Graphene CLI");
	println!("<profile>:");
	println!("  [debug]      Optimizations disabled (default for run)");
	println!("  [release]    Optimizations enabled (default for build)");
	println!("hide-experimental:");
	println!("  Hide experimental tools and nodes from the web or desktop app");
	println!();
	println!("MORE EXAMPLES:");
	println!("  cargo run build desktop");
	println!("  cargo run desktop release");
	println!("  cargo run desktop-cef");
	println!("  cargo run desktop hide-experimental");
	println!("  cargo run cli -- --help");
	println!()
}

fn main() -> ExitCode {
	prepend_path();

	let args: Vec<String> = std::env::args().collect();
	let args: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();

	let task = match Task::parse(&args) {
		Some(run) => run,
		None => {
			usage();
			return ExitCode::SUCCESS;
		}
	};

	if matches!(task.action, Action::Drive) {
		return drive(&task);
	}
	if matches!(task.action, Action::Migration) {
		return delegate("migration-snapshot", &task);
	}
	if matches!(task.action, Action::Regression) {
		return delegate("regression", &task);
	}

	if let Err(e) = run_task(&task) {
		eprintln!("Error: {e}");
		return ExitCode::FAILURE;
	}
	ExitCode::SUCCESS
}

fn explore_usage() {
	println!();
	println!("USAGE:");
	println!("  cargo run explore <tool>");
	println!();
	println!("OPTIONS:");
	println!("<tool>:");
	println!("  bisect    Binary search through recent commits to find which introduced a bug or feature");
	println!("  deps      View the crate dependency graph for the workspace");
	println!("  editor    View an interactive outline of the editor's message system architecture");
	println!();
}

// Exits with the driver's own status, since scripts read whether its commands succeeded from it
fn drive(task: &Task) -> ExitCode {
	// Serving builds the editor's Wasm first, as `cargo run` does
	let asking_for_help = task.args.iter().any(|argument| argument == "--help" || argument == "-h");
	if task.args.first().map(String::as_str) == Some("serve") && !asking_for_help {
		if let Err(e) = requirements::check(task) {
			eprintln!("Error: {e}");
			return ExitCode::FAILURE;
		}

		// Unlike `frontend::build_wasm`, this stops at a failed build rather than going on to serve the previous one
		if !sequence(frontend::build_wasm_steps(false, false, false)).wait() {
			eprintln!("Error: The Wasm build failed");
			return ExitCode::FAILURE;
		}
	}

	// Run from the caller's own folder, which relative paths in the arguments are written from
	let driver = cmd!("cargo", "run", "--quiet", "--package", "web-editor-driver", "--").args(&task.args).unchecked();
	match Expression::run(&driver) {
		Ok(output) => ExitCode::from(output.status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1)),
		Err(e) => {
			eprintln!("Error: {e}");
			ExitCode::FAILURE
		}
	}
}

// Exits with the tool's own status, so CI reads a failed check from it
fn delegate(package: &str, task: &Task) -> ExitCode {
	let tool = cmd!("cargo", "run", "--quiet", "--package", package, "--").args(&task.args).unchecked();
	match Expression::run(&tool) {
		Ok(output) => ExitCode::from(output.status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1)),
		Err(e) => {
			eprintln!("Error: {e}");
			ExitCode::FAILURE
		}
	}
}

fn run_task(task: &Task) -> Result<(), Error> {
	if let Action::Explore(tool) = &task.action {
		match tool.as_deref() {
			Some("bisect") => return utils::open_url("https://graphite.art/volunteer/guide/codebase-overview/debugging-tips/#build-bisect-tool"),
			Some("deps") => return utils::open_url("https://graphite.art/volunteer/guide/codebase-overview/#crate-dependency-graph"),
			Some("editor") => return utils::open_url("https://graphite.art/volunteer/guide/codebase-overview/editor-structure/#editor-outline"),
			None | Some("--help") => {
				explore_usage();
				return Ok(());
			}
			Some(other) => {
				eprintln!("Unknown explore tool: '{other}'");
				explore_usage();
				return Ok(());
			}
		}
	}

	requirements::check(task)?;

	match (&task.action, &task.target, &task.profile) {
		(Action::Run, Target::Web, Profile::Debug | Profile::Default) => frontend::watch(false, task.hide_experimental)?,
		(Action::Run, Target::Web, Profile::Release) => frontend::watch(true, task.hide_experimental)?,

		(Action::Build, Target::Web, Profile::Debug) => {
			frontend::build_wasm(false, false, task.hide_experimental)?;
			frontend::vite().args(["build", "--mode", "dev"]).run()?;
		}
		(Action::Build, Target::Web, Profile::Release | Profile::Default) => {
			frontend::build_wasm(true, false, task.hide_experimental)?;
			frontend::vite().args(["build"]).run()?;
		}

		(action, Target::DesktopCef, mut profile) => {
			if matches!(profile, Profile::Default) {
				profile = match action {
					Action::Run => &Profile::Debug,
					Action::Build => &Profile::Release,
					Action::Explore(_) | Action::Drive | Action::Migration | Action::Regression => unreachable!(),
				}
			}

			// Build the editor's Wasm module with the `native` feature, then bundle the frontend with Vite
			frontend::build_wasm(matches!(profile, Profile::Release), true, task.hide_experimental)?;
			frontend::vite().args(["build", "--mode", "native"]).run()?;

			cmd!("cargo", "run", "-p", "third-party-licenses", "--features", "desktop").run()?;

			let cargo_profile = match profile {
				Profile::Debug => "dev",
				Profile::Release => "release",
				Profile::Default => unreachable!(),
			};
			cmd!("cargo", "run", "--profile", cargo_profile, "-p", "graphite-desktop-bundle", "--features", "cef")
				.args_if(task.hide_experimental, ["--features", "hide_experimental"])
				.args_if(matches!(action, Action::Run), ["--", "open"].into_iter().chain(task.args.iter().map(String::as_str)))
				.run()?;
		}

		(action, Target::DesktopEgui, profile) => {
			cmd!("cargo", "run", "-p", "third-party-licenses", "--no-default-features", "--features", "desktop-egui").run()?;

			let run = matches!(action, Action::Run);
			let release = match profile {
				Profile::Debug => false,
				Profile::Release => true,
				Profile::Default => !run,
			};
			cmd!("cargo", "run", "--profile", if release { "release" } else { "dev" }, "-p", "graphite-desktop-bundle")
				.args_if(task.hide_experimental, ["--features", "hide_experimental"])
				.args_if(run, ["--", "open"].into_iter().chain(task.args.iter().map(String::as_str)))
				.run()?;
		}

		(Action::Run, Target::Cli, Profile::Debug | Profile::Default) => cmd!("cargo", "run", "-p", "graphene-cli", "--").args(&task.args).run()?,
		(Action::Run, Target::Cli, Profile::Release) => cmd!("cargo", "run", "-r", "-p", "graphene-cli", "--").args(&task.args).run()?,

		(Action::Build, Target::Cli, Profile::Debug) => cmd!("cargo", "build", "-p", "graphene-cli").run()?,
		(Action::Build, Target::Cli, Profile::Release | Profile::Default) => cmd!("cargo", "build", "-r", "-p", "graphene-cli").run()?,

		(Action::Explore(_) | Action::Drive | Action::Migration | Action::Regression, _, _) => unreachable!(),
	}
	Ok(())
}

fn prepend_path() {
	let mut paths = vec![bin_dir()];
	if let Some(path) = std::env::var_os("PATH") {
		paths.extend(std::env::split_paths(&path));
	}
	if let Ok(joined) = std::env::join_paths(paths) {
		// Safety: this runs before any other threads are spawned
		unsafe { std::env::set_var("PATH", joined) };
	}
}
