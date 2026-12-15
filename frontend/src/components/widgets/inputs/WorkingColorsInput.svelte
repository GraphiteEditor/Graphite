<script lang="ts">
	import { getContext } from "svelte";
	import ColorPicker from "/src/components/floating-menus/ColorPicker.svelte";
	import LayoutCol from "/src/components/layout/LayoutCol.svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import { fillChoiceColor, sRgba8ToRgbaCSS } from "/src/utility-functions/colors";
	import type { SRGBA8, EditorWrapper } from "/wrapper/pkg/graphite_wasm_wrapper";

	const editor = getContext<EditorWrapper>("editor");

	// Content
	export let primary: SRGBA8;
	export let secondary: SRGBA8;

	let primaryOpen = false;
	let secondaryOpen = false;

	function clickPrimarySwatch() {
		primaryOpen = true;
		secondaryOpen = false;
	}

	function clickSecondarySwatch() {
		primaryOpen = false;
		secondaryOpen = true;
	}

	function primaryColorChanged(color: SRGBA8) {
		editor.updatePrimaryColor(color);
	}

	function secondaryColorChanged(color: SRGBA8) {
		editor.updateSecondaryColor(color);
	}
</script>

<LayoutCol class="working-colors-button">
	<LayoutRow class="primary swatch">
		<button
			on:click={clickPrimarySwatch}
			class:open={primaryOpen}
			style:--swatch-color={sRgba8ToRgbaCSS(primary)}
			data-tooltip-label="Primary Color"
			data-tooltip-description="New shapes are stroked in this color by default, and the Fill, Brush, and Text tools paint with it."
			data-floating-menu-spawner
			data-block-hover-transfer
		></button>
		<ColorPicker
			open={primaryOpen}
			on:open={({ detail }) => (primaryOpen = detail)}
			colorOrGradient={{ Solid: primary }}
			on:colorOrGradient={({ detail }) => {
				const color = fillChoiceColor(detail);
				if (color) primaryColorChanged(color);
			}}
			direction="Right"
		/>
	</LayoutRow>
	<LayoutRow class="secondary swatch">
		<button
			on:click={clickSecondarySwatch}
			class:open={secondaryOpen}
			style:--swatch-color={sRgba8ToRgbaCSS(secondary)}
			data-tooltip-label="Secondary Color"
			data-tooltip-description="New shapes are filled with this color by default, and the Fill tool uses it when Shift is held."
			data-floating-menu-spawner
			data-block-hover-transfer
		></button>
		<ColorPicker
			open={secondaryOpen}
			on:open={({ detail }) => (secondaryOpen = detail)}
			colorOrGradient={{ Solid: secondary }}
			on:colorOrGradient={({ detail }) => {
				const color = fillChoiceColor(detail);
				if (color) secondaryColorChanged(color);
			}}
			direction="Right"
		/>
	</LayoutRow>
</LayoutCol>

<style lang="scss">
	.working-colors-button {
		flex: 0 0 auto;

		.swatch {
			width: 28px;
			height: 28px;
			margin: 0 2px;
			position: relative;

			> button {
				--swatch-color: #ffffff;
				--ring-color: var(--color-5-dullgray);
				width: 100%;
				height: 100%;
				margin: 0;
				padding: 0;
				border: none;
				outline: none;
				border-radius: 50%;
				box-sizing: border-box;
				overflow: hidden;
				position: relative;
				// Color of the panel background, used to extend outside the ring and appear to cut out a crescent from the lower circle (by covering it up with the panel background color)
				box-shadow: 0 0 0 2px var(--color-3-darkgray);
				background: var(--color-3-darkgray);

				// Main color and checked transparency pattern (inset by 1px to begin inside/below the ring to avoid antialiasing artifacts)
				&::before {
					content: "";
					position: absolute;
					top: 1px;
					bottom: 1px;
					left: 1px;
					right: 1px;
					border-radius: 50%;
					background: linear-gradient(var(--swatch-color), var(--swatch-color)), var(--color-transparent-checkered-background);
					background-size:
						100% 100%,
						var(--color-transparent-checkered-background-size);
					background-position:
						0 0,
						var(--color-transparent-checkered-background-position-plus-one);
					background-repeat: no-repeat, var(--color-transparent-checkered-background-repeat);
				}

				// Gray ring outline
				&::after {
					content: "";
					position: absolute;
					top: 0;
					bottom: 0;
					left: 0;
					right: 0;
					border-radius: 50%;
					box-shadow: inset 0 0 0 2px var(--ring-color);
				}

				&:hover,
				&.open {
					--ring-color: var(--color-6-lowergray);
				}
			}

			.floating-menu {
				top: 50%;
				right: -2px;
			}

			&.primary {
				margin-bottom: -8px;
				z-index: 1;
			}
		}
	}
</style>
