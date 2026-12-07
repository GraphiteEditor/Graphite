use super::CompileCache;
use super::slots::{InstanceKey, InstancePathId, SlotCache, SlotKey};
use crate::ids::{DocumentId, NetworkLocation, NodeId};
use crate::ir::IrNodeId;
use crate::link::DocumentSnapshots;
use crate::store::{Implementation, Input};

struct LookupRoot<'a, Documents> {
	slots: &'a SlotCache,
	documents: &'a Documents,
}

impl<Documents> Clone for LookupRoot<'_, Documents> {
	fn clone(&self) -> Self {
		*self
	}
}

impl<Documents> Copy for LookupRoot<'_, Documents> {}

#[derive(Clone, Copy)]
struct InstanceAt {
	document: DocumentId,
	key: InstanceKey,
}

impl CompileCache {
	#[must_use]
	pub fn output_at(&self, documents: &impl DocumentSnapshots, root: DocumentId, document: DocumentId, path: &[NodeId], output: u32) -> Option<IrNodeId> {
		let lookup = self.lookup(documents, root)?;
		let (&node, network_path) = path.split_last()?;
		lookup.output(lookup.instance_at(document, network_path)?, node, output)
	}

	#[must_use]
	pub fn input_at(&self, documents: &impl DocumentSnapshots, root: DocumentId, document: DocumentId, path: &[NodeId], index: u32) -> Option<IrNodeId> {
		let lookup = self.lookup(documents, root)?;
		let (&node, network_path) = path.split_last()?;
		lookup.input(lookup.instance_at(document, network_path)?, node, index)
	}

	fn lookup<'a, Documents: DocumentSnapshots>(&'a self, documents: &'a Documents, root: DocumentId) -> Option<LookupRoot<'a, Documents>> {
		let slots = self.slots_by_root.get(&documents.snapshot(root)?.store_id())?;
		Some(LookupRoot { slots, documents })
	}
}

impl<Documents: DocumentSnapshots> LookupRoot<'_, Documents> {
	fn instance_at(self, document: DocumentId, network_path: &[NodeId]) -> Option<InstanceAt> {
		let root = InstanceAt {
			document,
			key: InstanceKey {
				store: self.documents.snapshot(document)?.store_id(),
				path: InstancePathId::ROOT,
				location: NetworkLocation::Root,
			},
		};
		network_path.iter().try_fold(root, |parent, &node| self.child(parent, node))
	}

	fn child(self, parent: InstanceAt, node: NodeId) -> Option<InstanceAt> {
		let snapshot = self.documents.snapshot(parent.document)?;
		let child_path = self.slots.child(parent.key.path, node);

		match snapshot.node(parent.key.location, node)?.implementation {
			Implementation::ProtoNode(_) => None,
			Implementation::Network(definition) => Some(InstanceAt {
				document: parent.document,
				key: InstanceKey {
					path: child_path?,
					location: NetworkLocation::Definition(definition),
					..parent.key
				},
			}),
			Implementation::Linked { link, transparent } => Some(InstanceAt {
				document: link.document,
				key: InstanceKey {
					store: self.documents.snapshot(link.document)?.store_id(),
					path: if transparent { parent.key.path } else { child_path? },
					location: link.network,
				},
			}),
		}
	}

	fn output(self, instance: InstanceAt, node: NodeId, output: u32) -> Option<IrNodeId> {
		self.slots.outputs(SlotKey { instance: instance.key, node })?.get(output).ok()?
	}

	fn input(self, instance: InstanceAt, node: NodeId, index: u32) -> Option<IrNodeId> {
		let snapshot = self.documents.snapshot(instance.document)?;
		match *snapshot.node(instance.key.location, node)?.inputs.get(index as usize)? {
			Input::Node { node, output } => self.output(instance, node, output),
			Input::Import { index } => self.slots.imports(instance.key)?.get(index as usize).copied().flatten(),
			Input::Value(_) | Input::Scope(_) | Input::Reflection { .. } => {
				let child = self.child(instance, node)?;
				self.slots.imports(child.key)?.get(index as usize).copied().flatten()
			}
		}
	}
}
