//! What the Color spaces tab draws: 3D geometry in XYZ, and the camera that
//! turns it into screen positions. No egui widgets here, only data.
//!
//! Everything is built in XYZ (Y = 1 for white), then each point is placed
//! in the chosen coordinate system, blended with its XYZ position by the
//! morph slider so you can watch one space turn into another.

use egui::{Color32, Pos2, Rect};

use crate::color::adaptation::{CIE_RGB, Coordinates, Method};
use crate::color::matrix::Mat3;
use crate::color::observer::Observer;
use crate::color::rgb_space::RgbSpace;
use crate::color::temperature::{D50, D65, E};
use crate::color::xyz::Xy;

/// A polyline in XYZ.
pub struct Line {
    pub points: Vec<[f64; 3]>,
    pub color: Color32,
    pub width: f32,
}

/// A labelled point in XYZ.
pub struct Marker {
    pub xyz: [f64; 3],
    pub label: String,
    pub color: Color32,
    /// Put the label left of the point (to keep two nearby labels apart).
    pub label_left: bool,
}

/// What to include and how to transform it.
pub struct SceneOptions {
    pub coordinates: Coordinates,
    /// 0 = plain XYZ, 1 = fully in `coordinates`.
    pub morph: f64,
    pub show_locus: bool,
    /// Gamut solids to draw.
    pub gamuts: Vec<Gamut>,
    pub method: Method,
    /// The white the viewer is adapted to. Every light is redrawn as the
    /// light an eye adapted to equal-energy white (E) would need to see the
    /// same color. `None` or E: nothing moves.
    pub viewer_white: Option<Xy>,
}

/// An RGB cube to draw: where its corners land in XYZ, and how to color it.
pub struct Gamut {
    pub rgb_to_xyz: Mat3,
    pub color: Color32,
    /// Draw each edge in the colors it runs through, instead of `color`.
    pub own_colors: bool,
}

impl Gamut {
    pub fn of(space: &RgbSpace, color: Color32) -> Gamut {
        Gamut { rgb_to_xyz: space.rgb_to_xyz(), color, own_colors: false }
    }

    /// The primaries of the 1931 experiments: 700, 546.1 and 435.8 nm,
    /// scaled so equal amounts give equal-energy white at Y = 1.
    pub fn cie_rgb(color: Color32) -> Gamut {
        Gamut { rgb_to_xyz: CIE_RGB.inverse().expect("invertible"), color, own_colors: false }
    }

    /// X, Y and Z themselves as primaries: one unit of each.
    pub fn xyz(color: Color32) -> Gamut {
        Gamut { rgb_to_xyz: Mat3::IDENTITY, color, own_colors: false }
    }
}

pub struct Scene {
    pub lines: Vec<Line>,
    pub markers: Vec<Marker>,
}

/// The display color of an XYZ value: sRGB, brightened to full scale and
/// clipped, so out-of-gamut colors show their nearest sRGB hue.
pub fn swatch(xyz: [f64; 3]) -> Color32 {
    let srgb = RgbSpace::srgb();
    let lin = srgb.xyz_to_rgb().apply(xyz).map(|v| v.max(0.0));
    let peak = lin.iter().cloned().fold(0.0, f64::max).max(1e-12);
    let [r, g, b] = lin.map(|v| (srgb.transfer.encode(v / peak) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

fn lerp3(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// The 12 edges of an RGB cube, each split into steps so curved mappings
/// (xyY) bend smoothly.
fn cube_edges(to_xyz: &Mat3) -> Vec<Vec<[f64; 3]>> {
    let corners = |i: usize| [(i >> 2 & 1) as f64, (i >> 1 & 1) as f64, (i & 1) as f64];
    let mut edges = Vec::new();
    for a in 0..8 {
        for bit in [1, 2, 4] {
            let b = a | bit;
            if b == a {
                continue;
            }
            let (ca, cb) = (corners(a), corners(b));
            // Start a hair above black, which has no chromaticity: in xyY
            // each edge from black then rises from its own color.
            let first = if a == 0 { 1e-4 } else { 0.0 };
            edges.push(
                (0..=16)
                    .map(|i| to_xyz.apply(lerp3(ca, cb, (f64::from(i) / 16.0).max(first))))
                    .collect(),
            );
        }
    }
    edges
}

pub fn build(options: &SceneOptions, observer: &Observer) -> Scene {
    let mut lines = Vec::new();
    let mut markers = Vec::new();

    // Adaptation as one matrix from the viewer's white to E. It applies to
    // every color alike: the spectrum, the gamuts and the whites.
    let white = options.viewer_white.unwrap_or(E);
    let matrix = options.method.matrix(white.to_xyz(1.0), E.to_xyz(1.0));
    let adapt = |v: [f64; 3]| matrix.apply(v);
    let adapting = (white.x - E.x).abs() > 1e-6 || (white.y - E.y).abs() > 1e-6;

    if options.show_locus {
        // Monochromatic light of equal power, wavelength by wavelength: the
        // color matching functions as a curve. Every visible color is a
        // positive mix of these, so the rays from black through this curve
        // bound everything the eye can see.
        let at = |nm: f64| [observer.x.value_at(nm), observer.y.value_at(nm), observer.z.value_at(nm)];
        let nms: Vec<f64> = (380..=700).step_by(2).map(f64::from).collect();
        for pair in nms.windows(2) {
            let (a, b) = (at(pair[0]), at(pair[1]));
            if adapting {
                lines.push(Line { points: vec![a, b], color: swatch(a).gamma_multiply(0.25), width: 1.0 });
            }
            lines.push(Line { points: vec![adapt(a), adapt(b)], color: swatch(a), width: 2.5 });
        }
        for nm in (400..=680).step_by(20) {
            let p = at(f64::from(nm));
            // Enough points for the ray to bend where the mapping does (xyY, Lab).
            let ray = (0..=16)
                .map(|i| adapt(p.map(|v| v * (f64::from(i) / 16.0).max(1e-4))))
                .collect();
            lines.push(Line { points: ray, color: swatch(p).gamma_multiply(0.35), width: 1.0 });
            markers.push(Marker { xyz: adapt(p), label: format!("{nm}"), color: swatch(p), label_left: false });
        }
        // The purples: mixes of the two ends of the spectrum.
        let purple: Vec<[f64; 3]> =
            (0..=16).map(|i| adapt(lerp3(at(380.0), at(700.0), f64::from(i) / 16.0))).collect();
        lines.push(Line { points: purple, color: Color32::from_rgb(170, 60, 200), width: 1.5 });
    }

    for gamut in &options.gamuts {
        let color = &gamut.color;
        // While adapting, keep a faint copy where the gamut started.
        if adapting {
            for edge in cube_edges(&gamut.rgb_to_xyz) {
                lines.push(Line { points: edge, color: color.gamma_multiply(0.25), width: 1.0 });
            }
        }
        // Edges in their own colors (black to red, red to yellow, ...), or
        // in one tint so several gamuts can be told apart.
        let own_colors = gamut.own_colors;
        for edge in cube_edges(&gamut.rgb_to_xyz) {
            for pair in edge.windows(2) {
                let c = if own_colors { swatch(pair[1]) } else { *color };
                lines.push(Line { points: vec![adapt(pair[0]), adapt(pair[1])], color: c, width: 1.6 });
            }
        }
    }
    let whites = [
        (D65, "D65", Color32::WHITE, false),
        (D50, "D50", Color32::from_rgb(255, 214, 160), true),
        (E, "E (equal energy)", Color32::from_rgb(200, 200, 200), false),
    ];
    let mut white_markers: Vec<Marker> = whites
        .into_iter()
        .map(|(xy, name, color, label_left)| Marker {
            xyz: adapt(xy.to_xyz(1.0).to_array()),
            label: name.into(),
            color,
            label_left,
        })
        .collect();
    if adapting {
        // The viewer's own white lands on E: it looks neutral to them.
        white_markers.push(Marker {
            xyz: adapt(white.to_xyz(1.0).to_array()),
            label: "viewer's white, looks neutral".into(),
            color: Color32::from_rgb(120, 230, 255),
            label_left: false,
        });
    }
    // Whites that land on the same spot share one marker and one label.
    for m in white_markers {
        let same = |o: &Marker| (0..3).all(|i| (o.xyz[i] - m.xyz[i]).abs() < 1e-6);
        match markers.iter_mut().find(|o| same(o)) {
            Some(o) => o.label = format!("{} = {}", o.label, m.label),
            None => markers.push(m),
        }
    }

    Scene { lines, markers }
}

/// Where a point is plotted: its XYZ position blended with its position in
/// the chosen coordinates.
pub fn place(options: &SceneOptions, xyz: [f64; 3]) -> [f64; 3] {
    // Everything is already redrawn for an eye adapted to E, so E is Lab's
    // white: the viewer's own white is neutral, a* = b* = 0.
    let white = match options.coordinates {
        Coordinates::Lab => [E.x, E.y],
        _ => [D65.x, D65.y],
    };
    let target = options.coordinates.from_xyz(xyz, white);
    lerp3(xyz, target, options.morph)
}

/// An orbiting camera looking at a point.
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    /// Rotation around the vertical (second) axis, radians.
    pub yaw: f32,
    /// Tilt, radians.
    pub pitch: f32,
    /// Extra magnification on top of the automatic fit.
    pub zoom: f32,
}

impl Camera {
    /// Straight down the luminance axis.
    pub fn top() -> Camera {
        Camera { yaw: 0.0, pitch: std::f32::consts::FRAC_PI_2, zoom: 1.0 }
    }
}

impl Default for Camera {
    fn default() -> Camera {
        Camera { yaw: -0.8, pitch: 0.45, zoom: 1.0 }
    }
}

/// Turns plotted coordinates into screen positions. The second axis (Y,
/// luminance, in most spaces) points up; seen from straight above, the
/// first axis runs right and the third runs up the screen.
pub struct Projector {
    center: [f64; 3],
    scale: f32,
    camera: Camera,
    rect: Rect,
}

impl Projector {
    /// Fit `points` into `rect`.
    pub fn fit(points: impl Iterator<Item = [f64; 3]>, camera: Camera, rect: Rect) -> Projector {
        let (mut lo, mut hi) = ([f64::MAX; 3], [f64::MIN; 3]);
        for p in points {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        if lo[0] > hi[0] {
            (lo, hi) = ([0.0; 3], [1.0; 3]);
        }
        let center = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
        let radius = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt() / 2.0;
        let scale = rect.width().min(rect.height()) / 2.0 / radius.max(1e-6) as f32 * camera.zoom * 0.95;
        Projector { center, scale, camera, rect }
    }

    pub fn project(&self, p: [f64; 3]) -> Pos2 {
        let (x, y, z) = (
            (p[0] - self.center[0]) as f32,
            (p[1] - self.center[1]) as f32,
            // The third axis points away from the viewer, so looking down
            // from above shows the first axis to the right and the third
            // up: in xyY that is the familiar x, y chromaticity diagram.
            -(p[2] - self.center[2]) as f32,
        );
        // Yaw around the up axis, then pitch around the screen's x axis.
        let (sy, cy) = self.camera.yaw.sin_cos();
        let (x1, z1) = (x * cy - z * sy, x * sy + z * cy);
        let (sp, cp) = self.camera.pitch.sin_cos();
        let y1 = y * cp - z1 * sp;
        self.rect.center() + egui::vec2(x1 * self.scale, -y1 * self.scale)
    }
}

/// Chromaticity of a plotted xyY point, for tooltips.
pub fn xy_of(xyz: [f64; 3]) -> Option<Xy> {
    let sum = xyz[0] + xyz[1] + xyz[2];
    (sum.abs() > 1e-9).then(|| Xy::new(xyz[0] / sum, xyz[1] / sum))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(coordinates: Coordinates, morph: f64) -> SceneOptions {
        SceneOptions {
            coordinates,
            morph,
            show_locus: true,
            gamuts: vec![Gamut::of(&RgbSpace::srgb(), Color32::WHITE)],
            method: Method::Bradford,
            viewer_white: None,
        }
    }

    #[test]
    fn morph_zero_is_plain_xyz() {
        let o = options(Coordinates::Bradford, 0.0);
        assert_eq!(place(&o, [0.2, 0.3, 0.4]), [0.2, 0.3, 0.4]);
    }

    #[test]
    fn scene_has_cube_edges_and_whites() {
        let s = build(&options(Coordinates::Xyz, 1.0), &Observer::cie1931());
        assert!(s.lines.len() > 12);
        assert!(s.markers.iter().any(|m| m.label.starts_with("D65")));
    }

    #[test]
    fn the_viewers_white_lands_on_equal_energy() {
        let mut o = options(Coordinates::Xyz, 1.0);
        o.viewer_white = Some(D50);
        let s = build(&o, &Observer::cie1931());
        let d50 = s.markers.iter().find(|m| m.label.contains("D50")).unwrap().xyz;
        let e = E.to_xyz(1.0).to_array();
        for i in 0..3 {
            assert!((d50[i] - e[i]).abs() < 1e-9);
        }
    }
}
