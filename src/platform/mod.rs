//! What the operating system does to colors before they reach the panel.
//!
//! On Windows each display runs in one of three color modes, and the mode
//! decides what happens to an app's pixels:
//!
//! * **SDR** — pixels go to the panel unchanged. A wide-gamut panel shows
//!   untagged sRGB content over-saturated.
//! * **Auto color management (ACM)** — Windows composes everything in scRGB
//!   and converts it to the panel's primaries. Untagged content is treated as
//!   sRGB, so it looks correct; scRGB content can use the full panel gamut.
//! * **HDR** — like ACM, plus a PQ signal to the display. Untagged content is
//!   shown at the "SDR content brightness" slider's level.
//!
//! [`displays`] asks Windows for each display's mode. On other systems it
//! returns nothing and the app makes no claims about color management.

pub mod edid;
#[cfg(windows)]
mod windows;

use std::path::PathBuf;

use crate::color::icc::IccProfile;

/// How the OS treats colors on one display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// Plain SDR: no system color management.
    Sdr,
    /// Windows Auto Color Management (wide color gamut, SDR signal).
    AutoColorManaged,
    /// HDR mode (also color managed).
    Hdr,
}

impl ColorMode {
    pub fn label(self) -> &'static str {
        match self {
            ColorMode::Sdr => "SDR, no color management",
            ColorMode::AutoColorManaged => "Auto color management (ACM) on",
            ColorMode::Hdr => "HDR on",
        }
    }

    /// Does Windows convert untagged (assumed sRGB) content to the panel's primaries?
    pub fn manages_untagged(self) -> bool {
        !matches!(self, ColorMode::Sdr)
    }

    /// What happens to the two kinds of patch color in this mode.
    pub fn explanation(self) -> &'static str {
        match self {
            ColorMode::Sdr => {
                "Windows passes pixels to this display unchanged. 8-bit values drive the panel's \
                 own primaries directly, so on a wide-gamut panel sRGB red looks more saturated \
                 than sRGB intends. scRGB colors outside sRGB are clipped to sRGB first."
            }
            ColorMode::AutoColorManaged => {
                "Windows converts every app's colors to this panel's primaries. 8-bit values \
                 without a color space are treated as sRGB, so they measure as sRGB even on a \
                 wide-gamut panel. To reach the panel's full gamut, use an scRGB color (Display \
                 P3, Rec.2020 or raw scRGB)."
            }
            ColorMode::Hdr => {
                "Windows converts every app's colors for the HDR signal. 8-bit values are \
                 treated as sRGB and shown at the 'SDR content brightness' level. scRGB colors \
                 can use the full panel gamut; this app scales them so 1.0 equals SDR white."
            }
        }
    }
}

/// One display as the OS describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayInfo {
    /// GDI device name, e.g. `\\.\DISPLAY1`. This is what window toolkits report.
    pub device_name: String,
    /// The monitor's own name from its EDID, e.g. "LG ULTRAGEAR".
    pub friendly_name: String,
    pub mode: ColorMode,
    /// Luminance Windows uses for SDR white (cd/m²), when known. Matters in
    /// HDR mode, where scRGB 1.0 means 80 cd/m² rather than SDR white.
    pub sdr_white_nits: Option<f64>,
    /// Bits per color channel of the signal to the display, when known.
    pub bits_per_channel: Option<u32>,
    /// Can this display run Auto Color Management? `None` = unknown (older Windows).
    pub acm_supported: Option<bool>,
    /// A laptop's or tablet's own screen. Windows gives these other HDR
    /// controls: the usual brightness slider sets ordinary apps' brightness,
    /// and "HDR content brightness" sets HDR relative to that.
    pub built_in: bool,
}

impl DisplayInfo {
    /// A short name for the UI: "LG ULTRAGEAR (DISPLAY1)".
    pub fn short_name(&self) -> String {
        let id = self.device_name.trim_start_matches(r"\\.\");
        if self.friendly_name.is_empty() {
            id.to_owned()
        } else {
            format!("{} ({id})", self.friendly_name)
        }
    }

    /// The factor that turns "1.0 = SDR white" into the scRGB value Windows
    /// expects. 1 in SDR and ACM; SDR white / 80 cd/m² in HDR.
    pub fn scrgb_scale(&self) -> f64 {
        match (self.mode, self.sdr_white_nits) {
            (ColorMode::Hdr, Some(nits)) => nits / 80.0,
            _ => 1.0,
        }
    }
}

/// All active displays. Empty when the OS can't tell us (or isn't Windows).
pub fn displays() -> Vec<DisplayInfo> {
    #[cfg(windows)]
    {
        windows::displays()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Switch Windows Auto Color Management on or off for one display.
///
/// This changes a system setting (the same toggle as in Windows Settings) and
/// it persists until switched back, so callers must restore it.
pub fn set_auto_color_management(device_name: &str, enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::set_auto_color_management(device_name, enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, enabled);
        Err("only supported on Windows".into())
    }
}

/// The display profiles Windows has associated with one display, for SDR
/// (including Auto Color Management).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileSetup {
    /// True if the display uses per-user associations, false for system-wide.
    pub per_user: bool,
    /// All associated profile file names, in Windows' order.
    pub profiles: Vec<String>,
    /// The default (active) one, if any.
    pub default_profile: Option<String>,
}

/// The raw EDID the display sent, as Windows stored it.
pub fn edid(device_name: &str) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        windows::edid(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        None
    }
}

/// Which profiles are associated with this display.
pub fn profile_setup(device_name: &str) -> Option<ProfileSetup> {
    #[cfg(windows)]
    {
        windows::profile_setup(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        None
    }
}

/// The graphics card's gamma ramp, where `vcgt` calibration curves go: one
/// 256-entry table per channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GammaRamp(pub [[u16; 256]; 3]);

impl GammaRamp {
    /// The straight line: no correction.
    pub fn linear() -> GammaRamp {
        GammaRamp([std::array::from_fn(|i| i as u16 * 257); 3])
    }

    /// A ramp from curves of any length (0..1 in, 0..1 out).
    pub fn from_curves(curves: &[Vec<f64>; 3]) -> GammaRamp {
        GammaRamp(std::array::from_fn(|c| {
            let curve = &curves[c];
            std::array::from_fn(|i| {
                let at = i as f64 / 255.0 * (curve.len() - 1) as f64;
                let low = (at as usize).min(curve.len() - 2);
                let value = curve[low] + (curve[low + 1] - curve[low]) * (at - low as f64);
                (value.clamp(0.0, 1.0) * 65535.0).round() as u16
            })
        }))
    }

    pub fn is_linear(&self) -> bool {
        self.matches(&GammaRamp::linear())
    }

    /// The same ramp with its first entries one step (of 65535) higher:
    /// invisible, but not identical.
    pub fn slightly_changed(&self) -> GammaRamp {
        let mut ramp = self.clone();
        for channel in &mut ramp.0 {
            channel[0] = channel[0].saturating_add(1);
        }
        ramp
    }

    /// Equal apart from rounding: the graphics card may keep only 8 bits per
    /// entry, and straight ramps end at 0xFFFF or 0xFF00 depending on who
    /// wrote them.
    pub fn matches(&self, other: &GammaRamp) -> bool {
        const TOLERANCE: u16 = 0x180;
        self.0.iter().flatten().zip(other.0.iter().flatten()).all(|(a, b)| a.abs_diff(*b) <= TOLERANCE)
    }
}

/// The curves that belong in the graphics card right now: those of the
/// display's active profile, or straight lines if it has none.
pub fn expected_gamma_ramp(device_name: &str) -> GammaRamp {
    let hdr = display_named(device_name).is_some_and(|d| d.mode == ColorMode::Hdr);
    let profile = if hdr {
        hdr_default_profile(device_name)
    } else {
        profile_setup(device_name).and_then(|s| s.default_profile)
    };
    profile
        .and_then(|name| IccProfile::load(&color_directory().join(name)).ok())
        .and_then(|p| p.vcgt)
        .map_or_else(GammaRamp::linear, |curves| GammaRamp::from_curves(&curves))
}

/// The installed profiles whose calibration curves (vcgt) are the ones in
/// `ramp`: where leftover curves most likely came from.
pub fn profiles_with_curves(ramp: &GammaRamp) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(color_directory()) else { return Vec::new() };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|path| {
            IccProfile::load(path)
                .ok()
                .and_then(|p| p.vcgt)
                .is_some_and(|curves| GammaRamp::from_curves(&curves).matches(ramp))
        })
        .filter_map(|path| path.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    names.sort();
    names
}

/// Make Windows actually use the display's current default profile, then
/// refresh the graphics card curves.
///
/// Changing the default profile updates what Windows *reports* at once (DXGI
/// and Settings), but on some systems the color pipeline keeps the previous
/// profile's matrix and curves until the display is reconfigured. Switching
/// Auto Color Management off and back on forces that reload; in HDR mode,
/// switching HDR off and back on does; in plain SDR the display mode is set
/// again. The screen blanks briefly, and this
/// blocks for a few seconds.
pub fn reload_active_profile(device_name: &str) -> Result<(), String> {
    let pause = |ms| std::thread::sleep(std::time::Duration::from_millis(ms));
    match display_named(device_name).ok_or_else(|| format!("no active display named {device_name}"))?.mode {
        ColorMode::Sdr => {
            // Windows normally loads a new default by itself here. This is
            // only a nudge, so a refusal doesn't matter: the calibration
            // checks that its profile took effect.
            #[cfg(windows)]
            let _ = windows::reset_display_mode(device_name);
            pause(1500);
        }
        ColorMode::AutoColorManaged => {
            set_auto_color_management(device_name, false)?;
            pause(1500);
            set_auto_color_management(device_name, true)?;
            pause(1500);
        }
        ColorMode::Hdr => {
            set_hdr(device_name, false)?;
            pause(2500);
            set_hdr(device_name, true)?;
            pause(3000);
        }
    }
    refresh_gamma_ramp(device_name)
}

/// Replace whatever curves are in the graphics card with the active
/// profile's own, or with straight lines if it has none.
///
/// Windows applies these curves on top of everything else, Auto Color
/// Management included, and doesn't reliably clear them when the profile
/// they came from stops being active. Every function here that changes a
/// display's profiles ends with this; callers that then switch the display's
/// mode should call it again, because that can load curves too.
///
/// Some drivers ignore curves identical to the ones already loaded, so a
/// slightly different ramp goes first. DisplayCAL's profile loader does the
/// same on every driver.
///
/// Curves that already read as wanted are left alone: on some drivers
/// (NVIDIA with Auto Color Management, it seems) the gamma ramp shares the
/// hardware with the MHC2 profile's curves, and writing one replaces the
/// profile's.
pub fn refresh_gamma_ramp(device_name: &str) -> Result<(), String> {
    const ATTEMPTS: usize = 5;
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(300);
    let wanted = expected_gamma_ramp(device_name);
    if gamma_ramp(device_name).is_some_and(|r| r.matches(&wanted)) {
        return Ok(());
    }
    for _ in 0..ATTEMPTS {
        // Only a trick to make the next call count: its own failure is harmless.
        let _ = set_gamma_ramp(device_name, &wanted.slightly_changed());
        set_gamma_ramp(device_name, &wanted)?;
        // Windows may still be loading the old ones; look again in a moment.
        std::thread::sleep(PAUSE);
        if gamma_ramp(device_name).is_some_and(|r| r.matches(&wanted)) {
            return Ok(());
        }
    }
    Err(format!("the graphics card curves for {device_name} could not be replaced"))
}

/// Read a display's gamma ramp.
pub fn gamma_ramp(device_name: &str) -> Option<GammaRamp> {
    #[cfg(windows)]
    {
        windows::gamma_ramp(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        None
    }
}

/// Load a gamma ramp. It stays until something else replaces it.
pub fn set_gamma_ramp(device_name: &str, ramp: &GammaRamp) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::set_gamma_ramp(device_name, ramp)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, ramp);
        Err("only supported on Windows".into())
    }
}

/// Where installed color profiles live.
pub fn color_directory() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    root.join(r"System32\spool\drivers\color")
}

/// Remove every SDR profile association from a display, so Windows falls
/// back to the EDID. Returns what was there, for [`restore_profiles`].
///
/// This changes a system setting; callers must restore it. The profile files
/// themselves are not touched.
pub fn remove_profiles(device_name: &str) -> Result<ProfileSetup, String> {
    #[cfg(windows)]
    {
        let removed = windows::remove_profiles(device_name)?;
        if let Err(e) = reload_active_profile(device_name) {
            // Don't lose track of what was removed.
            let restored = windows::restore_profiles(device_name, &removed);
            return Err(match restored {
                Ok(()) => e,
                Err(r) => format!("{e}; and {r} (removed: {:?})", removed.profiles),
            });
        }
        Ok(removed)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        Err("only supported on Windows".into())
    }
}

/// Put back the associations [`remove_profiles`] took away, same default.
pub fn restore_profiles(device_name: &str, setup: &ProfileSetup) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::restore_profiles(device_name, setup)?;
        reload_active_profile(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, setup);
        Err("only supported on Windows".into())
    }
}

/// The default profile reported in the per-user and the system-wide scope.
pub fn defaults_by_scope(device_name: &str) -> (Option<String>, Option<String>) {
    #[cfg(windows)]
    {
        windows::defaults_by_scope(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        (None, None)
    }
}

/// Temporarily make an installed profile the display's default; the
/// returned value puts the previous default back (see [`undo_test_profile`]).
pub fn set_test_profile(device_name: &str, name: &str) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        let previous = windows::profile_setup(device_name).and_then(|s| s.default_profile);
        windows::add_default_profile(device_name, name)?;
        reload_active_profile(device_name)?;
        Ok(previous)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, name);
        Err("only supported on Windows".into())
    }
}

/// Make `previous` the default again. The test profile stays associated,
/// since it may have been before; it is only removed if there was no default.
pub fn undo_test_profile(device_name: &str, name: &str, previous: Option<&str>) -> Result<(), String> {
    #[cfg(windows)]
    {
        match previous {
            Some(p) => windows::add_default_profile(device_name, p)?,
            None => windows::remove_profile(device_name, name)?,
        }
        reload_active_profile(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, name, previous);
        Err("only supported on Windows".into())
    }
}

/// Associate an installed profile with a display and make it the default.
pub fn add_default_profile(device_name: &str, name: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::add_default_profile(device_name, name)?;
        refresh_gamma_ramp(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, name);
        Err("only supported on Windows".into())
    }
}

/// Remove one profile association from a display.
pub fn remove_profile(device_name: &str, name: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::remove_profile(device_name, name)?;
        refresh_gamma_ramp(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, name);
        Err("only supported on Windows".into())
    }
}

/// Associate a profile and make it the default, for SDR or for HDR use.
pub fn add_default_profile_for(device_name: &str, name: &str, hdr: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::add_default_profile_for(device_name, name, hdr)?;
        refresh_gamma_ramp(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, name, hdr);
        Err("only supported on Windows".into())
    }
}

/// Whether Windows reads this display's profiles from the user's own list.
pub fn uses_per_user_profiles(device_name: &str) -> Option<bool> {
    #[cfg(windows)]
    {
        windows::uses_per_user_profiles(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        None
    }
}

/// Switch a display from the system-wide profile list to the user's own,
/// keeping its profiles. Changes made in the system-wide list don't always
/// take effect, while those in the user's list do (as in Windows Settings).
/// Returns whether anything changed.
pub fn use_per_user_profiles(device_name: &str) -> Result<bool, String> {
    #[cfg(windows)]
    {
        let switched = windows::use_per_user_profiles(device_name)?;
        if switched {
            reload_active_profile(device_name)?;
        }
        Ok(switched)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        Err("only supported on Windows".into())
    }
}

/// Make an associated profile the default of the standard (SDR) or the
/// extended (advanced color) list.
pub fn set_default_association(device_name: &str, name: &str, extended: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::set_default_association(device_name, name, extended)?;
        refresh_gamma_ramp(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, name, extended);
        Err("only supported on Windows".into())
    }
}

/// Remove one SDR or HDR profile association.
pub fn remove_profile_for(device_name: &str, name: &str, hdr: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::remove_profile_for(device_name, name, hdr)?;
        refresh_gamma_ramp(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, name, hdr);
        Err("only supported on Windows".into())
    }
}

/// What the graphics driver reports about MHC2 calibration on a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mhc2Capabilities {
    /// The driver applies MHC2 matrices and curves on this display.
    pub supported: bool,
    /// Entries in the hardware's per-channel curves.
    pub lut_entries: u32,
    pub matrix_rows: u32,
    pub matrix_columns: u32,
}

/// Ask the driver whether it applies MHC2 calibration on this display (in
/// its current mode).
pub fn mhc2_capabilities(device_name: &str) -> Option<Mhc2Capabilities> {
    #[cfg(windows)]
    {
        windows::mhc2_capabilities(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        None
    }
}

/// The display's default HDR profile, if any.
pub fn hdr_default_profile(device_name: &str) -> Option<String> {
    #[cfg(windows)]
    {
        windows::hdr_default_profile(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        None
    }
}

/// Switch Windows HDR on or off for one display. This changes a system
/// setting until switched back, so callers must restore it.
pub fn set_hdr(device_name: &str, enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::set_hdr(device_name, enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = (device_name, enabled);
        Err("only supported on Windows".into())
    }
}

/// Install a profile file (copies it into [`color_directory`]). Installing
/// alone changes nothing on screen; associating it with a display does.
pub fn install_profile(path: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::install_profile(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Err("only supported on Windows".into())
    }
}

/// Uninstall a profile by file name and delete the file.
pub fn uninstall_profile(name: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        windows::uninstall_profile(name)
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        Err("only supported on Windows".into())
    }
}

/// The display colorimetry DXGI hands to apps (IDXGIOutput6::GetDesc1).
///
/// This is the "physical color volume" Windows reports for the output: the
/// same numbers games and HDR apps read. Microsoft does not document where
/// they come from (EDID, DisplayID, driver or a profile), so comparing them
/// with the EDID and with measurements shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct DxgiColorimetry {
    pub red: crate::color::xyz::Xy,
    pub green: crate::color::xyz::Xy,
    pub blue: crate::color::xyz::Xy,
    pub white: crate::color::xyz::Xy,
    pub min_nits: f64,
    pub max_nits: f64,
    pub max_full_frame_nits: f64,
    pub bits_per_color: u32,
    /// `DXGI_COLOR_SPACE_TYPE`: 0 = sRGB (SDR or ACM), 12 = HDR10.
    pub color_space: i32,
}

pub fn dxgi_colorimetry(device_name: &str) -> Option<DxgiColorimetry> {
    #[cfg(windows)]
    {
        windows::dxgi_colorimetry(device_name)
    }
    #[cfg(not(windows))]
    {
        let _ = device_name;
        None
    }
}

/// Keep the screen on (no display sleep or screensaver) while the calling
/// thread lives. Measurements of a sleeping screen are meaningless.
pub fn keep_display_awake() {
    #[cfg(windows)]
    windows::keep_display_awake();
}

/// Keep a window visible while the taskbar shows a preview of another one
/// ("Peek"), which otherwise hides every other window for the moment.
pub fn exclude_from_peek(window: isize) {
    #[cfg(windows)]
    windows::exclude_from_peek(window);
    #[cfg(not(windows))]
    let _ = window;
}

/// Where a window is if its middle can't be seen right now: "minimized" or
/// "behind the Start menu". `None` if it is in plain sight. The outer edges are ignored, so a taskbar doesn't count.
///
/// Windows that let clicks through, such as screen dimmers, go unnoticed.
pub fn what_covers(window: isize) -> Option<String> {
    #[cfg(windows)]
    {
        windows::what_covers(window)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// Put a window back above the others, also if it was minimized, without
/// taking the keyboard away from the app in use.
pub fn bring_back(window: isize) {
    #[cfg(windows)]
    windows::bring_back(window);
    #[cfg(not(windows))]
    let _ = window;
}

/// The display with this GDI device name, if known.
pub fn display_named(device_name: &str) -> Option<DisplayInfo> {
    displays().into_iter().find(|d| d.device_name.eq_ignore_ascii_case(device_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slightly_changed_ramp_differs_but_looks_the_same() {
        let ramp = GammaRamp::linear();
        assert_ne!(ramp.slightly_changed().0, ramp.0);
        assert!(ramp.slightly_changed().matches(&ramp));
    }

    #[test]
    fn gamma_ramp_from_curves() {
        let straight = vec![0.0, 1.0];
        assert!(GammaRamp::from_curves(&[straight.clone(), straight.clone(), straight.clone()]).is_linear());
        // Halved blue: clearly not a straight line.
        let dim = GammaRamp::from_curves(&[straight.clone(), straight, vec![0.0, 0.25, 0.5]]);
        assert!(!dim.is_linear());
        assert_eq!(dim.0[2][255], 32768);
        // 8-bit graphics cards return values rounded to whole codes.
        let rounded = GammaRamp(dim.0.map(|c| c.map(|v| (v / 257) * 257)));
        assert!(rounded.matches(&dim));
    }

    #[test]
    fn hdr_scale_uses_sdr_white() {
        let mut d = DisplayInfo {
            device_name: r"\\.\DISPLAY2".into(),
            friendly_name: "Test".into(),
            mode: ColorMode::Hdr,
            sdr_white_nits: Some(240.0),
            bits_per_channel: Some(10),
            acm_supported: Some(true),
            built_in: false,
        };
        assert_eq!(d.scrgb_scale(), 3.0);
        assert_eq!(d.short_name(), "Test (DISPLAY2)");
        d.mode = ColorMode::AutoColorManaged;
        assert_eq!(d.scrgb_scale(), 1.0);
    }

    #[test]
    fn query_does_not_crash() {
        // On Windows this lists real displays; elsewhere it's empty.
        for d in displays() {
            assert!(!d.device_name.is_empty());
        }
    }
}
