mod construction;

pub(crate) use construction::IrConstruction;

use super::output::{CompileError, CompileErrorKind};
use crate::description::Reflection;
use crate::ids::{DocumentId, IdentifierId, NetworkLocation, NodeId, TypeId, ValueCell, ValueRole, ValueSlot};
use crate::ir::IrNodeId;
use crate::store::Snapshot;

pub(crate) struct Passes<'a> {
	pub(crate) construction: IrConstruction<'a>,
	pub(crate) errors: Vec<CompileError>,
}

impl Passes<'_> {
	pub(crate) fn report(&mut self, document: DocumentId, network: NetworkLocation, reading_node: Option<NodeId>, kind: CompileErrorKind) {
		self.errors.push(CompileError {
			document,
			network,
			reading_node,
			kind,
		});
	}

	pub(crate) fn build_value(&mut self, snapshot: Snapshot, document: DocumentId, slot: ValueSlot, cell: ValueCell, role: ValueRole) -> Result<Option<IrNodeId>, CompileErrorKind> {
		self.construction.value(snapshot, document, slot, cell, role)
	}

	pub(crate) fn build_reflection(&mut self, snapshot: Snapshot, reflection: Reflection, ty: TypeId, path: Box<[NodeId]>) -> IrNodeId {
		self.construction.reflection(snapshot, reflection, ty, path)
	}

	pub(crate) fn build_proto(&mut self, snapshot: Snapshot, identifier: IdentifierId, inputs: &[Option<IrNodeId>]) -> Option<IrNodeId> {
		self.construction.proto(snapshot, identifier, inputs)
	}
}
