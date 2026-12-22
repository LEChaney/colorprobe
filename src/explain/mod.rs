//! Plain-language explanations, kept separate from both the math and the UI.
//!
//! * [`topics`] — background articles (primaries, white point, CCSS, ...).
//! * [`reading`] — what one measurement means.
//! * [`match_example`] — a worked example of matching a correction to a display.
//! * [`ambient`] — what the room's light means for the display.
//! * [`display_check`] — what a white/black/primaries run says about a display.
//! * [`color_source`] — where Windows gets a display's primaries (EDID or profile), and which it used.
//! * [`tone_curve`] — how much light each gray level gives, against sRGB, a gamma or PQ.
//! * [`accuracy`] — how faithfully a display reproduces sRGB, P3, Adobe RGB, Rec.2020.

pub mod accuracy;
pub mod ambient;
pub mod color_source;
pub mod display_check;
pub mod gray_tint;
pub mod match_example;
pub mod reading;
pub mod spaces;
pub mod tone_curve;
pub mod topics;
