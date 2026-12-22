//! The figures of the Learn topic about choosing a correction: a worked
//! example, computed with the connected colorimeter's own sensor curves.

use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Ui, Vec2};

use super::app::{App, DeviceState};
use super::sensor_tab::curve_plot;
use crate::explain::match_example::{Example, example_sensors};

const SENSOR_COLORS: [Color32; 3] = [Color32::from_rgb(220, 60, 60), Color32::from_rgb(50, 165, 80), Color32::from_rgb(70, 120, 225)];
const FILE_COLORS: [Color32; 2] = [Color32::from_rgb(215, 145, 25), Color32::from_rgb(155, 115, 225)];
const PRIMARIES: [&str; 3] = ["Red", "Green", "Blue"];

/// The figure that belongs under a section of the topic, if it has one.
pub fn show(app: &App, section: usize, ui: &mut Ui) {
    match section {
        0 => sensors_and_lights(app, ui),
        1 => shares(app, ui),
        2 => scores(app, ui),
        3 => vote(ui),
        _ => {}
    }
}

fn sensors_and_lights(app: &App, ui: &mut Ui) {
    let example = Example::new();
    let fallback;
    let sensors = match app.sensor_curves() {
        Some(curves) => curves,
        None => {
            fallback = example_sensors();
            &fallback
        }
    };
    let [red, green, blue] = sensors.as_array();
    let [a, b] = &example.files;
    curve_plot(
        ui,
        &[
            (red, SENSOR_COLORS[0], false),
            (green, SENSOR_COLORS[1], false),
            (blue, SENSOR_COLORS[2], false),
            (&a.primaries[0], FILE_COLORS[0], true),
            (&b.primaries[0], FILE_COLORS[1], true),
        ],
    );
    ui.horizontal_wrapped(|ui| {
        for (name, color) in ["Red sensor", "Green sensor", "Blue sensor"].iter().zip(SENSOR_COLORS) {
            legend(ui, name, color);
        }
        for (file, color) in example.files.iter().zip(FILE_COLORS) {
            legend(ui, &format!("Red light in {} (dashed)", file.name), color);
        }
    });
    let source = match &app.device {
        DeviceState::Ready { identity, .. } => {
            format!("Solid: the sensor curves read from your {}. The figures below use them too.", identity.product_name.trim())
        }
        _ => "Solid: example curves from a Calibrite Display Pro HL. Connect a colorimeter that stores its curves to see its own here and in the figures below.".to_owned(),
    };
    ui.small(format!("{source} Each curve is scaled to peak 1. The display and both files are made-up but typical."));
}

fn legend(ui: &mut Ui, name: &str, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(14.0, 10.0), Sense::hover());
    ui.painter().rect_filled(Rect::from_center_size(rect.center(), Vec2::new(14.0, 3.0)), 0.0, color);
    ui.small(name);
    ui.add_space(6.0);
}

/// Bars: how the example reds split across the sensors.
fn shares(app: &App, ui: &mut Ui) {
    let example = Example::new();
    let fallback = example_sensors();
    let sensors = app.sensor_curves().unwrap_or(&fallback);
    let [a, b] = example.scores(sensors);
    ui.strong("Where the red light lands");
    let rows = [(example.display.name, example.display_splits(sensors)[0]), (a.name, a.splits[0]), (b.name, b.splits[0])];
    let width = ui.available_width().min(700.0);
    const LABEL: f32 = 150.0;
    const NUMBERS: f32 = 130.0;
    const ROW: f32 = 28.0;
    let (response, painter) = ui.allocate_painter(Vec2::new(width, ROW * rows.len() as f32), Sense::hover());
    let font = FontId::proportional(13.0);
    let text = ui.visuals().text_color();
    for (i, (name, split)) in rows.iter().enumerate() {
        let left = response.rect.left();
        let top = response.rect.top() + ROW * i as f32 + 3.0;
        let middle = top + (ROW - 6.0) / 2.0;
        painter.text(Pos2::new(left, middle), Align2::LEFT_CENTER, *name, font.clone(), text);
        let bar = width - LABEL - NUMBERS;
        let mut x = left + LABEL;
        for (share, color) in split.iter().zip(SENSOR_COLORS) {
            let w = bar * *share as f32;
            // A small gap keeps neighboring colors apart.
            painter.rect_filled(Rect::from_min_size(Pos2::new(x, top), Vec2::new((w - 1.5).max(1.0), ROW - 6.0)), 0.0, color);
            x += w;
        }
        let numbers = split.map(|v| format!("{:.1}", v * 100.0)).join(" / ");
        painter.text(Pos2::new(left + width, middle), Align2::RIGHT_CENTER, numbers, font.clone(), text);
    }
    ui.small("Percent of the signal from the red / green / blue sensor.");
}

/// The arithmetic for one primary, then the table of scores.
fn scores(app: &App, ui: &mut Ui) {
    let example = Example::new();
    let fallback = example_sensors();
    let sensors = app.sensor_curves().unwrap_or(&fallback);
    let display = example.display_splits(sensors)[0];
    let files = example.scores(sensors);
    let b = &files[1];
    let differences = [0, 1, 2].map(|i| format!("{:.1}²", (display[i] - b.splits[0][i]).abs() * 100.0)).join(" + ");
    ui.label(RichText::new(format!("{}, red:  √({differences}) = {:.1}", b.name, b.distances[0])).monospace());
    ui.add_space(4.0);
    let best = if files[0].mean() <= files[1].mean() { 0 } else { 1 };
    egui::Grid::new("match_example_scores").striped(true).spacing([18.0, 4.0]).show(ui, |ui| {
        ui.strong("File");
        for h in PRIMARIES.iter().chain(&["Mean"]) {
            ui.strong(*h);
        }
        ui.strong("");
        ui.end_row();
        for (i, f) in files.iter().enumerate() {
            ui.label(f.name);
            for d in f.distances {
                ui.monospace(format!("{d:.2}"));
            }
            ui.monospace(RichText::new(format!("{:.2}", f.mean())).strong());
            ui.label(if i == best { "closest" } else { "" });
            ui.end_row();
        }
    });
}

fn vote(ui: &mut Ui) {
    ui.strong("An example vote");
    ui.horizontal_wrapped(|ui| {
        for (i, text) in ["Quantum dot or RGB LED: 6", "PFS phosphor LED: 2", "Wide-gamut phosphor LED: 2"].iter().enumerate() {
            let mut frame = egui::Frame::group(ui.style());
            if i == 0 {
                frame.stroke = egui::Stroke::new(2.0, ui.visuals().hyperlink_color);
            }
            frame.show(ui, |ui| ui.label(*text));
        }
    });
    ui.small("Here the closest quantum dot or RGB LED file is suggested. The Display check shows the real vote for your display.");
}
