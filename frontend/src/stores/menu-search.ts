import { writable } from "svelte/store";
import type { Writable } from "svelte/store";
import type { SubscriptionsRouter } from "/src/subscriptions-router";
import type { MenuSearchResult } from "/wrapper/pkg/graphite_wasm_wrapper";

// The backend's reply to the search a menu last sent it, with each entry found from the menu searched and what it matched, best match first
export type MenuSearchReply = { widgetId: bigint; valuePath: string[]; search: string; results: MenuSearchResult[] };

let subscriptionsRouter: SubscriptionsRouter | undefined = undefined;

// Persist the store across HMR so subscriptions stay live.
const store: Writable<MenuSearchReply | undefined> = import.meta.hot?.data?.store || writable<MenuSearchReply | undefined>(undefined);
if (import.meta.hot) import.meta.hot.data.store = store;
const { subscribe, set } = store;

export type MenuSearchStore = ReturnType<typeof createMenuSearchStore>;

export function createMenuSearchStore(subscriptions: SubscriptionsRouter) {
	destroyMenuSearchStore();

	subscriptionsRouter = subscriptions;

	subscriptions.subscribeFrontendMessage("UpdateMenuSearchResults", (data) => {
		set({ widgetId: data.widgetId, valuePath: data.valuePath, search: data.search, results: data.results });
	});

	return { subscribe };
}

export function destroyMenuSearchStore() {
	const subscriptions = subscriptionsRouter;
	if (!subscriptions) return;

	subscriptions.unsubscribeFrontendMessage("UpdateMenuSearchResults");
}
