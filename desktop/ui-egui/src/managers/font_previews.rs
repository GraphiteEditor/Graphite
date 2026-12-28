use crate::theme;
use egui::{Context, FontFamily, FontInsert, FontProvider, Id};
use epaint::text::FontData;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

const MAX_DOWNLOADS_AT_ONCE: usize = 6;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10);
const LOADING_POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Longer than it takes for a menu full of downloads to time out, so those of an unreachable server come to an end.
const RETRY_INTERVAL: Duration = Duration::from_secs(60);
/// About as many as are in view at once, so the rest are dropped until they come back into view.
const MAX_QUEUED: usize = 64;

const FAMILY_PREFIX: &str = "preview:";

/// The fonts that menu entries preview, each downloaded once an entry that uses it first comes into view.
#[derive(Clone, Default)]
struct FontPreviews(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
	previews: HashMap<String, Preview>,
	/// The stylesheet URLs still to download, of which the last is taken first.
	queue: Vec<String>,
	downloaders: usize,
}

enum Preview {
	Loading,
	Loaded { family: FontFamily, font: FontData },
	Failed { retry_at: Instant },
}

impl Preview {
	fn loaded(stylesheet: &str, font: FontData) -> Self {
		let family = FontFamily::Name(format!("{FAMILY_PREFIX}{stylesheet}").into());
		Self::Loaded { family, font }
	}

	fn failed() -> Self {
		Self::Failed {
			retry_at: Instant::now() + RETRY_INTERVAL,
		}
	}
}

pub(crate) fn install(ctx: &Context) {
	let previews = FontPreviews::default();
	ctx.data_mut(|data| data.insert_temp(Id::NULL, previews.clone()));
	ctx.add_font_provider(Arc::new(previews));
}

/// The family to preview a font with, given the URL of its stylesheet, or `None` until it has been downloaded.
pub(crate) fn family(ctx: &Context, stylesheet: &str) -> Option<FontFamily> {
	let previews = ctx.data(|data| data.get_temp::<FontPreviews>(Id::NULL))?;
	let mut state = previews.lock();

	match state.previews.get(stylesheet) {
		Some(Preview::Loaded { family, .. }) => return Some(family.clone()),
		Some(Preview::Failed { retry_at }) if *retry_at > Instant::now() => return None,
		Some(Preview::Loading) => state.move_to_front(stylesheet),
		Some(Preview::Failed { .. }) | None => {
			state.enqueue(stylesheet);
			previews.start_downloader(&mut state);
		}
	}
	ctx.request_repaint_after(LOADING_POLL_INTERVAL);
	None
}

impl State {
	fn enqueue(&mut self, stylesheet: &str) {
		if self.queue.len() >= MAX_QUEUED {
			let longest_out_of_view = self.queue.remove(0);
			self.previews.remove(&longest_out_of_view);
		}
		self.previews.insert(stylesheet.to_string(), Preview::Loading);
		self.queue.push(stylesheet.to_string());
	}

	/// Keeps what's in view ahead of what has been scrolled past.
	fn move_to_front(&mut self, stylesheet: &str) {
		if let Some(index) = self.queue.iter().position(|queued| queued == stylesheet) {
			self.queue[index..].rotate_left(1);
		}
	}
}

impl FontPreviews {
	fn lock(&self) -> MutexGuard<'_, State> {
		self.0.lock().unwrap_or_else(PoisonError::into_inner)
	}

	fn start_downloader(&self, state: &mut State) {
		if state.downloaders >= MAX_DOWNLOADS_AT_ONCE {
			return;
		}
		let previews = self.clone();
		match std::thread::Builder::new().name("font-previews".to_string()).spawn(move || previews.download_queued()) {
			Ok(_) => state.downloaders += 1,
			Err(error) => {
				tracing::error!("Failed to start downloading font previews: {error}");
				if state.downloaders == 0 {
					for stylesheet in std::mem::take(&mut state.queue) {
						state.previews.insert(stylesheet, Preview::failed());
					}
				}
			}
		}
	}

	fn download_queued(&self) {
		let client = reqwest::blocking::Client::builder().timeout(DOWNLOAD_TIMEOUT).build();
		loop {
			let stylesheet = {
				let mut state = self.lock();
				let Some(stylesheet) = state.queue.pop() else {
					state.downloaders -= 1;
					return;
				};
				stylesheet
			};

			let downloaded = client.as_ref().ok().and_then(|client| download(client, &stylesheet));
			let preview = downloaded.map_or_else(Preview::failed, |font| Preview::loaded(&stylesheet, FontData::from_owned(font)));
			self.lock().previews.insert(stylesheet, preview);
		}
	}
}

impl FontProvider for FontPreviews {
	fn fonts_for_family(&self, family: &FontFamily) -> Vec<FontInsert> {
		let FontFamily::Name(name) = family else { return Vec::new() };
		let Some(stylesheet) = name.strip_prefix(FAMILY_PREFIX) else { return Vec::new() };
		let state = self.lock();
		let Some(Preview::Loaded { font, .. }) = state.previews.get(stylesheet) else { return Vec::new() };

		// A preview only holds the letters of its own name, and may lack some of those
		vec![FontInsert::new(name, font.clone(), Vec::new()), theme::regular_font()]
	}
}

fn download(client: &reqwest::blocking::Client, stylesheet: &str) -> Option<Vec<u8>> {
	let css = client.get(stylesheet).send().ok()?.error_for_status().ok()?.text().ok()?;
	let font = client.get(font_url(&css)?).send().ok()?.error_for_status().ok()?.bytes().ok()?;

	// egui panics when given a font it can't parse
	skrifa::FontRef::new(&font).is_ok().then(|| font.to_vec())
}

/// The URL of the font file that a stylesheet's first `@font-face` rule is for.
fn font_url(css: &str) -> Option<&str> {
	let (_, rest) = css.split_once("url(")?;
	let (url, _) = rest.split_once(')')?;
	Some(url.trim_matches(['"', '\'']))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_font_is_found_in_a_stylesheet() {
		let css = "@font-face {\n  font-family: 'Abril Fatface';\n  src: url(https://example.com/font?kit=a&v=1) format('truetype');\n}";
		assert_eq!(font_url(css), Some("https://example.com/font?kit=a&v=1"));
		assert_eq!(font_url("src: url(\"font.ttf\");"), Some("font.ttf"));
		assert_eq!(font_url("Not a stylesheet"), None);
	}

	#[test]
	fn what_is_in_view_is_downloaded_ahead_of_what_was_scrolled_past() {
		let mut state = State::default();
		for row in 0..MAX_QUEUED {
			state.enqueue(&row.to_string());
		}
		state.move_to_front("1");
		assert_eq!(state.queue.last().map(String::as_str), Some("1"));

		state.enqueue("in view");
		assert_eq!(state.queue.len(), MAX_QUEUED);
		assert!(!state.previews.contains_key("0"), "forgotten, so it's asked for again once back in view");
	}

	#[test]
	fn a_preview_is_drawn_with_only_once_it_has_loaded() {
		let ctx = Context::default();
		install(&ctx);
		let previews = ctx.data(|data| data.get_temp::<FontPreviews>(Id::NULL)).unwrap();

		previews.lock().previews.insert("loading".into(), Preview::Loading);
		previews.lock().previews.insert("failed".into(), Preview::failed());
		assert_eq!(family(&ctx, "loading"), None);
		assert_eq!(family(&ctx, "failed"), None);

		let font = theme::regular_font().data;
		previews.lock().previews.insert("loaded".into(), Preview::loaded("loaded", font));
		let loaded = family(&ctx, "loaded").unwrap();
		let fonts: Vec<_> = previews.fonts_for_family(&loaded).into_iter().map(|font| font.name).collect();
		assert_eq!(
			fonts,
			["preview:loaded".to_string(), theme::regular_font().name],
			"the preview comes ahead of the font its missing letters fall back to"
		);
		assert!(previews.fonts_for_family(&FontFamily::Proportional).is_empty());

		ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
		assert!(ctx.fonts_mut(|fonts| fonts.has_glyphs(&egui::FontId::new(14., loaded.clone()), "Loaded")));
	}
}
