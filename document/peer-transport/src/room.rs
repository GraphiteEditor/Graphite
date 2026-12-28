use crate::incoming::{ArrivalSource, Incoming};
use crate::packet::{MAX_PACKET_BYTES, PacketError, SyncPacket};
use crate::transport::PeerBuild;
use crate::transport::{Transfer, Transport, TransportEvent, TransportPeerId};
use crate::{BUILD, BUILD_COMMITTED_AT};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use futures::StreamExt;
use futures::channel::mpsc::UnboundedSender;
use matchbox_socket::{MessageLoopFuture, Packet, PeerState, WebRtcSocket};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

const CHANNEL: usize = 0;
/// With its flag byte, a frame is the largest SCTP message every browser accepts.
const CHUNK_BYTES: usize = 16 * 1024 - 1;
const FRAME_FINAL: u8 = 1;
const FRAME_MORE: u8 = 0;
/// Opens a packet of several frames, followed by its total length.
const FRAME_START: u8 = 2;
/// The first frame on every link, followed by [`BUILD_COMMITTED_AT`] as a little endian `u64` and [`BUILD`]. Its
/// layout must never change.
const FRAME_BUILD: u8 = 3;
const DEFLATE_FROM_BYTES: usize = CHUNK_BYTES;
const PACKET_RAW: u8 = 0;
const PACKET_DEFLATED: u8 = 1;

fn build_frame() -> Packet {
	[&[FRAME_BUILD], BUILD_COMMITTED_AT.to_le_bytes().as_slice(), BUILD.as_bytes()].concat().into()
}

fn announced_build(frame: &[u8]) -> Option<PeerBuild> {
	let (&FRAME_BUILD, build) = frame.split_first()? else { return None };
	let (committed_at, hash) = build.split_first_chunk()?;
	Some(PeerBuild {
		hash: String::from_utf8(hash.to_vec()).ok()?,
		committed_at: u64::from_le_bytes(*committed_at),
	})
}

/// Prefix the packet with its encoding, deflating it if it spans several frames.
fn compress(bytes: &[u8]) -> Result<Vec<u8>, PacketError> {
	let raw = || [&[PACKET_RAW], bytes].concat();
	if bytes.len() < DEFLATE_FROM_BYTES {
		return Ok(raw());
	}

	let mut encoder = DeflateEncoder::new(vec![PACKET_DEFLATED], Compression::default());
	encoder.write_all(bytes)?;
	let deflated = encoder.finish()?;
	Ok(if deflated.len() <= bytes.len() { deflated } else { raw() })
}

fn inflate(bytes: &[u8]) -> Result<Cow<'_, [u8]>, PacketError> {
	match bytes.split_first() {
		Some((&PACKET_RAW, body)) => Ok(Cow::Borrowed(body)),
		Some((&PACKET_DEFLATED, body)) => {
			let mut inflated = Vec::new();
			// One byte more reveals an oversized packet
			DeflateDecoder::new(body).take(MAX_PACKET_BYTES as u64 + 1).read_to_end(&mut inflated)?;
			if inflated.len() > MAX_PACKET_BYTES {
				return Err(PacketError::TooLarge(inflated.len()));
			}
			Ok(Cow::Owned(inflated))
		}
		Some((&encoding, _)) => Err(PacketError::UnknownEncoding(encoding)),
		None => Err(PacketError::Empty),
	}
}

/// Split a packet into `[flag][bytes]` chunks, the last carrying [`FRAME_FINAL`]. A packet of several frames opens
/// with [`FRAME_START`] and its length.
fn frames(bytes: &[u8]) -> Vec<Packet> {
	if bytes.len() <= CHUNK_BYTES {
		return vec![std::iter::once(FRAME_FINAL).chain(bytes.iter().copied()).collect()];
	}

	let total = (bytes.len() as u32).to_le_bytes();
	let (first, rest) = bytes.split_at(CHUNK_BYTES - total.len());
	let chunks: Vec<&[u8]> = rest.chunks(CHUNK_BYTES).collect();

	let start = [&[FRAME_START], total.as_slice(), first].concat().into();
	let following = chunks.iter().enumerate().map(|(index, chunk)| {
		let flag = if index + 1 == chunks.len() { FRAME_FINAL } else { FRAME_MORE };
		std::iter::once(flag).chain(chunk.iter().copied()).collect()
	});
	std::iter::once(start).chain(following).collect()
}

/// Per-peer reassembly of framed packets. The channel is ordered per peer, so a packet ends at its first [`FRAME_FINAL`].
struct Reassembler {
	partial: HashMap<TransportPeerId, Vec<u8>>,
	announced: HashMap<TransportPeerId, usize>,
	limit: usize,
}

impl Default for Reassembler {
	fn default() -> Self {
		Self {
			partial: HashMap::new(),
			announced: HashMap::new(),
			// The encoding tag comes on top of the packet
			limit: MAX_PACKET_BYTES + 1,
		}
	}
}

/// A peer's packet grew past the limit, and its partial bytes were discarded.
#[derive(Debug, PartialEq)]
struct Oversized;

impl Reassembler {
	/// The packet's bytes once its final frame lands.
	fn accept(&mut self, peer: TransportPeerId, frame: &[u8]) -> Result<Option<Vec<u8>>, Oversized> {
		let Some((&flag, mut chunk)) = frame.split_first() else { return Ok(None) };
		if flag == FRAME_START {
			let Some((total, rest)) = chunk.split_first_chunk() else { return Ok(None) };
			self.announced.insert(peer, u32::from_le_bytes(*total) as usize);
			chunk = rest;
		}

		let buffer = self.partial.entry(peer).or_default();
		if buffer.len() + chunk.len() > self.limit {
			self.forget(peer);
			return Err(Oversized);
		}
		buffer.extend_from_slice(chunk);

		if flag != FRAME_FINAL {
			return Ok(None);
		}
		self.announced.remove(&peer);
		Ok(Some(std::mem::take(buffer)))
	}

	fn forget(&mut self, peer: TransportPeerId) {
		self.partial.remove(&peer);
		self.announced.remove(&peer);
	}

	/// The bytes of the announced packets still arriving.
	fn transfer(&self) -> Option<Transfer> {
		let received = self.announced.keys().filter_map(|peer| self.partial.get(peer)).map(Vec::len).sum();
		let total = self.announced.values().sum();
		(total > 0).then_some(Transfer { received, total })
	}
}

#[derive(Debug, Default)]
struct Inbox {
	packets: VecDeque<(TransportPeerId, Packet)>,
	waker: Option<Waker>,
	/// The socket loop ended, so nothing more will arrive.
	closed: bool,
}

impl Inbox {
	fn wake(&mut self) {
		if let Some(waker) = self.waker.take() {
			waker.wake();
		}
	}
}

fn lock(inbox: &Mutex<Inbox>) -> std::sync::MutexGuard<'_, Inbox> {
	inbox.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl ArrivalSource for Mutex<Inbox> {
	fn poll_arrival(&self, cx: &mut Context<'_>) -> Poll<bool> {
		let mut inbox = lock(self);
		if !inbox.packets.is_empty() {
			return Poll::Ready(true);
		}
		if inbox.closed {
			return Poll::Ready(false);
		}
		inbox.waker = Some(cx.waker().clone());
		Poll::Pending
	}
}

/// One matchbox room over WebRTC, with packets split into frames and reassembled per peer.
pub struct Room {
	socket: WebRtcSocket,
	outgoing: UnboundedSender<(TransportPeerId, Packet)>,
	inbox: Arc<Mutex<Inbox>>,
	incoming: Reassembler,
	/// Peers whose build matches, the only ones reported and sent to.
	compatible: HashSet<TransportPeerId>,
	/// Peers refused or dropped for an oversized packet, ignored until they leave.
	dropped: HashSet<TransportPeerId>,
}

impl Room {
	/// The returned future must be polled for as long as the room lives.
	pub fn connect(signaling_url: &str) -> (Self, MessageLoopFuture) {
		// WebRTC's DTLS goes through rustls, which needs one provider chosen when several are linked.
		#[cfg(not(target_family = "wasm"))]
		let _ = rustls::crypto::ring::default_provider().install_default();

		let (mut socket, driver) = WebRtcSocket::new_reliable(signaling_url);
		let (outgoing, mut received) = socket.take_channel(CHANNEL).expect("a reliable socket has its one channel").split();
		let inbox = Arc::new(Mutex::new(Inbox::default()));

		// The forwarder ends when the socket loop returns and drops its senders.
		let forwarder = {
			let inbox = Arc::clone(&inbox);
			async move {
				while let Some(arrived) = received.next().await {
					let mut inbox = lock(&inbox);
					inbox.packets.push_back(arrived);
					inbox.wake();
				}
				let mut inbox = lock(&inbox);
				inbox.closed = true;
				inbox.wake();
			}
		};
		let driver: MessageLoopFuture = Box::pin(async move {
			let (result, ()) = futures::join!(driver, forwarder);
			result
		});

		(
			Self {
				socket,
				outgoing,
				inbox,
				incoming: Reassembler::default(),
				compatible: HashSet::new(),
				dropped: HashSet::new(),
			},
			driver,
		)
	}

	pub fn incoming(&self) -> Incoming {
		Incoming::new(Arc::clone(&self.inbox))
	}

	/// Accepts the peer if its first frame names this build.
	fn greet(&mut self, peer: TransportPeerId, frame: &[u8]) -> Option<TransportEvent> {
		let build = announced_build(frame);
		if build.as_ref().is_some_and(|build| build.hash == BUILD) {
			self.compatible.insert(peer);
			return Some(TransportEvent::PeerConnected(peer));
		}

		log::warn!("Refusing link {peer}, which runs build {build:?} instead of {BUILD}");
		self.dropped.insert(peer);
		Some(TransportEvent::Incompatible(peer, build))
	}

	fn drop_oversized(&mut self, peer: TransportPeerId, events: &mut Vec<TransportEvent>) {
		log::warn!("Dropping link {peer}, whose packet grew past {MAX_PACKET_BYTES} bytes");
		self.compatible.remove(&peer);
		self.dropped.insert(peer);
		events.push(TransportEvent::PeerDisconnected(peer));
	}

	fn send_chunks(&mut self, bytes: &[u8], peers: &[TransportPeerId]) {
		for frame in frames(bytes) {
			for &peer in peers {
				// Fails only once the socket loop ended, which its future reports.
				if self.outgoing.unbounded_send((peer, frame.clone())).is_err() {
					return;
				}
			}
		}
	}
}

impl Transport for Room {
	fn send(&mut self, to: TransportPeerId, packet: &SyncPacket) -> Result<(), PacketError> {
		if !self.compatible.contains(&to) {
			return Ok(());
		}
		let bytes = compress(&packet.encode()?)?;
		self.send_chunks(&bytes, &[to]);
		Ok(())
	}

	fn broadcast_except(&mut self, excluded: Option<TransportPeerId>, packet: &SyncPacket) -> Result<(), PacketError> {
		let bytes = compress(&packet.encode()?)?;
		let peers: Vec<_> = self.compatible.iter().copied().filter(|&peer| Some(peer) != excluded).collect();
		self.send_chunks(&bytes, &peers);
		Ok(())
	}

	fn poll(&mut self) -> Vec<TransportEvent> {
		let mut events = Vec::new();

		// Errs only once the socket loop ended, which its future reports, after handing over the changes before that.
		for (peer, state) in self.socket.try_update_peers().unwrap_or_default() {
			match state {
				// Reported once its build frame arrives
				PeerState::Connected => {
					if self.outgoing.unbounded_send((peer, build_frame())).is_err() {
						log::error!("Greeting link {peer} failed, as the socket loop ended");
					}
				}
				PeerState::Disconnected => {
					self.incoming.forget(peer);
					self.dropped.remove(&peer);
					if self.compatible.remove(&peer) {
						events.push(TransportEvent::PeerDisconnected(peer));
					}
				}
			}
		}

		let received: Vec<_> = lock(&self.inbox).packets.drain(..).collect();
		for (peer, frame) in received {
			if self.dropped.contains(&peer) {
				continue;
			}
			if !self.compatible.contains(&peer) {
				events.extend(self.greet(peer, &frame));
				continue;
			}
			let bytes = match self.incoming.accept(peer, &frame) {
				Ok(Some(bytes)) => bytes,
				Ok(None) => continue,
				Err(Oversized) => {
					self.drop_oversized(peer, &mut events);
					continue;
				}
			};

			let inflated = match inflate(&bytes) {
				Err(PacketError::TooLarge(_)) => {
					self.drop_oversized(peer, &mut events);
					continue;
				}
				inflated => inflated,
			};
			events.push(match inflated.and_then(|bytes| SyncPacket::decode(&bytes)) {
				Ok(packet) => TransportEvent::Packet(peer, packet),
				Err(error) => TransportEvent::Malformed(peer, error),
			});
		}

		events
	}

	fn close(&mut self) {
		self.socket.close();
	}

	fn incoming_transfer(&self) -> Option<Transfer> {
		self.incoming.transfer()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use futures::FutureExt;

	fn peer(byte: u128) -> TransportPeerId {
		TransportPeerId(uuid::Uuid::from_u128(byte))
	}

	#[test]
	fn the_inbox_wakes_on_arrival_and_reports_the_end() {
		let inbox = Arc::new(Mutex::new(Inbox::default()));
		let incoming = Incoming::new(Arc::clone(&inbox));

		assert_eq!(incoming.wait().now_or_never(), None, "nothing arrived yet");

		lock(&inbox).packets.push_back((peer(1), Packet::from_static(&[FRAME_FINAL, 7])));
		assert_eq!(incoming.wait().now_or_never(), Some(true), "an arrival resolves the wait");
		assert_eq!(incoming.wait().now_or_never(), Some(true), "and keeps it resolved until the inbox is drained");

		lock(&inbox).packets.clear();
		assert_eq!(incoming.wait().now_or_never(), None, "drained: pending again");

		lock(&inbox).closed = true;
		assert_eq!(incoming.wait().now_or_never(), Some(false), "the end of the loop resolves the wait for good");
	}

	fn round_trip(bytes: &[u8]) -> Vec<Vec<u8>> {
		let mut incoming = Reassembler::default();

		frames(bytes).into_iter().filter_map(|frame| incoming.accept(peer(1), &frame).unwrap()).collect()
	}

	#[test]
	fn the_build_frame_names_this_build() {
		let this_build = PeerBuild {
			hash: BUILD.into(),
			committed_at: BUILD_COMMITTED_AT,
		};
		assert_eq!(announced_build(&build_frame()), Some(this_build));

		let frame = [&[FRAME_BUILD], 7_u64.to_le_bytes().as_slice(), b"ab"].concat();
		let other_build = PeerBuild { hash: "ab".into(), committed_at: 7 };
		assert_eq!(announced_build(&frame), Some(other_build));

		assert_eq!(announced_build(&frames(b"hello")[0]), None, "a build that never sent a build frame names none");
	}

	#[test]
	fn a_packet_spanning_several_frames_is_deflated() {
		let bytes: Vec<u8> = (0..CHUNK_BYTES * 8).map(|index| (index % 7) as u8).collect();
		let compressed = compress(&bytes).unwrap();

		assert_eq!(compressed[0], PACKET_DEFLATED);
		assert!(frames(&compressed).len() < frames(&bytes).len(), "deflating saved no frame");
		assert_eq!(inflate(&compressed).unwrap(), bytes.as_slice());
	}

	#[test]
	fn a_packet_that_does_not_shrink_is_sent_raw() {
		let mut state = 1_u32;
		let noise: Vec<u8> = (0..CHUNK_BYTES * 4)
			.map(|_| {
				state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
				(state >> 24) as u8
			})
			.collect();
		let compressed = compress(&noise).unwrap();

		assert_eq!(compressed[0], PACKET_RAW);
		assert_eq!(inflate(&compressed).unwrap(), noise.as_slice());
	}

	#[test]
	fn a_packet_within_one_frame_is_sent_raw() {
		let bytes = b"hello".to_vec();
		let compressed = compress(&bytes).unwrap();

		assert_eq!(compressed[0], PACKET_RAW);
		assert_eq!(inflate(&compressed).unwrap(), bytes.as_slice());
	}

	#[test]
	fn a_packet_with_an_unknown_encoding_is_rejected() {
		assert!(matches!(inflate(&[7, 1, 2]), Err(PacketError::UnknownEncoding(7))));
		assert!(matches!(inflate(&[]), Err(PacketError::Empty)));
	}

	#[test]
	fn a_small_packet_is_one_frame() {
		let bytes = b"hello".to_vec();
		let framed = frames(&bytes);

		assert_eq!(framed.len(), 1);
		assert_eq!(framed[0][0], FRAME_FINAL);
		assert_eq!(round_trip(&bytes), vec![bytes]);
	}

	#[test]
	fn an_empty_packet_still_produces_one_frame() {
		let framed = frames(&[]);

		assert_eq!(framed.len(), 1, "an empty packet must still be framed");
		assert_eq!(framed[0][0], FRAME_FINAL);
		assert_eq!(round_trip(&[]), vec![Vec::<u8>::new()]);
	}

	#[test]
	fn packets_around_the_chunk_boundary_round_trip() {
		for length in [CHUNK_BYTES - 1, CHUNK_BYTES, CHUNK_BYTES + 1, CHUNK_BYTES * 3 + 7] {
			let bytes: Vec<u8> = (0..length).map(|index| (index % 251) as u8).collect();
			let framed = frames(&bytes);

			let expected_frames = if length <= CHUNK_BYTES { 1 } else { (length + 4).div_ceil(CHUNK_BYTES) };
			assert_eq!(framed.len(), expected_frames, "wrong frame count for {length} bytes");
			assert!(framed.iter().all(|frame| frame.len() <= CHUNK_BYTES + 1), "a frame exceeded the SCTP limit");
			assert!(framed.iter().skip(1).rev().skip(1).all(|frame| frame[0] == FRAME_MORE), "only the last frame is final");
			assert_eq!(framed.last().expect("at least one frame")[0], FRAME_FINAL);

			assert_eq!(round_trip(&bytes), vec![bytes], "{length} bytes did not round trip");
		}
	}

	#[test]
	fn a_packet_of_several_frames_reports_its_progress() {
		let sender = peer(1);
		let mut incoming = Reassembler::default();
		let bytes = vec![5; CHUNK_BYTES * 2];
		let framed = frames(&bytes);

		assert_eq!(framed[0][0], FRAME_START);
		assert_eq!(incoming.transfer(), None, "nothing announced yet");

		assert_eq!(incoming.accept(sender, &framed[0]), Ok(None));
		let received = CHUNK_BYTES - 4;
		assert_eq!(incoming.transfer(), Some(Transfer { received, total: bytes.len() }));

		for frame in &framed[1..framed.len() - 1] {
			assert_eq!(incoming.accept(sender, frame), Ok(None));
		}
		assert_eq!(incoming.accept(sender, framed.last().unwrap()), Ok(Some(bytes)));
		assert_eq!(incoming.transfer(), None, "a finished packet is no longer in progress");
	}

	#[test]
	fn interleaved_peers_reassemble_separately() {
		let (first, second) = (peer(1), peer(2));
		let mut incoming = Reassembler::default();

		let long: Vec<u8> = (0..CHUNK_BYTES + 32).map(|index| (index % 97) as u8).collect();
		let short = b"short".to_vec();

		let long_frames = frames(&long);
		let short_frames = frames(&short);
		assert_eq!(long_frames.len(), 2, "the long packet must span two frames to interleave");

		assert_eq!(incoming.accept(first, &long_frames[0]), Ok(None));
		assert_eq!(incoming.accept(second, &short_frames[0]), Ok(Some(short)));
		assert_eq!(incoming.accept(first, &long_frames[1]), Ok(Some(long)));
	}

	#[test]
	fn forgetting_a_peer_discards_its_partial_packet() {
		let sender = peer(1);
		let mut incoming = Reassembler::default();

		let long: Vec<u8> = (0..CHUNK_BYTES + 8).map(|index| (index % 89) as u8).collect();
		assert_eq!(incoming.accept(sender, &frames(&long)[0]), Ok(None));

		incoming.forget(sender);

		let fresh = b"fresh".to_vec();
		assert_eq!(incoming.accept(sender, &frames(&fresh)[0]), Ok(Some(fresh)), "the abandoned prefix must be gone");
	}

	#[test]
	fn a_packet_growing_past_the_limit_is_discarded() {
		let (sender, other) = (peer(1), peer(2));
		let mut incoming = Reassembler {
			limit: CHUNK_BYTES * 2,
			..Reassembler::default()
		};
		let other_frames = frames(&vec![9; CHUNK_BYTES + 1]);
		assert_eq!(incoming.accept(other, &other_frames[0]), Ok(None));

		let endless = frames(&vec![7; CHUNK_BYTES * 4]);
		assert_eq!(incoming.accept(sender, &endless[0]), Ok(None));
		assert_eq!(incoming.accept(sender, &endless[1]), Ok(None), "exactly the limit still fits");
		assert_eq!(incoming.accept(sender, &endless[2]), Err(Oversized));
		assert!(!incoming.partial.contains_key(&sender), "the partial packet is freed");

		assert_eq!(incoming.accept(other, &other_frames[1]), Ok(Some(vec![9; CHUNK_BYTES + 1])), "other peers are unaffected");
	}

	#[test]
	fn an_empty_frame_is_ignored() {
		let mut incoming = Reassembler::default();

		assert_eq!(incoming.accept(peer(1), &[]), Ok(None));
	}
}
