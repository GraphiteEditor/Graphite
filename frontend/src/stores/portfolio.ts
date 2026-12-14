import { SvelteMap } from "svelte/reactivity";
import { get, writable } from "svelte/store";
import type { Writable } from "svelte/store";
import type { SubscriptionsRouter } from "/src/subscriptions-router";
import { acceptStringFromFilters, downloadFile, upload } from "/src/utility-functions/files";
import { createLayout } from "/src/utility-functions/layout-state.svelte";
import { deepEqual, patchLayout } from "/src/utility-functions/widgets";
import type { EditorWrapper, DocumentInfo, JoinStage, LayerPanelEntry, LayerStructureEntry, Layout, WorkspacePanelLayout } from "/wrapper/pkg/graphite_wasm_wrapper";

export type PortfolioStore = ReturnType<typeof createPortfolioStore>;

type PortfolioStoreState = {
	unsaved: boolean;
	documents: DocumentInfo[];
	loadingDocuments: Set<bigint>;
	joiningDocuments: Map<bigint, JoinStage>;
	activeDocumentIndex: number;
	requestedDocumentId: bigint | undefined;
	// The document whose tab should start being renamed, until its panel does so
	documentToRename: bigint | undefined;
	panelLayout: WorkspacePanelLayout;
	layerCache: SvelteMap<string, LayerPanelEntry>;
	layerStructure: LayerStructureEntry[];
};
const initialState: PortfolioStoreState = {
	unsaved: false,
	documents: [],
	loadingDocuments: new Set(),
	joiningDocuments: new Map(),
	activeDocumentIndex: 0,
	requestedDocumentId: undefined,
	documentToRename: undefined,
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
export const paletteLayout = persistedLayout("paletteLayout");
export const palettePanelBottomLeftBarLayout = persistedLayout("palettePanelBottomLeftBarLayout");
export const palettePanelBottomRightBarLayout = persistedLayout("palettePanelBottomRightBarLayout");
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

	// A store kept across a hot reload gains the fields added since
	update((state) => ({ ...initialState, ...state }));

	subscriptions.subscribeFrontendMessage("UpdateOpenDocumentsList", (data) => {
		update((state) => {
			const activeDocumentId = state.documents[state.activeDocumentIndex]?.id;
			state.documents = data.openDocuments;
			state.loadingDocuments = new Set(data.loadingDocuments);

			const movedActiveIndex = state.documents.findIndex((doc) => doc.id === activeDocumentId);
			if (movedActiveIndex !== -1) state.activeDocumentIndex = movedActiveIndex;
			else state.activeDocumentIndex = Math.max(0, Math.min(state.activeDocumentIndex, state.documents.length - 1));
			return state;
		});
	});

	subscriptions.subscribeFrontendMessage("UpdateJoiningDocuments", (data) => {
		update((state) => {
			state.joiningDocuments = new Map(data.joiningDocuments.map((joining) => [joining.document_id, joining.stage]));
			return state;
		});
	});

	subscriptions.subscribeFrontendMessage("UpdateActiveDocument", (data) => {
		update((state) => {
			// Assume we receive a correct document id
			const activeId = state.documents.findIndex((doc) => doc.id === data.documentId);
			state.activeDocumentIndex = activeId;
			state.requestedDocumentId = undefined;
			return state;
		});
	});

	subscriptions.subscribeFrontendMessage("TriggerDocumentTabRename", (data) => {
		update((state) => {
			state.documentToRename = data.documentId;
			return state;
		});
	});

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

	subscriptions.subscribeLayoutUpdate("Palette", (data) => {
		patchLayout(paletteLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("PalettePanelBottomLeftBar", (data) => {
		patchLayout(palettePanelBottomLeftBarLayout, data);
	});

	subscriptions.subscribeLayoutUpdate("PalettePanelBottomRightBar", (data) => {
		patchLayout(palettePanelBottomRightBarLayout, data);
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

	// The clicked tab highlights first, and is selected once the browser has painted it unless another selection came first
	function selectDocument(documentId: bigint) {
		update((state) => {
			state.requestedDocumentId = documentId;
			return state;
		});

		requestAnimationFrame(() => {
			setTimeout(() => {
				if (get(store).requestedDocumentId === documentId) editor.selectDocument(documentId);
			}, 0);
		});
	}

	/// Gives the document whose tab should start being renamed, only once per request.
	function takeDocumentToRename(): bigint | undefined {
		const documentId = get(store).documentToRename;
		if (documentId !== undefined) {
			update((state) => {
				state.documentToRename = undefined;
				return state;
			});
		}
		return documentId;
	}

	return { subscribe, selectDocument, takeDocumentToRename };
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
	subscriptions.unsubscribeFrontendMessage("UpdateJoiningDocuments");
	subscriptions.unsubscribeFrontendMessage("UpdateActiveDocument");
	subscriptions.unsubscribeFrontendMessage("TriggerDocumentTabRename");
	subscriptions.unsubscribeFrontendMessage("TriggerFetchAndOpenDocument");
	subscriptions.unsubscribeFrontendMessage("TriggerBrowse");
	subscriptions.unsubscribeFrontendMessage("TriggerSaveDocument");
	subscriptions.unsubscribeFrontendMessage("TriggerSaveFile");
	subscriptions.unsubscribeFrontendMessage("UpdateWorkspacePanelLayout");
	subscriptions.unsubscribeLayoutUpdate("WelcomeScreenButtons");
	subscriptions.unsubscribeLayoutUpdate("Inspector");
	subscriptions.unsubscribeLayoutUpdate("Palette");
	subscriptions.unsubscribeLayoutUpdate("PalettePanelBottomLeftBar");
	subscriptions.unsubscribeLayoutUpdate("PalettePanelBottomRightBar");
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
