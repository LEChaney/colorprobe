//! The Room light tab: ambient light in lux, through the diffuser dome.

use egui::{Color32, RichText, Ui};

use crate::color::paint::LightPaint;
use crate::color::rgb_space::RgbSpace;
use crate::color::temperature;
use crate::explain::ambient;
use crate::explain::reading::{Context, Insight};
use crate::color::xyz::Xyz;
use crate::session::Measurement;

use super::app::{App, Purpose};
use super::probe_tab::insight_list;

const HISTORY: usize = 30;
/// What the calibration's brightness field accepts, in cd/m².
const BRIGHTNESS_RANGE: std::ops::RangeInclusive<f64> = 20.0..=1000.0;

#[derive(Default)]
pub struct AmbientState {
    pub continuous: bool,
    /// Oldest first.
    readings: Vec<AmbientReading>,
    /// The reading that counts as the brightest light when painting.
    /// `None` = each reading is its own full light.
    full_light: Option<Xyz>,
    /// Paint the full light as neutral white.
    white_balanced: bool,
}

struct AmbientReading {
    measurement: Measurement,
    /// Color temperature in kelvin, if the light is near white.
    kelvin: Option<f64>,
    insights: Vec<Insight>,
}

impl AmbientState {
    pub fn add(&mut self, ctx: &Context, measurement: Measurement) {
        let xyz = measurement.xyz;
        let kelvin = xyz
            .xy()
            .and_then(|xy| temperature::cct(&ctx.observer, xy))
            .filter(|c| c.duv.abs() < 0.02)
            .map(|c| c.kelvin);
        self.readings.push(AmbientReading {
            measurement,
            kelvin,
            insights: ambient::explain(ctx, xyz),
        });
        if self.readings.len() > HISTORY {
            self.readings.remove(0);
        }
    }

    /// The light that counts as the brightest when painting `light`.
    fn full_light_for(&self, light: Xyz) -> Xyz {
        self.full_light.unwrap_or(light)
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            controls(app, ui);
            ui.separator();
            results(app, ui);
        });
    });
}

fn controls(app: &mut App, ui: &mut Ui) {
    ui.heading("Measure the light in your room");
    ui.label("1. Swing the arm with the white dome over the sensor.");
    ui.label(
        "2. Put the sensor where the light matters, dome facing the room: against the screen for the \
         light falling on it, or flat on the desk for paper lying there.",
    );
    ui.label("3. Keep yourself out of its light, then measure. No spectral correction is needed.");
    ui.horizontal(|ui| {
        let can = app.can_measure_ambient();
        if ui.add_enabled(can, egui::Button::new(RichText::new("Measure").strong())).clicked() {
            app.measure(Purpose::Ambient);
        }
        ui.checkbox(&mut app.ambient.continuous, "Continuous")
            .on_hover_text("Keep measuring while this page is open, for example while you adjust a lamp.");
    });
}

fn results(app: &mut App, ui: &mut Ui) {
    let Some(last) = app.ambient.readings.last() else {
        ui.label("No reading yet.");
        return;
    };
    let lux = last.measurement.xyz.y;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{lux:.1} lux")).size(28.0).strong());
        if let Some(k) = last.kelvin {
            ui.label(RichText::new(format!("{k:.0} K")).size(20.0));
        }
    });
    if last.measurement.reading.saturated {
        ui.colored_label(Color32::from_rgb(220, 60, 40), "Sensor near saturation: this reading is unreliable.");
    }
    ui.add_space(4.0);
    insight_list(ui, &last.insights);

    channel_lux(last.measurement.xyz, ui);
    ui.add_space(4.0);

    let paper = ambient::paper_white_nits(lux);
    if BRIGHTNESS_RANGE.contains(&paper) {
        let aims_for_it = app.cal_steps.adjust_white && app.cal_steps.target_nits == Some(paper.round());
        let button = egui::Button::new(format!("Calibrate to this brightness ({paper:.0} cd/m²)"));
        if ui
            .add_enabled(app.display_cal.is_none() && !aims_for_it, button)
            .on_hover_text("Sets the brightness that Display check → Calibrate aims for. It doesn't start anything.")
            .clicked()
        {
            app.cal_steps.adjust_white = true;
            app.cal_steps.target_nits = Some(paper.round());
        }
        if aims_for_it {
            ui.small("Set as the brightness target under Display check → Calibrate.");
        }
    }

    ui.separator();
    paint_section(&mut app.ambient, ui);

    ui.add_space(8.0);
    ui.collapsing("Earlier readings", |ui| history(&mut app.ambient, ui));
}

/// The reading split over the channels of sRGB, or of a wider space if the
/// light is too colorful for sRGB.
fn channel_lux(light: Xyz, ui: &mut Ui) {
    let Some(paint) = LightPaint::smallest_space(light, light, false) else { return };
    let space = paint.space;
    ui.strong(format!("Lux per {} channel", space.name));
    egui::Grid::new("channel_lux").striped(true).show(ui, |ui| {
        for h in ["", "Red", "Green", "Blue", "Total"] {
            ui.strong(h);
        }
        ui.end_row();

        ui.label("Share of the lux").on_hover_text(
            "How much each channel adds to the total. Green dominates and blue is small even in white light, \
             because the eye is most sensitive to green.",
        );
        for v in space.luminance_shares(light) {
            ui.monospace(format!("{v:.1}"));
        }
        ui.monospace(format!("{:.1}", light.y));
        ui.end_row();

        ui.label("Same as white light of").on_hover_text(
            "The lux of neutral (D65) white light with this much red, green or blue in it. Equal numbers mean \
             neutral light. These are the linear color values times a brightness, as 3D renderers use them.",
        );
        for v in space.linear_rgb(light, 1.0) {
            ui.monospace(format!("{v:.1}"));
        }
        ui.label("–");
        ui.end_row();
    });
}

/// The last reading's light as paint for a multiply layer.
fn paint_section(state: &mut AmbientState, ui: &mut Ui) {
    let Some(light) = state.readings.last().map(|r| r.measurement.xyz) else { return };
    ui.heading("Paint with this light");
    ui.label("The color for a multiply layer, to light a matte material that faces the same way as the dome.");
    ui.horizontal(|ui| {
        if ui
            .button("Use this reading as the full light")
            .on_hover_text("Other readings are then painted relative to this one. Use it for the brightest surface.")
            .clicked()
        {
            state.full_light = Some(light);
        }
        if let Some(full) = state.full_light {
            ui.label(format!("Full light: {:.1} lux", full.y));
            if ui.button("Clear").clicked() {
                state.full_light = None;
                state.white_balanced = false;
            }
        }
        ui.add_enabled(
            state.full_light.is_some(),
            egui::Checkbox::new(&mut state.white_balanced, "White balance to it"),
        )
        .on_hover_text("The full light becomes neutral white, as your adapted eyes or a balanced camera see it.")
        .on_disabled_hover_text("Choose a full light first.");
    });
    let full = state.full_light_for(light);
    let srgb = LightPaint::new(RgbSpace::srgb(), light, full, state.white_balanced);
    let wider = LightPaint::smallest_space(light, full, state.white_balanced);
    let (Some(srgb), Some(wider)) = (srgb, wider) else {
        ui.label("Too little light to paint with.");
        return;
    };

    let warning = Color32::from_rgb(230, 160, 40);
    if srgb.too_bright() {
        ui.colored_label(
            warning,
            "Brighter than the full light, so the color is clipped. Use this reading as the full light instead.",
        );
    }
    egui::Grid::new("light_paint").num_columns(5).show(ui, |ui| {
        if !srgb.in_gamut() {
            paint_rows(ui, &wider);
        }
        paint_rows(ui, &srgb);
    });
    if !srgb.in_gamut() {
        ui.colored_label(
            warning,
            format!(
                "This light is too colorful for sRGB. Use a {0} document for the {0} values; the sRGB ones are \
                 clipped.",
                wider.space.name
            ),
        );
        if !wider.in_gamut() {
            ui.colored_label(warning, "It is slightly outside that space too, so those values are clipped as well.");
        }
    }
    ui.collapsing("How this works", |ui| {
        for (heading, text) in ambient::PAINTING {
            ui.strong(*heading);
            ui.label(*text);
            ui.add_space(4.0);
        }
    });
}

/// One row of 8-bit values and one of linear values, each with a copy button.
fn paint_rows(ui: &mut Ui, paint: &LightPaint) {
    let [r, g, b] = paint.encoded8();
    let hex = format!("#{r:02X}{g:02X}{b:02X}");
    let name = paint.space.name;
    swatch(ui, paint);
    ui.strong(name);
    ui.monospace(format!("{r}, {g}, {b}"));
    ui.monospace(&hex);
    if ui.button("Copy hex").clicked() {
        ui.ctx().copy_text(hex);
    }
    ui.end_row();

    let [r, g, b] = paint.linear();
    let linear = format!("{r:.4}, {g:.4}, {b:.4}");
    ui.label("");
    ui.strong(format!("Linear {name}"));
    ui.monospace(&linear);
    ui.label("");
    if ui.button("Copy linear").clicked() {
        ui.ctx().copy_text(linear);
    }
    ui.end_row();
}

/// A square of the paint's color. The app draws in sRGB, so wider colors are approximate.
fn swatch(ui: &mut Ui, paint: &LightPaint) {
    let [r, g, b] = paint.encoded8();
    ui.label(RichText::new("■").size(24.0).color(Color32::from_rgb(r, g, b)));
}

fn history(state: &mut AmbientState, ui: &mut Ui) {
    egui::Grid::new("ambient_history").striped(true).show(ui, |ui| {
        for h in ["Lux", "Color temperature", "White paper (cd/m²)", "Paint (sRGB)"] {
            ui.strong(h);
        }
        ui.end_row();
        for r in state.readings.iter().rev() {
            let lux = r.measurement.xyz.y;
            ui.monospace(format!("{lux:.1}"));
            ui.label(r.kelvin.map_or("–".into(), |k| format!("{k:.0} K")));
            ui.monospace(format!("{:.0}", ambient::paper_white_nits(lux)));
            let light = r.measurement.xyz;
            match LightPaint::new(RgbSpace::srgb(), light, state.full_light_for(light), state.white_balanced) {
                Some(paint) => {
                    let [r, g, b] = paint.encoded8();
                    let clipped = if paint.in_gamut() && !paint.too_bright() { "" } else { " (clipped)" };
                    ui.horizontal(|ui| {
                        swatch(ui, &paint);
                        ui.monospace(format!("#{r:02X}{g:02X}{b:02X}{clipped}"));
                    });
                }
                None => {
                    ui.label("–");
                }
            }
            ui.end_row();
        }
    });
    if ui.button("Clear").clicked() {
        state.readings.clear();
    }
}
