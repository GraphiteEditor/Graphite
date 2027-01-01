use graphite_editor::messages::layout::utility_types::layout_widget::{DiffUpdate, Layout, LayoutGroup, Widget, WidgetDiff, WidgetInstance};

pub(crate) fn patch_layout(layout: &mut Layout, diffs: Vec<WidgetDiff>) {
	for WidgetDiff { widget_path, new_value } in diffs {
		if !patch(layout, &widget_path, new_value) {
			tracing::error!("A widget diff's target at {widget_path:?} doesn't exist, so the layout has not been updated");
		}
	}
}

fn patch(layout: &mut Layout, path: &[usize], new_value: DiffUpdate) -> bool {
	match (path.split_first(), new_value) {
		(None, DiffUpdate::Layout(new_layout)) => {
			*layout = new_layout;
			true
		}
		(None, _) => false,
		(Some((&index, [])), DiffUpdate::LayoutGroup(group)) => match layout.0.get_mut(index) {
			Some(existing) => {
				*existing = group;
				true
			}
			None => false,
		},
		(Some((&index, rest)), new_value) => layout.0.get_mut(index).is_some_and(|group| patch_group(group, rest, new_value)),
	}
}

fn patch_group(group: &mut LayoutGroup, path: &[usize], new_value: DiffUpdate) -> bool {
	match group {
		LayoutGroup::Column(column) => patch_widgets(&mut column.widgets, path, new_value),
		LayoutGroup::Row(row) => patch_widgets(&mut row.widgets, path, new_value),
		LayoutGroup::Table(table) => {
			let [row, cell, rest @ ..] = path else { return false };
			table
				.rows
				.get_mut(*row)
				.and_then(|cells| cells.get_mut(*cell))
				.is_some_and(|widgets| patch_widgets(widgets, rest, new_value))
		}
		LayoutGroup::NodeSection(section) => patch(&mut section.layout, path, new_value),
	}
}

fn patch_widgets(widgets: &mut [WidgetInstance], path: &[usize], new_value: DiffUpdate) -> bool {
	let [index, rest @ ..] = path else { return false };
	let Some(instance) = widgets.get_mut(*index) else { return false };
	match (rest.is_empty(), new_value) {
		(true, DiffUpdate::Widget(widget)) => {
			*instance = widget;
			true
		}
		(false, new_value) => match &mut *instance.widget {
			Widget::PopoverButton(popover) => patch(&mut popover.popover_layout, rest, new_value),
			_ => false,
		},
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use graphite_editor::messages::layout::utility_types::widgets::button_widgets::PopoverButton;
	use graphite_editor::messages::layout::utility_types::widgets::label_widgets::TextLabel;

	fn label(value: &str) -> WidgetInstance {
		TextLabel::new(value).widget_instance()
	}

	fn diff(widget_path: Vec<usize>, widget: WidgetInstance) -> WidgetDiff {
		WidgetDiff {
			widget_path,
			new_value: DiffUpdate::Widget(widget),
		}
	}

	#[test]
	fn a_diff_replaces_the_widget_its_path_reaches_through_rows_popovers_and_tables() {
		let popover = PopoverButton::new().popover_layout(Layout(vec![LayoutGroup::row(vec![label("a")])])).widget_instance();
		let mut layout = Layout(vec![LayoutGroup::row(vec![label("b"), popover]), LayoutGroup::table(vec![vec![label("c"), label("d")]], false)]);
		let (in_row, in_popover, in_table) = (label("e"), label("f"), label("g"));
		patch_layout(
			&mut layout,
			vec![diff(vec![0, 0], in_row.clone()), diff(vec![0, 1, 0, 0], in_popover.clone()), diff(vec![1, 0, 1, 0], in_table.clone())],
		);

		let [LayoutGroup::Row(row), LayoutGroup::Table(table)] = layout.0.as_slice() else {
			panic!("the groups keep their kinds")
		};
		let Widget::PopoverButton(popover) = &*row.widgets[1].widget else {
			panic!("the popover button stays")
		};
		let [LayoutGroup::Row(popover_row)] = popover.popover_layout.0.as_slice() else {
			panic!("the popover keeps its row")
		};
		assert_eq!(row.widgets[0], in_row);
		assert_eq!(popover_row.widgets[0], in_popover);
		assert_eq!(table.rows[0][1][0], in_table);
	}

	#[test]
	fn a_diff_whose_target_is_missing_changes_nothing() {
		let mut layout = Layout(vec![LayoutGroup::row(vec![label("a")])]);
		let before = layout.clone();
		patch_layout(&mut layout, vec![diff(vec![0, 1], label("b")), diff(vec![], label("b")), diff(vec![0, 0, 0], label("b"))]);
		assert_eq!(layout, before);
	}
}
