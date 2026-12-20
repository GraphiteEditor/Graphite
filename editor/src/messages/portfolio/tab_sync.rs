//! Keeps the document tabs of an origin's windows the same. Each window still selects its own tab.

use super::document::utility_types::misc::DocumentId;
use crate::messages::frontend::utility_types::DocumentInfo;
use crate::messages::prelude::*;
use peer_transport::{LocalChannel, LocalEvent};

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) enum TabPacket {
	Opened(DocumentInfo),
	Closed(DocumentId),
	Moved { document_id: DocumentId, index: usize },
	Renamed { document_id: DocumentId, name: String },
	Saved { document_id: DocumentId, is_saved: bool },
	Session { document_id: DocumentId, session_token: Option<String> },
}

pub(super) struct TabRoom(LocalChannel);

impl std::fmt::Debug for TabRoom {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_struct("TabRoom").finish_non_exhaustive()
	}
}

impl TabRoom {
	pub fn new(channel: LocalChannel) -> Self {
		Self(channel)
	}

	pub fn broadcast(&mut self, packet: &TabPacket) {
		if let Some(bytes) = encode(packet) {
			self.0.broadcast_message(None, bytes);
		}
	}

	/// The packets that arrived since the last poll.
	pub fn poll(&mut self) -> Vec<TabPacket> {
		let messages = self.0.poll_messages().into_iter().filter_map(|event| match event {
			LocalEvent::Message(_, bytes) => Some(bytes),
			LocalEvent::PeerConnected(_) | LocalEvent::PeerDisconnected(_) => None,
		});
		messages
			.filter_map(|bytes| {
				serde_json::from_slice(&bytes)
					.inspect_err(|error| log::warn!("Ignoring a malformed tab packet from another window: {error}"))
					.ok()
			})
			.collect()
	}

	/// Resolves once something arrives, so the window polls the room.
	pub fn arrival(&self) -> impl Future<Output = Message> + use<> {
		let incoming = self.0.incoming();
		async move {
			match incoming.wait().await {
				true => PortfolioMessage::TabsArrived.into(),
				false => Message::NoOp,
			}
		}
	}
}

fn encode(packet: &TabPacket) -> Option<Vec<u8>> {
	serde_json::to_vec(packet).inspect_err(|error| log::error!("Encoding a tab packet failed: {error}")).ok()
}
