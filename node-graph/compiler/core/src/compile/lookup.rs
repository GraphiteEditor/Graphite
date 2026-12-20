use super::CompileCache;
use super::instance_tree::{InstancePathId, InstanceSegment, InstanceTarget, InstanceTree, LinkTransparency, ProtoInstance};
use super::lowering_cache::{InstanceKey, LoweringCache, LoweringKey};
use crate::description::PathReporting;
use crate::ids::{DocumentId, NetworkLocation, NodeId};
use crate::ir::IrNodeId;
use crate::link::DocumentSnapshots;
use crate::store::{Implementation, upstream_nodes};
use rustc_hash::{FxHashMap, FxHashSet};

struct LookupRoot<'a, Documents> {
	lowering_cache: &'a LoweringCache,
	instance_tree: &'a InstanceTree,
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
		lookup.output(lookup.instance_at(root, document, network_path)?, node, output)
	}

	#[must_use]
	pub fn input_at(&self, documents: &impl DocumentSnapshots, root: DocumentId, document: DocumentId, path: &[NodeId], index: u32) -> Option<IrNodeId> {
		let lookup = self.lookup(documents, root)?;
		let (&node, network_path) = path.split_last()?;
		lookup.input(lookup.instance_at(root, document, network_path)?, node, index)
	}

	#[must_use]
	pub fn has_proto_at(&self, documents: &impl DocumentSnapshots, root: DocumentId, document: DocumentId, path: &[NodeId]) -> bool {
		let Some(lookup) = self.lookup(documents, root) else { return false };
		let Some((&node, network_path)) = path.split_last() else { return false };
		let Some(instance) = lookup.instance_at(root, document, network_path) else { return false };
		let Some(snapshot) = documents.snapshot(instance.document) else { return false };

		match snapshot.node(instance.key.location, node).map(|node| node.implementation) {
			Some(Implementation::ProtoNode(_)) => lookup.output(instance, node, 0).is_some(),
			Some(Implementation::Network(definition)) => snapshot.path_reporting(NetworkLocation::Definition(definition)) == PathReporting::Collapsed,
			Some(Implementation::Linked { .. }) | None => false,
		}
	}

	#[must_use]
	pub fn proto_instances(&self, documents: &impl DocumentSnapshots, root: DocumentId, document: DocumentId) -> FxHashMap<IrNodeId, Vec<ProtoInstance>> {
		let mut found = FxHashMap::default();
		let Some(lookup) = self.lookup(documents, root) else { return found };
		let Some(root_instance) = lookup.root_instance(root) else { return found };

		let mut pending = vec![root_instance];
		while let Some(instance) = pending.pop() {
			lookup.collect_protos(instance, document, &mut found, &mut pending);
		}
		found
	}

	#[must_use]
	pub fn visible_path(&self, instance: InstancePathId, node: Option<NodeId>) -> Option<Vec<NodeId>> {
		self.instance_tree.visible_path(instance, node)
	}

	pub fn instance_ancestors(&self, instance: InstancePathId) -> impl Iterator<Item = InstanceSegment> + '_ {
		self.instance_tree.ancestors(instance)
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
		let lowering_cache = self.lowering_caches_by_root.get(&documents.snapshot(root)?.store_id())?;
		Some(LookupRoot {
			lowering_cache,
			instance_tree: &self.instance_tree,
			documents,
		})
	}
}

impl<Documents: DocumentSnapshots> LookupRoot<'_, Documents> {
	fn instance_at(self, root: DocumentId, document: DocumentId, network_path: &[NodeId]) -> Option<InstanceAt> {
		let root_instance = self.root_instance(root)?;
		let document_root = if document == root {
			root_instance
		} else {
			self.transparently_linked_root(root_instance, document)?
		};
		network_path.iter().try_fold(document_root, |parent, &node| self.child(parent, node))
	}

	fn root_instance(self, root: DocumentId) -> Option<InstanceAt> {
		let snapshot = self.documents.snapshot(root)?;
		let path = self.instance_tree.find_root(InstanceTarget::of(root, snapshot, NetworkLocation::Root))?;

		Some(InstanceAt {
			document: root,
			key: InstanceKey {
				store: snapshot.store_id(),
				path,
				location: NetworkLocation::Root,
			},
		})
	}

	fn transparently_linked_root(self, from: InstanceAt, document: DocumentId) -> Option<InstanceAt> {
		let snapshot = self.documents.snapshot(from.document)?;
		let network = snapshot.network(from.key.location)?;

		let transparent_links = network.nodes.iter().filter_map(|(&node, description)| match description.implementation {
			Implementation::Linked { transparent: true, .. } => Some(node),
			Implementation::Linked { transparent: false, .. } | Implementation::ProtoNode(_) | Implementation::Network(_) => None,
		});
		transparent_links.filter_map(|node| self.child(from, node)).find_map(|linked| {
			if linked.document == document && linked.key.location == NetworkLocation::Root {
				return Some(linked);
			}
			self.transparently_linked_root(linked, document)
		})
	}

	fn child(self, parent: InstanceAt, node: NodeId) -> Option<InstanceAt> {
		let snapshot = self.documents.snapshot(parent.document)?;
		let node_description = snapshot.node(parent.key.location, node).filter(|node| node.attributes.visible)?;
		let (document, location, transparency) = match node_description.implementation {
			Implementation::ProtoNode(_) => return None,
			Implementation::Network(definition) => (parent.document, NetworkLocation::Definition(definition), LinkTransparency::Opaque),
			Implementation::Linked { link, transparent } => (link.document, link.network, LinkTransparency::of_link(transparent)),
		};

		let target_snapshot = self.documents.snapshot(document)?;
		let target = InstanceTarget::of(document, target_snapshot, location);
		let path = self.instance_tree.find_child(parent.key.path, node, target, transparency)?;

		Some(InstanceAt {
			document,
			key: InstanceKey {
				store: target_snapshot.store_id(),
				path,
				location,
			},
		})
	}

	fn collect_protos(self, instance: InstanceAt, document: DocumentId, found: &mut FxHashMap<IrNodeId, Vec<ProtoInstance>>, pending: &mut Vec<InstanceAt>) {
		let Some(snapshot) = self.documents.snapshot(instance.document) else { return };
		let location = instance.key.location;
		let Some(network) = snapshot.network(location) else { return };

		let mut unvisited: Vec<NodeId> = upstream_nodes(&network.exports).chain(snapshot.injected_nodes(location)).collect();
		let mut visited = FxHashSet::default();
		while let Some(node_id) = unvisited.pop() {
			if !visited.insert(node_id) {
				continue;
			}
			let Some(node) = snapshot.node(location, node_id) else { continue };
			unvisited.extend(upstream_nodes(node.read_inputs()));

			match node.implementation {
				Implementation::ProtoNode(_) => {
					if instance.document == document
						&& let Some(output) = self.output(instance, node_id, 0)
					{
						let proto = ProtoInstance {
							instance: instance.key.path,
							node: node_id,
						};
						found.entry(output).or_default().push(proto);
					}
				}
				Implementation::Network(_) | Implementation::Linked { .. } => {
					if node.attributes.visible
						&& let Some(child) = self.child(instance, node_id)
					{
						pending.push(child);
					}
				}
			}
		}
	}

	fn output(self, instance: InstanceAt, node: NodeId, output: u32) -> Option<IrNodeId> {
		self.lowering_cache.outputs(LoweringKey { instance: instance.key, node })?.get(output).ok()?
	}

	fn input(self, instance: InstanceAt, node: NodeId, index: u32) -> Option<IrNodeId> {
		self.lowering_cache.inputs(LoweringKey { instance: instance.key, node })?.get(index as usize).copied().flatten()
	}
}
