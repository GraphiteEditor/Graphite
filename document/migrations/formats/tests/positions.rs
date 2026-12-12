//! The step to version 5 stores every node another node reads relative to its readers, appending the conversion to history as one interaction.

use common::frozen_payload;
use document_graph_storage::{
	AttributeDelta, Delta, Implementation, Network, Node, NodeId, NodeInput, PeerId, ROOT_NETWORK, Registry, RegistryDelta, ResourceId, Session, SessionState, UserId, rehash_deltas, to_value,
};
use migration_core::DocumentPayloads;
use migration_formats::v4;
use migration_runner::run_format_migrations;
use serde::{Deserialize, Serialize};

mod common;

const POSITION: &str = "ui::position";
const PEER: PeerId = PeerId(1);
const USER: UserId = UserId(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Position {
	Absolute([i32; 2]),
	Chain,
	Stack(u32),
	Relative([i32; 2]),
}

fn position_of(registry: &Registry, id: NodeId) -> Option<Position> {
	registry.node_instances.get(&id)?.attributes().get_typed(POSITION)
}

fn set_position(id: NodeId, position: Position) -> RegistryDelta {
	RegistryDelta::ChangeNodeAttribute {
		id,
		delta: AttributeDelta {
			key: POSITION.to_string(),
			value: Some(to_value(&position).unwrap()),
		},
	}
}

fn reading(read: NodeId) -> Node {
	let mut reader = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(1)), 2);
	reader.inputs_mut()[1].input = NodeInput::Node { id: read, index: 0 };
	reader
}

/// A node at `reader_position` reading a node stored at `read_position`, each added and placed as one interaction.
fn session_at_version_four(reader: NodeId, reader_position: Position, read: NodeId, read_position: Position) -> Session {
	let mut session = Session::with_identity(PEER, USER);
	let network = RegistryDelta::AddNetwork {
		id: ROOT_NETWORK,
		network: Network::default(),
	};

	let source = Node::new(ROOT_NETWORK, Implementation::ProtoNode(ResourceId::from(2)), 1);
	let interactions = [
		vec![network, RegistryDelta::AddNode { id: read, node: source }, set_position(read, read_position)],
		vec![RegistryDelta::AddNode { id: reader, node: reading(read) }, set_position(reader, reader_position)],
	];
	for operations in interactions {
		session.stage_computed_ops(operations).unwrap();
		let retired = session.retire_all().unwrap();
		session.mark_interaction_end(*retired.last().unwrap());
	}
	session
}

/// A layer at (30, 10) reading a node stored at the absolute position (23, 10).
fn version_four_session(layer: NodeId, read: NodeId) -> Session {
	session_at_version_four(layer, Position::Absolute([30, 10]), read, Position::Absolute([23, 10]))
}

/// Migrates `session` saved at version 4 to the latest version, then opens the result the way the load path does.
fn open_at_latest_version(session: &Session) -> (Session, Vec<Delta>) {
	let state = SessionState {
		peer_id: PEER,
		user_id: USER,
		head_rev: session.head_rev(),
		clock_counter: session.clock_counter(),
		..Default::default()
	};
	let mut document = DocumentPayloads {
		format_version: 4,
		registry: Some(frozen_payload::<v4::Registry>(session.retired_registry())),
		history: session.history().map(frozen_payload::<v4::Delta>).collect(),
		hot_log: session.hot_log().iter().map(frozen_payload::<v4::HotOp>).collect(),
		session: Some(frozen_payload::<v4::SessionState>(&state)),
		..Default::default()
	};

	let steps = migration_core::registered_format_migrations();
	let latest = steps.iter().map(|step| step.migrates_from() + 1).max().unwrap();
	run_format_migrations(&steps, &mut document, latest).unwrap();

	let mut history: Vec<Delta> = document.history.iter().map(|record| record.decode().unwrap()).collect();
	let revs = rehash_deltas(&mut history);
	let state: SessionState = document.session.unwrap().decode().unwrap();
	let head = state.head_rev.map(|rev| revs.get(&rev).copied().unwrap_or(rev));
	let registry: Registry = document.registry.unwrap().decode().unwrap();

	(Session::load(PEER, USER, registry, history.clone(), head, state.redo_stack, 0), history)
}

#[test]
fn a_read_node_becomes_relative_to_its_reader_where_it_was_drawn() {
	let (layer, read) = (NodeId(1), NodeId(2));
	let (migrated, _) = open_at_latest_version(&version_four_session(layer, read));

	assert_eq!(position_of(migrated.retired_registry(), read), Some(Position::Relative([-7, 0])));
	assert_eq!(position_of(migrated.retired_registry(), layer), Some(Position::Absolute([30, 10])));
}

#[test]
fn replaying_the_migrated_history_reaches_the_migrated_registry() {
	let (layer, read) = (NodeId(1), NodeId(2));
	let (migrated, history) = open_at_latest_version(&version_four_session(layer, read));

	let replayed = Session::replay_from_history(PEER, USER, history, 0).unwrap();
	for id in [layer, read] {
		assert_eq!(position_of(replayed.retired_registry(), id), position_of(migrated.retired_registry(), id));
	}
}

#[test]
fn undo_takes_back_the_conversion_as_one_interaction() {
	let (layer, read) = (NodeId(1), NodeId(2));
	let (mut migrated, _) = open_at_latest_version(&version_four_session(layer, read));

	migrated.undo().unwrap();

	assert_eq!(position_of(migrated.retired_registry(), read), Some(Position::Absolute([23, 10])));
	assert!(migrated.retired_registry().node_instances.contains_key(&layer), "the undo should stop at the conversion");
}

#[test]
fn a_node_read_by_an_unread_chain_node_is_placed_from_where_that_node_was_drawn() {
	let (chained, read) = (NodeId(1), NodeId(2));
	let (migrated, _) = open_at_latest_version(&session_at_version_four(chained, Position::Chain, read, Position::Absolute([-7, 0])));

	assert_eq!(position_of(migrated.retired_registry(), chained), Some(Position::Absolute([0, 0])));
	assert_eq!(position_of(migrated.retired_registry(), read), Some(Position::Relative([-7, 0])));
}

#[test]
fn a_document_with_pending_edits_keeps_its_absolute_positions() {
	let (layer, read) = (NodeId(1), NodeId(2));
	let mut session = version_four_session(layer, read);
	session.stage_computed_ops(vec![set_position(layer, Position::Absolute([40, 10]))]).unwrap();

	let (migrated, _) = open_at_latest_version(&session);

	assert_eq!(position_of(migrated.retired_registry(), read), Some(Position::Absolute([23, 10])));
}
