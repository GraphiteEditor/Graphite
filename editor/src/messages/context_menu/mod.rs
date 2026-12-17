//! Context menus, opened by a right-click anywhere in the app.
//!
//! Whoever owns the clicked area decides what its menu offers: a tool for the viewport, the node graph for its nodes and wires,
//! or this handler for the areas of the UI named by [`ContextMenuArea`]. Each builds its entries as a [`MenuListEntrySections`]
//! and sends them with [`ContextMenuMessage::Show`], which displays them at the pointer. Picking an entry runs its `on_commit` callback.
//!
//! [`MenuListEntrySections`]: crate::messages::layout::utility_types::widgets::input_widgets::MenuListEntrySections

mod context_menu_message;
pub mod context_menu_message_handler;
pub mod utility_types;

#[doc(inline)]
pub use context_menu_message::{ContextMenuMessage, ContextMenuMessageDiscriminant};
#[doc(inline)]
pub use context_menu_message_handler::{ContextMenuMessageContext, ContextMenuMessageHandler};
#[doc(inline)]
pub use utility_types::ContextMenuArea;

#[cfg(test)]
mod context_menu_tests;
