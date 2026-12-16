import { SvelteMap } from "svelte/reactivity";
import { get, writable } from "svelte/store";
import type { Writable } from "svelte/store";
import { acknowledgeTab, decodeFinished, documentLoading, forgetOpening, markOpening, requestTab, settleTab, updateLoadProgress } from "/src/stores/document-loading";
import type { SubscriptionsRouter } from "/src/subscriptions-router";
import { acceptStringFromFilters, downloadFile, upload } from "/src/utility-functions/files";
import { createLayout } from "/src/utility-functions/layout-state.svelte";
import { deepEqual, patchLayout } from "/src/utility-functions/widgets";
import type { ActiveDocumentState, EditorWrapper, DocumentInfo, LayerPanelEntry, LayerStructureEntry, Layout, WorkspacePanelLayout } from "/wrapper/pkg/graphite_wasm_wrapper";

export type PortfolioStore = ReturnType<typeof createPortfolioStore>;

type PortfolioStoreState = {
	unsaved: boolean;
	documents: DocumentInfo[];
	lockedDocuments: Set<bigint>;
	activeDocumentIndex: number;
	activeState: ActiveDocumentState;
	panelLayout: WorkspacePanelLayout;
	layerCache: SvelteMap<string, LayerPanelEntry>;
	layerStructure: LayerStructureEntry[];
};
const initialState: PortfolioStoreState = {
	unsaved: false,
	documents: [],
	lockedDocuments: new Set(),
	activeDocumentIndex: 0,
	activeState: "Editable",
	panelLayout: {},
	layerCache: new SvelteMap<string, LayerPanelEntry>(),
	layerStructure: [],
};

let subscriptionsRouter: SubscriptionsRouter | undefined = undefined;

// The layers (by ID string) the Layers panel has rows rendered for, whose details are the only ones it keeps
let layersWithDetails = new Set<string>();

// Store state persisted across HMR to maintain reactive subscriptions in the component tree
const store: Writable<PortfolioStoreState> = import.meta.hot?.data?.store || writable<PortfolioStoreState>(initialState);
if (import.meta.hot) import.meta.hot.data.store = store;
const { subscribe, update } = store;

export const welcomeScreenButtonsLayout = persistedLayout("welcomeScreenButtonsLayout");
export const inspectorLayout = persistedLayout("inspectorLayout");
export const dataPanelLayout = persistedLayout("dataPanelLayout");
export const dataPanelContextLayout = persistedLayout("dataPanelContextLayout");
export const dataPanelPathLayout = persistedLayout("dataPanelPathLayout");
export const collaborationPanelLayout = persistedLayout("collaborationPanelLayout");
export const layersPanelControlBarLeftLayout = persistedLayout("layersPanelControlBarLeftLayout");
export const layersPanelBottomBarLeftLayout = persistedLayout("layersPanelBottomBarLeftLayout");
export const layersPanelBottomBarRightLayout = persistedLayout("layersPanelBottomBarRightLayout");

// Each panel layout is its own reactive layout, patched in place so an update only re-renders the widgets it changes.
// Putting them at module scope (not inside the component) lets them survive a Svelte remount during a
// panel-tree restructure, since the backend's diff-based updates aren't re-sent on subscribe.
function persistedLayout(name: string): Layout {
	const layout: Layout = import.meta.hot?.data?.[name] || createLayout();
	if (import.meta.hot) import.meta.hot.data[name] = layout;
	return layout;
}

export function createPortfolioStore(subscriptions: SubscriptionsRouter, editor: EditorWrapper) {
	destroyPortfolioStore();

	subscriptionsRouter = subscriptions;
	let activeDocumentId: bigint | undefined;

	subscriptions.subscribeFrontendMessage("UpdateOpenDocumentsList", (data) => {
		update((state) => {
			// A document that left the list was closed or failed to load without stopping the editor
			const listed = new Set(data.openDocuments.map((doc) => doc.id));
			state.documents.forEach((doc) => {
				if (!listed.has(doc.id)) forgetOpening(doc.id);
			});

			state.documents = data.openDocuments;
			const wasLocked = activeDocumentId !== undefined && state.lockedDocuments.has(activeDocumentId);
			state.lockedDocuments = new Set(data.lockedDocuments);
			if (wasLocked && activeDocumentId !== undefined && !state.lockedDocuments.has(activeDocumentId) && state.documents.some((doc) => doc.id === activeDocumentId)) {
				acknowledgeTab(activeDocumentId, true, true);
			}
			state.activeDocumentIndex = Math.max(
				0,
				state.documents.findIndex((doc) => doc.id === activeDocumentId),
			);
			const pending = get(documentLoading);
			if (pending && !state.documents.some((doc) => doc.id === pending.id)) documentLoading.set(undefined);
			if (!state.documents.length) activeDocumentId = undefined;
			return state;
		});
	});

	subscriptions.subscribeFrontendMessage("UpdateActiveDocument", (data) => {
		update((state) => {
			const index = state.documents.findIndex((doc) => doc.id === data.documentId);
			if (index < 0) return state;
			state.activeDocumentIndex = index;
			const changed = activeDocumentId !== data.documentId || state.activeState !== data.state;
			state.activeState = data.state;
			if (data.state === "Locked" || data.state === "HeldBack") {
				state.layerStructure = [];
				state.layerCache.clear();
				layersWithDetails.clear();
				settleTab(data.documentId, data.state === "Locked");
			} else acknowledgeTab(data.documentId, data.state === "Loading" || data.state === "LoadingReadOnly", changed);
			activeDocumentId = data.documentId;
			return state;
		});
	});

	subscriptions.subscribeFrontendMessage("UpdateDocumentLoadProgress", (data) => {
		// Every decode reports progress, including those of documents restored in the background
		if (import.meta.env.MODE !== "native") markOpening(data.documentId);
		updateLoadProgress(data.documentId, data.stage);
	});

	subscriptions.subscribeFrontendMessage("UpdateDocumentDecoded", (data) => {
		if (import.meta.env.MODE !== "native") decodeFinished(data.documentId);
	});

	function selectTab(id: bigint) {
		if (activeDocumentId === id && !get(documentLoading)) return;
		requestTab(id, () => editor.selectDocument(id));
	}

	subscriptions.subscribeFrontendMessage("TriggerFetchAndOpenDocument", async (data) => {
		try {
			const url = new URL(`demo-artwork/${data.filename}`, document.location.href);
			const response = await fetch(url);
			editor.ingestPicked(data.filename, "", await response.bytes(), "OpenUnique");
		} catch {
			// Needs to be delayed until the end of the current call stack so the existing demo artwork dialog can be closed first, otherwise this dialog won't show
			setTimeout(() => {
				editor.errorDialog("Failed to open document", "The file could not be reached over the internet. You may be offline, or it may be missing.");
			}, 0);
		}
	});

	subscriptions.subscribeFrontendMessage("TriggerBrowse", async ({ options, action }) => {
		const accept = acceptStringFromFilters(options.filters);
		const files = options.multiple ? await upload(accept, "data", true) : [await upload(accept, "data")];
		files.forEach((file) => editor.ingestPicked(file.filename, file.type, file.content, action));
	});

	subscriptions.subscribeFrontendMessage("TriggerSaveDocument", (data) => {
		downloadFile(data.name, data.content);
	});

	subscriptions.subscribeFrontendMessage("TriggerSaveFile", (data) => {
		downloadFile(data.name, data.content);
	});

	subscriptions.subscribeFrontendMessage("UpdateWorkspacePanelLayout", (data) => {
		update((state) => {
			state.panelLayout = data.panelLayout;
			return state;
		});
	});

	subscriptions.subscribeLayoutUpdate("WelcomeScreenButtons", (data) => {
		patchLayout(welcomeScreenButtonsLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("Inspector", (data) => {
		patchLayout(inspectorLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("DataPanel", (data) => {
		patchLayout(dataPanelLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("DataPanelContext", (data) => {
		patchLayout(dataPanelContextLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("DataPanelPath", (data) => {
		patchLayout(dataPanelPathLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("CollaborationPanel", (data) => {
		patchLayout(collaborationPanelLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("LayersPanelControlLeftBar", (data) => {
		patchLayout(layersPanelControlBarLeftLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("LayersPanelBottomLeftBar", (data) => {
		patchLayout(layersPanelBottomBarLeftLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("LayersPanelBottomRightBar", (data) => {
		patchLayout(layersPanelBottomBarRightLayout, data);
	});

	subscriptions.subscribeFrontendMessage("UpdateDocumentLayerStructure", (data) => {
		// The backend resends the structure whenever the graph changes, so an unchanged one is skipped instead of rebuilding the Layers panel
		if (deepEqual(get(store).layerStructure, data.layerStructure)) return;

		update((state) => {
			state.layerStructure = data.layerStructure;
			return state;
		});
	});

	subscriptions.subscribeFrontendMessage("UpdateDocumentLayerDetails", (data) => {
		// Details sent before their layer's row left view would otherwise be kept without the backend updating them
		if (!layersWithDetails.has(String(data.data.id))) return;

		update((state) => {
			state.layerCache.set(String(data.data.id), data.data);
			return state;
		});
	});

	return { subscribe, selectTab };
}

// Keeps only the given layers' details (by ID string), the only ones the backend keeps current, or none if those kept were for another document
export function retainLayerDetails(layerIds: Set<string>, otherDocument: boolean) {
	layersWithDetails = layerIds;
	update((state) => {
		Array.from(state.layerCache.keys()).forEach((id) => {
			if (otherDocument || !layerIds.has(id)) state.layerCache.delete(id);
		});
		return state;
	});
}

export function destroyPortfolioStore() {
	const subscriptions = subscriptionsRouter;
	if (!subscriptions) return;

	subscriptions.unsubscribeFrontendMessage("UpdateOpenDocumentsList");
	subscriptions.unsubscribeFrontendMessage("UpdateActiveDocument");
	subscriptions.unsubscribeFrontendMessage("UpdateDocumentLoadProgress");
	subscriptions.unsubscribeFrontendMessage("UpdateDocumentDecoded");
	documentLoading.set(undefined);
	subscriptions.unsubscribeFrontendMessage("TriggerFetchAndOpenDocument");
	subscriptions.unsubscribeFrontendMessage("TriggerBrowse");
	subscriptions.unsubscribeFrontendMessage("TriggerSaveDocument");
	subscriptions.unsubscribeFrontendMessage("TriggerSaveFile");
	subscriptions.unsubscribeFrontendMessage("UpdateWorkspacePanelLayout");
	subscriptions.unsubscribeLayoutUpdate("WelcomeScreenButtons");
	subscriptions.unsubscribeLayoutUpdate("Inspector");
	subscriptions.unsubscribeLayoutUpdate("DataPanel");
	subscriptions.unsubscribeLayoutUpdate("DataPanelContext");
	subscriptions.unsubscribeLayoutUpdate("DataPanelPath");
	subscriptions.unsubscribeLayoutUpdate("CollaborationPanel");
	subscriptions.unsubscribeLayoutUpdate("LayersPanelControlLeftBar");
	subscriptions.unsubscribeLayoutUpdate("LayersPanelBottomLeftBar");
	subscriptions.unsubscribeLayoutUpdate("LayersPanelBottomRightBar");
	subscriptions.unsubscribeFrontendMessage("UpdateDocumentLayerStructure");
	subscriptions.unsubscribeFrontendMessage("UpdateDocumentLayerDetails");
}
