//! The Sensor tab: what the instrument itself reports, before color science.
//!
//! Shows the identity, the raw sensor frequencies of the last reading, the
//! calibration matrix, and a plot of this unit's factory-measured sensor
//! curves next to the eye's color matching functions. The gap between those
//! two sets of curves is why spectral corrections exist. Last, a viewer for
//! the spectra inside a correction (CCSS) file.

use egui::{Align2, Color32, FontId, Pos2, Sense, Shape, Stroke, Ui, Vec2};

use crate::color::ccss::Ccss;
use crate::color::observer::Observer;
use crate::color::rgb_space::RgbSpace;
use crate::color::spectrum::Spectrum;
use crate::device::measure::ChannelMethod;

use super::app::{App, DeviceState};

pub fn show(app: &mut App, ui: &mut Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            contents(app, ui);
            ui.add_space(12.0);
            spectrum_viewer(app, ui);
        });
    });
}

fn contents(app: &App, ui: &mut Ui) {
    let DeviceState::Ready { identity, curves } = &app.device else {
        ui.label("Connect (and unlock) the instrument to see its sensor data.");
        return;
    };

    ui.heading("Instrument");
    egui::Grid::new("identity").show(ui, |ui| {
        let rows = [
            ("Product", identity.product_name.trim().to_owned()),
            ("Product type", format!("0x{:04x}", identity.product_type)),
            ("Firmware", format!("{} ({})", identity.firmware_version.trim(), identity.firmware_date)),
            ("Serial", identity.serial.clone().unwrap_or_default()),
            ("Hardware", identity.hardware_version.clone().unwrap_or_default()),
        ];
        for (k, v) in rows {
            ui.strong(k);
            ui.label(v);
            ui.end_row();
        }
    });

    ui.add_space(8.0);
    ui.heading("Last raw reading");
    if let Some(p) = app.probes.last() {
        let r = &p.measurement.reading;
        egui::Grid::new("raw").striped(true).show(ui, |ui| {
            for h in ["Sensor", "Frequency", "How it was measured"] {
                ui.strong(h);
            }
            ui.end_row();
            for (i, name) in ["Red-filtered", "Green-filtered", "Blue-filtered"].iter().enumerate() {
                ui.label(*name);
                ui.monospace(format!("{:.3} Hz", r.hz[i]));
                ui.label(match r.methods[i] {
                    ChannelMethod::Frequency { edges } => format!("counted {edges} edges in the integration time"),
                    ChannelMethod::Period { edges, ticks } => {
                        format!("timed {edges} edges: {:.3} s", f64::from(ticks) / 12.0e6)
                    }
                });
                ui.end_row();
            }
        });
    } else {
        ui.label("Take a measurement in the Probe tab first.");
    }

    if let Some(cal) = &app.calibration {
        ui.add_space(8.0);
        ui.heading("Calibration matrix (Hz → XYZ in cd/m²)");
        ui.label(format!("Source: {}. Fit error over its sample spectra: {:.2}%.", app.calibration_label(), cal.fit_rms * 100.0));
        egui::Grid::new("matrix").show(ui, |ui| {
            for (name, row) in ["X", "Y", "Z"].iter().zip(cal.matrix.0.iter()) {
                ui.strong(format!("{name} ="));
                for (v, ch) in row.iter().zip(["R", "G", "B"]) {
                    ui.monospace(format!("{v:+.6}·{ch}"));
                }
                ui.end_row();
            }
        });
        ui.small(
            "Each row says how much each sensor contributes to X, Y or Z. Negative entries are \
             normal: they subtract the overlap between the filters.",
        );
    }

    ui.add_space(8.0);
    ui.heading("Sensor curves vs the human eye");
    ui.label(
        "Solid: this unit's three sensors, as measured at the factory and stored in the \
         instrument. Dashed: the CIE 1931 color matching functions. Each set is scaled to peak 1. \
         Where they differ, the sensor weights wavelengths differently from your eye, so the \
         best correction depends on the display's spectrum.",
    );
    let obs = &app.explain.observer;
    curve_plot(
        ui,
        &[
            (&curves.red, Color32::from_rgb(220, 40, 40), false),
            (&curves.green, Color32::from_rgb(40, 170, 40), false),
            (&curves.blue, Color32::from_rgb(40, 80, 230), false),
            (&obs.x, Color32::from_rgb(220, 40, 40), true),
            (&obs.y, Color32::from_rgb(40, 170, 40), true),
            (&obs.z, Color32::from_rgb(40, 80, 230), true),
        ],
    );
    ui.label(
        "Things to notice: the eye's red curve (dashed red) has a second hump in the blue, \
         around 445 nm, which the red sensor lacks; the matrix rebuilds it by mixing in some of \
         the blue sensor. The red sensor also peaks around 575 nm instead of 600 nm, so it is \
         partly subtracted using the green sensor. These corrections are exact only for \
         spectra like the ones the matrix was fitted to.",
    );
}

/// Pick a correction file and plot the display spectra inside it.
fn spectrum_viewer(app: &mut App, ui: &mut Ui) {
    ui.heading("Inside a spectral correction file");
    ui.label(
        "A CCSS file is a handful of emission spectra measured from a type of display with a spectrometer: usually \
         its white, red, green and blue. A narrow blue spike plus one broad yellow hump is a plain white LED \
         backlight. Several thin red lines are PFS phosphors. Three smooth, separate humps can be quantum dots, \
         separate red, green and blue LEDs, or an OLED. The correction fits the sensor-to-XYZ matrix to these \
         spectra, so it is right only for displays whose light looks like them.",
    );
    let files = app.ccss_files.clone();
    let current = app.spectrum_file.clone().or_else(|| files.first().cloned());
    let name = |p: &std::path::Path| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("spectrum_file")
            .width(320.0)
            .selected_text(current.as_deref().map(name).unwrap_or_else(|| "no CCSS files found".into()))
            .show_ui(ui, |ui| {
                for f in &files {
                    if ui.selectable_label(current.as_ref() == Some(f), name(f)).clicked() {
                        app.spectrum_file = Some(f.clone());
                    }
                }
            });
        if ui.button("Open file…").clicked()
            && let Some(path) = rfd::FileDialog::new().add_filter("CCSS", &["ccss"]).pick_file()
        {
            app.spectrum_file = Some(path);
        }
    });
    let Some(path) = app.spectrum_file.clone().or(current) else { return };
    let ccss = match Ccss::load(&path) {
        Ok(c) => c,
        Err(e) => {
            ui.colored_label(Color32::LIGHT_RED, format!("Could not read {}: {e}", path.display()));
            return;
        }
    };

    egui::Grid::new("ccss_keywords").show(ui, |ui| {
        let mut row = |k: &str, v: String| {
            ui.strong(k);
            ui.label(v);
            ui.end_row();
        };
        row("Display", ccss.display().to_owned());
        row("Technology", ccss.technology().to_owned());
        for (k, label) in [("ORIGINATOR", "Made by"), ("CREATED", "Created"), ("REFERENCE", "Measured with")] {
            if let Some(v) = ccss.keyword(k) {
                row(label, v.trim_matches('"').to_owned());
            }
        }
        if let Some(s) = ccss.spectra.first() {
            row(
                "Samples",
                format!("{} spectra, {:.0}–{:.0} nm in {:.0} nm steps", ccss.spectra.len(), s.start_nm(), s.end_nm(), s.step_nm()),
            );
        }
    });

    let obs = &app.explain.observer;
    let colors: Vec<Color32> = ccss.spectra.iter().map(|s| spectrum_color(obs, s)).collect();
    let series: Vec<(&Spectrum, Color32, bool)> =
        ccss.spectra.iter().zip(&colors).map(|(s, c)| (s, *c, false)).collect();
    curve_plot(ui, &series);
    ui.small(
        "Each spectrum is drawn in its own color (the color it would appear) and scaled to peak 1. Spectra that look alike at a glance can still differ where the instrument's sensors and your eye disagree; that is what the Display check's fingerprint test probes.",
    );
}

/// The color a spectrum appears, as an sRGB swatch brightened to full scale.
fn spectrum_color(obs: &Observer, s: &Spectrum) -> Color32 {
    let srgb = RgbSpace::srgb();
    let lin = srgb.xyz_to_rgb().apply(obs.tristimulus(s)).map(|v| v.max(0.0));
    let peak = lin.iter().cloned().fold(0.0, f64::max).max(1e-12);
    let [r, g, b] = lin.map(|v| (srgb.transfer.encode(v / peak) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// A minimal line plot of spectra over 380–730 nm, each normalized to peak 1.
pub(super) fn curve_plot(ui: &mut Ui, series: &[(&Spectrum, Color32, bool)]) {
    let width = ui.available_width().min(700.0);
    let (response, painter) = ui.allocate_painter(Vec2::new(width, width * 0.45), Sense::hover());
    let rect = response.rect.shrink2(Vec2::new(30.0, 18.0));
    let weak = ui.visuals().weak_text_color();
    let to_screen = |nm: f64, v: f64| {
        Pos2::new(
            rect.left() + ((nm - 380.0) / 350.0) as f32 * rect.width(),
            rect.bottom() - v as f32 * rect.height(),
        )
    };
    for nm in (400..=700).step_by(50) {
        let p = to_screen(f64::from(nm), 0.0);
        painter.line_segment([p, to_screen(f64::from(nm), 1.0)], Stroke::new(0.5, weak.gamma_multiply(0.3)));
        painter.text(p + Vec2::new(0.0, 2.0), Align2::CENTER_TOP, format!("{nm} nm"), FontId::proportional(11.0), weak);
    }
    for (spectrum, color, dashed) in series {
        let peak = spectrum.values().iter().cloned().fold(0.0, f64::max).max(1e-12);
        let pts: Vec<Pos2> = (380..=730)
            .map(|nm| to_screen(f64::from(nm), spectrum.value_at(f64::from(nm)) / peak))
            .collect();
        let stroke = Stroke::new(if *dashed { 1.2 } else { 2.0 }, *color);
        if *dashed {
            painter.extend(Shape::dashed_line(&pts, stroke, 5.0, 4.0));
        } else {
            painter.add(Shape::line(pts, stroke));
        }
    }
}
