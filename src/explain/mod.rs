//! Plain-language explanations, kept separate from both the math and the UI.
//!
//! * [`topics`] — background articles (primaries, white point, CCSS, ...).
//! * [`reading`] — what one measurement means.
//! * [`display_check`] — what a white/black/primaries run says about a display.
//! * [`accuracy`] — how faithfully a display reproduces sRGB, P3, Adobe RGB, Rec.2020.

pub mod accuracy;
pub mod display_check;
pub mod reading;
pub mod topics;
