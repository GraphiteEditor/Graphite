#![windows_subsystem = "windows"]

#[cfg(target_os = "windows")]
mod file_associations;

fn main() -> std::process::ExitCode {
	#[cfg(target_os = "windows")]
	file_associations::register();

	graphite_desktop::start()
}
