//! What lies beneath content in an SVG, which filters can't read, copied for content that reads it, like a background blur.
//! Per the W3C's Backdrop Root, the backdrop is everything drawn before the content since the innermost group that isolates it, or since the start of the render.

use crate::deferred_image::{self, DeferredContent, DeferredImage, DrawnContent, DrawnItems};
use crate::renderer::{RenderParams, SvgRender, SvgSegment, format_transform_matrix};
use core_types::blending::BlendMode;
use core_types::math::quad::Quad;
use core_types::uuid::generate_uuid;
use glam::{DAffine2, DVec2};
use graphic_types::effects::spans_along_axes;
use graphic_types::{EffectOperation, Effects};
use kurbo::{BezPath, PathEl, Shape};
use linesweeper::topology::Topology;
use raster_kernels::effect_planning::NEGLIGIBLE_LENGTH;
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Arc;

/// A group an SVG render has open, where the content drawn so far lies beneath what's drawn next inside it.
#[derive(Clone)]
pub(crate) struct OpenGroup {
	/// Where the group's opening tag starts among the render's segments.
	pub tag_start: usize,
	/// Where the group's content starts among the render's segments.
	pub content_start: usize,
	/// Whether the group isolates what's drawn inside it from what lies beneath it, as opacity, a filter, a mask, a clip path, or a blend mode does.
	pub isolates: bool,
	/// The group's `clip-path` attribute, which a copy of its content takes too.
	pub clip_path: Option<String>,
	/// Maps the user space of the group's content into the document, once its content begins.
	pub user_to_document: Option<DAffine2>,
	/// Whether a copy of what lies beneath, or an image of it, is drawn inside the group so far.
	pub holds_backdrop: bool,
	/// The content drawn directly inside the group so far, for the GPU to draw again in an image of what lies beneath content drawn after it.
	pub drawn: Vec<DrawnContent>,
}

impl OpenGroup {
	pub fn new(tag_start: usize, content_start: usize, isolates: bool, clip_path: Option<String>) -> Self {
		Self {
			tag_start,
			content_start,
			isolates,
			clip_path,
			user_to_document: None,
			holds_backdrop: false,
			drawn: Vec::new(),
		}
	}
}

/// The groups an SVG render has open, from the render's own start inward to the innermost.
#[derive(Clone)]
pub(crate) struct OpenGroups {
	pub groups: Vec<OpenGroup>,
	/// Whether the attributes of the tag being opened isolate its content.
	pub opening_isolates: bool,
	/// The `clip-path` attribute of the tag being opened.
	pub opening_clip_path: Option<String>,
	/// Whether the render draws a clipping base's clip.
	pub clip: bool,
	/// The shapes of the clip paths in the render's defs, paths in the document each filled by the nonzero rule, by the `clip-path` attribute referencing each.
	/// Images of what lies beneath inside one are cut to the union of its shapes.
	pub clip_shapes: HashMap<String, Vec<BezPath>>,
}

impl Default for OpenGroups {
	fn default() -> Self {
		Self {
			groups: vec![OpenGroup::new(0, 0, true, None)],
			opening_isolates: false,
			opening_clip_path: None,
			clip: false,
			clip_shapes: HashMap::new(),
		}
	}
}

/// Whether an attribute makes the element carrying it an isolated group, which the content inside it blends within.
pub(crate) fn isolates(name: &str, value: &str) -> bool {
	match name {
		"opacity" | "filter" | "mask" | "clip-path" => true,
		"style" => value.contains("mix-blend-mode") || value.contains("isolation"),
		_ => false,
	}
}

impl SvgRender {
	/// Records the `items` drawn next, from the user space `user_to_document` maps into the document, in the innermost open group, returning where for [`Self::drew_items`].
	/// Nothing is recorded where no image can replace markup, since no image of what lies beneath could.
	pub(crate) fn record_drawn<T: DrawnItems + 'static>(&mut self, items: impl FnOnce() -> T, user_to_document: DAffine2, render_params: &RenderParams) -> Option<usize> {
		if !self.images_replace_markup(render_params) {
			return None;
		}

		let group = self.open_groups.groups.last_mut()?;
		group.drawn.push(DrawnContent::new(Arc::new(items()), user_to_document, render_params));
		Some(group.drawn.len() - 1)
	}

	/// Notes that the first `count` of the items recorded at `record` are drawn, in place of anything recorded after them while they were drawn.
	pub(crate) fn drew_items(&mut self, record: Option<usize>, count: usize) {
		let (Some(record), Some(group)) = (record, self.open_groups.groups.last_mut()) else { return };

		group.drawn.truncate(record + 1);
		if let Some(drawn) = group.drawn.get_mut(record) {
			drawn.count = count;
		}
	}

	/// Records the `shapes` of the clip path a `clip-path` attribute of the `reference` cuts by (see [`OpenGroups::clip_shapes`]), for images of what lies beneath inside it.
	pub(crate) fn record_clip_shapes(&mut self, reference: &str, shapes: impl FnOnce() -> Vec<BezPath>, render_params: &RenderParams) {
		if self.images_replace_markup(render_params) {
			self.open_groups.clip_shapes.insert(reference.to_string(), shapes());
		}
	}

	/// The outline of the clip path a `clip-path` attribute of the `reference` cuts by, its shapes united into one path filled by the nonzero rule,
	/// or `None` if its shapes aren't recorded or can't be united.
	fn clip_outline(&mut self, reference: &str) -> Option<BezPath> {
		let shapes = self.open_groups.clip_shapes.get(reference)?;
		if let [shape] = shapes.as_slice() {
			return Some(shape.clone());
		}

		// United once, the outline is kept in place of the shapes, which are forgotten if they can't be
		let outline = united_outline(shapes);
		match &outline {
			Some(outline) => _ = self.open_groups.clip_shapes.insert(reference.to_string(), vec![outline.clone()]),
			None => _ = self.open_groups.clip_shapes.remove(reference),
		}
		outline
	}

	/// Markup showing what lies beneath the content drawn next, within the `region` of the current user space it reads, or `None` if nothing does.
	/// It copies the markup drawn since the backdrop root, or where that holds a copy already, stands for an image the GPU renders of it or else leaves held copies out.
	/// The image is embedded `for_mask`, since a mask can't render canvases.
	pub(crate) fn backdrop_copy(&mut self, render_params: &RenderParams, region: [DVec2; 2], read_reach: f64, for_mask: bool) -> Option<BackdropCopy> {
		let root = self.backdrop_root()?;

		// The backdrop root's own clip cuts every level's copy as it cuts the originals, from a group around them in the space of its content
		let root_group = &self.open_groups.groups[root];
		let holds_backdrop = root_group.holds_backdrop;
		let clip = root_group.clip_path.clone().zip(root_group.user_to_document);
		let copies_to_document = clip.as_ref().map_or(self.transform, |(_, root_to_document)| *root_to_document);

		// In the viewport, images draw to canvases in `<foreignObject>` elements, which a mask can't render, so a mask reads the GPU's image of what lies beneath instead, as later readers do
		let draws_canvases = self.draws_canvases_since(root, render_params);
		let images = holds_backdrop || (for_mask && draws_canvases);

		// An image needs the outline of the root's clip, if it has one, to cut what it holds by
		let image_clip = match images && self.images_replace_markup(render_params) {
			true => match &clip {
				Some((reference, _)) => self.clip_outline(reference).map(Some),
				None => Some(None),
			},
			false => None,
		};

		// Elsewhere, copies leave out the blurred copies earlier content holds, so they never nest, losing only the blur of a blur where it overlaps
		let image = images && image_clip.is_some();
		let copies = match (images, image_clip) {
			(false, _) => self.backdrop_markup_copies(root, copies_to_document, render_params.to_canvas() || draws_canvases, false),
			(true, Some(clip)) => {
				let image_params = RenderParams {
					embeds_images: render_params.embeds_images || for_mask,
					..render_params.clone()
				};
				self.backdrop_image(root, copies_to_document, clip, region, read_reach, &image_params)
			}
			(true, None) => self.backdrop_markup_copies(root, copies_to_document, true, true),
		}?;

		// Every open group now holds it
		for group in &mut self.open_groups.groups {
			group.holds_backdrop = true;
		}

		let markup = match clip {
			Some((clip_path, root_to_document)) => {
				let matrix = format_transform_matrix(self.transform.inverse() * root_to_document);
				let transform = if matrix.is_empty() { String::new() } else { format!(r#" transform="{matrix}""#) };
				format!(r#"<g{transform} clip-path="{clip_path}">{copies}</g>"#)
			}
			None => copies,
		};
		Some(BackdropCopy { markup, image })
	}

	/// The group isolating the content drawn next from what lies beneath it, its backdrop root, as an index of the open groups, or `None` if it reads nothing beneath.
	fn backdrop_root(&self) -> Option<usize> {
		if self.drawing_deferred_markup || !self.transform.matrix2.determinant().is_normal() {
			return None;
		}
		let root = self.open_groups.groups.iter().rposition(|group| group.isolates)?;

		// A clip's own stack lies over nothing, as in the GPU's layer for it, though a group isolated within it still reads what it drew
		(root > 0 || !self.open_groups.clip).then_some(root)
	}

	/// Whether anything is drawn beneath the content drawn next for [`Self::backdrop_copy`] to show, as markup it copies or content it has the GPU draw again.
	/// O(segments drawn since the backdrop root).
	pub(crate) fn draws_beneath(&self) -> bool {
		let Some(root) = self.backdrop_root() else { return false };

		(root..self.open_groups.groups.len()).any(|level| {
			let group = &self.open_groups.groups[level];
			let markup = &self.svg[group.content_start..self.level_content_end(level)];
			let copied = group.user_to_document.is_some() && markup.iter().any(|segment| segment.as_str().contains('<'));
			copied || group.drawn.iter().any(|drawn| drawn.count > 0)
		})
	}

	/// Where the markup drawn directly inside the open group at `level` ends among the render's segments, at the tag of the group open inside it, if any.
	fn level_content_end(&self, level: usize) -> usize {
		self.open_groups.groups.get(level + 1).map_or(self.svg.len(), |inner| inner.tag_start)
	}

	/// Whether the markup drawn since the backdrop `root` draws through canvases, as images and the GPU's images of content do in the viewport the `render_params` draw in,
	/// even where the content reading it embeds its own images. O(segments drawn since the root).
	fn draws_canvases_since(&self, root: usize, render_params: &RenderParams) -> bool {
		let in_viewport = !(render_params.for_export || render_params.thumbnail || render_params.for_mask || render_params.inside_pattern);
		let start = self.open_groups.groups[root].content_start;
		let draws_canvas = |segment: &SvgSegment| segment.as_str().contains("data-canvas-placeholder") || deferred_image::holds_image_markers(segment.as_str());
		in_viewport && self.svg[start..].iter().any(draws_canvas)
	}

	/// Copies of the content drawn at each level of the groups open since the backdrop `root`, in the space `copies_to_document` maps into the document, or `None` if there's none.
	/// Each is wrapped in a group with an ID for `<use>` copies, or with `repeats_markup`, copied as markup, keeping the viewport's canvases,
	/// and without the markup showing what lies beneath earlier content if `leaves_out_backdrops`. O(segments drawn since the root).
	fn backdrop_markup_copies(&mut self, root: usize, copies_to_document: DAffine2, repeats_markup: bool, leaves_out_backdrops: bool) -> Option<String> {
		let current = self.open_groups.groups.len() - 1;
		let kept = |segment: &&SvgSegment| !(leaves_out_backdrops && matches!(segment, SvgSegment::Backdrop(_)));

		// From the innermost level out, so wrapping one level's content leaves the outer levels' positions as they are
		let mut copies = Vec::new();
		for level in (root..=current).rev() {
			let group = &self.open_groups.groups[level];
			let (start, end) = (group.content_start, self.level_content_end(level));
			let drawn = self.svg[start..end].iter().filter(kept).any(|segment| segment.as_str().contains('<'));
			let Some(user_to_document) = group.user_to_document.filter(|_| drawn) else { continue };

			let matrix = format_transform_matrix(copies_to_document.inverse() * user_to_document);
			let attributes = if matrix.is_empty() { String::new() } else { format!(r#" transform="{matrix}""#) };

			if repeats_markup {
				let markup: String = self.svg[start..end].iter().filter(kept).map(SvgSegment::as_str).collect();
				copies.push(format!("<g{attributes}>{markup}</g>"));
				continue;
			}

			let id = format!("backdrop-{}", generate_uuid());
			self.svg.insert(end, "</g>".into());
			self.svg.insert(start, format!(r#"<g id="{id}">"#).into());
			for inner in &mut self.open_groups.groups[level + 1..] {
				inner.tag_start += 2;
				inner.content_start += 2;
			}
			copies.push(format!(r##"<use href="#{id}"{attributes} />"##));
		}
		if copies.is_empty() {
			return None;
		}

		copies.reverse();
		Some(copies.concat())
	}

	/// The markers standing for an image the GPU renders of the content drawn since the backdrop `root`, cut by the outline of its `clip`, placed in the space `copies_to_document` maps into the document,
	/// or `None` if there's none. It covers the `region` of the current user space and how far past the view the reading reaches, `read_reach` in the document.
	fn backdrop_image(&mut self, root: usize, copies_to_document: DAffine2, clip: Option<BezPath>, region: [DVec2; 2], read_reach: f64, render_params: &RenderParams) -> Option<String> {
		let drawn: Vec<DrawnContent> = self.open_groups.groups[root..].iter().flat_map(|group| &group.drawn).filter(|drawn| drawn.count > 0).cloned().collect();
		if drawn.is_empty() {
			return None;
		}

		let id = generate_uuid();
		let bounds = (copies_to_document.inverse() * self.transform * Quad::from_box(region)).bounding_box();
		self.deferred_images.push(DeferredImage {
			id,
			content: DeferredContent::Beneath { clip, drawn },
			render_params: render_params.clone(),
			user_to_document: copies_to_document,
			bounds,
			margin: self.ancestors_reach + read_reach,
			opacity: 1.,
			blend_mode: BlendMode::Normal,
			mask: None,
		});

		let (opening, closing) = deferred_image::image_markers(id);
		Some(format!("{opening}{closing}"))
	}
}

/// Markup showing what lies beneath content (see [`SvgRender::backdrop_copy`]).
#[derive(Clone)]
pub(crate) struct BackdropCopy {
	pub markup: String,
	/// Whether the markup stands for an image the GPU renders of what lies beneath, rather than copying what's drawn.
	pub image: bool,
}

/// The outline of the union of the `shapes`, each filled by the nonzero rule, as one path filled by that rule, or `None` if their coordinates aren't finite or a sweep fails.
/// Each shape's winding is resolved alone first, so the final sweep counts one winding rather than one per shape at every edge.
fn united_outline(shapes: &[BezPath]) -> Option<BezPath> {
	const EPSILON: f64 = 1e-5;

	// A fill closes each subpath, which the sweep takes only explicitly
	let closed: Vec<BezPath> = shapes.iter().map(closed_subpaths).collect();
	if !closed.iter().all(BezPath::is_finite) {
		return None;
	}
	let Some(bounds) = closed.iter().map(Shape::bounding_box).reduce(|first, second| first.union(second)) else {
		return Some(BezPath::new());
	};

	// Far from the origin, the tolerance grows with the coordinates' magnitude, since the sweep can't resolve less
	let magnitude = bounds.min_x().min(bounds.min_y()).abs().max(bounds.max_x().max(bounds.max_y()).abs());
	let epsilon = EPSILON.max(magnitude * f64::EPSILON * 64.);

	// Each shape alone is outlined first by what it fills, wound once around, so no shape's winding can cancel another's where they then unite
	let mut outlines = BezPath::new();
	for shape in &closed {
		outlines.extend(swept_outline(shape, epsilon, |&winding| winding != 0)?);
	}
	swept_outline(&outlines, epsilon, |&winding| winding > 0)
}

/// The outline of where the `inside` test accepts the winding number of the closed `path`, wound once around what it holds, or `None` if the sweep fails.
fn swept_outline(path: &BezPath, epsilon: f64, inside: impl Fn(&i32) -> bool) -> Option<BezPath> {
	let topology = Topology::<i32>::from_path(path, epsilon).ok()?;
	Some(topology.contours(inside).contours().flat_map(|contour| contour.path.elements().iter().copied()).collect())
}

/// The `shape` with each of its subpaths closed, as a fill closes them.
pub(crate) fn closed_subpaths(shape: &BezPath) -> BezPath {
	let mut closed = BezPath::new();
	for &element in shape.elements() {
		if matches!(element, PathEl::MoveTo(_)) && !matches!(closed.elements().last(), None | Some(PathEl::ClosePath)) {
			closed.close_path();
		}
		closed.push(element);
	}
	if !matches!(closed.elements().last(), None | Some(PathEl::ClosePath)) {
		closed.close_path();
	}
	closed
}

/// What lies beneath content with background blurs, in SVG.
pub(crate) struct SvgBackdrop {
	/// Each copy of what lies beneath, blurred by one background blur, stacked in order within a group the mask cuts to the content.
	pub markup: String,
	/// The opening tag of the mask cutting it to the content's silhouette, which the content's own markup goes in once it's drawn.
	pub mask_tag: String,
	/// The content's extent, which cuts it instead where the content draws through canvases, since a mask draws no `<foreignObject>`.
	pub content_bounds: [DVec2; 2],
}

/// What lies beneath content with background blurs, or `None` with nothing beneath it, given the content's `bounds` in the effects' `space`.
/// That space is placed in the current user space, or is the user space itself for `None`, and the markup lies in it.
/// The filters go in the render's defs (see [`SvgRender::backdrop_copy`] for what they blur).
/// A length in that space spans `pixels_per_length` screen pixels, across which a blur too slight to show is left out.
pub(crate) fn backdrop_markup(render: &mut SvgRender, effects: &Effects, bounds: [DVec2; 2], space: Option<DAffine2>, pixels_per_length: f64, render_params: &RenderParams) -> Option<SvgBackdrop> {
	let blurs: Vec<(f64, bool, bool)> = (effects.operations())
		.filter(|operation| !operation.changes_nothing())
		.filter_map(|operation| match operation {
			EffectOperation::BackgroundBlur { radius, box_blur, gamma } => Some((radius, box_blur, gamma)),
			_ => None,
		})
		.collect();
	if blurs.is_empty() {
		return None;
	}

	// SVG has no box blur, so a box becomes the Gaussian of the same variance, which reads past the box's own reach
	let sigma = |radius: f64, box_blur: bool| if box_blur { (radius * (radius + 1.) / 3.).sqrt() } else { radius };
	let box_overreach: f64 = blurs
		.iter()
		.filter(|(_, box_blur, _)| *box_blur)
		.map(|&(radius, ..)| (3. * sigma(radius, true) - radius - 1.).max(0.))
		.sum();

	// The blurs read as far past the content as the effects reach
	let reach = effects.reach() + box_overreach;
	let (min, max) = (bounds[0] - reach, bounds[1] + reach);
	let region = format!(r#"x="{}" y="{}" width="{}" height="{}""#, min.x, min.y, max.x - min.x, max.y - min.y);

	let space_to_user = space.unwrap_or_default();
	let read_region = (space_to_user * Quad::from_box([min, max])).bounding_box();
	let read_reach = reach * spans_along_axes((render.transform * space_to_user).matrix2).max_element();
	let copy = render.backdrop_copy(render_params, read_region, read_reach, false)?.markup;
	let copy = match space.map(|space| format_transform_matrix(space.inverse())) {
		Some(matrix) if !matrix.is_empty() => format!(r#"<g transform="{matrix}">{copy}</g>"#),
		_ => copy,
	};

	let mut blurred = String::new();
	for (radius, box_blur, gamma) in blurs {
		if radius * pixels_per_length.max(1.) < NEGLIGIBLE_LENGTH {
			blurred.push_str(&copy);
			continue;
		}

		let sigma = sigma(radius, box_blur);
		let space = if gamma { "sRGB" } else { "linearRGB" };
		let filter_id = format!("background-blur-{}", generate_uuid());
		write!(
			render.svg_defs,
			r#"<filter id="{filter_id}" filterUnits="userSpaceOnUse" {region}><feGaussianBlur stdDeviation="{sigma}" color-interpolation-filters="{space}" /></filter>"#
		)
		.unwrap();
		write!(blurred, r#"<g filter="url(#{filter_id})">{copy}</g>"#).unwrap();
	}

	let mask_id = format!("backdrop-mask-{}", generate_uuid());
	Some(SvgBackdrop {
		markup: format!(r#"<g mask="url(#{mask_id})">{blurred}</g>"#),
		mask_tag: format!(r#"<mask id="{mask_id}" mask-type="alpha" maskUnits="userSpaceOnUse" {region}>"#),
		content_bounds: bounds,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn clip_shapes_with_coordinates_past_finite_ones_unite_into_no_outline() {
		let square = kurbo::Rect::new(0., 0., 10., 10.).to_path(0.1);
		let mut broken = BezPath::new();
		broken.move_to((0., 0.));
		broken.line_to((f64::NAN, 5.));
		broken.line_to((5., f64::INFINITY));

		// Images inside such a clip path give way to copies leaving held ones out, rather than drawing an outline that's wrong
		assert!(united_outline(&[square.clone(), broken]).is_none());
		assert!(united_outline(&[square.clone(), square]).is_some_and(|outline| (outline.area().abs() - 100.).abs() < 1e-6));
	}

	#[test]
	fn thousands_of_overlapping_clip_shapes_wound_either_way_unite_quickly_into_what_they_cover() {
		// A 100 by 50 grid of squares a unit and a half wide, a unit apart so neighbors overlap, every other one wound the other way
		let squares: Vec<BezPath> = (0..5_000)
			.map(|index| {
				let corner = kurbo::Point::new((index % 100) as f64, (index / 100) as f64);
				let square = kurbo::Rect::from_origin_size(corner, (1.5, 1.5)).to_path(0.1);
				if index % 2 == 0 { square } else { square.reverse_subpaths() }
			})
			.collect();

		// They unite into the rectangle they cover, none cancelling a neighbor wound against it
		let start = std::time::Instant::now();
		let outline = united_outline(&squares).expect("the squares unite");
		let elapsed = start.elapsed();
		assert!((outline.area().abs() - 100.5 * 50.5).abs() < 1e-6, "the union spans {}", outline.area().abs());
		assert!(elapsed < std::time::Duration::from_secs(10), "uniting took {elapsed:?}");
	}
}
