//! The patch window: a separate, movable window filled with one solid color.
//!
//! Drag it onto any display and put the sensor on it. Double-click toggles
//! fullscreen. The RGB value is written to the screen as-is (no color
//! management), so what you measure is the display's native response to it.

use egui::{Color32, ViewportBuilder, ViewportCommand, ViewportId};

/// State of the patch window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patch {
    pub open: bool,
    pub rgb: [u8; 3],
    fullscreen: bool,
}

impl Default for Patch {
    fn default() -> Self {
        Self {
            open: false,
            rgb: [255, 255, 255],
            fullscreen: false,
        }
    }
}

/// Handy presets: label and value.
pub const PRESETS: &[(&str, [u8; 3])] = &[
    ("White", [255, 255, 255]),
    ("Red", [255, 0, 0]),
    ("Green", [0, 255, 0]),
    ("Blue", [0, 0, 255]),
    ("Cyan", [0, 255, 255]),
    ("Magenta", [255, 0, 255]),
    ("Yellow", [255, 255, 0]),
    ("Gray 75%", [191, 191, 191]),
    ("Gray 50%", [128, 128, 128]),
    ("Gray 25%", [64, 64, 64]),
    ("Gray 10%", [26, 26, 26]),
    ("Black", [0, 0, 0]),
];

impl Patch {
    /// Draw the patch window if it is open. Call once per frame.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        let [r, g, b] = self.rgb;
        let color = Color32::from_rgb(r, g, b);
        let mut close = false;
        let mut toggle_fullscreen = false;
        let mut escape = false;

        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("colorprobe-patch"),
            ViewportBuilder::default()
                .with_title(format!("colorprobe patch — RGB {r}, {g}, {b}"))
                .with_inner_size([420.0, 420.0]),
            |ui, _class| {
                let rect = ui.max_rect().expand(16.0);
                ui.painter().rect_filled(rect, 0.0, color);
                let response = ui.interact(rect, ui.scope_id().with("patch"), egui::Sense::click());
                if response.double_clicked() {
                    toggle_fullscreen = true;
                }
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    close = true;
                }
                escape = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
            },
        );

        // Escape leaves fullscreen first, and closes the window otherwise.
        if escape {
            if self.fullscreen {
                toggle_fullscreen = true;
            } else {
                close = true;
            }
        }
        if toggle_fullscreen {
            self.fullscreen = !self.fullscreen;
            ctx.send_viewport_cmd_to(
                ViewportId::from_hash_of("colorprobe-patch"),
                ViewportCommand::Fullscreen(self.fullscreen),
            );
        }
        if close {
            self.open = false;
            self.fullscreen = false;
        }
    }
}
