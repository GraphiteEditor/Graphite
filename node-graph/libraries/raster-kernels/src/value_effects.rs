//! Carries out the adjustments among a color's or gradient's effects, and samples pointwise paints, for the nodes and paints that read values rather than render them.
//! A value read on its own has no pixels for the image operations among the effects (like blurs and shadows) to act on, so those are skipped.

use crate::adjustments::{PreparedAdjustment, adjust_color};
use crate::blending::overlay_paint;
use crate::generators::pattern_sampler;
use core_types::blending::BlendMode;
use core_types::graphene_hash::CacheHash;
use core_types::list::{ATTR_EFFECTS, ATTR_GRADIENT_FORM, ATTR_GRADIENT_HUE_DIRECTION, ATTR_GRADIENT_INTERPOLATION, ATTR_GRADIENT_SPACE, Item, List};
use core_types::{ATTR_BLEND_MODE, ATTR_OPACITY, ATTR_OPACITY_FILL, ATTR_TRANSFORM, Color, FallibleVec2Operations};
use glam::{DAffine2, DVec2};
use graphic_types::Graphic;
use graphic_types::adjustment::Adjustment;
use graphic_types::blend_if::{ChannelRanges, blend_ifs_acting_before, fades_content};
use graphic_types::effects::{EffectOperation, Effects};
use graphic_types::generator::GeneratorPattern;
use std::hash::{DefaultHasher, Hasher};
use std::sync::{Mutex, PoisonError};
use vector_types::{Gradient, GradientForm, GradientInterpolation, GradientSettings, GradientSpace};

/// How many adjusted gradients stay cached after the renders that used them, since paints read the same ones every render.
const MAX_CACHED_GRADIENTS: usize = 32;

/// The gradients adjusted most recently, least recent first, keyed by the hash of what they were adjusted from.
static ADJUSTED_GRADIENTS: Mutex<Vec<(u64, Gradient, GradientSettings)>> = Mutex::new(Vec::new());

/// The adjustments among the effects, in order.
pub fn adjustments(effects: &Effects) -> Vec<Adjustment> {
	effects
		.operations()
		.filter_map(|operation| match operation {
			EffectOperation::Adjustment(adjustment) => Some(adjustment),
			_ => None,
		})
		.collect()
}

/// A step a value's Blend Ifs take among its adjustments (see [`content_blend_ifs`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlendIfStep {
	/// A Blend If reads the value's colors and fades the value by these content ranges, as a fill does.
	Fade(ChannelRanges),
	/// An effect run after the first starts (see [`Effects::runs`]), taking the value as the runs before it leave it as its content at full strength.
	NextRun,
}

/// Where each Blend If among the effects that fades a value by its own colors reads it, after how many of the [`adjustments`], with where each effect run after the first starts.
/// Empty if no Blend If fades the value.
pub fn content_blend_ifs(effects: &Effects) -> Vec<(usize, BlendIfStep)> {
	let operations: Vec<EffectOperation> = effects.operations().collect();
	if !fades_content(&operations) {
		return Vec::new();
	}

	// Each run's Blend Ifs act from its own start, as the renderers draw each run's effects on the result of those before it
	let mut adjustments_before = 0;
	let mut steps = Vec::new();
	for (run_index, (_, rows)) in effects.runs().into_iter().enumerate() {
		if run_index > 0 {
			steps.push((adjustments_before, BlendIfStep::NextRun));
		}

		let run = &operations[rows];
		for (row, operation) in run.iter().enumerate() {
			let acting = blend_ifs_acting_before(run, row).into_iter().filter(|ranges| !ranges.content.show_everything());
			steps.extend(acting.map(|ranges| (adjustments_before, BlendIfStep::Fade(ranges.content))));

			adjustments_before += usize::from(matches!(operation, EffectOperation::Adjustment(_)));
		}
	}
	steps
}

/// Whether a Blend If fades a value with effects in more than one run, so later runs read and paint within the result of those before them.
pub fn blend_ifs_span_runs(effects: &Effects) -> bool {
	content_blend_ifs(effects).iter().any(|(_, step)| *step == BlendIfStep::NextRun)
}

/// The color with `adjustments` carried out on it in order.
pub fn adjusted_color(color: Color, adjustments: &[Adjustment]) -> Color {
	adjustments.iter().fold(color, |color, adjustment| adjust_color(adjustment, color))
}

/// The color an endless paint of `color` shows with `adjustments` carried out over it and its `fill` fading it, though not the paint overlays painted over it.
/// Without edges, each paint overlay blends with the paint itself, which is exact where the paint is opaque.
pub fn filled_color(color: Color, adjustments: &[Adjustment], fill: f32) -> Color {
	filled_color_with_blend_ifs(color, adjustments, &[], fill)
}

/// Like [`filled_color`], with the steps of the `blend_ifs` (see [`content_blend_ifs`]) also fading the paint by each one's content ranges where it reads the paint's colors.
pub fn filled_color_with_blend_ifs(color: Color, adjustments: &[Adjustment], blend_ifs: &[(usize, BlendIfStep)], fill: f32) -> Color {
	if fill >= 1. && blend_ifs.is_empty() {
		return adjusted_color(color, adjustments);
	}
	fill_through(color, adjustments, blend_ifs, fill, |index, color| adjust_color(&adjustments[index], color), ChannelRanges::weight)
}

/// Carries out `adjustments` over a paint faded by `fill` and the `blend_ifs` as [`filled_color_with_blend_ifs`] does, with `adjust` carrying out each one besides a paint overlay, given its index.
/// `weigh` gives how strongly a Blend If's ranges show the gamma-encoded channels it reads.
fn fill_through(
	color: Color,
	adjustments: &[Adjustment],
	blend_ifs: &[(usize, BlendIfStep)],
	fill: f32,
	adjust: impl Fn(usize, Color) -> Color,
	mut weigh: impl FnMut(&ChannelRanges, [f64; 3]) -> f64,
) -> Color {
	// Each Blend If fades the faded color by how strongly it shows the full-strength one, which each later run resets to the faded color
	let mut steps = blend_ifs.iter().peekable();
	let mut take_steps = |full: &mut Color, filled: &mut Color, adjusted_count: usize| {
		let mut weight = 1.;
		let mut faded = false;
		while let Some((_, step)) = steps.next_if(|(before, _)| *before <= adjusted_count) {
			match step {
				BlendIfStep::Fade(ranges) => {
					let [red, green, blue, _] = full.to_gamma_srgb_channels();
					weight *= weigh(ranges, [red, green, blue].map(f64::from));
					faded = true;
				}
				BlendIfStep::NextRun => {
					*filled = filled.with_alpha(filled.a() * std::mem::replace(&mut weight, 1.) as f32);
					*full = *filled;
				}
			}
		}
		*filled = filled.with_alpha(filled.a() * weight as f32);
		faded
	};

	// The color at full strength, which each paint overlay blends with, and the color the fill fades, which it paints over at full strength
	let (mut full, mut filled) = (color, color.with_alpha(color.a() * fill));

	// Once a Blend If fades them, adjustments keep the colors empty where they're empty, as the renderers keep empty pixels
	let mut faded = false;
	for (index, adjustment) in adjustments.iter().enumerate() {
		faded |= take_steps(&mut full, &mut filled, index);

		let Adjustment::ColorOverlay { color: paint, blend_mode, opacity } = *adjustment else {
			let adjusted = |color: Color| if !faded || color.a() > 0. { adjust(index, color) } else { color };
			(full, filled) = (adjusted(full), adjusted(filled));
			continue;
		};

		let strength = paint.a() * (opacity / 100.) as f32;
		let [red, green, blue, _] = overlay_paint(full, paint.with_alpha(1.), blend_mode, 1.).to_gamma_srgb_channels();
		let [under_red, under_green, under_blue, under_alpha] = filled.to_gamma_srgb_channels();

		// Premultiplied, the blended paint covers the full-strength content's alpha by its strength, over what it leaves of the faded color
		let (painted, kept) = (strength * full.a(), under_alpha * (1. - strength));
		let alpha = painted + kept;
		let mix = |over: f32, under: f32| if alpha > 0. { (over * painted + under * kept) / alpha } else { 0. };
		filled = Color::from_gamma_srgb_channels(mix(red, under_red), mix(green, under_green), mix(blue, under_blue), alpha);
		full = overlay_paint(full, paint, blend_mode, (opacity / 100.) as f32);
	}
	take_steps(&mut full, &mut filled, adjustments.len());
	filled
}

/// Carries out `adjustments` in order on any number of colors with the `fill` and the `blend_ifs` fading them, with each one's kernel prepared once.
fn prepared(adjustments: &[Adjustment], blend_ifs: &[(usize, BlendIfStep)], fill: f32) -> Box<dyn Fn(Color) -> Color> {
	let kernels: Vec<PreparedAdjustment> = adjustments.iter().map(PreparedAdjustment::new).collect();
	if fill >= 1. && blend_ifs.is_empty() {
		return Box::new(move |color| kernels.iter().fold(color, |color, kernel| kernel.adjust(color)));
	}

	let (adjustments, blend_ifs) = (adjustments.to_vec(), blend_ifs.to_vec());
	Box::new(move |color| fill_through(color, &adjustments, &blend_ifs, fill, |index, color| kernels[index].adjust(color), ChannelRanges::weight))
}

/// Tells apart the colors each channel's range of each of the `blend_ifs` shows fully, partly, or not at all, as it reads them where [`fill_through`] fades by it.
fn blend_if_regions(adjustments: &[Adjustment], blend_ifs: &[(usize, BlendIfStep)], fill: f32) -> impl Fn(Color) -> u64 {
	let kernels: Vec<PreparedAdjustment> = adjustments.iter().map(PreparedAdjustment::new).collect();
	let (adjustments, blend_ifs) = (adjustments.to_vec(), blend_ifs.to_vec());

	// Each channel's state (hidden, partly shown, or shown) is a digit in base 3, so up to ten Blend Ifs stay apart exactly
	move |color| {
		let mut region = 0_u64;
		let weigh = |ranges: &ChannelRanges, channels: [f64; 3]| {
			for weight in ranges.channel_weights(channels) {
				let state = u64::from(weight > 0.) + u64::from(weight >= 1.);
				region = region.wrapping_mul(3).wrapping_add(state);
			}
			ranges.weight(channels)
		};
		fill_through(color, &adjustments, &blend_ifs, fill, |index, color| kernels[index].adjust(color), weigh);
		region
	}
}

/// The gradient with `adjustments` carried out along its ramp, with the settings to read the result with, or `None` if there are no adjustments.
/// A `fill` below 1 fades the ramp but not the paint overlays over it, as for an endless gradient drawn with its fill opacity.
/// A stepped ramp holds each stop's color, so adjusting the stops is exact. Elsewhere an adjustment can bend the ramp between stops,
/// so the adjusted ramp is resampled into stops that interpolate linearly in gamma.
pub fn adjusted_gradient(gradient: &Gradient, settings: GradientSettings, adjustments: &[Adjustment], fill: f32) -> Option<(Gradient, GradientSettings)> {
	adjusted_gradient_with_blend_ifs(gradient, settings, adjustments, &[], fill)
}

/// Like [`adjusted_gradient`], with the `blend_ifs` also fading the ramp as [`filled_color_with_blend_ifs`] fades a color, or `None` if there are neither adjustments nor Blend Ifs.
pub fn adjusted_gradient_with_blend_ifs(
	gradient: &Gradient,
	settings: GradientSettings,
	adjustments: &[Adjustment],
	blend_ifs: &[(usize, BlendIfStep)],
	fill: f32,
) -> Option<(Gradient, GradientSettings)> {
	if adjustments.is_empty() && blend_ifs.is_empty() {
		return None;
	}

	// A gradient without stops reads as black, so its adjusted ramp is one stop of the adjusted black
	if gradient.is_empty() {
		return Some((Gradient::from(vec![prepared(adjustments, blend_ifs, fill)(Color::BLACK)]), settings));
	}

	if settings.interpolation == GradientInterpolation::Stepped {
		let adjust = prepared(adjustments, blend_ifs, fill);
		return Some((gradient.map_colors(|color| adjust(*color)), settings));
	}

	// Resampling takes thousands of evaluations for a steep adjustment, so recent results are reused
	let mut hasher = DefaultHasher::new();
	gradient.cache_hash(&mut hasher);
	settings.cache_hash(&mut hasher);
	adjustments.iter().for_each(|adjustment| adjustment.cache_hash(&mut hasher));
	for (before, step) in blend_ifs {
		hasher.write_usize(*before);
		match step {
			BlendIfStep::Fade(ranges) => {
				hasher.write_u8(0);
				ranges.cache_hash(&mut hasher);
			}
			BlendIfStep::NextRun => hasher.write_u8(1),
		}
	}
	hasher.write_u32(fill.to_bits());
	let key = hasher.finish();

	// A lock poisoned by a panic elsewhere still guards a usable cache
	let mut cached = ADJUSTED_GRADIENTS.lock().unwrap_or_else(PoisonError::into_inner);
	if let Some(index) = cached.iter().position(|(cached_key, ..)| *cached_key == key) {
		let entry = cached.remove(index);
		let result = (entry.1.clone(), entry.2);
		cached.push(entry);
		return Some(result);
	}

	// A Blend If cuts the ramp off wherever the colors it reads cross its ranges, which may lie between the resampling's probes
	let resampled = match blend_ifs.is_empty() {
		true => gradient.map_ramp(settings, prepared(adjustments, blend_ifs, fill)),
		false => gradient.map_ramp_by_regions(settings, prepared(adjustments, blend_ifs, fill), blend_if_regions(adjustments, blend_ifs, fill)),
	};
	let resampled_settings = GradientSettings {
		space: GradientSpace::RgbGamma,
		interpolation: GradientInterpolation::Linear,
		hue_direction: Default::default(),
		..settings
	};

	cached.push((key, resampled.clone(), resampled_settings));
	let excess = cached.len().saturating_sub(MAX_CACHED_GRADIENTS);
	cached.drain(..excess);

	Some((resampled, resampled_settings))
}

/// The color with the adjustments among the effects carried out on it, faded by each Blend If where it reads the color, for the paints and nodes that read the value.
pub fn color_after_effects(color: Color, effects: &Effects) -> Color {
	filled_color_with_blend_ifs(color, &adjustments(effects), &content_blend_ifs(effects), 1.)
}

/// Carries out the effects on any number of colors as [`color_after_effects`] does on one, with each adjustment's kernel prepared once.
pub fn prepared_color_after_effects(effects: &Effects) -> Box<dyn Fn(Color) -> Color> {
	prepared(&adjustments(effects), &content_blend_ifs(effects), 1.)
}

/// The gradient with the effects carried out along its ramp as [`color_after_effects`] carries them out on a color, with the settings to read the result with, or `None` with nothing to carry out.
pub fn gradient_after_effects(gradient: &Gradient, settings: GradientSettings, effects: &Effects) -> Option<(Gradient, GradientSettings)> {
	adjusted_gradient_with_blend_ifs(gradient, settings, &adjustments(effects), &content_blend_ifs(effects), 1.)
}

/// The color with its effects carried out as [`color_after_effects`] does and consumed, for nodes that read the color.
/// A color without the effects attribute is returned as it is.
pub fn evaluate_color_effects(item: Item<Color>) -> Item<Color> {
	let Some(color) = item.attribute::<Effects>(ATTR_EFFECTS).map(|effects| color_after_effects(*item.element(), effects)) else {
		return item;
	};

	let mut item = item;
	*item.element_mut() = color;
	item.remove_attribute::<Effects>(ATTR_EFFECTS);
	item
}

/// The gradient with its effects carried out along its ramp as [`gradient_after_effects`] does and consumed, for nodes that read its colors.
/// A gradient without the effects attribute is returned as it is.
pub fn evaluate_gradient_effects(item: Item<Gradient>) -> Item<Gradient> {
	let Some(effects) = item.attribute::<Effects>(ATTR_EFFECTS) else { return item };
	let settings = GradientSettings::from_item_attributes(&item);
	let adjusted = gradient_after_effects(item.element(), settings, effects);

	let mut item = item;
	let settings = match adjusted {
		Some((gradient, adjusted_settings)) => {
			*item.element_mut() = gradient;
			adjusted_settings
		}
		None => settings,
	};

	// Which attributes come out depends only on whether the effects attribute came in, not on what it holds
	item.remove_attribute::<Effects>(ATTR_EFFECTS);
	item.set_attribute(ATTR_GRADIENT_SPACE, settings.space);
	item.set_attribute(ATTR_GRADIENT_INTERPOLATION, settings.interpolation);
	item.set_attribute(ATTR_GRADIENT_HUE_DIRECTION, settings.hue_direction);
	item
}

/// Samples the paint's color at points in the space its placement maps into, faded by its opacity, for the paints that are pointwise: colors, generators, linear or radial gradients,
/// and those nested in a placement of their own or stacked in Normal mode. The paint's own adjustments are carried out first. `None` for a paint only a render can draw, like an image.
pub fn paint_sampler(paint: &Graphic) -> Option<Box<dyn Fn(DVec2) -> Color + Sync + '_>> {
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
		Graphic::Generator(item) => {
			let opacity = paint_opacity(item);
			let placement: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);
			let to_pattern = (placement.matrix2.determinant() != 0.).then(|| placement.inverse())?;
			let sample = pattern_sampler(&GeneratorPattern::of_item(item));
			Some(Box::new(move |point| faded(sample(to_pattern.transform_point2(point)), opacity)))
		}
		Graphic::Gradient(item) => {
			let opacity = paint_opacity(item);
			let item = evaluate_gradient_effects(item.clone());
			let position = gradient_position(&item)?;
			let evaluator = item.element().evaluator(GradientSettings::from_item_attributes(&item));
			Some(Box::new(move |point| faded(evaluator.evaluate(position(point)), opacity)))
		}
		Graphic::Graphic(item) => nested_sampler(item.element(), &|key| item.attributes().get_any(key)),
		Graphic::GraphicList(list) => Some(Box::new(stacked_sampler(list)?)),
		_ => None,
	}
}

/// Samples a graphic nested within an envelope, with the `attribute` lookup giving its placement and opacity, or `None` if the envelope holds effects that change something, which only the renderers carry out.
fn nested_sampler<'a>(element: &'a Graphic, attribute: &dyn Fn(&str) -> Option<&'a dyn std::any::Any>) -> Option<Box<dyn Fn(DVec2) -> Color + Sync + 'a>> {
	let read = |key: &str| attribute(key).and_then(|value| value.downcast_ref::<f64>()).copied().unwrap_or(1.);
	let effects = attribute(ATTR_EFFECTS).and_then(|value| value.downcast_ref::<Effects>());
	if effects.is_some_and(|effects| !effects.change_nothing()) {
		return None;
	}

	let placement = attribute(ATTR_TRANSFORM).and_then(|value| value.downcast_ref::<DAffine2>()).copied().unwrap_or_default();
	let to_nested = (placement.matrix2.determinant() != 0.).then(|| placement.inverse())?;
	let opacity = (read(ATTR_OPACITY) * read(ATTR_OPACITY_FILL)) as f32;

	let sample = paint_sampler(element)?;
	Some(Box::new(move |point| {
		let color = sample(to_nested.transform_point2(point));
		color.with_alpha(color.a() * opacity)
	}))
}

/// Samples each graphic of the `list` over those before it, compositing their premultiplied gamma-encoded channels, or `None` if one blends by a mode other than Normal, which only the renderers mix.
fn stacked_sampler(list: &List<Graphic>) -> Option<impl Fn(DVec2) -> Color + Sync + '_> {
	let samplers = (0..list.len())
		.map(|index| {
			let attribute = |key: &str| list.attribute_any(key, index);
			let normal = attribute(ATTR_BLEND_MODE)
				.and_then(|blend_mode| blend_mode.downcast_ref::<BlendMode>())
				.is_none_or(|&blend_mode| blend_mode == BlendMode::Normal);
			normal.then(|| nested_sampler(list.element(index)?, &attribute)).flatten()
		})
		.collect::<Option<Vec<_>>>()?;

	Some(move |point| {
		let [red, green, blue, alpha] = samplers.iter().fold([0.; 4], |beneath: [f32; 4], sampler| {
			let [red, green, blue, alpha] = sampler(point).to_gamma_srgb_channels();
			let over = [red * alpha, green * alpha, blue * alpha, alpha];
			std::array::from_fn(|channel| over[channel] + beneath[channel] * (1. - over[3]))
		});
		match alpha > 0. {
			true => Color::from_gamma_srgb_channels(red / alpha, green / alpha, blue / alpha, alpha.min(1.)),
			false => Color::TRANSPARENT,
		}
	})
}

/// The alpha multiplier an item's opacity attributes apply when it serves as a paint.
fn paint_opacity<T>(item: &Item<T>) -> f32 {
	(item.attribute_cloned_or::<f64>(ATTR_OPACITY, 1.) * item.attribute_cloned_or::<f64>(ATTR_OPACITY_FILL, 1.)) as f32
}

/// How far along the gradient each point lies, by its form and placement, or `None` where its placement collapses it.
pub fn gradient_position(item: &Item<Gradient>) -> Option<Box<dyn Fn(DVec2) -> f64 + Sync>> {
	let placement: DAffine2 = item.attribute_cloned_or_default(ATTR_TRANSFORM);

	match item.attribute_cloned_or_default::<GradientForm>(ATTR_GRADIENT_FORM) {
		// Measured along the line across the bands, which stay parallel to the placement's sheared y axis as the renderers draw them
		GradientForm::Linear => {
			let axis = placement.matrix2.x_axis;
			let line = axis.try_project_onto(placement.matrix2.y_axis.perp()).unwrap_or(axis);
			let origin = placement.translation;
			(line.length_squared() > 0.).then(|| Box::new(move |point: DVec2| (point - origin).dot(line) / line.length_squared()) as Box<dyn Fn(DVec2) -> f64 + Sync>)
		}
		GradientForm::Radial => {
			let to_unit = (placement.matrix2.determinant() != 0.).then(|| placement.inverse())?;
			Some(Box::new(move |point| to_unit.transform_point2(point).length()))
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::blending::BlendMode;

	fn gamma(color: Color) -> [f32; 4] {
		color.to_gamma_srgb_channels()
	}

	fn close(actual: [f32; 4], expected: [f32; 4]) -> bool {
		actual.iter().zip(expected).all(|(actual, expected)| (actual - expected).abs() < 1e-4)
	}

	/// The `element` with each row stamped on it while it's placed by the row's scale, so a row stamped at a new scale starts a run of its own.
	fn stamped<T>(element: T, rows: &[(EffectOperation, f64)]) -> Item<T> {
		let mut item = Item::new_from_element(element);
		for (operation, scale) in rows {
			item.set_attribute(core_types::ATTR_TRANSFORM, glam::DAffine2::from_scale(glam::DVec2::splat(*scale)));
			graphic_types::stamp_effect(&mut item, graphic_types::Effect::new(operation));
		}
		item
	}

	#[test]
	fn paint_overlays_mix_in_gamma_unfaded_by_the_fill() {
		let half_white = [Adjustment::ColorOverlay {
			color: Color::WHITE,
			blend_mode: BlendMode::Normal,
			opacity: 50.,
		}];

		// Half of white over black is the middle gray of gamma-encoded channels
		assert!(close(gamma(filled_color(Color::BLACK, &half_white, 1.)), [0.5, 0.5, 0.5, 1.]));

		// With no fill, the black is gone, but the overlay still paints at half strength
		assert!(close(gamma(filled_color(Color::BLACK, &half_white, 0.)), [1., 1., 1., 0.5]));

		// At half fill, the overlay covers half and the faded black shows through a quarter
		assert!(close(gamma(filled_color(Color::BLACK, &half_white, 0.5)), [2. / 3., 2. / 3., 2. / 3., 0.75]));
	}

	#[test]
	fn consumed_effects_fade_values_by_their_blend_ifs_where_they_read_the_colors() {
		use graphic_types::blend_if::BlendIfRanges;

		// Shown only where the gray is at least half
		let mut hides_darks = BlendIfRanges::default();
		hides_darks.content.gray.falloff_start = 50.;
		hides_darks.content.gray.range_start = 50.;
		let blend_if = EffectOperation::BlendIf(Box::new(hides_darks));
		let invert = EffectOperation::Adjustment(Adjustment::Invert);
		let red = EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::RED,
			blend_mode: BlendMode::Normal,
			opacity: 100.,
		});
		let black_through = |operations: Vec<EffectOperation>| evaluate_color_effects(Item::new_from_element(Color::BLACK).with_attribute(ATTR_EFFECTS, Effects::from_operations(operations)));

		// Black is hidden, whether inverted after the Blend If reads it or not, but shows once inverted before
		assert_eq!(black_through(vec![blend_if.clone()]).element().a(), 0.);
		assert_eq!(black_through(vec![blend_if.clone(), invert.clone()]).element().a(), 0.);
		assert!(close(gamma(*black_through(vec![invert, blend_if.clone()]).element()), [1.; 4]));

		// An overlay after it paints over the hidden color at full strength, as over a fill of none, and the effects are consumed
		let overlaid = black_through(vec![blend_if.clone(), red]);
		assert!(close(gamma(*overlaid.element()), [1., 0., 0., 1.]));
		assert!(overlaid.attribute::<Effects>(ATTR_EFFECTS).is_none());

		// A gradient's dark start is hidden and its light end shown
		let gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(ATTR_EFFECTS, Effects::from_operations([blend_if]));
		let evaluated = evaluate_gradient_effects(gradient);
		let settings = GradientSettings::from_item_attributes(&evaluated);
		assert!(evaluated.element().evaluate(0., settings).a() < 1e-6);
		assert!(close(gamma(evaluated.element().evaluate(1., settings)), [1.; 4]));
	}

	#[test]
	fn consumed_values_fade_by_blend_ifs_reading_each_effect_run_as_the_runs_before_it_leave_it() {
		use graphic_types::blend_if::BlendIfRanges;

		// Shown only where the gray is at least half
		let mut hides_darks = BlendIfRanges::default();
		hides_darks.content.gray.falloff_start = 50.;
		hides_darks.content.gray.range_start = 50.;
		let blend_if = EffectOperation::BlendIf(Box::new(hides_darks));
		let overlay = |color: Color| {
			EffectOperation::Adjustment(Adjustment::ColorOverlay {
				color,
				blend_mode: BlendMode::Normal,
				opacity: 100.,
			})
		};

		// White painted blue is read as blue by a Blend If after a scale, which hides it, but in the same run the Blend If reads the white beneath the overlay
		let color_through = |color: Color, rows: &[(EffectOperation, f64)]| *evaluate_color_effects(stamped(color, rows)).element();
		assert_eq!(color_through(Color::WHITE, &[(overlay(Color::BLUE), 1.), (blend_if.clone(), 2.)]).a(), 0.);
		assert!(close(gamma(color_through(Color::WHITE, &[(overlay(Color::BLUE), 1.), (blend_if.clone(), 1.)])), [0., 0., 1., 1.]));

		// Black hidden before a scale leaves nothing for an overlay after it to paint within
		assert_eq!(color_through(Color::BLACK, &[(blend_if.clone(), 1.), (overlay(Color::RED), 2.)]).a(), 0.);
		assert!(close(gamma(color_through(Color::BLACK, &[(blend_if.clone(), 1.), (overlay(Color::RED), 1.)])), [1., 0., 0., 1.]));

		// A ramp painted blue is hidden all along by a Blend If after a scale
		let ramp = stamped(Gradient::from(vec![Color::BLACK, Color::WHITE]), &[(overlay(Color::BLUE), 1.), (blend_if, 2.)]);
		let evaluated = evaluate_gradient_effects(ramp);
		let settings = GradientSettings::from_item_attributes(&evaluated);
		for t in [0., 0.25, 0.75, 1.] {
			let shown = evaluated.element().evaluate(t, settings);
			assert!(shown.a() < 1e-6, "hidden at {t}: {:?}", gamma(shown));
		}
	}

	#[test]
	fn values_a_blend_if_hides_stay_hidden_through_adjustments_raising_alpha_as_rasters_do() {
		use graphic_types::EffectKind;
		use graphic_types::blend_if::BlendIfRanges;

		// Shown only where the gray is at least half
		let mut hides_darks = BlendIfRanges::default();
		hides_darks.content.gray.falloff_start = 50.;
		hides_darks.content.gray.range_start = 50.;
		let blend_if = EffectOperation::BlendIf(Box::new(hides_darks));
		let make_opaque = EffectOperation::default_for(EffectKind::MakeOpaque);
		let red = EffectOperation::Adjustment(Adjustment::ColorOverlay {
			color: Color::RED,
			blend_mode: BlendMode::Normal,
			opacity: 100.,
		});

		// Black consumed as a color, which the GPU's render of a raster of it agrees with (`blend_ifs_hide_rasters_through_adjustments_raising_alpha_as_they_hide_values` in wgpu-executor)
		let black_through = |rows: &[(EffectOperation, f64)]| *evaluate_color_effects(stamped(Color::BLACK, rows)).element();

		// Hidden black stays hidden when made opaque, in its run or the next, where an overlay finds nothing to paint within either
		let hidden = [
			("made opaque", vec![(blend_if.clone(), 1.), (make_opaque.clone(), 1.)]),
			("made opaque in the next run", vec![(blend_if.clone(), 1.), (make_opaque.clone(), 2.)]),
			("made opaque and painted in the next run", vec![(blend_if.clone(), 1.), (make_opaque.clone(), 2.), (red.clone(), 2.)]),
		];
		for (name, rows) in hidden {
			assert_eq!(black_through(&rows).a(), 0., "black {name}");
		}

		// In its own run, an overlay still paints within the full-strength black
		let painted = black_through(&[(blend_if.clone(), 1.), (make_opaque.clone(), 1.), (red, 1.)]);
		assert!(close(gamma(painted), [1., 0., 0., 1.]), "{:?}", gamma(painted));

		// A ramp made opaque stays hidden where it's dark, in the Blend If's run or the next
		for scale in [1., 2.] {
			let ramp = stamped(Gradient::from(vec![Color::BLACK, Color::WHITE]), &[(blend_if.clone(), 1.), (make_opaque.clone(), scale)]);
			let evaluated = evaluate_gradient_effects(ramp);
			let settings = GradientSettings::from_item_attributes(&evaluated);
			for (t, alpha) in [(0., 0.), (0.25, 0.), (0.75, 1.), (1., 1.)] {
				let shown = evaluated.element().evaluate(t, settings).a();
				assert!((shown - alpha).abs() < 1e-6, "the alpha at {t} with the scale {scale} is {shown}");
			}
		}
	}

	#[test]
	fn a_ramp_keeps_the_band_a_blend_if_shows_between_where_resampling_probes_it() {
		use graphic_types::blend_if::{BlendIfRanges, BlendRange};

		// Shown only where the gray lies from 30% to 40%, which neither end of the ramp nor any of its quarter points lands within
		let mut band = BlendIfRanges::default();
		band.content.gray = BlendRange {
			falloff_start: 30.,
			range_start: 30.,
			range_end: 40.,
			falloff_end: 40.,
		};
		let effects = Effects::from_operations([EffectOperation::BlendIf(Box::new(band))]);
		let gamma_settings = GradientSettings {
			space: GradientSpace::RgbGamma,
			interpolation: GradientInterpolation::Linear,
			..Default::default()
		};
		let (resampled, settings) = gradient_after_effects(&Gradient::from(vec![Color::BLACK, Color::WHITE]), gamma_settings, &effects).expect("the Blend If fades the ramp");

		// The band shows its own grays from level 77 to 102, which lie from 30% to just past 40% along the ramp, with sharp edges
		for t in [0.301, 0.35, 0.4] {
			let shown = resampled.evaluate(t, settings);
			assert!(close(gamma(shown), [t as f32, t as f32, t as f32, 1.]), "the band shows at {t}: {:?}", gamma(shown));
		}
		for t in [0., 0.25, 0.299, 0.403, 0.5, 0.75, 1.] {
			assert!(resampled.evaluate(t, settings).a() < 1e-6, "hidden at {t}");
		}
	}

	#[test]
	fn pointwise_paints_sample_their_colors_where_their_placements_put_them() {
		use glam::{DAffine2, DVec2};
		use graphic_types::{Effect, Generator, Graphic, stamp_effect};

		// A gradient 100 units across from (10, 0): halfway along a linear one at x = 60 on any row, and a radial one at a distance of 50
		let ramp = || Gradient::from(vec![Color::BLACK, Color::WHITE]);
		let halfway = gamma(ramp().evaluate(0.5, GradientSettings::default()));
		let placement = DAffine2::from_translation(DVec2::new(10., 0.)) * DAffine2::from_scale(DVec2::splat(100.));
		let linear = Item::new_from_element(ramp()).with_attribute(ATTR_TRANSFORM, placement);
		let linear_paint = Graphic::Gradient(linear.clone());
		let sample = paint_sampler(&linear_paint).expect("a linear gradient is pointwise");
		assert!(close(gamma(sample(DVec2::new(60., 37.))), halfway));
		let radial = linear.with_attribute(ATTR_GRADIENT_FORM, GradientForm::Radial).with_attribute(ATTR_OPACITY, 0.5);
		let radial = Graphic::Gradient(radial);
		let sample = paint_sampler(&radial).expect("a radial gradient is pointwise");
		assert!(close(gamma(sample(DVec2::new(40., 40.))), [halfway[0], halfway[1], halfway[2], 0.5]), "faded by its opacity");

		// A generator samples its own space where its placement puts it
		let noise = Item::new_from_element(Generator::Noise).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(2.)));
		let expected = pattern_sampler(&GeneratorPattern::of_item(&noise))(DVec2::new(2., 3.));
		assert_eq!(paint_sampler(&Graphic::Generator(noise)).expect("a generator is pointwise")(DVec2::new(4., 6.)), expected);

		// Half-transparent red nested in an envelope at half opacity, stacked over blue, which a nested envelope with effects or a blend mode other than Normal can't be
		let red = Item::new_from_element(Graphic::Color(Item::new_from_element(Color::RED.with_alpha(0.5))));
		let envelope = Item::new_from_element(Graphic::Graphic(Box::new(red))).with_attribute(ATTR_OPACITY, 0.5);
		let blue = Item::new_from_element(Graphic::Color(Item::new_from_element(Color::BLUE)));
		let stack: List<Graphic> = [blue.clone(), envelope.clone()].into_iter().collect();
		let stack = Graphic::GraphicList(stack);
		let sample = paint_sampler(&stack).expect("a stack of colors is pointwise");
		assert!(close(gamma(sample(DVec2::ZERO)), [0.25, 0., 0.75, 1.]), "{:?}", gamma(sample(DVec2::ZERO)));

		let mut adjusted = envelope.clone();
		stamp_effect(&mut adjusted, Effect::new(&EffectOperation::Adjustment(Adjustment::Invert)));
		assert!(
			paint_sampler(&Graphic::GraphicList([blue.clone(), adjusted].into_iter().collect())).is_none(),
			"an envelope's effects need a render"
		);
		let multiplied = envelope.with_attribute(ATTR_BLEND_MODE, BlendMode::Multiply);
		assert!(paint_sampler(&Graphic::GraphicList([blue, multiplied].into_iter().collect())).is_none(), "only renders mix blend modes");
	}

	#[test]
	fn a_gradient_without_stops_adjusts_the_black_it_reads_as() {
		let empty = Gradient::from(Vec::<Color>::new());
		for interpolation in [GradientInterpolation::default(), GradientInterpolation::Stepped] {
			let settings = GradientSettings { interpolation, ..Default::default() };
			let adjusted = adjusted_gradient(&empty, settings, &[Adjustment::Invert], 1.).map(|(gradient, _)| gradient);
			assert_eq!(adjusted, Some(Gradient::from(vec![Color::WHITE])), "{interpolation:?}");
		}
	}
}
