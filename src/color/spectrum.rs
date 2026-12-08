//! Sampled spectra: a value for each wavelength on an even grid.
//!
//! Used for display emission spectra (from CCSS files), the colorimeter's
//! sensor sensitivity curves, and the CIE observer's color matching
//! functions.

/// Values sampled every `step_nm` nanometres starting at `start_nm`.
#[derive(Debug, Clone, PartialEq)]
pub struct Spectrum {
    start_nm: f64,
    step_nm: f64,
    values: Vec<f64>,
}

impl Spectrum {
    /// Build a spectrum. Panics if `step_nm` is not positive or `values` is empty.
    pub fn new(start_nm: f64, step_nm: f64, values: Vec<f64>) -> Self {
        assert!(step_nm > 0.0, "spectrum step must be positive");
        assert!(!values.is_empty(), "spectrum needs at least one value");
        Self {
            start_nm,
            step_nm,
            values,
        }
    }

    /// Build a spectrum by evaluating `f` on a grid.
    pub fn from_fn(start_nm: f64, end_nm: f64, step_nm: f64, f: impl Fn(f64) -> f64) -> Self {
        let n = ((end_nm - start_nm) / step_nm).round() as usize + 1;
        let values = (0..n).map(|i| f(start_nm + i as f64 * step_nm)).collect();
        Self::new(start_nm, step_nm, values)
    }

    pub fn start_nm(&self) -> f64 {
        self.start_nm
    }

    pub fn end_nm(&self) -> f64 {
        self.start_nm + (self.values.len() - 1) as f64 * self.step_nm
    }

    pub fn step_nm(&self) -> f64 {
        self.step_nm
    }

    pub fn values(&self) -> &[f64] {
        &self.values
    }

    /// Wavelength of sample `i`.
    pub fn wavelength(&self, i: usize) -> f64 {
        self.start_nm + i as f64 * self.step_nm
    }

    /// Linearly interpolated value at `nm`; zero outside the sampled range.
    pub fn value_at(&self, nm: f64) -> f64 {
        let pos = (nm - self.start_nm) / self.step_nm;
        let last = (self.values.len() - 1) as f64;
        if pos < -1e-9 || pos > last + 1e-9 {
            return 0.0;
        }
        let pos = pos.clamp(0.0, last);
        let i = pos.floor() as usize;
        if i as f64 == last {
            return self.values[i];
        }
        let t = pos - i as f64;
        self.values[i] * (1.0 - t) + self.values[i + 1] * t
    }

    /// ∫ self(λ)·other(λ) dλ, evaluated on a 1 nm grid over the overlap.
    ///
    /// This is the fundamental operation of colorimetry: "how much does a
    /// detector with sensitivity `other` respond to light with spectrum
    /// `self`?"
    pub fn integrate_product(&self, other: &Spectrum) -> f64 {
        let lo = self.start_nm.max(other.start_nm).ceil();
        let hi = self.end_nm().min(other.end_nm()).floor();
        if hi < lo {
            return 0.0;
        }
        let n = (hi - lo) as usize;
        (0..=n)
            .map(|i| {
                let nm = lo + i as f64;
                self.value_at(nm) * other.value_at(nm)
            })
            .sum()
    }

    /// Multiply every value by `k`.
    pub fn scaled(&self, k: f64) -> Spectrum {
        Spectrum::new(
            self.start_nm,
            self.step_nm,
            self.values.iter().map(|v| v * k).collect(),
        )
    }

    /// The wavelength with the largest value.
    pub fn peak_nm(&self) -> f64 {
        let (i, _) = self
            .values
            .iter()
            .enumerate()
            .fold((0, f64::MIN), |best, (i, &v)| if v > best.1 { (i, v) } else { best });
        self.wavelength(i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates() {
        let s = Spectrum::new(400.0, 10.0, vec![0.0, 1.0, 3.0]);
        assert_eq!(s.value_at(405.0), 0.5);
        assert_eq!(s.value_at(420.0), 3.0);
        assert_eq!(s.value_at(430.0), 0.0);
        assert_eq!(s.end_nm(), 420.0);
    }

    #[test]
    fn integrates_on_overlap() {
        let a = Spectrum::from_fn(380.0, 730.0, 1.0, |_| 1.0);
        let b = Spectrum::from_fn(500.0, 509.0, 1.0, |_| 2.0);
        assert_eq!(a.integrate_product(&b), 20.0);
    }
}
