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

#[cfg(windows)]
mod windows;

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

/// The display with this GDI device name, if known.
pub fn display_named(device_name: &str) -> Option<DisplayInfo> {
    displays().into_iter().find(|d| d.device_name.eq_ignore_ascii_case(device_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdr_scale_uses_sdr_white() {
        let mut d = DisplayInfo {
            device_name: r"\\.\DISPLAY2".into(),
            friendly_name: "Test".into(),
            mode: ColorMode::Hdr,
            sdr_white_nits: Some(240.0),
            bits_per_channel: Some(10),
            acm_supported: Some(true),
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
