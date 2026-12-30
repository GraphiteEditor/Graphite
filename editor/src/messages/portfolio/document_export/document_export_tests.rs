use super::utility_types::{ExportConfig, ExportFrames};
use crate::application::Platform;
use crate::messages::frontend::utility_types::{ExportBounds, FileType};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::node_graph::document_node_definitions::{DefinitionIdentifier, resolve_proto_node_type};
use crate::messages::portfolio::document::utility_types::network_interface::InputConnector;
use crate::test_utils::test_prelude::*;
use graph_craft::document::value::TaggedValue;
use graph_craft::document::{NodeId, NodeInput};
use graphene_std::animation::animation_time;
use graphene_std::graphic_nodes::graphic::write_attribute;
use graphene_std::list::ATTR_DIMENSIONS;
use graphene_std::math_nodes::numbers_to_vec_2;
use graphene_std::vector::generator_nodes::rectangle;
use std::path::{Path, PathBuf};

/// An editor with a rectangle that is as many units wide as the animation is seconds in.
async fn animated_editor() -> EditorTestUtils {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	editor.draw_rect(0., 0., 100., 100.).await;

	let interface = &mut editor.active_document_mut().network_interface;
	let rectangle_reference = Some(DefinitionIdentifier::ProtoNode(rectangle::IDENTIFIER));
	let nodes = &interface.document_network().nodes;
	let rectangle_node = nodes.keys().copied().find(|node_id| interface.reference(node_id, &[]) == rectangle_reference).unwrap();

	let time_node = NodeId::new();
	let template = resolve_proto_node_type(animation_time::IDENTIFIER).unwrap().default_node_template();
	interface.insert_node(time_node, template, &[]);
	interface.set_input(&InputConnector::node(rectangle_node, rectangle::WidthInput), NodeInput::node(time_node, 0), &[]);

	editor.eval_graph_until_finished().await.expect("the graph evaluates");
	editor
}

fn submit(editor: &mut EditorTestUtils, file_type: FileType, frames: ExportFrames) -> Vec<FrontendMessage> {
	let config = ExportConfig {
		name: "Art/Work".to_string(),
		file_type,
		scale_factor: 1.,
		frames,
		..Default::default()
	};
	editor.dispatch(DocumentExportMessage::Submit { config })
}

/// Runs the graph once and applies what it sends back.
async fn step(editor: &mut EditorTestUtils) -> Vec<FrontendMessage> {
	editor.runtime.update();
	editor.runtime.run().await;
	editor.dispatch(Message::Wake)
}

async fn run_until(editor: &mut EditorTestUtils, wanted: impl Fn(&FrontendMessage) -> bool) -> FrontendMessage {
	for _ in 0..100 {
		if let Some(message) = step(editor).await.into_iter().find(&wanted) {
			return message;
		}
	}
	panic!("the export never finished");
}

/// Answers an export's request for a folder, giving the name it asked for.
fn choose_folder(editor: &mut EditorTestUtils, submitted: Vec<FrontendMessage>, folder: Option<&str>) -> String {
	let requested = submitted.into_iter().find_map(|message| match message {
		FrontendMessage::TriggerChooseExportFolder { export_id, name, .. } => Some((export_id, name)),
		_ => None,
	});
	let (id, name) = requested.expect("the export should ask for a folder");
	let result = Ok(folder.map(PathBuf::from));
	editor.dispatch(DocumentExportMessage::FolderCreated { id, result });
	name
}

/// Runs an export until this many frames are written, giving the path and contents of each.
async fn written_frames(editor: &mut EditorTestUtils, count: usize) -> Vec<(PathBuf, Vec<u8>)> {
	let mut frames = Vec::new();
	while frames.len() < count {
		match run_until(editor, |message| matches!(message, FrontendMessage::TriggerWriteExportFrame { .. })).await {
			FrontendMessage::TriggerWriteExportFrame { path, content, .. } => frames.push((path, content.into_vec())),
			_ => unreachable!(),
		}
	}
	frames
}

async fn exported_file(editor: &mut EditorTestUtils) -> (String, Vec<u8>) {
	match run_until(editor, |message| matches!(message, FrontendMessage::TriggerSaveFile { .. })).await {
		FrontendMessage::TriggerSaveFile { name, content, .. } => (name, content.into_vec()),
		_ => unreachable!(),
	}
}

fn svg_width(svg: &[u8]) -> f64 {
	let svg = std::str::from_utf8(svg).expect("the export should be SVG text");
	let width = svg.split_once(" width=\"").and_then(|(_, rest)| rest.split_once('"')).unwrap().0;
	width.parse().unwrap()
}

fn status_bar_text(editor: &EditorTestUtils) -> Vec<String> {
	let layout = editor.editor.dispatcher.message_handlers.layout_message_handler.layout(LayoutTarget::StatusBarInfo);
	let labels = layout.iter().filter_map(|widget_instance| match &*widget_instance.widget {
		Widget::TextLabel(label) => Some(label.value.clone()),
		_ => None,
	});
	labels.collect()
}

#[test]
fn a_sequence_covers_its_duration_in_whole_frames_without_the_one_at_its_end() {
	let frames = ExportFrames::sequence(2., 1., 24.);
	assert_eq!((frames.count(), frames.time(0)), (24, 2.));
	assert!((frames.last_time() - (2. + 23. / 24.)).abs() < 1e-9);

	// Rounding keeps imprecise products from adding a frame
	assert_eq!(ExportFrames::sequence(0., 0.1, 30.).count(), 3);
	assert_eq!(ExportFrames::sequence(0., 0., 30.).count(), 1);

	let numbers = |count: f64| [0, 1].map(|frame| ExportFrames::sequence(0., count, 1.).file_number(frame));
	assert_eq!(numbers(10.), ["0", "1"]);
	assert_eq!(numbers(11.), ["00", "01"]);
	assert_eq!(numbers(1000.), ["000", "001"]);
}

#[test]
fn the_real_time_runs_alongside_the_animation() {
	let timing = ExportFrames::sequence(1., 2., 4.).timing(2);
	assert_eq!((timing.time, timing.animation_time.as_millis()), (1500., 1500));
}

#[tokio::test]
async fn a_still_is_sized_for_the_moment_exported_rather_than_the_one_on_the_canvas() {
	let mut editor = animated_editor().await;

	submit(&mut editor, FileType::Svg, ExportFrames::still(100.));
	let early = svg_width(&exported_file(&mut editor).await.1);
	submit(&mut editor, FileType::Svg, ExportFrames::still(400.));
	let late = svg_width(&exported_file(&mut editor).await.1);

	assert!((late - early - 300.).abs() < 1.5, "{early} units wide after 100 seconds and {late} after 400");
}

#[tokio::test]
async fn a_single_frame_is_a_file_without_a_number() {
	let mut editor = animated_editor().await;

	// A duration that rounds to one frame is no different from none
	for frames in [ExportFrames::still(100.), ExportFrames::sequence(100., 0.01, 30.)] {
		let config = ExportConfig {
			name: "Art".to_string(),
			file_type: FileType::Svg,
			scale_factor: 1.,
			frames,
			..Default::default()
		};
		editor.dispatch(DocumentExportMessage::Submit { config });
		assert_eq!(exported_file(&mut editor).await.0, "Art.svg");
	}
}

#[tokio::test]
async fn an_animation_exports_each_frame_at_the_size_that_fits_them_all() {
	let mut editor = animated_editor().await;

	submit(&mut editor, FileType::Svg, ExportFrames::still(300.));
	let widest = svg_width(&exported_file(&mut editor).await.1);

	let submitted = submit(&mut editor, FileType::Svg, ExportFrames::sequence(100., 300., 0.01));
	assert_eq!(choose_folder(&mut editor, submitted, Some("folder")), "Art_Work");
	let files = written_frames(&mut editor, 3).await;

	let paths: Vec<_> = files.iter().map(|(path, _)| path.clone()).collect();
	assert_eq!(paths, ["Art_Work_0.svg", "Art_Work_1.svg", "Art_Work_2.svg"].map(|name| Path::new("folder").join(name)));
	assert!(editor.portfolio_message_handler().document_export.progress().next().is_none(), "the export should be over");
	assert!(files.iter().all(|(_, svg)| (svg_width(svg) - widest).abs() < 1.5), "every frame should be as wide as the widest");
	assert!(files[0].1 != files[1].1 && files[1].1 != files[2].1, "each frame should show its own moment");
}

/// Exports three frames of an artboard, giving the width of each and how many renders they took.
async fn exported_artboard_widths(editor: &mut EditorTestUtils, artboard: NodeId) -> (Vec<f64>, usize) {
	let config = ExportConfig {
		file_type: FileType::Svg,
		scale_factor: 1.,
		bounds: ExportBounds::Artboard(LayerNodeIdentifier::new_unchecked(artboard)),
		frames: ExportFrames::sequence(100., 300., 0.01),
		..Default::default()
	};
	let submitted = editor.dispatch(DocumentExportMessage::Submit { config });
	choose_folder(editor, submitted, Some("folder"));

	let (mut widths, mut renders) = (Vec::new(), 0);
	while widths.len() < 3 {
		assert!(renders < 100, "the export never finished");
		renders += 1;
		widths.extend(step(editor).await.into_iter().filter_map(|message| match message {
			FrontendMessage::TriggerWriteExportFrame { content, .. } => Some(svg_width(&content)),
			_ => None,
		}));
	}
	(widths, renders)
}

#[tokio::test]
async fn an_artboard_exports_each_frame_at_its_size_at_that_moment() {
	let mut editor = EditorTestUtils::create();
	editor.new_document().await;
	let artboard = NodeId::new();
	let new_artboard = GraphOperationMessage::NewArtboard {
		id: artboard,
		location: DVec2::ZERO,
		dimensions: DVec2::splat(50.),
		background: Color::WHITE,
		clip: true,
	};
	editor.handle_message(new_artboard).await;

	// A node after the artboard makes it as many units wide and tall as the animation is seconds in
	let interface = &mut editor.active_document_mut().network_interface;
	let mut insert = |identifier| {
		let node_id = NodeId::new();
		interface.insert_node(node_id, resolve_proto_node_type(identifier).unwrap().default_node_template(), &[]);
		node_id
	};
	let (time_node, size_node, resize_node) = (insert(animation_time::IDENTIFIER), insert(numbers_to_vec_2::IDENTIFIER), insert(write_attribute::IDENTIFIER));
	interface.set_input(&InputConnector::node(size_node, numbers_to_vec_2::XInput), NodeInput::node(time_node, 0), &[]);
	interface.set_input(&InputConnector::node(size_node, numbers_to_vec_2::YInput), NodeInput::node(time_node, 0), &[]);
	let name = NodeInput::value(TaggedValue::String(ATTR_DIMENSIONS.to_string()), false);
	interface.set_input(&InputConnector::node(resize_node, write_attribute::NameInput), name, &[]);
	interface.set_input(&InputConnector::node(resize_node, write_attribute::ValueInput), NodeInput::node(size_node, 0), &[]);
	editor.eval_graph_until_finished().await.expect("the graph evaluates");

	// An artboard that stays as it is takes one render for each frame, whatever else in the document changes
	assert_eq!(exported_artboard_widths(&mut editor, artboard).await, (vec![50.; 3], 3));

	let interface = &mut editor.active_document_mut().network_interface;
	interface.set_input(&InputConnector::node(resize_node, write_attribute::ContentInput), NodeInput::node(artboard, 0), &[]);
	interface.set_input(&InputConnector::Export(0), NodeInput::node(resize_node, 0), &[]);
	editor.eval_graph_until_finished().await.expect("the graph evaluates");
	assert_eq!(exported_artboard_widths(&mut editor, artboard).await, (vec![100., 200., 300.], 6));
}

#[tokio::test]
async fn an_animation_on_web_is_a_zip_archive_of_its_frames() {
	let mut editor = animated_editor().await;
	editor.editor.dispatcher.environment.platform = Platform::Web;

	submit(&mut editor, FileType::Png, ExportFrames::sequence(10., 3., 1.));
	let (name, content) = exported_file(&mut editor).await;
	assert_eq!(name, "Art_Work.zip");

	let mut archive = zip::ZipArchive::new(std::io::Cursor::new(content)).expect("the file should be a zip archive");
	let mut names: Vec<_> = archive.file_names().map(|name| name.unwrap().into_owned()).collect();
	names.sort();
	assert_eq!(names, ["Art_Work_0.png", "Art_Work_1.png", "Art_Work_2.png"]);

	let mut frame = Vec::new();
	std::io::Read::read_to_end(&mut archive.by_index(0).unwrap(), &mut frame).unwrap();
	assert!(frame.starts_with(b"\x89PNG"));
}

#[tokio::test]
async fn an_animation_stopped_early_on_web_keeps_the_frames_rendered_so_far() {
	let mut editor = animated_editor().await;
	editor.editor.dispatcher.environment.platform = Platform::Web;
	let saved = |messages: Vec<FrontendMessage>| {
		messages.into_iter().find_map(|message| match message {
			FrontendMessage::TriggerSaveFile { name, content, .. } => Some((name, content.into_vec())),
			_ => None,
		})
	};

	for (label, frames) in [
		("Measuring Frame 3 of 4", vec![]),
		("Exporting Frame 2 of 4", vec!["Art_Work_0.svg"]),
		("Exporting Frame 3 of 4", vec!["Art_Work_0.svg", "Art_Work_1.svg"]),
	] {
		submit(&mut editor, FileType::Svg, ExportFrames::sequence(10., 4., 1.));
		let progress = |editor: &EditorTestUtils| editor.portfolio_message_handler().document_export.progress().next().expect("the export is in progress");
		while progress(&editor).label != label {
			step(&mut editor).await;
		}

		let id = progress(&editor).id;
		let archive = saved(editor.dispatch(DocumentExportMessage::StopEarly { id }));
		assert_eq!(archive.is_some(), !frames.is_empty(), "{label}");
		let Some((name, content)) = archive else { continue };
		assert_eq!(name, "Art_Work.zip");
		let archive = zip::ZipArchive::new(std::io::Cursor::new(content)).expect("the file should be a zip archive");
		let mut names: Vec<_> = archive.file_names().map(|name| name.unwrap().into_owned()).collect();
		names.sort();
		assert_eq!(names, frames);
	}
}

#[tokio::test]
async fn an_animation_keeps_exporting_the_document_as_it_was() {
	let mut editor = animated_editor().await;
	let layer = editor.active_document().metadata().all_layers().next().unwrap().to_node();

	let submitted = submit(&mut editor, FileType::Svg, ExportFrames::sequence(10., 3., 1.));
	choose_folder(&mut editor, submitted, Some("folder"));
	step(&mut editor).await;
	editor.active_document_mut().network_interface.set_visibility(&layer, &[], false);
	editor.dispatch(NodeGraphMessage::RunDocumentGraph);

	let files = written_frames(&mut editor, 3).await;
	assert!(
		files.iter().all(|(_, svg)| String::from_utf8_lossy(svg).contains("<path")),
		"a layer hidden during the export should stay in it"
	);
}

#[tokio::test]
async fn an_animation_shows_its_progress_until_stopped() {
	let mut editor = animated_editor().await;
	let submitted = submit(&mut editor, FileType::Svg, ExportFrames::sequence(10., 4., 1.));
	assert!(
		editor.portfolio_message_handler().document_export.progress().next().is_none(),
		"nothing is underway until a folder is chosen"
	);
	choose_folder(&mut editor, submitted, Some("folder"));
	assert!(status_bar_text(&editor).contains(&"Measuring Frame 1 of 4".to_string()));

	for _ in 0..5 {
		step(&mut editor).await;
	}
	assert!(status_bar_text(&editor).contains(&"Exporting Frame 2 of 4".to_string()), "{:?}", status_bar_text(&editor));

	let progress = editor.portfolio_message_handler().document_export.progress().next().expect("the export is in progress");
	assert_eq!(progress.fraction, 5. / 8., "measuring and exporting should share the bar");
	editor.dispatch(DocumentExportMessage::StopEarly { id: progress.id });
	assert!(!status_bar_text(&editor).iter().any(|text| text.contains("Frame")));
	for _ in 0..5 {
		let messages = step(&mut editor).await;
		assert!(
			!messages.iter().any(|message| matches!(message, FrontendMessage::TriggerWriteExportFrame { .. })),
			"a stopped export went on"
		);
	}
}

#[tokio::test]
async fn an_animation_without_a_folder_or_with_one_that_cannot_be_written_to_ends() {
	let mut editor = animated_editor().await;
	let frames = ExportFrames::sequence(10., 3., 1.);

	let submitted = submit(&mut editor, FileType::Svg, frames);
	choose_folder(&mut editor, submitted, None);
	for _ in 0..5 {
		assert!(!step(&mut editor).await.iter().any(|message| matches!(message, FrontendMessage::TriggerWriteExportFrame { .. })));
	}

	let submitted = submit(&mut editor, FileType::Svg, frames);
	choose_folder(&mut editor, submitted, Some("folder"));
	written_frames(&mut editor, 1).await;
	let id = editor.portfolio_message_handler().document_export.progress().next().expect("the export is in progress").id;
	let messages = editor.dispatch(DocumentExportMessage::FrameWriteFailed {
		id,
		error: "The disk is full".to_string(),
	});
	assert!(
		messages.iter().any(|message| matches!(message, FrontendMessage::DisplayDialog { .. })),
		"the failure should be reported"
	);
	assert!(editor.portfolio_message_handler().document_export.progress().next().is_none());
}

#[tokio::test]
async fn closing_a_document_gives_up_on_its_animation() {
	for closes_all in [false, true] {
		let mut editor = animated_editor().await;
		let submitted = submit(&mut editor, FileType::Svg, ExportFrames::sequence(10., 4., 1.));
		choose_folder(&mut editor, submitted, Some("folder"));
		step(&mut editor).await;

		let document_id = editor.portfolio_message_handler().active_document_id.unwrap();
		editor.dispatch(match closes_all {
			true => PortfolioMessage::DestroyAllDocuments,
			false => PortfolioMessage::CloseDocument { document_id },
		});
		assert!(editor.portfolio_message_handler().document_export.progress().next().is_none(), "closing all: {closes_all}");
	}
}
