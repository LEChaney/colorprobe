//! The tone curve chart: light given for each gray level, with the deviation
//! from the target underneath on the same horizontal axis.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2};

use crate::explain::tone_curve::{Kind, ToneCurve, TonePoint};

/// Space for the axis numbers.
pub(super) const LEFT: f32 = 46.0;
pub(super) const BOTTOM: f32 = 18.0;
/// Space above each plot for its title.
pub(super) const TITLE: f32 = 18.0;
/// Space between the two plots, title included.
const GAP: f32 = 30.0;
const DEVIATION_HEIGHT: f32 = 110.0;
pub(super) const MAX_WIDTH: f32 = 560.0;
const DOT: f32 = 4.0;

/// Maps one quantity to a screen axis.
#[derive(Clone, Copy)]
pub(super) struct Axis {
    min: f64,
    max: f64,
    log: bool,
    from: f32,
    to: f32,
}

impl Axis {
    pub(super) fn at(&self, v: f64) -> f32 {
        let t = if self.log {
            (v.max(1e-9) / self.min).ln() / (self.max / self.min).ln()
        } else {
            (v - self.min) / (self.max - self.min)
        };
        self.from + (self.to - self.from) * t.clamp(0.0, 1.0) as f32
    }

    /// The value a fraction `t` of the way along.
    fn value(&self, t: f64) -> f64 {
        if self.log { self.min * (self.max / self.min).powf(t) } else { self.min + (self.max - self.min) * t }
    }
}

pub(super) struct Style {
    pub(super) text: Color32,
    pub(super) weak: Color32,
    dot: Color32,
    background: Color32,
    pub(super) font: FontId,
}

impl Style {
    pub(super) fn new(ui: &Ui) -> Style {
        Style {
            text: ui.visuals().text_color(),
            weak: ui.visuals().weak_text_color(),
            dot: if ui.visuals().dark_mode { Color32::from_rgb(57, 135, 229) } else { Color32::from_rgb(42, 120, 214) },
            background: ui.visuals().panel_fill,
            font: FontId::proportional(11.0),
        }
    }

    fn grid(&self) -> Stroke {
        Stroke::new(0.5, self.weak.gamma_multiply(0.4))
    }

    pub(super) fn target(&self) -> Stroke {
        Stroke::new(2.0, self.weak)
    }

    fn alternative(&self) -> Stroke {
        Stroke::new(1.0, self.weak)
    }
}

/// Draw the chart with its legend, verdict-free: see [`ToneCurve::summarize`].
pub fn show(ui: &mut Ui, curve: &ToneCurve) {
    let style = Style::new(ui);
    ui.label(RichText::new(curve.title()).strong());
    legend(ui, curve, &style);

    let width = ui.available_width().min(MAX_WIDTH);
    let main_height = (width - LEFT) * 0.6;
    let size = Vec2::new(width, TITLE + main_height + GAP + DEVIATION_HEIGHT + BOTTOM);
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    // A justified layout may hand out a wider area than asked for.
    let area = Rect::from_min_size(response.rect.min, size);
    let plot_left = area.left() + LEFT;
    let plot_right = area.right() - 10.0;
    let main = Rect::from_min_max(
        Pos2::new(plot_left, area.top() + TITLE),
        Pos2::new(plot_right, area.top() + TITLE + main_height),
    );
    let deviation = Rect::from_min_max(
        Pos2::new(plot_left, main.bottom() + GAP),
        Pos2::new(plot_right, main.bottom() + GAP + DEVIATION_HEIGHT),
    );

    let x = horizontal_axis(curve, main);
    draw_light(&painter, curve, main, x, &style);
    draw_deviation(&painter, curve, deviation, x, &style);

    ui.small(level_name(curve.kind));
    if curve.points.iter().any(|p| (p.ratio() - 1.0).abs() > deviation_reach(&curve.points)) {
        ui.small("Hollow dots lie beyond the lower plot's range. Hover for the numbers.");
    }

    if let Some(pos) = response.hover_pos().filter(|p| area.contains(*p))
        && let Some(point) =
            curve.points.iter().min_by(|a, b| (x.at(a.asked) - pos.x).abs().total_cmp(&(x.at(b.asked) - pos.x).abs()))
    {
        for rect in [main, deviation] {
            let px = x.at(point.asked);
            painter.line_segment([Pos2::new(px, rect.top()), Pos2::new(px, rect.bottom())], Stroke::new(1.0, style.weak));
        }
        response.on_hover_text_at_pointer(describe(curve.kind, point));
    }
    table(ui, curve);
}

/// What the horizontal axis shows.
pub(super) fn level_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Sdr(_) => "Signal (% of white's code)",
        Kind::Hdr => "Light asked for (cd/m²)",
    }
}

pub(super) fn horizontal_axis(curve: &ToneCurve, plot: Rect) -> Axis {
    let (min, max, log) = match curve.kind {
        Kind::Sdr(_) => (0.0, 1.0, false),
        Kind::Hdr => (hdr_range(curve).0, hdr_range(curve).1, true),
    };
    Axis { min, max, log, from: plot.left(), to: plot.right() }
}

/// Both axes of the HDR chart, a little beyond the levels measured.
fn hdr_range(curve: &ToneCurve) -> (f64, f64) {
    let asked = || curve.points.iter().map(|p| p.asked);
    let (min, max) = (asked().fold(f64::MAX, f64::min), asked().fold(0.0, f64::max));
    (min.clamp(1e-3, 1.0) * 0.8, max.max(10.0) * 1.25)
}

fn legend(ui: &mut Ui, curve: &ToneCurve, style: &Style) {
    ui.horizontal_wrapped(|ui| {
        let key = |ui: &mut Ui, text: &str, draw: &dyn Fn(&Painter, Rect)| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(20.0, 12.0), Sense::hover());
            draw(ui.painter(), rect);
            ui.small(text);
        };
        key(ui, "measured", &|p, r| {
            p.circle_filled(r.center(), DOT, style.dot);
        });
        key(ui, &format!("target: {}", curve.target_name()), &|p, r| {
            p.line_segment([r.left_center(), r.right_center()], style.target());
        });
        key(ui, &format!("for comparison: {}", curve.alternative().0), &|p, r| {
            p.extend(Shape::dashed_line(&[r.left_center(), r.right_center()], style.alternative(), 4.0, 3.0));
        });
    });
}

/// Light against signal.
fn draw_light(painter: &Painter, curve: &ToneCurve, plot: Rect, x: Axis, style: &Style) {
    let y = match curve.kind {
        Kind::Sdr(_) => Axis { min: 0.0, max: 1.0, log: false, from: plot.bottom(), to: plot.top() },
        Kind::Hdr => Axis { from: plot.bottom(), to: plot.top(), ..x },
    };
    let title = match curve.kind {
        Kind::Sdr(_) => "Light (% of white)",
        Kind::Hdr => "Light measured (cd/m²)",
    };
    heading(painter, plot, title, style);
    vertical_grid(painter, curve.kind, plot, x, style);
    for v in ticks(curve.kind, y) {
        horizontal_line(painter, plot, y.at(v), &tick_label(curve.kind, v), style);
    }
    let line = |f: &dyn Fn(f64) -> f64| -> Vec<Pos2> {
        (0..=80).map(|i| x.value(f64::from(i) / 80.0)).map(|v| Pos2::new(x.at(v), y.at(f(v)))).collect()
    };
    painter.extend(Shape::dashed_line(&line(&*curve.alternative().1), style.alternative(), 4.0, 3.0));
    painter.add(Shape::line(line(&|v| curve.target(v)), style.target()));
    for p in &curve.points {
        dot(painter, Pos2::new(x.at(p.asked), y.at(p.measured)), false, style.dot, style);
    }
}

/// Measured light as a percentage of the target, where small errors show.
fn draw_deviation(painter: &Painter, curve: &ToneCurve, plot: Rect, x: Axis, style: &Style) {
    let reach = deviation_reach(&curve.points);
    let y = Axis { min: 1.0 - reach, max: 1.0 + reach, log: false, from: plot.bottom(), to: plot.top() };
    heading(painter, plot, "Measured light as % of the target (100% is exact)", style);
    vertical_grid(painter, curve.kind, plot, x, style);
    for step in [-1.0, -0.5, 0.0, 0.5, 1.0] {
        let v = 1.0 + step * reach;
        horizontal_line(painter, plot, y.at(v), &format!("{}%", (v * 1000.0).round() / 10.0), style);
    }
    for v in ticks(curve.kind, x) {
        painter.text(
            Pos2::new(x.at(v), plot.bottom() + 3.0),
            Align2::CENTER_TOP,
            tick_label(curve.kind, v),
            style.font.clone(),
            style.weak,
        );
    }
    let alternative = curve.alternative().1;
    let dashed: Vec<Pos2> = (1..=80)
        .map(|i| x.value(f64::from(i) / 80.0))
        .map(|v| (v, alternative(v) / curve.target(v)))
        .filter(|(_, ratio)| (ratio - 1.0).abs() <= reach)
        .map(|(v, ratio)| Pos2::new(x.at(v), y.at(ratio)))
        .collect();
    painter.extend(Shape::dashed_line(&dashed, style.alternative(), 4.0, 3.0));
    painter.line_segment([Pos2::new(plot.left(), y.at(1.0)), Pos2::new(plot.right(), y.at(1.0))], style.target());
    for p in &curve.points {
        let beyond = (p.ratio() - 1.0).abs() > reach;
        dot(painter, Pos2::new(x.at(p.asked), y.at(p.ratio())), beyond, style.dot, style);
    }
}

/// How far from 100% the deviation plot reaches. A few points may fall
/// outside (HDR beyond the panel's peak); they sit hollow on the edge.
fn deviation_reach(points: &[TonePoint]) -> f64 {
    let inside = |reach: f64| points.iter().filter(|p| (p.ratio() - 1.0).abs() <= reach).count();
    [0.05, 0.1, 0.2, 0.5].into_iter().find(|&r| inside(r) * 5 >= points.len() * 4).unwrap_or(1.0)
}

pub(super) fn heading(painter: &Painter, plot: Rect, text: &str, style: &Style) {
    painter.text(plot.left_top() - Vec2::new(0.0, 3.0), Align2::LEFT_BOTTOM, text, style.font.clone(), style.text);
}

pub(super) fn vertical_grid(painter: &Painter, kind: Kind, plot: Rect, x: Axis, style: &Style) {
    for v in ticks(kind, x) {
        painter.line_segment([Pos2::new(x.at(v), plot.top()), Pos2::new(x.at(v), plot.bottom())], style.grid());
    }
}

pub(super) fn horizontal_line(painter: &Painter, plot: Rect, y: f32, label: &str, style: &Style) {
    painter.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], style.grid());
    painter.text(Pos2::new(plot.left() - 4.0, y), Align2::RIGHT_CENTER, label, style.font.clone(), style.weak);
}

pub(super) fn dot(painter: &Painter, pos: Pos2, hollow: bool, color: Color32, style: &Style) {
    if hollow {
        painter.circle(pos, DOT, style.background, Stroke::new(1.5, color));
    } else {
        painter.circle(pos, DOT, color, Stroke::new(1.0, style.background));
    }
}

pub(super) fn ticks(kind: Kind, axis: Axis) -> Vec<f64> {
    match kind {
        Kind::Sdr(_) => vec![0.0, 0.2, 0.4, 0.6, 0.8, 1.0],
        Kind::Hdr => [0.1, 1.0, 10.0, 100.0, 1000.0, 10000.0]
            .into_iter()
            .filter(|v| (axis.min..=axis.max).contains(v))
            .collect(),
    }
}

pub(super) fn tick_label(kind: Kind, v: f64) -> String {
    match kind {
        Kind::Sdr(_) => format!("{:.0}%", v * 100.0),
        Kind::Hdr => format!("{v}"),
    }
}

fn describe(kind: Kind, p: &TonePoint) -> String {
    let off = p.ratio() * 100.0;
    match kind {
        Kind::Sdr(_) => format!(
            "Signal {:.0}% (code {:.0})\nMeasured {:.2}% of white\nTarget {:.2}% of white\n{off:.1}% of the target",
            p.asked * 100.0,
            p.asked * 255.0,
            p.measured * 100.0,
            p.target * 100.0
        ),
        Kind::Hdr => format!("Asked for {} cd/m²\nMeasured {:.2} cd/m²\n{off:.1}% of the target", p.asked, p.measured),
    }
}

fn table(ui: &mut Ui, curve: &ToneCurve) {
    ui.collapsing(format!("{}: all readings", curve.title()), |ui| {
        egui::Grid::new(("tone_curve", curve.title())).striped(true).show(ui, |ui| {
            let (asked, unit, scale) = match curve.kind {
                Kind::Sdr(_) => ("Signal %", "% of white", 100.0),
                Kind::Hdr => ("Asked cd/m²", "cd/m²", 1.0),
            };
            for h in [asked, &format!("Target {unit}"), &format!("Measured {unit}"), "% of target"] {
                ui.strong(h);
            }
            ui.end_row();
            for p in &curve.points {
                ui.label(format!("{:.1}", p.asked * scale));
                ui.label(format!("{:.2}", p.target * scale));
                ui.label(format!("{:.2}", p.measured * scale));
                ui.label(format!("{:.1}", p.ratio() * 100.0));
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::xyz::Xyz;

    #[test]
    fn log_axis_places_decades_evenly() {
        let axis = Axis { min: 1.0, max: 100.0, log: true, from: 0.0, to: 200.0 };
        assert!((axis.at(10.0) - 100.0).abs() < 1e-3);
        assert!((axis.value(0.5) - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_dim_peak_does_not_flatten_the_deviation_plot() {
        let mut points = vec![TonePoint { asked: 1.0, target: 1.0, measured: 0.97, xyz: Xyz::default() }; 9];
        points.push(TonePoint { asked: 1000.0, target: 1000.0, measured: 600.0, xyz: Xyz::default() });
        assert_eq!(deviation_reach(&points), 0.05);
    }
}
