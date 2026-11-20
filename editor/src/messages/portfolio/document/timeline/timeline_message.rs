use super::utility_types::{AnimatedCurve, AnimatedParameter, KeyframeEase, KeyframeHandleMode, KeyframeHandleSide, TimelineInterpolation, TimelineViews};
use crate::messages::prelude::*;
use graph_craft::document::NodeId;
use graph_craft::document::value::TaggedValue;
use graphene_std::color::SRGBA8;

/// The Timeline panel lets the user keyframe node parameters over time and play back the resulting animation.
#[impl_message(Message, DocumentMessage, Timeline)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum TimelineMessage {
	/// Rebuild what the panel shows from the document's animated parameters.
	Refresh,
	/// Send all of what the panel shows, even what's unchanged since last sent, for the document becoming active in place of another the panel was showing.
	Resend,
	/// Empty the panel of what the document showed, for when no other document remains open.
	Clear,
	/// The playhead moved, playback started or stopped, or a playback setting changed.
	PlaybackChanged,
	/// Replace the values of animated parameters, as staged by an edit queued after the history transaction it belongs to.
	SetParameterValues {
		values: Vec<(AnimatedParameter, TaggedValue)>,
	},

	/// Start animating a parameter of a node in the selected network, with a keyframe holding its current value at the playhead, or stop animating it at its current value.
	ToggleParameterAnimated {
		node_id: NodeId,
		input_index: usize,
	},
	/// Show a vector parameter's components on separate rows or together on one.
	ToggleParameterExpanded {
		parameter: AnimatedParameter,
	},
	/// Hide or show the rows of the parameters beneath a row naming a node, by its key.
	ToggleNodeCollapsed {
		key: String,
	},
	SetCurvesVisible {
		curves: Vec<AnimatedCurve>,
		visible: bool,
	},
	SetCurvesLocked {
		curves: Vec<AnimatedCurve>,
		locked: bool,
	},
	/// Select the rows showing the curves, by their indices among all the panel's curves, in place of those selected before.
	SelectTracks {
		curves: Vec<u32>,
	},
	/// Keyframe a held parameter's value at the playhead.
	SetHeldValueAtPlayhead {
		parameter: AnimatedParameter,
		value: Box<TaggedValue>,
	},
	/// Give the curves, by their indices among all the panel's curves, a color, as part of the history step begun when the color picker started changing it.
	SetCurveColors {
		curves: Vec<u32>,
		color: SRGBA8,
	},
	/// Remember the height a row was resized to, by its key.
	SetRowHeight {
		key: String,
		height: f64,
	},
	/// Set whether the curve editor scales each curve to fill its height, rather than showing every curve against the same values.
	SetNormalizeCurves {
		normalize: bool,
	},
	/// Set whether the curve editor graphs how fast each curve's value changes, rather than the value itself.
	SetRateOfChange {
		rate_of_change: bool,
	},
	/// Set whether the panel shows only the animated parameters of the selected layers and nodes.
	SetFollowSelection {
		follow_selection: bool,
	},
	SetSearch {
		search: String,
	},
	SetCurveEditor {
		curve_editor: bool,
	},
	SetSnapping {
		snapping: bool,
	},
	/// Remember how far the panel is zoomed and scrolled.
	SetViews {
		views: TimelineViews,
	},

	/// Add keyframes holding the curves' current values at the playhead, or remove those already there.
	ToggleKeyframesAtPlayhead {
		curves: Vec<AnimatedCurve>,
	},
	/// Move the playhead to the nearest keyframe before or after it, on the given curves or else on any curve the panel shows.
	JumpToKeyframe {
		curves: Vec<AnimatedCurve>,
		forward: bool,
	},
	/// Keyframe a new value for one component of an animated parameter at the playhead.
	SetValueAtPlayhead {
		curve: AnimatedCurve,
		value: f64,
	},

	/// Select keyframes, and handles apart from their keyframes, by their curves' indices in the panel and their keyframes' indices along those curves, adding to the selection if `extend` is set.
	SelectKeyframes {
		keyframes: Vec<(u32, u32)>,
		handles: Vec<(u32, u32, KeyframeHandleSide)>,
		extend: bool,
	},
	DeselectAllKeyframes,
	SelectAllKeyframes,
	/// Delete the selected keyframes, and retract the selected handles into their keyframes.
	DeleteSelected,
	/// Give the selected segments, those between two selected keyframes, an interpolation.
	SetSelectedInterpolation {
		interpolation: TimelineInterpolation,
	},
	/// Give the selected keyframes, and those of the selected handles, a handle mode.
	SetSelectedHandleMode {
		mode: KeyframeHandleMode,
	},
	/// Reshape the handles of the selected keyframes, and those of the selected handles, as an ease does.
	EaseSelected {
		ease: KeyframeEase,
	},
	/// Retract the handles of keyframes, by their curves' indices in the panel and their own indices along those curves, or give smooth handles to those missing any.
	ToggleKeyframeHandles {
		keyframes: Vec<(u32, u32)>,
	},
	/// Add keyframes to the curves, by their indices among all the panel's curves, where the time falls partway along their segments, keeping the curves' shapes, and select them.
	InsertKeyframes {
		curves: Vec<u32>,
		time: f64,
	},

	CopySelectedKeyframes,
	CutSelectedKeyframes,
	/// Paste the copied keyframes onto the curves they were copied from, starting at the playhead.
	PasteKeyframes,

	/// Begin dragging the selected keyframes (or copies of them if `duplicate` is set) and the selected handles.
	StartKeyframeDrag {
		duplicate: bool,
	},
	/// Move the selected keyframes and handles by offsets from where they were when the drag started: in time for all, and in value for those on the given curves.
	DragKeyframes {
		time_offset: f64,
		/// Each curve's offset in value, by its index among all the panel's curves.
		value_offsets: Vec<(u32, f64)>,
	},
	/// Transform the selected keyframes and handles from where they were when the drag started, landing moved keyframes on whole frames if `snap` is set.
	/// Keyframes move by each transform's translation alone, while their handles also turn and resize around them by the rest of it.
	TransformKeyframes {
		/// Each curve's affine transform of time and value, as the columns of its matrix, by its index among all the panel's curves.
		transforms: Vec<(u32, [f64; 6])>,
		snap: bool,
	},
	/// Begin molding the segment of a curve, by its index among all the panel's curves, that follows one of its keyframes.
	StartSegmentMold {
		curve_index: u32,
		keyframe_index: u32,
	},
	/// Move both handles of the segment being molded by an offset in time and value from where they were when molding began, turning smooth handles beyond the segment to stay in line unless `break_aligned` is set.
	MoldSegment {
		offset: (f64, f64),
		break_aligned: bool,
	},
	/// Begin dragging a handle of a keyframe on a curve, by the curve's index among all the panel's curves.
	StartKeyframeHandleDrag {
		curve_index: u32,
	},
	/// Place a keyframe and its handles, each as a time and value, as dragging one of its handles shapes them.
	/// The keyframe, by its curve's index among all the panel's curves and its own index along that curve, keeps its place in order.
	ShapeKeyframe {
		curve_index: u32,
		keyframe_index: u32,
		knot: (f64, f64),
		left_handle: Option<(f64, f64)>,
		right_handle: Option<(f64, f64)>,
		handle_mode: KeyframeHandleMode,
	},
	EndKeyframeDrag,
	AbortKeyframeDrag,
}
