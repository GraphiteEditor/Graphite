use core_types::list::{Item, List};
use core_types::{Ctx, NodeError, ProtoNodeIdentifier};
use graphic_types::raster_types::{CPU, Pixels, Raster};

/// The conversion the compiler places ahead of each `Pixels` input, with `bake` and `bake_list` as its rows, registered as the input adapter for `Pixels`.
pub const PIXELS_ADAPTER: ProtoNodeIdentifier = ProtoNodeIdentifier::new("input_adapter<Pixels>");

/// Carries out the effects and fill pending on an image by rendering it on the GPU at its own pixel grid and reading the result back, for a `Pixels` input.
/// It stays pending until the download lands, so the node it feeds doesn't run on stand-in pixels.
#[node_macro::node(category("_Adapters"), skip_impl)]
async fn bake(
	_: impl Ctx,
	image: Item<Raster<CPU>>,
	#[scope(crate::platform_application_io::wgpu_executor::IDENTIFIER)] executor: Item<wgpu_executor::WgpuExecutor>,
) -> Result<Item<Pixels>, NodeError> {
	baked(executor.element(), image).await
}

/// The `List` counterpart of `bake`, baking each image in turn.
#[node_macro::node(category("_Adapters"), skip_impl)]
async fn bake_list(
	_: impl Ctx,
	images: List<Raster<CPU>>,
	#[scope(crate::platform_application_io::wgpu_executor::IDENTIFIER)] executor: Item<wgpu_executor::WgpuExecutor>,
) -> Result<List<Pixels>, NodeError> {
	let executor = executor.element();

	let mut baked_images = List::new();
	for image in images.into_iter() {
		baked_images.push(baked(executor, image).await?);
	}
	Ok(baked_images)
}

/// The image read back with its effects carried out, vouched for as `Pixels`.
async fn baked(executor: &wgpu_executor::WgpuExecutor, image: Item<Raster<CPU>>) -> Result<Item<Pixels>, NodeError> {
	let (raster, attributes) = executor.read_back(image).await.map_err(NodeError::new)?.into_parts();
	Ok(Item::from_parts(Pixels::from_baked(raster), attributes))
}
