<script lang="ts">
	import { createEventDispatcher, getContext, onDestroy } from "svelte";
	import FloatingMenu, { preventEscapeClosingParentFloatingMenu } from "/src/components/layout/FloatingMenu.svelte";
	import LayoutCol from "/src/components/layout/LayoutCol.svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import WidgetLayout from "/src/components/widgets/WidgetLayout.svelte";
	import type { ColorPickerCallbacks, ColorPickerStore } from "/src/stores/color-picker";
	import type { EditorWrapper, FillChoice, MenuDirection, SRGBA8 } from "/wrapper/pkg/graphite_wasm_wrapper";

	// An eyedropper crossed out in red, shown away from the canvas while it's the only place to sample a color from
	const EYEDROPPER_ELSEWHERE_CURSOR_SVG = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 28 28" width="28" height="28"><g transform="translate(1 1)"><path d="M19.78,7.76l2.49-2.49c0.96-0.96,0.98-2.52,0.04-3.5l0,0c-0.97-1.01-2.58-1.03-3.57-0.04l-2.49,2.49l-1.06-1.06c-0.39-0.39-1.02-0.39-1.41,0l-1.46,1.46l7.07,7.07l1.46-1.46c0.39-0.39,0.39-1.02,0-1.41L19.78,7.76zM15.63,9.93L5.9,19.65c-0.12,0.08-0.59,0.15-0.9,0.2c-0.32,0.05-0.68,0.1-1.05,0.2c0.09-0.38,0.15-0.73,0.2-1.05c0.05-0.31,0.12-0.78,0.18-0.88l9.74-9.74l-0.99-0.99c0,0-8.88,8.88-9.74,9.74c-0.86,0.86-0.24,2.89-1.66,4.31l0.88,0.88c1.41-1.41,3.45-0.8,4.31-1.66s9.74-9.74,9.74-9.74L15.63,9.93zM15.63 9.93L14.07 8.38L4.33 18.12L3.95 20.05L5.9 19.65Z" fill="black" stroke="black" stroke-width="2" stroke-linejoin="round" /><path d="M15.63 9.93L14.07 8.38L4.33 18.12L3.95 20.05L5.9 19.65Z" fill="red" /><path d="M19.78,7.76l2.49-2.49c0.96-0.96,0.98-2.52,0.04-3.5l0,0c-0.97-1.01-2.58-1.03-3.57-0.04l-2.49,2.49l-1.06-1.06c-0.39-0.39-1.02-0.39-1.41,0l-1.46,1.46l7.07,7.07l1.46-1.46c0.39-0.39,0.39-1.02,0-1.41L19.78,7.76zM15.63,9.93L5.9,19.65c-0.12,0.08-0.59,0.15-0.9,0.2c-0.32,0.05-0.68,0.1-1.05,0.2c0.09-0.38,0.15-0.73,0.2-1.05c0.05-0.31,0.12-0.78,0.18-0.88l9.74-9.74l-0.99-0.99c0,0-8.88,8.88-9.74,9.74c-0.86,0.86-0.24,2.89-1.66,4.31l0.88,0.88c1.41-1.41,3.45-0.8,4.31-1.66s9.74-9.74,9.74-9.74L15.63,9.93z" fill="white" /><path d="M4.00 8.80L15.20 20.00" stroke="red" stroke-width="2.4" fill="none" /></g></svg>`;
	const EYEDROPPER_ELSEWHERE_CURSOR = `url("data:image/svg+xml,${encodeURIComponent(EYEDROPPER_ELSEWHERE_CURSOR_SVG)}") 3 23, not-allowed`;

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
	$: updateEyedropperActive(eyedropperActive);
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

	let eyedropperWasActive = false;

	function updateEyedropperActive(active: boolean) {
		// Other pickers in the page are left out of it
		if (active === eyedropperWasActive) return;
		eyedropperWasActive = active;

		window.document.body.style.setProperty("--eyedropper-elsewhere-cursor", EYEDROPPER_ELSEWHERE_CURSOR);
		window.document.body.classList.toggle("sampling-for-color-picker", active);

		// The editor doesn't hear of keys pressed while a floating menu is open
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
		updateEyedropperActive(false);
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
	.sampling-for-color-picker {
		&,
		* {
			cursor: var(--eyedropper-elsewhere-cursor) !important;
		}

		[data-viewport-container],
		[data-viewport-container] *:not(.floating-menu, .floating-menu *) {
			cursor: var(--canvas-cursor) !important;
		}

		.magnifier-shown {
			--canvas-cursor: none;
		}
	}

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
