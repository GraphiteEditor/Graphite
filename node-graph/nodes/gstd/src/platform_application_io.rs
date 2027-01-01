use core_types::bounds::{BoundingBox, RenderBoundingBox};
use core_types::color::SRGBA8;
use core_types::list::{Item, List};
use core_types::math::bbox::AxisAlignedBbox;
use core_types::ops::ConvertAsync;
use core_types::transform::Footprint;
use core_types::{ATTR_EDITOR_MERGED_LAYERS, ATTR_TRANSFORM, Color, Ctx, ExtractFootprint, NodeError};
use glam::{DAffine2, DMat2, DVec2, UVec2};
pub use graph_craft::application_io::resource::{Resource, ResourceHash, ResourceId, ResourceTable};
pub use graph_craft::application_io::*;
pub use graph_craft::document::value::RenderOutputType;
#[cfg(target_family = "wasm")]
pub use graphene_canvas_utils as canvas_utils;
use graphic_types::Graphic;
use graphic_types::raster_types::{Brushwork, Image};
use graphic_types::raster_types::{ImageError, PixelGrid};
use graphic_types::vector_types::Vector;
use graphic_types::vector_types::gradient::Gradient;
use rendering::{Render, RenderParams, SvgRender, SvgRenderOutput};
use resvg::usvg::FontdbResolver;
use resvg::usvg::fontdb::Database;
use std::sync::{Arc, LazyLock};

#[derive(Debug, thiserror::Error)]
pub enum HttpRequestError {
	#[error("`{url}` is not a valid URL: {source}")]
	InvalidUrl { url: String, source: url::ParseError },
	#[error("The header line `{0}` is not a valid `Name: Value` pair")]
	InvalidHeader(String),
	#[error("Request to `{url}` failed: {}", error_chain(.source))]
	Failed { url: String, source: reqwest::Error },
	#[error(transparent)]
	Unreachable(http::Error),
	#[error("Request to `{url}` was answered with {status}: {body}")]
	Status { url: String, status: reqwest::StatusCode, body: String },
}

impl HttpRequestError {
	fn failed(url: &str, error: impl Into<http::Error>) -> Self {
		match error.into() {
			http::Error::Request(error) => Self::Failed {
				url: url.to_string(),
				source: error.without_url(),
			},
			#[cfg(not(target_family = "wasm"))]
			error => Self::Unreachable(error),
		}
	}
}

fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
	std::iter::successors(Some(error), |error| error.source()).map(ToString::to_string).collect::<Vec<_>>().join(": ")
}

async fn send(url: &str, request: reqwest::Request) -> Result<reqwest::Response, HttpRequestError> {
	let response = http::send(request).await.map_err(|error| HttpRequestError::failed(url, error))?;

	let status = response.status();
	if status.is_client_error() || status.is_server_error() {
		let body = response.text().await.unwrap_or_default();
		return Err(HttpRequestError::Status {
			url: url.to_string(),
			status,
			body: body.trim().to_string(),
		});
	}

	Ok(response)
}

fn new_request(method: reqwest::Method, url: &str) -> Result<reqwest::Request, HttpRequestError> {
	let parsed_url = url.parse().map_err(|source| HttpRequestError::InvalidUrl { url: url.to_string(), source })?;
	Ok(reqwest::Request::new(method, parsed_url))
}

fn parse_headers(headers: &str) -> Result<reqwest::header::HeaderMap, HttpRequestError> {
	use reqwest::header::{HeaderMap, HeaderName, HeaderValue};

	let mut header_map = HeaderMap::new();
	for line in headers.lines().map(str::trim).filter(|line| !line.is_empty()) {
		let header = line
			.split_once(':')
			.and_then(|(key, value)| Some((HeaderName::from_bytes(key.trim().as_bytes()).ok()?, HeaderValue::from_str(value.trim()).ok()?)));
		let Some((header_name, header_value)) = header else {
			return Err(HttpRequestError::InvalidHeader(line.to_string()));
		};
		header_map.insert(header_name, header_value);
	}
	Ok(header_map)
}

/// Sends an HTTP GET request to a specified URL and optionally waits for the response (unless discarded) which is output as a string.
#[node_macro::node(category("Value", "Networking", 1, 1), keywords("Fetch", "HTTP", "URL"), icon("NodeGetRequest"), placeholder = pending_text)]
async fn get_request(
	_: impl Ctx,
	_primary: (),
	/// The web address to send the GET request to.
	#[name("URL")]
	url: Item<String>,
	/// Makes the request run in the background without waiting on a response. This is useful for triggering webhooks without blocking the continued execution of the graph.
	discard_result: Item<bool>,
	/// Extra HTTP headers to send, one `Name: Value` pair per line, like `Accept: application/json`. Blank lines are skipped, and any other line that isn't a valid pair makes the request fail.
	#[widget(ParsedWidgetOverride::Custom = "text_area")]
	headers: Item<String>,
) -> Result<Item<String>, HttpRequestError> {
	let (url, headers) = (url.into_element(), headers.into_element());
	let discard_result = *discard_result.element();

	if url.trim().is_empty() {
		return Ok(Item::default());
	}

	let header_map = parse_headers(&headers)?;
	let mut request = new_request(reqwest::Method::GET, &url)?;
	*request.headers_mut() = header_map;

	let response = send(&url, request).await?;
	if discard_result {
		return Ok(Item::default());
	}

	let text = response.text().await.map_err(|error| HttpRequestError::failed(&url, error))?;
	Ok(Item::new_from_element(text))
}

fn pending_text(_primary: &(), _url: &Item<String>, _discard_result: &Item<bool>, _headers: &Item<String>) -> Item<String> {
	Item::default()
}

/// Sends an HTTP POST request to a specified URL with the provided binary data and optionally waits for the response (unless discarded) which is output as a string.
#[node_macro::node(category("Value", "Networking", 1, 2), keywords("HTTP", "Send Data", "Post Data"), icon("NodePostRequest"), placeholder = pending_post_text)]
async fn post_request(
	_: impl Ctx,
	_primary: (),
	/// The web address to send the POST request to.
	#[name("URL")]
	url: Item<String>,
	/// The binary data to include in the body of the POST request.
	body: Item<Resource>,
	/// Makes the request run in the background without waiting on a response. This is useful for triggering webhooks without blocking the continued execution of the graph.
	discard_result: Item<bool>,
	/// Extra HTTP headers to send, one `Name: Value` pair per line, like `Authorization: Bearer …`. Unless a `Content-Type` is given here, the body is sent as `application/octet-stream`.
	#[widget(ParsedWidgetOverride::Custom = "text_area")]
	headers: Item<String>,
) -> Result<Item<String>, HttpRequestError> {
	let (url, headers) = (url.into_element(), headers.into_element());
	let discard_result = *discard_result.element();

	if url.trim().is_empty() {
		return Ok(Item::default());
	}

	let mut header_map = parse_headers(&headers)?;
	header_map
		.entry(reqwest::header::CONTENT_TYPE)
		.or_insert(reqwest::header::HeaderValue::from_static("application/octet-stream"));
	let body_bytes: Vec<u8> = body.element().as_ref().to_vec();
	let mut request = new_request(reqwest::Method::POST, &url)?;
	*request.headers_mut() = header_map;
	*request.body_mut() = Some(body_bytes.into());

	let response = send(&url, request).await?;
	if discard_result {
		return Ok(Item::default());
	}

	let text = response.text().await.map_err(|error| HttpRequestError::failed(&url, error))?;
	Ok(Item::new_from_element(text))
}

fn pending_post_text(_primary: &(), _url: &Item<String>, _body: &Item<Resource>, _discard_result: &Item<bool>, _headers: &Item<String>) -> Item<String> {
	Item::default()
}

/// Converts a text string to raw binary data. Useful for transmission over HTTP or writing to files.
#[node_macro::node(
	category("Text", "String", 6, 1),
	keywords("Encode Text", "Encode String", "ASCII", "UTF-8", "Unicode"),
	icon("NodeStringToBytes"),
	name("String to Bytes")
)]
fn string_to_bytes(
	_: impl Ctx,
	/// The text to encode, written out as UTF-8 bytes with no trailing null or length prefix.
	string: Item<String>,
) -> Item<Resource> {
	Item::new_from_element(Resource::new(string.into_element().into_bytes()))
}

/// Converts extracted raw RGBA pixel data from an input image. Each pixel becomes 4 sequential bytes. Useful for transmission over HTTP or writing to files.
#[node_macro::node(
	category("Image", 3, 2),
	keywords("Pixel Data", "Encode Image", "Encode Bitmap"),
	icon("NodeImageToBytes"),
	name("Image to Bytes"),
	version(2)
)]
fn image_to_bytes(
	_: impl Ctx,
	/// The raster image whose pixels are written out row by row from the top left, as 8-bit sRGB values. The width and height aren't included, so whatever reads the bytes needs to know them.
	#[baked]
	image: Item<Image>,
) -> Item<Resource> {
	let bytes: Vec<u8> = image
		.element()
		.data
		.iter()
		.flat_map(|color| {
			let SRGBA8 { red, green, blue, alpha } = (*color).into();
			[red, green, blue, alpha]
		})
		.collect();

	Item::new_from_element(Resource::new(bytes))
}

/// Loads binary from URLs and local asset paths.
#[node_macro::node(
	category("Value", "Networking", 2, 1),
	keywords("Read File", "URL", "File", "URL to Resource", "Load File", "Fetch File", "Fetch Resource", "Request File", "Request Resource"),
	icon("NodeLoadResource"),
	placeholder = pending_resource
)]
async fn load_resource(
	_: impl Ctx,
	_primary: (),
	/// The full web address of the file, including `https://`. An empty URL gives empty data, and in the web app the server has to allow cross-origin requests.
	#[name("URL")]
	url: Item<String>,
) -> Result<Item<Resource>, HttpRequestError> {
	let url = url.into_element();

	if url.trim().is_empty() {
		return Ok(Item::new_from_element(Resource::empty()));
	}

	let response = send(&url, new_request(reqwest::Method::GET, &url)?).await?;
	let bytes = response.bytes().await.map_err(|error| HttpRequestError::failed(&url, error))?;
	Ok(Item::new_from_element(Resource::new(bytes)))
}

fn pending_resource(_primary: &(), _url: &Item<String>) -> Item<Resource> {
	Item::new_from_element(Resource::empty())
}

/// Converts the raw byte data of an image file to a raster image.
///
/// Supports the formats: PNG, JPG, GIF, WEBP, TIFF, BMP, TGA, ICO, HDR, EXR.
#[node_macro::node(category("Image", 3, 3), keywords("Decode Image", "Decode Bitmap"), icon("NodeBytesToImage"), name("Bytes to Image"), version(2))]
fn bytes_to_image(
	_: impl Ctx,
	/// The encoded contents of an image file, like those downloaded by **Load Resource**. Empty data gives an empty image, while an unsupported or damaged file gives an error.
	data: Item<Resource>,
) -> Result<Item<Image>, ImageError> {
	let data = data.into_element();
	if data.is_empty() {
		return Ok(Item::default());
	}
	let image = PixelGrid::from_encoded(data.as_ref())?;

	Ok(Item::new_from_element(Image::new(image)))
}

/// Converts SVG markup to graphics. The **Graphic to SVG** node does the reverse.
#[node_macro::node(
	category("Text", "SVG", 1, 1),
	keywords("Parse SVG", "Read SVG", "Decode SVG", "SVG String"),
	icon("NodeSvgToGraphic"),
	name("SVG to Graphic")
)]
fn svg_to_graphic(
	_: impl Ctx,
	/// SVG markup as text, like the contents of an `.svg` file or the response of a **Get Request**. Empty text gives an empty list, and markup that can't be parsed gives an error.
	#[name("SVG")]
	svg: Item<String>,
) -> Result<List<Graphic>, svg_convert::Error> {
	let svg = svg.into_element();
	if svg.trim().is_empty() {
		return Ok(List::new());
	}

	let resolvers = svg_convert::Resolvers {
		font: &*SVG_FONTS,
		..Default::default()
	};
	svg_convert::convert(&svg, &svg_convert::Options::default(), &resolvers)
}

/// The fonts for SVG text, with the bundled fallback font standing in for every font family.
/// Without a font to lay it out with, `<text>` would be left out.
static SVG_FONTS: LazyLock<FontdbResolver> = LazyLock::new(|| {
	FontdbResolver::new(|| {
		let mut font_database = Database::new();
		font_database.load_font_data(text_nodes::FALLBACK_FONT_RESOURCE.to_vec());

		// Text with none of its own font families available falls back to the serif family
		let fallback_family = font_database.faces().next().and_then(|face| face.families.first().cloned());
		if let Some((family, _)) = fallback_family {
			font_database.set_serif_family(family);
		}

		font_database
	})
});

/// Converts the graphics within a rectangle to SVG markup, giving the text an `.svg` file would contain.
///
/// Effects and images are kept, embedding as pixels whatever SVG can't describe. The **SVG to Graphic** node converts markup back to graphics.
#[node_macro::node(category("Text", "SVG", 1, 2), keywords("Export SVG", "Write SVG", "Encode SVG", "SVG String"), icon("NodeGraphicToSvg"), name("Graphic to SVG"), placeholder = pending_svg)]
async fn graphic_to_svg(
	_: impl Ctx,
	/// The graphics to convert.
	content: List<Graphic>,
	/// Places the rectangle the SVG covers, measured from the origin of the content's local coordinate space. The SVG is the size of the rectangle and has its origin at the top left corner. By default, it's a square 1000 px across centered at (500, 500).
	#[unit(" px")]
	#[default(500., 500., 1000., 1000.)]
	extent: Item<DAffine2>,
	#[scope(wgpu_executor::IDENTIFIER)] executor: Item<::wgpu_executor::WgpuExecutor>,
) -> Result<Item<String>, NodeError> {
	svg_of_extent(content, *extent.element(), executor.into_element()).await.map(Item::new_from_element)
}

/// The markup of an SVG covering the rectangle `extent` places, a unit square centered on its origin, or empty text if the rectangle is flat.
async fn svg_of_extent(content: List<Graphic>, extent: DAffine2, executor: ::wgpu_executor::WgpuExecutor) -> Result<String, NodeError> {
	if extent.matrix2.determinant() == 0. || !extent.is_finite() {
		log::trace!("Invalid extent received for SVG conversion");
		return Ok(String::new());
	}

	// The SVG's axes run along the rectangle's edges, so a turned or slanted rectangle is a turned or slanted view of the content
	let DMat2 { x_axis, y_axis } = extent.matrix2;
	let size = DVec2::new(x_axis.length(), y_axis.length());
	let corner = extent.transform_point2(DVec2::splat(-0.5));
	let view_to_content = DAffine2::from_mat2_translation(DMat2::from_cols(x_axis / size.x, y_axis / size.y), corner);

	let view = Footprint {
		transform: view_to_content.inverse(),
		// A generator draws nothing in a view one pixel across
		resolution: size.ceil().as_uvec2().max(UVec2::splat(2)),
		..Default::default()
	};
	let render_params = RenderParams {
		view: Some(view),
		canvas_image_scale: 1.,
		render_output_type: rendering::RenderOutputType::Svg,
		for_export: true,
		..Default::default()
	};

	let mut render = SvgRender::new();
	content.render_svg(&mut render, &render_params);
	render.wrap_with_transform(view.transform, Some(size));
	let SvgRenderOutput {
		mut svg,
		image_data,
		effect_maps,
		deferred_images,
		..
	} = render.into();

	// What SVG can't describe is rendered by the GPU, then embedded in place of the placeholders standing in for it
	let renders = executor.render_svg_placeholders(&effect_maps, &deferred_images, view);
	let mut image_data = image_data.into_iter().collect();
	executor.substitute_svg_placeholders(&mut svg, &mut image_data, renders).await.map_err(NodeError::new)?;

	Ok(svg)
}

fn pending_svg(_content: &List<Graphic>, _extent: &Item<DAffine2>, _executor: &Item<::wgpu_executor::WgpuExecutor>) -> Item<String> {
	Item::new_from_element(String::new())
}

/// Renders the input graphics within a rectangle into a raster image of a chosen resolution.
///
/// Raster effects work on any graphic without this, so it's only needed to bake graphics into pixels.
#[node_macro::node(category("Image", 1, 1), icon("NodeRasterize"), version(4), placeholder = pending_raster)]
async fn rasterize(
	_: impl Ctx,
	/// The graphics to render as an image.
	data: List<Graphic>,
	/// Places the rectangle the image covers, measured from the origin of the content's local coordinate space. By default, it's a square 1000 px across centered at (500, 500).
	#[unit(" px")]
	#[default(500., 500., 1000., 1000.)]
	extent: Item<DAffine2>,
	/// The number of pixels across and down the image, spread over the rectangle whatever its size. By default, it's 1000 by 1000, one pixel per px of the default rectangle.
	#[unit(" px")]
	#[hard(1..)]
	#[default(1000., 1000.)]
	resolution: Item<DVec2>,
	#[scope(wgpu_executor::IDENTIFIER)] executor: Item<::wgpu_executor::WgpuExecutor>,
) -> Result<List<Image>, NodeError> {
	rasterize_with_vello(data, *extent.element(), resolution.element().as_uvec2(), executor.into_element()).await
}

/// Renders `data` within the rectangle `extent` places, a unit square centered on its origin, as an image of `resolution` pixels.
async fn rasterize_with_vello(data: List<Graphic>, extent: DAffine2, resolution: UVec2, executor: ::wgpu_executor::WgpuExecutor) -> Result<List<Image>, NodeError> {
	if extent.matrix2.determinant() == 0. || resolution.cmpeq(UVec2::ZERO).any() {
		log::trace!("Invalid extent or resolution received for rasterization");
		return Ok(List::new());
	}

	// An image fills the unit square from its corner rather than its center
	let image_transform = extent * DAffine2::from_translation(DVec2::splat(-0.5));

	// The pixels run along the rectangle's edges, so a turned or slanted rectangle is a turned or slanted view of the content
	let view = DAffine2::from_scale(resolution.as_dvec2()) * image_transform.inverse();
	let render_params = RenderParams {
		footprint: Footprint {
			transform: image_transform,
			resolution,
			..Default::default()
		},
		for_export: true,
		..Default::default()
	};
	let texture = executor
		.render_vello(resolution, view, &mut |scene| data.render_to(scene, DAffine2::IDENTITY, &render_params))
		.map_err(NodeError::new)?;
	let raster = ConvertAsync::<Image, _>::convert(Brushwork::new(texture), executor).await;

	// The input's layers stay reachable so the renderer can expose their click targets to the editor's tools
	Ok(List::new_from_item(
		Item::new_from_element(raster)
			.with_attribute(ATTR_TRANSFORM, image_transform)
			.with_attribute(ATTR_EDITOR_MERGED_LAYERS, data),
	))
}

fn pending_raster(_data: &List<Graphic>, _extent: &Item<DAffine2>, _resolution: &Item<DVec2>, _executor: &Item<::wgpu_executor::WgpuExecutor>) -> List<Image> {
	List::new()
}

/// Renders graphical content where it is visible in the context's footprint, at the footprint's resolution, so it can feed an input that expects a raster image.
#[node_macro::node(transient, adapter(conversion), placeholder = pending_auto_raster)]
async fn auto_rasterize<T: Into<Graphic> + Send + 'static>(
	ctx: impl Ctx + ExtractFootprint,
	#[implementations(List<Graphic>, List<Vector>, List<Color>, List<Gradient>)] content: T,
	#[scope(wgpu_executor::IDENTIFIER)] executor: Item<::wgpu_executor::WgpuExecutor>,
) -> Result<Item<Image>, NodeError> {
	let content = List::new_from_element(content.into());
	let Some((transform, resolution)) = visible_area(&content, ctx.footprint()) else {
		return Ok(empty_raster());
	};

	let rendered = rasterize_with_vello(content, transform, resolution, executor.into_element()).await?;
	Ok(rendered.into_iter().next().unwrap_or_else(empty_raster))
}

fn empty_raster() -> Item<Image> {
	Item::new_from_element(Image::new(PixelGrid::default()))
}

/// The part of the content's bounds visible in the footprint, as the area transform and resolution `rasterize_with_vello` renders, keeping the footprint's pixel density.
fn visible_area(content: &List<Graphic>, footprint: &Footprint) -> Option<(DAffine2, UVec2)> {
	let viewport = footprint.viewport_bounds_in_local_space();
	let visible = match content.bounding_box(DAffine2::IDENTITY, true) {
		RenderBoundingBox::Rectangle([start, end]) => viewport.intersect(&AxisAlignedBbox { start, end }),
		RenderBoundingBox::Infinite => viewport,
		RenderBoundingBox::None => return None,
	};

	let size = visible.size();
	if size.cmple(DVec2::ZERO).any() {
		return None;
	}

	let transform = DAffine2::from_scale_angle_translation(size, 0., visible.start + size / 2.);
	let resolution = (size * footprint.scale()).ceil().as_uvec2().max(UVec2::ONE);
	Some((transform, resolution))
}

fn pending_auto_raster<T>(_content: &T, _executor: &Item<::wgpu_executor::WgpuExecutor>) -> Item<Image> {
	empty_raster()
}

#[node_macro::node(transient, inject_scope)]
fn editor_api(_: impl Ctx, #[scope("editor-api")] editor_api: Item<Arc<PlatformEditorApi>>) -> Item<Arc<PlatformEditorApi>> {
	editor_api
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Application IO is unavailable")]
pub struct ApplicationIoError;

#[node_macro::node(transient, inject_scope)]
fn application_io(_: impl Ctx, #[scope(editor_api::IDENTIFIER)] editor_api: Item<Arc<PlatformEditorApi>>) -> Result<Item<Arc<PlatformApplicationIo>>, ApplicationIoError> {
	editor_api.into_element().application_io.clone().map(Item::new_from_element).ok_or(ApplicationIoError)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Resource {0} was not found")]
pub struct ResourceError(ResourceHash);

#[node_macro::node(transient, placeholder = pending_stored_resource)]
async fn resource(
	_: impl Ctx,
	/// The content hash identifying which stored resource to load.
	hash: Item<ResourceHash>,
	/// The scope-provided application IO giving access to the platform's resource storage.
	#[scope(application_io::IDENTIFIER)]
	application_io: Item<Arc<PlatformApplicationIo>>,
) -> Result<Item<Resource>, ResourceError> {
	let hash = hash.into_element();
	let resource = application_io.element().load_resource(hash).await.ok_or(ResourceError(hash))?;
	Ok(Item::new_from_element(resource))
}

fn pending_stored_resource(_hash: &Item<ResourceHash>, _application_io: &Item<Arc<PlatformApplicationIo>>) -> Item<Resource> {
	Item::new_from_element(Resource::empty())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Resource {0} is missing")]
pub struct MissingResourceError(ResourceId);

#[node_macro::node(transient)]
fn missing_resource(_: impl Ctx, id: Item<ResourceId>) -> Result<Item<Resource>, (Item<Resource>, MissingResourceError)> {
	Err((Item::new_from_element(Resource::empty()), MissingResourceError(id.into_element())))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ResolveResourceError {
	#[error("Resource {0} is missing")]
	Missing(ResourceId),
	#[error("Resource {0} was not found")]
	NotFound(ResourceHash),
}

/// Loads the resource a document refers to by ID, inserted by the compiler where a resource is expected.
#[node_macro::node(transient, adapter(conversion), placeholder = pending_resolved_resource)]
async fn resolve_resource(
	_: impl Ctx,
	id: Item<ResourceId>,
	#[scope("resources")] resources: Item<ResourceTable>,
	#[scope(application_io::IDENTIFIER)] application_io: Item<Arc<PlatformApplicationIo>>,
) -> Result<Item<Resource>, (Item<Resource>, ResolveResourceError)> {
	let empty = || Item::new_from_element(Resource::empty());
	let id = id.into_element();
	let Some(hash) = resources.element().hash(id) else {
		return Err((empty(), ResolveResourceError::Missing(id)));
	};

	match application_io.element().load_resource(hash).await {
		Some(resource) => Ok(Item::new_from_element(resource)),
		None => Err((empty(), ResolveResourceError::NotFound(hash))),
	}
}

fn pending_resolved_resource(_id: &Item<ResourceId>, _resources: &Item<ResourceTable>, _application_io: &Item<Arc<PlatformApplicationIo>>) -> Item<Resource> {
	Item::new_from_element(Resource::empty())
}

#[node_macro::node(transient, inject_scope)]
fn wgpu_executor(_: impl Ctx, #[scope(application_io::IDENTIFIER)] application_io: Item<Arc<PlatformApplicationIo>>) -> Result<Item<::wgpu_executor::WgpuExecutor>, ::wgpu_executor::NoGpuError> {
	application_io.element().gpu_executor().cloned().map(Item::new_from_element).ok_or(::wgpu_executor::NoGpuError)
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::Color;
	use core_types::list::ATTR_APPEARANCE;
	use graphic_types::generator::Generator;
	use graphic_types::vector_types::kurbo::{self, Shape};
	use graphic_types::{Appearance, Coverage, Effect, EffectOperation, stamp_effect};

	/// A red rectangle covering x from 0 to 500 px and y from 0 to 1000 px.
	fn left_half_red() -> List<Graphic> {
		let red = Item::new_from_element(Image::new(PixelGrid::new(1, 1, Color::RED))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(500., 1000.)));
		List::new_from_item(Item::new_from_element(Graphic::Image(Box::new(red))))
	}

	/// Asserts each pixel of the image's first row is red for the first `red_columns` columns and transparent after.
	fn assert_first_row_red_up_to(image: &PixelGrid<Color>, red_columns: u32) {
		for x in 0..image.width {
			let expected_red = x < red_columns;
			assert_eq!(
				image.data[x as usize].a() > 0.5,
				expected_red,
				"pixel {x} should be {}",
				if expected_red { "red" } else { "transparent" }
			);
		}
	}

	fn raster_covering(area_size: DVec2, offset: DVec2) -> List<Graphic> {
		let raster = Item::new_from_element(Image::new(PixelGrid::new(1, 1, Color::RED))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale_angle_translation(area_size, 0., offset));
		List::new_from_item(Item::new_from_element(Graphic::Image(Box::new(raster))))
	}

	fn half_scale_viewport() -> Footprint {
		Footprint {
			transform: DAffine2::from_scale(DVec2::splat(0.5)),
			resolution: UVec2::splat(400),
			..Default::default()
		}
	}

	#[test]
	fn the_visible_area_is_the_visible_part_of_the_content_at_the_viewport_density() {
		let content = raster_covering(DVec2::new(500., 1000.), DVec2::ZERO);

		let (transform, resolution) = visible_area(&content, &half_scale_viewport()).expect("the content is partly visible");

		assert_eq!(transform, DAffine2::from_scale_angle_translation(DVec2::new(500., 800.), 0., DVec2::new(250., 400.)));
		assert_eq!(resolution, UVec2::new(250, 400));
	}

	#[test]
	fn content_outside_the_viewport_has_no_visible_area() {
		let content = raster_covering(DVec2::splat(100.), DVec2::new(2000., 0.));

		assert!(visible_area(&content, &half_scale_viewport()).is_none());
	}

	#[test]
	fn empty_content_has_no_visible_area() {
		assert!(visible_area(&List::new(), &half_scale_viewport()).is_none());
	}

	/// A 100 by 50 px rectangle filled with red, its top left corner at (20, 30).
	fn red_rectangle() -> Item<Graphic> {
		let mut rectangle = Vector::item_from_bezpath(&kurbo::Rect::new(20., 30., 120., 80.).to_path(0.1));
		rectangle.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_fill(), Graphic::Color(Item::new_from_element(Color::RED))));
		Item::new_from_element(Graphic::Vector(Box::new(rectangle)))
	}

	/// An upright rectangle of `size` with its top left corner at `corner`.
	fn upright_extent(corner: DVec2, size: DVec2) -> DAffine2 {
		DAffine2::from_scale_angle_translation(size, 0., corner + size / 2.)
	}

	async fn svg_of(content: List<Graphic>, extent: DAffine2) -> Option<String> {
		let executor = ::wgpu_executor::WgpuExecutor::for_tests().await?;
		Some(svg_of_extent(content, extent, executor).await.expect("the content should convert"))
	}

	/// The bounds of what the markup draws, measured from the SVG's origin.
	fn converted_back_bounds(svg: String) -> [DVec2; 2] {
		let converted = svg_to_graphic((), Item::new_from_element(svg)).expect("the markup should parse");
		let RenderBoundingBox::Rectangle(bounds) = converted.bounding_box(DAffine2::IDENTITY, false) else {
			panic!("the markup should draw something with a size")
		};
		bounds
	}

	#[test]
	fn svg_text_comes_in_as_shapes_whatever_font_it_names() {
		let [start, end] =
			converted_back_bounds(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><text x="10" y="40" font-size="32" font-family="Arial">Hello</text></svg>"#.to_string());

		assert!(start.x >= 10. && end.x > 50. && start.y < 25. && end.y > 38., "The text spans {start} to {end}");
	}

	#[tokio::test]
	async fn an_svg_covers_its_extent_from_the_top_left_corner() {
		let extent = upright_extent(DVec2::new(10., 25.), DVec2::new(200.5, 100.));
		let Some(svg) = svg_of(List::new_from_item(red_rectangle()), extent).await else { return };

		assert!(svg.contains(r#"width="200.5" height="100""#), "{svg}");
		assert_eq!(converted_back_bounds(svg), [DVec2::new(10., 5.), DVec2::new(110., 55.)]);
	}

	#[tokio::test]
	async fn an_svg_turns_its_view_of_the_content_with_its_extent() {
		// Turned a quarter turn, the SVG's x axis runs down the document and its y axis runs left, from the corner at (130, 30)
		let extent = DAffine2::from_scale_angle_translation(DVec2::new(80., 200.), std::f64::consts::FRAC_PI_2, DVec2::new(30., 70.));
		let Some(svg) = svg_of(List::new_from_item(red_rectangle()), extent).await else { return };

		assert!(svg.contains(r#"width="80" height="200""#), "{svg}");
		let [min, max] = converted_back_bounds(svg);
		assert!(min.distance(DVec2::new(0., 10.)) < 1e-3 && max.distance(DVec2::new(50., 110.)) < 1e-3, "{min} to {max}");
	}

	#[tokio::test]
	async fn an_svg_is_the_size_of_its_extent_whatever_its_content() {
		let color = List::new_from_element(Graphic::Color(Item::new_from_element(Color::RED)));
		let gradient = List::new_from_element(Graphic::Gradient(Item::new_from_element(Gradient::default())));

		for content in [List::new(), color.clone(), gradient] {
			let Some(svg) = svg_of(content, upright_extent(DVec2::ZERO, DVec2::new(100., 50.))).await else {
				return;
			};
			assert!(svg.contains(r#"width="100" height="50""#), "{svg}");
		}

		let Some(flat) = svg_of(color, upright_extent(DVec2::ZERO, DVec2::new(100., 0.))).await else {
			return;
		};
		assert_eq!(flat, "");
	}

	#[tokio::test]
	async fn an_svg_embeds_what_only_the_gpu_draws() {
		let mut filtered = red_rectangle();
		stamp_effect(&mut filtered, Effect::new(&EffectOperation::Median { radius: 5. }));
		let fractal = Item::new_from_element(Graphic::Generator(Item::new_from_element(Generator::Mandelbrot))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(50.)));

		for content in [filtered, fractal] {
			let Some(svg) = svg_of(List::new_from_item(content), upright_extent(DVec2::ZERO, DVec2::splat(150.))).await else {
				return;
			};
			assert!(svg.contains("data:image/png;base64,"), "{svg}");
			assert!(!svg.contains("<!--"), "a placeholder is left unfilled: {svg}");
		}
	}

	#[tokio::test]
	async fn rasterize_renders_its_area_at_its_resolution() {
		let Some(executor) = ::wgpu_executor::WgpuExecutor::for_tests().await else { return };

		let area = DAffine2::from_scale_angle_translation(DVec2::splat(1000.), 0., DVec2::splat(500.));
		let output = rasterize_with_vello(left_half_red(), area, UVec2::splat(4), executor).await.expect("Rasterize should render");

		let image = output.iter_element_values().next().expect("Rasterize should output one image").data();
		assert_eq!((image.width, image.height), (4, 4));
		assert_first_row_red_up_to(image, 2);
	}

	#[tokio::test]
	async fn rasterize_turns_its_view_of_the_content_with_its_area() {
		let Some(executor) = ::wgpu_executor::WgpuExecutor::for_tests().await else { return };

		// Turned a quarter turn, the image's rows run down the document, so the red left half fills its bottom rows
		let area = DAffine2::from_scale_angle_translation(DVec2::splat(1000.), std::f64::consts::FRAC_PI_2, DVec2::splat(500.));
		let output = rasterize_with_vello(left_half_red(), area, UVec2::splat(4), executor).await.expect("Rasterize should render");

		let image = output.iter_element_values().next().expect("Rasterize should output one image").data();
		for y in 0..image.height {
			for x in 0..image.width {
				let red = image.data[(y * image.width + x) as usize].a() > 0.5;
				assert_eq!(red, y >= 2, "pixel ({x}, {y})");
			}
		}
	}

	// What 'Rasterize' version 1 output for a footprint, its migrated area transform and resolution reproduce
	#[tokio::test]
	async fn rasterize_renders_a_migrated_footprint_where_it_did() {
		let Some(executor) = ::wgpu_executor::WgpuExecutor::for_tests().await else { return };

		// Version 1 rendered the 4 by 2 pixel footprint over x from 250 to 750 px, its transform placing the image's corner-anchored unit square
		let footprint_transform = DAffine2::from_scale_angle_translation(DVec2::new(500., 1000.), 0., DVec2::new(250., 0.));
		let migrated_area = footprint_transform * DAffine2::from_translation(DVec2::splat(0.5));

		let output = rasterize_with_vello(left_half_red(), migrated_area, UVec2::new(4, 2), executor).await.expect("Rasterize should render");

		assert_eq!(output.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM, 0), footprint_transform);

		let image = output.element(0).expect("Rasterize should output one image").data();
		assert_eq!((image.width, image.height), (4, 2));
		assert_first_row_red_up_to(image, 2);
	}
}
