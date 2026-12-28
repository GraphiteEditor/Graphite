import { abandonPressInCanvas, continuePressInCanvas, isObserveOnly, onPointerMove as forwardPointerMove } from "/src/utility-functions/input";
import type { EditorWrapper } from "/wrapper/pkg/graphite_wasm_wrapper";

const BUTTON_LEFT = 0;
const BUTTONS_LEFT = 0b0000_0001;
const DRAG_DISTANCE = 4;

/// A Svelte action for a button that makes something to drop into the canvas, which runs the button's action once it's dragged rather than waiting for a click.
export function dragOut(button: HTMLElement, options: { editor: EditorWrapper; start: (() => void) | undefined }) {
	let { editor, start } = options;
	let press: PointerEvent | undefined = undefined;

	function onPointerDown(e: PointerEvent) {
		if (e.button !== BUTTON_LEFT || !start || isObserveOnly(e)) return;

		press = e;
		window.addEventListener("pointermove", onPointerMove);
		window.addEventListener("pointerup", endPress);
		window.addEventListener("pointercancel", endPress);
	}

	function onPointerMove(e: PointerEvent) {
		if (!press || e.pointerId !== press.pointerId) return;

		// The release was missed, as when it's outside the window
		if (!(e.buttons & BUTTONS_LEFT)) {
			endPress();
			return;
		}

		if (Math.hypot(e.clientX - press.clientX, e.clientY - press.clientY) < DRAG_DISTANCE) return;

		// The action finds the button held where it was pressed, and what it makes is then brought to the pointer
		watchForDragEnd(e.pointerId, editor);
		continuePressInCanvas(press, editor);
		start?.();
		forwardPointerMove(e, editor);

		endPress();
	}

	function endPress() {
		press = undefined;
		window.removeEventListener("pointermove", onPointerMove);
		window.removeEventListener("pointerup", endPress);
		window.removeEventListener("pointercancel", endPress);
	}

	// Enter places what was made, so it can't also press the button again
	function onClick() {
		if (start) button.blur();
	}

	button.addEventListener("pointerdown", onPointerDown);
	button.addEventListener("click", onClick);

	return {
		update: (options: { editor: EditorWrapper; start: (() => void) | undefined }) => ({ editor, start } = options),
		destroy: () => {
			button.removeEventListener("pointerdown", onPointerDown);
			button.removeEventListener("click", onClick);
			// A drag underway goes on without the button, as when its menu closes
			if (press) endPress();
		},
	};
}

function watchForDragEnd(pointerId: number, editor: EditorWrapper) {
	// The drag's release can land back on the button, which isn't a click
	const cancelClick = (e: MouseEvent) => e.stopPropagation();

	const endDrag = () => {
		window.removeEventListener("pointermove", onMove, true);
		window.removeEventListener("pointerup", onRelease);
		window.removeEventListener("pointercancel", onLost);
		// Any click comes right after the release
		setTimeout(() => window.removeEventListener("click", cancelClick, true), 0);
	};
	const onRelease = (e: PointerEvent) => {
		if (e.pointerId === pointerId) endDrag();
	};
	const onLost = (e: PointerEvent) => {
		if (e.pointerId !== pointerId) return;
		abandonPressInCanvas(e, editor);
		endDrag();
	};
	// Moving with nothing held means the release was missed. This is heard ahead of the editor, which would take the move as a release here.
	const onMove = (e: PointerEvent) => {
		if (!(e.buttons & BUTTONS_LEFT)) onLost(e);
	};

	window.addEventListener("click", cancelClick, true);
	window.addEventListener("pointermove", onMove, true);
	window.addEventListener("pointerup", onRelease);
	window.addEventListener("pointercancel", onLost);
}
