//! Which spectral correction fits this display? Ranks the correction files,
//! and optionally DisplayCAL's online collection, against the display check.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use egui::{Color32, RichText, Ui};

use super::app::App;
use crate::color::ccss_database::{self, Entry};
use crate::color::ccss_match::{Candidate, Fingerprint, Matcher, Origin, Ranking};

/// Rows shown at first, and added by "Show more".
const PAGE: usize = 10;

#[derive(Default)]
pub struct Corrections {
    pub ranking: Ranking,
    /// What the last display check saw, and the monitor's name.
    measured: Option<(Fingerprint, String)>,
    /// The downloaded database, once read.
    database: Vec<Entry>,
    database_read: bool,
    /// Rank only the files on this computer.
    local_only: bool,
    download: Option<Receiver<Result<usize, String>>>,
    status: Option<String>,
    rows: usize,
}

impl Corrections {
    /// Rank everything against a display check.
    pub fn rank(&mut self, app_files: &[PathBuf], matcher: &Matcher) {
        if !self.database_read {
            self.database_read = true;
            if let Some(path) = ccss_database::file() {
                match ccss_database::load(&path) {
                    Ok(entries) => self.database = entries,
                    Err(e) => self.status = Some(format!("Could not read {}: {e}", path.display())),
                }
            }
        }
        let database: &[Entry] = if self.local_only { &[] } else { &self.database };
        self.ranking = matcher.rank(app_files, database);
        self.measured = Some((matcher.display, matcher.model.to_owned()));
        self.rows = PAGE;
    }

    fn start_download(&mut self, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(ccss_database::download());
            ctx.request_repaint();
        });
        self.download = Some(rx);
        self.status = Some("Downloading DisplayCAL's corrections (about 35 MB)…".into());
    }

    /// `true` once a download has finished well.
    fn poll_download(&mut self) -> bool {
        let Some(result) = self.download.as_ref().and_then(|rx| rx.try_recv().ok()) else { return false };
        self.download = None;
        match result {
            Ok(n) => {
                self.status = Some(format!("Downloaded {n} corrections from DisplayCAL's database."));
                self.database_read = false;
                true
            }
            Err(e) => {
                self.status = Some(format!("The download failed: {e}"));
                false
            }
        }
    }

    fn name_for_display(&self, c: &Candidate) -> String {
        match c.origin {
            Origin::File(_) => c.name.clone(),
            Origin::Database(_) => format!("{} (online)", c.name),
        }
    }
}

/// Re-rank after a download, if there's a check to rank against.
fn rerank(app: &mut App) {
    let Some((display, model)) = app.corrections.measured.clone() else { return };
    let files = app.ccss_files.clone();
    if let Some(curves) = app.sensor_curves().cloned() {
        let matcher = Matcher { sensors: &curves, observer: &app.explain.observer, display, model: &model };
        app.corrections.rank(&files, &matcher);
    }
}

/// Use a candidate: database entries are saved as a file first.
fn use_candidate(app: &mut App, origin: &Origin) {
    let path = match origin {
        Origin::File(path) => path.clone(),
        Origin::Database(i) => match app.corrections.database[*i].save() {
            Ok(path) => {
                if !app.ccss_files.contains(&path) {
                    app.ccss_files.push(path.clone());
                }
                path
            }
            Err(e) => {
                app.error = Some(format!("Could not save the correction: {e}"));
                return;
            }
        },
    };
    app.use_ccss(path);
}

pub fn show(app: &mut App, ui: &mut Ui) {
    if app.corrections.poll_download() {
        rerank(app);
    }
    if app.corrections.download.is_some() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
    }
    if app.corrections.measured.is_none() {
        return;
    }
    egui::CollapsingHeader::new("Which spectral correction fits this display?").default_open(true).show(ui, |ui| {
        ui.label(
            "How a primary's light splits across the instrument's three sensors depends on the shape of its spectrum. For each correction, this compares the split its spectra would give with the split measured for this display's red, green and blue. Lower is closer: under about 15 is close. It is a guide, not proof: three sensors see only a blurred view of a spectrum.",
        );
        ui.add_space(4.0);
        download_row(app, ui);
        let ranking = app.corrections.ranking.clone();
        if ranking.candidates.is_empty() {
            ui.label("No correction files could be compared.");
            return;
        }
        summary(&ranking, ui);
        if ranking.fallback {
            ui.label("The closest corrections disagree about this display's white, so this is the closest correction file on this computer of the most common kind among them. If the display has modes that imitate sRGB or another space, measure it in its native or widest mode: imitated colors hide the backlight's own.");
        }
        if let Some(i) = ranking.recommended {
            let best = &ranking.candidates[i];
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Suggested: {}", app.corrections.name_for_display(best))).strong());
                if ui.button("Use it").clicked() {
                    use_candidate(app, &best.origin);
                }
            });
            if !ranking.fallback {
                ui.small(reason(&ranking, best));
            }
        }
        ui.add_space(4.0);
        let chosen = table(app, &ranking, ui);
        if let Some(origin) = chosen {
            use_candidate(app, &origin);
        }
        let total = ranking.candidates.len();
        ui.horizontal(|ui| {
            ui.small(format!("Showing {} of {total}.", app.corrections.rows.min(total)));
            if app.corrections.rows < total && ui.small_button("Show more").clicked() {
                app.corrections.rows += PAGE * 2;
            }
            if app.corrections.rows > PAGE && total > PAGE && ui.small_button("Show less").clicked() {
                app.corrections.rows = PAGE;
            }
        });
    });
}

fn download_row(app: &mut App, ui: &mut Ui) {
    ui.horizontal_wrapped(|ui| {
        let busy = app.corrections.download.is_some();
        let label = if app.corrections.database.is_empty() { "Get more corrections" } else { "Update online corrections" };
        if ui
            .add_enabled(!busy, egui::Button::new(label))
            .on_hover_text("Downloads the corrections users have shared in DisplayCAL's online database (colorimetercorrections.displaycal.net), about 35 MB. They're measured on thousands of displays, with varying care.")
            .clicked()
        {
            app.corrections.start_download(ui.ctx());
        }
        if busy {
            ui.spinner();
        }
        if !app.corrections.database.is_empty()
            && ui
                .checkbox(&mut app.corrections.local_only, "Only files on this computer")
                .on_hover_text("Leave out the online corrections.")
                .changed()
        {
            rerank(app);
        }
        if let Some(s) = &app.corrections.status {
            ui.small(s);
        } else if !app.corrections.database.is_empty() {
            ui.small(format!("{} online corrections included.", app.corrections.database.len()));
        }
    });
}

fn summary(ranking: &Ranking, ui: &mut Ui) {
    let votes: Vec<String> = ranking.votes.iter().map(|(b, n)| format!("{n} {}", b.name())).collect();
    if votes.is_empty() {
        return;
    }
    ui.label(format!(
        "Backlight of the {} closest that can make this display's red, one per display model, read from their spectra: {}.{}",
        ranking.voters(),
        votes.join(", "),
        if ranking.close_call() {
            " A close call: the closest matches come from different kinds, so check the display's specifications or a review too."
        } else {
            " A guide only: close matches can come from different kinds."
        }
    ));
}

fn reason(ranking: &Ranking, best: &Candidate) -> String {
    if ranking.votes.is_empty() {
        let why = if best.same_model {
            "It was measured on a display of this model."
        } else {
            "It's the closest match among the files on this computer."
        };
        return format!("{why} That's only a few files: get or include the online corrections for a more reliable suggestion.");
    }
    let why = if best.same_model {
        "It was measured on a display of this model"
    } else if best.is_family {
        "It's a lab-measured average of several displays of one kind"
    } else {
        "It's the closest"
    };
    let spread = ranking.white_spread().map_or(String::new(), |s| format!(" (they typically differ by Δu′v′ {s:.4})"));
    format!(
        "{why}{kind}, and it reads this display's white like the closest corrections do{spread}. Up to 0.002 is hard to see.",
        kind = best.backlight.filter(|b| ranking.votes.first().is_some_and(|v| v.0 == *b)).map_or(String::new(), |b| format!(", of the most common kind among the closest ({})", b.name()))
    )
}

/// The ranking table. Returns the candidate whose "Use" was clicked.
fn table(app: &App, ranking: &Ranking, ui: &mut Ui) -> Option<Origin> {
    let mut chosen = None;
    let dim = ui.visuals().weak_text_color();
    egui::Grid::new("ccss_rank").striped(true).show(ui, |ui| {
        for h in ["Correction", "Backlight (from its spectra)", "Red", "Green", "Blue", "Mean", "White shift", ""] {
            ui.strong(h);
        }
        ui.end_row();
        for (i, c) in ranking.candidates.iter().enumerate().take(app.corrections.rows) {
            let mut name = RichText::new(app.corrections.name_for_display(c));
            if Some(i) == ranking.recommended {
                name = name.strong();
            } else if c.red_out_of_reach {
                name = name.color(dim);
            }
            let mut notes = Vec::new();
            if c.red_out_of_reach {
                notes.push("This display's red is much purer than any in this file, so it's probably a different kind of display.");
            }
            if c.same_model {
                notes.push("Made for a display of this model.");
            }
            if c.is_family {
                notes.push("A lab-measured average of several displays of one kind.");
            }
            let label = ui.label(name);
            if !notes.is_empty() {
                label.on_hover_text(notes.join("\n"));
            }
            ui.label(c.backlight.map_or("?", |b| b.name()));
            for v in c.score.per_primary {
                ui.monospace(format!("{v:.1}"));
            }
            ui.monospace(format!("{:.1}", c.score.mean));
            match c.white_shift {
                Some(s) => {
                    let color = if s > 0.004 {
                        Color32::from_rgb(220, 140, 0)
                    } else {
                        ui.visuals().text_color()
                    };
                    ui.monospace(RichText::new(format!("{s:.4}")).color(color))
                        .on_hover_text("How far white would move (Δu′v′) from the suggested correction's reading. Up to 0.002 is hard to see.");
                }
                None => {
                    ui.monospace("—");
                }
            }
            let hover = match &c.origin {
                Origin::File(p) => p.display().to_string(),
                Origin::Database(_) => "Saves it as a .ccss file, then uses it".into(),
            };
            if ui.small_button("Use").on_hover_text(hover).clicked() {
                chosen = Some(c.origin.clone());
            }
            ui.end_row();
        }
    });
    chosen
}
