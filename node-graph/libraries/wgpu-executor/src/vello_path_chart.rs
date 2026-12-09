//! The GPU pass that renders a gradient read along a stroke's paths, charting each pixel from the same pieces as the CPU's `PathChart`.

use crate::WgpuExecutor;
use bytemuck::{Pod, Zeroable};
use glam::{DAffine2, DVec2, UVec2};
use graphic_types::vector_types::gradient::{GradientDirection, GradientSpread};
use graphic_types::vector_types::vector::{ChartJoinKind, PathChart};
use raster_types::Texture;
use rendering::charted_paint::ChartedGradient;
use std::sync::OnceLock;
use wgpu::util::DeviceExt;

/// The texels in each row of the data texture, matching the shader's `DATA_ROW_LENGTH`.
const DATA_ROW_LENGTH: usize = 1024;

/// The pixels across and down each tile, which lists the pieces near it, matching the shader's `TILE_SIZE`.
const TILE_SIZE: u32 = 16;

/// How many pixels past what a piece draws its tiles list it, covering the antialiased pixels at the stroke's edges, which take their nearest piece.
const TILE_MARGIN: f64 = 2.;

/// The most texels the data holds, so the tiles' entry indices, four to a texel, stay exact in single precision.
const MAX_TEXELS: usize = 1 << 22;

/// The shader's parameters, laid out to match its `Parameters` struct.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Parameters {
	pixel_to_chart: [f32; 4],
	pixel_to_chart_translation: [f32; 2],
	width: f32,
	cap_reach: f32,
	drawn_half_width: f32,
	side_sign: f32,
	round_caps: u32,
	tiles_across: u32,
	pieces_start: u32,
	contours_start: u32,
	ramp_start: u32,
	ramp_length: u32,
	spread: u32,
	across: u32,
	_padding: [u32; 2],
}

/// A chart and ramp laid out in the data texture's texels, with the parameters locating them.
struct ChartData {
	texels: Vec<[f32; 4]>,
	parameters: Parameters,
}

impl ChartData {
	/// Lays out the pieces of `gradient`'s chart reaching a target of `size`, whose pixels `pixels_to_stroke` places in the chart's stroke space, listed by the tiles they reach.
	/// Its coordinates are relative to the target's center, where single precision is finest. `None` when the tiles list more entries than the data can hold.
	/// O(pieces + tiles + each piece's tiles).
	fn new(gradient: &ChartedGradient, pixels_to_stroke: DAffine2, size: UVec2) -> Option<Self> {
		let chart: &PathChart = &gradient.chart;
		let stroke_to_pixels = pixels_to_stroke.inverse();
		let origin = pixels_to_stroke.transform_point2(size.as_dvec2() / 2.);
		let relative = |point: DVec2| (point - origin).as_vec2().to_array();

		// List each piece, renumbered among those reaching the target, in the tiles its regions overlap, which keeps each tile's list in path order
		let tiles = UVec2::new(size.x.div_ceil(TILE_SIZE), size.y.div_ceil(TILE_SIZE));
		let mut tile_lists: Vec<Vec<u32>> = vec![Vec::new(); (tiles.x * tiles.y) as usize];
		let mut listed_pieces = Vec::new();
		let mut piece_tiles = Vec::new();
		let mut listed_entries = 0;
		for piece in chart.pieces() {
			let regions = chart.piece_regions(piece).map(|region| region.map(|corner| stroke_to_pixels.transform_point2(corner)));
			tiles_reached(&regions, tiles, &mut piece_tiles);
			if piece_tiles.is_empty() {
				continue;
			}

			// Stop before the lists outgrow what the data can hold, however many tiles the pieces reach
			listed_entries += piece_tiles.len();
			if listed_entries > 4 * MAX_TEXELS {
				return None;
			}

			let index = listed_pieces.len() as u32;
			for &tile in &piece_tiles {
				tile_lists[tile].push(index);
			}
			listed_pieces.push(piece);
		}

		// Each listed piece's contour, renumbered among those listed
		let mut contour_numbers = vec![None; chart.contours().len()];
		let mut listed_contours = Vec::new();
		for piece in &listed_pieces {
			contour_numbers[piece.contour].get_or_insert_with(|| {
				listed_contours.push(&chart.contours()[piece.contour]);
				listed_contours.len() as u32 - 1
			});
		}

		let mut texels = Vec::new();

		// Each tile's first entry and entry count, followed by the entries, four to a texel
		let entries_start = tile_lists.len();
		let mut entry_count = 0;
		for list in &tile_lists {
			texels.push([(4 * entries_start + entry_count) as f32, list.len() as f32, 0., 0.]);
			entry_count += list.len();
		}
		for entries in tile_lists.concat().chunks(4) {
			let mut texel = [0.; 4];
			texel.iter_mut().zip(entries).for_each(|(component, &entry)| *component = entry as f32);
			texels.push(texel);
		}

		// Each piece's ends, its arc length and contour with its flags, and the directions its corner turns between
		let pieces_start = texels.len();
		for piece in &listed_pieces {
			let join_kind = match piece.join.map(|join| join.kind) {
				None => 0,
				Some(ChartJoinKind::Round) => 1,
				Some(ChartJoinKind::Miter) => 2,
				Some(ChartJoinKind::Bevel) => 3,
			};
			let flags = piece.extends_backward as u32 | (piece.extends_forward as u32) << 1 | join_kind << 2;
			let contour_number = contour_numbers[piece.contour].unwrap_or_default();
			let [start_x, start_y] = relative(piece.start);
			let [end_x, end_y] = relative(piece.end);
			let next_direction = piece.join.map_or(DVec2::ZERO, |join| join.next_direction).as_vec2();
			let incoming_direction = piece.join.map_or(DVec2::ZERO, |join| join.incoming_direction).as_vec2();

			texels.push([start_x, start_y, end_x, end_y]);
			texels.push([piece.arc_start as f32, piece.arc_span as f32, contour_number as f32, flags as f32]);
			texels.push([next_direction.x, next_direction.y, incoming_direction.x, incoming_direction.y]);
		}

		// Each contour's length, band, and whether it's closed, then where its drawn intervals lie, which follow the contours
		let contours_start = texels.len();
		let mut interval_start = contours_start + 2 * listed_contours.len();
		for contour in &listed_contours {
			let interval_count = contour.drawn.as_ref().map_or(0, Vec::len);
			texels.push([contour.length as f32, contour.band_start as f32, contour.closed as u32 as f32, 0.]);
			texels.push([interval_start as f32, interval_count as f32, 0., 0.]);
			interval_start += interval_count;
		}
		for &(start, end) in listed_contours.iter().flat_map(|contour| contour.drawn.iter().flatten()) {
			texels.push([start as f32, end as f32, 0., 0.]);
		}

		// Each of the ramp's samples, as its color and then its position
		let ramp_start = texels.len();
		for &(position, color) in &gradient.ramp {
			texels.push(color);
			texels.push([position as f32, 0., 0., 0.]);
		}

		let pixel_to_chart = DAffine2::from_translation(-origin) * pixels_to_stroke;
		let parameters = Parameters {
			pixel_to_chart: pixel_to_chart.matrix2.as_mat2().to_cols_array(),
			pixel_to_chart_translation: pixel_to_chart.translation.as_vec2().to_array(),
			width: chart.width() as f32,
			cap_reach: chart.cap_reach() as f32,
			drawn_half_width: chart.drawn_half_width() as f32,
			side_sign: chart.side_sign() as f32,
			round_caps: chart.round_caps() as u32,
			tiles_across: tiles.x,
			pieces_start: pieces_start as u32,
			contours_start: contours_start as u32,
			ramp_start: ramp_start as u32,
			ramp_length: gradient.ramp.len() as u32,
			spread: match gradient.spread {
				GradientSpread::Pad | GradientSpread::Clear => 0,
				GradientSpread::Reflect => 1,
				GradientSpread::Repeat => 2,
			},
			across: (gradient.direction == GradientDirection::Across) as u32,
			_padding: [0; 2],
		};

		Some(Self { texels, parameters })
	}
}

/// Collects into `listed` each tile, of `tiles` across and down, that any of the convex `regions` given in pixels reaches within the margin, once each in row order.
/// O(rows the regions span), so a long region lists only the tiles along it.
fn tiles_reached(regions: &[[DVec2; 4]; 2], tiles: UVec2, listed: &mut Vec<usize>) {
	listed.clear();
	let tile_size = TILE_SIZE as f64;

	// The rows between the regions' top and bottom, within the target
	let (top, bottom) = regions
		.iter()
		.flatten()
		.fold((f64::INFINITY, f64::NEG_INFINITY), |(top, bottom), corner| (top.min(corner.y), bottom.max(corner.y)));
	if tiles.x == 0 || tiles.y == 0 || !(top - TILE_MARGIN <= tiles.y as f64 * tile_size && bottom + TILE_MARGIN >= 0.) {
		return;
	}
	let first_row = ((top - TILE_MARGIN) / tile_size).floor().max(0.) as u32;
	let last_row = (((bottom + TILE_MARGIN) / tile_size).floor() as u32).min(tiles.y - 1);

	for row in first_row..=last_row {
		let band_top = row as f64 * tile_size - TILE_MARGIN;
		let band_bottom = (row + 1) as f64 * tile_size + TILE_MARGIN;

		// Each region's columns within the row, sorted so overlapping ones list their shared tiles once
		let mut ranges = [(0, 0); 2];
		let mut range_count = 0;
		for region in regions {
			let Some((left, right)) = horizontal_span(region, band_top, band_bottom) else { continue };
			let (left, right) = (left - TILE_MARGIN, right + TILE_MARGIN);
			if right < 0. || left > tiles.x as f64 * tile_size {
				continue;
			}
			ranges[range_count] = ((left / tile_size).floor().max(0.) as u32, ((right / tile_size).floor() as u32).min(tiles.x - 1));
			range_count += 1;
		}
		let ranges = &mut ranges[..range_count];
		ranges.sort_unstable();

		let mut next_column = 0;
		for &(first, last) in ranges.iter() {
			listed.extend((first.max(next_column)..=last).map(|column| (row * tiles.x + column) as usize));
			next_column = next_column.max(last + 1);
		}
	}
}

/// The span of `x` a convex polygon covers between heights `top` and `bottom`, or `None` where it doesn't reach between them. O(corners).
fn horizontal_span(corners: &[DVec2], top: f64, bottom: f64) -> Option<(f64, f64)> {
	let mut span: Option<(f64, f64)> = None;
	let mut include = |x: f64| span = Some(span.map_or((x, x), |(left, right)| (left.min(x), right.max(x))));

	// The polygon's part between the heights has its corners from among the polygon's own and where its edges cross the heights
	for (index, &start) in corners.iter().enumerate() {
		let end = corners[(index + 1) % corners.len()];
		if (top..=bottom).contains(&start.y) {
			include(start.x);
		}
		for height in [top, bottom] {
			if (start.y - height) * (end.y - height) < 0. {
				include(start.x + (end.x - start.x) * (height - start.y) / (end.y - start.y));
			}
		}
	}

	span
}

/// What the pass writes at each pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathChartOutput {
	/// The gradient's premultiplied color.
	Paint,
	/// The chart coordinates, with 1 in blue where any piece charts the pixel, in 32-bit floats.
	#[cfg(test)]
	Chart,
}

/// The pass's pipelines, one for each output, compiled the first time it's drawn.
pub(crate) struct PathChartPass {
	/// The format the paint is written in.
	paint_format: wgpu::TextureFormat,
	paint_pipeline: OnceLock<(wgpu::RenderPipeline, wgpu::BindGroupLayout)>,
	#[cfg(test)]
	chart_pipeline: OnceLock<(wgpu::RenderPipeline, wgpu::BindGroupLayout)>,
}

impl PathChartPass {
	pub(crate) fn new(paint_format: wgpu::TextureFormat) -> Self {
		Self {
			paint_format,
			paint_pipeline: OnceLock::new(),
			#[cfg(test)]
			chart_pipeline: OnceLock::new(),
		}
	}

	fn pipeline(&self, device: &wgpu::Device, output: PathChartOutput) -> &(wgpu::RenderPipeline, wgpu::BindGroupLayout) {
		let (slot, entry_point, format) = match output {
			PathChartOutput::Paint => (&self.paint_pipeline, "paint", self.paint_format),
			#[cfg(test)]
			PathChartOutput::Chart => (&self.chart_pipeline, "chart", wgpu::TextureFormat::Rgba32Float),
		};

		slot.get_or_init(|| {
			let module = device.create_shader_module(wgpu::include_wgsl!("vello_path_chart.wgsl"));

			let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
				label: Some("vello_path_chart_bind_group_layout"),
				entries: &[
					wgpu::BindGroupLayoutEntry {
						binding: 0,
						visibility: wgpu::ShaderStages::FRAGMENT,
						ty: wgpu::BindingType::Buffer {
							ty: wgpu::BufferBindingType::Uniform,
							has_dynamic_offset: false,
							min_binding_size: None,
						},
						count: None,
					},
					wgpu::BindGroupLayoutEntry {
						binding: 1,
						visibility: wgpu::ShaderStages::FRAGMENT,
						ty: wgpu::BindingType::Texture {
							sample_type: wgpu::TextureSampleType::Float { filterable: false },
							view_dimension: wgpu::TextureViewDimension::D2,
							multisampled: false,
						},
						count: None,
					},
				],
			});
			let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
				label: Some("vello_path_chart_pipeline_layout"),
				bind_group_layouts: &[Some(&bind_group_layout)],
				immediate_size: 0,
			});

			let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some("vello_path_chart"),
				layout: Some(&pipeline_layout),
				vertex: wgpu::VertexState {
					module: &module,
					entry_point: Some("vertex"),
					compilation_options: Default::default(),
					buffers: &[],
				},
				fragment: Some(wgpu::FragmentState {
					module: &module,
					entry_point: Some(entry_point),
					compilation_options: Default::default(),
					targets: &[Some(wgpu::ColorTargetState {
						format,
						blend: None,
						write_mask: wgpu::ColorWrites::ALL,
					})],
				}),
				primitive: wgpu::PrimitiveState {
					topology: wgpu::PrimitiveTopology::TriangleList,
					..Default::default()
				},
				depth_stencil: None,
				multisample: wgpu::MultisampleState::default(),
				multiview_mask: None,
				cache: None,
			});

			(pipeline, bind_group_layout)
		})
	}

	/// Records the rendering of `gradient` into a new texture of `size`, whose pixels `pixels_to_stroke` places in the chart's stroke space, which it returns.
	/// A chart with more data than a texture holds renders transparent.
	#[allow(clippy::too_many_arguments)]
	pub(crate) fn render(
		&self,
		executor: &WgpuExecutor,
		queue: &wgpu::Queue,
		encoder: &mut wgpu::CommandEncoder,
		held: &mut Vec<Texture>,
		gradient: &ChartedGradient,
		pixels_to_stroke: DAffine2,
		size: UVec2,
		output: PathChartOutput,
	) -> Texture {
		let device = &executor.context().device;
		let format = match output {
			PathChartOutput::Paint => self.paint_format,
			#[cfg(test)]
			PathChartOutput::Chart => wgpu::TextureFormat::Rgba32Float,
		};
		let target = executor.request_texture_with_format(size, format);
		let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

		let rows = |data: &ChartData| data.texels.len().div_ceil(DATA_ROW_LENGTH).max(1);
		let data = ChartData::new(gradient, pixels_to_stroke, size).filter(|data| rows(data) <= device.limits().max_texture_dimension_2d as usize && data.texels.len() <= MAX_TEXELS);
		if data.is_none() {
			log::error!("A stroke's gradient along its path has more pieces in view than a texture holds");
		}

		// Upload the data in whole rows
		let bind_group = data.map(|data| {
			let rows = rows(&data);
			let mut texels = data.texels;
			texels.resize(rows * DATA_ROW_LENGTH, [0.; 4]);
			let data_texture = executor.request_texture_with_format(UVec2::new(DATA_ROW_LENGTH as u32, rows as u32), wgpu::TextureFormat::Rgba32Float);
			queue.write_texture(
				data_texture.as_image_copy(),
				bytemuck::cast_slice(&texels),
				wgpu::TexelCopyBufferLayout {
					offset: 0,
					bytes_per_row: Some((DATA_ROW_LENGTH * size_of::<[f32; 4]>()) as u32),
					rows_per_image: Some(rows as u32),
				},
				data_texture.size(),
			);
			let data_view = data_texture.create_view(&wgpu::TextureViewDescriptor::default());
			held.push(data_texture);

			let parameters = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
				label: Some("vello_path_chart_parameters"),
				contents: bytemuck::bytes_of(&data.parameters),
				usage: wgpu::BufferUsages::UNIFORM,
			});
			device.create_bind_group(&wgpu::BindGroupDescriptor {
				label: Some("vello_path_chart_bind_group"),
				layout: &self.pipeline(device, output).1,
				entries: &[
					wgpu::BindGroupEntry {
						binding: 0,
						resource: parameters.as_entire_binding(),
					},
					wgpu::BindGroupEntry {
						binding: 1,
						resource: wgpu::BindingResource::TextureView(&data_view),
					},
				],
			})
		});

		let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
			label: Some("vello_path_chart"),
			color_attachments: &[Some(wgpu::RenderPassColorAttachment {
				view: &target_view,
				depth_slice: None,
				resolve_target: None,
				ops: wgpu::Operations {
					load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
					store: wgpu::StoreOp::Store,
				},
			})],
			depth_stencil_attachment: None,
			timestamp_writes: None,
			occlusion_query_set: None,
			multiview_mask: None,
		});
		if let Some(bind_group) = &bind_group {
			pass.set_pipeline(&self.pipeline(device, output).0);
			pass.set_bind_group(0, bind_group, &[]);
			pass.draw(0..3, 0..1);
		}
		drop(pass);

		target
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphic_types::vector_types::vector::style::{PaintMapping, Stroke, StrokeAlign, StrokeCap, StrokeJoin};
	use std::fmt::Write;
	use std::sync::Arc;
	use vello_gpu::kurbo::{self, BezPath, ParamCurveNearest};

	#[test]
	fn the_shader_translates_for_every_backend() {
		let source = include_str!("vello_path_chart.wgsl");
		crate::vello_generators::tests::translate(
			source,
			&[(naga::ShaderStage::Vertex, "vertex"), (naga::ShaderStage::Fragment, "paint"), (naga::ShaderStage::Fragment, "chart")],
		);
	}

	/// The executor every test shares, or `None` without a GPU.
	fn executor() -> Option<&'static WgpuExecutor> {
		static EXECUTOR: OnceLock<Option<WgpuExecutor>> = OnceLock::new();
		EXECUTOR
			.get_or_init(|| futures::executor::block_on(crate::WgpuContext::for_tests()).and_then(WgpuExecutor::with_context))
			.as_ref()
	}

	/// The GPU's chart coordinates of `chart` at each pixel of a target of `size`, whose pixels `pixels_to_stroke` places in stroke space, or `None` without a GPU.
	fn gpu_chart(chart: &PathChart, pixels_to_stroke: DAffine2, size: UVec2) -> Option<Vec<[f32; 4]>> {
		let executor = executor()?;
		let gradient = ChartedGradient {
			chart: Arc::new(chart.clone()),
			ramp: vec![(0., [0., 0., 0., 1.])],
			spread: GradientSpread::Pad,
			direction: GradientDirection::Along,
		};
		let pass = PathChartPass::new(wgpu::TextureFormat::Rgba8Unorm);

		let device = &executor.context().device;
		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("path_chart_test") });
		let mut held = Vec::new();
		let texture = {
			let queue = executor.context().queue.lock();
			let texture = pass.render(executor, &queue, &mut encoder, &mut held, &gradient, pixels_to_stroke, size, PathChartOutput::Chart);
			queue.submit([encoder.finish()]);
			texture
		};

		let bytes = executor.read_texture_pixels(&texture).expect("Failed to read back the chart");
		Some(bytemuck::pod_collect_to_vec(&bytes))
	}

	/// The distance from `point` to the nearest of the chart's pieces.
	fn distance_to_pieces(chart: &PathChart, point: DVec2) -> f64 {
		let point = kurbo::Point::new(point.x, point.y);
		let segment = |start: DVec2, end: DVec2| kurbo::Line::new((start.x, start.y), (end.x, end.y));
		chart
			.pieces()
			.iter()
			.map(|piece| segment(piece.start, piece.end).nearest(point, 1e-9).distance_sq)
			.fold(f64::INFINITY, f64::min)
			.sqrt()
	}

	/// Charts `path` stroked by `stroke` on the GPU, across a target of `size` whose pixels `pixels_to_stroke` places in stroke space, and checks each pixel within
	/// the stroke's reach against the CPU's chart, returning a line describing how they compare, or `None` without a GPU.
	///
	/// Pixels the stroke draws must match, as must fringes within a pixel of its half width, which take the nearest piece. A pixel centered on a seam in the chart,
	/// like a dash's end or the edge of a later pass over an earlier one, may take either side's coordinates, found by nudging its center.
	fn compare_with_cpu(case: &str, path: &BezPath, stroke: &Stroke, pixels_to_stroke: DAffine2, size: UVec2) -> Option<String> {
		const TOLERANCE: f64 = 1e-5;
		// Nudging a center a thousandth of a pixel moves its coordinates by up to that over the stroke's width
		const SEAM_TOLERANCE: f64 = 1e-3;

		let chart = PathChart::new(path, stroke, 0.05);
		let gpu = gpu_chart(&chart, pixels_to_stroke, size)?;
		let fringe = chart.drawn_half_width() + pixels_to_stroke.matrix2.x_axis.length().min(pixels_to_stroke.matrix2.y_axis.length());

		let (mut worst, mut compared, mut on_seams, mut disagreements) = (0_f64, 0, 0, Vec::new());
		for y in 0..size.y {
			for x in 0..size.x {
				let center = DVec2::new(x as f64 + 0.5, y as f64 + 0.5);
				let point = pixels_to_stroke.transform_point2(center);
				let drawn = chart.drawn_chart_at(point);
				if drawn.is_none() && distance_to_pieces(&chart, point) > fringe {
					continue;
				}
				let Some((u, v)) = chart.chart_at(point) else { continue };
				compared += 1;

				let [gpu_u, gpu_v, found, _] = gpu[(y * size.x + x) as usize];
				let error = (gpu_u as f64 - u).abs().max((gpu_v as f64 - v).abs());
				if found == 1. && error <= TOLERANCE {
					worst = worst.max(error);
					continue;
				}

				let nudged = [DVec2::X, -DVec2::X, DVec2::Y, -DVec2::Y].map(|direction| chart.chart_at(pixels_to_stroke.transform_point2(center + direction * 1e-3)));
				let on_seam = nudged
					.iter()
					.flatten()
					.any(|&(nudged_u, nudged_v)| (gpu_u as f64 - nudged_u).abs().max((gpu_v as f64 - nudged_v).abs()) <= SEAM_TOLERANCE);
				if found == 1. && on_seam {
					on_seams += 1;
				} else {
					disagreements.push(format!("pixel ({x}, {y}) at {point}: GPU ({gpu_u}, {gpu_v}, found {found}), CPU ({u}, {v}), nudged {nudged:?}"));
				}
			}
		}

		assert!(compared > 100, "{case}: only {compared} pixels compared");
		assert!(
			disagreements.is_empty(),
			"{case}: {} of {compared} pixels disagree: {:?}",
			disagreements.len(),
			&disagreements[..disagreements.len().min(10)]
		);
		Some(format!("{case}: {compared} pixels within {worst:.1e}, {on_seams} on seams"))
	}

	fn polyline(points: &[(f64, f64)], closed: bool) -> BezPath {
		let mut path = BezPath::new();
		for (index, &point) in points.iter().enumerate() {
			if index == 0 {
				path.move_to(point);
			} else {
				path.line_to(point);
			}
		}
		if closed {
			path.close_path();
		}
		path
	}

	/// A circle of four cubic segments, as Graphite draws circles.
	fn circle(center: (f64, f64), radius: f64) -> BezPath {
		const HANDLE: f64 = 0.552_284_749_830_793_4;
		let ((x, y), (r, h)) = (center, (radius, radius * HANDLE));

		let mut path = BezPath::new();
		path.move_to((x + r, y));
		path.curve_to((x + r, y + h), (x + h, y + r), (x, y + r));
		path.curve_to((x - h, y + r), (x - r, y + h), (x - r, y));
		path.curve_to((x - r, y - h), (x - h, y - r), (x, y - r));
		path.curve_to((x + h, y - r), (x + r, y - h), (x + r, y));
		path.close_path();
		path
	}

	#[test]
	fn the_gpu_charts_each_pixel_as_the_cpu_does() {
		let size = UVec2::new(160, 160);
		let mut s_curve = BezPath::new();
		s_curve.move_to((20., 130.));
		s_curve.curve_to((40., -20.), (120., 180.), (140., 30.));
		let zigzag = polyline(&[(20., 120.), (55., 40.), (90., 120.), (125., 40.), (145., 110.)], false);

		let stroke = |weight: f64| Stroke {
			join: StrokeJoin::Round,
			..Stroke::new(weight)
		};
		let joined = |join: StrokeJoin, join_miter_limit: f64| Stroke {
			join,
			join_miter_limit,
			..Stroke::new(18.)
		};
		let capped = |cap: StrokeCap| Stroke { cap, ..Stroke::new(20.) };
		let dashed = |cap: StrokeCap, dash_lengths: Vec<f64>, dash_offset: f64| Stroke {
			cap,
			dash_lengths,
			dash_offset,
			..Stroke::new(10.)
		};
		let aligned = |align: StrokeAlign| Stroke { align, ..Stroke::new(16.) };

		let cases: Vec<(&str, BezPath, Stroke)> = vec![
			("a straight line", polyline(&[(20., 90.), (140., 70.)], false), Stroke::new(24.)),
			("a curve", s_curve.clone(), stroke(16.)),
			("a closed circle", circle((80., 80.), 55.), Stroke::new(14.)),
			("miter joins", zigzag.clone(), joined(StrokeJoin::Miter, 10.)),
			("miters past their limit", zigzag.clone(), joined(StrokeJoin::Miter, 1.2)),
			("bevel joins", zigzag.clone(), joined(StrokeJoin::Bevel, 4.)),
			("round joins", zigzag, joined(StrokeJoin::Round, 4.)),
			("square caps", polyline(&[(30., 80.), (80., 40.), (130., 80.)], false), capped(StrokeCap::Square)),
			("round caps", s_curve.clone(), capped(StrokeCap::Round)),
			("round dashes", s_curve, dashed(StrokeCap::Round, vec![14., 9.], 5.)),
			(
				"dashes around a closed square",
				polyline(&[(30., 30.), (130., 30.), (130., 130.), (30., 130.)], true),
				dashed(StrokeCap::Butt, vec![25., 12.], 0.),
			),
			("a figure eight", polyline(&[(25., 25.), (135., 135.), (135., 25.), (25., 135.)], true), Stroke::new(16.)),
			("an inside stroke", circle((80., 80.), 50.), aligned(StrokeAlign::Inside)),
			(
				"an outside stroke",
				polyline(&[(40., 40.), (40., 120.), (120., 120.), (120., 40.)], true),
				aligned(StrokeAlign::Outside),
			),
		];

		let mut report = String::new();
		for (case, path, stroke) in cases {
			let Some(line) = compare_with_cpu(case, &path, &stroke, DAffine2::IDENTITY, size) else { return };
			let _ = writeln!(report, "{line}");
		}

		// A mirrored stroke space, seen through a turned and unevenly scaled view
		let mirrored = Stroke {
			transform: DAffine2::from_scale(DVec2::new(1., -1.)),
			..stroke(12.)
		};
		let view = DAffine2::from_scale_angle_translation(DVec2::new(0.9, -1.3), 0.4, DVec2::new(-20., 140.));
		let path = polyline(&[(0., 0.), (60., 70.), (130., 10.), (160., 80.)], false);
		let Some(line) = compare_with_cpu("a mirrored stroke in a turned view", &path, &mirrored, view, size) else {
			return;
		};
		let _ = writeln!(report, "{line}");

		eprintln!("{report}");
	}

	#[test]
	fn a_gradient_along_the_path_follows_it_unlike_one_in_the_plane() {
		use core_types::Color;
		use core_types::list::{ATTR_APPEARANCE, ATTR_GRADIENT_SPACE, Item, List};
		use graphic_types::vector_types::gradient::{Gradient, GradientSpace};
		use graphic_types::{Appearance, Coverage, Graphic, Vector};
		use rendering::{Render, RenderParams};

		// A U shape 360 long, stroked 20 wide with black to white read in gamma
		let size = UVec2::new(160, 160);
		let path = polyline(&[(20., 20.), (20., 140.), (140., 140.), (140., 20.)], false);
		let gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE])).with_attribute(ATTR_GRADIENT_SPACE, GradientSpace::RgbGamma);
		let stroke = |paint_mapping| Stroke { paint_mapping, ..Stroke::new(20.) };
		let render = |paint_mapping| {
			let executor = executor()?;
			let mut item = Vector::item_from_bezpath(&path);
			item.set_attribute(
				ATTR_APPEARANCE,
				Appearance::new_single(Coverage::new_stroke(&stroke(paint_mapping)), Graphic::Gradient(gradient.clone())),
			);
			let graphic = Graphic::VectorList(List::new_from_item(item));

			let texture = executor
				.render_vello(size, DAffine2::IDENTITY, &mut |scene| graphic.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default()))
				.expect("Failed to render");
			let pixels = executor.read_texture_pixels(&texture).expect("Failed to read back the render");
			Some(pixels.as_chunks::<4>().0.to_vec())
		};
		let Some(along_path) = render(PaintMapping::Path) else { return };
		let Some(in_plane) = render(PaintMapping::Plane) else { return };
		let level = |pixels: &[[u8; 4]], x: u32, y: u32| pixels[(y * size.x + x) as usize][0] as i32;

		// Down the left side, across the bottom, and up the right side, a sixth, a half, and five sixths along
		for ((x, y), fraction) in [((20, 80), 1. / 6.), ((80, 140), 0.5), ((140, 80), 5. / 6.)] {
			let expected = (fraction * 255_f64).round() as i32;
			assert!(
				(level(&along_path, x, y) - expected).abs() <= 2,
				"({x}, {y}) is {} along the path, not {expected}",
				level(&along_path, x, y)
			);
		}

		// In the plane, the gradient's unit line at the origin leaves both sides white
		assert!(level(&in_plane, 20, 80) > 250 && level(&in_plane, 140, 80) > 250);

		// Every pixel inside the stroke takes the CPU's color at its center
		let reference = ChartedGradient {
			chart: Arc::new(PathChart::new(&path, &stroke(PaintMapping::Path), 0.05)),
			ramp: vec![(0., [0., 0., 0., 1.]), (1., [1., 1., 1., 1.])],
			spread: GradientSpread::Pad,
			direction: GradientDirection::Along,
		};
		let mut worst = 0;
		for y in 1..size.y - 1 {
			for x in 1..size.x - 1 {
				let inside = (y - 1..=y + 1).all(|y| (x - 1..=x + 1).all(|x| along_path[(y * size.x + x) as usize][3] == 255));
				let Some(color) = reference.color_at(DVec2::new(x as f64 + 0.5, y as f64 + 0.5)).filter(|_| inside) else {
					continue;
				};
				worst = worst.max((level(&along_path, x, y) - (color[0] * 255.).round() as i32).abs());
			}
		}
		assert!(worst <= 2, "up to {worst} levels from the CPU's colors");
	}

	#[test]
	fn a_gradient_across_its_contours_reads_across_the_stroke_on_the_path() {
		use core_types::Color;
		use core_types::list::{ATTR_APPEARANCE, ATTR_GRADIENT_DIRECTION, ATTR_GRADIENT_SPACE, Item, List};
		use graphic_types::vector_types::gradient::{Gradient, GradientSpace};
		use graphic_types::{Appearance, Coverage, Graphic, Vector};
		use rendering::{Render, RenderParams};

		let Some(executor) = executor() else { return };

		// A U shape stroked 20 wide along its path, with black to white read across the stroke in gamma
		let size = UVec2::new(160, 160);
		let path = polyline(&[(20., 20.), (20., 140.), (140., 140.), (140., 20.)], false);
		let stroke = Stroke {
			paint_mapping: PaintMapping::Path,
			..Stroke::new(20.)
		};
		let gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]))
			.with_attribute(ATTR_GRADIENT_SPACE, GradientSpace::RgbGamma)
			.with_attribute(ATTR_GRADIENT_DIRECTION, GradientDirection::Across);
		let mut item = Vector::item_from_bezpath(&path);
		item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_stroke(&stroke), Graphic::Gradient(gradient)));
		let graphic = Graphic::VectorList(List::new_from_item(item));

		let texture = executor
			.render_vello(size, DAffine2::IDENTITY, &mut |scene| graphic.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default()))
			.expect("Failed to render");
		let pixels = executor.read_texture_pixels(&texture).expect("Failed to read back the render");
		let pixels = pixels.as_chunks::<4>().0;
		let level = |x: u32, y: u32| pixels[(y * size.x + x) as usize][0] as i32;

		// Heading down the left side, the stroke's left edge is on the right, so it brightens leftward, alike all the way down
		assert!(level(12, 80) > level(27, 80) + 150, "{} is not much brighter than {}", level(12, 80), level(27, 80));
		assert!((level(15, 40) - level(15, 120)).abs() <= 2, "{} differs from {} along the path", level(15, 40), level(15, 120));

		// Every pixel inside the stroke takes the CPU's color at its center
		let reference = ChartedGradient {
			chart: Arc::new(PathChart::new(&path, &stroke, 0.05)),
			ramp: vec![(0., [0., 0., 0., 1.]), (1., [1., 1., 1., 1.])],
			spread: GradientSpread::Pad,
			direction: GradientDirection::Across,
		};
		let mut worst = 0;
		for y in 1..size.y - 1 {
			for x in 1..size.x - 1 {
				let inside = (y - 1..=y + 1).all(|y| (x - 1..=x + 1).all(|x| pixels[(y * size.x + x) as usize][3] == 255));
				let Some(color) = reference.color_at(DVec2::new(x as f64 + 0.5, y as f64 + 0.5)).filter(|_| inside) else {
					continue;
				};
				worst = worst.max((level(x, y) - (color[0] * 255.).round() as i32).abs());
			}
		}
		assert!(worst <= 2, "up to {worst} levels from the CPU's colors");
	}

	#[test]
	fn a_long_miter_at_a_curves_corner_draws_as_far_as_in_the_plane() {
		use core_types::Color;
		use core_types::list::{ATTR_APPEARANCE, Item, List};
		use graphic_types::vector_types::gradient::Gradient;
		use graphic_types::{Appearance, Coverage, Graphic, Vector};
		use rendering::{Render, RenderParams};

		// A curve doubling back into a line, its miter reaching about 65 to the left of the corner
		let size = UVec2::new(200, 100);
		let mut path = BezPath::new();
		path.move_to((195., 15.));
		path.curve_to((175., 55.), (110., 50.), (110., 50.));
		path.line_to((195., 70.));
		let gradient = Item::new_from_element(Gradient::from(vec![Color::BLACK, Color::WHITE]));
		let alphas = |paint_mapping| {
			let executor = executor()?;
			let stroke = Stroke {
				paint_mapping,
				join_miter_limit: 100.,
				..Stroke::new(10.)
			};
			let mut item = Vector::item_from_bezpath(&path);
			item.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_stroke(&stroke), Graphic::Gradient(gradient.clone())));
			let graphic = Graphic::VectorList(List::new_from_item(item));

			let texture = executor
				.render_vello(size, DAffine2::IDENTITY, &mut |scene| graphic.render_to_vello(scene, DAffine2::IDENTITY, &RenderParams::default()))
				.expect("Failed to render");
			let pixels = executor.read_texture_pixels(&texture).expect("Failed to read back the render");
			Some(pixels.as_chunks::<4>().0.iter().map(|pixel| pixel[3] as i32).collect::<Vec<_>>())
		};
		let Some(along_path) = alphas(PaintMapping::Path) else { return };
		let Some(in_plane) = alphas(PaintMapping::Plane) else { return };

		// Both fill the same outline, so the gradient along the path covers every pixel the one in the plane does, out to the miter's tip
		assert!(
			(0..size.y).any(|y| (0..75).any(|x| in_plane[(y * size.x + x) as usize] == 255)),
			"The miter should reach left past x = 75"
		);
		let worst = along_path.iter().zip(&in_plane).map(|(along, plane)| (along - plane).abs()).max().unwrap_or_default();
		assert!(worst <= 2, "Coverage differs by up to {worst} levels from the gradient in the plane");
	}

	#[test]
	fn a_long_diagonal_region_lists_only_the_tiles_along_it() {
		// A thin band from corner to corner of a target 64 tiles square, whose bounding box spans every tile
		let tiles = UVec2::splat(64);
		let band = [DVec2::new(0., 1.), DVec2::new(1., 0.), DVec2::new(1024., 1023.), DVec2::new(1023., 1024.)];
		let mut listed = Vec::new();
		tiles_reached(&[band, band], tiles, &mut listed);

		let mut unique = listed.clone();
		unique.sort_unstable();
		unique.dedup();
		assert_eq!(unique.len(), listed.len(), "Each tile should be listed once");
		assert!(
			(0..64).all(|diagonal| listed.contains(&((diagonal * 64 + diagonal) as usize))),
			"Every tile on the diagonal should be listed"
		);
		assert!(listed.len() <= 64 * 4, "{} tiles listed, far more than lie along the band", listed.len());
	}

	/// A segment whose flattening at a tolerance ends in a sliver, which single precision shrinks to a point unless the target is centered on it.
	#[test]
	fn a_segment_whose_flattening_ends_in_a_sliver_charts_as_the_cpu_does() {
		let mut path = BezPath::new();
		path.move_to((0., 0.));
		path.curve_to((-53.5, 89.5), (-185.28684920995738, 138.882617430471), (0., 129.5));
		path.curve_to((278.0621592037743, 115.41939539787086), (179.56215920377426, 176.91939539787086), (180., 275.5));
		let stroke = Stroke::new(73.7);
		let chart = PathChart::new(&path, &stroke, 0.125);

		// Seen at about 1.64 pixels per unit, around where the segments meet
		let size = UVec2::new(300, 240);
		let pixels_to_stroke = DAffine2::from_translation(DVec2::new(-120., 60.)) * DAffine2::from_scale(DVec2::splat(1. / 1.636_329_38));
		let Some(gpu) = gpu_chart(&chart, pixels_to_stroke, size) else { return };

		let mut off = Vec::new();
		for y in 0..size.y {
			for x in 0..size.x {
				let Some((u, v)) = chart.drawn_chart_at(pixels_to_stroke.transform_point2(DVec2::new(x as f64 + 0.5, y as f64 + 0.5))) else {
					continue;
				};
				let [gpu_u, gpu_v, _, _] = gpu[(y * size.x + x) as usize];
				if (gpu_u as f64 - u).abs().max((gpu_v as f64 - v).abs()) > 1e-3 {
					off.push(format!("({x}, {y}): GPU ({gpu_u}, {gpu_v}), CPU ({u}, {v})"));
				}
			}
		}
		assert!(off.is_empty(), "{} pixels differ from the CPU's chart: {:?}", off.len(), &off[..off.len().min(5)]);
	}
}
