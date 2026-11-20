import { writable } from "svelte/store";
import type { Writable } from "svelte/store";
import type { SubscriptionsRouter } from "/src/subscriptions-router";
import type { HistoryPanelState } from "/wrapper/pkg/graphite_wasm_wrapper";

export type HistoryStore = ReturnType<typeof createHistoryStore>;

const initialState: HistoryPanelState = { rows: [], progress: [], more: false, following: undefined, previewing: undefined, collaborating: false };

// Store state persisted across HMR to maintain reactive subscriptions in the component tree
const store: Writable<HistoryPanelState> = import.meta.hot?.data?.store || writable<HistoryPanelState>(initialState);
const thumbnailUrlsById: Writable<Record<string, string>> = import.meta.hot?.data?.thumbnailUrlsById || writable<Record<string, string>>({});
if (import.meta.hot) {
	import.meta.hot.data.store = store;
	import.meta.hot.data.thumbnailUrlsById = thumbnailUrlsById;
}

const { subscribe, set } = store;

// The oldest are dropped first. Twice the editor's MAX_CAPTURES, since each step has a whole image and maybe a close-up
const MAX_THUMBNAILS = 600;

function pixelsToPngUrl(pixels: Uint8Array, width: number, height: number): string {
	const canvas = document.createElement("canvas");
	canvas.width = width;
	canvas.height = height;
	canvas.getContext("2d")?.putImageData(new ImageData(new Uint8ClampedArray(pixels), width, height), 0, 0);
	return canvas.toDataURL("image/png");
}

function keepThumbnailUrl(id: string, url: string) {
	thumbnailUrlsById.update((images) => {
		const ids = Object.keys(images);
		const kept = ids.length < MAX_THUMBNAILS ? images : Object.fromEntries(ids.slice(ids.length - MAX_THUMBNAILS + 1).map((id) => [id, images[id]]));
		return { ...kept, [id]: url };
	});
}

let subscriptionsRouter: SubscriptionsRouter | undefined = undefined;

export function createHistoryStore(subscriptions: SubscriptionsRouter) {
	destroyHistoryStore();
	subscriptionsRouter = subscriptions;

	subscriptions.subscribeFrontendMessage("UpdateHistoryPanel", (data) => {
		set(data.state);
	});

	subscriptions.subscribeFrontendMessage("UpdateHistoryThumbnailPixels", (data) => {
		keepThumbnailUrl(data.id, pixelsToPngUrl(data.pixels, data.width, data.height));
	});

	return { subscribe, thumbnailUrlsById: { subscribe: thumbnailUrlsById.subscribe } };
}

export function destroyHistoryStore() {
	const subscriptions = subscriptionsRouter;
	if (!subscriptions) return;

	subscriptions.unsubscribeFrontendMessage("UpdateHistoryPanel");
	subscriptions.unsubscribeFrontendMessage("UpdateHistoryThumbnailPixels");
	subscriptionsRouter = undefined;
}
