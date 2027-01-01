//! A memory-backed document in a collaborative session. The caller spawns the transport driver.

use document_container::AnyContainer;
use document_container::backends::memory::MemoryBackend;
use document_format::{GsdV1, GsdV1Layout};
use document_graph_storage::{PeerId, UserId};
use graph_craft::application_io::resource::ResourceHash;
use graph_craft::document::{NodeId, NodeNetwork};
use peer_transport::{Room, SyncTarget};

pub use document_format::Error as FormatError;
pub use document_graph_storage::to_runtime::ConversionError;
pub use peer_transport::{DEFAULT_SIGNALING_SERVER, Event, MessageLoopFuture, SessionToken};

#[derive(Debug, thiserror::Error)]
pub enum LiveError {
	#[error(transparent)]
	Format(#[from] FormatError),
	#[error(transparent)]
	Conversion(#[from] ConversionError),
}

pub struct LiveDocument {
	gsd: GsdV1,
	token: SessionToken,
}

impl LiveDocument {
	/// Host an empty document under `token`. `spawn` must drive the returned future for the whole session.
	pub async fn host(signaling_server: &str, token: SessionToken, peer: PeerId, user: UserId, spawn: impl FnOnce(MessageLoopFuture)) -> Result<Self, LiveError> {
		let gsd = Self::empty_document(peer, user).await?;
		Self::host_document(gsd, signaling_server, token, user, spawn)
	}

	pub fn host_document(mut gsd: GsdV1, signaling_server: &str, token: SessionToken, user: UserId, spawn: impl FnOnce(MessageLoopFuture)) -> Result<Self, LiveError> {
		gsd.share(Self::connect(signaling_server, token, spawn), user)?;
		Ok(Self { gsd, token })
	}

	pub async fn join(signaling_server: &str, token: SessionToken, peer: PeerId, user: UserId, spawn: impl FnOnce(MessageLoopFuture)) -> Result<Self, LiveError> {
		let mut gsd = Self::empty_document(peer, user).await?;
		gsd.join(Self::connect(signaling_server, token, spawn), user)?;
		Ok(Self { gsd, token })
	}

	fn connect(signaling_server: &str, token: SessionToken, spawn: impl FnOnce(MessageLoopFuture)) -> Room {
		let (room, driver) = Room::connect(&token.signaling_url(signaling_server));
		spawn(driver);
		room
	}

	async fn empty_document(peer: PeerId, user: UserId) -> Result<GsdV1, FormatError> {
		let version = env!("CARGO_PKG_VERSION").to_string();
		GsdV1::create_in(AnyContainer::Memory(MemoryBackend::new()), GsdV1Layout, peer, user, peer.0, version.clone(), version)
	}

	pub fn token(&self) -> SessionToken {
		self.token
	}

	pub fn is_synced(&self) -> bool {
		self.gsd.is_synced()
	}

	pub fn is_ready(&self) -> bool {
		self.is_synced() && SyncTarget::missing_resources(&self.gsd).is_empty()
	}

	pub fn missing_resources(&self) -> Vec<ResourceHash> {
		let mut missing: Vec<ResourceHash> = SyncTarget::missing_resources(&self.gsd).into_iter().collect();
		missing.sort_unstable();
		missing
	}

	/// Apply what peers sent and answer their requests. Call it regularly.
	pub async fn poll(&mut self) -> Vec<Event> {
		let events = self.gsd.poll_peers();
		for event in &events {
			let Event::ResourceRequested { from, hash } = event else { continue };
			match self.gsd.read_resource(hash).await {
				Ok(bytes) => {
					if let Err(error) = self.gsd.send_resource(*from, *hash, bytes.as_slice().to_vec()) {
						log::warn!("Failed to send resource {hash}: {error}");
					}
				}
				Err(error) => log::warn!("Peer asked for resource {hash} which is not in this document: {error}"),
			}
		}
		events
	}

	pub fn document(&self) -> &GsdV1 {
		&self.gsd
	}

	pub fn document_mut(&mut self) -> &mut GsdV1 {
		&mut self.gsd
	}

	/// The document's runtime network, with the path of every layer in it.
	pub async fn network_with_layers(&self) -> Result<(NodeNetwork, Vec<Vec<NodeId>>), LiveError> {
		let declarations = self.gsd.declarations(&self.gsd).await;
		let (network, node_metadata) = self.gsd.registry().to_runtime_with_metadata(&declarations, self.gsd.blobs())?;
		let layers = document_format::layers::layer_paths(&network, &node_metadata);
		Ok((network, layers))
	}

	pub fn leave(&mut self) {
		self.gsd.leave();
	}
}
