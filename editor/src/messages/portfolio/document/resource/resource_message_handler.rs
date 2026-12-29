use crate::messages::network::Client;
use crate::messages::portfolio::{document::resource::utility_types::EmbeddedResources, fonts::utility_types::FontCatalog};
use crate::messages::prelude::*;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use graph_craft::application_io::resource::{DataSource, LoadResource, Resource, ResourceHash, ResourceId, ResourceRegistry, ResourceStorage};
use graphene_std::text::Font;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use url::Url;

#[derive(ExtractField)]
pub struct ResourceMessageContext<'a> {
	pub document_id: DocumentId,
	pub fonts: &'a FontsMessageHandler,
	pub resource_storage: &'a ResourceStorageMessageHandler,
}

#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, ExtractField)]
pub struct ResourceMessageHandler {
	pub registry: ResourceRegistry,
	pub embedded: EmbeddedResources,
	#[serde(skip)]
	pending_resolves: HashSet<ResourceId>,
	#[serde(skip)]
	failed_resolves: HashSet<ResourceId>,
}

#[message_handler_data]
impl MessageHandler<ResourceMessage, ResourceMessageContext<'_>> for ResourceMessageHandler {
	fn process_message(&mut self, message: ResourceMessage, responses: &mut VecDeque<Message>, context: ResourceMessageContext) {
		let ResourceMessageContext { document_id, fonts, resource_storage } = context;

		match message {
			ResourceMessage::StoreEmbedded { resource_id, data } => {
				let hash = ResourceHash::from(data.as_ref());
				self.registry.push_source_back(&resource_id, DataSource::Embedded);
				self.registry.resolve(&resource_id, hash);
				responses.add(ResourceStorageMessage::Store { data });
				responses.add(TextToolMessage::RefreshEditingFontData { hash });
			}
			ResourceMessage::StoreFont { resource_id, font, data } => {
				let hash = ResourceHash::from(data.as_ref());
				self.registry.push_source_back(&resource_id, DataSource::Embedded);
				self.registry.push_source_back(
					&resource_id,
					DataSource::Font {
						family: font.font_family.clone(),
						style: Some(font.font_style.clone()),
					},
				);
				self.registry.resolve(&resource_id, hash);
				responses.add(ResourceStorageMessage::Store { data });
				responses.add(TextToolMessage::RefreshEditingFontData { hash });
				responses.add(FontsMessage::ResourceResolved { font, hash });
			}
			ResourceMessage::AddFont { resource_id, font } => {
				let style = fonts.font_catalog.find_font_style_in_catalog(&font);
				let style_name = style.map(|style| style.to_named_style()).unwrap_or_else(|| font.font_style.clone());
				self.registry.push_source_back(&resource_id, DataSource::Embedded);
				self.registry.push_source_back(
					&resource_id,
					DataSource::Font {
						family: font.font_family.clone(),
						style: Some(style_name),
					},
				);

				// A font that's already stored is resolved right away, so the undo step adding it also stores which data it uses
				let cached_hash = fonts.cached_hash(&font).filter(|hash| resource_storage.resources_mut().contains(hash));
				if let Some(hash) = cached_hash {
					self.registry.resolve(&resource_id, hash);
					responses.add(TextToolMessage::RefreshEditingFontData { hash });
					responses.add(NodeGraphMessage::RunDocumentGraph);
					return;
				}

				let message = ResourceMessage::Resolve { resource_id }.into();
				responses.add(PortfolioMessage::DocumentPassMessage { document_id, message });
			}
			ResourceMessage::ResolveAll => {
				let storage = resource_storage.resources_mut();
				for id in self.registry.ids() {
					if let Some(hash) = self.registry.hash(&id).filter(|hash| storage.contains(hash)) {
						// New text layers start from a font name. Reuse stored fonts without another download.
						if let Some(font) = fonts.id_font(self, id)
							&& fonts.cached_hash(&font).is_none()
						{
							responses.add(FontsMessage::ResourceResolved { font, hash });
						}
						continue;
					}
					if self.pending_resolves.contains(&id) {
						continue;
					}
					let message = ResourceMessage::Resolve { resource_id: id }.into();
					responses.add(PortfolioMessage::DocumentPassMessage { document_id, message });
				}
			}
			ResourceMessage::Resolve { resource_id } => {
				if self.pending_resolves.contains(&resource_id) {
					log::warn!("Already pending resolve for {resource_id}; skipping");
					return;
				}
				let Some(info) = self.registry.info(&resource_id) else {
					log::error!("Resolve for {resource_id}: no registry entry");
					return;
				};
				if info.hash.is_some_and(|hash| resource_storage.resources_mut().contains(hash)) {
					log::warn!("Resource {resource_id} already resolved");
					return;
				}

				self.pending_resolves.insert(resource_id);

				let font_catalog = fonts.font_catalog.clone();

				let sources = info
					.sources
					.iter()
					.map(|source| match source {
						DataSource::Font { family, style } => {
							let font = match style {
								Some(style) => Font::new(family.clone(), style.clone()),
								None => Font::new_with_default_style(family.clone()),
							};
							let hash = fonts.cached_hash(&font);
							(source.clone(), hash)
						}
						source => (source.clone(), None),
					})
					.collect::<Vec<(DataSource, Option<ResourceHash>)>>();

				async fn resolve_to_message(document_id: DocumentId, resource_id: ResourceId, source: DataSource, url: Url, client: &Client) -> Option<Message> {
					let result = client.fetch(url.as_str()).await;
					match result {
						Some(data) => {
							let hash = ResourceHash::from(data.as_ref());
							Some(Message::Batched {
								messages: Box::new([
									ResourceStorageMessage::Store { data: Arc::from(data) }.into(),
									PortfolioMessage::DocumentPassMessage {
										document_id,
										message: ResourceMessage::Resolved { resource_id, source, hash }.into(),
									}
									.into(),
								]),
							})
						}
						None => {
							log::warn!("Failed to fetch resource {resource_id} from {url}");
							None
						}
					}
				}

				responses.add(NetworkMessage::request(async move |client| {
					let mut loaded_catalog = None;
					let mut response: Option<Message> = None;
					for (source, hash) in sources {
						if let Some(hash) = hash {
							let message = ResourceMessage::Resolved { resource_id, source, hash }.into();
							response = Some(PortfolioMessage::DocumentPassMessage { document_id, message }.into());
							break;
						}

						match &source {
							DataSource::Embedded => continue,
							DataSource::Url(url) => {
								response = resolve_to_message(document_id, resource_id, source.clone(), url.clone(), &client).await;
							}
							DataSource::Font { family, style } => {
								let font = match style {
									Some(style) => Font::new(family.clone(), style.clone()),
									None => Font::new_with_default_style(family.clone()),
								};

								if font_catalog.is_empty() && loaded_catalog.as_ref().is_none() {
									loaded_catalog = FontCatalog::load_from_api(&client).await;
								}

								let url = loaded_catalog.as_ref().and_then(|catalog| catalog.download_url(&font)).or_else(|| font_catalog.download_url(&font));

								if let Some(url) = url {
									let Ok(url) = Url::parse(&url) else {
										log::warn!("Invalid URL {url} for font resource {resource_id}");
										continue;
									};
									response = resolve_to_message(document_id, resource_id, source.clone(), url, &client).await;
								} else {
									log::warn!("No download URL found for font resource {resource_id}");
								}
							}
						}
						if response.is_some() {
							break;
						}
					}

					let mut response = response.unwrap_or_else(|| {
						log::error!("Resolve for {resource_id}: all sources exhausted");
						PortfolioMessage::DocumentPassMessage {
							document_id,
							message: ResourceMessage::ResolveFailed { resource_id }.into(),
						}
						.into()
					});

					if let Some(catalog) = loaded_catalog.take() {
						response = Message::Batched {
							messages: Box::new([response, FontsMessage::CatalogLoaded { catalog }.into()]),
						};
					}

					response
				}))
			}
			ResourceMessage::Resolved { resource_id, source, hash } => {
				self.pending_resolves.remove(&resource_id);
				self.failed_resolves.remove(&resource_id);
				if self.registry.info(&resource_id).is_none() {
					// Resource was removed from registry after the fetch started.
					return;
				}

				self.registry.resolve(&resource_id, hash);
				responses.add(TextToolMessage::RefreshEditingFontData { hash });

				if let DataSource::Font { family, style } = source {
					let font = match style {
						Some(style) => Font::new(family, style),
						None => Font::new_with_default_style(family),
					};
					responses.add(FontsMessage::ResourceResolved { font, hash });
				}

				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
			ResourceMessage::ResolveFailed { resource_id } => {
				self.pending_resolves.remove(&resource_id);
				self.failed_resolves.insert(resource_id);
				responses.add(NodeGraphMessage::RunDocumentGraph);
			}
		}
	}

	fn actions(&self) -> ActionList {
		actions!(ResourceMessageDiscriminant;)
	}
}

impl ResourceMessageHandler {
	pub fn is_empty(&self) -> bool {
		self.registry.is_empty() && self.embedded.is_empty()
	}

	pub async fn embed_resources(&mut self, resources_load_handle: Box<dyn LoadResource>) {
		let embedded = self
			.registry
			.resolved()
			.filter(|info| info.sources.contains(&DataSource::Embedded))
			.filter_map(|info| {
				if let Some(hash) = info.hash {
					let resource = resources_load_handle.load(*hash);
					Some(async move { resource.await.map(|resource| (*hash, resource)) })
				} else {
					None
				}
			})
			.collect::<Vec<_>>();

		self.embedded = EmbeddedResources::from_iter(futures::future::join_all(embedded).await.into_iter().flatten());
	}

	/// Forgets the resources that aren't used, and returns whether there were any.
	pub fn collect_garbage(&mut self, used: &[ResourceId]) -> bool {
		let used = HashSet::<ResourceId>::from_iter(used.iter().cloned());
		let unused = self.registry.ids().filter(|id| !used.contains(id)).collect::<Vec<_>>();
		unused.iter().for_each(|id| {
			self.registry.delete(id);
		});
		!unused.is_empty()
	}

	pub fn awaiting_resources(&self) -> bool {
		self.registry.unresolved().any(|info| !self.failed_resolves.contains(&info.id))
	}

	pub fn resolved_hash(&self) -> u64 {
		self.registry.resolved().fold(0, |sum, info| {
			let mut hasher = DefaultHasher::new();
			(info.id, info.hash).hash(&mut hasher);
			sum.wrapping_add(hasher.finish())
		})
	}
}

// TODO: Eventually remove this document upgrade code
impl<'de> serde::Deserialize<'de> for ResourceMessageHandler {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		enum Key {
			Registry,
			Embedded,
			Hash(ResourceHash),
		}

		impl<'de> serde::Deserialize<'de> for Key {
			fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
				let raw = String::deserialize(deserializer)?;
				Ok(match raw.as_str() {
					"registry" => Key::Registry,
					"embedded" => Key::Embedded,
					_ => Key::Hash(raw.parse().map_err(serde::de::Error::custom)?),
				})
			}
		}

		struct EmbeddedResourcesVisitor {
			human_readable: bool,
		}

		impl<'de> serde::de::Visitor<'de> for EmbeddedResourcesVisitor {
			type Value = ResourceMessageHandler;

			fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
				formatter.write_str("an EmbeddedResources struct or a legacy EmbeddedResourceData map")
			}

			fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
				let mut output = ResourceMessageHandler::default();

				while let Some(key) = map.next_key::<Key>()? {
					match key {
						Key::Registry => output.registry = map.next_value()?,
						Key::Embedded => output.embedded = map.next_value()?,
						Key::Hash(hash) => {
							let bytes = if self.human_readable {
								let encoded: String = map.next_value()?;
								BASE64.decode(&encoded).map_err(serde::de::Error::custom)?
							} else {
								let raw: serde_bytes::ByteBuf = map.next_value()?;
								raw.into_vec()
							};
							let data_hash = output.embedded.store(Resource::new(bytes));
							if data_hash != hash {
								return Err(serde::de::Error::custom(format!("EmbeddedResource hash mismatch: expected {hash}, got {data_hash}")));
							}
						}
					}
				}

				Ok(output)
			}
		}

		let human_readable = deserializer.is_human_readable();
		deserializer.deserialize_map(EmbeddedResourcesVisitor { human_readable })
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use graph_craft::application_io::resource::ResourceStorage;

	#[test]
	fn resolve_all_refetches_resources_whose_bytes_are_missing() {
		let mut handler = ResourceMessageHandler::default();
		let storage = ResourceStorageMessageHandler::default();
		let fonts = FontsMessageHandler::default();

		let font = |style: &str| DataSource::Font {
			family: "Lato".into(),
			style: Some(style.into()),
		};

		let cached = ResourceId::from(1);
		let cached_hash = storage.resources_mut().store(b"stored font bytes");
		handler.registry.resolve(&cached, cached_hash);
		handler.registry.push_source_back(&cached, font("Regular (400)"));

		let evicted = ResourceId::from(2);
		let evicted_hash = ResourceHash::from(b"evicted font bytes".as_slice());
		handler.registry.resolve(&evicted, evicted_hash);
		handler.registry.push_source_back(&evicted, font("Black (900)"));

		let mut responses = VecDeque::new();
		handler.process_message(
			ResourceMessage::ResolveAll,
			&mut responses,
			ResourceMessageContext {
				document_id: DocumentId(0),
				fonts: &fonts,
				resource_storage: &storage,
			},
		);

		// Addressed to this document, which may be in the background
		let resolve_requested = |id: ResourceId| {
			let message = ResourceMessage::Resolve { resource_id: id }.into();
			responses.contains(&PortfolioMessage::DocumentPassMessage { document_id: DocumentId(0), message }.into())
		};
		assert!(resolve_requested(evicted), "a resource whose bytes are gone should be resolved again");
		assert!(!resolve_requested(cached), "a resource whose bytes are in storage should be left alone");
		assert!(
			responses.contains(
				&FontsMessage::ResourceResolved {
					font: Font::new("Lato".into(), "Regular (400)".into()),
					hash: cached_hash
				}
				.into()
			),
			"new text layers can reuse the stored font after a restart"
		);
		assert_eq!(handler.registry.hash(&evicted), Some(evicted_hash), "the hash keeps naming the content");
	}

	#[test]
	fn rendering_stops_waiting_on_a_resource_no_source_could_provide() {
		let mut handler = ResourceMessageHandler::default();
		let storage = ResourceStorageMessageHandler::default();
		let fonts = FontsMessageHandler::default();
		let context = || ResourceMessageContext {
			document_id: DocumentId(0),
			fonts: &fonts,
			resource_storage: &storage,
		};

		let font = ResourceId::from(1);
		let source = DataSource::Font {
			family: "Lato".into(),
			style: Some("Regular (400)".into()),
		};
		handler.registry.push_source_back(&font, source);
		assert!(handler.awaiting_resources(), "a resource that may still load should hold back rendering");

		let mut responses = VecDeque::new();
		handler.process_message(ResourceMessage::ResolveFailed { resource_id: font }, &mut responses, context());
		assert!(!handler.awaiting_resources(), "a resource no source could provide should no longer hold back rendering");
		assert!(responses.contains(&Message::from(NodeGraphMessage::RunDocumentGraph)), "the graph should run to show what's missing");

		handler.process_message(ResourceMessage::Resolve { resource_id: font }, &mut responses, context());
		assert!(!handler.awaiting_resources(), "trying the resource again shouldn't hold back rendering again");
	}
}
