//! Rooms in which the editor windows of one origin edit a stored document together. The window holding the
//! document's lock hosts its room and writes its container, and the others join as guests over an in-memory container.

use super::document::utility_types::misc::DocumentId;
use peer_transport::{BUILD, LocalChannel, MemoryRooms};
use std::sync::Arc;

pub trait LocalRooms: Send + Sync {
	/// Joins the room of the stored document `document_id`.
	fn join(&self, document_id: DocumentId) -> LocalChannel;
	/// Joins the room in which the windows keep their document tabs the same.
	fn join_tabs(&self) -> LocalChannel;
}

impl LocalRooms for MemoryRooms {
	fn join(&self, document_id: DocumentId) -> LocalChannel {
		MemoryRooms::join(self, &room_name(document_id))
	}

	fn join_tabs(&self) -> LocalChannel {
		MemoryRooms::join(self, &tabs_room_name())
	}
}

/// Broadcast channels in a browser, otherwise rooms within this process.
pub fn platform_local_rooms() -> Arc<dyn LocalRooms> {
	#[cfg(all(target_family = "wasm", feature = "wasm"))]
	return Arc::new(browser::BrowserRooms);
	#[cfg(not(all(target_family = "wasm", feature = "wasm")))]
	Arc::new(MemoryRooms::default())
}

// Windows of different builds never meet
fn tabs_room_name() -> String {
	format!("graphite-tabs-{BUILD}")
}

fn room_name(document_id: DocumentId) -> String {
	format!("graphite-room-{:016x}-{BUILD}", document_id.0)
}

#[cfg(all(target_family = "wasm", feature = "wasm"))]
mod browser {
	use super::{LocalRooms, room_name, tabs_room_name};
	use crate::application::generate_uuid;
	use crate::messages::portfolio::document::utility_types::misc::DocumentId;
	use crate::messages::portfolio::document_locks::browser::{lock_manager, request};
	use js_sys::{Function, Uint8Array};
	use peer_transport::{LocalChannel, LocalMedium, Mailbox, TransportPeerId};
	use std::cell::RefCell;
	use std::rc::Rc;
	use wasm_bindgen::JsCast;
	use wasm_bindgen::prelude::*;
	use web_sys::{BroadcastChannel, LockOptions, MessageEvent};

	pub struct BrowserRooms;

	impl LocalRooms for BrowserRooms {
		fn join(&self, document_id: DocumentId) -> LocalChannel {
			join_room(&room_name(document_id))
		}

		fn join_tabs(&self) -> LocalChannel {
			join_room(&tabs_room_name())
		}
	}

	fn join_room(room: &str) -> LocalChannel {
		let id = ((generate_uuid() as u128) << 64) | generate_uuid() as u128;
		let mailbox = Mailbox::default();
		let medium = BroadcastMedium::open(room, id, mailbox.clone());
		LocalChannel::join(id, medium, mailbox)
	}

	fn peer_lock_name(id: u128) -> String {
		format!("graphite-peer-{id:032x}")
	}

	#[derive(Default)]
	struct MediumState {
		/// Posts wait until this endpoint holds its own lock, so a peer watching it never sees it gone too early.
		queued: Option<Vec<Vec<u8>>>,
		release_own_lock: Option<Function>,
		closed: bool,
	}

	/// A broadcast channel, with each endpoint holding a lock that the browser releases when its window goes away.
	struct BroadcastMedium {
		/// `None` where the browser refuses it, which leaves this window alone in the room.
		channel: Option<BroadcastChannel>,
		_on_message: Closure<dyn FnMut(MessageEvent)>,
		state: Rc<RefCell<MediumState>>,
		mailbox: Mailbox,
	}

	// Wasm runs on one thread
	unsafe impl Send for BroadcastMedium {}
	unsafe impl Sync for BroadcastMedium {}

	impl BroadcastMedium {
		fn open(room: &str, id: u128, mailbox: Mailbox) -> Self {
			let channel = BroadcastChannel::new(room).inspect_err(|error| log::warn!("Other windows can't be reached: {error:?}")).ok();
			let delivered = mailbox.clone();
			let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
				if let Ok(bytes) = event.data().dyn_into::<Uint8Array>() {
					delivered.deliver(bytes.to_vec());
				}
			});
			if let Some(channel) = &channel {
				channel.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
			}

			let state = Rc::new(RefCell::new(MediumState {
				queued: Some(Vec::new()),
				..Default::default()
			}));
			let medium = Self {
				channel: channel.clone(),
				_on_message: on_message,
				state: state.clone(),
				mailbox,
			};

			let Some(locks) = lock_manager() else {
				medium.flush();
				return medium;
			};
			wasm_bindgen_futures::spawn_local(async move {
				let release = request(&locks, &peer_lock_name(id), &LockOptions::new()).await;
				let mut state = state.borrow_mut();
				if state.closed {
					if let Some(release) = release {
						let _ = release.call0(&JsValue::UNDEFINED);
					}
					return;
				}
				state.release_own_lock = release;
				for envelope in state.queued.take().unwrap_or_default() {
					post_bytes(&channel, &envelope);
				}
			});
			medium
		}

		fn flush(&self) {
			for envelope in self.state.borrow_mut().queued.take().unwrap_or_default() {
				post_bytes(&self.channel, &envelope);
			}
		}
	}

	fn post_bytes(channel: &Option<BroadcastChannel>, envelope: &[u8]) {
		let Some(channel) = channel else { return };
		if let Err(error) = channel.post_message(&Uint8Array::from(envelope)) {
			log::error!("Posting to the local room failed: {error:?}");
		}
	}

	impl LocalMedium for BroadcastMedium {
		fn post(&mut self, envelope: Vec<u8>) {
			let mut state = self.state.borrow_mut();
			match &mut state.queued {
				Some(queued) => queued.push(envelope),
				None => post_bytes(&self.channel, &envelope),
			}
		}

		fn watch(&mut self, peer: TransportPeerId) {
			let Some(locks) = lock_manager() else { return };
			let mailbox = self.mailbox.clone();
			wasm_bindgen_futures::spawn_local(async move {
				if let Some(release) = request(&locks, &peer_lock_name(peer.0.as_u128()), &LockOptions::new()).await {
					mailbox.peer_gone(peer);
					let _ = release.call0(&JsValue::UNDEFINED);
				}
			});
		}

		fn close(&mut self) {
			self.flush();
			let mut state = self.state.borrow_mut();
			state.closed = true;
			if let Some(release) = state.release_own_lock.take() {
				let _ = release.call0(&JsValue::UNDEFINED);
			}
			if let Some(channel) = &self.channel {
				channel.set_onmessage(None);
				channel.close();
			}
		}
	}
}
