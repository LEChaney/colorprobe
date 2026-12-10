//! The Probe tab: show (or point the sensor at) a color, measure it, and
//! explain what came out.

use egui::{Color32, RichText, Ui};

use crate::color::patch_color::{KnownColor, PatchColor, StandardSpace};
use crate::color::temperature;
use crate::platform::{ColorMode, DisplayInfo};
use crate::explain::reading::{Insight, Tone};
use crate::session::UnlockPolicy;

use super::app::{App, DeviceState};
use super::diagram::{self, DiagramContent, Marker};
use super::patch::{PRESETS_8BIT, PRESETS_WIDE};
use super::patch_protocol::SwapColor;

pub fn show(app: &mut App, ui: &mut Ui) {
    egui::Panel::left("probe_controls")
        .default_size(300.0)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| controls(app, ui));
        });
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| results(app, ui));
    });
}

fn controls(app: &mut App, ui: &mut Ui) {
    if let DeviceState::Locked(_) = app.device {
        locked_help(app, ui);
        ui.separator();
    }

    ui.heading("1. What to measure");
    ui.checkbox(&mut app.patch.open, "Show the patch window")
        .on_hover_text("A separate window filled with the color below. Drag it to any display; double-click for fullscreen.");
    if app.patch.open {
        patch_controls(app, ui);
    } else {
        external_controls(app, ui);
    }

    ui.add_space(8.0);
    ui.heading("2. Measure");
    ui.horizontal(|ui| {
        let can = app.is_ready() && !app.is_measuring() && app.check.is_none();
        if ui.add_enabled(can, egui::Button::new(RichText::new("Measure").strong())).clicked() {
            app.request_probe();
        }
        ui.checkbox(&mut app.continuous, "Continuous");
    });
    let mut ms = app.settings.integration.as_millis() as u32;
    ui.add(egui::Slider::new(&mut ms, 100..=2000).text("integration (ms)"))
        .on_hover_text("Longer averages more display flicker and noise. 200 ms is the usual default.");
    app.settings.integration = std::time::Duration::from_millis(u64::from(ms));
    ui.checkbox(&mut app.settings.adaptive, "Re-measure dark readings precisely")
        .on_hover_text("Dim channels are re-measured by timing edges (period mode). Slower, but far less noisy in the dark.");

    if let Some(last) = app.probes.last() {
        let is_whiteish = last.requested.is_some_and(|r| r.is_white());
        let label = if is_whiteish { "Use this as the white reference" } else { "Use last reading as white reference" };
        if ui.button(label).on_hover_text("Grays are then compared against this white to check the tone curve.").clicked() {
            app.white_reference = Some(last.measurement.xyz);
        }
    }
    if let Some(w) = app.white_reference {
        ui.small(format!("White reference: {:.1} cd/m²", w.y));
    }

    ui.add_space(8.0);
    ui.heading("3. Spectral correction");
    calibration_picker(app, ui);
}

/// Choosing the patch color: the 8-bit path or the scRGB (wide) path.
fn patch_controls(app: &mut App, ui: &mut Ui) {
    let mut wide = !app.patch.color.is_untagged();
    ui.horizontal(|ui| {
        ui.label("Output:");
        ui.selectable_value(&mut wide, false, "8-bit")
            .on_hover_text("Ordinary 8-bit values with no color space, like almost every app. Windows treats them as sRGB when ACM or HDR is on.");
        ui.selectable_value(&mut wide, true, "Wide (scRGB)")
            .on_hover_text("16-bit linear scRGB, the route Windows apps use for colors beyond sRGB. Pick sRGB, Display P3 or Rec.2020 values below.");
    });
    if wide != !app.patch.color.is_untagged() {
        app.patch.set_wide(wide);
    }

    match &mut app.patch.color {
        PatchColor::Untagged8(rgb) => {
            ui.horizontal(|ui| {
                ui.label("Color:");
                ui.color_edit_button_srgb(rgb);
                for v in rgb.iter_mut() {
                    ui.add(egui::DragValue::new(v).range(0..=255));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (name, preset) in PRESETS_8BIT {
                    let [r, g, b] = *preset;
                    let swatch = RichText::new("■").color(Color32::from_rgb(r, g, b));
                    if ui.button(swatch).on_hover_text(*name).clicked() {
                        *rgb = *preset;
                    }
                }
            });
        }
        color => wide_controls(color, ui),
    }
    if app.patch.scrgb_supported == Some(false) && !app.patch.is_converting() && !app.patch.color.is_untagged() {
        ui.colored_label(
            Color32::from_rgb(220, 140, 0),
            "This GPU/driver can't present scRGB, so wide colors are clipped to sRGB.",
        );
    }
    ui.horizontal(|ui| {
        let label = if app.patch.fullscreen { "Leave fullscreen" } else { "Fullscreen" };
        if ui.button(label).clicked() {
            let on = !app.patch.fullscreen;
            app.patch.set_fullscreen(on);
        }
    });
    if let Some(e) = &app.patch.error {
        ui.colored_label(Color32::from_rgb(220, 60, 40), e);
    }

    ui.add_space(4.0);
    match &app.patch.display {
        Some(d) => display_mode_note(ui, Source::PatchWindow, d, app.patch.color, app.patch.is_converting()),
        None => {
            ui.small("Waiting for the patch window to report its display…");
        }
    }
    acm_toggle(app, ui);
    conversion_option(app, ui);
    if let (true, SwapColor::Srgb8([r, g, b])) = (app.patch.is_converting(), app.patch.swap_color()) {
        ui.small(format!("Sent to the display: {r}, {g}, {b}"));
    }
}

/// Choose between raw and profile-converted patches. Only shown where it makes
/// a difference: on a display whose colors Windows doesn't manage.
pub fn conversion_option(app: &mut App, ui: &mut Ui) {
    if !app.patch.display_is_unmanaged() {
        return;
    }
    let usable = app.patch.profile.as_ref().is_some_and(|p| p.shaper.is_ok());
    ui.add_enabled(
        app.check.is_none() && usable,
        egui::Checkbox::new(&mut app.convert_with_profile, "Convert patches with the display's profile"),
    )
    .on_hover_text(
        "On: patches behave as in a color-managed app. Each color is converted with the profile \
         first, so P3 and Adobe RGB colors can reach the panel's limits. Off: values go to the \
         display as they are, as from an app without color management.",
    );
    const PROBLEM: Color32 = Color32::from_rgb(220, 140, 0);
    match &app.patch.profile {
        None => {
            ui.small("This display has no color profile to convert with.");
        }
        Some(p) => match &p.shaper {
            Err(e) => {
                ui.colored_label(PROBLEM, format!("Can't convert with {}: {e}.", p.name));
            }
            Ok(shaper) => {
                ui.small(format!("Profile: {}", p.name));
                if !shaper.white_is_neutral() {
                    ui.colored_label(
                        PROBLEM,
                        "This profile gives color-managed apps a tinted white. SDR profiles from older \
                         colorprobe versions do that with ACM off: calibrate again to fix it.",
                    );
                }
                if p.has_table {
                    ui.small(
                        "The profile also has a detailed table, which some apps use instead. This uses its \
                         simpler matrix and curves.",
                    );
                }
            }
        },
    }
}

/// Switch Windows Auto Color Management for the patch window's display.
pub fn acm_toggle(app: &mut App, ui: &mut Ui) {
    let Some(d) = app.patch.display.clone() else { return };
    if d.mode == ColorMode::Hdr || d.acm_supported == Some(false) {
        return;
    }
    let mut on = d.mode == ColorMode::AutoColorManaged;
    let busy = app.check.is_some();
    if ui
        .add_enabled(!busy, egui::Checkbox::new(&mut on, format!("Auto color management on {}", d.short_name())))
        .on_hover_text(
            "Switches Windows Auto Color Management for this display, the same toggle as in \
             Windows Settings → Display. The change stays until you switch it back. The screen \
             may flicker briefly.",
        )
        .changed()
    {
        app.set_patch_display_acm(on);
    }
}

/// Space picker, value editors and presets for the scRGB path.
fn wide_controls(color: &mut PatchColor, ui: &mut Ui) {
    const RAW: &str = "Raw scRGB (linear)";
    let current = match color {
        PatchColor::Encoded { space, .. } => space.name(),
        _ => RAW,
    };
    let mut choice: Option<Option<StandardSpace>> = None;
    egui::ComboBox::from_label("color space")
        .selected_text(current)
        .show_ui(ui, |ui| {
            for space in StandardSpace::ALL {
                if ui.selectable_label(current == space.name(), space.name()).clicked() {
                    choice = Some(Some(space));
                }
            }
            if ui.selectable_label(current == RAW, RAW).clicked() {
                choice = Some(None);
            }
        });
    match choice {
        // Switching space keeps the numbers, so "red" stays "red" in the new space.
        Some(Some(space)) => {
            let rgb = match *color {
                PatchColor::Encoded { rgb, .. } => rgb,
                other => other.to_scrgb().map(|v| v.clamp(0.0, 1.0)),
            };
            *color = PatchColor::Encoded { space, rgb };
        }
        Some(None) => *color = PatchColor::ScRgb(color.to_scrgb()),
        None => {}
    }

    match color {
        PatchColor::Encoded { space, rgb } => {
            ui.horizontal(|ui| {
                for v in rgb.iter_mut() {
                    ui.add(egui::DragValue::new(v).range(0.0..=1.0).speed(0.005).fixed_decimals(3));
                }
            });
            ui.horizontal_wrapped(|ui| {
                for (name, preset) in PRESETS_WIDE {
                    let swatch_color = PatchColor::Encoded { space: *space, rgb: *preset }.preview_srgb8();
                    let swatch = RichText::new("■").color(Color32::from_rgb(swatch_color[0], swatch_color[1], swatch_color[2]));
                    if ui.button(swatch).on_hover_text(*name).clicked() {
                        *rgb = *preset;
                    }
                }
            });
            ui.small(format!(
                "Encoded {} values (0–1), which is {} in scRGB.",
                space.name(),
                format_scrgb(PatchColor::Encoded { space: *space, rgb: *rgb }.to_scrgb())
            ));
        }
        PatchColor::ScRgb(rgb) => {
            ui.horizontal(|ui| {
                for v in rgb.iter_mut() {
                    ui.add(egui::DragValue::new(v).range(-1.0..=12.5).speed(0.005).fixed_decimals(3));
                }
            });
            ui.small(
                "Linear light with sRGB primaries; 1.0 = SDR white. Negative values and values \
                 above 1 ask for colors outside sRGB.",
            );
        }
        PatchColor::Untagged8(_) => {}
    }
}

fn format_scrgb([r, g, b]: [f64; 3]) -> String {
    format!("({r:.3}, {g:.3}, {b:.3})")
}

/// Pointing the sensor at another app.
fn external_controls(app: &mut App, ui: &mut Ui) {
    ui.label("Put the sensor on anything on screen (e.g. another app's red).");
    let mut known = app.external_color.is_some();
    ui.checkbox(&mut known, "I know the color shown there");
    if known {
        known_color_controls(app.external_color.get_or_insert_default(), ui);
    } else {
        app.external_color = None;
    }

    if !app.displays.is_empty() {
        let selected = app
            .sensor_display
            .as_deref()
            .and_then(|n| app.displays.iter().find(|d| d.device_name == n))
            .map_or("not set".to_owned(), DisplayInfo::short_name);
        let mut pick = None;
        egui::ComboBox::from_label("sensor is on")
            .selected_text(selected)
            .show_ui(ui, |ui| {
                for d in &app.displays {
                    if ui.selectable_label(app.sensor_display.as_deref() == Some(&d.device_name), d.short_name()).clicked() {
                        pick = Some(d.device_name.clone());
                    }
                }
            });
        if pick.is_some() {
            app.sensor_display = pick;
        }
        if let Some(d) = app.measured_display().cloned() {
            let request = app.current_request().unwrap_or_default();
            display_mode_note(ui, Source::OtherApp, &d, request, false);
        }
    }
}

/// Type in the color another app is meant to show, in any standard space.
fn known_color_controls(color: &mut KnownColor, ui: &mut Ui) {
    // Switching space keeps the numbers, so "red" stays "red" in the new space.
    egui::ComboBox::from_label("color space")
        .selected_text(color.space.name())
        .show_ui(ui, |ui| {
            for space in StandardSpace::ALL {
                ui.selectable_value(&mut color.space, space, space.name());
            }
        });
    ui.horizontal(|ui| {
        for v in color.rgb.iter_mut() {
            if color.as_8bit {
                let mut byte = (*v * 255.0).round() as u8;
                if ui.add(egui::DragValue::new(&mut byte).range(0..=255)).changed() {
                    *v = f64::from(byte) / 255.0;
                }
            } else {
                ui.add(egui::DragValue::new(v).range(0.0..=1.0).speed(0.005).fixed_decimals(3));
            }
        }
        ui.selectable_value(&mut color.as_8bit, true, "0–255");
        ui.selectable_value(&mut color.as_8bit, false, "0–1")
            .on_hover_text("As in CSS, for example color(display-p3 1 0 0).");
    });
    ui.horizontal_wrapped(|ui| {
        for (name, preset) in PRESETS_WIDE {
            let [r, g, b] = PatchColor::Encoded { space: color.space, rgb: *preset }.preview_srgb8();
            if ui.button(RichText::new("■").color(Color32::from_rgb(r, g, b))).on_hover_text(*name).clicked() {
                color.rgb = *preset;
            }
        }
    });
    ui.small(format!(
        "Readings are compared against this {} color. Pick the space the image or page really uses.",
        color.space.name()
    ));
}

/// Where the color being measured comes from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    PatchWindow,
    OtherApp,
}

/// One line saying how Windows treats the display, with the details on hover.
fn display_mode_note(ui: &mut Ui, source: Source, d: &DisplayInfo, color: PatchColor, converted: bool) {
    let prefix = match source {
        Source::PatchWindow => "The patch is on",
        Source::OtherApp => "That display is",
    };
    let mode_color = match d.mode {
        ColorMode::Sdr => Color32::GRAY,
        ColorMode::AutoColorManaged | ColorMode::Hdr => Color32::from_rgb(60, 120, 200),
    };
    let line = format!("{prefix} {}: {}", d.short_name(), d.mode.label());
    ui.label(RichText::new(line).color(mode_color)).on_hover_text(d.mode.explanation());
    if d.mode == ColorMode::Hdr
        && let Some(n) = d.sdr_white_nits
    {
        ui.small(format!("SDR white is set to {n:.0} cd/m²; scRGB values are scaled by {:.2}.", d.scrgb_scale()));
    }
    let consequence = match (d.mode.manages_untagged(), color.is_untagged()) {
        _ if converted => "Windows doesn't convert colors here, so the patch window does, as a color-managed app would.",
        (true, true) => "8-bit values here are treated as sRGB and converted for the panel, so you'll measure sRGB colors, not the panel's own primaries.",
        (false, true) => "8-bit values drive the panel directly, so you'll measure the panel's own primaries.",
        (true, false) if source == Source::OtherApp => {
            "Windows converts these colors for the panel if the app tells it their color space. \
             Otherwise it treats them as sRGB."
        }
        (false, false) if source == Source::OtherApp => {
            "Windows doesn't convert colors here. The app has to do it using the display's profile, \
             or its values drive the panel directly."
        }
        (true, false) => "scRGB colors are converted for the panel; colors beyond its gamut are clipped to its limits.",
        (false, false) => "Without color management, scRGB colors outside sRGB are clipped to sRGB.",
    };
    ui.small(consequence);
}

fn locked_help(app: &mut App, ui: &mut Ui) {
    ui.heading("Instrument locked");
    ui.label(
        "i1Display Pro family instruments refuse to measure until software unlocks them. \
         This app ships no unlock keys. The easy route: let ArgyllCMS (installed with DisplayCAL) \
         take one reading; the instrument then stays unlocked until it's unplugged.",
    );
    if ui.button("Unlock with ArgyllCMS").clicked() {
        app.connect(UnlockPolicy::AllowArgyll);
    }
    ui.small("Alternatively put your own key in the key file; see README.");
}

pub(crate) fn calibration_picker(app: &mut App, ui: &mut Ui) {
    ui.label(format!("In use: {}", app.calibration_label()));
    ui.small(
        "The sensor-to-XYZ matrix depends on the display's spectrum. Pick a file matching your \
         display's technology. See Learn → Spectral corrections.",
    );
    let enabled = app.is_ready();
    ui.add_enabled_ui(enabled, |ui| {
        if ui.button("Generic (no correction)").clicked() {
            app.use_generic();
        }
        let files = app.ccss_files.clone();
        egui::ComboBox::from_id_salt("ccss")
            .selected_text("Found on this computer…")
            .width(260.0)
            .show_ui(ui, |ui| {
                for path in files {
                    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                    if ui.selectable_label(false, name).clicked() {
                        app.use_ccss(path);
                    }
                }
            });
        if ui.button("Open CCSS file…").clicked()
            && let Some(path) = rfd::FileDialog::new().add_filter("CCSS", &["ccss"]).pick_file() {
                app.use_ccss(path);
            }
    });
}

/// Pick a color for an insight's heading.
fn tone_color(tone: Tone) -> Color32 {
    match tone {
        Tone::Info => Color32::GRAY,
        Tone::Good => Color32::from_rgb(40, 160, 60),
        Tone::Warning => Color32::from_rgb(220, 140, 0),
    }
}

pub fn insight_list(ui: &mut Ui, insights: &[Insight]) {
    for i in insights {
        ui.horizontal_top(|ui| {
            ui.label(RichText::new("●").color(tone_color(i.tone)));
            ui.vertical(|ui| {
                ui.label(RichText::new(&i.heading).strong());
                ui.label(&i.text);
            });
        });
        ui.add_space(4.0);
    }
}

fn results(app: &mut App, ui: &mut Ui) {
    let Some(last) = app.probes.last() else {
        ui.add_space(20.0);
        ui.heading("No measurement yet");
        ui.label("Place the sensor flat against the screen (diffuser arm swung away), then press Measure.");
        diagram_with_history(app, ui);
        return;
    };

    // Big readout.
    let xyz = last.measurement.xyz;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{:.2} cd/m²", xyz.y)).size(28.0).strong());
        if let Some(xy) = xyz.xy() {
            ui.label(RichText::new(format!("xy {:.4}, {:.4}", xy.x, xy.y)).size(20.0));
            if let Some(c) = temperature::cct(&app.explain.observer, xy).filter(|c| c.duv.abs() < 0.02) {
                ui.label(RichText::new(format!("{:.0} K", c.kelvin)).size(20.0));
            }
        }
        if let Some(r) = last.requested {
            let [cr, cg, cb] = r.preview_srgb8();
            ui.label(RichText::new("■").size(28.0).color(Color32::from_rgb(cr, cg, cb)));
            ui.label(request_label(r, last.converted));
        }
    });
    ui.small(format!(
        "XYZ = {:.3}, {:.3}, {:.3} · calibration: {}{}",
        xyz.x,
        xyz.y,
        xyz.z,
        last.calibration,
        last.display.as_ref().map(|d| format!(" · display: {d}")).unwrap_or_default()
    ));
    if last.measurement.reading.saturated {
        ui.colored_label(Color32::from_rgb(220, 60, 40), "Sensor near saturation: this reading is unreliable.");
    }
    ui.separator();

    ui.columns(2, |cols| {
        diagram_with_history(app, &mut cols[0]);
        if let Some(last) = app.probes.last() {
            insight_list(&mut cols[1], &last.insights);
        }
    });

    ui.separator();
    ui.collapsing("History", |ui| history_table(app, ui));
}

/// The request, and whether it was converted with the display's profile.
fn request_label(request: PatchColor, converted: bool) -> String {
    let how = if converted { ", converted with the profile" } else { "" };
    format!("{}{how}", request.label())
}

fn diagram_with_history(app: &App, ui: &mut Ui) {
    let mut markers = Vec::new();
    // Older probes faded, newest on top.
    let n = app.probes.len();
    for (i, p) in app.probes.iter().enumerate() {
        let Some(xy) = p.measurement.xyz.xy() else { continue };
        let newest = i + 1 == n;
        let rgb = p.requested.map(|r| r.preview_srgb8()).unwrap_or([255, 255, 255]);
        markers.push(Marker {
            xy,
            label: if newest { "measured".into() } else { String::new() },
            hollow: false,
            color: Color32::from_rgb(rgb[0], rgb[1], rgb[2]).gamma_multiply(if newest { 1.0 } else { 0.5 }),
        });
    }
    if let Some(req) = app.probes.last().and_then(|p| p.requested)
        && let Some(target) = req.target_xy()
    {
        markers.push(Marker {
            xy: target,
            label: format!("{} target", req.space_name()),
            hollow: true,
            color: Color32::BLACK,
        });
    }
    diagram::show(
        ui,
        &DiagramContent {
            locus: &app.explain.locus,
            observer: &app.explain.observer,
            spaces: &app.reference_spaces,
            native: app.gamut_to_show(),
            markers: &markers,
            near_white: &[],
        },
    );
}

fn history_table(app: &App, ui: &mut Ui) {
    egui::Grid::new("history").striped(true).show(ui, |ui| {
        for h in ["#", "requested", "cd/m²", "x", "y", "display", "calibration"] {
            ui.strong(h);
        }
        ui.end_row();
        for (i, p) in app.probes.iter().enumerate().rev() {
            ui.label(format!("{}", i + 1));
            ui.label(p.requested.map(|r| request_label(r, p.converted)).unwrap_or_else(|| "—".into()));
            ui.label(format!("{:.2}", p.measurement.xyz.y));
            match p.measurement.xyz.xy() {
                Some(xy) => {
                    ui.label(format!("{:.4}", xy.x));
                    ui.label(format!("{:.4}", xy.y));
                }
                None => {
                    ui.label("—");
                    ui.label("—");
                }
            }
            ui.label(p.display.as_deref().unwrap_or("—"));
            ui.label(&p.calibration);
            ui.end_row();
        }
    });
}
