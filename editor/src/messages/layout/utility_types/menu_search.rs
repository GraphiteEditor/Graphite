//! Fuzzy search shared by every menu with a search box: the menu bar, the context menus and the node catalog, so they all find and rank entries alike.

use super::widgets::input_widgets::MenuListEntrySections;
use frizbee::{CaseMatching, Config, Matcher, Pattern, PatternConfig};

/// The label is what's searched for first, so a match there counts for more than one in the breadcrumb or the search tags.
const LABEL_WEIGHT: u32 = 2;

/// Each word of a search tolerates one typo (a wrong, missing or extra letter) per this many letters, so short words must be typed as they are.
const LETTERS_PER_TYPO: usize = 4;

/// An entry that can be picked, with the text a search may find it by.
struct Candidate<'a> {
	value_path: Vec<String>,
	label: &'a str,
	/// The labels of the submenus it's in followed by its own, so a search's words can be split between them.
	path: String,
	tags: &'a [String],
}

/// The submenu reached by following `value_path` from the top of a menu, or the menu itself for an empty path.
pub fn submenu_sections<'a>(sections: &'a MenuListEntrySections, value_path: &[String]) -> Option<&'a MenuListEntrySections> {
	value_path
		.iter()
		.try_fold(sections, |sections, value| sections.iter().flatten().find(|entry| entry.value == *value).map(|entry| &entry.children))
}

/// The value paths of every entry a search finds at any depth of a menu, best match first, keeping the menu's order among equal matches.
/// An entry with a submenu is found as its submenu's entries, which are what can be picked.
pub fn search_menu_entries(sections: &MenuListEntrySections, search: &str) -> Vec<Vec<String>> {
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
		return candidates.into_iter().map(|candidate| candidate.value_path).collect();
	}

	// Every word must match, each matched literally rather than as query syntax, with as many typos as its length allows
	let patterns: Vec<Pattern> = words
		.iter()
		.map(|word| Pattern::new(word, PatternConfig::default()).max_typos(Some((word.chars().count() / LETTERS_PER_TYPO) as u16)))
		.collect();
	let mut matcher = Matcher::from_patterns(&patterns, &Config::default().casing(CaseMatching::Ignore));

	let labels: Vec<&str> = candidates.iter().map(|candidate| candidate.label).collect();
	let mut label_scores = vec![None; candidates.len()];
	for found in matcher.match_list(&labels) {
		label_scores[found.index as usize] = Some(found.score);
	}

	// Without a match in its label, an entry may be found by its words split between the submenus' labels and its own, like "filter blur"
	// for "Raster › Filter › Blur", or by its plain tags, which are other names for it
	let paths: Vec<&str> = candidates.iter().map(|candidate| candidate.path.as_str()).collect();
	let (tag_owners, tags): (Vec<usize>, Vec<&str>) = candidates
		.iter()
		.enumerate()
		.flat_map(|(index, candidate)| candidate.tags.iter().filter(|tag| !is_keyed(tag)).map(move |tag| (index, tag.as_str())))
		.unzip();
	let mut other_scores = vec![None; candidates.len()];
	let path_matches = matcher.match_list(&paths).into_iter().map(|found| (found.index as usize, found.score));
	let tag_matches = matcher.match_list(&tags).into_iter().map(|found| (tag_owners[found.index as usize], found.score));
	for (index, score) in path_matches.chain(tag_matches) {
		other_scores[index] = other_scores[index].max(Some(score));
	}

	let mut results: Vec<(u32, Vec<String>)> = candidates
		.into_iter()
		.zip(label_scores.into_iter().zip(other_scores))
		.filter_map(|(candidate, (label_score, other_score))| {
			let score = label_score.map(|score| u32::from(score) * LABEL_WEIGHT).or(other_score.map(u32::from))?;
			Some((score, candidate.value_path))
		})
		.collect();

	// The sort is stable, so equal scores stay in the menu's order
	results.sort_by(|(a, _), (b, _)| b.cmp(a));
	results.into_iter().map(|(_, value_path)| value_path).collect()
}

/// Gathers every entry of a menu that can be picked, at any depth, in the menu's order.
fn collect_candidates<'a>(sections: &'a MenuListEntrySections, breadcrumb: &mut Vec<&'a str>, value_path: &mut Vec<String>, candidates: &mut Vec<Candidate<'a>>) {
	for entry in sections.iter().flatten() {
		value_path.push(entry.value.clone());

		if entry.children.is_empty() {
			candidates.push(Candidate {
				value_path: value_path.clone(),
				label: &entry.label,
				path: breadcrumb.iter().copied().chain([entry.label.as_str()]).collect::<Vec<_>>().join(" "),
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
		search_menu_entries(sections, search).into_iter().map(|value_path| value_path.join(" › ")).collect()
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
