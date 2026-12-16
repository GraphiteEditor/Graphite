import { createCrashDialog } from "/src/stores/dialog";
import { loadingDiagnostic } from "/src/stores/document-loading";
import type { SubscriptionsRouter } from "/src/subscriptions-router";

let subscriptionsRouter: SubscriptionsRouter | undefined = undefined;
let reported = false;

export function editorStopped(): boolean {
	return reported;
}

// Allocation failures can trap without reaching Rust's panic hook. This includes exceptions from
// the frame callback and rejections from asynchronous document recovery.
export function reportWasmTrap(error: unknown) {
	if (reported || !(error instanceof WebAssembly.RuntimeError)) return;
	reported = true;
	createCrashDialog(`The editor stopped unexpectedly while running WebAssembly.${loadingDiagnostic()}\n\n${error.stack || error.message}`);
}

function onError(event: ErrorEvent) {
	reportWasmTrap(event.error);
}

function onRejection(event: PromiseRejectionEvent) {
	reportWasmTrap(event.reason);
}

export function createPanicManager(subscriptions: SubscriptionsRouter) {
	destroyPanicManager();

	subscriptionsRouter = subscriptions;
	reported = false;
	window.addEventListener("error", onError);
	window.addEventListener("unhandledrejection", onRejection);

	subscriptions.subscribeFrontendMessage("DisplayDialogPanic", (data) => {
		reported = true;
		// `Error.stackTraceLimit` is only available in V8/Chromium
		const previousStackTraceLimit = Error.stackTraceLimit;
		Error.stackTraceLimit = Infinity;
		const stackTrace = new Error().stack || "";
		Error.stackTraceLimit = previousStackTraceLimit;

		const panicDetails = `${data.panicInfo}${loadingDiagnostic()}${stackTrace ? `\n\n${stackTrace}` : ""}`;

		// eslint-disable-next-line no-console
		console.error(panicDetails);

		createCrashDialog(panicDetails);
	});
}

export function destroyPanicManager() {
	const subscriptions = subscriptionsRouter;
	if (!subscriptions) return;

	subscriptions.unsubscribeFrontendMessage("DisplayDialogPanic");
	window.removeEventListener("error", onError);
	window.removeEventListener("unhandledrejection", onRejection);
}

// Self-accepting HMR: tear down the old instance and re-create with the new module's code
import.meta.hot?.accept((newModule) => {
	// A failed update brings no module, so the current instance keeps running
	if (!newModule) return;
	const subscriptions = subscriptionsRouter;
	destroyPanicManager();
	if (subscriptions) newModule.createPanicManager(subscriptions);
});
