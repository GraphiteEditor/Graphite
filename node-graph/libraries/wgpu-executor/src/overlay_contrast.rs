use crate::vello_render::TEXTURE_FORMAT;
use crate::{Texture, WgpuExecutor};
use glam::UVec2;

/// The pass recoloring the artwork beneath an overlay's marks so the marks show over any color.
pub(crate) struct OverlayContrast {
	bind_group_layout: wgpu::BindGroupLayout,
	pipeline: wgpu::RenderPipeline,
	/// One transparent pixel, in place of any texture there isn't.
	nothing: wgpu::Texture,
}

impl OverlayContrast {
	pub(crate) fn new(device: &wgpu::Device) -> Self {
		let shader = device.create_shader_module(wgpu::include_wgsl!("overlay_contrast.wgsl"));

		let texture_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Float { filterable: false },
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: false,
			},
			count: None,
		};
		let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("overlay_contrast_bind_group_layout"),
			entries: &[texture_entry(0), texture_entry(1), texture_entry(2)],
		});
		let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
			label: Some("overlay_contrast_pipeline_layout"),
			bind_group_layouts: &[Some(&bind_group_layout)],
			immediate_size: 0,
		});

		let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
			label: Some("overlay_contrast_pipeline"),
			layout: Some(&pipeline_layout),
			vertex: wgpu::VertexState {
				module: &shader,
				entry_point: Some("vertex"),
				compilation_options: Default::default(),
				buffers: &[],
			},
			fragment: Some(wgpu::FragmentState {
				module: &shader,
				entry_point: Some("recolor_beneath_marks"),
				compilation_options: Default::default(),
				targets: &[Some(wgpu::ColorTargetState {
					format: TEXTURE_FORMAT,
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

		// It's transparent without being written to, since textures begin as zeros
		let nothing = device.create_texture(&wgpu::TextureDescriptor {
			label: Some("overlay_contrast_nothing"),
			size: wgpu::Extent3d {
				width: 1,
				height: 1,
				depth_or_array_layers: 1,
			},
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: TEXTURE_FORMAT,
			usage: wgpu::TextureUsages::TEXTURE_BINDING,
			view_formats: &[],
		});

		Self { bind_group_layout, pipeline, nothing }
	}

	/// A copy of `artwork` drawn over by `pins` and then `marks`, each of the marks' pixels in the color contrasting with what's beneath it.
	/// All have straight alpha, and it's the size of the first there is, or `None` without any.
	pub(crate) fn run(&self, executor: &WgpuExecutor, artwork: Option<&Texture>, pins: Option<&Texture>, marks: Option<&Texture>) -> Option<Texture> {
		let device = &executor.context().device;
		let sized = artwork.or(pins).or(marks)?;
		let target = executor.request_texture(UVec2::new(sized.width(), sized.height()));

		let view = |texture: &wgpu::Texture| texture.create_view(&wgpu::TextureViewDescriptor::default());
		let view_of = |texture: Option<&Texture>| texture.map_or_else(|| view(&self.nothing), |texture| view(texture));
		let (artwork_view, pins_view, marks_view, target_view) = (view_of(artwork), view_of(pins), view_of(marks), view(&target));

		let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
			label: Some("overlay_contrast_bind_group"),
			layout: &self.bind_group_layout,
			entries: &[
				wgpu::BindGroupEntry {
					binding: 0,
					resource: wgpu::BindingResource::TextureView(&artwork_view),
				},
				wgpu::BindGroupEntry {
					binding: 1,
					resource: wgpu::BindingResource::TextureView(&pins_view),
				},
				wgpu::BindGroupEntry {
					binding: 2,
					resource: wgpu::BindingResource::TextureView(&marks_view),
				},
			],
		});

		let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("overlay_contrast") });
		{
			let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("overlay_contrast_pass"),
				color_attachments: &[Some(wgpu::RenderPassColorAttachment {
					view: &target_view,
					resolve_target: None,
					ops: wgpu::Operations {
						load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
						store: wgpu::StoreOp::Store,
					},
					depth_slice: None,
				})],
				depth_stencil_attachment: None,
				timestamp_writes: None,
				occlusion_query_set: None,
				multiview_mask: None,
			});
			pass.set_pipeline(&self.pipeline);
			pass.set_bind_group(0, &bind_group, &[]);
			pass.draw(0..3, 0..1);
		}
		executor.context().queue.lock().submit([encoder.finish()]);

		Some(target)
	}
}
