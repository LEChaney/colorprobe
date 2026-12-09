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
    /// Size of the small patch, as a fraction of the screen.
    pub area: f64,
    /// Measure with the small patch / with the whole screen.
    pub small_pass: bool,
    pub full_pass: bool,
    /// Showing the positioning target.
    pub positioning: bool,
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
            area: 0.1,
            small_pass: true,
            full_pass: true,
            positioning: false,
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
    /// Patch sizes measured, as fractions of the screen.
    pub areas: Vec<f64>,
    /// (index into `suites`, patch size, patch), in order: each suite at
    /// each size before the next suite.
    pub patches: Vec<(usize, f64, WebPatch)>,
    pub step: usize,
    pub results: Vec<Xyz>,
    /// Sequence number of the patch the page was asked to show.
    pub seq: u64,
    /// When the page reported the current patch drawn.
    pub shown_at: Option<Instant>,
    pub waiting: bool,
}

impl WebRun {
    pub fn new(suites: Vec<Suite>, areas: Vec<f64>) -> WebRun {
        let mut patches = Vec::new();
        for (i, s) in suites.iter().enumerate() {
            for &area in &areas {
                patches.extend(s.patches().into_iter().map(|p| (i, area, p)));
            }
        }
        WebRun { suites, areas, patches, step: 0, results: Vec::new(), seq: 0, shown_at: None, waiting: false }
    }

    /// Reports from the finished readings: each suite at each patch size,
    /// then a small-vs-full comparison when both were measured.
    pub fn reports(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut at = 0;
        for s in &self.suites {
            let n = s.patches().len();
            let mut per_area = Vec::new();
            for &area in &self.areas {
                let readings = &self.results[at.min(self.results.len())..(at + n).min(self.results.len())];
                at += n;
                out.push(format!("Patch size: {}\n{}", size_label(area), s.report(readings)));
                per_area.push((area, readings));
            }
            if let [(small_area, small), (_, full)] = per_area[..] {
                out.push(suite::size_comparison(*s, small_area, small, full));
            }
        }
        let whites: Vec<_> = self
            .patches
            .iter()
            .zip(&self.results)
            .enumerate()
            .filter(|(_, ((_, _, p), _))| p.is_sdr_white())
            .map(|(i, ((s, area, _), xyz))| (i, self.suites[*s], *area, xyz.y))
            .collect();
        if let Some(w) = suite::drift_warning(&whites) {
            out.insert(0, w);
        }
        out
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
    ui.horizontal(|ui| {
        ui.checkbox(&mut app.web.small_pass, "Small patch");
        ui.add_enabled(app.web.small_pass, egui::Slider::new(&mut app.web.area, 0.02..=0.5).text("of screen"));
    });
    ui.checkbox(&mut app.web.full_pass, "Full screen").on_hover_text(
        "With both ticked, every test runs twice and the results are compared. OLED screens dim when more \
         of the screen is bright (automatic brightness limiting); 10% is the usual HDR test size.",
    );
    let has_server = app.web.server.is_some();
    let label = if app.web.positioning { "Done positioning" } else { "Position the sensor" };
    if ui
        .add_enabled(has_server && app.web.run.is_none(), egui::Button::new(label))
        .on_hover_text("Shows a gray square of the small patch's size with a crosshair: center the sensor on the cross.")
        .clicked()
    {
        app.web.positioning = !app.web.positioning;
        if let Some(server) = &app.web.server {
            if app.web.positioning {
                server.set(&WebPatch::Target, app.web.area);
            } else {
                server.set(&WebPatch::Css("#000".into()), 1.0);
            }
        }
    }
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
            let can = connected
                && app.is_ready()
                && app.web.selected.iter().any(|b| *b)
                && (app.web.small_pass || app.web.full_pass);
            if ui.add_enabled(can, egui::Button::new("Run tests")).clicked() {
                app.request_run(super::app::PendingRun::WebRun);
            }
        }
        if !app.web.reports.is_empty() && !running && ui.button("Clear results").clicked() {
            app.web.reports.clear();
        }
    });
    if let Some(run) = &app.web.run {
        let total = run.patches.len();
        ui.add(egui::ProgressBar::new(run.step as f32 / total.max(1) as f32).text(format!("{} / {total}", run.step)));
        if let Some((_, area, p)) = run.patches.get(run.step) {
            ui.small(format!("{} ({})", p.label(), size_label(*area)));
        }
    }
}

fn results(app: &mut App, ui: &mut Ui) {
    if app.web.reports.is_empty() {
        ui.label("Results appear here after a run.");
        return;
    }
    if ui.button("Copy all").on_hover_text("Copy every report as text").clicked() {
        ui.ctx().copy_text(app.web.reports.join("\n"));
    }
    egui::ScrollArea::both().show(ui, |ui| {
        for r in &app.web.reports {
            ui.monospace(r);
            ui.add_space(8.0);
        }
    });
}

/// Write a run's results to `web-probe-results/<time> <device>.txt` in the
/// current folder.
pub fn save_results(text: &str, client: Option<&crate::web_probe::ClientInfo>) -> std::io::Result<std::path::PathBuf> {
    let dir = std::env::current_dir()?.join("web-probe-results");
    std::fs::create_dir_all(&dir)?;
    let device = short_agent(client.and_then(|c| c.field("userAgent")).as_deref())
        .replace(|c: char| !c.is_ascii_alphanumeric() && c != ' ', "");
    let path = dir.join(format!("{} {device}.txt", suite::file_stamp()));
    std::fs::write(&path, text)?;
    Ok(path)
}

/// Write a report to `web-probe-results/<time> <name>.txt`.
pub fn save_named(text: &str, name: &str) -> std::io::Result<std::path::PathBuf> {
    let dir = std::env::current_dir()?.join("web-probe-results");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{} {name}.txt", suite::file_stamp()));
    std::fs::write(&path, text)?;
    Ok(path)
}

fn size_label(area: f64) -> String {
    if area >= 0.999 { "full screen".into() } else { format!("{:.0}% of the screen", area * 100.0) }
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
