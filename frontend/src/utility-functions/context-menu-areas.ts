// Areas of the app with a context menu of their own, marked with `data-context-menu-area` naming the kind of area and `data-context-menu-id` for the one it's about,
// like a layer row's `data-context-menu-area="Layer" data-context-menu-id={id}`. A right-click opens the innermost area's menu.

import { targetIsTextField } from "/src/utility-functions/input";
import type { ContextMenuArea } from "/wrapper/pkg/graphite_wasm_wrapper";

/// The menu of the innermost area around an element, unless it's a text field, which keeps the browser's menu for editing its text.
export function contextMenuAreaAt(target: EventTarget | undefined): ContextMenuArea | undefined {
	if (!(target instanceof Element) || targetIsTextField(target)) return undefined;

	const element = target.closest("[data-context-menu-area]");
	if (!element) return undefined;

	const kind = element.getAttribute("data-context-menu-area");
	const parseId = (attribute: string) => {
		const id = element.getAttribute(attribute) || "";
		return /^\d+$/.test(id) ? BigInt(id) : undefined;
	};
	const parsedId = parseId("data-context-menu-id");

	// A chain node also names the layer whose chain it's in
	const layer = parseId("data-context-menu-layer-id");
	if (kind === "ChainNode" && parsedId !== undefined && layer !== undefined) return { ChainNode: { layer, node: parsedId } };

	if (kind === "Layer" && parsedId !== undefined) return { Layer: { id: parsedId } };
	if (kind === "DocumentTab" && parsedId !== undefined) return { DocumentTab: { id: parsedId } };
	if (kind === "LayersPanel") return "LayersPanel";
	if (kind === "WorkingColors") return "WorkingColors";
	return undefined;
}

/// Keeps a right press that something else has used, like to cancel a drag, from also opening a context menu, or the browser's.
export function swallowNextContextMenu() {
	function stop() {
		removeEventListener("contextmenu", swallow, { capture: true });
		removeEventListener("pointerdown", stop, { capture: true });
	}

	function swallow(e: MouseEvent) {
		e.preventDefault();
		e.stopImmediatePropagation();
		stop();
	}

	addEventListener("contextmenu", swallow, { capture: true });
	// The next press is a right-click of its own, in case this one's context menu event never comes
	addEventListener("pointerdown", stop, { capture: true });
}
