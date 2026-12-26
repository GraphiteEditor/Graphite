use crate::components::editor::TooltipExt;
use crate::components::layout::flex::FlexItem;
use crate::stores::tooltip::TooltipContent;
use crate::theme;
use crate::utility_functions::colors::paint_transparent_checkered;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use egui::class::Classes;
use egui::epaint::RectShape;
use egui::widget_style::{StyleArgs, WidgetState, WidgetStyle};
use egui::{Color32, ColorImage, CornerRadius, Id, Rect, Response, Role, Sense, Shape, TextureHandle, TextureOptions, Ui, Vec2, Widget, WidgetInfo, pos2, vec2};
use graphite_editor::messages::layout::utility_types::widgets::label_widgets::ImageLabel as Props;
use image::{ColorType, DynamicImage, ImageBuffer, ImageDecoder, ImageReader, ImageResult, Rgba, imageops};
use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Cursor;

const CORNER_RADIUS: u8 = 2;
const UNUSED_TEXTURE_PASSES: u64 = 600;
const DATA_URL_HEADER_LENGTH: usize = 4096;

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

#[derive(Clone, Default)]
struct ImageCache {
	textures: HashMap<Id, (Option<TextureHandle>, u64)>,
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

/// The size scaled down, keeping its proportions, until its longer side fits within the largest side.
fn size_within([width, height]: [usize; 2], largest_side: usize) -> [usize; 2] {
	let longer_side = width.max(height);
	if longer_side <= largest_side {
		return [width, height];
	}

	[width, height].map(|side| (side * largest_side / longer_side).max(1))
}

fn scaled_down(image: &ColorImage, [width, height]: [usize; 2]) -> ColorImage {
	let source = ImageBuffer::<Rgba<u8>, &[u8]>::from_raw(image.width() as u32, image.height() as u32, bytemuck::cast_slice(&image.pixels));
	let Some(source) = source else { return ColorImage::filled([width, height], Color32::TRANSPARENT) };

	ColorImage::from_rgba_premultiplied([width, height], &imageops::thumbnail(&source, width as u32, height as u32))
}

/// Decodes an image and scales it down to within the largest side.
fn decode(bytes: &[u8], largest_side: usize) -> ImageResult<ColorImage> {
	let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;

	// The images shown are Graphite's own, which may be larger than the default limit allows
	reader.no_limits();

	let decoder = reader.into_decoder()?;
	let (width, height) = decoder.dimensions();
	let size = [width as usize, height as usize];

	let pixels = if decoder.color_type() == ColorType::Rgba8 {
		// Decoded and premultiplied in place to hold only one copy of a large image
		let mut pixels = vec![Color32::TRANSPARENT; size[0] * size[1]];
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

	let shown_size = size_within(size, largest_side);
	Ok(if shown_size == size { image } else { scaled_down(&image, shown_size) })
}

pub(crate) fn texture(ui: &Ui, name: &str, bytes: impl FnOnce() -> Option<Cow<'static, [u8]>>) -> Option<TextureHandle> {
	let ctx = ui.ctx();
	let cache_id = Id::unique("image_cache");
	let key = Id::unique(("image", name));
	let pass = ctx.cumulative_pass_nr();

	let cached = ctx.data_mut(|data| {
		let cache = data.get_temp_mut_or_default::<ImageCache>(cache_id);
		cache.textures.get_mut(&key).map(|(texture, used)| {
			*used = pass;
			texture.clone()
		})
	});
	if let Some(texture) = cached {
		return texture;
	}

	let label: String = name.chars().take(64).collect();
	let largest_side = ctx.input(|input| input.max_texture_side);
	let texture = bytes().and_then(|bytes| match decode(&bytes, largest_side) {
		Ok(image) => Some(ctx.load_texture(label, image, TextureOptions::LINEAR)),
		Err(error) => {
			tracing::warn!("Failed to decode an image: {error}");
			None
		}
	});
	ctx.data_mut(|data| {
		let cache = data.get_temp_mut_or_default::<ImageCache>(cache_id);
		cache.textures.retain(|_, (_, used)| pass.saturating_sub(*used) < UNUSED_TEXTURE_PASSES);
		cache.textures.insert(key, (texture.clone(), pass));
	});
	texture
}

pub(crate) fn paint(ui: &Ui, texture: &TextureHandle, rect: Rect, corner_radius: impl Into<CornerRadius>) {
	let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
	let shape = RectShape::filled(rect, corner_radius, Color32::WHITE).with_texture(texture.id(), uv);
	ui.painter().add(Shape::Rect(shape));
}

fn size(label: &Props) -> Vec2 {
	displayed_size(url_dimensions(&label.url), &label.width, &label.height)
}

pub(crate) fn flex(_ui: &Ui, label: &Props) -> FlexItem {
	FlexItem::hug(size(label).x)
}

pub(crate) fn height(_ui: &Ui, label: &Props, width: f32) -> f32 {
	let size = size(label);
	if css_pixels(&label.height).is_some() { size.y } else { height_at_width(size, width) }
}

/// The height that keeps an image's proportions once its width is shrunk to fit.
fn height_at_width(size: Vec2, width: f32) -> f32 {
	if width < size.x { size.y * width / size.x } else { size.y }
}

pub(crate) struct ImageLabel<'a> {
	id: Id,
	props: &'a Props,
}

impl<'a> ImageLabel<'a> {
	pub(crate) fn new(id: Id, props: &'a Props) -> Self {
		Self { id, props }
	}
}

impl Widget for ImageLabel<'_> {
	fn ui(self, ui: &mut Ui) -> Response {
		let Self { id, props: label } = self;
		let (_, rect) = ui.allocate_space(ui.available_size());
		let style = label_style(ui);
		paint_transparent_checkered(ui.painter(), rect, style.corner_radius);
		let url = label.url.as_str();
		if let Some(texture) = texture(ui, url, || url_bytes(url).map(Cow::Owned)) {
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
	use image::{GrayImage, ImageFormat, Luma, RgbaImage};

	fn png(image: impl Into<DynamicImage>) -> Vec<u8> {
		let mut bytes = Cursor::new(Vec::new());
		image.into().write_to(&mut bytes, ImageFormat::Png).unwrap();
		bytes.into_inner()
	}

	#[test]
	fn an_image_is_decoded_premultiplied_whether_or_not_it_has_color_and_alpha() {
		let translucent = png(RgbaImage::from_pixel(3, 2, Rgba([255, 0, 0, 128])));
		let image = decode(&translucent, 100).unwrap();
		assert_eq!(image.size, [3, 2]);
		assert!(image.pixels.iter().all(|&pixel| pixel == Color32::from_rgba_unmultiplied(255, 0, 0, 128)));

		let gray = png(GrayImage::from_pixel(3, 2, Luma([90])));
		assert_eq!(decode(&gray, 100).unwrap().pixels, [Color32::from_gray(90); 6]);
	}

	#[test]
	fn an_image_shrunk_to_fit_its_row_keeps_its_proportions() {
		assert_eq!(height_at_width(vec2(800., 400.), 300.), 150.);
		assert_eq!(height_at_width(vec2(800., 400.), 800.), 400.);
		assert_eq!(height_at_width(vec2(800., 400.), 1000.), 400.);
		assert_eq!(height_at_width(Vec2::ZERO, 300.), 0.);
	}

	#[test]
	fn an_image_with_a_side_past_the_largest_is_scaled_down_in_proportion() {
		assert_eq!(size_within([100, 40], 100), [100, 40]);
		assert_eq!(size_within([20_000, 500], 16_384), [16_384, 409]);
		assert_eq!(size_within([500, 20_000], 16_384), [409, 16_384]);
		assert_eq!(size_within([20_000, 1], 16_384), [16_384, 1]);

		let halves = RgbaImage::from_fn(40, 20, |x, _| if x < 20 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) });
		let image = decode(&png(halves), 10).unwrap();
		assert_eq!(image.size, [10, 5]);
		assert_eq!((image.pixels[0], image.pixels[9]), (Color32::RED, Color32::BLUE));
	}
}
