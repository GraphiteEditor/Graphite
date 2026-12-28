//! Rewrites the function names in a Wasm file, which crash reports' stack traces show, to be readable and short.

mod readable_name;
mod wasm;

use cargo_run::Error;
use std::process::ExitCode;

fn main() -> ExitCode {
	let Some(path) = std::env::args().nth(1) else {
		eprintln!("USAGE:\n  cargo run -p cargo-run-internal-wasm-names -- <WASM_FILE>");
		return ExitCode::FAILURE;
	};

	if let Err(error) = run(&path) {
		eprintln!("Error: {error}");
		return ExitCode::FAILURE;
	}
	ExitCode::SUCCESS
}

fn run(path: &str) -> Result<(), Error> {
	let original = std::fs::read(path).map_err(|e| Error::Io(e, format!("reading '{path}'")))?;
	let rewritten = wasm::rename_functions(&original, readable_name::readable_name)
		.ok_or_else(|| Error::Io(std::io::Error::other("the name section is missing or malformed"), format!("renaming the functions of '{path}'")))?;
	std::fs::write(path, &rewritten).map_err(|e| Error::Io(e, format!("writing '{path}'")))?;

	eprintln!("Shortened the function names of '{path}', from {} to {} bytes", original.len(), rewritten.len());
	Ok(())
}
