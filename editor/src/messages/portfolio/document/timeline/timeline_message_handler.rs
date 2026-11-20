use super::utility_types::*;
use crate::messages::animation::{AnimationMessageHandler, AnimationTimeMode, PlaybackEnd};
use crate::messages::input_mapper::utility_types::keyboard::Key;
use crate::messages::input_mapper::utility_types::macros::{action_shortcut, action_shortcut_manual};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{FlowType, InputConnector, NodeNetworkInterface, OutputConnector};
use crate::messages::portfolio::utility_types::PanelType;
use crate::messages::prelude::*;
use glam::{DAffine2, DVec2};
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{DocumentNodeImplementation, NetworkId, NodeId, NodeInput, NodeNetwork};
use graphene_animation::{AnimationCurve, HandleMode, InterpolationBehavior, Keyframe, SAME_TIME_TOLERANCE};
use graphene_std::blending::BlendMode;
use graphene_std::choice_type::ChoiceTypeStatic;
use graphene_std::color::SRGBA8;
use std::collections::{HashMap, HashSet};

/// The width in pixels of a channel row's value field, or of the pair of them showing a collapsed vector parameter.
const VALUE_FIELD_WIDTH: u32 = 120;

#[derive(ExtractField)]
pub struct TimelineMessageContext<'a> {
	pub network_interface: &'a mut NodeNetworkInterface,
	pub selection_network_path: &'a [NodeId],
	pub animation: &'a AnimationMessageHandler,
	pub timeline_open: bool,
	pub view: &'a mut TimelineViewState,
}

/// Keyframes copied from one curve, each with the value it holds if the curve is held.
type CopiedKeyframes = Vec<(Keyframe, Option<TaggedValue>)>;

#[derive(Debug, Clone, Default, ExtractField)]
pub struct TimelineMessageHandler {
	/// Every curve the panel last showed, in order, which the frontend refers to by index.
	curves: Vec<AnimatedCurve>,
	selected_keyframes: HashSet<KeyframeReference>,
	/// Handles selected apart from their keyframes, which are themselves unselected.
	selected_handles: HashSet<HandleReference>,
	/// The times of the selected keyframes and of the selected handles' keyframes when last refreshed, which find them again if an edit elsewhere shifts their indices.
	/// Cleared where the selection is changed along with the curves, until the next refresh records it.
	selection_times: HashMap<KeyframeReference, f64>,
	/// The curves of the selected rows, which the lock, visibility, and color controls above them act on.
	selected_curves: HashSet<AnimatedCurve>,
	search: String,
	curve_editor: bool,
	/// The values of the parameters with selected keyframes or handles as they were when the ongoing drag began.
	drag_start: Option<HashMap<AnimatedParameter, TaggedValue>>,
	/// The selection as it was when the ongoing drag began.
	drag_start_selection: HashSet<KeyframeReference>,
	drag_start_handle_selection: HashSet<HandleReference>,
	/// Whether the ongoing drag moves copies of the selected keyframes, leaving the originals in place.
	drag_duplicates: bool,
	/// The curve and the keyframe beginning the segment that the ongoing drag molds.
	molding: Option<(AnimatedCurve, usize)>,
	/// Copied keyframes and the curves they came from, timed relative to the earliest of them, each with the value it holds if its curve is held.
	clipboard: Vec<(AnimatedCurve, CopiedKeyframes)>,
	/// The tracks as last sent to the frontend.
	last_sent_tracks: Option<Vec<TimelineTrack>>,
	last_sent_playback: Option<TimelinePlayback>,
}

#[message_handler_data]
impl MessageHandler<TimelineMessage, TimelineMessageContext<'_>> for TimelineMessageHandler {
	fn process_message(&mut self, message: TimelineMessage, responses: &mut VecDeque<Message>, context: TimelineMessageContext) {
		let TimelineMessageContext {
			network_interface,
			selection_network_path,
			animation,
			timeline_open,
			view,
		} = context;
		let time = animation.animation_time();
		self.reselect_by_time(network_interface);

		match message {
			TimelineMessage::Refresh => {
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::Resend => {
				self.last_sent_tracks = None;
				self.last_sent_playback = None;
				self.refresh(network_interface, animation, timeline_open, view, responses);

				// Sent even while the panel is closed, so it opens to them
				responses.add(FrontendMessage::UpdateTimelineViews { views: view.views });
			}
			TimelineMessage::Clear => {
				self.last_sent_tracks = None;
				self.last_sent_playback = None;

				// Sent even while the panel is closed, so it doesn't open to them
				let layout_targets = [
					LayoutTarget::TimelinePanelChannels,
					LayoutTarget::TimelinePanelChannelsBar,
					LayoutTarget::TimelinePanelContextMenu,
					LayoutTarget::TimelinePanelControlBar,
				];
				for layout_target in layout_targets {
					responses.add(LayoutMessage::SendLayout {
						layout: Layout::default(),
						layout_target,
					});
				}
				responses.add(FrontendMessage::UpdateTimelineTracks { tracks: Vec::new() });
				responses.add(FrontendMessage::UpdateTimelinePlayback {
					playback: Self::default().playback(&AnimationMessageHandler::default(), &TimelineViewState::default()),
				});
				responses.add(FrontendMessage::UpdateTimelineViews { views: TimelineViews::default() });
			}
			TimelineMessage::PlaybackChanged => {
				self.refresh(network_interface, animation, timeline_open, view, responses);

				// Animated parameters show their value at the playhead in the Inspector, including those the panel doesn't show
				let animated_parameters = Self::find_animated_parameters(network_interface);
				if !self.curves.is_empty() || !animated_parameters.is_empty() {
					responses.add(InspectorMessage::Refresh);
				}

				// The Layers panel shows whether each layer with animated clipping is clipped at the playhead
				let clipping_layers: Vec<NodeId> = animated_parameters
					.iter()
					.filter(|parameter| Self::is_clip_parameter(network_interface, parameter))
					.filter_map(|parameter| Self::layer(network_interface, parameter))
					.collect();
				if !clipping_layers.is_empty() {
					responses.add(NodeGraphMessage::SendLayerPanelDetails { layers: clipping_layers });
				}
			}
			TimelineMessage::SetParameterValues { values } => {
				Self::apply_values(network_interface, values);
				Self::document_changed(responses);
			}

			TimelineMessage::ToggleParameterAnimated { node_id, input_index } => {
				let input_connector = InputConnector::node_at_index(node_id, input_index);
				let Some(NodeInput::Value { tagged_value, .. }) = network_interface.input_from_connector(&input_connector, selection_network_path) else {
					return;
				};

				let new_value = match evaluate_animated(tagged_value, time) {
					Some(static_value) => static_value,
					None => {
						// An input its node needs constant at compile time can't vary over time
						if network_interface.is_constant_input(&node_id, input_index, selection_network_path) {
							return;
						}
						let Some(animated_value) = animate(tagged_value, time) else {
							log::warn!("This parameter's value can't be animated in the Timeline panel");
							return;
						};
						animated_value
					}
				};

				let parameter = AnimatedParameter {
					network_path: selection_network_path.to_vec(),
					node_id,
					input_index,
				};
				Self::commit_in_transaction(HashMap::from([(parameter, new_value)]), responses);

				if !timeline_open {
					responses.add(WorkspaceMessage::FocusPanel { panel_type: PanelType::Timeline });
				}
			}
			TimelineMessage::ToggleParameterExpanded { parameter } => {
				toggle_membership(&mut view.expanded_parameters, parameter, None);
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetCurvesVisible { curves, visible } => {
				for curve in curves {
					toggle_membership(&mut view.hidden_curves, curve, Some(!visible));
				}
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetCurvesLocked { curves, locked } => {
				for curve in curves {
					toggle_membership(&mut view.locked_curves, curve, Some(locked));
				}
				self.selected_keyframes.retain(|keyframe| !view.locked_curves.contains(&keyframe.curve));
				self.selected_handles.retain(|handle| !view.locked_curves.contains(&handle.keyframe.curve));
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::ToggleNodeCollapsed { key } => {
				toggle_membership(&mut view.collapsed_nodes, key, None);
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SelectTracks { curves } => {
				self.selected_curves = curves.into_iter().filter_map(|index| self.curves.get(index as usize).cloned()).collect();
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetCurveColors { curves, color } => {
				// Each curve keeps its color in its own data, so undoing restores it along with the rest of the document
				let mut staged: HashMap<AnimatedParameter, TaggedValue> = HashMap::new();
				for curve in curves.iter().filter_map(|&index| self.curves.get(index as usize)) {
					let Some(value) = staged.get(&curve.parameter).or_else(|| Self::parameter_value(network_interface, &curve.parameter)) else {
						continue;
					};
					let mut value = value.clone();
					if let Some(mut animation_curves) = animation_curves_mut(&mut value)
						&& let Some(animation_curve) = animation_curves.get_mut(curve.component)
					{
						animation_curve.color = Some([color.red, color.green, color.blue]);
					}
					staged.insert(curve.parameter.clone(), value);
				}
				Self::apply_values(network_interface, staged);
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetRowHeight { key, height } => {
				view.row_heights.insert(key, height);
			}
			TimelineMessage::SetSearch { search } => {
				self.search = search;
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetCurveEditor { curve_editor } => {
				self.curve_editor = curve_editor;
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetNormalizeCurves { normalize } => {
				view.normalize_curves = normalize;
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetRateOfChange { rate_of_change } => {
				view.rate_of_change = rate_of_change;
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetFollowSelection { follow_selection } => {
				view.follow_selection = follow_selection;
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SetSnapping { snapping } => {
				view.snapping = snapping;
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			// The panel keeps showing these itself, so nothing is sent back
			TimelineMessage::SetViews { views } => {
				view.views = views;
			}

			TimelineMessage::ToggleKeyframesAtPlayhead { curves } => {
				let curves: Vec<_> = curves.into_iter().filter(|curve| !view.locked_curves.contains(curve)).collect();
				let any_keyframe_at_playhead = curves
					.iter()
					.any(|curve| Self::with_curve(network_interface, curve, |curve| curve.keyframe_index_at(time).is_some()).unwrap_or_default());

				let mut staged = HashMap::new();
				for curve in &curves {
					Self::stage_curve_edit(view, network_interface, &mut staged, curve, |animation_curve| {
						if any_keyframe_at_playhead {
							if let Some(index) = animation_curve.keyframe_index_at(time)
								&& animation_curve.keyframes().len() > 1
							{
								animation_curve.remove_keyframe(index);
								animation_curve.update_automatic_handles();
							}
						} else {
							set_keyframe(animation_curve, time, animation_curve.evaluate(time));
						}
					});
				}
				self.selected_keyframes.clear();
				self.selected_handles.clear();
				Self::commit_in_transaction(staged, responses);
			}
			TimelineMessage::JumpToKeyframe { curves, forward } => {
				let curves = if curves.is_empty() {
					self.curves.iter().filter(|curve| !view.hidden_curves.contains(curve)).cloned().collect()
				} else {
					curves
				};

				let times = curves
					.iter()
					.filter_map(|curve| Self::with_curve(network_interface, curve, |curve| curve.keyframes().iter().map(|keyframe| keyframe.knot.x).collect::<Vec<_>>()))
					.flatten();

				// A keyframe outside the range is jumped to all the same
				let frame_rate = (animation.animation_time_mode() == AnimationTimeMode::FrameBased).then(|| animation.frame_rate());
				if let Some(target) = adjacent_keyframe_time(times, time, forward, frame_rate) {
					responses.add(AnimationMessage::SetPlayheadTime {
						time: target,
						allow_outside_range: true,
					});
				}
			}
			TimelineMessage::SetValueAtPlayhead { curve, value } => {
				if view.locked_curves.contains(&curve) {
					return;
				}

				// The value field starts the history transaction itself when editing begins
				let mut staged = HashMap::new();
				Self::stage_curve_edit(view, network_interface, &mut staged, &curve, |animation_curve| set_keyframe(animation_curve, time, value));
				Self::apply_values(network_interface, staged);
				Self::document_changed(responses);
			}

			TimelineMessage::SetHeldValueAtPlayhead { parameter, value } => {
				let Some(current) = Self::parameter_value(network_interface, &parameter) else { return };
				if let Some(keyframed) = keyframe_static_value(current, &value, time)
					&& keyframed != *current
				{
					Self::commit_in_transaction(HashMap::from([(parameter, keyframed)]), responses);
				}
			}

			TimelineMessage::SelectKeyframes { keyframes, handles, extend } => {
				if !extend {
					self.selected_keyframes.clear();
					self.selected_handles.clear();
				}

				// Keyframes and handles no longer on their curves, which may have changed since last shown, are left out
				let unlocked_curve = |curve_index: u32| self.curves.get(curve_index as usize).filter(|curve| !view.locked_curves.contains(curve)).cloned();
				for (curve_index, keyframe_index) in keyframes {
					let index = keyframe_index as usize;
					let Some(curve) = unlocked_curve(curve_index) else { continue };
					if Self::with_curve(network_interface, &curve, |animation_curve| index < animation_curve.keyframes().len()) == Some(true) {
						self.selected_keyframes.insert(KeyframeReference { curve, index });
					}
				}
				for (curve_index, keyframe_index, side) in handles {
					let index = keyframe_index as usize;
					let Some(curve) = unlocked_curve(curve_index) else { continue };
					if Self::with_curve(network_interface, &curve, |animation_curve| has_shaping_handle(animation_curve, index, side)) == Some(true) {
						let keyframe = KeyframeReference { curve, index };
						self.selected_handles.insert(HandleReference { keyframe, side });
					}
				}

				// A selected keyframe brings its handles along with it, so they aren't selected apart from it
				self.selected_handles.retain(|handle| !self.selected_keyframes.contains(&handle.keyframe));
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::DeselectAllKeyframes => {
				self.selected_keyframes.clear();
				self.selected_handles.clear();
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::SelectAllKeyframes => {
				self.selected_keyframes.clear();
				self.selected_handles.clear();
				for curve in &self.curves {
					if view.locked_curves.contains(curve) || view.hidden_curves.contains(curve) {
						continue;
					}

					let keyframe_count = Self::with_curve(network_interface, curve, |curve| curve.keyframes().len()).unwrap_or_default();
					self.selected_keyframes.extend((0..keyframe_count).map(|index| KeyframeReference { curve: curve.clone(), index }));
				}
				self.refresh(network_interface, animation, timeline_open, view, responses);
			}
			TimelineMessage::DeleteSelected => {
				if self.selected_keyframes.is_empty() && self.selected_handles.is_empty() {
					return;
				}

				let mut staged = HashMap::new();
				let keyframes = Self::group_by_curve(&self.selected_keyframes);
				let curves: HashSet<_> = keyframes.keys().cloned().chain(self.selected_handles.iter().map(|handle| handle.keyframe.curve.clone())).collect();
				for curve in curves {
					// Removing from the end keeps the earlier indices valid
					let mut indices = keyframes.get(&curve).cloned().unwrap_or_default();
					indices.sort_unstable_by(|a, b| b.cmp(a));
					let handles: Vec<_> = self.selected_handles.iter().filter(|handle| handle.keyframe.curve == curve).collect();

					Self::stage_curve_edit(view, network_interface, &mut staged, &curve, |animation_curve| {
						let value_at_playhead = animation_curve.evaluate(time);

						// A deleted handle retracts into its keyframe, as the Path tool's do
						for handle in handles {
							let Some(&keyframe) = animation_curve.keyframes().get(handle.keyframe.index) else { continue };
							let mut keyframe = keyframe;
							match handle.side {
								KeyframeHandleSide::Left => keyframe.left_handle = Some(keyframe.knot),
								KeyframeHandleSide::Right => {
									if let InterpolationBehavior::Bezier { right_handle } = &mut keyframe.interp_behavior {
										*right_handle = keyframe.knot;
									}
								}
							}
							keyframe.handle_mode = HandleMode::Sharp;
							animation_curve.insert_keyframe(keyframe);
						}

						for index in indices {
							animation_curve.remove_keyframe(index);
						}

						// An animated parameter always keeps a keyframe, since a curve without any has no value
						if animation_curve.keyframes().is_empty() {
							set_keyframe(animation_curve, time, value_at_playhead);
						}
						animation_curve.update_automatic_handles();
					});
				}

				self.selected_keyframes.clear();
				self.selected_handles.clear();
				Self::commit_in_transaction(staged, responses);
			}
			TimelineMessage::SetSelectedInterpolation { interpolation } => {
				let mut staged = HashMap::new();
				for (curve, segment_starts) in self.selected_segments() {
					Self::stage_curve_edit(view, network_interface, &mut staged, &curve, |animation_curve| {
						for index in segment_starts {
							let interp_behavior = match interpolation {
								// A bezier begins with its handles retracted, leaving the segment's shape and the keyframes' other handles as they were
								TimelineInterpolation::Bezier => {
									retracted_bezier(animation_curve, index);
									continue;
								}
								TimelineInterpolation::Linear => InterpolationBehavior::Linear,
								TimelineInterpolation::Hold => InterpolationBehavior::Hold,
							};

							let Some(&keyframe) = animation_curve.keyframes().get(index) else { continue };
							animation_curve.insert_keyframe(Keyframe { interp_behavior, ..keyframe });
						}
						animation_curve.update_automatic_handles();
					});
				}

				Self::commit_in_transaction(staged, responses);
			}
			TimelineMessage::SetSelectedHandleMode { mode } => {
				let mut staged = HashMap::new();
				for (curve, indices) in self.keyframes_of_selection() {
					Self::stage_curve_edit(view, network_interface, &mut staged, &curve, |animation_curve| {
						for index in indices {
							set_handle_mode(animation_curve, index, mode.into());
						}
						animation_curve.update_automatic_handles();
					});
				}

				Self::commit_in_transaction(staged, responses);
			}
			TimelineMessage::ToggleKeyframeHandles { keyframes } => {
				let mut indices_by_curve: HashMap<AnimatedCurve, Vec<usize>> = HashMap::new();
				for (curve_index, keyframe_index) in keyframes {
					let Some(curve) = self.curves.get(curve_index as usize).filter(|curve| !view.locked_curves.contains(curve)) else {
						continue;
					};
					indices_by_curve.entry(curve.clone()).or_default().push(keyframe_index as usize);
				}

				// They're all retracted together unless any of them is missing a handle, which those are given first
				let retract = !indices_by_curve
					.iter()
					.any(|(curve, indices)| Self::with_curve(network_interface, curve, |animation_curve| indices.iter().any(|&index| handle_missing(animation_curve, index))).unwrap_or_default());

				let mut staged = HashMap::new();
				for (curve, indices) in indices_by_curve {
					Self::stage_curve_edit(view, network_interface, &mut staged, &curve, |animation_curve| toggle_handles(animation_curve, &indices, retract));
				}
				Self::commit_in_transaction(staged, responses);
			}
			TimelineMessage::InsertKeyframes { curves, time } => {
				let mut staged = HashMap::new();
				let mut inserted = Vec::new();
				for curve_index in curves {
					let Some(curve) = self.curves.get(curve_index as usize).filter(|curve| !view.locked_curves.contains(curve)).cloned() else {
						continue;
					};
					Self::stage_curve_edit(view, network_interface, &mut staged, &curve, |animation_curve| {
						if let Some(index) = split_segment(animation_curve, time) {
							inserted.push(KeyframeReference { curve: curve.clone(), index });
						}
					});
				}
				if inserted.is_empty() {
					return;
				}

				self.selected_keyframes = inserted.into_iter().collect();
				self.selected_handles.clear();
				self.selection_times.clear();
				Self::commit_in_transaction(staged, responses);
			}
			TimelineMessage::EaseSelected { ease } => {
				let mut staged = HashMap::new();
				for (curve, mut indices) in self.keyframes_of_selection() {
					indices.sort_unstable();

					Self::stage_curve_edit(view, network_interface, &mut staged, &curve, |animation_curve| {
						for index in indices {
							ease_keyframe(animation_curve, index, ease);
						}
						animation_curve.update_automatic_handles();
					});
				}

				Self::commit_in_transaction(staged, responses);
			}
			TimelineMessage::CopySelectedKeyframes => {
				let mut copied = Vec::new();
				for (curve, indices) in Self::group_by_curve(&self.selected_keyframes) {
					let Some(value) = Self::parameter_value(network_interface, &curve.parameter) else { continue };
					let Some(animation_curve) = animation_curves(value).and_then(|curves| curves.get(curve.component).copied()) else {
						continue;
					};

					// A held keyframe is copied with the value it holds, which its curve might no longer hold by the time it's pasted
					let held_values = match value {
						TaggedValue::AnimationHold(hold) => Some(&hold.values),
						_ => None,
					};
					let keyframes: Vec<_> = indices
						.iter()
						.filter_map(|&index| {
							let keyframe = *animation_curve.keyframes().get(index)?;
							let held_value = held_values.and_then(|values| values.get(keyframe.knot.y.round().max(0.) as usize)).cloned();
							Some((keyframe, held_value))
						})
						.collect();
					if !keyframes.is_empty() {
						copied.push((curve, keyframes));
					}
				}
				if copied.is_empty() {
					return;
				}

				// The earliest copied keyframe pastes at the playhead, and the rest keep their timing after it
				let earliest = copied
					.iter()
					.flat_map(|(_, keyframes)| keyframes.iter().map(|(keyframe, _)| keyframe.knot.x))
					.fold(f64::INFINITY, f64::min);
				for (keyframe, _) in copied.iter_mut().flat_map(|(_, keyframes)| keyframes.iter_mut()) {
					keyframe.translate(DVec2::new(-earliest, 0.));
				}
				self.clipboard = copied;
			}
			TimelineMessage::CutSelectedKeyframes => {
				responses.add(TimelineMessage::CopySelectedKeyframes);
				responses.add(TimelineMessage::DeleteSelected);
			}
			TimelineMessage::PasteKeyframes => {
				let mut staged = HashMap::new();
				let mut pasted = Vec::new();
				for (curve, copied) in &self.clipboard {
					if view.locked_curves.contains(curve) {
						continue;
					}

					let mut keyframes: Vec<Keyframe> = copied.iter().map(|(keyframe, _)| *keyframe).collect();
					for keyframe in &mut keyframes {
						keyframe.translate(DVec2::new(time, 0.));
					}

					let mut inserted = false;
					Self::stage_value_edit(view, network_interface, &mut staged, curve, |value| {
						// A held keyframe holds the value it was copied with, which joins those its curve holds if they lack it
						if let TaggedValue::AnimationHold(hold) = value {
							for (keyframe, (_, held_value)) in keyframes.iter_mut().zip(copied) {
								if let Some(held_value) = held_value {
									keyframe.knot.y = held_value_index(hold, held_value) as f64;
								}
							}
						}

						let Some(animation_curve) = animation_curves_mut(value).and_then(|curves| curves.into_iter().nth(curve.component)) else {
							return;
						};
						for &keyframe in &keyframes {
							inserted |= animation_curve.insert_keyframe(keyframe).is_some();
						}
						animation_curve.update_automatic_handles();
					});
					if inserted {
						pasted.extend(keyframes.iter().map(|keyframe| (curve.clone(), keyframe.knot.x)));
					}
				}
				if pasted.is_empty() {
					return;
				}

				// The pasted keyframes become the selection, found by time in the curves as they will be once applied
				self.selected_keyframes = pasted
					.into_iter()
					.filter_map(|(curve, time)| {
						let value = staged.get(&curve.parameter).or_else(|| Self::parameter_value(network_interface, &curve.parameter))?;
						let index = animation_curves(value)?.get(curve.component)?.keyframe_index_at(time)?;
						Some(KeyframeReference { curve, index })
					})
					.collect();
				self.selected_handles.clear();
				self.selection_times.clear();

				// A paste changing nothing adds no history step, whose refresh would show the new selection
				if staged.is_empty() {
					self.refresh(network_interface, animation, timeline_open, view, responses);
				}
				Self::commit_in_transaction(staged, responses);
			}

			TimelineMessage::StartKeyframeDrag { duplicate } => {
				if self.selected_keyframes.is_empty() && self.selected_handles.is_empty() {
					return;
				}
				self.drag_duplicates = duplicate;

				let keyframe_curves = self.selected_keyframes.iter().map(|keyframe| &keyframe.curve);
				let handle_curves = self.selected_handles.iter().map(|handle| &handle.keyframe.curve);
				let parameters: HashSet<_> = keyframe_curves.chain(handle_curves).map(|curve| curve.parameter.clone()).collect();
				let values = parameters
					.into_iter()
					.filter_map(|parameter| Some((parameter.clone(), Self::parameter_value(network_interface, &parameter)?.clone())))
					.collect();

				self.drag_start = Some(values);
				self.drag_start_selection = self.selected_keyframes.clone();
				self.drag_start_handle_selection = self.selected_handles.clone();
				responses.add(DocumentMessage::StartTransaction);
			}
			TimelineMessage::DragKeyframes { time_offset, value_offsets } => {
				let Some(drag_start) = &self.drag_start else { return };
				if !time_offset.is_finite() || value_offsets.iter().any(|(_, offset)| !offset.is_finite()) {
					return;
				}
				let value_offset = |curve: &AnimatedCurve| {
					let index = self.curves.iter().position(|existing| existing == curve)? as u32;
					value_offsets.iter().find(|(offset_curve, _)| *offset_curve == index).map(|(_, offset)| *offset)
				};

				// The selected keyframes move together, stopping once the earliest of them reaches the start of time (or where it was, if already before it)
				let earliest = self.drag_start_times().into_values().flatten().min_by(f64::total_cmp);
				let time_offset = earliest.map_or(time_offset, |earliest| time_offset.max((-earliest).min(0.)));
				let frame_rate = animation.frame_rate();

				// Insertions shift the indices of keyframes inserted before them, so the moved keyframes and handles are found again by time
				let mut staged = Vec::new();
				let mut moved_times: HashMap<AnimatedCurve, Vec<f64>> = HashMap::new();
				let mut moved_handles = HashMap::new();
				for (parameter, start_value) in drag_start {
					let mut value = start_value.clone();
					// A held value's keyframes only move in time, since their values are indices into its list of values
					let held = matches!(value, TaggedValue::AnimationHold(_));
					let Some(curves) = animation_curves_mut(&mut value) else { continue };

					for (component, animation_curve) in curves.into_iter().enumerate() {
						let curve = AnimatedCurve {
							parameter: parameter.clone(),
							component,
						};
						let selected: Vec<_> = (0..animation_curve.keyframes().len())
							.filter(|&index| self.drag_start_selection.contains(&KeyframeReference { curve: curve.clone(), index }))
							.collect();
						let handles = self.drag_start_handles(&curve, animation_curve);
						if selected.is_empty() && handles.is_empty() {
							continue;
						}

						// Lift out the selected keyframes (or copies of them), then put them back moved, where they replace any keyframes they land on
						let duplicate = self.drag_duplicates;
						let mut moved: Vec<Keyframe> = selected
							.iter()
							.rev()
							.filter_map(|&index| {
								if duplicate {
									animation_curve.keyframes().get(index).copied()
								} else {
									animation_curve.remove_keyframe(index)
								}
							})
							.collect();
						let offset = DVec2::new(time_offset, if held { 0. } else { value_offset(&curve).unwrap_or_default() });
						for keyframe in &mut moved {
							keyframe.translate(offset);

							// While snapping, a keyframe moved onto a frame lands exactly at its time, which the addition can miss by a rounding error
							let frame_time = (keyframe.knot.x * frame_rate).round() / frame_rate;
							let rounding_error = 1e-9_f64.max((keyframe.knot.x.abs() + time_offset.abs()) * 4. * f64::EPSILON);
							if view.snapping && time_offset != 0. && (frame_time - keyframe.knot.x).abs() < rounding_error {
								keyframe.translate(DVec2::new(frame_time - keyframe.knot.x, 0.));
							}
						}
						if !placeable_together(animation_curve, &moved) {
							return;
						}
						let curve_moved_times = moved_times.entry(curve.clone()).or_default();
						for keyframe in moved {
							curve_moved_times.push(keyframe.knot.x);
							// Moved only in value, they go back exactly where they were
							if time_offset == 0. {
								animation_curve.insert_keyframe_at_exact_time(keyframe);
							} else {
								animation_curve.insert_keyframe(keyframe);
							}
						}

						let handles = transform_unmoved_handles(animation_curve, handles, curve_moved_times, DAffine2::from_translation(offset));
						moved_handles.insert(curve, handles);
						animation_curve.update_automatic_handles();
					}

					normalize_held(&mut value);
					staged.push((parameter.clone(), value));
				}

				Self::apply_values(network_interface, staged);
				self.selected_keyframes = Self::keyframes_at_times(network_interface, moved_times);
				self.selected_handles = Self::handles_at_times(network_interface, moved_handles);
				self.selection_times.clear();
				Self::document_changed(responses);
			}
			TimelineMessage::TransformKeyframes { transforms, snap } => {
				let Some(drag_start) = &self.drag_start else { return };
				if transforms.iter().flat_map(|(_, matrix)| matrix).any(|number| !number.is_finite()) {
					return;
				}
				let transform_of = |curve: &AnimatedCurve| {
					let index = self.curves.iter().position(|existing| existing == curve)? as u32;
					transforms
						.iter()
						.find(|(transform_curve, _)| *transform_curve == index)
						.map(|(_, matrix)| DAffine2::from_cols_array(matrix))
				};
				let frame_rate = snap.then(|| animation.frame_rate());

				// The selected keyframes move together, stopping once any of them reaches the start of time (or where it was, if already before it)
				let time_shift = self
					.drag_start_times()
					.into_iter()
					.filter_map(|(curve, times)| {
						let translation = transform_of(&curve)?.translation.x;
						times.into_iter().map(|time| time.min(0.) - (time + translation)).max_by(f64::total_cmp)
					})
					.fold(0., f64::max);

				let mut staged = Vec::new();
				let mut moved_times: HashMap<AnimatedCurve, Vec<f64>> = HashMap::new();
				let mut moved_handles = HashMap::new();
				for (parameter, start_value) in drag_start {
					let mut value = start_value.clone();
					// A held value's keyframes only move in time, since their values are indices into its list of values
					let held = matches!(value, TaggedValue::AnimationHold(_));
					let Some(curves) = animation_curves_mut(&mut value) else { continue };

					for (component, animation_curve) in curves.into_iter().enumerate() {
						let curve = AnimatedCurve {
							parameter: parameter.clone(),
							component,
						};
						let Some(mut transform) = transform_of(&curve) else { continue };
						transform.translation.x += time_shift;
						let selected: Vec<_> = (0..animation_curve.keyframes().len())
							.filter(|&index| self.drag_start_selection.contains(&KeyframeReference { curve: curve.clone(), index }))
							.collect();
						let handles = self.drag_start_handles(&curve, animation_curve);

						// Lift out the selected keyframes, then put them back transformed, where they replace any keyframes they land on
						let lifted: Vec<Keyframe> = selected.iter().rev().filter_map(|&index| animation_curve.remove_keyframe(index)).collect();
						let transformed = |frame_rate| lifted.iter().map(|&keyframe| transform_keyframe(keyframe, transform, held, frame_rate)).collect::<Vec<_>>();

						// Snapping gives way where it would land two of them on the same frame, where one would replace the other
						let mut moved = transformed(frame_rate);
						if !placeable_together(animation_curve, &moved) {
							moved = transformed(None);
						}
						if !placeable_together(animation_curve, &moved) {
							return;
						}

						let curve_moved_times = moved_times.entry(curve.clone()).or_default();
						for (keyframe, lifted) in moved.into_iter().zip(&lifted) {
							curve_moved_times.push(keyframe.knot.x);
							// Those left at their times go back exactly where they were
							if keyframe.knot.x == lifted.knot.x {
								animation_curve.insert_keyframe_at_exact_time(keyframe);
							} else {
								animation_curve.insert_keyframe(keyframe);
							}
						}

						let handles = transform_unmoved_handles(animation_curve, handles, curve_moved_times, transform);
						moved_handles.insert(curve, handles);
						animation_curve.update_automatic_handles();
					}

					normalize_held(&mut value);
					staged.push((parameter.clone(), value));
				}

				Self::apply_values(network_interface, staged);
				self.selected_keyframes = Self::keyframes_at_times(network_interface, moved_times);
				self.selected_handles = Self::handles_at_times(network_interface, moved_handles);
				self.selection_times.clear();
				Self::document_changed(responses);
			}
			TimelineMessage::StartSegmentMold { curve_index, keyframe_index } => {
				let Some(curve) = self.curves.get(curve_index as usize).cloned() else { return };
				if view.locked_curves.contains(&curve) {
					return;
				}
				let Some(start_value) = Self::parameter_value(network_interface, &curve.parameter).cloned() else {
					return;
				};

				self.drag_start = Some([(curve.parameter.clone(), start_value)].into_iter().collect());
				self.drag_start_selection = self.selected_keyframes.clone();
				self.drag_start_handle_selection = self.selected_handles.clone();
				self.molding = Some((curve, keyframe_index as usize));
				responses.add(DocumentMessage::StartTransaction);
			}
			TimelineMessage::MoldSegment { offset, break_aligned } => {
				let (Some(drag_start), Some((curve, keyframe_index))) = (&self.drag_start, &self.molding) else {
					return;
				};
				if !offset.0.is_finite() || !offset.1.is_finite() {
					return;
				}
				let Some(mut value) = drag_start.get(&curve.parameter).cloned() else { return };
				let Some(mut curves) = animation_curves_mut(&mut value) else { return };
				let Some(animation_curve) = curves.get_mut(curve.component) else { return };

				mold_segment(animation_curve, *keyframe_index, DVec2::from(offset), !break_aligned);
				Self::set_parameter_value(network_interface, &curve.parameter, value);
				Self::document_changed(responses);
			}
			TimelineMessage::StartKeyframeHandleDrag { curve_index } => {
				let Some(curve) = self.curves.get(curve_index as usize).cloned() else { return };
				if view.locked_curves.contains(&curve) {
					return;
				}
				let Some(start_value) = Self::parameter_value(network_interface, &curve.parameter).cloned() else {
					return;
				};

				self.drag_start = Some([(curve.parameter.clone(), start_value)].into_iter().collect());
				self.drag_start_selection = self.selected_keyframes.clone();
				self.drag_start_handle_selection = self.selected_handles.clone();
				responses.add(DocumentMessage::StartTransaction);
			}
			TimelineMessage::ShapeKeyframe {
				curve_index,
				keyframe_index,
				knot,
				left_handle,
				right_handle,
				handle_mode,
			} => {
				if self.drag_start.is_none() {
					return;
				}
				let Some(curve) = self.curves.get(curve_index as usize).cloned() else { return };
				if view.locked_curves.contains(&curve) {
					return;
				}
				let mut coordinates = [Some(knot), left_handle, right_handle].into_iter().flatten().flat_map(|(x, y)| [x, y]);
				if !coordinates.all(f64::is_finite) {
					return;
				}

				// The keyframe isn't moved before the start of time, unless it began the drag there
				let start_time = self.drag_start.as_ref().and_then(|start| start.get(&curve.parameter)).and_then(animation_curves).and_then(|curves| {
					curves
						.get(curve.component)
						.and_then(|start_curve| start_curve.keyframes().get(keyframe_index as usize))
						.map(|keyframe| keyframe.knot.x)
				});

				let mut staged = HashMap::new();
				Self::stage_curve_edit(view, network_interface, &mut staged, &curve, |animation_curve| {
					let index = keyframe_index as usize;

					// A handle given beside a linear segment, as Ctrl pulls one out, bends the segment for the handle to shape
					if left_handle.is_some() {
						bend_linear_side(animation_curve, index, KeyframeHandleSide::Left);
					}
					if right_handle.is_some() {
						bend_linear_side(animation_curve, index, KeyframeHandleSide::Right);
					}

					let Some(&keyframe) = animation_curve.keyframes().get(index) else { return };
					let mut keyframe = keyframe;

					// Staying between its neighbors in time keeps the keyframe's place in order, which references to it by index rely on
					let after_previous = index
						.checked_sub(1)
						.and_then(|previous| animation_curve.keyframes().get(previous))
						.is_none_or(|previous| knot.0 - previous.knot.x >= SAME_TIME_TOLERANCE);
					let before_next = animation_curve.keyframes().get(index + 1).is_none_or(|next| next.knot.x - knot.0 >= SAME_TIME_TOLERANCE);
					let earliest = start_time.unwrap_or(keyframe.knot.x).min(0.);
					let knot = if after_previous && before_next && knot.0 >= earliest {
						DVec2::from(knot)
					} else {
						DVec2::new(keyframe.knot.x, knot.1)
					};

					animation_curve.remove_keyframe(index);
					keyframe.knot = knot;
					keyframe.handle_mode = handle_mode.into();
					if let Some(left_handle) = left_handle {
						keyframe.left_handle = Some(keep_handle_side(DVec2::from(left_handle), knot, KeyframeHandleSide::Left));
					}
					if let (InterpolationBehavior::Bezier { right_handle: existing }, Some(right_handle)) = (&mut keyframe.interp_behavior, right_handle) {
						*existing = keep_handle_side(DVec2::from(right_handle), knot, KeyframeHandleSide::Right);
					}
					animation_curve.insert_keyframe_at_exact_time(keyframe);

					// Its neighbors' automatic handles reach toward it wherever it moves
					animation_curve.update_automatic_handles();
				});
				Self::apply_values(network_interface, staged);
				self.selection_times.clear();
				Self::document_changed(responses);
			}
			TimelineMessage::EndKeyframeDrag => {
				self.molding = None;
				if self.drag_start.take().is_some() {
					responses.add(DocumentMessage::EndTransaction);
				}
			}
			TimelineMessage::AbortKeyframeDrag => {
				self.molding = None;
				if self.drag_start.take().is_some() {
					self.selected_keyframes = std::mem::take(&mut self.drag_start_selection);
					self.selected_handles = std::mem::take(&mut self.drag_start_handle_selection);
					self.selection_times.clear();
					responses.add(DocumentMessage::AbortTransaction);
				}
			}
		}
	}

	fn actions(&self) -> ActionList {
		actions!(TimelineMessageDiscriminant;)
	}
}

impl TimelineMessageHandler {
	/// Whether a drag of keyframes, handles, or a segment is underway, with its transaction open.
	pub fn drag_in_progress(&self) -> bool {
		self.drag_start.is_some()
	}

	/// Re-render the artwork and every view of the changed parameters.
	fn document_changed(responses: &mut VecDeque<Message>) {
		responses.add(NodeGraphMessage::RunDocumentGraph);
		responses.add(InspectorMessage::Refresh);
		responses.add(TimelineMessage::Refresh);
	}

	fn parameter_value<'a>(network_interface: &'a NodeNetworkInterface, parameter: &AnimatedParameter) -> Option<&'a TaggedValue> {
		let input_connector = InputConnector::node_at_index(parameter.node_id, parameter.input_index);
		match network_interface.input_from_connector(&input_connector, &parameter.network_path)? {
			NodeInput::Value { tagged_value, .. } => Some(tagged_value),
			_ => None,
		}
	}

	fn set_parameter_value(network_interface: &mut NodeNetworkInterface, parameter: &AnimatedParameter, value: TaggedValue) {
		let input_connector = InputConnector::node_at_index(parameter.node_id, parameter.input_index);
		network_interface.set_input(&input_connector, NodeInput::value(value, false), &parameter.network_path);
	}

	fn with_curve<T>(network_interface: &NodeNetworkInterface, curve: &AnimatedCurve, read: impl FnOnce(&AnimationCurve) -> T) -> Option<T> {
		let value = Self::parameter_value(network_interface, &curve.parameter)?;
		animation_curves(value)?.get(curve.component).map(|animation_curve| read(animation_curve))
	}

	/// Stages a change to one curve of an animated parameter, unless the curve is locked, building on the parameter's other staged changes.
	fn stage_curve_edit(
		view: &TimelineViewState,
		network_interface: &NodeNetworkInterface,
		staged: &mut HashMap<AnimatedParameter, TaggedValue>,
		curve: &AnimatedCurve,
		modify: impl FnOnce(&mut AnimationCurve),
	) {
		Self::stage_value_edit(view, network_interface, staged, curve, |value| {
			if let Some(animation_curve) = animation_curves_mut(value).and_then(|curves| curves.into_iter().nth(curve.component)) {
				modify(animation_curve);
			}
		});
	}

	/// Stages a change to the value of the parameter animated by a curve, unless the curve is locked, building on the parameter's other staged changes.
	/// A change leaving the value as it was isn't staged, so it adds no history step.
	fn stage_value_edit(
		view: &TimelineViewState,
		network_interface: &NodeNetworkInterface,
		staged: &mut HashMap<AnimatedParameter, TaggedValue>,
		curve: &AnimatedCurve,
		modify: impl FnOnce(&mut TaggedValue),
	) {
		if view.locked_curves.contains(curve) {
			return;
		}

		let Some(original) = staged.get(&curve.parameter).or_else(|| Self::parameter_value(network_interface, &curve.parameter)) else {
			return;
		};
		let mut value = original.clone();
		modify(&mut value);
		normalize_held(&mut value);

		if value != *original {
			staged.insert(curve.parameter.clone(), value);
		}
	}

	fn apply_values(network_interface: &mut NodeNetworkInterface, values: impl IntoIterator<Item = (AnimatedParameter, TaggedValue)>) {
		for (parameter, value) in values {
			Self::set_parameter_value(network_interface, &parameter, value);
		}
	}

	/// Applies staged changes once a history transaction has begun, since that records the document as it is when it begins.
	fn commit_in_transaction(staged: HashMap<AnimatedParameter, TaggedValue>, responses: &mut VecDeque<Message>) {
		if staged.is_empty() {
			return;
		}

		responses.add(DocumentMessage::AddTransaction);
		responses.add(TimelineMessage::SetParameterValues { values: staged.into_iter().collect() });
	}

	fn group_by_curve(keyframes: &HashSet<KeyframeReference>) -> HashMap<AnimatedCurve, Vec<usize>> {
		let mut groups: HashMap<AnimatedCurve, Vec<usize>> = HashMap::new();
		for keyframe in keyframes {
			groups.entry(keyframe.curve.clone()).or_default().push(keyframe.index);
		}
		groups
	}

	/// The selected segments, those between two selected keyframes, as the indices of the keyframes they begin at, grouped by curve.
	fn selected_segments(&self) -> HashMap<AnimatedCurve, Vec<usize>> {
		let mut groups = Self::group_by_curve(&self.selected_keyframes);
		for indices in groups.values_mut() {
			let selected: HashSet<usize> = indices.iter().copied().collect();
			indices.retain(|index| selected.contains(&(index + 1)));
		}
		groups.retain(|_, segment_starts| !segment_starts.is_empty());
		groups
	}

	/// Finds keyframes again after their curves were reordered, by the times they ended up at along each curve.
	fn keyframes_at_times(network_interface: &NodeNetworkInterface, times: HashMap<AnimatedCurve, Vec<f64>>) -> HashSet<KeyframeReference> {
		times
			.into_iter()
			.flat_map(|(curve, times)| {
				let indices = Self::with_curve(network_interface, &curve, |animation_curve| {
					times.iter().filter_map(|&time| animation_curve.keyframe_index_at(time)).collect::<Vec<_>>()
				});
				indices.unwrap_or_default().into_iter().map(move |index| KeyframeReference { curve: curve.clone(), index })
			})
			.collect()
	}

	/// The selected keyframes, together with the keyframes of the selected handles, by their curves.
	fn keyframes_of_selection(&self) -> HashMap<AnimatedCurve, Vec<usize>> {
		let mut keyframes = Self::group_by_curve(&self.selected_keyframes);
		for handle in &self.selected_handles {
			let indices = keyframes.entry(handle.keyframe.curve.clone()).or_default();
			if !indices.contains(&handle.keyframe.index) {
				indices.push(handle.keyframe.index);
			}
		}
		keyframes
	}

	fn handles_at_times(network_interface: &NodeNetworkInterface, handles: HashMap<AnimatedCurve, Vec<(f64, Vec<KeyframeHandleSide>)>>) -> HashSet<HandleReference> {
		let mut found = HashSet::new();
		for (curve, handles) in handles {
			let indices = Self::with_curve(network_interface, &curve, |animation_curve| {
				handles.iter().filter_map(|(time, sides)| Some((animation_curve.keyframe_index_at(*time)?, sides))).collect::<Vec<_>>()
			});

			for (index, sides) in indices.unwrap_or_default() {
				let keyframe = KeyframeReference { curve: curve.clone(), index };
				found.extend(sides.iter().map(|&side| HandleReference { keyframe: keyframe.clone(), side }));
			}
		}
		found
	}

	/// The handles on a curve that were selected as the ongoing drag began, by the times of their keyframes, which find them again once moving the selected keyframes shifts indices.
	fn drag_start_handles(&self, curve: &AnimatedCurve, animation_curve: &AnimationCurve) -> Vec<(f64, Vec<KeyframeHandleSide>)> {
		let mut handles: Vec<(f64, Vec<KeyframeHandleSide>)> = Vec::new();
		for handle in self.drag_start_handle_selection.iter().filter(|handle| handle.keyframe.curve == *curve) {
			let Some(keyframe) = animation_curve.keyframes().get(handle.keyframe.index) else { continue };

			match handles.iter_mut().find(|(time, _)| *time == keyframe.knot.x) {
				Some((_, sides)) => sides.push(handle.side),
				None => handles.push((keyframe.knot.x, vec![handle.side])),
			}
		}
		handles
	}

	/// The times of the keyframes selected as the ongoing drag began, as they were then, by their curves.
	fn drag_start_times(&self) -> HashMap<AnimatedCurve, Vec<f64>> {
		let mut times: HashMap<AnimatedCurve, Vec<f64>> = HashMap::new();
		let Some(drag_start) = &self.drag_start else { return times };

		for keyframe in &self.drag_start_selection {
			let Some(value) = drag_start.get(&keyframe.curve.parameter) else { continue };
			let Some(time) = animation_curves(value).and_then(|curves| Some(curves.get(keyframe.curve.component)?.keyframes().get(keyframe.index)?.knot.x)) else {
				continue;
			};
			times.entry(keyframe.curve.clone()).or_default().push(time);
		}
		times
	}

	/// Finds the selected keyframes and handles again by their recorded times, if an edit since (as from the Inspector) shifted their indices, deselecting any no longer there.
	fn reselect_by_time(&mut self, network_interface: &NodeNetworkInterface) {
		if self.selection_times.is_empty() {
			return;
		}

		let selection_times = &self.selection_times;
		let found_again = |keyframe: KeyframeReference| {
			let Some(&time) = selection_times.get(&keyframe) else { return Some(keyframe) };
			let index = Self::with_curve(network_interface, &keyframe.curve, |animation_curve| {
				let unmoved = animation_curve.keyframes().get(keyframe.index).is_some_and(|existing| existing.knot.x == time);
				if unmoved { Some(keyframe.index) } else { animation_curve.keyframe_index_at(time) }
			})
			.flatten()?;
			Some(KeyframeReference { index, ..keyframe })
		};

		self.selected_keyframes = std::mem::take(&mut self.selected_keyframes).into_iter().filter_map(found_again).collect();
		self.selected_handles = std::mem::take(&mut self.selected_handles)
			.into_iter()
			.filter_map(|handle| {
				Some(HandleReference {
					keyframe: found_again(handle.keyframe)?,
					side: handle.side,
				})
			})
			.collect();

		self.record_selection_times(network_interface);
	}

	/// Records the times of the selected keyframes and of the selected handles' keyframes, for finding them again should their indices shift.
	fn record_selection_times(&mut self, network_interface: &NodeNetworkInterface) {
		let keyframes = self.selected_keyframes.iter().chain(self.selected_handles.iter().map(|handle| &handle.keyframe));
		self.selection_times = keyframes
			.filter_map(|keyframe| {
				let time = Self::with_curve(network_interface, &keyframe.curve, |animation_curve| {
					animation_curve.keyframes().get(keyframe.index).map(|found| found.knot.x)
				})
				.flatten()?;
				Some((keyframe.clone(), time))
			})
			.collect();
	}

	/// Every animated parameter in the document, in no particular order.
	/// Those of a subgraph definition used by several nodes are found once, through the same one of those nodes each time.
	fn find_animated_parameters(network_interface: &NodeNetworkInterface) -> Vec<AnimatedParameter> {
		let document_network = network_interface.document_network();
		let mut parameters = Vec::new();

		// Subgraphs are entered whether held in place or named from the document's definitions, each definition once. O(nodes of distinct networks).
		let mut entered_definitions: HashSet<NetworkId> = HashSet::new();
		let mut networks: Vec<(Vec<NodeId>, &NodeNetwork)> = vec![(Vec::new(), document_network)];
		while let Some((network_path, network)) = networks.pop() {
			let mut nodes: Vec<_> = network.nodes.iter().collect();
			nodes.sort_unstable_by_key(|(node_id, _)| **node_id);

			for (&node_id, node) in nodes {
				for (input_index, input) in node.inputs.iter().enumerate() {
					if let NodeInput::Value { tagged_value, .. } = input
						&& is_animated(tagged_value)
					{
						parameters.push(AnimatedParameter {
							network_path: network_path.clone(),
							node_id,
							input_index,
						});
					}
				}

				let Some(nested) = document_network.implementation_network(&node.implementation) else { continue };
				if let DocumentNodeImplementation::Definition(id) = node.implementation
					&& !entered_definitions.insert(id)
				{
					continue;
				}
				let nested_path = [network_path.as_slice(), &[node_id]].concat();
				networks.push((nested_path, nested));
			}
		}

		parameters
	}

	/// Every animated parameter in the document, in the order of the layers and chains they belong to.
	fn animated_parameters(network_interface: &NodeNetworkInterface) -> Vec<AnimatedParameter> {
		let mut parameters = Self::find_animated_parameters(network_interface);

		// Order by the layer each belongs to, then by how far along its chain, then by node and parameter
		let layer_order: HashMap<NodeId, usize> = network_interface.document_metadata().all_layers().enumerate().map(|(index, layer)| (layer.to_node(), index)).collect();
		let mut sort_keys: HashMap<NodeId, (usize, usize)> = HashMap::new();
		for parameter in &parameters {
			let root_node = parameter.network_path.first().copied().unwrap_or(parameter.node_id);
			sort_keys.entry(root_node).or_insert_with(|| {
				let Some(layer) = network_interface.downstream_layer_for_chain_node(&root_node, &[]) else {
					return (usize::MAX, usize::MAX);
				};
				let chain_position = network_interface
					.upstream_flow_back_from_nodes(vec![layer], &[], FlowType::HorizontalFlow)
					.position(|node_id| node_id == root_node)
					.unwrap_or(usize::MAX);
				(layer_order.get(&layer).copied().unwrap_or(usize::MAX), chain_position)
			});
		}
		parameters.sort_by_key(|parameter| {
			let root_node = parameter.network_path.first().copied().unwrap_or(parameter.node_id);
			(sort_keys.get(&root_node).copied(), parameter.network_path.clone(), parameter.node_id.0, parameter.input_index)
		});

		parameters
	}

	/// Whether the parameter is the Clip input of a Clipping Mask node.
	fn is_clip_parameter(network_interface: &NodeNetworkInterface, parameter: &AnimatedParameter) -> bool {
		use graphene_std::NodeParameter;
		use graphene_std::blending_nodes::clipping_mask;

		let clipping_mask = DefinitionIdentifier::ProtoNode(clipping_mask::IDENTIFIER);
		parameter.input_index == clipping_mask::ClipInput::INDEX && network_interface.reference(&parameter.node_id, &parameter.network_path) == Some(clipping_mask)
	}

	/// The layer whose chain the parameter's node feeds, or which contains it.
	fn layer(network_interface: &NodeNetworkInterface, parameter: &AnimatedParameter) -> Option<NodeId> {
		let root_node = parameter.network_path.first().copied().unwrap_or(parameter.node_id);
		network_interface.downstream_layer_for_chain_node(&root_node, &[])
	}

	/// Whether the parameter's node is selected, or a node it's nested within is, or any layer its node feeds into is.
	fn follows_selection(network_interface: &NodeNetworkInterface, parameter: &AnimatedParameter) -> bool {
		let path = &parameter.network_path;
		let node_selected = (0..=path.len()).any(|depth| {
			let node = path.get(depth).copied().unwrap_or(parameter.node_id);
			network_interface
				.selected_nodes_in_nested_network(&path[..depth])
				.is_some_and(|selected| selected.selected_nodes_ref().contains(&node))
		});

		let root_node = path.first().copied().unwrap_or(parameter.node_id);
		node_selected || Self::feeds_selected_layer(network_interface, root_node)
	}

	/// Whether a document network node is a selected layer, or feeds one through the wires from any of its outputs, up to the first layer along each.
	// O(nodes + wires) downstream of the node, each visited once
	fn feeds_selected_layer(network_interface: &NodeNetworkInterface, node_id: NodeId) -> bool {
		let selected_nodes = network_interface.selected_nodes();
		let metadata = network_interface.document_metadata();

		let mut visited = HashSet::from([node_id]);
		let mut stack = vec![node_id];
		while let Some(node) = stack.pop() {
			if network_interface.is_layer(&node, &[]) {
				if selected_nodes.selected_layers_contains(LayerNodeIdentifier::new(node, network_interface), metadata) {
					return true;
				}
				continue;
			}

			let output_count = network_interface.number_of_outputs(&node, &[]);
			network_interface.with_outward_wires(&[], |outward_wires| {
				let downstream = (0..output_count)
					.filter_map(|output_index| outward_wires.get(&OutputConnector::node(node, output_index)))
					.flatten()
					.filter_map(InputConnector::node_id);
				stack.extend(downstream.filter(|downstream_node| visited.insert(*downstream_node)));
			});
		}

		false
	}

	fn layer_name(network_interface: &NodeNetworkInterface, parameter: &AnimatedParameter) -> Option<String> {
		let root_node = parameter.network_path.first().copied().unwrap_or(parameter.node_id);
		let layer = Self::layer(network_interface, parameter)?;
		(layer != root_node || !parameter.network_path.is_empty()).then(|| network_interface.display_name(&layer, &[]))
	}

	fn node_name(network_interface: &NodeNetworkInterface, parameter: &AnimatedParameter) -> String {
		let display_name = network_interface.display_name(&parameter.node_id, &parameter.network_path);
		let implementation_name = network_interface.implementation_name(&parameter.node_id, &parameter.network_path);
		if display_name.is_empty() { implementation_name } else { display_name }
	}

	fn playback(&self, animation: &AnimationMessageHandler, view: &TimelineViewState) -> TimelinePlayback {
		TimelinePlayback {
			time: animation.animation_time(),
			playing: animation.is_playing(),
			frame_rate: animation.frame_rate(),
			start_time: animation.start_time(),
			end_time: animation.end_time(),
			frame_based: animation.animation_time_mode() == AnimationTimeMode::FrameBased,
			snapping: view.snapping,
			curve_editor: self.curve_editor,
			normalize_curves: view.normalize_curves,
			rate_of_change: view.rate_of_change,
		}
	}

	fn refresh(&mut self, network_interface: &NodeNetworkInterface, animation: &AnimationMessageHandler, timeline_open: bool, view: &mut TimelineViewState, responses: &mut VecDeque<Message>) {
		if !timeline_open {
			self.last_sent_tracks = None;
			self.last_sent_playback = None;
			return;
		}

		let time = animation.animation_time();
		let search = self.search.to_lowercase();

		// Every animated curve gets its color, including those the search hides, so hiding them doesn't lose their colors
		let parameters = Self::animated_parameters(network_interface);
		let all_curves: Vec<AnimatedCurve> = parameters
			.iter()
			.flat_map(|parameter| {
				let component_count = Self::parameter_value(network_interface, parameter).and_then(animation_curves).map_or(0, |curves| curves.len());
				(0..component_count).map(|component| AnimatedCurve {
					parameter: parameter.clone(),
					component,
				})
			})
			.collect();
		view.assign_curve_colors(&all_curves);
		let automatic_colors: HashMap<&AnimatedCurve, SRGBA8> = view.curve_colors.iter().map(|(curve, color)| (curve, *color)).collect();

		let mut tracks = Vec::new();
		let mut rows = Vec::new();
		self.curves.clear();

		let mut previous_node = None;
		// The track of the row naming the node of the parameters that follow, if its rows are collapsed into it
		let mut collapsed_header = None;
		for parameter in parameters {
			let Some(value) = Self::parameter_value(network_interface, &parameter) else { continue };
			let Some(animation_curves) = animation_curves(value) else { continue };

			let node_name = Self::node_name(network_interface, &parameter);
			let (parameter_name, parameter_description) = network_interface.displayed_input_name_and_description(&parameter.node_id, parameter.input_index, &parameter.network_path);
			if !search.is_empty() && !parameter_name.to_lowercase().contains(&search) && !node_name.to_lowercase().contains(&search) {
				continue;
			}
			if view.follow_selection && !Self::follows_selection(network_interface, &parameter) {
				continue;
			}

			// A row naming the node begins each run of its parameters
			let node = (parameter.network_path.clone(), parameter.node_id);
			if previous_node.as_ref() != Some(&node) {
				let mut widgets = vec![
					IconLabel::new(network_interface.node_icon(&parameter.node_id, &parameter.network_path)).widget_instance(),
					Separator::new(SeparatorStyle::Related).widget_instance(),
					TextLabel::new(node_name.clone()).widget_instance(),
				];
				if let Some(layer_name) = Self::layer_name(network_interface, &parameter) {
					widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());
					widgets.push(TextLabel::new(format!("({layer_name})")).italic(true).widget_instance());
				}
				rows.push(LayoutGroup::row(widgets));

				let key = format!("node:{:?}:{}", parameter.network_path, parameter.node_id);
				let collapsed = view.collapsed_nodes.contains(&key);
				tracks.push(TimelineTrack {
					height: view.row_heights.get(&key).copied(),
					key,
					header: true,
					collapsed,
					selected: false,
					curves: Vec::new(),
				});
				collapsed_header = collapsed.then_some(tracks.len() - 1);
				previous_node = Some(node);
			}

			let (unit, labels) = value_presentation(network_interface, &parameter);
			let is_vector = animation_curves.len() == 2;
			// Typed numbers are clamped to the parameter's hard bounds, as its animated Inspector field clamps them
			let (hard_min, hard_max) = if is_vector { (None, None) } else { hard_bounds(network_interface, &parameter) };

			// Register each component's curve and describe it for its track
			let mut timeline_curves = Vec::new();
			for (component, animation_curve) in animation_curves.iter().enumerate() {
				let curve = AnimatedCurve {
					parameter: parameter.clone(),
					component,
				};
				let index = self.curves.len() as u32;
				self.curves.push(curve.clone());

				let chosen_color = animation_curve.color.map(|[red, green, blue]| SRGBA8::new_opaque(red, green, blue));
				let color = chosen_color.or_else(|| automatic_colors.get(&curve).copied()).unwrap_or(SRGBA8::WHITE).to_css_hex();
				timeline_curves.push((curve.clone(), self.timeline_curve(view, &curve, value, animation_curve, index, color)));
			}

			// A collapsed node's row shows the curves of its parameters in place of their own rows
			if let Some(header) = collapsed_header {
				tracks[header].curves.extend(timeline_curves.into_iter().map(|(_, timeline_curve)| timeline_curve));
				continue;
			}

			// Collapsed vector parameters show both components on one row, while expanded ones give each its own
			let rows_of_components: Vec<Vec<usize>> = if is_vector && view.expanded_parameters.contains(&parameter) {
				vec![vec![0], vec![1]]
			} else {
				vec![(0..animation_curves.len()).collect()]
			};
			for (row_index, components) in rows_of_components.iter().enumerate() {
				let curves: Vec<AnimatedCurve> = components.iter().map(|&component| timeline_curves[component].0.clone()).collect();
				let keyframe_at_playhead = components.iter().any(|&component| animation_curves[component].keyframe_index_at(time).is_some());
				let locked = curves.iter().all(|curve| view.locked_curves.contains(curve));
				let visible = curves.iter().any(|curve| !view.hidden_curves.contains(curve));

				let mut widgets = Vec::new();

				// The parameter's name and, for a vector, the button showing its components together or apart
				let name = if row_index == 0 { parameter_name.clone() } else { String::new() };
				widgets.push(
					TextLabel::new(name)
						.tooltip_label(parameter_name.clone())
						.tooltip_description(parameter_description.clone())
						.sizing(WidgetSizing {
							grow: Some(true),
							shrink: Some(true),
							..Default::default()
						})
						.widget_instance(),
				);
				if is_vector && row_index == 0 {
					let expanded = rows_of_components.len() > 1;
					let parameter = parameter.clone();
					widgets.push(
						IconButton::new(if expanded { "ChevronDown" } else { "ChevronRight" }, 16)
							.tooltip_label(if expanded { "Show Components Together" } else { "Show Components Apart" })
							.on_update(move |_| TimelineMessage::ToggleParameterExpanded { parameter: parameter.clone() }.into())
							.widget_instance(),
					);
				}
				widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());

				// A held value shows as a checkbox for a boolean, a dropdown for a choice (with no room for radio buttons), or otherwise its name
				let field_width = VALUE_FIELD_WIDTH / components.len() as u32 - (components.len() as u32 - 1) * 2;
				if let TaggedValue::AnimationHold(hold) = value {
					let held_value = hold.value(time).cloned().unwrap_or(TaggedValue::None);
					let held_choice_dropdown = Self::held_choice_dropdown(&parameter, &held_value);
					let parameter = parameter.clone();
					widgets.push(match held_value {
						TaggedValue::Bool(checked) => CheckboxInput::new(checked)
							.disabled(locked)
							.on_update(move |input: &CheckboxInput| {
								TimelineMessage::SetHeldValueAtPlayhead {
									parameter: parameter.clone(),
									value: Box::new(TaggedValue::Bool(input.checked)),
								}
								.into()
							})
							.widget_instance(),
						_ if let Some(dropdown) = held_choice_dropdown => dropdown.disabled(locked).narrow(true).sizing(WidgetSizing::fixed(field_width)).widget_instance(),
						held_value => TextLabel::new(held_value_label(&held_value))
							.tooltip_label("Held Value")
							.tooltip_description("Choose the value in the Inspector to keyframe it at the playhead.")
							.narrow(true)
							.sizing(WidgetSizing::fixed(field_width))
							.widget_instance(),
					});
				}

				// A field for each component's value at the playhead
				for (field_index, &component) in components.iter().enumerate().filter(|_| !matches!(value, TaggedValue::AnimationHold(_))) {
					if field_index > 0 {
						widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());
					}

					// A pair of fields sharing a row leaves out the labels and unit to fit their values
					let curve = timeline_curves[component].0.clone();
					let label = if components.len() == 1 && is_vector { labels[component] } else { "" };
					let field_unit = if components.len() == 1 { unit.clone() } else { String::new() };
					let integer = matches!(value, TaggedValue::IntegerAnimationCurve(_));
					let field_value = if integer {
						animation_curves[component].evaluate(time).round()
					} else {
						animation_curves[component].evaluate(time)
					};
					let number_input = NumberInput {
						min: hard_min,
						max: hard_max,
						..NumberInput::new(Some(field_value))
					};
					widgets.push(
						number_input
							.label(label)
							.unit(field_unit)
							.is_integer(integer)
							.disabled(locked)
							.narrow(true)
							.sizing(WidgetSizing::fixed(field_width))
							.on_update(move |input: &NumberInput| {
								TimelineMessage::SetValueAtPlayhead {
									curve: curve.clone(),
									value: input.value.unwrap_or_default(),
								}
								.into()
							})
							.on_commit(|_| DocumentMessage::AddTransaction.into())
							.widget_instance(),
					);
				}
				widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());
				widgets.extend(Self::keyframe_navigation_widgets(&curves, keyframe_at_playhead, locked));
				widgets.push(Separator::new(SeparatorStyle::Related).widget_instance());

				// Locking and showing the row's curves
				let lock_curves = curves.clone();
				widgets.push(
					IconButton::new(if locked { "PadlockLocked" } else { "Empty" }, 24)
						.hover_icon(if locked { "PadlockUnlocked" } else { "PadlockLocked" })
						.tooltip_label(if locked { "Unlock Keyframes" } else { "Lock Keyframes" })
						.on_update(move |_| {
							TimelineMessage::SetCurvesLocked {
								curves: lock_curves.clone(),
								locked: !locked,
							}
							.into()
						})
						.widget_instance(),
				);
				let visibility_curves = curves.clone();
				widgets.push(
					IconButton::new(if visible { "EyeVisible" } else { "EyeHidden" }, 24)
						.hover_icon(if visible { "EyeHide" } else { "EyeShow" })
						.tooltip_label(if visible { "Hide Curve" } else { "Show Curve" })
						.on_update(move |_| {
							TimelineMessage::SetCurvesVisible {
								curves: visibility_curves.clone(),
								visible: !visible,
							}
							.into()
						})
						.widget_instance(),
				);
				rows.push(LayoutGroup::row(widgets));

				let key_component = if components.len() == 1 { format!(":{}", components[0]) } else { String::new() };
				let key = format!("parameter:{:?}:{}:{}{key_component}", parameter.network_path, parameter.node_id, parameter.input_index);
				tracks.push(TimelineTrack {
					height: view.row_heights.get(&key).copied(),
					key,
					header: false,
					collapsed: false,
					selected: curves.iter().all(|curve| self.selected_curves.contains(curve)),
					curves: components.iter().map(|&component| timeline_curves[component].1.clone()).collect(),
				});
			}
		}

		// Forget the state of curves that no longer exist
		let existing: HashSet<_> = self.curves.iter().cloned().collect();
		self.selected_keyframes.retain(|keyframe| existing.contains(&keyframe.curve));
		self.selected_handles.retain(|handle| existing.contains(&handle.keyframe.curve));
		self.selected_curves.retain(|curve| existing.contains(curve));
		self.record_selection_times(network_interface);

		responses.add(LayoutMessage::SendLayout {
			layout: Layout(rows),
			layout_target: LayoutTarget::TimelinePanelChannels,
		});
		Self::send_context_menu(&tracks, responses);
		if self.last_sent_tracks.as_ref() != Some(&tracks) {
			self.last_sent_tracks = Some(tracks.clone());
			responses.add(FrontendMessage::UpdateTimelineTracks { tracks });
		}

		let playback = self.playback(animation, view);
		if self.last_sent_playback.as_ref() != Some(&playback) {
			self.last_sent_playback = Some(playback.clone());
			responses.add(FrontendMessage::UpdateTimelinePlayback { playback });
		}

		self.send_bars(animation, view, responses);
	}

	fn timeline_curve(&self, view: &TimelineViewState, curve: &AnimatedCurve, value: &TaggedValue, animation_curve: &AnimationCurve, index: u32, color: String) -> TimelineCurve {
		let keyframes = animation_curve.keyframes();
		let held_values = match value {
			TaggedValue::AnimationHold(hold) => Some(&hold.values),
			_ => None,
		};

		TimelineCurve {
			index,
			kind: curve_kind(value),
			color,
			visible: !view.hidden_curves.contains(curve),
			locked: view.locked_curves.contains(curve),
			keyframes: keyframes
				.iter()
				.enumerate()
				.map(|(keyframe_index, keyframe)| {
					// A left handle only shapes the curve when the segment it's on is a bezier
					let previous_is_bezier = keyframe_index
						.checked_sub(1)
						.and_then(|previous| keyframes.get(previous))
						.is_some_and(|previous| previous.right_handle().is_some());
					let has_next = keyframe_index + 1 < keyframes.len();

					let reference = KeyframeReference {
						curve: curve.clone(),
						index: keyframe_index,
					};
					let handle_selected = |side| self.selected_handles.contains(&HandleReference { keyframe: reference.clone(), side });

					// A held curve's keyframes are shown at the values they hold, rather than at those values' indices among the ones it holds
					let held_value = held_values.and_then(|values| values.get(keyframe.knot.y.round().max(0.) as usize));

					TimelineKeyframe {
						time: keyframe.knot.x,
						value: held_value.map_or(keyframe.knot.y, held_value_position),
						left_handle: keyframe.left_handle.filter(|_| previous_is_bezier).map(|handle| handle.to_array()),
						right_handle: keyframe.right_handle().filter(|_| has_next).map(|handle| handle.to_array()),
						interpolation: interpolation_of(keyframe),
						handle_mode: keyframe.handle_mode.into(),
						selected: self.selected_keyframes.contains(&reference),
						left_handle_selected: previous_is_bezier && handle_selected(KeyframeHandleSide::Left),
						right_handle_selected: has_next && handle_selected(KeyframeHandleSide::Right),
						label: held_value.map(held_value_label),
					}
				})
				.collect(),
		}
	}

	/// A dropdown of the values a held choice can take, which keyframes the chosen one at the playhead, or `None` if the held value isn't a choice.
	fn held_choice_dropdown(parameter: &AnimatedParameter, held_value: &TaggedValue) -> Option<DropdownInput> {
		// Only choosing an entry keyframes it, since previewing each entry passed over in the menu would add a history step for each
		let keyframed_on_commit = |entry: MenuListEntry, value: TaggedValue| {
			let parameter = parameter.clone();
			entry.on_commit(move |_| {
				TimelineMessage::SetHeldValueAtPlayhead {
					parameter: parameter.clone(),
					value: Box::new(value.clone()),
				}
				.into()
			})
		};

		fn choice_dropdown<E: ChoiceTypeStatic + 'static>(current: &E, tagged: fn(E) -> TaggedValue, keyframed_on_commit: &dyn Fn(MenuListEntry, TaggedValue) -> MenuListEntry) -> DropdownInput {
			let sections = E::list()
				.iter()
				.map(|section| {
					section
						.iter()
						.map(|(variant, metadata)| {
							let entry = MenuListEntry::new(metadata.name)
								.label(metadata.label)
								.tooltip_label(metadata.label)
								.tooltip_description(metadata.description.unwrap_or_default());
							let entry = if let Some(icon) = metadata.icon { entry.icon(icon) } else { entry };
							keyframed_on_commit(entry, tagged(*variant))
						})
						.collect()
				})
				.collect();

			let selected_index = E::list().iter().flat_map(|section| section.iter()).position(|(variant, _)| variant.as_u32() == current.as_u32());
			DropdownInput::new(sections).selected_index(selected_index.map(|index| index as u32))
		}

		macro_rules! choice_dropdowns {
			($($choice:ident),* $(,)?) => {
				match held_value {
					$( TaggedValue::$choice(current) => Some(choice_dropdown(current, TaggedValue::$choice, &keyframed_on_commit)), )*
					// The blend modes the Inspector offers
					TaggedValue::BlendMode(current) => {
						let sections = BlendMode::list()
							.iter()
							.map(|section| {
								section
									.iter()
									.map(|&blend_mode| keyframed_on_commit(MenuListEntry::new(format!("{blend_mode:?}")).label(blend_mode.to_string()), TaggedValue::BlendMode(blend_mode)))
									.collect()
							})
							.collect();
						Some(DropdownInput::new(sections).selected_index(current.index_in_list().map(|index| index as u32)))
					}
					_ => None,
				}
			};
		}
		held_choice_types!(choice_dropdowns)
	}

	/// The buttons after a channel row's value for stepping between its keyframes and keyframing it at the playhead.
	fn keyframe_navigation_widgets(curves: &[AnimatedCurve], keyframe_at_playhead: bool, locked: bool) -> Vec<WidgetInstance> {
		let previous_curves = curves.to_vec();
		let toggle_curves = curves.to_vec();
		let next_curves = curves.to_vec();

		vec![
			IconButton::new("ChevronLeft", 16)
				.tooltip_label("Previous Keyframe")
				.on_update(move |_| {
					TimelineMessage::JumpToKeyframe {
						curves: previous_curves.clone(),
						forward: false,
					}
					.into()
				})
				.widget_instance(),
			IconButton::new(if keyframe_at_playhead { "KeyframeFilled" } else { "KeyframeHollow" }, 16)
				.tooltip_label(if keyframe_at_playhead { "Remove Keyframe" } else { "Add Keyframe" })
				.tooltip_description("At the playhead.")
				.disabled(locked)
				.on_update(move |_| TimelineMessage::ToggleKeyframesAtPlayhead { curves: toggle_curves.clone() }.into())
				.widget_instance(),
			IconButton::new("ChevronRight", 16)
				.tooltip_label("Next Keyframe")
				.on_update(move |_| {
					TimelineMessage::JumpToKeyframe {
						curves: next_curves.clone(),
						forward: true,
					}
					.into()
				})
				.widget_instance(),
		]
	}

	/// The menus that right-clicking a keyframe or a segment opens, each held by a button the panel never shows, with a dot by the handle mode or interpolation the selection shares.
	fn send_context_menu(tracks: &[TimelineTrack], responses: &mut VecDeque<Message>) {
		let curves = || tracks.iter().flat_map(|track| &track.curves);
		let selected = curves()
			.flat_map(|curve| &curve.keyframes)
			.filter(|keyframe| keyframe.selected || keyframe.left_handle_selected || keyframe.right_handle_selected);
		let shared_handle_mode = shared_value(selected.map(|keyframe| keyframe.handle_mode));

		// A selected segment lies between two selected keyframes, and takes the interpolation of the one it begins at
		let selected_segments = curves()
			.filter(|curve| curve.kind != TimelineCurveKind::Held)
			.flat_map(|curve| curve.keyframes.windows(2).filter(|pair| pair[0].selected && pair[1].selected).map(|pair| pair[0].interpolation));
		let shared_interpolation = shared_value(selected_segments);

		let entry = |label: &str, marked: bool, shortcut: Option<Key>, message: TimelineMessage| {
			let mut entry = MenuListEntry::new(label).label(label).on_commit(move |_| message.clone().into());
			if marked {
				entry = entry.icon("SmallDot");
			}
			if let Some(key) = shortcut {
				entry = entry.tooltip_shortcut(action_shortcut_manual!(key));
			}
			entry
		};
		let interpolation = |label: &str, key: Key, interpolation: TimelineInterpolation| {
			entry(
				label,
				shared_interpolation == Some(interpolation),
				Some(key),
				TimelineMessage::SetSelectedInterpolation { interpolation },
			)
		};
		let handle_mode = |label: &str, mode: KeyframeHandleMode| entry(label, shared_handle_mode == Some(mode), None, TimelineMessage::SetSelectedHandleMode { mode });
		let ease = |label: &str, ease: KeyframeEase| entry(label, false, None, TimelineMessage::EaseSelected { ease });

		let keyframe_sections = vec![
			vec![
				handle_mode("Auto Handles", KeyframeHandleMode::Auto),
				handle_mode("Smooth Handles", KeyframeHandleMode::Smooth),
				handle_mode("Sharp Handles", KeyframeHandleMode::Sharp),
			],
			vec![
				ease("Flat", KeyframeEase::Flat),
				ease("Ease In", KeyframeEase::EaseIn),
				ease("Ease Out", KeyframeEase::EaseOut),
				ease("Ease In and Out", KeyframeEase::EaseInOut),
				ease("Sharp to Neighbors", KeyframeEase::SharpToNeighbors),
			],
		];
		let segment_sections = vec![vec![
			interpolation("Bezier", Key::KeyB, TimelineInterpolation::Bezier),
			interpolation("Linear", Key::KeyL, TimelineInterpolation::Linear),
			interpolation("Hold", Key::KeyH, TimelineInterpolation::Hold),
		]];

		let menus = vec![
			TextButton::new("Keyframe Menu").menu_list_children(keyframe_sections).widget_instance(),
			TextButton::new("Segment Menu").menu_list_children(segment_sections).widget_instance(),
		];
		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(menus)]),
			layout_target: LayoutTarget::TimelinePanelContextMenu,
		});
	}

	/// The bars above the column of animated parameters and above the tracks.
	fn send_bars(&self, animation: &AnimationMessageHandler, view: &TimelineViewState, responses: &mut VecDeque<Message>) {
		// The lock and visibility of the selected rows' curves, in the order they're shown
		let selected: Vec<AnimatedCurve> = self.curves.iter().filter(|curve| self.selected_curves.contains(curve)).cloned().collect();
		let none_selected = selected.is_empty();
		let selection_visible = selected.iter().all(|curve| !view.hidden_curves.contains(curve));
		let selection_locked = !none_selected && selected.iter().all(|curve| view.locked_curves.contains(curve));
		let lock_curves = selected.clone();

		let channels_bar = vec![
			TextInput::new(self.search.clone())
				.placeholder("Search")
				.live(true)
				.sizing(WidgetSizing {
					grow: Some(true),
					shrink: Some(true),
					..Default::default()
				})
				.on_update(|input: &TextInput| TimelineMessage::SetSearch { search: input.value.clone() }.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Related).widget_instance(),
			IconButton::new(if selection_locked { "PadlockLocked" } else { "PadlockUnlocked" }, 24)
				.disabled(none_selected)
				.tooltip_label(if selection_locked { "Unlock Selected Keyframes" } else { "Lock Selected Keyframes" })
				.tooltip_description("Of the selected rows, which are chosen by clicking them.")
				.on_update(move |_| {
					TimelineMessage::SetCurvesLocked {
						curves: lock_curves.clone(),
						locked: !selection_locked,
					}
					.into()
				})
				.widget_instance(),
			IconButton::new(if selection_visible { "EyeVisible" } else { "EyeHidden" }, 24)
				.disabled(none_selected)
				.tooltip_label(if selection_visible { "Hide Selected Curves" } else { "Show Selected Curves" })
				.tooltip_description("Of the selected rows, which are chosen by clicking them.")
				.on_update(move |_| {
					TimelineMessage::SetCurvesVisible {
						curves: selected.clone(),
						visible: !selection_visible,
					}
					.into()
				})
				.widget_instance(),
		];
		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(channels_bar)]),
			layout_target: LayoutTarget::TimelinePanelChannelsBar,
		});

		let time = animation.animation_time();
		let frame_rate = animation.frame_rate();
		let playing = animation.is_playing();

		// The playhead in the timing mode's units, for editing, followed by where it is in the other units
		// In seconds, a frame is shown as the span of time it lasts, from its start until the next frame's, with the end grayed
		let frame = (time * frame_rate + 1e-6).floor();
		let frame_description = format!("At {} frames per second.", format_frame_rate(frame_rate));
		let frame_based = animation.animation_time_mode() == AnimationTimeMode::FrameBased;
		let decimal_places = time_decimal_places(frame_rate);
		let (readout, readout_end, readout_label, readout_description) = if frame_based {
			let (start, end) = time_span_labels(frame / frame_rate, (frame + 1.) / frame_rate, decimal_places);
			let description = "In seconds, from when the playhead's frame begins until the next frame does.".to_string();
			(start, Some(end), "Playhead Time", description)
		} else {
			(format!("{frame} f"), None, "Playhead Frame", frame_description.clone())
		};
		let time_field = if !frame_based {
			NumberInput::new(Some(time))
				.unit(" s")
				.display_decimal_places(decimal_places)
				.tooltip_label("Playhead Time")
				.tooltip_description("In seconds.")
				.on_update(|input: &NumberInput| {
					AnimationMessage::SetPlayheadTime {
						time: input.value.unwrap_or_default(),
						allow_outside_range: false,
					}
					.into()
				})
		} else {
			NumberInput::new(Some(frame))
				.unit(" f")
				.int()
				.tooltip_label("Playhead Frame")
				.tooltip_description(frame_description)
				.on_update(|input: &NumberInput| {
					AnimationMessage::SetFrameIndex {
						frame: input.value.unwrap_or_default(),
					}
					.into()
				})
		};
		let readout_widget = |text: String| TextLabel::new(text).tooltip_label(readout_label).tooltip_description(&readout_description);
		let mut time_widgets = vec![
			time_field.sizing(WidgetSizing::fixed(80)).widget_instance(),
			PopoverButton::new()
				.tooltip_label("Timing Options")
				.tooltip_description("Whether to time the animation in frames or seconds, the frame rate, and the range of frames that playback plays.")
				.popover_layout(Layout(self.timing_options(animation)))
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			readout_widget(readout).widget_instance(),
		];
		// The end of the frame's span is grayed, but not the unit after it (whose space would be dropped from the start of its label if it weren't unbreaking)
		if let Some(end) = readout_end {
			time_widgets.push(readout_widget(end).disabled(true).widget_instance());
			time_widgets.push(readout_widget("\u{a0}s".into()).widget_instance());
		}

		// Snapping, beside the playhead's time
		time_widgets.extend([
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			CheckboxInput::new(view.snapping)
				.icon("Snapping")
				.tooltip_label("Snapping")
				.tooltip_description("Drag the playhead and keyframes in whole frames.")
				.on_update(|input: &CheckboxInput| TimelineMessage::SetSnapping { snapping: input.checked }.into())
				.widget_instance(),
		]);

		// Recording and the playback buttons
		let playback_widgets = vec![
			IconButton::new("Autokey", 24)
				.emphasized(animation.autokey())
				.tooltip_label("Autokey")
				.tooltip_description("While active, changing a parameter that isn't yet animated begins animating it, with a keyframe at the playhead.")
				.on_update({
					let autokey = animation.autokey();
					move |_| AnimationMessage::SetAutokey { autokey: !autokey }.into()
				})
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			IconButton::new("PlaybackPreviousKeyframe", 24)
				.tooltip_label("Previous Keyframe")
				.on_update(|_| TimelineMessage::JumpToKeyframe { curves: Vec::new(), forward: false }.into())
				.widget_instance(),
			IconButton::new("PlaybackNextKeyframe", 24)
				.tooltip_label("Next Keyframe")
				.on_update(|_| TimelineMessage::JumpToKeyframe { curves: Vec::new(), forward: true }.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			IconButton::new("PlaybackToStart", 24)
				.tooltip_label("Jump to Start")
				.tooltip_shortcut(action_shortcut!(AnimationMessageDiscriminant::RestartAnimation))
				.on_update(|_| AnimationMessage::RestartAnimation.into())
				.widget_instance(),
			IconButton::new(if playing { "PlaybackPause" } else { "PlaybackPlay" }, 24)
				.tooltip_label(if playing { "Pause Animation" } else { "Play Animation" })
				.tooltip_shortcut(action_shortcut!(AnimationMessageDiscriminant::ToggleLivePreview))
				.on_update(|_| AnimationMessage::ToggleLivePreview.into())
				.widget_instance(),
			IconButton::new("PlaybackToEnd", 24)
				.tooltip_label("Jump to End")
				.tooltip_shortcut(action_shortcut!(AnimationMessageDiscriminant::JumpToEnd))
				.on_update(|_| AnimationMessage::JumpToEnd.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			IconButton::new("PlaybackPreviousFrame", 24)
				.tooltip_label("Previous Frame")
				.on_update(|_| AnimationMessage::StepFrames { frames: -1 }.into())
				.widget_instance(),
			IconButton::new("PlaybackNextFrame", 24)
				.tooltip_label("Next Frame")
				.on_update(|_| AnimationMessage::StepFrames { frames: 1 }.into())
				.widget_instance(),
			Separator::new(SeparatorStyle::Unrelated).widget_instance(),
			PopoverButton::new()
				.icon("PlaybackRepeat")
				.tooltip_label("Playback Options")
				.tooltip_description("What playback does upon reaching the end of the range of frames.")
				.popover_layout(Layout(self.playback_options(animation)))
				.widget_instance(),
		];

		// Switching to the curve editor
		let curve_editor = self.curve_editor;
		let view_widgets = vec![
			TextButton::new("Curve Editor")
				.icon(if curve_editor { "CurveEditorOpen" } else { "CurveEditor" })
				.hover_icon(if curve_editor { "CurveEditor" } else { "CurveEditorOpen" })
				.tooltip_label(if curve_editor { "Hide Curve Editor" } else { "Show Curve Editor" })
				.tooltip_description("Show the visible curves overlaid in one graph, with their values marked along its side, in place of the tracks.")
				.on_update(move |_| TimelineMessage::SetCurveEditor { curve_editor: !curve_editor }.into())
				.widget_instance(),
			PopoverButton::new()
				.tooltip_label("Curve Editor Options")
				.popover_layout(Layout(Self::curve_editor_options(view)))
				.widget_instance(),
		];

		responses.add(LayoutMessage::SendLayout {
			layout: Layout(vec![LayoutGroup::row(time_widgets), LayoutGroup::row(playback_widgets), LayoutGroup::row(view_widgets)]),
			layout_target: LayoutTarget::TimelinePanelControlBar,
		});
	}

	fn timing_options(&self, animation: &AnimationMessageHandler) -> Vec<LayoutGroup> {
		let frame_rate = animation.frame_rate();
		let duration = animation.end_time() - animation.start_time();
		let decimal_places = time_decimal_places(frame_rate);
		let duration_frames = (duration * frame_rate).round();
		let duration_seconds = format!("{duration:.precision$}", precision = decimal_places as usize);
		let label = |text: &str| TextLabel::new(text).table_align(true).sizing(WidgetSizing::fixed(80)).widget_instance();

		// The ends of the range in the timing mode's units: its first and last frames, or the moments it starts and ends
		let (start_label, start_field, end_label, end_field) = if animation.animation_time_mode() == AnimationTimeMode::FrameBased {
			// A frame, which the range ends that many frames after
			let frame_field = |frame: f64, frames_after: f64, message: fn(f64) -> AnimationMessage| {
				NumberInput::new(Some(frame))
					.unit(" f")
					.int()
					.min(0.)
					.on_update(move |input: &NumberInput| message((input.value.unwrap_or(0.) + frames_after) / frame_rate).into())
					.widget_instance()
			};
			let (start_frame, end_frame) = ((animation.start_time() * frame_rate).round(), (animation.end_time() * frame_rate).round());
			(
				"Start Frame",
				frame_field(start_frame, 0., |start_time| AnimationMessage::SetStartTime { start_time }),
				"End Frame",
				frame_field(end_frame - 1., 1., |end_time| AnimationMessage::SetEndTime { end_time }),
			)
		} else {
			// A moment, which lands on the edge of a frame and steps a frame at a time
			let time_field = |time: f64, message: fn(f64) -> AnimationMessage| {
				NumberInput::new(Some(time))
					.unit(" s")
					.min(0.)
					.step(1. / frame_rate)
					.display_decimal_places(decimal_places)
					.on_update(move |input: &NumberInput| message((input.value.unwrap_or(0.) * frame_rate).round() / frame_rate).into())
					.widget_instance()
			};
			(
				"Start Time",
				time_field(animation.start_time(), |start_time| AnimationMessage::SetStartTime { start_time }),
				"End Time",
				time_field(animation.end_time(), |end_time| AnimationMessage::SetEndTime { end_time }),
			)
		};

		let time_mode = |name: &str, description: &str, animation_time_mode: AnimationTimeMode| {
			RadioEntryData::new(name)
				.label(name)
				.tooltip_label(name)
				.tooltip_description(description)
				.on_update(move |_| AnimationMessage::SetAnimationTimeMode { animation_time_mode }.into())
		};
		let time_modes = vec![
			time_mode("Frames", "Time the animation in frames, evaluating it only at whole frames.", AnimationTimeMode::FrameBased),
			time_mode("Seconds", "Time the animation in seconds, evaluating it continuously between frames too.", AnimationTimeMode::TimeBased),
		];
		let time_mode_index = match animation.animation_time_mode() {
			AnimationTimeMode::FrameBased => 0,
			AnimationTimeMode::TimeBased => 1,
		};

		vec![
			LayoutGroup::row(vec![
				label("Timing"),
				Separator::new(SeparatorStyle::Unrelated).widget_instance(),
				RadioInput::new(time_modes).selected_index(Some(time_mode_index)).widget_instance(),
			]),
			LayoutGroup::row(vec![
				label("Frame Rate"),
				Separator::new(SeparatorStyle::Unrelated).widget_instance(),
				NumberInput::new(Some(frame_rate))
					.unit(" fps")
					.min(1.)
					.max(1000.)
					.on_update(|input: &NumberInput| {
						AnimationMessage::SetFrameRate {
							frame_rate: input.value.unwrap_or(1.),
						}
						.into()
					})
					.widget_instance(),
			]),
			LayoutGroup::row(vec![label(start_label), Separator::new(SeparatorStyle::Unrelated).widget_instance(), start_field]),
			LayoutGroup::row(vec![label(end_label), Separator::new(SeparatorStyle::Unrelated).widget_instance(), end_field]),
			// How long the range lasts, in the timing mode's units and then the other's
			LayoutGroup::row(vec![
				label("Duration"),
				Separator::new(SeparatorStyle::Unrelated).widget_instance(),
				TextLabel::new(match animation.animation_time_mode() {
					AnimationTimeMode::FrameBased => format!("{duration_frames} f ({duration_seconds} s)"),
					AnimationTimeMode::TimeBased => format!("{duration_seconds} s ({duration_frames} f)"),
				})
				.widget_instance(),
			]),
		]
	}

	fn curve_editor_options(view: &TimelineViewState) -> Vec<LayoutGroup> {
		let checkbox = |name: &str, description: &str, checked: bool, message: fn(bool) -> TimelineMessage| {
			let checkbox_id = CheckboxId::new();
			LayoutGroup::row(vec![
				CheckboxInput::new(checked)
					.tooltip_label(name)
					.tooltip_description(description)
					.for_label(checkbox_id)
					.on_update(move |input: &CheckboxInput| message(input.checked).into())
					.widget_instance(),
				TextLabel::new(name).tooltip_label(name).tooltip_description(description).for_checkbox(checkbox_id).widget_instance(),
			])
		};

		vec![
			LayoutGroup::row(vec![TextLabel::new("Curve Editor").bold(true).widget_instance()]),
			checkbox(
				"Normalize",
				"Scale each curve to fill the height of the graph, so curves of very different values can be compared by their shapes.",
				view.normalize_curves,
				|normalize| TimelineMessage::SetNormalizeCurves { normalize },
			),
			checkbox(
				"Rate of Change",
				"Graph how fast each curve's value changes per second, rather than the value itself, to show where it speeds up and slows down. Keyframes can then only be moved in time.",
				view.rate_of_change,
				|rate_of_change| TimelineMessage::SetRateOfChange { rate_of_change },
			),
			checkbox(
				"Follow Selection",
				"Show only the animated parameters of the selected layers and nodes, including the nodes they contain.",
				view.follow_selection,
				|follow_selection| TimelineMessage::SetFollowSelection { follow_selection },
			),
		]
	}

	fn playback_options(&self, animation: &AnimationMessageHandler) -> Vec<LayoutGroup> {
		let playback_end_entries = vec![
			RadioEntryData::new("Stop")
				.label("Stop")
				.tooltip_label("Stop")
				.tooltip_description("Pause upon reaching the end of the range.")
				.on_update(|_| AnimationMessage::SetPlaybackEnd { playback_end: PlaybackEnd::Stop }.into()),
			RadioEntryData::new("Loop")
				.label("Loop")
				.tooltip_label("Loop")
				.tooltip_description("Play from the start of the range again upon reaching its end.")
				.on_update(|_| AnimationMessage::SetPlaybackEnd { playback_end: PlaybackEnd::Loop }.into()),
			RadioEntryData::new("Continue")
				.label("Continue")
				.tooltip_label("Continue")
				.tooltip_description("Keep playing past the end of the range, for animation without an end.")
				.on_update(|_| AnimationMessage::SetPlaybackEnd { playback_end: PlaybackEnd::Continue }.into()),
		];
		let playback_end_index = match animation.playback_end() {
			PlaybackEnd::Stop => 0,
			PlaybackEnd::Loop => 1,
			PlaybackEnd::Continue => 2,
		};

		vec![
			LayoutGroup::row(vec![TextLabel::new("Playback").bold(true).widget_instance()]),
			LayoutGroup::row(vec![RadioInput::new(playback_end_entries).selected_index(Some(playback_end_index)).widget_instance()]),
		]
	}
}

/// The value every item has, if they all have the same one.
fn shared_value<T: PartialEq>(mut values: impl Iterator<Item = T>) -> Option<T> {
	let first = values.next()?;
	values.all(|value| value == first).then_some(first)
}

/// The time of the nearest keyframe after the playhead's time (or before it, if not `forward`).
/// Given the frame rate of timing by frames, keyframes are compared by the frames they fall on, so one partway through the playhead's frame isn't found.
fn adjacent_keyframe_time(times: impl Iterator<Item = f64>, time: f64, forward: bool, frame_rate: Option<f64>) -> Option<f64> {
	let position = |time: f64| frame_rate.map_or(time, |frame_rate| (time * frame_rate + 1e-6).floor());
	let current = position(time);

	// Nudged past the playhead so a keyframe at the playhead itself isn't the one found
	if forward {
		times.filter(|&keyframe_time| position(keyframe_time) > current + 1e-6).min_by(f64::total_cmp)
	} else {
		times.filter(|&keyframe_time| position(keyframe_time) < current - 1e-6).max_by(f64::total_cmp)
	}
}

/// Adds an item to a list used as a set, or removes it, as `member` says or else the opposite of whether it's present.
fn toggle_membership<T: PartialEq>(list: &mut Vec<T>, item: T, member: Option<bool>) {
	let present = list.contains(&item);
	match member.unwrap_or(!present) {
		true if !present => list.push(item),
		false => list.retain(|existing| existing != &item),
		_ => {}
	}
}

/// The fewest decimal places that give the time of each frame at the frame rate a label of its own, such as 2 at 30 frames per second, where 2.93, 2.97, and 3.00 seconds follow one another.
fn time_decimal_places(frame_rate: f64) -> u32 {
	(frame_rate.log10() - 1e-9).ceil().max(0.) as u32
}

/// A span of time in seconds as its start and its dashed end, leaving off the end's whole seconds if they're the start's or the end lands right on them, such as "2.93" and "–97" or "2.97" and "–00".
fn time_span_labels(start: f64, end: f64, decimal_places: u32) -> (String, String) {
	let precision = decimal_places as usize;
	let (start_text, end_text) = (format!("{start:.precision$}"), format!("{end:.precision$}"));

	let end_shown = match (start_text.split_once('.'), end_text.split_once('.')) {
		(Some((start_whole, _)), Some((end_whole, end_fraction))) if start_whole == end_whole || end_fraction.chars().all(|digit| digit == '0') => end_fraction,
		_ => end_text.as_str(),
	};
	let dashed_end = format!("–{end_shown}");
	(start_text, dashed_end)
}

fn format_frame_rate(frame_rate: f64) -> String {
	if frame_rate.fract() == 0. { format!("{frame_rate}") } else { format!("{frame_rate:.3}") }
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_time_span_leaves_off_its_ends_whole_seconds_where_they_go_without_saying() {
		let span = |frame: f64, frame_rate: f64| time_span_labels(frame / frame_rate, (frame + 1.) / frame_rate, 2);
		assert_eq!(span(88., 30.), ("2.93".into(), "–97".into()));
		assert_eq!(span(89., 30.), ("2.97".into(), "–00".into()));
		assert_eq!(span(2., 2.5), ("0.80".into(), "–1.20".into()));
	}

	#[test]
	fn timing_by_frames_steps_past_a_keyframe_partway_through_the_playheads_frame() {
		let times = || [0.02, 0.5].into_iter();
		assert_eq!(adjacent_keyframe_time(times(), 0., true, Some(30.)), Some(0.5));
		assert_eq!(adjacent_keyframe_time(times(), 0., true, None), Some(0.02));
		assert_eq!(adjacent_keyframe_time(times(), 0.5, false, Some(30.)), Some(0.02));
		assert_eq!(adjacent_keyframe_time(times(), 0., false, Some(30.)), None);
	}

	#[tokio::test]
	async fn an_animated_parameter_inside_a_subgraph_is_found() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use crate::test_utils::test_prelude::EditorTestUtils;
		use graphene_std::NodeParameter;
		use graphene_std::transform_nodes::transform;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let subgraph = editor.create_empty_subgraph_at(0, 0).await;
		editor.enter_editable_network(subgraph).await;
		let node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(transform::IDENTIFIER)).await;

		let network_interface = &mut editor.active_document_mut().network_interface;
		assert!(matches!(network_interface.implementation(&subgraph, &[]), Some(DocumentNodeImplementation::Definition(_))));
		let rotation = animate(&TaggedValue::Number(45.), 0.).expect("a number can be animated");
		network_interface.set_input(&InputConnector::node(node_id, transform::RotationInput), NodeInput::value(rotation, false), &[subgraph]);

		let parameters = TimelineMessageHandler::find_animated_parameters(network_interface);
		let rotation_parameter = AnimatedParameter {
			network_path: vec![subgraph],
			node_id,
			input_index: transform::RotationInput::INDEX,
		};
		assert_eq!(parameters, vec![rotation_parameter]);

		// Another node using the same definition shares its stored curve, which is found once
		let second_instance = network_interface.create_node_template(&subgraph, &[]).expect("the subgraph node can be copied");
		network_interface.insert_node(NodeId::new(), second_instance, &[]);
		assert_eq!(TimelineMessageHandler::find_animated_parameters(network_interface).len(), 1);
	}

	#[tokio::test]
	async fn a_selected_keyframe_stays_selected_when_a_keyframe_is_added_before_it() {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use crate::test_utils::test_prelude::EditorTestUtils;
		use graphene_std::NodeParameter;
		use graphene_std::transform_nodes::transform;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(transform::IDENTIFIER)).await;
		let rotation_connector = InputConnector::node(node_id, transform::RotationInput);
		let network_interface = &mut editor.active_document_mut().network_interface;

		// Keyframes at 0 and 2 seconds, with the latter selected
		let animated = animate(&TaggedValue::Number(0.), 0.).and_then(|value| keyframe_static_value(&value, &TaggedValue::Number(20.), 2.));
		let animated = animated.expect("a number can be animated");
		network_interface.set_input(&rotation_connector, NodeInput::value(animated.clone(), false), &[]);
		let parameter = AnimatedParameter {
			network_path: Vec::new(),
			node_id,
			input_index: transform::RotationInput::INDEX,
		};
		let curve = AnimatedCurve { parameter, component: 0 };
		let mut handler = TimelineMessageHandler::default();
		handler.selected_keyframes.insert(KeyframeReference { curve: curve.clone(), index: 1 });
		handler.record_selection_times(network_interface);

		// A keyframe added at 1 second, as editing the value in the Inspector there does
		let inserted = keyframe_static_value(&animated, &TaggedValue::Number(15.), 1.).expect("a number keyframes into its curve");
		network_interface.set_input(&rotation_connector, NodeInput::value(inserted, false), &[]);

		handler.reselect_by_time(network_interface);
		assert_eq!(handler.selected_keyframes, HashSet::from([KeyframeReference { curve, index: 2 }]));
	}

	/// A document with a Transform node whose rotation is animated through the given keyframes, as times and values, and the curve animating it.
	async fn animated_rotation(keyframes: &[(f64, f64)]) -> (crate::test_utils::test_prelude::EditorTestUtils, AnimatedCurve) {
		use crate::messages::portfolio::document::node_graph::document_node_definitions::DefinitionIdentifier;
		use crate::test_utils::test_prelude::EditorTestUtils;
		use graphene_std::NodeParameter;
		use graphene_std::transform_nodes::transform;

		let mut editor = EditorTestUtils::create();
		editor.new_document().await;
		let node_id = editor.create_node_by_name(DefinitionIdentifier::ProtoNode(transform::IDENTIFIER)).await;

		let mut animated = TaggedValue::AnimationCurve(AnimationCurve::new());
		for &(time, value) in keyframes {
			animated = keyframe_static_value(&animated, &TaggedValue::Number(value), time).expect("a number keyframes into its curve");
		}
		let network_interface = &mut editor.active_document_mut().network_interface;
		network_interface.set_input(&InputConnector::node(node_id, transform::RotationInput), NodeInput::value(animated, false), &[]);

		let parameter = AnimatedParameter {
			network_path: Vec::new(),
			node_id,
			input_index: transform::RotationInput::INDEX,
		};
		(editor, AnimatedCurve { parameter, component: 0 })
	}

	/// The Timeline panel's handler, open with the playhead at the start of time.
	#[derive(Default)]
	struct OpenTimeline {
		handler: TimelineMessageHandler,
		view: TimelineViewState,
	}

	impl OpenTimeline {
		fn process(&mut self, network_interface: &mut NodeNetworkInterface, message: TimelineMessage) {
			let animation = AnimationMessageHandler::default();
			let context = TimelineMessageContext {
				network_interface,
				selection_network_path: &[],
				animation: &animation,
				timeline_open: true,
				view: &mut self.view,
			};
			self.handler.process_message(message, &mut VecDeque::new(), context);
		}
	}

	fn select_keyframe(index: u32) -> TimelineMessage {
		TimelineMessage::SelectKeyframes {
			keyframes: vec![(0, index)],
			handles: Vec::new(),
			extend: false,
		}
	}

	#[tokio::test]
	async fn pasting_keyframes_a_curve_already_has_selects_them() {
		let (mut editor, curve) = animated_rotation(&[(0., 0.), (2., 20.)]).await;
		let network_interface = &mut editor.active_document_mut().network_interface;
		let mut timeline = OpenTimeline::default();
		timeline.process(network_interface, TimelineMessage::Refresh);

		// The keyframe at the playhead is copied, then pasted back onto itself while the other is selected
		timeline.process(network_interface, select_keyframe(0));
		timeline.process(network_interface, TimelineMessage::CopySelectedKeyframes);
		timeline.process(network_interface, select_keyframe(1));
		timeline.process(network_interface, TimelineMessage::PasteKeyframes);

		assert_eq!(timeline.handler.selected_keyframes, HashSet::from([KeyframeReference { curve, index: 0 }]));
	}

	#[tokio::test]
	async fn a_keyframe_or_handle_no_longer_on_its_curve_isnt_selected() {
		let (mut editor, _) = animated_rotation(&[(0., 0.), (2., 20.)]).await;
		let network_interface = &mut editor.active_document_mut().network_interface;
		let mut timeline = OpenTimeline::default();
		timeline.process(network_interface, TimelineMessage::Refresh);

		let stale = TimelineMessage::SelectKeyframes {
			keyframes: vec![(0, 2)],
			handles: vec![(0, 2, KeyframeHandleSide::Left), (0, 1, KeyframeHandleSide::Right)],
			extend: false,
		};
		timeline.process(network_interface, stale);

		assert!(timeline.handler.selected_keyframes.is_empty());
		assert!(timeline.handler.selected_handles.is_empty());
	}

	#[tokio::test]
	async fn changing_only_values_leaves_keyframes_before_the_start_of_time_where_they_are() {
		let (mut editor, curve) = animated_rotation(&[(-1., 0.), (0., 10.)]).await;
		let network_interface = &mut editor.active_document_mut().network_interface;
		let times = |network_interface: &NodeNetworkInterface| {
			TimelineMessageHandler::with_curve(network_interface, &curve, |animation_curve| {
				animation_curve.keyframes().iter().map(|keyframe| keyframe.knot.x).collect::<Vec<_>>()
			})
		};
		let mut timeline = OpenTimeline::default();
		timeline.process(network_interface, TimelineMessage::Refresh);
		timeline.process(network_interface, select_keyframe(0));
		timeline.process(network_interface, TimelineMessage::StartKeyframeDrag { duplicate: false });

		let drag = TimelineMessage::DragKeyframes {
			time_offset: 0.,
			value_offsets: vec![(0, 5.)],
		};
		timeline.process(network_interface, drag);
		assert_eq!(times(network_interface), Some(vec![-1., 0.]));

		let transform = TimelineMessage::TransformKeyframes {
			transforms: vec![(0, [1., 0., 0., 1., 0., 5.])],
			snap: false,
		};
		timeline.process(network_interface, transform);
		assert_eq!(times(network_interface), Some(vec![-1., 0.]));
	}
}
