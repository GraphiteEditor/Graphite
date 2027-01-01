<script lang="ts">
	import { getContext, onMount, onDestroy } from "svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import IconLabel from "/src/components/widgets/labels/IconLabel.svelte";
	import WidgetLayout from "/src/components/widgets/WidgetLayout.svelte";
	import { enterFullscreen, exitFullscreen } from "/src/stores/fullscreen";
	import type { FullscreenStore } from "/src/stores/fullscreen";
	import type { TooltipStore } from "/src/stores/tooltip";
	import type { SubscriptionsRouter } from "/src/subscriptions-router";
	import { createLayout } from "/src/utility-functions/layout-state.svelte";
	import { patchLayout } from "/src/utility-functions/widgets";

	const keyboardLockApiSupported = navigator.keyboard && "lock" in navigator.keyboard;

	const subscriptions = getContext<SubscriptionsRouter>("subscriptions");
	const fullscreen = getContext<FullscreenStore>("fullscreen");
	const tooltip = getContext<TooltipStore>("tooltip");

	const menuBarLayout = createLayout();

	onMount(() => {
		subscriptions.subscribeLayoutUpdate("MenuBar", (data) => {
			patchLayout(menuBarLayout, data);
		});
	});

	onDestroy(() => {
		subscriptions.unsubscribeLayoutUpdate("MenuBar");
	});
</script>

<LayoutRow class="title-bar">
	<!-- Menu bar -->
	<LayoutRow class="menu-bar">
		<WidgetLayout layout={menuBarLayout} layoutTarget="MenuBar" />
	</LayoutRow>
	<!-- Window frame -->
	<LayoutRow class="window-frame" />
	<!-- Fullscreen button -->
	<LayoutRow class="window-buttons">
		<LayoutRow
			tooltipLabel={$fullscreen.windowFullscreen ? "Exit Fullscreen" : "Enter Fullscreen"}
			tooltipDescription={keyboardLockApiSupported ? "While fullscreen, keyboard shortcuts normally reserved by the browser become available." : undefined}
			tooltipShortcut={$tooltip.fullscreenShortcut}
			on:click={() => ($fullscreen.windowFullscreen ? exitFullscreen : enterFullscreen)()}
		>
			<IconLabel icon={$fullscreen.windowFullscreen ? "FullscreenExit" : "FullscreenEnter"} />
		</LayoutRow>
	</LayoutRow>
</LayoutRow>

<style lang="scss">
	.title-bar {
		flex: 0 0 auto;
		height: var(--height);
		--height: 28px;

		// Frameless PWA drag regions and left/right offsets for window controls, see:
		// https://web.dev/articles/window-controls-overlay
		@media not (display-mode: fullscreen) {
			--height: env(titlebar-area-height, 28px);

			> .layout-row {
				&.window-frame {
					-webkit-app-region: drag;
					// app-region: drag; // TODO: Uncomment this when SCSS doesn't consider it an unknown property, which produces a warning that CI treats as a failure
				}

				&:first-child {
					margin-left: env(titlebar-area-x, 0);
				}

				&:last-child {
					margin-right: calc(100% - env(titlebar-area-width, 100%) - env(titlebar-area-x, 0px));
				}
			}
		}

		> .layout-row {
			flex: 0 0 auto;

			> .widget-span {
				--row-height: var(--height);

				> * {
					--widget-height: var(--height);
				}
			}

			&.window-frame {
				flex: 1 1 100%;
			}

			.text-button {
				height: 100%;
			}
		}

		.window-buttons {
			> .layout-row {
				flex: 0 0 auto;
				align-items: center;
				padding: 0 8px;

				svg {
					fill: var(--color-e-nearwhite);
				}

				&:hover {
					background: var(--color-6-lowergray);

					svg {
						fill: var(--color-f-white);
					}
				}
			}
		}
	}

	// paddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpaddingpadding
</style>
