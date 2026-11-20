use core_types::list::{Item, List};
use core_types::{CacheHash, CloneVarArgs, Color, Context, Ctx, ExtractAll, ExtractAnimationTime, ExtractPointerPosition, ExtractRealTime, Interrupt, OwnedContextImpl};
use glam::{DAffine2, DVec2};
use graphene_animation::{AnimationCurve, AnimationCurveVec2, HeldValue, IntegerAnimationCurve};
use graphic_types::Generator;
use graphic_types::vector_types::Gradient;
use graphic_types::{Artboard, Graphic, Vector};
use raster_types::Image;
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
fn evaluate_curve(
	ctx: impl Ctx + ExtractAnimationTime,
	_primary: (),
	/// Keyframes pairing a time on the timeline, in seconds, with a value. Before the first keyframe and after the last, the curve holds that keyframe's value, and a curve with no keyframes gives 0.
	curve: Item<AnimationCurve>,
) -> Item<f64> {
	value_at_animation_time(&ctx, curve)
}

/// Evaluates an animation curve where a number is expected, inserted by the compiler.
#[node_macro::node(transient, adapter(conversion))]
fn curve_value(ctx: impl Ctx + ExtractAnimationTime, curve: Item<AnimationCurve>) -> Item<f64> {
	value_at_animation_time(&ctx, curve)
}

fn value_at_animation_time(ctx: &impl ExtractAnimationTime, curve: Item<AnimationCurve>) -> Item<f64> {
	let time = ctx.try_animation_time().unwrap_or_default();
	Item::new_from_element(curve.into_element().evaluate(time))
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
#[node_macro::node(category("Value: Animation"), keywords("Clock", "Date", "Now", "Temporal", "UTC"), icon("NodeRealTime"))]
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

/// Produces the playhead's time on the timeline, in seconds, multiplied by the rate.
#[node_macro::node(category("Value: Animation"), keywords("Scene Time", "Seconds", "Frame Time"), icon("NodeAnimationTime"))]
fn animation_time(
	ctx: impl Ctx + ExtractAnimationTime,
	_primary: (),
	/// How many units the output counts up per second of playback. Values above 1 speed it up, below 1 slow it down, and negative values count down into negative numbers.
	#[default(1)]
	#[unit("/sec")]
	rate: Item<f64>,
) -> Item<f64> {
	Item::new_from_element(ctx.try_animation_time().unwrap_or_default() * *rate.element())
}

/// Makes everything upstream that reads the real time see it in discrete steps, so it updates at a fixed interval instead of continuously.
///
/// The clock is rounded to the nearest whole multiple of the interval, which means each change lands halfway between multiples. It affects nodes like **Real Time** feeding into the value, not the system clock itself.
#[node_macro::node(category("Value: Animation"), keywords("Quantize Real Time", "Retime"), icon("NodeStepRealTime"), version(2))]
fn step_real_time<T>(
	ctx: impl Ctx + ExtractAll + CloneVarArgs,
	/// The content to compute with the stepped clock. Only time-reading nodes upstream of here are affected.
	#[implementations(
		Context -> Item<bool>,
		Context -> Item<i64>,
		Context -> Item<f64>,
		Context -> Item<String>,
		Context -> Item<DAffine2>,
		Context -> Item<DVec2>,
		Context -> Item<Vector>,
		Context -> Item<Graphic>,
		Context -> Item<Image>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<Generator>,
		Context -> Item<Artboard>,
		Context -> List<String>,
		Context -> List<f64>,
		Context -> List<DVec2>,
		Context -> List<Vector>,
		Context -> List<Graphic>,
		Context -> List<Image>,
		Context -> List<Color>,
		Context -> List<Gradient>,
		Context -> List<Generator>,
		Context -> List<Artboard>,
	)]
	value: impl Node<Context<'static>, Output = T>,
	/// The interval between steps, in seconds. An interval of 0 leaves the clock unstepped.
	#[default(1)]
	#[unit(" sec")]
	interval: Item<f64>,
) -> Result<T, Interrupt> {
	let time = ctx.try_real_time().unwrap_or_default();
	let time = time / 1000.;
	let interval = interval.into_element();
	let mut quantized_time = (time * interval.recip()).round() / interval.recip();
	if !quantized_time.is_finite() {
		quantized_time = time;
	}
	let quantized_time = quantized_time * 1000.;
	let new_context = OwnedContextImpl::from(ctx).with_real_time(quantized_time);
	value.eval(&Some(new_context.into()))
}

/// Makes everything upstream that reads the animation time see it in discrete steps, for a choppy, held-frame look like animating "on twos".
///
/// The playback time is rounded to the nearest whole multiple of the interval, which means each change lands halfway between multiples. It affects nodes like **Animation Time** feeding into the value.
#[node_macro::node(category("Value: Animation"), keywords("Retime", "Quantize Animation Time", "On Twos"), icon("NodeStepAnimationTime"), version(2))]
fn step_animation_time<T>(
	ctx: impl Ctx + ExtractAll + CloneVarArgs,
	/// The content to compute with the stepped playback time. Only time-reading nodes upstream of here are affected.
	#[implementations(
		Context -> Item<bool>,
		Context -> Item<i64>,
		Context -> Item<f64>,
		Context -> Item<String>,
		Context -> Item<DAffine2>,
		Context -> Item<DVec2>,
		Context -> Item<Vector>,
		Context -> Item<Graphic>,
		Context -> Item<Image>,
		Context -> Item<Color>,
		Context -> Item<Gradient>,
		Context -> Item<Generator>,
		Context -> Item<Artboard>,
		Context -> List<String>,
		Context -> List<f64>,
		Context -> List<DVec2>,
		Context -> List<Vector>,
		Context -> List<Graphic>,
		Context -> List<Image>,
		Context -> List<Color>,
		Context -> List<Gradient>,
		Context -> List<Generator>,
		Context -> List<Artboard>,
	)]
	value: impl Node<Context<'static>, Output = T>,
	/// The interval between steps, in seconds of playback time. For example, 1/12 steps at 12 frames per second. An interval of 0 leaves the time unstepped.
	#[default(1)]
	#[unit(" sec")]
	interval: Item<f64>,
) -> Result<T, Interrupt> {
	let time = ctx.try_animation_time().unwrap_or_default();
	let interval = interval.into_element();
	let mut quantized_time = (time * interval.recip()).round() / interval.recip();
	if !quantized_time.is_finite() {
		quantized_time = time;
	}
	let new_context = OwnedContextImpl::from(ctx).with_animation_time(quantized_time);
	value.eval(&Some(new_context.into()))
}

/// Produces the current position of the user's pointer within the document canvas.
#[node_macro::node(category("Value: Animation"), keywords("Mouse", "Cursor"), icon("NodePointerPosition"))]
fn pointer_position(ctx: impl Ctx + ExtractPointerPosition) -> Item<DVec2> {
	Item::new_from_element(ctx.try_pointer_position().unwrap_or_default())
}
