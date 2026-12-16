use crate::messages::context_menu::ContextMenuArea;
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::prelude::*;

#[impl_message(Message, ContextMenu)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ContextMenuMessage {
	/// Shows the menu of an area of the UI that this handler builds, after a right-click in it.
	OpenArea { area: ContextMenuArea },
	/// Shows the menu of an area once any selecting its right-click did has taken effect, since the menu acts on the selection.
	ShowArea { area: ContextMenuArea },
	/// Shows a menu at the pointer, replacing any menu already open.
	Show {
		sections: MenuListEntrySections,
		/// Text the menu's search box starts with, which also keeps the box showing while it's empty, as the node catalog's does.
		search: Option<String>,
		/// Sent when the menu is dismissed or an entry is picked, but not when another menu replaces it, so the owner can let go of what it kept for the menu.
		on_close: Option<Box<Message>>,
	},
	/// Hides the open menu, if any. The frontend sends this when the menu is dismissed or an entry is picked.
	Close,
}
