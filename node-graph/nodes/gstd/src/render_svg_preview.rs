use crate::render_node::canvas_image_scale;
use core_types::list::Item;
use core_types::{CloneVarArgs, Context, Ctx, ExtractAll, Interrupt, NodeError, OwnedContextImpl};
use glam::UVec2;
use graph_craft::document::value::{RenderOutput, RenderOutputType};
use image::ImageEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use rendering::{IMAGE_REFERENCE_PREFIX, RenderOutputType as RenderOutputTypeRequest, RenderParams};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use vector_types::vector::style::RenderMode;
use wgpu_executor::WgpuExecutor;

#[node_macro::node(transient)]
fn render_svg_preview(
	ctx: impl Ctx + ExtractAll + CloneVarArgs + Sync,
	data: impl Node<Context<'static>, Output = Item<RenderOutput>> + Send + Sync,
	#[scope(crate::platform_application_io::wgpu_executor::IDENTIFIER)] executor: impl Node<Context<'static>, Output = Item<WgpuExecutor>>,
	#[data] encoded_images: EncodedImages,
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

	let images = {
		let mut cache = encoded_images.0.lock().unwrap_or_else(PoisonError::into_inner);
		let images = image_data
			.iter()
			.map(|(id, canvas_image)| {
				let png = match cache.get(id) {
					Some(png) => png.clone(),
					None => {
						let (pixels, width, height) = canvas_image.raster.halved(canvas_image.halvings).to_flat_u8();
						let mut png = Vec::new();
						PngEncoder::new_with_quality(&mut png, CompressionType::Uncompressed, FilterType::NoFilter).write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)?;
						Arc::new(png)
					}
				};
				Ok((*id, png))
			})
			.collect::<Result<HashMap<_, _>, NodeError>>()?;
		*cache = images.clone();
		images
	};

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

#[derive(Clone, Debug, Default)]
struct EncodedImages(Arc<Mutex<HashMap<u64, Arc<Vec<u8>>>>>);

impl core_types::ResetData for EncodedImages {
	fn reset_data(&self) {
		self.0.lock().unwrap_or_else(PoisonError::into_inner).clear();
	}
}
