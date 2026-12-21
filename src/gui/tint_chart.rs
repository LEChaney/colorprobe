//! The gray tint chart: how much red, green and blue light each gray has,
//! compared with a neutral gray.

use egui::{Align2, Color32, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2};

use crate::explain::gray_tint::{GrayTint, TintPoint};
use crate::explain::tone_curve::ToneCurve;

use super::tone_chart::{
    BOTTOM, LEFT, MAX_WIDTH, Style, TITLE, dot, heading, horizontal_axis, horizontal_line, level_name, tick_label, ticks,
    vertical_grid,
};

const HEIGHT: f32 = 170.0;
/// Space right of the plot for the names of the lines.
const RIGHT: f32 = 24.0;
const CHANNELS: [&str; 3] = ["Red", "Green", "Blue"];

fn colors(dark: bool) -> [Color32; 3] {
    let rgb = if dark {
        [(230, 103, 103), (60, 170, 80), (57, 135, 229)]
    } else {
        [(208, 59, 59), (0, 131, 0), (42, 120, 214)]
    };
    rgb.map(|(r, g, b)| Color32::from_rgb(r, g, b))
}

/// Draw the chart. For the verdict see [`GrayTint::summarize`].
pub fn show(ui: &mut Ui, curve: &ToneCurve, tint: &GrayTint) {
    let style = Style::new(ui);
    let colors = colors(ui.visuals().dark_mode);
    ui.label(RichText::new(if tint.is_hdr() { "HDR gray tint" } else { "SDR gray tint" }).strong());
    ui.horizontal_wrapped(|ui| {
        for (name, color) in CHANNELS.iter().zip(colors) {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(20.0, 12.0), Sense::hover());
            ui.painter().line_segment([rect.left_center(), rect.right_center()], Stroke::new(2.0, color));
            ui.small(*name);
        }
    });

    let width = ui.available_width().min(MAX_WIDTH);
    let size = Vec2::new(width, TITLE + HEIGHT + BOTTOM);
    let (response, painter) = ui.allocate_painter(size, Sense::hover());
    let area = Rect::from_min_size(response.rect.min, size);
    let plot = Rect::from_min_max(
        Pos2::new(area.left() + LEFT, area.top() + TITLE),
        Pos2::new(area.right() - RIGHT, area.top() + TITLE + HEIGHT),
    );
    let x = horizontal_axis(curve, plot);
    let reach = reach(&tint.points);
    let y = |balance: f64| plot.center().y - ((balance - 1.0) / reach).clamp(-1.0, 1.0) as f32 * plot.height() / 2.0;

    heading(&painter, plot, "Light in each gray, as % of a neutral one", &style);
    vertical_grid(&painter, curve.kind, plot, x, &style);
    for step in [-1.0, -0.5, 0.0, 0.5, 1.0] {
        let v = 1.0 + step * reach;
        horizontal_line(&painter, plot, y(v), &format!("{}%", (v * 1000.0).round() / 10.0), &style);
    }
    painter.line_segment([Pos2::new(plot.left(), y(1.0)), Pos2::new(plot.right(), y(1.0))], style.target());
    for v in ticks(curve.kind, x) {
        let at = Pos2::new(x.at(v), plot.bottom() + 3.0);
        painter.text(at, Align2::CENTER_TOP, tick_label(curve.kind, v), style.font.clone(), style.weak);
    }
    for (c, color) in colors.into_iter().enumerate() {
        let line: Vec<Pos2> = tint.points.iter().map(|p| Pos2::new(x.at(p.asked), y(p.balance[c]))).collect();
        painter.add(Shape::line(line, Stroke::new(2.0, color)));
        for p in &tint.points {
            let beyond = (p.balance[c] - 1.0).abs() > reach;
            dot(&painter, Pos2::new(x.at(p.asked), y(p.balance[c])), beyond, color, &style);
        }
    }
    label_ends(&painter, tint, plot, y, &style);
    ui.small(level_name(curve.kind));

    if let Some(pos) = response.hover_pos().filter(|p| area.contains(*p))
        && let Some(point) =
            tint.points.iter().min_by(|a, b| (x.at(a.asked) - pos.x).abs().total_cmp(&(x.at(b.asked) - pos.x).abs()))
    {
        let px = x.at(point.asked);
        painter.line_segment([Pos2::new(px, plot.top()), Pos2::new(px, plot.bottom())], Stroke::new(1.0, style.weak));
        response.on_hover_text_at_pointer(describe(tint, point));
    }
    table(ui, tint);
}

/// R, G and B at the right end of their lines, moved apart where they meet.
fn label_ends(painter: &Painter, tint: &GrayTint, plot: Rect, y: impl Fn(f64) -> f32, style: &Style) {
    const APART: f32 = 12.0;
    let Some(last) = tint.points.last() else { return };
    let mut ends: Vec<(f32, &str)> = CHANNELS.iter().zip(last.balance).map(|(name, b)| (y(b), &name[..1])).collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    let middle = ends[1].0;
    ends[0].0 = ends[0].0.min(middle - APART);
    ends[2].0 = ends[2].0.max(middle + APART);
    for (at, name) in ends {
        painter.text(Pos2::new(plot.right() + 8.0, at), Align2::LEFT_CENTER, name, style.font.clone(), style.text);
    }
}

/// How far from 100% the chart reaches. Only grays bright enough to judge
/// decide; darker ones may sit hollow on the edge.
fn reach(points: &[TintPoint]) -> f64 {
    let largest = points.iter().filter(|p| p.counts).flat_map(|p| p.balance).map(|b| (b - 1.0).abs()).fold(0.0, f64::max);
    [0.02, 0.05, 0.1, 0.2, 0.5].into_iter().find(|&r| largest <= r).unwrap_or(1.0)
}

fn describe(tint: &GrayTint, p: &TintPoint) -> String {
    let [r, g, b] = p.balance.map(|v| v * 100.0);
    format!(
        "Gray at {}: {}\nRed {r:.1}%, green {g:.1}%, blue {b:.1}%\nΔu′v′ {:.4} from D65, {:.4} from this display's white{}",
        tint.level(p),
        p.name(),
        p.from_d65,
        p.from_white,
        if p.counts { "" } else { "\nToo dark to judge reliably" }
    )
}

fn table(ui: &mut Ui, tint: &GrayTint) {
    ui.collapsing(format!("{} gray tint: all readings", if tint.is_hdr() { "HDR" } else { "SDR" }), |ui| {
        egui::Grid::new(("gray_tint", tint.is_hdr())).striped(true).show(ui, |ui| {
            for h in ["Gray", "Looks", "Red", "Green", "Blue", "Δu′v′ from D65", "from own white"] {
                ui.strong(h);
            }
            ui.end_row();
            for p in &tint.points {
                ui.label(tint.level(p));
                ui.label(if p.counts { p.name() } else { "too dark to judge" });
                for b in p.balance {
                    ui.label(format!("{:.1}%", b * 100.0));
                }
                ui.label(format!("{:.4}", p.from_d65));
                ui.label(format!("{:.4}", p.from_white));
                ui.end_row();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_grays_do_not_stretch_the_chart() {
        let point = |blue, counts| TintPoint { asked: 0.5, balance: [1.0, 1.0, blue], from_d65: 0.0, from_white: 0.0, counts };
        assert_eq!(reach(&[point(1.8, false), point(1.03, true)]), 0.05);
    }
}
