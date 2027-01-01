fn main() {
	#[cfg(target_os = "windows")]
	{
		// This already fills in the file and product versions from the version of this crate
		let mut res = winres::WindowsResource::new();

		const APP_ICON: &str = "../../../branding/app-icons/graphite.ico";
		const DOCUMENT_ICON: &str = "../../../branding/file-icons/graphite-document.ico";
		const DOCUMENT_ICON_ID: &str = "2";

		println!("cargo:rerun-if-changed={APP_ICON}");
		println!("cargo:rerun-if-changed={DOCUMENT_ICON}");
		println!("cargo:rustc-env=GRAPHITE_DOCUMENT_ICON_ID={DOCUMENT_ICON_ID}");

		// Keep the app first at ID 1, which the native windows load for the taskbar and title bar.
		res.set_icon(APP_ICON);
		res.set_icon_with_id(DOCUMENT_ICON, DOCUMENT_ICON_ID);

		res.set_language(0x0409); // English (US)

		res.set("OriginalFilename", "Graphite.exe");

		res.set("FileDescription", "Graphite");
		res.set("ProductName", "Graphite");

		res.set("LegalCopyright", &format!("Copyright © {}Graphite Labs", commit_year().map(|year| year + " ").unwrap_or_default()));
		res.set("CompanyName", "Graphite Labs");

		res.compile().expect("Failed to compile Windows resources");
	}
}

/// The year of the commit being built, or none outside of a Git repository.
#[cfg(target_os = "windows")]
fn commit_year() -> Option<String> {
	let output = std::process::Command::new("git").args(["log", "-1", "--format=%cd", "--date=format:%Y"]).output().ok()?;
	let year = String::from_utf8(output.stdout).ok()?.trim().to_string();
	(!year.is_empty()).then_some(year)
}
