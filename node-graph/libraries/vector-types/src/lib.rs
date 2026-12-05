#[macro_use]
extern crate log;

pub mod gradient;
pub mod gradient_across;
pub mod gradient_apollonian;
pub mod gradient_standard;
pub mod math;
pub mod vector;

// Re-export commonly used types at the crate root
pub use core_types as gcore;
pub use gradient::{
	Gradient, GradientDirection, GradientForm, GradientHueDirection, GradientInterpolation, GradientModel, GradientRamp, GradientSettings, GradientSpace, GradientSpread, GradientStop,
};
pub use math::QuadExt;
pub use vector::Vector;
pub use vector::reference_point::ReferencePoint;

// Re-export dependencies that users of this crate will need
pub use dyn_any;
pub use glam;
pub use kurbo;
