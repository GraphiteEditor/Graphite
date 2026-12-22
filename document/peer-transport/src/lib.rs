mod incoming;
mod local;
pub mod mock;
mod packet;
mod replica;
mod room;
mod target;
mod token;
mod transport;

pub use incoming::Incoming;
pub use local::{LocalChannel, LocalEvent, LocalMedium, Mailbox, MemoryRooms};
pub use packet::{BlobRecord, CursorPosition, CursorSpace, MAX_PACKET_BYTES, PacketError, Role, SyncPacket, SyncPayload};
pub use replica::{Event, RemotePeer, Replica, ReplicaError};
pub use room::Room;
pub use target::{SyncTarget, TargetError};
pub use token::{InvalidSessionToken, SessionToken};
pub use transport::{PeerBuild, Transfer, Transport, TransportEvent, TransportPeerId};

pub use matchbox_socket::MessageLoopFuture;

/// The commit this crate was built from.
pub const BUILD: &str = env!("GRAPHITE_GIT_COMMIT_HASH");
/// When [`BUILD`] was committed, in Unix seconds, or 0 if unknown.
pub const BUILD_COMMITTED_AT: u64 = match u64::from_str_radix(env!("GRAPHITE_GIT_COMMIT_TIME"), 10) {
	Ok(seconds) => seconds,
	Err(_) => 0,
};

/// Matchbox signaling server for sessions, behind TLS so browsers on HTTPS pages can reach it.
pub const DEFAULT_SIGNALING_SERVER: &str = "wss://api.graphite.art/signaling";
