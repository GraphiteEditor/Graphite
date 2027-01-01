use egui::{Context, Id, LayerId, Pos2, Rect, Ui};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Spawner {
	pub id: Id,
	rect: Rect,
	/// The part of the rectangle that isn't clipped away, which is all the pointer can reach.
	visible: Rect,
	layer: LayerId,
	scope: Id,
}

impl Spawner {
	pub(crate) fn new(ui: &Ui, id: Id, rect: Rect) -> Self {
		Self {
			id,
			rect,
			visible: rect.intersect(ui.clip_rect()),
			layer: ui.layer_id(),
			scope: ui.scope_id(),
		}
	}

	fn in_row_of(&self, other: &Spawner) -> bool {
		self.layer == other.layer && self.scope == other.scope && (self.rect.center().y - other.rect.center().y).abs() < 1.
	}
}

pub(crate) fn rect_of(spawners: &[Spawner], id: Id) -> Option<Rect> {
	spawners.iter().find(|spawner| spawner.id == id).map(|spawner| spawner.rect)
}

pub(crate) fn uncovered_at(spawners: &[Spawner], id: Id, position: Pos2, top_layer: LayerId) -> bool {
	spawners.iter().any(|spawner| spawner.id == id && spawner.visible.contains(position) && spawner.layer == top_layer)
}

pub(crate) fn neighbors(spawners: &[Spawner], id: Id) -> Vec<Spawner> {
	let Some(own) = spawners.iter().find(|spawner| spawner.id == id) else { return Vec::new() };
	let mut neighbors: Vec<Spawner> = spawners.iter().filter(|spawner| spawner.in_row_of(own)).copied().collect();
	neighbors.sort_by(|a, b| a.rect.min.x.total_cmp(&b.rect.min.x));
	neighbors
}

pub(crate) fn hover_transfer_target(spawners: &[Spawner], id: Id, pointer: Pos2, top_layer: LayerId, in_scope: bool) -> Option<Id> {
	let own = spawners.iter().find(|spawner| spawner.id == id)?;
	let target = spawners.iter().find(|spawner| spawner.id != id && spawner.visible.contains(pointer) && spawner.layer == top_layer)?;

	let has_row_neighbor = !in_scope && spawners.iter().any(|spawner| spawner.id != id && spawner.in_row_of(own));
	let transfers = if has_row_neighbor {
		target.in_row_of(own)
	} else {
		target.layer == own.layer && target.scope == own.scope
	};
	transfers.then_some(target.id)
}

#[derive(Clone, Default)]
pub(crate) struct DropdownMenusStore {
	pub menu_opened_by_arrow_keys: bool,
	pub menu_bar_keyboard_leads: bool,
	pub clicked_spawner: Option<Id>,
}

pub(crate) fn with<R>(ctx: &Context, read: impl FnOnce(&mut DropdownMenusStore) -> R) -> R {
	ctx.data_mut(|data| read(data.get_temp_mut_or_default(Id::unique("dropdown_menus"))))
}

impl DropdownMenusStore {
	pub(crate) fn take_click(&mut self, id: Id) -> bool {
		self.clicked_spawner.take_if(|clicked| *clicked == id).is_some()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Order, pos2, vec2};

	fn spawner(id: &str, x: f32, y: f32, scope: &str) -> Spawner {
		let rect = Rect::from_min_size(pos2(x, y), vec2(20., 24.));
		Spawner {
			id: Id::unique(id),
			rect,
			visible: rect,
			layer: LayerId::background(),
			scope: Id::unique(scope),
		}
	}

	#[test]
	fn an_open_menu_moves_along_its_row_or_else_within_its_scope() {
		let (a, top) = (Id::unique("a"), LayerId::background());
		let row = [spawner("a", 0., 0., "bar"), spawner("b", 30., 0., "bar"), spawner("c", 0., 40., "bar")];
		assert_eq!(hover_transfer_target(&row, a, pos2(35., 10.), top, false), Some(Id::unique("b")));
		assert_eq!(hover_transfer_target(&row, a, pos2(5., 50.), top, false), None, "a row neighbor keeps it in the row");
		assert_eq!(
			hover_transfer_target(&row, a, pos2(35., 10.), LayerId::new(Order::Foreground, Id::unique("menu")), false),
			None,
			"covered"
		);
		let alone = [spawner("a", 0., 0., "row 1"), spawner("c", 0., 40., "row 1"), spawner("d", 0., 80., "row 2")];
		assert_eq!(hover_transfer_target(&alone, a, pos2(5., 50.), top, false), Some(Id::unique("c")));
		assert_eq!(hover_transfer_target(&alone, a, pos2(5., 90.), top, false), None, "the scope ends the search");
	}

	#[test]
	fn an_open_menu_moving_within_its_scope_may_leave_its_row() {
		let (a, top) = (Id::unique("a"), LayerId::background());
		let grid = [
			spawner("a", 0., 0., "grid"),
			spawner("b", 30., 0., "grid"),
			spawner("c", 0., 40., "grid"),
			spawner("d", 0., 80., "elsewhere"),
		];
		assert_eq!(hover_transfer_target(&grid, a, pos2(5., 50.), top, true), Some(Id::unique("c")), "past its row neighbor");
		assert_eq!(hover_transfer_target(&grid, a, pos2(5., 90.), top, true), None, "the scope still ends the search");
	}

	#[test]
	fn the_clipped_part_of_a_spawner_is_out_of_the_pointers_reach() {
		let (a, b, top) = (Id::unique("a"), Id::unique("b"), LayerId::background());
		let clip = Rect::from_min_size(pos2(0., 0.), vec2(40., 24.));
		let row = [spawner("a", 0., 0., "bar"), spawner("b", 30., 0., "bar"), spawner("c", 60., 0., "bar")].map(|spawner| Spawner {
			visible: spawner.rect.intersect(clip),
			..spawner
		});
		assert_eq!(hover_transfer_target(&row, a, pos2(35., 10.), top, false), Some(b));
		assert_eq!(hover_transfer_target(&row, a, pos2(45., 10.), top, false), None, "past where it's clipped");
		assert_eq!(hover_transfer_target(&row, a, pos2(65., 10.), top, false), None, "clipped away entirely");
		assert!(uncovered_at(&row, b, pos2(35., 10.), top));
		assert!(!uncovered_at(&row, b, pos2(45., 10.), top));
	}

	#[test]
	fn a_spawner_is_uncovered_only_where_its_layer_is_on_top() {
		let a = [spawner("a", 0., 0., "bar")];
		assert!(uncovered_at(&a, Id::unique("a"), pos2(5., 10.), LayerId::background()));
		assert!(!uncovered_at(&a, Id::unique("a"), pos2(5., 10.), LayerId::new(Order::Foreground, Id::unique("menu"))), "covered");
	}
}
