//! The Display check tab:
//!
//! 1. **Native gamut** — measure white, black and the panel's own primaries
//!    and summarize what kind of display this is.
//! 2. **Color space accuracy** — show the colors of sRGB, Display P3, Adobe RGB
//!    and Rec.2020 and measure how faithfully Windows' color management and the
//!    display reproduce each one.

use egui::{Color32, RichText, Ui};

use crate::color::ccss_match;
use crate::color::xyz::{Xy, Xyz};
use crate::explain::color_source::{self, DisplaySources};
use crate::explain::accuracy::{self, PatchResult, SpaceResult, TestSpace};
use crate::explain::display_check;
use crate::explain::gray_tint::{EASY_TO_SEE, GrayTint, HARD_TO_SEE};
use crate::explain::tone_curve::{Kind, ToneCurve};

use super::app::App;
use super::diagram::{self, DiagramContent, Marker};
use super::{tint_chart, tone_chart};
use crate::color::white_balance::{Advice, WhiteBalance};
use super::probe_tab::{acm_toggle, insight_list};

pub fn show(app: &mut App, ui: &mut Ui) {
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| contents(app, ui));
    });
}

fn contents(app: &mut App, ui: &mut Ui) {
    ui.heading("Display check");
    ui.label(
        "Put the patch window on the display to test, ideally fullscreen, and the sensor on it. \
         Both tests drive the patch window themselves.",
    );
    patch_status(app, ui);
    ui.add_space(4.0);
    progress(app, ui);

    ui.add_space(8.0);
    ui.separator();
    native_section(app, ui);

    ui.add_space(8.0);
    ui.separator();
    accuracy_section(app, ui);

    ui.add_space(8.0);
    ui.separator();
    calibrate_section(app, ui);

    ui.add_space(8.0);
    ui.separator();
    hdr_section(app, ui);

    ui.add_space(8.0);
    ui.separator();
    sources_section(app, ui);
}

// ----- MHC2 calibration --------------------------------------------------------

fn calibrate_section(app: &mut App, ui: &mut Ui) {
    use crate::color::mhc2_calibration::WhiteTarget;
    use crate::color::rgb_space::TransferFunction;

    use crate::platform::ColorMode;
    let mode = app.patch.display.as_ref().map(|d| d.mode);
    let hdr = mode == Some(ColorMode::Hdr);
    let built_in = app.patch.display.as_ref().is_some_and(|d| d.built_in);

    ui.heading("Calibrate");
    if hdr {
        ui.label(
            "This display is in HDR. Measures a gray ladder up to 1000 cd/m² and a few colors, then builds and installs an HDR MHC2 profile: grays track PQ at the panel's current level (a laptop's brightness slider stays in charge), white is D65, colors are corrected, and the real black, peak and primaries are recorded for HDR apps and games. Above the level the panel can hold full-screen, highlights are left to the display.",
        );
        ui.small(
            "Changes this display's default HDR profile three times, switching HDR off and on after each so Windows really reloads it: the screen goes dark for a few seconds each time. Your current HDR default stays in the list and is put back if the run fails or you cancel. Measures with the full patch window, so an OLED's peak is its full-screen peak. About 40 patches plus the SDR check.",
        );
    } else {
        ui.label(
            "Measures the bare panel, then builds and installs an MHC2 profile that corrects its white and tone curve and describes its real colors. Works with Auto Color Management (ACM) on or off, and the same profile is meant to look the same either way.",
        );
        if mode == Some(ColorMode::Sdr) {
            ui.label(
                "ACM is off for this display, so each app has to convert colors itself. Color-managed apps will show correct colors. Other apps get correct grays and white, but still the panel's own red, green and blue.",
            );
        }
        ui.small(
            "Changes this display's default color profile: it installs a temporary pass-through profile, a first calibration, then the final one, making Windows reload the display after each (the screen goes dark briefly). Your current default stays in the list (Settings → Display → Color profile) and is put back if the run fails or you cancel. Quit vendor tools such as XPPen ColorMaster first: they can re-apply their own profile. About 140 patches, 8 minutes.",
        );
    }
    let running = app.display_cal.is_some();
    let free = !running && app.check.is_none();
    ui.add_enabled_ui(free && !hdr, |ui| {
        ui.horizontal(|ui| {
            ui.label("Tone:");
            let tone = &mut app.cal_targets.tone;
            ui.selectable_value(tone, TransferFunction::Gamma(2.2), "gamma 2.2")
                .on_hover_text("What most SDR content was made on, and what Apple devices do in typical light.");
            ui.selectable_value(tone, TransferFunction::Srgb, "piecewise sRGB")
                .on_hover_text("The sRGB standard's curve: lighter shadows than 2.2.");
            ui.selectable_value(tone, TransferFunction::Gamma(2.4), "gamma 2.4")
                .on_hover_text("BT.1886 on an OLED: for dark-room video work.");
        });
        ui.horizontal(|ui| {
            ui.label("White:");
            let white = &mut app.cal_targets.white;
            ui.selectable_value(white, WhiteTarget::D65, "D65");
            ui.selectable_value(white, WhiteTarget::Native, "panel's own")
                .on_hover_text("Full brightness, colors adapted to the panel's white.");
        });
    });
    // HDR always aims for D65.
    let d65 = hdr || app.cal_targets.white == WhiteTarget::D65;
    ui.add_enabled_ui(free, |ui| {
        ui.checkbox(&mut app.cal_steps.skip_baseline, "Skip the \"before\" accuracy check");
        ui.add_enabled(
            d65,
            egui::Checkbox::new(
                &mut app.cal_steps.adjust_white,
                if built_in {
                    "Set the screen's brightness first"
                } else {
                    "Adjust white and brightness with the display's own sliders first"
                },
            ),
        )
        .on_hover_text(
            "A live readout shows which control to move. Monitors with red, green and blue gain \
             sliders gain most: the less white the profile has to correct, the more of the signal's \
             levels are left for \
             smooth gradients. Not needed if white is already close to D65.",
        );
        if app.cal_steps.adjust_white && d65 {
            ui.horizontal(|ui| {
                const COMMON_NITS: f64 = 120.0;
                let target = &mut app.cal_steps.target_nits;
                let mut wanted = target.is_some();
                if ui.checkbox(&mut wanted, if hdr { "Aim for an SDR white of" } else { "Aim for a brightness of" }).changed() {
                    *target = wanted.then_some(COMMON_NITS);
                }
                let mut nits = target.unwrap_or(COMMON_NITS);
                let field = egui::DragValue::new(&mut nits).range(20.0..=1000.0).speed(1.0).suffix(" cd/m²");
                if ui.add_enabled(wanted, field).changed() {
                    *target = Some(nits);
                }
            })
            .response
            .on_hover_text("80 to 120 cd/m² suits a dim to normally lit room; a bright room needs more.");
        }
    });
    white_adjustment(app, ui);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_start(app) && mode.is_some(), egui::Button::new(RichText::new("Calibrate this display").strong()))
            .clicked()
        {
            app.request_run(super::app::PendingRun::Calibrate);
        }
        match mode {
            None if !app.patch.open => {
                if ui.button("Open the patch window").clicked() {
                    app.patch.open = true;
                }
                ui.label("first, then move it onto the display to calibrate.");
            }
            None => {
                ui.label("Waiting for the patch window to report its display…");
            }
            Some(_) => {
                if let Some(d) = &app.patch.display {
                    ui.label(format!("Calibrates {}, where the patch window is.", d.short_name()));
                }
            }
        }
    });
    if let Some(report) = app.display_cal_report.clone() {
        if ui.button("Copy report").clicked() {
            ui.ctx().copy_text(report.clone());
        }
        ui.monospace(report);
    }
}

/// The live readout while the user balances white on the monitor.
fn white_adjustment(app: &mut App, ui: &mut Ui) {
    let Some(flow) = app.display_cal.as_ref() else { return };
    let Some(balance) = flow.white_balance().copied() else { return };
    let (hdr_level, slider) = (flow.hdr_level(), flow.brightness_slider());
    let (built_in, instructions) = (flow.built_in(), flow.adjustment_steps());
    let good = Color32::from_rgb(40, 160, 60);
    let work = Color32::from_rgb(230, 160, 40);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.heading("Adjust white and brightness on the display");
        for (i, step) in instructions.iter().enumerate() {
            ui.label(format!("{}. {step}", i + 1));
        }
        ui.add_space(4.0);
        let headline = |ui: &mut Ui, text: String, done: bool| {
            ui.label(RichText::new(text).size(22.0).strong().color(if done { good } else { work }));
        };
        // In the order of the instructions: what changes the others comes first.
        let brightness = balance.brightness_summary(slider).map(|text| (text, balance.brightness_error().is_none()));
        let level = hdr_level.map(|level| (level.summary(built_in), level.on_target()));
        let lines = if built_in {
            [brightness, level, None]
        } else {
            [level, Some((balance.summary(), balance.close_enough())), brightness]
        };
        for (text, done) in lines.into_iter().flatten() {
            headline(ui, text, done);
        }
        if !built_in {
            channel_bars(&balance, good, work, ui);
        }
        if let Some(xy) = balance.white.xy() {
            ui.label(format!(
                "White {:.4}, {:.4} (D65 is 0.3127, 0.3290), Δu′v′ {:.4}, {:.0} cd/m²",
                xy.x, xy.y, balance.delta_uv, balance.white.y
            ));
        }
        ui.add_space(4.0);
        if ui.button(RichText::new("Done, continue calibrating").strong()).clicked()
            && let Some(flow) = app.display_cal.as_mut()
        {
            flow.finish_white_adjustment();
        }
        ui.small(if hdr_level.is_some() {
            "Leave display brightness and the monitor's settings alone after this: the profile only fits the \
             settings it was made with."
        } else {
            "Don't change the monitor's settings after this: the profile only fits the settings it was made with."
        });
    });
}

/// How much too strong each color channel is.
fn channel_bars(balance: &WhiteBalance, good: Color32, work: Color32, ui: &mut Ui) {
    egui::Grid::new("white_balance").num_columns(3).spacing([12.0, 4.0]).show(ui, |ui| {
        for ((name, excess), advice) in ["Red", "Green", "Blue"].iter().zip(balance.excess).zip(balance.advice()) {
            ui.label(*name);
            // A full bar is 20% too strong.
            ui.add(
                egui::ProgressBar::new((excess / 0.2).min(1.0) as f32)
                    .desired_width(220.0)
                    .text(format!("{:.1}% too strong", excess * 100.0))
                    .fill(if advice == Advice::Keep { good } else { work }),
            );
            ui.label(match advice {
                Advice::Keep => "leave",
                Advice::LowerSlightly => "lower slightly",
                Advice::Lower => "lower",
            });
            ui.end_row();
        }
    });
}

// ----- Windows' own HDR path --------------------------------------------------

fn hdr_section(app: &mut App, ui: &mut Ui) {
    ui.heading("Windows HDR luminance");
    ui.label(
        "Shows gray at 18 luminances from 1 to 10,000 cd/m², drawn by this app in scRGB, which Windows \
         sends to the display as absolute PQ: what native HDR apps, games and video players get. Compare \
         with the Web probe's HDR test, where the browser decides how to map HDR images.",
    );
    let hdr = app.patch_display_is_hdr();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_start(app) && hdr, egui::Button::new(RichText::new("Run HDR luminance test").strong()))
            .clicked()
        {
            app.request_run(super::app::PendingRun::HdrLadder);
        }
        ui.small(if hdr { "19 patches, about 30 s" } else { "Turn on HDR for the patch window's display first." });
    });
    if let Some(report) = app.hdr_ladder_report.clone() {
        if ui.button("Copy").clicked() {
            ui.ctx().copy_text(report.clone());
        }
        ui.monospace(report);
    }
}

// ----- 3. where Windows gets the display's colors ----------------------------

fn sources_section(app: &mut App, ui: &mut Ui) {
    ui.heading("3. Where Windows gets this display's colors");
    ui.label(
        "To convert colors for a panel, Auto Color Management needs the panel's primaries and \
         white. Windows uses the display's default color profile if one is set, and otherwise \
         the EDID: the description the monitor sends over the cable, typed in by its maker. \
         Neither is a measurement of your unit unless you made the profile.",
    );

    let device = app.patch.display.as_ref().map(|d| d.device_name.clone());
    let Some(device) = device else {
        ui.label("Open the patch window on the display to look at.");
        return;
    };
    if app.color_sources.as_ref().is_none_or(|(d, _)| *d != device) {
        app.refresh_color_sources();
    }
    let Some((_, sources)) = app.color_sources.clone() else { return };

    let actual = app.last_check.as_ref().and_then(color_source::measured);
    sources_table(&sources, actual.as_ref(), ui);
    if ui.small_button("Read again").clicked() {
        app.refresh_color_sources();
    }

    let hypotheses = match (&actual, app.last_srgb()) {
        (Some(a), Some(r)) => color_source::test_hypotheses(&color_source::candidates(&sources, a), a, r),
        _ => Vec::new(),
    };
    insight_list(ui, &color_source::summarize(&sources, actual.as_ref(), &hypotheses));
    if actual.is_none() || app.last_srgb().is_none() {
        ui.small("Run the native gamut check and the sRGB accuracy test (with \"Convert patches\" unticked) to see which description Windows used.");
    }

    ui.add_space(6.0);
    ui.strong("No profile vs current profile");
    ui.label(
        "Measures the sRGB test again with this display's profile associations removed, so \
         Windows falls back to the EDID, then puts them back exactly as they were (also if \
         cancelled or the app closes). The profile files are not touched. Needs a finished \
         sRGB accuracy test, with \"Convert patches\" unticked, to compare with.",
    );
    let has_profile = sources.setup.as_ref().is_some_and(|s| s.default_profile.is_some() || !s.profiles.is_empty());
    let enabled = can_start(app) && app.last_srgb().is_some() && has_profile;
    if ui
        .add_enabled(enabled, egui::Button::new("Compare without the profile"))
        .on_disabled_hover_text(if has_profile {
            "First run the sRGB accuracy test, with the patch window and instrument ready. If Auto Color Management \
             is off, untick \"Convert patches with the display's profile\" for it."
        } else {
            "This display has no profile to remove."
        })
        .clicked()
    {
        app.request_run(super::app::PendingRun::ProfileComparison);
    }
    if let Some((with, without)) = &app.profile_comparison {
        profile_comparison(with, without, ui);
        insight_list(ui, &[color_source::profile_effect(with, without)]);
        if let Some(a) = &actual {
            let h = color_source::test_hypotheses(&color_source::candidates(&sources, a), a, without);
            if let Some(best) = h.first() {
                ui.label(format!(
                    "Without the profile the colors fit best: {} (Δu′v′ {:.4}).",
                    best.label, best.mean_error
                ));
            }
        }
    }
}

fn sources_table(sources: &DisplaySources, actual: Option<&color_source::Description>, ui: &mut Ui) {
    let fmt = |xy: Xy| format!("{:.4}, {:.4}", xy.x, xy.y);
    egui::Grid::new("sources").striped(true).show(ui, |ui| {
        for h in ["Source", "Red", "Green", "Blue", "White"] {
            ui.strong(h);
        }
        ui.end_row();
        for d in sources.descriptions().iter().chain(actual) {
            ui.label(&d.label);
            for xy in [d.space.red, d.space.green, d.space.blue, d.space.white] {
                ui.monospace(fmt(xy));
            }
            ui.end_row();
        }
    });
    if let Some(s) = &sources.setup {
        ui.small(format!(
            "Profiles: default {} ({} associations{}).",
            s.default_profile.as_deref().unwrap_or("none"),
            if s.profiles.is_empty() { "list hidden while advanced color is on".to_owned() } else { s.profiles.len().to_string() },
            if s.per_user { ", per user" } else { ", system-wide" },
        ));
    }
}

fn profile_comparison(with: &SpaceResult, without: &SpaceResult, ui: &mut Ui) {
    let (a, b) = (accuracy::averages(with), accuracy::averages(without));
    ui.label(format!(
        "Average ΔE₀₀: with the profile {:.2} (white-adapted {:.2}); without {:.2} (white-adapted {:.2}).",
        a.0, a.1, b.0, b.1
    ));
    egui::Grid::new("profile_ab").striped(true).show(ui, |ui| {
        for h in ["Patch", "Target xy", "With profile", "ΔE₀₀", "Without", "ΔE₀₀"] {
            ui.strong(h);
        }
        ui.end_row();
        for (p, q) in with.patches.iter().zip(&without.patches) {
            ui.label(p.patch.name);
            ui.monospace(fmt_xy(p.target_xy));
            ui.monospace(fmt_xy(p.measured_xy));
            ui.label(RichText::new(format!("{:.2}", p.delta_e)).color(de_color(p.delta_e)));
            ui.monospace(fmt_xy(q.measured_xy));
            ui.label(RichText::new(format!("{:.2}", q.delta_e)).color(de_color(q.delta_e)));
            ui.end_row();
        }
    });
}

/// Where the patch window is, how Windows treats that display, and controls.
fn patch_status(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if !app.patch.open {
            if ui.button("Open the patch window").clicked() {
                app.patch.open = true;
            }
            return;
        }
        match &app.patch.display {
            Some(d) => {
                ui.label(format!("Patch window on {}: {}", d.short_name(), d.mode.label()))
                    .on_hover_text(d.mode.explanation());
            }
            None => {
                ui.label("Patch window open; waiting for it to report its display…");
            }
        }
        let label = if app.patch.fullscreen { "Leave fullscreen" } else { "Fullscreen" };
        if ui.button(label).clicked() {
            let on = !app.patch.fullscreen;
            app.patch.set_fullscreen(on);
        }
    });
    acm_toggle(app, ui);
}

fn progress(app: &mut App, ui: &mut Ui) {
    let Some(run) = app.check.as_ref() else { return };
    let total = run.steps.len();
    let name = run.steps.get(run.step).map_or("done", |s| s.0.as_str()).to_owned();
    let step = run.step;
    ui.horizontal(|ui| {
        ui.spinner();
        ui.add(egui::ProgressBar::new(step as f32 / total as f32).desired_width(200.0));
        ui.label(format!("Step {} of {total}: measuring {name}…", step + 1));
        if ui.button("Cancel").clicked() {
            app.cancel_display_check();
        }
    });
}

fn can_start(app: &App) -> bool {
    app.is_ready() && !app.is_measuring() && app.check.is_none()
}

// ----- 1. native gamut ------------------------------------------------------

fn native_section(app: &mut App, ui: &mut Ui) {
    ui.heading("1. Native gamut");
    ui.label(
        "Measures white, black, red, green and blue, then works out the display's native gamut, \
         white point, contrast and how it compares to sRGB, P3 and Rec.2020.",
    );
    ui.small(
        "The primaries are sent as scRGB colors far outside any real panel. Windows converts \
         them to the panel's own RGB and clamps each channel, which leaves exactly the panel's \
         full red, green or blue, so this measures the native primaries even with Auto Color \
         Management or HDR on (where 8-bit red would measure as sRGB red). Each primary is then \
         asked for again, twice as far out; if the two readings agree, the corner was reached.",
    );
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_start(app), egui::Button::new(RichText::new("Run native gamut check").strong()))
            .clicked()
        {
            app.request_run(super::app::PendingRun::DisplayCheck);
        }
        ui.add_enabled(
            app.can_switch_acm_off() && app.check.is_none(),
            egui::Checkbox::new(&mut app.acm_off_during_check, "Switch ACM off during the check"),
        )
        .on_hover_text(
            "Turns Windows Auto Color Management off for the patch window's display while \
             measuring, so white and black are the panel's own, untouched by Windows' conversion. \
             It is switched back on when the check finishes, is cancelled, fails, or the app closes.",
        )
        .on_disabled_hover_text("Available when the patch window is open on a display with Auto Color Management on.");
    });

    let Some(check) = app.last_check else { return };
    ui.label(format!("Calibration used: {}", app.calibration_label()));
    let insights = display_check::summarize(&app.explain, &check);

    ui.columns(2, |cols| {
        let markers: Vec<Marker> = [
            (check.red, "R", Color32::RED),
            (check.green, "G", Color32::GREEN),
            (check.blue, "B", Color32::BLUE),
            (check.white, "W", Color32::WHITE),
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
                near_white: &[],
            },
        );
        insight_list(&mut cols[1], &insights);
    });
    correction_ranking(app, ui);
}

/// Which correction file's spectra behave most like this panel.
fn correction_ranking(app: &mut App, ui: &mut Ui) {
    if app.ccss_ranking.is_empty() {
        return;
    }
    egui::CollapsingHeader::new("Which spectral correction fits this display?")
        .default_open(true)
        .show(ui, |ui| {
            ui.label(
                "How a primary's light splits across the instrument's three sensors depends on the shape of its spectrum. For each correction file, this compares the split its sample spectra would give with the split measured for this panel's red, green and blue. Lower is closer; under about 15 is a good match, over 40 a different technology. It is strong evidence, not proof: three sensors see only a blurred view of a spectrum. The Sensor tab shows each file's spectra.",
            );
            let mut chosen = None;
            egui::Grid::new("ccss_rank").striped(true).show(ui, |ui| {
                for h in ["File", "Technology", "Red", "Green", "Blue", "Mean", ""] {
                    ui.strong(h);
                }
                ui.end_row();
                for (i, c) in app.ccss_ranking.iter().take(10).enumerate() {
                    let name = ccss_match::short_name(&c.path);
                    if i == 0 {
                        ui.strong(name);
                    } else {
                        ui.label(name);
                    }
                    ui.label(&c.technology);
                    for v in c.score.per_primary {
                        ui.monospace(format!("{v:.1}"));
                    }
                    ui.monospace(format!("{:.1}", c.score.mean));
                    if ui.small_button("Use").on_hover_text(c.path.display().to_string()).clicked() {
                        chosen = Some(c.path.clone());
                    }
                    ui.end_row();
                }
            });
            if let Some(path) = chosen {
                app.use_ccss(path);
            }
        });
}

// ----- 2. color space accuracy ----------------------------------------------

fn accuracy_section(app: &mut App, ui: &mut Ui) {
    ui.heading("2. Color space accuracy");
    ui.label(
        "Shows 15 colors from each chosen color space (white, grays, primaries, secondaries and \
         muted colors) and measures how close each lands to what the space defines, then a series \
         of grays for the tone curve (up to 1000 cd/m² in HDR). This tests \
         the whole chain: the app's output, Windows color management and the display. sRGB is \
         sent as ordinary 8-bit values, like most apps; the wide spaces go as scRGB, like \
         color-managed wide-gamut apps.",
    );
    ui.small(
        "Scores are CIEDE2000 (ΔE₀₀) against the space's definition, relative to the measured \
         white: below 1 is invisible side by side, below 2 hard to see, above 3 obvious. Run the \
         native gamut check first so colors the panel physically can't show are set aside \
         instead of counted as errors.",
    );
    ui.horizontal_wrapped(|ui| {
        for (i, space) in TestSpace::ALL.iter().enumerate() {
            ui.add_enabled(app.check.is_none(), egui::Checkbox::new(&mut app.accuracy_selected[i], space.short_name()));
        }
    });
    super::probe_tab::conversion_option(app, ui);
    let n = app.accuracy_selected.iter().filter(|s| **s).count();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_start(app) && n > 0, egui::Button::new(RichText::new("Run accuracy test").strong()))
            .clicked()
        {
            app.request_run(super::app::PendingRun::AccuracyTest);
        }
        // About 1.3 s per patch (settle + 200 ms integration + dark re-measure).
        let patches = n * 15 + app.tone_patches().len();
        ui.small(format!("{patches} patches, about {} s", patches * 13 / 10));
        if app.measured_gamut().is_none() {
            ui.small("(no native gamut measured yet)");
        }
    });

    if app.last_accuracy.is_empty() {
        return;
    }
    if std::mem::take(&mut app.show_accuracy) {
        ui.scroll_to_cursor(Some(egui::Align::TOP));
    }
    if app.accuracy_from_calibration {
        ui.label(RichText::new("Results of the calibration that just finished, measured through the new profile.").strong());
        ui.small("The calibration checks sRGB only. Run the test above to check the wider spaces too.");
        if app.last_accuracy_mode == Some(crate::platform::ColorMode::Sdr) {
            ui.small(
                "Auto Color Management is off here, so these are the colors color-managed apps show. The calibration report also lists what other apps show.",
            );
        }
    }
    if let Some(mode) = app.last_accuracy_mode {
        let how = if app.last_accuracy_converted { ", patches converted with the display's profile" } else { "" };
        ui.small(format!("Measured with: {}{how}. Calibration: {}.", mode.label(), app.calibration_label()));
    }
    if app.last_accuracy_mode == Some(crate::platform::ColorMode::Sdr) && !app.last_accuracy_converted {
        ui.colored_label(
            Color32::from_rgb(220, 140, 0),
            "These are the colors of apps without color management. A calibration's own result is for color-managed \
             apps, so it is usually better than this. To compare the two, tick \"Convert patches with the display's \
             profile\" and run the test again.",
        );
    }
    overview_table(app, ui);
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        for (i, r) in app.last_accuracy.iter().enumerate() {
            ui.selectable_value(&mut app.accuracy_view, i, r.space.short_name());
        }
    });
    let Some(result) = app.last_accuracy.get(app.accuracy_view).cloned() else { return };
    ui.columns(2, |cols| {
        accuracy_diagram(app, &result, &mut cols[0]);
        insight_list(&mut cols[1], &accuracy::summarize(&result));
    });
    patch_table(&result, ui);
    tone_section(app, ui);
}

/// The tone curves measured with the accuracy results, side by side.
fn tone_section(app: &App, ui: &mut Ui) {
    let Some(tone) = &app.last_tone else { return };
    let mut curves = vec![tone.clone()];
    // In HDR, ordinary apps have their own curve: the sRGB test's grays show it.
    if tone.kind == Kind::Hdr {
        curves.extend(app.last_accuracy.iter().find_map(ToneCurve::from_srgb_test));
    }
    ui.add_space(8.0);
    ui.separator();
    ui.heading("Tone curve: does each gray give the right amount of light?");
    ui.columns(2, |cols| {
        for (curve, col) in curves.iter().zip(cols.iter_mut()) {
            tone_chart::show(col, curve);
            insight_list(col, &[curve.summarize()]);
        }
    });

    ui.add_space(8.0);
    ui.separator();
    ui.heading("Gray tint: is each gray neutral?");
    ui.label(
        "A gray can have the right brightness and still look yellow, blue or pink. Where the three lines meet at \
         100%, it is neutral. A line above the others means the gray leans to that color, and one below means it \
         leans to the opposite: too little blue looks yellow, too little green magenta, too little red cyan.",
    );
    ui.columns(2, |cols| {
        for (curve, col) in curves.iter().zip(cols.iter_mut()) {
            if let Some(tint) = GrayTint::new(curve) {
                tint_chart::show(col, curve, &tint);
                insight_list(col, &[tint.summarize()]);
            }
        }
    });
}

/// One row per space: average and worst ΔE.
fn overview_table(app: &App, ui: &mut Ui) {
    egui::Grid::new("accuracy_overview").striped(true).show(ui, |ui| {
        for h in ["Space", "Average ΔE₀₀", "White-adapted", "Worst", "Most tinted gray", "Beyond panel"] {
            ui.strong(h);
        }
        ui.end_row();
        for r in &app.last_accuracy {
            let ok: Vec<&PatchResult> = r.patches.iter().filter(|p| p.reproducible).collect();
            let (mean, adapted) = accuracy::averages(r);
            let worst = ok.iter().max_by(|a, b| a.delta_e.total_cmp(&b.delta_e));
            ui.label(r.space.name());
            ui.label(RichText::new(format!("{mean:.2} ({})", accuracy::grade(mean))).color(de_color(mean)));
            ui.label(RichText::new(format!("{adapted:.2} ({})", accuracy::grade(adapted))).color(de_color(adapted)));
            ui.label(worst.map_or("—".into(), |w| format!("{} {:.2}", w.patch.name, w.delta_e)));
            tint_cell(r, ui);
            ui.label(format!("{}", r.patches.len() - ok.len()));
            ui.end_row();
        }
    });
}

fn tint_cell(result: &SpaceResult, ui: &mut Ui) {
    let Some(tint) = GrayTint::from_test(result) else {
        ui.label("—");
        return;
    };
    let worst = tint.most_tinted();
    let color = if worst.from_d65 <= HARD_TO_SEE {
        Color32::from_rgb(40, 160, 60)
    } else if worst.from_d65 < EASY_TO_SEE {
        Color32::from_rgb(220, 140, 0)
    } else {
        Color32::from_rgb(220, 60, 40)
    };
    ui.label(RichText::new(format!("{} {} (Δu′v′ {:.4})", tint.level(worst), worst.name(), worst.from_d65)).color(color));
}

fn de_color(delta_e: f64) -> Color32 {
    if delta_e < 2.0 {
        Color32::from_rgb(40, 160, 60)
    } else if delta_e < 5.0 {
        Color32::from_rgb(220, 140, 0)
    } else {
        Color32::from_rgb(220, 60, 40)
    }
}

fn swatch(p: &PatchResult) -> Color32 {
    let [r, g, b] = p.patch.color.preview_srgb8();
    Color32::from_rgb(r, g, b)
}

/// Targets (hollow) and measurements (filled) on the chromaticity diagram.
fn accuracy_diagram(app: &App, result: &SpaceResult, ui: &mut Ui) {
    let markers_of = |p: &PatchResult| {
        let marker = |xy, hollow, color| Marker { xy, label: String::new(), hollow, color };
        let target = p.target_xy.map(|xy| marker(xy, true, Color32::BLACK));
        let measured = p.measured_xy.map(|xy| marker(xy, false, swatch(p)));
        [target, measured].into_iter().flatten()
    };
    // White comes first in the patches: draw it last, on top of the grays.
    let markers: Vec<Marker> = result.patches.iter().rev().flat_map(markers_of).collect();
    let near_white: Vec<Marker> = result.patches.iter().rev().filter(|p| p.patch.gray).flat_map(markers_of).collect();
    diagram::show(
        ui,
        &DiagramContent {
            locus: &app.explain.locus,
            observer: &app.explain.observer,
            spaces: &app.reference_spaces,
            native: app.last_accuracy_gamut,
            markers: &markers,
            near_white: &near_white,
        },
    );
    ui.small("Hollow: where the color should be. Filled: where it was measured. White and all grays share one target, D65: they differ only in brightness, which the tone curve below checks.");
}

fn patch_table(result: &SpaceResult, ui: &mut Ui) {
    ui.collapsing(format!("All {} patches", result.space.short_name()), |ui| {
        egui::Grid::new(("accuracy_patches", result.space.short_name())).striped(true).show(ui, |ui| {
            for h in ["", "Patch", "Requested", "Target xy", "Measured xy", "Y (of white)", "cd/m²", "ΔE₀₀", "adapted", ""] {
                ui.strong(h);
            }
            ui.end_row();
            for p in &result.patches {
                ui.label(RichText::new("■").color(swatch(p)));
                ui.label(p.patch.name);
                ui.label(p.patch.color.label());
                ui.label(fmt_xy(p.target_xy));
                ui.label(fmt_xy(p.measured_xy));
                ui.label(format!("{:.1}% (target {:.1}%)", p.measured_y * 100.0, p.target_y * 100.0));
                ui.label(fmt_nits(p.measured));
                ui.label(RichText::new(format!("{:.2}", p.delta_e)).color(if p.reproducible {
                    de_color(p.delta_e)
                } else {
                    Color32::GRAY
                }));
                ui.label(format!("{:.2}", p.delta_e_adapted));
                ui.label(if p.reproducible { "" } else { "beyond panel" });
                ui.end_row();
            }
        });
    });
}

fn fmt_xy(xy: Option<crate::color::xyz::Xy>) -> String {
    xy.map_or("—".into(), |xy| format!("{:.4}, {:.4}", xy.x, xy.y))
}

fn fmt_nits(xyz: Xyz) -> String {
    format!("{:.2}", xyz.y)
}
