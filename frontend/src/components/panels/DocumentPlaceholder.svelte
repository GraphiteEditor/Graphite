<script lang="ts">
	import { getContext } from "svelte";
	import TextButton from "/src/components/widgets/buttons/TextButton.svelte";
	import IconLabel from "/src/components/widgets/labels/IconLabel.svelte";
	import { editingRequest, retrySelectedTab } from "/src/managers/browser-tabs";
	import type { EditorWrapper } from "/wrapper/pkg/graphite_wasm_wrapper";

	export let id: bigint;
	export let name: string;
	// Left unopened because the editor stopped while opening it last time, rather than owned by another browser tab
	export let heldBack: boolean;
	// A live session stays in its browser tab, but this one can join it as another peer
	export let inSession: boolean;

	const editor = getContext<EditorWrapper>("editor");

	$: access = $editingRequest?.id === id ? $editingRequest : undefined;
</script>

<div class="document-placeholder" role="status">
	<IconLabel icon={heldBack ? "Warning" : "PadlockLocked"} />
	<strong>{name}</strong>
	<span>
		{#if heldBack}
			Graphite stopped while opening this document last time, so it wasn't opened again automatically.
		{:else if access?.pending}
			Opening…
		{:else if access?.error}
			{access.error}
		{:else if inSession}
			This document is in a live session in another browser tab.
		{:else}
			This document is open in another browser tab.
		{/if}
	</span>
	{#if heldBack}
		<TextButton
			label="Open Anyway"
			action={() => {
				editor.openHeldBackDocument(id);
				// If another tab owns it, it's then shown read-only or taken like any other document
				retrySelectedTab();
			}}
		/>
	{:else if inSession}
		<TextButton label="Join Session Here" action={() => editor.joinStoredSession(id)} />
	{/if}
</div>

<style lang="scss">
	.document-placeholder {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: 8px;
		height: 100%;
		padding: 16px;
		text-align: center;
		overflow-wrap: anywhere;
		background: var(--color-2-mildblack);
	}
</style>
