<script lang="ts">
	import { createEventDispatcher } from "svelte";
	import NumberInput from "/src/components/widgets/inputs/NumberInput.svelte";
	import type { CornerRadiusInputUpdate } from "/wrapper/pkg/graphite_wasm_wrapper";

	// In the order the radii are stored, clockwise from the top left
	const CORNERS = [
		{ name: "Top Left", class: "top-left" },
		{ name: "Top Right", class: "top-right" },
		{ name: "Bottom Right", class: "bottom-right" },
		{ name: "Bottom Left", class: "bottom-left" },
	];

	const dispatch = createEventDispatcher<{
		update: CornerRadiusInputUpdate;
		startHistoryTransaction: undefined;
		commitHistoryTransaction: undefined;
	}>();

	// Content
	export let radii: [number, number, number, number];
	export let disabled = false;

	function updateRadius(corner: number, radius: number | undefined) {
		if (radius !== undefined) dispatch("update", { Radius: { corner, radius } });
	}
</script>

<div class="corner-radius-input">
	{#each CORNERS as corner, index}
		<div class={`corner ${corner.class}`}>
			<NumberInput
				value={radii[index]}
				min={0}
				unit=" px"
				{disabled}
				tooltipLabel={`${corner.name} Radius`}
				on:value={({ detail }) => updateRadius(index, detail)}
				on:commitText={({ detail }) => dispatch("update", { RadiusText: { corner: index, text: detail } })}
				on:startHistoryTransaction
				on:commitHistoryTransaction
			/>
		</div>
	{/each}
</div>

<style lang="scss">
	.corner-radius-input {
		display: flex;
		gap: 4px;
		min-width: 0;

		.corner {
			position: relative;
			display: flex;
			flex: 1 1 0;
			min-width: 0;

			// A circle behind the field, peeking out by 1px around the corner it rounds
			&::before {
				content: "";
				position: absolute;
				width: 6px;
				height: 6px;
				border-radius: 50%;
				background: var(--color-5-dullgray);
			}

			&:has(input:focus)::before {
				background: var(--color-e-nearwhite);
			}

			&.top-left::before,
			&.top-right::before {
				top: -1px;
			}

			&.bottom-right::before,
			&.bottom-left::before {
				bottom: -1px;
			}

			&.top-left::before,
			&.bottom-left::before {
				left: -1px;
			}

			&.top-right::before,
			&.bottom-right::before {
				right: -1px;
			}

			.number-input {
				flex: 1 1 0;
				min-width: 0;

				// Leaves more of these small fields for their numbers
				input[type="text"] {
					min-width: 0;
					margin: 0 4px;
				}
			}
		}
	}
</style>
