<script lang="ts">
	import { onMount } from "svelte";
	import type { FrontendRuler, FrontendRulerGuide } from "/wrapper/pkg/graphite_wasm_wrapper";

	const SELECTION_ENDPOINT_SIZE = 5;
	const RULER_THICKNESS = 16;
	const MAJOR_MARK_THICKNESS = 16;
	const MINOR_MARK_THICKNESS = 6;
	const MICRO_MARK_THICKNESS = 3;
	const MINOR_DIVISIONS = 5;

	type RulerDirection = "Horizontal" | "Vertical";

	export let direction: RulerDirection = "Vertical";
	export let originX: number;
	export let originY: number;
	// Which document axis the ruler measures, and how its marks are divided, as the editor lays it out
	export let ruler: FrontendRuler;
	export let numberInterval: number;
	export let majorMarkSpacing: number;
	export let cursorPosition: { x: number; y: number } | undefined = undefined;
	export let selectionQuad: [number, number][] | undefined = undefined;
	// Whether a press on it drags out a guide, which it does over the canvas but not over the node graph
	export let pressable = true;

	let rulerInput: HTMLDivElement | undefined;
	let rulerLength = 0;
	let svgBounds = { width: "0px", height: "0px" };
	let pixelRatio = window.devicePixelRatio || 1;

	// Marks are a whole number of physical pixels thick so they stay crisp, like the editor's overlay lines
	$: markThickness = Math.max(1, Math.round(pixelRatio)) / pixelRatio;
	$: isHorizontal = direction === "Horizontal";
	$: crossAxisDirection = ruler.crossDirection;
	$: stretchFactor = 1 / Math.max(Math.abs(isHorizontal ? ruler.measuredDirection[0] : ruler.measuredDirection[1]), 1e-10);
	$: stretchedSpacing = majorMarkSpacing * stretchFactor;
	$: effectiveOrigin = projectOntoRuler(direction, originX, originY, crossAxisDirection);
	$: svgPath = computeSvgPath(direction, effectiveOrigin, stretchedSpacing, ruler.microDivisions, rulerLength, crossAxisDirection, pixelRatio);
	$: svgTexts = computeSvgTexts(direction, effectiveOrigin, stretchedSpacing, numberInterval, rulerLength, ruler.sign, crossAxisDirection, pixelRatio);
	$: cursorIndicatorPath = computeCursorIndicator(direction, cursorPosition, crossAxisDirection, pixelRatio);
	$: selectionExtent = computeSelectionExtent(direction, selectionQuad, crossAxisDirection);
	$: guideMarkers = computeGuideMarkers(direction, ruler.guides, crossAxisDirection, pixelRatio);

	// Where a mark is centered so it covers the whole physical pixels just before the physical pixel boundary nearest `position`, as the editor places overlay lines
	function markCenter(position: number, pixelRatio: number): number {
		const physicalThickness = Math.max(1, Math.round(pixelRatio));
		return (Math.round(position * pixelRatio) - physicalThickness / 2) / pixelRatio;
	}

	function projectOntoRuler(direction: RulerDirection, x: number, y: number, vec: [number, number]): number {
		const [vx, vy] = vec;
		if (direction === "Horizontal") return Math.abs(vy) < 1e-10 ? x : x - y * (vx / vy);
		return Math.abs(vx) < 1e-10 ? y : y - x * (vy / vx);
	}

	function tickMarkGeometry(direction: RulerDirection, vx: number, vy: number): { dx: number; dy: number; sxBase: number; syBase: number } {
		const reversal = direction === "Horizontal" ? (vy > 0 ? -1 : 1) : vx > 0 ? -1 : 1;
		return {
			dx: vx * reversal,
			dy: vy * reversal,
			sxBase: direction === "Horizontal" ? 0 : RULER_THICKNESS,
			syBase: direction === "Horizontal" ? RULER_THICKNESS : 0,
		};
	}

	function computeSvgPath(
		direction: RulerDirection,
		effectiveOrigin: number,
		stretchedSpacing: number,
		microDivisions: number,
		rulerLength: number,
		crossAxisDirection: [number, number],
		pixelRatio: number,
	): string {
		const divisions = stretchedSpacing / MINOR_DIVISIONS / microDivisions;
		const majorMarksFrequency = MINOR_DIVISIONS * microDivisions;
		const shiftedOffsetStart = mod(effectiveOrigin, stretchedSpacing) - stretchedSpacing;

		const { dx, dy, sxBase, syBase } = tickMarkGeometry(direction, crossAxisDirection[0], crossAxisDirection[1]);

		let path = "";
		let i = 0;
		for (let location = shiftedOffsetStart; location < rulerLength + RULER_THICKNESS; location += divisions) {
			let length;
			if (i % majorMarksFrequency === 0) length = MAJOR_MARK_THICKNESS;
			else if (i % microDivisions === 0) length = MINOR_MARK_THICKNESS;
			else length = MICRO_MARK_THICKNESS;
			i += 1;

			const destination = markCenter(location, pixelRatio);
			const [sx, sy] = direction === "Horizontal" ? [destination, syBase] : [sxBase, destination];
			path += `M${sx},${sy}l${dx * length},${dy * length} `;
		}

		return path;
	}

	function computeSvgTexts(
		direction: RulerDirection,
		effectiveOrigin: number,
		stretchedSpacing: number,
		numberInterval: number,
		rulerLength: number,
		sign: number,
		crossAxisDirection: [number, number],
		pixelRatio: number,
	): { transform: string; text: string }[] {
		const isVertical = direction === "Vertical";

		const { dx: tipDx, dy: tipDy } = tickMarkGeometry(direction, crossAxisDirection[0], crossAxisDirection[1]);
		const forwardTip = isVertical ? -tipDy : tipDx;
		const tiltScale = forwardTip >= 0 ? 1 : 0.5;
		const tipOffsetX = tipDx * MAJOR_MARK_THICKNESS * tiltScale;
		const tipOffsetY = tipDy * MAJOR_MARK_THICKNESS * tiltScale;

		const shiftedOffsetStart = mod(effectiveOrigin, stretchedSpacing) - stretchedSpacing;
		const increments = Math.round((shiftedOffsetStart - effectiveOrigin) / stretchedSpacing);
		let labelNumber = increments * numberInterval * sign;

		const results: { transform: string; text: string }[] = [];

		for (let location = shiftedOffsetStart; location < rulerLength; location += stretchedSpacing) {
			// Labels sit against the far edge of their mark, which ends at the physical pixel boundary nearest its location
			const markEdge = Math.round(location * pixelRatio) / pixelRatio;
			const x = isVertical ? 9 : markEdge + 1 + tipOffsetX;
			const y = isVertical ? markEdge + tipOffsetY : 9;

			let transform = `translate(${x} ${y})`;
			if (isVertical) transform += " rotate(270)";

			const num = Math.abs(labelNumber) < 1e-9 ? 0 : labelNumber;
			const text = numberInterval >= 1 ? `${num}` : num.toFixed(Math.abs(Math.log10(numberInterval))).replace(/\.0+$/, "");

			results.push({ transform, text });

			labelNumber += numberInterval * sign;
		}

		return results;
	}

	function computeCursorIndicator(direction: RulerDirection, cursor: { x: number; y: number } | undefined, crossAxisDirection: [number, number], pixelRatio: number): string {
		if (cursor === undefined) return "";

		const projected = projectOntoRuler(direction, cursor.x, cursor.y, crossAxisDirection);
		const { dx, dy, sxBase, syBase } = tickMarkGeometry(direction, crossAxisDirection[0], crossAxisDirection[1]);

		// Scale the line so it spans the full ruler bar thickness
		const thicknessComponent = Math.abs(direction === "Horizontal" ? dy : dx);
		const length = thicknessComponent < 1e-10 ? RULER_THICKNESS : RULER_THICKNESS / thicknessComponent;

		const destination = markCenter(projected, pixelRatio);
		const [sx, sy] = direction === "Horizontal" ? [destination, syBase] : [sxBase, destination];
		return `M${sx},${sy}l${dx * length},${dy * length}`;
	}

	function computeSelectionExtent(direction: RulerDirection, quad: [number, number][] | undefined, crossAxisDirection: [number, number]): { min: number; max: number } | undefined {
		if (!quad || quad.length === 0) return undefined;

		const projected = quad.map(([x, y]) => projectOntoRuler(direction, x, y, crossAxisDirection));

		return { min: Math.min(...projected), max: Math.max(...projected) };
	}

	function computeGuideMarkers(direction: RulerDirection, guides: FrontendRulerGuide[], crossAxisDirection: [number, number], pixelRatio: number): { line: string; color: string }[] {
		const { dx, dy, sxBase, syBase } = tickMarkGeometry(direction, crossAxisDirection[0], crossAxisDirection[1]);
		const thicknessComponent = Math.abs(direction === "Horizontal" ? dy : dx);
		const length = thicknessComponent < 1e-10 ? RULER_THICKNESS : RULER_THICKNESS / thicknessComponent;

		return guides.map(({ point: [x, y], color }) => {
			const destination = markCenter(projectOntoRuler(direction, x, y, crossAxisDirection), pixelRatio);
			const [sx, sy] = direction === "Horizontal" ? [destination, syBase] : [sxBase, destination];

			return { line: `M${sx},${sy}l${dx * length},${dy * length}`, color };
		});
	}

	export function resize() {
		if (!rulerInput) return;

		pixelRatio = window.devicePixelRatio || 1;
		const isVertical = direction === "Vertical";

		const newLength = isVertical ? rulerInput.clientHeight : rulerInput.clientWidth;
		const roundedUp = (Math.floor(newLength / stretchedSpacing) + 2) * stretchedSpacing;

		if (roundedUp !== rulerLength) {
			rulerLength = roundedUp;
			const thickness = `${RULER_THICKNESS}px`;
			const length = `${roundedUp}px`;
			svgBounds = isVertical ? { width: thickness, height: length } : { width: length, height: thickness };
		}
	}

	// Modulo function that works for negative numbers, unlike the JS `%` operator
	function mod(n: number, m: number): number {
		const remainder = n % m;
		return Math.floor(remainder >= 0 ? remainder : remainder + m);
	}

	onMount(resize);
</script>

<div class="ruler-input">
	<div
		class={`ruler-area ${direction === "Horizontal" ? "horizontal" : "vertical"}`}
		on:pointerdown={(e) => e.button === 0 && pressable && rulerInput?.setPointerCapture(e.pointerId)}
		bind:this={rulerInput}
		data-ruler={pressable ? (direction === "Horizontal" ? "Top" : "Left") : undefined}
	>
		<svg style:width={svgBounds.width} style:height={svgBounds.height} style:stroke-width={`${markThickness}px`}>
			<path d={svgPath} />
			{#each svgTexts as svgText}
				<text class:origin-moved={ruler.originMoved} transform={svgText.transform}>{svgText.text}</text>
			{/each}
			{#each guideMarkers as marker}
				<path style:stroke={marker.color} d={marker.line} />
			{/each}
			{#if cursorIndicatorPath}
				<path class="cursor-indicator" d={cursorIndicatorPath} />
			{/if}
		</svg>
	</div>
	{#if selectionExtent}
		{@const isVertical = direction === "Vertical"}
		{@const minPos = markCenter(selectionExtent.min, pixelRatio) - 0.5}
		{@const maxPos = markCenter(selectionExtent.max, pixelRatio) - 0.5}
		{@const half = Math.floor(SELECTION_ENDPOINT_SIZE / 2)}
		{@const overlap = Math.ceil(SELECTION_ENDPOINT_SIZE / 2)}
		<div class="selection-overlay-container" style:width={isVertical ? `${RULER_THICKNESS + overlap}px` : "100%"} style:height={isVertical ? "100%" : `${RULER_THICKNESS + overlap}px`}>
			<div
				class="selection-line"
				style:left={isVertical ? `${RULER_THICKNESS}px` : `${minPos}px`}
				style:top={isVertical ? `${minPos}px` : `${RULER_THICKNESS}px`}
				style:width={isVertical ? "1px" : `${maxPos - minPos}px`}
				style:height={isVertical ? `${maxPos - minPos}px` : "1px"}
			></div>
			{#each [minPos, maxPos] as pos}
				<div
					class="selection-endpoint"
					style:left={isVertical ? `${RULER_THICKNESS - half}px` : `${pos - half}px`}
					style:top={isVertical ? `${pos - half}px` : `${RULER_THICKNESS - half}px`}
					style:width={`${SELECTION_ENDPOINT_SIZE}px`}
					style:height={`${SELECTION_ENDPOINT_SIZE}px`}
				></div>
			{/each}
		</div>
	{/if}
</div>

<style lang="scss">
	.ruler-input {
		flex: 1 1 100%;
		position: relative;
		box-sizing: border-box;

		.ruler-area {
			background: var(--color-2-mildblack);
			width: 100%;
			height: 100%;
			position: relative;
			overflow: hidden;

			&.horizontal {
				height: 16px;
				border-bottom: 1px solid var(--color-5-dullgray);
			}

			&.vertical {
				width: 16px;
				border-right: 1px solid var(--color-5-dullgray);

				svg text {
					text-anchor: end;
				}
			}

			svg {
				position: absolute;

				path {
					stroke: var(--color-5-dullgray);

					&.cursor-indicator {
						stroke: var(--color-8-uppergray);
					}
				}

				text {
					font-size: 12px;
					fill: var(--color-8-uppergray);

					// While the zero coordinate of the axis this ruler shows is offset from the document's origin
					&.origin-moved {
						fill: var(--color-warning-yellow);
					}
				}
			}
		}

		.selection-overlay-container {
			overflow: hidden;
			position: absolute;
			z-index: 1;
			top: 0;
			left: 0;
			// Only shown, so a press on the ruler beneath it still drags out a guide
			pointer-events: none;
		}

		.selection-line {
			position: absolute;
			background: var(--color-8-uppergray);
		}

		.selection-endpoint {
			position: absolute;
			background: var(--color-2-mildblack);
			border: 1px solid var(--color-overlay-blue);
			box-sizing: border-box;
		}
	}
</style>
