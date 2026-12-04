use super::*;
use graphene_compiler::description::{CompileMetadataDescription, ImplementationDescription, InputDescription, NodeDescription, TypeDescription};
use graphene_compiler::ids::{Link, NetworkId, NetworkLocation, NodeId};

const DEFINITION: NetworkLocation = NetworkLocation::Definition(NetworkId(7));

fn node(implementation: ImplementationDescription) -> NodeDescription {
	NodeDescription {
		implementation,
		inputs: Vec::new(),
		call_argument: TypeDescription::Concrete("Context".to_string()),
		visible: true,
		compile_metadata: CompileMetadataDescription::default(),
	}
}

fn link_network(workspace: &mut Workspace, linking: u64, target: u64, network: NetworkLocation) {
	let link = Link {
		document: DocumentId(target),
		network,
	};
	let linked = node(ImplementationDescription::Linked(link));
	workspace
		.edit_document(DocumentId(linking), |sink| sink.add_node(NetworkLocation::Root, NodeId(target), linked))
		.unwrap();
}

fn link_to(workspace: &mut Workspace, linking: u64, target: u64) {
	link_network(workspace, linking, target, NetworkLocation::Root);
}

fn add_proto_node(workspace: &mut Workspace, document: u64, network: NetworkLocation, id: u64, identifier: &str) {
	let proto_node = node(ImplementationDescription::ProtoNode(identifier.to_string()));
	workspace.edit_document(DocumentId(document), |sink| sink.add_node(network, NodeId(id), proto_node)).unwrap();
}

fn export_node(workspace: &mut Workspace, document: u64, network: NetworkLocation, node: u64) {
	let export = InputDescription::Node { node: NodeId(node), output: 0 };
	workspace.edit_document(DocumentId(document), |sink| sink.set_export(network, 0, Some(export))).unwrap();
}

fn position(order: &[DocumentId], id: u64) -> usize {
	order.iter().position(|&document| document == DocumentId(id)).unwrap()
}

fn root_hash(workspace: &mut Workspace, id: u64) -> ContentHash {
	workspace.refresh().document(DocumentId(id)).unwrap().root_hash()
}

#[test]
fn link_targets_refresh_before_their_linking_documents() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	link_to(&mut workspace, 2, 3);
	workspace.edit_document(DocumentId(3), |_| ());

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

#[test]
fn links_to_missing_documents_are_skipped() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);

	let order = workspace.refresh_order();

	assert_eq!(order, [DocumentId(1)]);
}

#[test]
fn editing_a_link_target_changes_its_linking_document() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 5, "First");
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 6, "Second");
	export_node(&mut workspace, 2, NetworkLocation::Root, 5);
	let original = root_hash(&mut workspace, 1);

	export_node(&mut workspace, 2, NetworkLocation::Root, 6);

	assert_ne!(root_hash(&mut workspace, 1), original);
}

#[test]
fn editing_a_linked_definition_changes_its_linking_document() {
	let mut workspace = Workspace::default();
	workspace.edit_document(DocumentId(2), |sink| sink.add_network(NetworkId(7))).unwrap();
	add_proto_node(&mut workspace, 2, DEFINITION, 5, "First");
	add_proto_node(&mut workspace, 2, DEFINITION, 6, "Second");
	export_node(&mut workspace, 2, DEFINITION, 5);
	link_network(&mut workspace, 1, 2, DEFINITION);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	let original = root_hash(&mut workspace, 1);

	export_node(&mut workspace, 2, DEFINITION, 6);

	assert_ne!(root_hash(&mut workspace, 1), original);
}

#[test]
fn removing_a_link_target_changes_its_linking_document() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 5, "First");
	export_node(&mut workspace, 2, NetworkLocation::Root, 5);
	let original = root_hash(&mut workspace, 1);

	workspace.remove_document(DocumentId(2));

	assert_ne!(root_hash(&mut workspace, 1), original);
}

#[test]
fn refreshing_without_edits_keeps_every_hash() {
	let mut workspace = Workspace::default();
	link_to(&mut workspace, 1, 2);
	export_node(&mut workspace, 1, NetworkLocation::Root, 2);
	add_proto_node(&mut workspace, 2, NetworkLocation::Root, 5, "First");
	export_node(&mut workspace, 2, NetworkLocation::Root, 5);
	let original = root_hash(&mut workspace, 1);

	assert_eq!(root_hash(&mut workspace, 1), original);
}
