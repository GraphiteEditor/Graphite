<script lang="ts">
	import type { HistoryThumbnail } from "/wrapper/pkg/graphite_wasm_wrapper";

	// Undefined until the step is captured, leaving an empty slot so the rows stay aligned
	export let thumbnail: HistoryThumbnail | undefined;
	export let imageUrlsById: Record<string, string>;
	export let large = false;
</script>

<span class="history-shot" class:large>
	<span class="image" data-tooltip-label="The document once this step was done">
		{#if thumbnail && imageUrlsById[thumbnail.wholeImageId]}<img src={imageUrlsById[thumbnail.wholeImageId]} alt="" />{/if}
	</span>
	<!-- The close-up is shown large only, beside the whole document, so a row never has two -->
	{#if large && thumbnail?.closeUpImageId}
		<span class="image" data-tooltip-label="What this step changed, close up" data-tooltip-description="Green was added, red removed, and yellow changed.">
			{#if imageUrlsById[thumbnail.closeUpImageId]}<img src={imageUrlsById[thumbnail.closeUpImageId]} alt="" />{/if}
		</span>
	{/if}
</span>

<style lang="scss">
	.history-shot {
		flex: 0 0 auto;
		display: flex;
		gap: 2px;

		.image {
			width: 36px;
			height: 24px;
			border-radius: 2px;
			overflow: hidden;
			background-image: var(--color-transparent-checkered-background);
			background-size: var(--color-transparent-checkered-background-size-mini);
			background-position: var(--color-transparent-checkered-background-position-mini);
			background-repeat: var(--color-transparent-checkered-background-repeat);
		}

		&.large {
			gap: 4px;

			.image {
				// The size captures are rendered at, like layer thumbnails
				width: 72px;
				height: 48px;
				background-size: var(--color-transparent-checkered-background-size);
				background-position: var(--color-transparent-checkered-background-position);
			}
		}

		img {
			display: block;
			width: 100%;
			height: 100%;
		}
	}
</style>
