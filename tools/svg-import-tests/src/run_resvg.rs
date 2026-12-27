use crate::images::Pixmap;

#[derive(Debug, thiserror::Error)]
pub enum RunResvgError {
	#[error("cannot parse svg: {0}")]
	ParseSVG(resvg::usvg::Error),
	#[error("cannot allocate pixmap")]
	CreatePixmap,
}

pub fn run(content: &str) -> Result<Pixmap, RunResvgError> {
	let tree = resvg::usvg::Tree::from_str(content, &Default::default(), &Default::default()).map_err(RunResvgError::ParseSVG)?;
	let size = tree.size().to_int_size();
	let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height()).ok_or(RunResvgError::CreatePixmap)?;
	resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());

	let pixmap = Pixmap {
		width: pixmap.width(),
		height: pixmap.height(),
		data: pixmap.take_demultiplied(),
	};
	Ok(pixmap)
}
