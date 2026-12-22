use crate::messages::prelude::*;
use graph_craft::application_io::resource::ResourceHash;
use peer_transport::TransportPeerId;

#[impl_message(Message, PortfolioMessage, Sync)]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SyncMessage {
	/// Host the active document and give the frontend a link.
	Share,
	/// Open a new document that follows the session behind `token`.
	Join { token: String },
	/// Disconnect the active document. Editing continues alone.
	Leave,
	/// Host the active document as a new session with its own link. The others stay in the old room.
	Fork,
	/// Send the Collaboration panel's layout.
	RefreshPanel,
	/// Apply what peers sent, once per frame.
	Poll,
	/// A packet arrived, so poll now. A stale `generation` is ignored.
	Wake { document_id: DocumentId, generation: u32 },
	/// A document's working copy mounted. A `local_guest` joins the room of the window writing it.
	StorageMounted { document_id: DocumentId, local_guest: bool },
	/// This window took over writing a document it joined as a local guest.
	TookOver { document_id: DocumentId },
	/// Waits for another window again once the last one left the document's local room.
	LeaveEmptyLocalRoom { document_id: DocumentId },
	/// Another window moved the document this window joined to the session behind `token`.
	FollowRedirect { document_id: DocumentId, token: String },
	/// Another window joined or wrote to the local room of a document this window writes.
	LocalWake { document_id: DocumentId },
	/// Leave the session `document_id` is joining, close it and reload into the session, to update to its newer build.
	ReloadToJoin { document_id: DocumentId },
	/// A document that joined a session rendered the host's state.
	JoinRendered { document_id: DocumentId },
	/// A transport loop ended. A stale `generation` is ignored.
	Disconnected { document_id: DocumentId, generation: u32 },
	/// `None` when the byte store lacks the declaration.
	DeclarationLoaded { document_id: DocumentId, hash: ResourceHash, bytes: Option<Vec<u8>> },
	/// A resource a peer asked for was read from the byte store.
	ResourceLoaded {
		document_id: DocumentId,
		to: TransportPeerId,
		hash: ResourceHash,
		bytes: Vec<u8>,
	},
}
