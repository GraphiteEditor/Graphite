// TODO(Timon): Replace with generalized icon crate

use crate::card::DataType;
use crate::look::{data_type_colors, opaque_colors};
use crate::metrics::ICON_SIZE;
use core_types::bounds::{BoundingBox, RenderBoundingBox};
use core_types::color::SRGBA8;
use core_types::list::List;
use glam::DAffine2;
use graphic_types::{IntoGraphicList, Vector};
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::{LazyLock, Mutex};
use svg_convert::Options;

#[derive(Clone)]
pub struct Icon {
	pub(crate) shapes: List<Vector>,
	pub(crate) overflows: bool,
}

type Converted = HashMap<SRGBA8, HashMap<String, Option<Icon>>>;

static CONVERTED: LazyLock<Mutex<Converted>> = LazyLock::new(Mutex::default);

pub fn icon(name: &str, current: SRGBA8) -> Option<Icon> {
	let mut converted = CONVERTED.lock().unwrap();
	let converted = converted.entry(current).or_default();
	if let Some(icon) = converted.get(name) {
		return icon.clone();
	}
	let icon = graph_ui_icons::svg(name).and_then(|svg| convert(svg, current));
	converted.insert(name.to_string(), icon.clone());
	icon
}

fn convert(svg: &str, current: SRGBA8) -> Option<Icon> {
	let mut style_sheet = format!("svg {{ fill: {}; }}", hex_color(current));
	for (class, _) in svg.split("class=\"").skip(1).filter_map(|rest| rest.split_once('"')) {
		write!(style_sheet, " .{class} {{ fill: {}; }}", hex_color(class_color(class)?)).unwrap();
	}
	let options = Options {
		style_sheet: Some(style_sheet),
		..Options::default()
	};
	let shapes: List<Vector> = svg_convert::convert(svg, &options).ok()?.into_flattened_list();

	let overflows = match shapes.bounding_box(DAffine2::IDENTITY, false) {
		RenderBoundingBox::Rectangle([min, max]) => min.min_element() < 0. || max.max_element() > ICON_SIZE,
		RenderBoundingBox::Infinite => true,
		RenderBoundingBox::None => false,
	};
	Some(Icon { shapes, overflows })
}

fn hex_color(color: SRGBA8) -> String {
	format!("#{:02x}{:02x}{:02x}", color.red, color.green, color.blue)
}

fn class_color(class: &str) -> Option<SRGBA8> {
	let token = class.strip_prefix("color-")?;
	let Some(mix) = token.strip_prefix("mix-") else { return token_color(token) };
	let (pair, percent) = mix.rsplit_once('-')?;
	let percent: u16 = percent.parse().ok().filter(|&percent| percent <= 100)?;
	let (a, b) = pair.match_indices('-').find_map(|(index, _)| Some((token_color(&pair[..index])?, token_color(&pair[index + 1..])?)))?;
	let mix = |a: u8, b: u8| ((u16::from(a) * (100 - percent) + u16::from(b) * percent + 50) / 100) as u8;
	Some(SRGBA8::new_opaque(mix(a.red, b.red), mix(a.green, b.green), mix(a.blue, b.blue)))
}

fn token_color(token: &str) -> Option<SRGBA8> {
	if let Some((digit, _)) = token.split_once('-').filter(|(digit, _)| digit.len() == 1) {
		let value = u8::from_str_radix(digit, 16).ok()? * 0x11;
		return Some(SRGBA8::new_opaque(value, value, value));
	}
	let (name, dim) = token.strip_suffix("-dim").map_or((token, false), |name| (name, true));
	let [bright, dimmed] = match name {
		"general" => data_type_colors(DataType::General),
		"number" => data_type_colors(DataType::Number),
		"artboard" => data_type_colors(DataType::Artboard),
		"vector" => data_type_colors(DataType::Vector),
		"typography" => data_type_colors(DataType::Typography),
		"invalid" => data_type_colors(DataType::Invalid),
		// Icon colors that don't follow the data colors, matching the editor's `--color-icon-*`
		"graphic" => opaque_colors([0x68c587, 0x37754c]),
		"raster" => opaque_colors([0xe4bb72, 0x9a7b43]),
		"color" => opaque_colors([0xce6ea7, 0x924071]),
		"gradient" => opaque_colors([0xaf81eb, 0x6c489b]),
		_ => return None,
	};
	Some(if dim { dimmed } else { bright })
}
