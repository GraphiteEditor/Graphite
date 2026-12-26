use crate::components::editor::{TooltipExt, keep_state, take_state};
use crate::components::layout::flex::FlexItem;
use crate::components::widgets::widget_layout::SpanStyle;
use crate::stores::tooltip::TooltipContent;
use crate::theme;
use crate::utility_functions::colors::paint_transparent_checkered;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use egui::class::Classes;
use egui::emath::GuiRounding;
use egui::epaint::RectShape;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, ColorImage, CornerRadius, Id, Rect, Response, Role, Sense, Shape, TextureHandle, TextureOptions, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::ImageLabel as Props;
use image::{ColorType, DynamicImage, ImageBuffer, ImageDecoder, ImageReader, ImageResult, Rgba, imageops};
use std::borrow::Cow;
use std::io::Cursor;

const CORNER_RADIUS: u8 = 2;
const DATA_URL_HEADER_LENGTH: usize = 4096;
const MIN_HEIGHT: f32 = SpanStyle::DEFAULT.widget_height;

#[derive(Clone, Debug)]
pub(crate) struct ImageLabelStyle {
	pub corner_radius: u8,
}

impl WidgetStyle for ImageLabelStyle {}

pub(crate) fn style(_args: &StyleArgs<'_>) -> ImageLabelStyle {
	ImageLabelStyle { corner_radius: CORNER_RADIUS }
}

fn label_style(ui: &Ui) -> ImageLabelStyle {
	theme::style(ui, &Classes::default(), WidgetState::Noninteractive)
}

fn data_url_base64(url: &str) -> Option<&str> {
	let rest = url.strip_prefix("data:")?;
	let (_, data) = rest.split_once(";base64,")?;
	Some(data)
}

fn url_bytes(url: &str) -> Option<Vec<u8>> {
	STANDARD.decode(data_url_base64(url)?).ok()
}

pub(crate) fn dimensions(bytes: &[u8]) -> Option<(f32, f32)> {
	let (width, height) = ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
	Some((width as f32, height as f32))
}

fn url_dimensions(url: &str) -> Option<(f32, f32)> {
	let data = data_url_base64(url)?;
	if let Some(header) = data.get(..DATA_URL_HEADER_LENGTH)
		&& let Some(size) = STANDARD.decode(header).ok().as_deref().and_then(dimensions)
	{
		return Some(size);
	}
	STANDARD.decode(data).ok().as_deref().and_then(dimensions)
}

fn css_pixels(value: &Option<String>) -> Option<f32> {
	value.as_ref()?.trim().trim_end_matches("px").parse().ok()
}

pub(crate) fn displayed_size(natural: Option<(f32, f32)>, width: &Option<String>, height: &Option<String>) -> Vec2 {
	let (natural_width, natural_height) = natural.unwrap_or((0., 0.));
	let aspect = if natural_height > 0. { natural_width / natural_height } else { 1. };
	match (css_pixels(width), css_pixels(height)) {
		(Some(width), Some(height)) => vec2(width, height),
		(Some(width), None) => vec2(width, if aspect > 0. { width / aspect } else { 0. }),
		(None, Some(height)) => vec2(height * aspect, height),
		(None, None) => vec2(natural_width, natural_height),
	}
}

fn scaled_down(image: &ColorImage, [width, height]: [usize; 2]) -> ColorImage {
	let source = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(image.width() as u32, image.height() as u32, bytemuck::cast_slice(&image.pixels));
	let Some(source) = source else { return ColorImage::filled([width, height], Color32::TRANSPARENT) };

	ColorImage::from_rgba_premultiplied([width, height], &imageops::thumbnail(&source, width as u32, height as u32))
}

/// Decodes an image and scales it down to the size.
fn decode(bytes: &[u8], scaled_size: [usize; 2]) -> ImageResult<ColorImage> {
	let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;

	// The images shown are Graphite's own, which may be larger than the default limit allows
	reader.no_limits();

	let decoder = reader.into_decoder()?;
	let (width, height) = decoder.dimensions();
	let size = [width as usize, height as usize];

	let pixels = if decoder.color_type() == ColorType::Rgba8 {
		// Decoded and premultiplied in place to hold only one copy of a large image
		let count = size[0].saturating_mul(size[1]);
		let mut pixels = Vec::new();
		pixels.try_reserve_exact(count)?;
		pixels.resize(count, Color32::TRANSPARENT);

		decoder.read_image(bytemuck::cast_slice_mut(&mut pixels))?;
		for pixel in &mut pixels {
			let [r, g, b, a] = pixel.to_array();
			*pixel = Color32::from_rgba_unmultiplied(r, g, b, a);
		}
		pixels
	} else {
		let image = DynamicImage::from_decoder(decoder)?.into_rgba8();
		image.pixels().map(|&Rgba([r, g, b, a])| Color32::from_rgba_unmultiplied(r, g, b, a)).collect()
	};
	let image = ColorImage::new(size, pixels);

	Ok(if scaled_size == size { image } else { scaled_down(&image, scaled_size) })
}

/// The size of the texture to paint an image with. Each side is the image's own halved to the nearest to the pixels shown, since the
/// renderer skips pixels when it shrinks a texture to under half its size.
fn texture_size(natural_size: Vec2, shown_pixels: Vec2, largest_side: usize) -> [usize; 2] {
	let side = |natural: f32, shown: f32| {
		let halvings = (natural / shown).log2().round().max(0.);
		((natural * 0.5_f32.powf(halvings)).round() as usize).clamp(1, largest_side.max(1))
	};
	[side(natural_size.x, shown_pixels.x), side(natural_size.y, shown_pixels.y)]
}

/// The texture to paint an image with in the rect, kept while it's drawn at about that size. The content ID tells images apart.
pub(crate) fn texture(ui: &Ui, content_id: Id, name: &str, natural_size: Option<(f32, f32)>, rect: Rect, bytes: impl FnOnce() -> Option<Cow<'static, [u8]>>) -> Option<TextureHandle> {
	let ctx = ui.ctx();
	let pixels_per_point = ctx.pixels_per_point();
	let shown_pixels = rect.round_to_pixels(pixels_per_point).size() * pixels_per_point;
	let size = texture_size(natural_size?.into(), shown_pixels, ctx.input(|input| input.max_texture_side));

	let id = content_id.with(("image", size));
	let texture: Option<TextureHandle> = take_state(ui, id).unwrap_or_else(|| {
		let image = decode(&bytes()?, size).inspect_err(|error| tracing::warn!("Failed to decode an image: {error}")).ok()?;
		let label: String = name.chars().take(64).collect();
		Some(ctx.load_texture(label, image, TextureOptions::LINEAR))
	});
	keep_state(ui, id, texture.clone());
	texture
}

pub(crate) fn paint(ui: &Ui, texture: &TextureHandle, rect: Rect, corner_radius: impl Into<CornerRadius>) {
	let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
	let shape = RectShape::filled(rect, corner_radius, Color32::WHITE).with_texture(texture.id(), uv);
	ui.painter().add(Shape::Rect(shape));
}

fn size(label: &Props) -> Vec2 {
	let size = displayed_size(url_dimensions(&label.url), &label.width, &label.height);

	// An image shorter than a row's widgets grows to their height, in proportion if there's room
	let sized = css_pixels(&label.width).is_some() || css_pixels(&label.height).is_some();
	if !sized && size.y > 0. && size.y < MIN_HEIGHT {
		vec2(size.x * MIN_HEIGHT / size.y, MIN_HEIGHT)
	} else {
		size
	}
}

pub(crate) fn flex(_ui: &Ui, label: &Props) -> FlexItem {
	FlexItem::hug(size(label).x)
}

pub(crate) fn height(_ui: &Ui, label: &Props, width: f32) -> f32 {
	let size = size(label);
	let height = if css_pixels(&label.height).is_some() { size.y } else { height_at_width(size, width) };
	height.max(MIN_HEIGHT)
}

/// The height that keeps an image's proportions once its width is shrunk to fit.
fn height_at_width(size: Vec2, width: f32) -> f32 {
	if width < size.x { size.y * width / size.x } else { size.y }
}

pub(crate) struct ImageLabel<'a> {
	id: Id,
	props: &'a Props,
	layout_generation: u64,
}

impl<'a> ImageLabel<'a> {
	pub(crate) fn new(id: Id, props: &'a Props, layout_generation: u64) -> Self {
		Self { id, props, layout_generation }
	}
}

/// What identifies the image a URL holds. Hashing a large image's URL is slow, so it's kept until the layout changes.
fn content_id(ui: &Ui, id: Id, url: &str, layout_generation: u64) -> Id {
	let id = id.with("content_id");
	let kept: Option<(u64, Id)> = take_state(ui, id);
	let content_id = match kept {
		Some((generation, content_id)) if generation == layout_generation => content_id,
		_ => Id::unique(url),
	};
	keep_state(ui, id, (layout_generation, content_id));
	content_id
}

impl Widget for ImageLabel<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props: label, layout_generation } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let style = label_style(ui);
		paint_transparent_checkered(ui.painter(), rect, style.corner_radius);
		let url = label.url.as_str();
		let content_id = content_id(ui, id, url, layout_generation);
		if let Some(texture) = texture(ui, content_id, url, url_dimensions(url), rect, || url_bytes(url).map(Cow::Owned)) {
			paint(ui, &texture, rect, style.corner_radius);
		}

		let response = ui.interact(rect, id, Sense::hover());
		response.widget_info(|| WidgetInfo::labeled(Role::Image, true, &label.tooltip_label));
		response.on_hover_tooltip(|| TooltipContent::new(&label.tooltip_label, &label.tooltip_description, &label.tooltip_shortcut))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::components::layout::place;
	use egui::TextureId;
	use egui_kittest::Harness;
	use image::{GrayImage, ImageFormat, Luma, RgbaImage};

	fn png(image: impl Into<DynamicImage>) -> Vec<u8> {
		let mut bytes = Cursor::new(Vec::new());
		image.into().write_to(&mut bytes, ImageFormat::Png).unwrap();
		bytes.into_inner()
	}

	#[test]
	fn an_image_is_decoded_premultiplied_whether_or_not_it_has_color_and_alpha() {
		let translucent = png(RgbaImage::from_pixel(3, 2, Rgba([255, 0, 0, 128])));
		let image = decode(&translucent, [3, 2]).unwrap();
		assert_eq!(image.size, [3, 2]);
		assert!(image.pixels.iter().all(|&pixel| pixel == Color32::from_rgba_unmultiplied(255, 0, 0, 128)));

		let gray = png(GrayImage::from_pixel(3, 2, Luma([90])));
		assert_eq!(decode(&gray, [3, 2]).unwrap().pixels, [Color32::from_gray(90); 6]);
	}

	#[test]
	fn a_texture_is_halved_to_the_nearest_size_shown() {
		let size_for = |shown_width: f32| texture_size(vec2(2048., 1024.), vec2(shown_width, shown_width / 2.), 16_384);
		assert_eq!(size_for(4000.), [2048, 1024]);
		assert_eq!(size_for(2048.), [2048, 1024]);
		assert_eq!(size_for(370.), [512, 256]);
		assert_eq!(size_for(257.), [256, 128]);
		assert_eq!(size_for(0.), [1, 1]);

		assert_eq!(texture_size(vec2(20_000., 500.), vec2(18_000., 450.), 16_384), [16_384, 500], "past the largest side");
		assert_eq!(texture_size(vec2(20_000., 1.), vec2(300., 24.), 16_384), [313, 1], "stretched");
	}

	#[test]
	fn an_image_replaced_by_a_layout_update_is_told_apart() {
		let ctx = egui::Context::default();
		let content_id_of = |url: &str, layout_generation: u64| {
			let mut identified = Id::NULL;
			ctx.run_ui(egui::RawInput::default(), |ui| identified = content_id(ui, Id::unique("image_label"), url, layout_generation))
				.textures_delta
				.clear();
			identified
		};
		let first = content_id_of("data:first", 1);
		assert_eq!(content_id_of("data:first", 2), first);
		assert_ne!(content_id_of("data:other", 3), first);
	}

	fn drawn_at<'a>(pixels_per_point: f32) -> Harness<'a> {
		let image = png(RgbaImage::from_pixel(200, 100, Rgba([255, 0, 0, 255])));
		let label = Props::new(format!("data:image/png;base64,{}", STANDARD.encode(image)));

		let mut harness = Harness::builder()
			.with_size(vec2(200., 100.))
			.with_pixels_per_point(pixels_per_point)
			.with_accessibility_check(false)
			.with_context_setup(|ctx| {
				ctx.set_fonts(theme::font_definitions());
				theme::register(ctx);
			})
			.build_ui(move |ui| {
				let rect = Rect::from_min_size(pos2(10., 10.), vec2(100., 50.));
				place(ui, rect, |ui| ui.add(ImageLabel::new(Id::unique("image_label"), &label, 0)));
			});
		harness.run();
		harness
	}

	fn painted_texture_sizes(harness: &Harness) -> Vec<[usize; 2]> {
		let textures = harness.ctx.tex_manager();
		let textures = textures.read();
		let painted = harness.output().shapes.iter().filter_map(|clipped| match &clipped.shape {
			Shape::Rect(rect) => textures.meta(rect.fill_texture_id()),
			_ => None,
		});
		painted.filter(|texture| texture.name.starts_with("data:")).map(|texture| texture.size).collect()
	}

	#[test]
	fn an_image_is_painted_with_a_texture_of_the_physical_pixels_it_covers() {
		assert_eq!(painted_texture_sizes(&drawn_at(1.)), [[100, 50]]);
		assert_eq!(painted_texture_sizes(&drawn_at(2.)), [[200, 100]]);
	}

	#[test]
	fn only_the_size_shown_is_uploaded() {
		let label = Props::new(format!("data:image/png;base64,{}", STANDARD.encode(png(RgbaImage::new(200, 100)))));
		let ctx = egui::Context::default();
		ctx.set_fonts(theme::font_definitions());
		theme::register(&ctx);

		let mut uploaded = Vec::new();
		for _ in 0..3 {
			let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
				let rect = Rect::from_min_size(pos2(10., 10.), vec2(100., 50.));
				place(ui, rect, |ui| ui.add(ImageLabel::new(Id::unique("image_label"), &label, 0)));
			});
			let textures = output.textures_delta.set.iter().filter(|(id, _)| **id != TextureId::default());
			uploaded.extend(textures.flat_map(|(_, deltas)| deltas.iter().map(|delta| delta.image.size())));
			output.textures_delta.clear();
		}
		assert_eq!(uploaded, [[100, 50]]);
	}

	#[test]
	fn an_image_shrunk_to_fit_its_row_keeps_its_proportions() {
		assert_eq!(height_at_width(vec2(800., 400.), 300.), 150.);
		assert_eq!(height_at_width(vec2(800., 400.), 800.), 400.);
		assert_eq!(height_at_width(vec2(800., 400.), 1000.), 400.);
		assert_eq!(height_at_width(Vec2::ZERO, 300.), 0.);
	}

	#[test]
	fn a_short_image_grows_to_the_height_of_a_rows_widgets_as_chromium_lays_it_out() {
		// The size shown in a row 300 pixels wide
		let shown = |width: u32, height: u32| {
			let label = Props::new(format!("data:image/png;base64,{}", STANDARD.encode(png(RgbaImage::new(width, height)))));
			let ctx = egui::Context::default();
			let mut shown = Vec2::ZERO;
			ctx.run_ui(egui::RawInput::default(), |ui| {
				let shown_width = size(&label).x.min(300.);
				shown = vec2(shown_width, super::height(ui, &label, shown_width));
			})
			.textures_delta
			.clear();
			shown
		};
		assert_eq!(shown(10, 10), vec2(24., 24.));
		assert_eq!(shown(16, 8), vec2(48., 24.));
		assert_eq!(shown(20_000, 1), vec2(300., 24.));
		assert_eq!(shown(800, 400), vec2(300., 150.));
		assert_eq!(shown(10, 100), vec2(10., 100.));
	}

	#[test]
	fn an_image_too_large_for_memory_is_an_error() {
		let mut header = b"IHDR".to_vec();
		header.extend([1_000_000_u32, 2_000_000_000].iter().flat_map(|side| side.to_be_bytes()));
		header.extend([8, 6, 0, 0, 0]);

		let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
		for chunk in [header, b"IDAT".to_vec()] {
			let mut checksum = flate2::Crc::new();
			checksum.update(&chunk);
			bytes.extend((chunk.len() as u32 - 4).to_be_bytes());
			bytes.extend(chunk);
			bytes.extend(checksum.sum().to_be_bytes());
		}
		assert!(matches!(decode(&bytes, [1, 1]), Err(image::ImageError::Limits(_))));
	}

	#[test]
	fn a_decoded_image_is_scaled_down_to_the_size() {
		let halves = RgbaImage::from_fn(40, 20, |x, _| if x < 20 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) });
		let image = decode(&png(halves), [10, 5]).unwrap();
		assert_eq!(image.size, [10, 5]);
		assert_eq!((image.pixels[0], image.pixels[9]), (Color32::RED, Color32::BLUE));
	}
}
