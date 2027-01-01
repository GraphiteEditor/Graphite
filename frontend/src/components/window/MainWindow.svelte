<script lang="ts">
	import { getContext } from "svelte";
	import ContextMenu from "/src/components/floating-menus/ContextMenu.svelte";
	import Dialog from "/src/components/floating-menus/Dialog.svelte";
	import Tooltip from "/src/components/floating-menus/Tooltip.svelte";
	import LayoutCol from "/src/components/layout/LayoutCol.svelte";
	import LayoutRow from "/src/components/layout/LayoutRow.svelte";
	import PanelSubdivision from "/src/components/window/PanelSubdivision.svelte";
	import StatusBar from "/src/components/window/StatusBar.svelte";
	import TitleBar from "/src/components/window/TitleBar.svelte";
	import type { DialogStore } from "/src/stores/dialog";
	import type { PortfolioStore } from "/src/stores/portfolio";
	import type { TooltipStore } from "/src/stores/tooltip";

	const dialog = getContext<DialogStore>("dialog");
	const tooltip = getContext<TooltipStore>("tooltip");
	const portfolio = getContext<PortfolioStore>("portfolio");
</script>

<LayoutCol class="main-window">
	<TitleBar />
	<LayoutRow class="workspace" data-workspace>
		<PanelSubdivision subdivision={$portfolio.panelLayout.root} depth={0} />
	</LayoutRow>
	<StatusBar />
	<ContextMenu />
	{#if $dialog.visible}
		<Dialog />
	{/if}
	{#if $tooltip.visible}
		<Tooltip />
	{/if}
</LayoutCol>

<style lang="scss">
	.main-window {
		height: 100%;
		overflow: auto;
		touch-action: none;
	}
</style>
