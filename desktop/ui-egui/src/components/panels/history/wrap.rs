use egui::{Rect, pos2, vec2};

#[derive(Clone, Copy)]
pub(super) struct WrapItem {
	pub(super) width: f32,
	pub(super) height: f32,
	pub(super) grow: bool,
}

impl WrapItem {
	pub(super) fn fixed(width: f32, height: f32) -> Self {
		Self { width, height, grow: false }
	}
}

pub(super) fn wrap(items: &[WrapItem], width: f32, gap: f32) -> (Vec<Rect>, f32) {
	let mut lines: Vec<Vec<usize>> = Vec::new();
	let mut x = 0.;
	for (index, item) in items.iter().enumerate() {
		match lines.last_mut() {
			Some(line) if x + gap + item.width <= width => {
				line.push(index);
				x += gap + item.width;
			}
			_ => {
				lines.push(vec![index]);
				x = item.width;
			}
		}
	}

	let mut rects = vec![Rect::NOTHING; items.len()];
	let mut y = 0.;
	for (line_index, line) in lines.iter().enumerate() {
		if line_index > 0 {
			y += gap;
		}
		let used: f32 = line.iter().map(|&index| items[index].width).sum::<f32>() + gap * (line.len() - 1) as f32;
		let growers = line.iter().filter(|&&index| items[index].grow).count();
		let extra = if growers > 0 { (width - used).max(0.) / growers as f32 } else { 0. };
		let height = line.iter().map(|&index| items[index].height).fold(0., f32::max);
		let mut x = 0.;
		for &index in line {
			let item = items[index];
			let item_width = item.width + if item.grow { extra } else { 0. };
			rects[index] = Rect::from_min_size(pos2(x, y + (height - item.height) / 2.), vec2(item_width, item.height));
			x += item_width + gap;
		}
		y += height;
	}
	(rects, y)
}

#[cfg(test)]
mod tests {
	use super::super::style::LINE_ITEMS_GAP;
	use super::*;

	#[test]
	fn a_wrapping_line_moves_what_doesnt_fit_down_and_grows_its_field() {
		let items = [WrapItem::fixed(40., 14.), WrapItem::fixed(40., 14.), WrapItem { width: 46., height: 20., grow: true }];
		let (rects, height) = wrap(&items, 100., LINE_ITEMS_GAP);
		assert_eq!(rects[1].min, pos2(44., 0.));
		assert_eq!(rects[2].min, pos2(0., 18.));
		assert_eq!(rects[2].width(), 100.);
		assert_eq!(height, 14. + LINE_ITEMS_GAP + 20.);

		let (rects, height) = wrap(&items[..2], 200., LINE_ITEMS_GAP);
		assert_eq!(rects[1].max.x, 84.);
		assert_eq!(height, 14.);
	}
}
