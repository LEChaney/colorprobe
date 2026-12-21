//! Color science, independent of any hardware.
//!
//! * [`spectrum`] — sampled spectra and the integral at the heart of colorimetry.
//! * [`observer`] — the CIE 1931 standard observer (how the eye weights wavelengths).
//! * [`xyz`] — XYZ, xy and u′v′ coordinates.
//! * [`temperature`] — black bodies, daylight, CCT, Duv and white points.
//! * [`rgb_space`] — sRGB, Display P3, Rec.2020: primaries, white, transfer curves.
//! * [`locus`] — the spectral locus and dominant wavelength.
//! * [`difference`] — CIELAB and the CIEDE2000 color difference.
//! * [`gamut`] — gamut triangle coverage.
//! * [`paint`] — a light's color as paint for a multiply layer.
//! * [`patch_color`] — what color is asked of the display, via 8-bit or scRGB.
//! * [`ccss`] — reading display spectral sample files.
//! * [`backlight`] — reads the kind of backlight from its spectra.
//! * [`ccss_database`] — DisplayCAL's online collection of corrections.
//! * [`ccss_match`] — which correction file's spectra behave like this display.
//! * [`icc`] — the parts of an ICC display profile Windows uses (primaries, vcgt, MHC2).
//! * [`matrix_shaper`] — converting colors with a display's profile, as color-managed apps do.
//! * [`icc_write`] — writing a display profile with a Windows MHC2 calibration tag.
//! * [`mhc2_calibration`] — measurements of the bare panel → primaries, tone curves, MHC2 matrix.
//! * [`white_balance`] — which of the monitor's own RGB sliders to move to reach a target white.
//! * [`calibration`] — the sensor-to-XYZ matrix and why it depends on the display.

pub mod adaptation;
pub mod calibration;
pub mod ccss;
pub mod backlight;
pub mod ccss_database;
pub mod ccss_match;
pub mod difference;
pub mod gamut;
pub mod icc;
pub mod icc_write;
pub mod locus;
pub mod matrix;
pub mod matrix_shaper;
pub mod mhc2_calibration;
pub mod mhc2_hdr;
pub mod observer;
pub mod paint;
pub mod patch_color;
pub mod rgb_space;
pub mod spectrum;
pub mod temperature;
pub mod white_balance;
pub mod xyz;
