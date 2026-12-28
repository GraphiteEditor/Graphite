use resvg::tiny_skia::{Pixmap, Transform};

pub(crate) fn rasterize(tree: &usvg::Tree, width: u32, height: u32) -> Option<Pixmap> {
	let mut pixmap = Pixmap::new(width, height)?;
	let scale = Transform::from_scale(width as f32 / tree.size().width(), height as f32 / tree.size().height());
	resvg::render(tree, scale, &mut pixmap.as_mut());
	Some(pixmap)
}

pub(crate) fn rasterize_svg(svg: &str, width: u32, height: u32) -> Option<Vec<u8>> {
	let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &usvg::Resolvers::default())
		.inspect_err(|error| tracing::warn!("Failed to read an SVG: {error}"))
		.ok()?;
	Some(rasterize(&tree, width, height)?.take_demultiplied())
}
