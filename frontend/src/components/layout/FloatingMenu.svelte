<script lang="ts" context="module">
	/// Prevents the escape key from closing the parent floating menu of the given element.
	/// This works by momentarily setting the `data-escape-does-not-close` attribute on the parent floating menu element.
	/// After checking for the Escape key, it checks (in one `setTimeout`) for the attribute and ignores the key if it's present.
	/// Then after two calls of `setTimeout`, we can safely remove the attribute here.
	export function preventEscapeClosingParentFloatingMenu(element: HTMLElement) {
		const floatingMenuParent = element.closest("[data-floating-menu-content]") || undefined;
		if (floatingMenuParent instanceof HTMLElement) {
			floatingMenuParent.setAttribute("data-escape-does-not-close", "");
			setTimeout(() => {
				setTimeout(() => {
					floatingMenuParent.removeAttribute("data-escape-does-not-close");
				}, 0);
			}, 0);
		}
	}
</script>

<script lang="ts">
	import { getContext, onMount, onDestroy, afterUpdate, createEventDispatcher, tick } from "svelte";
	import LayoutCol from "/src/components/layout/LayoutCol.svelte";
	import { onFloatingMenuOpenChange } from "/src/utility-functions/input";
	import { APPROACH_MOVES, isApproachingMenu } from "/src/utility-functions/menu-approach";
	import { browserVersion } from "/src/utility-functions/platform";
	import type { EditorWrapper, MenuDirection } from "/wrapper/pkg/graphite_wasm_wrapper";

	const BUTTON_LEFT = 0;
	const POINTER_STRAY_DISTANCE = 100;

	const dispatch = createEventDispatcher<{ open: boolean; naturalWidth: number }>();

	let className = "";
	export { className as class };
	export let classes: Record<string, boolean> = {};
	let styleName = "";
	export { styleName as style };
	export let styles: Record<string, string | number | undefined> = {};
	export let open: boolean;
	export let type: "Popover" | "Tooltip" | "Dropdown" | "Dialog" | "Cursor";
	export let direction: MenuDirection = "Bottom";
	export let windowEdgeMargin = 6;
	export let scrollableY = false;
	export let minWidth = 0;
	export let escapeCloses = true;
	export let strayCloses = true;
	// Whether pressing on the canvas closes the menu, like pressing anywhere else outside it does
	export let canvasPressCloses = true;
	// Whether a popover points at what it's anchored to with a tail, which it leaves room for
	export let tail = true;
	// Whether a menu opening up or down lines up with the start of what it's anchored to, as a dropdown does by default, or centers on it
	export let alignment: "Start" | "Center" | undefined = undefined;
	// The space from what the menu is anchored to, in place of the room its type leaves for a tail or the pointer
	export let gap: number | undefined = undefined;
	// Whether a scrolling menu opening downward slides up to fit above the window's bottom, as a context menu at the pointer does, rather than ending at the bottom and scrolling
	export let slidesToFit = false;
	// The tallest a scrolling menu grows before it scrolls, where that's less than the room the window leaves
	export let maxHeight: number | undefined = undefined;
	// The highest place in the window that a menu opening to the side can reach, in place of the window's top edge
	export let highestTop: number | undefined = undefined;
	// How long the pointer has to stay on a neighboring spawner before its menu takes over from this one, in milliseconds.
	// This applies only where the pointer may be crossing the neighbor on a diagonal path into this menu.
	export let hoverTransferDelay = 0;

	const editor = getContext<EditorWrapper>("editor");
	const menuId = String(Math.random()).substring(2);

	let tailElement: HTMLDivElement | undefined;
	let self: HTMLDivElement | undefined;
	let floatingMenuContainer: HTMLDivElement | undefined;
	let floatingMenuContent: LayoutCol | undefined;

	// The resize observer is attached to the floating menu container, which is the zero-height div of the width of the parent element's floating menu spawner.
	// Since CSS doesn't let us make the floating menu (with `position: fixed`) have a 100% width of this container, we need to use JS to observe its size and
	// tell the floating menu content to use it as a min-width so the floating menu is at least the width of the parent element's floating menu spawner.
	// This is the opposite concern of the natural width measurement system, which gets the natural width of the floating menu content in order for the
	// spawner widget to optionally set its min-size to the floating menu's natural width.
	const containerResizeObserver = new ResizeObserver((entries: ResizeObserverEntry[]) => {
		resizeObserverCallback(entries);
	});

	// The menu is placed again when its content resizes while open, since a change within the slot doesn't fire `afterUpdate()`
	const contentResizeObserver = new ResizeObserver(() => {
		if (!measuringOngoingGuard) positionAndStyleFloatingMenu();
	});

	let dialogResizeObserver: ResizeObserver | undefined;
	let wasOpen = open;
	let measuringOngoing = false;
	let measuringOngoingGuard = false;
	// Spans the whole measurement, including the waits before the guard is raised, so calls can't overlap
	let measurementInProgress = false;
	let measureAgainAfterwards = false;
	let minWidthParentWidth = 0;
	let pointerStillDown = false;
	// The neighboring spawner being hovered until its delay is up
	let pendingTransfer: { spawner: HTMLElement; timer: ReturnType<typeof setTimeout> } | undefined = undefined;
	// The pointer's latest positions, oldest first
	let recentPointerPositions: { x: number; y: number }[] = [];
	// Where a menu that slides to fit settled as it opened
	let slidTop: number | undefined = undefined;

	$: watchOpenChange(open);

	$: onFloatingMenuOpenChange(menuId, open && type !== "Tooltip" && type !== "Cursor", editor);

	$: minWidthStyleValue = measuringOngoing ? "0" : `${Math.max(minWidth, minWidthParentWidth)}px`;
	$: displayTail = open && type === "Popover" && tail;
	$: startAligned = (alignment || (type === "Dropdown" ? "Start" : "Center")) === "Start";
	$: displayContainer = open || measuringOngoing;
	$: extraClasses = Object.entries(classes)
		.flatMap(([className, stateName]) => (stateName ? [className] : []))
		.join(" ");
	$: extraStyles = Object.entries(styles)
		.flatMap((styleAndValue) => (styleAndValue[1] !== undefined ? [`${styleAndValue[0]}: ${styleAndValue[1]};`] : []))
		.join(" ");

	// Called only when `open` is changed from outside this component
	async function watchOpenChange(isOpen: boolean) {
		setSafariScrollableOverflow(isOpen);

		// Switching from closed to open
		if (isOpen && !wasOpen) {
			// Close floating menu if pointer strays far enough away
			window.addEventListener("pointermove", pointerMoveHandler);
			// Close floating menu if esc is pressed
			window.addEventListener("keydown", keyDownHandler);
			// Close floating menu if pointer is outside (but within stray distance)
			window.addEventListener("pointerdown", pointerDownHandler);
			// Cancel the subsequent click event to prevent the floating menu from reopening if the floating menu's button is the click event target
			window.addEventListener("pointerup", pointerUpHandler);

			// Floating menu min-width resize observer

			await tick();

			// Start a new observation of the now-open floating menu
			if (floatingMenuContainer) {
				containerResizeObserver.disconnect();
				containerResizeObserver.observe(floatingMenuContainer);
			}
			const floatingMenuContentDiv = floatingMenuContent?.div?.();
			if (floatingMenuContentDiv) {
				contentResizeObserver.disconnect();
				contentResizeObserver.observe(floatingMenuContentDiv);
			}
		}

		// Switching from open to closed
		if (!isOpen && wasOpen) {
			slidTop = undefined;
			recentPointerPositions = [];
			cancelPendingTransfer();

			// Clean up observation of the now-closed floating menu
			containerResizeObserver.disconnect();
			contentResizeObserver.disconnect();

			window.removeEventListener("pointermove", pointerMoveHandler);
			window.removeEventListener("keydown", keyDownHandler);
			window.removeEventListener("pointerdown", pointerDownHandler);
			// The `pointerup` event is removed in `pointerMoveHandler()` and `pointerDownHandler()`
		}

		// Now that we're done reading the old state, update it to the current state for next time
		wasOpen = isOpen;
	}

	// Mitigate a Safari rendering bug which clips the floating menu extending beyond a scrollable container. The bug is possibly related to
	// <https://bugs.webkit.org/show_bug.cgi?id=160953>, but in our case it happens when `overflow` of a parent is `auto` rather than `hidden`.
	// The issue exists when the container is set to `overflow: auto` but fine when `overflow: hidden`. So this workaround temporarily sets
	// the scrollable container to `overflow: hidden`, thus removing the scrollbars and ability to scroll until the floating menu is closed.
	function setSafariScrollableOverflow(hidden: boolean) {
		if (!browserVersion().toLowerCase().includes("safari")) return;
		const scrollable = self?.closest("[data-scrollable-x], [data-scrollable-y]");
		if (scrollable instanceof HTMLElement) scrollable.style.overflow = hidden ? "hidden" : "";
	}

	onMount(() => {
		// Measure the content and round up its width and height to the nearest even integer.
		// This solves antialiasing issues when the content isn't cleanly divisible by 2 and gets translated by (-50%, -50%) causing all its content to be blurry.
		const floatingMenuContentDiv = floatingMenuContent?.div?.();
		if (type === "Dialog" && floatingMenuContentDiv) {
			dialogResizeObserver = new ResizeObserver((entries) => {
				entries.forEach((entry) => {
					const existingWidth = Number(floatingMenuContentDiv.style.getPropertyValue("--even-integer-subpixel-expansion-x"));
					const existingHeight = Number(floatingMenuContentDiv.style.getPropertyValue("--even-integer-subpixel-expansion-y"));

					let { width, height } = entry.contentRect;
					width -= existingWidth;
					height -= existingHeight;

					let targetWidth = Math.ceil(width);
					if (targetWidth % 2 === 1) targetWidth += 1;
					let targetHeight = Math.ceil(height);
					if (targetHeight % 2 === 1) targetHeight += 1;

					// We have to set the style properties directly because attempting to do it through a Svelte bound property results in `afterUpdate()` being triggered
					floatingMenuContentDiv.style.setProperty("--even-integer-subpixel-expansion-x", `${targetWidth - width}`);
					floatingMenuContentDiv.style.setProperty("--even-integer-subpixel-expansion-y", `${targetHeight - height}`);
				});
			});
			dialogResizeObserver.observe(floatingMenuContentDiv);
		}

		// A menu created open never sees `open` change to start watching its content
		if (open && floatingMenuContentDiv) contentResizeObserver.observe(floatingMenuContentDiv);
	});

	onDestroy(() => {
		onFloatingMenuOpenChange(menuId, false, editor);
		cancelPendingTransfer();
		containerResizeObserver.disconnect();
		contentResizeObserver.disconnect();
		dialogResizeObserver?.disconnect();
		window.removeEventListener("pointermove", pointerMoveHandler);
		window.removeEventListener("keydown", keyDownHandler);
		window.removeEventListener("pointerdown", pointerDownHandler);
		window.removeEventListener("pointerup", pointerUpHandler);
		window.removeEventListener("click", clickHandlerCapture, true);

		// Revert Safari overflow workaround if the menu was open when destroyed
		if (open) setSafariScrollableOverflow(false);
	});

	afterUpdate(() => {
		// Gets the client bounds of the elements and apply relevant styles to them.
		// TODO: Use DOM attribute bindings more whilst not causing recursive updates. Turning measuring on and off both causes the component to change,
		// TODO: which causes the `afterUpdate()` Svelte event to fire extraneous times (hurting performance and sometimes causing an infinite loop).
		if (!measuringOngoingGuard) positionAndStyleFloatingMenu();
	});

	function resizeObserverCallback(entries: ResizeObserverEntry[]) {
		minWidthParentWidth = entries[0].contentRect.width;
	}

	function positionAndStyleFloatingMenu() {
		if (type === "Cursor") return;

		const floatingMenuContentDiv = floatingMenuContent?.div?.();
		if (!self || !floatingMenuContainer || !floatingMenuContent || !floatingMenuContentDiv) return;

		// A menu opening up or down is pinned to a window side only while it would cross that side, so it's measured unpinned, letting it go once it fits again
		if (direction === "Top" || direction === "Bottom") {
			floatingMenuContainer.style.setProperty("--content-left", "initial");
			floatingMenuContainer.style.setProperty("--content-right", "initial");
		}

		const windowBounds = document.documentElement.getBoundingClientRect();
		const floatingMenuBounds = self.getBoundingClientRect();
		const floatingMenuContainerBounds = floatingMenuContainer.getBoundingClientRect();
		const floatingMenuContentBounds = floatingMenuContentDiv.getBoundingClientRect();

		const overflowingLeft = floatingMenuContentBounds.left - windowEdgeMargin <= windowBounds.left;
		const overflowingRight = floatingMenuContentBounds.right + windowEdgeMargin >= windowBounds.right;
		const sideMenuTopEdge = highestTop === undefined ? windowEdgeMargin : highestTop;
		const topEdge = direction === "Left" || direction === "Right" ? sideMenuTopEdge : windowEdgeMargin;
		const overflowingTop = floatingMenuContentBounds.top - topEdge <= windowBounds.top;
		const overflowingBottom = floatingMenuContentBounds.bottom + windowEdgeMargin >= windowBounds.bottom;

		// TODO: Make this work for all types. This is currently limited to tooltips because they're inherently small and transient.
		// TODO: But on popovers and dropdowns, it's a bit harder to do this right. First we check if it's overflowing and flip the direction to avoid the overflow.
		// TODO: But once it's flipped, if the position moves and the menu would no longer be overflowing, we're still flipped and thus unable to automatically notice the need to flip back.
		// TODO: So as a result, once flipped, it stays flipped forever even if the menu spawner element is moved back away from the edge of the window.
		if (type === "Tooltip") {
			// Flip direction if overflowing the edge of the window
			if (direction === "Top" && overflowingTop) direction = "Bottom";
			else if (direction === "Bottom" && overflowingBottom) direction = "Top";
			else if (direction === "Left" && overflowingLeft) direction = "Right";
			else if (direction === "Right" && overflowingRight) direction = "Left";
		}

		// These are set imperatively, not through reactive Svelte style bindings, because that would cause `afterUpdate()` to call this function recursively forever.
		// CSS custom properties on the container are used instead of direct `.style` on the content because Svelte's `set_style` can replace the content's entire
		// inline style when its managed `style` attribute updates, which would wipe out any manually-set properties like `top` and `left`.
		// We set each property to `initial` rather than removing it, because CSS custom properties inherit, so a submenu nested inside a parent floating menu would
		// otherwise pick up the parent's positioning values. Setting to `initial` makes `var()` fall back to its default on this element regardless of inheritance.
		floatingMenuContainer.style.setProperty("--content-top", "initial");
		floatingMenuContainer.style.setProperty("--content-bottom", "initial");
		floatingMenuContainer.style.setProperty("--content-left", "initial");
		floatingMenuContainer.style.setProperty("--content-right", "initial");
		floatingMenuContainer.style.setProperty("--content-border-top-left-radius", "initial");
		floatingMenuContainer.style.setProperty("--content-border-top-right-radius", "initial");
		floatingMenuContainer.style.setProperty("--content-border-bottom-left-radius", "initial");
		floatingMenuContainer.style.setProperty("--content-border-bottom-right-radius", "initial");
		floatingMenuContainer.style.setProperty("--content-max-height", "initial");

		const inParentFloatingMenu = Boolean(floatingMenuContainer.closest("[data-floating-menu-content]"));
		const noPosition = Boolean(floatingMenuContainer.closest("[data-floating-menu-no-position]"));

		let offset = 0;
		if (type === "Popover" && tail) offset = 10;
		if (type === "Tooltip") offset = direction === "Bottom" ? 20 : 10;
		if (gap !== undefined) offset = gap;

		if (!inParentFloatingMenu && !noPosition) {
			if (direction === "Bottom") floatingMenuContainer.style.setProperty("--content-top", `${offset + floatingMenuBounds.y}px`);
			if (direction === "Top") floatingMenuContainer.style.setProperty("--content-bottom", `${offset + (windowBounds.height - floatingMenuBounds.y)}px`);
			if (direction === "Right") floatingMenuContainer.style.setProperty("--content-left", `${offset + floatingMenuBounds.x}px`);
			if (direction === "Left") floatingMenuContainer.style.setProperty("--content-right", `${offset + (windowBounds.width - floatingMenuBounds.x)}px`);

			if (tailElement && direction === "Bottom") tailElement.style.top = `${floatingMenuBounds.y}px`;
			if (tailElement && direction === "Top") tailElement.style.bottom = `${windowBounds.height - floatingMenuBounds.y}px`;
			if (tailElement && direction === "Right") tailElement.style.left = `${floatingMenuBounds.x}px`;
			if (tailElement && direction === "Left") tailElement.style.right = `${windowBounds.width - floatingMenuBounds.x}px`;

			// A scrolling menu ends at the window's edge, scrolling what doesn't fit rather than running off the top or bottom
			if (scrollableY) {
				let top = direction === "Bottom" ? offset + floatingMenuBounds.y : topEdge;
				const bottom = direction === "Top" ? floatingMenuBounds.y - offset : windowBounds.height - windowEdgeMargin;

				// One that slides to fit is raised as it opens until it ends above the window's bottom, then holds that top while its content changes size
				if (slidesToFit && direction === "Bottom") {
					if (slidTop === undefined) {
						floatingMenuContainer.style.setProperty("--content-max-height", `${heightLimit(bottom - windowEdgeMargin)}px`);
						const height = floatingMenuContentDiv.getBoundingClientRect().height;
						slidTop = Math.max(windowEdgeMargin, Math.min(top, bottom - height));
					}
					top = slidTop;
					floatingMenuContainer.style.setProperty("--content-top", `${top}px`);
				}

				floatingMenuContainer.style.setProperty("--content-max-height", `${heightLimit(Math.max(bottom - top, 0))}px`);
			}
		}

		if (inParentFloatingMenu && (direction === "TopRight" || direction === "TopLeft")) positionSubmenu(floatingMenuContainer, floatingMenuContentDiv, windowBounds);

		type Edge = "Top" | "Bottom" | "Left" | "Right";
		let zeroedBorderVertical: Edge | undefined;
		let zeroedBorderHorizontal: Edge | undefined;

		if (direction === "Top" || direction === "Bottom") {
			zeroedBorderVertical = direction === "Top" ? "Bottom" : "Top";

			if (overflowingLeft) {
				floatingMenuContainer.style.setProperty("--content-left", `${windowEdgeMargin}px`);
				if (windowBounds.left + floatingMenuContainerBounds.left === 12) zeroedBorderHorizontal = "Left";
			}
			if (overflowingRight) {
				floatingMenuContainer.style.setProperty("--content-right", `${windowEdgeMargin}px`);
				if (windowBounds.right - floatingMenuContainerBounds.right === 12) zeroedBorderHorizontal = "Right";
			}
		}
		if (direction === "Left" || direction === "Right") {
			zeroedBorderHorizontal = direction === "Left" ? "Right" : "Left";

			if (overflowingTop) {
				floatingMenuContainer.style.setProperty("--content-top", `${topEdge}px`);
				if (windowBounds.top + floatingMenuContainerBounds.top === 12) zeroedBorderVertical = "Top";
			}
			if (overflowingBottom) {
				floatingMenuContainer.style.setProperty("--content-bottom", `${windowEdgeMargin}px`);
				if (windowBounds.bottom - floatingMenuContainerBounds.bottom === 12) zeroedBorderVertical = "Bottom";
			}
		}

		// Remove the rounded corner from the content where the tail perfectly meets the corner
		if (displayTail && windowEdgeMargin === 6 && zeroedBorderVertical && zeroedBorderHorizontal) {
			switch (`${zeroedBorderVertical}${zeroedBorderHorizontal}`) {
				case "TopLeft":
					floatingMenuContainer.style.setProperty("--content-border-top-left-radius", "0");
					break;
				case "TopRight":
					floatingMenuContainer.style.setProperty("--content-border-top-right-radius", "0");
					break;
				case "BottomLeft":
					floatingMenuContainer.style.setProperty("--content-border-bottom-left-radius", "0");
					break;
				case "BottomRight":
					floatingMenuContainer.style.setProperty("--content-border-bottom-right-radius", "0");
					break;
				default:
					break;
			}
		}
	}

	// A submenu opens beside its entry toward the side its parent menu opened to, or the other side if only that one has room for it, or else
	// whichever side has more room, against the window's edge. It's kept within the window's top and bottom, scrolling what doesn't fit.
	function positionSubmenu(container: HTMLDivElement, content: HTMLDivElement, windowBounds: DOMRect) {
		const entryElement = self?.parentElement;
		if (!entryElement) return;

		// Measured where it naturally opens, to the right of its entry, now that any earlier placement is undone
		const entry = entryElement.getBoundingClientRect();
		const natural = content.getBoundingClientRect();

		const roomLeft = entry.left - windowEdgeMargin;
		const roomRight = windowBounds.width - windowEdgeMargin - entry.right;
		const parentSide = entryElement.closest("[data-submenus-open]")?.getAttribute("data-submenus-open");
		const prefersLeft = parentSide ? parentSide === "Left" : direction === "TopLeft";
		const [preferredRoom, otherRoom] = prefersLeft ? [roomLeft, roomRight] : [roomRight, roomLeft];
		const switchesSide = natural.width > preferredRoom && (natural.width <= otherRoom || otherRoom > preferredRoom);
		const opensLeft = prefersLeft !== switchesSide;
		container.setAttribute("data-submenus-open", opensLeft ? "Left" : "Right");

		const fits = natural.width <= (opensLeft ? roomLeft : roomRight);
		if (opensLeft && fits) container.style.setProperty("--content-right", `${windowBounds.width - entry.left}px`);
		else if (opensLeft) container.style.setProperty("--content-left", `${windowEdgeMargin}px`);
		else if (!fits) container.style.setProperty("--content-right", `${windowEdgeMargin}px`);

		const scrollingHeight = heightLimit(windowBounds.height - 2 * windowEdgeMargin);
		const height = scrollableY ? Math.min(natural.height, scrollingHeight) : natural.height;
		const top = Math.max(windowEdgeMargin, Math.min(natural.top, windowBounds.height - windowEdgeMargin - height));
		if (top !== natural.top) container.style.setProperty("--content-top", `${top}px`);
		if (scrollableY) container.style.setProperty("--content-max-height", `${scrollingHeight}px`);
	}

	// The room the window leaves for a scrolling menu, held to the menu's own maximum height
	function heightLimit(room: number): number {
		return maxHeight === undefined ? room : Math.min(room, maxHeight);
	}

	export function div(): HTMLDivElement | undefined {
		return self;
	}

	// To be called by the parent component. Measures the actual width of the floating menu content element and returns it in a promise.
	export async function measureAndEmitNaturalWidth() {
		// Content that changes during a measurement gets measured again once it's done
		if (measurementInProgress) {
			measureAgainAfterwards = true;
			return;
		}
		measurementInProgress = true;

		// Wait for the changed content which fired the `afterUpdate()` Svelte event to be put into the DOM
		await tick();

		// Wait until all fonts have been loaded and rendered so measurements of content involving text are accurate
		await document.fonts.ready;

		// Make the component show itself with 0 min-width so it can be measured, and wait until the values have been updated to the DOM
		measuringOngoing = true;
		measuringOngoingGuard = true;
		await tick();

		// Measure the width of the floating menu content element, if it's currently visible
		// The result will be `undefined` if the menu is invisible, perhaps because an ancestor component is hidden with a falsy Svelte template if condition
		const naturalWidth: number | undefined = floatingMenuContent?.div?.()?.clientWidth;

		// Turn off measuring mode for the component, which triggers another call to the `afterUpdate()` Svelte event, so we can turn off the protection after that has happened
		measuringOngoing = false;
		await tick();
		measuringOngoingGuard = false;
		measurementInProgress = false;

		// Notify the parent about the measured natural width
		if (naturalWidth !== undefined && naturalWidth >= 0) {
			dispatch("naturalWidth", naturalWidth);
		}

		if (measureAgainAfterwards) {
			measureAgainAfterwards = false;
			measureAndEmitNaturalWidth();
		}
	}

	function pointerMoveHandler(e: PointerEvent) {
		// The element being hovered over, which may be an icon's SVG
		const target = e.target instanceof Element ? e.target : undefined;

		// Get the spawner element (that which is clicked to spawn this floating menu)
		// Assumes the spawner is a sibling of this FloatingMenu component
		const ownSpawner: HTMLElement | undefined = self?.parentElement?.querySelector(":scope > [data-floating-menu-spawner]") || undefined;
		// Get the spawner element containing whatever element the user is hovering over now, if there is one
		const targetSpawner: HTMLElement | undefined = target?.closest?.("[data-floating-menu-spawner]") || undefined;

		if (hoverTransferDelay > 0) recentPointerPositions = [...recentPointerPositions.slice(-APPROACH_MOVES), { x: e.clientX, y: e.clientY }];

		// HOVER TRANSFER
		// Transfer from this open floating menu to a sibling floating menu if the pointer hovers to a valid neighboring floating menu spawner
		if (pendingTransfer && pendingTransfer.spawner !== targetSpawner) cancelPendingTransfer();
		if (strayCloses) hoverTransfer(self, ownSpawner, targetSpawner);

		// POINTER STRAY
		// Close the floating menu if the pointer has strayed far enough from its bounds (and it's not hovering over its own spawner)
		const notHoveringOverOwnSpawner = ownSpawner !== targetSpawner;
		if (strayCloses && !contains("data-stray-does-not-close") && notHoveringOverOwnSpawner && isPointerEventOutsideFloatingMenu(e, POINTER_STRAY_DISTANCE)) {
			dispatch("open", false);
		}

		// Clean up any messes from lost pointerup events
		const BUTTONS_LEFT = 0b0000_0001;
		const eventIncludesLmb = Boolean(e.buttons & BUTTONS_LEFT);
		if (!open && !eventIncludesLmb) {
			pointerStillDown = false;
			window.removeEventListener("pointerup", pointerUpHandler);
		}
	}

	function hoverTransfer(self: HTMLDivElement | undefined, ownSpawner: HTMLElement | undefined, targetSpawner: HTMLElement | undefined) {
		// Algorithm pseudo-code to detect and transfer to hover-transferrable floating menu spawners
		// Accompanying diagram: <https://files.keavon.com/-/SpringgreenKnownXantus/capture.png>
		//
		// Check our own parent for descendant spawners
		// Filter out ourself and our children
		// Filter out all with a different distance than our own distance from the currently-being-checked parent
		// How many left?
		//     None -> go up a level and repeat
		//     Some -> is one of them the target?
		//         Yes -> click it and terminate
		//         No -> do nothing and terminate

		// Helper function that gets used below
		const getDepthFromAncestor = (item: Element, ancestor: Element): number | undefined => {
			let depth = 1;

			let parent = item.parentElement || undefined;
			while (parent) {
				if (parent === ancestor) return depth;

				parent = parent.parentElement || undefined;
				depth += 1;
			}

			return undefined;
		};

		// A list of all the descendant spawners: the spawner for this floating menu plus any spawners belonging to widgets inside this floating menu
		const ownDescendantMenuSpawners = Array.from(self?.parentElement?.querySelectorAll("[data-floating-menu-spawner]") || []);

		// Start with the parent of the spawner for this floating menu and keep widening the search for any other valid spawners that are hover-transferrable
		let currentAncestor = (targetSpawner && ownSpawner?.parentElement) || undefined;
		while (currentAncestor) {
			// If the current ancestor blocks hover transfer, stop searching
			if (currentAncestor.hasAttribute("data-block-hover-transfer")) break;

			const ownSpawnerDepthFromCurrentAncestor = ownSpawner && getDepthFromAncestor(ownSpawner, currentAncestor);
			const currentAncestor2 = currentAncestor; // This duplicate variable avoids an ESLint warning

			// Get the list of descendant spawners and filter out invalid possibilities for spawners that are hover-transferrable
			const listOfDescendantSpawners = Array.from(currentAncestor?.querySelectorAll("[data-floating-menu-spawner]") || []);
			const filteredListOfDescendantSpawners = listOfDescendantSpawners.filter((item: Element): boolean => {
				// Filter away ourself and our descendants
				const notOurself = !ownDescendantMenuSpawners.includes(item);
				// And filter away unequal depths from the current ancestor
				const notUnequalDepths = notOurself && getDepthFromAncestor(item, currentAncestor2) === ownSpawnerDepthFromCurrentAncestor;
				// And filter away descendants that explicitly disable hover transfer
				return notUnequalDepths && !(item instanceof HTMLElement && item.hasAttribute("data-block-hover-transfer"));
			});

			// If none were found, widen the search by a level and keep trying (or stop looping if the root was reached)
			if (filteredListOfDescendantSpawners.length === 0) {
				currentAncestor = currentAncestor?.parentElement || undefined;
			}
			// Stop after the first non-empty set was found
			else {
				const foundTarget = filteredListOfDescendantSpawners.find((item: Element): boolean => item === targetSpawner);
				// If the currently hovered spawner is one of the found valid hover-transferrable spawners, swap to it by clicking on it
				const menu = floatingMenuContent?.div()?.getBoundingClientRect();
				const waits = hoverTransferDelay > 0 && ownSpawner && menu && isApproachingMenu(recentPointerPositions, ownSpawner.getBoundingClientRect(), menu, direction);
				if (foundTarget instanceof HTMLElement && !waits) transferTo(foundTarget);
				else if (foundTarget instanceof HTMLElement && !pendingTransfer) {
					pendingTransfer = { spawner: foundTarget, timer: setTimeout(() => transferTo(foundTarget), hoverTransferDelay) };
				}

				// In either case, we are done searching
				break;
			}
		}
	}

	function transferTo(spawner: HTMLElement) {
		cancelPendingTransfer();
		dispatch("open", false);
		spawner.click();
	}

	function cancelPendingTransfer() {
		clearTimeout(pendingTransfer?.timer);
		pendingTransfer = undefined;
	}

	function keyDownHandler(e: KeyboardEvent) {
		if (escapeCloses && e.key === "Escape") {
			setTimeout(() => {
				if (!floatingMenuContainer?.querySelector("[data-floating-menu-content][data-escape-does-not-close]")) {
					dispatch("open", false);
				}
			}, 0);

			// Find the parent floating menu and prevent it from also closing with the escape key when this floating menu does
			if (self) preventEscapeClosingParentFloatingMenu(self);
		}
	}

	// Whether a menu nested within this one has the attribute, since this one closing would close it too
	function contains(attribute: string): boolean {
		return Boolean(floatingMenuContainer?.querySelector(`[data-floating-menu-content][${attribute}]`));
	}

	function pointerDownHandler(e: PointerEvent) {
		// A click on the neighbor being hovered goes to its menu without waiting
		if (pendingTransfer && e.button === BUTTON_LEFT && e.target instanceof Node && pendingTransfer.spawner.contains(e.target)) {
			transferTo(pendingTransfer.spawner);
			return;
		}

		const onCanvas = e.target instanceof Element && e.target.closest("[data-viewport], [data-viewport-container], [data-node-graph]");
		if (onCanvas && (!canvasPressCloses || contains("data-canvas-press-does-not-close"))) return;

		// Close the floating menu if the pointer clicked outside the floating menu (but within stray distance)
		if (isPointerEventOutsideFloatingMenu(e)) {
			dispatch("open", false);

			// Track if the left pointer button is now down so its later click event can be canceled
			const eventIsForLmb = e.button === BUTTON_LEFT;
			if (eventIsForLmb) pointerStillDown = true;
		}
	}

	function pointerUpHandler(e: PointerEvent) {
		const eventIsForLmb = e.button === BUTTON_LEFT;
		if (pointerStillDown && eventIsForLmb) {
			// Clean up self
			pointerStillDown = false;
			window.removeEventListener("pointerup", pointerUpHandler);
			// Prevent the click event from firing, which would normally occur right after this pointerup event
			window.addEventListener("click", clickHandlerCapture, true);
		}
	}

	function clickHandlerCapture(e: MouseEvent) {
		// Stop the click event from reopening this floating menu if the click event targets the floating menu's button
		e.stopPropagation();
		// Clean up self
		window.removeEventListener("click", clickHandlerCapture, true);
	}

	function isPointerEventOutsideFloatingMenu(e: PointerEvent, extraDistanceAllowed = 0): boolean {
		// Consider all child menus as well as the top-level one
		const allContainedFloatingMenus = [...(self?.querySelectorAll("[data-floating-menu-content]") || [])];

		return !allContainedFloatingMenus.find((element) => !isPointerEventOutsideMenuElement(e, element, extraDistanceAllowed));
	}

	function isPointerEventOutsideMenuElement(e: PointerEvent, element: Element, extraDistanceAllowed = 0): boolean {
		const floatingMenuBounds = element.getBoundingClientRect();

		if (floatingMenuBounds.left - e.clientX >= extraDistanceAllowed) return true;
		if (e.clientX - floatingMenuBounds.right >= extraDistanceAllowed) return true;
		if (floatingMenuBounds.top - e.clientY >= extraDistanceAllowed) return true;
		if (e.clientY - floatingMenuBounds.bottom >= extraDistanceAllowed) return true;

		return false;
	}
</script>

<div
	class={`floating-menu ${className} ${extraClasses}`.trim()}
	class:top={direction === "Top"}
	class:bottom={direction === "Bottom"}
	class:left={direction === "Left"}
	class:right={direction === "Right"}
	class:top-left={direction === "TopLeft"}
	class:top-right={direction === "TopRight"}
	class:bottom-left={direction === "BottomLeft"}
	class:bottom-right={direction === "BottomRight"}
	class:center={direction === "Center"}
	class:popover={type === "Popover"}
	class:tooltip={type === "Tooltip"}
	class:dropdown={type === "Dropdown"}
	class:dialog={type === "Dialog"}
	class:cursor={type === "Cursor"}
	class:no-tail={!tail}
	class:start-aligned={startAligned}
	style={`${styleName} ${extraStyles}`.trim() || undefined}
	bind:this={self}
	{...$$restProps}
>
	{#if displayTail}
		<div class="tail" bind:this={tailElement}></div>
	{/if}
	{#if displayContainer}
		<div class="floating-menu-container" bind:this={floatingMenuContainer} on:wheel|stopPropagation>
			<LayoutCol
				class="floating-menu-content"
				styles={{ "min-width": minWidthStyleValue }}
				{scrollableY}
				bind:this={floatingMenuContent}
				data-floating-menu-content
				data-stray-does-not-close={strayCloses ? undefined : ""}
				data-canvas-press-does-not-close={canvasPressCloses ? undefined : ""}
			>
				<slot />
			</LayoutCol>
		</div>
	{/if}
</div>

<style lang="scss">
	.floating-menu {
		position: absolute;
		width: 0;
		height: 0;
		display: flex;
		// Floating menus begin at a z-index of 1000
		z-index: 1000;
		--floating-menu-content-offset: 0;

		.tail {
			// Put the tail above the floating menu's shadow
			z-index: 10;
			// Draw over the application without being clipped by the containing panel's `overflow: hidden`
			position: fixed;

			&,
			&::before {
				width: 0;
				height: 0;
				border-style: solid;
			}

			&::before {
				content: "";
				position: absolute;
			}
		}

		.floating-menu-container {
			display: flex;

			.floating-menu-content {
				background: var(--color-2-mildblack);
				box-shadow: rgb(from var(--color-0-black) r g b / 0.5) 0 2px 4px;
				border: 1px solid var(--color-3-darkgray);
				border-radius: 4px;
				border-top-left-radius: var(--content-border-top-left-radius, 4px);
				border-top-right-radius: var(--content-border-top-right-radius, 4px);
				border-bottom-left-radius: var(--content-border-bottom-left-radius, 4px);
				border-bottom-right-radius: var(--content-border-bottom-right-radius, 4px);
				color: var(--color-e-nearwhite);
				font-size: inherit;
				padding: 8px;
				z-index: 0;
				// Draw over the application without being clipped by the containing panel's `overflow: hidden`
				position: fixed;
				top: var(--content-top, auto);
				bottom: var(--content-bottom, auto);
				left: var(--content-left, auto);
				right: var(--content-right, auto);
				max-height: var(--content-max-height, none);
				// Counteract the rightward shift caused by the border
				margin-left: -1px;
			}
		}

		&.dropdown {
			&.top {
				width: 100%;
				left: 0;
				top: 0;
			}

			&.bottom {
				width: 100%;
				left: 0;
				bottom: 0;
			}

			&.left {
				height: 100%;
				top: 0;
				left: 0;
			}

			&.right {
				height: 100%;
				top: 0;
				right: 0;
			}

			&.top-left {
				top: 0;
				left: 0;
				margin-top: -4px;
			}

			&.top-right {
				top: 0;
				right: 0;
				margin-top: -4px;
			}

			&.bottom-left {
				bottom: 0;
				left: 0;
				margin-bottom: -4px;
			}

			&.bottom-right {
				bottom: 0;
				right: 0;
				margin-bottom: -4px;
			}
		}

		&.top.start-aligned > .floating-menu-container,
		&.bottom.start-aligned > .floating-menu-container {
			justify-content: left;
		}

		&.popover:not(.no-tail) {
			--floating-menu-content-offset: 10px;
		}

		&.cursor .floating-menu-container .floating-menu-content {
			background: none;
			box-shadow: none;
			border-radius: 0;
			padding: 0;
		}

		&.center {
			justify-content: center;
			align-items: center;

			> .floating-menu-container > .floating-menu-content {
				transform: translate(-50%, -50%);
			}
		}

		&.top,
		&.bottom {
			flex-direction: column;
		}

		&.top .tail,
		&.top-left .tail,
		&.top-right .tail {
			border-color: var(--color-3-darkgray) transparent transparent transparent;

			&::before {
				border-color: var(--color-2-mildblack) transparent transparent transparent;
				bottom: 0;
			}

			&,
			&::before {
				border-width: 8px 6px 0 6px;
				margin-left: -6px;
				margin-bottom: 2px;
			}
		}

		&.bottom .tail,
		&.bottom-left .tail,
		&.bottom-right .tail {
			border-color: transparent transparent var(--color-3-darkgray) transparent;

			&::before {
				border-color: transparent transparent var(--color-2-mildblack) transparent;
				top: 0;
			}

			&,
			&::before {
				border-width: 0 6px 8px 6px;
				margin-left: -6px;
				margin-top: 2px;
			}
		}

		&.left .tail {
			border-color: transparent transparent transparent var(--color-3-darkgray);

			&::before {
				border-color: transparent transparent transparent var(--color-2-mildblack);
				right: 0;
			}

			&,
			&::before {
				border-width: 6px 0 6px 8px;
				margin-top: -6px;
				margin-right: 2px;
			}
		}

		&.right .tail {
			border-color: transparent var(--color-3-darkgray) transparent transparent;

			&::before {
				border-color: transparent var(--color-2-mildblack) transparent transparent;
				left: 0;
			}

			&,
			&::before {
				border-width: 6px 8px 6px 0;
				margin-top: -6px;
				margin-left: 2px;
			}
		}

		&.top > .floating-menu-container {
			justify-content: center;
			margin-bottom: var(--floating-menu-content-offset);
		}

		&.bottom > .floating-menu-container {
			justify-content: center;
			margin-top: var(--floating-menu-content-offset);
		}

		&.left > .floating-menu-container {
			align-items: center;
			margin-right: var(--floating-menu-content-offset);
		}

		&.right > .floating-menu-container {
			align-items: center;
			margin-left: var(--floating-menu-content-offset);
		}
	}
</style>
