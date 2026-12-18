//! Blend If in SVG, all native: filter primitives weigh each pixel by its channels' levels through tables of the ranges' weights, fading the content within its effects filter,
//! and a mask holding a copy of what lies beneath, filtered into its weights, fades every layer the content draws.

use crate::deferred_image::{DEFERRED_COVER_CLOSING, DEFERRED_COVER_OPENING, DEFERRED_IMAGE_CLOSING, DEFERRED_IMAGE_OPENING};
use crate::renderer::{RenderParams, SvgRender};
use core_types::uuid::generate_uuid;
use glam::DVec2;
use graphic_types::BlendIfChannel;
use graphic_types::blend_if::{BlendRange, ChannelRanges, GRAY_PERCENTAGES};
use graphic_types::effects::spans_along_axes;
use std::fmt::Write;

/// Pushes the primitives weighing how strongly the `ranges` show each pixel of the `image` result by its straight color, given `push` (a primitive's tag, attributes, and children, returning its result's name).
/// Returns the name of the result holding the weight in its alpha, or `None` if the ranges show everything.
pub(crate) fn weight(push: &mut impl FnMut(&str, &str, &str) -> String, image: &str, ranges: &ChannelRanges) -> Option<String> {
	let mut weight: Option<String> = None;

	for (channel, range) in ranges.limiting() {
		// A gray exactly between two levels gains a sliver of a level, so it rounds up as `gray_level` rounds it
		let [red, green, blue] = GRAY_PERCENTAGES.map(|percentage| percentage as f64 / 100.);
		let alpha_row = match channel {
			BlendIfChannel::Gray => format!("{red} {green} {blue} 0 {}", 0.005 / 255.),
			BlendIfChannel::Red => "1 0 0 0 0".to_string(),
			BlendIfChannel::Green => "0 1 0 0 0".to_string(),
			BlendIfChannel::Blue => "0 0 1 0 0".to_string(),
		};

		// The channel's level moved into alpha, then looked up in the table of the range's weight at each level, which the browser's 8-bit filters index exactly
		let level = push(
			"feColorMatrix",
			&format!(r#"in="{image}" type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 {alpha_row}" color-interpolation-filters="sRGB""#),
			"",
		);
		let table: Vec<String> = range.level_weights().iter().map(|weight| format_table_value(*weight)).collect();
		let shown = push(
			"feComponentTransfer",
			&format!(r#"in="{level}" color-interpolation-filters="sRGB""#),
			&format!(r#"<feFuncA type="table" tableValues="{}" />"#, table.join(" ")),
		);

		weight = Some(match weight {
			Some(previous) => push("feComposite", &format!(r#"in="{shown}" in2="{previous}" operator="in""#), ""),
			None => shown,
		});
	}

	weight
}

/// The `markup` of a mask's copy of what lies beneath, with the markers around each stand-in for an image the GPU renders renamed, so only the original takes the image.
pub(crate) fn with_deferred_images_marked_for_covers(markup: &str, key: &str) -> String {
	let markup = markup.replace(DEFERRED_IMAGE_CLOSING, DEFERRED_COVER_CLOSING);
	let mut parts = markup.split(DEFERRED_IMAGE_OPENING);
	let mut marked = parts.next().unwrap_or_default().to_string();
	for part in parts {
		// Each opening marker's ID is followed by the end of the comment, before which the key goes
		match part.split_once("-->") {
			Some((id, rest)) => write!(marked, "{DEFERRED_COVER_OPENING}{id}-{}-->{rest}", key.trim_start_matches('#')).unwrap(),
			None => write!(marked, "{DEFERRED_IMAGE_OPENING}{part}").unwrap(),
		}
	}
	marked
}

/// A color the `underlying` ranges, which multiply, show most strongly (in full if any color is shown in full), as a hex color.
/// Each channel shows its levels in full in one span, and the gray rises with each channel, so the colors from every channel's lowest such level to every one's highest pass through each gray between them.
fn key_color(underlying: &[ChannelRanges]) -> String {
	// The span of levels each channel shows most strongly, by itself
	let span = |range: fn(&ChannelRanges) -> &BlendRange| {
		let shown = |level: usize| underlying.iter().map(|ranges| range(ranges).weight(level as f64 / 255.)).product::<f64>();
		let most = (0..256).map(shown).fold(0., f64::max);
		let levels: Vec<usize> = (0..256).filter(|&level| shown(level) >= most).collect();
		[levels.first().copied().unwrap_or(0), levels.last().copied().unwrap_or(255)].map(|level| level as f64)
	};
	let spans = [span(|ranges| &ranges.red), span(|ranges| &ranges.green), span(|ranges| &ranges.blue)];

	// O(256 × ranges): the colors along the way from the lowest ends to the highest, which the gray's ranges show most strongly somewhere
	let weight = |color: [f64; 3]| underlying.iter().map(|ranges| ranges.weight(color)).product::<f64>();
	let color_at = |step: usize| spans.map(|[low, high]| (low + (high - low) * step as f64 / 255.).round() / 255.);
	let best = (0..256).map(color_at).fold(color_at(0), |best, color| if weight(color) > weight(best) { color } else { best });
	let [red, green, blue] = best.map(|channel| (channel * 255.).round() as u8);
	format!("#{red:02x}{green:02x}{blue:02x}")
}

/// A weight for a table, with no more digits than it needs.
fn format_table_value(weight: f64) -> String {
	let rounded = format!("{weight:.4}");
	rounded.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Writes a mask into the render's defs that fades what's drawn in the current user space by how strongly the `underlying` ranges, which multiply, show what lies beneath, returning its reference, or `None` with nothing beneath to read.
/// `bounds` is the content's extent in this user space and `reach` how far its effects reach past it along each axis there.
pub(crate) fn underlying_mask(render: &mut SvgRender, underlying: &[ChannelRanges], bounds: [DVec2; 2], reach: DVec2, render_params: &RenderParams) -> Option<String> {
	let mut markup = String::new();
	let mut count = 0;
	let mut push = |tag: &str, attributes: &str, children: &str| {
		count += 1;
		let result = format!("blend-if-{count}");
		match children.is_empty() {
			true => write!(markup, r#"<{tag} {attributes} result="{result}" />"#),
			false => write!(markup, r#"<{tag} {attributes} result="{result}">{children}</{tag}>"#),
		}
		.unwrap();
		result
	};

	// Each side's channels multiply, and so do the sides
	let mut weight: Option<String> = None;
	for ranges in underlying {
		let Some(shown) = self::weight(&mut push, "SourceGraphic", ranges) else { continue };
		weight = Some(match weight {
			Some(previous) => push("feComposite", &format!(r#"in="{shown}" in2="{previous}" operator="in""#), ""),
			None => shown,
		});
	}
	let weight = weight?;

	// Where nothing lies beneath, nothing is hidden: the weight is 1 - alpha × (1 - weight)
	let invert = r#"<feFuncA type="linear" slope="-1" intercept="1" />"#;
	let hidden = push("feComponentTransfer", &format!(r#"in="{weight}""#), invert);
	let hidden_beneath = push("feComposite", &format!(r#"in="{hidden}" in2="SourceAlpha" operator="in""#), "");
	push("feComponentTransfer", &format!(r#"in="{hidden_beneath}""#), invert);

	// The mask covers how far the effects reach past the content, and a document pixel more for the pixels its edges cut through
	let reach = reach + spans_along_axes(render.transform.matrix2.inverse());
	let (min, max) = (bounds[0] - reach, bounds[1] + reach);
	let region = format!(r#"x="{}" y="{}" width="{}" height="{}""#, min.x, min.y, max.x - min.x, max.y - min.y);

	// Each pixel reads only what lies beneath it, so an image of that reads nothing past the view
	let copy = render.backdrop_copy(render_params, [min, max], 0.)?;

	let copy = match copy.image {
		true => copy.markup,
		false => with_deferred_images_marked_for_covers(&copy.markup, &key_color(underlying)),
	};

	let (filter_id, mask_id) = (format!("blend-if-{}", generate_uuid()), format!("blend-if-mask-{}", generate_uuid()));
	write!(
		render.svg_defs,
		r#"<filter id="{filter_id}" filterUnits="userSpaceOnUse" {region} color-interpolation-filters="sRGB">{markup}</filter><mask id="{mask_id}" mask-type="alpha" maskUnits="userSpaceOnUse" {region}><g filter="url(#{filter_id})">{copy}</g></mask>"#
	)
	.unwrap();

	Some(format!("url(#{mask_id})"))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn keys_are_colors_the_ranges_show_in_full_where_no_gray_is() {
		// Red from 60% up and blue up to 40%, which no gray passes both of
		let mut ranges = ChannelRanges::default();
		(ranges.red.falloff_start, ranges.red.range_start) = (60., 60.);
		(ranges.blue.range_end, ranges.blue.falloff_end) = (40., 40.);

		let key = key_color(&[ranges]);
		let channel = |index: usize| u8::from_str_radix(&key[1 + 2 * index..3 + 2 * index], 16).unwrap() as f64 / 255.;
		assert_eq!(ranges.weight([channel(0), channel(1), channel(2)]), 1., "{key}");
	}
}
