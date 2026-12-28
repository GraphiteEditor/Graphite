import type { MenuListEntry, RibbonPanel } from "/wrapper/pkg/graphite_wasm_wrapper";

// Sizes matching the styles in `RibbonButton.svelte`
const LINE_HEIGHT = 24;
const DIVIDER_SIZE = 9;
const COLUMN_GAP = 4;
const PANEL_GAP = 6;
const PANEL_CHROME_HEIGHT = 30;

const FEWEST_ROWS = 3;
const MOST_ROWS = 8;
// What it costs, in pixels of width, for a section to take another column rather than running down
const EXTRA_COLUMN_COST = 10;
// How much squared heights count toward the cost, which breaks near ties in favor of stacks with even heights
const UNEVENNESS_COST = 0.0003;

/// Sections one above another in shared columns, each filling downward and then across.
export type RibbonStack = { columns: number; sections: { rows: number; entries: MenuListEntry[] }[] };
export type RibbonPanelLayout = { label: string; stacks: RibbonStack[]; width: number; height: number };

/// Arranges a ribbon's panels into lines, choosing how many entries tall they are to cover the least area that fits in the given size.
export function layoutRibbon(panels: RibbonPanel[], entryWidth: (entry: MenuListEntry) => number, maxWidth: number, maxHeight: number): RibbonPanelLayout[][] {
	let best: { lines: RibbonPanelLayout[][]; overflow: number; area: number } | undefined = undefined;

	for (let rows = FEWEST_ROWS; rows <= MOST_ROWS; rows += 1) {
		const lines = evenLines(
			panels.map((panel) => layoutPanel(panel, entryWidth, rows)),
			maxWidth,
		);
		const width = Math.max(...lines.map(lineWidth));
		const height = lines.reduce((total, line) => total + Math.max(...line.map((panel) => panel.height)), PANEL_GAP * (lines.length - 1));
		const overflow = Math.max(0, width - maxWidth) + Math.max(0, height - maxHeight);
		const area = width * height;

		if (!best || overflow < best.overflow || (overflow === best.overflow && area < best.area)) best = { lines, overflow, area };
	}

	return best?.lines || [];
}

function lineWidth(line: RibbonPanelLayout[]): number {
	return line.reduce((total, panel) => total + panel.width, PANEL_GAP * (line.length - 1));
}

/// Wraps panels into the fewest lines that fit the width, then narrows that width for as long as it takes no more lines, so they come out even.
function evenLines(panels: RibbonPanelLayout[], maxWidth: number): RibbonPanelLayout[][] {
	let lines = wrapLines(panels, maxWidth);

	while (lines.length > 1) {
		const narrower = wrapLines(panels, Math.max(...lines.map(lineWidth)) - 1);
		if (narrower.length > lines.length || Math.max(...narrower.map(lineWidth)) >= Math.max(...lines.map(lineWidth))) break;
		lines = narrower;
	}

	return lines;
}

function wrapLines(panels: RibbonPanelLayout[], width: number): RibbonPanelLayout[][] {
	const lines: RibbonPanelLayout[][] = [];
	panels.forEach((panel) => {
		const line = lines[lines.length - 1];
		if (line && lineWidth([...line, panel]) <= width) line.push(panel);
		else lines.push([panel]);
	});
	return lines;
}

/// Splits a panel's sections, kept in order, into the narrowest and most even stacks when each may be `rows` entries tall.
/// Takes O(n³·m) for n sections of up to m entries, both being small.
function layoutPanel(panel: RibbonPanel, entryWidth: (entry: MenuListEntry) => number, rows: number): RibbonPanelLayout {
	type Candidate = { cost: number; width: number; height: number; stacks: RibbonStack[] };

	const tallest = rows * LINE_HEIGHT + DIVIDER_SIZE;
	const widths: number[][] = panel.entries.map((section: MenuListEntry[]) => section.map(entryWidth));

	// The best stacks for the sections up to each index
	const best: Candidate[] = [{ cost: 0, width: 0, height: 0, stacks: [] }];
	for (let end = 1; end <= widths.length; end += 1) {
		let bestToEnd: Candidate | undefined = undefined;

		for (let start = 0; start < end; start += 1) {
			const stacked = widths.slice(start, end);

			for (let columns = 1; columns <= Math.max(...stacked.map((section) => section.length)); columns += 1) {
				const sectionRows = stacked.map((section) => Math.ceil(section.length / columns));
				const height = sectionRows.reduce((total, count) => total + count * LINE_HEIGHT, DIVIDER_SIZE * (stacked.length - 1));
				if (height > tallest || Math.max(...sectionRows) > rows) continue;

				const columnWidths = Array.from({ length: columns }, (_, column) =>
					Math.max(0, ...stacked.flatMap((section, index) => section.slice(column * sectionRows[index], (column + 1) * sectionRows[index]))),
				);
				const width = columnWidths.reduce((total, columnWidth) => total + columnWidth, DIVIDER_SIZE + COLUMN_GAP * (columns - 1));
				const extraColumns = stacked.reduce((total, section, index) => total + Math.ceil(section.length / sectionRows[index]) - 1, 0);

				const before = best[start];
				const cost = before.cost + width + EXTRA_COLUMN_COST * extraColumns + UNEVENNESS_COST * height ** 2;
				if (bestToEnd && cost >= bestToEnd.cost) continue;

				const sections = panel.entries.slice(start, end).map((entries: MenuListEntry[], index: number) => ({ rows: sectionRows[index], entries }));
				bestToEnd = { cost, width: before.width + width, height: Math.max(before.height, height), stacks: [...before.stacks, { columns, sections }] };
			}
		}

		if (bestToEnd) best.push(bestToEnd);
	}

	const { width, height, stacks } = best[best.length - 1];
	return { label: panel.label, stacks, width, height: height + PANEL_CHROME_HEIGHT };
}
