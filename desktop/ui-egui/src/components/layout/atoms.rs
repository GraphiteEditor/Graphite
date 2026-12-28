use egui::{Atom, ContainerAtom, FontSelection, IdSalt, Rect, Ui, Vec2};

pub(crate) fn natural_size(ui: &Ui, container: ContainerAtom<'_>) -> Vec2 {
	Atom::container(container).into_sized(ui, Vec2::INFINITY, None, FontSelection::Default).size
}

pub(crate) fn custom_rect(rects: &[(IdSalt, Rect)], id: IdSalt) -> Option<Rect> {
	rects.iter().find(|(custom, _)| *custom == id).map(|(_, rect)| *rect)
}
