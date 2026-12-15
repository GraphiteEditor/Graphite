// Areas of the app with a context menu of their own, which a right-click anywhere in one asks the editor for.
// An element is marked as one with `data-context-menu-area` naming the kind of area, and `data-context-menu-id` for the one it's about:
// a layer row is `data-context-menu-area="Layer" data-context-menu-id={id}`. The innermost area around the pointer is the one whose menu opens.

import { targetIsTextField } from "/src/utility-functions/input";
import type { ContextMenuArea } from "/wrapper/pkg/graphite_wasm_wrapper";

/// The menu of the innermost area around an element, unless it's a text field, which keeps the browser's menu for editing its text.
export function contextMenuAreaAt(target: EventTarget | undefined): ContextMenuArea | undefined {
	if (!(target instanceof Element) || targetIsTextField(target)) return undefined;

	const element = target.closest("[data-context-menu-area]");
	if (!element) return undefined;

	const kind = element.getAttribute("data-context-menu-area");
	const id = element.getAttribute("data-context-menu-id") || "";
	const parsedId = /^\d+$/.test(id) ? BigInt(id) : undefined;

	if (kind === "Layer" && parsedId !== undefined) return { Layer: { id: parsedId } };
	if (kind === "DocumentTab" && parsedId !== undefined) return { DocumentTab: { id: parsedId } };
	if (kind === "LayersPanel") return "LayersPanel";
	if (kind === "WorkingColors") return "WorkingColors";
	return undefined;
}
