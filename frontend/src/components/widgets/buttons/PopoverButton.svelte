<script lang="ts">
	import { get } from "svelte/store";
	import FloatingMenu from "/src/components/layout/FloatingMenu.svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import IconButton from "/src/components/widgets/buttons/IconButton.svelte";
	import IconLabel from "/src/components/widgets/labels/IconLabel.svelte";
	import WidgetLayout from "/src/components/widgets/WidgetLayout.svelte";
	import type { IconName, PopoverButtonStyle } from "/src/icons";
	import { contextMenuAnchor } from "/src/stores/context-menu-anchor";
	import type { MenuDirection, ActionShortcut, Layout, LayoutTarget } from "/wrapper/pkg/graphite_wasm_wrapper";

	export let layoutTarget: LayoutTarget;

	// Content
	export let style: PopoverButtonStyle = "DropdownArrow";
	export let icon: IconName | undefined = undefined;
	export let disabled = false;
	// Children
	export let popoverLayout: Layout;
	export let popoverMinWidth = 1;
	export let menuDirection: MenuDirection = "Bottom";
	// Tooltips
	export let tooltipLabel: string | undefined = undefined;
	export let tooltipDescription: string | undefined = undefined;
	export let tooltipShortcut: ActionShortcut | undefined = undefined;
	// Callbacks
	export let action: (() => void) | undefined = undefined;

	let self: LayoutRow | undefined;
	let open = false;

	// Without a popover of its own, the button opens the menu the editor makes for it, as the context menu pointing at the button
	$: opensContextMenu = popoverLayout.length === 0;
	$: contextMenuShown = $contextMenuAnchor.shown !== undefined && $contextMenuAnchor.shown === self?.div();

	function onClick() {
		if (opensContextMenu) {
			openContextMenu();
			return;
		}

		open = true;
		action?.();
	}

	// Asks the editor for the menu, unless the press ending in this click closed it, which leaves it closed
	function openContextMenu() {
		const element = self?.div();
		if (!element) return;

		const closedByThisPress = get(contextMenuAnchor).closedByPress === element;
		contextMenuAnchor.update((state) => ({ ...state, closedByPress: undefined, requested: closedByThisPress ? undefined : { element, direction: menuDirection } }));
		if (!closedByThisPress) action?.();
	}
</script>

<LayoutRow class="popover-button" classes={{ "has-icon": icon !== undefined, "direction-top": menuDirection === "Top" }} bind:this={self}>
	<IconButton
		class="dropdown-icon"
		classes={{ open: open || contextMenuShown }}
		{disabled}
		action={() => onClick()}
		icon={style || "DropdownArrow"}
		size={16}
		{tooltipLabel}
		{tooltipDescription}
		{tooltipShortcut}
		data-floating-menu-spawner
	/>
	{#if icon !== undefined}
		<IconLabel class="descriptive-icon" classes={{ open: open || contextMenuShown }} {disabled} {icon} {tooltipLabel} {tooltipDescription} {tooltipShortcut} />
	{/if}

	{#if !opensContextMenu}
		<FloatingMenu {open} on:open={({ detail }) => (open = detail)} minWidth={popoverMinWidth} type="Popover" direction={menuDirection || "Bottom"}>
			<WidgetLayout layout={popoverLayout} {layoutTarget} />
		</FloatingMenu>
	{/if}
</LayoutRow>

<style lang="scss">
	.popover-button {
		position: relative;
		width: 16px;
		height: 24px;
		flex: 0 0 auto;

		&.has-icon {
			width: 36px;

			.dropdown-icon {
				padding-left: calc(36px - 16px);
				box-sizing: content-box;
			}

			&.direction-top .dropdown-icon .icon-label {
				transform: rotate(180deg);
			}
		}

		.dropdown-icon {
			width: 16px;
			height: 100%;
			padding: 0;
			border: none;
			border-radius: 2px;
			fill: var(--color-e-nearwhite);

			&:hover:not(.disabled),
			&.open:not(.disabled) {
				background: var(--color-5-dullgray);
			}
		}

		.descriptive-icon {
			width: 16px;
			height: 16px;
			margin: auto 0;
			margin-left: calc(-16px - 16px);
			pointer-events: none;
		}

		.floating-menu {
			left: 50%;
			bottom: 0;

			.floating-menu-content > :first-child:not(:has(:not(.text-label))),
			.floating-menu-content > :first-child:not(:has(:not(.checkbox-input))) {
				margin-top: -8px;
			}

			.floating-menu-content > :last-child:not(:has(:not(.text-label))),
			.floating-menu-content > :last-child:not(:has(:not(.checkbox-input))) {
				margin-bottom: -8px;
			}

			// Keeps fields from resizing the popover as their values change length
			.floating-menu-content > .widget-span > .field-input {
				min-width: 80px;
			}
		}

		&.direction-top .floating-menu {
			bottom: 100%;
		}
	}
</style>
