//! Carries out a raster's effects on the CPU at the raster's own resolution, for the nodes that read its pixels.
//! Each step mirrors the renderer's GPU passes, working on premultiplied gamma-encoded channels as they do.

use crate::adjustments::adjust_colors;
use crate::blending::blend_gamma;
use crate::effect_kernels::{BlurKernel, MAX_DIRECT_BOX_RADIUS, NEGLIGIBLE_LENGTH, Plane};
use crate::generators::pattern_sampler;
use crate::layer_blending::blend_layer;
use crate::masks::{feather_strength, mask_strength, masked, masked_box_blur_luminances, masked_radius_blur, masked_radius_blur_codes, variable_box_blur};
use crate::resample_kernels::{MotionBlurShear, displaced, frame_warped, halftoned, motion_blurred, pixelated, radial_blurred};
use crate::value_effects::{adjusted_gradient_with_blend_ifs, adjustments, content_blend_ifs, evaluate_gradient_effects, filled_color_with_blend_ifs};
use crate::warp_kernels::WarpRasterizer;
use core_types::FallibleVec2Operations;
use core_types::blending::BlendMode;
use core_types::color::{linear_to_srgb, srgb_to_linear};
use core_types::list::{ATTR_EFFECTS, ATTR_GRADIENT_DIRECTION, ATTR_GRADIENT_END_CURVATURE, ATTR_GRADIENT_MODEL, ATTR_GRADIENT_START_CURVATURE, Item, List};
use core_types::transfer_curve::TransferCurve;
use core_types::{ATTR_BLEND_MODE, ATTR_OPACITY, ATTR_OPACITY_FILL, ATTR_TRANSFORM, Color};
use glam::{DAffine2, DMat2, DVec2};
use graphic_types::Graphic;
use graphic_types::adjustment::Adjustment;
use graphic_types::blend_if::{ChannelRanges, blend_ifs_acting_before, paint_overlay_folds};
use graphic_types::effect_layers::{EffectLayers, LayerPart, PiecePlace};
use graphic_types::effects::{
	BevelDirection, BevelStyle, BevelTechnique, EffectCapture, EffectOperation, Effects, GlowFill, GlowSource, GlowTechnique, OutlineFill, bevel_light, contour_gradient_span, effect_space,
	grow_and_tent, outline_extents, precise_falloff, shadow_offset, shape_strength, spans_along_axes,
};
use graphic_types::filters::sharpens_coverage;
use graphic_types::generator::GeneratorPattern;
use graphic_types::masks::masked_radius_blur_levels;
use graphic_types::resampling::{DisplacementField, EffectFrame, FrameWarp, HalftoneScreen, RadialBlur, map_displacement, warp_frame, warp_of};
use raster_types::parallel_rows::fill_rows;
use raster_types::{CPU, Image, Raster};
use std::collections::HashMap;
use std::ops::Range;
use vector_types::gradient::{Gradient, GradientSettings, GradientSpread};
use vector_types::gradient_standard::GradientShape;

mod styles;

/// The most pixels an image may grow to with the margin its effects cast into, beyond which the margin is cut short.
const MAX_PIXELS_WITH_MARGIN: f64 = (1 << 24) as f64;

/// The raster with its effects carried out into its pixels, grown to hold what they cast past its edges, and with the effects and the fill opacity they used removed.
/// A raster without the effects attribute is returned as it is.
pub fn evaluate_raster_effects(item: Item<Raster<CPU>>) -> Item<Raster<CPU>> {
	let Some(effects) = item.attribute::<Effects>(ATTR_EFFECTS).cloned() else { return item };
	let transform: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let fill = item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) as f32;

	let (raster, attributes) = item.into_parts();
	let (raster, transform) = match evaluate(&raster, transform, &effects, fill) {
		Some((image, grown_transform)) => (Raster::new_cpu(image), grown_transform),
		None => (raster, transform),
	};

	// Which attributes come out depends only on whether the effects attribute came in, not on what it holds
	let mut item = Item::from_parts(raster, attributes);
	item.remove_attribute::<Effects>(ATTR_EFFECTS);
	item.remove_attribute::<f64>(ATTR_OPACITY_FILL);
	item.set_attribute(ATTR_TRANSFORM, transform);
	item
}

/// The raster with `adjustments` carried out on its colors, even those of transparent pixels, as for the adjustments leading its effects.
/// The result is kept with the raster's pixels, so adjusting them the same way again reuses it, ID and all.
pub fn adjusted_raster(raster: &Raster<CPU>, adjustments: &[Adjustment]) -> Raster<CPU> {
	let mut hasher = std::hash::DefaultHasher::new();
	adjustments.iter().for_each(|adjustment| core_types::graphene_hash::CacheHash::cache_hash(adjustment, &mut hasher));
	let key = std::hash::Hasher::finish(&hasher);

	raster.derived(key, |raster| {
		let mut image = raster.data().clone();
		adjustments.iter().for_each(|adjustment| adjust_colors(adjustment, &mut image.data));
		Raster::new_cpu(image)
	})
}

/// A map image's pixels with its own adjustments carried out, since they act on each pixel alone, and the opacity fading them.
/// `None` for a map with other effects, or with adjustments changing alpha that its fill would fade first, which can't be taken into its pixels that way.
fn adjusted_map_raster(item: &Item<Raster<CPU>>) -> Option<(Raster<CPU>, f32)> {
	let fill = item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.);
	let opacity = (item.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.) * fill) as f32;
	let adjustments = item.attribute::<Effects>(ATTR_EFFECTS).map_or(Some(Vec::new()), |effects| {
		(effects.operations().filter(|operation| !operation.changes_nothing()))
			.map(|operation| match operation {
				EffectOperation::Adjustment(adjustment) if !matches!(adjustment, Adjustment::ColorOverlay { .. }) => Some(adjustment),
				_ => None,
			})
			.collect::<Option<Vec<_>>>()
	})?;

	// A fill fades the image before its adjustments, so with one, only those keeping alpha commute with it
	if fill < 1. && !adjustments.iter().all(crate::adjustments::preserves_alpha) {
		return None;
	}

	let raster = if adjustments.is_empty() {
		item.element().clone()
	} else {
		adjusted_raster(item.element(), &adjustments)
	};
	Some((raster, opacity))
}

/// The image of the `effects` carried out on `raster`, which `transform` places in the document, with the transform placing that larger image.
/// Their layers are drawn over nothing, blending with each other by their modes. `None` when there's nothing to carry out, or the image is empty or its transform can't be inverted.
fn evaluate(raster: &Raster<CPU>, transform: DAffine2, effects: &Effects, fill: f32) -> Option<(Image<Color>, DAffine2)> {
	let (width, height) = (raster.width as usize, raster.height as usize);
	if (effects.change_nothing() && fill >= 1.) || width == 0 || height == 0 || transform.matrix2.determinant() == 0. {
		return None;
	}
	let size = DVec2::new(width as f64, height as f64);

	// Each effect's lengths become pixels along each of the image's axes, and its offsets map from its effect space through the inverse of the image's pixel placement
	let document_to_image_pixels = (transform.matrix2 * DMat2::from_diagonal(size.recip())).inverse();
	let rows: Vec<(EffectOperation, DMat2, bool)> = (effects.runs().into_iter().enumerate())
		.flat_map(|(run_index, (stamped_transform, rows))| {
			let effect_to_pixels = document_to_image_pixels * effect_space(transform, stamped_transform).matrix2;
			(effects.operations_in(rows).enumerate()).map(move |(index, operation)| (operation, effect_to_pixels, run_index > 0 && index == 0))
		})
		.collect();

	// Each row's run and its place in it, which Blend Ifs act within as the renderers' runs do
	let operations: Vec<EffectOperation> = rows.iter().map(|(operation, ..)| operation.clone()).collect();
	let runs: Vec<Range<usize>> = effects.runs().into_iter().map(|(_, rows)| rows).collect();
	let in_run = |index: usize| match runs.iter().find(|rows| rows.contains(&index)) {
		Some(rows) => (&operations[rows.clone()], index - rows.start),
		None => (&operations[..], index),
	};

	// Unless a fill fades them first, leading adjustments flattened into the image change its own colors, keeping even transparent pixels' colors
	let layers = EffectLayers::plan_runs(effects, BlendMode::Normal, fill, true);
	let overlay_folds = |index: usize| {
		let (run, row) = in_run(index);
		paint_overlay_folds(run, row)
	};
	let leading_adjustments = (rows.iter().enumerate().take(layers.flattened).take_while(|_| fill == 1.)).map_while(|(index, (operation, ..))| match operation {
		EffectOperation::Adjustment(Adjustment::ColorOverlay { .. }) if !overlay_folds(index) => None,
		EffectOperation::Adjustment(adjustment) => Some(adjustment),
		_ => None,
	});
	let mut colors = std::borrow::Cow::Borrowed(raster.data.as_slice());
	let mut leading = 0;
	for adjustment in leading_adjustments {
		adjust_colors(adjustment, colors.to_mut());
		leading += 1;
	}
	if leading == rows.len() {
		let data = colors.iter().map(|color| color.with_alpha(color.a() * fill)).collect();
		return Some((
			Image {
				width: raster.width,
				height: raster.height,
				data,
			},
			transform,
		));
	}

	// A margin around the image to hold the blur and shadows cast past its edges and the colors filters read past them, cut short evenly for an image that would grow too large
	// Measured along the image's pixels, in which it spans its own size from its corner at the content's origin, as a radial blur's reach depends on where it lies
	let content_to_image_pixels = DAffine2::from_mat2(document_to_image_pixels * transform.matrix2);
	let remaining = effects.after(leading);
	let mut margin = (remaining.reach_around(content_to_image_pixels, [DVec2::ZERO, size], 0.) + remaining.read_beyond_painted(content_to_image_pixels)).ceil();
	// A feather needs the pixels past the image's edges, which are absent, to find those edges
	if rows.iter().any(|(operation, ..)| matches!(operation, EffectOperation::Feather { distance } if *distance > 0.)) {
		margin = margin.max(DVec2::ONE);
	}
	if (size + 2. * margin).element_product() > MAX_PIXELS_WITH_MARGIN {
		let reach_in_pixels = margin.max_element();
		margin = (margin * margin_fraction_that_fits(size, margin)).floor();
		if margin.max_element() < reach_in_pixels {
			log::warn!(
				"The effects on a {width} by {height} image end at a hard edge {} pixels past it, short of the {reach_in_pixels} they reach, since the image can't grow past {MAX_PIXELS_WITH_MARGIN} pixels",
				margin.max_element()
			);
		}
	}
	let (margin_x, margin_y) = (margin.x as usize, margin.y as usize);
	// Where the plane's pixels lie in the image's own space, which displacement maps are drawn in
	let pixels_to_content = DAffine2::from_scale(size.recip()) * DAffine2::from_translation(-DVec2::new(margin_x as f64, margin_y as f64));

	// The content at full strength, which casts every silhouette, and the content faded by the fill, which shows in the result
	let mut full = Plane::<[f32; 4]>::new(width + 2 * margin_x, height + 2 * margin_y);
	for (y, row) in colors.chunks_exact(width).enumerate() {
		let start = (y + margin_y) * full.width + margin_x;
		full.data[start..start + width]
			.iter_mut()
			.zip(row)
			.for_each(|(target, &color)| *target = premultiplied_gamma_channels(color));
	}
	let mut filled = (fill < 1.).then(|| full.map(|pixel| pixel.map(|channel| channel * fill)));
	// The shadows and glows stacked beneath the content
	let mut beneath: Option<Plane<[f32; 4]>> = None;
	// The layered effects' pieces, each tinted
	let mut pieces: HashMap<EffectCapture, Plane<[f32; 4]>> = HashMap::new();
	// How much the trailing masks together show of each finished layer
	let mut layer_fade: Option<Plane<f32>> = None;
	// How strongly the Blend Ifs so far show the content, which fades it like a fill varying across it
	let mut blend_if_weight: Option<Plane<f32>> = None;

	// Each run after the first takes the result of those before it as its content at full strength, like the renderers' nested runs
	let mut run_fill = fill;
	// The leading adjustments carried out on the image's colors still start stretches that Blend Ifs act at the start of
	let mut rows_reached = 0;
	for (index, &(ref operation, effect_to_pixels, starts_later_run)) in rows.iter().enumerate().skip(leading) {
		if starts_later_run {
			full = match (filled.take(), beneath.take()) {
				(filled, Some(beneath)) => composite_beneath(filled.as_ref().unwrap_or(&full), &beneath),
				(Some(filled), None) => filled,
				(None, None) => full,
			};
			run_fill = 1.;
			blend_if_weight = None;
		}

		let acting_blend_ifs = (rows_reached..=index).flat_map(|row| {
			let (run, row) = in_run(row);
			blend_ifs_acting_before(run, row)
		});
		for ranges in acting_blend_ifs.filter(|ranges| !ranges.content.show_everything()) {
			let weight = blend_if_weights(&full, &ranges.content);
			filled = Some(filled.as_ref().unwrap_or(&full).zip(&weight, |pixel, weight| pixel.map(|channel| channel * weight)));
			blend_if_weight = Some(match blend_if_weight {
				Some(previous) => previous.zip(&weight, |previous, weight| previous * weight),
				None => weight,
			});
		}
		rows_reached = index + 1;

		if operation.changes_nothing() {
			continue;
		}
		// TODO: Unlike the GPU and SVG, this ignores skew, and the distance-based effects (spread, choke, Precise, Outline, Bevel & Emboss, Feather) average the axes' scales.
		// Delete this baking once its callers read back the GPU's renders, which are exact.
		let pixels_per_length = spans_along_axes(effect_to_pixels);

		// The plane's pixels in the effect space, where random fields lie, with its origin at the content's (the image's corner past the margin)
		let pixels_to_effect = DAffine2::from_mat2(effect_to_pixels.inverse()) * DAffine2::from_translation(-DVec2::new(margin_x as f64, margin_y as f64));
		let effect_to_plane = DAffine2::from_translation(DVec2::new(margin_x as f64, margin_y as f64)) * DAffine2::from_mat2(effect_to_pixels);
		// Displacements take the image's own rectangle in the effect space as their frame, which moves with it
		let frame = EffectFrame::new(DAffine2::from_mat2(effect_to_pixels.inverse()) * DAffine2::from_scale(size), effect_to_plane);

		// A layered effect's coverages become pieces, which the content knocks out once its layer is drawn, and a flattened one is knocked out by the faded content now
		let layered = index >= layers.flattened;
		let piece = |plane: usize| layered.then_some(EffectCapture { index, plane });
		let knockout_fill = if layered { 1. } else { run_fill };
		let knockout_weight = blend_if_weight.as_ref().filter(|_| !layered);

		match *operation {
			EffectOperation::Blur { radius, box_blur, gamma, .. } if !operation.varies_blur_radius() => {
				let radius = radius * pixels_per_length;
				if radius.max_element() < NEGLIGIBLE_LENGTH {
					continue;
				}

				merge_beneath(&mut full, &mut filled, &mut beneath);

				// Past the widest box blurred directly, a box sums running sums as a masked box does with every pixel at the full radius, exact rather than blurred on a halved image
				if box_blur && radius.max_element() > MAX_DIRECT_BOX_RADIUS {
					let full_radius = vec![1.; full.width * full.height];
					full = variable_box_blur(&full, &full_radius, radius, !gamma);
					filled = filled.map(|filled| variable_box_blur(&filled, &full_radius, radius, !gamma));
					continue;
				}

				let kernels = match box_blur {
					true => (BlurKernel::Box { radius: radius.x }, BlurKernel::Box { radius: radius.y }),
					false => (BlurKernel::Gaussian { sigma: radius.x }, BlurKernel::Gaussian { sigma: radius.y }),
				};
				full = blur(full, kernels, !gamma);
				filled = filled.map(|filled| blur(filled, kernels, !gamma));
			}
			// A blur varying its radius by its radius mask
			EffectOperation::Blur { radius, box_blur, gamma, .. } => {
				if (radius * pixels_per_length).max_element() < NEGLIGIBLE_LENGTH {
					continue;
				}
				let Some(map_colors) = drawn_paint_colors(operation, transform, size, (margin_x, margin_y), full.width, full.height) else {
					continue;
				};
				merge_beneath(&mut full, &mut filled, &mut beneath);

				if box_blur {
					let luminances = masked_box_blur_luminances(&map_colors);
					full = variable_box_blur(&full, &luminances, radius * pixels_per_length, !gamma);
					filled = filled.map(|filled| variable_box_blur(&filled, &luminances, radius * pixels_per_length, !gamma));
					continue;
				}
				let codes = masked_radius_blur_codes(&map_colors);

				// The levels are chosen at the GPU's scale, so both renderers blur by the same ones
				let length_scale = effect_to_pixels.determinant().abs().sqrt();
				let levels: Vec<DVec2> = masked_radius_blur_levels(radius, length_scale).into_iter().map(|level| level * pixels_per_length).collect();
				full = masked_radius_blur(&full, &codes, &levels, !gamma);
				filled = filled.map(|filled| masked_radius_blur(&filled, &codes, &levels, !gamma));
			}
			EffectOperation::DropShadow {
				color,
				angle,
				distance,
				spread,
				size,
				ref contour,
				knockout,
				..
			} => {
				let offset = effect_to_pixels * shadow_offset(angle, distance);
				let silhouette = full.map(|[_, _, _, alpha]| alpha).shifted(offset.x, offset.y);
				let strength = cast(silhouette, size, spread, GlowTechnique::Softer, 100., contour, pixels_per_length);
				let shadow = tinted(&strength, color);
				let shadow = if knockout { knocked_out(shadow, &full, knockout_fill, knockout_weight) } else { shadow };
				place_beneath(&mut pieces, piece(0), &mut beneath, shadow);
			}
			EffectOperation::OuterGlow {
				ref color,
				technique,
				spread,
				size,
				range,
				ref contour,
				noise,
				jitter,
				seed,
				..
			} => {
				let Some(paint) = GlowFill::of(color) else { continue };
				let raw = cast_strength(full.map(|[_, _, _, alpha]| alpha), size, spread, technique, pixels_per_length);
				let strength = shaped(raw.clone(), range, contour);
				let grain = styles::GlowGrain::new(&paint, noise, jitter, seed, pixels_to_effect);
				let fades = matches!(paint, GlowFill::Gradient { .. }) || noise > 0.;
				let glow = knocked_out(glow_tint(&paint, &strength, &raw, fades, grain.as_ref()), &full, knockout_fill, knockout_weight);
				place_beneath(&mut pieces, piece(0), &mut beneath, glow);
			}
			EffectOperation::InnerShadow {
				color,
				blend_mode,
				angle,
				distance,
				choke,
				size,
				ref contour,
			} => {
				// Cast from the area outside the content, which the margin and anything moved in from past it belong to
				let offset = effect_to_pixels * shadow_offset(angle, distance);
				let outside = full.map(|[_, _, _, alpha]| alpha).shifted(offset.x, offset.y).map(|alpha| 1. - alpha);
				let strength = cast(outside, size, choke, GlowTechnique::Softer, 100., contour, pixels_per_length);
				place_within(&mut pieces, piece(0), &mut full, &mut filled, tinted(&strength, color), blend_mode);
			}
			EffectOperation::InnerGlow {
				ref color,
				blend_mode,
				technique,
				source,
				choke,
				size,
				range,
				ref contour,
				noise,
				jitter,
				seed,
			} => {
				let Some(paint) = GlowFill::of(color) else { continue };
				let outside = full.map(|[_, _, _, alpha]| 1. - alpha);

				// For PSD interop, an edge glow's grain reaches a pixel past its size into the content, measured half a pixel farther so rounding can't decide it
				let grain = styles::GlowGrain::new(&paint, noise, jitter, seed, pixels_to_effect).map(|grain| match source {
					GlowSource::Edge => {
						let reach = (size + 1.) * (pixels_per_length.x * pixels_per_length.y).sqrt() + 0.5;
						grain.within(&outside.distances_to_silhouette(reach + 1.), reach as f32)
					}
					GlowSource::Center => grain,
				});

				// A glow from the center is strongest where the glow from the edges is weakest
				let mut strength = cast(outside, size, choke, technique, range, contour, pixels_per_length);
				if source == GlowSource::Center {
					strength = strength.map(|strength| 1. - strength);
				}

				// An inner glow doesn't fade, since the content bounds it
				let glow = match (&paint, &grain) {
					(GlowFill::Solid(color), None) => tinted(&strength, *color),
					_ => glow_tint(&paint, &strength, &strength, false, grain.as_ref()),
				};
				place_within(&mut pieces, piece(0), &mut full, &mut filled, glow, blend_mode);
			}
			EffectOperation::Satin {
				color,
				blend_mode,
				angle,
				distance,
				size,
				invert,
				ref contour,
			} => {
				// For PSD interop, the difference between the silhouette cast both ways, each softened and reshaped first
				let offset = effect_to_pixels * shadow_offset(angle, distance);
				let silhouette = full.map(|[_, _, _, alpha]| alpha);
				let cast_toward = |offset: DVec2| cast(silhouette.clone().shifted(offset.x, offset.y), size, 0., GlowTechnique::Softer, 100., contour, pixels_per_length);
				let difference = cast_toward(offset).zip(&cast_toward(-offset), |forward, backward| (forward - backward).abs());

				let strength = if invert { difference.map(|difference| 1. - difference) } else { difference };
				place_within(&mut pieces, piece(0), &mut full, &mut filled, tinted(&strength, color), blend_mode);
			}
			EffectOperation::Outline {
				ref paint,
				blend_mode,
				weight,
				align,
				contour_gradient,
			} => {
				let Some(outline_fill) = OutlineFill::of(paint, contour_gradient) else { continue };

				// Straight-line distances can't stretch along one axis, so an image scaled unevenly takes the mean of its two scales
				let mean_scale = (pixels_per_length.x * pixels_per_length.y).sqrt();
				let (outside, inside) = outline_extents(weight * mean_scale, align);
				let contour_span = matches!(outline_fill, OutlineFill::ContourGradient(_))
					.then(|| contour_gradient_span(weight, align))
					.map(|(start, span)| (start * mean_scale, span * mean_scale));
				let bands = styles::outline_bands(&full.map(|[_, _, _, alpha]| alpha), outside, inside, contour_span);

				// The premultiplied colors the bands take before their coverage, unless a solid color tints them
				let colors = match &outline_fill {
					OutlineFill::Solid(_) => None,
					OutlineFill::Drawn(_) => {
						// TODO: A paint the CPU can't draw leaves the outline out (see `drawn_paint_colors`)
						let Some(colors) = drawn_paint_colors(operation, transform, size, (margin_x, margin_y), full.width, full.height) else {
							continue;
						};
						Some(Plane {
							width: full.width,
							height: full.height,
							data: colors.into_iter().map(premultiplied_gamma_channels).collect(),
						})
					}
					OutlineFill::ContourGradient(gradient) => {
						let Some(positions) = &bands.positions else { continue };
						Some(styles::contour_gradient_colors(gradient, positions))
					}
				};
				let painted = |coverage: &Plane<f32>| match (&outline_fill, &colors) {
					(OutlineFill::Solid(color), _) => tinted(coverage, *color),
					(_, Some(colors)) => coverage.zip(colors, |coverage, color| color.map(|channel| channel * coverage)),
					(_, None) => coverage.map(|_| [0.; 4]),
				};

				// The band outside lies beneath the content like a shadow, and the band inside over it like an inner shadow
				if let Some(band) = &bands.outside {
					let band = knocked_out(painted(band), &full, knockout_fill, knockout_weight);
					place_beneath(&mut pieces, piece(0), &mut beneath, band);
				}
				if let Some(band) = &bands.inside {
					place_within(&mut pieces, piece(1), &mut full, &mut filled, painted(band), blend_mode);
				}
			}
			EffectOperation::BevelAndEmboss {
				style,
				technique,
				depth,
				direction,
				size,
				soften,
				angle,
				altitude,
				highlight_color,
				highlight_blend_mode,
				shadow_color,
				shadow_blend_mode,
				ref gloss_contour,
				gloss_antialiased,
				ref slope_contour,
				slope_antialiased,
				slope_range,
				texture_depth,
				..
			} => {
				// Straight-line distances can't stretch along one axis, so an image scaled unevenly takes the mean of its two scales
				let mean_scale = (pixels_per_length.x * pixels_per_length.y).sqrt();
				let bevel_size = size * mean_scale;
				if bevel_size < NEGLIGIBLE_LENGTH && gloss_contour.is_identity() {
					continue;
				}
				let image_size = DVec2::new(width as f64, height as f64);
				// TODO: A texture the CPU can't draw leaves the surface untextured (see `drawn_paint_colors`)
				let texture = drawn_paint_colors(operation, transform, image_size, (margin_x, margin_y), full.width, full.height).map(|colors| styles::texture_grays(colors, full.width, full.height));

				// The surface's height, reshaped by the contour and sunk by the texture, lit from the light's direction into its highlights and shadows
				let (height, rise) = bevel_height(&full.map(|[_, _, _, alpha]| alpha), style, technique, bevel_size);
				let rise = rise * depth / 100. * if direction == BevelDirection::Down { -1. } else { 1. };
				let surface = styles::BevelSurface {
					style,
					slope_contour,
					slope_range,
					slope_antialiased,
					texture,
					texture_depth,
				};
				let gloss = (!gloss_contour.is_identity()).then(|| (gloss_contour.evaluator(), gloss_antialiased));
				let light = bevel_light(angle, altitude, effect_to_pixels);
				let bevel_shading = |rise: f64| styles::bevel_shading(&height, &surface, rise, light, gloss.as_ref());
				let lit = bevel_shading(rise);

				// Under a gloss contour or texture, the shading beneath the content fades out across the slopes' foot
				let fades_at_foot = gloss.is_some() || surface.texture.is_some();
				let beneath_shading = |amounts: [Plane<f32>; 2]| if fades_at_foot { styles::foot_faded(amounts, &height) } else { amounts };
				let (_, soften) = grow_and_tent(soften * mean_scale, 0.);
				let softened = |amounts: [Plane<f32>; 2]| {
					amounts.map(|amount| match soften >= NEGLIGIBLE_LENGTH {
						true => amount.blurred(BlurKernel::Tent { radius: soften }, BlurKernel::Tent { radius: soften }),
						false => amount,
					})
				};

				// The slopes inside the content are lit over it, and those outside lie beneath it
				let inside = (style != BevelStyle::OuterBevel).then(|| softened(lit.clone()));
				let outside = match style {
					BevelStyle::InnerBevel => None,
					BevelStyle::OuterBevel | BevelStyle::Emboss => Some(match (&inside, fades_at_foot) {
						(Some(inside), false) => inside.clone(),
						_ => softened(beneath_shading(lit)),
					}),
					// A pillow's slopes outside are lit mirrored, so they rise away from the edge
					BevelStyle::PillowEmboss => Some(softened(beneath_shading(bevel_shading(-rise)))),
				};
				let colors = [(highlight_color, highlight_blend_mode), (shadow_color, shadow_blend_mode)];
				for (plane, (amount, (color, blend_mode))) in inside.into_iter().flatten().zip(colors).enumerate() {
					place_within(&mut pieces, piece(plane), &mut full, &mut filled, tinted(&amount, color), blend_mode);
				}
				for (plane, (amount, (color, _))) in outside.into_iter().flatten().zip(colors).enumerate() {
					let slope = knocked_out(tinted(&amount, color), &full, knockout_fill, knockout_weight);
					place_beneath(&mut pieces, piece(plane + 2), &mut beneath, slope);
				}
			}
			EffectOperation::PaintOverlay { blend_mode, opacity, .. } => {
				// TODO: A paint the CPU can't draw leaves the overlay out (see `drawn_paint_colors`)
				let Some(paint_colors) = drawn_paint_colors(operation, transform, size, (margin_x, margin_y), full.width, full.height) else {
					continue;
				};

				let opacity = (opacity / 100.) as f32;
				let data = paint_colors.iter().map(|&paint| premultiplied_gamma_channels(paint).map(|channel| channel * opacity)).collect();
				let painted = Plane {
					width: full.width,
					height: full.height,
					data,
				};
				place_within(&mut pieces, piece(0), &mut full, &mut filled, painted, blend_mode);
			}
			// An image of its own has nothing beneath it to blur, or for Blend If to read, which fades the content where it acts
			EffectOperation::BackgroundBlur { .. } | EffectOperation::BlendIf(_) => {}
			EffectOperation::Median { radius } => {
				merge_beneath(&mut full, &mut filled, &mut beneath);
				let origin = DVec2::new(margin_x as f64, margin_y as f64);
				let median = |plane: &Plane<[f32; 4]>| {
					let image = [margin_x..margin_x + width, margin_y..margin_y + height];
					crate::filter_kernels::median_on_content_grid(plane, radius, pixels_per_length, origin, image)
				};
				full = median(&full);
				filled = filled.map(|filled| median(&filled));
			}
			// A solid paint overlay paints within the content alone, like any other paint overlay
			EffectOperation::Adjustment(Adjustment::ColorOverlay { color, blend_mode, opacity }) => {
				let painted = premultiplied_gamma_channels(color.with_alpha(color.a() * (opacity / 100.) as f32));
				let painted = full.map(|_| painted);
				place_within(&mut pieces, piece(0), &mut full, &mut filled, painted, blend_mode);
			}
			EffectOperation::Mask { mode, density, feather, invert, .. } => {
				// The mask graphic is read as far past the image as its feather reaches, which paints nothing there, cut short like the image's own margin
				let read_margin = (operation.reach() * pixels_per_length).ceil();
				let read_margin = (read_margin * margin_fraction_that_fits(DVec2::new(full.width as f64, full.height as f64), read_margin)).floor();
				let (read_x, read_y) = (read_margin.x as usize, read_margin.y as usize);
				let (read_width, read_height) = (full.width + 2 * read_x, full.height + 2 * read_y);

				// TODO: A mask graphic the CPU can't draw, like a vector shape, leaves the content unmasked (see `drawn_paint_colors`)
				let Some(mask_colors) = drawn_paint_colors(operation, transform, size, (margin_x + read_x, margin_y + read_y), read_width, read_height) else {
					continue;
				};
				let strength = mask_strength(&mask_colors, read_width, read_height, mode, density, feather, invert, pixels_per_length);
				let strength = Plane {
					width: full.width,
					height: full.height,
					data: (0..full.height)
						.flat_map(|y| strength.data[(y + read_y) * read_width + read_x..][..full.width].iter().copied())
						.collect(),
				};

				if layers.trailing_masks.contains(&index) {
					layer_fade = Some(match layer_fade.take() {
						Some(fade) => fade.zip(&strength, |fade, strength| fade * strength),
						None => strength,
					});
					continue;
				}

				merge_beneath(&mut full, &mut filled, &mut beneath);
				full = masked(&full, &strength);
				filled = filled.map(|filled| masked(&filled, &strength));
			}
			EffectOperation::Feather { distance } => {
				merge_beneath(&mut full, &mut filled, &mut beneath);

				// Distances run in the image's pixels, so an image scaled unevenly takes the mean of its two scales, as an outline does
				let mean_scale = (pixels_per_length.x * pixels_per_length.y).sqrt();
				let strength = feather_strength(&full, distance * mean_scale);
				full = masked(&full, &strength);
				filled = filled.map(|filled| masked(&filled, &strength));
			}
			EffectOperation::MotionBlur { angle, distance, gamma } => {
				// Anchored at the content's origin, the image's corner past the margin, so the shear moves with it
				let anchor = DVec2::new(margin_x as f64, margin_y as f64);
				let Some(shear) = MotionBlurShear::new(angle, distance, effect_to_pixels, anchor) else {
					continue;
				};

				merge_beneath(&mut full, &mut filled, &mut beneath);
				full = in_light(full, !gamma, |plane| motion_blurred(&plane, &shear));
				filled = filled.map(|filled| in_light(filled, !gamma, |plane| motion_blurred(&plane, &shear)));
			}
			EffectOperation::RadialBlur { method, amount, transform, gamma } => {
				if !effect_to_pixels.determinant().is_normal() {
					continue;
				}

				// The effect space's origin is the content's, at the image's corner past the margin
				let blur = RadialBlur::new(method, amount, transform);
				let pixels_per_length = effect_to_pixels.determinant().abs().sqrt();

				merge_beneath(&mut full, &mut filled, &mut beneath);
				full = in_light(full, !gamma, |plane| radial_blurred(&plane, &blur, effect_to_plane, pixels_per_length));
				filled = filled.map(|filled| in_light(filled, !gamma, |plane| radial_blurred(&plane, &blur, effect_to_plane, pixels_per_length)));
			}
			EffectOperation::Twirl { .. } | EffectOperation::Pinch { .. } | EffectOperation::Spherize { .. } | EffectOperation::PolarCoordinates { .. } => {
				// The frame the warp's transform places from the content's origin, at the image's corner past the margin
				let Some((warp, transform)) = FrameWarp::of(operation) else { continue };
				let square = warp_frame(transform, effect_to_plane);
				let clears = matches!(warp, FrameWarp::Polar { .. });
				if square.is_none() && !clears {
					continue;
				}

				merge_beneath(&mut full, &mut filled, &mut beneath);

				// Where its square collapses, Polar Coordinates clears everything
				let warped = |plane: &Plane<[f32; 4]>| match &square {
					Some(square) => frame_warped(plane, &warp, square),
					None => Plane::new(plane.width, plane.height),
				};
				full = warped(&full);
				filled = filled.map(|filled| warped(&filled));
			}
			EffectOperation::Warp { .. } => {
				// The square the warp's transform places from the content's origin, at the image's corner past the margin
				let Some((warp, transform)) = warp_of(operation) else { continue };
				let rasterizer = warp_frame(transform, effect_to_plane).map(|square| WarpRasterizer::new(&warp.mesh(square.size), &square, full.width, full.height));

				merge_beneath(&mut full, &mut filled, &mut beneath);

				// Where its square collapses, it clears everything
				let warped = |plane: &Plane<[f32; 4]>| match &rasterizer {
					Some(rasterizer) => rasterizer.warped(plane),
					None => Plane::new(plane.width, plane.height),
				};
				full = warped(&full);
				filled = filled.map(|filled| warped(&filled));
			}
			EffectOperation::Ripple { .. } | EffectOperation::Wave { .. } => {
				let (Some(frame), Some((field, edge_mode))) = (&frame, DisplacementField::of(operation)) else {
					continue;
				};
				let displacer = field.displacer(frame.origin);
				let displacement = |local: DVec2, _| displacer(local);

				merge_beneath(&mut full, &mut filled, &mut beneath);
				full = displaced(&full, displacement, frame, edge_mode);
				filled = filled.map(|filled| displaced(&filled, displacement, frame, edge_mode));
			}
			EffectOperation::Displace { edge_mode, .. } => {
				let Some(frame) = &frame else { continue };
				// A map that moves nothing needn't be readable
				let maps: Option<Vec<_>> = (operation.displacement_maps().into_iter().flatten())
					.filter(|(_, movement)| *movement != DVec2::ZERO)
					.map(|(map, movement)| Some((displacement_map_sampler(map)?, movement)))
					.collect();
				let Some(maps) = maps else {
					log::warn!("Displace can't read its map in a baked raster, so it's left out there");
					continue;
				};

				// How far the maps' colors at each pixel's center move the content there, within the range the GPU renders the maps in
				let mut displacements = vec![DVec2::ZERO; full.data.len()];
				fill_rows(&mut displacements, full.width, |y, row| {
					for (x, displacement) in row.iter_mut().enumerate() {
						let point = pixels_to_content.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5));
						*displacement = (maps.iter())
							.map(|(sample_map, movement)| map_displacement(sample_map(point).map(|channel| channel.clamp(0., 1.)), *movement))
							.sum();
					}
				});

				merge_beneath(&mut full, &mut filled, &mut beneath);
				let displacement = |_, index: usize| displacements[index];
				full = displaced(&full, displacement, frame, edge_mode);
				filled = filled.map(|filled| displaced(&filled, displacement, frame, edge_mode));
			}
			EffectOperation::Pixelate { cell_size, offset } => {
				// Cells no wider than a pixel along either axis hold a pixel each, so they change nothing
				let Some(frame) = &frame else { continue };
				if cell_size * pixels_per_length.max_element() <= 1. {
					continue;
				}

				merge_beneath(&mut full, &mut filled, &mut beneath);
				full = pixelated(&full, cell_size, offset, frame);
				filled = filled.map(|filled| pixelated(&filled, cell_size, offset, frame));
			}
			EffectOperation::ColorHalftone { .. } => {
				let Some(frame) = &frame else { continue };
				let Some(screens) = HalftoneScreen::of(operation, frame) else { continue };

				// Each pixel's share of the content that the fill and the Blend Ifs left fades the printed dots, rather than printing the faded content's fainter dots
				merge_beneath(&mut full, &mut filled, &mut beneath);
				let shares = filled.as_ref().map(|filled| crate::filter_kernels::fill_shares(&full, filled));
				let unfaded = filled.map(|filled| crate::filter_kernels::at_full_coverage(&filled, &full));
				full = halftoned(&full, &screens, frame);
				filled = unfaded
					.zip(shares)
					.map(|(unfaded, shares)| crate::filter_kernels::faded_by_shares(&halftoned(&unfaded, &screens, frame), &full, &shares));
			}
			EffectOperation::Adjustment(ref adjustment) => {
				merge_beneath(&mut full, &mut filled, &mut beneath);
				full = adjust(&full, adjustment);
				filled = filled.map(|filled| adjust(&filled, adjustment));
			}
			EffectOperation::ConvolutionKernel { .. }
			| EffectOperation::Emboss { .. }
			| EffectOperation::FindEdges
			| EffectOperation::MinimumMaximum { .. }
			| EffectOperation::Sharpen { .. }
			| EffectOperation::HighPass { .. }
			| EffectOperation::Speckle { .. }
			| EffectOperation::Dissolve { .. } => {
				merge_beneath(&mut full, &mut filled, &mut beneath);
				// A filter sharpening the coverage fades the fill's result by the share of the full-strength coverage each pixel's fill left, as if the fill faded the result
				let shares = filled.as_ref().filter(|_| sharpens_coverage(operation)).map(|filled| crate::filter_kernels::fill_shares(&full, filled));
				// The fill fades the content after the filter, so the full-strength content decides which of the fill's pixels are visible
				let filtered_filled = filled.map(|filled| crate::filter_kernels::filter(filled, Some(&full), operation, pixels_to_effect));
				full = crate::filter_kernels::filter(full, None, operation, pixels_to_effect);
				filled = filtered_filled.map(|filtered| match &shares {
					Some(shares) => crate::filter_kernels::faded_by_shares(&filtered, &full, shares),
					None => filtered,
				});
			}
		}
	}

	let result = composite_layers(&layers, filled.as_ref().unwrap_or(&full), beneath.as_ref(), &full, &pieces, layer_fade.as_ref());
	let image = Image {
		width: result.width as u32,
		height: result.height as u32,
		data: result.data.into_iter().map(straight_linear_color).collect(),
	};

	// The grown image spans the margin on each side of the original's unit square
	let unit_margin = DVec2::new(margin_x as f64, margin_y as f64) / size;
	let grown_transform = transform * DAffine2::from_translation(-unit_margin) * DAffine2::from_scale(DVec2::ONE + 2. * unit_margin);

	Some((image, grown_transform))
}

/// The fraction of `margin` that grows an image of `size` to [`MAX_PIXELS_WITH_MARGIN`], or 0 if the image alone already reaches it.
fn margin_fraction_that_fits(size: DVec2, margin: DVec2) -> f64 {
	// The positive root of (width + 2 × fraction × margin width) × (height + 2 × fraction × margin height) = the limit
	let quadratic = 4. * margin.x * margin.y;
	let linear = 2. * (size.x * margin.y + size.y * margin.x);
	let constant = size.element_product() - MAX_PIXELS_WITH_MARGIN;
	if constant >= 0. || linear <= 0. {
		return 0.;
	}

	let fraction = match quadratic > 0. {
		true => (-linear + (linear * linear - 4. * quadratic * constant).sqrt()) / (2. * quadratic),
		false => -constant / linear,
	};
	fraction.clamp(0., 1.)
}

/// A color as the premultiplied, gamma-encoded channels the effects work with.
pub(crate) fn premultiplied_gamma_channels(color: Color) -> [f32; 4] {
	let [red, green, blue, alpha] = color.to_gamma_srgb_channels();
	[red * alpha, green * alpha, blue * alpha, alpha]
}

/// Premultiplied, gamma-encoded channels back as a color.
fn straight_linear_color([red, green, blue, alpha]: [f32; 4]) -> Color {
	if alpha <= 0. {
		return Color::TRANSPARENT;
	}
	Color::from_gamma_srgb_channels(red / alpha, green / alpha, blue / alpha, alpha.min(1.))
}

/// Adjusts premultiplied gamma-encoded pixels by way of their straight colors, as every renderer carries out an adjustment among an item's effects.
/// Fully transparent pixels hold no color to adjust, so they stay empty even where the adjustment would raise their alpha.
pub fn adjust_premultiplied(pixels: &mut [[f32; 4]], adjustment: &Adjustment) {
	let mut colors: Vec<Color> = pixels.iter().copied().map(straight_linear_color).collect();
	adjust_colors(adjustment, &mut colors);

	for (pixel, color) in pixels.iter_mut().zip(colors) {
		*pixel = if pixel[3] > 0. { premultiplied_gamma_channels(color) } else { [0.; 4] };
	}
}

fn adjust(plane: &Plane<[f32; 4]>, adjustment: &Adjustment) -> Plane<[f32; 4]> {
	let mut data = plane.data.clone();
	adjust_premultiplied(&mut data, adjustment);

	Plane {
		width: plane.width,
		height: plane.height,
		data,
	}
}

/// Premultiplied channels with `transfer` applied to their straight color.
pub(crate) fn transferred(transfer: fn(f32) -> f32) -> impl Fn([f32; 4]) -> [f32; 4] + Sync {
	move |[red, green, blue, alpha]| {
		if alpha <= 0. {
			return [0.; 4];
		}
		let channel = |value: f32| transfer((value / alpha).max(0.)) * alpha;
		[channel(red), channel(green), channel(blue), alpha]
	}
}

/// Blurs premultiplied gamma-encoded pixels by a kernel along each axis, in linear light if `linear`.
pub(crate) fn blur(plane: Plane<[f32; 4]>, (horizontal, vertical): (BlurKernel, BlurKernel), linear: bool) -> Plane<[f32; 4]> {
	in_light(plane, linear, |plane| plane.blurred(horizontal, vertical))
}

/// Runs `operation` on premultiplied gamma-encoded pixels, in linear light if `linear`.
fn in_light(plane: Plane<[f32; 4]>, linear: bool, operation: impl FnOnce(Plane<[f32; 4]>) -> Plane<[f32; 4]>) -> Plane<[f32; 4]> {
	match linear {
		true => operation(plane.map(transferred(srgb_to_linear))).map(transferred(linear_to_srgb)),
		false => operation(plane),
	}
}

/// The strength from 0 to 1 of a shadow or glow cast from a `silhouette`'s coverage, shaped for PSD interop: grown by the `spread` percentage
/// of its `size` (in document pixels), softened over the rest by the `technique`, then strengthened by its `range` percentage and reshaped by its `contour`.
fn cast(silhouette: Plane<f32>, size: f64, spread: f64, technique: GlowTechnique, range: f64, contour: &TransferCurve, pixels_per_length: DVec2) -> Plane<f32> {
	shaped(cast_strength(silhouette, size, spread, technique, pixels_per_length), range, contour)
}

/// The strength from 0 to 1 of a shadow or glow cast from a `silhouette`'s coverage before its range and contour shape it, as [`cast`] describes.
fn cast_strength(silhouette: Plane<f32>, size: f64, spread: f64, technique: GlowTechnique, pixels_per_length: DVec2) -> Plane<f32> {
	// Straight-line distances can't stretch along one axis, so an image scaled unevenly measures them by the mean of its two scales
	let mean_scale = (pixels_per_length.x * pixels_per_length.y).sqrt();
	let (grow, tent) = grow_and_tent(size, spread);

	match technique {
		GlowTechnique::Softer => {
			let grown = match grow * mean_scale >= NEGLIGIBLE_LENGTH {
				true => silhouette.grown(grow * mean_scale),
				false => silhouette,
			};
			let radius = tent * pixels_per_length;
			match radius.max_element() >= NEGLIGIBLE_LENGTH {
				true => grown.blurred(BlurKernel::Tent { radius: radius.x }, BlurKernel::Tent { radius: radius.y }),
				false => grown,
			}
		}
		GlowTechnique::Precise => {
			let grow_pixels = (grow * mean_scale) as f32;
			let to_content = silhouette.distances_to_silhouette(((size + 1.) * mean_scale).max(grow * mean_scale + 3.));

			// Within the grown shape, the falloff measures how far it lies in from the grown shape's edge, which at the content's inner corners is farther than the grow.
			// Each pixel up to 3 past the grown edge, a band any path in from farther crosses, seeds that measure with how far short of the edge it lies, so the edge falls between pixels.
			let distances = match grow_pixels >= NEGLIGIBLE_LENGTH as f32 {
				true => {
					let past_grown = to_content.map(|distance| match distance > grow_pixels && distance <= grow_pixels + 3. {
						true => grow_pixels - distance,
						false => f32::INFINITY,
					});
					let within_grown = past_grown.distances_through_seeds(grow * mean_scale + 1.);
					to_content.zip(&within_grown, |to_content, within_grown| match to_content > grow_pixels {
						true => to_content,
						false => grow_pixels - within_grown,
					})
				}
				false => to_content,
			};
			distances.map(|distance| precise_falloff(distance as f64 / mean_scale, grow, size) as f32)
		}
	}
}

/// The `strength` from 0 to 1 at each pixel, strengthened by the `range` percentage and reshaped by the `contour`.
fn shaped(strength: Plane<f32>, range: f64, contour: &TransferCurve) -> Plane<f32> {
	if range >= 100. && contour.is_identity() {
		return strength;
	}
	let contour = contour.evaluator();
	strength.map(|strength| shape_strength(strength as f64, range, &|value| contour.evaluate(value)) as f32)
}

/// The premultiplied color a glow filled with `paint` paints at each pixel, from its `strength` after range and contour and its `raw` strength before them, held under its fade if it `fades`.
/// A `grain` roughens it as [`GlowFill::grained_color_at`] describes, where it reaches. O(width × height × samples per pixel).
fn glow_tint(paint: &GlowFill, strength: &Plane<f32>, raw: &Plane<f32>, fades: bool, grain: Option<&styles::GlowGrain>) -> Plane<[f32; 4]> {
	let mut tinted = Plane::<[f32; 4]>::new(strength.width, strength.height);
	fill_rows(&mut tinted.data, strength.width, |y, row| {
		for (x, pixel) in row.iter_mut().enumerate() {
			let index = y * strength.width + x;
			let (strength, raw) = (strength.data[index] as f64, raw.data[index] as f64);
			let color = match grain.and_then(|grain| Some((grain, grain.samples([x, y], index)?))) {
				Some((grain, (samples, count))) => paint.grained_color_at(strength, raw, fades, grain.amounts, &samples[..count], grain.sampling.deviation_scale),
				None => paint.color_at(strength, raw, fades),
			};
			*pixel = premultiplied_gamma_channels(color);
		}
	});
	tinted
}

/// A silhouette's coverage tinted `color`.
fn tinted(coverage: &Plane<f32>, color: Color) -> Plane<[f32; 4]> {
	let color = premultiplied_gamma_channels(color);
	coverage.map(|coverage| color.map(|channel| channel * coverage))
}

/// A tinted image of what lies beneath, hidden behind the full-strength content where the content covers it as strongly as `fill`, times the Blend If weight if any fades it.
fn knocked_out(tinted: Plane<[f32; 4]>, full_content: &Plane<[f32; 4]>, fill: f32, blend_if_weight: Option<&Plane<f32>>) -> Plane<[f32; 4]> {
	if fill >= 1. && blend_if_weight.is_none() {
		return tinted;
	}

	// The faded content shows what's beneath through 1 - fill × alpha of it, of which only 1 - alpha may show this
	let covering = match blend_if_weight {
		Some(weight) => full_content.zip(weight, |content, weight| [content[3], weight * fill, 0., 0.]),
		None => full_content.map(|content| [content[3], fill, 0., 0.]),
	};
	tinted.zip(&covering, |tinted, [alpha, fill, ..]| {
		let shown = (1. - alpha) / (1. - fill * alpha).max(f32::EPSILON);
		tinted.map(|channel| channel * shown)
	})
}

/// How strongly Blend If's `ranges` show each pixel of a premultiplied gamma-encoded `image`, by its straight color.
fn blend_if_weights(image: &Plane<[f32; 4]>, ranges: &ChannelRanges) -> Plane<f32> {
	image.map(|[red, green, blue, alpha]| {
		let straight = if alpha > 0. { [red, green, blue].map(|channel| (channel / alpha) as f64) } else { [0.; 3] };
		ranges.weight(straight) as f32
	})
}

/// Places a tinted image beneath the content: as the layered `piece` if it names one, or else stacked over what lies `beneath` the content so far.
fn place_beneath(pieces: &mut HashMap<EffectCapture, Plane<[f32; 4]>>, piece: Option<EffectCapture>, beneath: &mut Option<Plane<[f32; 4]>>, tinted: Plane<[f32; 4]>) {
	match piece {
		Some(piece) => {
			pieces.insert(piece, tinted);
		}
		None => *beneath = Some(stack_over(beneath.take(), tinted)),
	}
}

/// Places a premultiplied `tinted` image within the content: as the layered `piece` if it names one, or else over the content's images, mixed with its colors by the blend mode.
fn place_within(
	pieces: &mut HashMap<EffectCapture, Plane<[f32; 4]>>,
	piece: Option<EffectCapture>,
	full: &mut Plane<[f32; 4]>,
	filled: &mut Option<Plane<[f32; 4]>>,
	tinted: Plane<[f32; 4]>,
	blend_mode: BlendMode,
) {
	match piece {
		Some(piece) => {
			pieces.insert(piece, tinted);
		}
		None => {
			*filled = filled.take().map(|filled| composite_in_share(&filled, &tinted, full, blend_mode, SharePart::Whole));
			*full = composite_in_share(full, &tinted, full, blend_mode, SharePart::Whole);
		}
	}
}

/// The `upper` image stacked over the `stack`, if there is one.
fn stack_over(stack: Option<Plane<[f32; 4]>>, upper: Plane<[f32; 4]>) -> Plane<[f32; 4]> {
	match stack {
		Some(stack) => composite_beneath(&upper, &stack),
		None => upper,
	}
}

/// The `layers` drawn over nothing, from the content's image with its flattened effects, the shadows and glows flattened `beneath` it, and the layered `pieces`.
/// The content's layer is finished first, since the knockouts and the parts showing through its fill read its alpha.
/// Each layer then stacks its parts, fades by the trailing masks' `fade` if there is one, and blends by its mode onto the layers before it.
fn composite_layers(
	layers: &EffectLayers,
	content_image: &Plane<[f32; 4]>,
	beneath: Option<&Plane<[f32; 4]>>,
	full_content: &Plane<[f32; 4]>,
	pieces: &HashMap<EffectCapture, Plane<[f32; 4]>>,
	fade: Option<&Plane<f32>>,
) -> Plane<[f32; 4]> {
	// Drawn over nothing, the item's opacity applies afterward to the whole image
	const OPACITY: f32 = 1.;

	let content_layer = layers.content_layer();
	let mut content = content_image.clone();
	for piece in content_layer.into_iter().flat_map(|layer| &layers.layers[layer].parts).filter_map(|part| match part {
		LayerPart::Piece(piece) => Some(piece),
		LayerPart::Content => None,
	}) {
		let Some(tinted) = pieces.get(&piece.capture) else { continue };
		let part = match piece.place {
			PiecePlace::Within => SharePart::Whole,
			PiecePlace::IntoContent { over: false } => SharePart::IntoContent,
			PiecePlace::IntoContent { over: true } => SharePart::IntoContentBeneathPartOver { opacity: OPACITY, fade },
			PiecePlace::Beneath | PiecePlace::Through { .. } | PiecePlace::Backdrop => continue,
		};
		content = composite_in_share(&content, tinted, full_content, piece.blend_mode, part);
	}

	let mut result: Option<Plane<[f32; 4]>> = None;
	for (index, layer) in layers.layers.iter().enumerate() {
		let holds_content = Some(index) == content_layer;
		let mut stack = beneath.filter(|_| holds_content).cloned();

		for part in &layer.parts {
			let LayerPart::Piece(piece) = part else { continue };
			let Some(tinted) = pieces.get(&piece.capture) else { continue };

			let upper = match piece.place {
				PiecePlace::Beneath if piece.knocks_out => {
					let cover_fade = fade.filter(|_| layers.masks_fade_knockout_cover(piece.capture));
					knocked_out_by_layer(tinted, full_content, &content, layers.knockout_cover(piece.capture, OPACITY), cover_fade)
				}
				PiecePlace::Beneath => tinted.clone(),
				PiecePlace::Within if !holds_content => tinted.zip(full_content, |tinted, content| tinted.map(|channel| channel * content[3])),
				PiecePlace::Through { .. } => tinted.zip(&through_shares(full_content, &content, OPACITY, fade), |tinted, share| tinted.map(|channel| channel * share)),
				// What lies beneath, for a backdrop the image doesn't have
				PiecePlace::Within | PiecePlace::IntoContent { .. } | PiecePlace::Backdrop => continue,
			};
			stack = Some(stack_over(stack, upper));
		}

		let image = if holds_content { Some(stack_over(stack.take(), content.clone())) } else { stack };
		let Some(image) = image else { continue };
		let image = match fade {
			Some(fade) => masked(&image, fade),
			None => image,
		};
		result = Some(match result {
			Some(below) => blend_layer(&image, &below, layer.blend_mode),
			None => image,
		});
	}

	result.unwrap_or(content)
}

/// How a part of an interior piece composites within the content's share of each pixel.
#[derive(Clone, Copy)]
enum SharePart<'a> {
	/// The whole piece, blending with the content's colors as far as they show and painting plainly where the fill lets nothing show.
	Whole,
	/// The part blending with the content's colors, which leaves the content's alpha as it is.
	IntoContent,
	/// That part for a piece whose part over the content takes the share through its fill, at the `opacity` the `fade` leaves, leaving this the rest.
	IntoContentBeneathPartOver { opacity: f32, fade: Option<&'a Plane<f32>> },
}

/// The image with a premultiplied `tinted` part of an interior piece composited within the full-strength content's share of each pixel, mixed with the image's own colors by the blend mode in gamma.
/// For PSD interop, interior pieces stack inside the share as layers over nothing would, and the share then scales the stack. O(width × height).
fn composite_in_share(image: &Plane<[f32; 4]>, tinted: &Plane<[f32; 4]>, full_content: &Plane<[f32; 4]>, blend_mode: BlendMode, part: SharePart) -> Plane<[f32; 4]> {
	let mut result = Plane::<[f32; 4]>::new(image.width, image.height);
	fill_rows(&mut result.data, image.width, |y, row| {
		for (x, composited) in row.iter_mut().enumerate() {
			let index = y * image.width + x;
			let (pixel, paint, share) = (image.data[index], tinted.data[index], full_content.data[index][3]);
			let (strength, alpha) = (paint[3], pixel[3]);
			if strength <= 0. {
				*composited = pixel;
				continue;
			}

			// The paint blended with the image's own straight color, weighted by how much of the share the image covers
			let color = [0, 1, 2].map(|channel| paint[channel] / strength);
			let blended = match alpha > 0. {
				true => blend_gamma([0, 1, 2].map(|channel| pixel[channel] / alpha), color, blend_mode).map(|channel| channel * alpha),
				false => [0.; 3],
			};

			let (strength, plain) = match part {
				SharePart::Whole => (strength, share - alpha),
				SharePart::IntoContent => (strength, 0.),
				SharePart::IntoContentBeneathPartOver { opacity, fade } => {
					let opacity = faded_opacity(opacity, fade, index);
					(strength * (1. - opacity * through_share(share, alpha, opacity)), 0.)
				}
			};
			let [red, green, blue] = std::array::from_fn(|channel| (1. - strength) * pixel[channel] + strength * (plain * color[channel] + blended[channel]));
			*composited = [red, green, blue, alpha + strength * plain];
		}
	});
	result
}

/// The share of a pixel within the content of full-strength alpha `share` that what lies beneath shows through, given the content's layer's alpha, drawn at `opacity`.
fn through_share(share: f32, layer_alpha: f32, opacity: f32) -> f32 {
	let shown = 1. - opacity * layer_alpha;
	if shown > f32::EPSILON { ((share - layer_alpha) / shown).clamp(0., 1.) } else { 0. }
}

/// The `opacity` that the trailing masks' `fade` leaves at the pixel at `index`.
fn faded_opacity(opacity: f32, fade: Option<&Plane<f32>>, index: usize) -> f32 {
	opacity * fade.map_or(1., |fade| fade.data[index])
}

/// The share [`through_share`] gives at each pixel of the content and its finished layer, by [`faded_opacity`].
fn through_shares(full_content: &Plane<[f32; 4]>, content_layer: &Plane<[f32; 4]>, opacity: f32, fade: Option<&Plane<f32>>) -> Plane<f32> {
	let mut shares = Plane::<f32>::new(full_content.width, full_content.height);
	fill_rows(&mut shares.data, full_content.width, |y, row| {
		for (x, share) in row.iter_mut().enumerate() {
			let index = y * full_content.width + x;
			*share = through_share(full_content.data[index][3], content_layer.data[index][3], faded_opacity(opacity, fade, index));
		}
	});
	shares
}

/// A tinted image of what lies beneath, hidden behind the full-strength content where its finished layer covers it, at the faded `cover` times its alpha.
fn knocked_out_by_layer(tinted: &Plane<[f32; 4]>, full_content: &Plane<[f32; 4]>, content_layer: &Plane<[f32; 4]>, cover: f32, fade: Option<&Plane<f32>>) -> Plane<[f32; 4]> {
	let mut knocked_out = Plane::<[f32; 4]>::new(tinted.width, tinted.height);
	fill_rows(&mut knocked_out.data, tinted.width, |y, row| {
		for (x, pixel) in row.iter_mut().enumerate() {
			let index = y * tinted.width + x;
			let covered = faded_opacity(cover, fade, index) * content_layer.data[index][3];
			let shown = ((1. - full_content.data[index][3]) / (1. - covered).max(f32::EPSILON)).min(1.);

			*pixel = tinted.data[index].map(|channel| channel * shown);
		}
	});
	knocked_out
}

/// Places what lies `beneath` under the full-strength content and the faded fill, so a pixel filter after it (a blur, an adjustment, a mask, or a feather) processes them together.
fn merge_beneath(full: &mut Plane<[f32; 4]>, filled: &mut Option<Plane<[f32; 4]>>, beneath: &mut Option<Plane<[f32; 4]>>) {
	let Some(beneath) = beneath.take() else { return };

	*filled = filled.take().map(|filled| composite_beneath(&filled, &beneath));
	*full = composite_beneath(full, &beneath);
}

/// The image with the shadows and glows `beneath` placed under it.
fn composite_beneath(image: &Plane<[f32; 4]>, beneath: &Plane<[f32; 4]>) -> Plane<[f32; 4]> {
	image.zip(beneath, |image, beneath| std::array::from_fn(|channel| image[channel] + beneath[channel] * (1. - image[3])))
}

/// A bevel's height over the `style`'s slopes `size` pixels wide, shaped by the `technique`, from -0.5 at their foot to 0.5 at their top, with how many pixels they rise.
/// It's centered on the edge, where the GPU's matching half floats are finest. Smooth slopes are a tent blur of the silhouette, and chiseled ones rise evenly with the distance from its edge.
fn bevel_height(silhouette: &Plane<f32>, style: BevelStyle, technique: BevelTechnique, size: f64) -> (Plane<f32>, f64) {
	// Embossed slopes span half the size on each side of the edge
	let span = match style {
		BevelStyle::InnerBevel | BevelStyle::OuterBevel => size,
		BevelStyle::Emboss | BevelStyle::PillowEmboss => size / 2.,
	};

	// Slopes too narrow to see leave a flat surface, of the coverage less a half, which only a gloss contour shades
	if span < NEGLIGIBLE_LENGTH {
		return (silhouette.map(|alpha| alpha - 0.5), 0.);
	}

	match technique {
		BevelTechnique::Smooth => {
			let (_, tent) = grow_and_tent(span, 0.);
			(silhouette.map(|alpha| alpha - 0.5).blurred(BlurKernel::Tent { radius: tent }, BlurKernel::Tent { radius: tent }), span)
		}
		BevelTechnique::ChiselHard | BevelTechnique::ChiselSoft => {
			// For PSD interop, the slope continues through the edge from 0 at the first pixel outside, and levels off a pixel past its span having risen half the span.
			// The height spans only the part across the edge the style lights.
			let near = if technique == BevelTechnique::ChiselSoft { 3. } else { 2. };
			let (low, high) = match style {
				BevelStyle::InnerBevel => (-near, span + 1.),
				BevelStyle::OuterBevel => (-span - 1., near),
				BevelStyle::Emboss | BevelStyle::PillowEmboss => (-span - 1., span + 1.),
			};

			let field = match technique {
				// For PSD interop, a soft chisel measures from a slope-limited matte, where a pixel's coverage away from half gives its distance across the edge a head start scaled to span the slope
				BevelTechnique::ChiselSoft => {
					let reach = (span + 1.) as f32;
					let matte = silhouette.map(|alpha| (alpha - 0.5) * 2. * reach);
					let inward = matte.map(|matte| matte.max(0.)).distances_through_seeds(high + 1.);
					let outward = matte.map(|matte| (-matte).max(0.)).distances_through_seeds(-low + 1.);
					inward.zip(&outward, |inward, outward| inward - outward)
				}
				_ => {
					let inward = silhouette.map(|alpha| 1. - alpha).distances_to_silhouette(high + 1.);
					let outward = silhouette.distances_to_silhouette(-low + 1.);
					inward.zip(&outward, |inward, outward| (inward - 0.5).max(0.) - (outward - 0.5).max(0.) + 0.5)
				}
			};

			// The slopes run from their foot a pixel past their span outside to their top a pixel past it inside
			let (low, high, reach) = (low as f32, high as f32, (span + 1.) as f32);
			let height = field.map(|field| field.clamp(low, high) / (2. * reach));
			(height, span)
		}
	}
}

/// The color of the operation's drawn paint (the first, for one drawing several) at each pixel's center in an image `width` by `height`, which is the image of `size` pixels that `transform` places grown by `margin` on each side.
/// A paint following the content is placed with it. `None` if the operation has no paint the CPU can draw.
fn drawn_paint_colors(operation: &EffectOperation, transform: DAffine2, size: DVec2, (margin_x, margin_y): (usize, usize), width: usize, height: usize) -> Option<Vec<Color>> {
	let paint = operation.drawn_paints().next()?;
	let placement = match operation.drawn_paint_follows_content() {
		true => transform,
		false => DAffine2::IDENTITY,
	};
	if !placement.matrix2.determinant().is_normal() {
		return None;
	}

	// TODO: The CPU can't draw vector, text, GPU image, or effected group paints, so pixel-reading nodes get their content unmasked, unpainted, untextured, or unblurred.
	// Fix by porting this baking's callers to read Vello's renders back to the CPU, then deleting this baking.
	let Some(sample_paint) = paint_sampler(paint) else {
		log::warn!("An effect's paint is left out of the pixels, since only the renderers can draw a graphic of its kind");
		return None;
	};

	// The paint at each pixel's center, in the space the paint is placed in
	let pixels_to_placement = placement.inverse() * transform * DAffine2::from_scale(size.recip()) * DAffine2::from_translation(-DVec2::new(margin_x as f64, margin_y as f64));
	let mut colors = vec![Color::TRANSPARENT; width * height];
	fill_rows(&mut colors, width, |y, row| {
		for (x, color) in row.iter_mut().enumerate() {
			*color = sample_paint(pixels_to_placement.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5)));
		}
	});
	Some(colors)
}

/// Samples the paint's color at points in the space its placement maps into, faded by its opacity, for the paints the CPU can draw: colors, images, generators, gradients, and those nested in a placement of their own.
/// The paint's own adjustments are carried out first, and an image's own effects too.
fn paint_sampler(paint: &Graphic) -> Option<Box<dyn Fn(DVec2) -> Color + Sync + '_>> {
	let inverse = |placement: DAffine2| (placement.matrix2.determinant() != 0.).then(|| placement.inverse());
	let faded = |color: Color, opacity: f32| color.with_alpha(color.a() * opacity);

	match paint {
		Graphic::Color(item) => {
			// The fill fades the color beneath its paint overlays, which paint over it at full strength, as the renderers fill an endless color
			let opacity = item.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.) as f32;
			let fill = item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) as f32;
			let effects = item.attribute::<Effects>(ATTR_EFFECTS);
			let (adjustments, blend_ifs) = (effects.map(adjustments).unwrap_or_default(), effects.map(content_blend_ifs).unwrap_or_default());
			let color = filled_color_with_blend_ifs(*item.element(), &adjustments, &blend_ifs, fill);
			Some(Box::new(move |_| faded(color, opacity)))
		}
		Graphic::RasterCPU(item) => {
			let (sample, opacity) = evaluated_image_sampler(item)?;
			Some(Box::new(move |point| faded(sample(point), opacity)))
		}
		Graphic::Generator(item) => {
			let opacity = paint_opacity(item);
			let to_pattern = inverse(item.attribute_cloned_or_default(ATTR_TRANSFORM))?;
			let sample = pattern_sampler(&GeneratorPattern::of_item(item)?);
			Some(Box::new(move |point| faded(sample(to_pattern.transform_point2(point)), opacity)))
		}
		Graphic::Gradient(item) => {
			let opacity = paint_opacity(item);
			let item = evaluate_gradient_effects(item.clone());
			let position = gradient_position(&item)?;
			let evaluator = item.element().evaluator(GradientSettings::from_item_attributes(&item));
			let spread = evaluator.settings().spread;
			Some(Box::new(move |point| {
				let color = position(point).map_or(Color::TRANSPARENT, |position| evaluator.evaluate(spread_position(position, spread)));
				faded(color, opacity)
			}))
		}
		Graphic::Graphic(item) => nested_sampler(item.element(), &|key| item.attributes().get_any(key)),
		Graphic::GraphicList(list) => {
			let stacked = stacked_sampler(list, |element, attribute| {
				let sample = nested_sampler(element, attribute)?;
				Some(Box::new(move |point| premultiplied_gamma_channels(sample(point))))
			})?;
			Some(Box::new(move |point| straight_linear_color(stacked(point))))
		}
		_ => None,
	}
}

/// Samples a graphic nested within an envelope, with the `attribute` lookup giving its placement and opacity, or `None` if the envelope holds effects that change something, which only the renderers can carry out on everything within it.
fn nested_sampler<'a>(element: &'a Graphic, attribute: &dyn Fn(&str) -> Option<&'a dyn std::any::Any>) -> Option<Box<dyn Fn(DVec2) -> Color + Sync + 'a>> {
	let (to_nested, opacity) = nested_placement(attribute)?;
	let sample = paint_sampler(element)?;
	Some(Box::new(move |point| {
		let color = sample(to_nested.transform_point2(point));
		color.with_alpha(color.a() * opacity)
	}))
}

/// The transform into the space of a graphic nested within an envelope and the opacity fading it, from the `attribute` lookup, or `None` if the envelope holds effects that change something (the renderers leave out the rest).
fn nested_placement<'a>(attribute: &dyn Fn(&str) -> Option<&'a dyn std::any::Any>) -> Option<(DAffine2, f32)> {
	let read = |key: &str| attribute(key).and_then(|value| value.downcast_ref::<f64>()).copied().unwrap_or(1.);
	let effects = attribute(ATTR_EFFECTS).and_then(|value| value.downcast_ref::<Effects>());
	if effects.is_some_and(|effects| !effects.change_nothing()) {
		return None;
	}

	let placement = attribute(ATTR_TRANSFORM).and_then(|value| value.downcast_ref::<DAffine2>()).copied().unwrap_or_default();
	let to_nested = (placement.matrix2.determinant() != 0.).then(|| placement.inverse())?;
	Some((to_nested, (read(ATTR_OPACITY) * read(ATTR_OPACITY_FILL)) as f32))
}

/// Samples each graphic of the `list` over those before it as premultiplied gamma-encoded channels, with `nested` sampling each one given its attribute lookup.
/// `None` if one blends by a mode other than Normal, which only the renderers can mix.
fn stacked_sampler<'a>(
	list: &'a List<Graphic>,
	nested: impl Fn(&'a Graphic, &dyn Fn(&str) -> Option<&'a dyn std::any::Any>) -> Option<Box<dyn Fn(DVec2) -> [f32; 4] + Sync + 'a>>,
) -> Option<impl Fn(DVec2) -> [f32; 4] + Sync + 'a> {
	let samplers = (0..list.len())
		.map(|index| {
			let attribute = |key: &str| list.attribute_any(key, index);
			let normal = attribute(ATTR_BLEND_MODE)
				.and_then(|blend_mode| blend_mode.downcast_ref::<BlendMode>())
				.is_none_or(|&blend_mode| blend_mode == BlendMode::Normal);
			normal.then(|| nested(list.element(index)?, &attribute)).flatten()
		})
		.collect::<Option<Vec<_>>>()?;

	Some(move |point| {
		samplers.iter().fold([0.; 4], |beneath: [f32; 4], sampler| {
			let over = sampler(point);
			std::array::from_fn(|channel| over[channel] + beneath[channel] * (1. - over[3]))
		})
	})
}

/// The alpha multiplier an item's opacity attributes apply when it serves as a paint.
fn paint_opacity<T>(item: &Item<T>) -> f32 {
	(item.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.) * item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.)) as f32
}

/// Samples the image with its own effects carried out, unfaded, at points in the space its placement maps into, with the opacity left to fade it.
fn evaluated_image_sampler(item: &Item<Raster<CPU>>) -> Option<(impl Fn(DVec2) -> Color + Sync, f32)> {
	// Carrying out an image's effects fades it by its fill, which they take from it, so its opacity is found after
	let item = evaluate_raster_effects(item.clone());
	let opacity = paint_opacity(&item);

	let placement: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	if placement.matrix2.determinant() == 0. {
		return None;
	}
	let to_pixels = DAffine2::from_scale(DVec2::new(item.element().width as f64, item.element().height as f64)) * placement.inverse();

	Some((move |point| sample_bilinear_gamma(item.element(), to_pixels.transform_point2(point)), opacity))
}

/// The `opacity` rounded to 8 bits, as a layer the GPU draws in holds it.
fn layer_opacity(opacity: f32) -> f32 {
	(opacity.clamp(0., 1.) * 255.).round() / 255.
}

/// The image's color at a point in its pixels, interpolated between the four pixels nearest it on their premultiplied gamma-encoded channels as the GPU samples a texture, or transparent outside the image.
fn sample_bilinear_gamma(image: &Image<Color>, point: DVec2) -> Color {
	let size = DVec2::new(image.width as f64, image.height as f64);
	if !(point.cmpge(DVec2::ZERO).all() && point.cmplt(size).all()) {
		return Color::TRANSPARENT;
	}

	let point = point.clamp(DVec2::splat(0.5), size - 0.5);
	let corner = (point - 0.5).floor();
	let fraction = (point - 0.5 - corner).as_vec2();

	let channels_at = |offset_x: i64, offset_y: i64| {
		let (x, y) = (corner.x as i64 + offset_x, corner.y as i64 + offset_y);
		let pixel = (x < image.width as i64 && y < image.height as i64)
			.then(|| image.data.get((y * image.width as i64 + x) as usize))
			.flatten();
		pixel.map_or([0.; 4], |&pixel| premultiplied_gamma_channels(pixel))
	};
	let lerp = |a: [f32; 4], b: [f32; 4], t: f32| std::array::from_fn::<f32, 4, _>(|channel| a[channel] + (b[channel] - a[channel]) * t);

	let top = lerp(channels_at(0, 0), channels_at(1, 0), fraction.x);
	let bottom = lerp(channels_at(0, 1), channels_at(1, 1), fraction.x);
	straight_linear_color(lerp(top, bottom, fraction.y))
}

/// What a displacement map draws at each point of the content's space, as premultiplied gamma-encoded channels the way the GPU draws it, or `None` for a map the CPU can't draw.
/// Images interpolate between their pixels' gamma-encoded colors premultiplied in 8 bits and are transparent past their edges, gradients interpolate in gamma between the samples the GPU draws them from, and colors fill from their 8-bit channels.
/// Images, gradients, colors, groups, and lists each fade by their opacity rounded to 8 bits, as the layer the GPU draws each in holds it.
fn displacement_map_sampler(map: &Graphic) -> Option<Box<dyn Fn(DVec2) -> [f32; 4] + Sync + '_>> {
	match map {
		// A map drawing nothing, like an unwired one, is transparent throughout
		_ if map.draws_nothing() => Some(Box::new(|_| [0.; 4])),
		Graphic::RasterCPU(item) => {
			// The image takes its own adjustments and opacity into its pixels, as the GPU draws it
			let Some((image, opacity)) = adjusted_map_raster(item) else {
				// Its other effects are carried out where it's placed
				let (sample, opacity) = evaluated_image_sampler(item)?;
				let opacity = layer_opacity(opacity);
				return Some(Box::new(move |point| premultiplied_gamma_channels(sample(point)).map(|channel| channel * opacity)));
			};
			let opacity = layer_opacity(opacity);
			let to_pixels = item.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM) * DAffine2::from_scale(DVec2::new(image.width as f64, image.height as f64).recip());
			let to_pixels = (to_pixels.matrix2.determinant() != 0.).then(|| to_pixels.inverse())?;

			Some(Box::new(move |point| sample_gamma(&image, to_pixels.transform_point2(point)).map(|channel| channel * opacity)))
		}
		Graphic::Gradient(item) => {
			// The GPU fades a gradient by its fill in the layer of its opacity, unless effects act on the ramp the fill fades
			let effects = item.attribute::<Effects>(ATTR_EFFECTS).filter(|effects| !effects.change_nothing());
			let (adjustments, blend_ifs) = (effects.map(adjustments).unwrap_or_default(), effects.map(content_blend_ifs).unwrap_or_default());
			let opacity = item.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.) as f32;
			let fill = item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) as f32;
			let settings = GradientSettings::from_item_attributes(item);
			let (gradient, settings, opacity) = match adjusted_gradient_with_blend_ifs(item.element(), settings, &adjustments, &blend_ifs, fill) {
				Some((adjusted, adjusted_settings)) => (std::borrow::Cow::Owned(adjusted), adjusted_settings, opacity),
				None => (std::borrow::Cow::Borrowed(item.element()), settings, opacity * fill),
			};
			let opacity = layer_opacity(opacity);
			let position = gradient_position(item)?;
			let samples = gradient.interpolated_samples(settings);

			Some(Box::new(move |point| {
				let color = position(point).map_or(Color::TRANSPARENT, |position| {
					drawn_gradient_color(&samples, settings.spread, spread_position(position, settings.spread))
				});
				premultiplied_gamma_channels(color).map(|channel| channel * opacity)
			}))
		}
		Graphic::Color(item) => {
			// The GPU fills a solid color from 8-bit channels in a layer of its opacity, which the fill fades too unless effects act on the faded color
			let effects = item.attribute::<Effects>(ATTR_EFFECTS).filter(|effects| !effects.change_nothing());
			let (adjustments, blend_ifs) = (effects.map(adjustments).unwrap_or_default(), effects.map(content_blend_ifs).unwrap_or_default());
			let fill = item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.) as f32;
			let (color, opacity) = match adjustments.is_empty() && blend_ifs.is_empty() {
				true => (*item.element(), paint_opacity(item)),
				false => (
					filled_color_with_blend_ifs(*item.element(), &adjustments, &blend_ifs, fill),
					item.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.) as f32,
				),
			};
			let (color, opacity) = (core_types::color::SRGBA8::from(color), layer_opacity(opacity));

			let alpha = color.alpha as f32 / 255.;
			let channels = [color.red, color.green, color.blue, u8::MAX].map(|channel| (channel as f32 * alpha).round() / 255. * opacity);
			Some(Box::new(move |_| channels))
		}
		Graphic::Graphic(item) => nested_map_sampler(item.element(), &|key| item.attributes().get_any(key)),
		Graphic::GraphicList(list) => Some(Box::new(stacked_sampler(list, nested_map_sampler)?)),
		_ => {
			let sample = paint_sampler(map)?;
			Some(Box::new(move |point| premultiplied_gamma_channels(sample(point))))
		}
	}
}

/// Samples a graphic nested within an envelope as a displacement map, as [`nested_sampler`] does as a paint, faded by its opacity rounded to 8 bits.
fn nested_map_sampler<'a>(element: &'a Graphic, attribute: &dyn Fn(&str) -> Option<&'a dyn std::any::Any>) -> Option<Box<dyn Fn(DVec2) -> [f32; 4] + Sync + 'a>> {
	let (to_nested, opacity) = nested_placement(attribute)?;
	let opacity = layer_opacity(opacity);
	let sample = displacement_map_sampler(element)?;
	Some(Box::new(move |point| sample(to_nested.transform_point2(point)).map(|channel| channel * opacity)))
}

/// An image's premultiplied gamma-encoded channels at a point in pixel coordinates, interpolated between its four nearest pixels' colors premultiplied in 8 bits as the GPU draws it.
/// Its edge pixels reach out to its edges, past which it's transparent.
fn sample_gamma(image: &Image<Color>, point: DVec2) -> [f32; 4] {
	let size = DVec2::new(image.width as f64, image.height as f64);
	let inside = point.cmpge(DVec2::ZERO).all() && point.cmplt(size).all();
	if image.width == 0 || image.height == 0 || !inside {
		return [0.; 4];
	}

	let point = point.clamp(DVec2::splat(0.5), size - 0.5);
	let corner = (point - 0.5).floor();
	let fraction = (point - 0.5 - corner).as_vec2();
	let pixel = |offset_x: i64, offset_y: i64| {
		let x = (corner.x as i64 + offset_x).min(image.width as i64 - 1);
		let y = (corner.y as i64 + offset_y).min(image.height as i64 - 1);
		let [red, green, blue, alpha] = image.data[(y * image.width as i64 + x) as usize]
			.to_gamma_srgb_channels()
			.map(|channel| (channel.clamp(0., 1.) * 255.).round());
		let premultiplied = |level: f32| (level * alpha / 255.).round() / 255.;
		[premultiplied(red), premultiplied(green), premultiplied(blue), alpha / 255.]
	};
	let lerp = |a: [f32; 4], b: [f32; 4], t: f32| std::array::from_fn(|channel| a[channel] + (b[channel] - a[channel]) * t);

	let top = lerp(pixel(0, 0), pixel(1, 0), fraction.x);
	let bottom = lerp(pixel(0, 1), pixel(1, 1), fraction.x);
	lerp(top, bottom, fraction.y)
}

/// A gradient's color at `position` along it as the GPU draws it: interpolated in gamma between the `samples` it's drawn from, with the `spread` past its ends.
fn drawn_gradient_color(samples: &[(f64, Color, Option<f64>)], spread: GradientSpread, position: f64) -> Color {
	let position = match spread {
		GradientSpread::Pad => position.clamp(0., 1.),
		GradientSpread::Repeat => position - position.floor(),
		GradientSpread::Reflect => 1. - ((position.rem_euclid(2.)) - 1.).abs(),
		GradientSpread::Clear if !(0. ..=1.).contains(&position) => return Color::TRANSPARENT,
		GradientSpread::Clear => position,
	};

	// A gradient without stops paints black
	let Some(&(_, first, _)) = samples.first() else { return Color::BLACK };
	let after = samples.partition_point(|&(sample_position, ..)| sample_position <= position);
	match (after.checked_sub(1).map(|before| samples[before]), samples.get(after)) {
		(Some((start, from, _)), Some(&(end, to, _))) if end > start => from.lerp_gamma_srgb(&to, ((position - start) / (end - start)) as f32),
		(Some((_, from, _)), _) => from,
		(None, _) => first,
	}
}

/// How far along the gradient each point lies, or `None` where it's unpainted, or no function where its placement collapses a form.
/// A solid end stop's color is that end's infinite position, which [`spread_position`] keeps on that end under every spread.
fn gradient_position(item: &Item<Gradient>) -> Option<Box<dyn Fn(DVec2) -> Option<f64> + Sync>> {
	let placement: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
	let shape = GradientShape::new(
		item.attribute_cloned_or_default(ATTR_GRADIENT_START_CURVATURE),
		item.attribute_cloned_or_default(ATTR_GRADIENT_END_CURVATURE),
		item.attribute_cloned_or_default(ATTR_GRADIENT_MODEL),
		item.attribute_cloned_or_default(ATTR_GRADIENT_DIRECTION),
		placement,
	);
	let to_unit = (placement.matrix2.determinant() != 0.).then(|| placement.inverse());

	match shape {
		// Measured along the line across the bands, which stay parallel to the placement's sheared y axis as the renderers draw them
		GradientShape::Linear => {
			let axis = placement.matrix2.x_axis;
			let line = axis.try_project_onto(placement.matrix2.y_axis.perp()).unwrap_or(axis);
			let origin = placement.translation;
			(line.length_squared() > 0.).then(|| Box::new(move |point: DVec2| Some((point - origin).dot(line) / line.length_squared())) as Box<dyn Fn(DVec2) -> Option<f64> + Sync>)
		}
		GradientShape::Radial => {
			let to_unit = to_unit?;
			Some(Box::new(move |point| Some(to_unit.transform_point2(point).length())))
		}
		// Any other curvatures draw in the gradient space the full placement maps from, which a collapsed placement leaves a solid color needing none
		GradientShape::Standard(gradient) => {
			let to_unit = to_unit.unwrap_or_default();
			Some(Box::new(move |point| gradient.t(to_unit.transform_point2(point))))
		}
		// Apollonian circles paint every point, and a collapsed placement takes the Standard model's solid color instead
		GradientShape::Apollonian(parameters) => {
			let to_unit = to_unit?;
			Some(Box::new(move |point| Some(parameters.t(to_unit.transform_point2(point)))))
		}
		GradientShape::Across(across) => {
			let to_unit = to_unit?;
			Some(Box::new(move |point| across.chart.v(to_unit.transform_point2(point))))
		}
	}
}

/// The position a `spread` reads along the ramp for one of a gradient's positions, which keeps an infinite one (a solid end stop) on that end's color under every spread but Clear.
fn spread_position(position: f64, spread: GradientSpread) -> f64 {
	match (position.is_infinite(), spread) {
		(true, GradientSpread::Repeat | GradientSpread::Reflect) if position > 0. => 1. - f64::EPSILON,
		(true, GradientSpread::Repeat | GradientSpread::Reflect) => 0.,
		_ => position,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphic_types::DisplaceMode;

	#[test]
	fn box_blurs_with_a_white_radius_mask_match_those_without_at_any_radius() {
		// Boxes at and just past the widest blurred directly, and well past it where both sum the same running sums
		for (radius, gamma) in [24., 25., 40.].into_iter().flat_map(|radius| [(radius, false), (radius, true)]) {
			let blurred = |radius_mask: Graphic| {
				let blur = EffectOperation::Blur {
					radius_mask,
					radius,
					box_blur: true,
					gamma,
				};
				let image = Image::new(20, 20, Color::from_rgbaf32_unchecked(0.9, 0.3, 0.1, 1.));
				let mut item = Item::new_from_element(Raster::new_cpu(image)).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)));
				graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&blur));
				evaluate_raster_effects(item).element().data.clone()
			};

			let (plain, masked) = (blurred(Graphic::default()), blurred(Graphic::from(Color::WHITE)));
			assert_eq!(plain.len(), masked.len());
			let worst = plain
				.iter()
				.zip(&masked)
				.map(|(plain, masked)| (plain.to_vec4() - masked.to_vec4()).abs().max_element())
				.fold(0., f32::max);
			assert!(
				worst * 255. < 0.3,
				"a white radius mask differs from none by {} levels (radius: {radius}, gamma: {gamma})",
				worst * 255.
			);
		}
	}

	#[test]
	fn a_margin_too_large_is_cut_short_to_fit_the_pixel_limit() {
		// A tall strip whose margins alone would grow it eightfold past the limit
		let size = DVec2::new(1., 16_384.);
		let margin = DVec2::splat(3000.);

		let fitted = (margin * margin_fraction_that_fits(size, margin)).floor();
		let grown_area = (size + 2. * fitted).element_product();

		assert!(grown_area <= MAX_PIXELS_WITH_MARGIN, "the grown image has {grown_area} pixels");
		assert!(grown_area > 0.99 * MAX_PIXELS_WITH_MARGIN, "the grown image has only {grown_area} pixels");
	}

	#[test]
	fn a_feathered_mask_reads_past_the_image_without_growing_it() {
		use graphic_types::MaskMode;

		// A white image of 10 by 10 pixels at a pixel per unit, masked by a white image across the raster's own unit square, which covers it and no further
		let mask = EffectOperation::Mask {
			mask: Graphic::from(Item::new_from_element(Raster::new_cpu(Image::new(1, 1, Color::WHITE)))),
			mode: MaskMode::Luminance,
			density: 100.,
			feather: 2.,
			invert: false,
		};
		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(10, 10, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
		graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&mask));
		let evaluated = evaluate_raster_effects(item);
		let image = evaluated.element();
		assert_eq!((image.width, image.height), (10, 10), "a mask paints nothing past the image");

		// The feather finds the mask's edge where the image ends, about 0.6 shown half a pixel within it, rather than an edge extended past it
		let alpha_at = |x: u32, y: u32| image.data[(y * image.width + x) as usize].a();
		assert!((0.5..0.7).contains(&alpha_at(0, 5)), "{}", alpha_at(0, 5));
		assert!(alpha_at(5, 5) > 0.9, "{}", alpha_at(5, 5));
	}

	#[test]
	fn gradients_read_across_their_contours_take_positions_around_them() {
		use std::f64::consts::TAU;
		use vector_types::gradient::GradientDirection;

		// A sheared placement, which the linear form read across its line follows in full
		let placement = DAffine2::from_cols(DVec2::new(40., 10.), DVec2::new(-5., 25.), DVec2::new(7., 3.));
		let across = |[start, end]: [f64; 2]| {
			Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]))
				.with_attribute(ATTR_TRANSFORM, placement)
				.with_attribute(ATTR_GRADIENT_START_CURVATURE, start)
				.with_attribute(ATTR_GRADIENT_END_CURVATURE, end)
				.with_attribute(ATTR_GRADIENT_DIRECTION, GradientDirection::Across)
		};
		let (Some(linear), Some(radial)) = (gradient_position(&across([0., 0.])), gradient_position(&across([-1., 0.5]))) else {
			panic!("both forms should be read across their contours");
		};

		for unit in [DVec2::new(0.3, 0.2), DVec2::new(-0.5, 0.7), DVec2::new(0.9, -0.4)] {
			let point = placement.transform_point2(unit);
			assert!(linear(point).is_some_and(|v| (v - unit.y).abs() < 1e-9), "linear at {unit}");

			let angle = unit.y.atan2(unit.x).rem_euclid(TAU) / TAU;
			assert!(radial(point).is_some_and(|v| (v - angle).abs() < 1e-9), "radial at {unit}");
		}
	}

	#[test]
	fn image_paints_fade_by_their_fill_once_with_effects_of_their_own() {
		use graphic_types::EffectKind;

		// A white image at half fill with a Levels row changing nothing, which carrying out its effects fades by the fill
		let image = Item::new_from_element(Raster::new_cpu(Image::new(2, 2, Color::WHITE)))
			.with_attribute(ATTR_EFFECTS, Effects::from_operations([EffectOperation::default_for(EffectKind::Levels)]))
			.with_attribute(ATTR_OPACITY_FILL, 0.5_f64);
		let paint = Graphic::from(image);
		let Some(sample) = paint_sampler(&paint) else { panic!("the CPU draws images") };
		assert!((sample(DVec2::splat(0.5)).a() - 0.5).abs() < 1e-6, "{:?}", sample(DVec2::splat(0.5)));
	}

	#[test]
	fn blurs_without_a_radius_mask_drawing_something_blur_evenly() {
		let blurred = |radius_mask: Option<Graphic>| {
			let mut row = graphic_types::Effect::new(&EffectOperation::Blur {
				radius_mask: Graphic::default(),
				radius: 3.,
				box_blur: false,
				gamma: false,
			});
			if let Some(radius_mask) = radius_mask {
				row.0.set_attribute("radius_mask", radius_mask);
			}
			let mut item = Item::new_from_element(Raster::new_cpu(Image::new(20, 20, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)));
			graphic_types::stamp_effect(&mut item, row);
			evaluate_raster_effects(item)
		};

		// A radius mask left out of the row, and those the row carries that draw nothing, give the very same even blur
		let plain = blurred(None);
		let no_pixels = Graphic::from(Item::new_from_element(Raster::new_cpu(Image::new(0, 0, Color::WHITE))));
		for radius_mask in [Graphic::default(), Graphic::GraphicList(core_types::list::List::new()), no_pixels] {
			assert!(blurred(Some(radius_mask)) == plain, "a radius mask drawing nothing changes the blur");
		}
	}

	fn warp_effect(style: graphic_types::WarpStyle, bend: f64, transform: DAffine2) -> EffectOperation {
		EffectOperation::Warp {
			style,
			bend,
			horizontal_distortion: 0.,
			vertical_distortion: 0.,
			vertical: false,
			transform,
		}
	}

	#[test]
	fn warp_effects_keep_the_edge_fade_their_patch_carries_past_their_square() {
		use graphic_types::{Effect, WarpStyle, stamp_effect};

		// Styles that keep the sides of a square on the image in place but stretch across them, so only the fade of its edge lands past the square
		for (style, bend) in [(WarpStyle::Twist, 100.), (WarpStyle::Twist, -100.), (WarpStyle::Fisheye, -60.)] {
			let mut item = Item::new_from_element(Raster::new_cpu(Image {
				width: 40,
				height: 20,
				data: vec![Color::WHITE; 40 * 20],
			}))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(40., 20.)));
			let on_image = DAffine2::from_translation(DVec2::new(20., 10.)) * DAffine2::from_scale(DVec2::new(40., 20.));
			stamp_effect(&mut item, Effect::new(&warp_effect(style, bend, on_image)));

			// The image's outermost pixels are clear, so none of the fade is cut at its edge
			let evaluated = evaluate_raster_effects(item);
			let raster = evaluated.element();
			let (width, height) = (raster.width as usize, raster.height as usize);
			let outermost = (0..width * height).filter(|index| index % width == 0 || index % width == width - 1 || index / width == 0 || index / width == height - 1);
			let worst = outermost.map(|index| raster.data[index].a()).fold(0., f32::max);
			assert!(worst < 1e-3, "{style:?} at {bend} ends at a hard edge with alpha {worst} on a {width} by {height} image");
		}
	}

	#[test]
	fn warp_effects_clear_what_earlier_warps_bent_past_their_square() {
		use graphic_types::{Effect, WarpStyle, stamp_effect};

		// A square image bent into an arc within a square on it, its ends reaching 0.707 of its width past its sides, then stretched four times as wide
		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(40, 40, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(40.)));
		let on_square = DAffine2::from_translation(DVec2::splat(20.)) * DAffine2::from_scale(DVec2::splat(40.));
		stamp_effect(&mut item, Effect::new(&warp_effect(WarpStyle::Arc, 50., on_square)));
		let mut item = item.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(160., 40.)));

		// A flag stamped after the stretch, in a run of its own within a square on the stretched image, only raises and lowers what lies within it, clearing the arc's ends past its sides
		let on_stretched = DAffine2::from_translation(DVec2::new(80., 20.)) * DAffine2::from_scale(DVec2::new(160., 40.));
		stamp_effect(&mut item, Effect::new(&warp_effect(WarpStyle::Flag, 30., on_stretched)));
		let evaluated = evaluate_raster_effects(item);
		let placement: DAffine2 = evaluated.attribute_cloned_or_default(ATTR_TRANSFORM);
		let raster = evaluated.element();

		let across = |x: u32| placement.transform_point2(DVec2::new((x as f64 + 0.5) / raster.width as f64, 0.)).x;
		let opaque_columns = (0..raster.width).filter(|&x| (0..raster.height).any(|y| raster.data[(y * raster.width + x) as usize].a() > 0.5));
		let (left, right) = opaque_columns.fold((f64::INFINITY, f64::NEG_INFINITY), |(left, right), x| (left.min(across(x)), right.max(across(x))));
		assert!((-1.0..10.).contains(&left) && (150.0..161.).contains(&right), "the arc spans {left} to {right}");
	}

	#[test]
	fn a_blurs_radius_mask_image_blurs_everything_the_effects_before_it_paint() {
		// A hard shadow cast 30 pixels right of content 20 wide, far past the blur's own reach of 9
		let shadow = EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::Normal,
			angle: 180.,
			distance: 30.,
			spread: 0.,
			size: 0.,
			contour: Default::default(),
			knockout: false,
		};

		// A coarse white map and a fine one, placed in the content's own space over it and its shadow with 20 pixels to spare on every side
		let past_shadow = DAffine2::from_translation(DVec2::splat(-1.)) * DAffine2::from_scale(DVec2::splat(5.));
		for (map_width, map_height) in [(2, 2), (1024, 1)] {
			let white = Graphic::from(Item::new_from_element(Raster::new_cpu(Image::new(map_width, map_height, Color::WHITE))).with_attribute(ATTR_TRANSFORM, past_shadow));
			let blur = EffectOperation::Blur {
				radius_mask: white,
				radius: 3.,
				box_blur: false,
				gamma: false,
			};
			let mut item = Item::new_from_element(Raster::new_cpu(Image::new(20, 20, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)));
			for operation in [&shadow, &blur] {
				graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(operation));
			}
			let evaluated = evaluate_raster_effects(item);
			let raster = evaluated.element();
			let (width, height) = (raster.width as usize, raster.height as usize);
			let alpha = |x: usize| raster.data[(height / 2) * width + x].a();

			// The white map reaches past the shadow, so the shadow's far edge is soft
			let far_edge = (width - 20) / 2 + 50;
			let soft = (far_edge - 4..far_edge + 4).filter(|&x| (0.05..0.95).contains(&alpha(x))).count();
			assert!(soft >= 4, "only {soft} pixels soften the shadow's far edge with a map {map_width} by {map_height}");
		}
	}

	#[test]
	fn random_fields_move_and_scale_with_the_content_after_them() {
		let noise = EffectOperation::Speckle {
			amount: 30.,
			distribution: graphic_types::NoiseDistribution::Uniform,
			monochromatic: false,
			seed: 3,
		};
		let dissolve = EffectOperation::Dissolve { opacity: 50., seed: 3 };

		// A gray image at an uneven spot, with the field stamped there before a later transform places it
		let placement = DAffine2::from_translation(DVec2::new(3.3, -7.6)) * DAffine2::from_scale(DVec2::splat(32.));
		let evaluated = |operation: &EffectOperation, later: DAffine2| {
			let mut item = Item::new_from_element(Raster::new_cpu(Image::new(32, 32, Color::from_rgbaf32_unchecked(0.5, 0.5, 0.5, 1.)))).with_attribute(ATTR_TRANSFORM, placement);
			graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(operation));
			item.set_attribute(ATTR_TRANSFORM, later * placement);
			evaluate_raster_effects(item).element().data.clone()
		};

		// Each of the image's pixels takes the same part of the field wherever the later transform moves it and however it scales it
		for operation in [noise, dissolve] {
			let still = evaluated(&operation, DAffine2::IDENTITY);
			assert_eq!(evaluated(&operation, DAffine2::from_translation(DVec2::new(100.5, 41.25))), still, "{operation:?} moved");
			assert_eq!(evaluated(&operation, DAffine2::from_scale(DVec2::splat(3.))), still, "{operation:?} scaled");
		}
	}

	#[test]
	fn resampling_effects_scale_and_turn_with_the_content_after_them() {
		let motion = EffectOperation::MotionBlur {
			angle: 30.,
			distance: 7.,
			gamma: false,
		};
		let spin = |transform| EffectOperation::RadialBlur {
			method: graphic_types::RadialBlurMethod::Spin,
			amount: 20.,
			transform,
			gamma: false,
		};
		let center = DAffine2::from_translation(DVec2::new(14.4, 10.8));
		let oblong = center * DAffine2::from_angle(0.4) * DAffine2::from_scale(DVec2::new(3., 1.));
		let twirl = EffectOperation::Twirl {
			angle: 90.,
			transform: DAffine2::from_translation(DVec2::splat(12.)) * DAffine2::from_scale(DVec2::new(16., 10.)),
		};

		// A white square in the middle of a black image, with the blur stamped before a later transform places it
		let placement = DAffine2::from_translation(DVec2::new(3.3, -7.6)) * DAffine2::from_scale(DVec2::splat(24.));
		let evaluated = |operation: &EffectOperation, later: DAffine2| {
			let inside = |index: usize| (8..16).contains(&(index % 24)) && (8..16).contains(&(index / 24));
			let data = (0..24 * 24).map(|index| if inside(index) { Color::WHITE } else { Color::BLACK }).collect();
			let mut item = Item::new_from_element(Raster::new_cpu(Image { width: 24, height: 24, data })).with_attribute(ATTR_TRANSFORM, placement);
			graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(operation));
			item.set_attribute(ATTR_TRANSFORM, later * placement);
			evaluate_raster_effects(item).element().data.clone()
		};

		// Each of the image's pixels blurs alike however the later transform scales and turns it
		for operation in [motion, spin(center), spin(oblong), twirl] {
			let still = evaluated(&operation, DAffine2::IDENTITY);
			for later in [DAffine2::from_scale(DVec2::splat(3.)), DAffine2::from_angle(0.7)] {
				let placed = evaluated(&operation, later);
				let channels = |color: &Color| color.to_gamma_srgb_channels();
				let difference = (still.iter().zip(&placed))
					.flat_map(|(still, placed)| (0..4).map(move |channel| (channels(still)[channel] - channels(placed)[channel]).abs()))
					.fold(0., f32::max);
				assert!(placed.len() == still.len() && difference < 1e-3, "{operation:?} differs by {difference} under {later:?}");
			}
		}
	}

	#[test]
	fn radial_blurs_center_where_the_content_places_its_origin() {
		// A black image 24 pixels square with a white pixel 5 right and 5 down from its corner, the content's origin, spun about that pixel's middle
		let spin = EffectOperation::RadialBlur {
			method: graphic_types::RadialBlurMethod::Spin,
			amount: 90.,
			transform: DAffine2::from_translation(DVec2::splat(5.5)),
			gamma: false,
		};
		let evaluated = |stamped_at: DAffine2, placed_at: DAffine2| {
			let data = (0..24 * 24).map(|index| if index == 5 * 24 + 5 { Color::WHITE } else { Color::BLACK }).collect();
			let mut item = Item::new_from_element(Raster::new_cpu(Image { width: 24, height: 24, data })).with_attribute(ATTR_TRANSFORM, stamped_at);
			graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&spin));
			item.set_attribute(ATTR_TRANSFORM, placed_at);
			evaluate_raster_effects(item)
		};

		// The pixel of the blurred image, grown by its margin, at a point in the document
		let pixel_at = |item: &Item<Raster<CPU>>, point: DVec2| {
			let raster = item.element();
			let placement: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
			let pixel = (DAffine2::from_scale(DVec2::new(raster.width as f64, raster.height as f64)) * placement.inverse()).transform_point2(point);
			raster.data[pixel.y as usize * raster.width as usize + pixel.x as usize]
		};

		// The spin leaves the pixel at its center as it is and smears a little of it into its neighbors
		let placement = DAffine2::from_scale(DVec2::splat(24.));
		let still = evaluated(placement, placement);
		let [red, green, blue, alpha] = pixel_at(&still, DVec2::splat(5.5)).to_gamma_srgb_channels();
		assert!(
			[red, green, blue, alpha].iter().all(|channel| (channel - 1.).abs() < 1e-4),
			"the center's pixel holds {red}, {green}, {blue}, {alpha}"
		);
		let neighbor = pixel_at(&still, DVec2::new(6.5, 5.5)).to_gamma_srgb_channels();
		assert!(neighbor[0] > 0.01 && neighbor[0] < 0.5, "the pixel beside the center holds {neighbor:?}");

		// Moved after the spin is stamped, the center moves along with the content's origin, as it does when stamped after the move
		let moved = DAffine2::from_translation(DVec2::new(37.5, -12.25)) * placement;
		for stamped_at in [placement, moved] {
			let blurred = evaluated(stamped_at, moved);
			assert!(blurred.element().data == still.element().data, "stamped at {stamped_at}, the moved image blurs differently");
		}
	}

	#[test]
	fn contour_gradient_outlines_measure_their_span_in_document_units() {
		use core_types::list::ATTR_GRADIENT_SPACE;
		use vector_types::gradient::{GradientSpace, GradientStop};

		// A gradient from black to white in gamma, so a pixel's gray is its place across the outline
		let stops = [(0., Color::BLACK), (1., Color::WHITE)].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
		let paint = Graphic::from(Item::new_from_element(Gradient::new(stops)).with_attribute(ATTR_GRADIENT_SPACE, GradientSpace::RgbGamma));

		// At two pixels per unit, an outline of 3 aligned outside spans 8 pixels from 7 past the edge
		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(20, 20, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
		let outline = EffectOperation::Outline {
			paint,
			blend_mode: BlendMode::Normal,
			weight: 3.,
			align: graphic_types::vector_types::vector::style::StrokeAlign::Outside,
			contour_gradient: true,
		};
		graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&outline));
		let evaluated = evaluate_raster_effects(item);
		let raster = evaluated.element();
		let width = raster.width as usize;
		let margin = (width - 20) / 2;
		let gray = |x: usize| raster.data[(margin + 10) * width + x].to_gamma_srgb_channels()[0];

		// The first pixel outside lies half a pixel past the edge, (7 - 0.5) / 8 across, and the band's last lies 5.5 past it
		assert!((gray(margin - 1) - 207. / 255.).abs() < 1e-3, "the first pixel outside is {}", gray(margin - 1) * 255.);
		assert!((gray(margin - 6) - 48. / 255.).abs() < 1e-3, "the band's last pixel is {}", gray(margin - 6) * 255.);
	}

	#[test]
	fn textured_bevels_shade_nothing_beneath_the_content_past_their_slopes() {
		use vector_types::gradient::GradientStop;

		// A ramp from black to white across far more than the content, which lights flat ground wherever it reaches
		let stops = [(0., Color::BLACK), (1., Color::WHITE)].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
		let ramp = Item::new_from_element(Gradient::new(stops)).with_attribute(ATTR_TRANSFORM, DAffine2::from_translation(DVec2::splat(-100.)) * DAffine2::from_scale(DVec2::splat(300.)));

		let mut emboss = EffectOperation::default_for(graphic_types::EffectKind::BevelAndEmboss);
		if let EffectOperation::BevelAndEmboss { style, size, texture, .. } = &mut emboss {
			(*style, *size, *texture) = (BevelStyle::Emboss, 10., Graphic::from(ramp));
		}
		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(20, 20, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)));
		graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&emboss));
		let evaluated = evaluate_raster_effects(item);
		let raster = evaluated.element();
		let width = raster.width as usize;
		let margin = (width - 20) / 2;
		let alpha = |x: usize| raster.data[(margin + 10) * width + x].a();

		// An emboss of 10 spans 5 each way, so its slopes reach their foot 6 pixels out
		assert!(alpha(margin - 3) > 0., "the slope beneath the content goes unshaded");
		for x in 0..margin - 7 {
			assert!(alpha(x) < 0.5 / 255., "pixel {x} past the foot is shaded by {}", alpha(x));
		}
	}

	#[test]
	fn glow_grain_is_fixed_to_the_effect_spaces_cells_and_samples_each_one_a_pixel_spans() {
		let paint = GlowFill::Solid(Color::BLACK);
		let grain = |seed, pixels_to_effect| styles::GlowGrain::new(&paint, 100., 0., seed, pixels_to_effect).expect("noise roughens the glow");
		let first = |grain: &styles::GlowGrain, x: usize, y: usize| grain.samples([x, y], 0).map_or(f64::NAN, |(samples, _)| samples[0]);

		// A plane placed three cells right and five down holds the same grain at the same cells
		let (placed, moved) = (grain(0, DAffine2::IDENTITY), grain(0, DAffine2::from_translation(DVec2::new(3., 5.))));
		assert_eq!(first(&moved, 0, 0), first(&placed, 3, 5));
		assert_eq!(first(&moved, 2, 1), first(&placed, 5, 6));

		// Uniform from -1 to 1, and another seed gives other grain
		let values: Vec<f64> = (0..64 * 64).map(|index| first(&placed, index % 64, index / 64)).collect();
		let deviation = (values.iter().map(|value| value * value).sum::<f64>() / values.len() as f64).sqrt();
		assert!((deviation * 3_f64.sqrt() - 1.).abs() < 0.03, "{deviation}");
		assert_ne!(first(&grain(1, DAffine2::IDENTITY), 0, 0), first(&placed, 0, 0));

		// A pixel spanning four cells each way samples sixteen
		assert_eq!(grain(0, DAffine2::from_scale(DVec2::splat(4.))).samples([0, 0], 0).map(|(_, count)| count), Some(16));
	}

	#[test]
	fn noise_roughens_a_glows_opacity_by_its_amount_within_its_extent_at_any_zoom() {
		// A glow 10 wide around content 40 wide, rendered at `pixels` across the content
		let glowing = |noise: f64, pixels: u32| {
			let glow = EffectOperation::OuterGlow {
				color: Graphic::from(Color::BLACK),
				blend_mode: BlendMode::Normal,
				technique: GlowTechnique::Precise,
				spread: 100.,
				size: 10.,
				range: 100.,
				contour: TransferCurve::default(),
				noise,
				jitter: 0.,
				seed: 0,
			};
			let item = Item::new_from_element(Raster::new_cpu(Image::new(pixels, pixels, Color::WHITE)))
				.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(40.)))
				.with_attribute(ATTR_EFFECTS, Effects::from_operations([glow]));
			evaluate_raster_effects(item).element().clone()
		};
		// The mean opacity of the glow's solid plateau, beside the content, and the clean and noisy renders
		let plateau_mean = |pixels: u32| {
			let (clean, noisy) = (glowing(0., pixels), glowing(50., pixels));
			let width = clean.width as usize;
			let margin = (width - pixels as usize) / 2;
			let plateau: Vec<usize> = (0..clean.data.len())
				.filter(|&index| clean.data[index].a() > 0.999 && (index % width < margin || index % width >= width - margin))
				.collect();
			let mean = plateau.iter().map(|&index| noisy.data[index].a() as f64).sum::<f64>() / plateau.len() as f64;
			(mean, plateau.len(), clean, noisy)
		};

		// On the plateau, about half the pixels stay opaque and the rest fade evenly by up to half
		let (mean, count, clean, noisy) = plateau_mean(40);
		assert!(count > 500 && (mean - 0.875).abs() < 0.01, "{mean} over {count} pixels");
		// Past the glow's reach, the noise adds nothing
		assert!((0..clean.data.len()).filter(|&index| clean.data[index].a() == 0.).all(|index| noisy.data[index].a() == 0.));

		// Zoomed out to four document pixels a pixel, each pixel averages its samples' opacities, keeping the same mean
		let (mean, count, ..) = plateau_mean(10);
		assert!(count > 40 && (mean - 0.875).abs() < 0.02, "zoomed out, {mean} over {count} pixels");
	}

	#[test]
	fn an_inner_glows_grain_reaches_a_pixel_past_its_size_at_any_scale() {
		// An inner glow 6 deep in content 40 wide, at `scale` pixels per document pixel, its noise as strong as can be
		let glowing = |noise: f64, scale: u32| {
			let glow = EffectOperation::InnerGlow {
				color: Graphic::from(Color::BLACK),
				blend_mode: BlendMode::Normal,
				technique: GlowTechnique::Precise,
				source: GlowSource::Edge,
				choke: 0.,
				size: 6.,
				range: 100.,
				contour: TransferCurve::default(),
				noise,
				jitter: 0.,
				seed: 0,
			};
			let mut item = Item::new_from_element(Raster::new_cpu(Image::new(40 * scale, 40 * scale, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(40.)));
			graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&glow));
			evaluate_raster_effects(item).element().clone()
		};

		for scale in [1, 3] {
			let (clean, noisy) = (glowing(0., scale), glowing(100., scale));
			let width = clean.width as usize;
			let margin = (width - 40 * scale as usize) / 2;
			// How many pixels the grain changes in the middle of the column at a depth in document pixels from the left edge
			let ring = |depth: usize| {
				(10 * scale as usize..30 * scale as usize)
					.filter(|&offset| {
						let index = (margin + offset) * width + margin + depth * scale as usize + scale as usize / 2;
						clean.data[index] != noisy.data[index]
					})
					.count()
			};

			// The ring a pixel past the size is grained, like within it, and the ring beyond isn't
			assert!(ring(6) > 0 && ring(3) > 0, "scale {scale}: rings {} and {}", ring(3), ring(6));
			assert_eq!(ring(7), 0, "scale {scale}: past the reach");
		}
	}

	#[test]
	fn a_jittered_glow_zoomed_far_out_matches_its_full_size_render_downsampled() {
		use core_types::list::ATTR_GRADIENT_SPACE;
		use vector_types::gradient::{GradientSpace, GradientStop};

		// A full-strength glow from the center of content 512 wide, from black to white in gamma, with noise and jitter as strong as can be, at `pixels` across it
		let stops = [(0., Color::BLACK), (1., Color::WHITE)].map(|(position, color)| GradientStop { position, midpoint: 0.5, color });
		let paint = Graphic::from(Item::new_from_element(Gradient::new(stops)).with_attribute(ATTR_GRADIENT_SPACE, GradientSpace::RgbGamma));
		let glowing = |pixels: u32| {
			let glow = EffectOperation::InnerGlow {
				color: paint.clone(),
				blend_mode: BlendMode::Normal,
				technique: GlowTechnique::Precise,
				source: GlowSource::Center,
				choke: 0.,
				size: 4.,
				range: 100.,
				contour: TransferCurve::default(),
				noise: 100.,
				jitter: 100.,
				seed: 0,
			};
			let mut item = Item::new_from_element(Raster::new_cpu(Image::new(pixels, pixels, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(512.)));
			graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&glow));
			let raster = evaluate_raster_effects(item).element().clone();
			let margin = (raster.width - pixels) as usize / 2;
			move |x: usize, y: usize| raster.data[(margin + y) * raster.width as usize + margin + x].to_gamma_srgb_channels()
		};

		// Each pixel 32 wide away from the content's edge, against the average of the 32 by 32 pixels at full size it spans
		let (full, zoomed_out) = (glowing(512), glowing(16));
		let (mut squared_differences, mut differences, mut count) = (0., 0., 0.);
		for (x, y) in (1..15).flat_map(|y| (1..15).map(move |x| (x, y))) {
			let downsampled = (0..32 * 32).map(|index| full(32 * x + index % 32, 32 * y + index / 32)[0] as f64).sum::<f64>() / (32 * 32) as f64;
			let difference = zoomed_out(x, y)[0] as f64 - downsampled;
			(squared_differences, differences, count) = (squared_differences + difference * difference, differences + difference, count + 1.);
		}

		// Both deviate from the grain's mean by as little, so they differ about as much as that, and on average not at all
		let (deviation, mean) = ((squared_differences / count).sqrt() * 255., differences / count * 255.);
		assert!(deviation < 6., "zoomed out, the gray deviates from the downsample by {deviation} levels");
		assert!(mean.abs() < 1.5, "zoomed out, the gray is off by {mean} levels on average");
	}

	#[test]
	fn noise_shows_an_outer_glow_of_a_transparent_gradient() {
		use vector_types::gradient::GradientStop;

		// A gradient transparent throughout, on a glow 10 wide around content 40 wide
		let stops = [0., 1.].map(|position| GradientStop {
			position,
			midpoint: 0.5,
			color: Color::RED.with_alpha(0.),
		});
		let glowing = |noise: f64| {
			let glow = EffectOperation::OuterGlow {
				color: Graphic::from(Gradient::new(stops)),
				blend_mode: BlendMode::Normal,
				technique: GlowTechnique::Precise,
				spread: 100.,
				size: 10.,
				range: 100.,
				contour: TransferCurve::default(),
				noise,
				jitter: 0.,
				seed: 0,
			};
			let item = Item::new_from_element(Raster::new_cpu(Image::new(40, 40, Color::WHITE)))
				.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(40.)))
				.with_attribute(ATTR_EFFECTS, Effects::from_operations([glow]));
			evaluate_raster_effects(item).element().data.clone()
		};

		// The grain raises about half the glow's pixels into view, each in the gradient's color
		let shown = |pixels: &[Color]| pixels.iter().filter(|pixel| pixel.a() > 0. && pixel.a() < 1.).copied().collect::<Vec<_>>();
		let noisy = shown(&glowing(100.));
		assert!(shown(&glowing(0.)).is_empty());
		assert!(noisy.len() > 1000, "{} pixels show", noisy.len());
		assert!(noisy.iter().all(|pixel| pixel.r() > 0.99 && pixel.g() < 0.01), "{:?}", noisy.first());
	}

	#[test]
	fn an_inner_shadow_of_only_choke_shades_an_opaque_raster() {
		use graphic_types::{Effect, stamp_effect};

		let raster = Raster::new_cpu(Image::new(8, 8, Color::WHITE));
		let mut item = Item::new_from_element(raster).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(8.)));
		let inner_shadow = EffectOperation::InnerShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::Multiply,
			angle: 0.,
			distance: 0.,
			choke: 100.,
			size: 2.,
			contour: TransferCurve::default(),
		};
		stamp_effect(&mut item, Effect::new(&inner_shadow));

		let evaluated = evaluate_raster_effects(item);
		let raster = evaluated.element();
		let width = raster.width as usize;
		let pixel = |x: usize, y: usize| raster.data[y * width + x];

		// The margin around the content lies outside it, which the shadow grows inward from
		let margin = (width - 8) / 2;
		assert!(pixel(margin, margin + 4).r() < 0.01, "the content's edge is shaded");
		assert!(pixel(margin + 4, margin + 4).r() > 0.99, "the content's middle is not");
	}

	#[test]
	fn satins_reshape_each_cast_by_the_contour_before_comparing_them() {
		use graphic_types::{Effect, stamp_effect};

		// Columns of white content at these alphas, unsoftened, so the casts a pixel to each side of the opaque columns 1, 3, 4, 5, and 7
		// take the alphas 0.25 and 0.5, 0.5 and 1, 1 and 1, 1 and 0, and 0 and 0.25
		let alphas = [0.25, 1., 0.5, 1., 1., 1., 0., 1., 0.25];
		let opaque_columns = [1, 3, 4, 5, 7];
		let (width, height) = (alphas.len() as u32, 3);
		let data: Vec<Color> = (0..width * height).map(|index| Color::WHITE.with_alpha(alphas[(index % width) as usize])).collect();

		// An arch from nothing up to full at the middle and back, 3x - 4x³ over its first half, which takes 0.25 to 0.6875 and both 0 and 1 to 0
		let arch = TransferCurve::new(vec![DVec2::ZERO, DVec2::new(0.5, 1.), DVec2::X]);

		// The strengths |C(A) - C(B)| of each column's reshaped casts, and 1 minus them with Invert
		for (invert, strengths) in [(false, [0.3125, 1., 0., 0., 0.6875]), (true, [0.6875, 0., 1., 1., 0.3125])] {
			let satin = EffectOperation::Satin {
				color: Color::BLACK,
				blend_mode: BlendMode::Normal,
				angle: 0.,
				distance: 1.,
				size: 0.,
				invert,
				contour: arch.clone(),
			};
			let raster = Raster::new_cpu(Image { width, height, data: data.clone() });
			let mut item = Item::new_from_element(raster).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(width as f64, height as f64)));
			stamp_effect(&mut item, Effect::new(&satin));

			let evaluated = evaluate_raster_effects(item);
			let placement: DAffine2 = evaluated.attribute_cloned_or_default(ATTR_TRANSFORM);
			let raster = evaluated.element();
			let document_to_pixels = DAffine2::from_scale(DVec2::new(raster.width as f64, raster.height as f64)) * placement.inverse();

			// Black shading over opaque white leaves 1 minus its strength
			for (column, expected) in opaque_columns.into_iter().zip(strengths) {
				let point = document_to_pixels.transform_point2(DVec2::new(column as f64 + 0.5, 1.5)).floor();
				let [red, _, _, alpha] = raster.data[point.y as usize * raster.width as usize + point.x as usize].to_gamma_srgb_channels();
				let strength = 1. - red;
				assert!(
					(strength - expected).abs() < 1e-4 && alpha > 0.9999,
					"with invert {invert}, column {column} is shaded at {strength} with alpha {alpha}, rather than at {expected}"
				);
			}
		}
	}

	#[test]
	fn a_gradient_paint_overlays_with_its_own_adjustments_carried_out() {
		use graphic_types::{Effect, stamp_effect};
		use vector_types::gradient::GradientStop;

		// A black to white gradient, inverted by its own effect, painted across a raster two pixels wide
		let gradient = Gradient::new([0., 1.].map(|position| GradientStop {
			position,
			midpoint: 0.5,
			color: Color::from_rgbaf32_unchecked(position as f32, position as f32, position as f32, 1.),
		}));
		let placement = DAffine2::from_scale(DVec2::new(2., 1.));
		let mut paint = Item::new_from_element(gradient).with_attribute(ATTR_TRANSFORM, placement);
		stamp_effect(&mut paint, Effect::new(&EffectOperation::Adjustment(Adjustment::Invert)));

		let raster = Raster::new_cpu(Image::new(2, 1, Color::WHITE));
		let mut item = Item::new_from_element(raster).with_attribute(ATTR_TRANSFORM, placement);
		let overlay = EffectOperation::PaintOverlay {
			paint: Graphic::Gradient(paint),
			blend_mode: BlendMode::Normal,
			opacity: 100.,
		};
		stamp_effect(&mut item, Effect::new(&overlay));

		let evaluated = evaluate_raster_effects(item);
		let raster = evaluated.element();
		let (left, right) = (raster.data[0], raster.data[raster.width as usize - 1]);
		assert!(left.r() > right.r(), "the inverted gradient runs from {left:?} to {right:?}");
	}

	#[test]
	fn a_paint_overlays_faded_by_its_own_opacity() {
		use graphic_types::{Effect, stamp_effect};
		use vector_types::gradient::GradientStop;

		// A black gradient at half opacity, painted over white
		let gradient = Gradient::new([0., 1.].map(|position| GradientStop {
			position,
			midpoint: 0.5,
			color: Color::BLACK,
		}));
		let paint = Item::new_from_element(gradient).with_attribute(ATTR_OPACITY, 0.5_f64);

		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(1, 1, Color::WHITE)));
		let overlay = EffectOperation::PaintOverlay {
			paint: Graphic::Gradient(paint),
			blend_mode: BlendMode::Normal,
			opacity: 100.,
		};
		stamp_effect(&mut item, Effect::new(&overlay));

		let color = evaluate_raster_effects(item).element().data[0];
		assert!(color.r() > 0.05 && color.r() < 0.95, "half the black paint leaves {color:?}");
	}

	#[test]
	fn adjustments_leave_fully_transparent_pixels_empty() {
		use graphic_types::adjustment::{CurvesSettings, LevelsRecord, LevelsSettings};

		let pixels = [[0.; 4], [0.2, 0.1, 0.05, 0.5], [0.3, 0.3, 0.3, 0.]];
		let adjusted = |run: &[Adjustment]| {
			let mut pixels = pixels;
			run.iter().for_each(|adjustment| adjust_premultiplied(&mut pixels, adjustment));
			pixels
		};

		// Nothing raises the alpha of a pixel with none, be it Make Opaque or a Levels alpha output starting above zero
		let identity = LevelsRecord {
			shadows: 0.,
			midtones: 1.,
			highlights: 100.,
			output_minimums: 0.,
			output_maximums: 100.,
		};
		let raised_alpha = Adjustment::Levels(Box::new(LevelsSettings {
			composite: identity,
			red: identity,
			green: identity,
			blue: identity,
			alpha: LevelsRecord { output_minimums: 50., ..identity },
		}));
		let make_opaque = Adjustment::MakeOpaque { strength: 100. };
		for adjustment in [make_opaque.clone(), raised_alpha] {
			let [empty, translucent, colored_without_alpha] = adjusted(std::slice::from_ref(&adjustment));
			assert_eq!((empty, colored_without_alpha), ([0.; 4], [0.; 4]), "{adjustment:?}");
			assert!(translucent[3] > 0.5, "{adjustment:?}");
		}

		// A pixel an adjustment empties stays empty for those after it
		let emptied = Adjustment::Curves(Box::new(CurvesSettings {
			alpha: TransferCurve::new(vec![DVec2::ZERO, DVec2::new(1., 0.)]),
			..Default::default()
		}));
		assert_eq!(adjusted(&[emptied, make_opaque]), [[0.; 4]; 3]);
	}

	/// Opaque content of `color` 24 pixels across at the `fill`, over shadows that it doesn't knock out, then printed as a color halftone of dots up to `radius` across.
	/// Its shadows are an opaque black one exactly beneath it and, if `overlapping`, a translucent red one cast down and right over that.
	fn halftone_over_shadows(color: Color, fill: f64, radius: f64, overlapping: bool) -> Item<Raster<CPU>> {
		let shadow = |color: Color, distance: f64| EffectOperation::DropShadow {
			color,
			blend_mode: BlendMode::Normal,
			angle: 135.,
			distance,
			spread: 0.,
			size: 0.,
			contour: Default::default(),
			knockout: false,
		};
		let halftone = EffectOperation::ColorHalftone {
			radius,
			red_angle: 108.,
			green_angle: 162.,
			blue_angle: 90.,
			offset: DVec2::ZERO,
			phase: 0.,
		};

		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(24, 24, color)))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(24.)))
			.with_attribute(ATTR_OPACITY_FILL, fill);
		let red = overlapping.then(|| shadow(Color::from_rgbaf32_unchecked(1., 0., 0., 0.6), 9.));
		for operation in [shadow(Color::BLACK, 0.)].into_iter().chain(red).chain([halftone]) {
			graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&operation));
		}
		item
	}

	#[test]
	fn halftones_under_a_fill_print_the_colors_it_shows_over_what_lies_beneath() {
		let premultiplied = |color: &Color| {
			let [red, green, blue, alpha] = color.to_gamma_srgb_channels();
			[red * alpha, green * alpha, blue * alpha, alpha]
		};
		let evaluated = |color: Color, fill: f64, radius: f64, overlapping: bool| evaluate_raster_effects(halftone_over_shadows(color, fill, radius, overlapping));
		let evaluate = |color: Color, fill: f64, radius: f64, overlapping: bool| evaluated(color, fill, radius, overlapping).element().data.iter().map(premultiplied).collect::<Vec<_>>();
		let assert_alike = |actual: Vec<[f32; 4]>, expected: Vec<[f32; 4]>, tolerance: f32, case: &str| {
			for (index, (actual, expected)) in actual.iter().zip(&expected).enumerate() {
				let close = (0..4).all(|channel| (actual[channel] - expected[channel]).abs() < tolerance);
				assert!(close, "{case}, pixel {index} shows {actual:?} rather than {expected:?}");
			}
		};

		// Dots too close together to print, which show their tone, and dots that print
		for radius in [1., 3.] {
			// At no fill, the halftone prints the shadows alone, whatever color the content would have been
			let (white, black) = (evaluate(Color::WHITE, 0., radius, true), evaluate(Color::BLACK, 0., radius, true));
			assert_alike(white, black, 1e-5, &format!("at radius {radius} and no fill, under white content rather than black"));

			// Over the opaque shadow, a partial fill prints the colors it shows there, as content of those colors would at full strength
			let gray = |scale: f32| Color::from_gamma_srgb_channels(0.8 * scale, 0.6 * scale, 0.4 * scale, 1.);
			let (faded, darker) = (evaluate(gray(1.), 0.5, radius, false), evaluate(gray(0.5), 1., radius, false));
			assert_alike(faded, darker, 1e-3, &format!("at radius {radius}, gray at half fill rather than half as bright at full fill"));
		}

		// Where the tone shows, white content at no fill shows the opaque black shadow beneath it, and the red one over that where it overlaps
		let toned = evaluated(Color::WHITE, 0., 1., true);
		let (raster, placement) = (toned.element(), toned.attribute_cloned_or_default::<DAffine2>(ATTR_TRANSFORM));
		let document_to_pixels = DAffine2::from_scale(DVec2::new(raster.width as f64, raster.height as f64)) * placement.inverse();
		for ([x, y], expected) in [([2, 2], [0., 0., 0., 1.]), ([20, 20], [0.6, 0., 0., 1.])] {
			let pixel = document_to_pixels.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5)).floor();
			let actual = premultiplied(&raster.data[pixel.y as usize * raster.width as usize + pixel.x as usize]);
			let close = (0..4).all(|channel| (actual[channel] - expected[channel]).abs() < 1e-3);
			assert!(close, "content pixel ({x}, {y}) shows {actual:?} rather than {expected:?}");
		}
	}

	#[test]
	fn rows_that_change_nothing_leave_the_effects_around_them_as_they_are() {
		use graphic_types::EffectKind;

		let evaluate = |operations: Vec<EffectOperation>| {
			let item = Item::new_from_element(Raster::new_cpu(Image::new(16, 16, Color::WHITE)))
				.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(16.)))
				.with_attribute(ATTR_EFFECTS, Effects::from_operations(operations));
			evaluate_raster_effects(item).element().data.clone()
		};
		let shadow = EffectOperation::default_for(EffectKind::DropShadow);
		let inner_shadow = EffectOperation::default_for(EffectKind::InnerShadow);
		let blur = EffectOperation::Blur {
			radius_mask: Default::default(),
			radius: 2.,
			box_blur: false,
			gamma: false,
		};

		// The shadow stays beneath the content until the blur, so the inner shadow casts from the content alone
		let expected = evaluate(vec![shadow.clone(), inner_shadow.clone(), blur.clone()]);
		let minimum = EffectOperation::MinimumMaximum {
			radius: 0.,
			mode: graphic_types::MinimumMaximumMode::Minimum,
		};
		let flat_ripple = EffectOperation::Ripple {
			amount: 100.,
			size: 0.,
			edge_mode: GradientSpread::Clear,
		};
		// A twirl through no angle, or within a circle collapsed onto a line
		let still_twirl = EffectOperation::Twirl {
			angle: 0.,
			transform: DAffine2::from_scale(DVec2::splat(10.)),
		};
		let flat_twirl = EffectOperation::Twirl {
			angle: 90.,
			transform: DAffine2::from_scale(DVec2::new(10., 0.)),
		};
		for nothing in [minimum, still_twirl, flat_twirl, flat_ripple] {
			let actual = evaluate(vec![shadow.clone(), nothing.clone(), inner_shadow.clone(), blur.clone()]);
			assert!(actual == expected, "{nothing:?} changed the result");
		}
	}

	#[test]
	fn interior_pieces_stack_within_the_contents_share_over_nothing() {
		use crate::layer_blending::blend_pixel;

		let (content, paint, strength, alpha) = ([0.9, 0.5, 0.2], [0.3, 0.8, 0.4], 0.75, 0.5);
		for (blend_mode, fill) in [
			(BlendMode::Multiply, 1.),
			(BlendMode::Color, 1.),
			(BlendMode::ColorDodge, 1.),
			(BlendMode::Screen, 0.5),
			(BlendMode::Multiply, 0.),
		] {
			let color = Color::from_gamma_srgb_channels(content[0], content[1], content[2], alpha);
			let overlay = EffectOperation::Adjustment(Adjustment::ColorOverlay {
				color: Color::from_gamma_srgb_channels(paint[0], paint[1], paint[2], 1.),
				blend_mode,
				opacity: strength as f64 * 100.,
			});
			let item = Item::new_from_element(Raster::new_cpu(Image::new(1, 1, color)))
				.with_attribute(ATTR_EFFECTS, Effects::from_operations([overlay]))
				.with_attribute(ATTR_OPACITY_FILL, fill as f64);
			let [red, green, blue, actual_alpha] = evaluate_raster_effects(item).element().data[0].to_gamma_srgb_channels();

			// For PSD interop, the faded content and the piece stack as layers over nothing within the share, which then scales the stack
			let faded = content.map(|channel| channel * fill).into_iter().chain([fill]).collect::<Vec<_>>();
			let stacked = blend_pixel(
				paint.map(|channel| channel * strength).into_iter().chain([strength]).collect::<Vec<_>>().try_into().unwrap(),
				faded.try_into().unwrap(),
				blend_mode,
			);
			let expected_alpha = alpha * stacked[3];
			let expected = [0, 1, 2].map(|channel| stacked[channel] / stacked[3]);
			let close = [red, green, blue].iter().zip(expected).all(|(actual, expected)| (actual - expected).abs() < 2e-3) && (actual_alpha - expected_alpha).abs() < 2e-3;
			assert!(close, "{blend_mode:?} at fill {fill}: {:?} against {expected:?} at {expected_alpha}", [red, green, blue, actual_alpha]);
		}
	}

	#[test]
	fn warps_and_displacements_hold_up_on_rasters_one_pixel_across() {
		use graphic_types::WaveType;

		// Wrapping within the square of the raster's own frame
		let operations = [
			EffectOperation::PolarCoordinates {
				inverse: false,
				transform: DAffine2::from_translation(DVec2::splat(0.5)),
			},
			EffectOperation::Ripple {
				amount: 300.,
				size: 8.,
				edge_mode: GradientSpread::Pad,
			},
			EffectOperation::Ripple {
				amount: -300.,
				size: 8.,
				edge_mode: GradientSpread::Reflect,
			},
			EffectOperation::Wave {
				wave_type: WaveType::Sine,
				total_generators: 3,
				wavelength_min: 2.,
				wavelength_max: 9.,
				amplitude_min: 1.,
				amplitude_max: 4.,
				horizontal_scale: 100.,
				vertical_scale: 100.,
				edge_mode: GradientSpread::Repeat,
				seed: 2,
			},
			EffectOperation::Displace {
				mode: DisplaceMode::Angle,
				displacement: Graphic::from(Color::WHITE),
				angle: 45.,
				distance: 64.,
				x_displacement: Graphic::default(),
				y_displacement: Graphic::default(),
				offset: DVec2::splat(10.),
				edge_mode: GradientSpread::Pad,
			},
		];

		// Strips at scales and turns where roundoff can put half a pixel past half the frame
		for (width, height) in [(1, 7), (7, 1)] {
			for index in 0..40 {
				let size = DVec2::new(width as f64, height as f64) * (0.3 + index as f64 * 0.71);
				let transform = DAffine2::from_scale_angle_translation(size, index as f64 * 0.37, DVec2::new(index as f64 * 1.3, -2.1));
				for operation in &operations {
					let item = Item::new_from_element(Raster::new_cpu(Image::new(width, height, Color::WHITE)))
						.with_attribute(ATTR_TRANSFORM, transform)
						.with_attribute(ATTR_EFFECTS, Effects::from_operations([operation.clone()]));
					let evaluated = evaluate_raster_effects(item);
					assert!(evaluated.element().data.iter().all(|color| color.a().is_finite()), "{operation:?} at {index}");
				}
			}
		}
	}

	/// The halftone of a raster `width` by `height` of `color`, placed at `scale` pixels per document unit, with dots up to `radius` across at 45 degrees and the content faded by `fill`.
	fn halftone_of(color: Color, (width, height): (u32, u32), scale: f64, radius: f64, fill: f64) -> Vec<Color> {
		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(width, height, color)))
			.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(width as f64, height as f64) / scale))
			.with_attribute(ATTR_OPACITY_FILL, fill);
		let halftone = EffectOperation::ColorHalftone {
			radius,
			red_angle: 45.,
			green_angle: 45.,
			blue_angle: 45.,
			offset: DVec2::ZERO,
			phase: 0.,
		};
		graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&halftone));
		evaluate_raster_effects(item).element().data.clone()
	}

	#[test]
	fn halftones_print_nothing_on_white_and_fade_by_the_fill() {
		// White prints no ink, even with dot centers off the pixel grid, where an empty dot's edge ramp would otherwise darken a speck
		let white = halftone_of(Color::WHITE, (52, 52), 1.3, 6., 1.);
		assert!(white.iter().all(|color| color.to_gamma_srgb_channels().iter().all(|&channel| channel > 0.999)));

		// The fill fades the printed dots rather than printing fainter ones
		let gray = Color::from_gamma_srgb_channels(0.4, 0.5, 0.6, 1.);
		let (full, faded) = (halftone_of(gray, (41, 41), 1., 6., 1.), halftone_of(gray, (41, 41), 1., 6., 0.5));
		for (full, faded) in full.iter().zip(&faded) {
			assert!((full.a() * 0.5 - faded.a()).abs() < 1e-5 && (full.r() - faded.r()).abs() < 1e-4, "{full:?} faded to {faded:?}");
		}
	}

	#[test]
	fn halftones_keep_the_fade_of_blend_ifs_before_them() {
		use graphic_types::blend_if::{BlendIfRanges, BlendRange};

		// A Blend If hiding the white content stays hiding it once a halftone prints it, which white leaves as white
		let mut ranges = BlendIfRanges::default();
		ranges.content.gray = BlendRange {
			falloff_start: 0.,
			range_start: 0.,
			range_end: 50.,
			falloff_end: 50.,
		};
		let halftone = EffectOperation::ColorHalftone {
			radius: 4.,
			red_angle: 45.,
			green_angle: 45.,
			blue_angle: 45.,
			offset: DVec2::ZERO,
			phase: 0.,
		};
		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(24, 24, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(24.)));
		[EffectOperation::BlendIf(Box::new(ranges)), halftone]
			.iter()
			.for_each(|operation| graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(operation)));

		let evaluated = evaluate_raster_effects(item);
		assert!(evaluated.element().data.iter().all(|color| color.a() < 1e-5));
	}

	#[test]
	fn blend_ifs_still_act_after_leading_adjustments_that_change_nothing() {
		use graphic_types::blend_if::{BlendIfRanges, BlendRange};

		// A Blend If hiding the white content hides it before the invert, though the image's own colors take the Make Opaque of no strength ahead of it
		let mut ranges = BlendIfRanges::default();
		ranges.content.gray = BlendRange {
			falloff_start: 0.,
			range_start: 0.,
			range_end: 50.,
			falloff_end: 50.,
		};
		let mut item = Item::new_from_element(Raster::new_cpu(Image::new(8, 8, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(8.)));
		[
			EffectOperation::Adjustment(Adjustment::MakeOpaque { strength: 0. }),
			EffectOperation::BlendIf(Box::new(ranges)),
			EffectOperation::Adjustment(Adjustment::Invert),
		]
		.iter()
		.for_each(|operation| graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(operation)));

		let evaluated = evaluate_raster_effects(item);
		assert!(evaluated.element().data.iter().all(|color| color.a() < 1e-5));
	}

	#[test]
	fn halftones_too_fine_to_print_show_their_tone() {
		// Dots a fraction of a pixel apart print the tone they average to, which for opaque content is the content
		let gray = Color::from_gamma_srgb_channels(0.4, 0.5, 0.6, 1.);
		let toned = halftone_of(gray, (64, 64), 1., 0.5, 1.);
		assert!(toned.iter().all(|color| (color.r() - gray.r()).abs() < 1e-5 && (color.b() - gray.b()).abs() < 1e-5));
	}

	#[test]
	fn wrapping_and_reflecting_displacements_leave_no_seam() {
		// Ten levels from neutral moves the opaque content a fractional 10.3 units across and 5.7 down, wrapping or mirroring it across the frame's sides
		let neutral = graphic_types::resampling::DISPLACEMENT_NEUTRAL_LEVEL;
		let level = (neutral as f32 + 10.) / 255.;
		let map = Graphic::from(Color::from_gamma_srgb_channels(level, level, level, 1.));
		for edge_mode in [GradientSpread::Repeat, GradientSpread::Reflect] {
			let item = Item::new_from_element(Raster::new_cpu(Image::new(20, 12, Color::WHITE)))
				.with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(20., 12.)))
				.with_attribute(
					ATTR_EFFECTS,
					Effects::from_operations([EffectOperation::Displace {
						mode: DisplaceMode::XAndY,
						displacement: Graphic::default(),
						angle: 135.,
						distance: 10.,
						x_displacement: map.clone(),
						y_displacement: map.clone(),
						offset: DVec2::new(10.3, 5.7) * neutral / 10.,
						edge_mode,
					}]),
				);

			let evaluated = evaluate_raster_effects(item);
			let alphas: Vec<f32> = evaluated.element().data.iter().map(|color| color.a()).collect();
			assert!(
				alphas.iter().all(|&alpha| alpha > 0.999),
				"the least alpha with {edge_mode:?} is {}",
				alphas.iter().copied().fold(1., f32::min)
			);
		}
	}

	/// A row of opaque grays, a pixel to each document unit from the origin, moved across by `map` a unit for each level from neutral with its edge pixels repeated, as their gamma-encoded levels from 0 to 1.
	fn displaced_grays(grays: &[f32], map: Graphic) -> Vec<f32> {
		let data = grays.iter().map(|&gray| Color::from_gamma_srgb_channels(gray, gray, gray, 1.)).collect();
		let image = Image {
			width: grays.len() as u32,
			height: 1,
			data,
		};
		// The map lines up with the content where it lies, as the Displace node links it, and the unwired map down moves nothing
		let placement = DAffine2::from_scale(DVec2::new(grays.len() as f64, 1.));
		let displace = EffectOperation::Displace {
			mode: DisplaceMode::XAndY,
			displacement: Graphic::default(),
			angle: 135.,
			distance: 10.,
			x_displacement: graphic_types::linked_to_content(map, placement),
			y_displacement: graphic_types::linked_to_content(Graphic::default(), placement),
			offset: DVec2::splat(graphic_types::resampling::DISPLACEMENT_NEUTRAL_LEVEL),
			edge_mode: GradientSpread::Pad,
		};
		let mut item = Item::new_from_element(Raster::new_cpu(image)).with_attribute(ATTR_TRANSFORM, placement);
		graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(&displace));

		let evaluated = evaluate_raster_effects(item);
		evaluated.element().data.iter().map(|color| color.to_gamma_srgb_channels()[0]).collect()
	}

	#[test]
	fn displacement_maps_between_levels_move_the_content_by_a_fraction_of_a_unit() {
		// Two map pixels a level apart, placed across four of the content's, draw a quarter of a level past neutral at the second
		let level = |gray: f32| Color::from_gamma_srgb_channels(gray / 255., gray / 255., gray / 255., 1.);
		let map = Image {
			width: 2,
			height: 1,
			data: vec![level(128.), level(129.)],
		};
		let map = Item::new_from_element(Raster::new_cpu(map)).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::new(4., 1.)));
		let displaced = displaced_grays(&[0.2, 0.4, 0.8, 0.6], Graphic::from(map));

		// It moves a quarter of a unit right, so it reads a quarter of the way to the pixel on its left
		assert!((displaced[1] - 0.35).abs() < 1e-3, "the second pixel is {}", displaced[1]);
	}

	#[test]
	fn hidden_displacement_maps_move_nothing() {
		let grays = [0.1, 0.3, 0.9, 0.5, 0.7, 0.2];
		let across_content = DAffine2::from_scale(DVec2::new(grays.len() as f64, 1.));

		// Maps at no opacity placed across the content: a gradient, and an image under a paint overlay, an effect it can't take into its pixels
		let gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]))
			.with_attribute(ATTR_OPACITY, 0_f64)
			.with_attribute(ATTR_TRANSFORM, across_content);
		let mut image = Item::new_from_element(Raster::new_cpu(Image::new(2, 2, Color::WHITE)))
			.with_attribute(ATTR_OPACITY, 0_f64)
			.with_attribute(ATTR_TRANSFORM, across_content);
		let overlay = Adjustment::ColorOverlay {
			color: Color::BLACK,
			blend_mode: BlendMode::Normal,
			opacity: 50.,
		};
		graphic_types::stamp_effect(&mut image, graphic_types::Effect::new(&EffectOperation::Adjustment(overlay)));

		for map in [Graphic::from(gradient), Graphic::from(image)] {
			let displaced = displaced_grays(&grays, map.clone());
			let unmoved = displaced.iter().zip(grays).all(|(displaced, gray)| (displaced - gray).abs() < 1e-3);
			assert!(unmoved, "{map:?} moves the content to {displaced:?}");
		}
	}

	#[test]
	fn translucent_map_pixels_premultiply_into_8_bit_levels() {
		// Red 200 at alpha 100 premultiplies to 78.43, which the GPU's 8-bit texel holds as 78
		let image = Image {
			width: 1,
			height: 1,
			data: vec![Color::from_gamma_srgb_channels(200. / 255., 0.5, 0.5, 100. / 255.)],
		};
		let red = sample_gamma(&image, DVec2::splat(0.5))[0] * 255.;
		assert!((red - 78.).abs() < 1e-3, "the premultiplied red is {red} levels");
	}

	#[test]
	fn displacement_maps_fade_by_their_opacity_rounded_to_8_bits() {
		// Half opacity fades a layer by 128/255, while a gradient's fill fades its ramp ahead of its adjustments instead
		let half_layer = 128. / 255.;
		let mut image = Item::new_from_element(Raster::new_cpu(Image::new(2, 2, Color::WHITE))).with_attribute(ATTR_OPACITY, 0.5_f64);
		let overlay = Adjustment::ColorOverlay {
			color: Color::BLACK,
			blend_mode: BlendMode::Normal,
			opacity: 50.,
		};
		graphic_types::stamp_effect(&mut image, graphic_types::Effect::new(&EffectOperation::Adjustment(overlay)));
		let inverted_gradient = |opacity_attribute: &str| {
			let mut gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(opacity_attribute, 0.5_f64);
			graphic_types::stamp_effect(&mut gradient, graphic_types::Effect::new(&EffectOperation::Adjustment(Adjustment::Invert)));
			Graphic::from(gradient)
		};
		let nested = || Item::new_from_element(Graphic::from(Item::new_from_element(Raster::new_cpu(Image::new(2, 2, Color::WHITE)))));
		let group = Graphic::Graphic(Box::new(nested().with_attribute(ATTR_OPACITY, 0.5_f64)));
		let list = Graphic::GraphicList([nested().with_attribute(ATTR_OPACITY, 0.5_f64)].into_iter().collect());

		// Effects that change nothing leave the fill in the layer of the opacity, as without effects
		let no_strength_overlay = graphic_types::Effect::new(&EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::BLACK,
			blend_mode: BlendMode::Normal,
			opacity: 0.,
		}));
		let mut unchanged_gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(ATTR_OPACITY_FILL, 0.5_f64);
		graphic_types::stamp_effect(&mut unchanged_gradient, no_strength_overlay.clone());
		let mut unchanged_color = Item::new_from_element(Color::WHITE).with_attribute(ATTR_OPACITY_FILL, 0.5_f64);
		graphic_types::stamp_effect(&mut unchanged_color, no_strength_overlay);

		// An envelope holding only effects that change nothing draws as without them
		let unblurred = || {
			let blur = EffectOperation::Blur {
				radius_mask: Default::default(),
				radius: 0.,
				box_blur: false,
				gamma: false,
			};
			nested().with_attribute(ATTR_OPACITY, 0.5_f64).with_attribute(ATTR_EFFECTS, Effects::from_operations([blur]))
		};
		let unblurred_group = Graphic::Graphic(Box::new(unblurred()));
		let unblurred_list = Graphic::GraphicList([unblurred()].into_iter().collect());

		let maps = [
			("image under a paint overlay", Graphic::from(image), half_layer),
			("inverted gradient", inverted_gradient(ATTR_OPACITY), half_layer),
			("filled inverted gradient", inverted_gradient(ATTR_OPACITY_FILL), 0.5),
			("filled gradient under an overlay of no strength", Graphic::from(unchanged_gradient), half_layer),
			("filled color under an overlay of no strength", Graphic::from(unchanged_color), half_layer),
			("group", group, half_layer),
			("list", list, half_layer),
			("group under a blur of no radius", unblurred_group, half_layer),
			("list under a blur of no radius", unblurred_list, half_layer),
		];
		for (name, map, expected) in maps {
			let alpha = displacement_map_sampler(&map).map(|sample| sample(DVec2::splat(0.5))[3]);
			assert!(alpha.is_some_and(|alpha| (alpha - expected).abs() < 1e-6), "the {name} map draws at an alpha of {alpha:?}");
		}
	}
}
