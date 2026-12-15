import { writable } from "svelte/store";
import type { Writable } from "svelte/store";
import type { MenuDirection } from "/wrapper/pkg/graphite_wasm_wrapper";

// A button that opens the context menu pointing at itself, rather than the menu opening at the pointer like a right-click's
export type ContextMenuAnchor = { element: HTMLElement; direction: MenuDirection };

export type ContextMenuAnchorState = {
	// The button that just asked the editor for its menu, which the next menu shown points at
	requested: ContextMenuAnchor | undefined;
	// The button whose menu is showing, drawn as open
	shown: HTMLElement | undefined;
	// The button whose press just closed its menu, which the click ending that press leaves closed rather than opening again
	closedByPress: HTMLElement | undefined;
};

// Store state persisted across HMR to maintain reactive subscriptions in the component tree
const store: Writable<ContextMenuAnchorState> = import.meta.hot?.data?.store || writable({ requested: undefined, shown: undefined, closedByPress: undefined });
if (import.meta.hot) import.meta.hot.data.store = store;

export const contextMenuAnchor = store;
