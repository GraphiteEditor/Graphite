use super::TypesettingConfig;
use super::text_context::{TextContext, TextToVectorError};
use core_types::list::{Item, ItemAttributeValues, List};
use core_types::{ATTR_FONT, ATTR_FONT_SIZE, ATTR_LETTER_SPACING, ATTR_LETTER_TILT, ATTR_LINE_HEIGHT, ATTR_MAX_HEIGHT, ATTR_MAX_WIDTH, ATTR_TEXT_ALIGN, ATTR_TRANSFORM};
use glam::{DAffine2, DVec2};
use graphene_resource::Resource;
use vector_types::Vector;

/// The attributes that lay text out, which its outlines have no use for.
const TYPOGRAPHY_ATTRIBUTES: [&str; 8] = [
	ATTR_FONT,
	ATTR_FONT_SIZE,
	ATTR_LINE_HEIGHT,
	ATTR_LETTER_SPACING,
	ATTR_LETTER_TILT,
	ATTR_MAX_WIDTH,
	ATTR_MAX_HEIGHT,
	ATTR_TEXT_ALIGN,
];

pub fn to_path(text: &str, font: &Resource, typesetting: TypesettingConfig, per_glyph_items: bool) -> Result<List<Vector>, TextToVectorError> {
	TextContext::with_thread_local(|ctx| ctx.to_path(text, font, typesetting, per_glyph_items))
}

pub fn bounding_box(text: &str, font: &Resource, typesetting: TypesettingConfig, for_clipping_test: bool) -> DVec2 {
	TextContext::with_thread_local(|ctx| ctx.bounding_box(text, font, typesetting, for_clipping_test))
}

pub fn lines_clipping(text: &str, font: &Resource, typesetting: TypesettingConfig) -> bool {
	TextContext::with_thread_local(|ctx| ctx.lines_clipping(text, font, typesetting))
}

/// The item's typography attribute, `None` when it is absent, or an error when it holds a type that text doesn't read.
fn typography_attribute<T: Clone + 'static>(item: &Item<String>, key: &'static str) -> Result<Option<T>, TextToVectorError> {
	let Some(value) = item.attributes().get_any(key) else { return Ok(None) };
	value.downcast_ref::<T>().cloned().map(Some).ok_or(TextToVectorError::MistypedAttribute(key))
}

/// The font and typesetting a styled string item's attributes set, falling back to the default font when none is attached.
fn item_font_and_typesetting(item: &Item<String>) -> Result<(Resource, TypesettingConfig), TextToVectorError> {
	let font = typography_attribute::<Resource>(item, ATTR_FONT)?.filter(|font| !font.is_empty());
	let font = font.unwrap_or_else(|| super::FALLBACK_FONT_RESOURCE.clone());

	let defaults = TypesettingConfig::default();
	let typesetting = TypesettingConfig {
		font_size: typography_attribute(item, ATTR_FONT_SIZE)?.unwrap_or(defaults.font_size),
		line_height_ratio: typography_attribute(item, ATTR_LINE_HEIGHT)?.unwrap_or(defaults.line_height_ratio),
		letter_spacing: typography_attribute(item, ATTR_LETTER_SPACING)?.unwrap_or(defaults.letter_spacing),
		letter_tilt: typography_attribute(item, ATTR_LETTER_TILT)?.unwrap_or(defaults.letter_tilt),
		max_width: typography_attribute::<f64>(item, ATTR_MAX_WIDTH)?.filter(|width| *width > 0.),
		max_height: typography_attribute::<f64>(item, ATTR_MAX_HEIGHT)?.filter(|height| *height > 0.),
		align: typography_attribute(item, ATTR_TEXT_ALIGN)?.unwrap_or(defaults.align),
	};

	Ok((font, typesetting))
}

/// The box a styled string item lays out in, in its own space before its transform, or `None` for empty or unreadable text.
pub fn text_item_layout_bounds(item: &Item<String>) -> Option<[DVec2; 2]> {
	if item.element().is_empty() {
		return None;
	}

	let (font, typesetting) = item_font_and_typesetting(item).ok()?;
	let size = bounding_box(item.element(), &font, typesetting, false);
	(size != DVec2::ZERO).then_some([DVec2::ZERO, size])
}

/// Shapes a single styled string item into vector geometry, reading its font and typesetting from the item's attributes (as set by the 'Text' node)
/// and carrying its other attributes, like its appearance and effects, onto the produced paths.
/// With `separate_glyphs`, each glyph becomes its own item; otherwise a single compound path is produced.
pub fn shape_text_item(item: &Item<String>, separate_glyphs: bool) -> Result<List<Vector>, TextToVectorError> {
	let text = item.element();
	if text.is_empty() {
		return Ok(List::new());
	}

	let (font, typesetting) = item_font_and_typesetting(item)?;
	let vectors = to_path(text, &font, typesetting, separate_glyphs)?;
	let transform = item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);

	let mut carried_attributes = ItemAttributeValues::new();
	for key in item.attributes().keys().filter(|key| !TYPOGRAPHY_ATTRIBUTES.contains(key)) {
		carried_attributes.insert_cloned_from(item.attributes(), key);
	}

	let mut result = List::new();
	for produced in vectors.into_iter() {
		let local_transform = produced.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM);
		let (vector, produced_attributes) = produced.into_parts();

		// The outlines' own attributes, like their paths, override the text's
		let mut attributes = carried_attributes.clone();
		for key in produced_attributes.keys() {
			attributes.insert_cloned_from(&produced_attributes, key);
		}
		if transform != DAffine2::IDENTITY {
			attributes.insert(ATTR_TRANSFORM, transform * local_transform);
		}

		result.push(Item::from_parts(vector, attributes));
	}

	Ok(result)
}

/// Shapes each string item of a styled `List<String>` into vector geometry, flattening the per-item results.
pub fn shape_text_list(strings: &List<String>, separate_glyphs: bool) -> Result<List<Vector>, TextToVectorError> {
	let mut result = List::new();

	for index in 0..strings.len() {
		let Some(item) = strings.clone_item(index) else { continue };
		for produced in shape_text_item(&item, separate_glyphs)?.into_iter() {
			result.push(produced);
		}
	}

	Ok(result)
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::ATTR_OPACITY;

	#[test]
	fn outlines_carry_every_attribute_but_the_typography() {
		let transform = DAffine2::from_translation(DVec2::new(30., 20.));
		let text = Item::new_from_element("Ab".to_string())
			.with_attribute(ATTR_FONT_SIZE, 36.)
			.with_attribute(ATTR_OPACITY, 0.5)
			.with_attribute("custom", 7.)
			.with_attribute(ATTR_TRANSFORM, transform);

		for separate_glyphs in [false, true] {
			let outlines = shape_text_item(&text, separate_glyphs).expect("the fallback font shapes the text");
			assert_eq!(outlines.len(), if separate_glyphs { 2 } else { 1 });

			for index in 0..outlines.len() {
				assert_eq!(outlines.attribute::<f64>(ATTR_OPACITY, index), Some(&0.5));
				assert_eq!(outlines.attribute::<f64>("custom", index), Some(&7.));
				assert_eq!(outlines.attribute::<f64>(ATTR_FONT_SIZE, index), None);
			}
		}

		let outline = shape_text_item(&text, false).expect("the fallback font shapes the text");
		assert_eq!(outline.attribute::<DAffine2>(ATTR_TRANSFORM, 0), Some(&transform));
	}
}
