import { get, writable } from "svelte/store";
import { dialogOpen } from "/src/stores/dialog";
import type { PortfolioStore } from "/src/stores/portfolio";
import type { SubscriptionsRouter } from "/src/subscriptions-router";
import { movePersistedTab, refreshBrowserTabs } from "/src/utility-functions/persistence";
import type { EditorWrapper } from "/wrapper/pkg/graphite_wasm_wrapper";

// Why a window asks the owner for a document: it was focused (honored only if the owner is hidden), or it was edited here
type Intent = "focus" | "edit";

type Notice = { type: "index" } | { type: "release"; id: bigint; request: string; intent: Intent } | { type: "releasing" | "released" | "busy" | "stay"; id: bigint; request: string };

type Enqueue = (action: string, run: () => Promise<void>) => void;
export const editingRequest = writable<{ id: bigint; pending: boolean; error?: string } | undefined>();
let retry: (() => void) | undefined;

export function retrySelectedTab() {
	retry?.();
}

// The channel carries notifications. Only the IndexedDB transaction defines the tab list,
// and only a successful Web Lock acquisition can make a tab editable.
export function createBrowserTabs(editor: EditorWrapper, portfolio: PortfolioStore, subscriptions: SubscriptionsRouter, enqueue: Enqueue, written: Set<bigint>) {
	let channel: BroadcastChannel | undefined;
	try {
		channel = new BroadcastChannel("graphite-document-tabs");
	} catch {
		// Some embedded browsers disallow channels. Refresh on focus and only claim free locks.
	}
	let started = false;
	let closed = false;
	let refreshing = false;
	// Whether the latest tab list write succeeded, which a handoff confirms before its lock is released
	let indexWritten = false;
	// A document this window asked for, which the owner only hands over while the request's lock is held
	let pending: { id: bigint; request: string; intent: Intent; askedOwner: boolean; handingOver: boolean; timeout: number; done: () => void } | undefined;
	const send = (event: Notice) => {
		if (!closed) channel?.postMessage(event);
	};

	function refresh() {
		if (closed || !started || refreshing) return;
		refreshing = true;
		enqueue("update the tab list", async () => {
			refreshing = false;
			if (!closed) await refreshBrowserTabs(editor, written, () => !closed);
		});
	}

	let selected: bigint | undefined;
	let timer: number | undefined;
	const visible = () => document.visibilityState === "visible";
	const focused = () => visible() && document.hasFocus();
	const shown = (id: bigint) => !closed && started && selected === id && visible();

	// Shows the document read-only, for whatever its owner keeps
	function view(id: bigint) {
		if (shown(id)) editor.viewDocument(id);
	}

	// Ends the request, showing the document read-only unless it was acquired
	function finish(error?: string, acquired = false) {
		if (!pending) return;
		const id = pending.id;
		// A claim still in flight then lets the document go instead of taking it for a request nobody waits on
		if (!acquired) editor.cancelClaim(id, pending.request);
		window.clearTimeout(pending.timeout);
		pending.done();
		pending = undefined;
		editingRequest.set(error ? { id, pending: false, error } : undefined);
		if (error) window.setTimeout(() => editingRequest.update((current) => (current?.error === error ? undefined : current)), 5000);
		if (!acquired) view(id);
	}

	function claim(id: bigint, request: string) {
		const current = () => shown(id) && pending?.request === request;
		enqueue("check document access", async () => {
			if (!current()) return;
			await refreshBrowserTabs(editor, written, () => !closed);
			if (current()) editor.claimDocument(id, request);
		});
	}

	function requestDocument(id: bigint, intent: Intent) {
		if (!shown(id) || pending) return;
		if (!navigator.locks) {
			view(id);
			return;
		}
		const name = "graphite-transfer-" + crypto.randomUUID();
		// A queued message can reach a suspended owner much later. This lock expires on blur, timeout or window destruction.
		void navigator.locks
			.request(name, () => {
				if (!shown(id) || pending) return;
				// Focus may have moved away while the lock was being granted
				if (intent === "focus" && !focused()) {
					view(id);
					return;
				}
				return new Promise<void>((done) => {
					// A focused window waits only briefly for an owner that may be frozen before showing the document read-only
					const wait = intent === "focus" ? 5000 : 15000;
					const timeout = window.setTimeout(() => finish(intent === "edit" ? "The other window hasn’t responded. Try editing again." : undefined), wait);
					pending = { id, request: name, intent, askedOwner: false, handingOver: false, timeout, done };
					editingRequest.set({ id, pending: true });
					claim(id, name);
				});
			})
			.catch(() => view(id));
	}

	// Arriving at a locked tab takes its document if it's free or its owner is hidden, and otherwise shows it read-only.
	// A short delay avoids loading every tab passed through while switching quickly.
	function arrive() {
		window.clearTimeout(timer);
		if (pending && !shown(pending.id)) finish();
		const id = selected;
		if (id === undefined || !shown(id) || pending) return;
		timer = window.setTimeout(() => {
			if (!shown(id) || pending) return;
			if (focused()) requestDocument(id, "focus");
			else view(id);
		}, 120);
	}
	retry = arrive;

	const unsubscribe = portfolio.subscribe((state) => {
		const id = state.documents[state.activeDocumentIndex]?.id;
		const locked = id !== undefined && state.lockedDocuments.has(id) ? id : undefined;
		if (selected === locked) return;
		selected = locked;
		editingRequest.set(undefined);
		arrive();
	});

	function resume() {
		if (focused()) refresh();
		arrive();
	}
	function blur() {
		window.clearTimeout(timer);
		finish();
	}

	window.addEventListener("focus", resume);
	window.addEventListener("pageshow", resume);
	window.addEventListener("blur", blur);
	document.addEventListener("visibilitychange", resume);

	if (channel)
		channel.onmessage = ({ data }: MessageEvent<Notice>) => {
			if (data.type === "index") {
				refresh();
				return;
			}
			const { id, request } = data;
			if (data.type === "release") {
				const state = get(portfolio);
				if (state.lockedDocuments.has(id) || !state.documents.some((doc) => doc.id === id)) return;
				const intent = data.intent;
				enqueue("transfer the document", async () => {
					if (closed) return;
					const { held } = await navigator.locks.query();
					if (closed || !held?.some((lock) => lock.name === request)) return;
					const current = get(portfolio);
					// An open dialog, like a close confirmation, could act on the document after another window changed it
					if (!written.has(id) || dialogOpen() || (focused() && current.documents[current.activeDocumentIndex]?.id === id)) send({ type: "busy", id, request });
					// Someone looking at this window may be using the document shown in it, so only an edit elsewhere moves that one
					else if (intent === "focus" && visible() && current.documents[current.activeDocumentIndex]?.id === id) send({ type: "stay", id, request });
					else editor.releaseDocument(id, request);
				});
				return;
			}
			if (data.type === "released") {
				// The lock is free now, even when the release answered an earlier request from this window
				if (pending?.id === id) claim(id, pending.request);
				else if (selected === id) arrive();
				return;
			}
			if (pending?.request !== request || pending.id !== id) return;
			if (data.type === "releasing") {
				// Storing a large document can take a while, which a read-only copy decoded meanwhile would only slow down
				pending.handingOver = true;
				window.clearTimeout(pending.timeout);
				pending.timeout = window.setTimeout(() => finish(pending?.intent === "edit" ? "The other window hasn’t finished handing over the document. Try editing again." : undefined), 60000);
				return;
			}
			if (data.type === "stay") {
				// An edit made since then is waiting on its own answer
				if (pending.intent === "focus") finish();
			} else finish(pending.intent === "edit" ? "The other window is busy or couldn’t save. Finish editing there and try again." : undefined);
		};

	subscriptions.subscribeFrontendMessage("TriggerDocumentAccess", ({ documentId: id, request, status }) => {
		if (status === "edit") {
			// An edit while a focus request is underway turns it into a request the owner can't decline for being visible
			if (pending?.id === id && pending.intent === "focus") {
				pending.intent = "edit";
				// A handover already underway keeps its longer deadline
				if (!pending.handingOver) {
					window.clearTimeout(pending.timeout);
					pending.timeout = window.setTimeout(() => finish("The other window hasn’t responded. Try editing again."), 15000);
					if (pending.askedOwner) send({ type: "release", id, request: pending.request, intent: "edit" });
				}
			} else requestDocument(id, "edit");
			return;
		}
		if (status === "indexing") {
			send({ type: "releasing", id, request });

			// Answered behind the tab list write that carries the document's final saved state, or as a failure if that write stalls
			let answered = false;
			const answer = (written: boolean) => {
				if (answered) return;
				answered = true;
				editor.releasingDocumentIndexed(id, request, written);
			};
			const deadline = window.setTimeout(() => answer(false), 10000);
			enqueue("transfer the document", async () => {
				window.clearTimeout(deadline);
				answer(indexWritten);
			});
			return;
		}
		if (status === "released") {
			// Relinquishing ownership is not a close. Forget this ID in queue order before
			// processing the next snapshot, otherwise that snapshot would delete its metadata.
			enqueue("transfer the document", async () => {
				written.delete(id);
				send({ type: "released", id, request });
				if (selected === id) arrive();
			});
			return;
		}
		if (status === "busy") {
			send({ type: "busy", id, request });
			return;
		}
		if (pending?.request !== request || pending.id !== id) return;
		if (status === "acquired") finish(undefined, true);
		else if (status === "held" && !pending.askedOwner && channel) {
			pending.askedOwner = true;
			send({ type: "release", id, request, intent: pending.intent });
		} else if (pending.intent === "edit") finish("The document can’t be moved from the other browser tab right now. Close it there, then try again.");
		else finish();
	});

	// Called after each attempt to write the index, including failed ones, so a storage error can't leave every tab read-only
	function committed(changed: boolean, succeeded: boolean) {
		indexWritten = succeeded;
		if (changed) send({ type: "index" });
		if (!started || changed) {
			const first = !started;
			started = true;
			refresh();
			if (first) arrive();
		}
	}

	function move(id: bigint, before: bigint | undefined) {
		enqueue("reorder tabs", async () => {
			if (await movePersistedTab(id, before)) send({ type: "index" });
			refresh();
		});
	}

	function destroy() {
		closed = true;
		window.removeEventListener("focus", resume);
		window.removeEventListener("pageshow", resume);
		window.removeEventListener("blur", blur);
		document.removeEventListener("visibilitychange", resume);
		unsubscribe();
		blur();
		editingRequest.set(undefined);
		retry = undefined;
		channel?.close();
		subscriptions.unsubscribeFrontendMessage("TriggerDocumentAccess");
	}
	return { committed, move, destroy };
}
