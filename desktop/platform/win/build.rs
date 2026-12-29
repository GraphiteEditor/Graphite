fn main() {
	#[cfg(target_os = "windows")]
	{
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

		// TODO: Replace with actual version
		res.set_version_info(winres::VersionInfo::FILEVERSION, {
			const MAJOR: u64 = 0;
			const MINOR: u64 = 0;
			const PATCH: u64 = 0;
			const RELEASE: u64 = 0;
			(MAJOR << 48) | (MINOR << 32) | (PATCH << 16) | RELEASE
		});
		res.set("FileVersion", "0.0.0.0");
		res.set("ProductVersion", "0.0.0.0");

		res.set("OriginalFilename", "Graphite.exe");

		res.set("FileDescription", "Graphite");
		res.set("ProductName", "Graphite");

		// TODO: Pull this year from the Git commit date
		res.set("LegalCopyright", "Copyright © 2026 Graphite Labs, LLC");
		res.set("CompanyName", "Graphite Labs, LLC");

		res.compile().expect("Failed to compile Windows resources");
	}
}
