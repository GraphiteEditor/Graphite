use super::utility_types::{ExportConfig, ExportProgress};
use crate::application::Environment;
use crate::consts::MAX_EXPORT_SIZE_IN_MEMORY;
use crate::messages::frontend::utility_types::{ExportBounds, FileType};
use crate::messages::portfolio::document::node_graph::document_node_definitions::{ARTBOARD_DIMENSIONS_INPUT_INDEX, ARTBOARD_LOCATION_INPUT_INDEX};
use crate::messages::portfolio::document::utility_types::document_metadata::LayerNodeIdentifier;
use crate::messages::portfolio::document::utility_types::network_interface::{FlowType, NodeNetworkInterface};
use crate::messages::portfolio::file_bundle::{sanitize_filename_stem, zip_file, zip_file_filter};
use crate::messages::prelude::*;
use crate::node_graph_executor::NodeGraphExecutor;
use glam::{DAffine2, DVec2, UVec2};
use graph_craft::document::value::{RenderOutputType, TaggedValue};
use graph_craft::document::{DocumentNodeImplementation, NodeId, NodeNetwork};
use graphene_std::ContextFeature;
use graphene_std::application_io::{ExportFormat, ExportMetadata, RenderConfig};
use graphene_std::math::quad::Quad;
use graphene_std::registry::NODE_METADATA;
use graphene_std::renderer::RenderMetadata;
use graphene_std::transform::Footprint;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(ExtractField)]
pub struct DocumentExportMessageContext<'a> {
	pub active_document: Option<(DocumentId, &'a DocumentMessageHandler)>,
	pub executor: &'a mut NodeGraphExecutor,
	pub environment: Environment,
}

/// Carries out exports one frame at a time, so the canvas keeps up between frames and an export can be canceled.
#[derive(Debug, Default, ExtractField)]
pub struct DocumentExportMessageHandler {
	/// The exports in progress, by the ID the executor gave each, which puts the oldest first.
	exports: BTreeMap<u64, DocumentExport>,
}

#[derive(Debug)]
struct DocumentExport {
	document_id: DocumentId,
	/// The folder of the document's own file, if it has one.
	folder: Option<PathBuf>,
	config: ExportConfig,
	sizing: Sizing,
	stage: Stage,
	/// The frame being rendered for the current stage.
	frame: u32,
	destination: Destination,
}

/// How the size of each frame is found. The canvas may show another moment, so its bounds only serve for what never changes.
#[derive(Debug)]
enum Sizing {
	Constant,
	/// Every frame is measured before any is rendered, to give them all the size that fits the artwork at its largest.
	FitsEveryFrame(MeasuredDocument),
	/// Each frame is measured just before it's rendered, to have the size its artboard has at that moment.
	FollowsArtboard(MeasuredDocument),
}

/// The document as it was when exported, given the bounds of the latest frame evaluated.
type MeasuredDocument = Box<DocumentMessageHandler>;

/// Where the finished files go.
#[derive(Debug)]
enum Destination {
	/// Kept until they are all given to the user together.
	Memory { files: Vec<Vec<u8>>, size: usize },
	/// Written to a folder as each is finished, once the user has picked where to make it.
	Folder(Option<PathBuf>),
}

#[derive(Debug)]
enum Stage {
	/// Holds the area of the frames measured so far, or of only the last one if each has its own.
	Measuring(Option<[DVec2; 2]>),
	Rendering(Box<RenderConfig>),
}

#[message_handler_data]
impl MessageHandler<DocumentExportMessage, DocumentExportMessageContext<'_>> for DocumentExportMessageHandler {
	fn process_message(&mut self, message: DocumentExportMessage, responses: &mut VecDeque<Message>, context: DocumentExportMessageContext) {
		let DocumentExportMessageContext {
			active_document,
			executor,
			environment,
		} = context;

		match message {
			DocumentExportMessage::Submit { config } => {
				// Another window may have closed the document while the dialog was open
				let Some((document_id, document)) = active_document else { return };

				let submitted = DocumentExport::new(document_id, document, config).and_then(|export| Ok((executor.compile_document_export(document)?, export)));
				match submitted {
					Ok((id, export)) => {
						// The frames can add up to more than fits in memory, so on desktop the folder is chosen ahead of the first one
						if environment.is_desktop() && export.config.frames.count() > 1 {
							responses.add(FrontendMessage::TriggerChooseExportFolder {
								export_id: id,
								name: export.sequence_name(),
								folder: export.folder.clone(),
							});
							let destination = Destination::Folder(None);
							self.exports.insert(id, DocumentExport { destination, ..export });
							return;
						}

						self.exports.insert(id, export);
						self.render_frame(id, executor, responses);
					}
					Err(description) => report_failure(description, responses),
				}
			}
			DocumentExportMessage::FrameRendered { id, output } => {
				let Some(export) = self.exports.get_mut(&id) else { return };

				match (output, &export.stage) {
					(Ok(output), Stage::Measuring(_)) => match export.measure_frame(output.metadata) {
						Ok(()) => self.render_frame(id, executor, responses),
						Err(description) => self.fail(id, description, executor, responses),
					},
					// Encoding a large image is slow, so on desktop this keeps it off the main thread
					(Ok(output), Stage::Rendering(_)) => {
						let file_type = export.config.file_type;
						responses.add(async move {
							let content = file_contents(file_type, output.data);
							DocumentExportMessage::FrameEncoded { id, content }.into()
						});
					}
					(Err(description), _) => self.fail(id, description, executor, responses),
				}
			}
			DocumentExportMessage::FrameEncoded { id, content } => {
				let size_in_memory = self.exports.values().map(DocumentExport::size_in_memory).sum();
				let Some(export) = self.exports.get_mut(&id) else { return };

				match content.and_then(|content| export.store_frame(id, content, size_in_memory, responses)) {
					Ok(()) if export.frame == export.config.frames.count() => {
						if let Some(export) = self.remove(id, executor, responses) {
							export.save(responses);
						}
					}
					Ok(()) => self.render_frame(id, executor, responses),
					Err(description) => self.fail(id, description, executor, responses),
				}
			}
			DocumentExportMessage::FolderCreated { id, result } => {
				let Some(export) = self.exports.get_mut(&id) else { return };

				match result {
					Ok(Some(folder)) => {
						export.destination = Destination::Folder(Some(folder));
						self.render_frame(id, executor, responses);
					}
					Ok(None) => {
						self.remove(id, executor, responses);
					}
					Err(description) => self.fail(id, description, executor, responses),
				}
			}
			DocumentExportMessage::FrameWriteFailed { id, error } => {
				// The export is already over if this was its last frame
				self.fail(id, error, executor, responses);
			}
			DocumentExportMessage::StopEarly { id } => {
				if let Some(export) = self.remove(id, executor, responses) {
					export.save(responses);
				}
			}
			DocumentExportMessage::DocumentClosed { document_id } => {
				// A still already being rendered is left to finish
				let given_up = |export: &DocumentExport| export.document_id == document_id && !(export.config.frames.count() == 1 && matches!(export.stage, Stage::Rendering(_)));
				let ids: Vec<_> = self.exports.iter().filter(|(_, export)| given_up(export)).map(|(&id, _)| id).collect();
				for id in ids {
					self.remove(id, executor, responses);
				}
			}
		}
	}

	advertise_actions!(DocumentExportMessageDiscriminant;);
}

impl DocumentExportMessageHandler {
	/// The progress of each export with several frames, oldest first.
	pub fn progress(&self) -> impl Iterator<Item = ExportProgress> + '_ {
		let is_underway = |export: &DocumentExport| export.config.frames.count() > 1 && !matches!(export.destination, Destination::Folder(None));
		self.exports.iter().filter(move |(_, export)| is_underway(export)).map(|(&id, export)| export.progress(id))
	}

	/// Asks for the render an export needs next.
	fn render_frame(&mut self, id: u64, executor: &mut NodeGraphExecutor, responses: &mut VecDeque<Message>) {
		let Some(export) = self.exports.get(&id) else { return };

		if let Err(description) = executor.render_export(id, export.render_config()) {
			self.fail(id, description, executor, responses);
			return;
		}

		#[cfg(not(target_family = "wasm"))]
		responses.add(FrontendMessage::WakeNodeRuntime);
		responses.add(PortfolioMessage::RequestStatusBarInfoLayout);
	}

	fn fail(&mut self, id: u64, description: String, executor: &mut NodeGraphExecutor, responses: &mut VecDeque<Message>) {
		self.remove(id, executor, responses);
		report_failure(description, responses);
	}

	fn remove(&mut self, id: u64, executor: &mut NodeGraphExecutor, responses: &mut VecDeque<Message>) -> Option<DocumentExport> {
		let export = self.exports.remove(&id)?;
		executor.release_export(id);
		responses.add(PortfolioMessage::RequestStatusBarInfoLayout);

		Some(export)
	}
}

impl DocumentExport {
	fn new(document_id: DocumentId, document: &DocumentMessageHandler, config: ExportConfig) -> Result<Self, String> {
		let network_interface = &document.network_interface;
		let fixed_bounds = match config.bounds {
			ExportBounds::Artboard(artboard) => fixed_artboard_bounds(network_interface, artboard),
			ExportBounds::AllArtwork | ExportBounds::AllArtboards | ExportBounds::Selection => None,
		};

		let (sizing, stage) = if fixed_bounds.is_none() && changes_over_time(network_interface.document_network()) {
			let document = Box::new(document.clone());
			let sizing = match config.bounds {
				ExportBounds::Artboard(_) => Sizing::FollowsArtboard(document),
				ExportBounds::AllArtwork | ExportBounds::AllArtboards | ExportBounds::Selection => Sizing::FitsEveryFrame(document),
			};
			(sizing, Stage::Measuring(None))
		} else {
			let bounds = fixed_bounds.or_else(|| export_bounds(network_interface, config.bounds));
			(Sizing::Constant, Stage::Rendering(Box::new(sized_render_config(document, &config, bounds)?)))
		};

		Ok(Self {
			document_id,
			folder: document.path.as_ref().and_then(|path| path.parent()).map(|parent| parent.to_path_buf()),
			config,
			sizing,
			stage,
			frame: 0,
			destination: Destination::Memory { files: Vec::new(), size: 0 },
		})
	}

	fn progress(&self, id: u64) -> ExportProgress {
		let count = self.config.frames.count();
		let stage_fraction = self.frame as f64 / count as f64;
		let (action, fraction) = match (&self.sizing, &self.stage) {
			(Sizing::FitsEveryFrame(_), Stage::Measuring(_)) => ("Measuring", stage_fraction / 2.),
			(Sizing::FitsEveryFrame(_), Stage::Rendering(_)) => ("Exporting", 0.5 + stage_fraction / 2.),
			(Sizing::Constant | Sizing::FollowsArtboard(_), _) => ("Exporting", stage_fraction),
		};

		ExportProgress {
			id,
			name: self.name(),
			label: format!("{action} Frame {} of {count}", self.frame + 1),
			fraction,
		}
	}

	/// The render of the current frame.
	fn render_config(&self) -> RenderConfig {
		let render_config = match &self.stage {
			// The bounds of the layers don't depend on how many pixels are rendered
			Stage::Measuring(_) => RenderConfig {
				viewport: Footprint {
					resolution: UVec2::ONE,
					transform: DAffine2::IDENTITY,
					..Default::default()
				},
				scale: 1.,
				export_format: ExportFormat::Raster,
				for_export: true,
				..Default::default()
			},
			Stage::Rendering(render_config) => (**render_config).clone(),
		};

		RenderConfig {
			time: self.config.frames.timing(self.frame),
			..render_config
		}
	}

	/// Measures the current frame, then moves on to the next frame to measure or the first one that can be rendered.
	fn measure_frame(&mut self, metadata: RenderMetadata) -> Result<(), String> {
		let Stage::Measuring(earlier_bounds) = self.stage else { return Ok(()) };
		let (document, fits_every_frame) = match &mut self.sizing {
			Sizing::FitsEveryFrame(document) => (document, true),
			Sizing::FollowsArtboard(document) => (document, false),
			Sizing::Constant => return Ok(()),
		};

		document.network_interface.load_bounds_from_document_render(metadata);
		let frame_bounds = export_bounds(&document.network_interface, self.config.bounds);
		// An artboard that's gone for a moment leaves its frame empty at the size it last had
		let bounds = match fits_every_frame {
			true => [earlier_bounds, frame_bounds].into_iter().flatten().reduce(Quad::combine_bounds),
			false => frame_bounds.or(earlier_bounds),
		};

		if fits_every_frame {
			self.frame += 1;
			if self.frame < self.config.frames.count() {
				self.stage = Stage::Measuring(bounds);
				return Ok(());
			}
			self.frame = 0;
		}

		self.stage = Stage::Rendering(Box::new(sized_render_config(document, &self.config, bounds)?));
		Ok(())
	}

	fn size_in_memory(&self) -> usize {
		match &self.destination {
			Destination::Memory { size, .. } => *size,
			Destination::Folder(_) => 0,
		}
	}

	/// Puts the current frame's file where it goes and moves on to the next, given the size of what every export holds in memory.
	fn store_frame(&mut self, id: u64, mut content: Vec<u8>, size_in_memory: usize, responses: &mut VecDeque<Message>) -> Result<(), String> {
		match &mut self.destination {
			Destination::Memory { files, size } => {
				if self.config.frames.count() > 1 && size_in_memory + content.len() > MAX_EXPORT_SIZE_IN_MEMORY {
					let description = "The frames add up to more than can be downloaded at once. Try a shorter duration, a lower frame rate, or a smaller scale factor.";
					return Err(description.to_string());
				}
				*size += content.len();
				// Encoding can leave nearly as much spare room as it uses
				content.shrink_to_fit();
				files.push(content);
			}
			Destination::Folder(folder) => {
				let folder = folder.clone().ok_or_else(|| "No folder was chosen for the frames.".to_string())?;
				responses.add(FrontendMessage::TriggerWriteExportFrame {
					export_id: id,
					path: folder.join(self.sequence_filename(self.frame)),
					content: content.into(),
				});
			}
		}

		self.frame += 1;
		if let (Sizing::FollowsArtboard(_), Stage::Rendering(render_config)) = (&self.sizing, &self.stage) {
			self.stage = Stage::Measuring(render_config.metadata.as_ref().and_then(|metadata| metadata.area));
		}
		Ok(())
	}

	/// The name of the exported artwork, without what a file name can't hold being taken out.
	fn name(&self) -> String {
		let ExportConfig {
			name, artboard_name, artboard_count, ..
		} = &self.config;

		match artboard_name {
			Some(artboard_name) if *artboard_count > 1 => format!("{name} - {artboard_name}"),
			_ => name.clone(),
		}
	}

	/// The name for the folder or archive that holds a sequence of frames, which starts each frame's name too.
	fn sequence_name(&self) -> String {
		sanitize_filename_stem(&self.name()).unwrap_or_else(|| "Animation".to_string())
	}

	fn sequence_filename(&self, frame: u32) -> String {
		format!("{}_{}.{}", self.sequence_name(), self.config.frames.file_number(frame), self.config.file_type.extension())
	}

	/// Gives any finished files to the user, unless they are already in a folder: a still on its own, or a sequence in a zip archive.
	fn save(mut self, responses: &mut VecDeque<Message>) {
		let Destination::Memory { files, .. } = &mut self.destination else { return };
		let mut files = std::mem::take(files);
		if files.is_empty() {
			return;
		}

		let (name, filter, content) = if self.config.frames.count() == 1 {
			let file_type = self.config.file_type;
			(format!("{}.{}", self.name(), file_type.extension()), file_type.file_filter(), files.remove(0))
		} else {
			let files = (0..).zip(files).map(|(frame, content)| (self.sequence_filename(frame), content)).collect();
			match zip_file(files) {
				Ok(archive) => (format!("{}.zip", self.sequence_name()), zip_file_filter(), archive),
				Err(error) => return report_failure(format!("The frames could not be bundled into a zip archive.\n\n{error}"), responses),
			}
		};

		responses.add(FrontendMessage::TriggerSaveFile {
			name,
			folder: self.folder,
			filters: vec![filter],
			content: content.into(),
		});
	}
}

fn report_failure(description: String, responses: &mut VecDeque<Message>) {
	let title = "Unable to export document".to_string();
	responses.add(DialogMessage::DisplayDialogError { title, description });
}

/// The area of the document to export, going by the bounds its layers are known to have.
/// All artwork and a selection grow by the strokes and effects drawn past the layers, so those aren't cut off at the edge.
fn export_bounds(network_interface: &NodeNetworkInterface, bounds: ExportBounds) -> Option<[DVec2; 2]> {
	match bounds {
		ExportBounds::AllArtwork | ExportBounds::AllArtboards => network_interface.document_bounds_document_space_with_stroke_and_effects(true),
		ExportBounds::Selection => network_interface.selected_bounds_document_space_with_stroke_and_effects(true, &[]),
		ExportBounds::Artboard(layer) => network_interface.document_metadata().bounding_box_document(layer),
	}
}

/// The render of this area of the document in the form its file type is made from.
fn sized_render_config(document: &DocumentMessageHandler, config: &ExportConfig, bounds: Option<[DVec2; 2]>) -> Result<RenderConfig, String> {
	let bounds = bounds.ok_or_else(|| "No bounding box".to_string())?;

	// The render divides by the scale, so it can't be zero
	let scale = config.scale_factor.max(f64::EPSILON);
	// At least one pixel each way, since an empty image can't be encoded
	let resolution = ((bounds[1] - bounds[0]) * scale).round().max(DVec2::ONE).as_uvec2();

	Ok(RenderConfig {
		viewport: Footprint {
			resolution,
			transform: DAffine2::from_translation(bounds[0]).inverse(),
			..Default::default()
		},
		scale,
		export_format: match config.file_type {
			FileType::Svg => ExportFormat::Svg,
			FileType::Pdf => ExportFormat::Pdf {
				artboards_as_pages: config.bounds == ExportBounds::AllArtboards,
			},
			_ => ExportFormat::Raster,
		},
		for_export: true,
		text_as_outlines: config.text_as_outlines,
		metadata: Some(ExportMetadata {
			title: config.name.clone(),
			artboard_names: document.artboards_with_given_names().filter_map(|(layer, name)| Some((layer.to_node(), name?))).collect(),
			area: Some(bounds),
			pixels_per_inch: config.page_resolution,
		}),
		..Default::default()
	})
}

fn file_contents(file_type: FileType, output: RenderOutputType) -> Result<Vec<u8>, String> {
	match output {
		RenderOutputType::Svg { svg, .. } if file_type == FileType::Svg => Ok(svg.into_bytes()),
		RenderOutputType::Pdf { data } if file_type == FileType::Pdf => Ok(data),
		RenderOutputType::Buffer { data, width, height } if !file_type.is_vector() => file_type.encode(width, height, data),
		_ => Err(format!("The render can't be saved as {}.", file_type.extension().to_uppercase())),
	}
}

/// The area of an artboard going by its own location and dimensions, unless those are computed or it goes through nodes that might change them.
fn fixed_artboard_bounds(network_interface: &NodeNetworkInterface, artboard: LayerNodeIdentifier) -> Option<[DVec2; 2]> {
	// A previewed node takes the place of the document's output
	if !network_interface.previewed_nodes().is_empty() {
		return None;
	}

	let root = network_interface.root_node(&[])?;
	let keeps_bounds = |node_id: &NodeId| network_interface.is_artboard(node_id, &[]) || network_interface.is_redirect_dot(node_id, &[]);
	let reached = network_interface
		.upstream_flow_back_from_nodes(vec![root.node_id], &[], FlowType::PrimaryFlow)
		.find(|node_id| *node_id == artboard.to_node() || !keeps_bounds(node_id));
	if reached != Some(artboard.to_node()) {
		return None;
	}

	let node = network_interface.document_network().nodes.get(&artboard.to_node())?;
	let value = |index: usize| match node.inputs.get(index)?.as_value()? {
		&TaggedValue::DVec2(value) => Some(value),
		_ => None,
	};
	let (location, dimensions) = (value(ARTBOARD_LOCATION_INPUT_INDEX)?, value(ARTBOARD_DIMENSIONS_INPUT_INDEX)?);

	// The node adjusts any smaller dimensions
	dimensions.cmpge(DVec2::ONE).all().then(|| [location, location + dimensions])
}

/// Whether the network reads the time or the pointer's position, which differ between the canvas and an export.
fn changes_over_time(network: &NodeNetwork) -> bool {
	let node_metadata = NODE_METADATA.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
	let reads_change = |feature: &ContextFeature| matches!(feature, ContextFeature::ExtractRealTime | ContextFeature::ExtractAnimationTime | ContextFeature::ExtractPointerPosition);

	network.recursive_nodes().any(|(_, node, _)| {
		// Compiling the network puts a node that reads the time ahead of each input with an animation curve
		let is_animated = node.inputs.iter().any(|input| matches!(input.as_value(), Some(TaggedValue::AnimationCurve(_))));
		let reads_change = match &node.implementation {
			DocumentNodeImplementation::ProtoNode(identifier) => node_metadata.get(identifier).is_some_and(|metadata| metadata.context_features.iter().any(reads_change)),
			_ => false,
		};
		is_animated || reads_change
	})
}
