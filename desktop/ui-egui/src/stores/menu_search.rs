use graphite_editor::messages::frontend::FrontendMessage;
use graphite_editor::messages::layout::utility_types::layout_widget::WidgetId;
use graphite_editor::messages::layout::utility_types::menu_search::MenuSearchResult;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MenuSearchReply {
	pub widget_id: WidgetId,
	pub value_path: Vec<String>,
	pub search: String,
	pub results: Vec<MenuSearchResult>,
	pub generation: u64,
}

#[derive(Default)]
pub(crate) struct MenuSearchStore {
	pub reply: Option<MenuSearchReply>,
	generation: u64,
}

impl MenuSearchStore {
	pub(crate) fn apply(&mut self, message: FrontendMessage) -> Option<FrontendMessage> {
		match message {
			FrontendMessage::UpdateMenuSearchResults {
				widget_id,
				value_path,
				search,
				results,
			} => {
				self.generation += 1;
				self.reply = Some(MenuSearchReply {
					widget_id,
					value_path,
					search,
					results,
					generation: self.generation,
				});
			}
			message => return Some(message),
		}
		None
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn result(value: &str) -> MenuSearchResult {
		MenuSearchResult {
			value_path: vec![value.into()],
			..Default::default()
		}
	}

	fn results(search: &str, results: &[&str]) -> FrontendMessage {
		FrontendMessage::UpdateMenuSearchResults {
			widget_id: WidgetId(7),
			value_path: vec!["Edit".into()],
			search: search.into(),
			results: results.iter().map(|value| result(value)).collect(),
		}
	}

	#[test]
	fn a_search_reply_replaces_the_last_one() {
		let mut store = MenuSearchStore::default();
		assert!(store.apply(results("co", &["Copy", "Cut"])).is_none());
		assert!(store.apply(results("cop", &["Copy"])).is_none());
		let expected = MenuSearchReply {
			widget_id: WidgetId(7),
			value_path: vec!["Edit".into()],
			search: "cop".into(),
			results: vec![result("Copy")],
			generation: 2,
		};
		assert_eq!(store.reply, Some(expected));
	}

	#[test]
	fn a_repeated_reply_is_a_new_one() {
		let mut store = MenuSearchStore::default();
		store.apply(results("co", &["Copy"]));
		let first = store.reply.as_ref().map(|reply| reply.generation);
		store.apply(results("co", &["Copy"]));
		assert_ne!(store.reply.as_ref().map(|reply| reply.generation), first);
	}
}
