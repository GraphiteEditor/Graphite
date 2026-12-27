use crate::{Bitmap, BitmapMut};
use core_types::Color;
use core_types::color::float_to_srgb_u8;
// use crate::vector::Vector; // TODO: Check if Vector is actually used, if so handle differently
use core_types::color::*;
use dyn_any::StaticType;
use glam::{DAffine2, DVec2};
use std::borrow::Cow;
use std::vec::Vec;

mod base64_serde {
	//! Basic wrapper for [`serde`] to perform [`base64`] encoding

	use base64::Engine;
	use core_types::color::*;
	use serde::{Deserializer, Serialize, Serializer};

	pub fn as_base64<S: Serializer, P: Pixel>(key: &[P], serializer: S) -> Result<S::Ok, S::Error> {
		let u8_data = bytemuck::cast_slice(key);
		let string = base64::engine::general_purpose::STANDARD.encode(u8_data);
		(key.len() as u64, string).serialize(serializer)
	}

	pub fn from_base64<'a, D: Deserializer<'a>, P: Pixel>(deserializer: D) -> Result<Vec<P>, D::Error> {
		use serde::de::Error;
		// Use a small visitor that accepts both borrowed bytes (from a streaming JSON deserializer) and owned strings (from an intermediate like `serde_json::Value`, which can't preserve the borrow).
		// The migration loader takes the second path, so without this allowance documents containing image base64 data fail with `expected a borrowed byte array`.
		struct LenAndBase64Visitor<P: Pixel>(std::marker::PhantomData<P>);

		impl<'de, P: Pixel> serde::de::Visitor<'de> for LenAndBase64Visitor<P> {
			type Value = Vec<P>;

			fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
				f.write_str("a tuple of (length, base64-encoded data)")
			}

			fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
				let len: u64 = seq.next_element()?.ok_or_else(|| A::Error::missing_field("length"))?;
				let base64_string: std::borrow::Cow<'de, str> = seq.next_element()?.ok_or_else(|| A::Error::missing_field("base64 data"))?;
				let mut output: Vec<P> = vec![P::zeroed(); len as usize];
				base64::engine::general_purpose::STANDARD
					.decode_slice(base64_string.as_bytes(), bytemuck::cast_slice_mut(output.as_mut_slice()))
					.map_err(|err| A::Error::custom(err.to_string()))?;
				Ok(output)
			}
		}

		deserializer.deserialize_tuple(2, LenAndBase64Visitor::<P>(std::marker::PhantomData))
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Clone, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PixelGrid<P: Pixel> {
	pub width: u32,
	pub height: u32,
	#[cfg_attr(feature = "serde", serde(serialize_with = "base64_serde::as_base64", deserialize_with = "base64_serde::from_base64"))]
	pub data: Vec<P>,
	// TODO: Add an `origin` field to store where in the local space the image is anchored.
	// TODO: Currently it is always anchored at the top left corner at (0, 0). The bottom right corner of the new origin field would correspond to (1, 1).
}

impl<P: Pixel + PartialEq> PartialEq for PixelGrid<P> {
	fn eq(&self, other: &Self) -> bool {
		self.width == other.width && self.height == other.height && self.data == other.data
	}
}

#[cfg_attr(feature = "wasm", derive(tsify::Tsify))]
#[derive(Debug, Clone, dyn_any::DynAny, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TransformImage(pub DAffine2);

impl core_types::CacheHash for TransformImage {
	fn cache_hash<H: ::core::hash::Hasher>(&self, state: &mut H) {
		core_types::CacheHash::cache_hash(&self.0, state);
	}
}

impl<P: Pixel + std::fmt::Debug> std::fmt::Debug for PixelGrid<P> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		let length = self.data.len();
		f.debug_struct("PixelGrid")
			.field("width", &self.width)
			.field("height", &self.height)
			.field("data", if length < 100 { &self.data } else { &length })
			.finish()
	}
}

unsafe impl<P> StaticType for PixelGrid<P>
where
	P: dyn_any::StaticTypeSized + Pixel,
	P::Static: Pixel,
{
	type Static = PixelGrid<P::Static>;
}

impl<P: Copy + Pixel> Bitmap for PixelGrid<P> {
	type Pixel = P;
	#[inline(always)]
	fn get_pixel(&self, x: u32, y: u32) -> Option<P> {
		self.data.get((x + y * self.width) as usize).copied()
	}
	#[inline(always)]
	fn width(&self) -> u32 {
		self.width
	}
	#[inline(always)]
	fn height(&self) -> u32 {
		self.height
	}
}

impl<P: Copy + Pixel> BitmapMut for PixelGrid<P> {
	fn get_pixel_mut(&mut self, x: u32, y: u32) -> Option<&mut P> {
		self.data.get_mut((x + y * self.width) as usize)
	}
}

impl<P: core_types::CacheHash + Pixel> core_types::CacheHash for PixelGrid<P> {
	fn cache_hash<H: ::core::hash::Hasher>(&self, state: &mut H) {
		core_types::CacheHash::cache_hash(&self.width, state);
		core_types::CacheHash::cache_hash(&self.height, state);
		core_types::CacheHash::cache_hash(&self.data, state);
	}
}

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
	#[error("The {width}×{height} px image is too large")]
	TooLarge { width: u32, height: u32 },
	#[error("The file is not an image in a supported format, or it is damaged")]
	Undecodable(#[source] ::image::ImageError),
}

impl<P: Pixel> PixelGrid<P> {
	pub fn new(width: u32, height: u32, color: P) -> Self {
		Self {
			width,
			height,
			data: vec![color; (width * height) as usize],
		}
	}

	/// An image filled with `color`, failing where the pixel count overflows the `u32` pixel indices or can't be allocated.
	pub fn try_new(width: u32, height: u32, color: P) -> Result<Self, ImageError> {
		let too_large = || ImageError::TooLarge { width, height };
		let count = width.checked_mul(height).ok_or_else(too_large)? as usize;

		let mut data = Vec::new();
		data.try_reserve_exact(count).map_err(|_| too_large())?;
		data.resize(count, color);

		Ok(Self { width, height, data })
	}
}

impl PixelGrid<Color> {
	/// The color at a point in pixel coordinates, interpolating the four nearest pixel centers by their alpha.
	/// Like the renderer draws images, it's transparent outside the image and takes the edge pixels' colors out to its edges.
	pub fn sample_bilinear(&self, point: DVec2) -> Color {
		// Also rejects NaN and far-off points before they become pixel indices
		let size = DVec2::new(self.width as f64, self.height as f64);
		if !(point.cmpge(DVec2::ZERO).all() && point.cmplt(size).all()) {
			return Color::TRANSPARENT;
		}

		let point = point.clamp(DVec2::splat(0.5), size - 0.5);
		let corner = (point - 0.5).floor();
		let fraction = (point - 0.5 - corner).as_vec2();

		let premultiplied_at = |offset_x: i64, offset_y: i64| {
			let (x, y) = (corner.x as i64 + offset_x, corner.y as i64 + offset_y);
			if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
				return [0.; 4];
			}
			let Some(&color) = self.data.get((y * self.width as i64 + x) as usize) else { return [0.; 4] };
			[color.r() * color.a(), color.g() * color.a(), color.b() * color.a(), color.a()]
		};
		let lerp = |a: [f32; 4], b: [f32; 4], t: f32| std::array::from_fn::<f32, 4, _>(|channel| a[channel] + (b[channel] - a[channel]) * t);

		let top = lerp(premultiplied_at(0, 0), premultiplied_at(1, 0), fraction.x);
		let bottom = lerp(premultiplied_at(0, 1), premultiplied_at(1, 1), fraction.x);
		let [red, green, blue, alpha] = lerp(top, bottom, fraction.y);

		match alpha > 0. {
			true => Color::from_rgbaf32_unchecked(red / alpha, green / alpha, blue / alpha, alpha),
			false => Color::TRANSPARENT,
		}
	}

	/// Reads frontend image data, the canvas pixels as a flat array of RGBA bytes.
	pub fn from_image_data(image_data: &[u8], width: u32, height: u32) -> Self {
		let data = image_data
			.as_chunks::<4>()
			.0
			.iter()
			.map(|&[red, green, blue, alpha]| SRGBA8::new(red, green, blue, alpha).into())
			.collect();
		PixelGrid { width, height, data }
	}

	/// Decodes an image file of any supported format, or gives the reason it can't be.
	pub fn from_encoded(data: &[u8]) -> Result<Self, ImageError> {
		let image = decode(data)?;

		// Most files hold eight-bit samples, which decode through a table of all 256 values rather than a power function for each
		if matches!(image.color(), ::image::ColorType::L8 | ::image::ColorType::La8 | ::image::ColorType::Rgb8 | ::image::ColorType::Rgba8) {
			let image = image.to_rgba8();
			let data = image
				.as_raw()
				.as_chunks::<4>()
				.0
				.iter()
				.map(|&[red, green, blue, alpha]| SRGBA8::new(red, green, blue, alpha).into())
				.collect();

			return Ok(PixelGrid {
				width: image.width(),
				height: image.height(),
				data,
			});
		}

		// Float samples hold linear light, as in HDR and EXR files, while integer samples are gamma encoded
		let linear = matches!(image.color(), ::image::ColorType::Rgb32F | ::image::ColorType::Rgba32F);
		// An EXR file stores its color multiplied by its alpha, unlike the other formats and unlike `Color`
		let premultiplied = ::image::guess_format(data).is_ok_and(|format| format == ::image::ImageFormat::OpenExr);
		// Light brighter than white is clipped, since adjustments, the GPU upload, and export all work within this range
		let in_range = |value: f32| if value.is_nan() { 0. } else { value.clamp(0., 1.) };

		let image = image.to_rgba32f();
		let data = image
			.as_chunks::<4>()
			.0
			.iter()
			.map(|pixel| {
				if !linear {
					return Color::from_gamma_srgb_channels(pixel[0], pixel[1], pixel[2], pixel[3]);
				}

				let alpha = in_range(pixel[3]);
				let divisor = if premultiplied && alpha > 0. { alpha } else { 1. };
				Color::from_rgbaf32_unchecked(in_range(pixel[0] / divisor), in_range(pixel[1] / divisor), in_range(pixel[2] / divisor), alpha)
			})
			.collect();

		Ok(PixelGrid {
			width: image.width(),
			height: image.height(),
			data,
		})
	}

	/// The pixel size of an image file, if it decodes in full as [`Self::from_encoded`] needs it to.
	pub fn encoded_size(data: &[u8]) -> Option<(u32, u32)> {
		decode(data).ok().map(|image| (image.width(), image.height()))
	}

	/// Places an image's unit square where a viewer draws it that gave it `size` without regard for its EXIF orientation.
	/// A photo with `pixels` turned to the other orientation is given its own proportions about the same middle, rather than being stretched.
	pub fn upright_placement(size: DVec2, pixels: DVec2) -> DAffine2 {
		let is_turned = (size.x - size.y) * (pixels.x - pixels.y) < 0.;
		let upright = if is_turned { DVec2::new(size.y, size.x) } else { size };
		DAffine2::from_translation((size - upright) / 2.) * DAffine2::from_scale(upright)
	}

	/// The image shrunk by half along each axis `times` times, averaging each block of pixels with their colors weighted by their alpha.
	/// Blocks at the right and bottom edges average only the pixels they have. O(width × height), or O(1) borrowing the image as it is when `times` is zero.
	pub fn halved(&self, times: u32) -> Cow<'_, Self> {
		if times == 0 {
			return Cow::Borrowed(self);
		}

		let factor = 1_u32 << times.min(31);
		let (width, height) = (self.width.div_ceil(factor), self.height.div_ceil(factor));

		let mut data = Vec::with_capacity((width * height) as usize);
		for block_y in 0..height {
			for block_x in 0..width {
				let (mut red, mut green, mut blue, mut alpha, mut count) = (0., 0., 0., 0., 0.);

				for y in (block_y * factor)..((block_y + 1) * factor).min(self.height) {
					for x in (block_x * factor)..((block_x + 1) * factor).min(self.width) {
						let pixel = self.data[(y * self.width + x) as usize];
						red += pixel.r() * pixel.a();
						green += pixel.g() * pixel.a();
						blue += pixel.b() * pixel.a();
						alpha += pixel.a();
						count += 1.;
					}
				}

				data.push(match alpha > 0. {
					true => Color::from_rgbaf32_unchecked(red / alpha, green / alpha, blue / alpha, alpha / count),
					false => Color::TRANSPARENT,
				});
			}
		}

		Cow::Owned(PixelGrid { width, height, data })
	}

	pub fn to_png(&self) -> Vec<u8> {
		use ::image::ImageEncoder;
		let (data, width, height) = self.to_flat_u8();
		let mut png = Vec::new();
		let encoder = ::image::codecs::png::PngEncoder::new(&mut png);
		encoder.write_image(&data, width, height, ::image::ExtendedColorType::Rgba8).expect("failed to encode image as png");
		png
	}
}

/// A TGA file has no signature to recognize it by, so a file of no recognized format is tried as one.
fn decode(data: &[u8]) -> Result<::image::DynamicImage, ImageError> {
	use ::image::ImageDecoder;

	let format = ::image::guess_format(data).unwrap_or(::image::ImageFormat::Tga);
	let reader = || ::image::ImageReader::with_format(std::io::Cursor::new(data), format);
	let error = |error| {
		// The memory limit error carries no size, which the header gives
		if let ::image::ImageError::Limits(_) = error
			&& let Ok((width, height)) = reader().into_dimensions()
		{
			return ImageError::TooLarge { width, height };
		}
		ImageError::Undecodable(error)
	};

	let mut image = reader().decode().map_err(error)?;

	// Cameras store a photo as their sensor faced, with an EXIF tag saying how to turn it upright.
	// WebP is left out, as its decoder allocates however much a damaged file says its tags take up.
	if format != ::image::ImageFormat::WebP
		&& let Ok(orientation) = reader().into_decoder().and_then(|mut decoder| decoder.orientation())
	{
		image.apply_orientation(orientation);
	}

	Ok(image)
}

use super::*;
impl<P: Alpha + RGB> PixelGrid<P>
where
	P::ColorChannel: Linear,
	<P as Alpha>::AlphaChannel: Linear,
{
	/// Flattens each channel cast to a u8
	pub fn to_flat_u8(&self) -> (Vec<u8>, u32, u32) {
		let PixelGrid { width, height, data, .. } = self;
		assert_eq!(data.len(), *width as usize * *height as usize);

		// Cache the last sRGB value we computed, speeds up fills.
		let mut last_r = 0.;
		let mut last_r_srgb = 0u8;
		let mut last_g = 0.;
		let mut last_g_srgb = 0u8;
		let mut last_b = 0.;
		let mut last_b_srgb = 0u8;

		let mut result = vec![0; data.len() * 4];
		for (color, out) in data.iter().zip(result.as_chunks_mut::<4>().0) {
			let a = color.a().to_f32();
			// Smaller alpha values than this would map to fully transparent
			// anyway, avoid expensive encoding.
			if a >= 0.5 / 255. {
				let r = color.r().to_f32();
				let g = color.g().to_f32();
				let b = color.b().to_f32();

				// Compute new sRGB value if necessary.
				if r != last_r {
					last_r = r;
					last_r_srgb = float_to_srgb_u8(r);
				}
				if g != last_g {
					last_g = g;
					last_g_srgb = float_to_srgb_u8(g);
				}
				if b != last_b {
					last_b = b;
					last_b_srgb = float_to_srgb_u8(b);
				}

				out[0] = last_r_srgb;
				out[1] = last_g_srgb;
				out[2] = last_b_srgb;
				out[3] = (a * 255. + 0.5) as u8;
			}
		}

		(result, *width, *height)
	}
}

impl<P: Pixel> IntoIterator for PixelGrid<P> {
	type Item = P;
	type IntoIter = std::vec::IntoIter<P>;
	fn into_iter(self) -> Self::IntoIter {
		self.data.into_iter()
	}
}

impl<P: std::fmt::Debug + Copy + Pixel> Sample for PixelGrid<P> {
	type Pixel = P;

	// TODO: Improve sampling logic
	#[inline(always)]
	fn sample(&self, pos: DVec2, _area: DVec2) -> Option<Self::Pixel> {
		let image_size = DVec2::new(self.width() as f64, self.height() as f64);
		if pos.x < 0. || pos.y < 0. || pos.x >= image_size.x || pos.y >= image_size.y {
			return None;
		}
		self.get_pixel(pos.x as u32, pos.y as u32)
	}
}

impl<P: Copy + Pixel> PixelGrid<P> {
	pub fn get_mut(&mut self, x: usize, y: usize) -> &mut P {
		&mut self.data[y * (self.width as usize) + x]
	}

	/// Clamps the provided point to ((0, 0), (ImageSize.x, ImageSize.y)) and returns the closest pixel
	pub fn sample(&self, position: DVec2) -> P {
		let x = position.x.clamp(0., self.width as f64 - 1.) as usize;
		let y = position.y.clamp(0., self.height as f64 - 1.) as usize;

		self.data[x + y * self.width as usize]
	}
}

impl<P: Pixel> AsRef<PixelGrid<P>> for PixelGrid<P> {
	fn as_ref(&self) -> &PixelGrid<P> {
		self
	}
}

#[cfg(test)]
mod test {
	#[test]
	fn test_image_serialization_roundtrip() {
		use super::*;
		use crate::Color;
		let image = PixelGrid {
			width: 2,
			height: 2,
			data: vec![Color::WHITE, Color::BLACK, Color::RED, Color::GREEN],
		};

		let serialized = serde_json::to_string(&image).unwrap();
		println!("{serialized}");
		let deserialized: PixelGrid<Color> = serde_json::from_str(&serialized).unwrap();
		println!("{deserialized:?}");

		assert_eq!(image, deserialized);
	}

	#[test]
	fn image_data_round_trips_translucent_pixels() {
		use super::*;
		let bytes = [255, 0, 0, 128, 0, 255, 0, 1, 255, 255, 255, 41, 10, 20, 30, 255];

		let image = PixelGrid::from_image_data(&bytes, 4, 1);

		assert_eq!(image.to_flat_u8().0, bytes);
	}

	#[test]
	fn decodes_each_format_including_one_with_no_signature() {
		use super::*;
		use ::image::ImageFormat::{Bmp, Ico, Png, Tga, Tiff, WebP};

		// Opaque red, then half transparent blue
		let pixels = ::image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 128]).unwrap();

		for format in [Png, WebP, Tiff, Bmp, Tga, Ico] {
			let mut encoded = Vec::new();
			pixels.write_to(&mut std::io::Cursor::new(&mut encoded), format).unwrap();

			let image = PixelGrid::from_encoded(&encoded).unwrap_or_else(|error| panic!("{format:?} should decode: {error}"));
			assert_eq!(PixelGrid::encoded_size(&encoded), Some((2, 1)), "{format:?}");
			assert_eq!(image.to_flat_u8().0, pixels.as_raw().as_slice(), "{format:?}");
		}

		assert!(PixelGrid::from_encoded(b"not an image").is_err());
	}

	#[test]
	fn a_photo_is_turned_upright_by_its_exif_orientation() {
		use super::*;

		// A 16 by 8 JPEG, red on the left and blue on the right, as a camera would store a portrait photo sideways
		let pixels = ::image::RgbImage::from_fn(16, 8, |x, _| if x < 8 { ::image::Rgb([255, 0, 0]) } else { ::image::Rgb([0, 0, 255]) });
		let mut jpeg = Vec::new();
		pixels.write_to(&mut std::io::Cursor::new(&mut jpeg), ::image::ImageFormat::Jpeg).unwrap();

		// An EXIF segment, placed after the start marker, with one entry: Orientation (0x0112) is 6, turn 90° clockwise to display
		let tiff = [0x49, 0x49, 0x2a, 0, 8, 0, 0, 0, 1, 0, 0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0];
		let length = (2 + 6 + tiff.len()) as u16;
		let mut exif = vec![0xff, 0xe1];
		exif.extend(length.to_be_bytes());
		exif.extend(b"Exif\0\0");
		exif.extend(tiff);
		jpeg.splice(2..2, exif);

		assert_eq!(PixelGrid::encoded_size(&jpeg), Some((8, 16)), "the sideways photo should be upright, tall rather than wide");
		let image = PixelGrid::from_encoded(&jpeg).unwrap();
		let [top, bottom] = [image.data[2 * 8 + 4], image.data[13 * 8 + 4]];
		assert!(top.r() > top.b() && bottom.b() > bottom.r(), "turning clockwise should put what was on the left on top");

		// A viewer that ignores the tag gives it a wide place, so it goes in the middle of that in its own proportions
		let placement = PixelGrid::upright_placement(DVec2::new(16., 8.), DVec2::new(8., 16.));
		assert_eq!([DVec2::ZERO, DVec2::ONE].map(|corner| placement.transform_point2(corner)), [DVec2::new(4., -4.), DVec2::new(12., 12.)]);
	}

	#[test]
	fn a_file_that_does_not_decode_gives_its_reason() {
		use super::*;

		assert!(matches!(PixelGrid::from_encoded(b"not an image"), Err(ImageError::Undecodable(_))));

		// A BMP header for a 32-bit image of 30000×30000 pixels, which is far beyond the decoder's memory limit
		let mut file = b"BM".to_vec();
		for field in [54_u32, 0, 54, 40, 30000, 30000] {
			file.extend(field.to_le_bytes());
		}
		file.extend([1, 0, 32, 0]);
		file.extend([0; 24]);
		let error = PixelGrid::from_encoded(&file).unwrap_err();
		assert!(matches!(error, ImageError::TooLarge { width: 30000, height: 30000 }), "{error:?}");
	}

	#[test]
	fn an_image_too_large_for_its_pixel_indices_is_not_made() {
		use super::*;

		assert!(matches!(PixelGrid::try_new(65536, 65536, Color::BLACK), Err(ImageError::TooLarge { width: 65536, height: 65536 })));
		assert_eq!(PixelGrid::try_new(3, 2, Color::BLACK).unwrap().data, vec![Color::BLACK; 6]);
	}

	#[test]
	fn halving_averages_blocks_weighted_by_alpha() {
		use super::*;

		// An opaque red and a transparent green beside it average to red at half alpha, with no green showing through
		let red = Color::from_rgbaf32_unchecked(1., 0., 0., 1.);
		let clear_green = Color::from_rgbaf32_unchecked(0., 1., 0., 0.);
		let image = PixelGrid {
			width: 3,
			height: 1,
			data: vec![red, clear_green, red],
		};

		let halved = image.halved(1);
		assert_eq!((halved.width, halved.height), (2, 1), "the odd column becomes a block of its own");
		assert_eq!(halved.data[0], Color::from_rgbaf32_unchecked(1., 0., 0., 0.5));
		assert_eq!(halved.data[1], red);
		assert!(matches!(image.halved(0), Cow::Borrowed(borrowed) if *borrowed == image));
	}

	#[test]
	fn eight_bit_decoding_matches_the_gamma_curve() {
		use super::*;

		// Every channel value, as a gray ramp whose alpha runs the other way
		let pixels: Vec<u8> = (0..=255_u8).flat_map(|value| [value, value, value, 255 - value]).collect();
		let mut encoded = Vec::new();
		::image::RgbaImage::from_raw(256, 1, pixels)
			.unwrap()
			.write_to(&mut std::io::Cursor::new(&mut encoded), ::image::ImageFormat::Png)
			.unwrap();

		let image = PixelGrid::from_encoded(&encoded).unwrap();
		for (value, color) in image.data.iter().enumerate() {
			let expected = Color::from_gamma_srgb_channels(value as f32 / 255., value as f32 / 255., value as f32 / 255., (255 - value) as f32 / 255.);
			assert!((color.r() - expected.r()).abs() < 1e-6 && (color.a() - expected.a()).abs() < 1e-6, "value {value}");
		}
	}

	#[test]
	fn recognized_format_that_cannot_be_read_is_not_tried_as_tga() {
		use super::*;

		// The signature of a PNM file, a format that is recognized but not read, begins what is also a well-formed TGA header
		let mut file = vec![0; 18];
		file[..3].copy_from_slice(b"P6\n");
		// One pixel wide and tall, at 24 bits per pixel and per color map entry, since the `6` reads as having a color map
		file[7] = 24;
		file[12] = 1;
		file[14] = 1;
		file[16] = 24;
		// The ID field whose length the `P` gives, then a run of one blue pixel
		file.extend([0; b'P' as usize]);
		file.extend([0, 255, 0, 0]);

		assert!(::image::load_from_memory_with_format(&file, ::image::ImageFormat::Tga).is_ok());
		assert!(PixelGrid::from_encoded(&file).is_err());
	}

	#[test]
	fn float_samples_are_read_as_linear_light_within_range() {
		use super::*;

		let exr = |image: ::image::DynamicImage| {
			let mut encoded = Vec::new();
			image.write_to(&mut std::io::Cursor::new(&mut encoded), ::image::ImageFormat::OpenExr).unwrap();
			PixelGrid::from_encoded(&encoded).unwrap().data[0]
		};

		// Not decoded as gamma, light brighter than white clipped, and a sample that is not a number zeroed
		let color = exr(::image::DynamicImage::ImageRgb32F(::image::Rgb32FImage::from_raw(1, 1, vec![0.5, 2., f32::NAN]).unwrap()));
		assert_eq!((color.r(), color.g(), color.b(), color.a()), (0.5, 1., 0., 1.));

		// Color stored multiplied by its alpha comes out straight, and stays as stored where the alpha is zero
		let color = exr(::image::DynamicImage::ImageRgba32F(::image::Rgba32FImage::from_raw(1, 1, vec![0.25, 0.125, 0., 0.5]).unwrap()));
		assert_eq!((color.r(), color.g(), color.b(), color.a()), (0.5, 0.25, 0., 0.5));
		let color = exr(::image::DynamicImage::ImageRgba32F(::image::Rgba32FImage::from_raw(1, 1, vec![0.25, 0., 0., 0.]).unwrap()));
		assert_eq!((color.r(), color.a()), (0.25, 0.));
	}
}
