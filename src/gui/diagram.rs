//! The CIE 1931 xy chromaticity diagram ("horseshoe"), drawn with egui's painter.

use egui::{Align2, Color32, FontId, Mesh, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

use crate::color::gamut::Triangle;
use crate::color::locus::LocusPoint;
use crate::color::observer::Observer;
use crate::color::rgb_space::RgbSpace;
use crate::color::temperature::{self, D65};
use crate::color::xyz::Xy;

/// A marker to draw on the diagram.
pub struct Marker {
    pub xy: Xy,
    pub label: String,
    /// Hollow markers are targets ("where it should be"); filled ones are measurements.
    pub hollow: bool,
    pub color: Color32,
}

/// Everything the diagram shows.
pub struct DiagramContent<'a> {
    pub locus: &'a [LocusPoint],
    pub observer: &'a Observer,
    pub spaces: &'a [(RgbSpace, Color32)],
    /// A measured display gamut, if any.
    pub native: Option<(Triangle, &'a str)>,
    pub markers: &'a [Marker],
}

/// Visible region of the xy plane.
const X_RANGE: (f32, f32) = (0.0, 0.8);
const Y_RANGE: (f32, f32) = (0.0, 0.9);

/// Maps xy coordinates to screen positions inside `rect`.
struct Mapping {
    rect: Rect,
}

impl Mapping {
    fn to_screen(&self, xy: Xy) -> Pos2 {
        let fx = (xy.x as f32 - X_RANGE.0) / (X_RANGE.1 - X_RANGE.0);
        let fy = (xy.y as f32 - Y_RANGE.0) / (Y_RANGE.1 - Y_RANGE.0);
        Pos2::new(
            self.rect.left() + fx * self.rect.width(),
            self.rect.bottom() - fy * self.rect.height(),
        )
    }

    fn to_xy(&self, pos: Pos2) -> Xy {
        let fx = (pos.x - self.rect.left()) / self.rect.width();
        let fy = (self.rect.bottom() - pos.y) / self.rect.height();
        Xy::new(
            f64::from(X_RANGE.0 + fx * (X_RANGE.1 - X_RANGE.0)),
            f64::from(Y_RANGE.0 + fy * (Y_RANGE.1 - Y_RANGE.0)),
        )
    }
}

/// An approximate on-screen color for a chromaticity, for the fill only.
/// Out-of-sRGB colors are desaturated toward white until they fit.
fn display_color(xy: Xy) -> Color32 {
    let srgb = RgbSpace::srgb();
    let mut rgb = srgb.xyz_to_rgb().apply(xy.to_xyz(1.0).to_array());
    let min = rgb.iter().cloned().fold(f64::MAX, f64::min);
    if min < 0.0 {
        rgb = rgb.map(|c| c - min);
    }
    let max = rgb.iter().cloned().fold(0.0, f64::max).max(1e-9);
    let [r, g, b] = rgb.map(|c| (srgb.transfer.encode(c / max) * 255.0).round() as u8);
    Color32::from_rgb(r, g, b)
}

/// Draw the diagram, filling the available width (square-ish aspect).
pub fn show(ui: &mut Ui, content: &DiagramContent<'_>) {
    let width = ui.available_width().min(560.0);
    let size = Vec2::new(width, width * (Y_RANGE.1 - Y_RANGE.0) / (X_RANGE.1 - X_RANGE.0));
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let map = Mapping {
        rect: response.rect.shrink(18.0),
    };
    let text_color = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let small = FontId::proportional(11.0);

    // Grid.
    for i in 0..=8 {
        let v = f64::from(i) * 0.1;
        let a = map.to_screen(Xy::new(v, 0.0));
        let b = map.to_screen(Xy::new(v, 0.9));
        painter.line_segment([a, b], Stroke::new(0.5, weak.gamma_multiply(0.3)));
        painter.text(a + Vec2::new(0.0, 2.0), Align2::CENTER_TOP, format!("{v:.1}"), small.clone(), weak);
    }
    for i in 0..=9 {
        let v = f64::from(i) * 0.1;
        let a = map.to_screen(Xy::new(0.0, v));
        let b = map.to_screen(Xy::new(0.8, v));
        painter.line_segment([a, b], Stroke::new(0.5, weak.gamma_multiply(0.3)));
        painter.text(a - Vec2::new(3.0, 0.0), Align2::RIGHT_CENTER, format!("{v:.1}"), small.clone(), weak);
    }

    // Horseshoe fill: a fan of triangles from the white point to the locus,
    // subdivided into rings so the vertex colors blend smoothly.
    let mut outline: Vec<Xy> = content.locus.iter().map(|p| p.xy).collect();
    if let Some(first) = outline.first().copied() {
        outline.push(first); // close along the line of purples
    }
    let mut mesh = Mesh::default();
    const RINGS: u32 = 6;
    for edge in outline.windows(2) {
        let base = mesh.vertices.len() as u32;
        for ring in 0..=RINGS {
            let t = f64::from(ring) / f64::from(RINGS);
            for p in [edge[0], edge[1]] {
                let q = Xy::new(D65.x + (p.x - D65.x) * t, D65.y + (p.y - D65.y) * t);
                mesh.colored_vertex(map.to_screen(q), display_color(q).gamma_multiply(0.85));
            }
        }
        for ring in 0..RINGS {
            let i = base + ring * 2;
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i + 1, i + 3, i + 2);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.add(Shape::closed_line(
        outline.iter().map(|&p| map.to_screen(p)).collect(),
        Stroke::new(1.0, text_color.gamma_multiply(0.6)),
    ));

    // Wavelength labels.
    for p in content.locus.iter().filter(|p| {
        let nm = p.nm as i32;
        [460, 480, 500, 520, 540, 560, 580, 600, 620, 700].contains(&nm)
    }) {
        // Push the label outward from the white point.
        let dir = Vec2::new((p.xy.x - D65.x) as f32, -(p.xy.y - D65.y) as f32).normalized();
        let pos = map.to_screen(p.xy);
        painter.circle_filled(pos, 2.0, text_color);
        painter.text(pos + dir * 12.0, Align2::CENTER_CENTER, format!("{}", p.nm), small.clone(), text_color);
    }

    // Planckian locus (dashed).
    let planck: Vec<Pos2> = (0..=40)
        .map(|i| 1500.0 * (20000.0f64 / 1500.0).powf(f64::from(i) / 40.0))
        .map(|k| map.to_screen(temperature::planckian_xy(content.observer, k)))
        .collect();
    painter.extend(Shape::dashed_line(&planck, Stroke::new(1.0, Color32::from_gray(40)), 4.0, 3.0));

    // Reference color spaces.
    for (space, color) in content.spaces {
        let pts = [space.red, space.green, space.blue].map(|p| map.to_screen(p)).to_vec();
        painter.add(Shape::closed_line(pts, Stroke::new(1.5, *color)));
        let label_pos = map.to_screen(space.green) + Vec2::new(4.0, -2.0);
        painter.text(label_pos, Align2::LEFT_BOTTOM, space.name, small.clone(), *color);
    }

    // Measured native gamut.
    if let Some((tri, label)) = content.native {
        let pts = tri.vertices().map(|p| map.to_screen(p)).to_vec();
        painter.add(Shape::closed_line(pts, Stroke::new(2.5, Color32::WHITE)));
        painter.add(Shape::closed_line(
            tri.vertices().map(|p| map.to_screen(p)).to_vec(),
            Stroke::new(1.0, Color32::BLACK),
        ));
        painter.text(map.to_screen(tri.red) + Vec2::new(6.0, 0.0), Align2::LEFT_CENTER, label, small.clone(), text_color);
    }

    // D65 cross.
    let w = map.to_screen(D65);
    let cross = Stroke::new(1.5, Color32::BLACK);
    painter.line_segment([w - Vec2::new(5.0, 0.0), w + Vec2::new(5.0, 0.0)], cross);
    painter.line_segment([w - Vec2::new(0.0, 5.0), w + Vec2::new(0.0, 5.0)], cross);
    painter.text(w + Vec2::new(6.0, 6.0), Align2::LEFT_TOP, "D65", small.clone(), Color32::BLACK);

    // Markers.
    for m in content.markers {
        let pos = map.to_screen(m.xy);
        if m.hollow {
            painter.circle_stroke(pos, 6.0, Stroke::new(2.0, m.color));
        } else {
            painter.circle_filled(pos, 5.0, m.color);
            painter.circle_stroke(pos, 5.0, Stroke::new(1.0, Color32::BLACK));
        }
        if !m.label.is_empty() {
            // Dark text on a light chip so the label reads on any fill color.
            let galley = painter.layout_no_wrap(m.label.clone(), small.clone(), Color32::BLACK);
            let at = pos + Vec2::new(8.0, -8.0 - galley.size().y);
            painter.rect_filled(Rect::from_min_size(at, galley.size()).expand(2.0), 3.0, Color32::from_white_alpha(210));
            painter.galley(at, galley, Color32::BLACK);
        }
    }

    // Hover readout: the xy under the mouse and whether sRGB contains it.
    if let Some(pos) = response.hover_pos() {
        let xy = map.to_xy(pos);
        let note = if RgbSpace::srgb().contains(xy) { "inside sRGB" } else { "outside sRGB" };
        painter.text(
            response.rect.right_top() + Vec2::new(-6.0, 4.0),
            Align2::RIGHT_TOP,
            format!("x {:.3}  y {:.3}  ({note})", xy.x, xy.y),
            small,
            text_color,
        );
    }
}
