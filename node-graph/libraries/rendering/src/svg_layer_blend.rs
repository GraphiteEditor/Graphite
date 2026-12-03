//! Layers in the blend modes `mix-blend-mode` lacks, or below a full fill moving them toward neutral in Color Dodge and Color Burn, built all natively from what SVG composites,
//! over a copy of what lies beneath (see [`SvgRender::backdrop_copy`]).
//! The layer's alpha, times [`layer_fill_shown`] where its fill moves it toward neutral, shows an opaque result: the layer made opaque, and over it the blend, shown by the alpha of what lies beneath,
//! as the W3C's general formula mixes them. The blend draws the layer, recolored and made opaque, over an opaque copy of what lies beneath, where `s` is the layer moved toward neutral by its fill:
//! - Linear Burn, Subtract: Lighten by `x`, then Difference by `x`, which leaves `max(0, b - x)` exactly, for `x` of `1 - s` or `s`.
//! - Linear Dodge: that over the inverted copy, inverted back. Linear Light: Linear Burn by `2s`, then Linear Dodge by `2s - 1`.
//! - Hard Mix: at full strength, the copy where it and the layer sum to white exactly, and white where they sum past it, each where Color Dodge reaches white.
//!   Below it, Linear Burn by `q (1 - s)`, stretched by `1 / (1 - q)`.
//! - Divide: Color Dodge by the inverted layer. Pin Light: Darken by `2s`, then Lighten by `2s - 1`. Vivid Light: Color Burn by `2s`, then Color Dodge by `2s - 1`.
//! - Darker Color, Lighter Color: the layer over the copy, masked to where Luminosity moves the copy's color down (or up) by a level or more.
//! - Color Dodge, Color Burn: themselves by `s`.

use crate::renderer::{RenderParams, SvgRender, SvgSegment};
use crate::svg_backdrop::BackdropCopy;
use crate::svg_blend_if::with_unreadable_covered;
use core_types::blending::{BlendMode, layer_fill_shown};
use core_types::uuid::generate_uuid;
use glam::DVec2;
use std::fmt::Write;

/// A layer blending by a mode `mix-blend-mode` lacks, with what it reads to blend onto what lies beneath.
pub(crate) struct SvgLayerBlend {
	blend_mode: BlendMode,
	/// The copy of what lies beneath, taken before any of the item is drawn, or `None` with nothing beneath.
	copy: Option<BackdropCopy>,
	/// The region of the current user space the layer covers, which the blend's filters and masks cover too.
	region: [DVec2; 2],
	/// The fill moving the layer toward the mode's neutral color (see [`BlendMode::fill_moves_layer_toward_neutral`]), or 1 where the layer is faded by its fill already.
	fill: f64,
}

impl SvgLayerBlend {
	/// Copies what lies beneath the `region` of the current user space, before any of the layer is drawn, for it to blend onto by the mode.
	pub(crate) fn new(render: &mut SvgRender, render_params: &RenderParams, blend_mode: BlendMode, region: [DVec2; 2], fill: f64) -> Self {
		Self {
			blend_mode,
			copy: render.backdrop_copy(render_params, region, 0., true),
			region,
			fill,
		}
	}

	/// The blend of another layer of the same item by its own `blend_mode` at full strength, onto the same copy of what lies beneath.
	pub(crate) fn with_mode(&self, blend_mode: BlendMode) -> Self {
		Self {
			blend_mode,
			copy: self.copy.clone(),
			region: self.region,
			fill: 1.,
		}
	}

	/// Whether the layer blends onto what lies beneath, rather than over nothing.
	pub(crate) fn blends(&self) -> bool {
		self.copy.is_some() && recipe(self.blend_mode, self.fill).is_some()
	}

	/// Whether the blend moves the layer toward the mode's neutral color by a fill below full, which the layer itself then leaves out.
	pub(crate) fn moves_by_fill(&self) -> bool {
		self.fill < 1.
	}
}

/// A map of each straight color channel, `scale × channel + offset`, clamped to 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Recolor {
	scale: f64,
	offset: f64,
}

impl Recolor {
	const IDENTITY: Self = Self { scale: 1., offset: 0. };
	const INVERT: Self = Self { scale: -1., offset: 1. };
}

/// One step building a mode SVG lacks: the layer recolored and made opaque, then drawn by a native mode.
#[derive(Clone, Copy, Debug)]
struct BlendStep {
	recolor: Recolor,
	blend_mode: BlendMode,
}

/// A stage of steps over its base (the copy of what lies beneath, or the stage before), recolored, whose result it then recolors by `stretch`.
#[derive(Clone, Debug)]
struct BlendStage {
	base: Recolor,
	steps: Vec<BlendStep>,
	stretch: Recolor,
}

/// How SVG builds a mode it lacks over an opaque copy of what lies beneath.
#[derive(Clone, Debug)]
enum BlendRecipe {
	Stages(Vec<BlendStage>),
	/// Hard Mix at full strength: the copy where it and the layer sum to white exactly, and white where they sum past it.
	HardMixThreshold,
	/// The layer's whole color where its luma is lower than that of what lies beneath, or higher if `lighter`.
	Pick {
		lighter: bool,
	},
}

/// The recipe for a mode SVG lacks at the `fill` moving the layer's color toward neutral where the mode does that, or `None` for a mode SVG has at it.
fn recipe(blend_mode: BlendMode, fill: f64) -> Option<BlendRecipe> {
	use BlendMode::*;

	let step = |scale: f64, offset: f64, blend_mode: BlendMode| BlendStep {
		recolor: Recolor { scale, offset },
		blend_mode,
	};
	// Lightening by `x`, then the difference from it, leaves `max(0, b - x)` in whole levels
	let burn_by = |scale: f64, offset: f64| vec![step(scale, offset, Lighten), step(scale, offset, Difference)];
	let stage = |base: Recolor, steps: Vec<BlendStep>, stretch: Recolor| BlendStage { base, steps, stretch };
	let (identity, invert) = (Recolor::IDENTITY, Recolor::INVERT);
	let steepness = 255. * fill / 256.;

	let stages = match blend_mode {
		LinearBurn => vec![stage(identity, burn_by(-fill, fill), identity)],
		Subtract => vec![stage(identity, burn_by(1., 0.), identity)],
		LinearDodge => vec![stage(invert, burn_by(fill, 0.), invert)],
		LinearLight => vec![stage(identity, burn_by(-2. * fill, fill), identity), stage(invert, burn_by(2. * fill, -fill), invert)],
		HardMix if fill >= 1. => return Some(BlendRecipe::HardMixThreshold),
		HardMix => vec![stage(
			identity,
			burn_by(-steepness, steepness),
			Recolor {
				scale: 1. / (1. - steepness),
				offset: 0.,
			},
		)],
		Divide => vec![stage(identity, vec![step(-1., 1., ColorDodge)], identity)],
		ColorDodge if fill < 1. => vec![stage(identity, vec![step(fill, 0., ColorDodge)], identity)],
		ColorBurn if fill < 1. => vec![stage(identity, vec![step(fill, 1. - fill, ColorBurn)], identity)],
		PinLight => vec![stage(identity, vec![step(2., 0., Darken), step(2., -1., Lighten)], identity)],
		VividLight => vec![stage(identity, vec![step(2. * fill, 1. - fill, ColorBurn), step(2. * fill, -fill, ColorDodge)], identity)],
		DarkerColor => return Some(BlendRecipe::Pick { lighter: false }),
		LighterColor => return Some(BlendRecipe::Pick { lighter: true }),
		_ => return None,
	};
	Some(BlendRecipe::Stages(stages))
}

/// The filters and masks one blended layer writes into the render's defs, each within the layer's region.
struct BlendDefs<'a> {
	defs: &'a mut String,
	region: String,
	uuid: u64,
	recolors: Vec<(Recolor, String)>,
}

impl BlendDefs<'_> {
	/// Writes a def named `name` with the `tag`, the `attributes` past its ID, and the `children`, returning a reference to it.
	fn write(&mut self, name: &str, tag: &str, attributes: &str, children: &str) -> String {
		let id = format!("layer-blend-{name}-{}", self.uuid);
		write!(self.defs, r#"<{tag} id="{id}" {attributes} {}>{children}</{tag}>"#, self.region).unwrap();
		format!("url(#{id})")
	}

	/// A filter named `name` of the `primitives` on gamma-encoded colors.
	fn filter(&mut self, name: &str, primitives: &str) -> String {
		self.write(name, "filter", r#"filterUnits="userSpaceOnUse" color-interpolation-filters="sRGB""#, primitives)
	}

	/// A mask named `name` showing what the `markup` covers, by its alpha.
	fn mask(&mut self, name: &str, markup: &str) -> String {
		self.write(name, "mask", r#"mask-type="alpha" maskUnits="userSpaceOnUse""#, markup)
	}

	/// A filter making what it draws opaque in its straight color, recolored, written once for each recoloring.
	fn recolor(&mut self, recolor: Recolor) -> String {
		if let Some((_, reference)) = self.recolors.iter().find(|(written, _)| *written == recolor) {
			return reference.clone();
		}

		let Recolor { scale, offset } = recolor;
		let name = format!("recolor-{}", self.recolors.len());
		let reference = self.filter(
			&name,
			&format!(r#"<feColorMatrix type="matrix" values="{scale} 0 0 0 {offset} 0 {scale} 0 0 {offset} 0 0 {scale} 0 {offset} 0 0 0 0 1" />"#),
		);
		self.recolors.push((recolor, reference.clone()));
		reference
	}
}

/// What a blended layer draws around it, with its defs written.
struct BlendGroups {
	/// The attributes of each group around the layer made opaque and the blend over it, outermost first.
	around: Vec<Vec<(&'static str, String)>>,
	/// The filter making the layer opaque, beneath the blend.
	opaque: String,
	/// The ID the layer's own group takes, for copies of it to reference.
	layer_id: String,
	/// The blend's markup, drawn over the layer made opaque, which copies of what lies beneath leave out so they never nest.
	blended: String,
}

/// Writes the defs of the `blend` of a layer at `opacity` and returns what it draws around the layer, or `None` with nothing beneath to blend onto.
fn blend_groups(render: &mut SvgRender, blend: &SvgLayerBlend, opacity: f32) -> Option<BlendGroups> {
	let (Some(copy), Some(recipe)) = (&blend.copy, recipe(blend.blend_mode, blend.fill)) else {
		return None;
	};

	let uuid = generate_uuid();
	let layer_id = format!("layer-blend-layer-{uuid}");
	let [min, max] = blend.region;
	let mut defs = BlendDefs {
		defs: &mut render.svg_defs,
		region: format!(r#"x="{}" y="{}" width="{}" height="{}""#, min.x, min.y, max.x - min.x, max.y - min.y),
		uuid,
		recolors: Vec::new(),
	};

	// Copies of the layer reference it, and masks read what lies beneath from an image or a copy covering what they can't draw
	let layer = format!(r##"<use href="#{layer_id}" />"##);
	let beneath_in_mask = if copy.image { copy.markup.clone() } else { with_unreadable_covered(&copy.markup, "#000000") };
	let opaque = defs.recolor(Recolor::IDENTITY);
	let drawn = |filter: &str, blend_mode: BlendMode, markup: &str| format!(r#"<g filter="{filter}" style="{}">{markup}</g>"#, blend_mode.render().trim());

	let blend_markup = match recipe {
		// Each stage's steps blend over its base alone, within a group recoloring what they leave
		BlendRecipe::Stages(stages) => {
			let mut result = copy.markup.clone();
			for stage in stages {
				let base = format!(r#"<g filter="{}">{result}</g>"#, defs.recolor(stage.base));
				let steps: String = stage.steps.iter().map(|step| drawn(&defs.recolor(step.recolor), step.blend_mode, &layer)).collect();
				result = format!(r#"<g filter="{}">{base}{steps}</g>"#, defs.recolor(stage.stretch));
			}
			result
		}
		// Color Dodge reaches white exactly where the layer and the copy sum to white or past it, or past it alone for the layer a level darker
		BlendRecipe::HardMixThreshold => {
			let white = defs.filter("white", r#"<feComponentTransfer><feFuncR type="linear" slope="255" intercept="-254" /><feFuncG type="linear" slope="255" intercept="-254" /><feFuncB type="linear" slope="255" intercept="-254" /></feComponentTransfer>"#);
			let mut reaches_white = |offset: f64| {
				format!(
					r#"<g filter="{opaque}">{}</g>{}"#,
					copy.markup,
					drawn(&defs.recolor(Recolor { scale: 1., offset }), BlendMode::ColorDodge, &layer)
				)
			};
			let (sums_to_white, sums_past_white) = (reaches_white(0.), reaches_white(-1. / 255.));
			format!(
				r#"<g filter="{opaque}">{}</g><g filter="{white}" style="mix-blend-mode: multiply;">{sums_to_white}</g><g filter="{white}" style="mix-blend-mode: lighten;">{sums_past_white}</g>"#,
				copy.markup
			)
		}
		// Luminosity moves the copy's color by the layer's luma less its own, which the change in any channel shows the direction of
		BlendRecipe::Pick { lighter } => {
			let any_channel = defs.filter("any-channel", r#"<feColorMatrix type="matrix" values="0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 255 255 255 0 0" />"#);
			let toward = if lighter { BlendMode::Lighten } else { BlendMode::Darken };
			let moved = format!(
				r#"<g filter="{any_channel}"><g filter="{opaque}">{beneath_in_mask}</g>{}{}{}</g>"#,
				drawn(&opaque, BlendMode::Luminosity, &layer),
				drawn(&opaque, toward, &beneath_in_mask),
				drawn(&opaque, BlendMode::Difference, &beneath_in_mask)
			);
			let picked = defs.mask("picked", &moved);
			format!(r#"<g filter="{opaque}">{}</g><g filter="{opaque}" mask="{picked}">{layer}</g>"#, copy.markup)
		}
	};

	// The blend shows by the alpha of what lies beneath, and the whole by the layer's own alpha, at its opacity
	let beneath = defs.mask("beneath", &beneath_in_mask);
	let blended = format!(r#"<g mask="{beneath}">{blend_markup}</g>"#);
	let mut outer = vec![("mask", defs.mask("shown", &layer))];
	if opacity < 1. {
		outer.push(("opacity", opacity.to_string()));
	}
	let mut around = vec![outer];

	// A fill moving the layer toward neutral shows it by how much lies beneath, by a table of each level of alpha there
	if blend.fill < 1. {
		let table: Vec<String> = (0..=255).map(|level| format!("{:.5}", layer_fill_shown(level as f32 / 255., blend.fill as f32))).collect();
		let weight = defs.filter(
			"fill-weight",
			&format!(r#"<feComponentTransfer><feFuncA type="table" tableValues="{}" /></feComponentTransfer>"#, table.join(" ")),
		);
		around.push(vec![("mask", defs.mask("fill-shown", &format!(r#"<g filter="{weight}">{beneath_in_mask}</g>"#)))]);
	}

	Some(BlendGroups { around, opaque, layer_id, blended })
}

/// Draws the layer `draw_layer` draws, blended by the mode onto what lies beneath it and faded by `opacity`.
pub(crate) fn draw_blended_layer(render: &mut SvgRender, blend: &SvgLayerBlend, opacity: f32, draw_layer: impl FnOnce(&mut SvgRender)) {
	let Some(BlendGroups { around, opaque, layer_id, blended }) = blend_groups(render, blend, opacity) else {
		// Over nothing, the layer shows as it is, faded by a fill it would otherwise move toward neutral
		let opacity = opacity as f64 * blend.fill;
		return render.parent_tag(
			"g",
			|attributes| {
				if opacity < 1. {
					attributes.push("opacity", opacity.to_string());
				}
			},
			draw_layer,
		);
	};

	nest_groups(render, &around, |render| {
		render.parent_tag(
			"g",
			|attributes| attributes.push("filter", opaque),
			|render| render.parent_tag("g", |attributes| attributes.push("id", layer_id), draw_layer),
		);
		render.leaf_node(SvgSegment::Backdrop(blended));
	});
}

/// Wraps the markup drawn since the segment at `start`, an image of the layer the GPU renders, in what [`draw_blended_layer`] draws around a layer. Returns whether it blends.
pub(crate) fn wrap_blended_layer(render: &mut SvgRender, blend: &SvgLayerBlend, opacity: f32, start: usize) -> bool {
	let Some(BlendGroups { around, opaque, layer_id, blended }) = blend_groups(render, blend, opacity) else {
		return false;
	};

	let opening = |attributes: &Vec<(&'static str, String)>| format!("<g{}>", attributes.iter().map(|(name, value)| format!(r#" {name}="{value}""#)).collect::<String>());
	let mut opened: String = around.iter().map(opening).collect();
	write!(opened, r#"<g filter="{opaque}"><g id="{layer_id}">"#).unwrap();
	render.svg.insert(start, opened.into());
	render.svg.push("</g></g>".into());
	render.svg.push(SvgSegment::Backdrop(blended));
	render.svg.push("</g>".repeat(around.len()).into());
	true
}

/// Opens a group of each of the `groups`' attributes, outermost first, around what `inner` draws.
fn nest_groups(render: &mut SvgRender, groups: &[Vec<(&'static str, String)>], inner: impl FnOnce(&mut SvgRender)) {
	let Some((attributes, nested)) = groups.split_first() else { return inner(render) };
	render.parent_tag(
		"g",
		|tag| attributes.iter().for_each(|(name, value)| tag.push(*name, value.clone())),
		|render| nest_groups(render, nested, inner),
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	use raster_kernels::layer_blending::{blend_layer_pixel, blend_pixel};

	/// The modes SVG builds from native compositing.
	const MODES: [BlendMode; 10] = [
		BlendMode::LinearBurn,
		BlendMode::DarkerColor,
		BlendMode::LinearDodge,
		BlendMode::LighterColor,
		BlendMode::VividLight,
		BlendMode::LinearLight,
		BlendMode::PinLight,
		BlendMode::HardMix,
		BlendMode::Subtract,
		BlendMode::Divide,
	];

	/// The modes SVG has, which it builds from native compositing too below a full fill moving the layer toward neutral.
	const BELOW_FULL_FILL: [BlendMode; 2] = [BlendMode::ColorDodge, BlendMode::ColorBurn];

	/// A value as the 8-bit buffers browsers hold the results of filters and groups in keep it.
	fn quantized(value: f64) -> f64 {
		(value.clamp(0., 1.) * 255.).round() / 255.
	}

	/// The opaque color an opaque `source` composites natively by the mode onto an opaque `backdrop`, by the W3C's formula, held in 8 bits.
	fn native(blend_mode: BlendMode, backdrop: [f64; 3], source: [f64; 3]) -> [f64; 3] {
		let opaque = |[red, green, blue]: [f64; 3]| [red as f32, green as f32, blue as f32, 1.];
		let blended = blend_pixel(opaque(source), opaque(backdrop), blend_mode);
		[0, 1, 2].map(|channel| quantized(blended[channel] as f64))
	}

	/// A color recolored, held in 8 bits.
	fn recolored(recolor: Recolor, color: [f64; 3]) -> [f64; 3] {
		color.map(|channel| quantized(recolor.scale * channel + recolor.offset))
	}

	/// The opaque color the `recipe` builds from an opaque `layer` over an opaque `backdrop`, compositing natively by the W3C's formulas, each result held in 8 bits.
	fn emulated(recipe: &BlendRecipe, backdrop: [f64; 3], layer: [f64; 3]) -> [f64; 3] {
		match recipe {
			BlendRecipe::Stages(stages) => {
				let mut result = backdrop;
				for stage in stages {
					result = recolored(stage.base, result);
					for step in &stage.steps {
						result = native(step.blend_mode, result, recolored(step.recolor, layer));
					}
					result = recolored(stage.stretch, result);
				}
				result
			}
			BlendRecipe::HardMixThreshold => {
				let reaches_white = |offset: f64| native(BlendMode::ColorDodge, backdrop, recolored(Recolor { scale: 1., offset }, layer)).map(|channel| quantized(255. * channel - 254.));
				let at_white = native(BlendMode::Multiply, backdrop, reaches_white(0.));
				native(BlendMode::Lighten, at_white, reaches_white(-1. / 255.))
			}
			BlendRecipe::Pick { lighter } => {
				let moved = native(BlendMode::Luminosity, backdrop, layer);
				let toward = native(if *lighter { BlendMode::Lighten } else { BlendMode::Darken }, moved, backdrop);
				let change = native(BlendMode::Difference, toward, backdrop);
				let layer_wins = change.iter().sum::<f64>() * 255. >= 1.;
				if layer_wins { layer } else { backdrop }
			}
		}
	}

	/// Colors on the 8-bit grid, which a render's inputs lie on.
	fn levels(colors: &[[u8; 3]]) -> Vec<[f64; 3]> {
		colors.iter().map(|color| color.map(|level| level as f64 / 255.)).collect()
	}

	/// How many levels the recipe's result may stray from the CPU's at a `fill` below full, where the layer's recolored channels round to whole levels:
	/// none at full strength, which leaves them whole, a level otherwise, and on Hard Mix's ramp half a level stretched by `1 / (1 - steepness)`, more past a level.
	fn tolerance(blend_mode: BlendMode, fill: f64) -> f64 {
		match (fill < 1., blend_mode) {
			(false, _) => 0.5,
			(true, BlendMode::HardMix) => 1. + 0.5 / (1. - 255. * fill / 256.),
			// Burning and dodging by a nearly black or white layer stretch its rounding most, by up to a fifth across these colors
			(true, BlendMode::VividLight | BlendMode::ColorDodge | BlendMode::ColorBurn) => 3.,
			(true, _) => 1.,
		}
	}

	#[test]
	fn recipes_build_each_mode_from_native_compositing_at_full_strength_exactly() {
		// Every level of a gray backdrop under every level of a gray layer, and a spread of colors
		let grays: Vec<[f64; 3]> = (0..=255).map(|level| [level as f64 / 255.; 3]).collect();
		let colors = levels(&[
			[0, 0, 0],
			[255, 255, 255],
			[204, 51, 128],
			[30, 200, 90],
			[128, 128, 128],
			[250, 180, 20],
			[64, 96, 230],
			[127, 129, 140],
		]);
		let opaque = |[red, green, blue]: [f64; 3]| [red as f32, green as f32, blue as f32, 1.];

		for blend_mode in MODES.into_iter().filter(|blend_mode| !matches!(blend_mode, BlendMode::DarkerColor | BlendMode::LighterColor)) {
			let recipe = recipe(blend_mode, 1.).expect("SVG lacks the mode");
			for (backdrops, layers) in [(&grays, &grays), (&colors, &colors)] {
				for &backdrop in backdrops {
					for &layer in layers {
						let svg = emulated(&recipe, backdrop, layer);
						let cpu = blend_layer_pixel(opaque(layer), opaque(backdrop), blend_mode, 1.);
						for channel in 0..3 {
							assert!(
								(svg[channel] - cpu[channel] as f64).abs() * 255. <= 0.5 + 1e-4,
								"{blend_mode} of {layer:?} over {backdrop:?} gives {svg:?} in SVG and {cpu:?} on the CPU"
							);
						}
					}
				}
			}
		}
	}

	#[test]
	fn recipes_build_each_mode_from_native_compositing_below_full_strength_within_their_rounding() {
		let colors = levels(&[
			[0, 0, 0],
			[255, 255, 255],
			[204, 51, 128],
			[30, 200, 90],
			[128, 128, 128],
			[250, 180, 20],
			[64, 96, 230],
			[127, 129, 140],
		]);
		let opaque = |[red, green, blue]: [f64; 3]| [red as f32, green as f32, blue as f32, 1.];

		for blend_mode in MODES.into_iter().filter(BlendMode::fill_moves_layer_toward_neutral).chain(BELOW_FULL_FILL) {
			for fill in [0.8, 0.6, 0.25, 0.] {
				let recipe = recipe(blend_mode, fill).expect("SVG lacks the mode");
				for &backdrop in &colors {
					for &layer in &colors {
						let svg = emulated(&recipe, backdrop, layer);
						let cpu = blend_layer_pixel(opaque(layer), opaque(backdrop), blend_mode, fill as f32);
						for channel in 0..3 {
							let difference = (svg[channel] - cpu[channel] as f64).abs() * 255.;
							assert!(
								difference <= tolerance(blend_mode, fill),
								"{blend_mode} at fill {fill} of {layer:?} over {backdrop:?} gives {svg:?} in SVG and {cpu:?} on the CPU"
							);
						}
					}
				}
			}
		}
	}

	#[test]
	fn darker_and_lighter_color_pick_as_on_the_cpu_but_may_keep_the_backdrop_within_half_a_level_of_luma() {
		let opaque = |[red, green, blue]: [f64; 3]| [red as f32, green as f32, blue as f32, 1.];
		let luma = |color: [f64; 3]| 255. * (0.3 * color[0] + 0.59 * color[1] + 0.11 * color[2]);

		// Pairs of colors around ties of luma, by a fraction of a level or a level or more, with channels at black and white where Luminosity clips
		let colors = levels(&[
			[0, 0, 255],
			[0, 48, 0],
			[0, 47, 0],
			[0, 49, 0],
			[255, 0, 0],
			[0, 130, 0],
			[10, 120, 40],
			[128, 128, 128],
			[100, 140, 140],
			[255, 255, 255],
			[0, 0, 0],
			[255, 254, 255],
		]);
		for lighter in [false, true] {
			let blend_mode = if lighter { BlendMode::LighterColor } else { BlendMode::DarkerColor };
			for &backdrop in &colors {
				for &layer in &colors {
					let svg = emulated(&BlendRecipe::Pick { lighter }, backdrop, layer);
					let difference = luma(layer) - luma(backdrop);
					let cpu = blend_layer_pixel(opaque(layer), opaque(backdrop), blend_mode, 1.);
					let cpu = [cpu[0] as f64, cpu[1] as f64, cpu[2] as f64];
					// It picks what the CPU picks, or within half a level of a tie, where Luminosity may move no channel a level, it may keep the backdrop, as at a tie
					let near_tie = difference.abs() < 0.5;
					assert!(svg == cpu.map(quantized) || (near_tie && svg == backdrop), "{blend_mode} of {layer:?} over {backdrop:?} picks {svg:?}");
				}
			}
		}

		// Blue's luma lies just under green's, so Darker Color keeps the blue backdrop
		let (blue, green) = ([0., 0., 1.], [0., 48. / 255., 0.]);
		assert_eq!(emulated(&BlendRecipe::Pick { lighter: false }, blue, green), blue);
	}

	#[test]
	fn layers_blend_by_the_alpha_beneath_and_their_own_as_on_the_cpu() {
		let (backdrop, layer) = ([0.2, 0.6, 0.45], [0.85, 0.3, 0.6]);

		// Color Dodge and Color Burn blend so only below a full fill
		let cases = [(1., 0.5, 1., 1.), (0.5, 1., 0.6, 1.), (0.75, 0.25, 0.4, 0.7), (1., 0., 0.5, 1.), (1., 0.5, 0., 1.)];
		let modes_and_cases = MODES.into_iter().chain(BELOW_FULL_FILL).flat_map(|blend_mode| cases.map(|case| (blend_mode, case)));
		for (blend_mode, (layer_alpha, backdrop_alpha, fill, opacity)) in modes_and_cases.filter(|(blend_mode, (_, _, fill, _))| *fill < 1. || blend_mode.reads_backdrop()) {
			// Only a fill moving the layer toward neutral reaches the blend, which shows it by the alpha beneath, and the layer is otherwise already faded by it
			let moves = blend_mode.fill_moves_layer_toward_neutral();
			let blend_fill = if moves { fill } else { 1. };
			let drawn_alpha = if moves { layer_alpha } else { layer_alpha * fill };
			let blend = emulated(&recipe(blend_mode, blend_fill).unwrap(), backdrop, layer);

			// The layer made opaque, the blend over it by the alpha beneath, all shown by the layer's alpha, its fill's weight, and its opacity over what lies beneath
			let shown = opacity * drawn_alpha * layer_fill_shown(backdrop_alpha as f32, blend_fill as f32) as f64;
			let svg: Vec<f64> = (0..3)
				.map(|channel| shown * (backdrop_alpha * blend[channel] + (1. - backdrop_alpha) * layer[channel]) + (1. - shown) * backdrop_alpha * backdrop[channel])
				.chain([shown + (1. - shown) * backdrop_alpha])
				.collect();

			// The CPU blends the full-strength content by the fill, then the opacity mixes from what lies beneath to that
			let premultiplied = |color: [f64; 3], alpha: f64| [color[0] * alpha, color[1] * alpha, color[2] * alpha, alpha].map(|channel| channel as f32);
			let beneath = premultiplied(backdrop, backdrop_alpha);
			let blended = blend_layer_pixel(premultiplied(layer, layer_alpha), beneath, blend_mode, fill as f32);
			for channel in 0..4 {
				let cpu = beneath[channel] as f64 + (blended[channel] - beneath[channel]) as f64 * opacity;
				assert!(
					(svg[channel] - cpu).abs() * 255. <= 2.,
					"{blend_mode} at layer alpha {layer_alpha}, alpha beneath {backdrop_alpha}, fill {fill}, and opacity {opacity}: {svg:?} in SVG against {cpu} in channel {channel} on the CPU"
				);
			}
		}
	}

	#[test]
	fn modes_svg_has_take_no_recipe() {
		for blend_mode in BlendMode::list().into_iter().flatten() {
			assert_eq!(recipe(*blend_mode, 1.).is_some(), blend_mode.reads_backdrop(), "{blend_mode}");
		}
	}
}
