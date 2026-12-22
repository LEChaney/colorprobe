//! The Learn tab: background explanations.

use egui::{RichText, Ui};

use crate::explain::topics;

use super::app::App;
use super::match_figure;

pub fn show(app: &mut App, ui: &mut Ui) {
    let all = topics::all();
    egui::Panel::left("topics").default_size(260.0).show(ui, |ui| {
        ui.heading("Topics");
        for (i, t) in all.iter().enumerate() {
            if ui
                .selectable_label(app.learn_topic == i, t.title)
                .on_hover_text(t.summary)
                .clicked()
            {
                app.learn_topic = i;
            }
        }
    });
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| {
            let topic = &all[app.learn_topic.min(all.len() - 1)];
            ui.heading(topic.title);
            ui.label(RichText::new(topic.summary).italics());
            ui.add_space(8.0);
            for (i, (heading, text)) in topic.sections.iter().enumerate() {
                ui.label(RichText::new(*heading).strong().size(16.0));
                for paragraph in text.split("\n\n") {
                    ui.label(paragraph);
                    ui.add_space(4.0);
                }
                if topic.id == topics::MATCHING {
                    match_figure::show(app, i, ui);
                }
                ui.add_space(8.0);
            }
        });
    });
}
