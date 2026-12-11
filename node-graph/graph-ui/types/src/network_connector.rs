use crate::card::Connector;
use crate::geometry::WireEnd;
use crate::metrics::{BORDER_WIDTH, EXPORT_NAME_INSET, GRID_SIZE, IMPORT_NAME_INSET, INPUT_CONNECTOR_OFFSET, NETWORK_CONNECTOR_NAME_RAISE, NETWORK_CONNECTOR_SEPARATOR_OVERHANG, REORDER_BAR_SIZE};
use crate::replicated_map::Keyed;
use dyn_any::DynAny;
use glam::{DVec2, IVec2};
use graphene_hash::CacheHash;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, CacheHash, DynAny)]
pub enum NetworkConnectorKind {
	Import,
	Export,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, CacheHash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum NetworkConnectorKey {
	Import(usize),
	Export(usize),
}

impl NetworkConnectorKey {
	pub fn new(kind: NetworkConnectorKind, index: usize) -> Self {
		match kind {
			NetworkConnectorKind::Import => Self::Import(index),
			NetworkConnectorKind::Export => Self::Export(index),
		}
	}

	pub fn kind(self) -> NetworkConnectorKind {
		match self {
			Self::Import(_) => NetworkConnectorKind::Import,
			Self::Export(_) => NetworkConnectorKind::Export,
		}
	}

	pub fn index(self) -> usize {
		match self {
			Self::Import(index) | Self::Export(index) => index,
		}
	}
}

#[derive(Clone, Debug, PartialEq, CacheHash)]
pub struct NetworkConnector {
	pub key: NetworkConnectorKey,
	pub position: IVec2,
	pub connector: Option<Connector>,
	pub editable: bool,
	pub renaming: bool,
}

impl Keyed for NetworkConnector {
	type Key = NetworkConnectorKey;

	fn key(&self) -> NetworkConnectorKey {
		self.key
	}
}

impl NetworkConnector {
	pub fn anchor(&self) -> DVec2 {
		self.position.as_dvec2()
	}

	pub(crate) fn wire_end(&self) -> Option<WireEnd> {
		let position = self.anchor();
		self.connector.is_some().then_some(WireEnd { position, vertical: false })
	}

	pub fn connector_top_left(&self) -> DVec2 {
		self.anchor() + INPUT_CONNECTOR_OFFSET
	}

	pub fn name_box(&self, width: f64) -> [DVec2; 2] {
		network_connector_name_box(self.key.kind(), self.anchor(), width).map(|corner| corner - DVec2::Y * NETWORK_CONNECTOR_NAME_RAISE)
	}

	pub fn separator(&self, name_width: f64) -> [DVec2; 2] {
		let [name_min, name_max] = self.name_box(name_width);
		let toward_the_line = if self.key.index() == 0 { GRID_SIZE } else { -GRID_SIZE };
		let top = self.anchor().y + toward_the_line - BORDER_WIDTH;
		[
			DVec2::new(name_min.x - NETWORK_CONNECTOR_SEPARATOR_OVERHANG, top),
			DVec2::new(name_max.x + NETWORK_CONNECTOR_SEPARATOR_OVERHANG, top + BORDER_WIDTH),
		]
	}
}

pub fn reorder_bar(kind: NetworkConnectorKind, anchor: DVec2) -> [DVec2; 2] {
	let left = match kind {
		NetworkConnectorKind::Import => anchor.x - IMPORT_NAME_INSET - REORDER_BAR_SIZE.x,
		NetworkConnectorKind::Export => anchor.x + EXPORT_NAME_INSET,
	};
	let top_left = DVec2::new(left, anchor.y - GRID_SIZE / 2.);
	[top_left, top_left + REORDER_BAR_SIZE]
}

pub fn network_connector_name_box(kind: NetworkConnectorKind, anchor: DVec2, width: f64) -> [DVec2; 2] {
	let left = match kind {
		NetworkConnectorKind::Import => anchor.x - IMPORT_NAME_INSET - width,
		NetworkConnectorKind::Export => anchor.x + EXPORT_NAME_INSET,
	};
	let top_left = DVec2::new(left, anchor.y - GRID_SIZE / 2.);
	[top_left, top_left + DVec2::new(width, GRID_SIZE)]
}

pub fn network_connector_row_offset(index: usize) -> f64 {
	let rows = if index == 0 { 0 } else { index + 1 };
	rows as f64 * GRID_SIZE
}
