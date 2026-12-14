use super::CompileCache;
use super::slots::{InstanceKey, InstancePathId, SlotCache, SlotKey};
use crate::ids::{DocumentId, NetworkLocation, NodeId};
use crate::ir::IrNodeId;
use crate::link::DocumentSnapshots;
use crate::store::Implementation;
use rustc_hash::FxHashMap;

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

	#[must_use]
	pub fn proto_paths(&self, documents: &impl DocumentSnapshots, root: DocumentId, document: DocumentId) -> FxHashMap<IrNodeId, Vec<Box<[NodeId]>>> {
		let mut paths: FxHashMap<IrNodeId, Vec<Box<[NodeId]>>> = FxHashMap::default();
		let (Some(lookup), Some(snapshot)) = (self.lookup(documents, root), documents.snapshot(document)) else {
			return paths;
		};

		for (key, outputs) in lookup.slots.all_outputs().filter(|(key, _)| key.instance.store == snapshot.store_id()) {
			let location = key.instance.location;
			let is_proto = snapshot.node(location, key.node).is_some_and(|node| matches!(node.implementation, Implementation::ProtoNode(_)));
			let (true, Ok(Some(output)), Some(mut path)) = (is_proto, outputs.get(0), lookup.slots.path(key.instance.path)) else {
				continue;
			};

			if !snapshot.collapses_paths(location) {
				path.push(key.node);
			}
			paths.entry(output).or_default().push(path.into_boxed_slice());
		}
		paths
	}

	#[must_use]
	pub fn inputs(&self, node: IrNodeId) -> &[IrNodeId] {
		let arena = self.builder.arena();
		arena.get(node).map_or(&[], |node| arena.inputs(node))
	}

	#[must_use]
	pub fn context_dependencies(&self, node: IrNodeId) -> Option<impl Iterator<Item = &str>> {
		let features = self.context_analysis.analyzed(node)?.dependencies.features;
		Some(self.registry.feature_names.names(features))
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
		self.slots.inputs(SlotKey { instance: instance.key, node })?.get(index as usize).copied().flatten()
	}
}
