<script lang="ts">
	import { getContext } from "svelte";
	import LayoutCol from "/src/components/layout/LayoutCol.svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import IconLabel from "/src/components/widgets/labels/IconLabel.svelte";
	import TextLabel from "/src/components/widgets/labels/TextLabel.svelte";
	import WidgetLayout from "/src/components/widgets/WidgetLayout.svelte";
	import { welcomeScreenButtonsLayout } from "/src/stores/portfolio";
	import type { EditorWrapper } from "/wrapper/pkg/graphite_wasm_wrapper";

	const editor = getContext<EditorWrapper>("editor");

	const today = new Date();
	const month = today.getMonth() + 1;
	const day = today.getDate();
	const snowy = (month === 12 && day >= 15) || (month === 1 && day <= 15);
	const snowflakes = Array.from({ length: snowy ? 55 : 0 }, () => ({
		position: Math.random(),
		// From 0 (far) to 1 (near), with more of them far
		depth: Math.random() ** 1.7,
		fallPhase: Math.random(),
		swayPhase: Math.random(),
		swayRate: 0.5 + 0.9 * Math.random(),
	}));

	function dropFile(e: DragEvent) {
		if (!e.dataTransfer) return;

		e.preventDefault();

		editor.ingest(e.dataTransfer);
	}
</script>

<LayoutCol class="welcome-panel" classes={{ snowy }} on:dragover={(e) => e.preventDefault()} on:drop={dropFile}>
	{#if snowy}
		<div class="snowfall">
			{#each snowflakes as { position, depth, fallPhase, swayPhase, swayRate }, index (index)}
				<div class="snowflake" style:--position={position} style:--depth={depth} style:--fall-phase={fallPhase} style:--sway-phase={swayPhase} style:--sway-rate={swayRate}></div>
			{/each}
		</div>
	{/if}
	<LayoutCol class="top-spacer"></LayoutCol>
	<LayoutCol class="content-container">
		<LayoutCol class="content">
			<LayoutRow class="logotype">
				<IconLabel icon={snowy ? "GraphiteLogotypeWinter" : "GraphiteLogotype"} />
			</LayoutRow>
			<LayoutRow class="actions">
				<WidgetLayout layout={welcomeScreenButtonsLayout} layoutTarget="WelcomeScreenButtons" />
			</LayoutRow>
		</LayoutCol>
	</LayoutCol>
	<LayoutCol class="bottom-message">
		{#if import.meta.env.MODE === "native"}
			<TextLabel italic={true} disabled={true}>
				You are testing Release Candidate 6 of the 1.0 desktop release. Please regularly check Discord for the next testing build and report issues you encounter.
			</TextLabel>
		{:else if new Date() < new Date(2026, 10, 1)}
			<TextLabel italic={true} disabled={true}>
				May 2026 release — <a href="https://youtube.com/watch?v=U3E-sWo2H_M" target="_blank">What's new? (video)</a>
				— Note: Some nodes are renamed; Some older documents may render differently and require manual fixes.
				<a href="https://57130155.graphite.pages.dev/" target="_blank">Need the old version?</a>
			</TextLabel>
		{/if}
	</LayoutCol>
</LayoutCol>

<style lang="scss">
	.welcome-panel {
		background: var(--color-2-mildblack);
		margin: 4px;
		border-radius: 2px;
		justify-content: space-between;

		.content-container {
			flex: 0 0 auto;
			justify-content: center;

			.content {
				flex: 0 0 auto;
				align-items: center;

				.logotype {
					margin-top: 8px;
					margin-bottom: 40px;

					svg {
						width: auto;
						height: 120px;
					}
				}

				.actions {
					margin-bottom: 8px;

					table {
						border-spacing: 8px;
						margin: -8px;

						td {
							padding: 0;
						}
					}
				}
			}
		}

		.top-spacer {
			flex: 0 1 48px;
		}

		.bottom-message {
			flex: 0 0 48px;
			align-items: center;
			justify-content: end;

			.text-label {
				white-space: wrap;
				margin: 0 1em;
			}
		}

		&.snowy {
			position: relative;
			// Keeps the negative `z-index` of the snow above this panel's background
			isolation: isolate;

			.snowfall {
				position: absolute;
				z-index: -1;
				inset: 0;
				overflow: hidden;
				container-type: size;
				// Dims the snow to 25% behind the menu, easing back over 48px around it, so its text stays readable
				mask:
					linear-gradient(black 0 0) exclude,
					linear-gradient(to right, transparent calc(50% - 160px), rgb(0 0 0 / 0.75) calc(50% - 112px), rgb(0 0 0 / 0.75) calc(50% + 112px), transparent calc(50% + 160px)) intersect,
					linear-gradient(transparent calc(50% - 30px), black calc(50% + 18px), black calc(50% + 138px), transparent calc(50% + 186px));
			}

			.snowflake {
				--radius: calc(1.2px + 3.4px * var(--depth));
				// Rounded to the 11 steps between these grays so it's always a palette color
				--color: color-mix(in srgb, var(--color-4-dimgray), var(--color-f-white) round(100% * var(--depth), 100% / 11));
				// Falls past the bottom of most panels so its speed doesn't depend on their height
				--fall-distance: calc(max(1600px, 100cqh) + 12px);
				--fall-duration: calc(1612s / (7 + 17 * var(--depth)));
				--sway-distance: calc((7px + 13px * var(--depth)) / var(--sway-rate));
				--sway-duration: calc(1s * pi / var(--sway-rate));
				position: absolute;
				top: -12px;
				left: calc(100% * var(--position));
				width: 12px;
				height: 12px;
				background: radial-gradient(circle, var(--color) calc(var(--radius) - 0.5px), transparent calc(var(--radius) + 0.5px));
				// The sway's easing is a half period of a sine wave
				animation:
					snowflake-fall var(--fall-duration) linear infinite,
					snowflake-sway var(--sway-duration) cubic-bezier(0.3642, 0, 0.6358, 1) infinite alternate;
				animation-delay: calc(-1 * var(--fall-phase) * var(--fall-duration)), calc(-2 * var(--sway-phase) * var(--sway-duration));

				@media (prefers-reduced-motion: reduce) {
					animation-play-state: paused;
				}
			}

			// The snow adds 24px above the logo, which the margin offsets to keep the logo in place
			.content-container .content .logotype {
				margin-top: -16px;

				svg {
					height: 144px;
				}
			}
		}

		@keyframes snowflake-fall {
			to {
				translate: 0 var(--fall-distance);
			}
		}

		@keyframes snowflake-sway {
			from {
				transform: translateX(calc(-1 * var(--sway-distance)));
			}

			to {
				transform: translateX(var(--sway-distance));
			}
		}
	}
</style>
