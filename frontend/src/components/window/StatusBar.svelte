<script lang="ts">
	import { getContext, onMount, onDestroy } from "svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import WidgetLayout from "/src/components/widgets/WidgetLayout.svelte";
	import type { SubscriptionsRouter } from "/src/subscriptions-router";
	import { createLayout } from "/src/utility-functions/layout-state.svelte";
	import { patchLayout } from "/src/utility-functions/widgets";

	const subscriptions = getContext<SubscriptionsRouter>("subscriptions");

	const statusBarHintsLayout = createLayout();
	const statusBarInfoLayout = createLayout();

	onMount(() => {
		subscriptions.subscribeLayoutUpdate("StatusBarHints", (data) => {
			patchLayout(statusBarHintsLayout, data);
		});

		subscriptions.subscribeLayoutUpdate("StatusBarInfo", (data) => {
			patchLayout(statusBarInfoLayout, data);
		});
	});

	onDestroy(() => {
		subscriptions.unsubscribeLayoutUpdate("StatusBarHints");
		subscriptions.unsubscribeLayoutUpdate("StatusBarInfo");
	});
</script>

<LayoutRow class="status-bar">
	<WidgetLayout class="hints" layout={statusBarHintsLayout} layoutTarget="StatusBarHints" />
	<WidgetLayout class="info" layout={statusBarInfoLayout} layoutTarget="StatusBarInfo" />
</LayoutRow>

<style lang="scss">
	.status-bar {
		height: 24px;
		width: 100%;
		flex: 0 0 auto;
		justify-content: space-between;

		.hints {
			overflow: hidden;
			--row-height: 24px;
			position: relative;
			margin-left: 4px;
			flex: 1 1 auto;

			> * {
				flex: 0 0 auto;
			}

			.text-label,
			.shortcut-label {
				align-items: center;
				flex-shrink: 0;

				+ .text-label,
				+ .shortcut-label {
					margin-left: 4px;
				}
			}

			.text-label:not(.bold) + .shortcut-label {
				margin-left: 12px;
			}

			.text-label.bold {
				padding: 0 4px;
			}

			&::after {
				content: "";
				position: absolute;
				top: 0;
				bottom: 0;
				right: 0;
				width: 40px;
				background: linear-gradient(to right, rgb(from var(--color-2-mildblack) r g b / 0) 0%, var(--color-2-mildblack) 100%);
				pointer-events: none;
			}
		}

		.info {
			// Stays at the right without any hints
			margin-left: auto;
			margin-right: 4px;
			--row-height: 24px;
			justify-content: flex-end;

			.text-label {
				align-items: center;
				flex-shrink: 0;
				overflow: hidden;
				text-overflow: ellipsis;

				+ .text-label {
					margin-left: 4px;
				}

				+ .progress-bar {
					margin-left: 8px;
				}
			}

			// The counts of failed and stopped nodes
			.text-button {
				flex-shrink: 0;

				&:not(:hover, .error) {
					--button-text-color: var(--color-8-uppergray);
				}

				.icon-label {
					fill: var(--button-text-color);
				}
			}

			// Their padding is enough to space them apart
			&.row > .text-button + .text-button {
				margin-left: 0;
			}

			.icon-button {
				--widget-height: 16px;
			}

			.progress-bar {
				flex: 0 0 auto;

				.track {
					flex: 0 0 auto;
					width: 80px;
				}
			}
		}
	}
</style>
