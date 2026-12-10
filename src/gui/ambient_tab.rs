//! The Room light tab: ambient light in lux, through the diffuser dome.

use egui::{Color32, RichText, Ui};

use crate::color::temperature;
use crate::explain::ambient;
use crate::explain::reading::{Context, Insight};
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

    ui.add_space(8.0);
    ui.collapsing("Earlier readings", |ui| history(&mut app.ambient, ui));
}

fn history(state: &mut AmbientState, ui: &mut Ui) {
    egui::Grid::new("ambient_history").striped(true).show(ui, |ui| {
        for h in ["Lux", "Color temperature", "White paper (cd/m²)"] {
            ui.strong(h);
        }
        ui.end_row();
        for r in state.readings.iter().rev() {
            let lux = r.measurement.xyz.y;
            ui.monospace(format!("{lux:.1}"));
            ui.label(r.kelvin.map_or("–".into(), |k| format!("{k:.0} K")));
            ui.monospace(format!("{:.0}", ambient::paper_white_nits(lux)));
            ui.end_row();
        }
    });
    if ui.button("Clear").clicked() {
        state.readings.clear();
    }
}
