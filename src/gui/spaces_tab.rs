//! The Color spaces tab: an orbitable 3D view of the visible colors and
//! display gamuts in XYZ, xyY, CIE RGB, cone and Bradford coordinates, with
//! a morph between spaces and a chromatic adaptation slider.

use egui::{Align2, Color32, FontId, RichText, Sense, Shape, Stroke, Ui, Vec2};

use crate::color::adaptation::{Coordinates, Method};
use crate::color::observer::Observer;
use crate::color::rgb_space::RgbSpace;
use crate::color::temperature::{D50, D65, E, ILLUMINANT_A, daylight_xy};
use crate::color::xyz::Xy;
use crate::explain::{color_source, spaces};

use super::app::App;
use super::space_scene::{self, Camera, Gamut, Projector, SceneOptions};

/// The white the viewer is adapted to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewer {
    E,
    D65,
    D50,
    A,
    Daylight,
}

impl Viewer {
    const ALL: [Viewer; 5] = [Viewer::E, Viewer::D65, Viewer::D50, Viewer::A, Viewer::Daylight];

    fn label(self) -> &'static str {
        match self {
            Viewer::E => "E, equal energy (reference)",
            Viewer::D65 => "D65 daylight (sRGB white)",
            Viewer::D50 => "D50 daylight (ICC reference)",
            Viewer::A => "A, incandescent bulb",
            Viewer::Daylight => "Daylight at any temperature",
        }
    }

    fn white(self, daylight_k: f64) -> Xy {
        match self {
            Viewer::E => E,
            Viewer::D65 => D65,
            Viewer::D50 => D50,
            Viewer::A => ILLUMINANT_A,
            Viewer::Daylight => daylight_xy(daylight_k),
        }
    }
}

/// The tab's settings, kept between frames.
pub struct SpacesState {
    pub coordinates: Coordinates,
    pub morph: f64,
    pub show_locus: bool,
    pub show_srgb: bool,
    pub show_p3: bool,
    pub show_rec2020: bool,
    pub show_panel: bool,
    pub show_cie_rgb: bool,
    pub show_xyz: bool,
    pub method: Method,
    pub viewer: Viewer,
    /// Color temperature for `Viewer::Daylight`.
    pub daylight_k: f64,
    pub camera: Camera,
}

impl Default for SpacesState {
    fn default() -> SpacesState {
        SpacesState {
            coordinates: Coordinates::Xyz,
            morph: 1.0,
            show_locus: true,
            show_srgb: true,
            show_p3: false,
            show_rec2020: false,
            show_panel: true,
            show_cie_rgb: false,
            show_xyz: false,
            method: Method::Bradford,
            viewer: Viewer::E,
            daylight_k: 6504.0,
            camera: Camera::default(),
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let panel_space = app
        .last_check
        .as_ref()
        .and_then(color_source::measured)
        .map(|d| d.space);
    let state = &mut app.spaces;

    egui::Panel::left("spaces_controls").default_size(330.0).show(ui, |ui| {
        egui::ScrollArea::vertical().show(ui, |ui| controls(ui, state, panel_space.is_some()));
    });
    egui::CentralPanel::default().show(ui, |ui| view(ui, state, panel_space));
}

fn controls(ui: &mut Ui, s: &mut SpacesState, have_panel: bool) {
    ui.heading("Coordinates");
    for c in Coordinates::ALL {
        ui.radio_value(&mut s.coordinates, c, c.label());
    }
    ui.add(egui::Slider::new(&mut s.morph, 0.0..=1.0).text("from XYZ → chosen"));
    ui.label(RichText::new(spaces::coordinates(s.coordinates)).small());

    ui.separator();
    ui.heading("Show");
    ui.checkbox(&mut s.show_locus, "Spectrum (single wavelengths)");
    ui.checkbox(&mut s.show_srgb, "sRGB gamut");
    ui.checkbox(&mut s.show_p3, "Display P3 gamut");
    ui.checkbox(&mut s.show_rec2020, "Rec.2020 gamut");
    ui.add_enabled(have_panel, egui::Checkbox::new(&mut s.show_panel, "Your panel (last Display check)"))
        .on_disabled_hover_text("Run a Display check to add your panel's measured gamut.");
    ui.checkbox(&mut s.show_cie_rgb, "CIE 1931 RGB primaries (700 / 546.1 / 435.8 nm)")
        .on_hover_text(
            "The three real lamps of the 1931 matching experiments. Each primary is a pure \
             wavelength, so the corners sit on the spectrum curve, but the box still misses the \
             cyan-greens: those are the colors that needed negative red.",
        );
    ui.checkbox(&mut s.show_xyz, "XYZ primaries (one unit of X, Y, Z)").on_hover_text(
        "X, Y and Z as if they were lamps. No real light can be pure X or pure Z (they are \
         'imaginary'), but the box they span holds every visible color: that is why the CIE \
         chose them.",
    );

    ui.separator();
    ui.heading("Chromatic adaptation");
    ui.label(
        "Pick the white the viewer is adapted to. Every light is redrawn as the light an eye \
         adapted to equal-energy white (E) would need to see the same color. Adapted to E, \
         nothing moves; adapted to anything else, the viewer's white lands on E (it looks \
         neutral to them) and every other color moves with it.",
    );
    for v in Viewer::ALL {
        ui.radio_value(&mut s.viewer, v, v.label());
    }
    if s.viewer == Viewer::Daylight {
        ui.add(egui::Slider::new(&mut s.daylight_k, 4000.0..=25000.0).logarithmic(true).suffix(" K"));
    }
    egui::ComboBox::from_id_salt("adapt_method")
        .selected_text(s.method.label())
        .show_ui(ui, |ui| {
            for m in Method::ALL {
                ui.selectable_value(&mut s.method, m, m.label());
            }
        });
    ui.label(RichText::new(spaces::method(s.method)).small());
    let white = s.viewer.white(s.daylight_k).to_xyz(1.0);
    let gains = s.method.gains(white);
    ui.label(RichText::new("The eye's gain on each channel, relative to E:").small());
    egui::Grid::new("adapt_gains").show(ui, |ui| {
        for name in s.method.channels() {
            ui.monospace(name);
        }
        ui.end_row();
        for g in gains {
            ui.monospace(format!("{g:.3}"));
        }
        ui.end_row();
    });
    let m = s.method.matrix(white, E.to_xyz(1.0));
    ui.label(RichText::new("The same thing as one XYZ matrix:").small());
    egui::Grid::new("adapt_matrix").show(ui, |ui| {
        for row in m.0 {
            for v in row {
                ui.monospace(format!("{v:+.4}"));
            }
            ui.end_row();
        }
    });

    ui.separator();
    ui.label(RichText::new("Drag to rotate, scroll to zoom.").small());
    ui.horizontal(|ui| {
        if ui.button("Reset view").clicked() {
            s.camera = Camera::default();
        }
        if ui
            .button("View from above")
            .on_hover_text("Look straight down the luminance axis. In xyY this is the x, y chromaticity diagram.")
            .clicked()
        {
            s.camera = Camera::top();
        }
    });
}

fn view(ui: &mut Ui, s: &mut SpacesState, panel_space: Option<RgbSpace>) {
    let size = ui.available_size();
    let (response, painter) = ui.allocate_painter(size, Sense::drag());
    if response.dragged() {
        let d = response.drag_delta();
        s.camera.yaw -= d.x * 0.01;
        let limit = std::f32::consts::FRAC_PI_2;
        s.camera.pitch = (s.camera.pitch + d.y * 0.01).clamp(-limit, limit);
    }
    if response.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            s.camera.zoom = (s.camera.zoom * (1.0 + scroll * 0.002)).clamp(0.2, 10.0);
        }
    }

    let mut gamuts = Vec::new();
    if s.show_srgb {
        gamuts.push(Gamut { own_colors: true, ..Gamut::of(&RgbSpace::srgb(), Color32::from_gray(230)) });
    }
    if s.show_p3 {
        gamuts.push(Gamut::of(&RgbSpace::display_p3(), Color32::from_rgb(240, 120, 60)));
    }
    if s.show_rec2020 {
        gamuts.push(Gamut::of(&RgbSpace::rec2020(), Color32::from_rgb(90, 140, 255)));
    }
    if s.show_panel
        && let Some(space) = panel_space
    {
        gamuts.push(Gamut::of(&space, Color32::from_rgb(90, 220, 140)));
    }
    if s.show_cie_rgb {
        gamuts.push(Gamut::cie_rgb(Color32::from_rgb(255, 230, 90)));
    }
    if s.show_xyz {
        gamuts.push(Gamut::xyz(Color32::from_rgb(200, 200, 255)));
    }
    let options = SceneOptions {
        coordinates: s.coordinates,
        morph: s.morph,
        show_locus: s.show_locus,
        gamuts,
        method: s.method,
        viewer_white: Some(s.viewer.white(s.daylight_k)),
    };
    let scene = space_scene::build(&options, &Observer::cie1931());

    let placed = |p: [f64; 3]| space_scene::place(&options, p);
    let all = scene
        .lines
        .iter()
        .flat_map(|l| l.points.iter().copied())
        .chain(scene.markers.iter().map(|m| m.xyz))
        .map(placed)
        .chain(std::iter::once([0.0; 3]));
    let proj = Projector::fit(all, s.camera, response.rect);

    // Axes of the plotted space, from its origin.
    let weak = ui.visuals().weak_text_color();
    let names = if s.morph < 0.5 { Coordinates::Xyz.axes() } else { s.coordinates.axes() };
    for (i, name) in names.iter().enumerate() {
        let mut end = [0.0; 3];
        end[i] = 1.0;
        // a* and b* run both ways: green to red, blue to yellow.
        let mut start = [0.0; 3];
        if s.morph >= 0.5 && s.coordinates.has_opposing_axes() && i != 1 {
            start[i] = -1.0;
        }
        let (a, b) = (proj.project(start), proj.project(end));
        painter.line_segment([a, b], Stroke::new(1.0, weak));
        painter.text(b, Align2::LEFT_BOTTOM, *name, FontId::proportional(14.0), weak);
    }

    for line in &scene.lines {
        let pts: Vec<_> = line.points.iter().map(|p| proj.project(placed(*p))).collect();
        painter.add(Shape::line(pts, Stroke::new(line.width, line.color)));
    }
    for m in &scene.markers {
        let p = proj.project(placed(m.xyz));
        painter.circle_filled(p, 3.5, m.color);
        let (offset, align) = if m.label_left {
            (Vec2::new(-5.0, -2.0), Align2::RIGHT_BOTTOM)
        } else {
            (Vec2::new(5.0, -2.0), Align2::LEFT_BOTTOM)
        };
        painter.text(p + offset, align, &m.label, FontId::proportional(11.0), m.color);
    }
    let legend = format!(
        "{}  ·  morph {:.0}%  ·  viewer adapted to {} ({})",
        if s.morph == 0.0 { "XYZ" } else { s.coordinates.label() },
        s.morph * 100.0,
        if s.viewer == Viewer::Daylight { format!("daylight {:.0} K", s.daylight_k) } else { s.viewer.label().to_owned() },
        s.method.label()
    );
    painter.text(
        response.rect.left_top() + Vec2::new(8.0, 8.0),
        Align2::LEFT_TOP,
        legend,
        FontId::proportional(13.0),
        weak,
    );
}
