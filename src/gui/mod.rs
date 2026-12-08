//! Desktop user interface (egui / eframe).
//!
//! * [`worker`] — background thread owning the instrument.
//! * [`app`] — application state, event handling and the top bar.
//! * [`probe_tab`], [`check_tab`], [`sensor_tab`], [`learn_tab`] — one module per tab.
//! * [`diagram`] — the chromaticity diagram widget.
//! * [`patch`] — the separate solid-color patch window.

pub mod app;
pub mod check_tab;
pub mod diagram;
pub mod learn_tab;
pub mod patch;
pub mod probe_tab;
pub mod screenshot;
pub mod sensor_tab;
pub mod worker;

/// Open the main window and run until it is closed.
pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("colorprobe")
            .with_inner_size([1250.0, 850.0]),
        // Dithering adds ±½ code value of noise to smooth gradients. We want
        // the patch to be exactly the requested RGB value, so turn it off.
        dithering: false,
        ..Default::default()
    };
    eframe::run_native("colorprobe", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
