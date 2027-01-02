use super::utility_types::{LayerSections, ToolType};
use crate::messages::layout::utility_types::widget_prelude::*;
use crate::messages::portfolio::document::overlays::utility_types::OverlayContext;
use crate::messages::preferences::SelectionMode;
use crate::messages::prelude::*;
use glam::DVec2;
use graphene_std::raster::color::Color;

#[impl_message(Message, Tool)]
#[derive(PartialEq, Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum ToolMessage {
	// Sub-messages
	#[child]
	TransformLayer(TransformLayerMessage),
	#[child]
	GuideDrag(GuideDragMessage),

	#[child]
	Select(SelectToolMessage),
	#[child]
	Artboard(ArtboardToolMessage),
	#[child]
	Navigate(NavigateToolMessage),
	#[child]
	Eyedropper(EyedropperToolMessage),
	#[child]
	Fill(FillToolMessage),
	#[child]
	Gradient(GradientToolMessage),

	#[child]
	Path(PathToolMessage),
	#[child]
	Pen(PenToolMessage),
	#[child]
	Freehand(FreehandToolMessage),
	#[child]
	Spline(SplineToolMessage),
	#[child]
	Shape(ShapeToolMessage),
	#[child]
	Text(TextToolMessage),

	#[child]
	Brush(BrushToolMessage),
	// 	// #[child]
	// Heal(HealToolMessage),
	// 	// #[child]
	// Clone(CloneToolMessage),
	// 	// #[child]
	// Patch(PatchToolMessage),
	// 	// #[child]
	// Relight(RelightToolMessage),
	// 	// #[child]
	// Detail(DetailToolMessage),

	// Messages

	// General tools
	ActivateToolSelect,
	ActivateToolArtboard,
	ActivateToolNavigate,
	ActivateToolEyedropper,
	ActivateToolFill,
	ActivateToolGradient,
	// Vector tools
	ActivateToolPath,
	ActivateToolPen,
	ActivateToolFreehand,
	ActivateToolSpline,
	ActivateToolShapeLine,
	ActivateToolShapeRectangle,
	ActivateToolShapeEllipse,
	ActivateToolShape,
	ActivateToolText,
	// Raster tools
	ActivateToolBrush,

	ActivateTool {
		tool_type: ToolType,
	},
	DeactivateTools,
	DrawSnappingOverlays {
		context: OverlayContext,
	},
	InitTools,
	/// Carries a pivot that was dragged somewhere along with the layers, by a distance in document space.
	MovePivotWithLayers {
		offset: DVec2,
	},
	RefreshToolOptions,
	RefreshToolShelf,
	/// Opens the active tool's context menu after a right-click in the viewport, if the tool is at rest.
	OpenContextMenu,
	/// Shows the context menu once anything the tool selected for the right-click has been applied, followed by the sections for the selected layers.
	ShowContextMenu {
		sections: MenuListEntrySections,
		layer_sections: LayerSections,
	},
	ResetColors,
	SelectWorkingColor {
		color: Color,
		primary: bool,
	},
	SelectRandomPrimaryColor,
	SelectRandomSecondaryColor,
	SnappingTick,
	ToggleSelectVsPath,
	SwapColors,
	/// Swaps each selected layer's fill and stroke colors, along with the active tool's swatches. It does nothing in the Fill tool.
	SwapFillAndStroke,
	UpdateCursor,
	UpdateHints,
	UpdateSelectionMode {
		selection_mode: SelectionMode,
	},
}
