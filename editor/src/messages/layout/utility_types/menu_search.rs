//! Fuzzy search shared by every menu with a search box: the menu bar, the context menus and the node catalog, so they all find and rank entries alike.

use super::widgets::input_widgets::MenuListEntrySections;
use frizbee::{CaseMatching, Config, Matcher, Pattern, PatternConfig};
use std::borrow::Cow;
use std::cmp::Reverse;

/// The label is what's searched for first, so a match there counts for more than one in the breadcrumb or the search tags.
const LABEL_WEIGHT: u32 = 2;

/// Each word of a search tolerates one typo (a wrong, missing or extra letter) per this many letters, so short words must be typed as they are.
const LETTERS_PER_TYPO: usize = 4;

/// The bonus for matching a letter that starts a word, enough for "lcm" to match the "M" of "Multiple" over the nearer "m" of "Common".
const WORD_START_BONUS: u16 = 6;

/// A search finding more entries than this keeps only its better matches, since nobody scrolls through most of a long menu found by a letter or two.
const MAX_SEARCH_RESULTS: usize = 40;

/// An entry a search found, with what it matched, for the menu to show why it was found.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MenuSearchResult {
	/// The values leading to the entry from the menu searched.
	#[serde(rename = "valuePath")]
	pub value_path: Vec<String>,
	/// The positions of the label's characters the search matched, counted in Unicode code points.
	#[serde(rename = "labelMatches")]
	pub label_matches: Vec<u32>,
}

/// An entry that can be picked, with the text a search may find it by.
struct Candidate<'a> {
	value_path: Vec<String>,
	label: &'a str,
	/// The label as it's matched, with each `&` spelled out.
	searchable_label: Cow<'a, str>,
	/// The labels of the submenus it's in followed by its own, so a search's words can be split between them, with each `&` spelled out.
	path: String,
	tags: &'a [String],
}

/// Where a found entry ranks, lowest first: score, word starts matched, words out of typed order, then the matched text's length.
type Rank = (Reverse<u32>, Reverse<usize>, bool, usize);

/// The part of a rank that's how well an entry matched, rather than a tiebreak between equally good matches.
fn match_quality(rank: &Rank) -> Reverse<u32> {
	rank.0
}

/// The text holding an entry's best match.
#[derive(Clone, Copy)]
enum MatchedText {
	Label,
	Path,
	/// The plain tag at this index among every entry's plain tags.
	Tag(usize),
}

/// The submenu reached by following `value_path` from the top of a menu, or the menu itself for an empty path.
pub fn submenu_sections<'a>(sections: &'a MenuListEntrySections, value_path: &[String]) -> Option<&'a MenuListEntrySections> {
	value_path
		.iter()
		.try_fold(sections, |sections, value| sections.iter().flatten().find(|entry| entry.value == *value).map(|entry| &entry.children))
}

/// The entries a search finds at any depth of a menu, best match first, keeping the menu's order among equal matches.
/// An entry with a submenu is found as its submenu's entries, which are what can be picked.
pub fn search_menu_entries(sections: &MenuListEntrySections, search: &str) -> Vec<MenuSearchResult> {
	let (keyed, words): (Vec<&str>, Vec<&str>) = search.split_whitespace().partition(|word| is_keyed(word));
	let keyed: Vec<(String, String)> = keyed
		.into_iter()
		.filter_map(|word| word.split_once(':'))
		.map(|(key, value)| (key.to_lowercase(), value.to_lowercase()))
		.collect();

	let mut candidates = Vec::new();
	collect_candidates(sections, &mut Vec::new(), &mut Vec::new(), &mut candidates);
	candidates.retain(|candidate| keyed_words_match(&keyed, candidate.tags));

	// With only `key:value` words, every entry they match is found, in the menu's own order
	if words.is_empty() {
		return candidates
			.into_iter()
			.map(|candidate| MenuSearchResult {
				value_path: candidate.value_path,
				..Default::default()
			})
			.collect();
	}

	// Every word must match, each matched literally rather than as query syntax, with as many typos as its length allows
	let words: Vec<Cow<str>> = words.into_iter().map(spell_out_ampersands).collect();
	let patterns: Vec<Pattern> = words.iter().map(|word| word_pattern(word)).collect();
	let mut matcher = Matcher::from_patterns(&patterns, &search_config());

	let labels: Vec<&str> = candidates.iter().map(|candidate| candidate.searchable_label.as_ref()).collect();
	let mut label_scores = vec![None; candidates.len()];
	for found in matcher.match_list(&labels) {
		label_scores[found.index as usize] = Some(found.score);
	}

	// Without a match in its label, an entry may be found by its words split between the submenus' labels and its own, like "filter blur"
	// for "Raster › Filter › Blur", or by its plain tags, which are other names for it
	let paths: Vec<&str> = candidates.iter().map(|candidate| candidate.path.as_str()).collect();
	let (tag_owners, tags): (Vec<usize>, Vec<Cow<str>>) = candidates
		.iter()
		.enumerate()
		.flat_map(|(index, candidate)| candidate.tags.iter().filter(|tag| !is_keyed(tag)).map(move |tag| (index, spell_out_ampersands(tag))))
		.unzip();
	let tags: Vec<&str> = tags.iter().map(AsRef::as_ref).collect();
	let mut other_matches: Vec<Option<(u16, MatchedText)>> = vec![None; candidates.len()];
	let path_matches = matcher.match_list(&paths).into_iter().map(|found| (found.index as usize, found.score, MatchedText::Path));
	let tag_matches = matcher
		.match_list(&tags)
		.into_iter()
		.map(|found| (tag_owners[found.index as usize], found.score, MatchedText::Tag(found.index as usize)));
	for (index, score, matched_text) in path_matches.chain(tag_matches) {
		if other_matches[index].is_none_or(|(best_score, _)| score > best_score) {
			other_matches[index] = Some((score, matched_text));
		}
	}

	// Mirrored names like "Gradient to Colors" and "Colors to Gradient" score alike, so where each word matches tells them apart
	let mut word_matchers: Vec<Matcher> = if words.len() > 1 {
		words.iter().map(|word| Matcher::from_patterns(&[word_pattern(word)], &search_config())).collect()
	} else {
		Vec::new()
	};

	// An entry's best match is its label, else its breadcrumb or tags
	let mut found: Vec<(Rank, Candidate, MatchedText)> = candidates
		.into_iter()
		.enumerate()
		.filter_map(|(index, candidate)| {
			let (score, matched_text) = match (label_scores[index], other_matches[index]) {
				(Some(label_score), _) => (u32::from(label_score) * LABEL_WEIGHT, MatchedText::Label),
				(None, Some((other_score, matched_text))) => (u32::from(other_score), matched_text),
				(None, None) => return None,
			};

			// The tiebreaks look at the text that matched best, so an entry found by a tag isn't ranked by its unrelated breadcrumb
			let text = match matched_text {
				MatchedText::Label => candidate.searchable_label.as_ref(),
				MatchedText::Path => candidate.path.as_str(),
				MatchedText::Tag(tag_index) => tags[tag_index],
			};
			let word_starts = matched_word_starts(&mut matcher, text);
			let out_of_typed_order = !words_in_typed_order(&mut word_matchers, text);
			let text_length = text.chars().count();
			Some(((Reverse(score), Reverse(word_starts), out_of_typed_order, text_length), candidate, matched_text))
		})
		.collect();

	// Ranked as `Rank` describes, then in menu order
	found.sort_by_key(|(rank, ..)| *rank);

	let qualities: Vec<_> = found.iter().map(|(rank, ..)| match_quality(rank)).collect();
	found.truncate(kept_result_count(&qualities));

	// Tracing which characters matched is slower than scoring, so it's done only for the entries found
	found.into_iter().map(|(_, candidate, matched_text)| describe_match(&mut matcher, candidate, matched_text)).collect()
}

/// How many of a search's results to keep, given their match qualities sorted best (lowest) first. Past `MAX_SEARCH_RESULTS`, every result matching
/// no better than the first one past the limit is dropped, so equally good matches are kept or dropped together. The best matches are kept however many tie.
fn kept_result_count<Quality: Ord>(qualities: &[Quality]) -> usize {
	let Some(first_past_limit) = qualities.get(MAX_SEARCH_RESULTS) else { return qualities.len() };

	match qualities.partition_point(|quality| quality < first_past_limit) {
		0 => qualities.partition_point(|quality| *quality == qualities[0]),
		better_matches => better_matches,
	}
}

/// The result for an entry a search found, with the characters its best match covers in its label.
fn describe_match(matcher: &mut Matcher, candidate: Candidate, matched_text: MatchedText) -> MenuSearchResult {
	let (text, from_byte) = match matched_text {
		MatchedText::Label => (candidate.searchable_label.as_ref(), 0),
		// The label ends the path, so the path's matches after the breadcrumb are in the label
		MatchedText::Path => (candidate.path.as_str(), candidate.path.len() - candidate.searchable_label.len()),
		// A tag isn't shown, so none of the label's characters matched
		MatchedText::Tag(_) => {
			return MenuSearchResult {
				value_path: candidate.value_path,
				label_matches: Vec::new(),
			};
		}
	};
	let label_matches = positions_before_spelling_out(candidate.label, matched_characters(matcher, text, from_byte));

	MenuSearchResult {
		value_path: candidate.value_path,
		label_matches,
	}
}

/// The positions of the characters a search matches in a text, after its byte offset `from_byte`, counted in Unicode code points from there.
/// Empty when the search doesn't match the text.
fn matched_characters(matcher: &mut Matcher, text: &str, from_byte: usize) -> Vec<u32> {
	let Some(found) = matcher.match_one_indices(text, 0) else { return Vec::new() };
	let Some(part) = text.get(from_byte..) else { return Vec::new() };

	// Frizbee gives the byte offsets of the matched characters, every byte of a multibyte one, so each is counted as the character it's in
	let character_starts: Vec<usize> = part.char_indices().map(|(offset, _)| from_byte + offset).collect();
	let mut positions: Vec<u32> = found
		.indices
		.into_iter()
		.map(|offset| offset as usize)
		.filter(|&offset| offset >= from_byte)
		.filter_map(|offset| character_starts.partition_point(|&start| start <= offset).checked_sub(1))
		.map(|position| position as u32)
		.collect();

	// Frizbee lists the offsets backward
	positions.sort_unstable();
	positions.dedup();
	positions
}

/// How many characters a search matches in a text start a word, which begins the text or follows a space or other ASCII punctuation.
fn matched_word_starts(matcher: &mut Matcher, text: &str) -> usize {
	let Some(found) = matcher.match_one_indices(text, 0) else { return 0 };

	// Frizbee gives byte offsets, so a multibyte character's later bytes follow a non-ASCII byte and aren't counted
	let bytes = text.as_bytes();
	let mut offsets: Vec<usize> = found.indices.into_iter().map(|offset| offset as usize).collect();
	offsets.sort_unstable();
	offsets.dedup();
	offsets
		.into_iter()
		.filter(|&offset| offset == 0 || bytes.get(offset - 1).is_some_and(|byte| byte.is_ascii() && !byte.is_ascii_alphanumeric()))
		.count()
}

/// Whether each word of a search, given a matcher apiece, first matches the text no earlier than the word typed before it.
fn words_in_typed_order(word_matchers: &mut [Matcher], text: &str) -> bool {
	let mut previous_start = 0;
	for matcher in word_matchers {
		let Some(start) = matcher.match_one_indices(text, 0).and_then(|found| found.indices.into_iter().min()) else {
			return false;
		};
		if start < previous_start {
			return false;
		}
		previous_start = start;
	}
	true
}

/// A search word's pattern, matched literally rather than as query syntax, with as many typos as its length allows.
fn word_pattern(word: &str) -> Pattern {
	Pattern::new(word, PatternConfig::default()).max_typos(Some((word.chars().count() / LETTERS_PER_TYPO) as u16))
}

/// Searches ignore case, so matching the case typed earns nothing, as it would favor lowercase letters inside words over the capitals starting them.
fn search_config() -> Config {
	let mut config = Config::default().casing(CaseMatching::Ignore);
	config.scoring.matching_case_bonus = 0;
	config.scoring.delimiter_bonus = WORD_START_BONUS;
	config
}

/// A text with each `&` spelled out as "and", which lets a search typed either way find both, or the text itself when it has none.
fn spell_out_ampersands(text: &str) -> Cow<'_, str> {
	if text.contains('&') { Cow::Owned(text.replace('&', "and")) } else { Cow::Borrowed(text) }
}

/// The character positions in `text` of positions counted in its spelled-out form, where the three letters standing in for an `&` all fall on it.
fn positions_before_spelling_out(text: &str, spelled_out_positions: Vec<u32>) -> Vec<u32> {
	if !text.contains('&') {
		return spelled_out_positions;
	}

	// The spelled-out position each character of the text ends before
	let ends: Vec<u32> = text
		.chars()
		.scan(0, |end, character| {
			*end += if character == '&' { 3 } else { 1 };
			Some(*end)
		})
		.collect();

	let mut positions: Vec<u32> = spelled_out_positions.into_iter().map(|position| ends.partition_point(|&end| end <= position) as u32).collect();
	positions.dedup();
	positions
}

/// Gathers every entry of a menu that can be picked, at any depth, in the menu's order.
fn collect_candidates<'a>(sections: &'a MenuListEntrySections, breadcrumb: &mut Vec<&'a str>, value_path: &mut Vec<String>, candidates: &mut Vec<Candidate<'a>>) {
	for entry in sections.iter().flatten() {
		value_path.push(entry.value.clone());

		if entry.children.is_empty() {
			let path = breadcrumb.iter().copied().chain([entry.label.as_str()]).collect::<Vec<_>>().join(" ");
			candidates.push(Candidate {
				value_path: value_path.clone(),
				label: &entry.label,
				searchable_label: spell_out_ampersands(&entry.label),
				path: spell_out_ampersands(&path).into_owned(),
				tags: &entry.search_tags,
			});
		} else {
			breadcrumb.push(&entry.label);
			collect_candidates(&entry.children, breadcrumb, value_path, candidates);
			breadcrumb.pop();
		}

		value_path.pop();
	}
}

/// Whether a search word or a tag has the form `key:value`, with a key before its colon.
fn is_keyed(text: &str) -> bool {
	text.find(':').is_some_and(|colon| colon > 0)
}

/// Whether every `key:value` word matches a tag with its key, by its value's text, or the tag `key:*` that matches any value.
fn keyed_words_match(keyed: &[(String, String)], tags: &[String]) -> bool {
	keyed.iter().all(|(key, value)| {
		tags.iter().filter(|tag| is_keyed(tag)).filter_map(|tag| tag.split_once(':')).any(|(tag_key, tag_value)| {
			let tag_value = tag_value.to_lowercase();
			tag_key.to_lowercase() == *key && (tag_value == "*" || tag_value.contains(value.as_str()))
		})
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::messages::layout::utility_types::widget_prelude::*;

	fn entry(label: &str) -> MenuListEntry {
		MenuListEntry::new(label).label(label)
	}

	fn submenu(label: &str, children: Vec<MenuListEntry>) -> MenuListEntry {
		entry(label).children(vec![children])
	}

	fn found(sections: &MenuListEntrySections, search: &str) -> Vec<String> {
		search_menu_entries(sections, search).into_iter().map(|result| result.value_path.join(" › ")).collect()
	}

	/// The result for the entry a search finds first.
	fn best(sections: &MenuListEntrySections, search: &str) -> MenuSearchResult {
		search_menu_entries(sections, search).into_iter().next().expect("The search should find an entry")
	}

	#[test]
	fn labels_starting_with_the_search_rank_first() {
		let menu = vec![vec![entry("Box Blur"), entry("Blend"), entry("Blur"), entry("Dehaze")]];

		let results = found(&menu, "blur");
		assert_eq!(results.first().map(String::as_str), Some("Blur"), "{results:?}");
		assert!(results.contains(&"Box Blur".to_string()), "{results:?}");
		assert!(!results.contains(&"Dehaze".to_string()), "{results:?}");
	}

	#[test]
	fn typos_are_tolerated_but_rank_below_exact_spellings() {
		let menu = vec![vec![entry("Blue"), entry("Blur"), entry("Sharpen")]];

		// A swapped pair of letters and a wrong letter each count as one typo, which a four-letter word allows
		assert_eq!(found(&menu, "bulr").first().map(String::as_str), Some("Blur"));
		assert_eq!(found(&menu, "blyr").first().map(String::as_str), Some("Blur"));

		// "Blue" is one letter off "blur", so it's found after the entry spelled as typed, despite coming first in the menu
		assert_eq!(found(&menu, "blur"), vec!["Blur", "Blue"]);

		// Words shorter than four letters must be typed as they are
		assert!(found(&menu, "blx").is_empty());
	}

	#[test]
	fn among_equal_matches_the_words_in_their_typed_order_rank_first() {
		let menu = vec![vec![entry("Colors to Gradient"), entry("Gradient to Colors"), entry("Numbers to Vec2"), entry("Vec2 to Numbers")]];

		assert_eq!(found(&menu, "gradient to colors"), vec!["Gradient to Colors", "Colors to Gradient"]);
		assert_eq!(found(&menu, "colors to gradient"), vec!["Colors to Gradient", "Gradient to Colors"]);
		assert_eq!(found(&menu, "vec2 numbers").first().map(String::as_str), Some("Vec2 to Numbers"));
	}

	#[test]
	fn letters_starting_words_are_matched_over_nearer_ones_inside_words() {
		let menu = vec![vec![entry("Logical And"), entry("Least Common Multiple"), entry("Greatest Common Divisor")]];

		assert_eq!(best(&menu, "lcm").label_matches, vec![0, 6, 13]);
		assert_eq!(found(&menu, "gcd").first().map(String::as_str), Some("Greatest Common Divisor"));
	}

	#[test]
	fn among_equal_matches_the_one_matching_more_word_starts_ranks_first() {
		// Both score alike, but only "Scatter Points" has both letters starting words
		let menu = vec![vec![entry("Suppress Error"), entry("Scatter Points")]];

		assert_eq!(found(&menu, "sp"), vec!["Scatter Points", "Suppress Error"]);
	}

	#[test]
	fn among_equal_matches_the_text_the_search_covers_more_of_ranks_first() {
		let menu = vec![vec![entry("Invert Transform"), entry("Invert")]];

		assert_eq!(found(&menu, "invert"), vec!["Invert", "Invert Transform"]);
	}

	#[test]
	fn entries_are_found_inside_submenus_but_submenus_are_not_results() {
		let menu = vec![vec![submenu("Raster", vec![submenu("Filter", vec![entry("Blur"), entry("Sharpen")]), entry("Invert")])]];

		assert_eq!(found(&menu, "blur"), vec!["Raster › Filter › Blur"]);
		assert_eq!(found(&menu, "filter blur"), vec!["Raster › Filter › Blur"]);

		let in_raster = found(&menu, "raster");
		assert_eq!(in_raster.len(), 3, "{in_raster:?}");
		assert!(!in_raster.contains(&"Raster".to_string()), "{in_raster:?}");
	}

	#[test]
	fn keyed_words_match_only_tags_with_that_key() {
		let tagged = |label: &str, tags: &[&str]| entry(label).search_tags(tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>());
		let menu = vec![vec![
			tagged("Add", &["type:Number"]),
			tagged("Passthrough", &["type:*"]),
			tagged("Blur", &["type:Raster"]),
			tagged("Number", &[]),
		]];

		assert_eq!(found(&menu, "type:num"), vec!["Add", "Passthrough"]);
		assert_eq!(found(&menu, "type:num add"), vec!["Add"]);
		assert!(found(&menu, "type:vector").contains(&"Passthrough".to_string()));
	}

	#[test]
	fn plain_tags_find_an_entry_by_another_name() {
		let menu = vec![vec![entry("Merge").search_tags(vec!["Layer".to_string()]), entry("Blur")]];

		assert_eq!(found(&menu, "layer"), vec!["Merge"]);
	}

	#[test]
	fn among_equal_tag_matches_the_tag_breaks_the_tie_rather_than_the_breadcrumb() {
		let tagged = |label: &str, tag: &str| entry(label).search_tags(vec![tag.to_string()]);
		let menu = vec![vec![tagged("Mix", "Soft Light"), submenu("Blending Lane", vec![tagged("Blend", "Soft")])]];

		// Both tags start with "soft", and the shorter tag ranks first though its entry has the longer breadcrumb
		assert_eq!(found(&menu, "soft"), vec!["Blending Lane › Blend", "Mix"]);

		// A tag isn't shown, so a result found by one marks none of its label
		assert!(best(&menu, "soft").label_matches.is_empty());
	}

	#[test]
	fn an_ampersand_and_the_word_and_find_each_other() {
		let menu = vec![vec![entry("Black & White"), entry("Blur")]];

		assert_eq!(found(&menu, "black and white"), vec!["Black & White"]);
		assert_eq!(found(&menu, "black & white"), vec!["Black & White"]);

		// The letters matched in place of an "&" are reported as the "&" itself, and the characters after it keep their positions
		let label_matches = best(&menu, "black and white").label_matches;
		assert!(label_matches.contains(&6), "{label_matches:?}");
		assert!(label_matches.ends_with(&[8, 9, 10, 11, 12]), "{label_matches:?}");
	}

	#[test]
	fn an_entry_reports_the_characters_its_label_matched() {
		// Positions are counted in characters past the 3-byte "…"
		let import = vec![vec![entry("Import… Image")]];
		assert_eq!(best(&import, "image").label_matches, vec![8, 9, 10, 11, 12]);

		// A multibyte character typed in the search counts as one position
		let cafe = vec![vec![entry("Café Sign")]];
		assert_eq!(best(&cafe, "café").label_matches, vec![0, 1, 2, 3]);

		// Words split between the breadcrumb and the label report the label's part
		let blur = vec![vec![submenu("Filter", vec![entry("Blur")])]];
		let result = best(&blur, "filter blur");
		assert_eq!(result.value_path, vec!["Filter", "Blur"]);
		assert_eq!(result.label_matches, vec![0, 1, 2, 3]);
	}

	#[test]
	fn too_many_results_drop_their_weakest_matches_all_together() {
		// "b" starts "Blur" but is inside each "Cable", which all match alike
		let cables = |count: usize| (1..=count).map(|number| entry(&format!("Cable {number}"))).collect::<Vec<_>>();
		let menu_of = |cable_count: usize| vec![[vec![entry("Blur")], cables(cable_count)].concat()];

		// Within the limit, even the weak matches stay
		assert_eq!(found(&menu_of(MAX_SEARCH_RESULTS - 1), "b").len(), MAX_SEARCH_RESULTS);

		// Past it, all the tied weak matches go, not only those past the limit
		assert_eq!(found(&menu_of(MAX_SEARCH_RESULTS), "b"), vec!["Blur"]);
	}

	#[test]
	fn results_are_cut_only_between_different_match_qualities() {
		let qualities = |groups: &[(u32, usize)]| groups.iter().flat_map(|&(quality, count)| std::iter::repeat_n(quality, count)).collect::<Vec<_>>();

		assert_eq!(kept_result_count(&qualities(&[(0, 5), (1, MAX_SEARCH_RESULTS - 5)])), MAX_SEARCH_RESULTS);
		assert_eq!(kept_result_count(&qualities(&[(0, 5), (1, MAX_SEARCH_RESULTS - 5), (2, 3)])), MAX_SEARCH_RESULTS);
		assert_eq!(kept_result_count(&qualities(&[(0, 5), (1, MAX_SEARCH_RESULTS), (2, 3)])), 5);

		// The best matches stay however many tie
		assert_eq!(kept_result_count(&qualities(&[(0, MAX_SEARCH_RESULTS + 5), (1, 3)])), MAX_SEARCH_RESULTS + 5);
	}

	#[test]
	fn a_search_matching_nothing_finds_nothing() {
		let menu = vec![vec![entry("Blur"), entry("Sharpen")]];

		assert!(found(&menu, "xyz").is_empty());
	}

	#[test]
	fn submenu_sections_follow_the_value_path() {
		let menu = vec![vec![submenu("Raster", vec![submenu("Filter", vec![entry("Blur")])])]];

		let filter = submenu_sections(&menu, &["Raster".to_string(), "Filter".to_string()]).unwrap();
		assert_eq!(filter[0][0].value, "Blur");
		assert!(submenu_sections(&menu, &["Vector".to_string()]).is_none());
		assert_eq!(submenu_sections(&menu, &[]).map(|sections| sections[0][0].value.as_str()), Some("Raster"));
	}
}
