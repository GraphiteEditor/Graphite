use std::fs;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use crate::{Error, LicenceSource, LicenseEntry, Package};

const REGISTRY: &str = "https://registry.npmjs.org/";

/// Each npm package of fonts with the name of its license file, which all share one folder once extracted, and its repository.
const FONT_PACKAGES: [(&str, &str, &str); 3] = [
	("source-sans-pro", "LICENSE.txt", "https://github.com/adobe-fonts/source-sans-pro"),
	("source-code-pro", "LICENSE.md", "https://github.com/adobe-fonts/source-code-pro"),
	("@fontsource/stix-two-math", "LICENSE", "https://github.com/fontsource/font-files"),
];

/// The fonts embedded by the egui frontend, listed in `desktop/ui-egui/.assets` and extracted to `desktop/ui-egui/assets`.
pub struct FontLicenseSource {
	dir: PathBuf,
}

impl FontLicenseSource {
	pub fn new(dir: PathBuf) -> Self {
		Self { dir }
	}

	fn archives(&self) -> Result<String, Error> {
		let path = self.dir.join(".assets");
		fs::read_to_string(&path).map_err(|e| Error::Io(e, format!("Failed to read {}", path.display())))
	}
}

impl LicenceSource for FontLicenseSource {
	fn licenses(&self) -> Result<Vec<LicenseEntry>, Error> {
		self.archives()?
			.lines()
			.filter(|line| line.starts_with("https://"))
			.map(|url| {
				let package = url.strip_prefix(REGISTRY).and_then(|path| path.split_once("/-/"));
				let (name, license_file, repository, archive) = package
					.and_then(|(name, archive)| {
						let (_, license_file, repository) = FONT_PACKAGES.into_iter().find(|(package, ..)| *package == name)?;
						Some((name, license_file, repository, archive))
					})
					.ok_or_else(|| Error::UnknownFontPackage(url.to_string()))?;
				let version = archive.trim_end_matches(".tgz").rsplit('-').next().unwrap_or_default();

				let path = self.dir.join("assets").join(license_file);
				let text = fs::read_to_string(&path).map_err(|e| Error::Io(e, format!("Failed to read the license of {name} from {}", path.display())))?;

				Ok(LicenseEntry {
					name: Some("OFL-1.1".to_string()),
					text,
					packages: vec![Package {
						name: format!("{name}@{version}"),
						authors: Vec::new(),
						url: Some(repository.to_string()),
					}],
				})
			})
			.collect()
	}
}

impl Hash for FontLicenseSource {
	fn hash<H: Hasher>(&self, state: &mut H) {
		self.archives().unwrap().hash(state)
	}
}
