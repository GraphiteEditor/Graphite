use crate::metrics::{ERROR_PADDING, ERROR_TAIL_LEFT, ERROR_TAIL_SIZE};
use crate::replicated_map::Keyed;
use core_types::uuid::NodeId;
use glam::DVec2;
use graphene_hash::CacheHash;

#[derive(Clone, Debug, PartialEq, CacheHash)]
pub struct ErrorBadge {
	pub key: NodeId,
	pub text: String,
}

impl Keyed for ErrorBadge {
	type Key = NodeId;

	fn key(&self) -> NodeId {
		self.key
	}
}

pub fn body(anchor: DVec2, text_size: DVec2) -> [DVec2; 2] {
	let size = text_size + 2. * ERROR_PADDING;
	[anchor - DVec2::Y * size.y, anchor + DVec2::X * size.x]
}

pub fn text_top_left(anchor: DVec2, text_size: DVec2) -> DVec2 {
	let [top_left, _] = body(anchor, text_size);
	top_left + ERROR_PADDING
}

pub fn tail(anchor: DVec2) -> [DVec2; 3] {
	let top_left = anchor + DVec2::X * ERROR_TAIL_LEFT;
	[top_left, top_left + DVec2::X * ERROR_TAIL_SIZE.x, top_left + DVec2::new(ERROR_TAIL_SIZE.x / 2., ERROR_TAIL_SIZE.y)]
}

pub fn covers(anchor: DVec2, text_size: DVec2, point: DVec2) -> bool {
	let [tail, ..] = tail(anchor);
	let within = |[min, max]: [DVec2; 2]| min.cmple(point).all() && point.cmple(max).all();
	within(body(anchor, text_size)) || within([tail, tail + ERROR_TAIL_SIZE])
}
