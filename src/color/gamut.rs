//! Comparing gamut triangles: "how much of sRGB / P3 / Rec.2020 can this
//! display show?"
//!
//! Coverage is the area of the overlap between the display's triangle and a
//! reference triangle, divided by the reference's area, all in the xy plane.
//! (Some tools use the u′v′ plane instead, which is perceptually more even;
//! numbers differ by a few percent. We report both.)

use super::rgb_space::triangle_area;
use super::xyz::Xy;

/// A gamut triangle given by its three primaries.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Triangle {
    pub red: Xy,
    pub green: Xy,
    pub blue: Xy,
}

impl Triangle {
    pub fn vertices(&self) -> [Xy; 3] {
        [self.red, self.green, self.blue]
    }

    pub fn area(&self) -> f64 {
        triangle_area(self.red, self.green, self.blue)
    }

    /// Is the chromaticity inside the triangle (with a small tolerance in xy)?
    pub fn contains(&self, p: Xy, tolerance: f64) -> bool {
        // Signed distance of `p` from each edge, positive on the inside.
        let [a, b, c] = self.vertices();
        let orientation = ((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)).signum();
        [(a, b), (b, c), (c, a)].iter().all(|(s, e)| {
            let len = (e.x - s.x).hypot(e.y - s.y).max(1e-12);
            let cross = (e.x - s.x) * (p.y - s.y) - (e.y - s.y) * (p.x - s.x);
            orientation * cross / len >= -tolerance
        })
    }

    /// Same triangle with vertices mapped to u′v′ (stored in Xy for reuse).
    pub fn to_uv(&self) -> Triangle {
        let m = |p: Xy| {
            let uv = p.to_uv();
            Xy::new(uv.u, uv.v)
        };
        Triangle {
            red: m(self.red),
            green: m(self.green),
            blue: m(self.blue),
        }
    }
}

/// Signed area of a polygon (positive if counter-clockwise).
fn signed_area(poly: &[Xy]) -> f64 {
    let n = poly.len();
    0.5 * (0..n)
        .map(|i| {
            let (a, b) = (poly[i], poly[(i + 1) % n]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f64>()
}

/// Clip `subject` to the convex polygon `clip` (Sutherland–Hodgman).
fn clip_polygon(subject: &[Xy], clip: &[Xy]) -> Vec<Xy> {
    // Make the clip polygon counter-clockwise so "inside" is to the left.
    let mut clip = clip.to_vec();
    if signed_area(&clip) < 0.0 {
        clip.reverse();
    }
    // A small tolerance treats points on (or within rounding error of) an
    // edge as inside, so triangles that share an edge (sRGB and Adobe RGB
    // share red–blue) don't produce degenerate intersections.
    const EPS: f64 = 1e-9;
    let inside = |p: Xy, a: Xy, b: Xy| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x) >= -EPS;
    let intersect = |p: Xy, q: Xy, a: Xy, b: Xy| {
        let (r, s) = ((q.x - p.x, q.y - p.y), (b.x - a.x, b.y - a.y));
        let denom = r.0 * s.1 - r.1 * s.0;
        if denom.abs() < 1e-15 {
            return p; // parallel: the segment runs along the edge
        }
        let t = ((a.x - p.x) * s.1 - (a.y - p.y) * s.0) / denom;
        Xy::new(p.x + t * r.0, p.y + t * r.1)
    };

    let mut output = subject.to_vec();
    for i in 0..clip.len() {
        let (a, b) = (clip[i], clip[(i + 1) % clip.len()]);
        let input = std::mem::take(&mut output);
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            match (inside(p, a, b), inside(q, a, b)) {
                (true, true) => output.push(q),
                (true, false) => output.push(intersect(p, q, a, b)),
                (false, true) => {
                    output.push(intersect(p, q, a, b));
                    output.push(q);
                }
                (false, false) => {}
            }
        }
        if output.is_empty() {
            break;
        }
    }
    output
}

/// Fraction (0..=1) of `reference` covered by `display`, in the xy plane.
pub fn coverage(display: &Triangle, reference: &Triangle) -> f64 {
    let overlap = clip_polygon(&display.vertices(), &reference.vertices());
    if overlap.len() < 3 {
        return 0.0;
    }
    signed_area(&overlap).abs() / reference.area()
}

/// Same as [`coverage`] but in the more perceptually even u′v′ plane.
pub fn coverage_uv(display: &Triangle, reference: &Triangle) -> f64 {
    coverage(&display.to_uv(), &reference.to_uv())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgb_space::RgbSpace;

    fn tri(s: &RgbSpace) -> Triangle {
        Triangle {
            red: s.red,
            green: s.green,
            blue: s.blue,
        }
    }

    #[test]
    fn self_coverage_is_one() {
        let s = tri(&RgbSpace::srgb());
        assert!((coverage(&s, &s) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn rec2020_covers_all_of_srgb() {
        let c = coverage(&tri(&RgbSpace::rec2020()), &tri(&RgbSpace::srgb()));
        assert!((c - 1.0).abs() < 1e-9);
    }

    #[test]
    fn srgb_covers_about_74_percent_of_p3() {
        // A commonly quoted figure: sRGB is ~73.9% of DCI-P3 area in xy.
        let c = coverage(&tri(&RgbSpace::srgb()), &tri(&RgbSpace::display_p3()));
        assert!((c - 0.739).abs() < 0.01, "{c}");
    }
}
