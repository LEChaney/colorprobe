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
                built_in: is_built_in(target.outputTechnology),
            })
        })
        .collect()
}

fn is_built_in(connection: windows::Win32::Devices::Display::DISPLAYCONFIG_VIDEO_OUTPUT_TECHNOLOGY) -> bool {
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS, DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
    };
    [
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED,
        DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS,
    ]
    .contains(&connection)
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

// ----- EDID and color profiles -------------------------------------------------

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_BINARY, RegGetValueW};
use windows::Win32::UI::ColorSystem::{
    CPST_STANDARD_DISPLAY_COLOR_MODE, CPT_ICC, ColorProfileAddDisplayAssociation, ColorProfileGetDisplayDefault,
    ColorProfileGetDisplayList, ColorProfileGetDisplayUserScope, ColorProfileRemoveDisplayAssociation,
    WCS_PROFILE_MANAGEMENT_SCOPE, WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
};
use windows::core::{HSTRING, PWSTR};

use super::{GammaRamp, ProfileSetup};

/// The active path whose source has this GDI name.
fn path_named(device_name: &str) -> Option<DISPLAYCONFIG_PATH_INFO> {
    active_paths().into_iter().find(|p| {
        source_name(p.sourceInfo.adapterId, p.sourceInfo.id).is_some_and(|n| n.eq_ignore_ascii_case(device_name))
    })
}

/// Read the EDID Windows cached in the registry for this monitor.
///
/// The target's device path looks like `\?\DISPLAY#LDN2416#4&f5932d0&0&UID4165#{guid}`;
/// its middle parts name the key under `HKLM\SYSTEM\CurrentControlSet\Enum\DISPLAY`.
pub fn edid(device_name: &str) -> Option<Vec<u8>> {
    let path = path_named(device_name)?;
    let target: DISPLAYCONFIG_TARGET_DEVICE_NAME =
        unsafe { query(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, path.targetInfo.adapterId, path.targetInfo.id) }?;
    let device_path = wide_to_string(&target.monitorDevicePath);
    let parts: Vec<&str> = device_path.split('#').collect();
    let (model, instance) = (parts.get(1)?, parts.get(2)?);
    let key = HSTRING::from(format!(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{model}\{instance}\Device Parameters"));
    let mut buf = vec![0u8; 1024];
    let mut size = buf.len() as u32;
    // SAFETY: `buf` is valid for `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &key,
            &HSTRING::from("EDID"),
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then(|| {
        buf.truncate(size as usize);
        buf
    })
}

/// Take ownership of a string Windows allocated with LocalAlloc.
fn take_pwstr(p: PWSTR) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: Windows returned a valid NUL-terminated string.
    let s = unsafe { p.to_string() }.ok();
    // SAFETY: the API documents LocalFree as the way to release it.
    unsafe {
        let _ = LocalFree(Some(HLOCAL(p.0.cast())));
    }
    s
}

fn scope_of(path: &DISPLAYCONFIG_PATH_INFO) -> WCS_PROFILE_MANAGEMENT_SCOPE {
    // SAFETY: plain query with valid IDs.
    unsafe { ColorProfileGetDisplayUserScope(path.targetInfo.adapterId, path.sourceInfo.id) }
        .unwrap_or(WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER)
}

pub fn profile_setup(device_name: &str) -> Option<ProfileSetup> {
    let path = path_named(device_name)?;
    let scope = scope_of(&path);
    let (adapter, source) = (path.targetInfo.adapterId, path.sourceInfo.id);

    let mut list: *mut PWSTR = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: out-pointers are valid; the list is freed below.
    let mut profiles = Vec::new();
    let r = unsafe { ColorProfileGetDisplayList(scope, adapter, source, &mut list, &mut count) };
    if r.is_ok() && !list.is_null() {
        for i in 0..count as usize {
            // SAFETY: Windows returned `count` entries.
            let p = unsafe { *list.add(i) };
            if !p.is_null()
                && let Ok(s) = unsafe { p.to_string() }
            {
                profiles.push(s);
            }
        }
        // SAFETY: the whole list is one LocalAlloc block.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(list.cast())));
        }
    }
    // SAFETY: out-pointer handled by take_pwstr.
    let default_profile = unsafe {
        ColorProfileGetDisplayDefault(scope, adapter, source, CPT_ICC, CPST_STANDARD_DISPLAY_COLOR_MODE)
    }
    .ok()
    .and_then(take_pwstr)
    .filter(|s| !s.is_empty());

    Some(ProfileSetup {
        per_user: scope == WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
        profiles,
        default_profile,
    })
}

/// Remove associations until Windows reports no default profile.
///
/// Under advanced color, Windows hides the association list from
/// `ColorProfileGetDisplayList`, but still reports the default. Removing the
/// default promotes the next one, so repeat until none is left; the order
/// removed is the order to restore.
pub fn remove_profiles(device_name: &str) -> Result<ProfileSetup, String> {
    let before = profile_setup(device_name).ok_or_else(|| format!("no active display named {device_name}"))?;
    let path = path_named(device_name).ok_or("display disappeared")?;
    let scope = scope_of(&path);
    let remove = |name: &str| {
        // SAFETY: plain call with valid arguments.
        unsafe {
            ColorProfileRemoveDisplayAssociation(scope, &HSTRING::from(name), path.targetInfo.adapterId, path.sourceInfo.id, false)
        }
        .map_err(|e| format!("could not remove {name}: {e}"))
    };
    let mut removed: Vec<String> = Vec::new();
    // If one can't be removed, put back those already gone.
    let undo = |removed: &[String], error: String| {
        let setup = ProfileSetup {
            per_user: before.per_user,
            default_profile: removed.first().cloned(),
            profiles: removed.to_vec(),
        };
        match restore_profiles(device_name, &setup) {
            Ok(()) => error,
            Err(e) => format!("{error}; and {e} (removed: {removed:?})"),
        }
    };
    for _ in 0..64 {
        let Some(current) = profile_setup(device_name).and_then(|s| s.default_profile) else { break };
        if removed.contains(&current) {
            break; // Windows keeps reporting it; don't loop forever
        }
        remove(&current).map_err(|e| undo(&removed, e))?;
        removed.push(current);
    }
    let rest: Vec<String> = before.profiles.iter().filter(|n| !removed.contains(n)).cloned().collect();
    for name in rest {
        remove(&name).map_err(|e| undo(&removed, e))?;
        removed.push(name);
    }
    Ok(ProfileSetup {
        per_user: before.per_user,
        default_profile: removed.first().cloned(),
        profiles: removed,
    })
}

/// Re-add what [`remove_profiles`] removed: the others first (in reverse
/// removal order), then the original default as default.
pub fn restore_profiles(device_name: &str, setup: &ProfileSetup) -> Result<(), String> {
    let path = path_named(device_name).ok_or_else(|| format!("no active display named {device_name}"))?;
    let scope = scope_of(&path);
    let add = |name: &str, default: bool| {
        // SAFETY: plain call with valid arguments.
        unsafe {
            ColorProfileAddDisplayAssociation(scope, &HSTRING::from(name), path.targetInfo.adapterId, path.sourceInfo.id, default, false)
        }
        .map_err(|e| format!("could not restore {name}: {e}"))
    };
    for name in setup.profiles.iter().rev().filter(|n| Some(*n) != setup.default_profile.as_ref()) {
        add(name, false)?;
    }
    if let Some(d) = &setup.default_profile {
        add(d, true)?;
    }
    Ok(())
}

/// `CLASS_MONITOR` ('mntr'), the device class of displays for the Wcs* calls.
const CLASS_MONITOR: u32 = 0x6d6e_7472;

/// The monitor's device path, which names it for the Wcs* calls.
fn monitor_device_path(device_name: &str) -> Option<String> {
    let path = path_named(device_name)?;
    let target: DISPLAYCONFIG_TARGET_DEVICE_NAME =
        unsafe { query(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, path.targetInfo.adapterId, path.targetInfo.id) }?;
    Some(wide_to_string(&target.monitorDevicePath))
}

/// The monitor's device ID as the Wcs* calls want it, like
/// `MONITOR\SAM0526\{4d36e96e-e325-11ce-bfc1-08002be10318}\0005`.
fn monitor_device_id(device_name: &str) -> Option<String> {
    use windows::Win32::Graphics::Gdi::{DISPLAY_DEVICEW, EnumDisplayDevicesW};
    const EDD_GET_DEVICE_INTERFACE_NAME: u32 = 1;
    let interface = monitor_device_path(device_name)?;
    let adapter = HSTRING::from(device_name);
    let entry = |i: u32, flags: u32| {
        let mut dd = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        // SAFETY: `dd` is a valid, sized DISPLAY_DEVICEW.
        unsafe { EnumDisplayDevicesW(&adapter, i, &mut dd, flags) }.as_bool().then(|| wide_to_string(&dd.DeviceID))
    };
    (0..16)
        .map_while(|i| entry(i, EDD_GET_DEVICE_INTERFACE_NAME).map(|id| (i, id)))
        .find(|(_, id)| id.eq_ignore_ascii_case(&interface))
        .and_then(|(i, _)| entry(i, 0))
}

/// Whether Windows reads this display's profiles from the user's own list
/// ("Use my settings for this device") rather than the system-wide one.
pub fn uses_per_user_profiles(device_name: &str) -> Option<bool> {
    use windows::Win32::UI::ColorSystem::WcsGetUsePerUserProfiles;
    let device = HSTRING::from(monitor_device_id(device_name)?);
    let mut on = windows::core::BOOL(0);
    // SAFETY: plain query with a valid out-pointer.
    unsafe { WcsGetUsePerUserProfiles(&device, CLASS_MONITOR, &mut on) }.as_bool().then_some(on.as_bool())
}

/// Switch a display to the user's own profile list, as the Settings app does
/// when a profile is added there, copying the system-wide associations over
/// so nothing changes on screen. Returns whether it switched.
pub fn use_per_user_profiles(device_name: &str) -> Result<bool, String> {
    use windows::Win32::UI::ColorSystem::WcsSetUsePerUserProfiles;
    let path = path_named(device_name).ok_or_else(|| format!("no active display named {device_name}"))?;
    if scope_of(&path) == WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER {
        return Ok(false);
    }
    let before = profile_setup(device_name).unwrap_or_default();
    let hdr_before = hdr_default_profile(device_name);
    let device = HSTRING::from(monitor_device_id(device_name).ok_or("the monitor has no device ID")?);
    // SAFETY: plain call with a valid string.
    if !unsafe { WcsSetUsePerUserProfiles(&device, CLASS_MONITOR, true) }.as_bool()
        || scope_of(&path) != WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER
    {
        return Err(format!("Windows didn't switch {device_name} to per-user profiles"));
    }
    restore_profiles(device_name, &before)?;
    if let Some(name) = hdr_before {
        add_default_profile_for(device_name, &name, true)?;
    }
    Ok(true)
}

/// Run `f` with a device context for one display.
fn with_display_dc<T>(device_name: &str, f: impl FnOnce(windows::Win32::Graphics::Gdi::HDC) -> T) -> Option<T> {
    use windows::Win32::Graphics::Gdi::{CreateDCW, DeleteDC};
    let name = HSTRING::from(device_name);
    // SAFETY: the DC is checked, only used by `f`, and deleted here.
    unsafe {
        let dc = CreateDCW(&name, &name, None, None);
        if dc.is_invalid() {
            return None;
        }
        let result = f(dc);
        let _ = DeleteDC(dc);
        Some(result)
    }
}

pub fn gamma_ramp(device_name: &str) -> Option<GammaRamp> {
    let mut ramp = [[0u16; 256]; 3];
    // SAFETY: the buffer has the documented size, 3 × 256 words.
    let ok = with_display_dc(device_name, |dc| unsafe {
        windows::Win32::UI::ColorSystem::GetDeviceGammaRamp(dc, ramp.as_mut_ptr().cast()).as_bool()
    })?;
    ok.then_some(GammaRamp(ramp))
}

pub fn set_gamma_ramp(device_name: &str, ramp: &GammaRamp) -> Result<(), String> {
    // SAFETY: the buffer has the documented size, 3 × 256 words.
    let ok = with_display_dc(device_name, |dc| unsafe {
        windows::Win32::UI::ColorSystem::SetDeviceGammaRamp(dc, ramp.0.as_ptr().cast()).as_bool()
    });
    if ok == Some(true) { Ok(()) } else { Err(format!("Windows refused the gamma ramp for {device_name}")) }
}

/// Ask Windows not to turn the display off while this thread runs.
pub fn keep_display_awake() {
    use windows::Win32::System::Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState};
    // SAFETY: plain call; the state lasts until the thread exits.
    unsafe {
        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    }
}

fn hwnd(window: isize) -> windows::Win32::Foundation::HWND {
    windows::Win32::Foundation::HWND(window as *mut _)
}

pub fn exclude_from_peek(window: isize) {
    use windows::Win32::Graphics::Dwm::{DWMWA_EXCLUDED_FROM_PEEK, DwmSetWindowAttribute};
    let yes: i32 = 1;
    // SAFETY: the pointer and size describe `yes`. Failing is harmless.
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd(window), DWMWA_EXCLUDED_FROM_PEEK, (&raw const yes).cast(), size_of::<i32>() as u32);
    }
}

pub fn bring_back(window: isize) {
    use windows::Win32::UI::WindowsAndMessaging::{
        HWND_TOPMOST, IsIconic, SW_SHOWNOACTIVATE, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        ShowWindowAsync,
    };
    let window = hwnd(window);
    // SAFETY: plain calls on a window handle; a stale one only fails.
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_SHOWNOACTIVATE);
        }
        let flags = SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        let _ = SetWindowPos(window, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
    }
}

pub fn what_covers(window: isize) -> Option<String> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromPoint};
    use windows::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, OpenInputDesktop};
    use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetClientRect, IsIconic, WindowFromPoint};
    use windows::Win32::Graphics::Gdi::ClientToScreen;

    /// The share of the window left out at each edge.
    const EDGE: f64 = 0.15;
    /// Points checked across and down.
    const POINTS: i32 = 7;

    let window = hwnd(window);
    // SAFETY: plain queries; every pointer is to a local of the right type.
    unsafe {
        // The lock screen and administrator prompts are on a desktop of
        // their own, which ordinary programs can't open.
        match OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) {
            Ok(desktop) => {
                let _ = CloseDesktop(desktop);
            }
            Err(_) => return Some("behind the lock screen or an administrator prompt".into()),
        }
        if IsIconic(window).as_bool() {
            return Some("minimized".into());
        }
        let mut cloaked = 0u32;
        let size = size_of::<u32>() as u32;
        if DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size).is_ok() && cloaked != 0 {
            return Some("on another virtual desktop".into());
        }
        let (mut area, mut corner) = (RECT::default(), POINT::default());
        if GetClientRect(window, &mut area).is_err() || !ClientToScreen(window, &mut corner).as_bool() {
            return None;
        }
        let along = |length: i32, i: i32| {
            let share = EDGE + (1.0 - 2.0 * EDGE) * f64::from(i) / f64::from(POINTS - 1);
            (f64::from(length) * share) as i32
        };
        for (i, j) in (0..POINTS).flat_map(|i| (0..POINTS).map(move |j| (i, j))) {
            let point = POINT { x: corner.x + along(area.right, i), y: corner.y + along(area.bottom, j) };
            if MonitorFromPoint(point, MONITOR_DEFAULTTONULL).is_invalid() {
                continue;
            }
            let above = GetAncestor(WindowFromPoint(point), GA_ROOT);
            if above != window {
                return Some(format!("behind {}", program_of(above)));
            }
        }
    }
    None
}

/// The program a window belongs to, in words. Not the window's title, which
/// may be private.
fn program_of(window: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    use windows::core::PWSTR;

    let mut path = [0u16; 512];
    let mut length = path.len() as u32;
    // SAFETY: `length` says how much room `path` has; the handle is closed.
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        if let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id) {
            let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
            let _ = CloseHandle(process);
            if found.is_err() {
                length = 0;
            }
        } else {
            length = 0;
        }
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    let name = path.rsplit('\\').next().unwrap_or_default().trim_end_matches(".exe");
    match name.to_ascii_lowercase().as_str() {
        "" => "another window".into(),
        "startmenuexperiencehost" | "searchhost" | "searchapp" => "the Start menu".into(),
        "explorer" => "Alt+Tab, the desktop or File Explorer".into(),
        "shellexperiencehost" | "shellhost" => "a Windows notification or panel".into(),
        _ => name.to_owned(),
    }
}

/// The default profile in the per-user and the system-wide scope.
pub fn defaults_by_scope(device_name: &str) -> (Option<String>, Option<String>) {
    use windows::Win32::UI::ColorSystem::WCS_PROFILE_MANAGEMENT_SCOPE_SYSTEM_WIDE;
    let Some(path) = path_named(device_name) else { return (None, None) };
    let get = |scope| {
        // SAFETY: out-pointer handled by take_pwstr.
        unsafe {
            ColorProfileGetDisplayDefault(scope, path.targetInfo.adapterId, path.sourceInfo.id, CPT_ICC, CPST_STANDARD_DISPLAY_COLOR_MODE)
        }
        .ok()
        .and_then(take_pwstr)
        .filter(|s| !s.is_empty())
    };
    (get(WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER), get(WCS_PROFILE_MANAGEMENT_SCOPE_SYSTEM_WIDE))
}

/// Associate an installed profile with the display and make it the default.
pub fn add_default_profile(device_name: &str, name: &str) -> Result<(), String> {
    add_default_profile_for(device_name, name, false)
}

/// Remove one association.
pub fn remove_profile(device_name: &str, name: &str) -> Result<(), String> {
    remove_profile_for(device_name, name, false)
}

/// Associate a profile and make it the default, for SDR (`hdr` false) or
/// for HDR ("advanced color") use.
pub fn add_default_profile_for(device_name: &str, name: &str, hdr: bool) -> Result<(), String> {
    let path = path_named(device_name).ok_or_else(|| format!("no active display named {device_name}"))?;
    // SAFETY: plain call with valid arguments.
    unsafe {
        ColorProfileAddDisplayAssociation(scope_of(&path), &HSTRING::from(name), path.targetInfo.adapterId, path.sourceInfo.id, true, hdr)
    }
    .map_err(|e| format!("could not add {name}: {e}"))?;
    // Adding a profile that was already associated leaves the default alone.
    set_default_association(device_name, name, hdr)
}

/// Make an already associated profile the default for one color mode list
/// (`extended`: the advanced color list) without adding it.
pub fn set_default_association(device_name: &str, name: &str, extended: bool) -> Result<(), String> {
    use windows::Win32::UI::ColorSystem::{CPST_EXTENDED_DISPLAY_COLOR_MODE, ColorProfileSetDisplayDefaultAssociation};
    let path = path_named(device_name).ok_or_else(|| format!("no active display named {device_name}"))?;
    let subtype = if extended { CPST_EXTENDED_DISPLAY_COLOR_MODE } else { CPST_STANDARD_DISPLAY_COLOR_MODE };
    // SAFETY: plain call with valid arguments.
    unsafe {
        ColorProfileSetDisplayDefaultAssociation(scope_of(&path), &HSTRING::from(name), CPT_ICC, subtype, path.targetInfo.adapterId, path.sourceInfo.id)
    }
    .map_err(|e| format!("could not make {name} the default: {e}"))
}

/// Remove one SDR or HDR association.
pub fn remove_profile_for(device_name: &str, name: &str, hdr: bool) -> Result<(), String> {
    let path = path_named(device_name).ok_or_else(|| format!("no active display named {device_name}"))?;
    // SAFETY: plain call with valid arguments.
    unsafe {
        ColorProfileRemoveDisplayAssociation(scope_of(&path), &HSTRING::from(name), path.targetInfo.adapterId, path.sourceInfo.id, hdr)
    }
    .map_err(|e| format!("could not remove {name}: {e}"))
}

// `ColorProfileGetDeviceCapabilities` (mscms.dll, icm.h in SDK 10.0.26100): what the
// driver says about MHC2 support on one display. Not in the `windows` crate.
#[link(name = "mscms")]
unsafe extern "system" {
    fn ColorProfileGetDeviceCapabilities(
        scope: WCS_PROFILE_MANAGEMENT_SCOPE,
        adapter: LUID,
        source: u32,
        caps_type: i32,
        caps: *mut std::ffi::c_void,
    ) -> i32;
}

/// Whether the driver applies MHC2 calibration on this display, and the
/// hardware LUT size and matrix shape it reports.
pub fn mhc2_capabilities(device_name: &str) -> Option<super::Mhc2Capabilities> {
    use windows::Win32::UI::ColorSystem::{MicrosoftHardwareColorV2, WCS_DEVICE_MHC2_CAPABILITIES};
    let path = path_named(device_name)?;
    let mut caps = WCS_DEVICE_MHC2_CAPABILITIES { Size: std::mem::size_of::<WCS_DEVICE_MHC2_CAPABILITIES>() as u32, ..Default::default() };
    // SAFETY: `caps` is the documented out-structure with its size filled in.
    let hr = unsafe {
        ColorProfileGetDeviceCapabilities(
            scope_of(&path),
            path.targetInfo.adapterId,
            path.sourceInfo.id,
            MicrosoftHardwareColorV2.0,
            (&mut caps as *mut WCS_DEVICE_MHC2_CAPABILITIES).cast(),
        )
    };
    (hr >= 0).then(|| super::Mhc2Capabilities {
        supported: caps.SupportsMhc2.as_bool(),
        lut_entries: caps.RegammaLutEntryCount,
        matrix_rows: caps.CscXyzMatrixRows,
        matrix_columns: caps.CscXyzMatrixColumns,
    })
}

/// The display's default HDR ("advanced color") profile, if any.
pub fn hdr_default_profile(device_name: &str) -> Option<String> {
    use windows::Win32::UI::ColorSystem::CPST_EXTENDED_DISPLAY_COLOR_MODE;
    let path = path_named(device_name)?;
    // SAFETY: out-pointer handled by take_pwstr.
    unsafe {
        ColorProfileGetDisplayDefault(scope_of(&path), path.targetInfo.adapterId, path.sourceInfo.id, CPT_ICC, CPST_EXTENDED_DISPLAY_COLOR_MODE)
    }
    .ok()
    .and_then(take_pwstr)
    .filter(|s| !s.is_empty())
}

/// `DISPLAYCONFIG_DEVICE_INFO_SET_HDR_STATE` (wingdi.h, SDK 10.0.26100).
const SET_HDR_STATE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(16);
/// `DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE`, the older HDR switch.
const SET_ADVANCED_COLOR_STATE: DISPLAYCONFIG_DEVICE_INFO_TYPE = DISPLAYCONFIG_DEVICE_INFO_TYPE(10);

/// Switch Windows HDR on or off for one display (Settings → Display → Use
/// HDR). It stays until changed back, so callers must restore it.
pub fn set_hdr(device_name: &str, enabled: bool) -> Result<(), String> {
    let path = path_named(device_name).ok_or_else(|| format!("no active display named {device_name}"))?;
    let send = |kind| {
        let packet = SetWcgState {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: kind,
                size: std::mem::size_of::<SetWcgState>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            },
            flags: u32::from(enabled),
        };
        // SAFETY: `packet` is a repr(C) request (header + one bitfield) that
        // matches DISPLAYCONFIG_SET_HDR_STATE and _SET_ADVANCED_COLOR_STATE.
        unsafe { DisplayConfigSetDeviceInfo((&packet as *const SetWcgState).cast()) }
    };
    match send(SET_HDR_STATE) {
        0 => Ok(()),
        _ => match send(SET_ADVANCED_COLOR_STATE) {
            0 => Ok(()),
            status => Err(format!("Windows refused to switch HDR (error {status})")),
        },
    }
}

/// Set a display's current mode again, as if it had changed. Windows then
/// reconfigures the output; the screen blanks briefly.
pub fn reset_display_mode(device_name: &str) -> Result<(), String> {
    use windows::Win32::Graphics::Gdi::{
        CDS_RESET, ChangeDisplaySettingsExW, DEVMODEW, DISP_CHANGE_SUCCESSFUL, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
    };
    let name = HSTRING::from(device_name);
    let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
    // SAFETY: `mode` is a valid DEVMODEW with its size set, and both calls only read the name.
    let status = unsafe {
        if !EnumDisplaySettingsW(&name, ENUM_CURRENT_SETTINGS, &mut mode).as_bool() {
            return Err(format!("could not read the display mode of {device_name}"));
        }
        ChangeDisplaySettingsExW(&name, Some(&mode), None, CDS_RESET, None)
    };
    if status == DISP_CHANGE_SUCCESSFUL { Ok(()) } else { Err(format!("Windows refused to reset {device_name} ({})", status.0)) }
}

/// What DXGI reports for the output with this GDI name.
pub fn dxgi_colorimetry(device_name: &str) -> Option<super::DxgiColorimetry> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, IDXGIOutput6};
    use windows::core::Interface;
    // SAFETY: COM calls on valid interfaces; loops end when DXGI reports no more items.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            a += 1;
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                o += 1;
                let Ok(out6) = output.cast::<IDXGIOutput6>() else { continue };
                let Ok(d) = out6.GetDesc1() else { continue };
                if !wide_to_string(&d.DeviceName).eq_ignore_ascii_case(device_name) {
                    continue;
                }
                let xy = |p: [f32; 2]| crate::color::xyz::Xy::new(f64::from(p[0]), f64::from(p[1]));
                return Some(super::DxgiColorimetry {
                    red: xy(d.RedPrimary),
                    green: xy(d.GreenPrimary),
                    blue: xy(d.BluePrimary),
                    white: xy(d.WhitePoint),
                    min_nits: f64::from(d.MinLuminance),
                    max_nits: f64::from(d.MaxLuminance),
                    max_full_frame_nits: f64::from(d.MaxFullFrameLuminance),
                    bits_per_color: d.BitsPerColor,
                    color_space: d.ColorSpace.0,
                });
            }
        }
        None
    }
}

/// Copy a profile into Windows' color folder and add it to the system's list.
pub fn install_profile(path: &std::path::Path) -> Result<(), String> {
    use windows::Win32::UI::ColorSystem::InstallColorProfileW;
    use windows::core::PCWSTR;
    // SAFETY: plain call with a valid NUL-terminated path.
    unsafe { InstallColorProfileW(PCWSTR::null(), &HSTRING::from(path.as_os_str())) }
        .ok()
        .map_err(|e| format!("could not install {}: {e}", path.display()))
}

/// Remove an installed profile (by file name) and delete its file.
pub fn uninstall_profile(name: &str) -> Result<(), String> {
    use windows::Win32::UI::ColorSystem::UninstallColorProfileW;
    use windows::core::PCWSTR;
    // SAFETY: plain call with valid arguments.
    unsafe { UninstallColorProfileW(PCWSTR::null(), &HSTRING::from(name), true) }
        .ok()
        .map_err(|e| format!("could not uninstall {name}: {e}"))
}
