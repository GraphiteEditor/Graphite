mod frame_slots;
mod state;
pub(crate) use frame_slots::{FrameSlotWaiter, slot_pacing_enabled};
pub(crate) use state::{RenderError, RenderState};
