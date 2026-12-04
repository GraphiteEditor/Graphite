use crate::ids::{Generation, ValueCell};

pub(crate) const VALUE_LOG_CAPACITY: usize = 4096;

#[derive(Default)]
pub(crate) struct ValueLog {
	entries: Vec<(Generation, ValueCell)>,
	floor: Generation,
}

impl ValueLog {
	pub(crate) fn record(&mut self, generation: Generation, cell: ValueCell) {
		if self.entries.len() == VALUE_LOG_CAPACITY {
			self.entries.clear();
			self.floor = generation;
		}
		self.entries.push((generation, cell));
	}

	pub(crate) fn since(&self, seen: Generation) -> Option<impl Iterator<Item = ValueCell> + '_> {
		if seen < self.floor {
			return None;
		}

		let start = self.entries.partition_point(|&(generation, _)| generation <= seen);
		Some(self.entries[start..].iter().map(|&(_, cell)| cell))
	}
}
