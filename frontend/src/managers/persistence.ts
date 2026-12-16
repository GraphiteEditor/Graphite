import { createBrowserTabs } from "/src/managers/browser-tabs";
import { editorStopped, reportWasmTrap } from "/src/managers/panic";
import { documentsThatStoppedOpening, forgetPageOpenings, holdPageLock } from "/src/stores/document-loading";
import type { PortfolioStore } from "/src/stores/portfolio";
import type { SubscriptionsRouter } from "/src/subscriptions-router";
import { saveEditorPreferences, loadEditorPreferences, writePersistedState, readPersistedState } from "/src/utility-functions/persistence";
import type { EditorWrapper } from "/wrapper/pkg/graphite_wasm_wrapper";

let browserTabs: ReturnType<typeof createBrowserTabs> | undefined;

export function moveBrowserTab(id: bigint, before: bigint | undefined) {
	browserTabs?.move(id, before);
}

// Reloading after a crash also leaves the page, so the documents being opened are only forgotten if the editor didn't stop
function onPageHide() {
	if (!editorStopped()) forgetPageOpenings();
}

let subscriptionsRouter: SubscriptionsRouter | undefined = undefined;
let editorWrapper: EditorWrapper | undefined = undefined;
let portfolioStore: PortfolioStore | undefined = undefined;

export function createPersistenceManager(subscriptions: SubscriptionsRouter, editor: EditorWrapper, portfolio: PortfolioStore) {
	destroyPersistenceManager();

	subscriptionsRouter = subscriptions;
	editorWrapper = editor;
	portfolioStore = portfolio;

	// Run persistence operations in request order
	const writtenDocuments = new Set<bigint>();
	let tail: Promise<void> = Promise.resolve();
	const reported = new Set<string>();
	const enqueue = (action: string, operation: () => Promise<void>) => {
		tail = tail.then(async () => {
			try {
				await operation();
				reported.delete(action);
			} catch (error) {
				// A rejected queue operation is already caught here, so window.unhandledrejection doesn't see a trap
				if (error instanceof WebAssembly.RuntimeError) {
					reportWasmTrap(error);
					return;
				}
				if (reported.has(action)) return;
				reported.add(action);
				editor.errorDialog("Browser storage unavailable", `Graphite couldn't ${action}. Save any open work to a file before reloading.\n\n${String(error)}`);
			}
		});
	};

	subscriptions.subscribeFrontendMessage("TriggerUpdatePreferences", (data) => enqueue("save preferences", () => saveEditorPreferences(data.preferences)));

	subscriptions.subscribeFrontendMessage("TriggerLoadPreferences", () => enqueue("load preferences", () => loadEditorPreferences(editor)));

	if (import.meta.env.MODE !== "native") browserTabs = createBrowserTabs(editor, portfolio, subscriptions, enqueue, writtenDocuments);

	subscriptions.subscribeFrontendMessage("TriggerPersistenceWriteState", (data) =>
		enqueue("save the tab list", async () => {
			let changed = false;
			let succeeded = false;
			try {
				changed = await writePersistedState(data.state, writtenDocuments);
				succeeded = true;
			} finally {
				browserTabs?.committed(changed, succeeded);
			}
		}),
	);

	subscriptions.subscribeFrontendMessage("TriggerPersistenceReadState", () =>
		enqueue("restore the tab list", async () => {
			if (import.meta.env.MODE !== "native") (await documentsThatStoppedOpening()).forEach((id) => editor.holdBackDocument(id));
			await readPersistedState(editor);
		}),
	);
	window.addEventListener("pagehide", onPageHide);
	if (import.meta.env.MODE !== "native") holdPageLock();

	subscriptions.subscribeFrontendMessage("TriggerOpenLaunchDocuments", async () => {
		// TODO: Could be used to load documents from URL params or similar on launch
	});
}

export function destroyPersistenceManager() {
	const subscriptions = subscriptionsRouter;
	if (!subscriptions) return;

	browserTabs?.destroy();
	browserTabs = undefined;
	window.removeEventListener("pagehide", onPageHide);
	subscriptions.unsubscribeFrontendMessage("TriggerUpdatePreferences");
	subscriptions.unsubscribeFrontendMessage("TriggerLoadPreferences");
	subscriptions.unsubscribeFrontendMessage("TriggerPersistenceWriteState");
	subscriptions.unsubscribeFrontendMessage("TriggerPersistenceReadState");
	subscriptions.unsubscribeFrontendMessage("TriggerOpenLaunchDocuments");
}

// Self-accepting HMR: tear down the old instance and re-create with the new module's code
import.meta.hot?.accept((newModule) => {
	// A failed update brings no module, so the current instance keeps running
	if (!newModule) return;
	const [subscriptions, editor, portfolio] = [subscriptionsRouter, editorWrapper, portfolioStore];
	destroyPersistenceManager();
	if (subscriptions && editor && portfolio) newModule.createPersistenceManager(subscriptions, editor, portfolio);
});
