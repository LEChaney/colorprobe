//! The Probe tab: show (or point the sensor at) a color, measure it, and
//! explain what came out.

use egui::{Color32, RichText, Ui};

use crate::color::temperature;
use crate::explain::reading::{Insight, Tone};
use crate::session::UnlockPolicy;

use super::app::{App, DeviceState, Purpose};
use super::diagram::{self, DiagramContent, Marker};
use super::patch::PRESETS;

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
        ui.horizontal(|ui| {
            ui.label("Color:");
            ui.color_edit_button_srgb(&mut app.patch.rgb);
            let [r, g, b] = &mut app.patch.rgb;
            for v in [r, g, b] {
                ui.add(egui::DragValue::new(v).range(0..=255));
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (name, rgb) in PRESETS {
                let [r, g, b] = *rgb;
                let swatch = RichText::new("■").color(Color32::from_rgb(r, g, b));
                if ui.button(swatch).on_hover_text(*name).clicked() {
                    app.patch.rgb = *rgb;
                }
            }
        });
        ui.small("Values go to the screen without color management, so you measure the display's native response.");
    } else {
        ui.label("Put the sensor on anything on screen (e.g. another app's red).");
        let mut known = app.external_rgb.is_some();
        ui.checkbox(&mut known, "I know the RGB value shown there");
        if known {
            let rgb = app.external_rgb.get_or_insert([255, 0, 0]);
            ui.horizontal(|ui| {
                for v in rgb.iter_mut() {
                    ui.add(egui::DragValue::new(v).range(0..=255));
                }
            });
            ui.small("Treated as sRGB, so you can see whether that app color-manages.");
        } else {
            app.external_rgb = None;
        }
    }

    ui.add_space(8.0);
    ui.heading("2. Measure");
    ui.horizontal(|ui| {
        let can = app.is_ready() && !app.is_measuring() && app.check.is_none();
        if ui.add_enabled(can, egui::Button::new(RichText::new("Measure").strong())).clicked() {
            let requested = app.current_request();
            app.measure(Purpose::Probe { requested });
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
        let is_whiteish = last.requested.is_some_and(|r| r.rgb == [255, 255, 255]);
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

fn calibration_picker(app: &mut App, ui: &mut Ui) {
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
            let [cr, cg, cb] = r.rgb;
            ui.label(RichText::new("■").size(28.0).color(Color32::from_rgb(cr, cg, cb)));
            ui.label(format!("RGB {cr}, {cg}, {cb}"));
        }
    });
    ui.small(format!(
        "XYZ = {:.3}, {:.3}, {:.3} · calibration: {}",
        xyz.x, xyz.y, xyz.z, last.calibration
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

fn diagram_with_history(app: &App, ui: &mut Ui) {
    let mut markers = Vec::new();
    // Older probes faded, newest on top.
    let n = app.probes.len();
    for (i, p) in app.probes.iter().enumerate() {
        let Some(xy) = p.measurement.xyz.xy() else { continue };
        let newest = i + 1 == n;
        let rgb = p.requested.map(|r| r.rgb).unwrap_or([255, 255, 255]);
        markers.push(Marker {
            xy,
            label: if newest { "measured".into() } else { String::new() },
            hollow: false,
            color: Color32::from_rgb(rgb[0], rgb[1], rgb[2]).gamma_multiply(if newest { 1.0 } else { 0.5 }),
        });
    }
    if let Some(target) = app.probes.last().and_then(|p| p.requested).and_then(|r| r.srgb_xy()) {
        markers.push(Marker {
            xy: target,
            label: "sRGB target".into(),
            hollow: true,
            color: Color32::BLACK,
        });
    }
    let native = app.last_check.as_ref().and_then(|c| c.triangle());
    diagram::show(
        ui,
        &DiagramContent {
            locus: &app.explain.locus,
            observer: &app.explain.observer,
            spaces: &app.reference_spaces,
            native: native.map(|t| (t, "this display")),
            markers: &markers,
        },
    );
}

fn history_table(app: &App, ui: &mut Ui) {
    egui::Grid::new("history").striped(true).show(ui, |ui| {
        for h in ["#", "RGB", "cd/m²", "x", "y", "calibration"] {
            ui.strong(h);
        }
        ui.end_row();
        for (i, p) in app.probes.iter().enumerate().rev() {
            ui.label(format!("{}", i + 1));
            ui.label(p.requested.map(|r| format!("{:?}", r.rgb)).unwrap_or_else(|| "—".into()));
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
            ui.label(&p.calibration);
            ui.end_row();
        }
    });
}
