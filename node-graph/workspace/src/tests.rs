use super::*;
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, TypeDescription};
use graphene_compiler::ids::{Link, NetworkLocation, NodeId};
use graphene_compiler::sink::GraphSink;

fn node(implementation: ImplementationDescription) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs: Vec::new(),
		call_argument: TypeDescription::Concrete("Context".to_string()),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn link_to(workspace: &mut Workspace, linking: u64, target: u64) {
	let link = Link {
		document: DocumentId(target),
		network: NetworkLocation::Root,
	};
	let linked = node(ImplementationDescription::Linked(link));
	workspace.document_mut(DocumentId(linking)).add_node(NetworkLocation::Root, NodeId(target), linked).unwrap();
}

fn add_proto_node(workspace: &mut Workspace, document: u64, id: u64, identifier: &str) {
	let proto_node = node(ImplementationDescription::ProtoNode(identifier.to_string()));
	workspace.document_mut(DocumentId(document)).add_node(NetworkLocation::Root, NodeId(id), proto_node).unwrap();
}

fn position(order: &[DocumentId], id: u64) -> usize {
	order.iter().position(|&document| document == DocumentId(id)).unwrap()
}

#[test]
fn link_targets_refresh_before_their_linking_documents() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	link_to(&mut workspace, 2, 3);
	workspace.document_mut(DocumentId(3));

	let order = workspace.refresh_order();

	assert!(position(&order, 3) < position(&order, 2));
	assert!(position(&order, 2) < position(&order, 1));
}

#[test]
fn documents_linking_each_other_each_refresh_once() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	link_to(&mut workspace, 2, 1);

	let order = workspace.refresh_order();

	assert_eq!(order.len(), 2);
}

fn root_hash(workspace: &mut Workspace, id: u64) -> ContentHash {
	workspace.refresh().document(DocumentId(id)).unwrap().root_hash()
}

fn export_node(workspace: &mut Workspace, document: u64, node: u64) {
	let store = workspace.document_mut(DocumentId(document));
	store.set_export(NetworkLocation::Root, 0, Some(InputDescription::Node { node: NodeId(node), output: 0 })).unwrap();
}

#[test]
fn editing_a_link_target_changes_its_linking_document() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, 2);
	add_proto_node(&mut workspace, 2, 5, "First");
	add_proto_node(&mut workspace, 2, 6, "Second");
	export_node(&mut workspace, 2, 5);
	let original = root_hash(&mut workspace, 1);

	export_node(&mut workspace, 2, 6);

	assert_ne!(root_hash(&mut workspace, 1), original);
}

#[test]
fn refreshing_without_edits_keeps_every_hash() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, 2);
	add_proto_node(&mut workspace, 2, 5, "First");
	export_node(&mut workspace, 2, 5);
	let original = root_hash(&mut workspace, 1);

	assert_eq!(root_hash(&mut workspace, 1), original);
}

#[test]
fn links_to_missing_documents_are_skipped() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);

	let order = workspace.refresh_order();

	assert_eq!(order, [DocumentId(1)]);
}
