//! Plintel's component surface, one backing library per component.
//!
//! Most components re-export their backing implementation unchanged. Wrappers
//! exist only where a Nova style deviation needs a small fix.

pub mod badge;
pub mod button;
pub mod dialog;
pub mod diff_view;
pub mod input;
pub mod markdown;
pub mod scroll_area;
pub mod selection;
pub mod tabs;
pub mod textarea;
pub mod tooltip;

#[doc(hidden)]
pub mod vendor;
