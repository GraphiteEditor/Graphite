<script lang="ts">
	import { createEventDispatcher, getContext, onDestroy } from "svelte";
	import FloatingMenu, { preventEscapeClosingParentFloatingMenu } from "/src/components/layout/FloatingMenu.svelte";
	import LayoutCol from "/src/components/layout/LayoutCol.svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import WidgetLayout from "/src/components/widgets/WidgetLayout.svelte";
	import type { ColorPickerCallbacks, ColorPickerStore } from "/src/stores/color-picker";
	import type { EditorWrapper, FillChoice, MenuDirection, SRGBA8 } from "/wrapper/pkg/graphite_wasm_wrapper";

	const dispatch = createEventDispatcher<{ colorOrGradient: FillChoice<SRGBA8>; startHistoryTransaction: undefined; commitHistoryTransaction: undefined }>();

	const editor = getContext<EditorWrapper>("editor");
	const colorPickerStore = getContext<ColorPickerStore>("colorPicker");

	export let colorOrGradient: FillChoice<SRGBA8>;
	export let allowNone = false;
	// export let allowTransparency = false; // TODO: Implement
	export let disabled = false;
	export let direction: MenuDirection = "Bottom";
	// TODO: See if this should be made to follow the pattern of DropdownInput.svelte so this could be removed
	export let open: boolean;

	$: eyedropperActive = open && $colorPickerStore.eyedropperActive;
	// Sampling leaves the pointer far from the popover, so it doesn't count as straying until it has been back
	let awaitingPointerReturn = false;
	let pointerInside = false;
	$: if (eyedropperActive) awaitingPointerReturn = true;
	else if (pointerInside) awaitingPointerReturn = false;
	// Suppress the FloatingMenu's stray-close while the user is dragging one of the visual H/S/V/A pickers or sampling a color from the viewport.
	$: escapeCloses = !$colorPickerStore.isDragging && !eyedropperActive;
	$: strayCloses = escapeCloses && !awaitingPointerReturn;
	$: listenForEyedropperCancel(eyedropperActive);
	let self: FloatingMenu | undefined;

	// Open/close lifecycle: when `open` flips, register/clear the global callbacks (so events route to *this* instance)
	// and tell the Rust handler to (re)initialize its state from the current `colorOrGradient`.
	let lastOpen = false;
	// Identity used by `clearCallbacks` to skip stale clears when another picker has already taken over the store's callbacks
	let installedCallbacks: ColorPickerCallbacks | undefined;
	$: handleOpenChange(open);

	function handleOpenChange(isOpen: boolean) {
		if (isOpen && !lastOpen) {
			awaitingPointerReturn = false;
			pointerInside = false;
			installedCallbacks = {
				onColorChanged: (value) => dispatch("colorOrGradient", value),
				onStartTransaction: () => dispatch("startHistoryTransaction"),
				onCommitTransaction: () => dispatch("commitHistoryTransaction"),
			};
			colorPickerStore.setCallbacks(installedCallbacks);
			editor.openColorPicker(colorOrGradient, allowNone, disabled);
			// Auto-select the hex color code text input. Deferred so the layout has time to render after the picker opens.
			setTimeout(() => {
				const hexInput = self?.div()?.querySelector("[data-text-input] [data-input-element]");
				if (hexInput instanceof HTMLInputElement) hexInput.select();
			}, 0);
		} else if (!isOpen && lastOpen) {
			if (installedCallbacks) colorPickerStore.clearCallbacks(installedCallbacks);
			installedCallbacks = undefined;
			editor.closeColorPicker();
		}
		lastOpen = isOpen;
	}

	// The editor doesn't hear of keys pressed while a floating menu is open
	function listenForEyedropperCancel(active: boolean) {
		if (active) {
			window.addEventListener("keydown", cancelEyedropperOnEscape);
			window.addEventListener("blur", cancelEyedropper);
		} else {
			window.removeEventListener("keydown", cancelEyedropperOnEscape);
			window.removeEventListener("blur", cancelEyedropper);
		}
	}

	function cancelEyedropperOnEscape(e: KeyboardEvent) {
		if (e.key !== "Escape") return;

		cancelEyedropper();
		const element = self?.div();
		if (element) preventEscapeClosingParentFloatingMenu(element);
	}

	function cancelEyedropper() {
		editor.cancelColorPickerEyedropper();
	}

	function onPointerEnter() {
		pointerInside = true;
		if (eyedropperActive) editor.hideColorPickerEyedropperPreview();
	}

	export function div(): HTMLDivElement | undefined {
		return self?.div();
	}

	onDestroy(() => {
		listenForEyedropperCancel(false);
		if (!lastOpen) return;
		if (installedCallbacks) colorPickerStore.clearCallbacks(installedCallbacks);
		installedCallbacks = undefined;
		editor.closeColorPicker();
	});
</script>

<FloatingMenu class="color-picker" classes={{ disabled }} {open} on:open {strayCloses} {escapeCloses} canvasPressCloses={!eyedropperActive} {direction} type="Popover" bind:this={self}>
	<LayoutRow on:pointerenter={onPointerEnter} on:pointerleave={() => (pointerInside = false)}>
		<LayoutCol class="pickers-and-gradient">
			<WidgetLayout layout={$colorPickerStore.pickersAndGradient} layoutTarget="ColorPickerPickersAndGradient" />
		</LayoutCol>
		<LayoutCol class="details">
			<WidgetLayout layout={$colorPickerStore.details} layoutTarget="ColorPickerDetails" />
		</LayoutCol>
	</LayoutRow>
</FloatingMenu>

<style lang="scss">
	.color-picker {
		--widget-height: 24px;

		.pickers-and-gradient .widget-span {
			--row-height: 24px;

			&:has(.slider-input) {
				margin-top: 8px;

				.number-input {
					flex: 0 0 auto;
					// Level with the gradient strip, below the slider's room for its midpoint diamonds
					margin-top: 8px;
					margin-left: 8px;
					min-width: 0;
					width: calc(24px + 8px + 24px);
				}
			}
		}

		.details {
			margin-left: 16px;
			width: 200px;

			> .widget-span {
				--row-height: 24px;

				&:last-child {
					margin-top: auto;
				}

				&:not(:last-child) {
					margin-bottom: 8px;
				}

				> .text-label {
					// TODO: Use a table or grid layout for this width to match the widest label. Hard-coding it won't work when we add translation/localization.
					flex: 0 0 34px;
				}

				// Fields sharing a row split it evenly, whatever their values
				> .field-input {
					flex: 1 1 0;
				}
			}
		}
	}
</style>
