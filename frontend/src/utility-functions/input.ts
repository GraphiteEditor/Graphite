import { get } from "svelte/store";
import type { DialogStore } from "/src/stores/dialog";
import { toggleFullscreen } from "/src/stores/fullscreen";
import type { PortfolioStore } from "/src/stores/portfolio";
import { makeKeyboardModifiersBitfield, getLocalizedScanCode } from "/src/utility-functions/keyboard-entry";
import { operatingSystem } from "/src/utility-functions/platform";
import type { EditorWrapper } from "/wrapper/pkg/graphite_wasm_wrapper";

const BUTTON_LEFT = 0;
const BUTTON_MIDDLE = 1;
const BUTTON_RIGHT = 2;
const BUTTON_BACK = 3;
const BUTTON_FORWARD = 4;

// How far the pointer can move between a press and its release for it to still be a click, as in the backend and desktop app
const DOUBLE_CLICK_ALLOWED_TRAVEL = 4;

let viewportPointerInteractionOngoing = false;
// The latest press of any mouse button, since a press of another button ends a run of clicks
let latestMousePress: { button: number; x: number; y: number } | undefined = undefined;
// The hidden field that takes what's typed into text being edited on the canvas
let canvasTextField: HTMLTextAreaElement | undefined = undefined;
let settleCanvasTextField: (() => void) | undefined = undefined;
let latestPointerPosition = { x: 0, y: 0 };
let inPointerLock = false;
let lastShakeTime = -Infinity;
const shakeSamples: { x: number; y: number; time: number }[] = [];
const openFloatingMenus = new Set<string>();
const INPUT_METHOD_KEY_CODE = 229;

// Keyboard events

export async function shouldRedirectKeyboardEventToBackend(e: KeyboardEvent, dialogStore: DialogStore): Promise<boolean> {
	if (!dialogStore) return false;

	// Don't redirect when a dialog is covering the workspace
	if (get(dialogStore).visible) return false;

	const key = await getLocalizedScanCode(e);

	// TODO: Switch to a system where everything is sent to the backend, then the input preprocessor makes decisions and kicks some inputs back to the frontend
	const accelKey = operatingSystem() === "Mac" ? e.metaKey : e.ctrlKey;

	// Cut, copy, and paste is handled in the backend on desktop
	if (import.meta.env.MODE === "native" && accelKey && ["KeyX", "KeyC", "KeyV"].includes(key)) return true;
	// But on web, we want to not redirect paste
	if (import.meta.env.MODE !== "native" && key === "KeyV" && accelKey) return false;

	// Don't redirect user input from text entry into HTML elements, except the keys that end the Text tool's editing in the backend
	const endsTextToolEditing = e.target === canvasTextField && !isForInputMethod(e) && (key === "Escape" || (accelKey && ["Enter", "NumpadEnter"].includes(key)));
	if (targetIsTextField(e.target || undefined) && !endsTextToolEditing) return false;

	// Don't redirect if a MenuList is open
	if (window.document.querySelector("[data-floating-menu-content]")) return false;

	// Web-only keyboard shortcuts
	if (import.meta.env.MODE !== "native") {
		// Don't redirect a fullscreen request, but process it immediately instead
		if (((operatingSystem() !== "Mac" && key === "F11") || (operatingSystem() === "Mac" && e.ctrlKey && e.metaKey && key === "KeyF")) && e.type === "keydown" && !e.repeat) {
			e.preventDefault();
			toggleFullscreen();
			return false;
		}

		// Don't redirect a reload request
		if (key === "F5") return false;
		if (key === "KeyR" && accelKey) return false;

		// Don't redirect debugging tools
		if (["F12", "F8"].includes(key)) return false;
		if (["KeyC", "KeyI", "KeyJ"].includes(key) && accelKey && e.shiftKey) return false;
	}

	// Redirect to the backend
	return true;
}

/// Whether an input method takes the key. Safari ends a composition ahead of the key that ended it, which only this key code then tells apart.
export function isForInputMethod(e: KeyboardEvent): boolean {
	return e.isComposing || e.keyCode === INPUT_METHOD_KEY_CODE;
}

// On desktop, viewport pointer events reach the editor natively, timed on another clock, so key events are left untimed
function keyEventTime(e: KeyboardEvent): number | undefined {
	return import.meta.env.MODE === "native" ? undefined : e.timeStamp;
}

export async function onKeyDown(e: KeyboardEvent, editor: EditorWrapper, dialogStore: DialogStore) {
	// Before any waiting, while the browser can still be kept from moving the focus through the page's elements
	if (e.key === "Tab") {
		if (tabBetweenTextFields(e)) return;
		if (!(e.ctrlKey || e.metaKey || e.altKey)) e.preventDefault();
	}

	const key = await getLocalizedScanCode(e);

	const NO_KEY_REPEAT_MODIFIER_KEYS = ["ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight", "MetaLeft", "MetaRight", "AltLeft", "AltRight", "AltGraph", "CapsLock", "Fn", "FnLock"];
	if (e.repeat && NO_KEY_REPEAT_MODIFIER_KEYS.includes(key)) return;

	if (await shouldRedirectKeyboardEventToBackend(e, dialogStore)) {
		e.preventDefault();
		const modifiers = makeKeyboardModifiersBitfield(e);
		editor.onKeyDown(key, modifiers, e.repeat, keyEventTime(e));
		return;
	}

	// Escape closing a menu or canceling an edit in the dialog, which marks the dialog once every listener has run, leaves it open
	if (get(dialogStore).visible && key === "Escape") {
		setTimeout(() => {
			if (!window.document.querySelector("[data-dialog] [data-escape-does-not-close]")) editor.onDialogDismiss();
		}, 0);
	}
}

export async function onKeyUp(e: KeyboardEvent, editor: EditorWrapper, dialogStore: DialogStore) {
	const key = await getLocalizedScanCode(e);

	if (await shouldRedirectKeyboardEventToBackend(e, dialogStore)) {
		e.preventDefault();
		const modifiers = makeKeyboardModifiersBitfield(e);
		editor.onKeyUp(key, modifiers, e.repeat, keyEventTime(e));
	}
}

// Pointer events

// On desktop, num lock marks events as observe-only, do not redirect them to the editor.
export function isObserveOnly(e: MouseEvent): boolean {
	return import.meta.env.MODE === "native" && e.getModifierState("NumLock");
}

// While any pointer button is already down, additional button down events are not reported, but they are sent as `pointermove` events and these are handled in the backend
export function onPointerMove(e: PointerEvent, editor: EditorWrapper) {
	if (e.isPrimary) latestPointerPosition = { x: e.clientX, y: e.clientY };

	if (!e.buttons) viewportPointerInteractionOngoing = false;

	if (isObserveOnly(e)) return;

	// Don't redirect pointer movement to the backend if there's no ongoing interaction and it's over a floating menu on top of the canvas
	// TODO: A better approach is to pass along a boolean to the backend's input preprocessor so it can know if it's being occluded by the GUI.
	// TODO: This would allow it to properly decide to act on removing hover focus from something that was hovered in the canvas before moving over the GUI.
	// TODO: Further explanation: https://github.com/GraphiteEditor/Graphite/pull/623#discussion_r866436197
	const inFloatingMenu = e.target instanceof Element && e.target.closest("[data-floating-menu-content]");
	if (!viewportPointerInteractionOngoing && inFloatingMenu) return;

	const modifiers = makeKeyboardModifiersBitfield(e);

	// Where the pointer has been since the last event, usually up to and including this one. Browsers leave this out of insecure contexts.
	const coalesced = typeof e.getCoalescedEvents === "function" ? e.getCoalescedEvents() : [];

	if (detectShake(coalesced.length > 0 ? coalesced : [e])) editor.onMouseShake(e.clientX, e.clientY, e.buttons, modifiers, e.timeStamp);

	const earlierSamples = new Float64Array(coalesced.flatMap(pointerSample));
	editor.onMouseMove(e.clientX, e.clientY, e.buttons, modifiers, ...pointerAttributes(e), earlierSamples);
}

/// Heard before anything pressed gets to act on the press, or to keep it from being heard.
export function onPointerDownCapture(e: PointerEvent, editor: EditorWrapper) {
	if (e.isPrimary) latestPointerPosition = { x: e.clientX, y: e.clientY };
	settleCanvasTextField?.();

	const onCanvas = e.target instanceof Element && e.target.closest("[data-viewport], [data-viewport-container], [data-node-graph]") && !e.target.closest("[data-floating-menu-content]");
	if (onCanvas || isObserveOnly(e)) return;

	editor.leaveCanvas();

	// The editor decides what a press on the canvas does to the text being edited there, but one anywhere else is done with it. A ruler's press is handled later since it does only that.
	const onRuler = e.button === BUTTON_LEFT && e.target instanceof Element && e.target.closest("[data-ruler]");
	const keepsCanvasText = onRuler || (e.target instanceof Element && e.target.closest("[data-context-menu], [data-dialog]"));
	if (canvasTextField && !keepsCanvasText) editor.finishCanvasText();
}

export function onPointerDown(e: PointerEvent, editor: EditorWrapper, dialogStore: DialogStore) {
	potentiallyClearTextSelection(e);

	if (isObserveOnly(e)) return;

	const inFloatingMenu = e.target instanceof Element && e.target.closest("[data-floating-menu-content]");
	// A left press on a ruler, or the square where they meet, drags out a guide or the zero coordinate of the rulers
	const ruler = e.button === BUTTON_LEFT && e.target instanceof Element ? e.target.closest("[data-ruler]") : undefined;
	const isTargetingCanvas = !inFloatingMenu && e.target instanceof Element && (e.target.closest("[data-viewport], [data-viewport-container], [data-node-graph]") || ruler);
	const inDialog = e.target instanceof Element && e.target.closest("[data-dialog] [data-floating-menu-content]");
	const inContextMenu = e.target instanceof Element && e.target.closest("[data-context-menu]");

	if (get(dialogStore).visible && !inDialog) {
		editor.onDialogDismiss();
		e.preventDefault();
		e.stopPropagation();
	}

	if (!inContextMenu) {
		// A press on a ruler during text editing only finishes the text
		const finishesCanvasText = canvasTextField && ruler;
		if (finishesCanvasText) editor.finishCanvasText();
		viewportPointerInteractionOngoing = isTargetingCanvas instanceof Element && !finishesCanvasText;
	}

	if (viewportPointerInteractionOngoing && isTargetingCanvas instanceof Element) {
		// The editor is told which part of the rulers the press landed on just ahead of the press itself
		const rulerPart = ruler?.getAttribute("data-ruler");
		if (rulerPart === "Top" || rulerPart === "Left" || rulerPart === "Corner") editor.pressRuler(rulerPart);

		const modifiers = makeKeyboardModifiersBitfield(e);
		editor.onMouseDown(e.clientX, e.clientY, e.buttons, modifiers, ...pointerAttributes(e));
	}
}

/// Has the editor follow a press made on a button outside the canvas, as something is dragged out of that button, until the release.
export function continuePressInCanvas(press: PointerEvent, editor: EditorWrapper) {
	viewportPointerInteractionOngoing = true;
	editor.onMouseHeld(press.clientX, press.clientY, press.buttons, makeKeyboardModifiersBitfield(press), ...pointerAttributes(press));
}

/// Has the editor drop a press it was following that was lost, rather than taking it as released.
export function abandonPressInCanvas(e: PointerEvent, editor: EditorWrapper) {
	viewportPointerInteractionOngoing = false;
	editor.leaveCanvas();
	editor.onMouseHeld(e.clientX, e.clientY, 0, makeKeyboardModifiersBitfield(e), ...pointerAttributes(e));
}

/// Has a drag made while editing text end where it last was when the browser takes over the gesture, which it doesn't give the position of.
export function onPointerCancel(e: PointerEvent, editor: EditorWrapper) {
	if (!canvasTextField || !viewportPointerInteractionOngoing || !e.isPrimary) return;

	viewportPointerInteractionOngoing = false;
	editor.onMouseUp(latestPointerPosition.x, latestPointerPosition.y, 0, makeKeyboardModifiersBitfield(e), ...pointerAttributes(e));
}

export function onPointerUp(e: PointerEvent, editor: EditorWrapper) {
	// Don't let the browser navigate back or forward when using the buttons on some mice
	// TODO: This works in Chrome but not in Firefox
	// TODO: Possible workaround: use the browser's history API to block navigation:
	// TODO: <https://stackoverflow.com/questions/57102502/preventing-mouse-fourth-and-fifth-buttons-from-navigating-back-forward-in-browse>
	if (e.button === BUTTON_BACK || e.button === BUTTON_FORWARD) e.preventDefault();

	if (!e.buttons) viewportPointerInteractionOngoing = false;

	if (isObserveOnly(e)) return;

	const modifiers = makeKeyboardModifiersBitfield(e);
	editor.onMouseUp(e.clientX, e.clientY, e.buttons, modifiers, ...pointerAttributes(e));
}

// Mouse events

export function onPotentialDoubleClick(e: MouseEvent, editor: EditorWrapper) {
	if (isObserveOnly(e) || canvasTextField || inPointerLock) return;

	// Allow only events within the viewport or node graph boundaries, but not in a text field laid over them
	const isTargetingCanvas = e.target instanceof Element && e.target.closest("[data-viewport], [data-viewport-container], [data-node-graph]");
	if (!(isTargetingCanvas instanceof Element) || targetIsTextField(e.target || undefined)) return;

	// Allow only double-clicks (2, 4, etc.), not 0 for a canceled click
	if (e.detail === 0 || e.detail % 2 === 1) return;

	// A press dragged away from where it was made, or followed by another button's press, isn't a click
	const press = latestMousePress;
	if (!press || press.button !== e.button) return;
	if (Math.abs(e.clientX - press.x) > DOUBLE_CLICK_ALLOWED_TRAVEL || Math.abs(e.clientY - press.y) > DOUBLE_CLICK_ALLOWED_TRAVEL) return;

	// `e.buttons` is always 0 in the `mouseup` event, so we have to convert from `e.button` instead
	let buttons = 1;
	if (e.button === BUTTON_LEFT) buttons = 1; // Left
	if (e.button === BUTTON_RIGHT) buttons = 2; // Right
	if (e.button === BUTTON_MIDDLE) buttons = 4; // Middle
	if (e.button === BUTTON_BACK) buttons = 8; // Back
	if (e.button === BUTTON_FORWARD) buttons = 16; // Forward

	const modifiers = makeKeyboardModifiersBitfield(e);
	editor.onDoubleClick(e.clientX, e.clientY, buttons, modifiers, e.timeStamp);
}

export function onMouseDown(e: MouseEvent) {
	latestMousePress = { button: e.button, x: e.clientX, y: e.clientY };

	// Block middle mouse button auto-scroll mode (the circular gizmo that appears and allows quick scrolling by moving the cursor above or below it)
	if (e.button === BUTTON_MIDDLE) e.preventDefault();

	// Text being edited on the canvas keeps the focus when it's pressed, or takes it back
	if (canvasTextField && e.target instanceof Element && e.target.closest("[data-viewport], [data-viewport-container]")) {
		e.preventDefault();
		canvasTextField.focus({ preventScroll: true });
	}
}

// Browsers on Linux paste the selected text where the middle button is released, which Chromium only skips for a prevented `mouseup` and Firefox for a prevented `auxclick`
export function preventMiddleClickPaste(e: MouseEvent) {
	const opensLink = e.type === "auxclick" && e.target instanceof Element && e.target.closest(":any-link");
	if (e.button === BUTTON_MIDDLE && !opensLink) e.preventDefault();
}

export function onContextMenu(e: MouseEvent) {
	if (!targetIsTextField(e.target || undefined)) {
		e.preventDefault();
	}
}

export function onPointerLockChange() {
	inPointerLock = Boolean(window.document.pointerLockElement);
}

// Wheel events

export function onWheelScroll(e: WheelEvent, editor: EditorWrapper) {
	const isTargetingCanvas = e.target instanceof Element && e.target.closest("[data-viewport], [data-viewport-container], [data-node-graph]");

	// Prevent zooming the entire page when using Ctrl + scroll wheel outside of the viewport
	if (e.ctrlKey && !isTargetingCanvas) {
		e.preventDefault();
	}

	// Redirect vertical scroll wheel movement into a horizontal scroll on a horizontally scrollable element
	// There seems to be no possible way to properly employ the browser's smooth scrolling interpolation
	const horizontalScrollableElement = e.target instanceof Element && !e.target.closest("[data-scrollable-y]") && e.target.closest("[data-scrollable-x]");
	if (horizontalScrollableElement && e.deltaY !== 0) {
		horizontalScrollableElement.scrollTo(horizontalScrollableElement.scrollLeft + e.deltaY, 0);
		return;
	}

	if (isTargetingCanvas) {
		e.preventDefault();
		const modifiers = makeKeyboardModifiersBitfield(e);
		editor.onWheelScroll(e.clientX, e.clientY, e.buttons, e.deltaX, e.deltaY, e.deltaZ, modifiers, e.timeStamp);
	}
}

// Keeps the hidden field of the text being edited on the canvas, if any, since that changes where some input goes
export function setCanvasTextField(field: HTMLTextAreaElement | undefined, settle?: () => void) {
	canvasTextField = field;
	settleCanvasTextField = settle;
}

// Window events

export async function onBeforeUnload(e: BeforeUnloadEvent, editor: EditorWrapper, portfolioStore: PortfolioStore) {
	const activeDocument = get(portfolioStore).documents[get(portfolioStore).activeDocumentIndex];
	if (activeDocument) editor.triggerAutoSave(activeDocument.id);

	// Skip the message if the editor crashed, since work is already lost
	if (await editor.hasCrashed()) return;

	// Skip the message during development, since it's annoying when testing
	if (await editor.inDevelopmentMode()) return;

	const allDocumentsSaved = get(portfolioStore).documents.reduce((acc, doc) => acc && doc.is_saved, true);
	if (!allDocumentsSaved) {
		e.returnValue = "Unsaved work will be lost if the web browser tab is closed. Close anyway?";
		e.preventDefault();
	}
}

export function onPaste(e: ClipboardEvent, editor: EditorWrapper) {
	const dataTransfer = e.clipboardData;
	if (!dataTransfer || targetIsTextField(e.target || undefined)) return;
	e.preventDefault();

	editor.ingest(dataTransfer);
}

// A spot that takes dropped files has canceled the event by the time it bubbles up to the window
function isUnclaimedFileDrag(e: DragEvent): boolean {
	return !e.defaultPrevented && Boolean(e.dataTransfer?.types.includes("Files"));
}

export function onDragOver(e: DragEvent) {
	if (!isUnclaimedFileDrag(e)) return;

	// Refusing the drop here keeps the browser from navigating away to open the file
	e.preventDefault();
	if (e.dataTransfer) e.dataTransfer.dropEffect = "none";
}

export function onDrop(e: DragEvent) {
	if (isUnclaimedFileDrag(e)) e.preventDefault();
}

function pointerAttributes(e: PointerEvent): [number, number | undefined, number | undefined, number | undefined, number | undefined, number | undefined, boolean] {
	const isPen = e.pointerType === "pen";
	const eraser = isPen && (e.buttons & 0b10_0000) !== 0; // Pen eraser end is reported as the 32 button bit
	return [e.timeStamp, isPen ? e.pressure : undefined, isPen ? e.tiltX : undefined, isPen ? e.tiltY : undefined, isPen ? e.twist : undefined, isPen ? e.tangentialPressure : undefined, eraser];
}

// Keep the order of these in sync with how `on_mouse_move` reads them in `frontend/wrapper/src/editor_commands.rs`.
function pointerSample(e: PointerEvent): number[] {
	const sample = [e.clientX, e.clientY, e.timeStamp];
	return e.pointerType === "pen" ? [...sample, e.pressure, e.tiltX, e.tiltY, e.twist, e.tangentialPressure] : sample;
}

// Keep heuristic and constants in sync with `ShakeTracker` in `desktop/src/input.rs`.
function detectShake(events: PointerEvent[]): boolean {
	// Every sample is gone through, even once a shake is found, so the next one is looked for from where the pointer is now
	return events.map(addShakeSample).includes(true);
}

function addShakeSample(e: PointerEvent): boolean {
	const SENSITIVITY_DIRECTION_CHANGES = 3;
	const SENSITIVITY_DISTANCE_TO_DISPLACEMENT_RATIO = 0.1;
	const DETECTION_WINDOW_MS = 500;
	const DEBOUNCE_MS = 1000;
	// The squared distances below depend on how far apart the samples are, so a fast mouse is thinned to about the rate of a 60 Hz display
	const MIN_SAMPLE_SPACING_MS = 12;

	// Add the mouse position and time to our list of samples
	const now = e.timeStamp;
	const lastSample = shakeSamples[shakeSamples.length - 1];
	if (lastSample && now - lastSample.time < MIN_SAMPLE_SPACING_MS) return false;
	shakeSamples.push({ x: e.clientX, y: e.clientY, time: now });

	// Remove samples that are older than our time window
	while (shakeSamples.length > 0 && now - shakeSamples[0].time > DETECTION_WINDOW_MS) {
		shakeSamples.shift();
	}

	// We can't be shaking if it's too early in terms of samples or debounce time
	if (shakeSamples.length <= 3 || now - lastShakeTime <= DEBOUNCE_MS) return false;

	// Calculate the total distance traveled
	let totalDistanceSquared = 0;
	for (let i = 1; i < shakeSamples.length; i += 1) {
		const p1 = shakeSamples[i - 1];
		const p2 = shakeSamples[i];
		totalDistanceSquared += (p2.x - p1.x) ** 2 + (p2.y - p1.y) ** 2;
	}

	// Count the number of times the mouse changes direction significantly, and the average position of the mouse
	let directionChanges = 0;
	const averagePoint = { x: 0, y: 0 };
	let averagePointCount = 0;
	for (let i = 0; i < shakeSamples.length - 2; i += 1) {
		const p1 = shakeSamples[i];
		const p2 = shakeSamples[i + 1];
		const p3 = shakeSamples[i + 2];

		const vector1 = { x: p2.x - p1.x, y: p2.y - p1.y };
		const vector2 = { x: p3.x - p2.x, y: p3.y - p2.y };

		// Check if the dot product is negative, which indicates the angle between vectors is > 90 degrees
		if (vector1.x * vector2.x + vector1.y * vector2.y < 0) directionChanges += 1;

		averagePoint.x += p2.x;
		averagePoint.y += p2.y;
		averagePointCount += 1;
	}
	if (averagePointCount > 0) {
		averagePoint.x /= averagePointCount;
		averagePoint.y /= averagePointCount;
	}

	// Calculate the displacement (the distance between the first and last mouse positions)
	const lastPoint = shakeSamples[shakeSamples.length - 1];
	const displacementSquared = (lastPoint.x - averagePoint.x) ** 2 + (lastPoint.y - averagePoint.y) ** 2;

	// A shake is detected if the mouse has traveled a lot but not moved far, and has changed direction enough times
	if (SENSITIVITY_DISTANCE_TO_DISPLACEMENT_RATIO * totalDistanceSquared >= displacementSquared && directionChanges >= SENSITIVITY_DIRECTION_CHANGES) {
		lastShakeTime = now;
		shakeSamples.length = 0;

		return true;
	}

	return false;
}

export function targetIsTextField(target: EventTarget | HTMLElement | undefined): boolean {
	if (!(target instanceof HTMLElement)) return false;
	return (
		target.isContentEditable ||
		target instanceof HTMLTextAreaElement ||
		(target instanceof HTMLInputElement && ["text", "password", "email", "url", "tel", "search", "number", "date", "datetime-local", "month", "time", "week"].includes(target.type))
	);
}

// Tab moves only between the text fields of a dialog, popover, or panel, returning whether it used the key, which elsewhere is a shortcut
export function tabBetweenTextFields(e: KeyboardEvent): boolean {
	if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return false;

	const target = e.target instanceof HTMLElement ? e.target : undefined;
	const inTextField = targetIsTextField(target);
	// Away from a text field, Tab reaches the fields of the dialog or popover the focus is in, or else those of an open dialog
	const scope = inTextField
		? target?.closest("[data-floating-menu-content], [data-panel-body]") || window.document.body
		: target?.closest("[data-floating-menu-content]") || window.document.querySelector("[data-dialog] [data-floating-menu-content]");
	if (!target || !scope) return false;

	e.preventDefault();

	// Text fields that aren't widgets, like those for renaming, keep the focus
	if (inTextField && !target.hasAttribute("data-input-element")) return true;

	const fields = Array.from(scope.querySelectorAll("[data-input-element]")).filter((field): field is HTMLElement => {
		const enabled = field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement ? !field.disabled : targetIsTextField(field);
		return enabled && field.getClientRects().length > 0;
	});
	if (fields.length === 0) return true;

	const step = e.shiftKey ? -1 : 1;
	const index = fields.indexOf(target);
	if (index === -1) fields[step > 0 ? 0 : fields.length - 1].focus();
	else fields[(index + step + fields.length) % fields.length].focus();

	return true;
}

function potentiallyClearTextSelection(e: PointerEvent) {
	// The editor sets what's selected in the hidden field
	if (canvasTextField) return;

	const target = e.target instanceof Element ? e.target : undefined;
	if (target && (targetIsTextField(target) || window.getComputedStyle(target).userSelect !== "none")) return;

	// A text control's selection lives in its shadow tree, which the document's `Selection` reports as collapsed and cannot clear, so each control holding one is collapsed through its own API
	// eslint-disable-next-line graphite/require-data-selectors -- Every text control is wanted here, whichever component drew it
	const controls = window.document.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("textarea, input[type='text']");
	controls.forEach((control) => {
		const caret = control.selectionStart;
		if (typeof caret === "number" && caret !== control.selectionEnd) control.setSelectionRange(caret, caret);
	});

	// A focused editable element's own caret is kept through a press that leaves the focus there, like on a popover's buttons, which only its mousedown decides
	const focused = window.document.activeElement;
	const anchor = window.getSelection()?.anchorNode;
	if (focused instanceof HTMLElement && focused.isContentEditable && anchor && focused.contains(anchor)) {
		setTimeout(() => {
			if (window.document.activeElement !== focused) window.getSelection()?.removeAllRanges();
		});
		return;
	}

	window.getSelection()?.removeAllRanges();
}

// Direct input (desktop only)

// Desktop may route viewport pointer input directly to the editor if no floating menus are open
export function updateDirectInput(editor: EditorWrapper) {
	if (import.meta.env.MODE !== "native") return;

	editor.appWindowDirectInput(openFloatingMenus.size === 0);
}

export function onFloatingMenuOpenChange(menuId: string, open: boolean, editor: EditorWrapper) {
	if (open) openFloatingMenus.add(menuId);
	else openFloatingMenus.delete(menuId);

	updateDirectInput(editor);
}
