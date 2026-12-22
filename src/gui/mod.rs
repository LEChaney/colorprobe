//! Desktop user interface (egui / eframe).
//!
//! * [`worker`] — background thread owning the instrument.
//! * [`app`] — application state, event handling and the top bar.
//! * [`probe_tab`], [`check_tab`], [`ambient_tab`], [`sensor_tab`], [`learn_tab`] — one module per tab.
//! * [`diagram`] — the chromaticity diagram widget.
//! * [`tone_chart`] — the tone curve chart widget.
//! * [`tint_chart`] — the gray tint (RGB balance) chart widget.
//! * [`match_figure`] — the Learn tab's figures on choosing a correction.
//! * [`patch`] — controls the solid-color patch window from the app.
//! * [`patch_window`] — the patch window process itself (8-bit or scRGB output).
//! * [`patch_protocol`] — the text messages between the two.

pub mod ambient_tab;
pub mod app;
pub mod check_tab;
pub mod corrections;
pub mod diagram;
pub mod learn_tab;
pub mod dpi_drag;
pub mod match_figure;
pub mod patch;
pub mod patch_protocol;
pub mod patch_window;
pub mod probe_tab;
pub mod screenshot;
pub mod sensor_tab;
pub mod space_scene;
pub mod spaces_tab;
pub mod tint_chart;
pub mod tone_chart;
pub mod web_tab;
pub mod worker;

/// Open the main window and run until it is closed.
pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("colorprobe")
            .with_inner_size([1250.0, 850.0]),
        // Dithering adds ±½ code value of noise to smooth gradients. Keep the
        // color swatches in the UI exact.
        dithering: false,
        ..Default::default()
    };
    eframe::run_native("colorprobe", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
