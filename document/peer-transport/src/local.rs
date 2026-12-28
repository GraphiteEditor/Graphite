//! A room among the editor windows of one origin, carried by a medium that broadcasts to every endpoint in the room.

use crate::incoming::{ArrivalSource, Incoming};
use crate::packet::{MAX_PACKET_BYTES, PacketError, SyncPacket};
use crate::transport::{Transport, TransportEvent, TransportPeerId};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};

/// Broadcasts between the endpoints of one local room.
pub trait LocalMedium: Send + Sync {
	/// Sends `envelope` to every other endpoint in the room.
	fn post(&mut self, envelope: Vec<u8>);
	/// Reports `peer` through [`Mailbox::peer_gone`] once its window goes away.
	fn watch(&mut self, peer: TransportPeerId);
	fn close(&mut self);
}

#[derive(Serialize, Deserialize)]
enum Recipients {
	One(u128),
	AllBut(Option<u128>),
}

#[derive(Serialize, Deserialize)]
enum Envelope {
	Hello {
		from: u128,
	},
	Present {
		from: u128,
		to: u128,
	},
	Packet {
		from: u128,
		to: Recipients,
		#[serde(with = "serde_bytes")]
		bytes: Vec<u8>,
	},
	Leaving {
		from: u128,
	},
}

/// What reaches an endpoint of a local room.
pub enum LocalEvent {
	PeerConnected(TransportPeerId),
	PeerDisconnected(TransportPeerId),
	Message(TransportPeerId, Vec<u8>),
}

enum Arrival {
	Envelope(Vec<u8>),
	Gone(TransportPeerId),
}

#[derive(Default)]
struct MailboxState {
	arrivals: VecDeque<Arrival>,
	waker: Option<Waker>,
	closed: bool,
}

impl ArrivalSource for Mutex<MailboxState> {
	fn poll_arrival(&self, cx: &mut Context<'_>) -> Poll<bool> {
		let mut state = self.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
		if !state.arrivals.is_empty() {
			return Poll::Ready(true);
		}
		if state.closed {
			return Poll::Ready(false);
		}
		state.waker = Some(cx.waker().clone());
		Poll::Pending
	}
}

/// Where a medium delivers what reaches its endpoint.
#[derive(Clone, Default)]
pub struct Mailbox(Arc<Mutex<MailboxState>>);

impl Mailbox {
	pub fn deliver(&self, envelope: Vec<u8>) {
		self.push(Arrival::Envelope(envelope));
	}

	pub fn peer_gone(&self, peer: TransportPeerId) {
		self.push(Arrival::Gone(peer));
	}

	fn push(&self, arrival: Arrival) {
		let mut state = self.lock();
		if state.closed {
			return;
		}
		state.arrivals.push_back(arrival);
		if let Some(waker) = state.waker.take() {
			waker.wake();
		}
	}

	fn close(&self) {
		let mut state = self.lock();
		state.closed = true;
		state.arrivals.clear();
		if let Some(waker) = state.waker.take() {
			waker.wake();
		}
	}

	fn take(&self) -> Vec<Arrival> {
		self.lock().arrivals.drain(..).collect()
	}

	fn lock(&self) -> MutexGuard<'_, MailboxState> {
		self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
	}
}

/// One endpoint of a local room.
pub struct LocalChannel {
	id: TransportPeerId,
	medium: Box<dyn LocalMedium>,
	mailbox: Mailbox,
	peers: HashSet<TransportPeerId>,
	closed: bool,
}

impl LocalChannel {
	/// Joins the room of `medium`, which delivers into `mailbox`, as the endpoint `id`.
	pub fn join(id: u128, medium: impl LocalMedium + 'static, mailbox: Mailbox) -> Self {
		let id = peer_id(id);
		let mut channel = Self {
			id,
			medium: Box::new(medium),
			mailbox,
			peers: HashSet::new(),
			closed: false,
		};
		channel.post(&Envelope::Hello { from: id.0.as_u128() });
		channel
	}

	pub fn incoming(&self) -> Incoming {
		Incoming::new(self.mailbox.0.clone())
	}

	fn post(&mut self, envelope: &Envelope) {
		match rmp_serde::to_vec(envelope) {
			Ok(bytes) => self.medium.post(bytes),
			Err(error) => log::error!("Encoding a local room envelope failed: {error}"),
		}
	}

	/// Sends `bytes` to `to` if it is in the room.
	pub fn send_message(&mut self, to: TransportPeerId, bytes: Vec<u8>) {
		if self.peers.contains(&to) {
			self.post_message(Recipients::One(to.0.as_u128()), bytes);
		}
	}

	/// Sends `bytes` to every other endpoint in the room, except `excluded`.
	pub fn broadcast_message(&mut self, excluded: Option<TransportPeerId>, bytes: Vec<u8>) {
		self.post_message(Recipients::AllBut(excluded.map(|peer| peer.0.as_u128())), bytes);
	}

	pub fn poll_messages(&mut self) -> Vec<LocalEvent> {
		let mut events = Vec::new();
		for arrival in self.mailbox.take() {
			match arrival {
				Arrival::Envelope(bytes) => match rmp_serde::from_slice(&bytes) {
					Ok(envelope) => self.receive(envelope, &mut events),
					Err(error) => log::warn!("Ignoring a malformed local room envelope: {error}"),
				},
				Arrival::Gone(peer) => self.disconnect(peer, &mut events),
			}
		}
		events
	}

	fn post_message(&mut self, to: Recipients, bytes: Vec<u8>) {
		self.post(&Envelope::Packet { from: self.id.0.as_u128(), to, bytes });
	}

	fn connect(&mut self, peer: TransportPeerId, events: &mut Vec<LocalEvent>) {
		if peer != self.id && self.peers.insert(peer) {
			self.medium.watch(peer);
			events.push(LocalEvent::PeerConnected(peer));
		}
	}

	fn disconnect(&mut self, peer: TransportPeerId, events: &mut Vec<LocalEvent>) {
		if self.peers.remove(&peer) {
			events.push(LocalEvent::PeerDisconnected(peer));
		}
	}

	fn receive(&mut self, envelope: Envelope, events: &mut Vec<LocalEvent>) {
		let me = self.id.0.as_u128();
		match envelope {
			Envelope::Hello { from } => {
				self.connect(peer_id(from), events);
				self.post(&Envelope::Present { from: me, to: from });
			}
			Envelope::Present { from, to } if to == me => self.connect(peer_id(from), events),
			Envelope::Present { .. } => {}
			Envelope::Packet { from, to, bytes } => {
				let from = peer_id(from);
				let addressed = match to {
					Recipients::One(to) => to == me,
					Recipients::AllBut(excluded) => excluded != Some(me),
				};
				if addressed && self.peers.contains(&from) {
					events.push(LocalEvent::Message(from, bytes));
				}
			}
			Envelope::Leaving { from } => self.disconnect(peer_id(from), events),
		}
	}
}

impl Transport for LocalChannel {
	fn send(&mut self, to: TransportPeerId, packet: &SyncPacket) -> Result<(), PacketError> {
		if self.peers.contains(&to) {
			self.send_message(to, packet.encode()?.into_vec());
		}
		Ok(())
	}

	fn broadcast_except(&mut self, excluded: Option<TransportPeerId>, packet: &SyncPacket) -> Result<(), PacketError> {
		self.broadcast_message(excluded, packet.encode()?.into_vec());
		Ok(())
	}

	fn poll(&mut self) -> Vec<TransportEvent> {
		let events = self.poll_messages().into_iter().map(|event| match event {
			LocalEvent::PeerConnected(peer) => TransportEvent::PeerConnected(peer),
			LocalEvent::PeerDisconnected(peer) => TransportEvent::PeerDisconnected(peer),
			LocalEvent::Message(from, bytes) if bytes.len() > MAX_PACKET_BYTES => TransportEvent::Malformed(from, PacketError::TooLarge(bytes.len())),
			LocalEvent::Message(from, bytes) => match SyncPacket::decode(&bytes) {
				Ok(packet) => TransportEvent::Packet(from, packet),
				Err(error) => TransportEvent::Malformed(from, error),
			},
		});
		events.collect()
	}

	fn close(&mut self) {
		if self.closed {
			return;
		}
		self.closed = true;
		self.post(&Envelope::Leaving { from: self.id.0.as_u128() });
		self.medium.close();
		self.mailbox.close();
	}
}

impl Drop for LocalChannel {
	fn drop(&mut self) {
		self.close();
	}
}

fn peer_id(id: u128) -> TransportPeerId {
	TransportPeerId(uuid::Uuid::from_u128(id))
}

/// Local rooms within one process. A dropped endpoint counts as its window going away.
#[derive(Clone, Default)]
pub struct MemoryRooms {
	state: Arc<Mutex<MemoryRoomsState>>,
}

#[derive(Default)]
struct MemoryRoomsState {
	rooms: HashMap<String, Vec<(TransportPeerId, Mailbox)>>,
	next_peer: u128,
}

impl MemoryRooms {
	pub fn join(&self, room: &str) -> LocalChannel {
		let mailbox = Mailbox::default();
		let id = {
			let mut state = self.lock();
			state.next_peer += 1;
			let id = peer_id(state.next_peer);
			state.rooms.entry(room.to_string()).or_default().push((id, mailbox.clone()));
			id
		};
		let medium = MemoryMedium {
			rooms: self.clone(),
			room: room.to_string(),
			id,
			left: false,
		};
		LocalChannel::join(id.0.as_u128(), medium, mailbox)
	}

	fn lock(&self) -> MutexGuard<'_, MemoryRoomsState> {
		self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
	}
}

struct MemoryMedium {
	rooms: MemoryRooms,
	room: String,
	id: TransportPeerId,
	left: bool,
}

impl MemoryMedium {
	fn others(&self) -> Vec<Mailbox> {
		let state = self.rooms.lock();
		let members = state.rooms.get(&self.room).into_iter().flatten();
		members.filter(|(peer, _)| *peer != self.id).map(|(_, mailbox)| mailbox.clone()).collect()
	}
}

impl LocalMedium for MemoryMedium {
	fn post(&mut self, envelope: Vec<u8>) {
		if self.left {
			return;
		}
		for mailbox in self.others() {
			mailbox.deliver(envelope.clone());
		}
	}

	fn watch(&mut self, _peer: TransportPeerId) {}

	fn close(&mut self) {
		if self.left {
			return;
		}
		self.left = true;
		let others = self.others();
		let mut state = self.rooms.lock();
		if let Some(members) = state.rooms.get_mut(&self.room) {
			members.retain(|(peer, _)| *peer != self.id);
			if members.is_empty() {
				state.rooms.remove(&self.room);
			}
		}
		drop(state);
		for mailbox in others {
			mailbox.peer_gone(self.id);
		}
	}
}

impl Drop for MemoryMedium {
	fn drop(&mut self) {
		self.close();
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::packet::{Role, SyncPacket};

	fn hello(role: Role) -> SyncPacket {
		SyncPacket::Hello {
			peer: document_graph_storage::PeerId(1),
			user: document_graph_storage::UserId(1),
			role,
			may_host: true,
			epoch: 0,
			seq: 0,
		}
	}

	#[test]
	fn endpoints_discover_each_other_and_exchange_packets() {
		let rooms = MemoryRooms::default();
		let mut first = rooms.join("room");
		let mut second = rooms.join("room");
		let mut elsewhere = rooms.join("other");

		assert!(matches!(first.poll()[..], [TransportEvent::PeerConnected(peer)] if peer == second.id));
		assert!(matches!(second.poll()[..], [TransportEvent::PeerConnected(peer)] if peer == first.id));

		first.send(second.id, &hello(Role::Host)).unwrap();
		second.broadcast(&hello(Role::Guest)).unwrap();
		assert!(matches!(second.poll()[..], [TransportEvent::Packet(from, SyncPacket::Hello { role: Role::Host, .. })] if from == first.id));
		assert!(matches!(first.poll()[..], [TransportEvent::Packet(from, SyncPacket::Hello { role: Role::Guest, .. })] if from == second.id));
		assert!(elsewhere.poll().is_empty());
	}

	#[test]
	fn a_dropped_endpoint_is_reported_gone() {
		let rooms = MemoryRooms::default();
		let mut first = rooms.join("room");
		let second = rooms.join("room");
		first.poll();
		let second_id = second.id;

		drop(second);
		assert!(matches!(first.poll()[..], [TransportEvent::PeerDisconnected(peer)] if peer == second_id));
	}
}
