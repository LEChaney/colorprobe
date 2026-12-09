//! Windows: read each display's color mode with the DisplayConfig API.
//!
//! `QueryDisplayConfig` lists the active source → monitor paths. For each one
//! `DisplayConfigGetDeviceInfo` gives:
//!
//! * the source's GDI name (`\\.\DISPLAY1`), which matches window toolkits;
//! * the monitor's friendly name;
//! * the advanced-color state: SDR, wide color (ACM) or HDR;
//! * the SDR white level used in HDR mode.
//!
//! `DisplayConfigSetDeviceInfo` can also switch Auto Color Management on or off.

use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo, DisplayConfigSetDeviceInfo,
    GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, LUID};

use super::{ColorMode, DisplayInfo};

/// `DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2` (Windows 11 24H2+).
/// Not yet in the `windows` crate, so declared here from the SDK header.
const GET_ADVANCED_COLOR_INFO_2: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(15);

/// `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2` from wingdi.h.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct AdvancedColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    /// Bit flags; bit 1 = advanced color active.
    flags: u32,
    color_encoding: i32,
    bits_per_color_channel: u32,
    /// `DISPLAYCONFIG_ADVANCED_COLOR_MODE`: 0 SDR, 1 WCG (ACM), 2 HDR.
    active_color_mode: i32,
}

/// `DISPLAYCONFIG_DEVICE_INFO_SET_WCG_STATE` (wingdi.h, SDK 10.0.26100).
const SET_WCG_STATE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(17);

/// `DISPLAYCONFIG_SET_WCG_STATE`: header + a bitfield whose bit 0 is `enableWcg`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SetWcgState {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    flags: u32,
}

/// Switch Auto Color Management (Windows' "wide color gamut" mode) on or off
/// for the display with this GDI name. This is the same switch as in
/// Settings → Display, and it stays until changed back.
pub fn set_auto_color_management(device_name: &str, enabled: bool) -> Result<(), String> {
    let path = active_paths()
        .into_iter()
        .find(|p| {
            source_name(p.sourceInfo.adapterId, p.sourceInfo.id)
                .is_some_and(|n| n.eq_ignore_ascii_case(device_name))
        })
        .ok_or_else(|| format!("no active display named {device_name}"))?;
    let target = path.targetInfo;
    let packet = SetWcgState {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: SET_WCG_STATE,
            size: std::mem::size_of::<SetWcgState>() as u32,
            adapterId: target.adapterId,
            id: target.id,
        },
        flags: u32::from(enabled),
    };
    // SAFETY: `packet` is a repr(C) request that starts with its header.
    let status = unsafe { DisplayConfigSetDeviceInfo((&packet as *const SetWcgState).cast()) };
    if status == 0 {
        Ok(())
    } else {
        Err(format!("Windows refused to change the color mode (error {status})"))
    }
}

pub fn displays() -> Vec<DisplayInfo> {
    active_paths()
        .iter()
        .filter_map(|path| {
            let source = path.sourceInfo;
            let target = path.targetInfo;
            let device_name = source_name(source.adapterId, source.id)?;
            let friendly_name = target_name(target.adapterId, target.id).unwrap_or_default();
            let (mode, bits, acm_supported) = color_mode(target.adapterId, target.id).unwrap_or((ColorMode::Sdr, None, None));
            Some(DisplayInfo {
                device_name,
                friendly_name,
                mode,
                sdr_white_nits: sdr_white(target.adapterId, target.id),
                bits_per_channel: bits,
                acm_supported,
            })
        })
        .collect()
}

fn active_paths() -> Vec<DISPLAYCONFIG_PATH_INFO> {
    // The topology can change between the two calls; retry a few times.
    for _ in 0..3 {
        let (mut n_paths, mut n_modes) = (0u32, 0u32);
        // SAFETY: both pointers are valid for writes.
        if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut n_paths, &mut n_modes) } != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); n_paths as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); n_modes as usize];
        // SAFETY: the buffers have the lengths we pass.
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut n_paths,
                paths.as_mut_ptr(),
                &mut n_modes,
                modes.as_mut_ptr(),
                None,
            )
        };
        if status == ERROR_SUCCESS {
            paths.truncate(n_paths as usize);
            return paths;
        }
    }
    Vec::new()
}

/// Fill in a request header and ask Windows.
///
/// # Safety
/// `T` must be a `#[repr(C)]` DisplayConfig request structure that starts
/// with a `DISPLAYCONFIG_DEVICE_INFO_HEADER`.
unsafe fn query<T: Default>(kind: DISPLAYCONFIG_DEVICE_INFO_TYPE, adapter: LUID, id: u32) -> Option<T> {
    let mut packet = T::default();
    let header = (&mut packet as *mut T).cast::<DISPLAYCONFIG_DEVICE_INFO_HEADER>();
    // SAFETY: per this function's contract the header is at offset 0.
    let status = unsafe {
        header.write(DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: kind,
            size: std::mem::size_of::<T>() as u32,
            adapterId: adapter,
            id,
        });
        DisplayConfigGetDeviceInfo(header)
    };
    (status == 0).then_some(packet)
}

fn wide_to_string(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

fn source_name(adapter: LUID, id: u32) -> Option<String> {
    let p: DISPLAYCONFIG_SOURCE_DEVICE_NAME =
        unsafe { query(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, adapter, id) }?;
    Some(wide_to_string(&p.viewGdiDeviceName))
}

fn target_name(adapter: LUID, id: u32) -> Option<String> {
    let p: DISPLAYCONFIG_TARGET_DEVICE_NAME =
        unsafe { query(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, adapter, id) }?;
    Some(wide_to_string(&p.monitorFriendlyDeviceName))
}

/// The mode, bits per channel, and whether ACM (wide color) is supported.
fn color_mode(adapter: LUID, id: u32) -> Option<(ColorMode, Option<u32>, Option<bool>)> {
    // Newer Windows reports the mode directly.
    if let Some(p) = unsafe { query::<AdvancedColorInfo2>(GET_ADVANCED_COLOR_INFO_2, adapter, id) } {
        let mode = match p.active_color_mode {
            2 => ColorMode::Hdr,
            1 => ColorMode::AutoColorManaged,
            _ => ColorMode::Sdr,
        };
        // Bit 6: wideColorSupported.
        return Some((mode, Some(p.bits_per_color_channel), Some(p.flags & (1 << 6) != 0)));
    }
    // Older Windows: advancedColorEnabled (bit 1) + wideColorEnforced (bit 2).
    let p: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO = unsafe { query(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, adapter, id) }?;
    // SAFETY: the union is a plain u32 bitfield either way.
    let bits = unsafe { p.Anonymous.value };
    let enabled = bits & 0b10 != 0;
    let wide_enforced = bits & 0b100 != 0;
    let mode = match (enabled, wide_enforced) {
        (false, _) => ColorMode::Sdr,
        (true, true) => ColorMode::AutoColorManaged,
        (true, false) => ColorMode::Hdr,
    };
    Some((mode, Some(p.bitsPerColorChannel), None))
}

fn sdr_white(adapter: LUID, id: u32) -> Option<f64> {
    let p: DISPLAYCONFIG_SDR_WHITE_LEVEL =
        unsafe { query(DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, adapter, id) }?;
    // Documented as a multiplier of 80 nits, scaled by 1000.
    (p.SDRWhiteLevel > 0).then(|| f64::from(p.SDRWhiteLevel) / 1000.0 * 80.0)
}
