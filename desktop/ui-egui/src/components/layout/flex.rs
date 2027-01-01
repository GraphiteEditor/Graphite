use graphite_editor::messages::layout::utility_types::layout_widget::WidgetSizing;
use taffy::prelude::{NodeId, Rect, Size, Style, TaffyMaxContent, TaffyTree, auto, length, percent, zero};

#[derive(Clone, Copy, Debug)]
pub(crate) struct FlexItem {
	pub basis: f32,
	pub grow: f32,
	pub shrink: f32,
	pub min: f32,
	pub max: f32,
	pub margin_left: f32,
	pub percent: Option<f32>,
}

impl Default for FlexItem {
	fn default() -> Self {
		Self {
			basis: 0.,
			grow: 0.,
			shrink: 1.,
			min: 0.,
			max: f32::INFINITY,
			margin_left: 0.,
			percent: None,
		}
	}
}

impl FlexItem {
	pub(crate) fn fixed(width: f32) -> Self {
		Self {
			basis: width,
			shrink: 0.,
			min: width,
			..Default::default()
		}
	}

	pub(crate) fn hug(width: f32) -> Self {
		Self { basis: width, ..Default::default() }
	}

	pub(crate) fn grow(width: f32) -> Self {
		Self {
			basis: width,
			grow: 1.,
			..Default::default()
		}
	}

	pub(crate) fn with_sizing(mut self, sizing: &WidgetSizing) -> Self {
		if let Some(basis) = sizing.basis {
			self.basis = basis as f32;
			self.percent = None;
		}
		if let Some(grow) = sizing.grow {
			self.grow = if grow { 1. } else { 0. };
		}
		if let Some(shrink) = sizing.shrink {
			self.shrink = if shrink { 1. } else { 0. };
		}
		if let Some(min_width) = sizing.min_width {
			self.min = min_width as f32;
		}
		if let Some(max_width) = sizing.max_width {
			self.max = max_width as f32;
		}
		self
	}

	pub(crate) fn natural(&self) -> f32 {
		self.clamp(self.basis)
	}

	fn clamp(&self, width: f32) -> f32 {
		width.clamp(self.min, self.max.max(self.min))
	}

	fn style(&self) -> Style {
		Style {
			flex_basis: self.percent.map_or(length(self.basis), |basis| percent(basis / 100.)),
			flex_grow: self.grow,
			flex_shrink: self.shrink,
			min_size: Size {
				width: length(self.min),
				height: auto(),
			},
			max_size: Size {
				width: if self.max.is_finite() { length(self.max) } else { auto() },
				height: auto(),
			},
			margin: Rect {
				left: length(self.margin_left),
				..zero()
			},
			..Default::default()
		}
	}
}

pub(crate) fn resolve(items: &[FlexItem], available: f32) -> Vec<f32> {
	widths(&place(items, available))
}

pub(crate) fn widths(placed: &[(f32, f32)]) -> Vec<f32> {
	placed.iter().map(|(_, width)| *width).collect()
}

pub(crate) fn place(items: &[FlexItem], available: f32) -> Vec<(f32, f32)> {
	let mut tree = TaffyTree::<()>::with_capacity(items.len() + 1);
	tree.disable_rounding();
	let children: Vec<NodeId> = items.iter().map(|item| tree.new_leaf(item.style()).expect("a leaf has no children to be missing")).collect();
	let row = Style {
		size: Size {
			width: length(available),
			height: auto(),
		},
		..Default::default()
	};
	let row = tree.new_with_children(row, &children).expect("the children are this tree's");
	tree.compute_layout(row, Size::MAX_CONTENT).expect("the row is this tree's");
	children
		.iter()
		.map(|&child| {
			let layout = tree.layout(child).expect("the child is this tree's");
			(layout.location.x, layout.size.width)
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	fn item(basis: f32, grow: f32, min: f32, max: f32) -> FlexItem {
		FlexItem {
			basis,
			grow,
			min,
			max,
			..Default::default()
		}
	}

	#[test]
	fn each_item_starts_after_the_items_before_it_and_its_own_margin() {
		let second = FlexItem {
			margin_left: 5.,
			..FlexItem::grow(20.)
		};
		assert_eq!(place(&[FlexItem::fixed(10.), second], 100.), [(0., 10.), (15., 85.)]);
	}

	#[test]
	fn items_flex_from_their_basis_and_only_then_clamp_as_chromium_lays_them_out() {
		let none = f32::INFINITY;
		assert_eq!(resolve(&[item(0., 1., 32., none), item(0., 1., 64., none)], 200.), [100., 100.]);
		assert_eq!(resolve(&[item(0., 1., 120., none), item(0., 1., 64., none)], 200.), [120., 80.]);
		assert_eq!(resolve(&[item(0., 1., 150., none), item(0., 1., 0., 30.), item(0., 1., 0., none)], 300.), [150., 30., 120.]);
		assert_eq!(resolve(&[item(100., 0., 0., none), item(100., 0., 90., none)], 150.), [60., 90.], "shrinking");
		assert_eq!(resolve(&[item(200., 0., 0., 100.), item(100., 0., 0., none)], 150.), [100., 50.], "shrinking from past its max");
	}
}
