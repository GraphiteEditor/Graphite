<script lang="ts">
	import { getContext, onMount, onDestroy, tick } from "svelte";
	import type { DialogStore } from "/src/stores/dialog";
	import type { SubscriptionsRouter } from "/src/subscriptions-router";
	import { isForInputMethod, setCanvasTextField } from "/src/utility-functions/input";
	import { makeKeyboardModifiersBitfield } from "/src/utility-functions/keyboard-entry";
	import { operatingSystem } from "/src/utility-functions/platform";
	import type { CaretKey, EditorWrapper } from "/wrapper/pkg/graphite_wasm_wrapper";

	const CARET_KEYS: Record<string, CaretKey> = { ArrowLeft: "Left", ArrowRight: "Right", ArrowUp: "Up", ArrowDown: "Down", Home: "Home", End: "End" };
	const SHIFT_MODIFIER = 1;
	const CARET_DUE_MILLISECONDS = 50;
	const isChromium = window.navigator.userAgent.includes("Chrome/");
	// The movements that macOS has for letters pressed with Control
	const MAC_CONTROL_CARET_KEYS: Record<string, CaretKey> = { b: "Left", f: "Right", p: "Up", n: "Down", a: "Home", e: "End" };

	const subscriptions = getContext<SubscriptionsRouter>("subscriptions");
	const editor = getContext<EditorWrapper>("editor");
	const dialog = getContext<DialogStore>("dialog");

	let frame: HTMLDivElement | undefined = undefined;
	let field: HTMLTextAreaElement | undefined = undefined;
	// Repeats the line of the field that its caret is on to find where that is, since browsers don't tell
	let copy: HTMLDivElement | undefined = undefined;
	let copiedLine = "";
	let shown = false;
	// Where the caret is on the canvas and how tall it is there
	let position: [number, number] = [0, 0];
	let height = 0;
	// Whole pixels add up exactly over many lines, where browsers would round each one
	$: lineHeight = Math.max(1, Math.round(height));
	// How far into the field its caret is, or the start of what's being composed, which is measured again after a change
	let caretOffset: [number, number] = [0, 0];
	let changes = 0;
	let measuredChanges = -1;
	// The text being composed with an input method and where it begins
	let compositionStart = 0;
	let compositionText: string | undefined = undefined;
	// Where the caret is about to be put
	let caretDue: number | undefined = undefined;

	// Dialogs take the focus when they open
	$: if (!$dialog.visible) field?.focus({ preventScroll: true });

	// Tells the editor, which draws the text, what the browser did to it or to its selection
	function sendField() {
		if (!field || !shown) return;
		changes += 1;

		const { value, selectionStart, selectionEnd, selectionDirection } = field;
		const [anchor, focus] = selectionDirection === "backward" ? [selectionEnd, selectionStart] : [selectionStart, selectionEnd];
		editor.editCanvasText(value, anchor, focus, compositionRange(value, selectionEnd));
	}

	// Moves the field to where its caret, or the start of what's being composed in it, is at that of the text on the canvas
	async function placeField() {
		if (field && measuredChanges !== changes && caretDue === undefined) {
			const measuring = changes;
			const { value, selectionStart, selectionEnd, selectionDirection } = field;
			const caret = selectionDirection === "backward" ? selectionStart : selectionEnd;
			const [index, end] = compositionRange(value, selectionEnd) || [caret, caret];

			const linesBefore = value.slice(0, index).split("\n");
			const column = linesBefore[linesBefore.length - 1].length;
			copiedLine = value.slice(index - column).split("\n", 1)[0];
			await tick();

			caretOffset = [distanceAlongCopy(column, column + end - index), (linesBefore.length - 1) * lineHeight];
			measuredChanges = measuring;
		}

		// Browsers may have scrolled these to a caret that was past their edges
		field?.scrollTo(0, 0);
		frame?.scrollTo(0, 0);
	}

	function distanceAlongCopy(column: number, endColumn: number): number {
		const text = copy?.firstChild;
		if (!copy || !copiedLine || !(text instanceof Text)) return 0;

		const range = window.document.createRange();
		range.setStart(text, column);
		range.setEnd(text, Math.min(endColumn, text.length));
		const caretBounds = range.getBoundingClientRect();
		if (caretBounds.height > 0) return caretBounds.left - copy.getBoundingClientRect().left;

		// Browsers may give no bounds without any text in the range
		range.setStart(text, 0);
		range.setEnd(text, column);
		return range.getBoundingClientRect().width;
	}

	function compositionRange(value: string, caret: number): Uint32Array | undefined {
		if (!compositionText) return undefined;

		// Keyboards on Android may go back to composing a word that's already there, which begins before the caret
		if (!value.startsWith(compositionText, compositionStart)) compositionStart = value.lastIndexOf(compositionText, caret);
		if (compositionStart === -1) return undefined;
		return new Uint32Array([compositionStart, compositionStart + compositionText.length]);
	}

	// Has the editor act on a press with what's in the field now, since browsers tell of a changed selection late
	function settleField() {
		if (!field || !shown) return;
		placeCaretDue();

		// Input methods would go on composing at the old place after the caret moves, but losing the focus finishes it
		if (compositionText !== undefined) {
			field.blur();
			field.focus({ preventScroll: true });
		}
		sendField();
	}

	function onSelectionChange() {
		if (field && window.document.activeElement === field && caretDue === undefined) sendField();
	}

	// Windows misses that the selection in Chromium changed if it became a caret at its own end, and would open input methods where the selected text was.
	// The caret is put at the start of that text for a moment to have it notice.
	function collapseToEnd(caret: number) {
		if (!field) return;
		field.setSelectionRange(field.selectionStart, field.selectionStart);
		caretDue = caret;
		setTimeout(placeCaretDue, CARET_DUE_MILLISECONDS);
	}

	function placeCaretDue() {
		if (caretDue === undefined) return;
		field?.setSelectionRange(caretDue, caretDue);
		caretDue = undefined;
		changes += 1;
	}

	// The lines wrap as they do in the artwork, which only the editor knows
	function onKeyDown(e: KeyboardEvent) {
		placeCaretDue();
		if (isForInputMethod(e)) return;

		// Deleting to the start of the line is left to the browser once the line's part before the caret is selected
		if (operatingSystem() === "Mac" && e.metaKey && e.key === "Backspace") {
			if (!field || field.selectionStart !== field.selectionEnd) return;
			sendField();
			editor.moveCanvasTextCaret("Home", SHIFT_MODIFIER);

			// From the start of a line, the character before it is deleted instead
			const caret = field.selectionStart;
			const characterBefore = Array.from(new Intl.Segmenter().segment(field.value.slice(0, caret))).pop();
			if (caret === field.selectionEnd && characterBefore) field.setSelectionRange(characterBefore.index, caret);
			return;
		}

		const macControlKey = operatingSystem() === "Mac" && e.ctrlKey && !e.shiftKey && !e.metaKey && !e.altKey ? MAC_CONTROL_CARET_KEYS[e.key] : undefined;
		const key = CARET_KEYS[e.key] || macControlKey;
		if (!key) return;

		e.preventDefault();
		sendField();
		editor.moveCanvasTextCaret(key, macControlKey ? 0 : makeKeyboardModifiersBitfield(e));
	}

	function onCompositionStart() {
		compositionStart = field?.selectionStart || 0;
		compositionText = "";
	}

	function onCompositionUpdate(e: CompositionEvent) {
		compositionText = e.data;
		// Going back to composing a word that's already there changes nothing else that would be heard
		setTimeout(sendField);
	}

	function onCompositionEnd() {
		compositionText = undefined;
		sendField();
	}

	function hide() {
		shown = false;
		caretDue = undefined;
		compositionText = undefined;
		setCanvasTextField(undefined);
	}

	onMount(() => {
		window.document.addEventListener("selectionchange", onSelectionChange);

		subscriptions.subscribeFrontendMessage("DisplayCanvasTextField", async (data) => {
			shown = true;
			await tick();
			if (!field) return;

			field.value = data.text;
			field.focus({ preventScroll: true });
			setCanvasTextField(field, settleField);
			changes += 1;
			placeField();
		});
		subscriptions.subscribeFrontendMessage("UpdateCanvasTextFieldSelection", async (data) => {
			// The field is still being added if it's only just been shown
			if (!field) await tick();
			if (!field) return;
			changes += 1;

			const [start, end] = [Math.min(data.anchor, data.focus), Math.max(data.anchor, data.focus)];
			if (caretDue !== undefined && start === caretDue && end === caretDue) return;
			caretDue = undefined;

			const becomesCaretAtEnd = start === end && field.selectionStart < field.selectionEnd && field.selectionEnd === end;
			if (becomesCaretAtEnd && isChromium) collapseToEnd(end);
			else field.setSelectionRange(start, end, data.focus < data.anchor ? "backward" : "forward");
		});
		subscriptions.subscribeFrontendMessage("UpdateCanvasTextFieldPosition", (data) => {
			if (data.height !== height) changes += 1;
			position = data.position;
			height = data.height;
			placeField();
		});
		subscriptions.subscribeFrontendMessage("DisplayRemoveEditableTextbox", hide);
	});

	onDestroy(() => {
		window.document.removeEventListener("selectionchange", onSelectionChange);
		hide();

		subscriptions.unsubscribeFrontendMessage("DisplayCanvasTextField");
		subscriptions.unsubscribeFrontendMessage("UpdateCanvasTextFieldSelection");
		subscriptions.unsubscribeFrontendMessage("UpdateCanvasTextFieldPosition");
		subscriptions.unsubscribeFrontendMessage("DisplayRemoveEditableTextbox");
	});
</script>

<!-- Takes what's typed into the text being edited on the canvas, which the editor draws. Its caret is kept at that of the canvas since that's where input methods open their window. -->
{#if shown}
	<div class="canvas-text-field" style:font-size={`${height / 1.2}px`} style:line-height={`${lineHeight}px`} bind:this={frame}>
		<textarea
			style:left={`${position[0] - caretOffset[0]}px`}
			style:top={`${position[1] - caretOffset[1]}px`}
			style:width={`calc(100% + ${caretOffset[0]}px)`}
			style:height={`calc(100% + ${caretOffset[1]}px)`}
			spellcheck="false"
			autocomplete="off"
			autocapitalize="off"
			aria-label="Text"
			bind:this={field}
			on:beforeinput={placeCaretDue}
			on:input={sendField}
			on:keydown={onKeyDown}
			on:compositionstart={onCompositionStart}
			on:compositionupdate={onCompositionUpdate}
			on:compositionend={onCompositionEnd}
			on:focus={() => editor.focusCanvasText(true)}
			on:blur={() => shown && editor.focusCanvasText(false)}
			data-canvas-text-field
		></textarea>
		<div class="copy" aria-hidden="true" bind:this={copy}>{copiedLine}</div>
	</div>
{/if}

<style lang="scss">
	.canvas-text-field {
		position: absolute;
		inset: 0;
		overflow: hidden;
		opacity: 0;
		pointer-events: none;

		textarea,
		.copy {
			position: absolute;
			margin: 0;
			padding: 0;
			border: none;
			font: inherit;
			white-space: pre;
		}

		textarea {
			outline: none; // Ok for a field that's never seen
			resize: none;
			overflow: hidden;
		}

		.copy {
			top: 0;
			left: 0;
			visibility: hidden;
		}
	}
</style>
