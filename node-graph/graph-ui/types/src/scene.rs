use crate::card::Card;
use crate::dot::Dot;
use crate::error_badge::ErrorBadge;
use crate::layer::Layer;
use crate::network_connector::NetworkConnector;
use crate::placed::Placed;
use crate::replicated_map::{ReplicatedMap, ReplicatedMapDelta, ReplicatedMapEdit};
use crate::wire::Wire;
use dyn_any::DynAny;
use graphene_hash::CacheHash;

#[derive(Clone, Debug, Default, PartialEq, CacheHash, DynAny)]
pub struct Rows {
	pub cards: ReplicatedMap<Placed<Card>>,
	pub layers: ReplicatedMap<Placed<Layer>>,
	pub dots: ReplicatedMap<Placed<Dot>>,
	pub wires: ReplicatedMap<Wire>,
}

impl Rows {
	fn edit(self) -> RowsEdit {
		RowsEdit {
			cards: self.cards.edit(),
			layers: self.layers.edit(),
			dots: self.dots.edit(),
			wires: self.wires.edit(),
		}
	}

	fn apply(&mut self, delta: RowsDelta) {
		self.cards.apply(delta.cards);
		self.layers.apply(delta.layers);
		self.dots.apply(delta.dots);
		self.wires.apply(delta.wires);
	}
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GraphUiScene {
	settled: Rows,
	moving: Rows,
	network_connectors: ReplicatedMap<NetworkConnector>,
	errors: ReplicatedMap<ErrorBadge>,
}

impl GraphUiScene {
	pub fn settled(&self) -> &Rows {
		&self.settled
	}

	pub fn moving(&self) -> &Rows {
		&self.moving
	}

	pub fn network_connectors(&self) -> &ReplicatedMap<NetworkConnector> {
		&self.network_connectors
	}

	pub fn errors(&self) -> &ReplicatedMap<ErrorBadge> {
		&self.errors
	}

	pub fn edit(self) -> GraphUiSceneEdit {
		GraphUiSceneEdit {
			settled: self.settled.edit(),
			moving: self.moving.edit(),
			network_connectors: self.network_connectors.edit(),
			errors: self.errors.edit(),
		}
	}

	pub fn apply(&mut self, delta: GraphUiSceneDelta) {
		self.settled.apply(delta.settled);
		self.moving.apply(delta.moving);
		self.network_connectors.apply(delta.network_connectors);
		self.errors.apply(delta.errors);
	}
}

pub struct RowsEdit {
	pub cards: ReplicatedMapEdit<Placed<Card>>,
	pub layers: ReplicatedMapEdit<Placed<Layer>>,
	pub dots: ReplicatedMapEdit<Placed<Dot>>,
	pub wires: ReplicatedMapEdit<Wire>,
}

impl RowsEdit {
	fn finish(self) -> (Rows, RowsDelta) {
		let (cards, card_deltas) = self.cards.finish();
		let (layers, layer_deltas) = self.layers.finish();
		let (dots, dot_deltas) = self.dots.finish();
		let (wires, wire_deltas) = self.wires.finish();
		(
			Rows { cards, layers, dots, wires },
			RowsDelta {
				cards: card_deltas,
				layers: layer_deltas,
				dots: dot_deltas,
				wires: wire_deltas,
			},
		)
	}
}

pub struct GraphUiSceneEdit {
	pub settled: RowsEdit,
	pub moving: RowsEdit,
	pub network_connectors: ReplicatedMapEdit<NetworkConnector>,
	pub errors: ReplicatedMapEdit<ErrorBadge>,
}

impl GraphUiSceneEdit {
	pub fn finish(self) -> (GraphUiScene, GraphUiSceneDelta) {
		let (settled, settled_delta) = self.settled.finish();
		let (moving, moving_delta) = self.moving.finish();
		let (network_connectors, network_connector_deltas) = self.network_connectors.finish();
		let (errors, error_deltas) = self.errors.finish();
		(
			GraphUiScene {
				settled,
				moving,
				network_connectors,
				errors,
			},
			GraphUiSceneDelta {
				settled: settled_delta,
				moving: moving_delta,
				network_connectors: network_connector_deltas,
				errors: error_deltas,
			},
		)
	}
}

#[derive(Debug)]
struct RowsDelta {
	cards: Vec<ReplicatedMapDelta<Placed<Card>>>,
	layers: Vec<ReplicatedMapDelta<Placed<Layer>>>,
	dots: Vec<ReplicatedMapDelta<Placed<Dot>>>,
	wires: Vec<ReplicatedMapDelta<Wire>>,
}

impl RowsDelta {
	fn is_empty(&self) -> bool {
		self.cards.is_empty() && self.layers.is_empty() && self.dots.is_empty() && self.wires.is_empty()
	}
}

#[derive(Debug)]
pub struct GraphUiSceneDelta {
	settled: RowsDelta,
	moving: RowsDelta,
	network_connectors: Vec<ReplicatedMapDelta<NetworkConnector>>,
	errors: Vec<ReplicatedMapDelta<ErrorBadge>>,
}

impl GraphUiSceneDelta {
	pub fn is_empty(&self) -> bool {
		self.settled.is_empty() && self.moving.is_empty() && self.network_connectors.is_empty() && self.errors.is_empty()
	}
}
