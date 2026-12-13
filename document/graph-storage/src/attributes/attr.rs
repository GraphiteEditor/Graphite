pub mod node {
	pub const CALL_ARGUMENT: &str = "call_argument";
	pub const VISIBLE: &str = "visible";
	pub const REFLECTION_METADATA: &str = "reflection_metadata";

	pub mod input {
		pub const IMPORT_TYPE: &str = "import_type";
	}

	pub mod ui {
		pub const POSITION: &str = "ui::position";
		pub const IS_LAYER: &str = "ui::is_layer";
		pub const DISPLAY_NAME: &str = "ui::display_name";
		pub const LOCKED: &str = "ui::locked";
		pub const PINNED: &str = "ui::pinned";
		/// The built-in network definition a network was created from, stored on the network's attributes. See [`NetworkReference`](crate::NetworkReference).
		pub const REFERENCE: &str = "ui::reference";
	}
}

pub mod variable {
	pub const NAME: &str = "ui::variable::name";
	pub const POSITION: &str = "ui::variable::position";
	pub const PALETTE: &str = "ui::variable::palette";
}

pub mod variable_palette {
	pub const NAME: &str = "ui::variable_palette::name";
	pub const DESCRIPTION: &str = "ui::variable_palette::description";
	pub const COLUMNS: &str = "ui::variable_palette::columns";
	pub const POSITION: &str = "ui::variable_palette::position";
}

pub mod session {
	pub mod network {
		pub const PREVIEWING: &str = "ui::previewing";
		// TODO: Remove these graph ui nav-specific attributes
		pub const NAV_PTZ: &str = "ui::nav::ptz";
		pub const NAV_TRANSFORM: &str = "ui::nav::transform";
		pub const NAV_WIDTH: &str = "ui::nav::width";
	}

	pub mod doc {
		// Document-level editor chrome, kept with each peer's own view settings rather than shared in the registry
		pub const PTZ: &str = "ui::ptz";
		pub const RENDER_MODE: &str = "ui::render_mode";
		pub const OVERLAYS: &str = "ui::overlays";
		pub const RULERS_VISIBLE: &str = "ui::rulers_visible";
		pub const RULER_ORIGIN: &str = "ui::ruler_origin";
		pub const GUIDES: &str = "ui::guides";
		pub const SNAPPING: &str = "ui::snapping";
		pub const COLLAPSED: &str = "ui::collapsed";
	}
}

pub mod registry {
	pub const EXPORTED_NODES: &str = "exported_nodes";
}

pub mod network {
	/// Whole-map LWW of a network's `scope_injections` (`key -> (storage NodeId, Type)`), stored as a
	/// serialized blob so its shape can evolve (e.g. dropping the `Type`) without a model change. The
	/// node references use stable storage IDs, resolved back to runtime-local IDs on conversion.
	pub const SCOPE_INJECTIONS: &str = "scope_injections";

	/// Whole-vec LWW of the display order of the network's pinned nodes, as stable storage IDs.
	/// Concurrent reorders do not merge, but the pinned set is already shared, and a shared set with
	/// per-peer ordering would diverge with no way to reconcile.
	pub const PINNED_ORDER: &str = "ui::pinned_order";

	pub const IMPORT_METADATA: &str = "ui::import_metadata";
	pub const EXPORT_NAMES: &str = "ui::export_names";
	pub const EXPORT_DESCRIPTIONS: &str = "ui::export_descriptions";
}

pub mod delta {
	/// Marks the last delta of a user interaction, so the undo cursor steps per-interaction, not per-delta. Also set on
	/// the last hot op of an interaction.
	pub const INTERACTION_END: &str = "interaction_end";
	/// What the user did in an interaction, such as a tool action. Set on the last hot op and the last delta.
	pub const ACTION: &str = "action";
}
