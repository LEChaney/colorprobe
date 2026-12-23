//! Which spectral correction fits this display? A fingerprint test.
//!
//! A colorimeter can't measure a spectrum, but its three sensors do see
//! *something* of the spectrum's shape: how a primary's light splits across
//! the red-, green- and blue-filtered sensors depends on where its energy
//! sits. Two reds with the same color to the eye (a narrow KSF phosphor line
//! versus a broad LED hump) give different sensor ratios.
//!
//! A CCSS file holds example spectra of a display type. For each one we can
//! predict the sensor ratios it would produce. Measuring the panel's own
//! red, green and blue and comparing ratios tells us which file's spectra
//! behave most like this panel. It is evidence, not proof: three sensors see
//! only a blurred view of the spectrum, and two different spectra can share
//! the same ratios. Only a spectrometer measures the real spectrum.

use std::path::{Path, PathBuf};

use super::backlight::Backlight;
use super::calibration::{Calibration, CalibrationSource, sensor_response};
use super::ccss::Ccss;
use super::ccss_database::Entry;
use super::observer::Observer;
use super::xyz::{Uv, Xyz};
use crate::device::eeprom::SensorCurves;

/// How a channel split is written: fractions of the total, summing to 1.
pub type SensorSplit = [f64; 3];

/// Split a sensor reading into fractions. `None` if there is no signal.
pub fn split(hz: [f64; 3]) -> Option<SensorSplit> {
    let total: f64 = hz.iter().sum();
    (total > 0.0 && hz.iter().all(|v| *v >= 0.0)).then(|| hz.map(|v| v / total))
}

/// Distance between two splits, in percentage points of the total signal:
/// about how much of the light lands on a different sensor. Plain fractions
/// are compared rather than their logarithms: those let the tiny channels
/// (blue for a red primary), which spectrometers measure poorly and which
/// hardly affect the colors read, decide the ranking.
pub fn split_distance(a: SensorSplit, b: SensorSplit) -> f64 {
    a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f64>().sqrt() * 100.0
}

/// How well one CCSS file matches the measured primaries.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchScore {
    /// For red, green and blue: the distance to the closest spectrum in the file.
    pub per_primary: [f64; 3],
    /// Mean of `per_primary`; lower is a better match.
    pub mean: f64,
}

/// How each of a file's spectra splits across the sensors.
fn file_splits(ccss: &Ccss, sensors: &SensorCurves) -> Vec<SensorSplit> {
    ccss.spectra.iter().filter_map(|s| split(sensor_response(sensors, s))).collect()
}

/// Score a CCSS file's splits against measured sensor readings of the panel's
/// native red, green and blue (raw Hz, e.g. from the display check's primaries).
fn score(predicted: &[SensorSplit], primaries_hz: [[f64; 3]; 3]) -> Option<MatchScore> {
    if predicted.is_empty() {
        return None;
    }
    let mut per_primary = [0.0; 3];
    for (i, hz) in primaries_hz.iter().enumerate() {
        let measured = split(*hz)?;
        per_primary[i] = predicted
            .iter()
            .map(|p| split_distance(measured, *p))
            .fold(f64::INFINITY, f64::min);
    }
    let mean = per_primary.iter().sum::<f64>() / 3.0;
    Some(MatchScore { per_primary, mean })
}

/// Do the file's spectra tell red, green and blue apart? Some uploads hold
/// the same color three times or a mouse's LED: no use as a correction.
fn has_three_primaries(splits: &[SensorSplit]) -> bool {
    let purest = |channel: usize| splits.iter().max_by(|a, b| a[channel].total_cmp(&b[channel]));
    let (Some(r), Some(g), Some(b)) = (purest(0), purest(1), purest(2)) else { return false };
    let volume = r[0] * (g[1] * b[2] - g[2] * b[1]) - r[1] * (g[0] * b[2] - g[2] * b[0]) + r[2] * (g[0] * b[1] - g[1] * b[0]);
    volume.abs() > MIN_VOLUME
}

/// Recover the raw sensor frequencies behind an XYZ reading, by undoing the
/// calibration matrix that produced it.
pub fn raw_from_xyz(calibration: &Calibration, xyz: Xyz) -> Option<[f64; 3]> {
    Some(calibration.matrix.inverse()?.apply(xyz.to_array()))
}

/// Where a correction comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum Origin {
    /// A `.ccss` file on this computer.
    File(PathBuf),
    /// An entry of the downloaded database, by position.
    Database(usize),
}

/// One correction, compared with the measured display.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub origin: Origin,
    pub name: String,
    /// The backlight its spectra show, whatever the file calls it.
    pub backlight: Option<Backlight>,
    pub score: MatchScore,
    /// Measured on this display's model, going by its name.
    pub same_model: bool,
    /// A lab-measured average of several displays of one kind.
    pub is_family: bool,
    /// How far apart (Δu′v′) this and the recommendation put the display's
    /// white, from the same sensor reading.
    pub white_shift: Option<f64>,
    /// The display model it was measured on, simplified, so that several
    /// uploads for one model count once.
    model_key: String,
    /// The closest correction of its model.
    first_of_model: bool,
    /// The display's white, read with this correction.
    white: Option<Uv>,
}

/// What the sensors saw of the display (Hz).
#[derive(Debug, Clone, Copy)]
pub struct Fingerprint {
    pub primaries: [[f64; 3]; 3],
    pub white: [f64; 3],
}

impl Fingerprint {
    /// Undo the calibration that turned the readings into XYZ.
    pub fn from_xyz(calibration: &Calibration, primaries: [Xyz; 3], white: Xyz) -> Option<Fingerprint> {
        let [r, g, b] = primaries.map(|xyz| raw_from_xyz(calibration, xyz));
        Some(Fingerprint { primaries: [r?, g?, b?], white: raw_from_xyz(calibration, white)? })
    }
}

/// All corrections, compared with one display.
#[derive(Debug, Clone, Default)]
pub struct Ranking {
    /// Closest first.
    pub candidates: Vec<Candidate>,
    /// Backlights of the [`VOTERS`] closest display models, most common
    /// first. Empty if only files on this computer were compared: too few to vote.
    pub votes: Vec<(Backlight, usize)>,
    /// Position in `candidates` of the one to use.
    pub recommended: Option<usize>,
}

/// How many of the closest display models vote on the backlight, and decide
/// which white to trust.
pub const VOTERS: usize = 10;
/// The recommendation should read white this close (Δu′v′) to their middle.
const SAME_WHITE: f64 = 0.0005;
/// Below this, a file's spectra don't tell red, green and blue apart. Real
/// displays are above 0.13.
const MIN_VOLUME: f64 = 0.1;

/// How much closer a file on this computer must be if its backlight is rare,
/// in points per factor of e. Tested on the database's displays.
const RARITY_WEIGHT: f64 = 0.3;

/// The share of the online database's 2,176 display models with this backlight.
fn share_of_displays(backlight: Backlight) -> f64 {
    match backlight {
        Backlight::WhiteLed => 0.357,
        Backlight::Pfs => 0.347,
        Backlight::QuantumDotOrRgbLed => 0.098,
        Backlight::Fluorescent => 0.068,
        Backlight::Oled => 0.065,
        Backlight::WideGamutPhosphor => 0.042,
        Backlight::PlasmaOrCrt => 0.023,
    }
}

/// How well a suggestion did when it was tried on 1,000 displays of the
/// online database, leaving out each display's own model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reliability {
    /// How often its backlight was the display's, 0 to 1.
    pub kind_right: f64,
    /// How far off white was (Δu′v′), typically and for the worst tenth.
    pub white_typical: f64,
    pub white_worst_tenth: f64,
}

/// Compares corrections with one display.
pub struct Matcher<'a> {
    pub sensors: &'a SensorCurves,
    pub observer: &'a Observer,
    pub display: Fingerprint,
    /// The monitor's own name, to find corrections made for its model.
    pub model: &'a str,
}

impl Matcher<'_> {
    /// Rank correction files and, if downloaded, the online database.
    pub fn rank(&self, files: &[PathBuf], database: &[Entry]) -> Ranking {
        let from_files = files.iter().filter_map(|path| {
            let ccss = Ccss::load(path).ok()?;
            self.compare(&ccss, short_name(path), Origin::File(path.clone()))
        });
        let from_database = database
            .iter()
            .enumerate()
            .filter_map(|(i, e)| self.compare(&e.ccss, e.name.clone(), Origin::Database(i)));
        Ranking::new(from_files.chain(from_database).collect())
    }

    fn compare(&self, ccss: &Ccss, name: String, origin: Origin) -> Option<Candidate> {
        let splits = file_splits(ccss, self.sensors);
        let score = score(&splits, self.display.primaries)?;
        if !score.mean.is_finite() || !has_three_primaries(&splits) {
            return None;
        }
        let calibration =
            Calibration::from_spectra(self.sensors, self.observer, &ccss.spectra, CalibrationSource::Generic).ok();
        let is_family = matches!(origin, Origin::File(_))
            && name.contains("Family")
            && ccss.keyword("REFERENCE").is_some_and(|r| r.contains("CS1000"));
        Some(Candidate {
            origin,
            backlight: Backlight::from_spectra(&ccss.spectra),
            same_model: names_model(&name, self.model) || names_model(ccss.display(), self.model),
            is_family,
            white_shift: None,
            model_key: model_key(ccss.display(), &name),
            first_of_model: false,
            white: calibration.and_then(|c| Some(c.to_xyz(self.display.white).xy()?.to_uv())),
            name,
            score,
        })
    }
}

impl Ranking {
    fn new(mut candidates: Vec<Candidate>) -> Ranking {
        // Files come first in a tie, so the copies dropped are the database's.
        candidates.sort_by(|a, b| a.score.mean.total_cmp(&b.score.mean));
        candidates.dedup_by(|b, a| {
            matches!(b.origin, Origin::Database(_)) && (a.score.mean - b.score.mean).abs() < 1e-9
        });
        let mut seen = std::collections::HashSet::new();
        for c in &mut candidates {
            c.first_of_model = seen.insert(c.model_key.clone());
        }
        let online = candidates.iter().any(|c| matches!(c.origin, Origin::Database(_)));
        let votes = if online { votes(&candidates) } else { Vec::new() };
        let mut ranking = Ranking { votes, candidates, recommended: None };
        ranking.recommended = ranking.recommend();
        let white = ranking.recommended.and_then(|i| ranking.candidates[i].white);
        for c in &mut ranking.candidates {
            c.white_shift = white.zip(c.white).map(|(a, b)| a.distance(b));
        }
        ranking
    }

    /// The candidate to use: the closest made for this model, else the
    /// closest of the likely kind.
    fn recommend(&self) -> Option<usize> {
        let first = |wanted: &dyn Fn(&Candidate) -> bool| self.candidates.iter().position(wanted);
        first(&|c| c.same_model).or_else(|| match self.votes.first() {
            Some((likely, _)) => {
                // Prefer one that agrees with the closest about white: a few
                // uploads match the primaries but were measured badly.
                let middle = middle_white(self.closest_models().filter_map(|c| c.white));
                let agrees = |c: &Candidate| c.white.zip(middle).is_some_and(|(a, b)| a.distance(b) <= SAME_WHITE);
                first(&|c| c.backlight == Some(*likely) && agrees(c)).or_else(|| first(&|c| c.backlight == Some(*likely)))
            }
            None => self.closest_allowing_for_rarity(),
        })
    }

    /// With a handful of files there's no vote. The closest is the best
    /// guess, but a rare backlight has to be clearly closer than a common one.
    fn closest_allowing_for_rarity(&self) -> Option<usize> {
        let handicap = |c: &Candidate| c.backlight.map_or(0.0, |b| -RARITY_WEIGHT * share_of_displays(b).ln());
        let total = |c: &Candidate| c.score.mean + handicap(c);
        (0..self.candidates.len()).min_by(|a, b| total(&self.candidates[*a]).total_cmp(&total(&self.candidates[*b])))
    }

    /// The candidates that vote: the closest, one per display model.
    fn closest_models(&self) -> impl Iterator<Item = &Candidate> {
        closest_models(&self.candidates)
    }

    /// What to expect of the recommendation. `None` if it was made for this
    /// model, or if there is none.
    pub fn reliability(&self) -> Option<Reliability> {
        if self.candidates[self.recommended?].same_model {
            return None;
        }
        let (kind_right, white_typical, white_worst_tenth) = match self.votes.first() {
            None => (0.57, 0.0010, 0.0029),
            Some((_, 8..)) => (0.93, 0.0003, 0.0009),
            Some((_, 6..=7)) => (0.69, 0.0004, 0.0016),
            Some((_, 4..=5)) => (0.49, 0.0008, 0.0022),
            Some(_) => (0.32, 0.0012, 0.0035),
        };
        Some(Reliability { kind_right, white_typical, white_worst_tenth })
    }

    /// How many candidates voted.
    pub fn voters(&self) -> usize {
        self.votes.iter().map(|(_, n)| n).sum()
    }
}

fn closest_models(candidates: &[Candidate]) -> impl Iterator<Item = &Candidate> {
    candidates.iter().filter(|c| c.first_of_model && c.white.is_some() && c.backlight.is_some()).take(VOTERS)
}

/// Count the backlights of the closest display models.
fn votes(candidates: &[Candidate]) -> Vec<(Backlight, usize)> {
    let mut votes: Vec<(Backlight, usize)> = Vec::new();
    for b in closest_models(candidates).filter_map(|c| c.backlight) {
        match votes.iter_mut().find(|(v, _)| *v == b) {
            Some((_, n)) => *n += 1,
            None => votes.push((b, 1)),
        }
    }
    votes.sort_by_key(|(_, n)| std::cmp::Reverse(*n)); // stable: a tie goes to the closest
    votes
}

/// The median of several whites, so a few bad files don't move it.
fn middle_white(whites: impl Iterator<Item = Uv>) -> Option<Uv> {
    let (mut u, mut v): (Vec<f64>, Vec<f64>) = whites.map(|w| (w.u, w.v)).unzip();
    let median = |values: &mut Vec<f64>| {
        values.sort_by(f64::total_cmp);
        values.get(values.len() / 2).copied()
    };
    Some(Uv { u: median(&mut u)?, v: median(&mut v)? })
}

/// Does a correction's name contain this monitor's name? Ignores spaces and
/// case. Very short names would match by accident.
fn names_model(name: &str, model: &str) -> bool {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let model = plain(model);
    model.len() >= 5 && plain(name).contains(&model)
}

/// The display a correction was measured on, simplified: letters and digits
/// only, lower case. Its file name when it names no display.
fn model_key(display: &str, name: &str) -> String {
    let plain = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let display = plain(display);
    if display.len() >= 4 && display != "unknowndisplay" { display } else { plain(name) }
}

/// A file's name without its folder and extension.
pub fn short_name(path: &Path) -> String {
    path.file_stem().map_or_else(|| path.display().to_string(), |s| s.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_splits_have_zero_distance() {
        let a = split([800.0, 98.0, 9.5]).unwrap();
        assert!(split_distance(a, a) < 1e-12);
        // Scaling the reading doesn't change the split.
        let b = split([1600.0, 196.0, 19.0]).unwrap();
        assert!(split_distance(a, b) < 1e-9);
    }

    #[test]
    fn distance_is_the_light_that_moved() {
        let a = split([900.0, 90.0, 10.0]).unwrap();
        // The tiny blue channel doubles, which says little.
        assert!(split_distance(a, split([900.0, 90.0, 20.0]).unwrap()) < 1.5);
        assert!(split_distance(a, split([800.0, 190.0, 10.0]).unwrap()) > 10.0);
    }

    #[test]
    fn files_without_three_primaries_are_refused() {
        let (r, g, b) = ([0.9, 0.09, 0.01], [0.44, 0.52, 0.04], [0.03, 0.09, 0.88]);
        assert!(has_three_primaries(&[r, g, b]));
        assert!(!has_three_primaries(&[r, r, b]));
        assert!(!has_three_primaries(&[]));
    }

    fn candidate(name: &str, backlight: Backlight, mean: f64, white_u: f64) -> Candidate {
        Candidate {
            origin: Origin::Database(0),
            name: name.into(),
            backlight: Some(backlight),
            score: MatchScore { per_primary: [mean; 3], mean },
            same_model: false,
            is_family: false,
            white_shift: None,
            model_key: name.into(),
            first_of_model: false,
            white: Some(Uv { u: white_u, v: 0.47 }),
        }
    }

    fn recommended(candidates: Vec<Candidate>) -> String {
        let r = Ranking::new(candidates);
        r.candidates[r.recommended.unwrap()].name.clone()
    }

    #[test]
    fn suggests_the_closest_of_the_most_common_kind() {
        let mut list = vec![candidate("closest", Backlight::WideGamutPhosphor, 0.2, 0.2)];
        list.extend((0..9).map(|i| candidate(&format!("pfs {i}"), Backlight::Pfs, 0.3 + 0.1 * i as f64, 0.2)));
        assert_eq!(recommended(list.clone()), "pfs 0");
        // Unless it reads white unlike the rest.
        list[1].white = Some(Uv { u: 0.21, v: 0.47 });
        assert_eq!(recommended(list), "pfs 1");
    }

    #[test]
    fn a_file_for_this_model_wins() {
        let mut list: Vec<Candidate> = (0..12).map(|i| candidate(&format!("pfs {i}"), Backlight::Pfs, i as f64, 0.2)).collect();
        list.push(Candidate { same_model: true, ..candidate("mine", Backlight::Oled, 20.0, 0.21) });
        let r = Ranking::new(list);
        assert_eq!(r.candidates[r.recommended.unwrap()].name, "mine");
        assert_eq!(r.reliability(), None);
    }

    #[test]
    fn with_only_local_files_a_rare_kind_must_be_clearly_closer() {
        let file = |name: &str, kind, mean| Candidate { origin: Origin::File(PathBuf::from(name)), ..candidate(name, kind, mean, 0.2) };
        let list = |rare: f64| vec![file("tube", Backlight::Fluorescent, rare), file("pfs", Backlight::Pfs, 1.0)];
        assert_eq!(recommended(list(0.9)), "pfs");
        assert_eq!(recommended(list(0.3)), "tube");
        assert!(Ranking::new(list(0.9)).votes.is_empty());
    }

    #[test]
    fn each_model_votes_once() {
        let mut list: Vec<Candidate> = (0..5).map(|i| candidate("Dell P3221D", Backlight::WideGamutPhosphor, i as f64, 0.2)).collect();
        list.extend((0..3).map(|i| candidate(&format!("pfs {i}"), Backlight::Pfs, 10.0 + i as f64, 0.2)));
        let r = Ranking::new(list);
        assert_eq!(r.votes, [(Backlight::Pfs, 3), (Backlight::WideGamutPhosphor, 1)]);
        assert_eq!(r.candidates[r.recommended.unwrap()].name, "pfs 0");
    }

    #[test]
    fn model_names_ignore_spaces_and_case() {
        assert!(names_model("Dell, DELL U2720Q (i1 Pro 2)", "Dell U2720Q"));
        assert!(!names_model("LG 27GL83A", "LG"));
    }
}
