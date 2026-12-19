use crate::render_node::canvas_image_scale;
use core_types::list::Item;
use core_types::{CloneVarArgs, Context, Ctx, ExtractAll, Interrupt, NodeError, OwnedContextImpl, RuntimeHandle, SourceId};
use glam::UVec2;
use graph_craft::document::value::{RenderOutput, RenderOutputType};
#[cfg(not(target_family = "wasm"))]
use image::ImageEncoder;
#[cfg(not(target_family = "wasm"))]
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use rendering::{CanvasImage, IMAGE_REFERENCE_PREFIX, RenderOutputType as RenderOutputTypeRequest, RenderParams};
#[cfg(not(target_family = "wasm"))]
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use vector_types::vector::style::RenderMode;
use wgpu_executor::WgpuExecutor;

#[cfg(not(target_family = "wasm"))]
#[node_macro::node(transient)]
fn render_svg_preview(
	ctx: impl Ctx + ExtractAll + CloneVarArgs + Sync,
	data: impl Node<Context<'static>, Output = Item<RenderOutput>> + Send + Sync,
	#[scope(crate::platform_application_io::wgpu_executor::IDENTIFIER)] executor: impl Node<Context<'static>, Output = Item<WgpuExecutor>>,
	#[scope("runtime")] _runtime: Item<RuntimeHandle>,
	#[source_id] _source: Item<SourceId>,
	#[data] encoded_images: EncodedImages<Arc<Vec<u8>>>,
) -> Result<Item<RenderOutput>, Interrupt> {
	let render_params = ctx.vararg(0).ok().and_then(|value| value.downcast_ref::<RenderParams>()).cloned();
	let Some(render_params) = render_params.filter(|params| params.render_mode == RenderMode::SvgPreview && matches!(params.render_output_type, RenderOutputTypeRequest::Vello)) else {
		return data.eval(&OwnedContextImpl::from(ctx).into_context());
	};

	let resolution = ctx.footprint().resolution.max(UVec2::ONE);
	let svg_params = RenderParams {
		render_output_type: RenderOutputTypeRequest::Svg,
		for_export: true,
		references_images: true,
		canvas_image_scale: canvas_image_scale(ctx.footprint()),
		..render_params
	};
	let context = OwnedContextImpl::from(ctx).with_vararg(Box::new(svg_params)).into_context();
	let mut output = data.eval(&context)?.into_element();
	let RenderOutputType::Svg { svg, image_data } = &output.data else {
		return Ok(Item::new_from_element(output));
	};

	let images = encode_images(encoded_images, image_data, |canvas_image| {
		let (pixels, width, height) = canvas_image.raster.halved(canvas_image.halvings).to_flat_u8();
		let mut png = Vec::new();
		PngEncoder::new_with_quality(&mut png, CompressionType::Uncompressed, FilterType::NoFilter).write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)?;
		Ok(Arc::new(png))
	})?;

	let resolvers = usvg::Resolvers {
		image_href: usvg::ImageHrefResolver {
			resolve_string: Box::new(|href: &str, _: &usvg::Options, _: &usvg::Resolvers| {
				let id = href.strip_prefix(IMAGE_REFERENCE_PREFIX)?.parse::<u64>().ok()?;
				images.get(&id).cloned().map(usvg::ImageKind::PNG)
			}),
			..Default::default()
		},
		..Default::default()
	};
	let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers).map_err(NodeError::from)?;
	let mut pixmap = tiny_skia::Pixmap::new(resolution.x, resolution.y).ok_or_else(|| NodeError::new("The viewport is too large for SVG Preview"))?;

	let size = tree.size();
	let transform = tiny_skia::Transform::from_scale(resolution.x as f32 / size.width(), resolution.y as f32 / size.height());
	resvg::render(&tree, transform, &mut pixmap.as_mut());

	let pixels: Vec<u8> = pixmap
		.pixels()
		.iter()
		.flat_map(|pixel| {
			let color = pixel.demultiply();
			[color.red(), color.green(), color.blue(), color.alpha()]
		})
		.collect();

	let executor = executor.eval(&Context::default())?.into_element();
	let texture = executor.request_texture(resolution);
	executor.context().queue.write_texture(
		wgpu::TexelCopyTextureInfo {
			texture: &texture,
			mip_level: 0,
			origin: wgpu::Origin3d::ZERO,
			aspect: wgpu::TextureAspect::All,
		},
		&pixels,
		wgpu::TexelCopyBufferLayout {
			offset: 0,
			bytes_per_row: Some(4 * resolution.x),
			rows_per_image: Some(resolution.y),
		},
		wgpu::Extent3d {
			width: resolution.x,
			height: resolution.y,
			depth_or_array_layers: 1,
		},
	);

	output.data = RenderOutputType::Texture(texture);
	Ok(Item::new_from_element(output))
}

#[cfg(target_family = "wasm")]
#[node_macro::node(transient)]
fn render_svg_preview(
	ctx: impl Ctx + ExtractAll + CloneVarArgs + Sync,
	data: impl Node<Context<'static>, Output = Item<RenderOutput>> + Send + Sync,
	#[scope(crate::platform_application_io::wgpu_executor::IDENTIFIER)] executor: impl Node<Context<'static>, Output = Item<WgpuExecutor>>,
	#[scope("runtime")] runtime: Item<RuntimeHandle>,
	#[source_id] source: Item<SourceId>,
	#[data] data_urls: EncodedImages<Arc<str>>,
	#[data] state: browser::SharedState,
) -> Result<Item<RenderOutput>, Interrupt> {
	use crate::platform_application_io::canvas_utils::Canvas;
	use browser::{Rasterization, State, browser_error};
	use core_types::runtime::Runtime;
	use futures::future::{AbortHandle, Abortable};
	use graphic_types::raster_types::Raster;
	use std::borrow::Cow;
	use std::hash::{DefaultHasher, Hash, Hasher};
	use wasm_bindgen_futures::JsFuture;
	use web_sys::js_sys::Array;
	use web_sys::wasm_bindgen::JsValue;
	use web_sys::{Blob, BlobPropertyBag, HtmlImageElement, Url};

	let render_params = ctx.vararg(0).ok().and_then(|value| value.downcast_ref::<RenderParams>()).cloned();
	let Some(render_params) = render_params.filter(|params| params.render_mode == RenderMode::SvgPreview && matches!(params.render_output_type, RenderOutputTypeRequest::Vello)) else {
		return data.eval(&OwnedContextImpl::from(ctx).into_context());
	};

	let resolution = ctx.footprint().resolution.max(UVec2::ONE);
	let svg_params = RenderParams {
		render_output_type: RenderOutputTypeRequest::Svg,
		for_export: true,
		references_images: true,
		canvas_image_scale: canvas_image_scale(ctx.footprint()),
		..render_params
	};
	let context = OwnedContextImpl::from(ctx).with_vararg(Box::new(svg_params)).into_context();
	let mut output = data.eval(&context)?.into_element();
	let RenderOutputType::Svg { svg, image_data } = &output.data else {
		return Ok(Item::new_from_element(output));
	};

	let executor = executor.eval(&Context::default())?.into_element();

	let mut hasher = DefaultHasher::new();
	svg.hash(&mut hasher);
	resolution.hash(&mut hasher);
	let key = hasher.finish();

	if let Some(latest) = state.0.lock().unwrap_or_else(PoisonError::into_inner).latest.as_ref().filter(|latest| latest.key == key) {
		let Some(finished) = &latest.finished else { return Err(Interrupt::Pending) };
		output.data = RenderOutputType::Texture(finished.clone()?);
		return Ok(Item::new_from_element(output));
	}

	let images = encode_images(data_urls, image_data, |canvas_image| {
		Ok(match canvas_image.raster.halved(canvas_image.halvings) {
			Cow::Borrowed(_) => canvas_image.raster.png_data_url(),
			Cow::Owned(halved) => Raster::new_cpu(halved).png_data_url(),
		})
	})?;

	let reference = format!("href=\"{IMAGE_REFERENCE_PREFIX}");
	let mut markup = String::with_capacity(svg.len() + images.values().map(|url| url.len()).sum::<usize>());
	let mut rest = svg.as_str();
	while let Some(start) = rest.find(&reference) {
		let (before, tail) = rest.split_at(start + reference.len());
		let end = tail.find('"').unwrap_or(tail.len());
		match tail[..end].parse().ok().and_then(|id: u64| images.get(&id)) {
			Some(url) => {
				markup.push_str(&before[..start]);
				markup.push_str("href=\"");
				markup.push_str(url);
			}
			None => {
				markup.push_str(before);
				markup.push_str(&tail[..end]);
			}
		}
		rest = &tail[end..];
	}
	markup.push_str(rest);

	let (task, registration) = AbortHandle::new_pair();
	state.0.lock().unwrap_or_else(PoisonError::into_inner).latest = Some(Rasterization { key, finished: None, task });

	let state = Arc::downgrade(&state.0);
	runtime.element().spawn(
		*source.element(),
		Box::pin(async move {
			let decode = async {
				let options = BlobPropertyBag::new();
				options.set_type("image/svg+xml");
				let blob = Blob::new_with_str_sequence_and_options(&Array::of1(&JsValue::from_str(&markup)), &options).map_err(browser_error)?;
				let url = Url::create_object_url_with_blob(&blob).map_err(browser_error)?;

				let image = HtmlImageElement::new().map_err(browser_error)?;
				image.set_src(&url);
				let decoded = JsFuture::from(image.decode()).await;
				Url::revoke_object_url(&url).map_err(browser_error)?;
				decoded.map_err(browser_error)?;
				Ok(image)
			};
			let Ok(decoded) = Abortable::new(decode, registration).await else { return };
			let Some(state) = state.upgrade() else { return };
			let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
			let State { canvas, latest } = &mut *state;
			if let Some(latest) = latest.as_mut().filter(|latest| latest.key == key) {
				latest.finished = Some(decoded.and_then(|image: HtmlImageElement| {
					canvas.set_resolution(resolution);
					canvas
						.context()
						.draw_image_with_html_image_element_and_dw_and_dh(&image, 0., 0., resolution.x.into(), resolution.y.into())
						.map_err(browser_error)?;
					Ok(canvas.copy_to_texture(&executor))
				}));
			}
		}),
	);
	Err(Interrupt::Pending)
}

fn encode_images<T: Clone>(cache: &EncodedImages<T>, image_data: &[(u64, CanvasImage)], encode: impl Fn(&CanvasImage) -> Result<T, NodeError>) -> Result<HashMap<u64, T>, NodeError> {
	let mut cache = cache.0.lock().unwrap_or_else(PoisonError::into_inner);
	let images = image_data
		.iter()
		.map(|(id, canvas_image)| {
			let encoded = match cache.get(id) {
				Some(encoded) => encoded.clone(),
				None => encode(canvas_image)?,
			};
			Ok((*id, encoded))
		})
		.collect::<Result<HashMap<u64, T>, NodeError>>()?;
	*cache = images.clone();
	Ok(images)
}

#[derive(Clone, Debug, Default)]
struct EncodedImages<T>(Arc<Mutex<HashMap<u64, T>>>);

impl<T> core_types::ResetData for EncodedImages<T> {
	fn reset_data(&self) {
		self.0.lock().unwrap_or_else(PoisonError::into_inner).clear();
	}
}

#[cfg(target_family = "wasm")]
mod browser {
	use crate::platform_application_io::canvas_utils::CanvasHandle;
	use core_types::NodeError;
	use futures::future::AbortHandle;
	use std::sync::{Arc, Mutex, PoisonError};
	use web_sys::wasm_bindgen::JsValue;
	use wgpu_executor::Texture;

	#[derive(Default)]
	pub struct State {
		pub canvas: CanvasHandle,
		pub latest: Option<Rasterization>,
	}

	impl std::fmt::Debug for State {
		fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			formatter.debug_struct("State").finish_non_exhaustive()
		}
	}

	#[derive(Clone, Debug, Default)]
	pub struct SharedState(pub Arc<Mutex<State>>);

	impl core_types::ResetData for SharedState {
		fn reset_data(&self) {
			self.0.lock().unwrap_or_else(PoisonError::into_inner).latest = None;
		}
	}

	pub struct Rasterization {
		pub key: u64,
		pub finished: Option<Result<Texture, NodeError>>,
		pub task: AbortHandle,
	}

	impl Drop for Rasterization {
		fn drop(&mut self) {
			self.task.abort();
		}
	}

	pub fn browser_error(error: JsValue) -> NodeError {
		NodeError::new(format!("{error:?}"))
	}
}
