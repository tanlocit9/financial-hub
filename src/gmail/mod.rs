mod api;
mod attachments;
mod mime;
mod sync;

#[cfg(test)]
pub(crate) use api::verify_with_token;
pub use api::{display_label, labels, save_label, selected_label, verify};
#[cfg(test)]
pub(crate) use attachments::save;
pub use sync::sync;
