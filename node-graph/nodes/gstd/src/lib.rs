pub mod any;
pub mod bake;
pub mod platform_application_io;
pub mod poll_debug;
pub mod render_background;
pub mod render_cache;
pub mod render_node;
pub mod render_pixel_preview;
pub mod render_svg_preview;
pub mod text;
pub use blending_nodes;
pub use brush_nodes as brush;
pub use core_types::*;
pub use graphene_application_io as application_io;
pub use graphene_core;
pub use graphene_core::debug;
pub use graphic_nodes;
pub use graphic_types::{
	Appearance, Artboard, BevelDirection, BevelStyle, BevelTechnique, BlendIfChannel, Cover, CoverPlacement, Coverage, Effect, EffectKind, EffectOperation, Effects, GlowSource, GlowTechnique,
	Graphic, MaskMode, MinimumMaximumMode, NoiseDistribution, Protection, Vector, stamp_coverage,
};
pub use graphic_types::{DisplaceMode, RadialBlurMethod, WarpStyle, WaveType};
pub use math_nodes;
pub use path_bool_nodes;
pub use raster_nodes;
pub use repeat_nodes;
pub use text_nodes;
pub use transform_nodes;
pub use variable_types;
pub use vector_nodes;
pub use vector_types;
pub use vectorize_nodes;

/// Backward compatibility re-exports
pub mod vector {
	pub use graphic_types::Vector;
	pub use vector_types::vector::{VectorModification, VectorModificationType, misc, style};
	pub use vector_types::*;

	// Re-export commonly used types and submodules
	pub use vector_types::vector::algorithms;
	pub use vector_types::vector::click_target;
	pub use vector_types::vector::misc::HandleId;
	pub use vector_types::vector::{CurveType, Path, VectorGeometry, WorkingVector, no_paths, paths_from_item_attributes, paths_from_list_row_attributes};
	pub use vector_types::vector::{PointId, SegmentId};
	pub use vector_types::vector::{curve_type_at, handle_point, segment_id_of, span_endpoints, spans};
	pub use vector_types::vector::{deserialize_hashmap, serialize_hashmap, serialize_hashmap_as_sorted_object};

	// Re-export HandleExt trait and NoHashBuilder
	pub use vector_types::vector::HandleExt;
	pub use vector_types::vector::NoHashBuilder;

	// Re-export vector node modules and functions
	pub use vector_nodes::*;
}

pub mod graphic {
	pub use graphic_nodes::graphic::*;
	pub use graphic_types::graphic::*;
}

pub mod artboard {
	pub use graphic_nodes::artboard::*;
	pub use graphic_types::artboard::*;
}

pub mod gradient {
	pub use vector_types::{Gradient, GradientStop};
}

pub mod generator {
	pub use graphic_types::generator::*;
}

pub mod transform {
	pub use core_types::transform::*;
	pub use vector_types::ReferencePoint;
}

pub mod repeat {
	pub use repeat_nodes::repeat_nodes::*;
}

pub mod math {
	pub use core_types::math::float_noise;
	pub use core_types::math::quad;

	pub mod math_ext {
		pub use vector_types::QuadExt;
	}
}

pub mod context {
	pub use graphene_core::context::*;
}

// Re-export graphene_core modules for backward compatibility
pub mod ops {
	pub use core_types::ops::*;
	pub use graphene_core::ops::*;
}

pub mod extract_xy {
	pub use graphene_core::extract_xy::*;
}

pub mod animation {
	pub use graphene_core::animation::*;
}

/// stop gap solutions until all paths have been replaced with their absolute ones
pub mod renderer {
	pub use core_types::math::quad::Quad;
	pub use core_types::math::rect::Rect;
	pub use rendering::*;
}

pub mod raster {
	pub use graphic_types::raster_types::*;
	pub use raster_nodes::adjustments::*;
	pub use raster_nodes::*;
}

pub mod raster_types {
	pub use graphic_types::raster_types::*;
}

pub mod memo {
	pub use core_types::memo::*;
	pub use graphene_core::memo::*;
}
