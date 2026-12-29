use crate::public_keys::{PUBLIC_KEYS, PublicKey};
use crate::{Installation, Source, UpdateError};
use aws_lc_rs::signature::{ED25519, ML_DSA_87, UnparsedPublicKey};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Local};
use reqwest::blocking::Client;
use semver::Version;
use std::path::Path;
use std::time::Duration;

/// Counts launches and passes on the newest release's signed description for a copy's operating system and architecture.
const UPDATE_SERVER_URL: &str = "https://api.graphite.art/update-check";
/// Replaces that URL, for trying out an update before it's published. What it serves still has to be signed.
const URL_OVERRIDE_VARIABLE: &str = "GRAPHITE_UPDATE_URL";

const CHECK_TIMEOUT: Duration = Duration::from_secs(8);

/// What installed copies of the app read forever, so its fields can be added to but not changed.
#[derive(serde::Deserialize)]
struct Envelope {
	/// A [`Release`] as JSON, kept as text so the signature covers its exact bytes.
	release: String,
	signatures: Signatures,
}

#[derive(serde::Deserialize)]
struct Signatures {
	ed25519: String,
	ml_dsa_87: String,
}

/// A published version for one platform, which also has to stay readable by every installed copy of the app.
#[derive(Debug, serde::Deserialize)]
pub(crate) struct Release {
	pub(crate) version: Version,
	/// When the commit it was built from was made, in RFC 3339.
	commit_date: Option<String>,
	/// The operating system and architecture, like `windows-x86_64`.
	platform: String,
	pub(crate) download: Download,
	/// Where to send a user who has to download it.
	pub(crate) download_page: String,
}

#[derive(Clone, Debug, serde::Deserialize)]
pub(crate) struct Download {
	/// Places to get the same file, tried in order.
	pub(crate) urls: Vec<String>,
	pub(crate) size: u64,
	pub(crate) sha256: String,
}

impl Release {
	/// Also tells the server of earlier update checks, if their history is given.
	pub(crate) fn fetch_latest(client: &Client, version: &str, source: Source, installation: Option<&Installation>, history_file: Option<&Path>) -> Result<Option<Self>, UpdateError> {
		let current = version_today(version);
		let history = history_file.and_then(History::read);
		let mut query = vec![
			("os", std::env::consts::OS.to_string()),
			("arch", std::env::consts::ARCH.to_string()),
			("distribution", source.distribution.name().to_string()),
			("package", source.package.name().to_string()),
			("current", current.clone()),
		];
		if let Some(History { initial, previous }) = history.clone() {
			query.extend([("initial", initial), ("previous", previous)]);
		}
		let failed = installation.and_then(Installation::unreported_failure);
		query.extend(failed.clone().map(|failed| ("failed", failed)));

		let server = std::env::var(URL_OVERRIDE_VARIABLE).unwrap_or_else(|_| UPDATE_SERVER_URL.to_string());
		let url = reqwest::Url::parse_with_params(&server, query).map_err(|error| UpdateError::Release(error.to_string()))?;

		let envelope = client.get(url).timeout(CHECK_TIMEOUT).send()?.error_for_status()?.text()?;
		if let Some(history_file) = history_file
			&& let Err(error) = History::record(history, current, history_file)
		{
			tracing::warn!("Failed to record the update check: {error}");
		}
		if failed.is_some()
			&& let Some(installation) = installation
		{
			installation.failure_was_reported();
		}

		// The server has no release to give
		if envelope.is_empty() {
			return Ok(None);
		}
		Self::open(&envelope, &PUBLIC_KEYS).map(Some)
	}

	/// Whether this is from a later commit than the one with the given date, as far as both dates are known.
	pub(crate) fn is_later_than(&self, commit_date: &str) -> bool {
		let parse = |date: &str| DateTime::parse_from_rfc3339(date).ok();
		let release_date = self.commit_date.as_deref().and_then(parse);
		release_date.zip(parse(commit_date)).is_some_and(|(release, build)| release > build)
	}

	fn open(envelope: &str, public_keys: &[PublicKey]) -> Result<Self, UpdateError> {
		let parse_error = |error: serde_json::Error| UpdateError::Release(error.to_string());

		let envelope: Envelope = serde_json::from_str(envelope).map_err(parse_error)?;
		let decode = |encoded: &str| BASE64.decode(encoded).map_err(|_| UpdateError::Signature);
		let (ed25519, ml_dsa_87) = (decode(&envelope.signatures.ed25519)?, decode(&envelope.signatures.ml_dsa_87)?);

		let message = envelope.release.as_bytes();
		let is_trusted = public_keys.iter().any(|key| {
			let (Ok(ed25519_key), Ok(ml_dsa_87_key)) = (decode(key.ed25519), decode(key.ml_dsa_87)) else {
				return false;
			};
			UnparsedPublicKey::new(&ED25519, ed25519_key).verify(message, &ed25519).is_ok() && UnparsedPublicKey::new(&ML_DSA_87, ml_dsa_87_key).verify(message, &ml_dsa_87).is_ok()
		});
		if !is_trusted {
			return Err(UpdateError::Signature);
		}

		let release: Self = serde_json::from_str(&envelope.release).map_err(parse_error)?;
		if release.platform != this_platform() {
			return Err(UpdateError::Release(format!("It's for {}", release.platform)));
		}
		Ok(release)
	}
}

/// The first and latest update checks that got a response, which the next one sends.
/// Each is given by [`version_today`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct History {
	initial: String,
	previous: String,
}

impl History {
	/// Gives none before the first response.
	fn read(file: &Path) -> Option<Self> {
		ron::from_str(&std::fs::read_to_string(file).ok()?).ok()
	}

	fn record(history: Option<Self>, current: String, file: &Path) -> std::io::Result<()> {
		let history = Self {
			initial: history.map_or_else(|| current.clone(), |history| history.initial),
			previous: current,
		};

		let history = ron::ser::to_string_pretty(&history, Default::default()).map_err(std::io::Error::other)?;

		let unfinished = file.with_extension("unfinished");
		std::fs::write(&unfinished, history)?;
		std::fs::rename(unfinished, file)
	}
}

/// A version, or a development build's commit, with today's date in the user's time zone, like `0.9.3_2026-12-30`.
pub(crate) fn version_today(version: impl std::fmt::Display) -> String {
	format!("{version}_{}", Local::now().date_naive())
}

fn this_platform() -> String {
	format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
	use super::*;
	use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair, ML_DSA_87_SIGNING, PqdsaKeyPair};

	struct Key {
		ed25519: Ed25519KeyPair,
		ml_dsa_87: PqdsaKeyPair,
	}

	impl Key {
		fn new(seed: u8) -> Self {
			Self {
				ed25519: Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap(),
				ml_dsa_87: PqdsaKeyPair::from_seed(&ML_DSA_87_SIGNING, &[seed; 32]).unwrap(),
			}
		}

		fn public(&self) -> PublicKey {
			PublicKey {
				ed25519: BASE64.encode(self.ed25519.public_key()).leak(),
				ml_dsa_87: BASE64.encode(self.ml_dsa_87.public_key()).leak(),
			}
		}

		fn sign(&self, release: &str) -> serde_json::Value {
			let mut ml_dsa_87 = vec![0; ML_DSA_87_SIGNING.signature_len()];
			self.ml_dsa_87.sign(release.as_bytes(), &mut ml_dsa_87).unwrap();
			let signatures = serde_json::json!({ "ed25519": BASE64.encode(self.ed25519.sign(release.as_bytes())), "ml_dsa_87": BASE64.encode(ml_dsa_87), "added_later": true });
			serde_json::json!({ "release": release, "signatures": signatures, "added_later": true })
		}
	}

	fn release_for(platform: &str) -> String {
		format!(
			r#"{{ "version": "0.9.2", "platform": "{platform}", "download": {{ "urls": ["https://example.com"], "size": 1, "sha256": "" }}, "download_page": "https://example.com/download", "added_later": true }}"#
		)
	}

	#[test]
	fn a_release_signed_by_any_trusted_key_is_accepted() {
		let keys = [1, 2, 3].map(Key::new);
		let public_keys = keys.each_ref().map(Key::public);

		for key in keys {
			let release = Release::open(&key.sign(&release_for(&this_platform())).to_string(), &public_keys).unwrap();
			assert_eq!(release.version, Version::parse("0.9.2").unwrap());
			assert_eq!(release.download.urls, ["https://example.com"]);
			assert_eq!(release.download_page, "https://example.com/download");
		}
	}

	#[test]
	fn a_changed_or_wrongly_signed_release_is_refused() {
		let [main, spare, stranger] = [1, 2, 3].map(Key::new);
		let public_keys = [main.public(), spare.public()];
		let release = release_for(&this_platform());
		let is_refused = |envelope: &serde_json::Value, public_keys: &[PublicKey]| matches!(Release::open(&envelope.to_string(), public_keys), Err(UpdateError::Signature));

		let mut changed = main.sign(&release);
		changed["release"] = release.replace("0.9.2", "0.9.3").into();
		assert!(is_refused(&changed, &public_keys));
		assert!(is_refused(&stranger.sign(&release), &public_keys));
		assert!(is_refused(&main.sign(&release), &[]));

		// One algorithm's signature isn't enough, whether the other is from a stranger, another trusted key, or missing
		for half in ["ed25519", "ml_dsa_87"] {
			for replacement in [stranger.sign(&release)["signatures"][half].clone(), spare.sign(&release)["signatures"][half].clone(), "".into()] {
				let mut envelope = main.sign(&release);
				envelope["signatures"][half] = replacement;
				assert!(is_refused(&envelope, &public_keys), "{half}");
			}
		}
	}

	#[test]
	fn a_development_build_goes_by_commit_dates() {
		let key = Key::new(1);
		let release = |commit_date: &str| {
			let release = release_for(&this_platform()).replacen('{', &format!("{{ {commit_date}"), 1);
			Release::open(&key.sign(&release).to_string(), &[key.public()]).unwrap()
		};

		// The time zones make this 20:00 UTC
		let dated = release(r#""commit_date": "2027-01-05T12:00:00-08:00","#);
		assert!(dated.is_later_than("2027-01-05T19:59:00Z"));
		assert!(!dated.is_later_than("2027-01-05T20:00:00Z"));
		assert!(!dated.is_later_than("2027-01-05T14:00:00-08:00"));

		assert!(!dated.is_later_than("unknown"));
		assert!(!release("").is_later_than("2027-01-05T19:59:00Z"));
	}

	#[test]
	fn a_release_for_another_platform_is_refused() {
		let key = Key::new(1);
		let envelope = key.sign(&release_for("amiga-m68k")).to_string();
		assert!(matches!(Release::open(&envelope, &[key.public()]), Err(UpdateError::Release(_))));
	}

	#[test]
	fn each_check_tells_of_the_first_and_previous_responses() {
		let folder = tempfile::tempdir().unwrap();
		let file = folder.path().join("history.ron");
		let check = |current: &str| {
			let history = History::read(&file);
			History::record(history.clone(), current.to_string(), &file).unwrap();
			history.map(|history| [history.initial, history.previous].join(" "))
		};

		assert_eq!(check("0.9.1_2027-01-02"), None);
		assert_eq!(check("0.9.2_2027-01-05").unwrap(), "0.9.1_2027-01-02 0.9.1_2027-01-02");
		assert_eq!(check("0.9.3_2027-03-01").unwrap(), "0.9.1_2027-01-02 0.9.2_2027-01-05");

		std::fs::write(&file, "damaged").unwrap();
		assert_eq!(check("0.9.3_2027-03-02"), None);
	}
}
