//! Reading CCSS files ("Colorimeter Calibration Spectral Set").
//!
//! A CCSS file is a handful of *emission spectra* measured from one display
//! (or one family of displays: "WLED", "OLED", "Quantum dot", ...) with a
//! spectrometer — typically its red, green, blue and white. It says nothing
//! about the colorimeter; it describes the *light*.
//!
//! Combined with the colorimeter's own sensor curves (stored in its EEPROM),
//! those spectra let us compute the sensor-to-XYZ matrix that is most
//! accurate for that kind of display. See [`super::calibration`].
//!
//! The format is ArgyllCMS's flavour of CGATS text:
//!
//! ```text
//! CCSS
//! DISPLAY "Some display"
//! TECHNOLOGY "LED OLED"
//! SPECTRAL_BANDS "351"
//! SPECTRAL_START_NM "380.000000"
//! SPECTRAL_END_NM "730.000000"
//! BEGIN_DATA_FORMAT
//! SAMPLE_ID SPEC_380 SPEC_381 ...
//! END_DATA_FORMAT
//! BEGIN_DATA
//! 1 0.0012 0.0013 ...
//! END_DATA
//! ```

use std::collections::HashMap;
use std::path::Path;

use thiserror::Error;

use super::spectrum::Spectrum;

#[derive(Debug, Error)]
pub enum CcssError {
    #[error("could not read file: {0}")]
    Io(#[from] std::io::Error),
    #[error("not a CCSS file (first line is {0:?})")]
    NotCcss(String),
    #[error("missing or invalid keyword {0}")]
    Keyword(&'static str),
    #[error("data row {row} has {got} values, expected {expected}")]
    RowLength {
        row: usize,
        got: usize,
        expected: usize,
    },
    #[error("bad number {0:?}")]
    Number(String),
    #[error("file contains no spectra")]
    Empty,
}

/// A parsed CCSS file.
#[derive(Debug, Clone)]
pub struct Ccss {
    /// All header keywords, e.g. `DISPLAY`, `TECHNOLOGY`, `REFERENCE`.
    pub keywords: HashMap<String, String>,
    /// The emission spectra, one per sample.
    pub spectra: Vec<Spectrum>,
}

impl Ccss {
    pub fn load(path: &Path) -> Result<Ccss, CcssError> {
        Ccss::parse(&std::fs::read_to_string(path)?)
    }

    /// What display(s) the spectra were measured from.
    pub fn display(&self) -> &str {
        self.keyword("DISPLAY").unwrap_or("unknown display")
    }

    /// Display technology, e.g. "LED OLED" or "White LED IPS".
    pub fn technology(&self) -> &str {
        self.keyword("TECHNOLOGY").unwrap_or("unknown technology")
    }

    pub fn keyword(&self, name: &str) -> Option<&str> {
        self.keywords.get(name).map(String::as_str)
    }

    pub fn parse(text: &str) -> Result<Ccss, CcssError> {
        let mut lines = text.lines().map(str::trim);
        let first = lines.next().unwrap_or_default();
        if !first.starts_with("CCSS") {
            return Err(CcssError::NotCcss(first.to_owned()));
        }

        let mut keywords = HashMap::new();
        let mut fields: Vec<String> = Vec::new();
        let mut rows: Vec<Vec<f64>> = Vec::new();
        let mut section = Section::Header;

        for line in lines.filter(|l| !l.is_empty() && !l.starts_with('#')) {
            match (section, line) {
                (_, "BEGIN_DATA_FORMAT") => section = Section::Format,
                (_, "END_DATA_FORMAT") | (_, "END_DATA") => section = Section::Header,
                (_, "BEGIN_DATA") => section = Section::Data,
                (Section::Format, _) => fields.extend(line.split_whitespace().map(str::to_owned)),
                (Section::Data, _) => {
                    let row = line
                        .split_whitespace()
                        .map(|t| t.parse::<f64>().map_err(|_| CcssError::Number(t.to_owned())))
                        .collect::<Result<Vec<_>, _>>()?;
                    rows.push(row);
                }
                (Section::Header, _) => {
                    let (key, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
                    keywords.insert(key.to_owned(), value.trim().trim_matches('"').to_owned());
                }
            }
        }

        let number = |key: &'static str| -> Result<f64, CcssError> {
            keywords
                .get(key)
                .and_then(|v| v.parse().ok())
                .ok_or(CcssError::Keyword(key))
        };
        let start = number("SPECTRAL_START_NM")?;
        let end = number("SPECTRAL_END_NM")?;
        let bands = number("SPECTRAL_BANDS")? as usize;
        if bands < 2 {
            return Err(CcssError::Keyword("SPECTRAL_BANDS"));
        }
        let step = (end - start) / (bands - 1) as f64;

        // Columns named SPEC_xxx hold the spectral values; others (SAMPLE_ID)
        // are skipped.
        let spec_columns: Vec<usize> = fields
            .iter()
            .enumerate()
            .filter(|(_, f)| f.starts_with("SPEC_"))
            .map(|(i, _)| i)
            .collect();
        if spec_columns.len() != bands {
            return Err(CcssError::Keyword("SPECTRAL_BANDS"));
        }

        let spectra = rows
            .iter()
            .enumerate()
            .map(|(row, values)| {
                if values.len() != fields.len() {
                    return Err(CcssError::RowLength {
                        row: row + 1,
                        got: values.len(),
                        expected: fields.len(),
                    });
                }
                let s = spec_columns.iter().map(|&c| values[c]).collect();
                Ok(Spectrum::new(start, step, s))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if spectra.is_empty() {
            return Err(CcssError::Empty);
        }
        Ok(Ccss { keywords, spectra })
    }
}

/// Find CCSS files that other calibration tools have already put on this
/// computer (DisplayCAL's storage, ArgyllCMS's folders, this app's config
/// folder). Files with the same name are listed once.
pub fn discover_files() -> Vec<std::path::PathBuf> {
    use std::path::PathBuf;

    let mut roots: Vec<PathBuf> = Vec::new();
    // A portable folder carries its corrections next to colorprobe.
    if let Some(dir) = crate::portable::app_dir() {
        roots.push(dir.join("ccss"));
    }
    for var in ["APPDATA", "LOCALAPPDATA", "XDG_DATA_HOME"] {
        if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
            roots.push(base.join("DisplayCAL"));
            roots.push(base.join("ArgyllCMS"));
            roots.push(base.join("colorprobe"));
        }
    }
    // ArgyllCMS's oeminst installs system-wide files here.
    if let Some(base) = std::env::var_os("PROGRAMDATA").map(PathBuf::from) {
        roots.push(base.join("ArgyllCMS"));
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        roots.push(home.join(".local/share/DisplayCAL"));
        roots.push(home.join(".local/share/ArgyllCMS"));
    }

    let mut found: Vec<PathBuf> = Vec::new();
    let mut stack = roots;
    let mut visited = 0;
    while let Some(dir) = stack.pop() {
        visited += 1;
        if visited > 5000 {
            break; // don't wander forever through a huge tree
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for path in entries.flatten().map(|e| e.path()) {
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ccss"))
                && !found.iter().any(|f| f.file_name() == path.file_name())
            {
                found.push(path);
            }
        }
    }
    found.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    found
}

#[derive(Clone, Copy)]
enum Section {
    Header,
    Format,
    Data,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "CCSS\n\nDISPLAY \"Test panel\"\nTECHNOLOGY \"LED OLED\"\n\
        SPECTRAL_BANDS \"3\"\nSPECTRAL_START_NM \"400.0\"\nSPECTRAL_END_NM \"500.0\"\n\
        NUMBER_OF_FIELDS 4\nBEGIN_DATA_FORMAT\nSAMPLE_ID SPEC_400 SPEC_450 SPEC_500\n\
        END_DATA_FORMAT\nNUMBER_OF_SETS 2\nBEGIN_DATA\n1 0.1 0.2 0.3\n2 1e-3 0 -0.5\nEND_DATA\n";

    #[test]
    fn parses_sample() {
        let c = Ccss::parse(SAMPLE).unwrap();
        assert_eq!(c.display(), "Test panel");
        assert_eq!(c.technology(), "LED OLED");
        assert_eq!(c.spectra.len(), 2);
        assert_eq!(c.spectra[0].step_nm(), 50.0);
        assert_eq!(c.spectra[0].value_at(450.0), 0.2);
        assert_eq!(c.spectra[1].value_at(500.0), -0.5);
    }

    #[test]
    fn rejects_other_files() {
        assert!(matches!(Ccss::parse("CGATS.17\n"), Err(CcssError::NotCcss(_))));
    }
}
