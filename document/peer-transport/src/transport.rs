use crate::BUILD_COMMITTED_AT;
use crate::packet::{PacketError, SyncPacket};

pub use matchbox_socket::PeerId as TransportPeerId;

pub enum TransportEvent {
	PeerConnected(TransportPeerId),
	PeerDisconnected(TransportPeerId),
	Packet(TransportPeerId, SyncPacket),
	Malformed(TransportPeerId, PacketError),
	/// A peer of another build was refused, with its build if it named one.
	Incompatible(TransportPeerId, Option<PeerBuild>),
}

/// The build another peer named in its handshake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerBuild {
	pub hash: String,
	/// In Unix seconds, or 0 if unknown.
	pub committed_at: u64,
}

impl PeerBuild {
	pub fn is_newer(&self) -> bool {
		self.both_dated() && self.committed_at > BUILD_COMMITTED_AT
	}

	pub fn is_older(&self) -> bool {
		self.both_dated() && self.committed_at < BUILD_COMMITTED_AT
	}

	fn both_dated(&self) -> bool {
		self.committed_at != 0 && BUILD_COMMITTED_AT != 0
	}
}

/// How many bytes of the packets still arriving are here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transfer {
	pub received: usize,
	pub total: usize,
}

/// Packet delivery between the peers of one session. Delivery must be reliable and ordered per sender, since the
/// `Replica` neither acknowledges nor retransmits.
pub trait Transport: Send + Sync {
	fn send(&mut self, to: TransportPeerId, packet: &SyncPacket) -> Result<(), PacketError>;
	fn broadcast_except(&mut self, excluded: Option<TransportPeerId>, packet: &SyncPacket) -> Result<(), PacketError>;
	fn poll(&mut self) -> Vec<TransportEvent>;
	fn close(&mut self);

	/// The progress of the packets still arriving, if the transport knows their size.
	fn incoming_transfer(&self) -> Option<Transfer> {
		None
	}

	fn broadcast(&mut self, packet: &SyncPacket) -> Result<(), PacketError> {
		self.broadcast_except(None, packet)
	}
}
