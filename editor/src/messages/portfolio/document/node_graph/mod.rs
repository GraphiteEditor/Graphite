pub mod context_menus;
pub mod document_node_definitions;
pub mod graph_ui;
mod node_graph_message;
mod node_graph_message_handler;
pub mod node_inspector;
mod placing_node;
pub mod utility_types;

#[doc(inline)]
pub use node_graph_message::{NodeGraphMessage, NodeGraphMessageDiscriminant};
#[doc(inline)]
pub use node_graph_message_handler::*;

#[cfg(test)]
mod graph_view_tests;
#[cfg(test)]
mod placing_node_tests;
