//! Resolves an effects group at the output's full resolution over the pixels it shows, when the effects read from more pixels around them than fit at that resolution.

use super::{EffectsPass, Sampling};
use crate::WgpuPipelineCache;
use core_types::NodeError;
use core_types::blending::BlendMode;
use glam::{DAffine2, DMat2, DVec2, UVec2};
use graphic_types::effects::{bevel_span, grow_and_tent};
use graphic_types::masks::feather_parts;
use graphic_types::resampling::{EffectFrame, MotionBlurShear};
use graphic_types::{BevelTechnique, EffectOperation, GlowSource, GlowTechnique, Graphic};
use raster_kernels::adjustments::preserves_alpha;
use raster_types::{GPU, Raster};
use std::cell::RefCell;

/// Renders each of the effects' drawn paints, by its index among them, into a straight-alpha raster over a pass's pixels.
pub type RenderPaint<'p> = dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError> + 'p;

/// Renders the content into a raster of the given size, in the channels the kernels work with, as Vello GPU renders it,
/// placed by the given map from the fine pixels into its own.
pub type RenderContent<'p> = dyn FnMut(UVec2, DAffine2) -> Result<Raster<GPU>, NodeError> + 'p;

/// Renders each of the effects' drawn paints, by its index among them, into a straight-alpha raster of the given size,
/// placed by the given map from the fine pixels into its own.
pub type RenderPaintOver<'p> = dyn FnMut(UVec2, DAffine2, usize, &Graphic) -> Result<Raster<GPU>, NodeError> + 'p;

/// How many pixels across a blur's standard deviation a lane carrying it out holds, so the blur's result, sampled smoothly onto finer pixels, comes out as at full resolution.
const TEXELS_PER_SOFTENING: f64 = 4.;

/// How many pixels across a shadow's or glow's softening its fields hold. More than a blur's images, since a glow's range and contour steepen what the cubic B-spline softens further in sampling them.
const TEXELS_PER_FIELD_SOFTENING: f64 = 8.;

/// How many of its pixels a lane's result reaches past what's read of it, for the smooth sampling onto finer pixels to read.
const SAMPLING_SUPPORT: f64 = 3.;

/// How many pixels across a motion blur's length a lane laid along its line holds, whose box averages them and which the fine pixels sample smoothly along the line.
const TEXELS_PER_MOTION_LENGTH: f64 = 128.;

/// The fields a pass records, each with its kind, in the order it reads them.
pub(super) type Fields = Vec<(FieldKind, Raster<GPU>)>;

/// The kinds of fields reaching far across the content, which a pass over coarse pixels records for one over fine pixels to resolve the same effect from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FieldKind {
	/// The content's silhouette, or the area outside it, cast by an offset, as the distance to its edge [`raster_kernels::effects::SeedDistance`] gives.
	Silhouette,
	/// The distance from each pixel to the edge of the nearest seed of a jump flood, as [`raster_kernels::effects::SeedDistance`] gives it.
	Distance,
	/// A coverage softened by a tent, as shadows, glows, and bevels soften theirs.
	Softened,
	/// How much a feather keeps of the content at each pixel, as `EffectsPass::feather_strength` gives it.
	FeatherStrength,
}

/// The fields a pass over coarse pixels recorded while carrying out an effect, which a pass over fine pixels carrying out the same effect takes in place of
/// those reaching farther than it can trust what it holds, sampling them finely, so all it does with them happens at its own resolution.
pub(super) struct Replay {
	fields: RefCell<Fields>,
	/// Places the fine pixels among the coarse ones.
	pub(super) to_coarse: DAffine2,
	/// How far, in fine pixels, the fine pass can reach and still find everything it would around the pixels shown.
	pub(super) trust: f64,
}

impl Replay {
	/// The next recorded field of the `kind`, in the order the coarse pass recorded them, which is the order the same effect asks for them.
	pub(super) fn take(&self, kind: FieldKind) -> Option<Raster<GPU>> {
		let mut fields = self.fields.borrow_mut();
		let index = fields.iter().position(|(recorded, _)| *recorded == kind)?;
		Some(fields.remove(index).1)
	}

	/// How many fine pixels a coarse one spans.
	pub(super) fn scale(&self) -> f64 {
		1. / self.to_coarse.matrix2.determinant().abs().sqrt()
	}
}

/// The coarse pixels holding everything an effects group's effects read, placed among the fine ones by [`FineGrid::to_coarse`].
/// They bound the region the lanes carrying out the effects reaching past the fine pixels cover, and the most pixels a lane can have.
pub struct CoarseGrid {
	pub size: UVec2,
}

/// The pixels an effects group shows, at the output's full resolution, for when the pixels its effects read from are coarser.
pub struct FineGrid<'p> {
	/// The content rendered over the pixels shown and a margin around them, in the channels the kernels work with, as Vello GPU renders it.
	pub content: Raster<GPU>,
	/// Maps the effects' lengths onto these pixels.
	pub lengths_to_pixels: DMat2,
	/// Where the content's origin lies among these pixels.
	pub content_origin: DVec2,
	/// The content's extent among these pixels.
	pub frame: Option<EffectFrame>,
	/// Places these pixels among the coarse ones.
	pub to_coarse: DAffine2,
	/// How far past the pixels shown, in these pixels, the content is rendered.
	pub margin: f64,
	/// The most pixels the pixels a shadow or glow is cast over can have.
	pub max_pixels: f64,
	/// The widest side the pixels a shadow or glow is cast over can have.
	pub max_side: u32,
	pub render_paint: &'p mut RenderPaintOver<'p>,
	pub render_content: &'p mut RenderContent<'p>,
}

/// How an effect is carried out on the fine pixels shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
	/// It reaches no farther than the fine pixels' margin has left, so it's carried out on them as on any.
	InMargin,
	/// A shadow, glow, satin, outline, or bevel reaching farther, cast from the content's own coverage, so its fields are cast over pixels of its own,
	/// as coarse as its softening lets them be, from the content rendered there.
	OwnField,
	/// A shadow, glow, satin, outline, or bevel reaching farther, cast from content an effect before it changed the coverage of, so its fields are cast over a lane's pixels.
	CoarseField,
	/// Any other effect reaching farther, carried out only on a lane's pixels, leaving the fine images as the lane's sampled finely, as soft as the lane's pixels make them.
	Coarse,
}

/// The effects of a group carried out over the fine pixels it shows, which give the result, each by its [`Route`].
/// A shadow, glow, satin, outline, or bevel takes the fields reaching farther than the fine pixels can trust from coarser ones, sampled smoothly,
/// so the content's edges, and the sharp edges, contours, grain, and paints of what it casts, all come out at full resolution.
/// What the fine pixels take from coarser ones comes from [`Lane`]s, each over only the pixels read of it, as coarse as what reads it lets it be.
pub(super) struct Resolved<'a, 'p> {
	pipeline: &'a WgpuPipelineCache,
	fine: EffectsPass<'a>,
	routes: Vec<Route>,
	lanes: Vec<Lane<'a>>,
	/// The last effect the fine pixels take from a lane, before which they carry out none.
	last_coarse: Option<usize>,
	/// The index of the next effect.
	next: usize,
	/// How far the margin around the pixels shown reaches, in the fine pixels.
	full_margin: f64,
	/// How far the effects carried out on the fine pixels can still reach into their margin, in those pixels, before reading past it.
	margin: f64,
	max_pixels: f64,
	max_side: u32,
	render_paint: &'p mut RenderPaintOver<'p>,
	render_content: &'p mut RenderContent<'p>,
}

/// A run of the effects carried out over coarser pixels than the fine ones, covering only what the fine pixels, or a later lane, read of its result,
/// as coarse as the softest of what reads it lets it be, and starting from the content or from an earlier lane's result sampled onto its pixels.
struct Lane<'a> {
	plan: LanePlan,
	/// The images after its last effect.
	pass: EffectsPass<'a>,
	/// The fields its last effect read, when the fine pixels resolve that effect from them.
	fields: Option<Fields>,
}

/// Where a [`Lane`] lies and which of the effects it carries out.
#[derive(Clone, Copy, Debug, PartialEq)]
struct LanePlan {
	/// The first of the effects it carries out.
	start: usize,
	/// The last of the effects it carries out, whose result or fields are read.
	end: usize,
	size: UVec2,
	/// Places the fine pixels among the lane's.
	fine_to_lane: DAffine2,
	/// Whether it records the fields its last effect reads.
	records: bool,
	/// For a lane carrying out only a motion blur, laid along its line with its x axis, the length of the blur's box in its pixels.
	motion_box: Option<f64>,
}

/// What's read of the result of one of the effects carried out in a lane: over which of the fine pixels, how coarse it may be, and whether it's the fields the effect reads or its images.
#[derive(Clone, Copy, Debug)]
struct Request {
	/// The corners of the region read, in the fine pixels.
	region: [DVec2; 2],
	/// The most of its pixels a fine pixel may span, as one over the fine pixels they span.
	scale: f64,
	records: bool,
	images: bool,
}

impl Request {
	fn merge(self, other: Request) -> Request {
		Request {
			region: [self.region[0].min(other.region[0]), self.region[1].max(other.region[1])],
			scale: self.scale.max(other.scale),
			records: self.records || other.records,
			images: self.images || other.images,
		}
	}
}

impl<'a, 'p> Resolved<'a, 'p> {
	pub(super) fn new(coarse: CoarseGrid, grid: FineGrid<'p>, operations: &[EffectOperation], fill: f32, pipeline: &'a WgpuPipelineCache) -> Result<Self, NodeError> {
		let fine = EffectsPass::from_premultiplied(grid.content, fill, grid.lengths_to_pixels, pipeline)?
			.with_content_origin(grid.content_origin)
			.with_frame(grid.frame);
		let routes = routes(operations, &fine, grid.margin);
		let last_coarse = routes.iter().rposition(|route| *route == Route::Coarse);

		// The region the coarse pixels cover bounds every lane's, and their count the pixels of a lane whose images are read
		let to_fine = grid.to_coarse.inverse();
		let coarse_corners = [DVec2::ZERO, DVec2::new(coarse.size.x as f64, 0.), DVec2::new(0., coarse.size.y as f64), coarse.size.as_dvec2()].map(|corner| to_fine.transform_point2(corner));
		let clip = [
			coarse_corners.into_iter().fold(DVec2::INFINITY, DVec2::min),
			coarse_corners.into_iter().fold(DVec2::NEG_INFINITY, DVec2::max),
		];
		let budget = Budget {
			images: coarse.size.as_dvec2().element_product().max(grid.max_pixels),
			fields: grid.max_pixels,
			side: grid.max_side,
		};
		let plans = plan_lanes(operations, &routes, &fine, last_coarse, clip, budget);

		// Each starts from the content rendered over its pixels, or from the lane before it, which comes before it in the plans
		let mut lanes: Vec<Lane<'a>> = Vec::with_capacity(plans.len());
		for plan in plans {
			let fine_to_lane = plan.fine_to_lane;
			let lengths_to_pixels = fine_to_lane.matrix2 * fine.lengths_to_pixels;
			let mut pass = match plan.start.checked_sub(1).and_then(|before| lanes.iter().find(|lane| lane.plan.end == before)) {
				Some(source) => {
					let sampling = match (plan.motion_box, source.plan.motion_box) {
						(Some(_), _) => Sampling::IntoLine,
						(None, Some(_)) => Sampling::OutOfLine,
						(None, None) => Sampling::Smooth,
					};
					source.pass.resampled(plan.size, source.plan.fine_to_lane * fine_to_lane.inverse(), lengths_to_pixels, sampling)?
				}
				None => {
					let content = (grid.render_content)(plan.size, fine_to_lane)?;
					EffectsPass::from_premultiplied(content, fill, lengths_to_pixels, pipeline)?
				}
			}
			.with_content_origin(fine_to_lane.transform_point2(fine.content_origin))
			.with_frame(fine.frame.map(|frame| frame.placed(fine_to_lane)));
			pass.motion_box = plan.motion_box;

			let render_paint = &mut *grid.render_paint;
			let mut render_lane_paint = |index: usize, paint: &Graphic| render_paint(plan.size, fine_to_lane, index, paint);
			for (index, operation) in operations.iter().enumerate().take(plan.end + 1).skip(plan.start) {
				*pass.recording.borrow_mut() = (plan.records && index == plan.end).then(Vec::new);
				pass.apply(operation, &mut render_lane_paint)?;
			}
			let fields = pass.recording.take();

			lanes.push(Lane { plan, pass, fields });
		}

		Ok(Self {
			pipeline,
			fine,
			routes,
			lanes,
			last_coarse,
			next: 0,
			full_margin: grid.margin,
			margin: grid.margin,
			max_pixels: grid.max_pixels,
			max_side: grid.max_side,
			render_paint: grid.render_paint,
			render_content: grid.render_content,
		})
	}

	/// Carries out the next effect.
	pub(super) fn apply(&mut self, operation: &EffectOperation) -> Result<(), NodeError> {
		let index = self.next;
		self.next += 1;
		let route = self.routes[index];

		// What the fine pixels hold before the last effect they take from a lane is replaced by it
		if self.last_coarse.is_some_and(|last| index < last) {
			return Ok(());
		}

		let replay = match route {
			Route::InMargin => {
				if !operation.changes_nothing() {
					self.margin -= reach_across(operation, &self.fine);
				}
				None
			}
			Route::OwnField => Some(self.own_fields(operation)?),
			Route::CoarseField => self.lane_ending(index).and_then(|lane| Some((lane.fields.take()?, lane.plan.fine_to_lane))),
			Route::Coarse => return self.take_lane(index),
		};

		self.fine.replay = replay.map(|(fields, to_coarse)| Replay {
			fields: RefCell::new(fields),
			to_coarse,
			trust: self.margin / 2.,
		});
		let size = self.fine.size;
		let render_paint = &mut *self.render_paint;
		let result = self.fine.apply(operation, &mut |index, paint| render_paint(size, DAffine2::IDENTITY, index, paint));
		self.fine.replay = None;
		result
	}

	/// The fine images of the content with its effects carried out, as [`EffectsPass::finish_layers`] gives them.
	pub(super) fn finish_layers(self, format: wgpu::TextureFormat) -> Result<Vec<(Raster<GPU>, BlendMode)>, NodeError> {
		self.fine.finish_layers(format)
	}

	/// The straight-alpha raster of the content with its effects carried out over the fine pixels, as [`EffectsPass::finish`] gives it.
	pub(super) fn finish(self) -> Result<Raster<GPU>, NodeError> {
		self.fine.finish()
	}

	fn lane_ending(&mut self, index: usize) -> Option<&mut Lane<'a>> {
		self.lanes.iter_mut().find(|lane| lane.plan.end == index)
	}

	/// The fields a shadow, glow, satin, outline, or bevel reads, cast over pixels of its own reaching as far past the fine pixels as it does,
	/// as coarse as its softening lets them be without showing and as the most pixels they can have makes them, with the map from the fine pixels into them.
	fn own_fields(&mut self, operation: &EffectOperation) -> Result<(Fields, DAffine2), NodeError> {
		let fine = &self.fine;
		let reach = reach_across(operation, fine).ceil();
		let extent = fine.size.as_dvec2() + 2. * reach;

		// A field softened across some pixels shows nothing finer than an eighth of that, which its pixels may be as wide as
		let pixel = (softening(operation, fine) / TEXELS_PER_FIELD_SOFTENING)
			.max((extent.x * extent.y / self.max_pixels).sqrt())
			.max(extent.max_element() / self.max_side as f64)
			.max(1.);
		let size = (extent / pixel).ceil().as_uvec2().max(UVec2::ONE);
		let fine_to_field = DAffine2::from_scale(DVec2::splat(1. / pixel)) * DAffine2::from_translation(DVec2::splat(reach));

		let content = (self.render_content)(size, fine_to_field)?;
		let mut pass = EffectsPass::from_premultiplied(content, 1., fine.lengths_to_pixels / pixel, self.pipeline)?
			.with_content_origin(fine_to_field.transform_point2(fine.content_origin))
			.with_frame(fine.frame.map(|frame| frame.placed(fine_to_field)));

		// Only its fields are kept, which no drawn paint goes into
		*pass.recording.borrow_mut() = Some(Vec::new());
		pass.apply(operation, &mut |_, _| Ok(Raster::default()))?;
		let fields = pass.recording.take().unwrap_or_default();
		Ok((fields, fine_to_field))
	}

	/// Leaves the fine images as those of the lane ending with the effect at `index` sampled finely, which the whole of the fine pixels can trust again.
	fn take_lane(&mut self, index: usize) -> Result<(), NodeError> {
		let Some(lane) = self.lanes.iter().find(|lane| lane.plan.end == index) else {
			return Ok(());
		};
		let fine = &self.fine;
		let sampling = if lane.plan.motion_box.is_some() { Sampling::OutOfLine } else { Sampling::Smooth };
		let resampled = lane.pass.resampled(fine.size, lane.plan.fine_to_lane, fine.lengths_to_pixels, sampling)?;
		self.fine = resampled.with_content_origin(fine.content_origin).with_frame(fine.frame);
		self.margin = self.full_margin;
		Ok(())
	}
}

/// The most pixels a lane can have, by what's read of it, and the widest side.
#[derive(Clone, Copy, Debug)]
struct Budget {
	/// For a lane whose images are read, which the fine pixels show as they are.
	images: f64,
	/// For a lane only whose fields are read, which the fine pixels refine.
	fields: f64,
	side: u32,
}

/// The lanes the `operations` taking the `routes` onto the `fine` pass's pixels need, each covering no more than the `clip` region of the fine pixels, in the order they're carried out.
/// They're found from what the fine pixels read, back toward the content: the images of the last effect they take from a lane, and the fields of each effect after it that casts its fields over a lane's pixels.
/// Each lane carries out every effect before what's read of it back to the content, at the scale of what's read, over the region each effect reaches back from it, within its budget of pixels.
/// An effect before that ends a lane of its own the lane starts from when it softens enough to be carried out at half that scale or coarser,
/// or when it changes with the size of the pixels it's carried out on (see [`scales_faithfully`]), which then holds the lane to the fine pixels' scale.
fn plan_lanes(operations: &[EffectOperation], routes: &[Route], fine: &EffectsPass, last_coarse: Option<usize>, clip: [DVec2; 2], budget: Budget) -> Vec<LanePlan> {
	let shown = [DVec2::ZERO, fine.size.as_dvec2()];
	let blur_scale = |index: usize| 1. / (blur_softening(&operations[index], fine) / TEXELS_PER_SOFTENING).max(1.);
	let field_scale = |index: usize| 1. / (softening(&operations[index], fine) / TEXELS_PER_FIELD_SOFTENING).max(1.);

	let mut requests = std::collections::BTreeMap::<usize, Request>::new();
	let add = |requests: &mut std::collections::BTreeMap<usize, Request>, end: usize, request: Request| {
		requests.entry(end).and_modify(|existing| *existing = existing.merge(request)).or_insert(request);
	};
	if let Some(last) = last_coarse {
		let images = Request {
			region: shown,
			scale: blur_scale(last),
			records: false,
			images: true,
		};
		add(&mut requests, last, images);
	}
	for (index, route) in routes.iter().enumerate().skip(last_coarse.map_or(0, |last| last + 1)) {
		if *route == Route::CoarseField {
			let fields = Request {
				region: shown,
				scale: field_scale(index),
				records: true,
				images: false,
			};
			add(&mut requests, index, fields);
		}
	}

	let grow = |region: [DVec2; 2], by: f64| [(region[0] - by).max(clip[0]), (region[1] + by).min(clip[1])];
	let mut plans = Vec::new();
	while let Some((end, wanted)) = requests.pop_last() {
		// A long motion blur is carried out alone, along its line, from the images before it averaged along the line onto its pixels
		if let Some(plan) = motion_lane(&operations[end], end, fine, wanted, clip, budget) {
			if end > 0 {
				let (to_fine, size) = (plan.fine_to_lane.inverse(), plan.size.as_dvec2());
				let corners = [DVec2::ZERO, DVec2::new(size.x, 0.), DVec2::new(0., size.y), size].map(|corner| to_fine.transform_point2(corner));
				let covered = [corners.into_iter().fold(DVec2::INFINITY, DVec2::min), corners.into_iter().fold(DVec2::NEG_INFINITY, DVec2::max)];
				let images = Request {
					region: [covered[0].max(clip[0]), covered[1].min(clip[1])],
					scale: blur_scale(end - 1),
					records: false,
					images: true,
				};
				add(&mut requests, end - 1, images);
			}
			plans.push(plan);
			continue;
		}

		// A scale between powers of two of the fine pixels' rounds up to the finer, so the lanes of the parts of a view rendered as separate regions line up
		let mut wanted_scale = 2_f64.powf(wanted.scale.min(1.).log2().ceil());
		let pixels = if wanted.images { budget.images } else { budget.fields };

		// It starts after the last effect before its end that a lane of its own carries out: one that softens enough to be carried out at half its scale or coarser, a long motion blur,
		// or one whose result depends on the size of the pixels it's carried out on beyond sampling it more coarsely, which then holds it to full resolution
		let mut start = 0;
		for index in (1..=end).rev() {
			let before = &operations[index - 1];
			if blur_scale(index - 1) <= wanted_scale / 2. || motion_line(before, fine).is_some() {
				start = index;
				break;
			}
			if !scales_faithfully(before) && wanted_scale < 1. {
				wanted_scale = 1.;
				start = index;
				break;
			}
		}

		// The region the lane covers reaches back from what's read of it by what each effect it carries out reaches, which the scale then bounds by its budget, the second time with the support at that scale
		let mut scale = wanted_scale;
		let mut region = wanted.region;
		for _ in 0..2 {
			region = grow(wanted.region, SAMPLING_SUPPORT / scale);
			for operation in operations[start..=end].iter().rev() {
				region = match operation.reads_beyond_reach(fine.frame.is_some()) {
					true => clip,
					false => grow(region, reach_across(operation, fine)),
				};
			}
			let extent = (region[1] - region[0]).max(DVec2::ONE);
			scale = wanted_scale.min((pixels / extent.element_product()).sqrt()).min(budget.side as f64 / extent.max_element());
		}

		// Its pixels line up with the content's origin, so a lane moving with the content keeps its sampling
		let origin = fine.content_origin;
		let start_corner = origin + ((region[0] - origin) * scale).floor() / scale;
		let size = ((region[1] - start_corner) * scale).ceil().max(DVec2::ONE).as_uvec2().min(UVec2::splat(budget.side));
		let fine_to_lane = DAffine2::from_scale(DVec2::splat(scale)) * DAffine2::from_translation(-start_corner);

		if start > 0 {
			let covered = [start_corner, start_corner + size.as_dvec2() / scale];
			let images = Request {
				region: covered,
				scale: blur_scale(start - 1),
				records: false,
				images: true,
			};
			add(&mut requests, start - 1, images);
		}
		plans.push(LanePlan {
			start,
			end,
			size,
			fine_to_lane,
			records: wanted.records,
			motion_box: None,
		});
	}

	plans.reverse();
	plans
}

/// The direction of a motion blur's line among the `pass`'s pixels and the length of its box along it, in those pixels,
/// when the box spans more than a lane laid along the line needs pixels to hold it, so such a lane would be coarser along the line than the pass.
fn motion_line(operation: &EffectOperation, pass: &EffectsPass) -> Option<(DVec2, f64)> {
	let EffectOperation::MotionBlur { angle, distance, .. } = *operation else { return None };
	let shear = MotionBlurShear::new(angle, distance, pass.lengths_to_pixels, pass.content_origin)?;

	let radians = angle.to_radians();
	let along = (pass.lengths_to_pixels * DVec2::new(radians.cos(), -radians.sin())).try_normalize()?;
	// The box spans the shear's along its major axis, which the line crosses at a slant
	let major = if shear.vertical { along.y } else { along.x }.abs();
	let [box_start, box_end] = shear.box_span();
	let length = (box_end - box_start) / major;
	(length > TEXELS_PER_MOTION_LENGTH).then_some((along, length))
}

/// The lane carrying out only the long motion blur `operation` at `end`, laid along its line with its x axis: as coarse along the line as its box lets it be, and as fine across it as `wanted` asks,
/// covering what's read of it and what the box reaches back along the line, within the `clip` region and the `budget`.
fn motion_lane(operation: &EffectOperation, end: usize, fine: &EffectsPass, wanted: Request, clip: [DVec2; 2], budget: Budget) -> Option<LanePlan> {
	let (along, length) = motion_line(operation, fine)?;
	let across = along.perp();

	// Its rows line up with whole fine pixels, so a line along an axis keeps what lies across it as it is, and with the same ones in every region of a view rendered separately
	let anchor = fine.content_origin.round();
	let onto_line = DMat2::from_cols(DVec2::new(along.x, across.x), DVec2::new(along.y, across.y));
	let span = |[min, max]: [DVec2; 2]| {
		let corners = [min, DVec2::new(max.x, min.y), DVec2::new(min.x, max.y), max].map(|corner| onto_line * (corner - anchor));
		[corners.into_iter().fold(DVec2::INFINITY, DVec2::min), corners.into_iter().fold(DVec2::NEG_INFINITY, DVec2::max)]
	};
	let [read_min, read_max] = span(wanted.region);
	let [clip_min, clip_max] = span(clip);

	// Powers of two of the fine pixels, finer than asked, so the lanes of the parts of a view rendered as separate regions line up
	let power_of_two = |scale: f64| 2_f64.powf(scale.min(1.).log2().ceil());
	let mut scale = DVec2::new(power_of_two(TEXELS_PER_MOTION_LENGTH / length), power_of_two(wanted.scale));
	let reach = DVec2::new(length / 2., 0.) + SAMPLING_SUPPORT / scale;
	let (min, max) = ((read_min - reach).max(clip_min), (read_max + reach).min(clip_max));
	let extent = (max - min).max(DVec2::ONE);

	let pixels = (extent * scale).element_product();
	if pixels > budget.images {
		scale *= (budget.images / pixels).sqrt();
	}
	scale *= (budget.side as f64 / (extent * scale).max_element()).min(1.);

	let start = (min * scale).floor() / scale;
	let size = ((max - start) * scale).ceil().max(DVec2::ONE).as_uvec2().min(UVec2::splat(budget.side));
	let matrix2 = DMat2::from_diagonal(scale) * onto_line;
	let fine_to_lane = DAffine2::from_mat2_translation(matrix2, -(matrix2 * anchor) - start * scale);

	Some(LanePlan {
		start: end,
		end,
		size,
		fine_to_lane,
		records: false,
		motion_box: Some(length * scale.x),
	})
}

/// The route each of the `operations` takes onto the `fine` pass's pixels, with the `margin` around those shown.
/// The fine pixels take the images of an effect taking the [`Route::Coarse`] whole from a lane, which they can then trust out to their full margin again.
fn routes(operations: &[EffectOperation], fine: &EffectsPass, margin: f64) -> Vec<Route> {
	let full_margin = margin;
	let mut margin = margin;
	let mut coverage_kept = true;

	operations
		.iter()
		.map(|operation| {
			if operation.changes_nothing() {
				return Route::InMargin;
			}

			let reach = reach_across(operation, fine);
			let in_margin = !operation.reads_beyond_reach(fine.frame.is_some()) && reach <= margin;
			let route = match (in_margin, takes_field(operation)) {
				(true, _) => {
					margin -= reach;
					Route::InMargin
				}
				(false, true) if coverage_kept => Route::OwnField,
				(false, true) => Route::CoarseField,
				(false, false) => {
					margin = full_margin;
					Route::Coarse
				}
			};
			coverage_kept &= keeps_coverage(operation);
			route
		})
		.collect()
}

/// Whether the `operation` carried out over coarser pixels gives its result over finer ones sampled more coarsely, but for where its edges fall within a coarse pixel,
/// so a lane may carry it out more coarsely than its own result is read when what reads the lane softens that away.
/// Others, like a motion blur clipping what its shears overshoot at sharp edges, change more the larger the pixels are.
fn scales_faithfully(operation: &EffectOperation) -> bool {
	operation.changes_nothing()
		|| casts_from_content(operation)
		|| matches!(
			operation,
			EffectOperation::Blur { .. }
				| EffectOperation::PaintOverlay { .. }
				| EffectOperation::Mask { .. }
				| EffectOperation::Feather { .. }
				| EffectOperation::MinimumMaximum { .. }
				| EffectOperation::Adjustment(_)
		)
}

/// How many of the `pass`'s pixels the `operation`'s result is softened across along every direction, as a blur's standard deviation, or zero if it may keep anything sharp.
fn blur_softening(operation: &EffectOperation, pass: &EffectsPass) -> f64 {
	match *operation {
		EffectOperation::Blur { radius, .. } if !operation.varies_blur_radius() => radius.max(0.) * pass.lengths_to_pixels.determinant().abs().sqrt(),
		_ => 0.,
	}
}

/// How far the `operation` reaches along either axis of the `pass`'s pixels.
fn reach_across(operation: &EffectOperation, pass: &EffectsPass) -> f64 {
	let lengths_to_pixels = pass.lengths_to_pixels;
	operation.reach() * lengths_to_pixels.row(0).length().max(lengths_to_pixels.row(1).length())
}

/// Whether the `operation` takes what it does from a field cast from the content's coverage, which a pass over coarser pixels can cast for finer ones to sample:
/// a shadow, glow, satin, outline, or bevel cast from the content's silhouette, or a feather's strength.
fn takes_field(operation: &EffectOperation) -> bool {
	casts_from_content(operation) || matches!(operation, EffectOperation::Feather { .. })
}

/// Whether the `operation` is a shadow, glow, satin, outline, or bevel, which casts from the content's silhouette without changing its coverage.
fn casts_from_content(operation: &EffectOperation) -> bool {
	matches!(
		operation,
		EffectOperation::DropShadow { .. }
			| EffectOperation::OuterGlow { .. }
			| EffectOperation::InnerShadow { .. }
			| EffectOperation::InnerGlow { .. }
			| EffectOperation::Satin { .. }
			| EffectOperation::Outline { .. }
			| EffectOperation::BevelAndEmboss { .. }
	)
}

/// Whether the `operation` leaves the content's coverage as it is, which the silhouettes of the effects after it are cast from.
fn keeps_coverage(operation: &EffectOperation) -> bool {
	match operation {
		_ if operation.changes_nothing() || casts_from_content(operation) => true,
		EffectOperation::Adjustment(adjustment) => preserves_alpha(adjustment),
		_ => false,
	}
}

/// How many of the `pass`'s pixels a shadow, glow, satin, bevel, or feather softens the field it takes what it does from across, after any hard edge it draws, as a standard deviation like a blur's, or zero for one that keeps a hard edge.
/// A tent as wide as the coarse pixels the cubic B-spline samples them by is softened noticeably more, which a standard deviation keeps as small as it is for a blur.
fn softening(operation: &EffectOperation, pass: &EffectsPass) -> f64 {
	let unit = pass.lengths_to_pixels.determinant().abs().sqrt();
	let tent = |size: f64, spread: f64| {
		let (grow, _) = grow_and_tent(size * unit, spread);
		(size * unit - grow) / 6_f64.sqrt()
	};

	match *operation {
		EffectOperation::DropShadow { size, spread, .. } => tent(size, spread),
		EffectOperation::InnerShadow { size, choke, .. } => tent(size, choke),
		EffectOperation::OuterGlow {
			technique: GlowTechnique::Softer,
			size,
			spread,
			..
		} => tent(size, spread),
		// An edge glow's grain ends sharply at its size
		EffectOperation::InnerGlow {
			technique: GlowTechnique::Softer,
			size,
			choke,
			source,
			noise,
			..
		} if !(source == GlowSource::Edge && noise > 0.) => tent(size, choke),
		EffectOperation::Satin { size, .. } => tent(size, 0.),
		EffectOperation::BevelAndEmboss {
			technique: BevelTechnique::Smooth,
			style,
			size,
			..
		} => tent(bevel_span(size, style), 0.),
		// Its strength is the footprint eroded, then blurred
		EffectOperation::Feather { distance } => feather_parts(distance * unit).1,
		_ => 0.,
	}
}
