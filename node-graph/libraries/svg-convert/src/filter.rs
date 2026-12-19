use core_types::list::{Item, List};
use core_types::transfer_curve::TransferCurve;
use core_types::{ATTR_EFFECTS, BlendMode, Color};
use graphic_types::{EffectOperation, Effects, Graphic};
use usvg::filtra_types::{ColorInterpolation, Input, Node, Primitive};

pub fn filtered(group: &usvg::Group, content: List<Graphic>) -> List<Graphic> {
	let operations = (group.filters().iter()).filter_map(|filter| operation(filter.nodes())).filter(|operation| !operation.changes_nothing());
	let effects = Effects::from_operations(operations);
	if effects.is_empty() {
		return content;
	}

	List::new_from_item(Item::new_from_element(Graphic::GraphicList(content)).with_attribute(ATTR_EFFECTS, effects))
}

fn operation(nodes: &[Node<usvg::Group>]) -> Option<EffectOperation> {
	let (node, rest) = nodes.split_first()?;
	let passes_through = |next: &Node<usvg::Group>| match &next.primitive {
		Primitive::Offset(offset) => offset.dx == 0. && offset.dy == 0. && next.inputs == [Input::Result(0)],
		_ => false,
	};
	if rest.len() > 1 || !rest.iter().all(passes_through) {
		return None;
	}

	match &node.primitive {
		Primitive::GaussianBlur(blur) if node.inputs == [Input::SourceGraphic] => Some(EffectOperation::Blur {
			radius_mask: Graphic::default(),
			radius: standard_deviation(blur.std_dev_x, blur.std_dev_y),
			box_blur: false,
			gamma: node.color_interpolation == ColorInterpolation::Srgb,
		}),
		Primitive::DropShadow(shadow) if node.inputs == [Input::SourceGraphic] => {
			let (dx, dy) = (f64::from(shadow.dx), f64::from(shadow.dy));
			let tent = standard_deviation(shadow.std_dev_x, shadow.std_dev_y) * 6_f64.sqrt();
			let usvg::filtra_types::Color { r, g, b, a } = shadow.color.with_opacity(shadow.opacity);
			Some(EffectOperation::DropShadow {
				color: Color::from_gamma_srgb_channels(r, g, b, a),
				// SVG composites a drop shadow beneath its source normally
				blend_mode: BlendMode::Normal,
				angle: dy.atan2(-dx).to_degrees(),
				distance: dx.hypot(dy),
				spread: 0.,
				size: if tent >= 2. { tent } else { tent / 2. },
				contour: TransferCurve::default(),
				knockout: true,
			})
		}
		_ => None,
	}
}

fn standard_deviation(along_x: f32, along_y: f32) -> f64 {
	(f64::from(along_x) * f64::from(along_y)).sqrt()
}
