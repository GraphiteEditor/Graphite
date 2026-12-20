//! Guides worked with as a person would, through pointer and key input into the editor.

use super::stored_guides;
use super::utility_types::{GUIDE_ATTRIBUTE_PREFIX, Guide, GuideDirection, GuideId};
use crate::messages::input_mapper::utility_types::pointer::EditorPointerState;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::portfolio::document::rulers::{FrontendRuler, Ruler, RulerPart, ruler_interval};
use crate::messages::portfolio::document::utility_types::misc::GridType;
use crate::test_utils::test_prelude::*;

/// Where the viewport sits in the editor, leaving room above and to its left for the rulers.
const VIEWPORT_TOP_LEFT: DVec2 = DVec2::new(100., 100.);

/// A point on the top ruler, one on the left ruler, and one on the square where they meet, in viewport space.
const ON_TOP_RULER: DVec2 = DVec2::new(300., -8.);
const ON_LEFT_RULER: DVec2 = DVec2::new(-8., 300.);
const ON_RULER_CORNER: DVec2 = DVec2::new(-8., -8.);

async fn editor() -> EditorTestUtils {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.set_viewport_size(VIEWPORT_TOP_LEFT, VIEWPORT_TOP_LEFT + DVec2::new(800., 600.)).await;
	editor.select_tool(ToolType::Select).await;
	editor
}

/// A point given in viewport space, as the editor-wide position that input carries.
fn at(viewport_point: DVec2) -> DVec2 {
	VIEWPORT_TOP_LEFT + viewport_point
}

/// The part of the rulers a point in viewport space lies on, which the frontend reports ahead of a press there.
fn ruler_part_at(viewport_point: DVec2) -> Option<RulerPart> {
	match (viewport_point.x < 0., viewport_point.y < 0.) {
		(true, true) => Some(RulerPart::Corner),
		(false, true) => Some(RulerPart::Top),
		(true, false) => Some(RulerPart::Left),
		(false, false) => None,
	}
}

async fn hover(editor: &mut EditorTestUtils, viewport_point: DVec2) {
	let point = at(viewport_point);
	editor.move_mouse(point.x, point.y, ModifierKeys::empty(), MouseKeys::empty()).await;
}

/// Presses at a point in viewport space, telling the editor first if it's on the rulers, as the frontend does.
async fn press(editor: &mut EditorTestUtils, viewport_point: DVec2) {
	if let Some(part) = ruler_part_at(viewport_point) {
		editor.handle_message(GuideDragMessage::RulerPressed { part }).await;
	}
	let point = at(viewport_point);
	editor.left_mousedown(point.x, point.y, ModifierKeys::empty()).await;
}

async fn drag_to(editor: &mut EditorTestUtils, viewport_point: DVec2) {
	let point = at(viewport_point);
	editor.move_mouse(point.x, point.y, ModifierKeys::empty(), MouseKeys::LEFT).await;
}

async fn release(editor: &mut EditorTestUtils, viewport_point: DVec2) {
	let point = at(viewport_point);
	editor.left_mouseup(point.x, point.y, ModifierKeys::empty()).await;
}

/// Drags from one point to another in viewport space, in a few steps as a hand would, with modifier keys held throughout.
async fn drag_holding(editor: &mut EditorTestUtils, from: DVec2, to: DVec2, modifiers: ModifierKeys) {
	hover(editor, from).await;
	if let Some(part) = ruler_part_at(from) {
		editor.handle_message(GuideDragMessage::RulerPressed { part }).await;
	}
	let points: Vec<DVec2> = (0..=4).map(|step| at(from.lerp(to, step as f64 / 4.))).collect();
	editor.drag_path(&points, modifiers).await;
}

async fn drag(editor: &mut EditorTestUtils, from: DVec2, to: DVec2) {
	drag_holding(editor, from, to, ModifierKeys::empty()).await;
}

fn viewport_to_document(editor: &EditorTestUtils, point: DVec2) -> DVec2 {
	editor.active_document().metadata().document_to_viewport.inverse().transform_point2(point)
}

fn document_to_viewport(editor: &EditorTestUtils, point: DVec2) -> DVec2 {
	editor.active_document().metadata().document_to_viewport.transform_point2(point)
}

fn lines(editor: &EditorTestUtils) -> Vec<Guide> {
	editor.active_document().guides.lines.clone()
}

fn ruler_origin(editor: &EditorTestUtils) -> DVec2 {
	editor.active_document().ruler_origin
}

/// The top ruler, then the left ruler, as they're sent to be drawn.
async fn rulers(editor: &mut EditorTestUtils) -> [FrontendRuler; 2] {
	let sent = editor.handle_message(DocumentMessage::RenderRulers).await;
	sent.into_iter()
		.find_map(|message| match message {
			FrontendMessage::UpdateDocumentRulers { rulers, .. } => Some(rulers),
			_ => None,
		})
		.expect("the rulers are sent")
}

/// The name of the latest step in the document's history, as its closing marker carries it.
fn latest_step_name(editor: &EditorTestUtils) -> Option<String> {
	let session = editor.active_document().storage()?.session();
	session
		.hot_log()
		.iter()
		.rev()
		.find_map(|hot_op| hot_op.attributes.get_typed::<String>(document_graph_storage::attr::delta::ACTION))
}

#[tokio::test]
async fn dragging_out_of_the_top_ruler_lays_a_horizontal_guide_where_it_is_let_go() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;

	let lines = lines(&editor);
	assert_eq!(lines.len(), 1);
	assert_eq!(lines[0].direction, GuideDirection::Horizontal);
	let expected = viewport_to_document(&editor, DVec2::new(350., 200.)).y;
	assert!((lines[0].position - expected).abs() < 1e-6, "{} should be {expected}", lines[0].position);
}

#[tokio::test]
async fn dragging_out_of_the_left_ruler_lays_a_vertical_guide() {
	let mut editor = editor().await;
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(250., 320.)).await;

	let lines = lines(&editor);
	assert_eq!(lines.len(), 1);
	assert_eq!(lines[0].direction, GuideDirection::Vertical);
	let expected = viewport_to_document(&editor, DVec2::new(250., 320.)).x;
	assert!((lines[0].position - expected).abs() < 1e-6);
}

#[tokio::test]
async fn a_guide_lies_along_the_document_axis_that_the_tilted_ruler_measures() {
	let mut editor = editor().await;
	editor.handle_message(NavigationMessage::CanvasTiltSet { angle_radians: 90_f64.to_radians() }).await;

	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let guide = lines(&editor)[0];
	assert_eq!(guide.direction, GuideDirection::Vertical);

	// It lies along the top of the view, through where it was let go
	let expected = viewport_to_document(&editor, DVec2::new(350., 200.)).x;
	assert!((guide.position - expected).abs() < 1e-6);
}

#[tokio::test]
async fn a_guide_brought_out_and_let_go_back_over_the_ruler_is_never_made() {
	let mut editor = editor().await;
	hover(&mut editor, ON_TOP_RULER).await;
	press(&mut editor, ON_TOP_RULER).await;
	drag_to(&mut editor, DVec2::new(300., 150.)).await;
	drag_to(&mut editor, DVec2::new(300., -4.)).await;
	release(&mut editor, DVec2::new(300., -4.)).await;

	assert!(lines(&editor).is_empty());
	// Nothing changed, so no step was added to undo
	assert_eq!(latest_step_name(&editor), None);
}

#[tokio::test]
async fn a_guide_dragged_back_into_the_ruler_running_along_it_is_deleted() {
	let mut editor = editor().await;
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(250., 300.)).await;
	assert_eq!(lines(&editor).len(), 1);

	drag(&mut editor, DVec2::new(250., 300.), DVec2::new(-6., 300.)).await;
	assert!(lines(&editor).is_empty());
}

#[tokio::test]
async fn delete_or_backspace_while_dragging_a_guide_deletes_it() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let laid = lines(&editor);

	// A placed guide, deleted partway through moving it, comes back with undo
	hover(&mut editor, DVec2::new(400., 200.)).await;
	press(&mut editor, DVec2::new(400., 200.)).await;
	drag_to(&mut editor, DVec2::new(400., 260.)).await;
	editor.press(Key::Delete, ModifierKeys::empty()).await;
	release(&mut editor, DVec2::new(400., 260.)).await;
	assert!(lines(&editor).is_empty());
	editor.handle_message(DocumentMessage::Undo).await;
	assert_eq!(lines(&editor), laid);

	// A new one brought out of a ruler is never made
	hover(&mut editor, ON_LEFT_RULER).await;
	press(&mut editor, ON_LEFT_RULER).await;
	drag_to(&mut editor, DVec2::new(250., 300.)).await;
	editor.press(Key::Backspace, ModifierKeys::empty()).await;
	release(&mut editor, DVec2::new(250., 300.)).await;
	assert_eq!(lines(&editor), laid);
}

#[tokio::test]
async fn a_tools_own_shortcut_waits_while_a_guide_is_dragged() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;

	// The Path tool deletes points with Ctrl+Delete, which mid-drag deletes the guide instead
	editor.select_tool(ToolType::Path).await;
	hover(&mut editor, DVec2::new(400., 200.)).await;
	editor.key_down(Key::Control, ModifierKeys::CONTROL).await;
	let point = at(DVec2::new(400., 200.));
	editor.left_mousedown(point.x, point.y, ModifierKeys::CONTROL).await;
	let moved = at(DVec2::new(400., 260.));
	editor.move_mouse(moved.x, moved.y, ModifierKeys::CONTROL, MouseKeys::LEFT).await;
	editor.press(Key::Delete, ModifierKeys::CONTROL).await;
	editor.left_mouseup(moved.x, moved.y, ModifierKeys::CONTROL).await;

	assert!(lines(&editor).is_empty(), "the guide being dragged was deleted");
}

#[tokio::test]
async fn a_guide_dragged_into_the_ruler_measuring_it_lands_on_its_marks() {
	let mut editor = editor().await;
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(250., 300.)).await;

	// The top ruler measures a vertical guide's X position, with 10 marks to each numbered interval
	drag(&mut editor, DVec2::new(250., 300.), DVec2::new(263., -8.)).await;
	let lines = lines(&editor);
	assert_eq!(lines.len(), 1, "the guide stays");

	let document = editor.active_document();
	let ptz = &document.document_ptz;
	let spacing = Ruler::Top.mark_spacing(ptz, ruler_interval(document.navigation_handler.snapped_zoom(ptz.zoom())));
	let position = lines[0].position;
	assert!((position / spacing - (position / spacing).round()).abs() < 1e-9, "{position} should be on a mark {spacing} apart");

	let free = viewport_to_document(&editor, DVec2::new(263., 0.)).x;
	assert!((position - free).abs() <= spacing / 2., "{position} should be the mark nearest {free}");

	// With the zero coordinate of the rulers moved, the marks are laid out from it
	editor.handle_message(DocumentMessage::SetRulerOrigin { origin: DVec2::new(3., 0.) }).await;
	drag(&mut editor, DVec2::new(263., 300.), DVec2::new(301., -8.)).await;
	let from_zero = editor.active_document().guides.lines[0].position - 3.;
	assert!(
		(from_zero / spacing - (from_zero / spacing).round()).abs() < 1e-9,
		"{from_zero} past the zero coordinate should be on a mark"
	);
}

#[tokio::test]
async fn a_guide_is_picked_up_where_it_was_grabbed_and_moved_without_jumping() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let before = lines(&editor)[0].position;

	// Grabbed 3 pixels off the line, and moved down 40 pixels
	drag(&mut editor, DVec2::new(500., 203.), DVec2::new(520., 243.)).await;
	let moved = lines(&editor)[0].position - before;
	let expected = (viewport_to_document(&editor, DVec2::new(0., 40.)) - viewport_to_document(&editor, DVec2::ZERO)).y;
	assert!((moved - expected).abs() < 1e-6, "moved {moved}, expected {expected}");
}

#[tokio::test]
async fn a_press_with_no_move_before_it_picks_up_the_guide_where_it_lands() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;

	// The pointer was last over empty canvas, and the press lands on the guide
	hover(&mut editor, DVec2::new(400., 400.)).await;
	press(&mut editor, DVec2::new(400., 200.)).await;
	drag_to(&mut editor, DVec2::new(400., 300.)).await;
	release(&mut editor, DVec2::new(400., 300.)).await;

	let expected = viewport_to_document(&editor, DVec2::new(0., 300.)).y;
	assert!((lines(&editor)[0].position - expected).abs() < 1e-6, "the guide was picked up and moved");
}

#[tokio::test]
async fn a_click_on_a_guide_beside_a_snap_target_leaves_it_where_it_was() {
	let mut editor = editor().await;
	let [top_left, bottom_right] = [at(DVec2::new(200., 200.)), at(DVec2::new(400., 300.))];
	editor.draw_rect(top_left.x, top_left.y, bottom_right.x, bottom_right.y).await;
	editor.select_tool(ToolType::Select).await;
	editor.handle_message(DocumentMessage::DeselectAllLayers).await;

	// A guide just off the shape's top edge, then clicked without moving
	let guide = Guide {
		id: GuideId(1),
		direction: GuideDirection::Horizontal,
		position: viewport_to_document(&editor, DVec2::new(0., 197.)).y,
	};
	editor.handle_message(GuideMessage::Place { guide }).await;
	let step_before = latest_step_name(&editor);
	let session_length = editor.active_document().storage().unwrap().session().hot_log().len();

	hover(&mut editor, DVec2::new(600., 197.)).await;
	press(&mut editor, DVec2::new(600., 197.)).await;
	release(&mut editor, DVec2::new(600., 197.)).await;

	assert_eq!(lines(&editor), vec![guide], "the guide stays put");
	assert_eq!(latest_step_name(&editor), step_before);
	assert_eq!(
		editor.active_document().storage().unwrap().session().hot_log().len(),
		session_length,
		"and nothing is added to the history"
	);
}

#[tokio::test]
async fn escape_or_a_right_click_takes_back_the_drag() {
	let mut editor = editor().await;

	// A new guide is taken away
	hover(&mut editor, ON_TOP_RULER).await;
	press(&mut editor, ON_TOP_RULER).await;
	drag_to(&mut editor, DVec2::new(300., 200.)).await;
	editor.press(Key::Escape, ModifierKeys::empty()).await;
	release(&mut editor, DVec2::new(300., 200.)).await;
	assert!(lines(&editor).is_empty());

	// One that was there goes back where it was
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let before = lines(&editor);
	hover(&mut editor, DVec2::new(400., 200.)).await;
	press(&mut editor, DVec2::new(400., 200.)).await;
	drag_to(&mut editor, DVec2::new(400., 400.)).await;
	let right = at(DVec2::new(400., 400.));
	editor
		.mousedown(
			EditorPointerState {
				editor_position: (right.x, right.y).into(),
				mouse_keys: MouseKeys::LEFT | MouseKeys::RIGHT,
				..Default::default()
			},
			ModifierKeys::empty(),
		)
		.await;
	assert_eq!(lines(&editor), before);
	assert_eq!(editor.active_document().guides.focus(), None, "nothing is shown as dragged");
}

#[tokio::test]
async fn a_guide_moved_elsewhere_during_a_drag_shows_there_once_the_drag_is_taken_back() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let laid = lines(&editor)[0];

	hover(&mut editor, DVec2::new(400., 200.)).await;
	press(&mut editor, DVec2::new(400., 200.)).await;
	drag_to(&mut editor, DVec2::new(400., 300.)).await;

	// Moved meanwhile, as by a collaborator
	let elsewhere = Guide {
		position: laid.position + 25.,
		..laid
	};
	editor.handle_message(GuideMessage::Place { guide: elsewhere }).await;

	editor.press(Key::Escape, ModifierKeys::empty()).await;
	release(&mut editor, DVec2::new(400., 300.)).await;
	assert_eq!(lines(&editor), vec![elsewhere]);
}

#[tokio::test]
async fn a_guide_deleted_elsewhere_during_a_drag_is_let_go_and_not_made_again() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let laid = lines(&editor)[0];

	hover(&mut editor, DVec2::new(400., 200.)).await;
	press(&mut editor, DVec2::new(400., 200.)).await;
	drag_to(&mut editor, DVec2::new(400., 300.)).await;
	editor.handle_message(GuideMessage::Delete { id: laid.id }).await;
	drag_to(&mut editor, DVec2::new(400., 320.)).await;
	release(&mut editor, DVec2::new(400., 320.)).await;

	assert!(lines(&editor).is_empty());
}

#[tokio::test]
async fn each_change_to_the_guides_is_named_in_the_history_for_what_it_did() {
	let mut editor = editor().await;

	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	assert_eq!(latest_step_name(&editor).as_deref(), Some("Added a Guide"));

	drag(&mut editor, DVec2::new(350., 200.), DVec2::new(350., 260.)).await;
	assert_eq!(latest_step_name(&editor).as_deref(), Some("Moved a Guide"));

	drag(&mut editor, DVec2::new(350., 260.), ON_TOP_RULER).await;
	assert_eq!(latest_step_name(&editor).as_deref(), Some("Deleted a Guide"));

	drag(&mut editor, ON_LEFT_RULER, DVec2::new(250., 300.)).await;
	editor.handle_message(GuideMessage::DeleteAll).await;
	assert_eq!(latest_step_name(&editor).as_deref(), Some("Cleared the Guides"));
}

#[tokio::test]
async fn laying_and_moving_guides_can_be_undone_and_redone() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let laid = lines(&editor);
	drag(&mut editor, DVec2::new(350., 200.), DVec2::new(350., 300.)).await;
	let moved = lines(&editor);
	assert_ne!(laid, moved);

	editor.handle_message(DocumentMessage::Undo).await;
	assert_eq!(lines(&editor), laid);
	editor.handle_message(DocumentMessage::Undo).await;
	assert!(lines(&editor).is_empty());
	editor.handle_message(DocumentMessage::Redo).await;
	assert_eq!(lines(&editor), laid);
	editor.handle_message(DocumentMessage::Redo).await;
	assert_eq!(lines(&editor), moved);
}

#[tokio::test]
async fn clearing_the_guides_can_be_undone() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(500., 300.)).await;
	let laid = lines(&editor);

	editor.handle_message(GuideMessage::DeleteAll).await;
	assert!(lines(&editor).is_empty());
	editor.handle_message(DocumentMessage::Undo).await;
	assert_eq!(lines(&editor), laid);
}

#[tokio::test]
async fn whether_the_document_is_saved_follows_its_guides_through_undo() {
	let mut editor = editor().await;
	editor.active_document_mut().set_save_state(true);

	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	assert!(!editor.active_document().is_saved(), "adding a guide leaves it unsaved");
	editor.handle_message(DocumentMessage::Undo).await;
	assert!(editor.active_document().is_saved(), "undoing back to how it was saved");

	// Saved with a guide, then undone to before it
	editor.handle_message(DocumentMessage::Redo).await;
	editor.active_document_mut().set_save_state(true);
	editor.handle_message(DocumentMessage::Undo).await;
	assert!(!editor.active_document().is_saved());
}

#[tokio::test]
async fn previewing_a_step_from_before_a_guide_was_added_shows_it_gone() {
	let mut editor = editor().await;
	let [top_left, bottom_right] = [at(DVec2::new(200., 200.)), at(DVec2::new(400., 300.))];
	editor.draw_rect(top_left.x, top_left.y, bottom_right.x, bottom_right.y).await;
	editor.active_document_mut().retire_storage_interaction();
	let before_the_guide = editor.active_document().storage().unwrap().session().head_rev().expect("the rectangle's step");

	editor.select_tool(ToolType::Select).await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 500.)).await;
	editor.active_document_mut().retire_storage_interaction();
	let laid = lines(&editor);
	assert_eq!(laid.len(), 1);

	editor.handle_message(DocumentMessage::PreviewHistoryStep { rev: Some(before_the_guide) }).await;
	assert!(lines(&editor).is_empty(), "the previewed step has no guide");
	editor.handle_message(DocumentMessage::PreviewHistoryStep { rev: None }).await;
	assert_eq!(lines(&editor), laid, "and it's back once the preview ends");
}

#[tokio::test]
async fn the_select_tool_picks_up_a_guide_but_not_while_they_are_locked_or_hidden() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let laid = lines(&editor)[0];

	editor.handle_message(GuideMessage::ToggleLocked).await;
	drag(&mut editor, DVec2::new(400., 200.), DVec2::new(400., 260.)).await;
	assert_eq!(lines(&editor), vec![laid], "a locked guide stays put");
	editor.handle_message(GuideMessage::ToggleLocked).await;

	// With every overlay turned off, the guides aren't drawn, so they can't be picked up either
	editor.handle_message(DocumentMessage::SetOverlaysVisibility { visible: false, overlays_type: None }).await;
	drag(&mut editor, DVec2::new(400., 200.), DVec2::new(400., 260.)).await;
	assert_eq!(lines(&editor), vec![laid], "an undrawn guide stays put");
	editor.handle_message(DocumentMessage::SetOverlaysVisibility { visible: true, overlays_type: None }).await;

	drag(&mut editor, DVec2::new(400., 200.), DVec2::new(400., 260.)).await;
	assert!((lines(&editor)[0].position - viewport_to_document(&editor, DVec2::new(0., 260.)).y).abs() < 1e-6);
}

#[tokio::test]
async fn other_tools_draw_over_a_guide_and_pick_it_up_only_with_ctrl_held() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let laid = lines(&editor)[0];

	// A plain press draws, starting right on the guide
	editor.select_tool(ToolType::Rectangle).await;
	drag(&mut editor, DVec2::new(400., 200.), DVec2::new(500., 300.)).await;
	assert_eq!(lines(&editor), vec![laid], "the guide stays put");
	assert!(editor.get_selected_layer().await.is_some(), "the Rectangle tool drew a shape");

	// With Ctrl held, every other tool picks the guide up
	for (tool, to) in [(ToolType::Rectangle, 240.), (ToolType::Pen, 280.), (ToolType::Navigate, 320.)] {
		editor.select_tool(tool).await;
		let from_y = document_to_viewport(&editor, DVec2::new(0., lines(&editor)[0].position)).y;
		drag_holding(&mut editor, DVec2::new(600., from_y), DVec2::new(600., to), ModifierKeys::CONTROL).await;
		let moved = lines(&editor)[0];
		assert_eq!(moved.id, laid.id);
		assert!(
			(moved.position - viewport_to_document(&editor, DVec2::new(0., to)).y).abs() < 1e-6,
			"the {tool:?} tool moves the guide with Ctrl held"
		);
	}

	// New guides still come out of the rulers with any tool and no key held
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(100., 300.)).await;
	assert_eq!(lines(&editor).len(), 2);
}

#[tokio::test]
async fn the_select_tools_cage_takes_a_press_ahead_of_a_guide_lying_along_it() {
	let mut editor = editor().await;
	let [top_left, bottom_right] = [at(DVec2::new(200., 200.)), at(DVec2::new(400., 300.))];
	editor.draw_rect(top_left.x, top_left.y, bottom_right.x, bottom_right.y).await;
	editor.select_tool(ToolType::Select).await;
	let layer = editor.get_selected_layer().await.expect("the rectangle is selected");

	// A guide along the rectangle's top edge, which the selection's cage also lies on
	let guide = Guide {
		id: GuideId(1),
		direction: GuideDirection::Horizontal,
		position: viewport_to_document(&editor, DVec2::new(0., 200.)).y,
	};
	editor.handle_message(GuideMessage::Place { guide }).await;

	// Drawing the overlays lays the cage around the selected rectangle
	editor.handle_message(SelectToolMessage::Overlays { context: OverlayContext::default() }).await;
	drag(&mut editor, DVec2::new(300., 200.), DVec2::new(300., 150.)).await;
	assert_eq!(lines(&editor), vec![guide], "the guide stays put");
	let [min, _] = editor.active_document().metadata().bounding_box_document(layer).expect("its bounds");
	assert!((min.y - viewport_to_document(&editor, DVec2::new(0., 150.)).y).abs() < 1., "the rectangle's top edge was dragged up");
}

#[tokio::test]
async fn a_click_that_finishes_a_transform_over_a_guide_finishes_the_transform() {
	let mut editor = editor().await;
	let [top_left, bottom_right] = [at(DVec2::new(200., 200.)), at(DVec2::new(400., 300.))];
	editor.draw_rect(top_left.x, top_left.y, bottom_right.x, bottom_right.y).await;
	editor.select_tool(ToolType::Select).await;
	let layer = editor.get_selected_layer().await.expect("the rectangle is selected");
	let [start, _] = editor.active_document().metadata().bounding_box_document(layer).expect("its bounds");

	let guide = Guide {
		id: GuideId(1),
		direction: GuideDirection::Horizontal,
		position: viewport_to_document(&editor, DVec2::new(0., 450.)).y,
	};
	editor.handle_message(GuideMessage::Place { guide }).await;

	// Grabbed with G, moved, then clicked right on the guide
	hover(&mut editor, DVec2::new(300., 250.)).await;
	editor.press(Key::KeyG, ModifierKeys::empty()).await;
	hover(&mut editor, DVec2::new(300., 450.)).await;
	press(&mut editor, DVec2::new(300., 450.)).await;
	release(&mut editor, DVec2::new(300., 450.)).await;

	assert_eq!(lines(&editor), vec![guide], "the guide stays put");
	let [end, _] = editor.active_document().metadata().bounding_box_document(layer).expect("its bounds");
	assert!(end.y - start.y > 100., "the grab moved the rectangle down, from {start} to {end}");
}

#[tokio::test]
async fn holding_space_pans_the_view_over_a_guide_instead_of_moving_it() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	let laid = lines(&editor);
	let view_before = editor.active_document().metadata().document_to_viewport;

	hover(&mut editor, DVec2::new(400., 200.)).await;
	editor.key_down(Key::Space, ModifierKeys::empty()).await;
	drag(&mut editor, DVec2::new(400., 200.), DVec2::new(450., 260.)).await;
	editor.key_up(Key::Space, ModifierKeys::empty()).await;

	assert_eq!(lines(&editor), laid, "the guide stays where it was in the document");
	let view_after = editor.active_document().metadata().document_to_viewport;
	assert!((view_after.translation - view_before.translation - DVec2::new(50., 60.)).length() < 1e-6, "the view pans by the drag");
}

#[tokio::test]
async fn a_guide_lands_on_the_grid_lines_that_run_alongside_it() {
	let mut editor = editor().await;
	let state = &mut editor.active_document_mut().snapping_state;
	state.grid_snapping = true;
	state.grid.grid_type = GridType::Rectangular { spacing: DVec2::splat(25.) };

	// Let go a few pixels from a grid line, and away from anything else
	let free = viewport_to_document(&editor, DVec2::new(0., 203.)).y;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 203.)).await;
	let position = lines(&editor)[0].position;
	assert!((position / 25. - (position / 25.).round()).abs() < 1e-9, "the guide at {position} should lie on a grid line");
	assert!((position - free).abs() > 1., "it moved off where it was let go");

	// With grid snapping off it stays where it was let go
	editor.active_document_mut().snapping_state.grid_snapping = false;
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(303., 450.)).await;
	let vertical = lines(&editor)
		.into_iter()
		.find(|guide| guide.direction == GuideDirection::Vertical)
		.expect("the vertical guide")
		.position;
	assert!((vertical - viewport_to_document(&editor, DVec2::new(303., 0.)).x).abs() < 1e-6);
}

#[tokio::test]
async fn a_guide_snaps_to_the_edge_of_a_shape_anywhere_along_it_and_a_shape_snaps_to_a_guide() {
	let mut editor = editor().await;
	let [top_left, bottom_right] = [at(DVec2::new(200., 200.)), at(DVec2::new(400., 300.))];
	editor.draw_rect(top_left.x, top_left.y, bottom_right.x, bottom_right.y).await;
	editor.select_tool(ToolType::Select).await;
	let top_edge = viewport_to_document(&editor, DVec2::new(0., 200.)).y;

	// Let go a few pixels from the shape's top edge, far off to its side
	drag(&mut editor, ON_TOP_RULER, DVec2::new(700., 203.)).await;
	let guide = lines(&editor)[0];
	assert!((guide.position - top_edge).abs() < 1e-6, "the guide at {} should snap to the edge at {top_edge}", guide.position);

	// A vertical guide clear of the shape, then the shape dragged so its right edge comes within a few pixels of it
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(500., 450.)).await;
	let vertical = lines(&editor)
		.into_iter()
		.find(|guide| guide.direction == GuideDirection::Vertical)
		.expect("the vertical guide")
		.position;
	let layer = editor.get_selected_layer().await.expect("the rectangle");
	drag(&mut editor, DVec2::new(300., 250.), DVec2::new(397., 250.)).await;

	let [_, max] = editor.active_document().metadata().bounding_box_document(layer).expect("its bounds");
	assert!((max.x - vertical).abs() < 1e-6, "the shape's right edge at {} should snap to the guide at {vertical}", max.x);

	// Without snapping to guides, the same drag leaves it short of the guide
	editor.handle_message(DocumentMessage::Undo).await;
	editor.active_document_mut().snapping_state.guides = false;
	drag(&mut editor, DVec2::new(300., 250.), DVec2::new(397., 250.)).await;
	let [_, max] = editor.active_document().metadata().bounding_box_document(layer).expect("its bounds");
	assert!((max.x - vertical).abs() > 1., "the shape's right edge at {} should stay off the guide", max.x);
}

#[tokio::test]
async fn the_rulers_mark_where_each_guide_crosses_them() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(500., 300.)).await;

	// Untilted, the left ruler measures Y, which gives a horizontal guide's position, and the top ruler X
	let [top, left] = rulers(&mut editor).await;
	assert_eq!(top.guides.len(), 1);
	assert_eq!(left.guides.len(), 1);
	assert!((left.guides[0].point.1 - 200.).abs() < 1e-6, "a horizontal guide is marked at its height");
	assert!((top.guides[0].point.0 - 500.).abs() < 1e-6, "a vertical guide is marked at its x");
	let resting = left.guides[0].color.clone();

	// Hovering one marks it in full
	hover(&mut editor, DVec2::new(400., 200.)).await;
	let [_, left] = rulers(&mut editor).await;
	assert_ne!(left.guides[0].color, resting);
	assert_eq!(left.guides[0].color, editor.active_document().guides.settings.color);

	// Hidden guides, or all overlays turned off, leave the rulers unmarked
	editor.handle_message(GuideMessage::ToggleVisibility).await;
	assert!(rulers(&mut editor).await.iter().all(|ruler| ruler.guides.is_empty()));
	editor.handle_message(GuideMessage::ToggleVisibility).await;
	editor.handle_message(DocumentMessage::SetOverlaysVisibility { visible: false, overlays_type: None }).await;
	assert!(rulers(&mut editor).await.iter().all(|ruler| ruler.guides.is_empty()));
}

#[tokio::test]
async fn each_guide_is_kept_in_the_document_under_its_own_attribute() {
	let mut editor = editor().await;
	drag(&mut editor, ON_TOP_RULER, DVec2::new(350., 200.)).await;
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(500., 300.)).await;

	let registry = editor.active_document().storage().expect("the document's storage").registry();
	let stored = registry.attributes.live().filter(|(key, _)| key.starts_with(GUIDE_ATTRIBUTE_PREFIX)).count();
	assert_eq!(stored, 2);
	assert_eq!(stored_guides(registry), lines(&editor));
}

#[tokio::test]
async fn what_is_being_dragged_stays_with_the_pointer_as_the_view_scrolls_beneath_it() {
	let mut editor = editor().await;
	let scroll = async |editor: &mut EditorTestUtils| editor.handle_message(NavigationMessage::CanvasPan { delta: DVec2::new(0., 50.) }).await;

	// A guide, scrolled with the pointer held still
	hover(&mut editor, ON_TOP_RULER).await;
	press(&mut editor, ON_TOP_RULER).await;
	drag_to(&mut editor, DVec2::new(300., 200.)).await;
	scroll(&mut editor).await;
	release(&mut editor, DVec2::new(300., 200.)).await;
	let expected = viewport_to_document(&editor, DVec2::new(300., 200.)).y;
	assert!(
		(lines(&editor)[0].position - expected).abs() < 1e-6,
		"{} should follow the pointer to {expected}",
		lines(&editor)[0].position
	);

	// The zero coordinate of the rulers, likewise
	hover(&mut editor, ON_RULER_CORNER).await;
	press(&mut editor, ON_RULER_CORNER).await;
	drag_to(&mut editor, DVec2::new(250., 340.)).await;
	scroll(&mut editor).await;
	release(&mut editor, DVec2::new(250., 340.)).await;
	let expected = viewport_to_document(&editor, DVec2::new(250., 340.));
	assert!((ruler_origin(&editor) - expected).length() < 1e-6, "{} should follow the pointer to {expected}", ruler_origin(&editor));
}

#[tokio::test]
async fn dragging_out_of_the_rulers_corner_moves_their_zero_coordinate_until_a_click_there_resets_it() {
	let mut editor = editor().await;

	// Off both of the document's axes, which cross at the middle of the viewport
	let dropped = DVec2::new(250., 340.);
	drag(&mut editor, ON_RULER_CORNER, dropped).await;
	let expected = viewport_to_document(&editor, dropped);
	assert!((ruler_origin(&editor) - expected).length() < 1e-6, "{} should be {expected}", ruler_origin(&editor));

	// The rulers measure from it, and say it's moved
	let sent = editor.handle_message(DocumentMessage::RenderRulers).await;
	let (origin, sent_rulers) = sent
		.into_iter()
		.find_map(|message| match message {
			FrontendMessage::UpdateDocumentRulers { origin, rulers, .. } => Some((DVec2::from(origin), rulers)),
			_ => None,
		})
		.expect("the rulers are sent");
	assert!(sent_rulers.iter().all(|ruler| ruler.origin_moved));
	assert!((origin - dropped).length() < 1e-6, "the zero coordinate of the rulers is at {origin}");

	// Dragged out of the corner and back over the rulers, it stays put
	drag(&mut editor, ON_RULER_CORNER, ON_TOP_RULER).await;
	assert!((ruler_origin(&editor) - expected).length() < 1e-6);

	// A click in the corner, even one that strays within the drag threshold, resets it
	hover(&mut editor, ON_RULER_CORNER).await;
	press(&mut editor, ON_RULER_CORNER).await;
	drag_to(&mut editor, ON_RULER_CORNER + DVec2::new(0.5, 0.5)).await;
	release(&mut editor, ON_RULER_CORNER + DVec2::new(0.5, 0.5)).await;
	assert_eq!(ruler_origin(&editor), DVec2::ZERO);
	assert!(rulers(&mut editor).await.iter().all(|ruler| !ruler.origin_moved));
}

#[tokio::test]
async fn only_the_ruler_measuring_an_axis_the_origin_moved_along_is_marked_as_moved() {
	let mut editor = editor().await;
	editor.handle_message(DocumentMessage::SetRulerOrigin { origin: DVec2::new(40., 0.) }).await;
	let moved = |rulers: [FrontendRuler; 2]| rulers.map(|ruler| ruler.origin_moved);
	assert_eq!(moved(rulers(&mut editor).await), [true, false], "the top ruler measures X");

	// Tilted a quarter turn, the top ruler measures Y instead
	editor.handle_message(NavigationMessage::CanvasTiltSet { angle_radians: 90_f64.to_radians() }).await;
	assert_eq!(moved(rulers(&mut editor).await), [false, true]);
}

#[tokio::test]
async fn escape_or_letting_go_over_the_rulers_leaves_their_zero_coordinate_where_it_was() {
	let mut editor = editor().await;

	hover(&mut editor, ON_RULER_CORNER).await;
	press(&mut editor, ON_RULER_CORNER).await;
	drag_to(&mut editor, DVec2::new(250., 300.)).await;
	editor.press(Key::Escape, ModifierKeys::empty()).await;
	release(&mut editor, DVec2::new(250., 300.)).await;
	assert_eq!(ruler_origin(&editor), DVec2::ZERO);

	drag(&mut editor, ON_RULER_CORNER, ON_TOP_RULER).await;
	assert_eq!(ruler_origin(&editor), DVec2::ZERO);
}

#[tokio::test]
async fn the_rulers_zero_coordinate_snaps_to_a_shapes_corner_and_to_guides_unless_snapping_is_off() {
	let mut editor = editor().await;
	let [top_left, bottom_right] = [at(DVec2::new(200., 200.)), at(DVec2::new(400., 300.))];
	editor.draw_rect(top_left.x, top_left.y, bottom_right.x, bottom_right.y).await;
	editor.select_tool(ToolType::Select).await;
	let shape_corner = viewport_to_document(&editor, DVec2::new(200., 200.));

	// Let go a few pixels from the shape's top left corner
	drag(&mut editor, ON_RULER_CORNER, DVec2::new(203., 197.)).await;
	assert!((ruler_origin(&editor) - shape_corner).length() < 1e-6, "{} should snap to {shape_corner}", ruler_origin(&editor));

	// Let go a few pixels from a vertical guide, clear of the shape
	drag(&mut editor, ON_LEFT_RULER, DVec2::new(500., 450.)).await;
	let guide = lines(&editor)[0].position;
	drag(&mut editor, ON_RULER_CORNER, DVec2::new(503., 450.)).await;
	assert!((ruler_origin(&editor).x - guide).abs() < 1e-6, "{} should snap to the guide at {guide}", ruler_origin(&editor).x);

	editor.active_document_mut().snapping_state.snapping_enabled = false;
	drag(&mut editor, ON_RULER_CORNER, DVec2::new(203., 197.)).await;
	let free = viewport_to_document(&editor, DVec2::new(203., 197.));
	assert!((ruler_origin(&editor) - free).length() < 1e-6, "with snapping off it lands where it's let go");
}
