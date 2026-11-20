<script lang="ts">
	import { getContext, onDestroy, onMount, untrack } from "svelte";
	import { cubicInOut } from "svelte/easing";
	import { fade } from "svelte/transition";
	import ColorPicker from "/src/components/floating-menus/ColorPicker.svelte";
	import MenuList from "/src/components/floating-menus/MenuList.svelte";
	import LayoutCol from "/src/components/layout/LayoutCol.svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import ScrollbarInput from "/src/components/widgets/inputs/ScrollbarInput.svelte";
	import WidgetLayout from "/src/components/widgets/WidgetLayout.svelte";
	import WidgetSpan from "/src/components/widgets/WidgetSpan.svelte";
	import type { PortfolioStore } from "/src/stores/portfolio";
	import type { TimelineStore } from "/src/stores/timeline";
	import { createSRgba8, sRgba8FromCSS } from "/src/utility-functions/colors";
	import { floatingMenuOpen, targetIsTextField } from "/src/utility-functions/input";
	import { deepEqual, pressesValueWidget } from "/src/utility-functions/widgets";
	import type { EditorWrapper, FillChoice, MenuDirection, SRGBA8, TimelineCurve, TimelineKeyframe, TimelineTrack, TimelineViews } from "/wrapper/pkg/graphite_wasm_wrapper";

	type RowGeometry = { track: TimelineTrack; top: number; height: number; expanded: boolean; valueMin: number; valueMax: number };
	type Point = { x: number; y: number };
	type KeyframeTarget = { curve: TimelineCurve; keyframe: TimelineKeyframe; keyframeIndex: number; row: RowGeometry | undefined };
	type View = { pixelsPerFrame: number; startFrame: number };
	type ValueView = { range: [number, number]; normalized: boolean; rateOfChange?: boolean };
	type Interpolation = TimelineKeyframe["interpolation"];
	// The kind of curve on one side of a keyframe, which is its interpolation, except that a bezier is told apart by whether its handles are placed automatically
	type KeyframeSide = "Hold" | "Linear" | "Auto" | "Bezier";
	type TransformOperation = "grab" | "rotate" | "scale";
	// Where a curve's times and values land in the tracks, as `x = ax * time + bx` and `y = ay * value + by`, where `ay` is 0 for a curve whose values aren't shown or can't be dragged
	type CurveMapping = { index: number; ax: number; bx: number; ay: number; by: number };
	type Transform = {
		operation: TransformOperation;
		// The pointer as the transform began, as it now is, and as the transform follows it (slower than the pointer while Shift is held)
		start: Point;
		last: Point;
		pointer: Point;
		pivot: Point;
		constraint: "x" | "y" | undefined;
		typed: string;
		increments: boolean;
		mappings: CurveMapping[];
	};
	type HandleSide = "left" | "right";
	// A handle selected apart from its keyframe, by its curve's index, its keyframe's index along that curve, and its side
	type HandleReference = [number, number, HandleSide];
	type KeyframeSelection = { keyframes: [number, number][]; handles: HandleReference[] };
	// A keyframe's time and value, and those of its handles if it has them
	type KeyframeShape = { knot: number[]; left: number[] | undefined; right: number[] | undefined };
	type TintSpan = { startX: number; endX: number; firstKeyframe: number; lastKeyframe: number };
	// Dragging a handle reshapes its keyframe from a base, which is how the keyframe was as the drag began (or as Tab, C, or Space last changed what the drag does)
	type HandleDrag = {
		kind: "handle";
		curve: TimelineCurve;
		keyframeIndex: number;
		side: HandleSide;
		mapping: CurveMapping;
		start: Point;
		pointer: Point;
		// From the pointer to the handle, which may be pressed anywhere along its line
		offset: Point;
		started: boolean;
		// How a click without a drag changes the selection: to the handle alone if already selected, without it with Shift, or toggling its keyframe's when Ctrl began pulling it out
		clickSelection: "only" | "deselect" | "toggleKeyframe" | undefined;
		// The selection before pressing the handle selected it, which canceling the drag returns to
		selectionBefore: KeyframeSelection;
		base: KeyframeShape;
		shape: KeyframeShape;
		smooth: boolean;
		// The screen angle the handle keeps while Ctrl is held
		lockedAngle: number | undefined;
		// Where the pointer was as Space began moving the keyframe along with it
		anchorGrab: Point | undefined;
	};
	// Each drag remembers what it changes as it was before, so canceling it can put that back
	type DragState =
		| ({ kind: "transform" } & Transform)
		| { kind: "mold"; curve: TimelineCurve; keyframeIndex: number; start: Point; started: boolean; extend: boolean; valuePerPixel: number }
		| { kind: "scrub"; startTime: number; startView: View | undefined; pointerX: number; allowOutsideRange: boolean }
		| { kind: "range"; edge: "start" | "end"; startTime: number; startView: View | undefined }
		| { kind: "pan"; start: Point; startFrame: number; startScrollTop: number; startView: View | undefined; startValueView: ValueView | undefined; startValueRange: [number, number] }
		| { kind: "zoom"; start: Point; last: Point; startView: View | undefined; startValueView: ValueView | undefined }
		// Begun at a tinted span's grip (if `strip` is set), which moves its keyframes only in time
		// A click without a drag selects `clickSelects` alone, or with `clickToggles`, removes the pressed keyframe from the selection
		| {
				kind: "keyframes";
				start: Point;
				target: KeyframeTarget;
				started: boolean;
				duplicate: boolean;
				clickSelects: KeyframeTarget | undefined;
				clickToggles: boolean;
				selectionBefore: KeyframeSelection;
				valueScales: [number, number][];
				strip: boolean;
		  }
		| HandleDrag
		// A lasso, rather than a box, outlines the selection along the points the pointer passes through
		| { kind: "box"; start: Point; current: Point; extend: boolean; lasso: Point[] | undefined }
		| { kind: "resize"; key: string; startY: number; startHeight: number };
	// What the pointer is over that pressing or dragging it would act on, which is highlighted to show that
	type HoverTarget =
		| { kind: "keyframe"; curve: number; keyframe: number }
		| { kind: "handle"; curve: number; keyframe: number; side: HandleSide }
		| { kind: "segment"; curve: number; keyframe: number }
		// The grip along the bottom of a collapsed row's tinted span, by the keyframe it begins at
		| { kind: "strip"; curve: number; keyframe: number }
		| { kind: "range"; edge: "start" | "end" }
		| { kind: "ruler"; time: number };
	// Where a scrollbar's thumb sits along it (from 0 to 1), its length as a fraction of the scrollbar, and how far in pixels the view moves as the thumb crosses the whole scrollbar
	type ScrollbarGeometry = { position: number; length: number; multiplier: number };

	// The heights, each including its bottom border, of the ruler and of rows naming a node or showing a parameter's curves
	const RULER_HEIGHT = 24;
	const HEADER_ROW_HEIGHT = 25;
	const CHANNEL_ROW_HEIGHT = 25;
	// Like the others, this counts the line beneath the row, so it shows 72 pixels of track
	const EXPANDED_ROW_HEIGHT = 73;
	const MAX_ROW_HEIGHT = 400;
	// How far before frame 0's cell the tracks begin when fit to the view, which leaves room for the curve editor's values along its left side
	const START_INSET = 8;
	const VALUE_LABELS_START_INSET = 48;
	// The room a scrollbar spans beyond the content and the view (in views), then grown by a fraction, as the viewport's scrollbars do
	const SCROLLBAR_MARGIN = 0.5;
	const SCROLLBAR_SPACING = 0.1;
	// Autopanning matches the viewport's (`DRAG_BEYOND_VIEWPORT_*` in the backend's consts.rs), in pixels per second for each pixel the pointer is past an edge, up to a maximum
	const AUTOPAN_MAX_OVEREXTENSION = 50;
	const AUTOPAN_SPEED_FACTOR = 20;
	// How much a Ctrl+middle-drag zooms for each pixel up, as the viewport does
	const ZOOM_PER_PIXEL = 1 / 400;
	// The room kept above and below the curve of an expanded row
	const CURVE_PADDING = 10;
	const KEYFRAME_RADIUS = 4.5;
	// How far from a keyframe's center a press still grabs it, beyond its small outline
	const KEYFRAME_REACH = 8;
	// How near in pixels a press must be to a curve's line to act on it
	const LINE_REACH = 5;
	// How far a held value's label begins after its keyframe, and about how wide its characters are, for showing it only where it fits before the next keyframe
	const HELD_LABEL_INSET = 8;
	const HELD_LABEL_CHARACTER_WIDTH = 6;
	// The ticks along the bottom of a collapsed row's tinted span, taller while hovered, and the height of the grip there that drags the span's keyframes
	const STRIP_TICKS_HEIGHT = 2;
	const STRIP_TICKS_HOVERED_HEIGHT = 5;
	const STRIP_GRIP_HEIGHT = 6;
	const DRAG_THRESHOLD = 3;
	const DOUBLE_CLICK_MILLISECONDS = 500;
	// How long the pointer stays over a tinted span's grip before the open hand shows there, so passing over one doesn't flicker the cursor
	const STRIP_GRAB_CURSOR_MILLISECONDS = 250;
	const MIN_PIXELS_PER_FRAME = 0.5;
	const MAX_PIXELS_PER_FRAME = 80;
	// How near in pixels a press in the ruler must be to an end of the range to drag it rather than the playhead
	const RANGE_GRIP_REACH = 5;
	const HANDLE_FADE_TRANSITION = { duration: 100, easing: cubicInOut };
	// The 15° steps that Shift turns a dragged handle in, and Ctrl turns a rotation in
	const ANGLE_STEP = Math.PI / 12;

	const editor = getContext<EditorWrapper>("editor");
	const portfolio = getContext<PortfolioStore>("portfolio");
	const timeline = getContext<TimelineStore>("timeline");

	let tracksArea = $state<HTMLDivElement | undefined>(undefined);
	let tracksWidth = $state(0);
	let tracksHeight = $state(0);
	// Deferred to the next frame so resizing the drawing doesn't trigger another observation within this one
	const resizeObserver = new ResizeObserver((entries) => {
		const rect = entries[0]?.contentRect;
		if (!rect) return;
		requestAnimationFrame(() => {
			tracksWidth = rect.width;
			tracksHeight = rect.height;
		});
	});

	let scrollTop = $state(0);
	let rowHeights = $state.raw<Record<string, number>>({});
	let drag = $state.raw<DragState | undefined>(undefined);
	// The pointer that began the ongoing drag, so another one (like a second finger) doesn't act on it
	let dragPointerId: number | undefined = undefined;
	let pointerOverTracks = $state(false);
	// Where the pointer last was over the tracks, for transforms begun by a key
	let hoverPoint: Point | undefined = undefined;
	let hover = $state.raw<HoverTarget | undefined>(undefined);
	// Whether the last press moved what it dragged, so a double click doesn't follow a drag
	let lastPressDragged = false;
	// When a keyframe was last pressed, so the second click of a double click doesn't cycle through overlapping keyframes
	let lastKeyframePressTime = -Infinity;
	// The views as a scrollbar's thumb began being dragged, put back if the drag is canceled
	let scrollbarDragStart: { view: View | undefined; valueView: ValueView | undefined; scrollTop: number } | undefined = undefined;
	// Autopanning's pending animation frame, when the last one ran, and the fraction of a pixel left to pan
	let autopanFrame: number | undefined = undefined;
	let autopanTimestamp: number | undefined = undefined;
	let autopanRemainder = 0;
	// The time the playhead is being dragged to, drawn without waiting for the editor to report it back so the playhead keeps pace with an autopanning view
	let scrubTime = $state<number | undefined>(undefined);
	// The key of the row last clicked without Shift, from which Shift+click selects the rows up to the one clicked
	let trackSelectionAnchor: string | undefined = undefined;
	// Set when a right click cancels a drag, so its release doesn't also open the browser's context menu
	let suppressContextMenu = false;

	// Whether the pointer has stayed over tinted spans' grips long enough to show the open hand
	let stripGrabCursor = $state(false);
	const hoveringStrip = $derived(hover?.kind === "strip");
	$effect(() => {
		stripGrabCursor = false;
		if (!hoveringStrip) return;

		const timeout = setTimeout(() => (stripGrabCursor = true), STRIP_GRAB_CURSOR_MILLISECONDS);
		return () => clearTimeout(timeout);
	});

	const playback = $derived($timeline.playback);
	const frameRate = $derived(playback.frameRate);
	const tracks = $derived($timeline.tracks);
	const channelRows = $derived($timeline.channelsLayout);
	const controlBarGroups = $derived($timeline.controlBarLayout);
	const curveEditor = $derived(playback.curveEditor);
	// The curve editor graphs how fast each curve's value changes, rather than the value itself
	const showingRates = $derived(curveEditor && playback.rateOfChange);

	// While keyframes are being reshaped, each row (and normalized curve) keeps the values it spanned as the drag began, rather than refitting under the pointer
	let heldRowRanges = $state.raw<Record<string, [number, number]> | undefined>(undefined);
	let heldNormalizedRanges = $state.raw<Map<number, [number, number]> | undefined>(undefined);
	const rows = $derived(layoutRows(tracks, rowHeights, heldRowRanges, curveEditor));
	// Each curve's extent of values and of rates as last sent, which normalizing needs for every point drawn
	const curveExtents = new WeakMap<TimelineCurve, [number, number]>();
	const rateExtents = new WeakMap<TimelineCurve, [number, number]>();
	// Rows showing handles or a molded curve are drawn last, so what reaches beyond them shows over every other row.
	// Rows raised before (by track key, least recent first) stay above the never-raised ones (ranked -1) so handles fading out aren't cut off.
	let rowRaiseHistory: string[] = [];
	const rowDrawOrder = $derived.by(() => {
		const molded = drag?.kind === "mold" || drag?.kind === "handle" ? drag.curve.index : undefined;
		const raised = rows.filter((row) => row.track.curves.some((curve) => curve.index === molded || curve.keyframes.some((_, keyframeIndex) => handlesShown(curve, keyframeIndex))));
		const raisedKeys = raised.map((row) => row.track.key);
		rowRaiseHistory = [...rowRaiseHistory.filter((key) => !raisedKeys.includes(key)), ...raisedKeys];

		const rank = (index: number) => rowRaiseHistory.indexOf(rows[index].track.key);
		return rows.map((_, index) => index).sort((a, b) => rank(a) - rank(b));
	});

	// The curves of the selected rows, and their distinct colors that the swatch above them shows side by side
	const selectedTrackCurves = $derived(tracks.filter((track) => track.selected).flatMap((track) => track.curves));
	const selectedTrackColors = $derived([...new Set(selectedTrackCurves.map((curve) => curve.color))]);

	// Where the swatch with an open color picker is on screen, and the curves (by index) whose color it sets
	// The picker stays mounted so its menu sees it open and close, which is when it starts and stops closing upon clicks elsewhere
	let colorPicker = $state.raw<{ anchor: DOMRect; curves: number[]; color: SRGBA8 }>({ anchor: new DOMRect(), curves: [], color: createSRgba8(255, 255, 255, 255) });
	let colorPickerOpen = $state(false);
	const colorPickerProps = $derived(pickerProps(colorPicker.curves, colorPicker.color, colorPickerOpen));

	function pickerProps(curves: number[], color: SRGBA8, open: boolean) {
		const colorOrGradient: FillChoice<SRGBA8> = { Solid: color };
		const direction: MenuDirection = "Right";
		const events = {
			open: (e: CustomEvent<boolean>) => {
				colorPickerOpen = e.detail;
			},
			// Each change the picker begins is its own step in the history
			startHistoryTransaction: () => editor.timelineStartCurveColorChange(),
			colorOrGradient: (e: CustomEvent<FillChoice<SRGBA8>>) => {
				if (typeof e.detail === "object" && "Solid" in e.detail) editor.timelineSetCurveColors(new Uint32Array(curves), e.detail.Solid);
			},
		};
		// The picker is a legacy component that sends events, which reach it through this prop
		return { open, colorOrGradient, direction, opaque: true, $$events: events };
	}
	// The menu that right-clicking opens at the pointer, upward from it in the window's lower half: a keyframe's of handle and ease commands, or a segment's of interpolations
	let contextMenu = $state.raw<{ x: number; y: number; upward: boolean; open: boolean; kind: "keyframe" | "segment" }>({ x: 0, y: 0, upward: false, open: false, kind: "keyframe" });
	// The menu's entries, which the backend builds and holds in buttons the panel never shows, the keyframe menu's before the segment menu's
	const contextMenuButton = $derived.by(() => {
		const group = $timeline.contextMenuLayout[0];
		const instance = group && "Row" in group ? group.Row.rowWidgets[contextMenu.kind === "keyframe" ? 0 : 1] : undefined;
		if (!instance || !("TextButton" in instance.widget)) return undefined;
		return { widgetId: instance.widgetId, entries: instance.widget.TextButton.menuListChildren, entriesHash: BigInt(instance.widget.TextButton.menuListChildrenHash) };
	});
	const contextMenuProps = $derived(contextMenuButton && menuProps(contextMenuButton, contextMenu));

	function menuProps(button: NonNullable<typeof contextMenuButton>, menu: typeof contextMenu) {
		const events = {
			open: (e: CustomEvent<boolean>) => {
				contextMenu = { ...contextMenu, open: e.detail };
			},
			selectedEntryValuePath: (e: CustomEvent<string[]>) => editor.widgetValueCommitAndUpdate("TimelinePanelContextMenu", button.widgetId, e.detail, false),
		};
		const direction: MenuDirection = menu.upward ? "Top" : "Bottom";
		// The menu list is a legacy component that sends events, which reach it through this prop
		return { open: menu.open, entries: button.entries, entriesHash: button.entriesHash, direction, minWidth: 180, drawIcon: true, $$events: events };
	}

	function openContextMenu(point: Point, kind: "keyframe" | "segment") {
		const rect = tracksArea?.getBoundingClientRect();
		const [x, y] = [point.x + (rect?.left || 0), point.y + (rect?.top || 0)];
		contextMenu = { x, y, upward: y > window.innerHeight / 2, open: true, kind };
	}
	const contentHeight = $derived(rows.length > 0 ? rows[rows.length - 1].top + rows[rows.length - 1].height : 0);
	const viewportHeight = $derived(tracksHeight);

	const startFrame = $derived(playback.startTime * frameRate);
	const endFrame = $derived(playback.endTime * frameRate);
	// The latest time in the range the playhead rests at: where its last frame begins when timing in frames, or in seconds, the moment the range ends
	const finalTime = $derived(playback.frameBased ? playback.endTime - 1 / frameRate : playback.endTime);
	const keyframeFrameExtent = $derived(extentOf(tracks.flatMap((track) => track.curves.flatMap((curve) => curve.keyframes.map((keyframe) => keyframe.time * frameRate)))));
	const contentStartFrame = $derived(Math.min(0, keyframeFrameExtent[0]));
	const contentEndFrame = $derived(Math.max(endFrame, keyframeFrameExtent[1], 0) + 20);
	// Zooming out stops at a limit, or farther out if that's needed to show the range and every keyframe at once
	const minPixelsPerFrame = $derived(Math.min(MIN_PIXELS_PER_FRAME, Math.max(tracksWidth, 1) / ((contentEndFrame - contentStartFrame) * 1.2)));

	// Until the user zooms or scrolls through time, the view fits the whole range with room after its end
	let adjustedView = $state.raw<View | undefined>(undefined);
	// While keyframes are reshaped, the views hold still rather than refitting under the pointer, apart from those the document keeps
	let heldView = $state.raw<View | undefined>(undefined);
	let heldValueRange = $state.raw<[number, number] | undefined>(undefined);
	const startInset = $derived(curveEditor && !playback.normalizeCurves ? VALUE_LABELS_START_INSET : START_INSET);
	const fittedPixelsPerFrame = $derived(clampZoom((tracksWidth - startInset) / Math.max(endFrame * 1.15, 1)));
	const currentView = $derived(heldView || adjustedView);
	const pixelsPerFrame = $derived(currentView ? currentView.pixelsPerFrame : fittedPixelsPerFrame);
	const viewStartFrame = $derived(currentView ? currentView.startFrame : -startInset / pixelsPerFrame - 0.5);

	const curveEditorCurves = $derived(tracks.flatMap((track) => track.curves).filter((curve) => curve.visible));
	// Until the user zooms or scrolls through values, the curve editor fits its curves, whose values span from -1 to 1 when normalized
	let adjustedValueView = $state.raw<ValueView | undefined>(undefined);
	const fittedValueRange = $derived<[number, number]>(playback.normalizeCurves ? [-1, 1] : showingRates ? rateRange(curveEditorCurves) : valueRange(curveEditorCurves));
	const curveEditorRange = $derived(
		heldValueRange ||
			(adjustedValueView?.normalized === playback.normalizeCurves && (adjustedValueView.rateOfChange || false) === playback.rateOfChange ? adjustedValueView.range : fittedValueRange),
	);
	const curveEditorTop = RULER_HEIGHT + CURVE_PADDING;
	const curveEditorBottom = $derived(viewportHeight - CURVE_PADDING);
	// Gridlines about every 40 pixels, at round values
	const curveEditorGridStep = $derived(niceStep((curveEditorRange[1] - curveEditorRange[0]) / Math.max((curveEditorBottom - curveEditorTop) / 40, 1)));
	const curveEditorGridValues = $derived(range(curveEditorRange[0], curveEditorRange[1], curveEditorGridStep));

	// The document keeps the zoom and scroll, giving them as it becomes active and taking the panel's changes, without either echoing back
	let syncedViews: TimelineViews | undefined = undefined;
	const givenViews = $derived($timeline.views);
	$effect(() => {
		const views = { time: givenViews.time || undefined, value: givenViews.value || undefined };
		if (deepEqual(views, syncedViews)) return;

		syncedViews = views;
		adjustedView = views.time;
		adjustedValueView = views.value;
	});
	$effect(() => {
		const views = { time: adjustedView, value: adjustedValueView };
		if (deepEqual(views, syncedViews)) return;

		syncedViews = views;
		editor.timelineSetViews(views);
	});

	// Another document becoming active ends any drag without sending more of it, which would reach that document, and drops this one's row heights and Shift+click anchor
	const activeDocumentId = $derived($portfolio.documents[$portfolio.activeDocumentIndex]?.id);
	let shownDocumentId: bigint | undefined = undefined;
	$effect(() => {
		if (activeDocumentId === shownDocumentId) return;
		shownDocumentId = activeDocumentId;

		untrack(() => {
			// Playback is held by the editor rather than by a document, so it's still let go
			if (drag?.kind === "scrub") editor.timelineReleasePlayback();
			endDrag();
			scrollbarDragStart = undefined;
			rowHeights = {};
			trackSelectionAnchor = undefined;
		});
	});

	const ruler = $derived(rulerSteps(pixelsPerFrame, playback.frameBased));
	// The frames each cell of the grid spans, as frames mark them whether timing in frames or seconds
	const cellFrames = $derived(rulerSteps(pixelsPerFrame, true).micro);

	const playheadTime = $derived(scrubTime ?? playback.time);
	const playheadX = $derived(timeToX(playheadTime));
	// How far before a frame's moment its cell begins: half a frame when timing in frames, as a frame spans the time around its moment, or none in seconds, where cells lie between moments
	const cellEdgeOffset = $derived(playback.frameBased ? 0.5 : 0);
	// The range's ends lie on the cell edges where its first frame begins and its last frame ends
	const rangeStartX = $derived(Math.round(cellStartX(startFrame)));
	const rangeEndX = $derived(Math.round(cellStartX(endFrame)));
	const playheadFrame = $derived(Math.floor(playheadTime * frameRate + 1e-6));
	// The playhead's frame, or when timing in seconds, its time to the fewest decimal places that give each frame a time of its own
	const playheadLabel = $derived(playback.frameBased ? String(playheadFrame) : secondsLabel(playheadTime, Math.max(Math.ceil(Math.log10(frameRate) - 1e-9), 0)));

	// Time scrolls without end, as values do in the curve editor, while the rows of the tracks scroll like a list
	const horizontalScrollbar = $derived(scrollbarGeometry(cellStartX(contentStartFrame) - startInset, frameToX(contentEndFrame), tracksWidth));
	// The first row, which names a node, lies beneath the ruler, so the rows span the tracks' full height
	const verticalScrollbar = $derived.by((): ScrollbarGeometry => {
		if (curveEditor) {
			const viewHeight = Math.max(viewportHeight - RULER_HEIGHT, 1);
			return scrollbarGeometry(valueToY(fittedValueRange[1], undefined) - RULER_HEIGHT, valueToY(fittedValueRange[0], undefined) - RULER_HEIGHT, viewHeight);
		}

		const maxScrollTop = Math.max(contentHeight - viewportHeight, 0);
		return { position: maxScrollTop > 0 ? scrollTop / maxScrollTop : 0, length: Math.min(viewportHeight / Math.max(contentHeight, 1), 1), multiplier: maxScrollTop };
	});
	// The rows only have a scrollbar while there are more of them than fit
	const verticalScrollbarShown = $derived(curveEditor || contentHeight > Math.max(viewportHeight, 1));

	// Rows scrolled past once some are collapsed or filtered away scroll back, since they may no longer have a scrollbar to do so
	$effect(() => {
		const clamped = clampScrollTop(scrollTop);
		if (clamped !== scrollTop) scrollTop = clamped;
	});

	function clampZoom(pixelsPerFrame: number): number {
		return Math.min(Math.max(pixelsPerFrame, minPixelsPerFrame), MAX_PIXELS_PER_FRAME);
	}

	function setView(pixelsPerFrame: number, startFrame: number) {
		if (heldView) heldView = { pixelsPerFrame, startFrame };
		else adjustedView = { pixelsPerFrame, startFrame };
	}

	function setValueView(range: [number, number]) {
		// Only a finite span (so between finite ends) of differing values can be shown
		const span = range[1] - range[0];
		if (!Number.isFinite(span) || span <= 1e-9) return;

		if (heldValueRange) heldValueRange = range;
		else adjustedValueView = { range, normalized: playback.normalizeCurves, rateOfChange: playback.rateOfChange };
	}

	// Holds the views still as they are until the drag ends, so the pointer keeps its meaning
	function holdViews() {
		heldView = { pixelsPerFrame, startFrame: viewStartFrame };
		if (curveEditor) heldValueRange = curveEditorRange;
	}

	// Zooms and scrolls to fit all the keyframes, or only the selected ones, along with their values in the curve editor
	function frameKeyframes(onlySelected: boolean) {
		const curves = curveEditor ? curveEditorCurves : tracks.flatMap((track) => track.curves).filter((curve) => curve.visible);
		const keyframes = curves.flatMap((curve) => curve.keyframes.flatMap((keyframe, index) => (!onlySelected || keyframe.selected ? [{ curve, keyframe, index }] : [])));
		if (keyframes.length === 0 || tracksWidth <= 0) return;

		// Ten frames at the least, with a tenth of the span to spare at each side
		const [first, last] = extentOf(keyframes.map(({ keyframe }) => keyframe.time * frameRate));
		const span = Math.max(last - first, 10) * 1.2;
		const zoom = clampZoom(tracksWidth / span);
		setView(zoom, (first + last) / 2 - tracksWidth / 2 / zoom);

		if (!curveEditor) return;

		// Rates are fit along the segments beside each keyframe, or at rest beyond a curve's ends
		const [min, max] = extentOf(
			keyframes.flatMap(({ curve, index }) => {
				const value = keyframeDisplayValue(curve, index);
				if (!showingRates) return [value];

				const [previous, keyframe, next] = [curve.keyframes[index - 1], curve.keyframes[index], curve.keyframes[index + 1]];
				const incoming = previous ? rateSamples(previous, keyframe) : [[keyframe.time, 0]];
				const outgoing = next ? rateSamples(keyframe, next) : [[keyframe.time, 0]];
				return [value, ...[...incoming, ...outgoing].map(([, rate]) => displayRate(curve, rate))];
			}),
		);

		// At least a quarter of the span that fits every curve, so a lone keyframe isn't zoomed in on without limit
		const valueSpan = Math.max(max - min, (fittedValueRange[1] - fittedValueRange[0]) / 4) * 1.2;
		// Halved before adding, so huge values don't overflow
		const middle = min / 2 + max / 2;
		const padded: [number, number] = [middle - valueSpan / 2, middle + valueSpan / 2];
		// Without the room around it where that would overflow
		setValueView(padded.every(Number.isFinite) ? padded : [min, max]);
	}

	// The picker opens beside the clicked part of the swatch, which is a slice of it where the swatch is split between several curves' colors
	function openColorPicker(e: MouseEvent, curves: number[], color: string | undefined) {
		if (!(e.currentTarget instanceof Element)) return;

		colorPicker = { anchor: e.currentTarget.getBoundingClientRect(), curves, color: (color && sRgba8FromCSS(color)) || createSRgba8(255, 255, 255, 255) };
		colorPickerOpen = true;
	}

	onMount(() => {
		if (tracksArea) resizeObserver.observe(tracksArea);

		// Ahead of the editor's own shortcuts, which would otherwise act on the same keys
		window.addEventListener("keydown", windowKeyDown, true);
		window.addEventListener("keyup", windowKeyUp, true);
		window.addEventListener("contextmenu", windowContextMenu, true);
	});

	onDestroy(() => {
		// A drag the panel closes during is canceled, before the views it put back are kept
		abortDrag();
		timeline.keepViews({ time: adjustedView, value: adjustedValueView });

		window.removeEventListener("keydown", windowKeyDown, true);
		window.removeEventListener("keyup", windowKeyUp, true);
		window.removeEventListener("contextmenu", windowContextMenu, true);
		resizeObserver.disconnect();
	});

	// ====================
	// Geometry and mapping
	// ====================

	function layoutRows(tracks: TimelineTrack[], heights: Record<string, number>, heldRanges: Record<string, [number, number]> | undefined, curveEditor: boolean): RowGeometry[] {
		const result: RowGeometry[] = [];
		let top = 0;
		tracks.forEach((track) => {
			// The curve editor draws every curve on one graph, so its rows keep their default height rather than stretching to show curves
			const resizedHeight = curveEditor ? undefined : heights[track.key] || track.height;
			const height = resizedHeight || (track.header ? HEADER_ROW_HEIGHT : CHANNEL_ROW_HEIGHT);
			const [valueMin, valueMax] = heldRanges?.[track.key] || valueRange(track.curves);
			result.push({ track, top, height, expanded: !track.header && height > CHANNEL_ROW_HEIGHT, valueMin, valueMax });
			top += height;
		});
		return result;
	}

	// The extent of the values the curves pass through, widened when it would be empty
	function valueRange(curves: TimelineCurve[]): [number, number] {
		let min = Infinity;
		let max = -Infinity;
		curves.forEach((curve) => {
			const [curveMin, curveMax] = curveExtent(curve);
			min = Math.min(min, curveMin);
			max = Math.max(max, curveMax);
		});
		if (!Number.isFinite(min)) return [-1, 1];
		if (max - min < 1e-9) return widenedRange(min, max);
		return [min, max];
	}

	// A range around values that hardly differ, by at least 1 or else by enough to still differ at their magnitude
	function widenedRange(min: number, max: number): [number, number] {
		const margin = Math.max(1, Math.abs(min) * 1e-9, Math.abs(max) * 1e-9);
		return [min - margin, max + margin];
	}

	// The lowest and highest values a curve passes through, at its keyframes and where a bezier segment overshoots them, in O(n) for n keyframes
	function curveExtent(curve: TimelineCurve): [number, number] {
		const remembered = curveExtents.get(curve);
		if (remembered) return remembered;

		const values = curve.keyframes.flatMap((keyframe, index) => {
			const next = curve.keyframes[index + 1];
			const turns = next && keyframe.interpolation === "Bezier" && keyframe.rightHandle ? bezierTurningValues(keyframe, next) : [];
			return [keyframe.value, ...turns];
		});
		// An integer curve's steps reach the nearest whole numbers
		const reached = curve.kind === "Integer" ? [...values, ...values.map(roundInteger)] : values;

		const extent = extentOf(reached);
		curveExtents.set(curve, extent);
		return extent;
	}

	// The lowest and highest of any number of values, in O(n)
	function extentOf(values: number[]): [number, number] {
		let [min, max] = [Infinity, -Infinity];
		values.forEach((value) => {
			min = Math.min(min, value);
			max = Math.max(max, value);
		});
		return [min, max];
	}

	// A value rounded to an integer as the animation library rounds an integer curve's, with halves away from zero
	function roundInteger(value: number): number {
		return Math.sign(value) * Math.round(Math.abs(value));
	}

	// The values where a bezier segment turns back, at the moments between its ends where its value stops rising or falling
	function bezierTurningValues(start: TimelineKeyframe, end: TimelineKeyframe): number[] {
		return bezierTurningFractions(start, end).map((t) => segmentPoint(start, end, t)[1]);
	}

	// The fractions `t` through a bezier segment, in order, where its value turns back
	function bezierTurningFractions(start: TimelineKeyframe, end: TimelineKeyframe): number[] {
		const [, [, rightHandleValue], [, leftHandleValue]] = bezierPoints(start, end);
		const [a, b, c] = [rightHandleValue - start.value, leftHandleValue - rightHandleValue, end.value - leftHandleValue];

		// Where the value's rate of change, a quadratic in `t` once divided by 3, is zero
		const [quadratic, linear, constant] = [a - 2 * b + c, 2 * (b - a), a];
		let roots: number[] = [];
		if (Math.abs(quadratic) < 1e-12) {
			if (Math.abs(linear) > 1e-12) roots = [-constant / linear];
		} else {
			const discriminant = linear * linear - 4 * quadratic * constant;
			if (discriminant >= 0) roots = [1, -1].map((sign) => (-linear + sign * Math.sqrt(discriminant)) / (2 * quadratic));
		}
		return roots.filter((t) => t > 0 && t < 1).sort((first, second) => first - second);
	}

	// The extent of the rates the curves' values change at, widened when it would be empty
	function rateRange(curves: TimelineCurve[]): [number, number] {
		let min = 0;
		let max = 0;
		curves.forEach((curve) => {
			const [curveMin, curveMax] = rateExtent(curve);
			min = Math.min(min, curveMin);
			max = Math.max(max, curveMax);
		});
		return max - min < 1e-9 ? [-1, 1] : [min, max];
	}

	// The lowest and highest rates a curve's value changes at, including zero where it holds beyond its ends, in O(n) for n keyframes
	function rateExtent(curve: TimelineCurve): [number, number] {
		const remembered = rateExtents.get(curve);
		if (remembered) return remembered;

		const extent: [number, number] = [0, 0];
		curve.keyframes.slice(0, -1).forEach((start, index) => {
			rateSamples(start, curve.keyframes[index + 1]).forEach(([, rate]) => {
				extent[0] = Math.min(extent[0], rate);
				extent[1] = Math.max(extent[1], rate);
			});
		});
		rateExtents.set(curve, extent);
		return extent;
	}

	function frameToX(frame: number): number {
		return (frame - viewStartFrame) * pixelsPerFrame;
	}

	// Where the grid cell of a frame begins
	function cellStartX(frame: number): number {
		return frameToX(frame - cellEdgeOffset);
	}

	function timeToX(time: number): number {
		return frameToX(time * frameRate);
	}

	function xToFrame(x: number): number {
		return x / pixelsPerFrame + viewStartFrame;
	}

	// Whether a row is drawn, as it is while any of it lies within the tracks' height
	function rowDrawn(row: RowGeometry): boolean {
		const top = row.top - scrollTop;
		return top + row.height > 0 && top < viewportHeight;
	}

	// The middle of a collapsed row, along the whole pixel its line is drawn on
	function collapsedMiddle(height: number): number {
		return Math.floor((height - 1) / 2) + 0.5;
	}

	// The values shown within an expanded row (relative to its top), or within the curve editor, and where the lowest and highest of them lie
	function valueBounds(row: RowGeometry | undefined): [number, number, number, number] {
		if (!row) return [curveEditorRange[0], curveEditorRange[1], curveEditorTop, curveEditorBottom];

		// A row just stretched past its collapsed height grows its curve out of the middle line, where it was drawn while collapsed
		const padding = Math.max(CURVE_PADDING, (row.height - 1) / 2 - (row.height - CHANNEL_ROW_HEIGHT));
		return [row.valueMin, row.valueMax, padding, row.height - 1 - padding];
	}

	// The vertical position of a value within an expanded row (relative to its top), or within the curve editor
	function valueToY(value: number, row: RowGeometry | undefined): number {
		const [min, max, top, bottom] = valueBounds(row);
		return bottom - ((value - min) / (max - min)) * (bottom - top);
	}

	function valuePerPixel(row: RowGeometry | undefined): number {
		const [min, max, top, bottom] = valueBounds(row);
		return (max - min) / Math.max(bottom - top, 1);
	}

	// A curve's value as the curve editor shows it, which when normalizing places the curve's extent between -1 and 1
	function displayValue(curve: TimelineCurve, value: number): number {
		if (!playback.normalizeCurves) return value;
		const [min, max] = normalizedRange(curve);
		return ((value - min) / (max - min)) * 2 - 1;
	}

	function actualValue(curve: TimelineCurve, display: number): number {
		if (!playback.normalizeCurves) return display;
		const [min, max] = normalizedRange(curve);
		return min + ((display + 1) / 2) * (max - min);
	}

	// The extent of a curve's values that normalizing places between -1 and 1, however small, widened only around a value held throughout
	function normalizedRange(curve: TimelineCurve): [number, number] {
		const held = heldNormalizedRanges?.get(curve.index);
		if (held) return held;

		const [min, max] = curveExtent(curve);
		if (!Number.isFinite(min)) return [-1, 1];
		return max > min ? [min, max] : widenedRange(min, max);
	}

	// How far a curve's value moves for each unit the curve editor shows it moving
	function displayScale(curve: TimelineCurve): number {
		return actualValue(curve, 1) - actualValue(curve, 0);
	}

	// A curve's rate of change as the curve editor shows it, which when normalizing reaches 1 or -1 where the curve changes fastest
	function displayRate(curve: TimelineCurve, rate: number): number {
		if (!playback.normalizeCurves) return rate;
		const [min, max] = rateExtent(curve);
		const peak = Math.max(-min, max);
		return peak > 0 ? rate / peak : rate;
	}

	// A keyframe's value as the curve editor shows it, or while showing rates, halfway between the rates coming into and going out of it
	function keyframeDisplayValue(curve: TimelineCurve, index: number): number {
		const [previous, keyframe, next] = [curve.keyframes[index - 1], curve.keyframes[index], curve.keyframes[index + 1]];
		if (!showingRates) return displayValue(curve, keyframe.value);

		const incoming = previous ? segmentSlope(previous, keyframe, 1) : 0;
		const outgoing = next ? segmentSlope(keyframe, next, 0) : 0;
		return displayRate(curve, (incoming + outgoing) / 2);
	}

	// The vertical position of a value of a curve, in its expanded row or else in the curve editor
	function curveValueToY(curve: TimelineCurve, value: number, row: RowGeometry | undefined): number {
		return valueToY(row ? value : displayValue(curve, value), row);
	}

	function rateToY(curve: TimelineCurve, rate: number): number {
		return valueToY(displayRate(curve, rate), undefined);
	}

	function keyframeY(curve: TimelineCurve, keyframeIndex: number, row: RowGeometry | undefined): number {
		if (!row) return valueToY(keyframeDisplayValue(curve, keyframeIndex), undefined);
		if (!row.expanded) return collapsedMiddle(row.height);
		return valueToY(curve.keyframes[keyframeIndex].value, row);
	}

	// The frames between the ruler's finest marks, and how many lie between its smaller and its numbered marks, at round frames or round seconds
	// In frames, the finest marks stay on every frame until zoomed out past ten frames between numbers
	function rulerSteps(pixelsPerFrame: number, frameBased: boolean): { micro: number; minorEvery: number; majorEvery: number; decimals: number } {
		// Zoomed out past these round steps, numbered marks are 1, 2, or 5 times a power of ten hours (or frames) apart
		if (!frameBased) {
			const candidates = [0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1200, 1800, 3600];
			const major = candidates.find((seconds) => seconds * frameRate * pixelsPerFrame >= 60) || 3600 * niceStep(60 / (frameRate * pixelsPerFrame) / 3600);
			return { micro: (major / 10) * frameRate, minorEvery: 2, majorEvery: 10, decimals: Math.max(Math.ceil(-Math.log10(major) - 1e-9), 0) };
		}

		const candidates = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000, 2000, 5000];
		const major = candidates.find((frames) => frames * pixelsPerFrame >= 60) || niceStep(60 / pixelsPerFrame);
		if (major < 10) return { micro: 1, minorEvery: 1, majorEvery: major, decimals: 0 };
		return { micro: major / 10, minorEvery: 2, majorEvery: 10, decimals: 0 };
	}

	// A time like "1.5s", without trailing zeros
	function secondsLabel(seconds: number, decimals: number): string {
		return `${Number(seconds.toFixed(decimals))}s`;
	}

	// The ruler's marks across the view, with numbers at the tallest ones, on the edges of cells
	// Those are where frames begin, as a frame lasts through its cell, while in seconds they're the moments themselves
	function rulerMarks(): { x: number; height: number; label: string | undefined }[] {
		const first = Math.floor(xToFrame(0) / ruler.micro);
		const last = Math.ceil(xToFrame(tracksWidth) / ruler.micro);

		// The finest marks lie at least a few pixels apart, so there are fewer of them than pixels
		const count = last - first + 1;
		if (!Number.isFinite(count) || count <= 0 || count > tracksWidth + 2) return [];

		return Array.from({ length: count }, (_, offset) => {
			const step = first + offset;
			const frame = step * ruler.micro;
			const major = step % ruler.majorEvery === 0;
			const height = major ? 16 : step % ruler.minorEvery === 0 ? 6 : 3;
			const label = playback.frameBased ? String(Math.round(frame)) : secondsLabel(frame / frameRate, ruler.decimals);
			return { x: Math.round(cellStartX(frame)), height, label: major ? label : undefined };
		});
	}

	// A scrollbar spanning the content and the view with room beyond both, so a view moved farther from the content spans more and shrinks the thumb
	function scrollbarGeometry(contentStart: number, contentEnd: number, viewSize: number): ScrollbarGeometry {
		// Content too far away to measure gives way to the view's own edges
		const [measuredStart, measuredEnd] = [Number.isFinite(contentStart) ? contentStart : 0, Number.isFinite(contentEnd) ? contentEnd : viewSize];

		const middle = viewSize / 2;
		const start = Math.min(measuredStart, middle) - viewSize * SCROLLBAR_MARGIN;
		const end = Math.max(measuredEnd, middle) + viewSize * SCROLLBAR_MARGIN;
		const span = (end - start) * (1 + SCROLLBAR_SPACING);
		const multiplier = Math.max(span - viewSize, 1);
		return { position: 0.5 - ((start + end) / 2 - middle) / multiplier, length: Math.min(viewSize / span, 1), multiplier };
	}

	// The multiples of a step from start through end, each found from how many steps it is from zero, since adding a step to a far larger value may not change it
	function range(start: number, end: number, step: number): number[] {
		if (step <= 0) return [];

		const first = Math.ceil(start / step);
		const count = Math.floor(end / step) - first + 1;
		if (!Number.isFinite(count) || count <= 0) return [];

		return Array.from({ length: count }, (_, index) => (first + index) * step);
	}

	// ==============
	// Curve drawing
	// ==============

	// The SVG path of a curve between its keyframes, matching how the animation is evaluated, with flat extensions beyond its ends left to a separate path
	// A curve's shape, or only that of its segments that change (or that hold) if `changing` is given
	function curvePath(curve: TimelineCurve, row: RowGeometry | undefined, changing?: boolean): string {
		const keyframes = curve.keyframes;
		if (keyframes.length === 0) return "";

		const point = (time: number, value: number) => `${timeToX(time)},${curveValueToY(curve, value, row)}`;
		let path = "";
		let joined = false;
		for (let i = 0; i < keyframes.length - 1; i++) {
			const start = keyframes[i];
			const end = keyframes[i + 1];
			if (changing !== undefined && segmentChanges(start, end) !== changing) {
				joined = false;
				continue;
			}

			if (!joined) path += `M${point(start.time, start.value)}`;
			joined = true;

			if (start.interpolation === "Hold") {
				path += `L${point(end.time, start.value)}L${point(end.time, end.value)}`;
			} else if (start.interpolation === "Linear" || !start.rightHandle) {
				path += `L${point(end.time, end.value)}`;
			} else {
				const [, rightHandle, leftHandle] = bezierPoints(start, end);
				path += `C${point(rightHandle[0], rightHandle[1])} ${point(leftHandle[0], leftHandle[1])} ${point(end.time, end.value)}`;
			}
		}
		return path;
	}

	// The control points of a bezier segment as `segment_bezier` in the animation library gives them, with handles reaching past each other in time shortened together along their angles
	function bezierPoints(start: TimelineKeyframe, end: TimelineKeyframe): number[][] {
		const rightHandle = start.rightHandle || [start.time, start.value];
		const leftHandle = end.leftHandle || [end.time, end.value];
		const rightOffset = [Math.max(rightHandle[0] - start.time, 0), rightHandle[1] - start.value];
		const leftOffset = [Math.min(leftHandle[0] - end.time, 0), leftHandle[1] - end.value];

		const reach = rightOffset[0] - leftOffset[0];
		const length = end.time - start.time;
		const factor = reach > length ? length / reach : 1;
		return [
			[start.time, start.value],
			[start.time + rightOffset[0] * factor, start.value + rightOffset[1] * factor],
			[end.time + leftOffset[0] * factor, end.value + leftOffset[1] * factor],
			[end.time, end.value],
		];
	}

	// An integer curve's whole-number steps, as `integerSteps` finds them, or only those of its segments that change (or that hold) if `changing` is given
	// A step up or down at a keyframe belongs to the segment before it, as a hold's does in `curvePath`
	function steppedPath(curve: TimelineCurve, row: RowGeometry | undefined, changing?: boolean): string {
		const keyframes = curve.keyframes;
		const y = (value: number) => curveValueToY(curve, value, row);

		// The whole number the path has reached, or undefined between the pieces of a path broken by the segments left out
		let value: number | undefined;
		let path = "";
		const stepTo = (time: number, sample: number) => {
			const rounded = roundInteger(sample);
			if (value === undefined) path += `M${timeToX(time)},${y(rounded)}`;
			else if (rounded !== value) path += `H${timeToX(time)}V${y(rounded)}`;
			value = rounded;
		};

		for (let i = 0; i < keyframes.length - 1; i++) {
			const [start, end] = [keyframes[i], keyframes[i + 1]];
			if (changing !== undefined && segmentChanges(start, end) !== changing) {
				// The piece drawn so far ends where this segment begins, after any step there
				if (value !== undefined) {
					stepTo(start.time, start.value);
					path += `H${timeToX(start.time)}`;
				}
				value = undefined;
				continue;
			}

			integerSteps(start, end).forEach(([time, stepValue]) => stepTo(time, stepValue));
		}

		const last = keyframes[keyframes.length - 1];
		if (value === undefined || !last) return path;
		stepTo(last.time, last.value);
		return `${path}H${timeToX(last.time)}`;
	}

	// The [time, integer] where an integer curve's segment begins and where each step within view happens, as its value rounds to another integer when evaluated
	// Found by halving the stretches where the value only rises or only falls until each holds one step, which bisection then places
	function integerSteps(start: TimelineKeyframe, end: TimelineKeyframe): number[][] {
		const steps = [[start.time, roundInteger(start.value)]];
		const [viewStart, viewEnd] = [xToFrame(-LINE_REACH) / frameRate, xToFrame(tracksWidth + LINE_REACH) / frameRate];
		if (start.interpolation === "Hold" || end.time < viewStart || start.time > viewEnd) return steps;

		// At most a few steps for each pixel across the view
		const maxSteps = 4 * (tracksWidth + 2 * LINE_REACH);

		const timeAt = (t: number) => segmentPoint(start, end, t)[0];
		const valueAt = (t: number) => roundInteger(segmentPoint(start, end, t)[1]);
		// The earliest fraction from `low` to `high` where a condition that then keeps holding holds, to within a hundredth of a pixel
		const bisect = (low: number, high: number, holds: (t: number) => boolean) => {
			let [before, after] = [low, high];
			let [beforeX, afterX] = [timeToX(timeAt(low)), timeToX(timeAt(high))];
			while (Math.abs(afterX - beforeX) > 0.01) {
				const middle = (before + after) / 2;
				if (middle <= before || middle >= after) break;

				const middleX = timeToX(timeAt(middle));
				if (holds(middle)) [after, afterX] = [middle, middleX];
				else [before, beforeX] = [middle, middleX];
			}
			return after;
		};

		// The steps from `low`, where the value rounds to `from`, through `high`, where it rounds to `to`
		const stepsBetween = (low: number, high: number, from: number, to: number) => {
			if (from === to || Number.isNaN(to - from)) return;

			if (Math.abs(to - from) === 1) {
				const direction = to - from;
				steps.push([timeAt(bisect(low, high, (t) => (valueAt(t) - to) * direction >= 0)), to]);
				return;
			}

			// Steps under a pixel apart, past the most drawn, or too near for floating point to divide are drawn as one
			const pixels = Math.abs(timeToX(timeAt(high)) - timeToX(timeAt(low)));
			const middle = (low + high) / 2;
			if (pixels < 1 || Number.isNaN(pixels) || steps.length >= maxSteps || middle <= low || middle >= high) {
				steps.push([timeAt(high), to]);
				return;
			}

			const value = valueAt(middle);
			stepsBetween(low, middle, from, value);
			stepsBetween(middle, high, value, to);
		};

		// The part within view, since time only moves forward through the segment
		const first = start.time < viewStart ? bisect(0, 1, (t) => timeAt(t) >= viewStart) : 0;
		const last = end.time > viewEnd ? bisect(first, 1, (t) => timeAt(t) > viewEnd) : 1;
		const entered = valueAt(first);
		if (entered !== steps[0][1]) steps.push([timeAt(first), entered]);

		// Split where a bezier's value turns back
		const turns = start.interpolation === "Bezier" && start.rightHandle ? bezierTurningFractions(start, end) : [];
		const bounds = [first, ...turns.filter((t) => t > first && t < last), last];
		bounds.slice(1).forEach((high, index) => stepsBetween(bounds[index], high, valueAt(bounds[index]), valueAt(high)));
		return steps;
	}

	// The time and value the fraction `t` of the way through a segment, along its bezier (or line, or hold)
	function segmentPoint(start: TimelineKeyframe, end: TimelineKeyframe, t: number): number[] {
		const time = start.time + (end.time - start.time) * t;
		if (start.interpolation === "Hold") return [time, start.value];
		if (start.interpolation === "Linear" || !start.rightHandle) return [time, start.value + (end.value - start.value) * t];

		const points = bezierPoints(start, end);
		const at = (k: number) => (1 - t) ** 3 * points[0][k] + 3 * (1 - t) ** 2 * t * points[1][k] + 3 * (1 - t) * t ** 2 * points[2][k] + t ** 3 * points[3][k];
		return [at(0), at(1)];
	}

	// A held curve's values, each labeled beside its keyframe (on the line it holds along) where there's room before the next keyframe
	function heldLabels(curve: TimelineCurve, row: RowGeometry | undefined): { keyframeX: number; x: number; lineY: number; text: string }[] {
		return curve.keyframes.flatMap((keyframe, index) => {
			const keyframeX = timeToX(keyframe.time);
			const next = curve.keyframes[index + 1];
			const nextX = next ? timeToX(next.time) : Infinity;

			const text = keyframe.label || "";
			const fits = text.length * HELD_LABEL_CHARACTER_WIDTH <= nextX - keyframeX - HELD_LABEL_INSET * 2;
			if (!text || !fits || keyframeX > tracksWidth || nextX < 0) return [];
			return [{ keyframeX, x: keyframeX + HELD_LABEL_INSET, lineY: keyframeY(curve, index, row), text }];
		});
	}

	// The mask cutting a held curve's lines away around the labels of its values
	function heldLabelsMask(curve: TimelineCurve): string | undefined {
		return curve.kind === "Held" ? `url(#timeline-held-labels-${curve.index})` : undefined;
	}

	function extensionPaths(curve: TimelineCurve, row: RowGeometry | undefined): string {
		const keyframes = curve.keyframes;
		if (keyframes.length === 0) return "";

		const first = keyframes[0];
		const last = keyframes[keyframes.length - 1];
		// An integer curve holds beyond its ends at the integers its ends round to
		const held = (value: number) => (curve.kind === "Integer" ? roundInteger(value) : value);
		const firstY = !row && showingRates ? rateToY(curve, 0) : curveValueToY(curve, held(first.value), row);
		const lastY = !row && showingRates ? rateToY(curve, 0) : curveValueToY(curve, held(last.value), row);
		return `M0,${firstY}H${timeToX(first.time)} M${timeToX(last.time)},${lastY}H${tracksWidth}`;
	}

	// The rate a curve's value changes at between its keyframes, from rest before the first until rest again after the last, jumping where the rate changes at once
	function ratePath(curve: TimelineCurve): string {
		const keyframes = curve.keyframes;
		if (keyframes.length < 2) return "";

		const samples = keyframes.slice(0, -1).flatMap((start, index) => rateSamples(start, keyframes[index + 1]));
		const points = [[keyframes[0].time, 0], ...samples, [keyframes[keyframes.length - 1].time, 0]];
		return points.map(([time, rate], index) => `${index === 0 ? "M" : "L"}${timeToX(time)},${rateToY(curve, rate)}`).join("");
	}

	// The spans between keyframes, and whether the value changes along each
	function segments(curve: TimelineCurve): { start: number; end: number; changing: boolean; startKeyframe: TimelineKeyframe; endKeyframe: TimelineKeyframe }[] {
		const result = [];
		for (let i = 0; i < curve.keyframes.length - 1; i++) {
			const startKeyframe = curve.keyframes[i];
			const endKeyframe = curve.keyframes[i + 1];
			result.push({ start: startKeyframe.time, end: endKeyframe.time, changing: segmentChanges(startKeyframe, endKeyframe), startKeyframe, endKeyframe });
		}
		return result;
	}

	// The spans of a curve's row tinted where its value changes, between the keyframes at their ends (or when timing in frames, out to the outer edges of their cells), and those keyframes' indices
	function tintSpans(curve: TimelineCurve): TintSpan[] {
		const runs: { start: number; end: number; firstKeyframe: number; lastKeyframe: number }[] = [];
		segments(curve).forEach((segment, index) => {
			if (!segment.changing) return;

			const last = runs[runs.length - 1];
			if (last && last.lastKeyframe === index) {
				last.end = segment.end;
				last.lastKeyframe = index + 1;
			} else {
				runs.push({ start: segment.start, end: segment.end, firstKeyframe: index, lastKeyframe: index + 1 });
			}
		});

		// Out to the cell edges (but a pixel short, before the line between cells), or halfway into a hold briefer than that so the spans beside it don't overlap
		const toCellEdge = cellEdgeOffset / frameRate;
		return runs.map((run, index) => {
			const before = index > 0 ? Math.min((run.start - runs[index - 1].end) / 2, toCellEdge) : toCellEdge;
			const after = index < runs.length - 1 ? Math.min((runs[index + 1].start - run.end) / 2, toCellEdge) : toCellEdge;
			return { startX: timeToX(run.start - before), endX: timeToX(run.end + after) - 1, firstKeyframe: run.firstKeyframe, lastKeyframe: run.lastKeyframe };
		});
	}

	// The parts of each curve's tinted spans that are shown, cut away where a curve before it in its row is tinted, so a later curve's color only appears where those before it hold
	const shownTintSpans = $derived.by(() => {
		const shown = tracks.flatMap((track) => {
			const taken: TintSpan[] = [];
			return track.curves.map((curve): [number, TintSpan[]] => {
				const spans = tintSpans(curve);
				const uncovered = taken.reduce((pieces, other) => pieces.flatMap((piece) => spanOutside(piece, other)), spans);
				taken.push(...spans);
				return [curve.index, uncovered];
			});
		});
		return new Map(shown);
	});

	// The parts of a tinted span outside another, each stopping short of the line between cells beside the other as tinted spans do
	function spanOutside(span: TintSpan, other: TintSpan): TintSpan[] {
		if (span.endX <= other.startX || other.endX <= span.startX) return [span];

		const before = { ...span, endX: Math.min(span.endX, other.startX - 1) };
		const after = { ...span, startX: Math.max(span.startX, other.endX + 1) };
		return [before, after].filter((piece) => piece.endX > piece.startX);
	}

	// Whether a segment's value changes anywhere along it, rather than holding flat
	function segmentChanges(start: TimelineKeyframe, end: TimelineKeyframe): boolean {
		if (start.interpolation === "Hold") return false;

		// A bezier stays within its control points, so it's flat exactly where they all share the start's value
		const values = start.interpolation === "Bezier" && start.rightHandle ? bezierPoints(start, end).map(([, value]) => value) : [end.value];
		return values.some((value) => Math.abs(value - start.value) > 1e-9);
	}

	// Notches along a collapsed row's line, spaced farther apart where the value changes faster, as a sense of its speed
	function speedNotches(curve: TimelineCurve): number[] {
		const notches: number[] = [];

		segments(curve).forEach((segment) => {
			if (!segment.changing) return;
			const startX = Math.max(timeToX(segment.start), 0);
			const endX = Math.min(timeToX(segment.end), tracksWidth);
			if (endX <= startX) return;

			// The value's rate of change through the segment, from samples of its shape
			const samples = rateSamples(segment.startKeyframe, segment.endKeyframe);
			const peak = extentOf(samples.map(([, rate]) => Math.abs(rate)))[1];
			if (peak <= 0) return;

			// Each notch is spaced by the rate at the last sample at or before its time
			let sample = 0;
			let x = startX + 3;
			while (x < endX - 2) {
				notches.push(x);
				const time = xToFrame(x) / frameRate;
				while (sample < samples.length - 1 && samples[sample + 1][0] <= time) sample++;
				x += 3 + 18 * (Math.abs(samples[sample][1]) / peak);
			}
		});

		return notches;
	}

	// The slope of a segment's value over time at the fraction `t` through it, measured just within its ends so a retracted handle gives its limit there
	function segmentSlope(start: TimelineKeyframe, end: TimelineKeyframe, t: number): number {
		if (start.interpolation === "Hold") return 0;
		if (start.interpolation !== "Bezier" || !start.rightHandle) return (end.value - start.value) / Math.max(end.time - start.time, 1e-9);

		const [p0, p1, p2, p3] = bezierPoints(start, end);
		const within = Math.min(Math.max(t, 1e-4), 1 - 1e-4);
		const derivative = (k: number) => 3 * (1 - within) ** 2 * (p1[k] - p0[k]) + 6 * (1 - within) * within * (p2[k] - p1[k]) + 3 * within ** 2 * (p3[k] - p2[k]);
		const dx = derivative(0);
		return dx > 0 ? derivative(1) / dx : 0;
	}

	// Times through a segment with the slopes there, along a bezier, or at the ends of a line or hold, where the slope stays the same
	function rateSamples(start: TimelineKeyframe, end: TimelineKeyframe): number[][] {
		const samples = start.interpolation === "Bezier" && start.rightHandle ? 48 : 1;
		return Array.from({ length: samples + 1 }, (_, step) => [segmentPoint(start, end, step / samples)[0], segmentSlope(start, end, step / samples)]);
	}

	// A keyframe's outline, each half shaped by the curve on that side as After Effects shapes them: square for Hold, pointed for Linear, round for Auto, and an hourglass for user-placed handles
	function keyframeOutline(curve: TimelineCurve, index: number, x: number, y: number, radius: number): string {
		const [incoming, outgoing] = keyframeSides(curve, index);
		const extent = (kind: KeyframeSide) => radius * { Linear: 1, Auto: 0.8, Hold: 0.75, Bezier: 0.8 }[kind];

		// Both halves share the height of the taller one, so they meet along the center line, while each keeps the width of its own kind
		const height = Math.max(extent(incoming), extent(outgoing));

		// Down the left side from the top, then up the right side from the bottom, each ending on the center line
		const half = (kind: KeyframeSide, side: number) => {
			const width = extent(kind);
			const [start, end] = [y + side * height, y - side * height];
			if (kind === "Linear") return `L${x + side * width},${y}L${x},${end}`;
			if (kind === "Auto") return `A${width},${height} 0 0 0 ${x},${end}`;
			if (kind === "Bezier") return `L${x + side * width},${start}L${x + side * width * 0.3},${y}L${x + side * width},${end}L${x},${end}`;
			return `L${x + side * width},${start}L${x + side * width},${end}L${x},${end}`;
		};

		return `M${x},${y - height}${half(incoming, -1)}${half(outgoing, 1)}Z`;
	}

	// The kind of curve on each side of a keyframe, where the curve's ends take the kind on their other side
	function keyframeSides(curve: TimelineCurve, index: number): [KeyframeSide, KeyframeSide] {
		const keyframe = curve.keyframes[index];
		const kind = (interpolation: Interpolation): KeyframeSide => (interpolation !== "Bezier" ? interpolation : keyframe.handleMode === "Auto" ? "Auto" : "Bezier");

		const incoming = index > 0 ? kind(curve.keyframes[index - 1].interpolation) : undefined;
		const outgoing = index < curve.keyframes.length - 1 ? kind(keyframe.interpolation) : undefined;
		return [incoming || outgoing || kind(keyframe.interpolation), outgoing || incoming || kind(keyframe.interpolation)];
	}

	// A keyframe's handles that reach out from it, since one retracted into it has nothing to show or grab
	function handlesOf(keyframe: TimelineKeyframe): { side: HandleSide; position: number[]; selected: boolean }[] {
		const reaches = (handle: number[]) => handle[0] !== keyframe.time || handle[1] !== keyframe.value;

		const handles: { side: HandleSide; position: number[]; selected: boolean }[] = [];
		if (keyframe.leftHandle && reaches(keyframe.leftHandle)) handles.push({ side: "left", position: keyframe.leftHandle, selected: keyframe.leftHandleSelected });
		if (keyframe.rightHandle && reaches(keyframe.rightHandle)) handles.push({ side: "right", position: keyframe.rightHandle, selected: keyframe.rightHandleSelected });
		return handles;
	}

	// The point a distance from one point toward another (or the other point itself if nearer), where a handle's line meets its ring
	function pointToward(from: Point, toward: Point, distance: number): Point {
		const length = Math.hypot(toward.x - from.x, toward.y - from.y);
		if (length <= distance) return toward;
		return { x: from.x + ((toward.x - from.x) / length) * distance, y: from.y + ((toward.y - from.y) / length) * distance };
	}

	// Whether a keyframe's handles are shown fully and can be grabbed, as they are while it or one of them is selected
	function handlesActive(keyframe: TimelineKeyframe): boolean {
		return keyframe.selected || keyframe.leftHandleSelected || keyframe.rightHandleSelected;
	}

	function shapeOfKeyframe(keyframe: TimelineKeyframe): KeyframeShape {
		return { knot: [keyframe.time, keyframe.value], left: keyframe.leftHandle, right: keyframe.rightHandle };
	}

	// The side of a keyframe drawn in full where Ctrl can pull out a missing handle (retracted, or beside a linear segment) opposite the only one reaching out
	function pullableHandleSide(target: KeyframeTarget): HandleSide | undefined {
		const { curve, keyframe, keyframeIndex, row } = target;
		const [previous, next] = [curve.keyframes[keyframeIndex - 1], curve.keyframes[keyframeIndex + 1]];
		if (curve.locked || curve.kind === "Held" || showingRates || !(curveEditor || row?.expanded) || !previous || !next) return undefined;

		const reaches = (handle: number[] | undefined) => handle !== undefined && (handle[0] !== keyframe.time || handle[1] !== keyframe.value);
		if (reaches(keyframe.rightHandle) && !reaches(keyframe.leftHandle) && previous.interpolation !== "Hold") return "left";
		if (reaches(keyframe.leftHandle) && !reaches(keyframe.rightHandle) && keyframe.interpolation !== "Hold") return "right";
		return undefined;
	}

	// A round interval between the curve editor's value gridlines, about as large as the given one
	function niceStep(approximate: number): number {
		const magnitude = 10 ** Math.floor(Math.log10(Math.max(approximate, 1e-9)));
		const multiple = [1, 2, 5, 10].find((candidate) => candidate * magnitude >= approximate) || 10;
		return multiple * magnitude;
	}

	// A gridline's value, to as many decimal places as the step between gridlines needs
	function formatValue(value: number, step: number): string {
		const decimals = Math.max(Math.ceil(-Math.log10(step) - 1e-9), 0);
		return String(Number(value.toFixed(decimals)));
	}

	// A flag marking an end of the range, larger while hovered to show it can be dragged
	function rangeFlagPath(edge: "start" | "end"): string {
		const size = hover?.kind === "range" && hover.edge === edge ? 8 : 5;
		return edge === "start" ? `M${rangeStartX},0h${size}l${-size},${size}z` : `M${rangeEndX + 1},0h${-size}l${size},${size}z`;
	}

	function knobHalfWidth(label: string): number {
		return Math.max(9.5, label.length * 3.5 + 3);
	}

	// The playhead's knob, a tab wide enough for its frame or time which points down to the ruler
	function knobPath(label: string): string {
		const halfWidth = knobHalfWidth(label);
		return `M${-halfWidth},2a2,2 0 0 1 2,-2h${halfWidth * 2 - 4}a2,2 0 0 1 2,2v14l${-halfWidth},6l${-halfWidth},-6z`;
	}

	// ============
	// Interaction
	// ============

	function localPoint(e: MouseEvent): Point {
		const rect = tracksArea?.getBoundingClientRect();
		return { x: e.clientX - (rect?.left || 0), y: e.clientY - (rect?.top || 0) };
	}

	function snappedTime(frame: number): number {
		return (playback.snapping ? Math.round(frame) : frame) / frameRate;
	}

	function targetOf(element: Element | undefined): KeyframeTarget | undefined {
		const keyframeElement = element?.closest("[data-keyframe]");
		if (!(keyframeElement instanceof SVGElement)) return undefined;

		const curveIndex = Number(keyframeElement.dataset.curve);
		const keyframeIndex = Number(keyframeElement.dataset.keyframe);
		const rowIndex = keyframeElement.dataset.row;
		const curve = tracks.flatMap((track) => track.curves).find((curve) => curve.index === curveIndex);
		const keyframe = curve?.keyframes[keyframeIndex];
		if (!curve || !keyframe) return undefined;

		return { curve, keyframe, keyframeIndex, row: rowIndex === undefined ? undefined : rows[Number(rowIndex)] };
	}

	// The grip along the bottom of a collapsed row's tinted span, as its curve, its row, and the indices of the keyframes at its ends
	function stripOf(element: Element | undefined): { curve: TimelineCurve; row: RowGeometry | undefined; firstKeyframe: number; lastKeyframe: number } | undefined {
		const grip = element?.closest("[data-strip-first]");
		if (!(grip instanceof SVGElement)) return undefined;

		const curve = tracks.flatMap((track) => track.curves).find((curve) => curve.index === Number(grip.dataset.curve));
		if (!curve) return undefined;

		const rowIndex = grip.dataset.row;
		const row = rowIndex === undefined ? undefined : rows[Number(rowIndex)];
		return { curve, row, firstKeyframe: Number(grip.dataset.stripFirst), lastKeyframe: Number(grip.dataset.stripLast) };
	}

	// The keyframes under the pointer, topmost first, counting those a collapsed row draws as one only once
	function keyframesAt(e: MouseEvent): KeyframeTarget[] {
		const targets: KeyframeTarget[] = [];
		document.elementsFromPoint(e.clientX, e.clientY).forEach((element) => {
			if (element.closest("[data-handle]")) return;
			const target = targetOf(element);
			const counted = target && targets.some((existing) => coincidingKeyframes(existing).some(([curve, index]) => curve === target.curve.index && index === target.keyframeIndex));
			if (target && !counted) targets.push(target);
		});
		return targets;
	}

	// Of overlapping keyframes, the selected one is pressed (so clicks can cycle on from it), or else the topmost
	function pressedKeyframe(overlapping: KeyframeTarget[]): KeyframeTarget | undefined {
		return overlapping.find((target) => target.keyframe.selected) || overlapping[0];
	}

	// A keyframe by its curve's index and its own index along that curve
	function keyframeReference(curve: TimelineCurve, index: number): [number, number] {
		return [curve.index, index];
	}

	// Every keyframe at the same time as the target on the curves of its row, since a collapsed row shows coinciding keyframes as one
	function coincidingKeyframes(target: KeyframeTarget): [number, number][] {
		const curves = target.row && !target.row.expanded ? target.row.track.curves : [target.curve];
		return curves.flatMap((curve) => curve.keyframes.flatMap((keyframe, index) => (Math.abs(keyframe.time - target.keyframe.time) < 1e-6 ? [keyframeReference(curve, index)] : [])));
	}

	// Adds a keyframe (with those coinciding with it on a collapsed row) to the selection, or removes it if it's selected
	function toggleKeyframeSelection(target: KeyframeTarget) {
		const coinciding = coincidingKeyframes(target);
		const remaining = selectedKeyframes().filter(([curve, keyframe]) => !coinciding.some(([c, k]) => c === curve && k === keyframe));
		sendSelection(target.keyframe.selected ? remaining : [...remaining, ...coinciding], false, selectedHandles());
	}

	function selectedKeyframes(): [number, number][] {
		return tracks.flatMap((track) => track.curves.flatMap((curve) => curve.keyframes.flatMap((keyframe, index) => (keyframe.selected ? [keyframeReference(curve, index)] : []))));
	}

	function selectedHandles(): HandleReference[] {
		return tracks.flatMap((track) =>
			track.curves.flatMap((curve) =>
				curve.keyframes.flatMap((keyframe, index) => [
					...(keyframe.leftHandleSelected ? [[curve.index, index, "left"] satisfies HandleReference] : []),
					...(keyframe.rightHandleSelected ? [[curve.index, index, "right"] satisfies HandleReference] : []),
				]),
			),
		);
	}

	function sendSelection(keyframes: [number, number][], extend: boolean, handles: HandleReference[] = []) {
		editor.timelineSelectKeyframes(
			new Uint32Array(keyframes.map(([curve]) => curve)),
			new Uint32Array(keyframes.map(([_, keyframe]) => keyframe)),
			new Uint32Array(handles.map(([curve]) => curve)),
			new Uint32Array(handles.map(([_, keyframe]) => keyframe)),
			new Uint8Array(handles.map(([, , side]) => (side === "left" ? 1 : 0))),
			extend,
		);
	}

	function pointerDown(e: PointerEvent) {
		if (drag && e.pointerId !== dragPointerId) return;
		dragPointerId = e.pointerId;

		tracksArea?.focus();
		const point = localPoint(e);

		// Middle mouse button pans, or zooms with Ctrl
		if (e.button === 1 && (e.ctrlKey || e.metaKey)) {
			e.preventDefault();
			beginDrag({ kind: "zoom", start: point, last: point, startView: adjustedView, startValueView: adjustedValueView });
			return;
		}
		if (e.button === 1) {
			e.preventDefault();
			beginDrag({
				kind: "pan",
				start: point,
				startFrame: viewStartFrame,
				startScrollTop: scrollTop,
				startView: adjustedView,
				startValueView: adjustedValueView,
				startValueRange: curveEditorRange,
			});
			return;
		}

		// The right button opens the menu of the keyframes or segments, first selecting the keyframe, handle, or segment it presses unless that's already selected
		if (e.button === 2) {
			const element = e.target instanceof Element ? e.target : undefined;
			const handleElement = element?.closest("[data-handle]");
			const target = targetOf(element);
			// Opened once this press is done, since the menu closes upon presses outside it, which would include this one
			const openMenu = (kind: "keyframe" | "segment") => setTimeout(() => openContextMenu(point, kind), 0);

			const segments = handleElement || target || point.y < RULER_HEIGHT ? [] : segmentsAt(point);
			if (segments.length > 0) {
				const ends = segments.flatMap(({ curve, keyframeIndex }) => [keyframeReference(curve, keyframeIndex), keyframeReference(curve, keyframeIndex + 1)]);
				if (!segments.every(({ curve, keyframeIndex }) => segmentSelected(curve, keyframeIndex))) sendSelection(ends, false);
				openMenu("segment");
				return;
			}

			if (handleElement instanceof SVGElement && target) {
				const side: HandleSide = handleElement.dataset.handle === "left" ? "left" : "right";
				const isSelected = side === "left" ? target.keyframe.leftHandleSelected : target.keyframe.rightHandleSelected;
				if (!isSelected) sendSelection([], false, [[target.curve.index, target.keyframeIndex, side]]);
			} else if (target && !target.curve.locked && !target.keyframe.selected) {
				sendSelection(coincidingKeyframes(target), false);
			}

			if (target || selectedKeyframes().length > 0 || selectedHandles().length > 0) openMenu("keyframe");
			return;
		}
		if (e.button !== 0) return;

		// The ruler moves an end of the range pressed beside it (unless the knob covers it), and otherwise the playhead
		if (point.y < RULER_HEIGHT) {
			const edge = onPlayheadKnob(e) ? undefined : rangeEdgeAt(point.x);
			if (edge) {
				// The view stops fitting itself to the range while it's being dragged, which would move the frames under the pointer
				beginDrag({ kind: "range", edge, startTime: edge === "start" ? playback.startTime : playback.endTime, startView: adjustedView });
				setView(pixelsPerFrame, viewStartFrame);
				return;
			}

			// Playback holds still while the playhead is dragged, carrying on from where it's released
			editor.timelineHoldPlayback();
			beginDrag({ kind: "scrub", startTime: playback.time, startView: adjustedView, pointerX: point.x, allowOutsideRange: pressAllowsOutsideRange(e, point.x) });
			scrubTo(point.x);
			return;
		}

		// A handle, by its dot or else its line (except where that runs along the curve, which molds there instead), which is selected and then dragged
		const handleElement = e.target instanceof Element ? e.target.closest("[data-handle]") : undefined;
		const onHandleLine = handleElement instanceof SVGElement && handleElement.dataset.handleLine !== undefined;
		if (handleElement instanceof SVGElement && !(onHandleLine && segmentAt(point))) {
			const target = targetOf(handleElement);
			if (target) {
				const side: HandleSide = handleElement.dataset.handle === "left" ? "left" : "right";
				const reference: HandleReference = [target.curve.index, target.keyframeIndex, side];
				const isSelected = side === "left" ? target.keyframe.leftHandleSelected : target.keyframe.rightHandleSelected;

				// Shift adds the handle to the selection (or removes it with a click rather than a drag), as Ctrl is kept for locking its angle while it's dragged
				const selectionBefore = { keyframes: selectedKeyframes(), handles: selectedHandles() };
				if (!isSelected) sendSelection(e.shiftKey ? selectedKeyframes() : [], false, e.shiftKey ? [...selectedHandles(), reference] : [reference]);

				// The handle keeps its distance from the pointer, which may be pressing anywhere along its line
				const mapping = curveMapping(target.curve);
				const shape = shapeOfKeyframe(target.keyframe);
				const handle = shape[side];
				const offset = handle ? { x: mapping.ax * handle[0] + mapping.bx - point.x, y: mapping.ay * handle[1] + mapping.by - point.y } : { x: 0, y: 0 };

				beginDrag({
					kind: "handle",
					curve: target.curve,
					keyframeIndex: target.keyframeIndex,
					side,
					mapping,
					start: point,
					pointer: point,
					offset,
					started: false,
					clickSelection: !isSelected ? undefined : e.shiftKey ? "deselect" : "only",
					selectionBefore,
					base: shape,
					shape,
					// Alt as the drag begins breaks a smooth pair apart, while pressed later it makes them symmetric
					smooth: !e.altKey && target.keyframe.handleMode !== "Sharp",
					lockedAngle: undefined,
					anchorGrab: undefined,
				});
				return;
			}
		}

		// A keyframe, which is selected and then dragged
		const overlapping = onHandleLine ? [] : keyframesAt(e);
		const toggle = e.shiftKey || e.ctrlKey || e.metaKey;
		const target = toggle ? overlapping[0] : pressedKeyframe(overlapping);
		if (target) {
			// Ctrl drags its missing handle out of a keyframe with only one, as in the Path tool, in line opposite that one while Ctrl stays held
			const pullSide = e.ctrlKey || e.metaKey ? pullableHandleSide(target) : undefined;
			const lone = pullSide && shapeOfKeyframe(target.keyframe)[pullSide === "left" ? "right" : "left"];
			if (pullSide && lone) {
				const mapping = curveMapping(target.curve);
				const shape = shapeOfKeyframe(target.keyframe);
				const toScreen = (position: number[]): Point => ({ x: mapping.ax * position[0] + mapping.bx, y: mapping.ay * position[1] + mapping.by });
				const [anchor, loneScreen] = [toScreen(shape.knot), toScreen(lone)];

				beginDrag({
					kind: "handle",
					curve: target.curve,
					keyframeIndex: target.keyframeIndex,
					side: pullSide,
					mapping,
					start: point,
					pointer: point,
					offset: { x: anchor.x - point.x, y: anchor.y - point.y },
					started: false,
					clickSelection: "toggleKeyframe",
					selectionBefore: { keyframes: selectedKeyframes(), handles: selectedHandles() },
					base: shape,
					shape,
					smooth: true,
					lockedAngle: Math.atan2(anchor.y - loneScreen.y, anchor.x - loneScreen.x),
					anchorGrab: undefined,
				});
				return;
			}

			// Shift or Ctrl adds the keyframe to the selection as it's pressed, but removes a selected one only upon a click, so dragging it moves it with the rest
			const selectionBefore = { keyframes: selectedKeyframes(), handles: selectedHandles() };
			const clickToggles = toggle && target.keyframe.selected;
			if (toggle && !clickToggles) toggleKeyframeSelection(target);
			else if (!toggle && !target.keyframe.selected) sendSelection(coincidingKeyframes(target), false);

			// Clicking an already selected keyframe selects just it, or if it was selected alone, the next of those overlapping it (unless finishing a double click)
			const repeatsClick = e.timeStamp - lastKeyframePressTime < DOUBLE_CLICK_MILLISECONDS;
			lastKeyframePressTime = e.timeStamp;
			const group = coincidingKeyframes(target);
			const selected = selectedKeyframes();
			const selectedAlone = selected.length === group.length && group.every(([curve, index]) => selected.some(([c, i]) => c === curve && i === index));
			let clickSelects = !toggle && target.keyframe.selected ? target : undefined;
			if (clickSelects && selectedAlone && !repeatsClick && overlapping.length > 1) {
				const order = [...overlapping].sort((a, b) => a.keyframe.time - b.keyframe.time || a.curve.index - b.curve.index);
				clickSelects = order[(order.indexOf(target) + 1) % order.length];
			}

			// Alt drags copies of the selected keyframes, leaving the originals in place
			beginDrag({
				kind: "keyframes",
				start: point,
				target,
				started: false,
				duplicate: e.altKey,
				clickSelects,
				clickToggles,
				selectionBefore,
				valueScales: [],
				strip: false,
			});
			return;
		}

		// The grip along the bottom of a collapsed row's tinted span selects its keyframes (with those coinciding on the row's other curves), or adds them with Shift, and drags them
		const strip = stripOf(e.target instanceof Element ? e.target : undefined);
		if (strip) {
			const { curve, row, firstKeyframe, lastKeyframe } = strip;
			const keyframes = curve.keyframes
				.slice(firstKeyframe, lastKeyframe + 1)
				.flatMap((keyframe, offset) => coincidingKeyframes({ curve, keyframe, keyframeIndex: firstKeyframe + offset, row }));
			const selectionBefore = { keyframes: selectedKeyframes(), handles: selectedHandles() };
			sendSelection(e.shiftKey ? [...selectedKeyframes(), ...keyframes] : keyframes, false, e.shiftKey ? selectedHandles() : []);

			const stripTarget = { curve, keyframe: curve.keyframes[firstKeyframe], keyframeIndex: firstKeyframe, row };
			beginDrag({
				kind: "keyframes",
				start: point,
				target: stripTarget,
				started: false,
				duplicate: e.altKey,
				clickSelects: undefined,
				clickToggles: false,
				selectionBefore,
				valueScales: [],
				strip: true,
			});
			return;
		}

		// A curve shown in full molds where it's dragged, as the Path tool molds segments, unless Ctrl begins a lasso there
		const segment = e.ctrlKey || e.metaKey || showingRates ? undefined : segmentAt(point);
		if (segment) {
			const valueScale = curveEditor ? displayScale(segment.curve) : 1;
			const { curve, keyframeIndex, row } = segment;
			beginDrag({ kind: "mold", curve, keyframeIndex, start: point, started: false, extend: e.shiftKey, valuePerPixel: valuePerPixel(row) * valueScale });
			return;
		}

		// Empty space begins a box selection, or a lasso with Ctrl
		const lasso = e.ctrlKey || e.metaKey ? [point] : undefined;
		beginDrag({ kind: "box", start: point, current: point, extend: e.shiftKey, lasso });
	}

	// Finds what a press at the pointer would act on, for highlighting it
	function updateHover(e: PointerEvent) {
		const point = localPoint(e);
		hoverPoint = point;
		if (drag) {
			hover = undefined;
			return;
		}

		const element = e.target instanceof Element ? e.target : undefined;
		const handleElement = element?.closest("[data-handle]");
		const onHandleLine = handleElement instanceof SVGElement && handleElement.dataset.handleLine !== undefined;
		const target = targetOf(element);
		const edge = point.y < RULER_HEIGHT && !onPlayheadKnob(e) ? rangeEdgeAt(point.x) : undefined;
		const segment = (!target || onHandleLine) && !edge && !showingRates ? segmentAt(point) : undefined;
		const strip = stripOf(element);

		if (handleElement instanceof SVGElement && target && !(onHandleLine && segment))
			hover = { kind: "handle", curve: target.curve.index, keyframe: target.keyframeIndex, side: handleElement.dataset.handle === "left" ? "left" : "right" };
		else if (target && !onHandleLine && !target.curve.locked) hover = { kind: "keyframe", curve: target.curve.index, keyframe: target.keyframeIndex };
		else if (edge) hover = { kind: "range", edge };
		else if (point.y < RULER_HEIGHT) hover = { kind: "ruler", time: playheadTimeAt(point.x, true, pressAllowsOutsideRange(e, point.x)) };
		else if (strip) hover = { kind: "strip", curve: strip.curve.index, keyframe: strip.firstKeyframe };
		else if (segment) hover = { kind: "segment", curve: segment.curve.index, keyframe: segment.keyframeIndex };
		else hover = undefined;
	}

	function onPlayheadKnob(e: PointerEvent): boolean {
		return e.target instanceof Element && Boolean(e.target.closest("[data-playhead-knob]"));
	}

	// A keyframe's handles show while it or one is selected, and faintly while it, a handle, or a segment beside it is hovered (or that segment molded)
	function handlesShown(curve: TimelineCurve, keyframeIndex: number): boolean {
		if (showingRates) return false;

		const keyframe = curve.keyframes[keyframeIndex];
		if (keyframe && handlesActive(keyframe)) return true;

		const besideSegment = (segmentCurve: number, segmentStart: number) => segmentCurve === curve.index && (keyframeIndex === segmentStart || keyframeIndex === segmentStart + 1);
		if (drag?.kind === "mold" && besideSegment(drag.curve.index, drag.keyframeIndex)) return true;
		if (hover?.kind === "segment" && besideSegment(hover.curve, hover.keyframe)) return true;

		return (hover?.kind === "keyframe" || hover?.kind === "handle") && hover.curve === curve.index && hover.keyframe === keyframeIndex;
	}

	function isHovered(kind: "keyframe" | "segment" | "strip", curve: TimelineCurve, keyframeIndex: number): boolean {
		return hover?.kind === kind && hover.curve === curve.index && hover.keyframe === keyframeIndex;
	}

	function isHandleHovered(curve: TimelineCurve, keyframeIndex: number, side: "left" | "right"): boolean {
		return hover?.kind === "handle" && hover.curve === curve.index && hover.keyframe === keyframeIndex && hover.side === side;
	}

	// The segment of an unlocked curve drawn in full that passes within reach of a point, as its curve and the keyframe it begins at
	// A held curve's segments, which can't be molded, are only included if asked for
	function segmentAt(point: Point, includeHeld = false): { curve: TimelineCurve; keyframeIndex: number; row: RowGeometry | undefined } | undefined {
		const included = (curve: TimelineCurve) => includeHeld || curve.kind !== "Held";
		const candidates: { curve: TimelineCurve; row: RowGeometry | undefined; top: number }[] = curveEditor
			? curveEditorCurves.filter(included).map((curve) => ({ curve, row: undefined, top: 0 }))
			: rows
					.filter((row) => row.expanded && point.y >= row.top - scrollTop && point.y < row.top - scrollTop + row.height)
					.flatMap((row) => row.track.curves.filter(included).map((curve) => ({ curve, row, top: row.top - scrollTop })));

		// Topmost first, so of coinciding curves, the one drawn over the others is pressed
		let nearest: { curve: TimelineCurve; keyframeIndex: number; row: RowGeometry | undefined; distance: number } | undefined;
		candidates.reverse().forEach(({ curve, row, top }) => {
			if (curve.locked) return;
			curve.keyframes.slice(0, -1).forEach((start, keyframeIndex) => {
				const end = curve.keyframes[keyframeIndex + 1];
				if (point.x < timeToX(start.time) - LINE_REACH || point.x > timeToX(end.time) + LINE_REACH) return;

				// The distance to the segment is found along the lines between the corners of its shape as drawn
				const corners = segmentCorners(curve, keyframeIndex, row).map((corner) => ({ x: corner.x, y: top + corner.y }));
				corners.slice(1).forEach((to, corner) => {
					const distance = distanceToLine(point, corners[corner], to);
					if (distance <= LINE_REACH && (!nearest || distance < nearest.distance)) nearest = { curve, keyframeIndex, row, distance };
				});
			});
		});
		return nearest;
	}

	// The times and values along a segment as drawn, through its steps on an integer curve and its jump at the end of a held value
	function segmentOutline(curve: TimelineCurve, start: TimelineKeyframe, end: TimelineKeyframe): number[][] {
		const corners: number[][] = [];
		if (curve.kind === "Integer") {
			integerSteps(start, end).forEach(([time, value]) => {
				if (corners.length > 0) corners.push([time, corners[corners.length - 1][1]]);
				corners.push([time, value]);
			});
			corners.push([end.time, corners[corners.length - 1][1]], [end.time, roundInteger(end.value)]);
			return corners;
		}

		const SAMPLES = 32;
		for (let sample = 0; sample <= SAMPLES; sample++) corners.push(segmentPoint(start, end, sample / SAMPLES));
		corners.push([end.time, end.value]);
		return corners;
	}

	// The corners of a segment's shape as drawn, relative to its row's top, along its rate of change while the curve editor shows rates
	function segmentCorners(curve: TimelineCurve, keyframeIndex: number, row: RowGeometry | undefined): Point[] {
		const [start, end] = [curve.keyframes[keyframeIndex], curve.keyframes[keyframeIndex + 1]];
		if (!row && showingRates) return rateSamples(start, end).map(([time, rate]) => ({ x: timeToX(time), y: rateToY(curve, rate) }));
		return segmentOutline(curve, start, end).map(([time, value]) => ({ x: timeToX(time), y: curveValueToY(curve, value, row) }));
	}

	function distanceToLine(point: Point, from: Point, to: Point): number {
		const [dx, dy] = [to.x - from.x, to.y - from.y];
		const lengthSquared = dx * dx + dy * dy;
		const t = lengthSquared > 0 ? Math.min(Math.max(((point.x - from.x) * dx + (point.y - from.y) * dy) / lengthSquared, 0), 1) : 0;
		return Math.hypot(from.x + t * dx - point.x, from.y + t * dy - point.y);
	}

	// ===========
	// Transforms
	// ===========

	// Begins following the pointer as the Path tool's G, R, and S keys do, by grabbing the selected keyframes and handles, or by rotating or scaling the handles around their keyframes
	function beginTransform(operation: TransformOperation) {
		const selected = selectedKeyframes();
		const handles = selectedHandles();
		if ((selected.length === 0 && handles.length === 0) || !hoverPoint) return;

		const curves = tracks.flatMap((track) => track.curves);
		const mappings = [...new Set([...selected, ...handles].map(([curve]) => curve))].flatMap((index) => {
			const curve = curves.find((curve) => curve.index === index);
			return curve ? [curveMapping(curve)] : [];
		});

		// The pivot is the middle of the selected keyframes and those of the selected handles, which turn and resize around them
		const points = [...selected, ...handles].flatMap(([curveIndex, keyframeIndex]) => {
			const mapping = mappings.find((mapping) => mapping.index === curveIndex);
			const keyframe = curves.find((curve) => curve.index === curveIndex)?.keyframes[keyframeIndex];
			return mapping && keyframe ? [{ x: mapping.ax * keyframe.time + mapping.bx, y: mapping.ay * keyframe.value + mapping.by }] : [];
		});
		const [xs, ys] = [extentOf(points.map((point) => point.x)), extentOf(points.map((point) => point.y))];
		const pivot = { x: (xs[0] + xs[1]) / 2, y: (ys[0] + ys[1]) / 2 };

		editor.timelineStartKeyframeDrag(false);
		const start = hoverPoint;
		dragPointerId = undefined;
		beginDrag({ kind: "transform", operation, start, last: start, pointer: start, pivot, constraint: undefined, typed: "", increments: false, mappings });
		holdViews();
		window.addEventListener("pointerdown", transformPointerDown, true);
	}

	// Where a curve's keyframes are drawn: in the curve editor, in its expanded row, or along the middle of its collapsed row
	// A held curve's are only placed in time, since its values can't be dragged
	function curveMapping(curve: TimelineCurve): CurveMapping {
		const [ax, bx] = [frameRate * pixelsPerFrame, timeToX(0)];
		if (curveEditor && curve.kind !== "Held" && !showingRates) {
			const by = curveValueToY(curve, 0, undefined);
			return { index: curve.index, ax, bx, ay: curveValueToY(curve, 1, undefined) - by, by };
		}

		const row = rows.find((row) => row.track.curves.some((rowCurve) => rowCurve.index === curve.index));
		const top = row ? row.top - scrollTop : 0;
		if (!row?.expanded || curve.kind === "Held") return { index: curve.index, ax, bx, ay: 0, by: top + (row ? collapsedMiddle(row.height) : 0) };

		const by = top + curveValueToY(curve, 0, row);
		return { index: curve.index, ax, bx, ay: top + curveValueToY(curve, 1, row) - by, by };
	}

	// The transform of the tracks that the pointer, keys, and typed amount ask for, as [a, b, c, d, e, f] in `x' = a x + c y + e` and `y' = b x + d y + f`
	function screenTransform(transform: Transform): number[] {
		const { operation, start, pointer, pivot, constraint, increments } = transform;

		if (operation === "grab") {
			let [dx, dy] = [pointer.x - start.x, pointer.y - start.y];
			if (increments) dx = Math.round(dx / pixelsPerFrame) * pixelsPerFrame;
			if (constraint === "x") dy = 0;
			if (constraint === "y") dx = 0;
			return [1, 0, 0, 1, dx, dy];
		}

		if (operation === "rotate") {
			const angle = transformAngle(transform);
			const [cos, sin] = [Math.cos(angle), Math.sin(angle)];
			return [cos, sin, -sin, cos, pivot.x - cos * pivot.x + sin * pivot.y, pivot.y - sin * pivot.x - cos * pivot.y];
		}

		const factor = transformFactor(transform);
		const [sx, sy] = [constraint === "y" ? 1 : factor, constraint === "x" ? 1 : factor];
		return [sx, 0, 0, sy, pivot.x * (1 - sx), pivot.y * (1 - sy)];
	}

	function typedAmount(transform: Transform): number | undefined {
		const typed = Number.parseFloat(transform.typed);
		return Number.isFinite(typed) ? typed : undefined;
	}

	// How far a rotation turns, in radians clockwise: as the pointer has turned around the pivot (in 15° steps with Ctrl), or as typed in degrees
	function transformAngle(transform: Transform): number {
		const { start, pointer, pivot, increments } = transform;
		const typed = typedAmount(transform);
		if (typed !== undefined) return (typed * Math.PI) / 180;

		const pointerAngle = Math.atan2(pointer.y - pivot.y, pointer.x - pivot.x) - Math.atan2(start.y - pivot.y, start.x - pivot.x);
		return increments ? Math.round(pointerAngle / ANGLE_STEP) * ANGLE_STEP : pointerAngle;
	}

	// How much a scale resizes: by the pointer's distance from the pivot relative to where it began (in tenths with Ctrl), or as typed
	function transformFactor(transform: Transform): number {
		const { start, pointer, pivot, increments } = transform;
		const typed = typedAmount(transform);
		if (typed !== undefined) return typed;

		const pointerFactor = Math.hypot(pointer.x - pivot.x, pointer.y - pivot.y) / Math.max(Math.hypot(start.x - pivot.x, start.y - pivot.y), 1);
		return increments ? Math.round(pointerFactor * 10) / 10 : pointerFactor;
	}

	// A measurement rounded to some decimal places, dropping trailing zeros only where that's exact, as the viewport's measurements are
	function formatRounded(value: number, precision: number): string {
		const formatted = (Math.abs(value) < 0.5 * 10 ** -precision ? 0 : value).toFixed(precision);
		if (Number(formatted) !== value || !formatted.includes(".")) return formatted;
		return formatted.replace(/0+$/, "").replace(/\.$/, "");
	}

	// A rotation measured as the viewport measures one: dashed toward where the pointer began around the pivot, solid toward where it's turned, and an arc between them labeled with the angle
	function rotationOverlay(transform: Transform): { dashedEnd: Point; solidEnd: Point; arc: string; label: string; labelPosition: Point } {
		const { pivot, start } = transform;
		const angle = transformAngle(transform);
		const size = Math.max(tracksWidth, viewportHeight);
		const startAngle = Math.atan2(start.y - pivot.y, start.x - pivot.x);
		const radius = Math.min(Math.max(Math.hypot(start.x - pivot.x, start.y - pivot.y), size * 0.05), size * 0.15);
		const arcRadius = size * 0.04;
		const at = (distance: number, direction: number): Point => ({ x: pivot.x + distance * Math.cos(direction), y: pivot.y + distance * Math.sin(direction) });

		const sweep = angle % (2 * Math.PI);
		const [arcStart, arcEnd] = [at(arcRadius, startAngle), at(arcRadius, startAngle + sweep)];
		const arc = sweep === 0 ? "" : `M${arcStart.x},${arcStart.y}A${arcRadius},${arcRadius} 0 ${Math.abs(sweep) > Math.PI ? 1 : 0} ${sweep > 0 ? 1 : 0} ${arcEnd.x},${arcEnd.y}`;

		// The angle shown wraps within one turn, keeping its sign, and its label sits beyond the middle of the arc
		const degrees = (angle * 180) / Math.PI;
		const wrapped = degrees >= 0 ? degrees - Math.floor(degrees / 360) * 360 : degrees - (Math.floor(degrees / 360) + 1) * 360;
		const label = `${transform.typed || formatRounded(wrapped, 2)}°`;
		const labelAngle = sweep / 2 + startAngle;
		const labelPosition = { x: pivot.x + (arcRadius + 4 + label.length * 3) * Math.cos(labelAngle), y: pivot.y + (arcRadius + 12) * Math.sin(labelAngle) };

		return { dashedEnd: at(radius, startAngle), solidEnd: at(radius, startAngle + angle), arc, label, labelPosition };
	}

	// A scale measured as the viewport measures one: dashed from the pivot to as far as the pointer began, then solid out to the scaled distance, labeled with the factor
	function scaleOverlay(transform: Transform): { boundary: Point; end: Point; dashed: boolean; label: string; labelPosition: Point } {
		const { pivot, start, constraint } = transform;
		const factor = transformFactor(transform);
		const edge = { x: constraint === "y" ? 0 : start.x - pivot.x, y: constraint === "x" ? 0 : start.y - pivot.y };
		const along = (amount: number): Point => ({ x: pivot.x + edge.x * amount, y: pivot.y + edge.y * amount });
		const [boundary, end] = [along(Math.min(factor, 1)), along(Math.max(factor, 1))];

		const length = Math.hypot(edge.x, edge.y);
		const normal = length > 0 ? { x: -edge.y / length, y: edge.x / length } : { x: 1, y: 0 };
		const offset = edge.x * edge.y >= 0 ? 24 : -24;
		const labelPosition = { x: (boundary.x + pivot.x) / 2 + normal.x * offset, y: (boundary.y + pivot.y) / 2 + normal.y * offset };

		return { boundary, end, dashed: factor > 0, label: `${transform.typed || formatRounded(factor, 3)}x`, labelPosition };
	}

	// A curve's own transform of time and value that moves its keyframes and handles in the tracks as the given transform of the tracks does
	// Rotating and scaling only turn and resize handles around their keyframes, which stay put, so those transforms have no translation
	function curveTransform(mapping: CurveMapping, screen: number[], operation: TransformOperation): number[] {
		const { ax, bx, ay, by } = mapping;
		const [a, b, c, d, e, f] = screen;

		// Without a value axis, a curve's handles aren't shown, so it only moves in time
		if (ay === 0) return operation === "grab" ? [1, 0, 0, 1, (a * bx + c * by + e - bx) / ax, 0] : [1, 0, 0, 1, 0, 0];

		const linear = [a, (b * ax) / ay, (c * ay) / ax, d];
		if (operation !== "grab") return [...linear, 0, 0];
		return [...linear, (a * bx + c * by + e - bx) / ax, (b * bx + d * by + f - by) / ay];
	}

	function sendTransform(transform: Transform) {
		const typed = Number.parseFloat(transform.typed);

		// A typed grab moves by frames, or by values with Y, in each curve's own units
		const matrices =
			transform.operation === "grab" && Number.isFinite(typed)
				? transform.mappings.flatMap((mapping) => (transform.constraint === "y" ? [1, 0, 0, 1, 0, mapping.ay === 0 ? 0 : typed] : [1, 0, 0, 1, typed / frameRate, 0]))
				: transform.mappings.flatMap((mapping) => curveTransform(mapping, screenTransform(transform), transform.operation));

		// A grab limited to values leaves times as they are, rather than snapping them
		const snap = transform.operation === "grab" && transform.constraint !== "y" && (playback.snapping || transform.increments);
		editor.timelineTransformKeyframes(new Uint32Array(transform.mappings.map((mapping) => mapping.index)), new Float64Array(matrices), snap);
	}

	// Pressing a mouse button finishes the transform, or cancels it for the right button
	function transformPointerDown(e: PointerEvent) {
		if (drag?.kind !== "transform") return;
		e.preventDefault();
		e.stopPropagation();

		if (e.button === 2) {
			suppressContextMenu = true;
			abortDrag();
		} else if (e.button === 0) {
			finishTransform();
		}
	}

	function finishTransform() {
		if (drag?.kind !== "transform") return;
		editor.timelineEndKeyframeDrag();
		endDrag();
	}

	// The keys a transform takes while it follows the pointer: G, R, and S to change what it does, X and Y to limit it to time or value, and typing an exact amount
	function transformKey(e: KeyboardEvent): boolean {
		if (drag?.kind !== "transform") return false;
		const key = e.key.toLowerCase();
		const operations: Record<string, TransformOperation> = { g: "grab", r: "rotate", s: "scale" };

		let next: Transform = drag;
		if (key in operations) next = { ...drag, operation: operations[key], typed: "", constraint: undefined };
		else if (key === "x" || key === "y") next = { ...drag, constraint: drag.constraint === key ? undefined : key };
		else if (/^[0-9]$/.test(key)) next = { ...drag, typed: drag.typed + key };
		else if ((key === "." || key === ",") && !drag.typed.includes(".")) next = { ...drag, typed: drag.typed + "." };
		else if (key === "-") next = { ...drag, typed: drag.typed.startsWith("-") ? drag.typed.slice(1) : `-${drag.typed}` };
		else if (key === "backspace") next = { ...drag, typed: drag.typed.slice(0, -1) };
		else if (key === "enter") finishTransform();
		else return key !== "escape";

		if (drag?.kind === "transform") {
			drag = { ...drag, ...next };
			sendTransform(drag);
		}
		return true;
	}

	// Which end of the animation's range, if either, is within reach of a press in the ruler
	function rangeEdgeAt(x: number): "start" | "end" | undefined {
		const startDistance = Math.abs(x - rangeStartX);
		const endDistance = Math.abs(x - rangeEndX);
		if (Math.min(startDistance, endDistance) > RANGE_GRIP_REACH) return undefined;
		return startDistance < endDistance ? "start" : "end";
	}

	// Autopanning holds the playhead exactly at the edge, between frames, until it's snapped once released
	function scrubTo(x: number, snap = true) {
		if (drag?.kind !== "scrub") return;

		scrubTime = playheadTimeAt(x, snap, drag.allowOutsideRange);
		editor.timelineSetPlayheadTime(scrubTime, drag.allowOutsideRange);
	}

	// The time the playhead lands at from a point along the tracks, kept within the range unless it's allowed outside, where it's free to go anywhere (even before 0)
	function playheadTimeAt(x: number, snap: boolean, allowOutsideRange: boolean): number {
		const time = snap ? snappedTime(xToFrame(x)) : xToFrame(x) / frameRate;
		return allowOutsideRange ? time : Math.min(Math.max(time, playback.startTime), finalTime);
	}

	// A playhead drag pressed outside the range (or on the knob of a playhead out there) may go anywhere, rather than staying within it
	function pressAllowsOutsideRange(e: PointerEvent, x: number): boolean {
		const time = onPlayheadKnob(e) ? playback.time : playheadTimeAt(x, true, true);
		return time < playback.startTime - 1e-9 || time > finalTime + 1e-9;
	}

	// How far the pointer is past the left (negative) or right (positive) end of the tracks, as far as it counts toward autopanning
	// Measured from where the playhead's knob meets an end of the tracks, and only while there's time to reveal that the playhead can reach
	function autopanOverextension(x: number): number {
		const allowOutsideRange = drag?.kind === "scrub" && drag.allowOutsideRange;
		const [left, right] = autopanBounds();
		if (x < left && (allowOutsideRange || xToFrame(left) > startFrame)) return Math.max(x - left, -AUTOPAN_MAX_OVEREXTENSION);
		if (x > right && (allowOutsideRange || xToFrame(right) < finalTime * frameRate)) return Math.min(x - right, AUTOPAN_MAX_OVEREXTENSION);
		return 0;
	}

	// Where the playhead holds while autopanning, with a side of its knob against an end of the tracks
	function autopanBounds(): [number, number] {
		const halfWidth = knobHalfWidth(playheadLabel);
		return [Math.ceil(halfWidth - 0.5), Math.floor(tracksWidth - 0.5 - halfWidth)];
	}

	function startAutopan() {
		if (autopanFrame !== undefined) return;
		autopanTimestamp = undefined;
		autopanRemainder = 0;
		autopanFrame = requestAnimationFrame(autopanStep);
	}

	function stopAutopan() {
		if (autopanFrame !== undefined) cancelAnimationFrame(autopanFrame);
		autopanFrame = undefined;
		autopanTimestamp = undefined;
	}

	// Each frame the playhead is dragged past an end of the tracks, the view pans faster the farther past it is, carrying the playhead along at that end
	function autopanStep(timestamp: number) {
		autopanFrame = undefined;
		if (drag?.kind !== "scrub") return;

		const overextension = autopanOverextension(drag.pointerX);
		if (overextension === 0) return;

		const elapsedSeconds = autopanTimestamp === undefined ? 0 : (timestamp - autopanTimestamp) / 1000;
		autopanTimestamp = timestamp;

		// Panning left stops once time 0 reaches where the playhead holds, unless the playhead is free to go before it
		const [left, right] = autopanBounds();
		const exactPixels = overextension * AUTOPAN_SPEED_FACTOR * elapsedSeconds + autopanRemainder;
		const pixels = Math.round(exactPixels);
		autopanRemainder = exactPixels - pixels;
		let startFrame = viewStartFrame + pixels / pixelsPerFrame;
		if (pixels < 0 && !drag.allowOutsideRange) startFrame = Math.max(startFrame, Math.min(viewStartFrame, -left / pixelsPerFrame));
		setView(pixelsPerFrame, startFrame);
		scrubTo(overextension < 0 ? left : right, false);

		autopanFrame = requestAnimationFrame(autopanStep);
	}

	function beginDrag(state: DragState) {
		drag = state;
		if (["keyframes", "handle", "transform", "mold"].includes(state.kind)) {
			heldRowRanges = Object.fromEntries(rows.map((row) => [row.track.key, [row.valueMin, row.valueMax]]));
			heldNormalizedRanges = new Map(tracks.flatMap((track) => track.curves).map((curve) => [curve.index, normalizedRange(curve)]));
		}

		window.addEventListener("pointermove", pointerMove);
		window.addEventListener("pointerup", pointerUp);
		window.addEventListener("pointercancel", pointerCancel);
	}

	function endDrag() {
		drag = undefined;
		heldRowRanges = undefined;
		heldNormalizedRanges = undefined;
		heldView = undefined;
		heldValueRange = undefined;
		scrubTime = undefined;
		stopAutopan();
		window.removeEventListener("pointermove", pointerMove);
		window.removeEventListener("pointerup", pointerUp);
		window.removeEventListener("pointercancel", pointerCancel);
		window.removeEventListener("pointerdown", transformPointerDown, true);
	}

	// Whether an event comes from the pointer that began the ongoing drag, or any pointer if a key began it
	function fromDragPointer(e: PointerEvent): boolean {
		return dragPointerId === undefined || e.pointerId === dragPointerId;
	}

	function pointerCancel(e: PointerEvent) {
		if (fromDragPointer(e)) abortDrag();
	}

	// Puts back whatever the ongoing drag has changed so far
	function abortDrag() {
		if (!drag) return;

		const started = (drag.kind === "keyframes" || drag.kind === "mold" || drag.kind === "handle") && drag.started;
		if (started || drag.kind === "transform") editor.timelineAbortKeyframeDrag();
		if (drag.kind === "handle" || drag.kind === "keyframes") sendSelection(drag.selectionBefore.keyframes, false, drag.selectionBefore.handles);
		else if (drag.kind === "scrub") {
			editor.timelineSetPlayheadTime(drag.startTime, true);
			editor.timelineReleasePlayback();
		} else if (drag.kind === "range" && drag.edge === "start") editor.timelineSetRangeStart(drag.startTime);
		else if (drag.kind === "range") editor.timelineSetRangeEnd(drag.startTime);
		if (drag.kind === "range" || drag.kind === "pan" || drag.kind === "zoom" || drag.kind === "scrub") adjustedView = drag.startView;
		else if (drag.kind === "resize") rowHeights = { ...rowHeights, [drag.key]: drag.startHeight };
		if (drag.kind === "pan" || drag.kind === "zoom") adjustedValueView = drag.startValueView;
		if (drag.kind === "pan") scrollTop = drag.startScrollTop;

		endDrag();
	}

	function pointerMove(e: PointerEvent) {
		if (!drag || !fromDragPointer(e)) return;
		const point = localPoint(e);

		// A right click during a drag, which arrives as a move since another button is already down, cancels it
		if (e.button === 2) {
			suppressContextMenu = true;
			abortDrag();
			return;
		}

		if (drag.kind === "scrub") {
			// Past either end of the tracks, the view autopans and moves the playhead along at that end
			drag = { ...drag, pointerX: point.x };
			if (autopanOverextension(point.x) !== 0) startAutopan();
			else scrubTo(point.x);
		} else if (drag.kind === "range") {
			// The range's ends always land on whole frames
			const time = Math.max(Math.round(xToFrame(point.x) + cellEdgeOffset), 0) / frameRate;
			if (drag.edge === "start") editor.timelineSetRangeStart(time);
			else editor.timelineSetRangeEnd(time);
		} else if (drag.kind === "pan") {
			setView(pixelsPerFrame, drag.startFrame - (point.x - drag.start.x) / pixelsPerFrame);

			// Values follow the pointer in the curve editor, and elsewhere the rows do
			if (curveEditor) {
				const offset = (point.y - drag.start.y) * valuePerPixel(undefined);
				setValueView([drag.startValueRange[0] + offset, drag.startValueRange[1] + offset]);
			} else {
				scrollTop = clampScrollTop(drag.startScrollTop - (point.y - drag.start.y));
			}
		} else if (drag.kind === "zoom") {
			// Dragging up zooms in around where the drag began, in values too in the curve editor
			const factor = Math.max(1 + (drag.last.y - point.y) * ZOOM_PER_PIXEL, 0.01);
			const frameAtStart = xToFrame(drag.start.x);
			const zoom = clampZoom(pixelsPerFrame * factor);
			setView(zoom, frameAtStart - drag.start.x / zoom);
			if (curveEditor) {
				const valueAtStart = valueAtY(drag.start.y, undefined);
				setValueView([valueAtStart - (valueAtStart - curveEditorRange[0]) / factor, valueAtStart + (curveEditorRange[1] - valueAtStart) / factor]);
			}
			drag = { ...drag, last: point };
		} else if (drag.kind === "resize") {
			const height = Math.min(Math.max(drag.startHeight + e.clientY - drag.startY, CHANNEL_ROW_HEIGHT), MAX_ROW_HEIGHT);
			rowHeights = { ...rowHeights, [drag.key]: height };
		} else if (drag.kind === "handle") {
			drag.pointer = point;
			if (!drag.started) {
				if (Math.hypot(point.x - drag.start.x, point.y - drag.start.y) < DRAG_THRESHOLD) return;
				drag.started = true;
				editor.timelineStartKeyframeHandleDrag(drag.curve.index);
				holdViews();
			}

			reshapeDraggedKeyframe(drag, e);
		} else if (drag.kind === "keyframes") {
			const dx = point.x - drag.start.x;
			const dy = point.y - drag.start.y;
			if (!drag.started) {
				if (Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
				drag.started = true;
				editor.timelineStartKeyframeDrag(drag.duplicate);

				// Each curve with selected keyframes moves by its own amount for the same distance when normalized, measured before the drag reshapes it
				const curves = tracks.flatMap((track) => track.curves);
				const selectedCurves = [...selectedKeyframes(), ...selectedHandles()].map(([curve]) => curve);
				drag.valueScales = [...new Set([drag.target.curve.index, ...selectedCurves])].map((index) => {
					const curve = curves.find((curve) => curve.index === index);
					if (curve?.kind === "Held") return [index, 0];
					return [index, curveEditor && curve ? displayScale(curve) : 1];
				});

				holdViews();
			}

			// Keyframes move in value while the pointer stays on their frame, or only in time once it's on another
			const frameOffset = dx / pixelsPerFrame;
			const showsValues = !drag.strip && !showingRates && (curveEditor || drag.target.row?.expanded);
			const alongTime = Math.round(frameOffset) !== 0 || !showsValues || e.shiftKey;

			// Snapping lands the pressed keyframe on a whole frame, with the others moving as far
			const pressedFrame = drag.target.keyframe.time * frameRate;
			const snappedOffset = Math.round(pressedFrame + frameOffset) - pressedFrame;
			const timeOffset = alongTime ? (playback.snapping ? snappedOffset : frameOffset) / frameRate : 0;
			const valueOffset = alongTime ? 0 : -dy * valuePerPixel(curveEditor ? undefined : drag.target.row);
			editor.timelineDragKeyframes(timeOffset, new Uint32Array(drag.valueScales.map(([index]) => index)), new Float64Array(drag.valueScales.map(([, scale]) => valueOffset * scale)));
		} else if (drag.kind === "box") {
			drag = { ...drag, current: point, lasso: drag.lasso && [...drag.lasso, point] };
		} else if (drag.kind === "mold") {
			const [dx, dy] = [point.x - drag.start.x, point.y - drag.start.y];
			if (!drag.started) {
				if (Math.hypot(dx, dy) < DRAG_THRESHOLD) return;
				drag.started = true;
				editor.timelineStartSegmentMold(drag.curve.index, drag.keyframeIndex);

				// The values shown hold still, rather than refitting to the curve being molded
				if (curveEditor) heldValueRange = curveEditorRange;
			}

			// Alt breaks the smooth handles beyond the segment apart from the ones it moves
			editor.timelineMoldSegment(dx / pixelsPerFrame / frameRate, -dy * drag.valuePerPixel, e.altKey);
		} else if (drag.kind === "transform") {
			// Shift slows the transform to a tenth of the pointer's movement, and Ctrl steps it by whole frames, 15° turns, or tenths of the size
			const factor = e.shiftKey ? 0.1 : 1;
			const pointer = { x: drag.pointer.x + (point.x - drag.last.x) * factor, y: drag.pointer.y + (point.y - drag.last.y) * factor };
			drag = { ...drag, pointer, last: point, increments: e.ctrlKey || e.metaKey };
			sendTransform(drag);
		}
	}

	// Reshapes the keyframe with its dragged handle following the pointer, as the Path tool's handle drags do: Ctrl locks the handle's angle,
	// Shift turns it in 15° steps, Alt mirrors it with the opposite handle (if the two are smooth), and Space moves the keyframe along with both
	function reshapeDraggedKeyframe(drag: HandleDrag, keys: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean; altKey: boolean }) {
		if (!drag.started) return;

		drag.shape = drag.anchorGrab ? movedKeyframe(drag, drag.anchorGrab) : reshapedKeyframe(drag, keys);
		const { knot, left, right } = drag.shape;
		// Dragged handles are the user's, so automatic ones become smooth
		const handleMode = drag.smooth ? "Smooth" : "Sharp";
		editor.timelineShapeKeyframe(drag.curve.index, drag.keyframeIndex, knot[0], knot[1], left && new Float64Array(left), right && new Float64Array(right), handleMode);

		// The handle Ctrl pulls out is selected once it reaches away from the knot, since only a handle shaping a bezier segment can be
		const pulled = drag.shape[drag.side];
		const pulledLength = pulled ? Math.hypot((pulled[0] - knot[0]) * drag.mapping.ax, (pulled[1] - knot[1]) * drag.mapping.ay) : 0;
		if (drag.clickSelection === "toggleKeyframe" && pulledLength > 0.5) {
			drag.clickSelection = undefined;
			sendSelection([], false, [[drag.curve.index, drag.keyframeIndex, drag.side]]);
		}
	}

	// The keyframe moved with its handles by how far the pointer has gone since Space began to be held, staying between its neighbors (and on whole frames while snapping)
	function movedKeyframe(drag: HandleDrag, grab: Point): KeyframeShape {
		const { base, mapping, curve, keyframeIndex } = drag;
		const [previous, next] = [curve.keyframes[keyframeIndex - 1], curve.keyframes[keyframeIndex + 1]];

		let time = base.knot[0] + (drag.pointer.x - grab.x) / mapping.ax;

		// Kept apart from the neighbors by the animation library's least gap between keyframes
		const gap = 1e-6;
		const clearOfPrevious = (candidate: number) => !previous || candidate - previous.time >= gap;
		const clearOfNext = (candidate: number) => !next || next.time - candidate >= gap;
		// Not moved before zero, unless already there
		const start = Math.min(0, base.knot[0]);
		let [earliest, latest] = [previous ? Math.max(previous.time + gap, start) : start, next ? next.time - gap : Infinity];

		// A bound that rounding leaves short of the gap, as their difference in time measures it, moves inward (by a frame while snapping)
		if (playback.snapping) {
			time = Math.round(time * frameRate) / frameRate;

			let [earliestFrame, latestFrame] = [Math.ceil(earliest * frameRate), Math.floor(latest * frameRate)];
			if (!clearOfPrevious(earliestFrame / frameRate)) earliestFrame += 1;
			if (!clearOfNext(latestFrame / frameRate)) latestFrame -= 1;
			[earliest, latest] = [earliestFrame / frameRate, latestFrame / frameRate];
		} else {
			if (!clearOfPrevious(earliest)) earliest += gap;
			if (!clearOfNext(latest)) latest -= gap;
		}
		time = earliest <= latest ? Math.min(Math.max(time, earliest), latest) : base.knot[0];

		const offset = [time - base.knot[0], (drag.pointer.y - grab.y) / mapping.ay];
		// The knot takes the checked time itself, which adding the offset back could round past a bound, and retracted handles stay on it
		const knot = [time, base.knot[1] + offset[1]];
		const moved = (position: number[]) => (position[0] === base.knot[0] && position[1] === base.knot[1] ? knot : [position[0] + offset[0], position[1] + offset[1]]);
		return { knot, left: base.left && moved(base.left), right: base.right && moved(base.right) };
	}

	// The keyframe with its dragged handle at the pointer, as constrained by the held keys, and the opposite handle kept in line if the two are smooth
	function reshapedKeyframe(drag: HandleDrag, keys: { ctrlKey: boolean; metaKey: boolean; shiftKey: boolean; altKey: boolean }): KeyframeShape {
		const { base, mapping, side } = drag;
		const toScreen = (position: number[]): Point => ({ x: mapping.ax * position[0] + mapping.bx, y: mapping.ay * position[1] + mapping.by });
		const toData = (point: Point): number[] => [(point.x - mapping.bx) / mapping.ax, (point.y - mapping.by) / mapping.ay];

		const anchor = toScreen(base.knot);
		let [dx, dy] = [drag.pointer.x + drag.offset.x - anchor.x, drag.pointer.y + drag.offset.y - anchor.y];

		// Ctrl keeps the angle the handle has as it's pressed, while Shift rounds the angle to a step, so either leaves only the handle's length following the pointer
		const current = drag.shape[side];
		const currentScreen = current && toScreen(current);
		if (!keys.ctrlKey && !keys.metaKey) drag.lockedAngle = undefined;
		else if (drag.lockedAngle === undefined && currentScreen && (currentScreen.x !== anchor.x || currentScreen.y !== anchor.y)) {
			drag.lockedAngle = Math.atan2(currentScreen.y - anchor.y, currentScreen.x - anchor.x);
		}
		const angle = drag.lockedAngle !== undefined ? drag.lockedAngle : keys.shiftKey ? Math.round(Math.atan2(dy, dx) / ANGLE_STEP) * ANGLE_STEP : undefined;
		if (angle !== undefined) {
			const length = Math.max(dx * Math.cos(angle) + dy * Math.sin(angle), 0);
			[dx, dy] = [Math.cos(angle) * length, Math.sin(angle) * length];
		}

		// Each handle stays on its own side of the keyframe so the curve remains a function of time
		dx = side === "left" ? Math.min(dx, 0) : Math.max(dx, 0);
		const handle = toData({ x: anchor.x + dx, y: anchor.y + dy });

		// The opposite handle of a smooth pair turns to stay in line, keeping its length or matching this one's with Alt
		const oppositeSide = side === "left" ? "right" : "left";
		let opposite = base[oppositeSide];
		const length = Math.hypot(dx, dy);
		if (opposite && drag.smooth && length > 0) {
			const oppositeScreen = toScreen(opposite);
			const oppositeLength = keys.altKey ? length : Math.hypot(oppositeScreen.x - anchor.x, oppositeScreen.y - anchor.y);
			opposite = toData({ x: anchor.x - (dx / length) * oppositeLength, y: anchor.y - (dy / length) * oppositeLength });
		}

		return side === "left" ? { knot: base.knot, left: handle, right: opposite } : { knot: base.knot, left: opposite, right: handle };
	}

	// The keys a handle drag takes, as the Path tool's do: C to make the handles smooth or break them apart, Tab to drag the opposite handle instead,
	// Space to move the keyframe along with its handles while held, and the modifier keys, which apply as soon as they're pressed or released
	function handleDragKey(e: KeyboardEvent, pressed: boolean): boolean {
		if (drag?.kind !== "handle") return false;
		const key = e.key.toLowerCase();

		// Changes to what the drag does carry on from how the keyframe is reshaped so far
		const rebase = (handleDrag: HandleDrag) => {
			handleDrag.base = handleDrag.shape;
		};

		if (key === "c" && pressed && !e.repeat) {
			rebase(drag);
			drag.smooth = !drag.smooth;
		} else if (key === "tab" && pressed && !e.repeat) {
			const oppositeSide = drag.side === "left" ? "right" : "left";
			const opposite = drag.shape[oppositeSide];
			const knot = drag.shape.knot;
			if (opposite && (opposite[0] !== knot[0] || opposite[1] !== knot[1])) {
				rebase(drag);
				const { ax, bx, ay, by } = drag.mapping;
				drag.offset = { x: ax * opposite[0] + bx - drag.pointer.x, y: ay * opposite[1] + by - drag.pointer.y };
				drag.lockedAngle = undefined;

				// The selection moves along to the handle now dragged
				const [curveIndex, keyframeIndex, draggedSide] = [drag.curve.index, drag.keyframeIndex, drag.side];
				const others = selectedHandles().filter(([curve, keyframe, side]) => curve !== curveIndex || keyframe !== keyframeIndex || side !== draggedSide);
				sendSelection(selectedKeyframes(), false, [...others, [curveIndex, keyframeIndex, oppositeSide]]);
				drag.side = oppositeSide;
			}
		} else if (key === " ") {
			if (e.repeat) return true;
			rebase(drag);
			drag.anchorGrab = pressed ? drag.pointer : undefined;
		} else if (!["control", "meta", "shift", "alt"].includes(key)) {
			return false;
		}

		reshapeDraggedKeyframe(drag, e);
		return true;
	}

	function valueAtY(y: number, row: RowGeometry | undefined): number {
		const [min, , , bottom] = valueBounds(row);
		return min + (bottom - y) * valuePerPixel(row);
	}

	function pointerUp(e?: PointerEvent) {
		// A transform follows the pointer without a button held, and ends with the next press
		if (!drag || drag.kind === "transform" || (e && !fromDragPointer(e))) return;

		if (drag.kind === "mold") {
			// Clicking a segment without dragging it selects the keyframes at its ends
			if (drag.started) editor.timelineEndKeyframeDrag();
			else sendSelection([keyframeReference(drag.curve, drag.keyframeIndex), keyframeReference(drag.curve, drag.keyframeIndex + 1)], drag.extend);
		} else if (drag.kind === "keyframes") {
			if (drag.started) {
				editor.timelineEndKeyframeDrag();
			} else if (drag.clickSelects) {
				sendSelection(coincidingKeyframes(drag.clickSelects), false);
			} else if (drag.clickToggles) {
				toggleKeyframeSelection(drag.target);
			}
		} else if (drag.kind === "handle") {
			if (drag.started) {
				editor.timelineEndKeyframeDrag();
			} else if (drag.clickSelection === "toggleKeyframe") {
				const keyframe = drag.curve.keyframes[drag.keyframeIndex];
				if (keyframe) toggleKeyframeSelection({ curve: drag.curve, keyframe, keyframeIndex: drag.keyframeIndex, row: undefined });
			} else if (drag.clickSelection) {
				const reference: HandleReference = [drag.curve.index, drag.keyframeIndex, drag.side];
				const others = selectedHandles().filter(([curve, keyframe, side]) => curve !== reference[0] || keyframe !== reference[1] || side !== reference[2]);
				if (drag.clickSelection === "only") sendSelection([], false, [reference]);
				else sendSelection(selectedKeyframes(), false, others);
			}
		} else if (drag.kind === "scrub") {
			const snapped = scrubTime === undefined ? undefined : snappedTime(scrubTime * frameRate);
			if (snapped !== undefined && snapped !== scrubTime) editor.timelineSetPlayheadTime(snapped, drag.allowOutsideRange);
			editor.timelineReleasePlayback();
		} else if (drag.kind === "box") {
			finishBoxSelection(drag.start, drag.current, drag.extend, drag.lasso);
		} else if (drag.kind === "resize" && rowHeights[drag.key]) {
			editor.timelineSetRowHeight(drag.key, rowHeights[drag.key]);
		}

		lastPressDragged = "started" in drag && drag.started;
		endDrag();
	}

	// Double-clicking a keyframe retracts its handles or gives it smooth ones, as double-clicking an anchor does in the Path tool
	// Double-clicking a curve (or a collapsed row's line) adds a keyframe on the frame there, keeping the curve's shape
	function doubleClick(e: MouseEvent) {
		if (drag || lastPressDragged || !(e.target instanceof Element)) return;

		// The ruler covers any rows scrolled beneath it
		const point = localPoint(e);
		if (point.y < RULER_HEIGHT) return;

		// A handle takes the press as in `pointerDown`, except along its line where that runs along a curve
		const handleElement = e.target.closest("[data-handle]");
		const onHandleLine = handleElement instanceof SVGElement && handleElement.dataset.handleLine !== undefined;
		if (handleElement && !(onHandleLine && segmentAt(point))) return;

		const target = onHandleLine ? undefined : pressedKeyframe(keyframesAt(e));
		if (target) {
			if (target.curve.locked) return;

			const keyframes = coincidingKeyframes(target);
			editor.timelineToggleKeyframeHandles(new Uint32Array(keyframes.map(([curve]) => curve)), new Uint32Array(keyframes.map(([_, keyframe]) => keyframe)));
			return;
		}

		// Held curves' segments take new keyframes too
		const segment = segmentAt(point, true);
		const curves = segment ? [segment.curve] : collapsedLineCurvesAt(point);
		if (curves.length > 0) editor.timelineInsertKeyframes(new Uint32Array(curves.map((curve) => curve.index)), snappedTime(xToFrame(point.x)));
	}

	// The segments under a point, of a curve drawn in full or else of the curves along a collapsed row's line, as their curves and the keyframes they begin at
	function segmentsAt(point: Point): { curve: TimelineCurve; keyframeIndex: number }[] {
		const segment = segmentAt(point);
		if (segment) return [segment];

		const time = xToFrame(point.x) / frameRate;
		const curves = collapsedLineCurvesAt(point).filter((curve) => curve.kind !== "Held");
		return curves.map((curve) => ({ curve, keyframeIndex: curve.keyframes.filter((keyframe) => keyframe.time <= time).length - 1 }));
	}

	// Whether a segment is selected, as it is while the keyframes at both its ends are (except on a held curve, which can only hold)
	function segmentSelected(curve: TimelineCurve, keyframeIndex: number): boolean {
		return curve.kind !== "Held" && Boolean(curve.keyframes[keyframeIndex]?.selected && curve.keyframes[keyframeIndex + 1]?.selected);
	}

	// The keyframes that a curve's selected segments begin at
	function selectedSegmentStarts(curve: TimelineCurve): number[] {
		return curve.keyframes.slice(0, -1).flatMap((_, index) => (segmentSelected(curve, index) ? [index] : []));
	}

	// The SVG path along a segment as it's drawn
	function segmentOutlinePath(curve: TimelineCurve, keyframeIndex: number, row: RowGeometry | undefined): string {
		return `M${segmentCorners(curve, keyframeIndex, row)
			.map(({ x, y }) => `${x},${y}`)
			.join("L")}`;
	}

	// The unlocked curves of the collapsed row whose line passes within reach of a point, where it lies between their first and last keyframes
	function collapsedLineCurvesAt(point: Point): TimelineCurve[] {
		if (curveEditor) return [];

		const row = rows.find((row) => !row.expanded && !row.track.header && Math.abs(point.y - (row.top - scrollTop + collapsedMiddle(row.height))) <= LINE_REACH);
		if (!row) return [];

		const time = xToFrame(point.x) / frameRate;
		return row.track.curves.filter((curve) => {
			const keyframes = curve.keyframes;
			return !curve.locked && keyframes.length > 1 && time > keyframes[0].time && time < keyframes[keyframes.length - 1].time;
		});
	}

	function finishBoxSelection(start: Point, end: Point, extend: boolean, lasso: Point[] | undefined) {
		const [left, right] = [Math.min(start.x, end.x), Math.max(start.x, end.x)];
		const [top, bottom] = [Math.min(start.y, end.y), Math.max(start.y, end.y)];

		// A click without a drag clears the selection
		const lassoExtent = lasso ? Math.max(...lasso.map((point) => Math.hypot(point.x - start.x, point.y - start.y))) : 0;
		if (right - left < DRAG_THRESHOLD && bottom - top < DRAG_THRESHOLD && lassoExtent < DRAG_THRESHOLD) {
			if (!extend) editor.timelineDeselectAllKeyframes();
			return;
		}

		// Only what's shown in the tracks, below the ruler, can be selected
		const shown = (point: Point) => point.x >= 0 && point.x <= tracksWidth && point.y >= RULER_HEIGHT && point.y <= viewportHeight;
		const enclosed = (point: Point) => shown(point) && (lasso ? insidePolygon(point, lasso) : point.x >= left && point.x <= right && point.y >= top && point.y <= bottom);
		const inside: [number, number][] = [];
		const insideHandles: HandleReference[] = [];
		const consider = (curve: TimelineCurve, row: RowGeometry | undefined, rowTop: number) => {
			if (curve.locked) return;
			curve.keyframes.forEach((keyframe, index) => {
				if (enclosed({ x: timeToX(keyframe.time), y: rowTop + keyframeY(curve, index, row) })) inside.push([curve.index, index]);

				// The handles shown fully, rather than faintly, can be selected too
				if ((curveEditor || row?.expanded) && !showingRates && handlesActive(keyframe)) {
					handlesOf(keyframe).forEach((handle) => {
						if (enclosed({ x: timeToX(handle.position[0]), y: rowTop + curveValueToY(curve, handle.position[1], row) })) insideHandles.push([curve.index, index, handle.side]);
					});
				}
			});
		};
		if (curveEditor) {
			curveEditorCurves.forEach((curve) => consider(curve, undefined, 0));
		} else {
			rows.filter((row) => !row.track.header && rowDrawn(row)).forEach((row) => row.track.curves.forEach((curve) => consider(curve, row, row.top - scrollTop)));
		}
		sendSelection(inside, extend, insideHandles);
	}

	// Whether a point lies within a polygon, by counting the edges a ray from it crosses, in O(n) for n points
	function insidePolygon(point: Point, polygon: Point[]): boolean {
		let inside = false;
		polygon.forEach((from, index) => {
			const to = polygon[(index + 1) % polygon.length];
			const crosses = from.y > point.y !== to.y > point.y && point.x < from.x + ((point.y - from.y) / (to.y - from.y)) * (to.x - from.x);
			if (crosses) inside = !inside;
		});
		return inside;
	}

	function clampScrollTop(top: number): number {
		return Math.max(0, Math.min(top, contentHeight - viewportHeight));
	}

	// Following a scrollbar's thumb to a new position, which moves the view by that fraction of the scrollbar's span
	function scrollbarThumbMoved(vertical: boolean, position: number) {
		const scrollbar = vertical ? verticalScrollbar : horizontalScrollbar;
		scrollViewBy(vertical, (position - scrollbar.position) * scrollbar.multiplier);
	}

	// Moving the view forward in time or down by a distance in pixels
	function scrollViewBy(vertical: boolean, pixels: number) {
		if (!vertical) setView(pixelsPerFrame, viewStartFrame + pixels / pixelsPerFrame);
		else if (curveEditor) setValueView([curveEditorRange[0] - pixels * valuePerPixel(undefined), curveEditorRange[1] - pixels * valuePerPixel(undefined)]);
		else scrollTop = clampScrollTop(scrollTop + pixels);
	}

	function scrollbarDragStarted() {
		scrollbarDragStart = { view: adjustedView, valueView: adjustedValueView, scrollTop };
	}

	function scrollbarDragAborted() {
		if (!scrollbarDragStart) return;
		adjustedView = scrollbarDragStart.view;
		adjustedValueView = scrollbarDragStart.valueView;
		scrollTop = scrollbarDragStart.scrollTop;
		scrollbarDragStart = undefined;
	}

	function wheel(e: WheelEvent) {
		e.preventDefault();
		e.stopPropagation();
		const point = localPoint(e);

		// Ctrl zooms time around the pointer, and Shift scrolls through time
		// In the curve editor, Alt zooms values around the pointer and otherwise values scroll, while elsewhere the rows scroll
		if (e.ctrlKey || e.metaKey) {
			const frameUnderPointer = xToFrame(point.x);
			const zoom = clampZoom(pixelsPerFrame * Math.exp(-e.deltaY * 0.002));
			setView(zoom, frameUnderPointer - point.x / zoom);
		} else if (curveEditor && e.altKey) {
			const valueUnderPointer = valueAtY(point.y, undefined);
			const factor = Math.exp(e.deltaY * 0.002);
			setValueView([valueUnderPointer - (valueUnderPointer - curveEditorRange[0]) * factor, valueUnderPointer + (curveEditorRange[1] - valueUnderPointer) * factor]);
		} else if (e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY)) {
			setView(pixelsPerFrame, viewStartFrame + (e.deltaX || e.deltaY) / pixelsPerFrame);
		} else if (curveEditor) {
			const offset = e.deltaY * valuePerPixel(undefined);
			setValueView([curveEditorRange[0] - offset, curveEditorRange[1] - offset]);
		} else {
			scrollTop = clampScrollTop(scrollTop + e.deltaY);
		}
	}

	function channelsWheel(e: WheelEvent) {
		e.preventDefault();
		e.stopPropagation();
		scrollTop = clampScrollTop(scrollTop + e.deltaY);
	}

	// The timeline's keys apply while the pointer is over its tracks, they have focus, or one of its drags is ongoing, except when typing in a field
	function windowKeyDown(e: KeyboardEvent) {
		// An open dialog or menu takes the keys, like Escape to close it
		if (floatingMenuOpen()) return;

		const focused = tracksArea !== undefined && tracksArea === document.activeElement;
		if (!pointerOverTracks && !focused && !drag) return;
		if (targetIsTextField(e.target || undefined)) return;

		keyDown(e);
	}

	function windowKeyUp(e: KeyboardEvent) {
		if (!handleDragKey(e, false)) return;
		e.preventDefault();
		e.stopPropagation();
	}

	function windowContextMenu(e: MouseEvent) {
		if (!suppressContextMenu) return;
		suppressContextMenu = false;
		e.preventDefault();
	}

	function keyDown(e: KeyboardEvent) {
		const accel = e.ctrlKey || e.metaKey;
		const key = e.key.toLowerCase();

		// Editing the keyframes finishes a drag first, which would otherwise go on reshaping them from how they were as it began
		const editAfterDrag = (edit: () => void) => {
			pointerUp();
			edit();
		};

		const handled = (() => {
			if (transformKey(e) || handleDragKey(e, true)) return true;
			if (e.key === "Escape" && drag) abortDrag();
			else if (e.key === "Escape") editor.timelineDeselectAllKeyframes();
			else if (e.key === "Delete" || e.key === "Backspace") editAfterDrag(() => editor.timelineDeleteSelected());
			else if (accel && key === "a") editor.timelineSelectAllKeyframes();
			else if (accel && key === "c") editor.timelineCopySelectedKeyframes();
			else if (accel && key === "x") editAfterDrag(() => editor.timelineCutSelectedKeyframes());
			else if (accel && key === "v") editAfterDrag(() => editor.timelinePasteKeyframes());
			else if (accel) return false;
			else if (drag) return false;
			// Keys held with Shift or Alt are left for the editor's shortcuts, like Shift+Home to go to the start or Alt+S to toggle snapping
			else if (e.shiftKey || e.altKey) return false;
			else if (key === "g") beginTransform("grab");
			else if (key === "r") beginTransform("rotate");
			else if (key === "s") beginTransform("scale");
			else if (key === "home") frameKeyframes(false);
			else if (key === ".") frameKeyframes(true);
			else if (key === "b") editor.timelineSetSelectedInterpolation("Bezier");
			else if (key === "l") editor.timelineSetSelectedInterpolation("Linear");
			else if (key === "h") editor.timelineSetSelectedInterpolation("Hold");
			else return false;
			return true;
		})();

		// Keeps the editor's own shortcuts, like deleting the selected layers, from also acting
		if (handled) {
			e.preventDefault();
			e.stopPropagation();
		}
	}

	function channelRowResizeStart(e: PointerEvent, row: RowGeometry) {
		if (drag && e.pointerId !== dragPointerId) return;

		e.preventDefault();
		dragPointerId = e.pointerId;
		beginDrag({ kind: "resize", key: row.track.key, startY: e.clientY, startHeight: row.height });
	}

	// Double-clicking a row's lower edge collapses it, or expands it to a useful height if it's collapsed
	function channelRowResizeToggle(row: RowGeometry) {
		const height = row.expanded ? CHANNEL_ROW_HEIGHT : EXPANDED_ROW_HEIGHT;
		rowHeights = { ...rowHeights, [row.track.key]: height };
		editor.timelineSetRowHeight(row.track.key, height);
	}

	// Clicking a row selects it, Ctrl+click adds or removes it, and Shift+click selects the rows from the one last clicked through it
	// Clicking a row naming a node instead collapses or expands the rows of its parameters
	function channelRowClick(e: MouseEvent, rowIndex: number) {
		const row = rows[rowIndex];
		const pressedWidget = e.target instanceof Element && e.target.closest("[data-icon-button], [data-checkbox-label], [data-input-element], [data-row-resizer], [data-swatch]");
		if (!row || pressedWidget) return;

		if (row.track.header) {
			editor.timelineToggleNodeCollapsed(row.track.key);
			return;
		}

		const curvesOf = (index: number) => (rows[index] && !rows[index].track.header ? rows[index].track.curves.map((curve) => curve.index) : []);
		const selected = selectedTrackCurves.map((curve) => curve.index);
		const accel = e.ctrlKey || e.metaKey;

		let curves: number[];
		const anchorIndex = rows.findIndex((anchor) => anchor.track.key === trackSelectionAnchor);
		if (e.shiftKey && anchorIndex !== -1) {
			const [first, last] = [Math.min(anchorIndex, rowIndex), Math.max(anchorIndex, rowIndex)];
			const spanned = Array.from({ length: last - first + 1 }, (_, offset) => curvesOf(first + offset)).flat();
			curves = accel ? [...selected, ...spanned] : spanned;
		} else if (accel) {
			const clicked = curvesOf(rowIndex);
			curves = row.track.selected ? selected.filter((curve) => !clicked.includes(curve)) : [...selected, ...clicked];
			trackSelectionAnchor = row.track.key;
		} else {
			curves = curvesOf(rowIndex);
			trackSelectionAnchor = row.track.key;
		}
		editor.timelineSelectTracks(new Uint32Array(curves));
	}

	// Pressing a value to edit it pauses playback, as in the Inspector
	function channelsPointerDown(e: PointerEvent) {
		if (pressesValueWidget(e)) editor.pausePlayback();
	}

	// Clicking below the rows deselects them all
	function channelsClick(e: MouseEvent) {
		if (e.target instanceof Element && e.target.closest("[data-channel-row]")) return;
		editor.timelineSelectTracks(new Uint32Array());
	}
</script>

<LayoutCol class="timeline-panel">
	<LayoutRow class="top-bar">
		<LayoutRow class="channels-bar">
			<WidgetLayout layout={$timeline.channelsBarLayout} layoutTarget="TimelinePanelChannelsBar" />
			<div
				class="swatch"
				class:disabled={selectedTrackColors.length === 0}
				data-swatch
				data-tooltip-label="Selected Curves' Color"
				data-tooltip-description="Click to choose one color for all the curves of the selected rows."
			>
				{#each selectedTrackColors.length > 0 ? selectedTrackColors : ["transparent"] as color}
					<button
						style:background={color}
						disabled={selectedTrackColors.length === 0}
						onclick={(e) =>
							openColorPicker(
								e,
								selectedTrackCurves.map((curve) => curve.index),
								color,
							)}
						data-floating-menu-spawner
					></button>
				{/each}
			</div>
		</LayoutRow>
		<LayoutRow class="control-bar">
			{#each controlBarGroups as group, index}
				{#if "Row" in group}
					<WidgetSpan direction="row" widgets={group.Row.rowWidgets} layoutTarget="TimelinePanelControlBar" class={["time-group", "playback-group", "view-group"][index] || ""} />
				{/if}
			{/each}
		</LayoutRow>
	</LayoutRow>
	<LayoutRow class="body">
		<div class="channels" onwheel={channelsWheel} onpointerdown={channelsPointerDown} onclick={channelsClick} role="presentation">
			<div class="channel-rows" style:top={`${-scrollTop}px`}>
				{#each rows as row, index}
					{@const group = channelRows[index]}
					<div
						class="channel-row"
						class:header={row.track.header}
						class:collapsed={row.track.collapsed}
						class:selected={row.track.selected}
						style:height={`${row.height}px`}
						onclick={(e) => channelRowClick(e, index)}
						role="presentation"
						data-channel-row
						data-tooltip-label={row.track.header ? (row.track.collapsed ? "Expand" : "Collapse") : undefined}
						data-tooltip-description={row.track.header ? (row.track.collapsed ? "Show the rows of this node's parameters." : "Hide the rows of this node's parameters.") : undefined}
					>
						{#if group && "Row" in group}
							<WidgetSpan direction="row" widgets={group.Row.rowWidgets} layoutTarget="TimelinePanelChannels" narrow={true} />
						{/if}
						{#if !row.track.header}
							<div class="swatch" data-swatch data-tooltip-label="Curve Color" data-tooltip-description="Click to choose the color the curve is drawn in.">
								{#each row.track.curves as curve}
									<button style:background={curve.color} onclick={(e) => openColorPicker(e, [curve.index], curve.color)} data-floating-menu-spawner></button>
								{/each}
							</div>
							{#if !curveEditor}
								<div class="row-resizer" onpointerdown={(e) => channelRowResizeStart(e, row)} ondblclick={() => channelRowResizeToggle(row)} data-row-resizer></div>
							{/if}
						{/if}
					</div>
				{/each}
			</div>
		</div>
		<div class="tracks-area" class:vertical-scrollbar-shown={verticalScrollbarShown}>
			<div
				class="tracks"
				bind:this={tracksArea}
				tabindex="0"
				onpointerdown={pointerDown}
				ondblclick={doubleClick}
				onpointermove={updateHover}
				onwheel={wheel}
				onpointerenter={() => (pointerOverTracks = true)}
				onpointerleave={() => {
					pointerOverTracks = false;
					hover = undefined;
				}}
				class:hovering-segment={hover?.kind === "segment"}
				class:grabbing-strip={drag?.kind === "keyframes" && drag.strip}
				class:strip-grab-cursor={stripGrabCursor}
				data-timeline-tracks
			>
				<svg width={tracksWidth} height={tracksHeight}>
					<defs>
						<pattern id="timeline-frame-cells" patternUnits="userSpaceOnUse" x={cellStartX(0)} width={pixelsPerFrame * cellFrames * 10} height="1">
							{#each Array(10) as _, cell}
								<rect x={cell * pixelsPerFrame * cellFrames} width={Math.max(pixelsPerFrame * cellFrames - 1, 0.5)} height="1" fill={cell === 0 ? "#444" : "#333"} />
							{/each}
						</pattern>
						<pattern id="timeline-header-cells" patternUnits="userSpaceOnUse" x={cellStartX(0)} width={pixelsPerFrame * cellFrames * 10} height="1">
							<rect width={Math.max(pixelsPerFrame * cellFrames - 1, 0.5)} height="1" fill="#333" />
						</pattern>
						<!-- Ticks along the lines between cells, which are the last pixel of each cell -->
						<pattern id="timeline-bar-ticks" patternUnits="userSpaceOnUse" x={cellStartX(0) - 1} width={pixelsPerFrame * cellFrames} height="2">
							<rect width="1" height="2" fill="#222" />
						</pattern>
					</defs>

					<!-- The hovered segment of a curve, which dragging would mold -->
					{#snippet segmentHover(curve: TimelineCurve, row: RowGeometry | undefined)}
						{#if hover?.kind === "segment" && hover.curve === curve.index && curve.keyframes[hover.keyframe + 1]}
							<path d={segmentOutlinePath(curve, hover.keyframe, row)} stroke={curve.color} class="segment-hover" />
						{/if}
					{/snippet}

					<!-- A curve's selected segments, thickened and outlined in the selection color beneath the curves -->
					{#snippet selectedSegments(curve: TimelineCurve, row: RowGeometry | undefined)}
						{#each selectedSegmentStarts(curve) as keyframeIndex}
							{@const path = segmentOutlinePath(curve, keyframeIndex, row)}
							<path d={path} class="segment-selected" />
							<path d={path} stroke={curve.color} class="segment-selected-curve" />
						{/each}
					{/snippet}

					<!-- The ticks along the bottom of a tinted span, on the lines between cells, which grow while the grip there is hovered -->
					{#snippet stripTicks(curve: TimelineCurve, span: { startX: number; endX: number; firstKeyframe: number }, height: number)}
						{@const ticksHeight = isHovered("strip", curve, span.firstKeyframe) ? STRIP_TICKS_HOVERED_HEIGHT : STRIP_TICKS_HEIGHT}
						<rect x={span.startX} y={height - 1 - ticksHeight} width={Math.max(span.endX - span.startX, 0)} height={ticksHeight} fill="url(#timeline-bar-ticks)" />
					{/snippet}

					<!-- The area around a keyframe that grabs it, wider than its outline -->
					{#snippet keyframeTarget(curve: TimelineCurve, keyframeIndex: number, x: number, y: number, rowIndex: number | undefined)}
						<circle cx={x} cy={y} r={KEYFRAME_REACH} class="keyframe-target" class:locked={curve.locked} data-keyframe={keyframeIndex} data-curve={curve.index} data-row={rowIndex} />
					{/snippet}

					<!-- A keyframe's outline in its curve's color, or larger and white while it's selected -->
					{#snippet keyframeMark(curve: TimelineCurve, keyframe: TimelineKeyframe, keyframeIndex: number, x: number, y: number, rowIndex: number | undefined)}
						<path
							d={keyframeOutline(curve, keyframeIndex, x, y, keyframe.selected ? KEYFRAME_RADIUS + 1 : KEYFRAME_RADIUS)}
							fill={keyframe.selected ? "#eee" : curve.color}
							class="keyframe"
							class:locked={curve.locked}
							class:hovered={isHovered("keyframe", curve, keyframeIndex)}
							data-keyframe={keyframeIndex}
							data-curve={curve.index}
							data-row={rowIndex}
						/>
					{/snippet}

					<!-- A held curve's values labeled beside their keyframes, with a mask (named by `heldLabelsMask`) that cuts its lines away around them -->
					{#snippet heldLabelsAndMask(curve: TimelineCurve, row: RowGeometry | undefined, height: number)}
						{@const labels = heldLabels(curve, row)}
						<mask id={`timeline-held-labels-${curve.index}`} maskUnits="userSpaceOnUse" x="0" y="0" width={tracksWidth} {height}>
							<rect width={tracksWidth} {height} fill="white" />
							{#each labels as label}
								<rect x={label.keyframeX} y={label.lineY - 2} width={label.x - label.keyframeX} height="4" fill="black" />
								<text x={label.x} y={label.lineY + 3.5} class="held-label-gap">{label.text}</text>
							{/each}
						</mask>
						{#each labels as label}
							<text x={label.x} y={label.lineY + 3.5} class="held-label">{label.text}</text>
						{/each}
					{/snippet}

					{#if !curveEditor}
						<!-- Each row's track -->
						{#each rowDrawOrder as rowIndex (rowIndex)}
							{@const row = rows[rowIndex]}
							{@const y = row.top - scrollTop}
							{#if rowDrawn(row)}
								<g transform={`translate(0 ${y})`} class:hidden-curves={row.track.curves.length > 0 && row.track.curves.every((curve) => !curve.visible)}>
									<rect width={tracksWidth} height={row.height - 1} fill={row.track.header ? "url(#timeline-header-cells)" : "url(#timeline-frame-cells)"} />

									{#if row.expanded}
										<!-- A row stretched taller shows its curves in full -->
										{#each row.track.curves as curve}
											{#each shownTintSpans.get(curve.index) || [] as span}
												{@const width = Math.max(span.endX - span.startX, 0)}
												<rect x={span.startX} {width} height={row.height - 1} fill="#333" />
												<rect x={span.startX} {width} height={row.height - 1} fill={curve.color} class="tint" />
												{@render stripTicks(curve, span, row.height)}
											{/each}
										{/each}
										{#each row.track.curves as curve}
											{@render selectedSegments(curve, row)}
										{/each}
										{#each row.track.curves as curve}
											<!-- Dimmed where it holds, as between the tinted spans of a collapsed row -->
											<g mask={heldLabelsMask(curve)}>
												<path d={extensionPaths(curve, row)} stroke={curve.color} class="curve-extension" />
												{#if curve.kind === "Integer"}
													<path d={curvePath(curve, row)} stroke={curve.color} class="curve faint" />
													<path d={steppedPath(curve, row, true)} stroke={curve.color} class="curve" />
													<path d={steppedPath(curve, row, false)} stroke={curve.color} class="curve holding" />
												{:else}
													<path d={curvePath(curve, row, true)} stroke={curve.color} class="curve" />
													<path d={curvePath(curve, row, false)} stroke={curve.color} class="curve holding" />
												{/if}
											</g>
											{#if curve.kind === "Held"}
												{@render heldLabelsAndMask(curve, row, row.height)}
											{/if}
											{@render segmentHover(curve, row)}
										{/each}
									{:else if !row.track.header}
										<!-- A collapsed row shows its curves as a bar where they change and a faint bridge where they hold -->
										{#each [...row.track.curves].reverse() as curve}
											{#each shownTintSpans.get(curve.index) || [] as span}
												{@const width = Math.max(span.endX - span.startX, 0)}
												<rect x={span.startX} {width} height={row.height - 1} fill="#333" />
												<rect x={span.startX} {width} height={row.height - 1} fill={curve.color} class="tint" />
												{@render stripTicks(curve, span, row.height)}
											{/each}
											{#each selectedSegmentStarts(curve) as keyframeIndex}
												{@const startX = timeToX(curve.keyframes[keyframeIndex].time)}
												{@const width = Math.max(timeToX(curve.keyframes[keyframeIndex + 1].time) - startX, 0)}
												<rect x={startX} y={Math.floor((row.height - 1) / 2) - 1} {width} height="4" class="segment-selected-bar" />
												<rect x={startX} y={Math.floor((row.height - 1) / 2)} {width} height="2" fill={curve.color} />
											{/each}
											<g mask={heldLabelsMask(curve)}>
												<!-- Held before the first keyframe and after the last, out past both sides -->
												{#if curve.keyframes.length > 0}
													{@const firstX = timeToX(curve.keyframes[0].time)}
													{@const lastX = timeToX(curve.keyframes[curve.keyframes.length - 1].time)}
													<rect y={Math.floor((row.height - 1) / 2)} width={Math.max(firstX, 0)} height="1" fill={curve.color} opacity="0.25" />
													<rect x={lastX} y={Math.floor((row.height - 1) / 2)} width={Math.max(tracksWidth - lastX, 0)} height="1" fill={curve.color} opacity="0.25" />
												{/if}
												{#each segments(curve) as segment}
													{@const startX = timeToX(segment.start)}
													{@const width = Math.max(timeToX(segment.end) - startX, 0)}
													<rect x={startX} y={Math.floor((row.height - 1) / 2)} {width} height="1" fill={curve.color} opacity={segment.changing ? 1 : 0.25} />
												{/each}
											</g>
											{#if curve.kind === "Held"}
												{@render heldLabelsAndMask(curve, row, row.height)}
											{/if}
											{#each speedNotches(curve) as notchX}
												<rect x={Math.round(notchX)} y={Math.floor((row.height - 1) / 2)} width="1" height="1" fill="#000" opacity="0.4" />
											{/each}
										{/each}
									{/if}

									<!-- Grips along the bottoms of the shown tinted spans that drag their keyframes, over all the row's curves -->
									{#if !row.track.header}
										{#each row.track.curves.filter((curve) => !curve.locked) as curve}
											{#each shownTintSpans.get(curve.index) || [] as span}
												<rect
													x={span.startX}
													y={row.height - 1 - STRIP_GRIP_HEIGHT}
													width={Math.max(span.endX - span.startX, 0)}
													height={STRIP_GRIP_HEIGHT}
													class="strip-grip"
													data-strip-first={span.firstKeyframe}
													data-strip-last={span.lastKeyframe}
													data-curve={curve.index}
													data-row={rowIndex}
												/>
											{/each}
										{/each}
									{/if}

									<!-- Handles of selected keyframes in an expanded row, and faintly of a hovered one -->
									{#if row.expanded}
										{#each row.track.curves as curve}
											{#each curve.keyframes as keyframe, keyframeIndex}
												{#if handlesShown(curve, keyframeIndex)}
													<g transition:fade={HANDLE_FADE_TRANSITION}>
														{#each handlesOf(keyframe) as handle}
															{@const anchor = { x: timeToX(keyframe.time), y: valueToY(keyframe.value, row) }}
															{@const center = { x: timeToX(handle.position[0]), y: valueToY(handle.position[1], row) }}
															{@const radius = isHandleHovered(curve, keyframeIndex, handle.side) ? 3.5 : 2.5}
															{@const lineEnd = pointToward(center, anchor, radius)}
															<line
																x1={anchor.x}
																y1={anchor.y}
																x2={lineEnd.x}
																y2={lineEnd.y}
																class="handle-line"
																class:auto={keyframe.handleMode === "Auto"}
																class:faded={!handlesActive(keyframe)}
															/>
															{#if handlesActive(keyframe)}
																<line
																	x1={anchor.x}
																	y1={anchor.y}
																	x2={center.x}
																	y2={center.y}
																	class="handle-line-target"
																	data-handle={handle.side}
																	data-handle-line
																	data-curve={curve.index}
																	data-keyframe={keyframeIndex}
																	data-row={rowIndex}
																/>
															{/if}
															<circle
																cx={center.x}
																cy={center.y}
																r={radius}
																class="handle"
																class:selected={handle.selected}
																class:faded={!handlesActive(keyframe)}
																data-handle={handle.side}
																data-curve={curve.index}
																data-keyframe={keyframeIndex}
																data-row={rowIndex}
															/>
														{/each}
													</g>
												{/if}
											{/each}
										{/each}
									{/if}

									<!-- Keyframes over the wider areas that grab them, selected ones above the rest, and the first curve's on top where a collapsed row's curves coincide -->
									<!-- A node's row shows none, even of the parameters it holds while collapsed -->
									{#if !row.track.header}
										{#each [false, true] as selectedLayer}
											{#each [...row.track.curves].reverse() as curve}
												{#each curve.keyframes as keyframe, keyframeIndex}
													{@const x = timeToX(keyframe.time)}
													{#if keyframe.selected === selectedLayer && x > -KEYFRAME_REACH && x < tracksWidth + KEYFRAME_REACH}
														{@render keyframeTarget(curve, keyframeIndex, x, keyframeY(curve, keyframeIndex, row), rowIndex)}
													{/if}
												{/each}
											{/each}
											{#each [...row.track.curves].reverse() as curve}
												{#each curve.keyframes as keyframe, keyframeIndex}
													{@const x = timeToX(keyframe.time)}
													{#if keyframe.selected === selectedLayer && x > -KEYFRAME_RADIUS * 2 && x < tracksWidth + KEYFRAME_RADIUS * 2}
														{@render keyframeMark(curve, keyframe, keyframeIndex, x, keyframeY(curve, keyframeIndex, row), rowIndex)}
													{/if}
												{/each}
											{/each}
										{/each}
									{/if}
								</g>
							{/if}
						{/each}
					{:else}
						<!-- The curve editor overlays every visible curve on one graph -->
						<rect y={RULER_HEIGHT} width={tracksWidth} height={Math.max(viewportHeight - RULER_HEIGHT, 0)} fill="#2a2a2a" />
						{#each curveEditorGridValues as value}
							{@const y = valueToY(value, undefined)}
							<line x1="0" x2={tracksWidth} y1={y} y2={y} class="value-grid" />
						{/each}
						{#each curveEditorCurves as curve}
							{@render selectedSegments(curve, undefined)}
						{/each}
						{#each curveEditorCurves as curve}
							<g mask={heldLabelsMask(curve)}>
								<path d={extensionPaths(curve, undefined)} stroke={curve.color} class="curve-extension" />
								{#if showingRates}
									<path d={ratePath(curve)} stroke={curve.color} class="curve" />
								{:else}
									<path d={curvePath(curve, undefined)} stroke={curve.color} class="curve" class:faint={curve.kind === "Integer"} />
									{#if curve.kind === "Integer"}
										<path d={steppedPath(curve, undefined)} stroke={curve.color} class="curve" />
									{/if}
								{/if}
							</g>
							{#if curve.kind === "Held"}
								{@render heldLabelsAndMask(curve, undefined, viewportHeight)}
							{/if}
							{@render segmentHover(curve, undefined)}
							{#each curve.keyframes as keyframe, keyframeIndex}
								{#if handlesShown(curve, keyframeIndex)}
									<g transition:fade={HANDLE_FADE_TRANSITION}>
										{#each handlesOf(keyframe) as handle}
											{@const anchor = { x: timeToX(keyframe.time), y: curveValueToY(curve, keyframe.value, undefined) }}
											{@const center = { x: timeToX(handle.position[0]), y: curveValueToY(curve, handle.position[1], undefined) }}
											{@const radius = isHandleHovered(curve, keyframeIndex, handle.side) ? 3.5 : 2.5}
											{@const lineEnd = pointToward(center, anchor, radius)}
											<line
												x1={anchor.x}
												y1={anchor.y}
												x2={lineEnd.x}
												y2={lineEnd.y}
												class="handle-line"
												class:auto={keyframe.handleMode === "Auto"}
												class:faded={!handlesActive(keyframe)}
											/>
											{#if handlesActive(keyframe)}
												<line
													x1={anchor.x}
													y1={anchor.y}
													x2={center.x}
													y2={center.y}
													class="handle-line-target"
													data-handle={handle.side}
													data-handle-line
													data-curve={curve.index}
													data-keyframe={keyframeIndex}
												/>
											{/if}
											<circle
												cx={center.x}
												cy={center.y}
												r={radius}
												class="handle"
												class:selected={handle.selected}
												class:faded={!handlesActive(keyframe)}
												data-handle={handle.side}
												data-curve={curve.index}
												data-keyframe={keyframeIndex}
											/>
										{/each}
									</g>
								{/if}
							{/each}
							{#each curve.keyframes as keyframe, keyframeIndex}
								{#if !keyframe.selected}
									{@render keyframeTarget(curve, keyframeIndex, timeToX(keyframe.time), keyframeY(curve, keyframeIndex, undefined), undefined)}
								{/if}
							{/each}
							{#each curve.keyframes as keyframe, keyframeIndex}
								{#if !keyframe.selected}
									{@render keyframeMark(curve, keyframe, keyframeIndex, timeToX(keyframe.time), keyframeY(curve, keyframeIndex, undefined), undefined)}
								{/if}
							{/each}
						{/each}

						<!-- Selected keyframes above those of every curve, over the wider areas that grab them -->
						{#each curveEditorCurves as curve}
							{#each curve.keyframes as keyframe, keyframeIndex}
								{#if keyframe.selected}
									{@render keyframeTarget(curve, keyframeIndex, timeToX(keyframe.time), keyframeY(curve, keyframeIndex, undefined), undefined)}
								{/if}
							{/each}
						{/each}
						{#each curveEditorCurves as curve}
							{#each curve.keyframes as keyframe, keyframeIndex}
								{#if keyframe.selected}
									{@render keyframeMark(curve, keyframe, keyframeIndex, timeToX(keyframe.time), keyframeY(curve, keyframeIndex, undefined), undefined)}
								{/if}
							{/each}
						{/each}
					{/if}

					<!-- The ruler of frames, or of times -->
					<rect width={tracksWidth} height={RULER_HEIGHT - 1} class="ruler" />
					<rect y={RULER_HEIGHT - 1} width={tracksWidth} height="1" class="ruler-line" />
					{#each rulerMarks() as mark}
						<rect x={mark.x} y={RULER_HEIGHT - 1 - mark.height} width="1" height={mark.height} class="ruler-line" />
						{#if mark.label !== undefined}
							<text x={mark.x + 3} y="13" class="ruler-label">{mark.label}</text>
						{/if}
					{/each}

					<!-- Shading outside the animation's range, with lines and flags (which drag in the ruler) marking its start and end -->
					<rect width={Math.max(rangeStartX, 0)} height={viewportHeight} class="out-of-range" />
					<rect x={rangeEndX} width={Math.max(tracksWidth - rangeEndX, 0)} height={viewportHeight} class="out-of-range" />
					<rect x={rangeStartX} width="1" height={viewportHeight} class="range-line" />
					<rect x={rangeEndX} width="1" height={viewportHeight} class="range-line" />
					<path d={rangeFlagPath("start")} class="range-flag" />
					<path d={rangeFlagPath("end")} class="range-flag" />
					<rect x={rangeStartX - RANGE_GRIP_REACH} width={RANGE_GRIP_REACH * 2 + 1} height={RULER_HEIGHT} class="range-grip" />
					<rect x={rangeEndX - RANGE_GRIP_REACH} width={RANGE_GRIP_REACH * 2 + 1} height={RULER_HEIGHT} class="range-grip" />

					<!-- The curve editor's values, along its left side -->
					{#if curveEditor && !playback.normalizeCurves}
						{#each curveEditorGridValues as value}
							<text x="6" y={valueToY(value, undefined) - 3} class="value-label">{formatValue(value, curveEditorGridStep)}</text>
						{/each}
					{/if}

					<!-- Where pressing in the ruler would move the playhead -->
					{#if hover?.kind === "ruler"}
						<rect x={Math.round(timeToX(hover.time))} width="1" height={RULER_HEIGHT - 1} class="ruler-hover" />
					{/if}

					<!-- The playhead -->
					<rect x={Math.round(playheadX)} y={RULER_HEIGHT - 6} width="1" height={Math.max(viewportHeight - RULER_HEIGHT + 6, 0)} class="playhead" />
					<g transform={`translate(${Math.round(playheadX) + 0.5} 0)`} class="playhead-knob" data-playhead-knob>
						<path d={knobPath(playheadLabel)} />
						<text y="13">{playheadLabel}</text>
					</g>

					{#if drag?.kind === "box" && drag.lasso}
						<polygon points={drag.lasso.map((point) => `${point.x},${point.y}`).join(" ")} class="box-selection" />
					{:else if drag?.kind === "box"}
						<rect
							x={Math.min(drag.start.x, drag.current.x) + 0.5}
							y={Math.min(drag.start.y, drag.current.y) + 0.5}
							width={Math.abs(drag.current.x - drag.start.x)}
							height={Math.abs(drag.current.y - drag.start.y)}
							class="box-selection"
						/>
					{/if}

					<!-- A rotation or scale is measured as the viewport measures one, and a grab shows what's been typed beside the pointer -->
					{#if drag?.kind === "transform"}
						{#if drag.operation === "rotate"}
							{@const overlay = rotationOverlay(drag)}
							<line x1={drag.pivot.x} y1={drag.pivot.y} x2={overlay.dashedEnd.x} y2={overlay.dashedEnd.y} class="transform-measure dashed" />
							<line x1={drag.pivot.x} y1={drag.pivot.y} x2={overlay.solidEnd.x} y2={overlay.solidEnd.y} class="transform-measure" />
							<path d={overlay.arc} class="transform-measure" />
							<text x={overlay.labelPosition.x} y={overlay.labelPosition.y} class="transform-label">{overlay.label}</text>
						{:else if drag.operation === "scale"}
							{@const overlay = scaleOverlay(drag)}
							{#if overlay.dashed}
								<line x1={drag.pivot.x} y1={drag.pivot.y} x2={overlay.boundary.x} y2={overlay.boundary.y} class="transform-measure dashed" />
							{/if}
							<line x1={overlay.boundary.x} y1={overlay.boundary.y} x2={overlay.end.x} y2={overlay.end.y} class="transform-measure" />
							<text x={overlay.labelPosition.x} y={overlay.labelPosition.y} class="transform-label">{overlay.label}</text>
						{:else if drag.typed}
							<text x={drag.last.x + 12} y={drag.last.y - 8} class="transform-typed">{drag.typed}</text>
						{/if}
					{/if}
				</svg>
			</div>
			<!-- Each document gets new scrollbars, which ends any drag of the last one's -->
			{#if verticalScrollbarShown}
				<div class="vertical-scrollbar">
					{#key activeDocumentId}
						<ScrollbarInput
							direction="Vertical"
							thumbLength={verticalScrollbar.length}
							thumbPosition={verticalScrollbar.position}
							on:trackShift={({ detail }) => scrollViewBy(true, -detail * Math.max(viewportHeight - RULER_HEIGHT, 0))}
							on:thumbPosition={({ detail }) => scrollbarThumbMoved(true, detail)}
							on:thumbDragStart={scrollbarDragStarted}
							on:thumbDragAbort={scrollbarDragAborted}
						/>
					{/key}
				</div>
			{/if}
			<div class="horizontal-scrollbar">
				{#key activeDocumentId}
					<ScrollbarInput
						direction="Horizontal"
						thumbLength={horizontalScrollbar.length}
						thumbPosition={horizontalScrollbar.position}
						on:trackShift={({ detail }) => scrollViewBy(false, -detail * tracksWidth)}
						on:thumbPosition={({ detail }) => scrollbarThumbMoved(false, detail)}
						on:thumbDragStart={scrollbarDragStarted}
						on:thumbDragAbort={scrollbarDragAborted}
					/>
				{/key}
			</div>
		</div>
	</LayoutRow>

	<!-- Placed over the clicked swatch from out here, since the scrolled rows would clip the picker -->
	<div
		class="color-picker-anchor"
		style:left={`${colorPicker.anchor.left}px`}
		style:top={`${colorPicker.anchor.top}px`}
		style:width={`${colorPicker.anchor.width}px`}
		style:height={`${colorPicker.anchor.height}px`}
	>
		<ColorPicker {...colorPickerProps} />
	</div>

	<!-- Placed at the pointer from out here too, opening down and to the right of it (or up in the window's lower half) -->
	{#if contextMenuProps}
		<div class="context-menu-anchor" style:left={`${contextMenu.x}px`} style:top={`${contextMenu.y}px`}>
			<MenuList {...contextMenuProps} />
		</div>
	{/if}
</LayoutCol>

<style lang="scss">
	.timeline-panel {
		flex: 1 1 100%;

		// Over the swatch, but letting it be clicked
		.color-picker-anchor {
			position: fixed;
			pointer-events: none;

			> * {
				pointer-events: auto;
			}

			// The picker opens rightward from the middle of the swatch's right edge
			.floating-menu {
				top: 50%;
				right: 0;
			}
		}

		.context-menu-anchor {
			position: fixed;
			width: 0;
			height: 0;
		}
		min-height: 0;

		.top-bar {
			flex: 0 0 auto;
			height: 32px;
			align-items: center;

			.channels-bar {
				flex: 0 0 auto;
				width: 412px;
				padding: 0 4px;
				box-sizing: border-box;
				align-items: center;

				.widget-span {
					flex: 1 1 100%;
				}

				.swatch {
					margin-left: 4px;
				}
			}
		}

		// A curve's color, split between the colors of all the curves it stands for
		.swatch {
			position: relative;
			flex: 0 0 auto;
			width: 8px;
			height: 12px;
			border-radius: 2px;
			overflow: hidden;
			display: flex;
			flex-direction: column;

			button {
				flex: 1 1 100%;
				min-height: 0;
				margin: 0;
				padding: 0;
				border: none;
				cursor: pointer;
			}

			&.disabled {
				outline: 1px solid var(--color-5-dullgray);
				outline-offset: -1px;

				button {
					cursor: default;
				}
			}
		}

		.top-bar {
			// Its content spans the tracks below, so the playback buttons in the middle column are centered on them
			.control-bar {
				flex: 1 1 100%;
				min-width: 0;
				padding-left: 4px;
				display: grid;
				grid-template-columns: minmax(max-content, 1fr) max-content minmax(max-content, 1fr);

				.view-group {
					justify-self: end;
					margin-right: 4px;
				}
			}
		}

		.body {
			flex: 1 1 100%;
			min-height: 0;
			position: relative;

			// Clipped rather than hidden, since the rows scroll along with the tracks, so the browser mustn't scroll them itself to show a focused widget or open menu
			.channels {
				flex: 0 0 auto;
				width: 408px;
				margin: 0 4px;
				overflow: clip;
				position: relative;

				// Offset by `top` to scroll, since a transform would become what the open menus of its widgets are placed within, rather than the window
				.channel-rows {
					position: relative;
				}

				.channel-row {
					position: relative;
					display: flex;
					align-items: flex-start;
					box-sizing: border-box;
					border-bottom: 1px solid var(--color-2-mildblack);
					padding: 0 16px 0 18px;

					// The keyframe buttons sit close against the parameter name
					> .widget-span > .icon-button.size-16 + .text-label {
						margin-left: 2px;
					}

					&.header {
						background: var(--color-2-mildblack);
						border-radius: 2px;
						border-bottom-color: transparent;
						padding-left: 4px;

						> .widget-span > .icon-label {
							position: relative;
							margin-right: 4px;
						}

						// As an Inspector section's icon does, the node's icon becomes the arrow for collapsing its rows while hovered
						&:hover > .widget-span > .icon-label:first-child {
							svg {
								visibility: hidden;
							}

							&::after {
								content: "";
								position: absolute;
								top: 4px;
								left: 4px;
								width: 8px;
								height: 8px;
								background: var(--icon-expand-collapse-arrow-hover);
								transform: rotate(90deg);
							}
						}

						&.collapsed:hover > .widget-span > .icon-label:first-child::after {
							transform: none;
						}
					}

					&.selected {
						background: var(--color-4-dimgray);
						border-radius: 2px;
					}

					> .widget-span {
						flex: 1 1 100%;
						min-width: 0;
						height: 24px;
						align-items: center;

						.text-label {
							white-space: nowrap;
							overflow: hidden;
							text-overflow: ellipsis;
						}

						.icon-button.size-16 {
							width: 12px;
							height: 20px;
						}
					}

					.swatch {
						position: absolute;
						right: 4px;
						top: 6px;
					}

					.row-resizer {
						position: absolute;
						left: 0;
						right: 0;
						bottom: -3px;
						height: 5px;
						cursor: ns-resize;
						z-index: 1;
					}
				}
			}

			// The tracks, with scrollbars along their right and bottom sides
			.tracks-area {
				flex: 1 1 100%;
				min-width: 0;
				display: grid;
				grid-template-columns: minmax(0, 1fr);
				grid-template-rows: minmax(0, 1fr) 16px;

				&.vertical-scrollbar-shown {
					grid-template-columns: minmax(0, 1fr) 16px;
				}

				.vertical-scrollbar,
				.horizontal-scrollbar {
					display: flex;
					min-width: 0;
					min-height: 0;
				}
			}

			.tracks {
				min-width: 0;
				min-height: 0;
				position: relative;
				background: var(--color-2-mildblack);
				border-radius: 2px 0 0 2px;
				overflow: hidden;
				outline: none;

				// Held over whatever the pointer passes, which would otherwise show its own cursor
				&.grabbing-strip,
				&.grabbing-strip * {
					cursor: grabbing;
				}

				&.strip-grab-cursor .strip-grip {
					cursor: grab;
				}

				svg {
					position: absolute;
					left: 0;
					top: 0;
					display: block;
				}

				.tint {
					opacity: 0.2;
					mix-blend-mode: exclusion;
				}

				.hidden-curves {
					opacity: 0.35;
				}

				.curve {
					fill: none;
					stroke-width: 1;

					// The smooth curve an integer curve rounds into its steps
					&.faint {
						opacity: 0.35;
						stroke-dasharray: 2 2;
					}

					// Where the value holds, matching the faint lines between a collapsed row's tinted spans
					&.holding {
						opacity: 0.25;
					}
				}

				.held-label {
					fill: var(--color-e-nearwhite);
					font-size: 11px;
					pointer-events: none;
				}

				// Drawn into a mask, where its thick outline cuts the lines beneath the label away around it
				.held-label-gap {
					font-size: 11px;
					stroke: black;
					stroke-width: 6;
					stroke-linejoin: round;
				}

				.curve-extension {
					fill: none;
					stroke-width: 1;
					opacity: 0.35;
				}

				// The outline fades in and out on hover over the same time as the faded handles shown by that hover (`HANDLE_FADE_TRANSITION`)
				.keyframe {
					cursor: pointer;
					stroke: var(--color-e-nearwhite);
					stroke-width: 1;
					stroke-opacity: 0;
					transition: stroke-opacity 0.1s cubic-bezier(0.65, 0, 0.35, 1);

					&.hovered {
						stroke-opacity: 1;
					}

					// A locked curve's keyframes can't be pressed, so they don't block those beneath them
					&.locked {
						pointer-events: none;
						opacity: 0.5;
					}
				}

				.keyframe-target {
					fill: transparent;
					cursor: pointer;

					&.locked {
						pointer-events: none;
					}
				}

				// A hovered keyframe's handles show faintly until it's selected
				.handle-line {
					stroke: var(--color-e-nearwhite);
					stroke-width: 1;

					// Placed automatically rather than by the user
					&.auto {
						stroke-dasharray: 2 2;
					}

					&.faded {
						opacity: 0.4;
					}
				}

				// Wider than the line it covers, so the handle is easier to grab by its line
				.handle-line-target {
					stroke: transparent;
					stroke-width: 7;
					cursor: pointer;
				}

				// A handle is a ring until it's selected, when it's filled in, and either can be grabbed anywhere within
				.handle {
					fill: none;
					stroke: var(--color-e-nearwhite);
					stroke-width: 1;
					pointer-events: visible;
					cursor: pointer;

					&.selected {
						fill: var(--color-e-nearwhite);
					}

					&.faded {
						opacity: 0.4;
						pointer-events: none;
					}
				}

				.segment-hover {
					fill: none;
					stroke-width: 3;
					opacity: 0.5;
					pointer-events: none;
				}

				// Outlining the thickened curve drawn over it
				.segment-selected {
					fill: none;
					stroke: var(--color-e-nearwhite);
					stroke-width: 4;
					pointer-events: none;
				}

				.segment-selected-curve {
					fill: none;
					stroke-width: 2;
					pointer-events: none;
				}

				.segment-selected-bar {
					fill: var(--color-e-nearwhite);
					pointer-events: none;
				}

				.value-grid {
					stroke: var(--color-3-darkgray);
					stroke-width: 1;
				}

				.value-label {
					fill: var(--color-8-uppergray);
					font-size: 11px;
					pointer-events: none;
				}

				.out-of-range {
					fill: var(--color-1-nearblack);
					opacity: 0.5;
					pointer-events: none;
				}

				.range-line {
					fill: var(--color-5-dullgray);
					pointer-events: none;
				}

				.range-flag {
					fill: var(--color-e-nearwhite);
					pointer-events: none;
				}

				.range-grip {
					fill: transparent;
					cursor: col-resize;
				}

				.strip-grip {
					fill: transparent;
				}

				.ruler {
					fill: var(--color-2-mildblack);
				}

				.ruler-line {
					fill: var(--color-5-dullgray);
					pointer-events: none;
				}

				.ruler-hover {
					fill: var(--color-e-nearwhite);
					opacity: 0.5;
					pointer-events: none;
				}

				.ruler-label {
					fill: var(--color-8-uppergray);
					font-size: 12px;
					pointer-events: none;
				}

				.playhead {
					fill: var(--color-e-nearwhite);
					pointer-events: none;
				}

				// Over the grips of the range's ends, which it keeps from being pressed where it covers them
				.playhead-knob {
					path {
						fill: var(--color-e-nearwhite);
					}

					text {
						fill: var(--color-2-mildblack);
						font-size: 12px;
						text-anchor: middle;
						pointer-events: none;
					}
				}

				// The same blue as box selection in the viewport and graph, kept in sync with `COLOR_OVERLAY_BLUE` in the backend's consts.rs
				.box-selection {
					fill: rgba(0, 168, 255, 0.05);
					stroke: #00a8ff;
					stroke-width: 1;
					pointer-events: none;
				}

				// The viewport's measurement lines and labels, in the blue kept in sync with `COLOR_OVERLAY_BLUE` in the backend's consts.rs
				.transform-measure {
					fill: none;
					stroke: #00a8ff;
					stroke-width: 1;
					pointer-events: none;

					&.dashed {
						stroke-dasharray: 2 2;
						stroke-dashoffset: 0.5;
					}
				}

				.transform-label {
					fill: #00a8ff;
					font-size: 12px;
					text-anchor: middle;
					dominant-baseline: middle;
					pointer-events: none;
				}

				.transform-typed {
					fill: var(--color-e-nearwhite);
					font-size: 12px;
					pointer-events: none;
				}
			}
		}
	}
</style>
