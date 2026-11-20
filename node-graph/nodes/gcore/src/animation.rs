use core_types::list::{Item, List};
use core_types::{CacheHash, CloneVarArgs, Color, Context, Ctx, ExtractAll, ExtractAnimationTime, ExtractPointerPosition, ExtractRealTime, Interrupt, OwnedContextImpl};
use glam::{DAffine2, DVec2};
use graphene_animation::{AnimationCurve, AnimationCurveVec2, HeldValue, IntegerAnimationCurve};
use graphic_types::Generator;
use graphic_types::vector_types::Gradient;
use graphic_types::{Artboard, Graphic, Vector};
use raster_types::{CPU, GPU, Raster};
use std::marker::PhantomData;

const DAY: f64 = 1000. * 3600. * 24.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, dyn_any::DynAny, Default, Hash, CacheHash, node_macro::ChoiceType)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum RealTimeMode {
	#[label("UTC")]
	Utc,
	Year,
	Hour,
	Minute,
	#[default]
	Second,
	Millisecond,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimationTimeMode {
	AnimationTime,
	FrameNumber,
}

/// Evaluate the value of an animation curve
#[node_macro::node(category(""))]
fn evaluate_curve(ctx: impl Ctx + ExtractAnimationTime, _primary: (), curve: Item<AnimationCurve>) -> Item<f64> {
	let curve = curve.into_element();
	let time = ctx.try_animation_time().unwrap_or_default();
	Item::new_from_element(curve.evaluate(time))
}

/// Evaluates a pair of animation curves at the current animation time.
#[node_macro::node(category(""))]
fn evaluate_curve_vec2(ctx: impl Ctx + ExtractAnimationTime, _primary: (), curves: Item<AnimationCurveVec2>) -> Item<DVec2> {
	let curves = curves.into_element();
	let time = ctx.try_animation_time().unwrap_or_default();
	Item::new_from_element(curves.evaluate(time))
}

/// Evaluates an integer's animation curve at the current animation time.
#[node_macro::node(category(""))]
fn evaluate_integer_curve(ctx: impl Ctx + ExtractAnimationTime, _primary: (), curve: Item<IntegerAnimationCurve>) -> Item<i64> {
	let curve = curve.into_element();
	let time = ctx.try_animation_time().unwrap_or_default();
	Item::new_from_element(curve.evaluate(time))
}

/// Evaluates an animation of a value without in-between states, held from each keyframe to the next, at the current animation time.
#[node_macro::node(category(""), skip_impl)]
fn evaluate_held<'i, H: 'i + Send + HeldValue<O>, O: 'i + Send>(ctx: impl Ctx + ExtractAnimationTime, held: Item<H>, _out_ty: PhantomData<O>) -> Item<O> {
	let time = ctx.try_animation_time().unwrap_or_default();
	Item::new_from_element(held.into_element().value_at(time))
}

/// Produces a chosen representation of the current real time and date (in UTC) based on the system clock.
#[node_macro::node(category("Data: Animation"), icon("NodeRealTime"))]
fn real_time(
	ctx: impl Ctx + ExtractRealTime,
	_primary: (),
	/// The time and date component to be produced as a number.
	component: Item<RealTimeMode>,
) -> Item<f64> {
	let component = component.into_element();
	let real_time = ctx.try_real_time().unwrap_or_default();

	// TODO: Implement proper conversion using and existing time implementation
	let result = match component {
		RealTimeMode::Utc => real_time,
		RealTimeMode::Year => (real_time / DAY / 365.25).floor() + 1970., // TODO: Factor in a chosen timezone
		RealTimeMode::Hour => (real_time / 1000. / 3600.).floor() % 24.,  // TODO: Factor in a chosen timezone
		RealTimeMode::Minute => (real_time / 1000. / 60.).floor() % 60.,  // TODO: Factor in a chosen timezone
		RealTimeMode::Second => (real_time / 1000.).floor() % 60.,
		RealTimeMode::Millisecond => real_time % 1000.,
	};

	Item::new_from_element(result)
}

/// Produces the time, in seconds on the timeline, since the beginning of animation playback.
#[node_macro::node(category("Data: Animation"), icon("NodeAnimationTime"))]
fn animation_time(
	ctx: impl Ctx + ExtractAnimationTime,
	_primary: (),
	#[default(1)]
	#[unit("/sec")]
	rate: Item<f64>,
) -> Item<f64> {
	Item::new_from_element(ctx.try_animation_time().unwrap_or_default() * *rate.element())
}

#[node_macro::node(category("Data: Animation"), icon("NodeStepRealTime"))]
fn step_real_time<T>(
	ctx: impl Ctx + ExtractAll + CloneVarArgs,
	#[implementations(
		Context -> Item<bool>,
		Context -> Item<i64>,
		Context -> Item<f64>,
		Context -> Item<String>,
		Context -> Item<DAffine2>,
		Context -> Item<DVec2>,
		Context -> Item<Vector>,
		Context -> Item<Graphic>,
		Context -> Item<Raster<CPU>>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<Generator>,
		Context -> Item<Artboard>,
		Context -> List<String>,
		Context -> List<f64>,
		Context -> List<DVec2>,
		Context -> List<Vector>,
		Context -> List<Graphic>,
		Context -> List<Raster<CPU>>,
		Context -> List<Raster<GPU>>,
		Context -> List<Color>,
		Context -> List<Gradient>,
		Context -> List<Generator>,
		Context -> List<Artboard>,
	)]
	value: impl Node<Context<'static>, Output = T>,
	#[default(1)]
	#[unit(" sec")]
	quantum: Item<f64>,
) -> Result<T, Interrupt> {
	let time = ctx.try_real_time().unwrap_or_default();
	let time = time / 1000.;
	let quantum = quantum.into_element();
	let mut quantized_time = (time * quantum.recip()).round() / quantum.recip();
	if !quantized_time.is_finite() {
		quantized_time = time;
	}
	let quantized_time = quantized_time * 1000.;
	let new_context = OwnedContextImpl::from(ctx).with_real_time(quantized_time);
	value.eval(&Some(new_context.into()))
}

#[node_macro::node(category("Data: Animation"), icon("NodeStepAnimationTime"))]
fn step_animation_time<T>(
	ctx: impl Ctx + ExtractAll + CloneVarArgs,
	#[implementations(
		Context -> Item<bool>,
		Context -> Item<i64>,
		Context -> Item<f64>,
		Context -> Item<String>,
		Context -> Item<DAffine2>,
		Context -> Item<DVec2>,
		Context -> Item<Vector>,
		Context -> Item<Graphic>,
		Context -> Item<Raster<CPU>>,
		Context -> Item<Raster<GPU>>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<Generator>,
		Context -> Item<Artboard>,
		Context -> List<String>,
		Context -> List<f64>,
		Context -> List<DVec2>,
		Context -> List<Vector>,
		Context -> List<Graphic>,
		Context -> List<Raster<CPU>>,
		Context -> List<Raster<GPU>>,
		Context -> List<Color>,
		Context -> List<Gradient>,
		Context -> List<Generator>,
		Context -> List<Artboard>,
	)]
	value: impl Node<Context<'static>, Output = T>,
	#[default(1)]
	#[unit(" sec")]
	quantum: Item<f64>,
) -> Result<T, Interrupt> {
	let time = ctx.try_animation_time().unwrap_or_default();
	let quantum = quantum.into_element();
	let mut quantized_time = (time * quantum.recip()).round() / quantum.recip();
	if !quantized_time.is_finite() {
		quantized_time = time;
	}
	let new_context = OwnedContextImpl::from(ctx).with_animation_time(quantized_time);
	value.eval(&Some(new_context.into()))
}

/// Produces the current position of the user's pointer within the document canvas.
#[node_macro::node(category("Data: Animation"), icon("NodePointerPosition"))]
fn pointer_position(ctx: impl Ctx + ExtractPointerPosition) -> Item<DVec2> {
	Item::new_from_element(ctx.try_pointer_position().unwrap_or_default())
}
