// Done by the app rather than its installer, which updates don't run again, so that they can add file types too

use std::env;
use std::path::Path;

use windows::Win32::Storage::FileSystem::GetDriveTypeW;
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::core::HSTRING;
use windows_registry::{CLASSES_ROOT, CURRENT_USER};

const PROG_ID: &str = "Graphite.Document";
const EXECUTABLE_NAME: &str = "Graphite.exe";
const APP_FRIENDLY_NAME: &str = "Graphite";
const DOCUMENT_FRIENDLY_NAME: &str = "Graphite Document";
const MIME_TYPE: &str = "application/vnd.graphite.document";
/// Other programs have their own files with this extension.
const SHARED_EXTENSION: &str = ".gsd";
const DOCUMENT_EXTENSIONS: &[&str] = &[SHARED_EXTENSION, ".graphite"];
const DOCUMENT_ICON_ID: &str = env!("GRAPHITE_DOCUMENT_ICON_ID");
const IMAGE_EXTENSIONS: &[&str] = &[".svg", ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".tif", ".tiff", ".ico", ".tga", ".hdr", ".exr"];

pub fn write() {
	let executable = match env::current_exe() {
		Ok(executable) => executable,
		Err(e) => {
			eprintln!("Failed to find the executable to register file associations for: {e}");
			return;
		}
	};

	if let Err(e) = FileAssociationWriter::new(&executable)
		.document_type(PROG_ID, DOCUMENT_FRIENDLY_NAME)
		.application(EXECUTABLE_NAME, APP_FRIENDLY_NAME, &[DOCUMENT_EXTENSIONS, IMAGE_EXTENSIONS].concat())
		.extensions(DOCUMENT_EXTENSIONS, PROG_ID, MIME_TYPE)
		.write()
	{
		eprintln!("Failed to register file associations: {e}");
	}
}

struct FileAssociationWriter {
	open_command: String,
	icon_value: String,
	entries: Vec<RegistryEntry>,
}

struct RegistryEntry {
	path: String,
	name: String,
	value: String,
}

impl FileAssociationWriter {
	fn new(executable: &Path) -> Self {
		let exe_string = executable.to_string_lossy();
		Self {
			open_command: format!("\"{exe_string}\" \"%1\""),
			icon_value: format!("{exe_string},-{DOCUMENT_ICON_ID}"),
			entries: Vec::new(),
		}
	}

	fn document_type(mut self, prog_id: &str, friendly_name: &str) -> Self {
		let base = format!("Software\\Classes\\{prog_id}");
		self.push(&base, "", friendly_name);
		self.push(&format!("{base}\\DefaultIcon"), "", &self.icon_value.clone());
		self.push(&format!("{base}\\shell\\open\\command"), "", &self.open_command.clone());
		self
	}

	fn application(mut self, executable_name: &str, friendly_name: &str, supported_extensions: &[&str]) -> Self {
		let base = format!("Software\\Classes\\Applications\\{executable_name}");
		self.push(&base, "FriendlyAppName", friendly_name);
		self.push(&format!("{base}\\shell\\open\\command"), "", &self.open_command.clone());

		let supported_path = format!("{base}\\SupportedTypes");
		for extension in supported_extensions {
			self.push(&supported_path, extension, "");
		}
		self
	}

	fn extensions(mut self, extensions: &[&str], prog_id: &str, mime_type: &str) -> Self {
		for extension in extensions {
			let path = format!("Software\\Classes\\{extension}");
			self.push(&format!("{path}\\OpenWithProgids"), prog_id, "");

			if *extension == SHARED_EXTENSION && opens_in_another_program(extension) {
				continue;
			}
			self.push(&path, "", prog_id);
			self.push(&path, "Content Type", mime_type);
		}
		self
	}

	fn push(&mut self, path: &str, name: &str, value: &str) {
		self.entries.push(RegistryEntry {
			path: path.to_owned(),
			name: name.to_owned(),
			value: value.to_owned(),
		});
	}

	fn write(self) -> windows_registry::Result<()> {
		let mut changed = false;

		for entry in &self.entries {
			let key = CURRENT_USER.create(&entry.path)?;
			if key.get_string(&entry.name).ok().as_deref() == Some(entry.value.as_str()) {
				continue;
			}
			key.set_string(&entry.name, &entry.value)?;
			changed = true;
		}

		if changed {
			unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
		}
		Ok(())
	}
}

/// Which program is behind a ProgID.
enum Program {
	/// Any copy of Graphite, not only this one.
	Graphite,
	Other,
	Removed,
}

fn opens_in_another_program(extension: &str) -> bool {
	let Ok(key) = CLASSES_ROOT.open(extension) else { return false };

	match key.get_string("").map(|prog_id| program_behind(&prog_id)) {
		Ok(Program::Graphite) => return false,
		Ok(Program::Other) => return true,
		Ok(Program::Removed) | Err(_) => {}
	}

	// Without a default, Windows opens the file with a program from this list, which is all that Store apps add themselves to
	let Ok(candidates) = key.open("OpenWithProgids") else { return false };
	candidates
		.values()
		.is_ok_and(|mut values| values.any(|(prog_id, _)| matches!(program_behind(&prog_id), Program::Other)))
}

fn program_behind(prog_id: &str) -> Program {
	if prog_id.is_empty() || CLASSES_ROOT.open(prog_id).is_err() {
		return Program::Removed;
	}

	let command = CLASSES_ROOT.open(format!("{prog_id}\\shell\\open\\command")).and_then(|key| key.get_string(""));
	let Some(location) = command.as_deref().ok().and_then(program_in_command) else {
		return Program::Other;
	};
	let program = Path::new(location);
	if program.file_name().is_some_and(|name| name.eq_ignore_ascii_case(EXECUTABLE_NAME)) {
		return Program::Graphite;
	}

	let is_removed = is_on_fixed_drive(location) && matches!(program.try_exists(), Ok(false));
	if is_removed { Program::Removed } else { Program::Other }
}

/// Other drives may be out of reach for now, and looking for a file on a network drive can take many seconds.
fn is_on_fixed_drive(location: &str) -> bool {
	let Some(drive) = location.get(..3).filter(|drive| drive.ends_with(r":\")) else { return false };
	unsafe { GetDriveTypeW(&HSTRING::from(drive)) == DRIVE_FIXED }
}

fn program_in_command(command: &str) -> Option<&str> {
	if let Some(quoted) = command.strip_prefix('"') {
		return quoted.split('"').next();
	}

	let lowercase = command.to_ascii_lowercase();
	let mut ends = lowercase.match_indices(".exe").map(|(start, extension)| start + extension.len());
	let end = ends.find(|&end| lowercase[end..].chars().next().is_none_or(char::is_whitespace))?;
	Some(&command[..end])
}
