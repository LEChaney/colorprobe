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

/// Distance between two splits, in percentage points of the total signal,
/// with the logarithm of each fraction compared so that the small channels
/// (green and blue for a red primary) count as much as the large one: they
/// carry most of the information about the spectrum's shape.
pub fn split_distance(a: SensorSplit, b: SensorSplit) -> f64 {
    let floor = 1e-4;
    let d2: f64 = a
        .iter()
        .zip(b)
        .map(|(x, y)| (x.max(floor).ln() - y.max(floor).ln()).powi(2))
        .sum();
    d2.sqrt() * 100.0
}

/// How well one CCSS file matches the measured primaries.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchScore {
    /// For red, green and blue: the distance to the closest spectrum in the file.
    pub per_primary: [f64; 3],
    /// Mean of `per_primary`; lower is a better match.
    pub mean: f64,
}

/// Score a CCSS file against measured sensor readings of the panel's native
/// red, green and blue (raw Hz, e.g. from the display check's primaries).
pub fn score(ccss: &Ccss, sensors: &SensorCurves, primaries_hz: [[f64; 3]; 3]) -> Option<MatchScore> {
    let predicted: Vec<SensorSplit> = ccss
        .spectra
        .iter()
        .filter_map(|s| split(sensor_response(sensors, s)))
        .collect();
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
    /// The display's red is purer than any red in this file, so its spectra
    /// come from a different kind of display.
    pub red_out_of_reach: bool,
    /// Measured on this display's model, going by its name.
    pub same_model: bool,
    /// A lab-measured average of several displays of one kind.
    pub is_family: bool,
    /// How far white moves (Δu′v′) if this is used instead of the recommendation.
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
    /// Backlights of the closest candidates, most common first. Empty if
    /// only files on this computer were compared: too few to vote.
    pub votes: Vec<(Backlight, usize)>,
    /// Position in `candidates` of the one to use.
    pub recommended: Option<usize>,
    /// The closest corrections disagree about white, so `recommended` is
    /// only the closest of the files on this computer.
    pub fallback: bool,
}

/// How many of the closest candidates vote on the backlight.
const VOTERS: usize = 50;
/// How many decide which white to trust.
const WHITE_VOTERS: usize = 20;
/// A family file may differ this much from their white (Δu′v′): hard to see.
const SAME_WHITE: f64 = 0.002;
/// Above this typical disagreement about white, nothing is suggested.
const WHITE_SPREAD: f64 = 0.002;
/// Reds this much purer than a file's own are out of its reach. The margin
/// covers differences between displays of the same kind: against the PFS
/// family file, 1% of the online database's PFS displays are over 1.27, and
/// one real display (XP-Pen Artist Pro 24) read 1.30.
const RED_MARGIN: f64 = 1.4;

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
        let score = score(ccss, self.sensors, self.display.primaries)?;
        if !score.mean.is_finite() {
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
            red_out_of_reach: self.red_out_of_reach(ccss),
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

    /// The purer and deeper a red, the less of it the green sensor sees
    /// compared with the red one. Mixing in other primaries can only add
    /// green, so a display can't be redder than its own spectra.
    fn red_out_of_reach(&self, ccss: &Ccss) -> bool {
        let purity = |hz: [f64; 3]| if hz[1] > 0.0 { hz[0] / hz[1] } else { 0.0 };
        let reach = ccss.spectra.iter().map(|s| purity(sensor_response(self.sensors, s))).fold(0.0, f64::max);
        purity(self.display.primaries[0]) > RED_MARGIN * reach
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
        let mut ranking = Ranking { votes, candidates, recommended: None, fallback: false };
        ranking.recommended = if online { ranking.recommend() } else { ranking.closest_match() };
        if ranking.recommended.is_none() {
            ranking.recommended = ranking.closest_file();
            ranking.fallback = ranking.recommended.is_some();
        }
        let white = ranking.recommended.and_then(|i| ranking.candidates[i].white);
        for c in &mut ranking.candidates {
            c.white_shift = white.zip(c.white).map(|(a, b)| a.distance(b));
        }
        ranking
    }

    /// The candidate to use when only files on this computer were compared.
    /// They are a handful, most of them of other kinds, so their votes and
    /// their average white say little: the closest match is the better guess
    /// (tested on the online database's displays).
    fn closest_match(&self) -> Option<usize> {
        let first = |wanted: &dyn Fn(&Candidate) -> bool| self.candidates.iter().position(|c| !c.red_out_of_reach && wanted(c));
        first(&|c| c.same_model).or_else(|| first(&|_| true))
    }

    /// The candidate to use, with the online database. What matters in the end is how a correction
    /// reads white, so the closest corrections that can make the display's
    /// red decide what white is; whichever is used must agree with them.
    /// Prefers one made for this model, then of the most common backlight
    /// among the closest (the lab-measured family file, else the closest of
    /// that kind), then the closest. Nothing if the closest disagree too much
    /// about white.
    fn recommend(&self) -> Option<usize> {
        let white = middle_white(self.white_voters().into_iter().filter_map(|c| c.white))?;
        if self.white_spread()? > WHITE_SPREAD {
            return None;
        }
        let likely = self.votes.first().map(|v| v.0);
        let agrees = |c: &Candidate| {
            !c.red_out_of_reach && c.white.is_some_and(|w| w.distance(white) <= SAME_WHITE)
        };
        let first = |wanted: &dyn Fn(&Candidate) -> bool| self.candidates.iter().position(|c| agrees(c) && wanted(c));
        let likely_kind = |c: &Candidate| likely.is_some() && c.backlight == likely;
        first(&|c| c.same_model)
            .or_else(|| first(&|c| c.is_family && likely_kind(c)))
            .or_else(|| first(&likely_kind))
            .or_else(|| first(&|_| true))
    }

    /// The closest corrections that can make the display's red and read its
    /// white, one per display model.
    fn white_voters(&self) -> Vec<&Candidate> {
        self.candidates
            .iter()
            .filter(|c| c.first_of_model && !c.red_out_of_reach && c.white.is_some())
            .take(WHITE_VOTERS)
            .collect()
    }

    /// The most common backlight holds less than half the votes.
    pub fn close_call(&self) -> bool {
        self.votes.first().is_some_and(|(_, n)| 2 * n < self.voters())
    }

    /// The closest correction file on this computer, preferring one of the
    /// most common backlight among the closest, then one that can make the
    /// display's red.
    fn closest_file(&self) -> Option<usize> {
        let likely = self.votes.first().map(|v| v.0);
        let file = |c: &Candidate| matches!(c.origin, Origin::File(_));
        let first = |wanted: &dyn Fn(&Candidate) -> bool| self.candidates.iter().position(|c| file(c) && wanted(c));
        first(&|c| !c.red_out_of_reach && likely.is_some() && c.backlight == likely)
            .or_else(|| first(&|c| !c.red_out_of_reach))
            .or_else(|| first(&|_| true))
    }

    /// How much the closest usable corrections disagree about white: the
    /// median distance (Δu′v′) from their median white.
    pub fn white_spread(&self) -> Option<f64> {
        let whites: Vec<Uv> = self.white_voters().into_iter().filter_map(|c| c.white).collect();
        let white = middle_white(whites.iter().copied())?;
        let mut d: Vec<f64> = whites.iter().map(|w| w.distance(white)).collect();
        d.sort_by(f64::total_cmp);
        d.get(d.len() / 2).copied()
    }

    /// How many candidates voted.
    pub fn voters(&self) -> usize {
        self.votes.iter().map(|(_, n)| n).sum()
    }
}

/// Count the backlights of the closest candidates that can make the
/// display's red, one per display model. With few candidates, only the
/// closest quarter votes.
fn votes(candidates: &[Candidate]) -> Vec<(Backlight, usize)> {
    let voters = (candidates.len() / 4).clamp(3, VOTERS);
    let mut votes: Vec<(Backlight, usize)> = Vec::new();
    let voting = candidates.iter().filter(|c| c.first_of_model && !c.red_out_of_reach);
    for b in voting.filter_map(|c| c.backlight).take(voters) {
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
    fn small_channels_matter() {
        let a = split([800.0, 98.0, 9.5]).unwrap();
        let b = split([800.0, 98.0, 19.0]).unwrap();
        assert!(split_distance(a, b) > 50.0);
    }

    fn candidate(name: &str, backlight: Backlight, mean: f64, white_u: f64) -> Candidate {
        Candidate {
            origin: Origin::Database(0),
            name: name.into(),
            backlight: Some(backlight),
            score: MatchScore { per_primary: [mean; 3], mean },
            red_out_of_reach: false,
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
    fn a_family_file_is_preferred_if_it_agrees_about_white() {
        let list = |family_u: f64| {
            let mut list: Vec<Candidate> =
                (0..20).map(|i| candidate(&format!("user {i}"), Backlight::Pfs, 5.0 + i as f64, 0.198)).collect();
            list.push(Candidate { is_family: true, ..candidate("other family", Backlight::WhiteLed, 30.0, 0.198) });
            list.push(candidate("closest", Backlight::WhiteLed, 1.0, 0.2045));
            list.push(Candidate { is_family: true, ..candidate("family", Backlight::Pfs, 40.0, family_u) });
            list
        };
        assert_eq!(recommended(list(0.199)), "family");
        assert_eq!(recommended(list(0.203)), "user 0");
    }

    #[test]
    fn files_that_cannot_make_the_red_do_not_vote() {
        let mut list: Vec<Candidate> = (0..12)
            .map(|i| Candidate { red_out_of_reach: true, ..candidate("no", Backlight::Fluorescent, i as f64, 0.2) })
            .collect();
        list.push(candidate("yes", Backlight::Pfs, 60.0, 0.2));
        let r = Ranking::new(list);
        assert_eq!(r.votes, [(Backlight::Pfs, 1)]);
        assert_eq!(r.candidates[r.recommended.unwrap()].name, "yes");
    }

    #[test]
    fn falls_back_to_the_closest_file_when_the_closest_disagree_about_white() {
        let list = |step: f64| {
            let mut list: Vec<Candidate> =
                (0..10).map(|i| candidate(&format!("online {i}"), Backlight::Pfs, i as f64, 0.2 + step * i as f64)).collect();
            list.push(Candidate { origin: Origin::File(PathBuf::from("a.ccss")), ..candidate("file", Backlight::Pfs, 50.0, 0.3) });
            Ranking::new(list)
        };
        let agree = list(0.0002);
        assert!(!agree.fallback);
        assert_eq!(agree.candidates[agree.recommended.unwrap()].name, "online 0");
        let disagree = list(0.002);
        assert!(disagree.fallback);
        assert_eq!(disagree.candidates[disagree.recommended.unwrap()].name, "file");
    }

    #[test]
    fn with_only_local_files_the_closest_wins() {
        let file = |name: &str, kind, mean, u| Candidate { origin: Origin::File(PathBuf::from(name)), ..candidate(name, kind, mean, u) };
        let mut list = vec![file("PFS", Backlight::Pfs, 10.7, 0.198)];
        // Two of another kind, further away, agree with each other about white.
        list.push(file("RG 1", Backlight::WideGamutPhosphor, 24.3, 0.2015));
        list.push(Candidate { is_family: true, ..file("RG 2", Backlight::WideGamutPhosphor, 24.4, 0.2015) });
        list.push(Candidate { red_out_of_reach: true, ..file("washed out", Backlight::WhiteLed, 5.0, 0.2) });
        let r = Ranking::new(list);
        assert!(r.votes.is_empty() && !r.fallback);
        assert_eq!(r.candidates[r.recommended.unwrap()].name, "PFS");
    }

    #[test]
    fn each_model_votes_once() {
        let mut list: Vec<Candidate> = (0..5).map(|i| candidate("Dell P3221D", Backlight::WideGamutPhosphor, i as f64, 0.2)).collect();
        list.extend((0..3).map(|i| candidate(&format!("pfs {i}"), Backlight::Pfs, 10.0 + i as f64, 0.2)));
        list.extend((0..8).map(|i| candidate(&format!("far {i}"), Backlight::WhiteLed, 50.0 + i as f64, 0.2)));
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
