use core_types::WasmNotSend;
use core_types::runtime::Runtime;
use core_types::transform::Footprint;
use core_types::{CacheHash, Poll, RuntimeHandle, SourceId};
use futures::future::{AbortHandle, Abortable};
use glam::{DAffine2, UVec2};
use graph_craft::document::value::RenderOutputType;
use graphic_types::raster_types::{Brushwork, Image, Texture};
use rendering::backend::RenderBackend;
use rendering::pdf::{PdfImages, PdfPage, render_pdf_document};
use rendering::{Render, RenderParams, SvgRender, SvgRenderOutput};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use wgpu_executor::{CompleteRenderError, NoGpuError, WgpuExecutor, svg_placeholders_in_view};

/// The latest SVG of content drawing only the part of it in view, which evaluations for the same content and view (like those its readbacks wake) reuse,
/// keeping the IDs of its placeholders as content drawing all of itself keeps those of its cached intermediate SVG.
#[derive(Clone, Debug, Default)]
pub struct SvgInViewSlot(Arc<Mutex<Option<SvgInView>>>);

impl core_types::ResetData for SvgInViewSlot {
	fn reset_data(&self) {
		core_types::ResetData::reset_data(&self.0);
	}
}

struct SvgInView {
	content: Weak<dyn Render + Send + Sync>,
	/// Hashes the render parameters, which hold the view.
	key: u64,
	output: Arc<SvgRenderOutput>,
}

impl std::fmt::Debug for SvgInView {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.debug_struct("SvgInView").field("key", &self.key).finish_non_exhaustive()
	}
}

impl SvgInViewSlot {
	fn lock(&self) -> MutexGuard<'_, Option<SvgInView>> {
		self.0.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// Drops the latest SVG.
	pub fn clear(&self) {
		*self.lock() = None;
	}

	/// The SVG of the `content` drawn with the `render_params` that give it its view, drawn again only for other content or parameters.
	pub fn render(&self, content: &Arc<dyn Render + Send + Sync>, render_params: &RenderParams) -> Arc<SvgRenderOutput> {
		let mut hasher = DefaultHasher::new();
		render_params.cache_hash(&mut hasher);
		let key = hasher.finish();

		let mut latest = self.lock();
		if let Some(latest) = latest.as_ref().filter(|latest| latest.key == key && Weak::ptr_eq(&latest.content, &Arc::downgrade(content))) {
			return latest.output.clone();
		}

		let mut render = SvgRender::new();
		content.render_svg(&mut render, render_params);
		let output = Arc::new(SvgRenderOutput::from(render));
		*latest = Some(SvgInView {
			content: Arc::downgrade(content),
			key,
			output: output.clone(),
		});
		output
	}
}

/// The latest SVG or PDF render that needs maps and images from the GPU, kept across the render node's evaluations while a task reads them back.
/// A render of other content or for another view replaces it, cancelling the readback still underway for the one it replaced.
#[derive(Clone, Debug, Default)]
pub struct ReadbackSlot(Arc<Mutex<Option<Readback>>>);

impl core_types::ResetData for ReadbackSlot {
	fn reset_data(&self) {
		core_types::ResetData::reset_data(&self.0);
	}
}

#[derive(Debug)]
struct Readback {
	key: u64,
	/// The content rendered, where the key alone doesn't tell it apart, held weakly so its allocation can't go to other content meanwhile.
	content: Option<Weak<dyn Render + Send + Sync>>,
	finished: Option<Poll<RenderOutputType>>,
	/// The task reading the maps and images back, which there's none of without a GPU.
	task: Option<AbortHandle>,
}

impl Drop for Readback {
	fn drop(&mut self) {
		if let Some(task) = &self.task {
			task.abort();
		}
	}
}

impl Readback {
	/// Whether this is the readback of the render `key` names, of the `content` if given.
	fn is(&self, key: u64, content: Option<&Weak<dyn Render + Send + Sync>>) -> bool {
		let same_content = match (&self.content, content) {
			(Some(own), Some(content)) => Weak::ptr_eq(own, content),
			(own, content) => own.is_none() && content.is_none(),
		};
		self.key == key && same_content
	}
}

/// How a render polled the first time gets the maps and images it needs from the GPU.
enum ReadbackStart<F> {
	/// It needs none after all, so its partial output is all there is to it.
	Unneeded,
	/// It can't get them, which leaves it finished as it is.
	Without(Poll<RenderOutputType>),
	/// A task reads them back, finishing it.
	Task(F),
}

impl ReadbackSlot {
	fn lock(&self) -> MutexGuard<'_, Option<Readback>> {
		self.0.lock().unwrap_or_else(PoisonError::into_inner)
	}

	/// Drops the latest render, cancelling its readback if it's underway.
	pub fn clear(&self) {
		*self.lock() = None;
	}

	/// The SVG `output` with the maps and images the GPU renders for it in place of their placeholders, partial with the placeholders while a task reads them back.
	/// The task landing evaluates the render node again through its `source`. Placeholders in view not wholly filled fail the render if it's `for_export`.
	pub fn poll(&self, output: SvgRenderOutput, footprint: Footprint, executor: Option<WgpuExecutor>, for_export: bool, runtime: &RuntimeHandle, source: SourceId) -> Poll<RenderOutputType> {
		let svg = output.svg;
		let image_data: Vec<_> = output.image_data.into_iter().collect();

		if output.effect_maps.is_empty() && output.deferred_images.is_empty() {
			self.clear();
			return Poll::Final(RenderOutputType::Svg { svg, image_data });
		}

		// Evaluations of one render reuse its cached intermediate SVG, and the IDs generated for it set the key apart from other renders
		let mut hasher = DefaultHasher::new();
		svg.hash(&mut hasher);
		footprint.cache_hash(&mut hasher);
		for_export.hash(&mut hasher);
		let key = hasher.finish();

		let partial = RenderOutputType::Svg {
			svg: svg.clone(),
			image_data: image_data.clone(),
		};
		self.poll_readback(key, None, partial, runtime, source, || {
			let Some(executor) = executor else {
				if !svg_placeholders_in_view(&output.effect_maps, &output.deferred_images, footprint) {
					return ReadbackStart::Unneeded;
				}

				log::warn!("{NoGpuError}, so the SVG render can't fill the placeholders for its maps and images in view");
				return ReadbackStart::Without(with_unfilled_placeholders(RenderOutputType::Svg { svg, image_data }, NoGpuError, for_export));
			};
			let renders = executor.render_svg_placeholders(&output.effect_maps, &output.deferred_images, footprint);
			if renders.is_empty() {
				return ReadbackStart::Unneeded;
			}

			let (mut svg, mut image_data) = (svg, image_data);
			ReadbackStart::Task(async move {
				let filled = executor.substitute_svg_placeholders(&mut svg, &mut image_data, renders).await;
				let output = RenderOutputType::Svg { svg, image_data };
				match filled {
					Ok(()) => Poll::Final(output),
					Err(error) => with_unfilled_placeholders(output, error, for_export),
				}
			})
		})
	}

	/// The PDF of `content` with the images the GPU renders of what the PDF can't draw itself, partial without them while a task reads them back.
	/// The task landing evaluates the render node again through its `source`. Without a GPU to render the images, or if it fails to, the export fails rather than leaving them out.
	pub fn poll_pdf(
		&self,
		content: Arc<dyn Render + Send + Sync>,
		page: PdfPage,
		render_params: RenderParams,
		executor: Option<WgpuExecutor>,
		runtime: &RuntimeHandle,
		source: SourceId,
	) -> Poll<RenderOutputType> {
		let mut counted = CountedImages::default();
		let pdf = match render_pdf_document(content.as_ref(), &page, &render_params, &mut counted) {
			Ok(pdf) => pdf,
			Err(error) => return Poll::error(error),
		};
		if counted.0 == 0 {
			self.clear();
			return Poll::Final(RenderOutputType::Pdf { data: pdf });
		}

		// The document without its images and the content it's of set the key apart from other renders, since an edit to what only the images show leaves the document the same
		let mut hasher = DefaultHasher::new();
		pdf.hash(&mut hasher);
		page.size.to_array().map(f64::to_bits).hash(&mut hasher);
		page.transform.to_cols_array().map(f64::to_bits).hash(&mut hasher);
		page.raster_scale.to_bits().hash(&mut hasher);
		let key = hasher.finish();

		let partial = RenderOutputType::Pdf { data: pdf.clone() };
		self.poll_readback(key, Some(Arc::downgrade(&content)), partial, runtime, source, || {
			let Some(executor) = executor else {
				log::warn!("{NoGpuError}, so the PDF can't hold the images of what it can't draw itself");
				return ReadbackStart::Without(Poll::error(NoGpuError));
			};

			let mut rendered = RenderedImages {
				executor: &executor,
				textures: Vec::new(),
				failure: None,
			};
			if let Err(error) = render_pdf_document(content.as_ref(), &page, &render_params, &mut rendered) {
				return ReadbackStart::Without(Poll::error(error));
			}
			let RenderedImages { textures, failure, .. } = rendered;
			if let Some(failure) = failure {
				return ReadbackStart::Without(Poll::error(failure));
			}

			ReadbackStart::Task(async move {
				let mut images = Vec::with_capacity(textures.len());
				for texture in textures {
					match executor.try_download(Brushwork::new(texture)).await {
						Ok(image) => images.push(image),
						Err(error) => return Poll::error(error),
					}
				}

				match render_pdf_document(content.as_ref(), &page, &render_params, &mut ReadBackImages(images.into_iter())) {
					Ok(data) => Poll::Final(RenderOutputType::Pdf { data }),
					Err(error) => Poll::error(error),
				}
			})
		})
	}

	/// The finished output of the render `key` names, of the `content` if given, starting it with `start` the first time it's polled, and `partial` until its readback lands.
	fn poll_readback<F>(
		&self,
		key: u64,
		content: Option<Weak<dyn Render + Send + Sync>>,
		partial: RenderOutputType,
		runtime: &RuntimeHandle,
		source: SourceId,
		start: impl FnOnce() -> ReadbackStart<F>,
	) -> Poll<RenderOutputType>
	where
		F: Future<Output = Poll<RenderOutputType>> + WasmNotSend + 'static,
	{
		if self.lock().as_ref().is_none_or(|readback| !readback.is(key, content.as_ref())) {
			let readback = match start() {
				ReadbackStart::Unneeded => {
					self.clear();
					return Poll::Final(partial);
				}
				ReadbackStart::Without(finished) => {
					*self.lock() = Some(Readback {
						key,
						content,
						finished: Some(finished.clone()),
						task: None,
					});
					return finished;
				}
				ReadbackStart::Task(readback) => readback,
			};

			let (task, registration) = AbortHandle::new_pair();
			*self.lock() = Some(Readback {
				key,
				content: content.clone(),
				finished: None,
				task: Some(task),
			});

			// Held weakly, the slot is dropped along with the render node, which cancels the readback
			let slot = Arc::downgrade(&self.0);
			let task_content = content.clone();
			runtime.spawn(
				source,
				Box::pin(async move {
					if let Ok(finished) = Abortable::new(readback, registration).await
						&& let Some(slot) = slot.upgrade().map(ReadbackSlot)
						&& let Some(readback) = slot.lock().as_mut().filter(|readback| readback.is(key, task_content.as_ref()))
					{
						readback.finished = Some(finished);
					}
				}),
			);
		}

		let finished = self
			.lock()
			.as_ref()
			.filter(|readback| readback.is(key, content.as_ref()))
			.and_then(|readback| readback.finished.clone());
		finished.unwrap_or(Poll::Partial(partial))
	}
}

/// The SVG `output` with placeholders in view the GPU couldn't fill, which fail an export rather than leaving its content out, and which a view shows as they are.
fn with_unfilled_placeholders(output: RenderOutputType, error: impl Into<Box<dyn std::error::Error + Send + Sync>>, for_export: bool) -> Poll<RenderOutputType> {
	match for_export {
		true => Poll::error(error),
		false => Poll::Final(output),
	}
}

/// Counts the images a PDF asks for, without any to give it.
#[derive(Default)]
struct CountedImages(usize);

impl PdfImages for CountedImages {
	fn image(&mut self, _size: UVec2, _view: DAffine2, _draw: &mut dyn FnMut(&mut dyn RenderBackend)) -> Option<Image> {
		self.0 += 1;
		None
	}
}

/// Renders the images a PDF asks for on the GPU, for reading back before the PDF is drawn again.
struct RenderedImages<'a> {
	executor: &'a WgpuExecutor,
	/// The images in the order they're asked for, up to any failure.
	textures: Vec<Texture>,
	/// Why the first image that didn't render whole failed, after which no more are rendered.
	failure: Option<CompleteRenderError>,
}

impl PdfImages for RenderedImages<'_> {
	fn image(&mut self, size: UVec2, view: DAffine2, draw: &mut dyn FnMut(&mut dyn RenderBackend)) -> Option<Image> {
		if self.failure.is_none() {
			match self.executor.try_render_vello(size, view, &mut |scene| draw(scene)) {
				Ok(texture) => self.textures.push(texture),
				Err(error) => self.failure = Some(error),
			}
		}
		None
	}
}

/// The images read back for a PDF, in the order it asks for them.
struct ReadBackImages(std::vec::IntoIter<Image>);

impl PdfImages for ReadBackImages {
	fn image(&mut self, _size: UVec2, _view: DAffine2, _draw: &mut dyn FnMut(&mut dyn RenderBackend)) -> Option<Image> {
		self.0.next()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use core_types::blending::BlendMode;
	use core_types::list::{Item, List};
	use core_types::runtime::{AsyncRuntime, Spawn, Task};
	use core_types::{ATTR_TRANSFORM, Color};
	use glam::{DAffine2, DVec2, UVec2};
	use graphic_types::raster_types::{Image, PixelGrid};
	use graphic_types::{Adjustment, Effect, EffectOperation, stamp_effect};
	use rendering::pdf::DEFAULT_PIXELS_PER_INCH;
	use rendering::{Render, RenderParams, SvgRender};

	/// Holds the tasks the runtime spawns until a test runs them.
	#[derive(Default)]
	struct HeldTasks(Mutex<Vec<Task>>);

	impl Spawn for HeldTasks {
		fn spawn(&self, task: Task) {
			self.0.lock().unwrap().push(task);
		}
	}

	impl HeldTasks {
		fn take(&self) -> Vec<Task> {
			std::mem::take(&mut *self.0.lock().unwrap())
		}
	}

	/// An SVG of an orange square casting a shadow, then drained of its color by Vibrance, which no SVG filter can carry out after the shadow.
	fn deferred_svg() -> SvgRenderOutput {
		let shadow = EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::default(),
			angle: 180.,
			distance: 4.,
			spread: 0.,
			size: 0.,
			contour: Default::default(),
			knockout: true,
		};
		let mut item =
			Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::from_gamma_srgb_channels(1., 0.5, 0., 1.)))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
		stamp_effect(&mut item, Effect::new(&shadow));
		stamp_effect(&mut item, Effect::new(&EffectOperation::Adjustment(Adjustment::Vibrance { vibrance: 0., saturation: -100. })));

		let mut render = SvgRender::new();
		let render_params = RenderParams {
			for_export: true,
			..Default::default()
		};
		List::new_from_item(item).render_svg(&mut render, &render_params);
		SvgRenderOutput::from(render)
	}

	/// The same render's output again, as another evaluation of the render node gets it.
	fn again(output: &SvgRenderOutput) -> SvgRenderOutput {
		SvgRenderOutput {
			svg: output.svg.clone(),
			svg_defs: output.svg_defs.clone(),
			image_data: output.image_data.clone(),
			effect_maps: output.effect_maps.clone(),
			deferred_images: output.deferred_images.clone(),
		}
	}

	/// A view of the document at the identity transform, `size` pixels across.
	fn view(size: u32) -> Footprint {
		Footprint {
			transform: DAffine2::IDENTITY,
			resolution: UVec2::splat(size),
			..Default::default()
		}
	}

	#[test]
	fn an_svg_render_is_partial_until_its_readback_lands() {
		let Some(executor) = futures::executor::block_on(WgpuExecutor::for_tests()) else { return };
		let tasks = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(tasks.clone());
		let slot = ReadbackSlot::default();
		let output = deferred_svg();
		let poll = || slot.poll(again(&output), view(32), Some(executor.clone()), false, &runtime.handle(), SourceId(1));

		// Until the readback lands, the SVG keeps its placeholders, and evaluating the same render again doesn't read it back again
		for _ in 0..2 {
			let Poll::Partial(RenderOutputType::Svg { svg, .. }) = poll() else {
				panic!("expected a partial SVG")
			};
			assert!(svg.contains("deferred-image"), "{svg}");
		}
		let spawned = tasks.take();
		assert_eq!(spawned.len(), 1, "the readback should be spawned once");

		spawned.into_iter().for_each(futures::executor::block_on);
		let Poll::Final(RenderOutputType::Svg { svg, .. }) = poll() else {
			panic!("expected a finished SVG")
		};
		assert!(svg.contains("data:image/png;base64,") && !svg.contains("deferred-image"), "{svg}");
	}

	#[test]
	fn evaluations_of_a_stroke_painted_in_view_draw_the_same_placeholder_so_its_readback_finishes_it() {
		use core_types::ATTR_EFFECTS;
		use core_types::list::ATTR_APPEARANCE;
		use graphic_types::vector_types::kurbo::{Rect, Shape};
		use graphic_types::vector_types::vector::style::Stroke;
		use graphic_types::{Appearance, Coverage, Effects, Graphic, NoiseDistribution, Vector};

		let Some(executor) = futures::executor::block_on(WgpuExecutor::new()) else { return };
		let tasks = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(tasks.clone());
		let (slot, in_view) = (ReadbackSlot::default(), SvgInViewSlot::default());

		// A square stroked with grained red, whose endless paint draws only the part of it in view, taking the GPU's image
		let speckle = EffectOperation::Speckle {
			amount: 50.,
			distribution: NoiseDistribution::Uniform,
			monochromatic: false,
			seed: 0,
		};
		let paint = Graphic::Color(Item::new_from_element(Color::RED).with_attribute(ATTR_EFFECTS, Effects::from_operations([speckle])));
		let mut square = Vector::item_from_bezpath(&Rect::new(0., 0., 100., 100.).to_path(0.1));
		square.set_attribute(ATTR_APPEARANCE, Appearance::new_single(Coverage::new_stroke(&Stroke::new(10.)), paint));
		let content: Arc<dyn Render + Send + Sync> = Arc::new(List::new_from_item(square));

		let render_params = RenderParams {
			view: Some(view(160)),
			..Default::default()
		};
		let evaluate = || {
			let output = in_view.render(&content, &render_params);
			slot.poll(again(&output), view(160), Some(executor.clone()), false, &runtime.handle(), SourceId(1))
		};

		// The first evaluation draws the stroke's placeholder and reads its image back
		assert!(matches!(evaluate(), Poll::Partial(_)));
		tasks.take().into_iter().for_each(futures::executor::block_on);

		// The evaluation the readback wakes draws the same placeholder, which the image fills
		let Poll::Final(RenderOutputType::Svg { svg, .. }) = evaluate() else {
			panic!("expected a finished SVG")
		};
		assert!(svg.contains("data:image/png") && !svg.contains("deferred-image"), "{svg}");
		assert!(tasks.take().is_empty(), "nothing should be read back again");
	}

	#[test]
	fn placeholders_left_unfilled_fail_an_export_but_show_in_a_view() {
		let tasks = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(tasks.clone());
		let slot = ReadbackSlot::default();
		let output = deferred_svg();

		// Without a GPU, an export fails rather than leaving out what the placeholder stands for
		let export = slot.poll(again(&output), view(32), None, true, &runtime.handle(), SourceId(1));
		assert!(matches!(export, Poll::Error(_)), "the export should fail");

		let Poll::Final(RenderOutputType::Svg { svg, .. }) = slot.poll(again(&output), view(32), None, false, &runtime.handle(), SourceId(1)) else {
			panic!("expected the view's SVG")
		};
		assert!(svg.contains("deferred-image"), "the view should show the placeholder: {svg}");

		// An export with its placeholder out of view has nothing left out
		let elsewhere = Footprint {
			transform: DAffine2::from_translation(DVec2::splat(-1000.)),
			..view(32)
		};
		assert!(matches!(slot.poll(again(&output), elsewhere, None, true, &runtime.handle(), SourceId(1)), Poll::Final(_)));
		assert!(tasks.take().is_empty(), "nothing can be read back");
	}

	#[test]
	fn evaluations_of_content_in_view_draw_the_same_placeholders_so_its_readback_finishes_them() {
		let Some(executor) = futures::executor::block_on(WgpuExecutor::for_tests()) else { return };
		let tasks = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(tasks.clone());
		let (slot, in_view) = (ReadbackSlot::default(), SvgInViewSlot::default());
		let content: Arc<dyn Render + Send + Sync> = Arc::new(List::new_from_element(graphic_types::Generator::Noise));
		let render_params = RenderParams {
			for_export: true,
			view: Some(view(32)),
			..Default::default()
		};
		let evaluate = || {
			let output = in_view.render(&content, &render_params);
			slot.poll(again(&output), view(32), Some(executor.clone()), false, &runtime.handle(), SourceId(1))
		};

		// The first evaluation draws the generator's placeholder and reads its image back
		assert!(matches!(evaluate(), Poll::Partial(_)));
		tasks.take().into_iter().for_each(futures::executor::block_on);

		// The evaluation the readback wakes draws the same placeholder, which the image fills
		let Poll::Final(RenderOutputType::Svg { svg, .. }) = evaluate() else {
			panic!("expected a finished SVG")
		};
		assert!(svg.contains("data:image/png;base64,") && !svg.contains("deferred-image"), "{svg}");
		assert!(tasks.take().is_empty(), "nothing should be read back again");
	}

	#[test]
	fn a_render_for_another_view_cancels_the_readback_of_the_one_it_replaces() {
		let Some(executor) = futures::executor::block_on(WgpuExecutor::for_tests()) else { return };
		let tasks = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(tasks.clone());
		let slot = ReadbackSlot::default();
		let output = deferred_svg();
		let poll = |size| slot.poll(again(&output), view(size), Some(executor.clone()), false, &runtime.handle(), SourceId(1));

		assert!(matches!(poll(32), Poll::Partial(_)));
		assert!(matches!(poll(64), Poll::Partial(_)));
		let spawned = tasks.take();
		assert_eq!(spawned.len(), 2);

		// The first view's readback, cancelled, leaves nothing finished, so that view reads back anew
		let mut spawned = spawned.into_iter();
		futures::executor::block_on(spawned.next().unwrap());
		assert!(matches!(poll(32), Poll::Partial(_)), "the cancelled readback shouldn't finish its view");
		assert_eq!(tasks.take().len(), 1, "the first view should be read back anew");

		// The second view's readback was cancelled in turn by the first view replacing it
		futures::executor::block_on(spawned.next().unwrap());
		assert!(matches!(poll(64), Poll::Partial(_)), "the second view should be read back anew too");
	}

	#[test]
	fn a_readback_underway_is_cancelled_once_its_slot_is_dropped() {
		let Some(executor) = futures::executor::block_on(WgpuExecutor::for_tests()) else { return };
		let tasks = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(tasks.clone());
		let slot = ReadbackSlot::default();

		let render = slot.poll(deferred_svg(), view(32), Some(executor), false, &runtime.handle(), SourceId(1));
		assert!(matches!(render, Poll::Partial(_)));
		let readback = slot.lock().as_ref().unwrap().task.clone().unwrap();

		// A render node that's removed drops its slot while the task reading back for it is still to run
		drop(slot);
		assert!(readback.is_aborted(), "the task shouldn't keep the readback of a removed render node going");
		tasks.take().into_iter().for_each(futures::executor::block_on);
	}

	#[test]
	fn a_pdf_render_embeds_images_of_effects_once_its_readback_lands() {
		let Some(executor) = futures::executor::block_on(WgpuExecutor::new()) else { return };
		let tasks = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(tasks.clone());
		let slot = ReadbackSlot::default();

		// The orange square casting a shadow, which no PDF can draw itself
		let shadow = EffectOperation::DropShadow {
			color: Color::BLACK,
			blend_mode: BlendMode::default(),
			angle: 180.,
			distance: 4.,
			spread: 0.,
			size: 0.,
			contour: Default::default(),
			knockout: true,
		};
		let mut item =
			Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::from_gamma_srgb_channels(1., 0.5, 0., 1.)))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
		stamp_effect(&mut item, Effect::new(&shadow));
		let content: Arc<dyn Render + Send + Sync> = Arc::new(List::new_from_item(item));

		let page = PdfPage::new(DVec2::splat(32.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
		let poll = || slot.poll_pdf(content.clone(), page, RenderParams::default(), Some(executor.clone()), &runtime.handle(), SourceId(1));
		let embeds_image = |pdf: &[u8]| pdf.windows(b"/Subtype/Image".len()).any(|window| window == b"/Subtype/Image");

		// Until the readback lands, the PDF lacks the image, and evaluating the same render again doesn't read it back again
		for _ in 0..2 {
			let Poll::Partial(RenderOutputType::Pdf { data }) = poll() else {
				panic!("expected a partial PDF")
			};
			assert!(!embeds_image(&data), "the partial PDF shouldn't have the image yet");
		}
		let spawned = tasks.take();
		assert_eq!(spawned.len(), 1, "the readback should be spawned once");

		spawned.into_iter().for_each(futures::executor::block_on);
		let Poll::Final(RenderOutputType::Pdf { data }) = poll() else { panic!("expected a finished PDF") };
		assert!(embeds_image(&data), "the finished PDF should embed the image of the square and its shadow");
	}

	#[test]
	fn a_pdf_gets_the_gpus_blend_of_layers_reading_what_lies_beneath_them() {
		let Some(executor) = futures::executor::block_on(WgpuExecutor::new()) else { return };

		let square = |[red, green, blue]: [u8; 3]| {
			let color = Color::from_gamma_srgb_channels(red as f32 / 255., green as f32 / 255., blue as f32 / 255., 1.);
			Item::new_from_element(Image::new(PixelGrid::new(2, 2, color))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(20.)))
		};
		let burned = square([200, 230, 180]).with_attribute(core_types::list::ATTR_BLEND_MODE, BlendMode::LinearBurn);
		let mut glass = square([255, 255, 255]).with_attribute(core_types::list::ATTR_OPACITY_FILL, 0_f64);
		let background_blur = EffectOperation::BackgroundBlur {
			radius: 2.,
			box_blur: false,
			gamma: false,
		};
		stamp_effect(&mut glass, Effect::new(&background_blur));

		// Linear Burn sums the colors and takes away white, and glass over an even color shows that color
		for (name, layer, expected) in [("Linear Burn", burned, [145, 75, 0]), ("Background Blur", glass, [200, 100, 50])] {
			let mut content = List::new_from_item(square([200, 100, 50]));
			content.push(layer);

			let mut rendered = RenderedImages {
				executor: &executor,
				textures: Vec::new(),
				failure: None,
			};
			let page = PdfPage::new(DVec2::splat(20.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
			render_pdf_document(&content, &page, &RenderParams::default(), &mut rendered).expect("the PDF is written");

			let middles: Vec<[u8; 4]> = (rendered.textures.into_iter())
				.map(|texture| {
					let image: Image = futures::executor::block_on(executor.try_download(Brushwork::new(texture))).expect("the image reads back");
					let (pixels, width, height) = image.to_flat_u8();
					let middle = 4 * (height / 2 * width + width / 2) as usize;
					std::array::from_fn(|channel| pixels[middle + channel])
				})
				.collect();
			let [beneath, blended] = middles[..] else {
				panic!("{name} should take two images, not {}", middles.len())
			};

			let near = |pixel: [u8; 4], [red, green, blue]: [u8; 3]| pixel.iter().zip([red, green, blue, 255]).all(|(a, b)| a.abs_diff(b) <= 2);
			assert!(near(beneath, [200, 100, 50]), "{name} lies over {beneath:?}");
			assert!(near(blended, expected), "{name} shows {blended:?} rather than {expected:?}");
		}
	}

	#[test]
	fn a_pdf_of_content_whose_effects_change_reads_its_images_back_again() {
		let Some(executor) = futures::executor::block_on(WgpuExecutor::new()) else { return };
		let tasks = Arc::new(HeldTasks::default());
		let runtime = AsyncRuntime::new(tasks.clone());
		let slot = ReadbackSlot::default();

		// A square casting a shadow of `color`, which only the PDF's image shows
		let shadowed = |color: Color| -> Arc<dyn Render + Send + Sync> {
			let shadow = EffectOperation::DropShadow {
				color,
				blend_mode: BlendMode::default(),
				angle: 180.,
				distance: 4.,
				spread: 0.,
				size: 0.,
				contour: Default::default(),
				knockout: true,
			};
			let mut item = Item::new_from_element(Image::new(PixelGrid::new(2, 2, Color::WHITE))).with_attribute(ATTR_TRANSFORM, DAffine2::from_scale(DVec2::splat(10.)));
			stamp_effect(&mut item, Effect::new(&shadow));
			Arc::new(List::new_from_item(item))
		};
		let page = PdfPage::new(DVec2::splat(32.), DAffine2::IDENTITY, 1., DEFAULT_PIXELS_PER_INCH);
		let poll = |content: &Arc<dyn Render + Send + Sync>| slot.poll_pdf(content.clone(), page, RenderParams::default(), Some(executor.clone()), &runtime.handle(), SourceId(1));

		let black = shadowed(Color::BLACK);
		assert!(matches!(poll(&black), Poll::Partial(_)));
		tasks.take().into_iter().for_each(futures::executor::block_on);
		assert!(matches!(poll(&black), Poll::Final(_)), "the first content's images should have landed");

		// Another shadow color leaves the PDF without its images the same, yet the edited content waits for images of its own
		let red = shadowed(Color::RED);
		assert!(matches!(poll(&red), Poll::Partial(_)), "the edited content shouldn't take the earlier images");
		assert_eq!(tasks.take().len(), 1, "the edited content's images should be read back");
	}
}
