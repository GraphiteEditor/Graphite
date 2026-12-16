use graphene_application_io::resource::{FlushFuture, LoadResource, Resource, ResourceFuture, ResourceHash, ResourceStorage};
use js_sys::Uint8Array;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{Blob, DomException, FileSystemDirectoryHandle, FileSystemFileHandle, FileSystemGetDirectoryOptions, FileSystemGetFileOptions, FileSystemWritableFileStream, WritableStream};

enum Mutation {
	Write {
		hash: ResourceHash,
		bytes: Arc<[u8]>,
	},
	Delete {
		hash: ResourceHash,
	},
	/// Reached once every mutation queued before it has been applied.
	Barrier(OneshotSender<()>),
}

struct Inner {
	directory: FileSystemDirectoryHandle,
	cache: HashMap<ResourceHash, Resource>,
	on_disk: HashSet<ResourceHash>,
	/// Resources with a failed write, kept until a later write of the same bytes succeeds.
	failed: HashSet<ResourceHash>,
	/// Resources with a file read back with the wrong contents, so the next write replaces it even if it has the right size.
	corrupt: HashSet<ResourceHash>,
	queue: VecDeque<Mutation>,
	worker_active: bool,
}

pub struct OpfsResourceStorage {
	inner: Arc<Mutex<Inner>>,
}

// SAFETY: This is only compiled for browser wasm, where JS handles remain on the main thread.
unsafe impl Send for OpfsResourceStorage {}
unsafe impl Sync for OpfsResourceStorage {}

impl OpfsResourceStorage {
	pub async fn load(directory_name: &str) -> Result<Self, JsValue> {
		let directory = open_resource_directory(directory_name).await?;
		let on_disk = enumerate_hashes(&directory).await?;

		Ok(Self {
			inner: Arc::new(Mutex::new(Inner {
				directory,
				cache: HashMap::new(),
				on_disk,
				failed: HashSet::new(),
				corrupt: HashSet::new(),
				queue: VecDeque::new(),
				worker_active: false,
			})),
		})
	}
}

impl LoadResource for OpfsResourceStorage {
	fn load(&self, hash: ResourceHash) -> ResourceFuture<'_> {
		let inner = self.inner.clone();

		{
			let guard = inner.lock().unwrap();
			if let Some(resource) = guard.cache.get(&hash) {
				let resource = resource.clone();
				return Box::pin(async move { Some(resource) });
			}
		}

		let (sender, receiver) = oneshot();
		spawn_local(async move {
			sender.send(read_from_opfs(inner, hash).await);
		});

		Box::pin(receiver)
	}
}

impl ResourceStorage for OpfsResourceStorage {
	fn store(&self, data: &[u8]) -> ResourceHash {
		let hash = ResourceHash::from(data);
		let mut guard = self.inner.lock().unwrap();

		let mut bytes = None;
		if let Entry::Vacant(entry) = guard.cache.entry(hash) {
			let resource_bytes = Arc::<[u8]>::from(data);
			entry.insert(Resource::new_unchecked(resource_bytes.clone(), hash));
			bytes = Some(resource_bytes);
		}

		// A listed file may be one left empty by an interrupted write, so bytes new to this tab are written unless the file is complete
		if bytes.is_some() || !guard.on_disk.contains(&hash) {
			let bytes = bytes.unwrap_or_else(|| Arc::<[u8]>::from(data));
			guard.on_disk.insert(hash);
			guard.queue.push_back(Mutation::Write { hash, bytes });
			kick_worker(&self.inner, &mut guard);
		}

		hash
	}

	fn contains(&self, hash: &ResourceHash) -> bool {
		let guard = self.inner.lock().unwrap();
		guard.cache.contains_key(hash) || guard.on_disk.contains(hash)
	}

	fn garbage_collect(&self, used: &[ResourceHash]) {
		let used: HashSet<ResourceHash> = used.iter().copied().collect();
		let mut guard = self.inner.lock().unwrap();

		guard.cache.retain(|hash, _| used.contains(hash));
		guard.failed.retain(|hash| used.contains(hash));

		let unused: Vec<ResourceHash> = guard.on_disk.iter().copied().filter(|hash| !used.contains(hash)).collect();
		for hash in unused {
			guard.on_disk.remove(&hash);
			guard.queue.push_back(Mutation::Delete { hash });
		}

		if !guard.queue.is_empty() {
			kick_worker(&self.inner, &mut guard);
		}
	}

	fn flush(&self) -> FlushFuture<'_> {
		let (sender, receiver) = oneshot();
		{
			let mut guard = self.inner.lock().unwrap();

			// Retry failed writes of resources still in use, so the flush can succeed once storage space frees up
			let Inner { failed, cache, .. } = &mut *guard;
			failed.retain(|hash| cache.contains_key(hash));
			let retries: Vec<(ResourceHash, Arc<[u8]>)> = guard
				.failed
				.iter()
				.filter(|hash| !guard.on_disk.contains(hash))
				.filter_map(|hash| guard.cache.get(hash).map(|resource| (*hash, Arc::<[u8]>::from(resource.as_ref()))))
				.collect();
			for (hash, bytes) in retries {
				guard.on_disk.insert(hash);
				guard.queue.push_back(Mutation::Write { hash, bytes });
			}

			guard.queue.push_back(Mutation::Barrier(sender));
			kick_worker(&self.inner, &mut guard);
		}

		let inner = self.inner.clone();
		Box::pin(async move {
			receiver.await;
			inner.lock().unwrap().failed.is_empty()
		})
	}
}

fn kick_worker(inner: &Arc<Mutex<Inner>>, guard: &mut Inner) {
	if guard.worker_active {
		return;
	}

	guard.worker_active = true;
	let inner = inner.clone();
	spawn_local(drain_queue(inner));
}

async fn drain_queue(inner: Arc<Mutex<Inner>>) {
	loop {
		let (directory, mutation) = {
			let mut guard = inner.lock().unwrap();
			let Some(mutation) = guard.queue.pop_front() else {
				guard.worker_active = false;
				return;
			};

			(guard.directory.clone(), mutation)
		};

		match mutation {
			Mutation::Write { hash, bytes } => {
				let replace = inner.lock().unwrap().corrupt.remove(&hash);
				let result = write_file(&directory, &hash, &bytes, replace).await;
				if let Err(error) = &result {
					log::error!("OPFS write for {hash} failed: {error:?}");
				}

				let mut guard = inner.lock().unwrap();
				if result.is_ok() {
					guard.failed.remove(&hash);
				} else {
					if replace {
						guard.corrupt.insert(hash);
					}
					// Storing the same bytes again retries the write, as does the next flush while the resource is still in use
					guard.on_disk.remove(&hash);
					if guard.cache.contains_key(&hash) {
						guard.failed.insert(hash);
					}
				}
			}
			Mutation::Delete { hash } => {
				if let Err(error) = delete_file(&directory, &hash).await {
					log::error!("OPFS delete for {hash} failed: {error:?}");
				}
				inner.lock().unwrap().failed.remove(&hash);
			}
			Mutation::Barrier(sender) => sender.send(()),
		}
	}
}

async fn open_resource_directory(directory_name: &str) -> Result<FileSystemDirectoryHandle, JsValue> {
	let storage = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?.navigator().storage();
	let root: FileSystemDirectoryHandle = JsFuture::from(storage.get_directory()).await?.dyn_into()?;

	let options = FileSystemGetDirectoryOptions::new();
	options.set_create(true);

	JsFuture::from(root.get_directory_handle_with_options(directory_name, &options)).await?.dyn_into()
}

async fn enumerate_hashes(directory: &FileSystemDirectoryHandle) -> Result<HashSet<ResourceHash>, JsValue> {
	let iterator = directory.keys();
	let mut hashes = HashSet::new();

	loop {
		let next: js_sys::IteratorNext = JsFuture::from(iterator.next()?).await?.unchecked_into();
		if next.done() {
			break;
		}

		let Some(name) = next.value().as_string() else {
			log::warn!("Skipping non-string OPFS resource entry");
			continue;
		};

		match ResourceHash::try_from(name.as_str()) {
			Ok(hash) => {
				hashes.insert(hash);
			}
			Err(error) => log::warn!("Skipping non-resource OPFS entry {name:?}: {error}"),
		}
	}

	Ok(hashes)
}

async fn write_file(directory: &FileSystemDirectoryHandle, hash: &ResourceHash, bytes: &[u8], replace: bool) -> Result<(), JsValue> {
	let name = file_name(hash);

	// Written contents only replace a file's once complete, so a file of the right size, perhaps from another tab, is already stored
	if !replace
		&& let Ok(handle) = JsFuture::from(directory.get_file_handle(&name)).await
		&& let Ok(handle) = handle.dyn_into::<FileSystemFileHandle>()
		&& let Ok(file) = JsFuture::from(handle.get_file()).await
		&& let Ok(blob) = file.dyn_into::<Blob>()
		&& blob.size() as usize == bytes.len()
	{
		return Ok(());
	}

	let options = FileSystemGetFileOptions::new();
	options.set_create(true);

	let handle: FileSystemFileHandle = JsFuture::from(directory.get_file_handle_with_options(&name, &options)).await?.dyn_into()?;
	let writable: FileSystemWritableFileStream = JsFuture::from(handle.create_writable()).await?.dyn_into()?;
	let stream: WritableStream = writable.clone().unchecked_into();
	let bytes = Uint8Array::from(bytes);

	if let Err(error) = JsFuture::from(writable.write_with_js_u8_array(&bytes)?).await {
		let _ = JsFuture::from(stream.abort()).await;
		return Err(error);
	}

	JsFuture::from(stream.close()).await?;
	Ok(())
}

async fn delete_file(directory: &FileSystemDirectoryHandle, hash: &ResourceHash) -> Result<(), JsValue> {
	let name = file_name(hash);
	match JsFuture::from(directory.remove_entry(&name)).await {
		Ok(_) => Ok(()),
		Err(error) if is_not_found(&error) => Ok(()),
		Err(error) => Err(error),
	}
}

async fn read_from_opfs(inner: Arc<Mutex<Inner>>, hash: ResourceHash) -> Option<Resource> {
	// Another tab may have written a file this tab's listing predates, so one it doesn't know of is still looked for
	let (directory, known) = {
		let guard = inner.lock().unwrap();
		if let Some(resource) = guard.cache.get(&hash) {
			return Some(resource.clone());
		}
		(guard.directory.clone(), guard.on_disk.contains(&hash))
	};

	let name = file_name(&hash);
	let handle: FileSystemFileHandle = match JsFuture::from(directory.get_file_handle(&name)).await {
		Ok(value) => match value.dyn_into() {
			Ok(handle) => handle,
			Err(value) => {
				log::error!("OPFS returned non-file handle for {hash}: {value:?}");
				return None;
			}
		},
		Err(error) if is_not_found(&error) => {
			inner.lock().unwrap().on_disk.remove(&hash);
			return None;
		}
		Err(error) => {
			log::error!("OPFS getFileHandle for {hash} failed: {error:?}");
			return None;
		}
	};

	let file = match JsFuture::from(handle.get_file()).await {
		Ok(value) => value,
		Err(error) => {
			log::error!("OPFS getFile for {hash} failed: {error:?}");
			return None;
		}
	};
	let blob: Blob = match file.dyn_into() {
		Ok(blob) => blob,
		Err(value) => {
			log::error!("OPFS getFile returned non-Blob for {hash}: {value:?}");
			return None;
		}
	};
	let buffer = match JsFuture::from(blob.array_buffer()).await {
		Ok(buffer) => buffer,
		Err(error) => {
			log::error!("OPFS arrayBuffer for {hash} failed: {error:?}");
			return None;
		}
	};

	let bytes: Arc<[u8]> = Uint8Array::new(&buffer).to_vec().into();
	let actual = ResourceHash::from(bytes.as_ref());
	if actual != hash {
		log::error!("OPFS content-integrity failure: file {hash} hashes to {actual}");
		// Storing the same bytes again then rewrites the file instead of trusting it
		let mut guard = inner.lock().unwrap();
		guard.on_disk.remove(&hash);
		guard.corrupt.insert(hash);
		return None;
	}

	let resource = Resource::new_unchecked(bytes, hash);
	let mut guard = inner.lock().unwrap();
	if let Some(resource) = guard.cache.get(&hash) {
		return Some(resource.clone());
	}
	if known && !guard.on_disk.contains(&hash) {
		return None;
	}
	guard.on_disk.insert(hash);

	guard.cache.insert(hash, resource.clone());
	Some(resource)
}

fn file_name(hash: &ResourceHash) -> String {
	String::from(hash)
}

fn is_not_found(error: &JsValue) -> bool {
	error.dyn_ref::<DomException>().is_some_and(|error| error.name() == "NotFoundError")
}

fn oneshot<T>() -> (OneshotSender<T>, OneshotReceiver<T>) {
	let state = Arc::new(Mutex::new(OneshotState { value: None, waker: None }));
	(OneshotSender { state: state.clone() }, OneshotReceiver { state })
}

struct OneshotState<T> {
	value: Option<T>,
	waker: Option<Waker>,
}

struct OneshotSender<T> {
	state: Arc<Mutex<OneshotState<T>>>,
}

impl<T> OneshotSender<T> {
	fn send(self, value: T) {
		let mut guard = self.state.lock().unwrap();
		guard.value = Some(value);
		if let Some(waker) = guard.waker.take() {
			waker.wake();
		}
	}
}

struct OneshotReceiver<T> {
	state: Arc<Mutex<OneshotState<T>>>,
}

impl<T> std::future::Future for OneshotReceiver<T> {
	type Output = T;

	fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
		let mut guard = self.state.lock().unwrap();
		if let Some(value) = guard.value.take() {
			return Poll::Ready(value);
		}
		guard.waker = Some(context.waker().clone());
		Poll::Pending
	}
}
