//! Records the passes that resample an item's content from elsewhere than nearby. Their shaders are in `vello_resample.wgsl`.

use super::{PARAMETER_TAPS, Parameters, PassRecorder, SUMS_FORMAT, WORKING_FORMAT};
use glam::{DAffine2, DVec2, UVec2};
use graphic_types::resampling::{
	DISPLACEMENT_NEUTRAL_LEVEL, DisplacementField, EffectFrame, FrameWarp, HALFTONE_BOX_NUDGE, HalftoneScreen, MAX_AVERAGED_PIXELS, MAX_WAVE_GENERATORS, RadialBlur, RadialBlurMethod, tie_nudge,
};
use graphic_types::vector_types::GradientSpread;
use raster_kernels::resample_kernels::{MotionBlurShear, PixelateCells, halftone_cells, halftone_table_count, pixelation_table_fits};

#[cfg(test)]
thread_local! {
	/// A texture size, below the device's own limit, that tests on this thread hold pixelations' tables to.
	pub(crate) static TABLE_DIMENSION_LIMIT: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Whether a pixelation averages a square `side` across in the `frame`'s local space over more texels than it tests one by one, so it sums runs of them along rows.
/// The scan reaches a texel past each side of the square's bounding box, and rounding a little farther.
fn averages_by_rows(side: f64, frame: &EffectFrame) -> bool {
	let local_to_pixels = frame.local_to_pixels().matrix2;
	let extent = side * DVec2::new(local_to_pixels.row(0).abs().element_sum(), local_to_pixels.row(1).abs().element_sum());
	(extent + 4.).element_product() > MAX_AVERAGED_PIXELS
}

/// The tap array holding the frame's maps between the texture and its local space, and half its size, where the resampling shaders read them.
pub(super) fn frame_taps(frame: &EffectFrame) -> [[f32; 4]; PARAMETER_TAPS] {
	let to_local = frame.pixels_to_local().to_cols_array().map(|value| value as f32);
	let to_pixels = frame.local_to_pixels().to_cols_array().map(|value| value as f32);
	let half = (frame.size / 2.).as_vec2();

	let mut taps = [[0.; 4]; PARAMETER_TAPS];
	taps[0] = [to_local[0], to_local[1], to_local[2], to_local[3]];
	taps[1] = [to_local[4], to_local[5], to_pixels[0], to_pixels[1]];
	taps[2] = [to_pixels[2], to_pixels[3], to_pixels[4], to_pixels[5]];
	taps[3] = [half.x, half.y, 0., 0.];
	taps
}

/// The first of the taps holding a wave's generators' phases, two generators to each.
const WAVE_PHASE_TAPS: usize = 7;
const _: () = assert!(WAVE_PHASE_TAPS + MAX_WAVE_GENERATORS.div_ceil(2) as usize <= PARAMETER_TAPS);

/// Where a displacement pass finds how far it moves each texel.
pub(super) enum Displacement<'a> {
	/// One or two maps drawn over the same pixels, each with how far it moves the content where its amount is 1, in the frame's local space (see [`graphic_types::EffectOperation::displacement_maps`]).
	Maps(&'a [(&'a wgpu::Texture, DVec2)]),
	Field(DisplacementField),
}

impl PassRecorder<'_> {
	/// `texture` smeared along the motion blur's line by its two shears around a box, in linear light if `linear`, matching the CPU's `motion_blurred`.
	pub(super) fn motion_blur(&mut self, texture: wgpu::Texture, shear: &MotionBlurShear, linear: bool) -> wgpu::Texture {
		let [start, end] = shear.box_span();
		let mut taps = [[0.; 4]; PARAMETER_TAPS];
		taps[0] = [start as f32, end as f32, shear.stride() as f32, 0.];
		let parameters = Parameters {
			values: [shear.slope as f32, shear.phase as f32, if shear.vertical { 1. } else { 0. }, 0.],
			taps,
			..Default::default()
		};

		self.in_light(texture, linear, |recorder, mut texture| {
			for entry_point in ["motion_shear", "motion_box", "motion_unshear"] {
				let next = recorder.run(entry_point, texture.format(), recorder.size, &texture, None, None, parameters);
				recorder.replace(&mut texture, next);
			}
			texture
		})
	}

	/// `texture` blurred along the radial blur's arcs or lines, in the effect space that `effect_to_pixels` places on the texture's pixels, in linear light if `linear`, matching the CPU's `radial_blurred`.
	pub(super) fn radial_blur(&mut self, texture: wgpu::Texture, blur: &RadialBlur, effect_to_pixels: DAffine2, linear: bool) -> wgpu::Texture {
		// The shader measures offsets from the center in the circle's space, placed here in double precision, since positions can lie far from the effect space's origin
		let circle_to_pixels = effect_to_pixels * blur.transform;
		let to_circle = circle_to_pixels.inverse().to_cols_array().map(|value| value as f32);
		let from_circle = circle_to_pixels.to_cols_array().map(|value| value as f32);

		let mut taps = [[0.; 4]; PARAMETER_TAPS];
		taps[0] = [to_circle[0], to_circle[1], to_circle[2], to_circle[3]];
		taps[1] = [to_circle[4], to_circle[5], from_circle[0], from_circle[1]];
		taps[2] = [from_circle[2], from_circle[3], from_circle[4], from_circle[5]];

		// An arc in the circle's space spans at most this many pixels for each of its units, as the CPU's `RadialBlur::sample_count` measures it
		let pixels_per_length = effect_to_pixels.matrix2.determinant().abs().sqrt() * blur.longest_stretch();
		let parameters = Parameters {
			values: [blur.extent as f32, if blur.method == RadialBlurMethod::Zoom { 1. } else { 0. }, pixels_per_length as f32, 0.],
			taps,
			..Default::default()
		};

		self.in_light(texture, linear, |recorder, mut texture| {
			let blurred = recorder.run("radial_blur", texture.format(), recorder.size, &texture, None, None, parameters);
			recorder.replace(&mut texture, blurred);
			texture
		})
	}

	/// `texture` warped relative to the `frame`, matching the CPU's `frame_warped`.
	pub(super) fn frame_warp(&mut self, texture: wgpu::Texture, warp: &FrameWarp, frame: &EffectFrame) -> wgpu::Texture {
		let [kind, setting, extra] = warp.shader_parameters();
		let mut taps = frame_taps(frame);
		let (half_pixel, pixel_extent) = (frame.half_pixel().as_vec2(), frame.pixel_extent().as_vec2());
		taps[4] = [half_pixel.x, half_pixel.y, pixel_extent.x, pixel_extent.y];
		let parameters = Parameters {
			values: [kind, setting, extra, 0.],
			taps,
			..Default::default()
		};

		let warped = self.run("frame_warp", texture.format(), self.size, &texture, None, None, parameters);
		self.textures.release(texture);
		warped
	}

	/// `texture` with each texel moved by the `displacement` relative to the `frame`, matching the CPU's `displaced`.
	pub(super) fn displace(&mut self, texture: wgpu::Texture, displacement: Displacement, frame: &EffectFrame, edge_mode: GradientSpread) -> wgpu::Texture {
		let mut taps = frame_taps(frame);
		let (half_pixel, pixel_extent) = (frame.half_pixel().as_vec2(), frame.pixel_extent().as_vec2());
		taps[4] = [half_pixel.x, half_pixel.y, pixel_extent.x, pixel_extent.y];

		// The code the shader knows the edge mode by
		let mode = match edge_mode {
			GradientSpread::Pad => 0.,
			GradientSpread::Reflect => 1.,
			GradientSpread::Repeat => 2.,
			GradientSpread::Clear => 3.,
		};

		// The shader's settings for the maps' movements, or the field's kind and settings, with a wave's seed carried exactly in `tap_count`
		let mut seed_field = 0;
		let (values, maps) = match displacement {
			Displacement::Maps(maps) => {
				// How far the source lies from each texel for each level of a map's luminance past the neutral one, the second map's in a tap
				let per_level = |movement: DVec2| (-movement / DISPLACEMENT_NEUTRAL_LEVEL).as_vec2();
				let [first, second] = [maps.first(), maps.get(1)].map(|map| map.map(|&(texture, movement)| (texture, per_level(movement))));
				let Some((first_map, first)) = first else { return texture };
				if let Some((_, second)) = second {
					taps[5] = [second.x, second.y, 1., 0.];
				}
				([first.x, first.y, mode, 0.], [Some(first_map), second.map(|(texture, _)| texture)])
			}
			Displacement::Field(DisplacementField::Ripple { wavelength, amplitude }) => {
				for (index, (direction, frequency, phase)) in DisplacementField::ripple_waves(wavelength, frame.origin).enumerate() {
					taps[5 + index] = [direction.x as f32, direction.y as f32, frequency as f32, phase as f32];
				}
				([DisplacementField::ripple_wave_amplitude(amplitude) as f32, 0., mode, 1.], [None, None])
			}
			Displacement::Field(DisplacementField::Wave {
				wave_type,
				total_generators,
				wavelength,
				amplitude,
				scale,
				seed,
			}) => {
				taps[5] = [wavelength[0] as f32, wavelength[1] as f32, amplitude[0] as f32, amplitude[1] as f32];
				taps[6] = [scale.x as f32, scale.y as f32, total_generators as f32, wave_type as u32 as f32];
				for (generator, (_, _, phases)) in DisplacementField::wave_generators(seed, total_generators, wavelength, amplitude, frame.origin).enumerate() {
					let offset = 2 * (generator % 2);
					taps[WAVE_PHASE_TAPS + generator / 2][offset..offset + 2].copy_from_slice(&phases.map(|phase| phase as f32));
				}
				seed_field = seed;
				([0., 0., mode, 2.], [None, None])
			}
		};
		let parameters = Parameters {
			values,
			taps,
			tap_count: seed_field,
			..Default::default()
		};

		let [first_map, second_map] = maps;
		let displaced = self.run("displace", texture.format(), self.size, &texture, first_map, second_map, parameters);
		self.textures.release(texture);
		displaced
	}

	/// The size of the texture holding a pixelation's `tables` of cells `count` across and down, a row after another, as wide as a table's rows where that fits within the device's limit, or else as wide as it allows.
	/// `None` where that's still too tall, or where the tables don't fit [`pixelation_table_fits`], which the CPU refuses alike.
	fn table_size(&self, count: [usize; 2], tables: usize) -> Option<UVec2> {
		let limit = self.device.limits().max_texture_dimension_2d as usize;
		#[cfg(test)]
		let limit = TABLE_DIMENSION_LIMIT.with(std::cell::Cell::get).map_or(limit, |forced| limit.min(forced as usize));

		if !pixelation_table_fits(count, tables, self.size.x as usize, self.size.y as usize) {
			return None;
		}
		let entries = count[0].saturating_mul(count[1]).saturating_mul(tables);

		let width = match count[0] <= limit && entries.div_ceil(count[0].max(1)) <= limit {
			true => count[0],
			false => limit.min(entries),
		}
		.max(1);
		let height = entries.div_ceil(width).max(1);
		(height <= limit).then(|| UVec2::new(width as u32, height as u32))
	}

	/// The running sums of `texture` along each row, each texel holding the sum of itself and those before it in its row, from which pixelations sum runs of texels.
	/// Each pass doubles how far back each texel's sum reaches, so it takes a pass for each binary digit of the width. O(width × height × log width).
	fn row_sums(&mut self, texture: &wgpu::Texture) -> wgpu::Texture {
		let reaching = |reach: u32| Parameters {
			values: [reach as f32, 0., 0., 0.],
			..Default::default()
		};

		let mut sums = self.run("row_sums", SUMS_FORMAT, self.size, texture, None, Some(texture), reaching(1));
		let mut reach = 2;
		while reach < self.size.x {
			let next = self.run("row_sums", SUMS_FORMAT, self.size, texture, None, Some(&sums), reaching(reach));
			self.replace(&mut sums, next);
			reach *= 2;
		}
		sums
	}

	/// `texture` broken into Pixelate's cells with a corner at `offset` from the content's origin, each filled with its average, matching the CPU's `pixelated`.
	/// It's left as it is where its cells don't fit [`pixelation_table_fits`], or are more than a texture can hold however its rows wrap.
	pub(super) fn pixelate(&mut self, texture: wgpu::Texture, cell_size: f64, offset: DVec2, frame: &EffectFrame) -> wgpu::Texture {
		let cells = PixelateCells::new(cell_size, offset, frame, self.size.x as usize, self.size.y as usize);
		let Some(table) = self.table_size(cells.count, 1) else { return texture };
		let row_sums = averages_by_rows(cell_size, frame).then(|| self.row_sums(&texture));

		let mut taps = frame_taps(frame);
		let (half_pixel, pixel_extent) = (frame.half_pixel().as_vec2(), frame.pixel_extent().as_vec2());
		taps[4] = [half_pixel.x, half_pixel.y, pixel_extent.x, pixel_extent.y];
		taps[5] = [cells.last[0] as f32, cells.last[1] as f32, cells.nudge.x as f32, cells.nudge.y as f32];
		taps[6] = [cells.count[0] as f32, cells.count[1] as f32, table.x as f32, 0.];
		taps[15] = [if row_sums.is_some() { 1. } else { 0. }, 0., 0., 0.];

		// The cells' boundary nearest the frame's near corner, and whether that side cuts a cell, decided here in double precision
		let ((boundary, boundary_cell), cuts) = (cells.boundary_near_frame(frame), cells.cuts_near_cells(frame));
		taps[7] = [boundary.x as f32, boundary.y as f32, boundary_cell[0] as f32, boundary_cell[1] as f32];
		taps[8] = [cuts[0] as u8 as f32, cuts[1] as u8 as f32, 0., 0.];
		let parameters = Parameters {
			values: [cell_size as f32, cells.first[0] as f32, cells.first[1] as f32, 0.],
			taps,
			..Default::default()
		};

		// The averages are in the working format, which holds the -1 that marks a cell without any of its texels sampled
		let averages = self.run("pixelate_cells", WORKING_FORMAT, table, &texture, None, row_sums.as_ref(), parameters);
		let pixelated = self.run("pixelate", texture.format(), self.size, &texture, Some(&averages), None, parameters);
		row_sums.into_iter().chain([averages, texture]).for_each(|used| self.textures.release(used));
		pixelated
	}

	/// `texture` printed as a color halftone on the channels' `screens`, matching the CPU's `halftoned`.
	pub(super) fn halftone(&mut self, texture: wgpu::Texture, screens: &[HalftoneScreen; 3], frame: &EffectFrame) -> wgpu::Texture {
		// Each channel's dots lie one channel's rows after another, as many across and down as the most any channel needs
		let cells = screens.map(|screen| halftone_cells(self.size.x as usize, self.size.y as usize, &screen, frame));
		let [columns, rows] = halftone_table_count(&cells);

		// Dots too close together on screen to print, or too many for a table of them to hold, give way to the tone they'd average to
		let Some(table) = self.table_size([columns, rows], 3).filter(|_| screens.iter().all(|screen| screen.prints_dots(frame))) else {
			let toned = self.run("halftone_tone", texture.format(), self.size, &texture, None, None, Parameters::default());
			self.textures.release(texture);
			return toned;
		};
		let radius = screens[0].side / std::f64::consts::SQRT_2;
		let row_sums = averages_by_rows(2. * radius, frame).then(|| self.row_sums(&texture));

		let mut taps = frame_taps(frame);
		let (half_pixel, pixel_extent) = (frame.half_pixel().as_vec2(), frame.pixel_extent().as_vec2());
		taps[7] = [half_pixel.x, half_pixel.y, pixel_extent.x, pixel_extent.y];
		let box_nudge = tie_nudge(2. * radius, HALFTONE_BOX_NUDGE, frame).as_vec2();
		taps[14] = [box_nudge.x, box_nudge.y, rows as f32, table.x as f32];
		let snaps_together = screens[0].snaps_together(frame);
		taps[15] = [if row_sums.is_some() { 1. } else { 0. }, if snaps_together { 1. } else { 0. }, 0., 0.];

		// The shader counts whole units and each channel's lattice cells from those nearest the texture's middle, placed here in double precision, so single precision holds them however far the content's origin lies
		let middle = frame.pixels_to_local().transform_point2(self.size.as_dvec2() / 2.) - frame.origin;
		let unit = (middle + 0.5).floor();
		let (unit_in_local, origin_from_unit) = ((unit + frame.origin).as_vec2(), (-unit).as_vec2());
		taps[16] = [unit_in_local.x, unit_in_local.y, origin_from_unit.x, origin_from_unit.y];

		for (channel, (screen, (first, _))) in screens.iter().zip(cells).enumerate() {
			let lattice_cell = screen.cell_at(middle);
			let counted_from = if snaps_together { unit.to_array().map(|unit| unit as i64) } else { lattice_cell };
			let first = [0, 1].map(|axis| first[axis].saturating_sub(counted_from[axis]) as f32);
			taps[4 + channel] = [screen.turn.x as f32, screen.turn.y as f32, first[0], first[1]];

			let lattice_point = (screen.lattice_point(lattice_cell) - unit).as_vec2();
			taps[17 + channel] = [lattice_point.x, lattice_point.y, 0., 0.];

			// Each 32-bit fraction the dots snap by, as two 16-bit halves that a tap holds exactly
			let halves = |[x, y]: [u32; 2]| [x >> 16, x & 0xffff, y >> 16, y & 0xffff].map(|half| half as f32);
			(taps[8 + 2 * channel], taps[9 + 2 * channel]) = (halves(screen.snap_fractions_at(lattice_cell)), halves(screen.snap_fractions()[1]));
		}
		let parameters = Parameters {
			values: [screens[0].side as f32, 0., columns as f32, screens[0].neighborhood(frame) as f32],
			taps,
			..Default::default()
		};

		// Half floats would place a large dot's edge too coarsely to match the CPU's
		let dots = self.run("halftone_dots", SUMS_FORMAT, table, &texture, None, row_sums.as_ref(), parameters);
		let halftone = self.run("halftone", texture.format(), self.size, &texture, None, Some(&dots), parameters);
		row_sums.into_iter().chain([dots, texture]).for_each(|used| self.textures.release(used));
		halftone
	}
}
