import { createCrashDialog } from "/src/stores/dialog";
import type { SubscriptionsRouter } from "/src/subscriptions-router";
import { resetWasmStack } from "/src/utility-functions/wasm-loader";
import { reportTrap, reportUncaughtError } from "/wrapper/pkg/graphite_wasm_wrapper";

let subscriptionsRouter: SubscriptionsRouter | undefined = undefined;

// Running out of memory traps without reaching Rust's panic hook
function reportWasmTrap(error: unknown) {
	// Overflowing the call stack isn't a trap but an ordinary error, of a different kind in each browser
	if (!(error instanceof WebAssembly.RuntimeError)) {
		const stoppedGraph = reportUncaughtError(String(error));
		if (stoppedGraph) resetWasmStack();
		return;
	}

	if (!reportTrap()) return;

	const details = `The editor stopped unexpectedly while running WebAssembly.\n\n${error.stack || error.message}`;

	// eslint-disable-next-line no-console
	console.error(details);

	createCrashDialog(details);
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
	window.addEventListener("error", onError);
	window.addEventListener("unhandledrejection", onRejection);

	subscriptions.subscribeFrontendMessage("DisplayDialogPanic", (data) => {
		// `Error.stackTraceLimit` is only available in V8/Chromium
		const previousStackTraceLimit = Error.stackTraceLimit;
		Error.stackTraceLimit = Infinity;
		const stackTrace = new Error().stack || "";
		Error.stackTraceLimit = previousStackTraceLimit;

		const panicDetails = `${data.panicInfo}${stackTrace ? `\n\n${stackTrace}` : ""}`;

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
	if (!newModule) return;
	const subscriptions = subscriptionsRouter;
	destroyPanicManager();
	if (subscriptions) newModule.createPanicManager(subscriptions);
});
