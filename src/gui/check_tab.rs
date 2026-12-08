//! The Display check tab: measure white, black and the three primaries
//! automatically and summarize what kind of display this is.

use egui::{RichText, Ui};

use crate::explain::display_check;

use super::app::{App, CHECK_STEPS};
use super::diagram::{self, DiagramContent, Marker};
use super::probe_tab::insight_list;

pub fn show(app: &mut App, ui: &mut Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| contents(app, ui));
    });
}

fn contents(app: &mut App, ui: &mut Ui) {
    ui.heading("Display check");
    ui.label(
        "Measures white, black, red, green and blue in the patch window, then works out the \
         display's native gamut, white point, contrast and how it compares to sRGB, P3 and \
         Rec.2020. Put the patch window on the display to test (fullscreen is best for the \
         black reading) and the sensor on the patch.",
    );
    ui.small(
        "The primaries are sent as Rec.2020 colors on the scRGB path. They lie outside any real \
         panel, so Windows clips each to the panel's own primary, which gets past Auto Color \
         Management and HDR (where 8-bit red would measure as sRGB red). With no color \
         management they clip to plain full red, green and blue. This assumes Windows clips \
         out-of-gamut colors; if it compressed them instead, the primaries would read slightly \
         inside the panel's true limits.",
    );
    ui.add_space(6.0);

    match app.check.as_ref().map(|run| run.step) {
        Some(step) => {
            let name = CHECK_STEPS.get(step).map(|s| s.0).unwrap_or("done");
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Step {} of {}: measuring {name}…", step + 1, CHECK_STEPS.len()));
                if ui.button("Cancel").clicked() {
                    app.cancel_display_check();
                }
            });
        }
        None => {
            if ui
                .add_enabled(app.is_ready() && !app.is_measuring(), egui::Button::new(RichText::new("Run display check").strong()))
                .clicked()
            {
                app.start_display_check();
            }
        }
    }

    let Some(check) = app.last_check else { return };
    ui.separator();
    ui.label(format!("Calibration used: {}", app.calibration_label()));
    let insights = display_check::summarize(&app.explain, &check);

    ui.columns(2, |cols| {
        let markers: Vec<Marker> = [
            (check.red, "R", egui::Color32::RED),
            (check.green, "G", egui::Color32::GREEN),
            (check.blue, "B", egui::Color32::BLUE),
            (check.white, "W", egui::Color32::WHITE),
        ]
        .into_iter()
        .filter_map(|(xyz, label, color)| {
            xyz.xy().map(|xy| Marker {
                xy,
                label: label.into(),
                hollow: false,
                color,
            })
        })
        .collect();
        diagram::show(
            &mut cols[0],
            &DiagramContent {
                locus: &app.explain.locus,
                observer: &app.explain.observer,
                spaces: &app.reference_spaces,
                native: check.triangle().map(|t| (t, "this display")),
                markers: &markers,
            },
        );
        insight_list(&mut cols[1], &insights);
    });
}
