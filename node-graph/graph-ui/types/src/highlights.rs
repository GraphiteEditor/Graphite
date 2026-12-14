use crate::animation::{Animation, Curve};
use crate::layer::LayerButton;
use crate::wire::{InputKey, OutputKey};
use core_types::uuid::NodeId;
use dyn_any::DynAny;
use graphene_hash::CacheHash;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, CacheHash)]
pub enum Highlight {
	#[default]
	None,
	Hovered,
	WireSource,
	WireTarget,
}

impl Highlight {
	pub fn is_grown(self) -> bool {
		matches!(self, Self::Hovered | Self::WireTarget)
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, CacheHash)]
pub enum ConnectorKey {
	Input(InputKey),
	Output(OutputKey),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, CacheHash)]
pub enum NodePart {
	Dot(NodeId),
	DotOutput(NodeId),
	Visibility(NodeId),
	Lock(NodeId),
	Grip(NodeId),
	ErrorBadge(NodeId),
}

#[derive(Clone, Debug, Default, PartialEq, CacheHash, DynAny)]
pub struct Highlights {
	pub hovered_connector: Option<ConnectorKey>,
	pub dragged_from: Option<ConnectorKey>,
	pub snapped_to: Option<ConnectorKey>,
	pub hovered_part: Option<NodePart>,
	pub pressed_part: Option<NodePart>,
	pub clicked: bool,
	pub grows: BTreeMap<ConnectorKey, Animation<f64>>,
}

impl Highlights {
	pub fn dot(&self, dot: NodeId) -> [Highlight; 2] {
		let ends = [
			ConnectorKey::Input(InputKey::Node { node: dot, index: 0 }),
			ConnectorKey::Output(OutputKey::Node { node: dot, index: 0 }),
		];
		let body = if self.snapped_to.is_some_and(|key| ends.contains(&key)) {
			Highlight::WireTarget
		} else if [self.hovered_part, self.pressed_part].contains(&Some(NodePart::Dot(dot))) {
			Highlight::Hovered
		} else {
			Highlight::None
		};
		let output = if self.dragged_from.is_some_and(|key| ends.contains(&key)) {
			Highlight::WireSource
		} else if self.hovered_part == Some(NodePart::DotOutput(dot)) {
			Highlight::Hovered
		} else {
			Highlight::None
		};
		[body, output]
	}

	pub fn layer_button(&self, layer: NodeId) -> Option<LayerButton> {
		match self.hovered_part? {
			NodePart::Visibility(node) if node == layer => Some(LayerButton::Visibility),
			NodePart::Lock(node) if node == layer => Some(LayerButton::Lock),
			NodePart::Grip(node) if node == layer => Some(LayerButton::Grip),
			_ => None,
		}
	}

	pub fn connector(&self, key: ConnectorKey) -> Highlight {
		let key = Some(key);
		if key == self.snapped_to {
			Highlight::WireTarget
		} else if key == self.hovered_connector {
			Highlight::Hovered
		} else if key == self.dragged_from {
			Highlight::WireSource
		} else {
			Highlight::None
		}
	}

	pub fn connectors(&self) -> impl Iterator<Item = ConnectorKey> {
		[self.hovered_connector, self.dragged_from, self.snapped_to].into_iter().flatten().chain(self.grows.keys().copied())
	}

	pub fn grown(&self, key: ConnectorKey, time: f64) -> f64 {
		match self.grows.get(&key) {
			Some(grow) => grow.at(time, Curve::Ease),
			None if self.connector(key).is_grown() => 1.,
			None => 0.,
		}
	}

	pub fn badge_hovered(&self, badge: NodeId) -> bool {
		self.hovered_part == Some(NodePart::ErrorBadge(badge))
	}
}
