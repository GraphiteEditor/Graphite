<script lang="ts">
	import { getContext, onDestroy, onMount } from "svelte";
	import { get } from "svelte/store";
	import MenuList from "/src/components/floating-menus/MenuList.svelte";
	import { contextMenuAnchor } from "/src/stores/context-menu-anchor";
	import type { ContextMenuAnchor } from "/src/stores/context-menu-anchor";
	import type { SubscriptionsRouter } from "/src/subscriptions-router";
	import { contextMenuAreaAt } from "/src/utility-functions/context-menu-areas";
	import { createLayout } from "/src/utility-functions/layout-state.svelte";
	import { patchLayout } from "/src/utility-functions/widgets";
	import type { EditorWrapper, Layout, TextButton } from "/wrapper/pkg/graphite_wasm_wrapper";

	// The app's one context menu, which the editor fills with whatever was right-clicked, shown where the pointer was pressed, or with the menu a button opens, pointing at the button

	const editor = getContext<EditorWrapper>("editor");
	const subscriptions = getContext<SubscriptionsRouter>("subscriptions");

	const layout = createLayout();

	let self: HTMLDivElement | undefined;
	// Where the pointer was last pressed or let go, which is where the next menu opens, as one for a wire dropped into empty space opens where it's let go
	let pointer = { x: 0, y: 0 };
	let position = { x: 0, y: 0 };
	// The button the showing menu points at, when a button rather than a right-click asked for it
	let anchor: ContextMenuAnchor | undefined = undefined;
	let open = false;
	// Counts the menus shown, so each is drawn anew rather than taking over the last one's state
	let generation = 0;
	let widgetId: bigint | undefined = undefined;

	let menu: (TextButton & { widgetId: bigint }) | undefined = undefined;

	function menuButton(layout: Layout): (TextButton & { widgetId: bigint }) | undefined {
		const group = layout[0];
		if (!group || !("Row" in group)) return undefined;

		const instance = group.Row.rowWidgets[0];
		if (!instance || !("TextButton" in instance.widget)) return undefined;

		return { ...instance.widget.TextButton, widgetId: instance.widgetId };
	}

	onMount(() => {
		subscriptions.subscribeLayoutUpdate("ContextMenu", (diffs) => {
			patchLayout(layout, diffs);

			const shown = menuButton(layout);
			if (!shown) {
				markClosed();
				return;
			}

			// A new menu points at the button that asked for it, or else opens at the pointer, below and to the right of it, sliding back inside the window where it would cross an edge
			generation += 1;
			menu = shown;
			widgetId = shown.widgetId;
			anchor = get(contextMenuAnchor).requested;
			position = anchor ? anchorPoint(anchor) : { ...pointer };
			contextMenuAnchor.update((state) => ({ ...state, requested: undefined, shown: anchor?.element }));
			open = true;
		});

		// Ahead of the editor's own pointer handling, so a press away from the menu closes it before that press can open the next one
		addEventListener("pointerdown", onPointerDownCapture, { capture: true });
		addEventListener("pointerup", onPointerUpCapture, { capture: true });
		addEventListener("contextmenu", onContextMenu);
		// A menu placed to fit the window may no longer fit it once resized
		addEventListener("resize", close);
	});

	onDestroy(() => {
		subscriptions.unsubscribeLayoutUpdate("ContextMenu");
		removeEventListener("pointerdown", onPointerDownCapture, { capture: true });
		removeEventListener("pointerup", onPointerUpCapture, { capture: true });
		removeEventListener("contextmenu", onContextMenu);
		removeEventListener("resize", close);
	});

	function onPointerUpCapture(e: PointerEvent) {
		pointer = { x: e.clientX, y: e.clientY };
	}

	function onPointerDownCapture(e: PointerEvent) {
		pointer = { x: e.clientX, y: e.clientY };
		const target = e.target instanceof Node ? e.target : undefined;

		// Each press begins anew, letting go of what an earlier one left for a button
		contextMenuAnchor.update((state) => ({ ...state, requested: undefined, closedByPress: undefined }));

		if (!open || (target && self?.contains(target))) return;

		// A press on the button the menu points at closes it, and the click ending that press leaves it closed
		const anchorElement = anchor?.element;
		if (anchorElement && target && anchorElement.contains(target)) contextMenuAnchor.update((state) => ({ ...state, closedByPress: anchorElement }));
		close();
	}

	// The middle of the button's side that the menu opens from
	function anchorPoint({ element, direction }: ContextMenuAnchor): { x: number; y: number } {
		const bounds = element.getBoundingClientRect();
		const center = { x: bounds.left + bounds.width / 2, y: bounds.top + bounds.height / 2 };

		if (direction === "Top") return { x: center.x, y: bounds.top };
		if (direction === "Left") return { x: bounds.left, y: center.y };
		if (direction === "Right") return { x: bounds.right, y: center.y };
		return { x: center.x, y: bounds.bottom };
	}

	function markClosed() {
		open = false;
		contextMenuAnchor.update((state) => ({ ...state, shown: undefined }));
	}

	// A right-click in an area of the app that has a menu, like a layer in the Layers panel, asks the editor for that menu
	function onContextMenu(e: MouseEvent) {
		const area = contextMenuAreaAt(e.target || undefined);
		if (area === undefined) return;

		e.preventDefault();
		pointer = { x: e.clientX, y: e.clientY };
		editor.openContextMenu(area);
	}

	function close() {
		if (!open) return;

		markClosed();
		editor.closeContextMenu();
	}

	function onOpenChange(nowOpen: boolean) {
		// Dismissed by Escape, since a press elsewhere has already closed it
		if (!nowOpen) close();
	}

	function onPick(valuePath: string[]) {
		if (widgetId === undefined) return;

		// The pick runs before the menu closes, since closing may let go of what the pick acts on, like a wire waiting for a node to connect to
		editor.widgetValueCommitAndUpdate("ContextMenu", widgetId, valuePath, false);
		close();
	}
</script>

<div class="context-menu" data-context-menu bind:this={self} style:left={`${position.x}px`} style:top={`${position.y}px`}>
	{#if menu}
		{#key generation}
			<MenuList
				{open}
				on:open={({ detail }) => onOpenChange(detail)}
				on:selectedEntryValuePath={({ detail }) => onPick(detail)}
				entries={menu.menuListChildren}
				entriesHash={BigInt(menu.menuListChildrenHash || 0)}
				initialSearch={menu.menuSearch}
				layoutTarget="ContextMenu"
				{widgetId}
				direction={anchor?.direction || "Bottom"}
				minWidth={typeof menu.menuSearch === "string" ? 280 : 200}
				drawIcon={true}
				scrollableY={true}
				popover={anchor !== undefined}
				slidesToFit={anchor === undefined}
				windowEdgeMargin={32}
				maxHeight={typeof menu.menuSearch === "string" ? 400 : undefined}
				widthOnlyGrows={typeof menu.menuSearch === "string"}
				strayCloses={false}
			/>
		{/key}
	{/if}
</div>

<style lang="scss">
	.context-menu {
		position: fixed;
		width: 0;
		height: 0;
		z-index: 1000;
	}
</style>
