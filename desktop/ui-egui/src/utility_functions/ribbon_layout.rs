use graphite_editor::messages::layout::utility_types::widgets::button_widgets::RibbonPanel;
use graphite_editor::messages::layout::utility_types::widgets::input_widgets::MenuListEntry;

pub(crate) const LINE_HEIGHT: f32 = 24.;
const DIVIDER_SIZE: f32 = 9.;
pub(crate) const COLUMN_GAP: f32 = 4.;
pub(crate) const PANEL_GAP: f32 = 6.;
const PANEL_CHROME_HEIGHT: f32 = 30.;

const FEWEST_ROWS: usize = 3;
const MOST_ROWS: usize = 8;
const EXTRA_COLUMN_COST: f64 = 10.;
const UNEVENNESS_COST: f64 = 0.0003;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RibbonSection {
	pub index: usize,
	pub rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RibbonStack {
	pub column_widths: Vec<f32>,
	pub sections: Vec<RibbonSection>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RibbonPanelLayout {
	pub panel: usize,
	pub stacks: Vec<RibbonStack>,
	pub width: f32,
	pub height: f32,
}

pub(crate) fn layout_ribbon(panels: &[RibbonPanel], entry_width: impl Fn(&MenuListEntry) -> f32, max_width: f32, max_height: f32) -> Vec<Vec<RibbonPanelLayout>> {
	let mut best: Option<(Vec<Vec<RibbonPanelLayout>>, f32, f32)> = None;

	for rows in FEWEST_ROWS..=MOST_ROWS {
		let lines = even_lines(panels.iter().enumerate().map(|(index, panel)| layout_panel(index, panel, &entry_width, rows)).collect(), max_width);
		let width = lines.iter().map(|line| line_width(&widths(line))).fold(0., f32::max);
		let height = lines.iter().map(|line| line.iter().map(|panel| panel.height).fold(0., f32::max)).sum::<f32>() + PANEL_GAP * (lines.len() as f32 - 1.);
		let overflow = (width - max_width).max(0.) + (height - max_height).max(0.);
		let area = width * height;

		if best
			.as_ref()
			.is_none_or(|(_, best_overflow, best_area)| overflow < *best_overflow || (overflow == *best_overflow && area < *best_area))
		{
			best = Some((lines, overflow, area));
		}
	}

	best.map(|(lines, _, _)| lines).unwrap_or_default()
}

fn widths(line: &[RibbonPanelLayout]) -> Vec<f32> {
	line.iter().map(|panel| panel.width).collect()
}

fn line_width(widths: &[f32]) -> f32 {
	widths.iter().sum::<f32>() + PANEL_GAP * (widths.len() as f32 - 1.)
}

fn widest(lines: &[Vec<f32>]) -> f32 {
	lines.iter().map(|line| line_width(line)).fold(f32::NEG_INFINITY, f32::max)
}

fn even_lines(panels: Vec<RibbonPanelLayout>, max_width: f32) -> Vec<Vec<RibbonPanelLayout>> {
	let widths = widths(&panels);
	let mut lines = wrap_lines(&widths, max_width);

	while lines.len() > 1 {
		let narrower = wrap_lines(&widths, widest(&lines) - 1.);
		if narrower.len() > lines.len() || widest(&narrower) >= widest(&lines) {
			break;
		}
		lines = narrower;
	}

	let mut panels = panels.into_iter();
	lines.iter().map(|line| panels.by_ref().take(line.len()).collect()).collect()
}

fn wrap_lines(widths: &[f32], width: f32) -> Vec<Vec<f32>> {
	let mut lines: Vec<Vec<f32>> = Vec::new();
	for &panel in widths {
		match lines.last_mut() {
			Some(line) if line_width(line) + PANEL_GAP + panel <= width => line.push(panel),
			_ => lines.push(vec![panel]),
		}
	}
	lines
}

#[derive(Default)]
struct Candidate {
	cost: f64,
	width: f32,
	height: f32,
	stacks: Vec<RibbonStack>,
}

fn layout_panel(index: usize, panel: &RibbonPanel, entry_width: &impl Fn(&MenuListEntry) -> f32, rows: usize) -> RibbonPanelLayout {
	let tallest = rows as f32 * LINE_HEIGHT + DIVIDER_SIZE;
	let widths: Vec<Vec<f32>> = panel.entries.iter().map(|section| section.iter().map(entry_width).collect()).collect();

	let mut best: Vec<Option<Candidate>> = vec![Some(Candidate::default())];
	for end in 1..=widths.len() {
		let mut best_to_end: Option<Candidate> = None;

		for start in 0..end {
			let Some(before) = &best[start] else { continue };
			let stacked = &widths[start..end];

			for columns in 1..=stacked.iter().map(Vec::len).max().unwrap_or(0) {
				let section_rows: Vec<usize> = stacked.iter().map(|section| section.len().div_ceil(columns)).collect();
				let height = section_rows.iter().map(|&count| count as f32 * LINE_HEIGHT).sum::<f32>() + DIVIDER_SIZE * (stacked.len() - 1) as f32;
				if height > tallest || section_rows.iter().copied().max().unwrap_or(0) > rows {
					continue;
				}

				let column_widths: Vec<f32> = (0..columns)
					.map(|column| {
						stacked
							.iter()
							.zip(&section_rows)
							.flat_map(|(section, &rows)| section.iter().skip(column * rows).take(rows))
							.fold(0., |widest: f32, &width| widest.max(width))
					})
					.collect();
				let width = column_widths.iter().sum::<f32>() + DIVIDER_SIZE + COLUMN_GAP * (columns - 1) as f32;
				let extra_columns: usize = stacked.iter().zip(&section_rows).map(|(section, &rows)| section.len().div_ceil(rows.max(1)).saturating_sub(1)).sum();

				let cost = before.cost + f64::from(width) + EXTRA_COLUMN_COST * extra_columns as f64 + UNEVENNESS_COST * f64::from(height).powi(2);
				if best_to_end.as_ref().is_some_and(|best| cost >= best.cost) {
					continue;
				}

				let sections = (start..end).zip(&section_rows).map(|(index, &rows)| RibbonSection { index, rows }).collect();
				let mut stacks = before.stacks.clone();
				stacks.push(RibbonStack { column_widths, sections });
				best_to_end = Some(Candidate {
					cost,
					width: before.width + width,
					height: before.height.max(height),
					stacks,
				});
			}
		}

		best.push(best_to_end);
	}

	let Candidate { width, height, stacks, .. } = best.pop().flatten().unwrap_or_default();
	RibbonPanelLayout {
		panel: index,
		stacks,
		width,
		height: height + PANEL_CHROME_HEIGHT,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn panel(sections: &[usize]) -> RibbonPanel {
		let entries = sections
			.iter()
			.enumerate()
			.map(|(section, &count)| (0..count).map(|entry| MenuListEntry::new(format!("{section}.{entry}"))).collect())
			.collect();
		RibbonPanel { label: String::new(), entries }
	}

	fn shape(layout: &RibbonPanelLayout) -> Vec<(usize, Vec<(usize, usize)>)> {
		layout
			.stacks
			.iter()
			.map(|stack| (stack.column_widths.len(), stack.sections.iter().map(|section| (section.index, section.rows)).collect()))
			.collect()
	}

	fn lines_of(lines: &[Vec<RibbonPanelLayout>]) -> Vec<Vec<usize>> {
		lines.iter().map(|line| line.iter().map(|panel| panel.panel).collect()).collect()
	}

	#[test]
	fn a_ribbon_takes_the_height_covering_the_least_area() {
		let lines = layout_ribbon(&[panel(&[9])], |_| 100., 1000., 1000.);
		assert_eq!(shape(&lines[0][0]), [(2, vec![(0, 5)])], "two columns of five cover less than three of three");
	}

	#[test]
	fn a_ribbon_runs_no_more_than_eight_entries_down() {
		let lines = layout_ribbon(&[panel(&[8])], |_| 100., 1000., 1000.);
		assert_eq!(shape(&lines[0][0]), [(1, vec![(0, 8)])]);
		let lines = layout_ribbon(&[panel(&[9])], |_| 100., 1000., 1000.);
		assert!(lines[0][0].stacks[0].sections[0].rows < 9, "though a column of nine would cover the least area");
	}

	#[test]
	fn a_ribbon_too_short_for_its_least_area_runs_three_entries_down() {
		let lines = layout_ribbon(&[panel(&[9])], |_| 100., 1000., 110.);
		assert_eq!(shape(&lines[0][0]), [(3, vec![(0, 3)])]);
		assert!(lines[0][0].height <= 110.);
	}

	#[test]
	fn a_ribbon_that_fits_nowhere_overflows_the_least() {
		let lines = layout_ribbon(&[panel(&[9])], |_| 100., 250., 110.);
		assert_eq!(shape(&lines[0][0]), [(2, vec![(0, 5)])], "40px too tall rather than 67px too wide");
	}

	#[test]
	fn sections_stack_one_above_another_where_that_is_narrower() {
		assert_eq!(shape(&layout_panel(0, &panel(&[2, 2]), &|_| 100., 5)), [(1, vec![(0, 2), (1, 2)])]);
	}

	#[test]
	fn stacks_of_sections_come_out_even_in_height() {
		assert_eq!(shape(&layout_panel(0, &panel(&[2, 2, 2, 2]), &|_| 100., 8)), [(1, vec![(0, 2), (1, 2)]), (1, vec![(2, 2), (3, 2)])]);
	}

	#[test]
	fn taking_another_column_costs_more_than_its_width() {
		assert_eq!(
			shape(&layout_panel(0, &panel(&[8]), &|_| 0., 8)),
			[(1, vec![(0, 8)])],
			"two columns would be 4px wider but half as tall"
		);
	}

	#[test]
	fn a_columns_width_is_its_widest_entry_in_any_section_of_the_stack() {
		let width = |entry: &MenuListEntry| if entry.value == "0.0" { 120. } else { 60. };
		let layout = layout_panel(0, &panel(&[2, 3]), &width, 8);
		assert_eq!(shape(&layout), [(1, vec![(0, 2), (1, 3)])]);
		assert_eq!(layout.stacks[0].column_widths, [120.]);
	}

	#[test]
	fn lines_of_panels_come_out_even() {
		let panels = [panel(&[1]), panel(&[1]), panel(&[1]), panel(&[1])];
		let lines = layout_ribbon(&panels, |_| 91., 400., 1000.);
		assert_eq!(lines_of(&lines), [vec![0, 1], vec![2, 3]], "not three panels and then one");
	}

	#[test]
	fn panels_wrap_into_more_lines_only_where_they_must() {
		let panels = [panel(&[1]), panel(&[1]), panel(&[1])];
		assert_eq!(lines_of(&layout_ribbon(&panels, |_| 91., 312., 1000.)), [vec![0, 1, 2]]);
		assert_eq!(lines_of(&layout_ribbon(&panels, |_| 91., 311., 1000.)), [vec![0, 1], vec![2]]);
	}
}
