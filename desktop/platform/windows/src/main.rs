#![windows_subsystem = "windows"]

#[cfg(target_os = "windows")]
mod file_associations;

fn main() -> std::process::ExitCode {
	graphite_desktop::start_registering(|| {
		#[cfg(target_os = "windows")]
		if graphite_desktop_update::is_installed() {
			file_associations::write();
		}
	})
}
