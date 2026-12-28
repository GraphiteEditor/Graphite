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
	let (width, height) = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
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
	let texture = bytes().and_then(|bytes| match image::load_from_memory(&bytes) {
		Ok(image) => {
			let image = image.to_rgba8();
			let size = [image.width() as usize, image.height() as usize];
			Some(ctx.load_texture(label, ColorImage::from_rgba_unmultiplied(size, image.as_raw()), TextureOptions::LINEAR))
		}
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

pub(crate) fn height(_ui: &Ui, label: &Props) -> f32 {
	size(label).y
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
