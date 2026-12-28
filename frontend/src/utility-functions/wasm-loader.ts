import init from "/wrapper/pkg/graphite_wasm_wrapper";
import wasmBinaryUrl from "/wrapper/pkg/graphite_wasm_wrapper_bg.wasm?url";

let stackPointer: WebAssembly.Global | undefined = undefined;
let emptyStackPointer = 0;

export async function initWasm() {
	const wasm = await loadWasm().catch((cause: unknown) => {
		// A connection can fail during the initial fetch or while reading the response stream.
		if (cause instanceof TypeError) throw new Error("The editor couldn't be loaded. Check your internet connection and reload the page.", { cause });
		if (typeof WebAssembly !== "undefined" && cause instanceof WebAssembly.CompileError) {
			throw new Error("Your browser couldn't read the editor files. Reload the page or try a different browser.", { cause });
		}
		throw cause;
	});

	if ("__stack_pointer" in wasm && wasm.__stack_pointer instanceof WebAssembly.Global) {
		stackPointer = wasm.__stack_pointer;
		emptyStackPointer = stackPointer.value;
	}

	return wasm;
}

// Reclaims the stack memory of Wasm code that an error stopped, which nothing else does since the error doesn't unwind Wasm's own stack.
// This must only be called while no Wasm code is running, as its memory would be overwritten.
export function resetWasmStack() {
	if (stackPointer) stackPointer.value = emptyStackPointer;
}

// Loads the editor's Wasm module, rejoining the parts that CI deployments split the binary into
// to fit under the single-file size limit (see `wasmSplitting` in `vite.config.ts`)
async function loadWasm() {
	if (__WASM_PART_COUNT__ <= 1 && __WASM_SIZE__ === 0) return init();

	const partUrls = __WASM_PART_COUNT__ <= 1 ? [wasmBinaryUrl] : Array.from({ length: __WASM_PART_COUNT__ }, (_, index) => wasmBinaryUrl.replace(/\.wasm$/, `-part${index}.wasm`));
	// Read the parts straight from the service worker's precache when it has them
	const partResponses = (await cachedParts(partUrls)) || downloadParts(partUrls);

	// eslint-disable-next-line camelcase
	if (partResponses.length === 1) return init({ module_or_path: await partResponses[0] });

	// Rejoin the parts and hand them to wasm-bindgen as a single response, with the MIME type needed for streaming compilation
	const parts = await Promise.all(partResponses.map(async (response) => (await response).blob()));
	const joined = new Response(new Blob(parts), { headers: { "Content-Type": "application/wasm" } });
	// eslint-disable-next-line camelcase
	return init({ module_or_path: joined });
}

async function cachedParts(urls: string[]): Promise<Response[] | undefined> {
	try {
		const responses = await Promise.all(urls.map((url) => caches.match(url)));
		if (responses.every((response): response is Response => response !== undefined)) return responses;
	} catch {
		// Cache Storage is unavailable, such as in some private windows
	}
	return undefined;
}

function downloadParts(urls: string[]): Promise<Response>[] {
	const trackProgress = trackDownloadProgress();

	return urls.map(async (url) => {
		const response = await fetch(url);
		if (!response.ok) throw new Error(`The editor download failed (HTTP ${response.status}). Reload the page to try again.`, { cause: response });
		return trackProgress(response);
	});
}

function trackDownloadProgress(): (response: Response) => Response {
	let loadedBytes = 0;
	const updateProgress = showDownloadProgress();

	return (response) => {
		if (!response.body) return response;

		const counter = new TransformStream<Uint8Array, Uint8Array>({
			transform(chunk, controller) {
				loadedBytes += chunk.byteLength;
				updateProgress?.(Math.min(loadedBytes / __WASM_SIZE__, 1));
				controller.enqueue(chunk);
			},
		});
		return new Response(response.body.pipeThrough(counter), { status: response.status, statusText: response.statusText, headers: response.headers });
	};
}

function showDownloadProgress(): ((progress: number) => void) | undefined {
	const screen = document.querySelector("[data-loading-screen]");
	const strokes = screen?.querySelector<SVGGElement>("[data-loading-strokes]");
	const label = screen?.querySelector("[data-loading-label]");
	if (!screen || !label) return;

	// The strokes ship in this bundle, so the initial HTML only needs the sketch and the three looping contours.
	screen.setAttribute("aria-label", "Downloading Graphite");
	screen.setAttribute("aria-valuenow", "0");
	label.textContent = "0%";
	const animate = strokes && !matchMedia("(prefers-reduced-motion: reduce)").matches;
	if (animate) {
		screen.classList.add("downloading");
		strokes.innerHTML = __LOADING_STROKES__;
	}

	let target = 0;
	let filtered = 0;
	let drawn = 0;
	let frame: number | undefined;
	let lastTime = 0;

	const draw = (now: number) => {
		frame = undefined;
		if (!strokes?.isConnected) return;

		// Two short exponential filters soften both the jumps in progress and the changes in drawing speed.
		const weight = 1 - Math.exp(-Math.max(0, now - lastTime) / 55);
		lastTime = now;
		filtered += (target - filtered) * weight;
		drawn += (filtered - drawn) * weight;
		if (target - drawn > 0.0001) {
			frame = requestAnimationFrame(draw);
		} else {
			filtered = target;
			drawn = target;
		}
		strokes.style.setProperty("--loading-progress", String(drawn));
	};

	return (progress) => {
		if (!screen.isConnected) return;
		if (progress === 1) {
			// Never hold up initialization to finish an animation.
			if (frame !== undefined) cancelAnimationFrame(frame);
			strokes?.style.setProperty("--loading-progress", "1");
			label.textContent = "Starting…";
			screen.setAttribute("aria-label", "Starting Graphite");
			screen.removeAttribute("aria-valuenow");
			return;
		}

		const percent = Math.floor(progress * 100);
		if (percent !== Math.floor(target * 100)) {
			label.textContent = `${percent}%`;
			screen.setAttribute("aria-valuenow", String(percent));
		}
		target = progress;
		if (animate && frame === undefined) {
			lastTime = performance.now();
			frame = requestAnimationFrame(draw);
		}
	};
}
