use document_graph_storage::{BlobHash, Delta, HeadMove, HistoryMetadata, HotOp, HotOpId, PeerId, Registry, ResourceHash, RetiredMarks, Rev, UserId};
use serde::{Deserialize, Serialize};

/// The host is the single peer that retires hot ops.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
	Host,
	Guest,
	/// Not greeted by a host yet. See [`Replica::connect`](crate::Replica::connect).
	Undecided,
}

/// How far one peer's broadcasts had got. A peer keeps its `PeerId` across a reconnect but restarts `seq`, so
/// `epoch` names the connection and counters from different epochs are never compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSeq {
	pub peer: PeerId,
	pub epoch: u64,
	pub seq: u64,
}

/// MessagePack-encoded on the wire.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SyncPacket {
	/// Sent first on every connection and again on a role change. `epoch` and `seq` anchor the receiver's counter
	/// for this sender, since earlier broadcasts were never sent to it.
	Hello {
		peer: PeerId,
		user: UserId,
		role: Role,
		/// See [`Replica::join`](crate::Replica::join).
		may_host: bool,
		epoch: u64,
		seq: u64,
	},
	/// `known_revs` lets the host send only what is missing.
	SyncRequest {
		known_revs: Vec<Rev>,
	},
	Sync(Box<SyncPayload>),
	Broadcast(Broadcast),
	/// Undo (`restore: false`) or redo (`restore: true`) one of the guest's retired interactions, named by its last
	/// delta. The host answers the room with a `HeadMove` or new deltas.
	UndoRequest {
		rev: Rev,
		restore: bool,
	},
	/// Move the shared head back to its ancestor `rev`, leaving the line since as a branch. The host answers the
	/// room with a `HeadMove` without copies.
	MoveRequest {
		rev: Rev,
	},
	ResourceRequest(Vec<ResourceHash>),
	Resource {
		hash: ResourceHash,
		#[serde(with = "serde_bytes")]
		bytes: Vec<u8>,
	},
	/// The sender's display name, sent after the hello and on change.
	Profile {
		name: String,
	},
	/// The sender's pointer, `None` when it left the viewport.
	Cursor {
		position: Option<CursorPosition>,
	},
	/// Outside the causal broadcast, since it merges in any order.
	Metadata(HistoryMetadata),
	/// The document moved to the session behind `token`, which the receiver joins instead.
	Redirect {
		token: String,
	},
}

/// The host's answer to a `SyncRequest`. `registry` is sent only when the host recognized none of the requester's
/// revs. `seen` is the host's delivery vector at snapshot time, adopted so later broadcasts line up.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncPayload {
	pub registry: Option<Registry>,
	pub deltas: Vec<Delta>,
	pub head: Option<Rev>,
	pub hot_log: Vec<HotOp>,
	pub known_revs: Vec<Rev>,
	pub seen: Vec<PeerSeq>,
	/// So the requester drops the retired or taken back hot ops it holds rather than re-entering them as live work.
	pub retired: RetiredMarks,
	#[serde(default)]
	pub document_id: Option<u64>,
	#[serde(default)]
	pub metadata: HistoryMetadata,
	/// Every blob that the synced state names. A base comes before the blobs that use it.
	#[serde(default)]
	pub blobs: Vec<BlobRecord>,
	/// The host's Lamport counter, past every timestamp in the synced state, which the history alone may not reach.
	#[serde(default)]
	pub clock: u64,
}

/// Causal broadcast envelope. `seq` numbers the sender's broadcasts from 1 within `epoch`. `seen` is the sender's
/// delivery vector, and a receiver holds the packet until it has delivered everything in it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Broadcast {
	pub epoch: u64,
	pub seq: u64,
	pub seen: Vec<PeerSeq>,
	pub body: BroadcastBody,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum BroadcastBody {
	/// The records of new blobs that the ops name.
	HotOps {
		ops: Vec<HotOp>,
		blobs: Vec<BlobRecord>,
	},
	/// `deltas` are in causal order. `retires` names the hot ops they replace, empty for a plain history transfer.
	Deltas {
		deltas: Vec<Delta>,
		retires: Vec<HotOpId>,
	},
	/// Hot ops their author took back, which leave every hot log and never retire.
	Retract(Vec<HotOpId>),
	/// Re-announced with hot ops on a membership change, so a peer that joined during a retirement or retraction
	/// still hears of it.
	RetiredMarks(RetiredMarks),
	HeadMove(HeadMove),
}

/// The stored record of a blob. It holds the value in full or as a delta against a base. The transport does not read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlobRecord {
	pub hash: BlobHash,
	#[serde(with = "serde_bytes")]
	pub record: Vec<u8>,
}

/// Largest encoded packet a peer sends or accepts. Generous, since a `Resource` carries a whole embedded file.
pub const MAX_PACKET_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum PacketError {
	#[error("failed to encode packet: {0}")]
	Encode(#[from] rmp_serde::encode::Error),
	#[error("failed to decode packet: {0}")]
	Decode(#[from] rmp_serde::decode::Error),
	#[error("packet of {0} bytes exceeds the limit of {MAX_PACKET_BYTES}")]
	TooLarge(usize),
	#[error("failed to compress or inflate packet: {0}")]
	Compression(#[from] std::io::Error),
	#[error("packet has the unknown encoding {0}")]
	UnknownEncoding(u8),
	#[error("packet is empty")]
	Empty,
}

impl SyncPacket {
	pub fn encode(&self) -> Result<Box<[u8]>, PacketError> {
		let bytes = rmp_serde::to_vec(self)?;
		if bytes.len() > MAX_PACKET_BYTES {
			return Err(PacketError::TooLarge(bytes.len()));
		}
		Ok(bytes.into_boxed_slice())
	}

	pub fn decode(bytes: &[u8]) -> Result<Self, PacketError> {
		Ok(rmp_serde::from_slice(bytes)?)
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CursorPosition {
	pub position: [f64; 2],
	pub space: CursorSpace,
	/// Icon name of the peer's tool, `None` from a viewer with no tools.
	pub tool: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum CursorSpace {
	/// Document coordinates over the canvas.
	Document,
	/// Node-graph coordinates in the network at this node-id path from the document network.
	Graph { network: Vec<u64> },
}
