//! What kind of light source made a display's spectra?
//!
//! CCSS files name their display's technology, but in user-contributed files
//! the name is often missing or wrong. The spectra themselves are clearer:
//! each kind of backlight leaves its own peaks. So this reads the kind from
//! the position and width of the peaks in red, green and blue.

use super::spectrum::Spectrum;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Backlight {
    /// Blue LED with a potassium fluorosilicate red phosphor: narrow red lines at 631 nm.
    Pfs,
    /// Blue LED with a yellow phosphor: broad red and green.
    WhiteLed,
    /// LED with separate broad red and green phosphors, or a green LED (GB-R).
    WideGamutPhosphor,
    /// Self-lit pixels: medium-width peaks, with a deeper blue than LCDs' blue LEDs.
    Oled,
    /// An LCD with quantum dots, or with separate red, green and blue LEDs:
    /// medium-width peaks over a blue LED.
    QuantumDotOrRgbLed,
    /// Fluorescent tubes: a few very narrow lines.
    Fluorescent,
    /// Plasma and CRT: broad blue.
    PlasmaOrCrt,
}

impl Backlight {
    pub fn name(self) -> &'static str {
        match self {
            Backlight::Pfs => "PFS phosphor LED",
            Backlight::WhiteLed => "Ordinary white LED",
            Backlight::WideGamutPhosphor => "Wide-gamut phosphor LED",
            Backlight::Oled => "OLED",
            Backlight::QuantumDotOrRgbLed => "Quantum dot or RGB LED",
            Backlight::Fluorescent => "Fluorescent tube (CCFL)",
            Backlight::PlasmaOrCrt => "Plasma or CRT",
        }
    }

    /// Read the kind from a file's spectra. `None` if they hold no light.
    pub fn from_spectra(spectra: &[Spectrum]) -> Option<Backlight> {
        let strongest = |from: f64, to: f64| {
            spectra
                .iter()
                .filter_map(|s| Some((share(s, from, to)?, s)))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, s)| s)
        };
        let red = Peak::find(strongest(590.0, 731.0)?, 580.0, 700.0);
        let green = Peak::find(strongest(500.0, 570.0)?, 490.0, 580.0);
        let blue = Peak::find(strongest(380.0, 490.0)?, 420.0, 490.0);
        // Coarse samples blur narrow lines.
        let blur = if spectra[0].step_nm() > 5.0 { 8.0 } else { 0.0 };
        Some(classify(red, green, blue, blur))
    }
}

/// The limits come from the spectra in DisplayCAL's correction database, where
/// the kinds form separate groups.
fn classify(red: Peak, green: Peak, blue: Peak, blur: f64) -> Backlight {
    let mercury_green = green.width <= 18.0 + blur && (538.0..=550.0).contains(&green.nm);
    let narrow_red = red.width <= 22.0 + blur;
    // PFS's lines are narrower than a red LED's or quantum dots'.
    let pfs_red = red.width <= 16.0 + blur;
    if mercury_green {
        Backlight::Fluorescent
    } else if blue.width >= 40.0 {
        Backlight::PlasmaOrCrt
    } else if (narrow_red && (606.0..=618.0).contains(&red.nm))
        || (red.nm > 650.0 && red.width <= 30.0)
        || (blue.nm <= 442.0 && green.nm <= 524.0)
    {
        Backlight::Fluorescent
    } else if pfs_red && (624.0..=638.0).contains(&red.nm) {
        Backlight::Pfs
    } else if red.width <= 50.0 && blue.nm >= 453.0 && red.width >= 30.0 {
        Backlight::Oled
    } else if red.width <= 50.0 {
        Backlight::QuantumDotOrRgbLed
    } else if green.width >= 57.0 && red.nm < 626.0 {
        Backlight::WhiteLed
    } else {
        Backlight::WideGamutPhosphor
    }
}

/// How much of a spectrum's light lies in a range. `None` for a black sample.
fn share(s: &Spectrum, from: f64, to: f64) -> Option<f64> {
    let (mut inside, mut total) = (0.0, 0.0);
    for nm in sample_points(380.0, 730.0) {
        let v = s.value_at(nm).max(0.0);
        total += v;
        if nm >= from && nm < to {
            inside += v;
        }
    }
    (total > 0.0).then(|| inside / total)
}

const STEP: f64 = 2.0;

fn sample_points(from: f64, to: f64) -> impl Iterator<Item = f64> {
    (0..=((to - from) / STEP) as usize).map(move |i| from + i as f64 * STEP)
}

/// The highest point of a spectrum in a range, and its width at half height.
#[derive(Debug, Clone, Copy)]
struct Peak {
    nm: f64,
    width: f64,
}

impl Peak {
    fn find(s: &Spectrum, from: f64, to: f64) -> Peak {
        let nm = sample_points(from, to).max_by(|a, b| s.value_at(*a).total_cmp(&s.value_at(*b))).unwrap_or(from);
        let half = s.value_at(nm) / 2.0;
        let edge = |direction: f64| {
            let mut at = nm;
            while (380.0..=730.0).contains(&at) && s.value_at(at) > half {
                at += direction * 0.5;
            }
            at
        };
        Peak { nm, width: edge(1.0) - edge(-1.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bell-shaped peak with this width at half height.
    fn bump(nm: f64, width: f64) -> Spectrum {
        Spectrum::from_fn(380.0, 730.0, 1.0, |x| (-4.0 * 2f64.ln() * ((x - nm) / width).powi(2)).exp())
    }

    fn kind(red: (f64, f64), green: (f64, f64), blue: (f64, f64)) -> Backlight {
        let spectra = [red, green, blue].map(|(nm, width)| bump(nm, width));
        Backlight::from_spectra(&spectra).unwrap()
    }

    #[test]
    fn tells_backlights_apart() {
        assert_eq!(kind((631.0, 13.0), (536.0, 48.0), (450.0, 21.0)), Backlight::Pfs);
        assert_eq!(kind((612.0, 62.0), (538.0, 70.0), (448.0, 22.0)), Backlight::WhiteLed);
        assert_eq!(kind((650.0, 70.0), (526.0, 36.0), (450.0, 21.0)), Backlight::WideGamutPhosphor);
        assert_eq!(kind((622.0, 38.0), (530.0, 32.0), (456.0, 22.0)), Backlight::Oled);
        assert_eq!(kind((630.0, 24.0), (536.0, 26.0), (450.0, 20.0)), Backlight::QuantumDotOrRgbLed);
        assert_eq!(kind((636.0, 18.0), (526.0, 32.0), (450.0, 22.0)), Backlight::QuantumDotOrRgbLed);
        assert_eq!(kind((612.0, 12.0), (545.0, 11.0), (437.0, 40.0)), Backlight::Fluorescent);
        assert_eq!(kind((626.0, 12.0), (532.0, 76.0), (450.0, 56.0)), Backlight::PlasmaOrCrt);
    }

    #[test]
    fn black_spectra_have_no_backlight() {
        assert_eq!(Backlight::from_spectra(&[Spectrum::from_fn(380.0, 730.0, 5.0, |_| 0.0)]), None);
    }
}
