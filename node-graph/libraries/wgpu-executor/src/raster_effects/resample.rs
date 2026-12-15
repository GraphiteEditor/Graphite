//! The passes of the effects that resample the content from elsewhere than nearby, like blurs along lines and arcs, with the kernels of `raster_kernels::resample`.

use super::EffectsPass;
use crate::raster_kernel::{FILTERABLE_FORMAT, MAX_FRAME_SIDE, run_raster_kernel_with_format};
use core_types::NodeError;
use glam::{DAffine2, DVec2, UVec2};
use graphic_types::resampling::{DisplacementField, FrameWarp, HalftoneScreen, MAX_PIXELATION_TABLE_CELLS, MotionBlurShear, RadialBlur, WarpGrid, pixelate_cells, warp_frame};
use graphic_types::warp::Warp;
use graphic_types::{EffectOperation, Graphic};
use raster_kernels::effects::{Fade, PremultipliedGamma, PremultipliedLinear};
use raster_kernels::filters::{FadedByShares, FillShares};
use raster_kernels::resample::{
	AtFullCoverage, DisplacePass, FrameWarpPass, HalftoneDots, HalftonePass, HalftoneTone, MotionBlurPass, MotionBlurRuns, PixelateAverages, PixelatePass, RadialBlurPass, WarpPass,
};
use raster_types::{GPU, Raster};

impl EffectsPass<'_> {
	/// Carries out a resampling effect on the full-strength content and the faded fill, after what lies beneath joins them, in linear light unless `gamma`.
	fn resample(&mut self, gamma: bool, resampled: impl Fn(&Self, &Raster<GPU>) -> Result<Raster<GPU>, NodeError>) -> Result<(), NodeError> {
		self.merge_beneath()?;

		let in_light = |pass: &Self, image: &Raster<GPU>| match gamma {
			true => resampled(pass, image),
			false => {
				let linear = pass.run(&PremultipliedLinear {}, &[image])?;
				let resampled = resampled(pass, &linear)?;
				pass.run(&PremultipliedGamma {}, &[&resampled])
			}
		};

		self.full = in_light(self, &self.full)?;
		if let Some(filled) = &self.filled {
			self.filled = Some(in_light(self, filled)?);
		}
		Ok(())
	}

	/// Smears the content along a line `distance` long at `angle` degrees, by two shears around a box, with the shears anchored at the content's origin so they move with it.
	pub(super) fn motion_blur(&mut self, angle: f64, distance: f64, gamma: bool) -> Result<(), NodeError> {
		let shear = match self.motion_box {
			// A lane laid along the line averages a box along its x axis, as long as the blur's, centered on each pixel
			Some(length) => MotionBlurShear {
				vertical: false,
				slope: 0.,
				length: length - 1.,
				phase: 0.,
				lean: 0.,
			},
			None => match MotionBlurShear::new(angle, distance, self.lengths_to_pixels, self.content_origin) {
				Some(shear) => shear,
				None => return Ok(()),
			},
		};

		self.resample(gamma, |pass, image| {
			let [shear_pass, box_pass, shear_back] = MotionBlurPass::passes(&shear);
			let sheared = pass.run(&shear_pass, &[image])?;

			// A long box reads its samples in runs, each averaged once along the line, rather than one by one
			let boxed = match MotionBlurRuns::new(&shear) {
				Some(box_of_runs) => {
					let runs = pass.run(&MotionBlurPass::runs(&shear, box_of_runs.run), &[&sheared])?;
					pass.run(&box_of_runs, &[&sheared, &runs])?
				}
				None => pass.run(&box_pass, &[&sheared])?,
			};
			pass.run(&shear_back, &[&boxed])
		})
	}

	/// Smears the content along the radial `blur`'s arcs or lines, placed in the effect space measured from the content's origin.
	pub(super) fn radial_blur(&mut self, blur: &RadialBlur, gamma: bool) -> Result<(), NodeError> {
		let kernels = RadialBlurPass::passes(blur, self.pixels_to_effect().inverse(), self.size);
		self.resample(gamma, |pass, image| {
			let mut image = image.clone();
			for kernel in &kernels {
				image = pass.run(kernel, &[&image])?;
			}
			Ok(image)
		})
	}
}

impl EffectsPass<'_> {
	/// Warps the content within the frame its `transform` places in the effect space, measured from the content's origin, in the channels the passes keep, as PSD warps.
	/// Where the frame collapses, the warps leave the content as it is, except Polar Coordinates, which clears everything outside its frame.
	pub(super) fn frame_warp(&mut self, warp: &FrameWarp, transform: DAffine2) -> Result<(), NodeError> {
		let square = warp_frame(transform, self.pixels_to_effect().inverse());
		let clears = matches!(warp, FrameWarp::Polar { .. });

		match square {
			Some(square) => {
				let kernel = FrameWarpPass::new(warp, &square);
				self.resample(true, |pass, image| pass.run(&kernel, &[image]))
			}
			None if clears => self.resample(true, |pass, image| pass.run(&Fade { amount: 0. }, &[image])),
			None => Ok(()),
		}
	}
}

impl EffectsPass<'_> {
	/// Moves each point of the content by a displacement relative to the content's frame: a procedural field, or the maps `render_paint` renders over the same pixels.
	/// Without a frame, nothing moves, though the maps are still rendered so those of the effects after stay matched to them.
	pub(super) fn displace(&mut self, operation: &EffectOperation, render_paint: &mut dyn FnMut(usize, &Graphic) -> Result<Raster<GPU>, NodeError>) -> Result<(), NodeError> {
		let mut maps = Vec::new();
		for (map, movement) in operation.displacement_maps().into_iter().flatten() {
			maps.push((render_paint(self.drawn_paints, map)?, movement));
			self.drawn_paints += 1;
		}
		let Some(frame) = self.frame else { return Ok(()) };

		let kernel = match (DisplacementField::of(operation), operation) {
			(Some((field, edge_mode)), _) => DisplacePass::field(&field, &frame, edge_mode),
			(None, EffectOperation::Displace { edge_mode, .. }) => DisplacePass::maps(&maps.iter().map(|(_, movement)| *movement).collect::<Vec<_>>(), &frame, *edge_mode),
			_ => return Ok(()),
		};
		self.resample(true, |pass, image| {
			let first = maps.first().map_or(image, |(map, _)| map);
			let second = maps.get(1).map_or(image, |(map, _)| map);
			pass.run(&kernel, &[image, first, second])
		})
	}
}

impl EffectsPass<'_> {
	/// Carries the content within the square the Warp's `transform` places in the effect space, measured from the content's origin, through its patch, clearing all else.
	pub(super) fn warp(&mut self, warp: &Warp, transform: DAffine2) -> Result<(), NodeError> {
		// Where its square collapses, or its patch can't be placed, it clears everything
		let square = warp_frame(transform, self.pixels_to_effect().inverse());
		let pass = square.and_then(|square| WarpGrid::new(&warp.mesh(square.size), &square).map(|grid| WarpPass::new(&grid, &square)));

		match pass {
			Some(kernel) => self.resample(true, |pass, image| pass.run(&kernel, &[image])),
			None => self.resample(true, |pass, image| pass.run(&Fade { amount: 0. }, &[image])),
		}
	}
}

/// The most cells along either side of a pixelation's table, which the texture holding it fits.
const MAX_TABLE_SIDE: usize = MAX_FRAME_SIDE as usize;

impl EffectsPass<'_> {
	/// Breaks the content into square cells of `cell_size` along the sides of its frame, with a corner at `offset` from its origin, each filled with the average of the content within it on its side of the frame's edge.
	/// Without a frame, or with more cells than a table holds, it leaves the content as it is.
	pub(super) fn pixelate(&mut self, cell_size: f64, offset: DVec2) -> Result<(), NodeError> {
		let Some(frame) = self.frame else { return Ok(()) };

		// Cells no wider than a pixel along either axis hold a pixel each, so they change nothing
		let spans = DVec2::new(self.lengths_to_pixels.row(0).length(), self.lengths_to_pixels.row(1).length());
		if cell_size * spans.max_element() <= 1. {
			return Ok(());
		}

		let size = self.size.as_dvec2();
		let (first, count) = pixelate_cells(cell_size, offset, size.x, size.y, &frame);
		if count[0] > MAX_TABLE_SIDE || count[1].saturating_mul(2) > MAX_TABLE_SIDE {
			return Ok(());
		}
		let table_size = UVec2::new(count[0] as u32, 2 * count[1] as u32);
		let averages = PixelateAverages::new(cell_size, offset, &frame, first, count);
		let kernel = PixelatePass::new(cell_size, offset, &frame, first, count);

		self.resample(true, |pass, image| {
			let table = run_raster_kernel_with_format(&averages, Self::inputs(&[image]), table_size, FILTERABLE_FORMAT, pass.pipeline)?;
			pass.run(&kernel, &[image, &table])
		})
	}

	/// Prints each color channel of the content as dots of ink on a white ground, each on its own screen turned about its frame, or as the tone they'd average to where they lie too close together to print.
	/// The fill fades the printed dots by each pixel's share of the content it left, rather than printing the faded content's fainter dots. Without a frame, it leaves the content as it is.
	pub(super) fn color_halftone(&mut self, operation: &EffectOperation) -> Result<(), NodeError> {
		let (Some(frame), Some(screens)) = (self.frame, HalftoneScreen::of(operation)) else {
			return Ok(());
		};
		self.merge_beneath()?;

		let size = self.size.as_dvec2();
		let cells = screens.map(|screen| screen.cells(size.x, size.y, &frame));
		let count = [0, 1].map(|axis| cells.iter().map(|(_, count)| count[axis]).max().unwrap_or(1));
		let fits = count[0] <= MAX_TABLE_SIDE && count[1].saturating_mul(3) <= MAX_TABLE_SIDE && count[0].saturating_mul(count[1]).saturating_mul(3) <= MAX_PIXELATION_TABLE_CELLS;
		let prints = fits && screens.iter().all(|screen| screen.prints_dots(&frame));
		let kernels = prints.then(|| {
			let first = cells.map(|(first, _)| first);
			(HalftoneDots::new(&screens, &frame, first, count), HalftonePass::new(&screens, &frame, first, count))
		});
		let printed = |image: &Raster<GPU>| match &kernels {
			Some((dots, kernel)) => {
				let table_size = UVec2::new(count[0] as u32, 3 * count[1] as u32);
				let table = run_raster_kernel_with_format(dots, Self::inputs(&[image]), table_size, wgpu::TextureFormat::Rgba32Float, self.pipeline)?;
				self.run(kernel, &[image, &table])
			}
			None => self.run(&HalftoneTone {}, &[image]),
		};

		let full = self.full.clone();
		let printed_full = printed(&full)?;
		if let Some(filled) = &self.filled {
			let shares = self.run(&FillShares {}, &[filled, &full])?;
			let unfaded = self.run(&AtFullCoverage {}, &[filled, &full])?;
			let printed_filled = printed(&unfaded)?;
			self.filled = Some(self.run(&FadedByShares {}, &[&printed_filled, &printed_full, &shares])?);
		}
		self.full = printed_full;
		Ok(())
	}
}
