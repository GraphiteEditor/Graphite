use animation::{Animation, Glides};
use glam::{DAffine2, DVec2};
use highlights::Highlights;
use network_connector::NetworkConnectorKind;
use wire::{WireInProgress, WireStyle};

pub use inputs::TaggedGraphUiValue;

pub mod animation;
pub mod card;
pub mod dot;
pub mod error_badge;
pub mod geometry;
pub mod highlights;
pub mod inputs;
pub mod layer;
pub mod metrics;
pub mod network_connector;
pub mod placed;
pub mod replicated_map;
pub mod scene;
pub mod wire;

#[derive(Clone, Debug)]
pub struct GraphUiConfig {
	pub view: DAffine2,
	pub fade_artwork: f64,
	pub wire_in_progress: Option<WireInProgress>,
	pub reorder_bar: Option<(NetworkConnectorKind, DVec2)>,
	pub box_selection: Option<[DVec2; 2]>,
	pub highlights: Highlights,
	pub wire_style: WireStyle,
	pub glides: Glides,
	pub reveal: Option<Animation<f64>>,
}
