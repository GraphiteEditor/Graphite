use smallvec::{SmallVec, smallvec};

/// How many times each path winds around a region, listing only the paths that do, in path order.
/// Few paths wind around any one region, so this stays small however many paths there are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SparseWinding(pub(crate) SmallVec<[(u32, i32); 4]>);

impl SparseWinding {
	pub(crate) fn of(&self, path: u32) -> i32 {
		self.0.binary_search_by_key(&path, |&(other, _)| other).map_or(0, |index| self.0[index].1)
	}

	/// The paths winding around the region, in path order.
	pub(crate) fn paths(&self) -> impl ExactSizeIterator<Item = u32> + Clone + '_ {
		self.0.iter().map(|&(path, _)| path)
	}

	/// The paths winding differently around the two regions, which are those with an edge between them.
	pub(crate) fn differing_paths<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = u32> + 'a {
		let only_here = self.0.iter().filter(|&&(path, winding)| other.of(path) != winding);
		let only_there = other.0.iter().filter(|&&(path, _)| self.of(path) == 0);
		only_here.chain(only_there).map(|&(path, _)| path)
	}
}

impl linesweeper::topology::WindingNumber for SparseWinding {
	type Tag = u32;

	fn single(path: u32, positive: bool) -> Self {
		Self(smallvec![(path, if positive { 1 } else { -1 })])
	}

	fn of_tag(&self, path: u32) -> Self {
		Self(self.0.iter().copied().filter(|&(other, _)| other == path).collect())
	}
}

impl std::ops::AddAssign for SparseWinding {
	fn add_assign(&mut self, other: Self) {
		if other.0.is_empty() {
			return;
		}

		// Merge the two lists in path order, dropping paths whose windings cancel
		let mut sum = SmallVec::with_capacity(self.0.len() + other.0.len());
		let (mut here, mut there) = (self.0.iter().peekable(), other.0.iter().peekable());
		loop {
			let next = match (here.peek(), there.peek()) {
				(Some(&&(a, x)), Some(&&(b, y))) if a == b => {
					here.next();
					there.next();
					(a, x + y)
				}
				(Some(&&(a, x)), Some(&&(b, _))) if a < b => {
					here.next();
					(a, x)
				}
				(Some(&&(a, x)), None) => {
					here.next();
					(a, x)
				}
				(_, Some(&&(b, y))) => {
					there.next();
					(b, y)
				}
				(None, None) => break,
			};
			if next.1 != 0 {
				sum.push(next);
			}
		}
		self.0 = sum;
	}
}

impl std::ops::Add for SparseWinding {
	type Output = Self;

	fn add(mut self, other: Self) -> Self {
		self += other;
		self
	}
}
