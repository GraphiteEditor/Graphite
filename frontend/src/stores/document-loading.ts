import { get, writable } from "svelte/store";

// Keep the requested tab separate from the backend's active document. The latter still owns input,
// layers, and persistence until the selection is acknowledged.
type Transition = { id: bigint; phase: "selecting" | "loading" | "rendering"; stage: string; began: number; started: number; previous?: string };
export const documentLoading = writable<Transition | undefined>(undefined);

// A tab shown as a placeholder while waiting on another window, with the time its switch began, kept for the load that may follow
let waiting: { id: bigint; began: number } | undefined;

// Each stage of the same document keeps the time its switch began
function begin(id: bigint, phase: Transition["phase"], stage: string) {
	const last = get(documentLoading);
	const continuing = last?.id === id;
	// A tab left after decoding, before its first frame, is no longer being opened
	if (last && !continuing && last.phase === "rendering") removeMarks([openingKey(pageToken, last.id)]);
	const waited = phase !== "selecting" && waiting?.id === id ? waiting.began : undefined;
	waiting = undefined;
	const previous = phase !== "selecting" && continuing ? last.stage : undefined;
	const now = performance.now();
	const transition = { id, phase, stage, began: continuing ? last.began : waited || now, started: now, previous };
	documentLoading.set(transition);
	return transition;
}

// Replaces the tab's loading state with a placeholder, keeping its switch's start time if it's waiting on the window that owns it
export function settleTab(id: bigint, waitingOnOwner: boolean) {
	const pending = get(documentLoading);
	if (pending?.phase === "selecting" && pending.id !== id) return;
	// A repeated acknowledgment, like one sent after reordering tabs, keeps the time already kept
	if (waitingOnOwner && pending?.id === id) waiting = { id, began: pending.began };
	else if (!waitingOnOwner || waiting?.id !== id) waiting = undefined;
	documentLoading.set(undefined);
}

export function requestTab(id: bigint, select: () => void) {
	if (import.meta.env.MODE === "native") {
		select();
		return;
	}

	// Give the browser a paint before synchronous Wasm work. A newer click supersedes this one.
	const request = begin(id, "selecting", "Switching document…");
	requestAnimationFrame(() => {
		setTimeout(() => {
			if (get(documentLoading) === request) select();
		}, 0);
	});
}

export function acknowledgeTab(id: bigint, loading: boolean, changed: boolean) {
	if (import.meta.env.MODE === "native") return;
	const pending = get(documentLoading);
	if (pending?.phase === "selecting" && pending.id !== id) return;
	if (!changed && !pending) return;

	// A repeated acknowledgment, like the one sent after reordering tabs, continues the same stage
	const phase = loading ? "loading" : "rendering";
	if (pending?.id === id && pending.phase === phase) return;
	begin(id, phase, loading ? "Opening document…" : "Preparing to render…");
	markOpening(id);
}

export function updateLoadProgress(id: bigint, stage: string) {
	const pending = get(documentLoading);
	if (pending && pending.id === id && pending.phase !== "selecting" && pending.stage !== stage) begin(id, pending.phase, stage);
}

// Ends the rendering phase of the given document, or of whichever document is rendering, and returns whether one ended.
// One that ended without rendering didn't stop the editor, though another page that stopped while opening it may have.
export function finishRender(id?: bigint, rendered = true): boolean {
	const pending = get(documentLoading);
	if (pending?.phase !== "rendering" || (id !== undefined && pending.id !== id)) return false;
	documentLoading.set(undefined);
	if (rendered) unmarkOpening(pending.id);
	else removeMarks([openingKey(pageToken, pending.id)]);
	return true;
}

// =================================================================
// Documents being opened, remembered across a crash of the editor
// =================================================================

// Opening a document that exhausts memory stops the editor, so the next start leaves it unopened rather than repeating the crash.
// Each page marks what it's opening under keys of its own, so pages can't overwrite each other's, and holds a lock named for its token while it lives.
const OPENING_PREFIX = "graphite-opening:";
const PAGE_LOCK_PREFIX = "graphite-page-";
const pageToken = crypto.randomUUID();
// Marks of pages that stopped, by document ID, cleared once this page opens that document
const abandoned = new Map<string, string[]>();

function openingKey(token: string, id: bigint): string {
	return `${OPENING_PREFIX}${token}:${id}`;
}

function openingMarks(): { key: string; token: string; id: string }[] {
	try {
		return Array.from({ length: localStorage.length }, (_, index) => localStorage.key(index) || "").flatMap((key) => {
			if (!key.startsWith(OPENING_PREFIX)) return [];
			const [token, id] = key.slice(OPENING_PREFIX.length).split(":");
			return token && id ? [{ key, token, id }] : [];
		});
	} catch {
		// Unreadable marks only give up the guard
		return [];
	}
}

function removeMarks(keys: string[]) {
	try {
		keys.forEach((key) => localStorage.removeItem(key));
	} catch {
		// Storage may be unavailable, which only gives up the guard
	}
}

export function markOpening(id: bigint) {
	try {
		localStorage.setItem(openingKey(pageToken, id), "");
	} catch {
		// Storage may be unavailable, which only gives up the guard
	}
}

// A document decoded out of view, like one restored in the background, is no longer being opened
export function decodeFinished(id: bigint) {
	if (get(documentLoading)?.id !== id) removeMarks([openingKey(pageToken, id)]);
}

// Opening the document worked, so a page that stopped while opening it no longer holds it back
function unmarkOpening(id: bigint) {
	removeMarks([openingKey(pageToken, id), ...(abandoned.get(String(id)) || [])]);
	abandoned.delete(String(id));
}

// A document gone from the list isn't being opened here, though one that failed to open may still be held back by others' marks
export function forgetOpening(id: bigint) {
	removeMarks([openingKey(pageToken, id)]);
}

// A page leaving normally didn't crash on what it was opening
export function forgetPageOpenings() {
	removeMarks(openingMarks().flatMap((mark) => (mark.token === pageToken ? [mark.key] : [])));
}

export function holdPageLock() {
	void navigator.locks?.request(PAGE_LOCK_PREFIX + pageToken, () => new Promise<void>(() => {}));
}

// Documents marked by pages that are gone without leaving normally, so the editor stopped while they opened
export async function documentsThatStoppedOpening(): Promise<bigint[]> {
	const held = navigator.locks ? (await navigator.locks.query()).held : undefined;
	const live = new Set((held || []).flatMap((lock) => (lock.name?.startsWith(PAGE_LOCK_PREFIX) ? [lock.name.slice(PAGE_LOCK_PREFIX.length)] : [])));
	const stopped = new Set<bigint>();
	openingMarks().forEach(({ key, token, id }) => {
		if (live.has(token)) return;
		try {
			stopped.add(BigInt(id));
		} catch {
			return;
		}
		abandoned.set(id, [...(abandoned.get(id) || []), key]);
	});
	return Array.from(stopped);
}

// Do not include document names, paths, or artwork in a support report
export function loadingDiagnostic(): string {
	const pending = get(documentLoading);
	if (!pending) return "";
	const now = performance.now();
	const previous = pending.previous ? `\nPrevious stage: ${pending.previous}` : "";
	return `\n\nLast document stage: ${pending.stage} (${Math.round(now - pending.started)} ms of ${Math.round(now - pending.began)} ms)${previous}`;
}
