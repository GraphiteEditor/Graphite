use crate::messages::layout::utility_types::widgets::input_widgets::{SliderInputUpdate, VisualColorPickersInputUpdate};
use crate::messages::prelude::*;
use graphene_std::color::SRGBA8;
use graphene_std::vector::style::{FillChoice, GradientHueDirection, GradientInterpolation, GradientSpace, GradientSpread};

/// Identifies which RGB channel a numeric input change targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RgbChannel {
	Red,
	Green,
	Blue,
}

/// Identifies which HSV channel a numeric input change targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HsvChannel {
	Hue,
	Saturation,
	Value,
}

#[impl_message(Message, ColorPicker)]
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum ColorPickerMessage {
	/// Initialize the picker state from an external color/gradient and announce its options. Called by the frontend when a `<ColorPicker />` opens.
	Open {
		initial_value: FillChoice,
		allow_none: bool,
		disabled: bool,
	},
	/// Clear the picker state. Called by the frontend when the popover closes.
	Close,

	/// Visual sat/val/hue/alpha drag updates from `VisualColorPickersInput`.
	VisualUpdate {
		update: VisualColorPickersInputUpdate,
	},
	/// Numeric RGB channel update.
	SetChannelRgb {
		channel: RgbChannel,
		value: Option<f64>,
	},
	/// Numeric HSV channel update.
	SetChannelHsv {
		channel: HsvChannel,
		value: Option<f64>,
	},
	/// Alpha percentage update from the alpha slider numeric input.
	SetAlphaPercent {
		value: Option<f64>,
	},
	/// CSS / hex color string from the hex `TextInput`.
	SetHexCode {
		code: String,
	},

	/// Pick a preset (specific solid color or "None").
	PickPreset {
		preset: FillChoice,
	},

	/// Start sampling a color from the viewport, or stop if already doing so.
	ToggleEyedropper,
	/// Preview what the pointer is over while sampling.
	EyedropperPointerMove,
	EyedropperPress,
	/// Pick the color under the pointer, which ends the sampling if there is one.
	EyedropperRelease,
	/// Hide the preview while the pointer is over the interface rather than the canvas.
	EyedropperHidePreview,
	/// End the sampling without picking a color.
	EyedropperCancel,
	/// The viewport's pixels around a sampled one.
	EyedropperSample {
		data: Vec<u8>,
		width: u32,
		height: u32,
		color: Option<SRGBA8>,
		pick: bool,
	},

	/// Swap the current "new" color with the captured "old" color.
	SwapNewWithOld,

	/// `SliderInput` change: marker move/insert/delete, midpoint move/reset, or active marker selection changed.
	GradientUpdate {
		update: SliderInputUpdate,
	},
	/// Gradient spread choice from the gradient "Ends" selection.
	SetGradientSpread {
		gradient_spread: GradientSpread,
	},
	/// Gradient cyclic choice: whether the stops wrap as a cycle, from the "Cyclic" checkbox.
	SetGradientCyclic {
		gradient_cyclic: bool,
	},
	/// Gradient space choice: the color space the stops interpolate in, from the "Space" dropdown.
	SetGradientSpace {
		gradient_space: GradientSpace,
	},
	/// Gradient hue direction choice: which way around the hue wheel the stops interpolate in a polar space, from the "Arc" dropdown.
	SetGradientHueDirection {
		gradient_hue_direction: GradientHueDirection,
	},
	/// Gradient interpolation choice: the path the stops interpolate along, from the "Intrp." dropdown.
	SetGradientInterpolation {
		gradient_interpolation: GradientInterpolation,
	},

	/// Tell the frontend to start an undo transaction (forwarded as a `FrontendMessage` it bridges out to the picker's parent).
	StartTransaction,
	/// Tell the frontend to commit the in-flight undo transaction.
	CommitTransaction,
}
