use core_types::Ctx;
use core_types::NodeError;
use core_types::color::SRGBA8;
use core_types::list::{Item, List};
use core_types::math::bbox::Bbox;
use core_types::ops::ConvertAsync;
use core_types::transform::{Footprint, RenderQuality};
use core_types::{ATTR_EDITOR_MERGED_LAYERS, ATTR_TRANSFORM};
use glam::{DAffine2, UVec2};
pub use graph_craft::application_io::resource::{Resource, ResourceHash, ResourceId};
pub use graph_craft::application_io::*;
pub use graph_craft::document::value::RenderOutputType;
#[cfg(target_family = "wasm")]
pub use graphene_canvas_utils as canvas_utils;
use graphic_types::Graphic;
use graphic_types::raster_types::{CPU, GPU, Raster, Storage};
use graphic_types::raster_types::{Image, ImageError};
use raster_nodes::raster_kernel::raster_kernel_pipeline;
use rendering::{Render, RenderParams};
use std::sync::Arc;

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
#[node_macro::node(category("Data: I/O"), icon("NodeGetRequest"), placeholder = pending_text)]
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
#[node_macro::node(category("Data: I/O"), icon("NodePostRequest"), placeholder = pending_post_text)]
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
#[node_macro::node(category("Data: I/O"), icon("NodeStringToBytes"), name("String to Bytes"))]
fn string_to_bytes(
	_: impl Ctx,
	/// The text to encode, written out as UTF-8 bytes with no trailing null or length prefix.
	string: Item<String>,
) -> Item<Resource> {
	Item::new_from_element(Resource::new(string.into_element().into_bytes()))
}

/// Converts extracted raw RGBA pixel data from an input image. Each pixel becomes 4 sequential bytes. Useful for transmission over HTTP or writing to files.
#[node_macro::node(category("Data: I/O"), icon("NodeImageToBytes"), name("Image to Bytes"), placeholder = pending_image_bytes)]
async fn image_to_bytes(
	_: impl Ctx,
	/// The raster image whose pixels are written out row by row from the top left, as 8-bit sRGB values. The width and height aren't included, so whatever reads the bytes needs to know them.
	image: Item<Raster<GPU>>,
	#[scope(raster_kernel_pipeline::IDENTIFIER)] pipeline: Item<::wgpu_executor::WgpuPipelineCache>,
) -> Result<Item<Resource>, NodeError> {
	let image = image.into_element();
	if image.is_empty() {
		return Ok(Item::new_from_element(Resource::empty()));
	}

	let executor = pipeline.element().executor().cloned().ok_or_else(|| NodeError::new("A GPU is required to read a GPU raster"))?;
	let image = image.convert(Footprint::DEFAULT, executor).await;
	let bytes: Vec<u8> = image
		.data
		.iter()
		.flat_map(|color| {
			let SRGBA8 { red, green, blue, alpha } = (*color).into();
			[red, green, blue, alpha]
		})
		.collect();

	Ok(Item::new_from_element(Resource::new(bytes)))
}

fn pending_image_bytes(_image: &Item<Raster<GPU>>, _pipeline: &Item<::wgpu_executor::WgpuPipelineCache>) -> Item<Resource> {
	Item::new_from_element(Resource::empty())
}

/// Loads binary from URLs and local asset paths.
#[node_macro::node(category("Data: I/O"), icon("NodeLoadResource"), placeholder = pending_resource)]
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
#[node_macro::node(category("Data: I/O"), icon("NodeBytesToImage"), name("Bytes to Image"), memoize)]
fn bytes_to_image(
	_: impl Ctx,
	/// The encoded contents of an image file, like those downloaded by **Load Resource**. Empty data gives an empty image, while an unsupported or damaged file gives an error.
	data: Item<Resource>,
) -> Result<Item<Raster<CPU>>, ImageError> {
	let data = data.into_element();
	if data.is_empty() {
		return Ok(Item::default());
	}
	let image = Image::from_encoded(data.as_ref())?;

	Ok(Item::new_from_element(Raster::new_cpu(image)))
}

/// Converts SVG to graphics.
#[node_macro::node(category("Graphic"), icon("NodeBytesToImage"), name("SVG to Graphic"))]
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

	svg_convert::convert(&svg, &svg_convert::Options::default())
}

/// Renders a view of the input graphics within an area defined by the *Footprint*, producing a raster image.
#[node_macro::node(category("Raster"), icon("NodeRasterize"), placeholder = pending_raster)]
async fn rasterize(
	_: impl Ctx,
	/// The graphics to render as an image.
	data: List<Graphic>,
	/// The area of the document to render, and the resolution to render it at.
	#[default(0., 0., 1000., 1000.)]
	footprint: Item<Footprint>,
	#[scope(wgpu_executor::IDENTIFIER)] executor: Item<::wgpu_executor::WgpuExecutor>,
) -> Result<List<Raster<GPU>>, NodeError> {
	rasterize_with_vello(data, footprint.into_element(), executor.into_element()).await
}

async fn rasterize_with_vello(data: List<Graphic>, footprint: Footprint, executor: ::wgpu_executor::WgpuExecutor) -> Result<List<Raster<GPU>>, NodeError> {
	let resolution = footprint.resolution;
	if footprint.transform.matrix2.determinant() == 0. || resolution.cmpeq(UVec2::ZERO).any() {
		log::trace!("Invalid footprint received for rasterization");
		return Ok(List::new());
	}

	let aabb = Bbox::from_transform(footprint.transform).to_axis_aligned_bbox();
	let view = DAffine2::from_scale(resolution.as_dvec2() / aabb.size()) * DAffine2::from_translation(-aabb.start);
	let render_params = RenderParams {
		// What it renders is kept like an export, so it renders as exactly
		footprint: Footprint {
			transform: view,
			quality: RenderQuality::Full,
			..footprint
		},
		render_output_type: rendering::RenderOutputType::Vello,
		for_export: true,
		..Default::default()
	};
	let texture = executor
		.render_vello_raster(resolution, view, &mut |scene| data.render_to_vello(scene, DAffine2::IDENTITY, &render_params))
		.map_err(NodeError::new)?;

	// The input's layers stay reachable so the renderer can expose their click targets to the editor's tools
	Ok(List::new_from_item(
		Item::new_from_element(Raster::new_gpu(texture))
			.with_attribute(ATTR_TRANSFORM, footprint.transform)
			.with_attribute(ATTR_EDITOR_MERGED_LAYERS, data),
	))
}

fn pending_raster(_data: &List<Graphic>, _footprint: &Item<Footprint>, _executor: &Item<::wgpu_executor::WgpuExecutor>) -> List<Raster<GPU>> {
	List::new()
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

#[node_macro::node(transient, inject_scope)]
fn wgpu_executor(_: impl Ctx, #[scope(application_io::IDENTIFIER)] application_io: Item<Arc<PlatformApplicationIo>>) -> Result<Item<::wgpu_executor::WgpuExecutor>, ::wgpu_executor::NoGpuError> {
	application_io.element().gpu_executor().cloned().map(Item::new_from_element).ok_or(::wgpu_executor::NoGpuError)
}

#[node_macro::node(category(""), inject_scope)]
fn try_wgpu_executor(_: impl Ctx, #[scope(application_io::IDENTIFIER)] application_io: Item<Arc<PlatformApplicationIo>>) -> Item<Option<::wgpu_executor::WgpuExecutor>> {
	Item::new_from_element(application_io.element().gpu_executor().cloned())
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::Color;
	use glam::DVec2;

	#[test]
	fn svg_to_graphic_converts_nothing_from_blank_text() {
		let converted = svg_to_graphic((), Item::new_from_element(" \n".to_string()));
		assert!(converted.is_ok_and(|content| content.is_empty()));
	}

	#[test]
	fn svg_to_graphic_converts_each_shape_of_the_svg() {
		let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="4" height="4"/><circle r="2"/></svg>"#;
		let converted = svg_to_graphic((), Item::new_from_element(svg.to_string()));
		assert_eq!(converted.map(|content| content.len()).ok(), Some(2));
	}

	#[test]
	fn svg_to_graphic_reports_malformed_svg() {
		assert!(svg_to_graphic((), Item::new_from_element("<svg".to_string())).is_err());
	}

	#[tokio::test]
	async fn rasterize_renders_the_footprint_area_at_its_resolution() {
		let Some(executor) = ::wgpu_executor::WgpuExecutor::new().await else { return };

		let red = Item::new_from_element(Raster::new_cpu(Image::new(1, 1, Color::RED))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(500., 1000.)));
		let data = List::new_from_item(Item::new_from_element(Graphic::RasterCPU(Box::new(red))));
		let footprint = Footprint {
			transform: DAffine2::from_scale(DVec2::splat(1000.)),
			resolution: UVec2::splat(4),
			..Default::default()
		};

		let output = rasterize_with_vello(data, footprint, executor.clone()).await.expect("Rasterize should render");

		let raster = output.iter_element_values().next().expect("Rasterize should output one image").clone();
		let raster: Raster<CPU> = raster.convert(Footprint::DEFAULT, executor).await;
		let image = raster.data();
		assert_eq!((image.width, image.height), (4, 4));
		for x in 0..4 {
			let pixel = image.data[(4 + x) as usize];
			let expected_red = x < 2;
			assert_eq!(pixel.a() > 0.5, expected_red, "pixel {x} should be {}", if expected_red { "red" } else { "transparent" });
		}
	}
}
