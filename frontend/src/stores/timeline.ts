import { get, writable } from "svelte/store";
import type { Writable } from "svelte/store";
import type { SubscriptionsRouter } from "/src/subscriptions-router";
import { createLayout } from "/src/utility-functions/layout-state.svelte";
import { patchLayout } from "/src/utility-functions/widgets";
import type { Layout, TimelinePlayback, TimelineTrack, TimelineViews } from "/wrapper/pkg/graphite_wasm_wrapper";

export type TimelineStore = ReturnType<typeof createTimelineStore>;

type TimelineStoreState = {
	channelsLayout: Layout;
	channelsBarLayout: Layout;
	contextMenuLayout: Layout;
	controlBarLayout: Layout;
	tracks: TimelineTrack[];
	playback: TimelinePlayback;
	// How far the panel is zoomed and scrolled
	views: TimelineViews;
};
const initialState: TimelineStoreState = {
	channelsLayout: createLayout(),
	channelsBarLayout: createLayout(),
	contextMenuLayout: createLayout(),
	controlBarLayout: createLayout(),
	tracks: [],
	playback: { time: 0, playing: false, frameRate: 30, startTime: 0, endTime: 3, frameBased: true, snapping: true, curveEditor: false, normalizeCurves: false, rateOfChange: false },
	views: { time: undefined, value: undefined },
};

let subscriptionsRouter: SubscriptionsRouter | undefined = undefined;

// Store state persisted across HMR to maintain reactive subscriptions in the component tree
const store: Writable<TimelineStoreState> = import.meta.hot?.data?.store || writable<TimelineStoreState>(initialState);
if (import.meta.hot) import.meta.hot.data.store = store;
const { subscribe, update } = store;

export function createTimelineStore(subscriptions: SubscriptionsRouter) {
	destroyTimelineStore();

	subscriptionsRouter = subscriptions;

	subscriptions.subscribeLayoutUpdate("TimelinePanelChannels", (data) => {
		patchLayout(get(store).channelsLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("TimelinePanelChannelsBar", (data) => {
		patchLayout(get(store).channelsBarLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("TimelinePanelContextMenu", (data) => {
		patchLayout(get(store).contextMenuLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("TimelinePanelControlBar", (data) => {
		patchLayout(get(store).controlBarLayout, data);
	});

	subscriptions.subscribeFrontendMessage("UpdateTimelineTracks", (data) => {
		update((state) => {
			state.tracks = data.tracks;
			return state;
		});
	});

	subscriptions.subscribeFrontendMessage("UpdateTimelinePlayback", (data) => {
		update((state) => {
			state.playback = data.playback;
			return state;
		});
	});

	subscriptions.subscribeFrontendMessage("UpdateTimelineViews", (data) => {
		update((state) => {
			state.views = data.views;
			return state;
		});
	});

	// Kept as the panel closes, so it reopens to them
	function keepViews(views: TimelineViews) {
		update((state) => {
			state.views = views;
			return state;
		});
	}

	return { subscribe, keepViews };
}

export function destroyTimelineStore() {
	const subscriptions = subscriptionsRouter;
	if (!subscriptions) return;

	subscriptions.unsubscribeLayoutUpdate("TimelinePanelChannels");
	subscriptions.unsubscribeLayoutUpdate("TimelinePanelChannelsBar");
	subscriptions.unsubscribeLayoutUpdate("TimelinePanelContextMenu");
	subscriptions.unsubscribeLayoutUpdate("TimelinePanelControlBar");
	subscriptions.unsubscribeFrontendMessage("UpdateTimelineTracks");
	subscriptions.unsubscribeFrontendMessage("UpdateTimelinePlayback");
	subscriptions.unsubscribeFrontendMessage("UpdateTimelineViews");
}
