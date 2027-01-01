use egui::{Context, FullOutput};
use egui_wgpu::{Renderer as EguiRenderer, RendererOptions, ScreenDescriptor};

const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

pub(crate) struct Renderer {
	device: wgpu::Device,
	queue: wgpu_sync::Queue,
	renderer: EguiRenderer,
	target: Option<wgpu::Texture>,
}

impl Renderer {
	pub(crate) fn new(device: &wgpu::Device, queue: wgpu_sync::Queue) -> Self {
		let options = RendererOptions {
			dithering: false,
			..Default::default()
		};
		Self {
			device: device.clone(),
			queue,
			renderer: EguiRenderer::new(device, TARGET_FORMAT, options),
			target: None,
		}
	}

	pub(crate) fn render(&mut self, ctx: &Context, mut output: FullOutput, size: (u32, u32)) -> wgpu::Texture {
		let target = target_texture(&self.device, &mut self.target, size, "ui_egui_target");
		let pixels_per_point = output.pixels_per_point;
		let primitives = ctx.tessellate(std::mem::take(&mut output.shapes), pixels_per_point);
		let screen = ScreenDescriptor {
			size_in_pixels: [size.0, size.1],
			pixels_per_point,
		};

		let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("ui_egui") });
		{
			let queue = self.queue.lock();
			for (id, deltas) in &output.textures_delta.set {
				for delta in deltas {
					self.renderer.update_texture(&self.device, &queue, *id, delta);
				}
			}
			let buffers = self.renderer.update_buffers(&self.device, &queue, &mut encoder, &primitives, &screen);
			debug_assert!(buffers.is_empty(), "nothing draws through paint callbacks");
		}

		let view = target.create_view(&wgpu::TextureViewDescriptor::default());
		{
			let mut pass = encoder
				.begin_render_pass(&wgpu::RenderPassDescriptor {
					label: Some("ui_egui"),
					color_attachments: &[Some(wgpu::RenderPassColorAttachment {
						view: &view,
						resolve_target: None,
						ops: wgpu::Operations {
							load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
							store: wgpu::StoreOp::Store,
						},
						depth_slice: None,
					})],
					depth_stencil_attachment: None,
					occlusion_query_set: None,
					timestamp_writes: None,
					multiview_mask: None,
				})
				.forget_lifetime();
			self.renderer.render(&mut pass, &primitives, &screen);
		}
		self.queue.submit([encoder.finish()]);

		for id in &output.textures_delta.free {
			self.renderer.free_texture(id);
		}
		output.textures_delta.clear();

		target
	}
}

fn target_texture(device: &wgpu::Device, cached: &mut Option<wgpu::Texture>, size: (u32, u32), label: &str) -> wgpu::Texture {
	if let Some(target) = cached
		&& (target.width(), target.height()) == size
	{
		return target.clone();
	}
	let target = device.create_texture(&wgpu::TextureDescriptor {
		label: Some(label),
		size: wgpu::Extent3d {
			width: size.0,
			height: size.1,
			depth_or_array_layers: 1,
		},
		mip_level_count: 1,
		sample_count: 1,
		dimension: wgpu::TextureDimension::D2,
		format: TARGET_FORMAT,
		usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
		view_formats: &[],
	});
	*cached = Some(target.clone());
	target
}
