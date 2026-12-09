//! The Web probe tab: serve the patch page to phones, tablets and other
//! computers on the network, and run the test suites on whichever device
//! opens it.

use std::time::Instant;

use egui::{RichText, Ui};

use crate::color::xyz::Xyz;
use crate::web_probe::suite::{self, Suite};
use crate::web_probe::{WebPatch, WebProbe};

use super::app::App;

/// The tab's settings and the running server.
pub struct WebState {
    pub server: Option<WebProbe>,
    pub port: u16,
    /// Listen on the network (true) or only on this PC.
    pub lan: bool,
    /// Patch size as a fraction of the screen.
    pub area: f64,
    /// Wait after the page has drawn a patch before measuring.
    pub settle_ms: u64,
    pub selected: [bool; 4],
    pub run: Option<WebRun>,
    /// Finished reports, newest last.
    pub reports: Vec<String>,
}

impl Default for WebState {
    fn default() -> WebState {
        WebState {
            server: None,
            port: 8723,
            lan: true,
            area: 1.0,
            settle_ms: 1500,
            selected: [true, true, true, false],
            run: None,
            reports: Vec::new(),
        }
    }
}

/// Progress through a web probe run.
pub struct WebRun {
    pub suites: Vec<Suite>,
    /// (index into `suites`, patch), in order.
    pub patches: Vec<(usize, WebPatch)>,
    pub step: usize,
    pub results: Vec<Xyz>,
    /// Sequence number of the patch the page was asked to show.
    pub seq: u64,
    /// When the page reported the current patch drawn.
    pub shown_at: Option<Instant>,
    pub waiting: bool,
}

impl WebRun {
    pub fn new(suites: Vec<Suite>) -> WebRun {
        let patches = suites
            .iter()
            .enumerate()
            .flat_map(|(i, s)| s.patches().into_iter().map(move |p| (i, p)))
            .collect();
        WebRun { suites, patches, step: 0, results: Vec::new(), seq: 0, shown_at: None, waiting: false }
    }

    /// One report per suite, from the finished readings.
    pub fn reports(&self) -> Vec<String> {
        let mut at = 0;
        self.suites
            .iter()
            .map(|s| {
                let n = s.patches().len();
                let r = s.report(&self.results[at..(at + n).min(self.results.len())]);
                at += n;
                r
            })
            .collect()
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    egui::Panel::left("web_controls").default_size(360.0).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| controls(app, ui));
    });
    egui::CentralPanel::default().show(ui, |ui| results(app, ui));
}

fn controls(app: &mut App, ui: &mut Ui) {
    ui.heading("Web probe");
    ui.label(
        "Measure any device with a web browser: phone, tablet, handheld, laptop, TV. This app serves a \
         patch page; open it on the device, put the colorimeter on its screen, and run the tests.",
    );
    ui.separator();

    let running = app.web.run.is_some();
    match &app.web.server {
        None => {
            ui.horizontal(|ui| {
                ui.label("Port");
                ui.add(egui::DragValue::new(&mut app.web.port).range(1024..=65535));
            });
            ui.checkbox(&mut app.web.lan, "Reachable from other devices on the network").on_hover_text(
                "Off: only this PC's browsers can open the page. On: Windows may ask once whether to allow \
                 colorprobe through the firewall.",
            );
            if ui.button("Start server").clicked() {
                let bind = if app.web.lan { "0.0.0.0" } else { "127.0.0.1" };
                match WebProbe::start(bind, app.web.port) {
                    Ok(s) => app.web.server = Some(s),
                    Err(e) => app.error = Some(format!("Could not start the web server on port {}: {e}", app.web.port)),
                }
            }
        }
        Some(server) => {
            ui.label("Open on the device:");
            for url in server.urls() {
                ui.horizontal(|ui| {
                    ui.monospace(&url);
                    if ui.small_button("Copy").clicked() {
                        ui.ctx().copy_text(url.clone());
                    }
                });
            }
            let (client, last_poll) = server.client();
            match (&client, last_poll) {
                (Some(c), Some(age)) if age.as_secs() < 3 => {
                    ui.label(RichText::new(format!("● Connected: {}", short_agent(c.field("userAgent").as_deref()))).strong());
                }
                (Some(_), _) => {
                    ui.label("The page was open but has stopped asking for patches (closed, asleep or in the background).");
                }
                _ => {
                    ui.label("Waiting for a browser…");
                }
            }
            if let Some(c) = &client {
                ui.collapsing("What the browser reports", |ui| {
                    ui.monospace(suite::client_report(c));
                });
            }
            if !running && ui.button("Stop server").clicked() {
                app.web.server = None;
            }
        }
    }

    ui.separator();
    ui.heading("Tests");
    for (i, s) in Suite::ALL.iter().enumerate() {
        ui.checkbox(&mut app.web.selected[i], s.name()).on_hover_text(s.explanation());
    }
    ui.add(egui::Slider::new(&mut app.web.area, 0.02..=1.0).text("patch size (of screen)")).on_hover_text(
        "1.0 fills the screen, so the sensor always sits on the patch. OLED screens dim large bright areas (ABL): compare with a smaller patch (0.1 is the usual HDR test size) to see how much.",
    );
    ui.add(egui::Slider::new(&mut app.web.settle_ms, 300..=4000).text("settle (ms)")).on_hover_text(
        "Wait after the page draws a patch. Phones and tablets fade HDR brightness in over about a second.",
    );
    ui.label(RichText::new(
        "On the device: turn off auto-brightness, True Tone / Night Shift / night light and auto-lock (the \
         page can't keep the screen awake over plain http).",
    ).small());

    let connected = app.web.server.as_ref().is_some_and(|s| s.client().0.is_some());
    ui.horizontal(|ui| {
        if running {
            if ui.button("Cancel").clicked() {
                app.web.run = None;
            }
        } else {
            let can = connected && app.is_ready() && app.web.selected.iter().any(|b| *b);
            if ui.add_enabled(can, egui::Button::new("Run tests")).clicked() {
                app.start_web_run();
            }
        }
        if !app.web.reports.is_empty() && !running && ui.button("Clear results").clicked() {
            app.web.reports.clear();
        }
    });
    if let Some(run) = &app.web.run {
        let total = run.patches.len();
        ui.add(egui::ProgressBar::new(run.step as f32 / total.max(1) as f32).text(format!("{} / {total}", run.step)));
        if let Some((_, p)) = run.patches.get(run.step) {
            ui.small(p.label());
        }
    }
}

fn results(app: &mut App, ui: &mut Ui) {
    if app.web.reports.is_empty() {
        ui.label("Results appear here after a run.");
        return;
    }
    egui::ScrollArea::both().show(ui, |ui| {
        for r in &app.web.reports {
            ui.monospace(r);
            ui.add_space(8.0);
        }
    });
}

/// A recognizable name from a user agent string.
fn short_agent(ua: Option<&str>) -> String {
    let Some(ua) = ua else { return "unknown browser".into() };
    let device = ["iPhone", "iPad", "Android", "Windows", "Macintosh", "Linux", "CrOS"]
        .into_iter()
        .find(|d| ua.contains(d))
        .unwrap_or("device");
    let browser = if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("Firefox/") {
        "Firefox"
    } else if ua.contains("Chrome/") || ua.contains("CriOS/") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "browser"
    };
    format!("{browser} on {device}")
}
