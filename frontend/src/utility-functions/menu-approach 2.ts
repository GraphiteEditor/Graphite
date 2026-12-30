import type { MenuDirection } from "/wrapper/pkg/graphite_wasm_wrapper";

/// How many pointer moves, which browsers send once per frame, the pointer's direction is taken across.
export const APPROACH_MOVES = 3;
/// The furthest the pointer's direction can turn from straight toward the menu.
const MAX_DEGREES = 80;

type Point = { x: number; y: number };

/// Whether the pointer is on its way from a button into the menu that opened beside it, given the pointer's latest positions, oldest first.
/// It has to be in the trapezoid that widens from the far edge of the button to the near edge of the menu, and heading toward the menu.
export function isApproachingMenu(pointer: Point[], button: DOMRect, menu: DOMRect, direction: MenuDirection): boolean {
	const oldest = pointer[0];
	const latest = pointer[pointer.length - 1];
	if (!oldest || !latest) return false;

	// Everything is measured along the way from the button to the menu, and across it, so that every direction works alike
	const measure = ({ x, y }: Point) => {
		if (direction.endsWith("Right")) return { along: x, across: y };
		if (direction.endsWith("Left")) return { along: -x, across: y };
		if (direction === "Top") return { along: -y, across: x };
		return { along: y, across: x };
	};
	const edge = ({ left, top, right, bottom }: DOMRect) => {
		const corners = [measure({ x: left, y: top }), measure({ x: right, y: bottom })];
		return {
			along: Math.min(...corners.map((corner) => corner.along)),
			start: Math.min(...corners.map((corner) => corner.across)),
			end: Math.max(...corners.map((corner) => corner.across)),
		};
	};

	const [before, now] = [measure(oldest), measure(latest)];
	if (now.along === before.along && now.across === before.across) return false;
	const degreesAway = Math.abs(Math.atan2(now.across - before.across, now.along - before.along)) * (180 / Math.PI);
	if (degreesAway > MAX_DEGREES) return false;

	const [from, to] = [edge(button), edge(menu)];
	if (now.along < from.along || now.along > to.along) return false;

	const progress = (now.along - from.along) / (to.along - from.along || 1);
	const start = from.start + (to.start - from.start) * progress;
	const end = from.end + (to.end - from.end) * progress;
	return now.across >= start && now.across <= end;
}
