mod convert;
mod slices;

pub use convert::{ATTR_OLLEV_REPEAT, RepeatStructure};
pub use slices::TraceSlot;

use core_types::list::{Item, List};
use core_types::runtime::Runtime;
use core_types::transform::{Footprint, RenderQuality};
use core_types::{ATTR_TRANSFORM, CacheHash, CloneVarArgs, Color, Context, Ctx, ExtractAll, ModifyFootprint, OwnedContextImpl, Poll, RuntimeHandle, SourceId};
use glam::{DAffine2, DVec2, UVec2};
use graphic_types::Graphic;
use raster_types::Image;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

/// The parts of ollev's model Graphite renders natively. ollev lowers the rest into these.
pub const CAPABILITIES: ollev::Capabilities = ollev::Capabilities {
	even_odd: false,
	path_gradients: false,
	blur: false,
	radial_focus: false,
	clips: true,
	dashes: true,
	transparent_stops: true,
};

/// Tracing time per evaluation, leaving room in the frame for the render. ollev only checks it at checkpoints, which can
/// overrun it by about half a second on a large image.
const SLICE: Duration = Duration::from_millis(10);

/// A trace's peak memory per traced pixel, measured on a busy image.
const BYTES_PER_PIXEL: f64 = 800.;

/// The most memory a trace may take in the browser without the override, which is also the default limit everywhere.
const BROWSER_MAX_MEGABYTES: f64 = 1000.;

/// Traces an image into a stack of filled and stroked shapes, drawn bottom to top as an artist would layer them.
///
/// The trace runs in slices, one per evaluation, showing the shapes traced so far until it is done.
#[node_macro::node(
	category("Image", 1, 2),
	keywords("Trace Bitmap", "Vector Trace", "Live Trace", "Raster to Vector"),
	icon("NodeVectorize"),
	memoize,
	version(3)
)]
fn vectorize(
	ctx: impl Ctx + CloneVarArgs + ExtractAll + ModifyFootprint,
	/// The image to trace, read at its own resolution wherever the view is, so panning doesn't restart the trace.
	#[baked]
	#[implementations(Context -> Item<Image>)]
	image: impl Node<Context<'static>, Output = Item<Image>>,
	/// How much detail to keep, as a multiple of the default level read from how busy the image is. Higher values spend more segments on smaller features.
	#[default(1.)]
	#[hard(0.01..)]
	detail: Item<f64>,
	/// How far the shapes may deviate from the image, as a multiple of the image's own noise. Higher values give fewer, simpler shapes.
	#[default(1.)]
	#[hard(0..)]
	tolerance: Item<f64>,
	/// Finds translucent layers and traces what they cover beneath them. Off, every region is drawn opaque.
	#[default(false)]
	translucency: Item<bool>,
	/// Draws lines as strokes along their centerlines, dashed and dotted ones included. Off, lines are filled shapes.
	#[default(false)]
	strokes: Item<bool>,
	/// Refits outlines as circles, ellipses and rectangles. Off, every outline stays a path.
	#[default(true)]
	primitives: Item<bool>,
	/// Merges shaded bands into gradients and draws glows. Off, edges stay hard.
	#[default(false)]
	effects: Item<bool>,
	/// Draws repeated shapes as instances of one shape. Off, every copy is a shape of its own.
	#[default(true)]
	instancing: Item<bool>,
	/// Fits gradients along a curve of a shape's boundary to shaded bands. Off, bands take linear or radial gradients.
	#[default(false)]
	path_gradients: Item<bool>,
	/// The most memory the trace may take: a larger image is traced at a size that fits and its shapes scaled back up. 0 traces every pixel.
	#[default(1000.)]
	#[hard(0..)]
	#[unit(" MB")]
	max_memory: Item<f64>,
	/// Allows a memory limit above 1000 MB, or none, in the browser, where the trace can run out of memory and crash the editor. The desktop app has no such limit.
	#[default(false)]
	exceed_browser_limit: Item<bool>,
	/// Lets fills shade with gradients. Off, every fill is one color and a shading becomes bands of its tones.
	#[default(true)]
	gradients: Item<bool>,
	/// The most colors the shapes may use, the palette chosen to draw the image best. 0 allows any number.
	#[default(0.)]
	#[hard(0..)]
	colors: Item<f64>,
	/// Colors the palette keeps as they are, the others chosen around them. Used only with a color count.
	keep_colors: List<Color>,
	/// How much more differences in hue and saturation count than in lightness when the palette is chosen. At 1 they count as the eye sees them, and hues of a similar lightness may share a gray; higher, hues such as skin or foliage get colors of their own. Used only with a color count.
	#[default(2.)]
	#[hard(0.25..8)]
	#[range]
	vividness: Item<f64>,
	/// Cuts the shapes into cells that tile the image without overlapping or gaps, each in one shape's fill.
	#[default(false)]
	planar: Item<bool>,
	/// The least area a shape shows, in pixels of the image: a smaller shape is left out, what lies beneath showing instead, and a smaller planar cell joins the neighbor it shares the most boundary with.
	#[default(0.)]
	#[hard(0..)]
	#[unit(" px²")]
	min_area: Item<f64>,
	/// How far the boundaries of planar cells are smoothed along their length, in pixels. Corners between long edges stay sharp.
	#[default(0.)]
	#[hard(0..)]
	#[unit(" px")]
	smoothness: Item<f64>,
	/// Where to keep more or less detail, read where it lies over the image in the document, several images composited bottom to top: white raising the detail and black lowering it by the range, mid gray, transparency and anywhere off it as set. Paint it with the Brush tool on a layer over the image, wired in through a Rasterize node covering the painted area.
	#[expose]
	#[implementations(Context -> List<Image>)]
	detail_map: impl Node<Context<'static>, Output = List<Image>>,
	/// How strongly the detail map changes the detail: white multiplies it by this, black divides it by this, mid gray leaves it.
	#[default(4.)]
	#[hard(1..16)]
	#[range]
	detail_map_range: Item<f64>,
	#[scope("runtime")] runtime: Item<RuntimeHandle>,
	#[source_id] source: Item<SourceId>,
	#[data] trace: TraceSlot,
	#[data] grid: ImageGrid,
) -> Poll<List<Graphic>> {
	let stages = ollev::Stages {
		translucency: *translucency.element(),
		strokes: *strokes.element(),
		primitives: *primitives.element(),
		effects: *effects.element(),
		instancing: *instancing.element(),
		path_gradients: *path_gradients.element(),
	};
	let runtime = runtime.element();
	let source = *source.element();

	let max_megabytes = Some(*max_memory.element()).filter(|&megabytes| megabytes > 0.);
	if cfg!(target_family = "wasm") && !*exceed_browser_limit.element() && max_megabytes.is_none_or(|megabytes| megabytes > BROWSER_MAX_MEGABYTES) {
		trace.clear();
		runtime.report_progress(source, None);
		return Poll::error(format!(
			"A memory limit above {BROWSER_MAX_MEGABYTES} MB, or none, can crash the editor in the browser. Lower the limit or turn on \"Exceed Browser Limit\"."
		));
	}
	let max_pixels = max_megabytes.map(|megabytes| (megabytes * 1e6 / BYTES_PER_PIXEL) as usize);

	if runtime.take_cancellation(source) {
		trace.cancel();
	}

	let colors = *colors.element();
	let settings = Settings {
		detail: *detail.element(),
		tolerance: *tolerance.element(),
		stages,
		max_pixels,
		gradients: *gradients.element(),
		colors: (colors >= 1.).then_some(colors.round() as usize),
		keep_colors: keep_colors
			.iter_element_values()
			.map(|color| {
				let [r, g, b, _] = color.to_gamma_srgb_channels();
				[r, g, b]
			})
			.collect(),
		vividness: *vividness.element(),
		min_area: *min_area.element(),
		detail_map_range: *detail_map_range.element(),
		planar: planar.element().then(|| {
			let mut planar = ollev::Planar::default();
			planar.smoothness = *smoothness.element();
			planar
		}),
	};
	// The image rendered over its own rectangle at its own resolution, as found the time before, rather than over the view: what feeds it
	// may paint at the view's resolution, like a brush, and would give other pixels each time the view moves. The first time, or once the
	// image moves, it is read in the view to find its grid and read again on it
	let mut read_image = None;
	for _ in 0..2 {
		let known = grid.get();
		let mut image_context = OwnedContextImpl::from(ctx.clone());
		if let Some(footprint) = known {
			image_context = image_context.with_footprint(footprint);
		}
		let read = match image.eval(&image_context.into_context()) {
			Poll::Final(read) | Poll::Partial(read) => read,
			Poll::Fallback(fallback) => fallback.0,
			Poll::Pending => return Poll::Pending,
			Poll::Error(error) => return Poll::Error(error),
		};
		let found = footprint_of(&read);
		grid.set(found);
		read_image = Some(read);
		if found == known || found.is_none() {
			break;
		}
	}
	let image = read_image.unwrap_or_default();

	// The detail map rendered over the image's rectangle at its resolution, the same wherever the view is, so panning doesn't restart the
	// trace
	let mut map_context = OwnedContextImpl::from(ctx);
	if let Some(footprint) = footprint_of(&image) {
		map_context = map_context.with_footprint(footprint);
	}
	let detail_map = match detail_map.eval(&map_context.into_context()) {
		Poll::Final(map) | Poll::Partial(map) => map,
		Poll::Fallback(fallback) => fallback.0,
		Poll::Pending => return Poll::Pending,
		Poll::Error(error) => return Poll::Error(error),
	};

	let state = trace_slice(&image, &settings, Some(&detail_map), trace, SLICE);
	match state {
		Poll::Partial(_) => {
			runtime.report_progress(source, trace.progress());

			// Finishing an empty task bumps the node's generation, which re-evaluates it for the next slice
			runtime.spawn(source, Box::pin(async {}));
		}
		_ => runtime.report_progress(source, None),
	}
	state
}

/// What a trace runs with besides its images: a change starts a new trace.
#[derive(Clone, Debug, PartialEq)]
struct Settings {
	detail: f64,
	tolerance: f64,
	stages: ollev::Stages,
	max_pixels: Option<usize>,
	gradients: bool,
	colors: Option<usize>,
	keep_colors: Vec<[f32; 3]>,
	vividness: f64,
	min_area: f64,
	detail_map_range: f64,
	planar: Option<ollev::Planar>,
}

impl Settings {
	/// The settings of a node left at its defaults, at `detail` and `tolerance`, every stage run.
	#[cfg(test)]
	fn at(detail: f64, tolerance: f64) -> Self {
		Self {
			detail,
			tolerance,
			stages: ollev::Stages::ALL,
			max_pixels: None,
			gradients: true,
			colors: None,
			keep_colors: Vec::new(),
			vividness: 2.,
			min_area: 0.,
			detail_map_range: 4.,
			planar: None,
		}
	}

	fn hash(&self, hasher: &mut impl Hasher) {
		let stages = &self.stages;
		(self.detail.to_bits(), self.tolerance.to_bits(), self.max_pixels).hash(hasher);
		[stages.translucency, stages.strokes, stages.primitives, stages.effects, stages.instancing, stages.path_gradients].hash(hasher);
		(self.gradients, self.colors).hash(hasher);
		self.keep_colors.iter().flatten().for_each(|channel| channel.to_bits().hash(hasher));
		(self.vividness.to_bits(), self.min_area.to_bits(), self.detail_map_range.to_bits()).hash(hasher);
		self.planar.map(|planar| planar.smoothness.to_bits()).hash(hasher);
	}

	/// The trace's options for `image`, a detail map read from `detail_map` where it has pixels.
	fn options(&self, image: &Item<Image>, detail_map: Option<&List<Image>>) -> ollev::TraceOptions {
		let mut options = ollev::TraceOptions::default();
		options.tolerance = self.tolerance;
		options.detail = ollev::Detail::Scaled(self.detail);
		options.max_pixels = self.max_pixels;
		options.host = CAPABILITIES;
		options.stages = self.stages;
		options.gradients = self.gradients;
		options.colors = self.colors;
		options.keep_colors = self.keep_colors.clone();
		options.vividness = self.vividness;
		options.min_area = self.min_area;
		options.planar = self.planar;
		options.detail_map = detail_map.and_then(|map| detail_map_of(map, image, self.detail_map_range));
		options
	}
}

/// The footprint of the image last read (see [`footprint_of`]), so the next evaluation reads it on its own grid. Clearing it reads the
/// image in the view once more to find the grid.
#[derive(Clone, Default)]
pub struct ImageGrid(std::sync::Arc<std::sync::Mutex<Option<Footprint>>>);

impl ImageGrid {
	fn get(&self) -> Option<Footprint> {
		*self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
	}

	fn set(&self, footprint: Option<Footprint>) {
		*self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = footprint;
	}
}

impl core_types::ResetData for ImageGrid {
	fn reset_data(&self) {
		self.set(None);
	}
}

impl std::fmt::Debug for ImageGrid {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.debug_tuple("ImageGrid").field(&self.get()).finish()
	}
}

/// The footprint of `image`'s own pixels: its rectangle in the document, at its resolution. None for an image without pixels.
fn footprint_of(image: &Item<Image>) -> Option<Footprint> {
	let raster = image.element();
	if raster.width == 0 || raster.height == 0 {
		return None;
	}
	let image_transform: DAffine2 = image.attribute_cloned_or_default(ATTR_TRANSFORM);
	let pixels_to_document = image_transform * DAffine2::from_scale(DVec2::new(1. / raster.width as f64, 1. / raster.height as f64));
	pixels_to_document.is_finite().then(|| Footprint {
		transform: pixels_to_document.inverse(),
		resolution: UVec2::new(raster.width, raster.height),
		quality: RenderQuality::Full,
	})
}

/// The detail map the images of `map` paint over `image`: each pixel of the image reads them where it lies in the document, composited
/// bottom to top over mid gray, its gray from the detail divided by `range` at black through the detail as set at mid gray to the detail
/// times `range` at white. None for a map without pixels.
fn detail_map_of(map: &List<Image>, image: &Item<Image>, range: f64) -> Option<ollev::DetailMap> {
	let target = image.element();
	let (width, height) = (target.width as usize, target.height as usize);
	if width == 0 || height == 0 {
		return None;
	}
	// An image's transform maps its unit square into the document
	let image_transform: DAffine2 = image.attribute_cloned_or_default(ATTR_TRANSFORM);
	let image_to_document = image_transform * DAffine2::from_scale(DVec2::new(1. / width as f64, 1. / height as f64));
	let mut gray = vec![0.5f32; width * height];
	let mut painted = false;
	for index in 0..map.len() {
		let Some(raster) = map.element(index) else { continue };
		let (map_width, map_height) = (raster.width as usize, raster.height as usize);
		let map_transform: DAffine2 = map.attribute_cloned_or_default(ATTR_TRANSFORM, index);
		// From an image pixel through the document into the map's pixels
		let image_to_map = DAffine2::from_scale(DVec2::new(map_width as f64, map_height as f64)) * map_transform.inverse() * image_to_document;
		if map_width == 0 || map_height == 0 || !image_to_map.is_finite() {
			continue;
		}
		painted = true;
		for (pixel, gray) in gray.iter_mut().enumerate() {
			let point = image_to_map.transform_point2(DVec2::new((pixel % width) as f64 + 0.5, (pixel / width) as f64 + 0.5));
			let inside = (0. ..map_width as f64).contains(&point.x) && (0. ..map_height as f64).contains(&point.y);
			if let Some(color) = raster.data.get(point.y as usize * map_width + point.x as usize).filter(|_| inside) {
				let [r, g, b, a] = color.to_gamma_srgb_channels();
				*gray += (0.2126 * r + 0.7152 * g + 0.0722 * b - *gray) * a;
			}
		}
	}
	let range = range.max(1.) as f32;
	let values = gray.iter().map(|gray| range.powf(2. * gray - 1.)).collect();
	painted.then(|| ollev::DetailMap::new(width, height, values).ok()).flatten()
}

/// Runs one slice of the trace held in `slot`, starting a new trace if `slot` holds none for these inputs.
fn trace_slice(image: &Item<Image>, settings: &Settings, detail_map: Option<&List<Image>>, slot: &TraceSlot, slice: Duration) -> Poll<List<Graphic>> {
	if image.element().width == 0 || image.element().height == 0 {
		slot.clear();
		return Poll::Final(List::new());
	}

	// A map without pixels is no map: an unconnected input arrives as a new empty raster each evaluation, with a buffer ID of its
	// own, which would otherwise restart the trace every slice
	let detail_map = detail_map.filter(|map| map.iter_element_values().any(|raster| raster.width > 0 && raster.height > 0));

	let mut hasher = DefaultHasher::new();
	image.cache_hash(&mut hasher);
	settings.hash(&mut hasher);
	if let Some(map) = detail_map {
		map.cache_hash(&mut hasher);
	}

	let start = || {
		let raster = image.element();
		let (width, height) = (raster.width as usize, raster.height as usize);
		let image_transform: DAffine2 = image.attribute_cloned_or_default(ATTR_TRANSFORM);
		let pixels_to_document = image_transform * DAffine2::from_scale(DVec2::new(1. / width as f64, 1. / height as f64));

		let source = ollev::Image {
			pixels: ollev::Pixels::RgbaF32 {
				data: bytemuck::cast_slice(&raster.data),
				linear: true,
				premultiplied: false,
			},
			width,
			height,
		};
		let options = settings.options(image, detail_map);

		ollev::Tracing::new(&source, &options).map(|tracing| (tracing, pixels_to_document))
	};

	slot.poll(hasher.finish(), slice, start, convert::model_to_graphic)
}

#[cfg(test)]
mod test {
	use super::*;
	use core_types::runtime::{AsyncRuntime, Spawn, Task};
	use core_types::{Color, ExtractFootprint, Node};
	use raster_types::PixelGrid;
	use std::sync::{Arc, Mutex};
	use std::task::{Context, Waker};

	/// An image of `width` by `height` pixels colored by `color` at each pixel's column and row.
	fn raster(width: u32, height: u32, color: impl Fn(u32, u32) -> Color) -> Item<Image> {
		let data = (0..width * height).map(|index| color(index % width, index / width)).collect();
		Item::new_from_element(Image::new(PixelGrid { width, height, data }))
	}

	/// One slice of `image` traced at default settings by the node holding `slot`.
	fn slice(image: &Item<Image>, slot: &TraceSlot) -> Poll<List<Graphic>> {
		trace_slice(image, &Settings::at(1., 1.), None, slot, SLICE)
	}

	/// The shapes traced from `image` at `detail` and `tolerance` by a node of its own, slice by slice.
	fn trace(image: &Item<Image>, detail: f64, tolerance: f64) -> List<Graphic> {
		let slot = TraceSlot::default();
		loop {
			match trace_slice(image, &Settings::at(detail, tolerance), None, &slot, SLICE) {
				Poll::Partial(_) => {}
				Poll::Final(traced) => return traced,
				state => panic!("the trace ended in {state:?}"),
			}
		}
	}

	const DARK: Color = Color::from_rgbaf32_unchecked(0.05, 0.1, 0.4, 1.);

	/// A dark ring from `inner` to `inner + width` pixels out from the middle of a light square of `size` pixels.
	fn ring(size: u32, inner: f64, width: f64) -> Item<Image> {
		let center = size as f64 / 2.;
		raster(size, size, |x, y| {
			let distance = DVec2::new(x as f64 + 0.5, y as f64 + 0.5).distance(DVec2::splat(center));
			if (inner..inner + width).contains(&distance) { DARK } else { Color::WHITE }
		})
	}

	/// A dark ring on a light background, whose hole only an even-odd fill or a correctly wound nonzero fill leaves empty.
	#[test]
	fn traces_a_ring_into_shapes() {
		let traced = trace(&ring(64, 12.8, 12.8), 1., 1.);
		assert!(!traced.is_empty(), "the ring traced into no shapes");
	}

	/// Rasters with too few pixels, too little contrast or too little room for a shape, which used to trip glam's zero-length
	/// vector asserts in debug builds.
	#[test]
	fn traces_degenerate_rasters() {
		let gray = |value: f32| Color::from_rgbaf32_unchecked(value, value, value, 1.);
		let rasters = [
			("1x1", raster(1, 1, |_, _| DARK)),
			("1x7", raster(1, 7, |_, y| if y % 2 == 0 { DARK } else { Color::WHITE })),
			("7x1", raster(7, 1, |x, _| gray(x as f32 / 6.))),
			("ring 1 px", ring(24, 6., 1.)),
			("ring 2 px", ring(24, 6., 2.)),
			("ring 3 px", ring(24, 6., 3.)),
			("flat", raster(16, 16, |_, _| DARK)),
			("clear", raster(16, 16, |_, _| Color::TRANSPARENT)),
			("half alpha", raster(16, 16, |x, _| if x < 8 { DARK.with_alpha(0.5) } else { Color::TRANSPARENT })),
			("checker", raster(16, 16, |x, y| if (x + y) % 2 == 0 { DARK } else { Color::WHITE })),
			("ramp", raster(24, 8, |x, _| gray(x as f32 / 23.))),
			("diagonals", raster(16, 16, |x, y| if (x + y) % 5 == 0 || x == y { DARK } else { Color::WHITE })),
			("sparse dots", raster(24, 24, |x, y| if x % 7 == 3 && y % 7 == 3 { DARK } else { Color::WHITE })),
		];
		for (name, image) in rasters {
			for (detail, tolerance) in [(0.25, 4.), (1., 1.), (4., 0.)] {
				let traced = trace(&image, detail, tolerance);
				assert!(name != "flat" || !traced.is_empty(), "the flat raster traced into no shapes at detail {detail}, tolerance {tolerance}");
			}
		}
	}

	/// The detail map is rendered over the image's own rectangle at the image's resolution, wherever the view is.
	#[test]
	fn the_detail_map_footprint_is_the_image_pixels() {
		let mut image = raster(10, 20, |_, _| DARK);
		image.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(5., 7.)) * DAffine2::from_scale(DVec2::new(100., 50.)));
		let footprint = footprint_of(&image).expect("an image with pixels");
		assert_eq!(footprint.resolution, UVec2::new(10, 20));
		assert!(footprint.transform.transform_point2(DVec2::new(5., 7.)).abs_diff_eq(DVec2::ZERO, 1e-9));
		assert!(footprint.transform.transform_point2(DVec2::new(105., 57.)).abs_diff_eq(DVec2::new(10., 20.), 1e-9));
		assert!(footprint_of(&Item::default()).is_none());
	}

	/// A white map laid over the right half of an image in the document asks for four times the detail there, and the left half, off the
	/// map, for the detail as set, whatever the map's own resolution.
	#[test]
	fn a_detail_map_is_read_where_it_lies_in_the_document() {
		let mut image = raster(10, 10, |_, _| DARK);
		image.set_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(100.)));
		let mut white = raster(2, 2, |_, _| Color::WHITE);
		white.set_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::new(50., 0.)) * DAffine2::from_scale(DVec2::new(50., 100.)));
		let map = List::from(white);
		let detail = detail_map_of(&map, &image, 4.).expect("a map with pixels");
		let options = Settings::at(1., 1.).options(&image, Some(&map));
		assert_eq!(options.detail_map.as_ref(), Some(&detail));
		let expected = ollev::DetailMap::new(10, 10, (0..100).map(|i| if i % 10 < 5 { 1. } else { 4. }).collect()).unwrap();
		assert_eq!(detail, expected);
		// a map without pixels is no map
		assert!(detail_map_of(&List::new(), &image, 4.).is_none());
		assert!(detail_map_of(&List::from(Item::<Image>::default()), &image, 4.).is_none());
	}

	/// Shapes partly over one another: rings, a disc and a ramp, enough to keep a trace busy for many short slices.
	fn busy(size: u32) -> Item<Image> {
		let center = DVec2::splat(size as f64 / 2.);
		raster(size, size, |x, y| {
			let point = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
			if (point - center * 0.6).length() < size as f64 / 8. {
				Color::from_rgbaf32_unchecked(0.8, 0.3, 0.1, 1.)
			} else if (point - center).length() % 24. < 6. {
				DARK
			} else {
				Color::from_rgbaf32_unchecked(0.9, 0.9, x as f32 / size as f32, 1.)
			}
		})
	}

	/// The shapes traced so far arrive as a partial result before the final one.
	#[test]
	fn shows_partial_scenes_before_the_final_result() {
		let (image, slot) = (busy(96), TraceSlot::default());
		let (mut slices, mut partials) = (0, 0);
		let traced = loop {
			slices += 1;
			match slice(&image, &slot) {
				Poll::Partial(shown) => partials += usize::from(!shown.is_empty()),
				Poll::Final(traced) => break traced,
				state => panic!("the trace ended in {state:?}"),
			}
		};
		assert!(slices > 2 && partials > 0, "{slices} slices, {partials} of them showing shapes");
		assert!(!traced.is_empty());
	}

	/// Interleaved slices of two nodes each finish their own trace.
	#[test]
	fn interleaved_nodes_do_not_cancel_each_other() {
		let image = ring(64, 12.8, 12.8);
		let slots = [TraceSlot::default(), TraceSlot::default()];
		let mut traced = [None, None];
		while traced.iter().any(Option::is_none) {
			for (slot, traced) in slots.iter().zip(&mut traced).filter(|(_, traced)| traced.is_none()) {
				if let Poll::Final(shapes) = slice(&image, slot) {
					*traced = Some(shapes);
				}
			}
		}
		assert_eq!(traced[0], traced[1], "two traces of one image differ");
		assert_eq!(traced[0], Some(trace(&image, 1., 1.)));
	}

	/// New inputs mid-trace drop the running trace and trace them instead, and dropping the node drops its trace.
	#[test]
	fn new_inputs_and_a_dropped_node_cancel_the_trace() {
		let slot = TraceSlot::default();
		assert!(matches!(slice(&busy(96), &slot), Poll::Partial(_)));
		assert!(slot.tracing());

		let image = ring(64, 12.8, 12.8);
		let traced = loop {
			if let Poll::Final(traced) = slice(&image, &slot) {
				break traced;
			}
		};
		assert_eq!(traced, trace(&image, 1., 1.));
		assert!(!slot.tracing(), "the trace of the former image is still running");

		assert!(matches!(slice(&busy(96), &slot), Poll::Partial(_)), "the former image's trace was resumed rather than started anew");
		let released = slot.released();
		let clone = slot.clone();
		drop(slot);
		assert!(!released(), "a clone of the node dropped the trace");
		drop(clone);
		assert!(released(), "the dropped node's trace is still held");
	}

	#[test]
	fn an_empty_image_drops_the_trace() {
		let slot = TraceSlot::default();
		assert!(matches!(slice(&busy(96), &slot), Poll::Partial(_)));
		assert!(matches!(slice(&raster(0, 0, |_, _| DARK), &slot), Poll::Final(_)));
		assert!(!slot.tracing(), "the former image's trace is still held");
	}

	/// A first slice long enough to reach ollev's first showable checkpoint already shows a first look at the image.
	#[test]
	fn the_first_evaluation_shows_shapes() {
		let slot = TraceSlot::default();
		match trace_slice(&busy(256), &Settings::at(1., 1.), None, &slot, Duration::from_millis(200)) {
			Poll::Partial(shown) => assert!(!shown.is_empty(), "the first partial result shows no shapes"),
			state => panic!("the first slice ended in {state:?}"),
		}
	}

	#[derive(Default)]
	struct CollectSpawner(Mutex<Vec<Task>>);

	impl Spawn for CollectSpawner {
		fn spawn(&self, task: Task) {
			self.0.lock().unwrap().push(task);
		}
	}

	impl CollectSpawner {
		/// Polls each spawned task once, telling how many finished.
		fn drain(&self) -> usize {
			let tasks = std::mem::take(&mut *self.0.lock().unwrap());
			tasks
				.into_iter()
				.map(|mut task| task.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready())
				.filter(|&ready| ready)
				.count()
		}
	}

	/// A runtime whose tasks are collected, with `SOURCE` live.
	fn collecting_runtime() -> (Arc<CollectSpawner>, AsyncRuntime) {
		let spawner = Arc::new(CollectSpawner::default());
		let runtime = AsyncRuntime::new(spawner.clone());
		runtime.update_sources(&[SOURCE]);
		(spawner, runtime)
	}

	const SOURCE: SourceId = SourceId(7);

	/// One evaluation of the node holding `slot` on `image`, with every stage on.
	fn evaluate(slot: &TraceSlot, image: &Item<Image>, runtime: &AsyncRuntime) -> Poll<List<Graphic>> {
		evaluate_in(None, slot, &ImageGrid::default(), &core_types::value::ClonedNode::new(image.clone()), runtime)
	}

	/// One evaluation of the node holding `slot` and `grid` in `ctx`, on the image `image` gives, with every stage on.
	fn evaluate_in(
		ctx: core_types::Context<'static>,
		slot: &TraceSlot,
		grid: &ImageGrid,
		image: &impl Node<core_types::Context<'static>, Output = Item<Image>>,
		runtime: &AsyncRuntime,
	) -> Poll<List<Graphic>> {
		let one = || Item::new_from_element(1.);
		let on = || Item::new_from_element(true);
		vectorize(
			ctx,
			slot,
			grid,
			image,
			one(),
			one(),
			on(),
			on(),
			on(),
			on(),
			on(),
			on(),
			Item::new_from_element(BROWSER_MAX_MEGABYTES),
			Item::new_from_element(false),
			on(),
			Item::new_from_element(0.),
			List::new(),
			Item::new_from_element(2.),
			Item::new_from_element(false),
			Item::new_from_element(0.),
			Item::new_from_element(0.),
			&core_types::value::ClonedNode::new(List::new()),
			Item::new_from_element(4.),
			Item::new_from_element(runtime.handle()),
			Item::new_from_element(SOURCE),
		)
	}

	/// An image read in the context it is evaluated in, recording each footprint it's read with.
	struct RecordedImage {
		image: Item<Image>,
		footprints: Mutex<Vec<Option<Footprint>>>,
	}

	impl Node<core_types::Context<'static>> for RecordedImage {
		type Output = Item<Image>;

		fn eval(&self, ctx: &core_types::Context<'static>) -> Poll<Self::Output> {
			let footprint = ctx.as_ref().and_then(|ctx| ctx.try_footprint().copied());
			self.footprints.lock().unwrap().push(footprint);
			Poll::Final(self.image.clone())
		}
	}

	/// The image is read on its own grid, not the view's: once in the view the first time to find that grid, then on it, so a view that
	/// moves reads it the same way.
	#[test]
	fn the_image_is_read_on_its_own_grid_wherever_the_view_is() {
		let (_spawner, runtime) = collecting_runtime();
		let image = RecordedImage {
			image: busy(16).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale_angle_translation(DVec2::splat(32.), 0., DVec2::new(5., 7.))),
			footprints: Mutex::default(),
		};
		let own = footprint_of(&image.image);
		let (slot, grid) = (TraceSlot::default(), ImageGrid::default());
		let view = |x: f64| {
			let footprint = Footprint {
				transform: DAffine2::from_translation(DVec2::new(x, 0.)),
				resolution: UVec2::new(800, 600),
				quality: RenderQuality::Full,
			};
			Some(Arc::new(OwnedContextImpl::empty().with_footprint(footprint)))
		};

		let _ = evaluate_in(view(0.), &slot, &grid, &image, &runtime);
		assert_eq!(image.footprints.lock().unwrap().as_slice(), [view(0.).unwrap().try_footprint().copied(), own]);

		image.footprints.lock().unwrap().clear();
		let _ = evaluate_in(view(40.), &slot, &grid, &image, &runtime);
		assert_eq!(image.footprints.lock().unwrap().as_slice(), [own], "a moved view reads the image on its grid alone");
	}

	/// Each partial result spawns a task whose end bumps the node's generation, so the editor evaluates the node again.
	#[test]
	fn a_partial_result_asks_for_the_next_slice() {
		let (spawner, runtime) = collecting_runtime();
		let (image, slot) = (busy(96), TraceSlot::default());
		let mut generation = 0;
		loop {
			let state = evaluate(&slot, &image, &runtime);
			let partial = matches!(state, Poll::Partial(_));
			assert_eq!(spawner.drain(), usize::from(partial));
			generation += u64::from(partial);
			assert_eq!(&*runtime.snapshot(), &[(SOURCE, generation)]);
			if !partial {
				assert!(matches!(state, Poll::Final(_)));
				break;
			}
		}
		assert!(generation > 0, "the trace took a single slice");
	}

	/// New inputs leave the former trace's request for its next slice, which bumps the generation along with the new trace's own.
	#[test]
	fn new_inputs_ask_for_their_own_slice() {
		let (spawner, runtime) = collecting_runtime();
		let slot = TraceSlot::default();
		assert!(matches!(evaluate(&slot, &busy(96), &runtime), Poll::Partial(_)));
		assert!(matches!(evaluate(&slot, &busy(128), &runtime), Poll::Partial(_)));

		assert_eq!(spawner.drain(), 2);
		assert_eq!(&*runtime.snapshot(), &[(SOURCE, 2)]);
	}

	/// A running trace reports progress that never goes down until it is done.
	#[test]
	fn a_trace_reports_progress_until_it_is_done() {
		let (spawner, runtime) = collecting_runtime();
		let (image, slot) = (busy(96), TraceSlot::default());

		let mut previous = 0.;
		while matches!(evaluate(&slot, &image, &runtime), Poll::Partial(_)) {
			let progress = runtime.progress();
			let [(source, fraction)] = progress.as_slice() else { panic!("the trace reported {progress:?}") };
			assert_eq!(*source, SOURCE);
			assert!((previous..=1.).contains(fraction), "progress went from {previous} to {fraction}");

			previous = *fraction;
			spawner.drain();
		}
		assert!(previous > 0., "the trace never reported any progress");
		assert!(runtime.progress().is_empty(), "a finished trace still reports progress");
	}

	/// A canceled trace keeps its shapes so far, with an error, until its inputs change.
	#[test]
	fn a_canceled_trace_keeps_its_shapes_until_the_inputs_change() {
		let (_spawner, runtime) = collecting_runtime();
		let slot = TraceSlot::default();
		let image = busy(96);
		let shown = loop {
			match evaluate(&slot, &image, &runtime) {
				Poll::Partial(shown) if !shown.is_empty() => break shown,
				Poll::Partial(_) => {}
				state => panic!("the trace ended in {state:?} before showing shapes"),
			}
		};

		assert!(runtime.cancel(SOURCE));
		let Poll::Fallback(boxed) = evaluate(&slot, &image, &runtime) else {
			panic!("the canceled trace went on")
		};
		assert!(boxed.0.len() >= shown.len(), "the canceled trace dropped its shapes");
		assert!(boxed.1.error().is::<core_types::WorkStopped>(), "the canceled trace counts as a failure");
		assert!(runtime.progress().is_empty());
		assert!(!runtime.cancel(SOURCE), "a canceled trace can be canceled again");

		assert!(matches!(evaluate(&slot, &image, &runtime), Poll::Fallback(_)), "the canceled trace was started again");
		assert!(matches!(evaluate(&slot, &busy(128), &runtime), Poll::Partial(_)), "new inputs were not traced");
	}
}
