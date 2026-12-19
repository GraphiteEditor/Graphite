mod guide_message;
mod guide_message_handler;
pub mod utility_types;

#[cfg(test)]
mod guide_tests;

#[doc(inline)]
pub use guide_message::{GuideMessage, GuideMessageDiscriminant};
#[doc(inline)]
pub use guide_message_handler::{GuideMessageContext, GuideMessageHandler};
pub(crate) use guide_message_handler::{guides_changed, stored_guides};
