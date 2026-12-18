//! colorprobe: probe what your displays really emit, with an
//! i1Display Pro family colorimeter, and understand the answer.
//!
//! The crate is split by concern:
//!
//! * [`device`] — talks to the colorimeter over USB and returns raw sensor
//!   frequencies. Knows nothing about color science.
//! * [`color`] — color science: spectra, the CIE observer, XYZ, chromaticity,
//!   color temperature, RGB color spaces, and computing the sensor-to-XYZ
//!   calibration matrix (including CCSS spectral corrections).
//! * [`explain`] — turns numbers into plain-language explanations.
//! * [`display_calibration`] — the steps of an MHC2 display calibration.
//! * [`session`] — glue: an unlocked instrument plus the active calibration.
//! * [`platform`] — what the OS does to colors (Windows color modes).
//! * [`gui`] — the desktop interface.
//! * [`web_probe`] — a patch page served to any browser, to measure other devices.

pub mod color;
pub mod device;
pub mod display_calibration;
pub mod explain;
pub mod gui;
pub mod platform;
pub mod portable;
pub mod session;
pub mod web_probe;
