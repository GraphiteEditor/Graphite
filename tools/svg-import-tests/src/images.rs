use base64::engine::general_purpose::STANDARD;
use image::ImageEncoder;

pub const MAX_ROOT_MEAN_SQUARED_ERROR: f64 = 3.;

/// Represents an uncompressed RGB8 image
#[derive(Default, Debug)]
#[must_use]
pub struct Pixmap {
	/// column major, no padding, not premultiplied, RGBA8,
	pub data: Vec<u8>,
	pub width: u32,
	pub height: u32,
}

impl Pixmap {
	const PIXEL_STRIDE: u32 = 4;

	fn generate(width: u32, height: u32) -> Self {
		let data = vec![255; (width * height * Self::PIXEL_STRIDE) as _];
		Self { width, height, data }
	}

	fn pixel_offset(&self, x: u32, y: u32) -> Option<usize> {
		(x < self.width && y < self.height).then(|| (Self::PIXEL_STRIDE * (x + y * self.width)) as _)
	}

	fn pixel_at(&self, x: u32, y: u32) -> Option<[u8; Self::PIXEL_STRIDE as _]> {
		self.pixel_offset(x, y).map(|offset| [0, 1, 2, 3].map(|index| self.data[offset as usize + index]))
	}

	fn write_pixel(&mut self, x: u32, y: u32, data: &[u8; Self::PIXEL_STRIDE as _]) {
		if let Some(position) = self.pixel_offset(x, y) {
			for (current, new) in self.data[position..].iter_mut().zip(data) {
				*current = *new;
			}
		}
	}

	/// Convert to a base64 encoded SVG string for embedding in HTML
	pub fn base64_png(&self) -> String {
		let mut result = String::new();
		let mut b64_writer = base64::write::EncoderStringWriter::from_consumer(&mut result, &STANDARD);
		image::codecs::png::PngEncoder::new(&mut b64_writer)
			.write_image(&self.data, self.width, self.height, image::ExtendedColorType::Rgba8)
			.expect("encode png");
		b64_writer.into_inner();
		result
	}
}

/// Represents the difference between two images
#[derive(serde::Serialize, Debug)]
pub struct ImageDifference {
	/// Base64 encoded visual difference image
	pub visual: String,
	/// The maximum difference between channels
	pub maximum_error: u8,
	/// The root mean square error of the difference between channels
	pub root_mean_square: f64,
}

impl ImageDifference {
	pub fn new(a: &Pixmap, b: &Pixmap) -> Self {
		let mut visual = Pixmap::generate(a.width.max(b.width), a.height.max(b.height));
		let mut total_squared_error = 0.;
		let mut maximum_error = 0;
		for y in 0..visual.height {
			for x in 0..visual.width {
				let [Some(a), Some(b)] = [a.pixel_at(x, y), b.pixel_at(x, y)] else {
					total_squared_error += 255.;
					visual.write_pixel(x, y, &[255; 4]);
					maximum_error = 255;
					continue;
				};
				maximum_error = maximum_error.max(a.iter().copied().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap_or_default());
				let error: f64 = a.iter().copied().zip(b).map(|(a, b)| a as f64 - b as f64).map(|error| error * error).sum();
				let error_byte = ((error / (4. * 255. * 255.)).powf(0.2) * 255.) as u8;
				visual.write_pixel(x, y, &[error_byte, error_byte, error_byte, 255]);
				total_squared_error += error / 4.;
			}
		}
		let mean_square = total_squared_error / (visual.width as f64 * visual.height as f64);
		Self {
			visual: visual.base64_png(),
			root_mean_square: mean_square.sqrt(),
			maximum_error,
		}
	}
}
