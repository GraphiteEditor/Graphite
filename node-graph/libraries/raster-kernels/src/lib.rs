//! The kernels raster operations are carried out with: each a plain-data struct with the WGSL the GPU runs it by, and for those mapping each color alone, the CPU mapping that colors and gradients are adjusted by.
//! Running them on rasters is the job of `wgpu-executor`.

pub mod adjustments;
pub mod blend_if;
pub mod blending;
pub mod blur;
pub mod color_lookup_table;
pub mod effects;
pub mod filters;
pub mod generators;
mod kernel;
pub mod layer_blending;
pub mod mandelbrot;
pub mod resample;

pub use kernel::*;
