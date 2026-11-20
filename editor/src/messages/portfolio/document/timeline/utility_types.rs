use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::NodeNetworkInterface;
use glam::{DAffine2, DMat2, DVec2};
use graph_craft::document::value::AnimationHold;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNodeImplementation, NodeId};
use graphene_animation::{AnimationCurve, AnimationCurveVec2, HandleMode, IntegerAnimationCurve, InterpolationBehavior, Keyframe, segment_bezier};
use graphene_std::NodeParameter;
use graphene_std::color::SRGBA8;
use kurbo::ParamCurve;
use std::collections::HashMap;

/// A node parameter animated by the Timeline panel, which stores its keyframes in place of the parameter's value.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct AnimatedParameter {
	pub network_path: Vec<NodeId>,
	pub node_id: NodeId,
	pub input_index: usize,
}

/// One animation curve of a parameter animated by the Timeline panel.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct AnimatedCurve {
	pub parameter: AnimatedParameter,
	/// Which component of a vector parameter, or 0 for a number parameter.
	pub component: usize,
}

/// How the Timeline panel shows and edits a document's animated parameters, saved with the document.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct TimelineViewState {
	/// Heights given to rows by dragging their bottom edges, by each row's key.
	pub row_heights: HashMap<String, f64>,
	/// Vector parameters showing each component on its own row.
	pub expanded_parameters: Vec<AnimatedParameter>,
	pub hidden_curves: Vec<AnimatedCurve>,
	pub locked_curves: Vec<AnimatedCurve>,
	/// Rows naming a node with the rows of its parameters hidden beneath them, by each row's key.
	pub collapsed_nodes: Vec<String>,
	/// The color each curve was given automatically when it began animating, used unless the curve was given one of its own.
	pub curve_colors: Vec<(AnimatedCurve, SRGBA8)>,
	/// Whether the curve editor scales each curve to fill its height.
	pub normalize_curves: bool,
	/// Whether the curve editor graphs how fast each curve's value changes, rather than the value itself.
	pub rate_of_change: bool,
	/// Whether the panel shows only the animated parameters of the selected layers and nodes.
	pub follow_selection: bool,
	/// Whether dragging the playhead and keyframes lands them on whole frames.
	pub snapping: bool,
	pub views: TimelineViews,
}

impl Default for TimelineViewState {
	fn default() -> Self {
		Self {
			row_heights: HashMap::new(),
			expanded_parameters: Vec::new(),
			hidden_curves: Vec::new(),
			locked_curves: Vec::new(),
			collapsed_nodes: Vec::new(),
			curve_colors: Vec::new(),
			normalize_curves: false,
			rate_of_change: false,
			follow_selection: false,
			snapping: true,
			views: TimelineViews::default(),
		}
	}
}

/// How far the Timeline panel is zoomed and scrolled through time, and through values in the curve editor, with `None` for either while it fits its content.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelineViews {
	pub time: Option<TimelineTimeView>,
	pub value: Option<TimelineValueView>,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelineTimeView {
	#[serde(rename = "pixelsPerFrame")]
	pub pixels_per_frame: f64,
	/// The frame at the left edge of the tracks.
	#[serde(rename = "startFrame")]
	pub start_frame: f64,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelineValueView {
	/// The values at the bottom and top of the curve editor.
	pub range: [f64; 2],
	/// Whether the curves were normalized, which the range applies to only while they still are.
	pub normalized: bool,
	/// Whether the curves showed their rates of change, which the range applies to only while they still do.
	#[serde(rename = "rateOfChange", default)]
	pub rate_of_change: bool,
}

impl TimelineViewState {
	pub fn curve_color(&self, curve: &AnimatedCurve) -> Option<SRGBA8> {
		self.curve_colors.iter().find(|(colored, _)| colored == curve).map(|(_, color)| *color)
	}

	/// Gives each curve without a color the palette color the fewest of the given curves already have, so colors stay distinct as curves are added.
	/// Colors of curves no longer among them are forgotten.
	pub fn assign_curve_colors(&mut self, curves: &[AnimatedCurve]) {
		self.curve_colors.retain(|(curve, _)| curves.contains(curve));

		for curve in curves {
			if self.curve_color(curve).is_some() {
				continue;
			}

			let uses = |color: &SRGBA8| self.curve_colors.iter().filter(|(_, used)| used == color).count();
			let Some(color) = CURVE_PALETTE.iter().filter_map(|hex| SRGBA8::from_hex_str(hex)).min_by_key(|color| uses(color)) else {
				continue;
			};
			self.curve_colors.push((curve.clone(), color));
		}
	}
}

/// Colors given to curves as they begin animating, in the order they're used.
const CURVE_PALETTE: [&str; 10] = ["#e96767", "#78d543", "#d8ae3f", "#6dd3d4", "#b37fd5", "#e58fbf", "#6f9fe6", "#e9934f", "#c4d45a", "#4fc49a"];

/// A keyframe on one of the curves shown by the Timeline panel.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct KeyframeReference {
	pub curve: AnimatedCurve,
	pub index: usize,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum KeyframeHandleSide {
	Left,
	Right,
}

/// A handle of a keyframe on one of the curves shown by the Timeline panel, which is selected apart from its keyframe.
#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct HandleReference {
	pub keyframe: KeyframeReference,
	pub side: KeyframeHandleSide,
}

/// How a curve's value changes between keyframes.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TimelineCurveKind {
	/// Smoothly, through every value between.
	Continuous,
	/// Along a smooth curve, rounded to whole numbers.
	Integer,
	/// Not at all, holding each keyframe's value until the next.
	Held,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TimelineInterpolation {
	Bezier,
	Linear,
	Hold,
}

/// How a keyframe's handles are placed, as named for the panel and its menus.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum KeyframeHandleMode {
	Auto,
	Smooth,
	Sharp,
}

impl From<HandleMode> for KeyframeHandleMode {
	fn from(mode: HandleMode) -> Self {
		match mode {
			HandleMode::Auto => Self::Auto,
			HandleMode::Smooth => Self::Smooth,
			HandleMode::Sharp => Self::Sharp,
		}
	}
}

impl From<KeyframeHandleMode> for HandleMode {
	fn from(mode: KeyframeHandleMode) -> Self {
		match mode {
			KeyframeHandleMode::Auto => Self::Auto,
			KeyframeHandleMode::Smooth => Self::Smooth,
			KeyframeHandleMode::Sharp => Self::Sharp,
		}
	}
}

/// A way of reshaping the handles of the selected keyframes all at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum KeyframeEase {
	/// Level both handles, keeping their lengths, so the value pauses at the keyframe.
	Flat,
	/// Level the handle into the keyframe at a third of the segment, slowing the value as it arrives.
	EaseIn,
	/// Level the handle out of the keyframe at a third of the segment, starting the value slowly as it leaves.
	EaseOut,
	/// Ease both into and out of the keyframe.
	EaseInOut,
	/// Aim each handle at the neighboring keyframe, a third of the way there, so the curve meets it as a straight line would.
	SharpToNeighbors,
}

/// What the Timeline panel draws in the track beside one row of its column of animated parameters.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelineTrack {
	/// Identifies the row across updates.
	pub key: String,
	/// The height given to the row by dragging its bottom edge, if it's been resized.
	pub height: Option<f64>,
	/// A row naming the node that the animated parameters after it belong to, rather than a row of curves.
	pub header: bool,
	/// A row naming a node with the rows of its parameters hidden, which shows the keyframes of their curves in their place.
	pub collapsed: bool,
	pub selected: bool,
	pub curves: Vec<TimelineCurve>,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelineCurve {
	/// The curve's index in the list of all curves the panel shows, for referring back to it.
	pub index: u32,
	pub kind: TimelineCurveKind,
	pub color: String,
	pub visible: bool,
	pub locked: bool,
	pub keyframes: Vec<TimelineKeyframe>,
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelineKeyframe {
	pub time: f64,
	pub value: f64,
	/// The handle shaping the curve into the keyframe from the left, as a time and value, if the segment there is a bezier.
	#[serde(rename = "leftHandle")]
	pub left_handle: Option<[f64; 2]>,
	/// The handle shaping the curve out of the keyframe to the right, as a time and value, if the segment there is a bezier.
	#[serde(rename = "rightHandle")]
	pub right_handle: Option<[f64; 2]>,
	pub interpolation: TimelineInterpolation,
	#[serde(rename = "handleMode")]
	pub handle_mode: KeyframeHandleMode,
	pub selected: bool,
	/// Whether the left handle is selected apart from the keyframe.
	#[serde(rename = "leftHandleSelected")]
	pub left_handle_selected: bool,
	/// Whether the right handle is selected apart from the keyframe.
	#[serde(rename = "rightHandleSelected")]
	pub right_handle_selected: bool,
	/// The value a held curve's keyframe holds, named for showing beside it.
	pub label: Option<String>,
}

/// What the Timeline panel needs to know about the playhead and playback.
#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TimelinePlayback {
	/// The playhead's time in seconds.
	pub time: f64,
	pub playing: bool,
	#[serde(rename = "frameRate")]
	pub frame_rate: f64,
	/// The start of the animation's range, in seconds.
	#[serde(rename = "startTime")]
	pub start_time: f64,
	/// The end of the animation's range, in seconds, where its last frame ends.
	#[serde(rename = "endTime")]
	pub end_time: f64,
	/// Whether the animation is timed in whole frames, rather than continuously in seconds.
	#[serde(rename = "frameBased")]
	pub frame_based: bool,
	/// Whether dragging the playhead and keyframes lands them on whole frames.
	pub snapping: bool,
	/// Whether the dedicated curve editor replaces the dope sheet's tracks.
	#[serde(rename = "curveEditor")]
	pub curve_editor: bool,
	/// Whether the curve editor scales each curve to fill its height.
	#[serde(rename = "normalizeCurves")]
	pub normalize_curves: bool,
	/// Whether the curve editor graphs how fast each curve's value changes, rather than the value itself.
	#[serde(rename = "rateOfChange")]
	pub rate_of_change: bool,
}

/// The animation curves stored in an animated parameter's value, one per component, or `None` if the value isn't animated.
/// A held animation's curve has keyframes at the indices of the values they hold.
pub fn animation_curves(value: &TaggedValue) -> Option<Vec<&AnimationCurve>> {
	match value {
		TaggedValue::AnimationCurve(curve) => Some(vec![curve]),
		TaggedValue::AnimationCurveVec2(curves) => Some(vec![&curves.x, &curves.y]),
		TaggedValue::IntegerAnimationCurve(curve) => Some(vec![&curve.curve]),
		TaggedValue::AnimationHold(hold) => Some(vec![&hold.curve]),
		_ => None,
	}
}

pub fn animation_curves_mut(value: &mut TaggedValue) -> Option<Vec<&mut AnimationCurve>> {
	match value {
		TaggedValue::AnimationCurve(curve) => Some(vec![curve]),
		TaggedValue::AnimationCurveVec2(curves) => Some(vec![&mut curves.x, &mut curves.y]),
		TaggedValue::IntegerAnimationCurve(curve) => Some(vec![&mut curve.curve]),
		TaggedValue::AnimationHold(hold) => Some(vec![&mut hold.curve]),
		_ => None,
	}
}

pub fn is_animated(value: &TaggedValue) -> bool {
	animation_curves(value).is_some()
}

pub fn curve_kind(value: &TaggedValue) -> TimelineCurveKind {
	match value {
		TaggedValue::IntegerAnimationCurve(_) => TimelineCurveKind::Integer,
		TaggedValue::AnimationHold(_) => TimelineCurveKind::Held,
		_ => TimelineCurveKind::Continuous,
	}
}

/// Whether values of this type can be animated by holding each keyframe's value until the next, which needs a node for evaluating that type.
pub fn holdable(value: &TaggedValue) -> bool {
	value
		.value_type_name()
		.is_some_and(|name| interpreted_executor::node_registry::NODE_REGISTRY.contains_key(&AnimationHold::evaluation_node(name)))
}

/// Expands the given macro with the `TaggedValue` variant of every choice type that can be held and picked from its variants.
macro_rules! held_choice_types {
	($callback:ident) => {
		$callback!(
			StrokeJoin,
			StrokeAlign,
			StrokeCap,
			GradientForm,
			GradientSpread,
			GradientSpace,
			GradientHueDirection,
			GradientInterpolation,
			WeldMethod,
			UnweldMethod,
			ExtrudeJoiningAlgorithm,
			PointSpacingType,
			StringCapitalization,
			TextDenomination,
			DesaturateMethod,
			RedGreenBlue,
			RelativeAbsolute,
			SelectiveColorChoice,
			TonalRange,
			AdjustmentChannel,
			HueSaturationRange,
			ScaleType,
			CentroidType,
			BooleanOperation,
			NoiseType,
			FractalType,
			CellularDistanceFunction,
			CellularReturnType,
			DomainWarpType,
			RealTimeMode,
			GridType,
			GridTopology,
			ArcType,
			SpiralType,
			TextAlign,
			QRCodeErrorCorrectionLevel,
			InterpolationDistribution,
			RowsOrColumns,
		)
	};
}
pub(crate) use held_choice_types;

/// How a held value is named where the Timeline panel shows it.
pub fn held_value_label(value: &TaggedValue) -> String {
	fn choice_label<E: graphene_std::choice_type::ChoiceTypeStatic + 'static>(choice: &E) -> String {
		let mut variants = E::list().iter().flat_map(|section| section.iter());
		variants
			.find(|(variant, _)| variant.as_u32() == choice.as_u32())
			.map(|(_, metadata)| metadata.label.to_string())
			.unwrap_or_default()
	}

	macro_rules! choice_labels {
		($($choice:ident),* $(,)?) => {
			match value {
				$( TaggedValue::$choice(choice) => choice_label(choice), )*
				TaggedValue::Bool(_) | TaggedValue::String(_) => value.to_string(),
				TaggedValue::BlendMode(blend_mode) => blend_mode.to_string(),
				_ => String::new(),
			}
		};
	}
	held_choice_types!(choice_labels)
}

/// Where a held value lies along the Timeline panel's value axis: at 0 or 1 for false or true, at a choice's index among its type's choices, and otherwise at 0.
pub fn held_value_position(value: &TaggedValue) -> f64 {
	fn choice_position<E: graphene_std::choice_type::ChoiceTypeStatic + 'static>(choice: &E) -> f64 {
		let mut variants = E::list().iter().flat_map(|section| section.iter());
		variants.position(|(variant, _)| variant.as_u32() == choice.as_u32()).unwrap_or_default() as f64
	}

	macro_rules! choice_positions {
		($($choice:ident),* $(,)?) => {
			match value {
				$( TaggedValue::$choice(choice) => choice_position(choice), )*
				TaggedValue::Bool(boolean) => if *boolean { 1. } else { 0. },
				TaggedValue::BlendMode(blend_mode) => blend_mode.index_in_list().unwrap_or_default() as f64,
				_ => 0.,
			}
		};
	}
	held_choice_types!(choice_positions)
}

/// The static value an animated value takes on at the given time, or `None` if the value isn't animated.
pub fn evaluate_animated(value: &TaggedValue, time: f64) -> Option<TaggedValue> {
	match value {
		TaggedValue::AnimationCurve(curve) => Some(TaggedValue::Number(curve.evaluate(time))),
		TaggedValue::AnimationCurveVec2(curves) => Some(TaggedValue::DVec2(curves.evaluate(time))),
		TaggedValue::IntegerAnimationCurve(curve) => Some(TaggedValue::Integer(curve.evaluate(time))),
		TaggedValue::AnimationHold(hold) => hold.value(time).cloned(),
		_ => None,
	}
}

/// The value at the given time, evaluating it if it's animated.
pub fn value_at_time(value: &TaggedValue, time: f64) -> TaggedValue {
	evaluate_animated(value, time).unwrap_or_else(|| value.clone())
}

/// An animated value with a keyframe at the given time holding the static value, or `None` if that type of value can't be animated.
pub fn animate(value: &TaggedValue, time: f64) -> Option<TaggedValue> {
	let curve_holding = |value: f64| {
		let mut curve = AnimationCurve::new();
		set_keyframe(&mut curve, time, value);
		curve
	};

	match value {
		TaggedValue::Number(number) => Some(TaggedValue::AnimationCurve(curve_holding(*number))),
		TaggedValue::DVec2(vector) => Some(TaggedValue::AnimationCurveVec2(AnimationCurveVec2 {
			x: curve_holding(vector.x),
			y: curve_holding(vector.y),
		})),
		TaggedValue::Integer(integer) => Some(TaggedValue::IntegerAnimationCurve(IntegerAnimationCurve {
			curve: curve_holding(*integer as f64),
		})),
		_ if holdable(value) => {
			let mut curve = AnimationCurve::new();
			set_held_keyframe(&mut curve, time, 0);
			Some(TaggedValue::AnimationHold(AnimationHold { curve, values: vec![value.clone()] }))
		}
		_ => None,
	}
}

/// Gives a held animation's curve a keyframe at the given time holding the value at the given index, replacing any keyframe already there.
pub fn set_held_keyframe(curve: &mut AnimationCurve, time: f64, index: usize) {
	if let Some(existing) = curve.keyframe_index_at(time) {
		curve.remove_keyframe(existing);
	}
	curve.insert_keyframe(Keyframe {
		left_handle: None,
		knot: DVec2::new(time, index as f64),
		interp_behavior: InterpolationBehavior::Hold,
		handle_mode: HandleMode::Sharp,
	});
}

/// Keeps a held animation's keyframes on whole indices of its values, holding each until the next, after edits that treat it as an ordinary curve.
pub fn normalize_held(value: &mut TaggedValue) {
	let TaggedValue::AnimationHold(hold) = value else { return };

	let last_index = hold.values.len().saturating_sub(1) as f64;
	let mut curve = AnimationCurve::new();
	for &keyframe in hold.curve.keyframes() {
		let mut keyframe = keyframe;
		keyframe.knot.y = keyframe.knot.y.round().clamp(0., last_index);
		keyframe.left_handle = None;
		keyframe.interp_behavior = InterpolationBehavior::Hold;
		keyframe.handle_mode = HandleMode::Sharp;
		curve.insert_keyframe(keyframe);
	}
	hold.curve = curve;
}

/// Keyframes a new static value into an animated value at the given time, for each component it changes.
/// Returns `None` if the static value is not of the type the animated value produces.
pub fn keyframe_static_value(animated: &TaggedValue, value: &TaggedValue, time: f64) -> Option<TaggedValue> {
	// A held animation gets a keyframe holding the value, which joins its list of values if it's new
	if let TaggedValue::AnimationHold(hold) = animated {
		if hold.values.first().and_then(TaggedValue::value_type_name) != value.value_type_name() {
			return None;
		}

		let mut hold = hold.clone();
		if hold.value(time) != Some(value) {
			let index = hold.values.iter().position(|held| held == value).unwrap_or_else(|| {
				hold.values.push(value.clone());
				hold.values.len() - 1
			});
			set_held_keyframe(&mut hold.curve, time, index);
		}
		return Some(TaggedValue::AnimationHold(hold));
	}

	let components = match value {
		TaggedValue::Integer(integer) => vec![*integer as f64],
		TaggedValue::Number(number) => vec![*number],
		TaggedValue::DVec2(vector) => vec![vector.x, vector.y],
		_ => return None,
	};

	let mut animated = animated.clone();
	let curves = animation_curves_mut(&mut animated)?;
	if curves.len() != components.len() {
		return None;
	}

	// Components left unchanged (save for rounding error, as from decomposing a transform) aren't keyframed
	for (curve, component) in curves.into_iter().zip(components) {
		if (curve.evaluate(time) - component).abs() > 1e-6 || curve.keyframes().is_empty() {
			set_keyframe(curve, time, component);
		}
	}

	Some(animated)
}

/// The value an edit gives a parameter, if it keyframes the new value at the given time: always for an animated parameter, and with Autokey for one whose static value it changes.
pub fn animated_edit(current: &TaggedValue, new_value: &TaggedValue, time: f64, autokey: bool) -> Option<TaggedValue> {
	if is_animated(current) {
		return keyframe_static_value(current, new_value, time);
	}

	let changed = match (current, new_value) {
		(TaggedValue::Number(current), TaggedValue::Number(new)) => (current - new).abs() > 1e-6,
		(TaggedValue::DVec2(current), TaggedValue::DVec2(new)) => !current.abs_diff_eq(*new, 1e-6),
		_ => current != new_value && current.value_type_name() == new_value.value_type_name(),
	};
	if autokey && changed { animate(new_value, time) } else { None }
}

/// Gives the curve a keyframe with the value at the given time, moving the one already there or else adding one with automatic handles.
pub fn set_keyframe(curve: &mut AnimationCurve, time: f64, value: f64) {
	let keyframe = match curve.keyframe_index_at(time).and_then(|index| curve.remove_keyframe(index)) {
		Some(mut keyframe) => {
			keyframe.translate(DVec2::new(0., value - keyframe.knot.y));
			keyframe
		}
		None => Keyframe::new_automatic(DVec2::new(time, value)),
	};

	curve.insert_keyframe(keyframe);
	curve.update_automatic_handles();
}

/// Adds a keyframe partway along one of a curve's segments, splitting the segment so the curve keeps its shape, and gives its index.
/// Gives `None` where the curve already has a keyframe, or before its first or after its last.
pub fn split_segment(curve: &mut AnimationCurve, time: f64) -> Option<usize> {
	if curve.keyframe_index_at(time).is_some() {
		return None;
	}
	let end_index = curve.keyframes().iter().position(|keyframe| keyframe.knot.x > time)?;
	let start_index = end_index.checked_sub(1)?;
	let (mut start, mut end) = (curve.keyframes()[start_index], curve.keyframes()[end_index]);
	let knot = DVec2::new(time, curve.evaluate(time));

	let inserted = match start.interp_behavior {
		InterpolationBehavior::Hold => Keyframe::new_hold(knot, None),
		InterpolationBehavior::Linear => Keyframe::new_linear(knot, None),
		InterpolationBehavior::Bezier { right_handle } => {
			// The segment's bezier as the curve evaluates it, divided where it reaches the time
			let bezier = segment_bezier(start.knot, right_handle, end.left_handle.unwrap_or(end.knot), end.knot);
			let t = kurbo::common::solve_itp(|t| bezier.eval(t).x - time, 0., 1., 1e-7, 1, 0.2, start.knot.x - time, end.knot.x - time);
			let (before, after) = (bezier.subsegment(0.0..t), bezier.subsegment(t..1.));
			let point = |point: kurbo::Point| DVec2::new(point.x, point.y);

			// The neighbors' handles become shorter but stay in line, so automatic ones would no longer keep the shape
			start.interp_behavior = InterpolationBehavior::Bezier { right_handle: point(before.p1) };
			end.left_handle = Some(point(after.p2));
			for neighbor in [&mut start, &mut end] {
				if neighbor.handle_mode == HandleMode::Auto {
					neighbor.handle_mode = HandleMode::Smooth;
				}
			}

			// Exactly at the time, rather than where solving for it landed within its tolerance
			Keyframe {
				handle_mode: HandleMode::Smooth,
				..Keyframe::new_bezier(knot, Some(point(before.p2)), point(after.p1))
			}
		}
	};

	curve.insert_keyframe(start);
	curve.insert_keyframe(end);
	Some(curve.insert_keyframe(inserted))
}

/// The opposite handle of a keyframe, turned to stay in line with its other handle while keeping its distance in time, since time and value have unrelated units.
pub fn aligned_handle(knot: DVec2, handle: DVec2, opposite: DVec2) -> DVec2 {
	let slope = (handle.y - knot.y) / (handle.x - knot.x);
	if slope.is_finite() {
		DVec2::new(opposite.x, knot.y + slope * (opposite.x - knot.x))
	} else {
		opposite
	}
}

/// A keyframe moved by a transform's translation, with its handles turned and resized around it by the rest of the transform, keeping a held keyframe's value and landing on a whole frame if given the frame rate.
pub fn transform_keyframe(mut keyframe: Keyframe, transform: DAffine2, held: bool, frame_rate: Option<f64>) -> Keyframe {
	let offset = if held { DVec2::new(transform.translation.x, 0.) } else { transform.translation };

	// The keyframe stays at or after the start of time
	let previous_knot = keyframe.knot;
	let mut knot = previous_knot + offset;
	knot.x = knot.x.max(0.);
	if let Some(frame_rate) = frame_rate {
		knot.x = (knot.x * frame_rate).round() / frame_rate;
	}

	let around_knot = |handle: DVec2| knot + transform.matrix2 * (handle - previous_knot);
	keyframe.knot = knot;
	keyframe.left_handle = keyframe.left_handle.map(|handle| keep_handle_side(around_knot(handle), knot, KeyframeHandleSide::Left));
	if let InterpolationBehavior::Bezier { right_handle } = &mut keyframe.interp_behavior {
		*right_handle = keep_handle_side(around_knot(*right_handle), knot, KeyframeHandleSide::Right);
	}

	// Handles placed automatically would be placed again without the turn or resize, so they're now the user's
	if transform.matrix2 != DMat2::IDENTITY && keyframe.handle_mode == HandleMode::Auto {
		keyframe.handle_mode = HandleMode::Smooth;
	}

	keyframe
}

/// A keyframe that stays put with some of its handles transformed around it by the linear part of a transform, then moved by its translation.
/// A lone transformed handle of a smooth keyframe keeps the opposite handle in line with it, as dragging it would.
pub fn transform_handles(mut keyframe: Keyframe, sides: &[KeyframeHandleSide], transform: DAffine2) -> Keyframe {
	let knot = keyframe.knot;
	let (left, right) = (keyframe.left_handle, keyframe.right_handle());
	let aligned = keyframe.handle_mode != HandleMode::Sharp;

	let transformed = |handle: DVec2, side: KeyframeHandleSide| {
		if !sides.contains(&side) {
			return handle;
		}
		keep_handle_side(knot + transform.matrix2 * (handle - knot) + transform.translation, knot, side)
	};
	let mut left = left.map(|handle| transformed(handle, KeyframeHandleSide::Left));
	let mut right = right.map(|handle| transformed(handle, KeyframeHandleSide::Right));

	if aligned && let (Some(left_handle), Some(right_handle)) = (left, right) {
		match (sides.contains(&KeyframeHandleSide::Left), sides.contains(&KeyframeHandleSide::Right)) {
			(true, false) => right = Some(aligned_handle(knot, left_handle, right_handle)),
			(false, true) => left = Some(aligned_handle(knot, right_handle, left_handle)),
			_ => {}
		}
	}

	keyframe.left_handle = left;
	if let (InterpolationBehavior::Bezier { right_handle }, Some(right)) = (&mut keyframe.interp_behavior, right) {
		*right_handle = right;
	}
	if aligned {
		keyframe.handle_mode = HandleMode::Smooth;
	}

	keyframe
}

/// Transforms the given handles of keyframes that stay put, found by their keyframes' times, except where a moved keyframe has replaced one.
/// Returns those it transformed, to be found again by time.
pub fn transform_unmoved_handles(curve: &mut AnimationCurve, handles: Vec<(f64, Vec<KeyframeHandleSide>)>, moved_times: &[f64], transform: DAffine2) -> Vec<(f64, Vec<KeyframeHandleSide>)> {
	let mut transformed = Vec::new();
	for (time, sides) in handles {
		if moved_times.contains(&time) {
			continue;
		}
		let Some(&keyframe) = curve.keyframe_index_at(time).and_then(|index| curve.keyframes().get(index)) else {
			continue;
		};

		curve.insert_keyframe(transform_handles(keyframe, &sides, transform));
		transformed.push((time, sides));
	}
	transformed
}

/// A handle kept on its own side of its keyframe, so the curve remains a function of time.
pub fn keep_handle_side(handle: DVec2, knot: DVec2, side: KeyframeHandleSide) -> DVec2 {
	match side {
		KeyframeHandleSide::Left => DVec2::new(handle.x.min(knot.x), handle.y),
		KeyframeHandleSide::Right => DVec2::new(handle.x.max(knot.x), handle.y),
	}
}

/// Reshapes the segment after a keyframe by moving both of its handles by an offset, as the Path tool molds a segment, with smooth handles beyond the segment turning to stay in line if `keep_aligned` is set.
pub fn mold_segment(curve: &mut AnimationCurve, index: usize, offset: DVec2, keep_aligned: bool) {
	let (Some(&start), Some(&end)) = (curve.keyframes().get(index), curve.keyframes().get(index + 1)) else {
		return;
	};
	let (mut start, mut end) = (start, end);
	let (start_knot, end_knot) = (start.knot, end.knot);

	// A segment without handles molds from those that draw it as it is, a third of the way from each end
	let (start_handle, end_handle) = match start.interp_behavior {
		InterpolationBehavior::Bezier { right_handle } => (right_handle, end.left_handle.unwrap_or(end_knot)),
		_ => (start_knot + (end_knot - start_knot) / 3., end_knot + (start_knot - end_knot) / 3.),
	};
	let within_segment = |handle: DVec2| DVec2::new(handle.x.clamp(start_knot.x, end_knot.x), handle.y);
	let (start_handle, end_handle) = (within_segment(start_handle + offset), within_segment(end_handle + offset));
	start.interp_behavior = InterpolationBehavior::Bezier { right_handle: start_handle };
	end.left_handle = Some(end_handle);

	// Molded handles become the user's, and each keyframe's other handle stays in line unless it's sharp or broken apart now
	for keyframe in [&mut start, &mut end] {
		keyframe.handle_mode = if keep_aligned && keyframe.handle_mode != HandleMode::Sharp {
			HandleMode::Smooth
		} else {
			HandleMode::Sharp
		};
	}
	if start.handle_mode == HandleMode::Smooth {
		start.left_handle = start.left_handle.map(|left| aligned_handle(start_knot, start_handle, left));
	}
	if end.handle_mode == HandleMode::Smooth
		&& let InterpolationBehavior::Bezier { right_handle } = &mut end.interp_behavior
	{
		*right_handle = aligned_handle(end_knot, end_handle, *right_handle);
	}

	curve.insert_keyframe(start);
	curve.insert_keyframe(end);
}

/// Gives a curve's keyframe a handle mode, turning Smooth handles in line with each other and leaving Auto ones for the curve to place.
pub fn set_handle_mode(curve: &mut AnimationCurve, index: usize, mode: HandleMode) {
	let Some(&keyframe) = curve.keyframes().get(index) else { return };
	let mut keyframe = keyframe;
	keyframe.handle_mode = mode;

	// Smooth handles take on the slope of the line from one to the other, keeping their distances in time
	if mode == HandleMode::Smooth
		&& let (Some(left), Some(right)) = (keyframe.left_handle, keyframe.right_handle())
	{
		let slope = (right.y - left.y) / (right.x - left.x);
		let knot = keyframe.knot;
		if slope.is_finite() {
			keyframe.left_handle = Some(DVec2::new(left.x, knot.y + slope * (left.x - knot.x)));
			keyframe.interp_behavior = InterpolationBehavior::Bezier {
				right_handle: DVec2::new(right.x, knot.y + slope * (right.x - knot.x)),
			};
		}
	}

	curve.insert_keyframe(keyframe);
}

/// Reshapes the handles of a curve's keyframe as an ease does. Eases and Flat turn the linear segments they reach into beziers, starting straight from the far keyframe, while held segments stay held.
pub fn ease_keyframe(curve: &mut AnimationCurve, index: usize, ease: KeyframeEase) {
	let keyframes = curve.keyframes();
	let Some(&keyframe) = keyframes.get(index) else { return };
	let mut previous = index.checked_sub(1).and_then(|previous| keyframes.get(previous)).copied();
	let mut next = keyframes.get(index + 1).copied();
	let (mut keyframe, knot) = (keyframe, keyframe.knot);

	let (eases_in, eases_out) = match ease {
		KeyframeEase::EaseIn => (true, false),
		KeyframeEase::EaseOut => (false, true),
		KeyframeEase::Flat | KeyframeEase::EaseInOut | KeyframeEase::SharpToNeighbors => (true, true),
	};
	let sharp_to_neighbors = ease == KeyframeEase::SharpToNeighbors;

	// A handle reaching toward a neighbor: level a third of the way there (or at its own length for Flat), or aimed straight at it for Sharp to Neighbors
	let handle = |existing: Option<DVec2>, neighbor: DVec2| match ease {
		KeyframeEase::SharpToNeighbors => knot + (neighbor - knot) / 3.,
		KeyframeEase::Flat => DVec2::new(existing.map_or(knot.x + (neighbor.x - knot.x) / 3., |handle| handle.x), knot.y),
		_ => DVec2::new(knot.x + (neighbor.x - knot.x) / 3., knot.y),
	};
	let straight_from = |far: DVec2| far + (knot - far) / 3.;

	if eases_in && let Some(previous) = &mut previous {
		if previous.interp_behavior == InterpolationBehavior::Linear && !sharp_to_neighbors {
			previous.interp_behavior = InterpolationBehavior::Bezier {
				right_handle: straight_from(previous.knot),
			};
		}
		if previous.right_handle().is_some() {
			keyframe.left_handle = Some(handle(keyframe.left_handle, previous.knot));
		}
	}
	if eases_out && let Some(next) = &mut next {
		if keyframe.interp_behavior == InterpolationBehavior::Linear && !sharp_to_neighbors {
			keyframe.interp_behavior = InterpolationBehavior::Bezier { right_handle: knot };
			next.left_handle = Some(next.knot + (knot - next.knot) / 3.);
		}
		if let InterpolationBehavior::Bezier { right_handle } = &mut keyframe.interp_behavior {
			*right_handle = handle(Some(*right_handle).filter(|right_handle| *right_handle != knot), next.knot);
		}
	}

	// Sharp to Neighbors breaks the keyframe's handles apart, and an ease leaves them smooth if they're still in line
	let left = keyframe.left_handle.filter(|_| previous.is_some_and(|previous| previous.right_handle().is_some()));
	let aligned = match (left, keyframe.right_handle()) {
		(Some(left), Some(right)) => (knot - left).perp_dot(right - knot).abs() <= 1e-9 * (knot - left).length() * (right - knot).length(),
		_ => true,
	};
	keyframe.handle_mode = if sharp_to_neighbors || !aligned { HandleMode::Sharp } else { HandleMode::Smooth };

	for keyframe in [previous, Some(keyframe), next].into_iter().flatten() {
		curve.insert_keyframe(keyframe);
	}
}

/// The sides of a curve's keyframe, as `[left, right]`, with `None` where no segment that handles could shape is beside it, and otherwise whether its handle reaches out into the segment there.
fn handle_sides(curve: &AnimationCurve, index: usize) -> [Option<bool>; 2] {
	let keyframes = curve.keyframes();
	let Some(keyframe) = keyframes.get(index) else { return [None, None] };

	let side = |segment_start: Option<&Keyframe>, handle: Option<DVec2>| match segment_start?.interp_behavior {
		InterpolationBehavior::Hold => None,
		InterpolationBehavior::Linear => Some(false),
		InterpolationBehavior::Bezier { .. } => Some(handle.is_some_and(|handle| handle != keyframe.knot)),
	};
	let previous = index.checked_sub(1).and_then(|previous| keyframes.get(previous));
	let has_next = index + 1 < keyframes.len();
	[side(previous, keyframe.left_handle), side(has_next.then_some(keyframe), keyframe.right_handle())]
}

/// Whether a curve's keyframe lacks a handle reaching out into a segment beside it that one could shape, by being retracted there or beside a linear segment.
pub fn handle_missing(curve: &AnimationCurve, index: usize) -> bool {
	handle_sides(curve, index).contains(&Some(false))
}

/// Makes the segment after a curve's keyframe a bezier with both handles retracted, which keeps the shape a linear one had, unless it's a bezier already.
/// Keyframes at its ends with automatic handles become sharp, so their handles there stay retracted. Returns whether the segment changed.
pub fn retracted_bezier(curve: &mut AnimationCurve, index: usize) -> bool {
	let keyframes = curve.keyframes();
	let Some(&start) = keyframes.get(index) else { return false };
	if matches!(start.interp_behavior, InterpolationBehavior::Bezier { .. }) {
		return false;
	}
	let end = keyframes.get(index + 1).copied();

	let sharpened = |keyframe: Keyframe| match keyframe.handle_mode {
		HandleMode::Auto if end.is_some() => HandleMode::Sharp,
		mode => mode,
	};
	curve.insert_keyframe(Keyframe {
		interp_behavior: InterpolationBehavior::Bezier { right_handle: start.knot },
		handle_mode: sharpened(start),
		..start
	});
	if let Some(end) = end {
		curve.insert_keyframe(Keyframe {
			left_handle: Some(end.knot),
			handle_mode: sharpened(end),
			..end
		});
	}
	true
}

/// Turns the linear segment on a side of a curve's keyframe into a bezier with retracted handles, for a handle given to the keyframe there to shape. Returns whether it was linear.
pub fn bend_linear_side(curve: &mut AnimationCurve, index: usize, side: KeyframeHandleSide) -> bool {
	let segment_start = match side {
		KeyframeHandleSide::Left => index.checked_sub(1),
		KeyframeHandleSide::Right => Some(index),
	};
	let Some(segment_start) = segment_start else { return false };

	let linear = curve.keyframes().get(segment_start).is_some_and(|keyframe| keyframe.interp_behavior == InterpolationBehavior::Linear);
	linear && retracted_bezier(curve, segment_start)
}

/// Retracts the handles of a curve's keyframes into them, leaving them sharp, or else gives smooth handles to those missing any, as double-clicking an anchor does in the Path tool.
/// A keyframe's lone handle is mirrored to its other side, and with none, both are placed as automatic ones would be. Linear segments given handles become beziers.
pub fn toggle_handles(curve: &mut AnimationCurve, indices: &[usize], retract: bool) {
	let mut placed_automatically = Vec::new();
	for &index in indices {
		let Some(&keyframe) = curve.keyframes().get(index) else { continue };
		let knot = keyframe.knot;

		if retract {
			let mut keyframe = keyframe;
			keyframe.left_handle = Some(knot);
			if let InterpolationBehavior::Bezier { right_handle } = &mut keyframe.interp_behavior {
				*right_handle = knot;
			}
			keyframe.handle_mode = HandleMode::Sharp;
			curve.insert_keyframe(keyframe);
			continue;
		}

		let [left, right] = handle_sides(curve, index);
		for (side, reaches) in [(KeyframeHandleSide::Left, left), (KeyframeHandleSide::Right, right)] {
			if reaches == Some(false) {
				bend_linear_side(curve, index, side);
			}
		}

		let keyframes = curve.keyframes();
		let Some(&keyframe) = keyframes.get(index) else { continue };
		let mut keyframe = keyframe;

		// The mirror of a lone handle, shortened so it doesn't pass the neighboring keyframe on its side
		let mirrored = |handle: DVec2, neighbor: Option<&Keyframe>| {
			let reach = knot - handle;
			let scale = neighbor.map_or(1., |neighbor| ((neighbor.knot.x - knot.x) / reach.x).abs().min(1.));
			knot + reach * scale
		};

		match (left, right) {
			(Some(true), Some(false)) => {
				let Some(left_handle) = keyframe.left_handle else { continue };
				let right_handle = mirrored(left_handle, keyframes.get(index + 1));
				keyframe.interp_behavior = InterpolationBehavior::Bezier { right_handle };
				keyframe.handle_mode = HandleMode::Smooth;
			}
			(Some(false), Some(true)) => {
				let Some(right_handle) = keyframe.right_handle() else { continue };
				keyframe.left_handle = Some(mirrored(right_handle, index.checked_sub(1).and_then(|previous| keyframes.get(previous))));
				keyframe.handle_mode = HandleMode::Smooth;
			}
			(Some(false), _) | (_, Some(false)) => {
				keyframe.handle_mode = HandleMode::Auto;
				placed_automatically.push(index);
			}
			_ => continue,
		}
		curve.insert_keyframe(keyframe);
	}
	if retract {
		return;
	}

	// Handles placed automatically are then left to the user as smooth ones
	curve.update_automatic_handles();
	for index in placed_automatically {
		if let Some(&keyframe) = curve.keyframes().get(index) {
			curve.insert_keyframe(Keyframe {
				handle_mode: HandleMode::Smooth,
				..keyframe
			});
		}
	}
}

/// The unit shown after an animated parameter's values, and the labels of a vector parameter's two components.
pub fn value_presentation(network_interface: &NodeNetworkInterface, parameter: &AnimatedParameter) -> (String, [&'static str; 2]) {
	use graphene_std::transform_nodes::transform;

	let path = &parameter.network_path;
	if network_interface.reference(&parameter.node_id, path) == Some(DefinitionIdentifier::ProtoNode(transform::IDENTIFIER)) {
		match parameter.input_index {
			index if index == transform::TranslationInput::INDEX => return (" px".into(), ["X", "Y"]),
			index if index == transform::RotationInput::INDEX => return ("°".into(), ["", ""]),
			index if index == transform::ScaleInput::INDEX => return (String::new(), ["W", "H"]),
			index if index == transform::SkewInput::INDEX => return ("°".into(), ["X", "Y"]),
			_ => {}
		}
	}

	let unit = match network_interface.implementation(&parameter.node_id, path) {
		Some(DocumentNodeImplementation::ProtoNode(identifier)) => graphene_std::registry::NODE_METADATA
			.lock()
			.ok()
			.and_then(|metadata| metadata.get(identifier).and_then(|metadata| metadata.fields.get(parameter.input_index)).and_then(|field| field.unit))
			.unwrap_or_default()
			.to_string(),
		_ => String::new(),
	};
	(unit, ["X", "Y"])
}

pub fn interpolation_of(keyframe: &Keyframe) -> TimelineInterpolation {
	match keyframe.interp_behavior {
		InterpolationBehavior::Bezier { .. } => TimelineInterpolation::Bezier,
		InterpolationBehavior::Linear => TimelineInterpolation::Linear,
		InterpolationBehavior::Hold => TimelineInterpolation::Hold,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A curve rising along an S-shaped bezier from 0 at time 0 to 10 at time 3, holding until time 5 where it's 20, then falling in a line to 0 at time 7.
	fn curve() -> AnimationCurve {
		let mut curve = AnimationCurve::new();
		curve.insert_keyframe(Keyframe::new_bezier(DVec2::new(0., 0.), None, DVec2::new(1.5, 0.)));
		curve.insert_keyframe(Keyframe::new_hold(DVec2::new(3., 10.), Some(DVec2::new(1.5, 10.))));
		curve.insert_keyframe(Keyframe::new_linear(DVec2::new(5., 20.), None));
		curve.insert_keyframe(Keyframe::new_linear(DVec2::new(7., 0.), None));
		curve
	}

	#[test]
	fn splitting_a_segment_keeps_the_curve_shape() {
		for time in [1., 2.25, 4., 6.] {
			let mut split = curve();
			let index = split_segment(&mut split, time).expect("a keyframe is added partway along a segment");
			assert_eq!(split.keyframes()[index].knot.x, time);

			for step in 0..=140 {
				let sample = step as f64 * 0.05;
				// Alike within the precision a bezier segment is evaluated to, since it's solved for numerically
				let (before, after) = (curve().evaluate(sample), split.evaluate(sample));
				assert!((after - before).abs() < 1e-4, "split at {time} changed the value at {sample} from {before} to {after}");
			}
		}
	}

	#[test]
	fn splitting_needs_a_segment_without_a_keyframe_there() {
		let mut curve = curve();
		assert_eq!(split_segment(&mut curve, 3.), None);
		assert_eq!(split_segment(&mut curve, 8.), None);
		assert_eq!(curve.keyframes().len(), 4);
	}

	#[test]
	fn a_bezier_with_retracted_handles_keeps_a_linear_segments_shape() {
		let mut bezier = curve();
		assert!(retracted_bezier(&mut bezier, 2));
		assert!(!retracted_bezier(&mut bezier, 2));

		let [start, end] = [bezier.keyframes()[2], bezier.keyframes()[3]];
		assert_eq!(start.right_handle(), Some(start.knot));
		assert_eq!(end.left_handle, Some(end.knot));

		for step in 0..=140 {
			let sample = step as f64 * 0.05;
			let (before, after) = (curve().evaluate(sample), bezier.evaluate(sample));
			assert!((after - before).abs() < 1e-4, "the value at {sample} changed from {before} to {after}");
		}
	}

	#[test]
	fn the_view_state_round_trips_with_snapping_on_where_it_was_never_set() {
		let view = TimelineViewState {
			normalize_curves: true,
			rate_of_change: true,
			follow_selection: true,
			snapping: false,
			views: TimelineViews {
				time: Some(TimelineTimeView {
					pixels_per_frame: 4.,
					start_frame: -10.,
				}),
				value: Some(TimelineValueView {
					range: [-2., 5.],
					normalized: false,
					rate_of_change: true,
				}),
			},
			..Default::default()
		};
		let serialized = serde_json::to_string(&view).unwrap();
		assert_eq!(serde_json::from_str::<TimelineViewState>(&serialized).unwrap(), view);

		assert!(serde_json::from_str::<TimelineViewState>("{}").unwrap().snapping);
	}

	#[test]
	fn recovering_a_lone_handle_mirrors_it_within_its_segment() {
		let mut curve = AnimationCurve::new();
		curve.insert_keyframe(Keyframe::new_bezier(DVec2::new(0., 0.), None, DVec2::new(0.5, 0.)));
		curve.insert_keyframe(Keyframe::new_linear(DVec2::new(3., 10.), Some(DVec2::new(1., 6.))));
		curve.insert_keyframe(Keyframe::new_linear(DVec2::new(4., 0.), None));
		assert!(handle_missing(&curve, 1));

		toggle_handles(&mut curve, &[1], false);
		let keyframe = curve.keyframes()[1];
		assert_eq!(keyframe.left_handle, Some(DVec2::new(1., 6.)));
		// Half as long, since the next keyframe is half as far away in time as the lone handle reaches
		assert_eq!(keyframe.right_handle(), Some(DVec2::new(4., 12.)));
		assert_eq!(keyframe.handle_mode, HandleMode::Smooth);
		assert!(!handle_missing(&curve, 1));
	}
}
