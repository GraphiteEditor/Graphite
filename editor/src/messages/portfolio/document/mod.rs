#[cfg(test)]
mod clipping_tests;
#[cfg(test)]
pub(crate) mod document_diff;
mod document_history;
mod document_message;
mod document_message_handler;
#[cfg(test)]
pub(crate) mod storage_tests;

pub mod data_panel;
pub mod graph_operation;
pub mod guides;
pub mod inspector;
pub mod navigation;
pub mod node_graph;
pub mod overlays;
pub mod resource;
pub mod rulers;
pub mod utility_types;
pub mod variables;

pub(crate) use document_history::DocumentHistory;
#[doc(inline)]
pub use document_message::{DocumentMessage, DocumentMessageDiscriminant};
#[doc(inline)]
pub use document_message_handler::{DocumentMessageContext, DocumentMessageHandler, SelectionParts};
