//! Nodes that place their content over what lies beneath it, which they take as their primary input, as a layer of the stack it extends.
//! Used as a layer, each takes the stack below it as what lies beneath and its own content beside it, outputting the stack with that content placed on top.

use core_types::list::{ATTR_EDITOR_LAYER_PATH, Item, List, NodeIdPath};
use core_types::transform::Footprint;
use core_types::{ATTR_BLEND_MODE, ATTR_OPACITY_FILL, CloneVarArgs, Context, Ctx, ExtractAll, Interrupt, OwnedContextImpl};
use glam::{DAffine2, DVec2, UVec2};
use graphic_types::{Effect, EffectOperation, Graphic, MaskMode, stamp_effect};

/// The footprint grown by `reach` document pixels past each edge of the area it renders, keeping its resolution per document pixel.
pub fn grown_footprint(footprint: Footprint, reach: f64) -> Footprint {
	let scale = footprint.transform.matrix2.determinant().abs().sqrt();
	let pixels = (reach * scale).ceil();
	if !(pixels > 0. && pixels.is_finite()) {
		return footprint;
	}

	let pixels = pixels.min(u32::MAX as f64 / 4.) as u32;
	Footprint {
		transform: DAffine2::from_translation(DVec2::splat(pixels as f64)) * footprint.transform,
		resolution: footprint.resolution.saturating_add(UVec2::splat(2 * pixels)),
		..footprint
	}
}

/// The content as one item placed on the stack, as a layer adds it: its only row as it is, or its rows nested in a group taking the layer path the first carries.
pub fn content_item(content: List<Graphic>) -> Option<Item<Graphic>> {
	match content.len() {
		0 => None,
		1 => content.into_iter().next(),
		_ => {
			let layer_path = content.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH, 0).cloned();
			let mut group = Item::new_from_element(Graphic::GraphicList(content));
			if let Some(layer_path) = layer_path {
				group.set_attribute(ATTR_EDITOR_LAYER_PATH, layer_path);
			}
			Some(group)
		}
	}
}

/// Blurs what lies beneath the input graphics within their shape, like frosted glass seen through them.
///
/// The content draws over the blur, hiding it where opaque. Lowering the content's fill reveals the blur at full strength, while a translucent paint shows it only as strongly as the paint covers.
///
/// What lies beneath is the primary input, so used as a layer it blurs the stack below it. It outputs that stack with the blur masked to the content's shape placed over it, then the content.
#[node_macro::node(category("Raster: Effect"), version(2))]
fn background_blur<T: Into<List<Graphic>>>(
	ctx: impl Ctx + ExtractAll + CloneVarArgs,
	/// What lies beneath the content, which shows blurred through it.
	#[implementations(Context -> List<Graphic>)]
	backdrop: impl Node<Context<'static>, Output = T>,
	/// The content to see the blurred backdrop through.
	#[expose]
	content: List<Graphic>,
	/// How far the blur spreads each point of what lies beneath.
	#[unit(" px")]
	#[range]
	#[hard(0..)]
	#[soft(..100)]
	#[default(10.)]
	radius: Item<f64>,
	/// Use a box kernel instead of a circular Gaussian kernel, which averages evenly and leaves boxy artifacts.
	box_blur: Item<bool>,
	/// Opt to incorrectly blend the colors in gamma space for compatibility with the results from other software.
	gamma: Item<bool>,
) -> Result<List<Graphic>, Interrupt> {
	let blur = EffectOperation::Blur {
		radius_mask: Graphic::default(),
		radius: radius.into_element(),
		box_blur: box_blur.into_element(),
		gamma: gamma.into_element(),
	};

	// What lies beneath is rendered as far past the view as the blur reaches, so the blur doesn't fade where it leaves the view
	let footprint = ctx.try_footprint().copied();
	let mut backdrop_context = OwnedContextImpl::from(ctx);
	if let Some(footprint) = footprint {
		backdrop_context = backdrop_context.with_footprint(grown_footprint(footprint, blur.reach()));
	}
	let mut stack: List<Graphic> = backdrop.eval(&backdrop_context.into_context())?.into();

	let Some(content) = content_item(content) else { return Ok(stack) };
	if !blur.changes_nothing() && !stack.is_empty() {
		// The content's coverage, at full fill and drawn normally, shows the blur, which belongs to the content's layer
		let mut coverage = content.clone();
		coverage.remove_attribute::<f64>(ATTR_OPACITY_FILL);
		coverage.remove_attribute::<core_types::BlendMode>(ATTR_BLEND_MODE);
		let mask = EffectOperation::Mask {
			mask: Graphic::from(List::new_from_item(coverage)),
			mode: MaskMode::Alpha,
			density: 100.,
			feather: 0.,
			invert: false,
		};

		let mut blurred = Item::new_from_element(Graphic::GraphicList(stack.clone()));
		stamp_effect(&mut blurred, Effect::new(&blur));
		stamp_effect(&mut blurred, Effect::new(&mask));
		if let Some(layer_path) = content.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH).cloned() {
			blurred.set_attribute(ATTR_EDITOR_LAYER_PATH, layer_path);
		}
		stack.push(blurred);
	}

	stack.push(content);
	Ok(stack)
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::Color;
	use core_types::generic::FnNode;
	use core_types::{ExtractFootprint, LazyInput, Status};
	use graphic_types::EffectKind;
	use std::sync::{Arc, Mutex};

	#[test]
	fn background_blur_reads_what_lies_beneath_past_the_view_and_places_the_blur_and_the_content_over_it() {
		// A view of 100 by 50 pixels at twice the document's scale
		let footprint = Footprint {
			transform: DAffine2::from_scale(DVec2::splat(2.)),
			resolution: UVec2::new(100, 50),
			..Default::default()
		};
		let requested = Arc::new(Mutex::new(None));
		let backdrop = {
			let requested = requested.clone();
			FnNode::new(move |context: &Context<'static>| {
				*requested.lock().unwrap() = context.as_ref().and_then(|context| context.try_footprint().copied());
				List::new_from_element(Graphic::from(List::new_from_element(Color::RED)))
			})
		};
		let layer_path = NodeIdPath::from(vec![core_types::uuid::NodeId(7)]);
		let content = List::new_from_item(Item::new_from_element(Graphic::from(List::new_from_element(Color::BLUE))).with_attribute(ATTR_EDITOR_LAYER_PATH, layer_path.clone()));

		let status = Status::new();
		let context = OwnedContextImpl::default().with_footprint(footprint).into_context();
		let stack = background_blur(
			context,
			LazyInput::new(&backdrop, &status, 0),
			content,
			Item::new_from_element(5.),
			Item::new_from_element(false),
			Item::new_from_element(false),
		)
		.unwrap();

		// What lies beneath is requested 15 document pixels past each edge, 30 pixels of the view, as far as the blur reaches
		let requested = requested.lock().unwrap().expect("what lies beneath is requested with a footprint");
		assert_eq!(requested.resolution, UVec2::new(160, 110));
		assert_eq!(requested.transform.transform_point2(DVec2::ZERO), DVec2::splat(30.));

		// It stays beneath, the blur of it masked to the content lies over it, and the content lies on top, both on the content's layer
		assert_eq!(stack.len(), 3);
		let effects: Vec<EffectKind> = stack
			.attribute::<graphic_types::Effects>(core_types::ATTR_EFFECTS, 1)
			.unwrap()
			.operations()
			.map(|operation| operation.kind())
			.collect();
		assert_eq!(effects, [EffectKind::Blur, EffectKind::Mask]);
		assert!(stack.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH, 0).is_none_or(|path| path.0.is_empty()));
		assert_eq!(stack.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH, 1), Some(&layer_path));
		assert_eq!(stack.attribute::<NodeIdPath>(ATTR_EDITOR_LAYER_PATH, 2), Some(&layer_path));

		// No blur leaves only the content over what lies beneath
		let stack = background_blur(
			OwnedContextImpl::default().into_context(),
			LazyInput::new(&backdrop, &status, 0),
			List::new_from_element(Graphic::from(Color::BLUE)),
			Item::new_from_element(0.),
			Item::new_from_element(false),
			Item::new_from_element(false),
		)
		.unwrap();
		assert_eq!(stack.len(), 2);
	}
}
