<script lang="ts">
	import { createEventDispatcher, getContext } from "svelte";
	import FloatingMenu from "/src/components/layout/FloatingMenu.svelte";
	import LayoutCol from "/src/components/layout/LayoutCol.svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import IconButton from "/src/components/widgets/buttons/IconButton.svelte";
	import IconLabel from "/src/components/widgets/labels/IconLabel.svelte";
	import TextLabel from "/src/components/widgets/labels/TextLabel.svelte";
	import type { IconName } from "/src/icons";
	import { dragOut } from "/src/utility-functions/drag-out";
	import { layoutRibbon } from "/src/utility-functions/ribbon-layout";
	import type { RibbonPanelLayout } from "/src/utility-functions/ribbon-layout";
	import type { EditorWrapper, MenuListEntry, RibbonPanel } from "/wrapper/pkg/graphite_wasm_wrapper";

	const WIDEST = 1100;
	// The title strip, the ribbon's padding and tail, and the window's margin
	const HORIZONTAL_CHROME = 70;
	const VERTICAL_CHROME = 24;
	// From the top of the shelf to the highest a ribbon opens, which leaves the tail beside the first button just clear of the ribbon's rounded corner
	const TOP_PADDING = 8;
	// Milliseconds
	const HOVER_TRANSFER_DELAY = 200;
	// An entry's icon and padding
	const ENTRY_CHROME_WIDTH = 34;

	const dispatch = createEventDispatcher<{ pick: string }>();
	const editor = getContext<EditorWrapper>("editor");

	// Content
	export let icon: IconName;
	export let label: string;
	export let disabled = false;
	// Children
	export let panels: RibbonPanel[];
	// Tooltips
	export let tooltipLabel: string | undefined = undefined;

	let self: LayoutRow | undefined;
	let open = false;
	let lines: RibbonPanelLayout[][] = [];
	let highestTop: number | undefined = undefined;

	function show() {
		const button = self?.div();
		const context = document.createElement("canvas").getContext("2d");
		if (!button || !context) return;

		const { fontSize, fontFamily } = getComputedStyle(button);
		context.font = `${fontSize} ${fontFamily}`;
		const entryWidth = (entry: MenuListEntry) => ENTRY_CHROME_WIDTH + Math.ceil(context.measureText(entry.label).width);

		highestTop = (button.closest("[data-scrollable-y]")?.getBoundingClientRect().top || 0) + TOP_PADDING;

		const roomRight = window.innerWidth - button.getBoundingClientRect().right;
		lines = layoutRibbon(panels, entryWidth, Math.min(WIDEST, roomRight - HORIZONTAL_CHROME), window.innerHeight - highestTop - VERTICAL_CHROME);
		open = true;
	}

	function pick(entry: MenuListEntry) {
		open = false;
		dispatch("pick", entry.value);
	}
</script>

<LayoutRow class="ribbon-button" bind:this={self}>
	<IconButton {icon} size={32} {disabled} classes={{ open }} action={show} tooltipLabel={open ? undefined : tooltipLabel} data-floating-menu-spawner />

	<FloatingMenu {open} on:open={({ detail }) => (open = detail)} type="Popover" direction="Right" scrollableY={true} {highestTop} hoverTransferDelay={HOVER_TRANSFER_DELAY}>
		<LayoutRow class="ribbon">
			<TextLabel class="ribbon-title" bold={true}>{label}</TextLabel>
			<LayoutCol class="ribbon-lines">
				{#each lines as line}
					<LayoutRow class="ribbon-line">
						{#each line as panel}
							<LayoutCol class="ribbon-panel">
								<LayoutRow class="ribbon-stacks">
									{#each panel.stacks as stack}
										<div class="ribbon-stack" style:grid-template-columns={`repeat(${stack.columns}, auto) 1fr`}>
											{#each stack.sections as section}
												<div class="ribbon-section" style:grid-template-rows={`repeat(${section.rows}, 24px)`}>
													{#each section.entries as entry, index}
														<button
															class="ribbon-entry"
															class:later-column={index >= section.rows}
															disabled={entry.disabled}
															use:dragOut={{ editor, start: entry.disabled ? undefined : () => pick(entry) }}
															on:click={() => pick(entry)}
															data-tooltip-label={entry.tooltipLabel || undefined}
															data-tooltip-description={entry.tooltipDescription || undefined}
														>
															{#if entry.icon}
																<IconLabel icon={entry.icon} />
															{/if}
															<TextLabel>{entry.label}</TextLabel>
														</button>
													{/each}
												</div>
											{/each}
										</div>
									{/each}
								</LayoutRow>
								<TextLabel class="ribbon-panel-label">{panel.label}</TextLabel>
							</LayoutCol>
						{/each}
					</LayoutRow>
				{/each}
			</LayoutCol>
		</LayoutRow>
	</FloatingMenu>
</LayoutRow>

<style lang="scss">
	.ribbon-button {
		position: relative;
		flex: 0 0 auto;

		> .icon-button.open {
			background: var(--color-5-dullgray);
		}

		> .floating-menu {
			left: 100%;
			top: 50%;
		}

		.ribbon {
			gap: 6px;
		}

		// Reads upward along the left of the panels
		.ribbon-title {
			flex: 0 0 auto;
			padding: 8px 3px;
			writing-mode: vertical-rl;
			rotate: 180deg;
			text-align: center;
			background: var(--color-3-darkgray);
			border-radius: 2px;
		}

		.ribbon-lines,
		.ribbon-line {
			gap: 6px;
		}

		.ribbon-line,
		.ribbon-panel {
			flex: 1 0 auto;
		}

		.ribbon-panel {
			border: 1px solid var(--color-4-dimgray);
			border-radius: 2px;
			// Rounds the label's corners along with the border's
			overflow: hidden;
		}

		.ribbon-stacks {
			flex: 1 0 auto;
			padding: 4px 0;
		}

		.ribbon-panel-label {
			flex: 0 0 auto;
			align-self: stretch;
			text-align: center;
			padding: 0 8px 2px 8px;
			background: var(--color-3-darkgray);
			color: var(--color-b-lightgray);
		}

		.ribbon-stack {
			display: grid;
			align-content: start;
			padding: 0 4px;

			+ .ribbon-stack {
				border-left: 1px solid var(--color-4-dimgray);
			}

			// The empty last column takes up spare width, so the dividers between its sections span that too
			&:last-child {
				flex-grow: 1;
			}
		}

		.ribbon-section {
			display: grid;
			grid-column: 1 / -1;
			grid-template-columns: subgrid;
			grid-auto-flow: column;

			+ .ribbon-section {
				margin-top: 4px;
				padding-top: 4px;
				border-top: 1px solid var(--color-4-dimgray);
			}
		}

		.ribbon-entry {
			display: flex;
			align-items: center;
			gap: 6px;
			margin: 0;
			padding: 0 8px 0 4px;
			border: none;
			border-radius: 2px;
			background: none;
			color: inherit;

			&.later-column {
				margin-left: 4px;
			}

			&:disabled {
				color: var(--color-8-uppergray);
			}

			&:not(:disabled):hover {
				background: var(--color-5-dullgray);
			}
		}
	}
</style>
