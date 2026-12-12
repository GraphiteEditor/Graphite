//! Lays out a node graph on a grid from the placements its nodes store, and moves its nodes the way dragging them in the node graph does.

#![warn(clippy::pedantic)]

mod chains;
mod connections;
mod contour;
mod drag;
mod fitting;
mod forest;
mod graph;
mod groups;
mod layout;
mod per_node;
mod rect;
mod room;
mod stored_at;

pub use chains::snaps_into_chain;
pub use drag::{Drag, DragStyle, OnContact};
pub use graph::{CHAIN_WIDTH, Clearing, Graph, Node, NodeIndex, NodeKind, Placement, Wire};
pub use layout::{Layout, NodeLayout};
pub use rect::Rect;
pub use room::with_room_made_below;
pub use stored_at::with_nodes_stored_at;
