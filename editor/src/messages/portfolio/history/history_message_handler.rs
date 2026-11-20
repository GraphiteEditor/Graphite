use super::changes::{ChangedArea, LayerChange, close_up_frame, tint_changes};
use super::utility_types::{DocumentCapture, HistoryBranch, HistoryDeltaRow, HistoryPanelState, HistoryProgressRow, HistoryRow, HistoryThumbnail, LineChange, Pixels};
use crate::messages::portfolio::document::DocumentMessageHandler;
use crate::messages::portfolio::document::node_graph::document_node_definitions::{DefinitionIdentifier, resolve_proto_node_definition};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::TransactionStatus;
use crate::messages::portfolio::sync::identity::{anonymous_name, user_color};
use crate::messages::portfolio::sync::now_ms;
use crate::messages::prelude::*;
use crate::node_graph_executor::NodeGraphExecutor;
use document_format::GddV1;
use document_graph_storage::attr::{delta as delta_attr, network as network_attr, node as node_attr, session as session_attr};
use document_graph_storage::{
	AttributeDelta, Declarations, Delta, HistoryMetadata, HotOp, HotOpId, Implementation, InputMetadataEntry, Node, NodeId, PeerId, Registry, RegistryDelta, Rev, Session, Subject, TimeStamp, UserId,
	Value, coarsen, rev_attr,
};
use glam::DVec2;
use graph_craft::ProtoNodeIdentifier;
use graph_craft::document::{DocumentNode, NodeId as GraphNodeId, NodeNetwork};
use peer_transport::RemotePeer;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};

#[derive(ExtractField)]
pub struct HistoryMessageContext<'a> {
	pub documents: &'a mut HashMap<DocumentId, DocumentMessageHandler>,
	pub active_document_id: Option<DocumentId>,
	pub panel_open: bool,
	pub executor: &'a NodeGraphExecutor,
}

/// Sends the History panel the active document's history and turns its actions into head moves.
#[derive(Debug, Default, ExtractField)]
pub struct HistoryMessageHandler {
	ticking: bool,
	expanded: BTreeSet<Rev>,
	limit: usize,
	following: Option<Rev>,
	/// The head last sent, to stop following a branch once the head moves.
	seen_head: Option<Rev>,
	last_sent: Option<u64>,
	/// Each document's steps as they looked once done, keyed by the stamp of their newest change.
	captures: HashMap<DocumentId, HashMap<TimeStamp, Capture>>,
	capture_in_flight: Option<(DocumentId, TimeStamp)>,
	/// Kept to ask for its close-up once the whole image is back.
	past_in_flight: Option<PastState>,
	failed_past_steps: HashSet<(DocumentId, TimeStamp)>,
	/// Part of the panel's fingerprint, so an arriving image sends the panel again.
	images_sent: u64,
}

/// A step's document as history folds it, for rendering a step that wasn't captured live.
#[derive(Debug)]
struct PastState {
	step: TimeStamp,
	network: NodeNetwork,
	layer_paths: Vec<Vec<GraphNodeId>>,
	container_layers: HashSet<GraphNodeId>,
}

/// What a captured step showed. The frontend keeps its images.
#[derive(Debug)]
struct Capture {
	frame: [DVec2; 2],
	layers: BTreeMap<GraphNodeId, CapturedLayer>,
	/// Kept by the newest captures only, for the next step's close-up to compare with.
	pixels: Option<Pixels>,
	has_close_up: bool,
	/// Rendered once the document shows this step with no tool mid-gesture.
	pending_close_up_frame: Option<[DVec2; 2]>,
	/// Increases with each capture, so the oldest is dropped first.
	sequence: u64,
}

#[derive(Debug, PartialEq)]
struct CapturedLayer {
	bounds: Option<[DVec2; 2]>,
	content_node: Option<GraphNodeId>,
	/// A group or artboard, which changes along with its children.
	is_container: bool,
}

/// How many interactions each request adds.
const PAGE: usize = 100;
/// As many as the frontend keeps images for.
const MAX_CAPTURES: usize = 300;
const MAX_CAPTURES_WITH_PIXELS: usize = 16;
/// How far back steps that weren't captured live are rendered from their past state.
const MAX_PAST_STEPS: usize = 24;

#[message_handler_data]
impl MessageHandler<HistoryMessage, HistoryMessageContext<'_>> for HistoryMessageHandler {
	/// Every change reaches the panel through the next `Tick`, which sends whenever the panel's inputs changed.
	fn process_message(&mut self, message: HistoryMessage, responses: &mut VecDeque<Message>, mut context: HistoryMessageContext) {
		match message {
			HistoryMessage::Refresh => {
				self.last_sent = None;
				if !self.ticking {
					self.ticking = true;
					responses.add(BroadcastMessage::SubscribeEvent {
						on: EventMessage::AnimationFrame,
						send: Box::new(HistoryMessage::Tick.into()),
					});
				}
			}
			HistoryMessage::Tick => {
				if context.panel_open {
					self.request_capture(&context);
					self.send(&context, responses);
				}
			}
			HistoryMessage::Captured { document_id, step, capture } => {
				if self.capture_in_flight == Some((document_id, step)) {
					self.capture_in_flight = None;
				}
				match capture {
					Some(capture) => self.receive_capture(document_id, step, *capture, &context, responses),
					None if self.past_in_flight.as_ref().is_some_and(|past| past.step == step) => {
						self.past_in_flight = None;
						self.failed_past_steps.insert((document_id, step));
					}
					None => {}
				}
			}
			HistoryMessage::Expand { id, expanded } => {
				if let Some(rev) = parse_rev(&id) {
					match expanded {
						true => self.expanded.insert(rev),
						false => self.expanded.remove(&rev),
					};
				}
			}
			HistoryMessage::LoadMore => self.limit = self.limit.max(PAGE) + PAGE,
			HistoryMessage::Follow { id } => self.following = id.as_deref().and_then(parse_rev),
			HistoryMessage::Preview { id } => responses.add(DocumentMessage::PreviewHistoryStep {
				rev: id.as_deref().and_then(parse_rev),
			}),
			HistoryMessage::RetirePending => {
				let Some(document) = context.active_document_id.and_then(|id| context.documents.get_mut(&id)) else {
					return;
				};
				if !document.is_in_session() && document.network_interface.transaction_status() == TransactionStatus::Finished {
					document.retire_storage_interaction();
				}
			}
			HistoryMessage::GoBack { id } => {
				let Some((gdd, rev)) = active_storage(&context).zip(parse_rev(&id)) else { return };
				responses.add(DocumentMessage::PreviewHistoryStep { rev: None });
				match place(gdd.session(), rev) {
					Some(Place::Undone(steps)) => (0..steps).for_each(|_| responses.add(DocumentMessage::Redo)),
					Some(Place::Line(0)) => {}
					Some(Place::Line(_)) => responses.add(DocumentMessage::ChangeHistoryLine { rev, change: LineChange::MoveHead }),
					None if gdd.session().delta(rev).is_some() => responses.add(DocumentMessage::ChangeHistoryLine { rev, change: LineChange::MoveHead }),
					None => log::warn!("The History panel went back to a step not in history"),
				}
			}
			HistoryMessage::RemoveStep { id } => {
				if let Some(rev) = parse_rev(&id) {
					responses.add(DocumentMessage::ChangeHistoryLine { rev, change: LineChange::Remove });
				}
			}
			HistoryMessage::BringBack { id } => {
				let Some((gdd, rev)) = active_storage(&context).zip(parse_rev(&id)) else { return };
				responses.add(DocumentMessage::PreviewHistoryStep { rev: None });
				match place(gdd.session(), rev) {
					Some(Place::Undone(steps)) => (0..steps).for_each(|_| responses.add(DocumentMessage::Redo)),
					Some(Place::Line(_)) => {}
					None => responses.add(DocumentMessage::ChangeHistoryLine { rev, change: LineChange::Restore }),
				}
			}
			HistoryMessage::Rename { id, label } => {
				let Some((gdd, rev)) = active_storage_mut(&mut context).zip(parse_rev(&id)) else { return };
				if let Err(error) = gdd.record(Subject::Rev(rev), rev_attr::LABEL, serde_json::Value::from(label.trim()), now_ms()) {
					log::warn!("Naming the step failed: {error}");
				}
			}
			HistoryMessage::Tag { id, tag, on } => {
				let tag = tag.trim();
				let Some((gdd, rev)) = active_storage_mut(&mut context).zip(parse_rev(&id)).filter(|_| !tag.is_empty()) else {
					return;
				};
				if let Err(error) = gdd.record(Subject::Rev(rev), &format!("{}{tag}", rev_attr::TAG_PREFIX), serde_json::Value::Bool(on), now_ms()) {
					log::warn!("Tagging the step failed: {error}");
				}
			}
		}
	}

	advertise_actions!(HistoryMessageDiscriminant;);
}

impl HistoryMessageHandler {
	/// Captures the step the document shows, then its close-up, live while no tool is mid-gesture and no past step is
	/// previewed. Otherwise renders earlier steps that weren't captured from their past state. One capture is in flight at a time.
	fn request_capture(&mut self, context: &HistoryMessageContext) {
		self.captures.retain(|id, _| context.documents.contains_key(id));
		let Some(document_id) = context.active_document_id else { return };
		let Some(document) = context.documents.get(&document_id) else { return };
		if self.capture_in_flight.is_some() || document.network_interface.transaction_status() != TransactionStatus::Finished {
			return;
		}
		let Some(step) = document.storage().and_then(|gdd| shown_step_stamp(gdd.session())) else { return };

		let existing = self.captures.get(&document_id).and_then(|captures| captures.get(&step));
		let needs_live_capture = existing.is_none_or(|existing| !existing.has_close_up && existing.pending_close_up_frame.is_some());
		let shows_current_step = document.previewed_history_step().is_none();
		if shows_current_step && needs_live_capture {
			let close_up_frame = existing.and_then(|existing| existing.pending_close_up_frame);
			if context.executor.submit_document_capture(document, document_id, step, close_up_frame) {
				self.capture_in_flight = Some((document_id, step));
			}
			return;
		}

		self.request_past_capture(document_id, document, context.executor);
	}

	/// Renders the oldest of the recent steps without a capture, so each close-up has the step before it to compare with.
	fn request_past_capture(&mut self, document_id: DocumentId, document: &DocumentMessageHandler, executor: &NodeGraphExecutor) {
		let Some(gdd) = document.storage() else { return };
		let captures = self.captures.get(&document_id);
		let uncaptured = recent_steps(gdd.session(), MAX_PAST_STEPS)
			.into_iter()
			.rev()
			.find(|&(_, step)| captures.is_none_or(|captures| !captures.contains_key(&step)) && !self.failed_past_steps.contains(&(document_id, step)));
		let Some((rev, step)) = uncaptured else { return };

		let Some(past) = past_state(gdd, document.declarations(), rev, step) else {
			self.failed_past_steps.insert((document_id, step));
			return;
		};
		if executor.submit_past_capture(document_id, step, past.network.clone(), &past.layer_paths, None) {
			self.capture_in_flight = Some((document_id, step));
			self.past_in_flight = Some(past);
		}
	}

	/// Keeps a capture that still shows its step and sends its image. When the step before kept its pixels, the area that
	/// changed is rendered close up next, at once for a past state and for the document once it is idle again.
	fn receive_capture(&mut self, document_id: DocumentId, step: TimeStamp, capture: DocumentCapture, context: &HistoryMessageContext, responses: &mut VecDeque<Message>) {
		let Some(document) = context.documents.get(&document_id) else { return };
		let Some(session) = document.storage().map(GddV1::session) else { return };
		let past = self.past_in_flight.take_if(|past| past.step == step);
		if past.is_none() && shown_step_stamp(session) != Some(step) {
			return;
		}

		let captures = self.captures.entry(document_id).or_default();
		let before = previous_step_stamp(session, step)
			.and_then(|parent| captures.get(&parent))
			.and_then(|before| Some((before, before.pixels.as_ref()?)));

		if let Some(existing) = captures.get(&step) {
			let tinted = before.zip(capture.close_up).map(|((before, before_pixels), (close_up_frame, close_up))| {
				let areas = changed_areas(&before.layers, &existing.layers);
				tint_changes(&close_up, close_up_frame, before_pixels, before.frame, &areas)
			});
			if let Some(existing) = captures.get_mut(&step) {
				existing.pending_close_up_frame = None;
				existing.has_close_up = tinted.is_some();
			}

			let Some(tinted) = tinted else { return };
			responses.add(pixels_message(close_up_image_id(step), tinted));
			self.images_sent += 1;
			return;
		}

		let layers = match &past {
			Some(past) => captured_past_layers(past, &capture),
			None => captured_document_layers(document, &capture),
		};
		let close_up_frame = before.and_then(|(before, _)| close_up_frame(&changed_areas(&before.layers, &layers)));

		let sequence = captures.values().map(|capture| capture.sequence + 1).max().unwrap_or(0);
		if captures.len() >= MAX_CAPTURES
			&& let Some(&oldest) = captures.iter().min_by_key(|(_, capture)| capture.sequence).map(|(stamp, _)| stamp)
		{
			captures.remove(&oldest);
		}
		if let Some(newest_without_pixels) = sequence.checked_sub(MAX_CAPTURES_WITH_PIXELS as u64) {
			captures
				.values_mut()
				.filter(|capture| capture.sequence <= newest_without_pixels)
				.for_each(|capture| capture.pixels = None);
		}

		let new_capture = Capture {
			frame: capture.frame,
			layers,
			pixels: Some(capture.whole_image.clone()),
			has_close_up: false,
			pending_close_up_frame: close_up_frame.filter(|_| past.is_none()),
			sequence,
		};
		captures.insert(step, new_capture);
		responses.add(pixels_message(whole_image_id(step), capture.whole_image));
		self.images_sent += 1;

		if let Some(past) = past
			&& let Some(close_up_frame) = close_up_frame
			&& context.executor.submit_past_capture(document_id, step, past.network.clone(), &past.layer_paths, Some(close_up_frame))
		{
			self.past_in_flight = Some(past);
			self.capture_in_flight = Some((document_id, step));
		}
	}

	fn send(&mut self, context: &HistoryMessageContext, responses: &mut VecDeque<Message>) {
		let document = context.active_document_id.and_then(|id| context.documents.get(&id));
		let gdd = document.and_then(|document| document.storage());
		let head = gdd.and_then(|gdd| gdd.session().head_rev());
		let followed_tip_gone = self.following.is_some_and(|tip| gdd.is_none_or(|gdd| gdd.session().delta(tip).is_none()));
		if followed_tip_gone || head != self.seen_head {
			self.following = None;
		}
		self.seen_head = head;

		let previewing = document.and_then(|document| document.previewed_history_step());
		let limit = self.limit.max(PAGE);
		let captures = context.active_document_id.and_then(|id| self.captures.get(&id));
		let fingerprint = fingerprint(context.active_document_id, gdd, limit, &self.expanded, self.following, previewing, self.images_sent);
		if self.last_sent == Some(fingerprint) {
			return;
		}
		self.last_sent = Some(fingerprint);
		let state = document
			.zip(gdd)
			.map(|(document, gdd)| HistoryPanelState {
				previewing: previewing.map(|rev| rev.to_string()),
				..panel_state(gdd, document.declarations(), captures, limit, &self.expanded, self.following)
			})
			.unwrap_or_default();
		responses.add(FrontendMessage::UpdateHistoryPanel { state });
	}
}

fn active_storage<'a>(context: &'a HistoryMessageContext) -> Option<&'a GddV1> {
	context.active_document_id.and_then(|id| context.documents.get(&id)).and_then(|document| document.storage())
}

fn active_storage_mut<'a>(context: &'a mut HistoryMessageContext) -> Option<&'a mut GddV1> {
	context.active_document_id.and_then(|id| context.documents.get_mut(&id)).and_then(|document| document.storage_mut())
}

fn parse_rev(id: &str) -> Option<Rev> {
	id.parse::<u128>().ok().and_then(Rev::new)
}

/// Where an interaction sits relative to the head.
pub(crate) enum Place {
	/// On the head's line, this many interactions back.
	Line(usize),
	/// Undone above the head, this many redos forward.
	Undone(usize),
}

/// Where `rev` is relative to the head. `None` for a step on a branch.
pub(crate) fn place(session: &Session, rev: Rev) -> Option<Place> {
	let head = session.head_rev();
	let (kept, _) = line(session, head, None, usize::MAX);
	if let Some(steps) = interactions(&kept).iter().position(|group| group[0].id == rev) {
		return Some(Place::Line(steps));
	}
	// The stack's first entry is the farthest undone, so its line holds every undone step
	let checkpoint = *session.redo_stack().first()?;
	let (undone, _) = line(session, Some(checkpoint), head, usize::MAX);
	let groups = interactions(&undone);
	let index = groups.iter().position(|group| group[0].id == rev)?;
	Some(Place::Undone(groups.len() - index))
}

/// A hash of the panel's inputs, cheap enough for every frame.
fn fingerprint(document_id: Option<DocumentId>, gdd: Option<&GddV1>, limit: usize, expanded: &BTreeSet<Rev>, following: Option<Rev>, previewing: Option<Rev>, images_sent: u64) -> u64 {
	let mut hasher = std::collections::hash_map::DefaultHasher::new();
	(document_id, limit, expanded, following, previewing, images_sent).hash(&mut hasher);
	if let Some(gdd) = gdd {
		let session = gdd.session();
		(session.history_len(), session.head_rev(), session.redo_stack(), session.hot_log().len(), session.pending_action()).hash(&mut hasher);
		for remote in gdd.peers() {
			(remote.user, &remote.name).hash(&mut hasher);
		}
		for fact in gdd.metadata().facts() {
			(&fact.subject, &fact.key, &fact.stamp).hash(&mut hasher);
		}
	}
	hasher.finish()
}

fn panel_state(gdd: &GddV1, declarations: &Declarations, captures: Option<&HashMap<TimeStamp, Capture>>, limit: usize, expanded: &BTreeSet<Rev>, following: Option<Rev>) -> HistoryPanelState {
	let session = gdd.session();
	let names = Names {
		registry: gdd.registry(),
		declarations,
	};
	let people = People {
		session,
		metadata: gdd.metadata(),
		peers: gdd.peers().collect(),
	};

	let mut children: HashMap<Rev, Vec<Rev>> = HashMap::new();
	for delta in session.history() {
		for parent in delta.all_parents() {
			children.entry(parent).or_default().push(delta.id);
		}
	}

	let head = session.head_rev();
	let (head_line, _) = line(session, head, None, usize::MAX);
	let head_line_revs: HashSet<Rev> = head_line.iter().map(|delta| delta.id).collect();

	let undone = match (following, session.redo_stack().first()) {
		(None, Some(&checkpoint)) => line(session, Some(checkpoint), head, usize::MAX).0,
		_ => Vec::new(),
	};
	let (shown, more) = line(session, following.or(head), None, limit);
	let on_line: HashSet<Rev> = undone.iter().chain(&shown).map(|delta| delta.id).collect();

	let view = View {
		children: &children,
		on_line: &on_line,
		head_line: &head_line_revs,
		head,
		people: &people,
		names: &names,
		captures,
		expanded,
		session,
		metadata: gdd.metadata(),
	};
	let undone_rows = interactions(&undone).into_iter().map(|group| view.row(&group, true));
	let shown_rows = interactions(&shown).into_iter().map(|group| view.row(&group, false));
	let rows = undone_rows.chain(shown_rows).collect();

	let collaborating = gdd.peers().next().is_some();
	HistoryPanelState {
		rows,
		progress: progress_rows(session, &people, &names, captures),
		more,
		following: following.map(|tip| tip.to_string()),
		previewing: None,
		collaborating,
	}
}

/// Open interactions first, then closed ones waiting to retire, newest first.
fn progress_rows(session: &Session, people: &People, names: &Names, captures: Option<&HashMap<TimeStamp, Capture>>) -> Vec<HistoryProgressRow> {
	hot_steps(session)
		.into_iter()
		.map(|step| {
			let thumbnail = newest_change_stamp(step.ops.iter().copied()).and_then(|stamp| thumbnail(captures?, stamp));
			progress_row(people, names, step.author, &retired_kinds(step.ops), step.is_open, step.action, thumbnail)
		})
		.collect()
}

/// A step still in the hot log.
struct HotStep<'a> {
	author: PeerId,
	ops: Vec<&'a HotOp>,
	is_open: bool,
	action: Option<String>,
}

/// Each author's open interaction first, then the closed ones waiting to retire, newest first.
fn hot_steps(session: &Session) -> Vec<HotStep<'_>> {
	let hot_log = session.hot_log();
	let closed = session.closed_interactions();
	let in_closed: HashSet<HotOpId> = closed.iter().flat_map(|interaction| interaction.ops.iter().copied()).collect();
	let mut open_by_peer: Vec<(PeerId, Vec<&HotOp>)> = Vec::new();
	for hot_op in hot_log.iter().filter(|hot_op| !in_closed.contains(&hot_op.id())) {
		match open_by_peer.iter_mut().find(|(peer, _)| *peer == hot_op.timestamp.peer) {
			Some((_, ops)) => ops.push(hot_op),
			None => open_by_peer.push((hot_op.timestamp.peer, vec![hot_op])),
		}
	}
	let mut steps: Vec<HotStep> = open_by_peer
		.into_iter()
		.map(|(author, ops)| {
			let action = session.pending_action().filter(|_| author == session.peer()).map(str::to_string);
			HotStep { author, ops, is_open: true, action }
		})
		.collect();
	for interaction in closed.iter().rev() {
		let ids: HashSet<HotOpId> = interaction.ops.iter().copied().collect();
		let ops: Vec<&HotOp> = hot_log.iter().filter(|hot_op| ids.contains(&hot_op.id())).collect();
		let action = ops.iter().find_map(|hot_op| hot_op.attributes.get_typed::<String>(delta_attr::ACTION));
		steps.push(HotStep {
			author: interaction.author,
			ops,
			is_open: false,
			action,
		});
	}
	steps
}

/// Keys a step's capture. Retiring keeps each op's stamp and merging keeps a step's newest op, so the key survives
/// the step's move from the hot log into history.
fn newest_change_stamp<'a>(ops: impl IntoIterator<Item = &'a HotOp>) -> Option<TimeStamp> {
	ops.into_iter().filter(|hot_op| !matches!(hot_op.op, RegistryDelta::Meta)).map(|hot_op| hot_op.timestamp).max()
}

fn head_stamp(session: &Session) -> Option<TimeStamp> {
	session.head_rev().and_then(|rev| session.delta(rev)).map(|delta| delta.timestamp)
}

/// The newest change still hot, else the head.
fn shown_step_stamp(session: &Session) -> Option<TimeStamp> {
	newest_change_stamp(session.hot_log()).or_else(|| head_stamp(session))
}

/// For a hot step, the hot step just before it, else the head. For a step in history, the one before its interaction.
fn previous_step_stamp(session: &Session, step: TimeStamp) -> Option<TimeStamp> {
	let hot_step_stamps: Vec<TimeStamp> = hot_steps(session).iter().filter_map(|hot_step| newest_change_stamp(hot_step.ops.iter().copied())).collect();
	if hot_step_stamps.contains(&step) {
		return hot_step_stamps.into_iter().filter(|&other| other < step).max().or_else(|| head_stamp(session));
	}
	let (deltas, _) = line(session, session.head_rev(), None, usize::MAX);
	let groups = interactions(&deltas);
	let group = groups.iter().find(|group| group[0].timestamp == step)?;
	group.last()?.parent.and_then(|rev| session.delta(rev)).map(|delta| delta.timestamp)
}

/// The closing rev and capture key of the newest `count` steps in history the panel shows, undone ones first, newest first.
fn recent_steps(session: &Session, count: usize) -> Vec<(Rev, TimeStamp)> {
	let head = session.head_rev();
	let undone = match session.redo_stack().first() {
		Some(&checkpoint) => line(session, Some(checkpoint), head, usize::MAX).0,
		None => Vec::new(),
	};
	let (shown, _) = line(session, head, None, count);
	interactions(&undone)
		.into_iter()
		.chain(interactions(&shown))
		.take(count)
		.map(|group| (group[0].id, group[0].timestamp))
		.collect()
}

/// The document as history folds it once `rev` was done, as the network the runtime compiles.
fn past_state(gdd: &GddV1, declarations: &Declarations, rev: Rev, step: TimeStamp) -> Option<PastState> {
	let registry = gdd.session().registry_at(rev).ok()?;
	let (network, entries) = registry.to_runtime_with_metadata(declarations, gdd.blobs()).ok()?;

	// A layer in a shared network has a path per use, so only the root network's are shown
	let root_layers: HashSet<GraphNodeId> = entries.iter().filter(|entry| entry.is_layer && entry.network.is_none()).map(|entry| entry.local_id).collect();
	let container_layers = root_layers.iter().copied().filter(|&layer| has_nested_layers(&network, layer, &root_layers)).collect();
	let mut layer_paths: Vec<_> = root_layers.into_iter().map(|layer| vec![layer]).collect();
	layer_paths.sort();

	Some(PastState {
		step,
		network,
		layer_paths,
		container_layers,
	})
}

/// Whether what feeds the layer, besides the stack below it, holds other layers, as in a group or artboard.
fn has_nested_layers(network: &NodeNetwork, layer: GraphNodeId, layers: &HashSet<GraphNodeId>) -> bool {
	let upstream_nodes = |node: &DocumentNode| node.inputs.iter().filter_map(|input| input.as_node()).collect::<Vec<_>>();
	let Some(node) = network.nodes.get(&layer) else { return false };
	let mut pending: Vec<_> = upstream_nodes(node).into_iter().skip(1).collect();
	let mut seen = HashSet::new();
	while let Some(id) = pending.pop() {
		if layers.contains(&id) {
			return true;
		}
		if seen.insert(id)
			&& let Some(node) = network.nodes.get(&id)
		{
			pending.extend(upstream_nodes(node));
		}
	}
	false
}

/// The deltas from `from` back along first parents to `until` (exclusive) or the root, newest first. Stops after
/// `limit` interaction ends, and the flag says whether it did.
fn line(session: &Session, from: Option<Rev>, until: Option<Rev>, limit: usize) -> (Vec<&Delta>, bool) {
	let mut deltas = Vec::new();
	let mut ends = 0;
	let mut current = from;
	while let Some(rev) = current
		&& Some(rev) != until
	{
		let Some(delta) = session.delta(rev) else { break };
		if delta.is_interaction_end() {
			if ends == limit {
				return (deltas, true);
			}
			ends += 1;
		}
		deltas.push(delta);
		current = delta.parent;
	}
	(deltas, false)
}

/// Groups a newest-first line into interactions. Newest deltas without an end, retired mid-interaction, form their own.
fn interactions<'a>(deltas: &[&'a Delta]) -> Vec<Vec<&'a Delta>> {
	let mut groups: Vec<Vec<&Delta>> = Vec::new();
	for &delta in deltas {
		match groups.last_mut() {
			Some(group) if !delta.is_interaction_end() => group.push(delta),
			_ => groups.push(vec![delta]),
		}
	}
	groups
}

struct View<'a> {
	children: &'a HashMap<Rev, Vec<Rev>>,
	on_line: &'a HashSet<Rev>,
	head_line: &'a HashSet<Rev>,
	head: Option<Rev>,
	people: &'a People<'a>,
	names: &'a Names<'a>,
	captures: Option<&'a HashMap<TimeStamp, Capture>>,
	expanded: &'a BTreeSet<Rev>,
	session: &'a Session,
	metadata: &'a HistoryMetadata,
}

impl View<'_> {
	fn row(&self, group: &[&Delta], undone: bool) -> HistoryRow {
		let closing = group[0];
		let person = self.people.person(closing.author);
		let branches = group
			.iter()
			.flat_map(|delta| self.children.get(&delta.id).into_iter().flatten())
			.filter(|child| !self.on_line.contains(child))
			.map(|&child| self.branch(child))
			.collect();
		let is_expanded = self.expanded.contains(&closing.id);
		let shown = foreground(group, |delta| &delta.kind);
		let details = match is_expanded {
			true => shown
				.iter()
				.map(|delta| {
					let author = self.people.person(delta.author);
					HistoryDeltaRow {
						id: delta.id.to_string(),
						label: self.names.describe(&delta.kind),
						author: author.name,
						mine: author.mine,
						time: delta.retired_at().map(|ms| ms as f64),
					}
				})
				.collect(),
			false => Vec::new(),
		};
		let given = self.metadata.rev_label(closing.id);
		HistoryRow {
			id: closing.id.to_string(),
			label: self.label(group),
			named: given.is_some(),
			tags: self.metadata.rev_tags(closing.id).into_iter().map(str::to_string).collect(),
			author: person.name,
			anonymous: person.anonymous,
			mine: person.mine,
			color: person.color,
			time: group.iter().find_map(|delta| delta.retired_at()).map(|ms| ms as f64),
			deltas: shown.len() as u32,
			branches,
			undone,
			abandoned: !undone && !self.head_line.contains(&closing.id),
			head: Some(closing.id) == self.head,
			expanded: is_expanded,
			details,
			thumbnail: self.captures.and_then(|captures| thumbnail(captures, closing.timestamp)),
		}
	}

	fn branch(&self, first: Rev) -> HistoryBranch {
		let mut tip = first;
		while let Some(&next) = self.children.get(&tip).and_then(|children| children.first()) {
			tip = next;
		}
		let (newest, _) = line(self.session, Some(tip), None, 1);
		let label = interactions(&newest).first().map(|group| self.label(group)).unwrap_or_default();
		HistoryBranch { id: tip.to_string(), label }
	}

	/// The name someone gave the step, else what its tool did, else "New Document" for the first step, else a summary of its changes.
	fn label(&self, group: &[&Delta]) -> String {
		let closing = group[0];
		let starts_document = group.last().is_some_and(|oldest| oldest.parent.is_none());
		let named = self.metadata.rev_label(closing.id).or_else(|| closing.action()).or_else(|| starts_document.then_some("New Document"));
		named.map(str::to_string).unwrap_or_else(|| self.names.summarize(group.iter().map(|delta| &delta.kind)))
	}
}

/// The ops retiring the interaction would commit.
fn retired_kinds(ops: Vec<&HotOp>) -> Vec<&RegistryDelta> {
	coarsen(ops).into_iter().map(|hot_op| &hot_op.op).collect()
}

/// The images captured for `step`.
fn thumbnail(captures: &HashMap<TimeStamp, Capture>, step: TimeStamp) -> Option<HistoryThumbnail> {
	let capture = captures.get(&step)?;
	Some(HistoryThumbnail {
		whole_image_id: whole_image_id(step),
		close_up_image_id: capture.has_close_up.then(|| close_up_image_id(step)),
	})
}

fn whole_image_id(stamp: TimeStamp) -> String {
	format!("{}-{}", stamp.counter, stamp.peer.0)
}

fn close_up_image_id(stamp: TimeStamp) -> String {
	format!("{}-close-up", whole_image_id(stamp))
}

fn pixels_message(id: String, pixels: Pixels) -> FrontendMessage {
	FrontendMessage::UpdateHistoryThumbnailPixels {
		id,
		width: pixels.size.x,
		height: pixels.size.y,
		pixels: serde_bytes::ByteBuf::from(pixels.rgba),
	}
}

fn captured_past_layers(past: &PastState, capture: &DocumentCapture) -> BTreeMap<GraphNodeId, CapturedLayer> {
	let captured_layer = |layer: &GraphNodeId| CapturedLayer {
		bounds: capture.layer_bounds.get(layer).copied(),
		content_node: capture.layer_content_nodes.get(layer).copied(),
		is_container: past.container_layers.contains(layer),
	};
	past.layer_paths.iter().filter_map(|path| path.last()).map(|layer| (*layer, captured_layer(layer))).collect()
}

fn captured_document_layers(document: &DocumentMessageHandler, capture: &DocumentCapture) -> BTreeMap<GraphNodeId, CapturedLayer> {
	let metadata = document.metadata();
	let captured_layer = |layer: LayerNodeIdentifier| {
		let node = layer.to_node();
		let captured = CapturedLayer {
			bounds: capture.layer_bounds.get(&node).copied(),
			content_node: capture.layer_content_nodes.get(&node).copied(),
			is_container: layer.has_children(metadata) || document.network_interface.is_artboard(&node, &[]),
		};
		(node, captured)
	};
	metadata.all_layers().map(captured_layer).collect()
}

/// Where each layer came, went or changed between two captures. A container counts only coming or going, since its
/// children show what changed within it.
fn changed_areas(before: &BTreeMap<GraphNodeId, CapturedLayer>, after: &BTreeMap<GraphNodeId, CapturedLayer>) -> Vec<ChangedArea> {
	let area = |change, bounds: Option<[DVec2; 2]>| bounds.map(|bounds| ChangedArea { change, bounds });
	let mut areas = Vec::new();
	for (layer, now) in after {
		match before.get(layer) {
			None => areas.extend(area(LayerChange::Added, now.bounds)),
			Some(then) if !now.is_container && then != now => areas.extend([area(LayerChange::Modified, then.bounds), area(LayerChange::Modified, now.bounds)].into_iter().flatten()),
			Some(_) => {}
		}
	}
	for (layer, then) in before {
		if !after.contains_key(layer) {
			areas.extend(area(LayerChange::Removed, then.bounds));
		}
	}
	areas
}

fn progress_row(people: &People, names: &Names, peer: PeerId, ops: &[&RegistryDelta], open: bool, action: Option<String>, thumbnail: Option<HistoryThumbnail>) -> HistoryProgressRow {
	let person = people.person(peer);
	HistoryProgressRow {
		label: action.unwrap_or_else(|| names.summarize(ops.iter().copied())),
		author: person.name,
		anonymous: person.anonymous,
		mine: person.mine,
		color: person.color,
		ops: foreground(ops, |kind| kind).len() as u32,
		open,
		thumbnail,
	}
}

/// Whether an op only comes along with an edit: registrations, markers, resources, and attributes that copy a
/// declaration or hold bookkeeping.
fn is_background(kind: &RegistryDelta) -> bool {
	match kind {
		RegistryDelta::RegisterPeer { .. }
		| RegistryDelta::Meta
		| RegistryDelta::AddResource { .. }
		| RegistryDelta::SetResourceHash { .. }
		| RegistryDelta::RemoveResource { .. }
		| RegistryDelta::AddSource { .. }
		| RegistryDelta::RemoveSource { .. }
		| RegistryDelta::ChangeNodeInputAttribute { .. } => true,
		RegistryDelta::ChangeNodeAttribute { delta, .. } => ![
			node_attr::ui::POSITION,
			node_attr::ui::IS_LAYER,
			node_attr::ui::DISPLAY_NAME,
			node_attr::ui::LOCKED,
			node_attr::ui::PINNED,
			node_attr::VISIBLE,
		]
		.contains(&delta.key.as_str()),
		RegistryDelta::ChangeNetworkAttribute { delta, .. } => ![session_attr::network::PREVIEWING, network_attr::PINNED_ORDER].contains(&delta.key.as_str()),
		_ => false,
	}
}

/// The ops worth showing, or all of them when every one is background. Setting up a node or subgraph added in the
/// same run is part of adding it.
fn foreground<T>(items: &[T], kind: impl Fn(&T) -> &RegistryDelta) -> Vec<&T> {
	let mut added_nodes = HashSet::new();
	let mut added_networks = HashSet::new();
	let mut implemented = HashSet::new();
	for item in items {
		match kind(item) {
			RegistryDelta::AddNode { id, node } => {
				added_nodes.insert(*id);
				if let Implementation::Network(network) = node.implementation() {
					implemented.insert(*network);
				}
			}
			RegistryDelta::AddNetwork { id, .. } => _ = added_networks.insert(*id),
			_ => {}
		}
	}
	let setup = |op: &RegistryDelta| match op {
		RegistryDelta::AddNode { node, .. } => added_networks.contains(&node.network()),
		RegistryDelta::AddNetwork { id, .. } => implemented.contains(id),
		RegistryDelta::ChangeNodeInput { id, .. }
		| RegistryDelta::SetNodeInputs { id, .. }
		| RegistryDelta::SetNodeImplementation { id, .. }
		| RegistryDelta::ChangeNodeAttribute { id, .. }
		| RegistryDelta::ChangeNodeInputAttribute { id, .. } => added_nodes.contains(id),
		RegistryDelta::SetNetworkExport { id, .. } | RegistryDelta::ChangeNetworkAttribute { id, .. } => added_networks.contains(id),
		_ => false,
	};
	let shown: Vec<&T> = items.iter().filter(|item| !is_background(kind(item)) && !setup(kind(item))).collect();
	if shown.is_empty() { items.iter().collect() } else { shown }
}

/// Names nodes and inputs as the document has them now, so a node removed since goes unnamed.
struct Names<'a> {
	registry: &'a Registry,
	declarations: &'a Declarations,
}

impl Names<'_> {
	fn node(&self, node: &Node) -> String {
		let reference = || match node.implementation() {
			Implementation::Network(network) => self.registry.networks.get(network)?.attributes.get_typed::<String>(node_attr::ui::REFERENCE),
			Implementation::ProtoNode(declaration) => {
				let identifier = ProtoNodeIdentifier::with_owned_string(self.declarations.get(declaration)?.identifier.clone());
				Some(DefinitionIdentifier::ProtoNode(identifier).implementation_name_from_identifier())
			}
		};
		node.attributes().get_typed::<String>(node_attr::ui::DISPLAY_NAME).or_else(reference).unwrap_or_else(|| "a Node".into())
	}

	fn node_by_id(&self, id: NodeId) -> String {
		self.registry.node_instances.get(&id).map(|node| self.node(node)).unwrap_or_else(|| "a Node".into())
	}

	fn input(&self, id: NodeId, index: u32) -> String {
		self.registry
			.node_instances
			.get(&id)
			.and_then(|node| self.input_name(node, index as usize))
			.map(|name| name.trim().to_string())
			.filter(|name| !name.is_empty())
			.unwrap_or_else(|| "a Parameter".into())
	}

	/// The name the node's definition, or the network a subgraph names, gives its input.
	fn input_name(&self, node: &Node, index: usize) -> Option<String> {
		match node.implementation() {
			Implementation::Network(network) => {
				let imports: Vec<InputMetadataEntry> = self.registry.networks.get(network)?.attributes.get_or_default(network_attr::IMPORT_METADATA);
				imports.into_iter().nth(index)?.input_name
			}
			Implementation::ProtoNode(declaration) => {
				let identifier = ProtoNodeIdentifier::with_owned_string(self.declarations.get(declaration)?.identifier.clone());
				let definition = resolve_proto_node_definition(&identifier)?;
				Some(definition.node_template.input_metadata.get(index)?.persistent_metadata.input_name.clone())
			}
		}
	}

	/// One line for a run of changes, nodes added or removed first since the rest follows from them, then the most frequent kind.
	fn summarize<'a>(&self, kinds: impl IntoIterator<Item = &'a RegistryDelta>) -> String {
		let kinds: Vec<&RegistryDelta> = kinds.into_iter().collect();
		let mut counts: Vec<(String, usize, bool)> = Vec::new();
		for kind in foreground(&kinds, |kind| kind) {
			let label = self.describe(kind);
			let structural = matches!(kind, RegistryDelta::AddNode { .. } | RegistryDelta::RemoveNode { .. });
			match counts.iter_mut().find(|(known, ..)| *known == label) {
				Some((_, count, known_structural)) => {
					*count += 1;
					*known_structural |= structural;
				}
				None => counts.push((label, 1, structural)),
			}
		}
		counts.sort_by_key(|(_, count, structural)| (!structural, std::cmp::Reverse(*count)));
		let mut parts: Vec<String> = counts
			.iter()
			.take(2)
			.map(|(label, count, _)| match count {
				1 => label.clone(),
				count => format!("{label} ×{count}"),
			})
			.collect();
		if counts.len() > 2 {
			parts.push(format!("{} More", counts.len() - 2));
		}
		parts.join(", ")
	}

	fn describe(&self, kind: &RegistryDelta) -> String {
		let toggled = |delta: &AttributeDelta, on: &str, off: &str, id: NodeId| {
			let verb = if matches!(delta.value, Some(Value::Bool(true))) { on } else { off };
			format!("{verb} {}", self.node_by_id(id))
		};
		match kind {
			RegistryDelta::AddNode { node, .. } => format!("Added {}", self.node(node)),
			RegistryDelta::RemoveNode { snapshot, .. } => format!("Removed {}", self.node(snapshot)),
			RegistryDelta::ChangeNodeInput { id, index, .. } => format!("Changed {} of {}", self.input(*id, *index), self.node_by_id(*id)),
			RegistryDelta::SetNodeInputs { id, .. } => format!("Changed the Parameters of {}", self.node_by_id(*id)),
			RegistryDelta::SetNodeImplementation { id, .. } => format!("Changed What {} Does", self.node_by_id(*id)),
			RegistryDelta::ChangeNodeAttribute { id, delta } => match delta.key.as_str() {
				node_attr::ui::POSITION => format!("Moved {} in the Graph", self.node_by_id(*id)),
				node_attr::ui::DISPLAY_NAME => match &delta.value {
					Some(Value::Str(name)) => {
						let layer = self.registry.node_instances.get(id).and_then(|node| node.attributes().get_typed::<bool>(node_attr::ui::IS_LAYER));
						let term = if layer == Some(true) { "Layer" } else { "Node" };
						format!("Renamed a {term} to {name}")
					}
					_ => format!("Reset the Name of {}", self.node_by_id(*id)),
				},
				node_attr::ui::LOCKED => toggled(delta, "Locked", "Unlocked", *id),
				node_attr::ui::PINNED => toggled(delta, "Pinned", "Unpinned", *id),
				node_attr::ui::IS_LAYER => toggled(delta, "Made a Layer of", "Made a Node of", *id),
				node_attr::VISIBLE => toggled(delta, "Showed", "Hid", *id),
				key => format!("Set Node {key}"),
			},
			RegistryDelta::ChangeNodeInputAttribute { delta, .. } => format!("Set Parameter {}", delta.key),
			RegistryDelta::SetNetworkExport { .. } => "Changed an Output".into(),
			RegistryDelta::ChangeNetworkAttribute { delta, .. } => match delta.key.as_str() {
				session_attr::network::PREVIEWING => "Changed the Previewed Node".into(),
				network_attr::PINNED_ORDER => "Reordered the Pinned Nodes".into(),
				key => format!("Set Subgraph {key}"),
			},
			RegistryDelta::AddNetwork { .. } => "Added a Subgraph".into(),
			RegistryDelta::RemoveNetwork { .. } => "Removed a Subgraph".into(),
			RegistryDelta::AddResource { .. } => "Added a Resource".into(),
			RegistryDelta::SetResourceHash { .. } => "Updated a Resource".into(),
			RegistryDelta::RemoveResource { .. } => "Removed a Resource".into(),
			RegistryDelta::AddSource { .. } | RegistryDelta::RemoveSource { .. } => "Changed Where a Resource Comes From".into(),
			RegistryDelta::RegisterPeer { .. } => "Joined the Document".into(),
			RegistryDelta::ChangeDocumentAttribute { delta } => match delta.key.as_str() {
				session_attr::doc::PTZ => "Moved the View".into(),
				session_attr::doc::RENDER_MODE => "Changed the View Mode".into(),
				session_attr::doc::OVERLAYS => "Changed the Overlays".into(),
				session_attr::doc::RULERS_VISIBLE => "Showed or Hid the Rulers".into(),
				session_attr::doc::SNAPPING => "Changed Snapping".into(),
				session_attr::doc::COLLAPSED => "Expanded or Collapsed Layers".into(),
				key => format!("Set Document {key}"),
			},
			RegistryDelta::Merge { .. } => "Joined Two Lines of Work".into(),
			RegistryDelta::Meta => "Marked a Step".into(),
			RegistryDelta::Other(_) => "Changed Something".into(),
		}
	}
}

/// Names and colors authors by user ID. The document's record wins, then the announced name, then the stand-in.
struct People<'a> {
	session: &'a Session,
	metadata: &'a HistoryMetadata,
	peers: Vec<&'a RemotePeer>,
}

struct Person {
	name: String,
	anonymous: bool,
	mine: bool,
	color: String,
}

impl People<'_> {
	fn person(&self, peer: PeerId) -> Person {
		// A peer that never registered is its own user
		let user = self.session.user_of(peer).unwrap_or(UserId(peer.0));
		let recorded = self.metadata.user_name(user).map(str::to_string);
		let announced = || self.peers.iter().find(|remote| remote.user == user && !remote.name.is_empty()).map(|remote| remote.name.clone());
		let (name, anonymous) = match recorded.or_else(announced) {
			Some(name) => (name, false),
			None => (anonymous_name(user), true),
		};
		Person {
			name,
			anonymous,
			mine: self.session.is_mine(peer),
			color: user_color(user),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Undoing pushes each step's head, so undone steps must be read from the first entry.
	#[test]
	fn every_undone_step_stays_on_the_panel() {
		use document_container::AnyContainer;
		use document_container::backends::memory::MemoryBackend;
		use document_format::GddV1Layout;
		use document_graph_storage::{Network, NetworkId};

		let mut gdd = GddV1::create_in(AnyContainer::Memory(MemoryBackend::new()), GddV1Layout, PeerId(1), UserId(1), 1, "editor".into(), "stdlib".into()).expect("create");
		for id in 1..=3 {
			let network = Network::default();
			gdd.stage_ops([RegistryDelta::AddNetwork { id: NetworkId(id), network }]).expect("stage");
			gdd.retire_pending_interaction().expect("retire");
		}
		gdd.undo().expect("undo");
		gdd.undo().expect("undo");

		assert_eq!(panel_state(&gdd, &Declarations::new(), None, PAGE, &BTreeSet::new(), None).rows.len(), 3);
	}

	#[test]
	fn a_run_of_only_markers_is_named_by_them() {
		let registry = Registry::default();
		let names = Names {
			registry: &registry,
			declarations: &Declarations::new(),
		};
		let summarize = |kinds: &[&RegistryDelta]| names.summarize(kinds.iter().copied());
		let register = RegistryDelta::RegisterPeer { peer: PeerId(1), user: UserId(1) };
		let merge = RegistryDelta::Merge { extra_parents: Vec::new() };
		assert_eq!(summarize(&[&RegistryDelta::Meta, &RegistryDelta::Meta]), "Marked a Step ×2");
		assert_eq!(summarize(&[&register, &RegistryDelta::Meta]), "Joined the Document, Marked a Step");
		assert_eq!(summarize(&[&RegistryDelta::Meta, &merge, &register]), "Joined Two Lines of Work");
	}

	#[test]
	fn bookkeeping_attributes_stay_out_of_a_name() {
		let registry = Registry::default();
		let names = Names {
			registry: &registry,
			declarations: &Declarations::new(),
		};
		let attribute = |key: &str| AttributeDelta {
			key: key.to_string(),
			value: Some(Value::Str("copied".into())),
		};
		let id = NodeId(1);
		let import_type = RegistryDelta::ChangeNodeInputAttribute {
			id,
			index: 0,
			delta: attribute(node_attr::input::IMPORT_TYPE),
		};
		let reflection_metadata = RegistryDelta::ChangeNodeAttribute {
			id,
			delta: attribute(node_attr::REFLECTION_METADATA),
		};
		let moved = RegistryDelta::ChangeNodeAttribute {
			id,
			delta: attribute(node_attr::ui::POSITION),
		};
		assert_eq!(names.summarize([&import_type, &reflection_metadata, &import_type, &moved]), "Moved a Node in the Graph");
	}

	#[test]
	fn layers_that_came_went_and_changed_mark_their_areas() {
		let layer = |x: f64, content_node: u64, is_container: bool| CapturedLayer {
			bounds: Some([DVec2::splat(x), DVec2::splat(x + 1.)]),
			content_node: Some(GraphNodeId(content_node)),
			is_container,
		};
		let layers = |layers: Vec<(u64, CapturedLayer)>| layers.into_iter().map(|(id, layer)| (GraphNodeId(id), layer)).collect::<BTreeMap<_, _>>();
		let before = layers(vec![(1, layer(0., 1, false)), (2, layer(5., 2, false)), (3, layer(9., 3, false)), (4, layer(0., 4, true))]);
		let after = layers(vec![(1, layer(0., 1, false)), (2, layer(6., 2, false)), (4, layer(0., 5, true)), (5, layer(3., 6, false))]);

		let areas: Vec<(LayerChange, f64)> = changed_areas(&before, &after).into_iter().map(|area| (area.change, area.bounds[0].x)).collect();
		assert_eq!(
			areas,
			[(LayerChange::Modified, 5.), (LayerChange::Modified, 6.), (LayerChange::Added, 3.), (LayerChange::Removed, 9.)],
			"a moved layer marks where it was and where it is, and a container changing with its children marks nothing"
		);
	}

	/// Runs the graph and captures the current step, then lets the editor take in what comes back, a close-up included.
	async fn capture_now(editor: &mut crate::test_utils::EditorTestUtils) -> (TimeStamp, Vec<FrontendMessage>) {
		let (step, mut responses) = capture_whole_now(editor).await;

		// The panel asks for the close-up on a later tick, once the document is idle
		let portfolio = editor.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let close_up = portfolio
			.history
			.captures
			.get(&document_id)
			.and_then(|captures| captures.get(&step))
			.and_then(|capture| capture.pending_close_up_frame);
		if let Some(close_up) = close_up {
			let document = &portfolio.documents[&document_id];
			assert!(portfolio.executor.submit_document_capture(document, document_id, step, Some(close_up)));
			responses.extend(take_in_capture(editor).await);
		}
		(step, responses)
	}

	/// Runs the graph and captures the whole document at the current step, leaving its close-up to be asked for.
	async fn capture_whole_now(editor: &mut crate::test_utils::EditorTestUtils) -> (TimeStamp, Vec<FrontendMessage>) {
		let gdd = editor.active_document().storage().expect("every document has a working copy");
		let step = shown_step_stamp(gdd.session()).expect("the document has a step");
		evaluate_graph(editor);
		let portfolio = editor.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let document = &portfolio.documents[&document_id];
		assert!(portfolio.executor.submit_document_capture(document, document_id, step, None), "the runtime holds this document's graph");
		(step, take_in_capture(editor).await)
	}

	/// Hands the runtime the active document's graph to run, as the viewport does before the panel captures it.
	fn evaluate_graph(editor: &mut crate::test_utils::EditorTestUtils) {
		use glam::UVec2;
		use graphene_std::application_io::TimingInformation;

		let portfolio = editor.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		let document = portfolio.documents.get_mut(&document_id).unwrap();
		portfolio
			.executor
			.submit_node_graph_evaluation(document, document_id, UVec2::ONE, 1., TimingInformation::default(), Vec::new(), true, DVec2::ZERO, None)
			.unwrap();
	}

	async fn take_in_capture(editor: &mut crate::test_utils::EditorTestUtils) -> Vec<FrontendMessage> {
		let mut responses = Vec::new();
		for _ in 0..2 {
			editor.runtime.update();
			editor.runtime.run().await;
			responses.extend(editor.dispatch(Message::Wake));
		}
		responses
	}

	/// The pixels the frontend got under `id`.
	fn image(responses: &[FrontendMessage], id: &str) -> Option<Vec<u8>> {
		responses.iter().find_map(|message| match message {
			FrontendMessage::UpdateHistoryThumbnailPixels { id: sent, pixels, .. } if sent == id => Some(pixels.to_vec()),
			_ => None,
		})
	}

	/// A step made before the panel captured anything is rendered from its past state, compiled next to the document's
	/// current graph, and shows only what was there then.
	#[tokio::test]
	async fn a_step_never_captured_is_rendered_from_its_past_state() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		let retire = |editor: &mut EditorTestUtils| {
			editor
				.active_document_mut()
				.storage_mut()
				.expect("every document has a working copy")
				.retire_pending_interaction()
				.expect("retire")
		};
		retire(&mut editor);
		editor.draw_rect(200., 0., 300., 100.).await;
		editor.handle_message(DocumentMessage::StartTransaction).await;
		retire(&mut editor);
		let (now, responses) = capture_now(&mut editor).await;
		let current = image(&responses, &whole_image_id(now)).expect("the current step is captured live");

		let gdd = editor.active_document().storage().expect("every document has a working copy");
		let (_, first) = recent_steps(gdd.session(), MAX_PAST_STEPS)[1];
		let mut responses = Vec::new();
		for _ in 0..MAX_PAST_STEPS {
			let portfolio = editor.portfolio_message_handler_mut();
			let document_id = portfolio.active_document_id.unwrap();
			if portfolio.history.capture_in_flight.is_none() {
				portfolio.history.request_past_capture(document_id, &portfolio.documents[&document_id], &portfolio.executor);
			}
			editor.runtime.update();
			editor.runtime.run().await;
			responses.extend(editor.dispatch(Message::Wake));
		}

		let past = image(&responses, &whole_image_id(first)).expect("the first rectangle's step is rendered from its past state");
		assert_ne!(past, current, "the past state shows one rectangle and the current one two");
		assert!(past.chunks(4).any(|pixel| pixel[3] > 0), "the first rectangle should be drawn");
		assert!(image(&responses, &close_up_image_id(first)).is_some(), "the step before it was rendered first, so it has a close-up");

		// Captured again from scratch
		let portfolio = editor.portfolio_message_handler_mut();
		let document_id = portfolio.active_document_id.unwrap();
		portfolio.history.captures.get_mut(&document_id).map(|captures| captures.remove(&now));
		let (_, responses) = capture_now(&mut editor).await;
		assert_eq!(
			image(&responses, &whole_image_id(now)),
			Some(current),
			"the document renders as before once its past was compiled next to it"
		);
	}

	/// A past state shares document paths with the current graph, which must keep naming the current graph's nodes.
	#[tokio::test]
	async fn rendering_a_past_state_leaves_the_current_graph_named_for_its_paths() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 100., 100.).await;
		let retire = |editor: &mut EditorTestUtils| {
			editor
				.active_document_mut()
				.storage_mut()
				.expect("every document has a working copy")
				.retire_pending_interaction()
				.expect("retire")
		};
		retire(&mut editor);
		editor.drag_tool(ToolType::Select, 50., 50., 250., 50., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::StartTransaction).await;
		retire(&mut editor);
		capture_now(&mut editor).await;
		let named_before = editor.runtime.source_map_snapshot();

		let gdd = editor.active_document().storage().expect("every document has a working copy");
		let (_, unmoved) = recent_steps(gdd.session(), MAX_PAST_STEPS)[1];
		let mut responses = Vec::new();
		for _ in 0..MAX_PAST_STEPS {
			let portfolio = editor.portfolio_message_handler_mut();
			let document_id = portfolio.active_document_id.unwrap();
			if portfolio.history.capture_in_flight.is_none() {
				portfolio.history.request_past_capture(document_id, &portfolio.documents[&document_id], &portfolio.executor);
			}
			editor.runtime.update();
			editor.runtime.run().await;
			responses.extend(editor.dispatch(Message::Wake));
		}
		assert!(image(&responses, &whole_image_id(unmoved)).is_some(), "the unmoved rectangle's step is rendered from its past state");

		let named_after = editor.runtime.source_map_snapshot();
		let renamed: Vec<_> = named_before.iter().filter(|(path, id)| named_after.get(*path) != Some(id)).map(|(path, _)| path).collect();
		assert!(renamed.is_empty(), "these paths name the past state's nodes or none: {renamed:?}");
	}

	#[tokio::test]
	async fn a_step_still_hot_is_captured_once_the_runtime_has_run() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.draw_rect(0., 0., 10., 10.).await;
		let (step, responses) = capture_now(&mut editor).await;

		let pixels = image(&responses, &whole_image_id(step)).expect("the step's capture should reach the frontend");
		assert!(pixels.chunks(4).any(|pixel| pixel[3] > 0), "the rectangle should be drawn");
	}

	#[tokio::test]
	async fn deleting_a_layer_shows_it_close_up_tinted_as_removed() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		capture_now(&mut editor).await;
		editor.handle_message(DocumentMessage::DeleteSelectedLayers).await;
		editor.handle_message(DocumentMessage::StartTransaction).await;
		let (step, responses) = capture_now(&mut editor).await;

		assert!(image(&responses, &whole_image_id(step)).is_some(), "an empty document is captured too");
		let close_up = image(&responses, &close_up_image_id(step)).expect("the deletion should be shown close up");
		let reddened = close_up.chunks(4).any(|pixel| pixel[3] > 0 && pixel[0] > pixel[1] + 40);
		assert!(reddened, "the rectangle should show where it was, tinted as removed");
	}

	/// A close-up renders the document as it is, so it waits for a gesture underway to end rather than show it half done
	/// in the area measured before it.
	#[tokio::test]
	async fn a_close_up_waits_for_the_gesture_underway_to_end() {
		use crate::test_utils::test_prelude::*;

		fn asks_for_a_capture(editor: &mut EditorTestUtils) -> bool {
			let portfolio = editor.portfolio_message_handler_mut();
			let context = HistoryMessageContext {
				documents: &mut portfolio.documents,
				active_document_id: portfolio.active_document_id,
				panel_open: true,
				executor: &portfolio.executor,
			};
			portfolio.history.request_capture(&context);
			portfolio.history.capture_in_flight.is_some()
		}

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		capture_now(&mut editor).await;
		editor.drag_tool(ToolType::Ellipse, 150., 0., 250., 100., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::StartTransaction).await;
		capture_whole_now(&mut editor).await;

		assert!(!asks_for_a_capture(&mut editor), "the close-up waits while a transaction is open");
		editor.handle_message(DocumentMessage::EndTransaction).await;
		evaluate_graph(&mut editor);
		assert!(asks_for_a_capture(&mut editor), "and is asked for once it ends");
	}

	#[tokio::test]
	async fn a_capture_taken_while_hot_stays_with_its_step_in_history() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		let document = editor.active_document();
		let gdd = document.storage().expect("every document has a working copy");
		let step = shown_step_stamp(gdd.session()).expect("the rectangle is a step");
		let capture = Capture {
			frame: [DVec2::ZERO, DVec2::ONE],
			layers: BTreeMap::new(),
			pixels: None,
			has_close_up: false,
			pending_close_up_frame: None,
			sequence: 0,
		};
		let captures = HashMap::from([(step, capture)]);
		let state = panel_state(gdd, document.declarations(), Some(&captures), PAGE, &BTreeSet::new(), None);
		assert!(state.progress[0].thumbnail.is_some(), "the step shows its capture before it enters history");

		let gdd = editor.active_document_mut().storage_mut().expect("every document has a working copy");
		gdd.retire_pending_interaction().expect("retire");
		let document = editor.active_document();
		let gdd = document.storage().expect("every document has a working copy");
		let state = panel_state(gdd, document.declarations(), Some(&captures), PAGE, &BTreeSet::new(), None);
		assert!(state.progress.is_empty());
		assert_eq!(
			state.rows[0].thumbnail.as_ref().map(|thumbnail| thumbnail.whole_image_id.clone()),
			Some(whole_image_id(step)),
			"and keeps it once it has"
		);
	}

	#[tokio::test]
	async fn a_tool_names_its_step() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Select, 50., 50., 80., 80., ModifierKeys::empty()).await;

		let gdd = editor.active_document_mut().storage_mut().expect("every document has a working copy");
		gdd.retire_pending_interaction().expect("retire");
		let actions: Vec<&str> = gdd.session().history().filter_map(|delta| delta.action()).collect();
		assert_eq!(actions, ["Drew a Rectangle", "Moved a Layer"]);
	}

	#[tokio::test]
	async fn a_step_shows_before_it_enters_history() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Rectangle, 120., 0., 200., 100., ModifierKeys::empty()).await;

		let document = editor.active_document();
		let gdd = document.storage().expect("every document has a working copy");
		let state = panel_state(gdd, document.declarations(), None, PAGE, &BTreeSet::new(), None);
		let labels: Vec<&str> = state.progress.iter().map(|row| row.label.as_str()).collect();
		assert_eq!(labels, ["Drew a Rectangle", "Drew a Rectangle"], "the open draw and the closed one waiting to retire");
	}

	#[tokio::test]
	async fn a_pending_step_counts_the_changes_it_enters_history_with() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.select_tool(ToolType::Select).await;
		editor.drag_path(&[(50., 50.), (80., 80.), (110., 110.), (150., 150.)].map(DVec2::from), ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::StartTransaction).await;
		editor.handle_message(DocumentMessage::EndTransaction).await;

		let document = editor.active_document();
		let gdd = document.storage().expect("every document has a working copy");
		let pending = panel_state(gdd, document.declarations(), None, PAGE, &BTreeSet::new(), None).progress[0].ops;

		editor.active_document_mut().retire_storage_interaction();
		assert_eq!(rows(&editor)[0].deltas, pending);
	}

	#[tokio::test]
	async fn deleting_a_layer_names_its_step() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::DeleteSelectedLayers).await;
		editor.handle_message(DocumentMessage::StartTransaction).await;

		let document = editor.active_document();
		let gdd = document.storage().expect("every document has a working copy");
		let state = panel_state(gdd, document.declarations(), None, PAGE, &BTreeSet::new(), None);
		let labels: Vec<&str> = state.progress.iter().map(|row| row.label.as_str()).collect();
		assert_eq!(labels, ["Deleted a Layer", "Drew a Rectangle"]);
	}

	#[tokio::test]
	async fn a_pasted_image_names_its_step() {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		use base64::Engine;

		let png = base64::engine::general_purpose::STANDARD
			.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==")
			.unwrap();
		let insert = DocumentMessage::InsertImage {
			name: None,
			data: png.into(),
			size: glam::UVec2::ONE,
			mouse: None,
			parent_and_insert_index: None,
			place_at_origin: false,
		};
		editor.handle_message(insert).await;
		editor.handle_message(DocumentMessage::StartTransaction).await;

		let document = editor.active_document();
		let gdd = document.storage().expect("every document has a working copy");
		let state = panel_state(gdd, document.declarations(), None, PAGE, &BTreeSet::new(), None);
		let labels: Vec<&str> = state.progress.iter().map(|row| row.label.as_str()).collect();
		assert!(labels.contains(&"Added an Image"), "{labels:?}");
	}

	async fn three_rectangles() -> crate::test_utils::EditorTestUtils {
		use crate::test_utils::test_prelude::*;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		for x in [0., 150., 300.] {
			editor.drag_tool(ToolType::Rectangle, x, 0., x + 100., 100., ModifierKeys::empty()).await;
			editor.handle_message(DocumentMessage::StartTransaction).await;
			editor.handle_message(DocumentMessage::EndTransaction).await;
			editor.active_document_mut().retire_storage_interaction();
		}
		editor
	}

	fn rows(editor: &crate::test_utils::EditorTestUtils) -> Vec<HistoryRow> {
		let document = editor.active_document();
		let gdd = document.storage().expect("every document has a working copy");
		panel_state(gdd, document.declarations(), None, PAGE, &BTreeSet::new(), None).rows
	}

	#[tokio::test]
	async fn undoing_a_step_not_yet_in_history_keeps_it_listed_as_undone() {
		use crate::test_utils::test_prelude::*;

		let mut editor = three_rectangles().await;
		editor.drag_tool(ToolType::Ellipse, 0., 150., 100., 250., ModifierKeys::empty()).await;
		editor.handle_message(DocumentMessage::DocumentHistoryBackward).await;

		let rows = rows(&editor);
		assert_eq!(rows[0].label, "Drew an Ellipse");
		assert!(rows[0].undone, "the ellipse stays on the panel, undone");
		assert!(rows[1].head);
	}

	/// Bringing a deletion back onto a stack that grew on the deleted layer since removes the layer and reconnects the
	/// newer one to what was below it, rather than leaving it on nothing.
	#[tokio::test]
	async fn bringing_a_deletion_back_onto_a_grown_stack_reconnects_it() {
		use crate::test_utils::test_prelude::*;

		async fn close_step(editor: &mut EditorTestUtils) {
			editor.handle_message(DocumentMessage::StartTransaction).await;
			editor.handle_message(DocumentMessage::EndTransaction).await;
			editor.active_document_mut().retire_storage_interaction();
		}
		fn panel_rows(editor: &EditorTestUtils, following: Option<Rev>) -> Vec<HistoryRow> {
			let document = editor.active_document();
			let gdd = document.storage().expect("every document has a working copy");
			panel_state(gdd, document.declarations(), None, PAGE, &BTreeSet::new(), following).rows
		}

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		editor.drag_tool(ToolType::Rectangle, 0., 0., 100., 100., ModifierKeys::empty()).await;
		editor.drag_tool(ToolType::Ellipse, 150., 0., 250., 100., ModifierKeys::empty()).await;
		close_step(&mut editor).await;
		let ellipse = editor
			.active_document()
			.network_interface
			.selected_nodes()
			.selected_layers(editor.active_document().metadata())
			.next()
			.expect("the ellipse is selected");
		editor.handle_message(NodeGraphMessage::DeleteSelectedNodes { delete_children: true }).await;
		close_step(&mut editor).await;

		let rows = panel_rows(&editor, None);
		editor.handle_message(HistoryMessage::GoBack { id: rows[1].id.clone() }).await;
		editor.drag_tool(ToolType::Rectangle, 300., 0., 350., 50., ModifierKeys::empty()).await;
		close_step(&mut editor).await;

		let branch = panel_rows(&editor, None).into_iter().flat_map(|row| row.branches).next().expect("the deletion is left on a branch");
		let deletion = panel_rows(&editor, parse_rev(&branch.id)).into_iter().find(|row| row.abandoned).expect("the deletion is off the line");
		editor.handle_message(HistoryMessage::BringBack { id: deletion.id }).await;

		let document = editor.active_document();
		let layers: Vec<_> = document.metadata().all_layers().collect();
		assert!(!layers.contains(&ellipse), "the deletion took the ellipse");
		assert_eq!(layers.len(), 2, "both rectangles are still drawn: {layers:?}");
		let violations = document.network_interface.validate_invariants();
		assert!(violations.is_empty(), "{violations:#?}");
	}

	fn layer_count(editor: &crate::test_utils::EditorTestUtils) -> usize {
		editor.active_document().metadata().all_layers().count()
	}

	#[tokio::test]
	async fn removing_a_step_and_then_an_earlier_one_reopens() {
		use crate::messages::portfolio::document::utility_types::network_interface::storage_metadata::build_interface_from_storage;

		let mut editor = three_rectangles().await;
		let second = rows(&editor)[1].id.clone();
		editor.handle_message(HistoryMessage::RemoveStep { id: second }).await;
		// The first rectangle's step brought the layer subgraph the third one is built from
		let first = rows(&editor).into_iter().rfind(|row| row.label.contains("Rectangle")).expect("the first rectangle").id;
		editor.handle_message(HistoryMessage::RemoveStep { id: first }).await;
		assert_eq!(layer_count(&editor), 1);
		let violations = editor.active_document().network_interface.validate_invariants();
		assert!(violations.is_empty(), "{violations:#?}");

		let document = editor.active_document();
		let gdd = document.storage().expect("every document has a working copy").clone();
		let registry = gdd.registry().clone();
		let (working, layout) = gdd.into_storage();
		let reopened = document_format::GddV1::open_in(working, layout).await.expect("reopen");
		assert_eq!(reopened.registry(), &registry);
		let (network, nodes, networks) = reopened.registry().to_runtime_with_full_metadata(document.declarations(), reopened.blobs()).expect("convert");
		let interface = build_interface_from_storage(network, nodes, networks);
		let violations = interface.validate_invariants();
		assert!(violations.is_empty(), "{violations:#?}");
	}

	#[tokio::test]
	async fn removing_a_step_is_undone_and_redone_like_any_other() {
		let mut editor = three_rectangles().await;
		let second = rows(&editor)[1].id.clone();
		editor.handle_message(HistoryMessage::RemoveStep { id: second }).await;
		assert_eq!(layer_count(&editor), 2);

		editor.handle_message(DocumentMessage::DocumentHistoryBackward).await;
		assert_eq!(layer_count(&editor), 3, "undo brings the removed rectangle back");
		editor.handle_message(DocumentMessage::DocumentHistoryForward).await;
		assert_eq!(layer_count(&editor), 2, "redo removes it again");
		editor.handle_message(DocumentMessage::DocumentHistoryBackward).await;
		assert_eq!(layer_count(&editor), 3, "and undo takes the removal back again");
	}

	#[tokio::test]
	async fn undo_continues_past_a_taken_back_head_move() {
		let mut editor = three_rectangles().await;
		let first = rows(&editor)[2].id.clone();
		editor.handle_message(HistoryMessage::GoBack { id: first }).await;
		assert_eq!(layer_count(&editor), 1);

		editor.handle_message(DocumentMessage::DocumentHistoryBackward).await;
		assert_eq!(layer_count(&editor), 3, "undo takes the head move back");
		editor.handle_message(DocumentMessage::DocumentHistoryBackward).await;
		assert_eq!(layer_count(&editor), 2, "and then undoes the third rectangle");
	}

	#[tokio::test]
	async fn previewing_a_step_shows_it_until_the_preview_ends_without_changing_history() {
		let mut editor = three_rectangles().await;
		let before = rows(&editor);
		let first = before[2].id.clone();

		editor.handle_message(HistoryMessage::Preview { id: Some(first.clone()) }).await;
		assert_eq!(layer_count(&editor), 1, "the first rectangle's step shows one rectangle");
		assert_eq!(editor.active_document().previewed_history_step(), parse_rev(&first));

		editor.handle_message(HistoryMessage::Preview { id: None }).await;
		assert_eq!(layer_count(&editor), 3);
		assert_eq!(editor.active_document().previewed_history_step(), None);
		assert_eq!(rows(&editor), before, "previewing leaves history as it was");
	}

	#[tokio::test]
	async fn editing_while_previewing_continues_from_the_previewed_step() {
		use crate::test_utils::test_prelude::*;

		let mut editor = three_rectangles().await;
		let first = rows(&editor)[2].id.clone();

		editor.handle_message(HistoryMessage::Preview { id: Some(first.clone()) }).await;
		editor.drag_tool(ToolType::Ellipse, 0., 150., 100., 250., ModifierKeys::empty()).await;
		editor.active_document_mut().retire_storage_interaction();

		assert_eq!(editor.active_document().previewed_history_step(), None);
		assert_eq!(layer_count(&editor), 2, "the ellipse is drawn next to the first rectangle only");
		let rows = rows(&editor);
		assert_eq!(rows[0].label, "Drew an Ellipse");
		let previewed = rows.iter().find(|row| row.id == first).expect("the previewed step is on the line");
		assert_eq!(previewed.branches.len(), 1, "the steps after it stay as a branch");
		let violations = editor.active_document().network_interface.validate_invariants();
		assert!(violations.is_empty(), "{violations:#?}");
	}
}
