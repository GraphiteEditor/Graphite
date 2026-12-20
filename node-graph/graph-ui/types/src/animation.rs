use crate::highlights::ConnectorKey;
use crate::network_connector::NetworkConnectorKey;
use crate::wire::{InputKey, OutputKey};
use core_types::uuid::NodeId;
use dyn_any::{DynAny, StaticType, StaticTypeSized};
use glam::DVec2;
use graphene_hash::CacheHash;
use std::collections::BTreeMap;
use std::ops::{Add, Mul, Sub};

pub const GROW_DURATION: f64 = 100.;
pub const REVEAL_DURATION: f64 = 200.;
const GLIDE_TIME_CONSTANT: f64 = 30.;
const GLIDE_END_DISTANCE: f64 = 0.5;
const EASE: [f64; 4] = [0.25, 0.1, 0.25, 1.];
const EASE_STEPS: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, CacheHash)]
pub struct Animation<T> {
	pub from: T,
	pub to: T,
	pub start: f64,
	pub end: f64,
}

unsafe impl<T: StaticTypeSized> StaticType for Animation<T> {
	type Static = Animation<T::Static>;
}

#[derive(Clone, Copy, Debug)]
pub enum Curve {
	Glide,
	Ease,
}

impl<T: Copy + Add<Output = T> + Sub<Output = T> + Mul<f64, Output = T>> Animation<T> {
	pub fn at(&self, time: f64, curve: Curve) -> T {
		if time >= self.end {
			return self.to;
		}
		if time <= self.start {
			return self.from;
		}
		let duration = self.end - self.start;
		let fraction = (time - self.start) / duration;
		let progress = match curve {
			Curve::Glide => {
				let rate = duration / GLIDE_TIME_CONSTANT;
				(1. - (-rate * fraction).exp()) / (1. - (-rate).exp())
			}
			Curve::Ease => ease(fraction),
		};
		self.from + (self.to - self.from) * progress
	}
}

impl Animation<DVec2> {
	pub fn glide(from: DVec2, start: f64) -> Option<Self> {
		let distance = from.length();
		(distance > GLIDE_END_DISTANCE).then(|| Self {
			from,
			to: DVec2::ZERO,
			start,
			end: start + GLIDE_TIME_CONSTANT * (distance / GLIDE_END_DISTANCE).ln(),
		})
	}
}

fn ease(fraction: f64) -> f64 {
	let [x1, y1, x2, y2] = EASE;
	let bezier = |s: f64, first: f64, second: f64| 3. * (1. - s) * (1. - s) * s * first + 3. * (1. - s) * s * s * second + s * s * s;
	let [mut low, mut high] = [0., 1.];
	for _ in 0..EASE_STEPS {
		let middle = (low + high) / 2.;
		if bezier(middle, x1, x2) < fraction {
			low = middle;
		} else {
			high = middle;
		}
	}
	bezier((low + high) / 2., y1, y2)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, CacheHash)]
pub enum Glided {
	Node(NodeId),
	Imports,
	Exports,
}

impl From<NodeId> for Glided {
	fn from(node: NodeId) -> Self {
		Self::Node(node)
	}
}

impl From<OutputKey> for Glided {
	fn from(output: OutputKey) -> Self {
		match output {
			OutputKey::Node { node, .. } => Self::Node(node),
			OutputKey::Import(_) => Self::Imports,
		}
	}
}

impl From<InputKey> for Glided {
	fn from(input: InputKey) -> Self {
		match input {
			InputKey::Node { node, .. } => Self::Node(node),
			InputKey::Export(_) => Self::Exports,
		}
	}
}

impl From<NetworkConnectorKey> for Glided {
	fn from(key: NetworkConnectorKey) -> Self {
		match key {
			NetworkConnectorKey::Import(_) => Self::Imports,
			NetworkConnectorKey::Export(_) => Self::Exports,
		}
	}
}

impl From<ConnectorKey> for Glided {
	fn from(key: ConnectorKey) -> Self {
		match key {
			ConnectorKey::Input(input) => input.into(),
			ConnectorKey::Output(output) => output.into(),
		}
	}
}

#[derive(Clone, Debug, Default, PartialEq, CacheHash, DynAny)]
pub struct Glides {
	pub rows: BTreeMap<Glided, Animation<DVec2>>,
}

impl Glides {
	pub fn offset(&self, row: impl Into<Glided>, time: f64) -> DVec2 {
		self.rows.get(&row.into()).map_or(DVec2::ZERO, |glide| glide.at(time, Curve::Glide))
	}
}
