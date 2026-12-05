use core_types::list::{Item, List};
use core_types::{Ctx, NodeError, ProtoNodeIdentifier};
use graphic_types::raster_types::{CPU, Raster};

/// The node the compiler places ahead of each `#[baked]` input, with `bake` and `bake_list` as its rows.
pub const BAKED_INPUT: ProtoNodeIdentifier = ProtoNodeIdentifier::new("baked_input");

/// Carries out the effects and fill pending on an image by rendering it on the GPU at its own pixel grid and reading the result back, for a `#[baked]` input.
/// It stays pending until the download lands, so the node it feeds doesn't run on stand-in pixels.
#[node_macro::node(category("_Adapters"), skip_impl)]
async fn bake(
	_: impl Ctx,
	image: Item<Raster<CPU>>,
	#[scope(crate::platform_application_io::wgpu_executor::IDENTIFIER)] executor: Item<wgpu_executor::WgpuExecutor>,
) -> Result<Item<Raster<CPU>>, NodeError> {
	executor.element().read_back(image).await.map_err(NodeError::new)
}

/// The `List` counterpart of `bake`, baking each image in turn.
#[node_macro::node(category("_Adapters"), skip_impl)]
async fn bake_list(
	_: impl Ctx,
	images: List<Raster<CPU>>,
	#[scope(crate::platform_application_io::wgpu_executor::IDENTIFIER)] executor: Item<wgpu_executor::WgpuExecutor>,
) -> Result<List<Raster<CPU>>, NodeError> {
	let executor = executor.element();

	let mut baked = List::new();
	for image in images.into_iter() {
		baked.push(executor.read_back(image).await.map_err(NodeError::new)?);
	}
	Ok(baked)
}
