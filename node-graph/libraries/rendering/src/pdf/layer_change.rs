//! Prepares the pixels of images standing in for what a PDF can't draw or blend itself.

/// How far apart, in levels, a channel of two renders of the same content may round.
const ROUNDING: u8 = 1;

/// The straight-alpha 8-bit pixels that, drawn normally over `beneath`, show `blended`, and are transparent wherever the two are the same.
/// Each pixel takes the least alpha that reaches the blended color and alpha, but covers an opaque one it changes. O(pixels).
pub(super) fn layer_change(beneath: &[u8], blended: &[u8]) -> Vec<u8> {
	let mut change = vec![0; blended.len()];

	let pixels = change.as_chunks_mut::<4>().0.iter_mut().zip(beneath.as_chunks::<4>().0).zip(blended.as_chunks::<4>().0);
	for ((change, beneath), blended) in pixels {
		let unchanged = match (beneath[3], blended[3]) {
			(0, 0) => true,
			_ => beneath.iter().zip(blended).all(|(beneath, blended)| beneath.abs_diff(*blended) <= ROUNDING),
		};
		if unchanged {
			// Keeps the color, which viewers smooth into its neighbors' at the edge of the change
			change[..3].copy_from_slice(&blended[..3]);
			continue;
		}
		if beneath[3] == u8::MAX {
			*change = *blended;
			continue;
		}

		let unit = |value: u8| value as f32 / 255.;
		let (beneath_alpha, blended_alpha) = (unit(beneath[3]), unit(blended[3]));
		let channels: [(f32, f32); 3] = std::array::from_fn(|channel| (unit(beneath[channel]) * beneath_alpha, unit(blended[channel]) * blended_alpha));

		// Drawn over what lies beneath, premultiplied: blended = change + beneath × (1 − alpha), where the change lies between 0 and its alpha.
		// What shows may be brighter by the rounding, since a faint color rounding to none would otherwise take an opaque change to hide.
		let from_alpha = (blended_alpha - beneath_alpha) / (1. - beneath_alpha);
		let alpha = channels.iter().fold(from_alpha, |alpha, &(beneath, blended)| {
			let darkens = if beneath > 0. { 1. - (blended + unit(ROUNDING)) / beneath } else { 0. };
			let lightens = (blended - beneath) / (1. - beneath);
			alpha.max(darkens).max(lightens)
		});
		let alpha = alpha.clamp(0., 1.);
		if alpha <= 0. {
			continue;
		}

		let level = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
		let [red, green, blue] = channels.map(|(beneath, blended)| level((blended - beneath * (1. - alpha)) / alpha));
		*change = [red, green, blue, level(alpha)];
	}

	change
}

/// Gives each colorless transparent pixel bordering visible ones their average color, since viewers smooth an image's colors apart from its alpha, which would darken its edges. O(pixels).
pub(super) fn bleed_colors(pixels: &mut [u8], width: u32) {
	let width = width as usize;
	let source = pixels.to_vec();
	let source = source.as_chunks::<4>().0;
	if width == 0 {
		return;
	}
	let height = source.len() / width;

	for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
		if *pixel != [0; 4] {
			continue;
		}

		let (x, y) = (index % width, index / width);
		let (mut sum, mut count) = ([0_u32; 3], 0);
		for neighbor_y in y.saturating_sub(1)..(y + 2).min(height) {
			for neighbor_x in x.saturating_sub(1)..(x + 2).min(width) {
				let neighbor = source[neighbor_y * width + neighbor_x];
				if neighbor[3] > 0 {
					(0..3).for_each(|channel| sum[channel] += neighbor[channel] as u32);
					count += 1;
				}
			}
		}
		if count > 0 {
			(0..3).for_each(|channel| pixel[channel] = (sum[channel] / count) as u8);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// The straight-alpha color of `source` drawn normally over `backdrop`.
	fn over(source: [u8; 4], backdrop: [u8; 4]) -> [f32; 4] {
		let [source, backdrop] = [source, backdrop].map(|color| color.map(|channel| channel as f32 / 255.));
		let alpha = source[3] + backdrop[3] * (1. - source[3]);
		std::array::from_fn(|channel| match channel {
			3 => alpha * 255.,
			_ if alpha == 0. => 0.,
			_ => (source[channel] * source[3] + backdrop[channel] * backdrop[3] * (1. - source[3])) / alpha * 255.,
		})
	}

	#[test]
	fn a_layers_change_drawn_over_what_lies_beneath_shows_the_blend() {
		// A Linear Dodge of partial alpha onto opaque, partial, and transparent colors, by the W3C's general formula
		let layer = [90, 40, 200, 160];
		for beneath in [[120, 200, 30, 255], [120, 200, 30, 128], [250, 0, 128, 40], [0, 0, 0, 0]] {
			let [source, backdrop] = [layer, beneath].map(|color: [u8; 4]| color.map(|channel| channel as f32 / 255.));
			let alpha = source[3] + backdrop[3] * (1. - source[3]);
			let blended: [u8; 4] = std::array::from_fn(|channel| {
				let dodged = (source[channel] + backdrop[channel]).min(1.);
				let mixed = source[3] * ((1. - backdrop[3]) * source[channel] + backdrop[3] * dodged) + (1. - source[3]) * backdrop[3] * backdrop[channel];
				let value = if channel == 3 { alpha } else { mixed / alpha };
				(value * 255.).round() as u8
			});

			let change = layer_change(&beneath, &blended);
			let shown = over([change[0], change[1], change[2], change[3]], beneath);
			for (shown, blended) in shown.iter().zip(blended) {
				assert!((shown - blended as f32).abs() <= 2., "over {beneath:?} it shows {shown} rather than {blended}");
			}
		}
	}

	#[test]
	fn faint_colors_rounding_to_none_keep_the_blend_translucent() {
		for (beneath, blended) in [([10, 10, 10, 3], [0, 0, 0, 52]), ([255, 255, 255, 1], [0, 0, 0, 128])] {
			let change = layer_change(&beneath, &blended);
			let shown = over([change[0], change[1], change[2], change[3]], beneath);
			assert!((shown[3] - blended[3] as f32).abs() <= 1., "over {beneath:?} its alpha is {} rather than {}", shown[3], blended[3]);
		}
	}

	#[test]
	fn pixels_a_layer_leaves_alone_are_transparent() {
		let change = layer_change(&[10, 20, 30, 255, 0, 0, 0, 0], &[11, 20, 30, 255, 0, 0, 0, 0]);
		assert_eq!(change, [11, 20, 30, 0, 0, 0, 0, 0]);
	}

	#[test]
	fn colors_bleed_one_pixel_past_what_shows() {
		let mut row = [200, 100, 50, 255, 0, 0, 0, 0, 0, 0, 0, 0];
		bleed_colors(&mut row, 3);
		assert_eq!(row, [200, 100, 50, 255, 200, 100, 50, 0, 0, 0, 0, 0]);
	}
}
