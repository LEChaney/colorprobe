//! The spectral locus and dominant wavelength.
//!
//! Light of a single wavelength ("monochromatic" light, like an ideal laser)
//! is the most saturated color possible. Plotting the xy of every wavelength
//! traces the curved edge of the horseshoe diagram: the **spectral locus**.
//! Every real color lies inside it, because every real light is a *mix* of
//! wavelengths.
//!
//! **Dominant wavelength** answers "which pure wavelength does this color
//! look like, if diluted with white?": draw a line from the white point
//! through the color and see where it hits the locus. **Purity** is how far
//! along that line the color is (0 = white, 1 = the pure wavelength).
//!
//! This is the key to the "isn't red just one wavelength?" question: a
//! display's red primary is a band of wavelengths. Its dominant wavelength
//! might be ~612 nm for sRGB-like red and ~630 nm for a wide-gamut red, and
//! the wide-gamut red also has higher purity. Neither can be reached from
//! the other by changing brightness, because brightness does not move a
//! color in the xy plane at all.

use super::observer::Observer;
use super::xyz::Xy;

/// One point of the spectral locus.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocusPoint {
    pub nm: f64,
    pub xy: Xy,
}

/// The spectral locus from 380 to 700 nm in 1 nm steps. (Beyond ~700 nm
/// the eye is so insensitive that the points pile up and become noisy.)
pub fn spectral_locus(observer: &Observer) -> Vec<LocusPoint> {
    (380..=700)
        .filter_map(|nm| {
            let nm = f64::from(nm);
            let (x, y, z) = (
                observer.x.value_at(nm),
                observer.y.value_at(nm),
                observer.z.value_at(nm),
            );
            let sum = x + y + z;
            (sum > 1e-9).then(|| LocusPoint {
                nm,
                xy: Xy::new(x / sum, y / sum),
            })
        })
        .collect()
}

/// Result of a dominant wavelength calculation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DominantWavelength {
    pub nm: f64,
    /// 0 = the white point, 1 = on the spectral locus.
    pub purity: f64,
    /// True for purples/magentas: they have no single wavelength, so this
    /// is the *complementary* wavelength (the line was extended backwards).
    pub complementary: bool,
}

/// Where the ray `origin + t·dir` (t > 0) crosses segment `a`–`b`.
/// Returns `(t, s)` with `s` the position along the segment.
fn ray_segment(origin: Xy, dir: (f64, f64), a: Xy, b: Xy) -> Option<(f64, f64)> {
    let e = (b.x - a.x, b.y - a.y);
    let denom = dir.0 * e.1 - dir.1 * e.0;
    if denom.abs() < 1e-15 {
        return None;
    }
    let w = (a.x - origin.x, a.y - origin.y);
    let t = (w.0 * e.1 - w.1 * e.0) / denom;
    let s = (w.0 * dir.1 - w.1 * dir.0) / denom;
    (t > 0.0 && (0.0..=1.0).contains(&s)).then_some((t, s))
}

/// Dominant (or complementary) wavelength of `color` relative to `white`.
pub fn dominant_wavelength(locus: &[LocusPoint], white: Xy, color: Xy) -> Option<DominantWavelength> {
    let dir = (color.x - white.x, color.y - white.y);
    let dist_color = (dir.0 * dir.0 + dir.1 * dir.1).sqrt();
    if dist_color < 1e-6 {
        return None; // the white point itself has no hue
    }

    // Look for where the ray from white through the color hits the curved
    // part of the locus.
    let hit = |d: (f64, f64)| {
        locus.windows(2).find_map(|w| {
            ray_segment(white, d, w[0].xy, w[1].xy)
                .map(|(t, s)| (t, w[0].nm + s * (w[1].nm - w[0].nm)))
        })
    };

    if let Some((t, nm)) = hit(dir) {
        // The ray reaches the locus at white + t·dir; the color is at t = 1.
        return Some(DominantWavelength {
            nm,
            purity: (1.0 / t).min(1.0),
            complementary: false,
        });
    }

    // Otherwise the ray hits the straight "line of purples". Use the
    // opposite direction to get the complementary wavelength, and measure
    // purity against the purple line.
    let (first, last) = (locus.first()?.xy, locus.last()?.xy);
    let (t_purple, _) = ray_segment(white, dir, first, last)?;
    let (_, nm) = hit((-dir.0, -dir.1))?;
    Some(DominantWavelength {
        nm,
        purity: (1.0 / t_purple).min(1.0),
        complementary: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::temperature::D65;

    #[test]
    fn locus_endpoints_are_saturated() {
        let locus = spectral_locus(&Observer::cie1931());
        let blue = locus.first().unwrap().xy;
        let red = locus.last().unwrap().xy;
        assert!(blue.x < 0.2 && blue.y < 0.05, "{blue:?}");
        assert!(red.x > 0.7, "{red:?}");
    }

    #[test]
    fn pure_wavelength_has_full_purity() {
        let obs = Observer::cie1931();
        let locus = spectral_locus(&obs);
        let p = locus.iter().find(|p| p.nm == 520.0).unwrap().xy;
        let d = dominant_wavelength(&locus, D65, p).unwrap();
        assert!((d.nm - 520.0).abs() < 0.5, "{d:?}");
        assert!(d.purity > 0.99);
    }

    #[test]
    fn srgb_red_is_around_612nm() {
        let locus = spectral_locus(&Observer::cie1931());
        let d = dominant_wavelength(&locus, D65, Xy::new(0.64, 0.33)).unwrap();
        assert!((d.nm - 611.0).abs() < 4.0, "{d:?}");
        assert!(!d.complementary);
        assert!(d.purity < 1.0);
    }

    #[test]
    fn magenta_is_complementary() {
        let locus = spectral_locus(&Observer::cie1931());
        let d = dominant_wavelength(&locus, D65, Xy::new(0.32, 0.15)).unwrap();
        assert!(d.complementary, "{d:?}");
        assert!((490.0..570.0).contains(&d.nm), "{d:?}");
    }
}
