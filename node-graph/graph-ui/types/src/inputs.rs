use crate::animation::{Animation, Glides};
use crate::error_badge::ErrorBadge;
use crate::highlights::Highlights;
use crate::network_connector::{NetworkConnector, NetworkConnectorKind};
use crate::replicated_map::ReplicatedMap;
use crate::scene::Rows;
use crate::wire::{WireInProgress, WireStyle};
use core_types::list::Item;
use core_types::registry::Any;
use core_types::uuid::NodeId;
use core_types::{ProtoNodeIdentifier, Type, item};
use glam::DVec2;
use graphene_hash::CacheHash;
use graphic_types::Graphic;
use std::collections::BTreeMap;
use std::sync::Arc;

pub const SETTLED: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-settled");
pub const MOVING: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-moving");
pub const NETWORK_CONNECTORS: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-network-connectors");
pub const ERRORS: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-errors");
pub const THUMBNAILS: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-thumbnails");
pub const WIRE_IN_PROGRESS: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-wire-in-progress");
pub const REORDER_BAR: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-reorder-bar");
pub const BOX_SELECTION: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-box-selection");
pub const FADE_ARTWORK: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-fade-artwork");
pub const WIRE_STYLE: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-wire-style");
pub const HIGHLIGHTS: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-highlights");
pub const GLIDES: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-glides");
pub const REVEAL: ProtoNodeIdentifier = ProtoNodeIdentifier::new("graph-ui-reveal");

pub type Thumbnails = Arc<BTreeMap<NodeId, Graphic>>;

macro_rules! tagged_graph_ui_value {
	($($identifier:ident($ty:ty)),* $(,)?) => {
		#[derive(Clone, Debug, PartialEq, CacheHash)]
		pub enum TaggedGraphUiValue {
			$($identifier($ty),)*
		}

		impl TaggedGraphUiValue {
			pub fn to_dynany(self) -> Any {
				match self {
					$(Self::$identifier(x) => Box::new(Item::new_from_element(x)),)*
				}
			}

			pub fn to_any(self) -> Arc<dyn std::any::Any + Send + Sync> {
				match self {
					$(Self::$identifier(x) => Arc::new(Item::new_from_element(x)),)*
				}
			}

			pub fn ty(&self) -> Type {
				match self {
					$(Self::$identifier(_) => item!($ty),)*
				}
			}
		}
	};
}

tagged_graph_ui_value! {
	Rows(Rows),
	NetworkConnectors(ReplicatedMap<NetworkConnector>),
	Errors(ReplicatedMap<ErrorBadge>),
	Thumbnails(Thumbnails),
	WireInProgress(Option<WireInProgress>),
	ReorderBar(Option<(NetworkConnectorKind, DVec2)>),
	BoxSelection(Option<[DVec2; 2]>),
	FadeArtwork(f64),
	WireStyle(WireStyle),
	Highlights(Highlights),
	Glides(Glides),
	Reveal(Option<Animation<f64>>),
}
