use super::markers::Marker;
use egui::Pos2;

#[derive(Clone, Debug)]
pub(super) struct DragRun {
	pub(super) first: usize,
	pub(super) last: usize,
	pub(super) offset: f64,
	pub(super) spacings: Vec<f64>,
	pub(super) restore: Vec<f64>,
	pub(super) wrap: bool,
}

#[derive(Clone, Default)]
pub(super) struct State {
	pub(super) active_marker_index: Option<u32>,
	pub(super) active_marker_is_midpoint: bool,
	pub(super) sent_active_marker: Option<(Option<u32>, bool)>,

	pub(super) drag_restore_position: Option<f64>,
	pub(super) drag_inserted_marker: bool,
	pub(super) active_marker_index_restore: Option<u32>,
	pub(super) active_marker_is_midpoint_restore: bool,
	pub(super) drag_moved: bool,
	pub(super) duplicate_requested: bool,
	pub(super) duplicate_active: bool,
	pub(super) skip_next_move: bool,
	pub(super) drag_run: Option<DragRun>,
	pub(super) hover_run: Option<(usize, usize)>,
	pub(super) drag_index: Option<usize>,
	pub(super) drag_is_midpoint: bool,
	pub(super) listening: bool,
	pub(super) history_step_started: bool,

	pub(super) last_pointer: Option<Pos2>,
	pub(super) released_at: Option<Pos2>,
	pub(super) last_alt: bool,
	pub(super) awaiting_reply: Option<(Vec<Marker>, f64)>,
}

impl State {
	pub(super) fn highlighted_run(&self) -> Option<(usize, usize)> {
		self.drag_run
			.as_ref()
			.map(|run| (run.first, run.last))
			.or(self.hover_run)
			.or_else(|| self.drag_index.filter(|_| !self.drag_is_midpoint).map(|index| (index, index)))
	}

	pub(super) fn is_midpoint_active(&self, index: usize) -> bool {
		self.active_marker_index == Some(index as u32) && self.active_marker_is_midpoint
	}
}
