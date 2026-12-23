//! Messages between the app and the patch window process.
//!
//! The patch window runs as a child process (`colorprobe patch-window`)
//! because it needs a swapchain format the GUI toolkit can't give it. The two
//! talk in plain text lines over stdin/stdout, which keeps the protocol easy
//! to read and to test by hand.
//!
//! App → window: `color srgb8 255 0 0`, `color scrgb 1.2 -0.04 -0.02`,
//! `title <text>`, `fullscreen 1`, `guard 1`, `quit`.
//!
//! Window → app: `ready <scrgb supported 0/1> <adapter name>`,
//! `monitor \\.\DISPLAY1`, `shown srgb8 255 0 0`, `fullscreen 0`, `closed`,
//! `covered <where it is>`, `clear`, `error <text>`.

/// The exact pixel value to put in the swapchain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SwapColor {
    /// 8-bit, no color space: an ordinary SDR swapchain.
    Srgb8([u8; 3]),
    /// 16-bit float linear scRGB (sRGB primaries, values may leave 0–1).
    ScRgb([f32; 3]),
}

/// A message from the app to the patch window.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Color(SwapColor),
    Title(String),
    Fullscreen(bool),
    /// A run is measuring the patch: put the window back if something hides
    /// it, and hide the mouse pointer over it.
    Guard(bool),
    Quit,
}

/// A message from the patch window to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    /// The window is up. Says whether scRGB output is possible on this GPU.
    Ready { scrgb_supported: bool, adapter: String },
    /// The window is now mostly on this monitor (GDI name).
    Monitor(String),
    /// This color has been handed to the screen.
    Shown(SwapColor),
    /// The middle of the window can't be seen: it is "minimized", or
    /// "behind" something.
    Covered(String),
    /// Nothing does any more.
    Clear,
    Fullscreen(bool),
    /// The user closed the window.
    Closed,
    Error(String),
}

fn parse_bool(s: Option<&str>) -> Option<bool> {
    match s? {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn parse_three<T: std::str::FromStr>(mut it: std::str::SplitWhitespace<'_>) -> Option<[T; 3]> {
    let r = it.next()?.parse().ok()?;
    let g = it.next()?.parse().ok()?;
    let b = it.next()?.parse().ok()?;
    Some([r, g, b])
}

/// The text after the first word, trimmed.
fn rest(line: &str) -> String {
    line.trim().split_once(' ').map(|(_, r)| r.trim().to_owned()).unwrap_or_default()
}

impl SwapColor {
    fn to_words(self) -> String {
        match self {
            SwapColor::Srgb8([r, g, b]) => format!("srgb8 {r} {g} {b}"),
            SwapColor::ScRgb([r, g, b]) => format!("scrgb {r} {g} {b}"),
        }
    }

    fn parse(mut words: std::str::SplitWhitespace<'_>) -> Option<SwapColor> {
        match words.next()? {
            "srgb8" => parse_three(words).map(SwapColor::Srgb8),
            "scrgb" => parse_three(words).map(SwapColor::ScRgb),
            _ => None,
        }
    }
}

impl Command {
    pub fn to_line(&self) -> String {
        match self {
            Command::Color(c) => format!("color {}", c.to_words()),
            Command::Title(t) => format!("title {}", t.replace('\n', " ")),
            Command::Fullscreen(on) => format!("fullscreen {}", u8::from(*on)),
            Command::Guard(on) => format!("guard {}", u8::from(*on)),
            Command::Quit => "quit".into(),
        }
    }

    pub fn parse(line: &str) -> Option<Command> {
        let mut it = line.split_whitespace();
        match it.next()? {
            "color" => SwapColor::parse(it).map(Command::Color),
            "title" => Some(Command::Title(rest(line))),
            "fullscreen" => parse_bool(it.next()).map(Command::Fullscreen),
            "guard" => parse_bool(it.next()).map(Command::Guard),
            "quit" => Some(Command::Quit),
            _ => None,
        }
    }
}

impl Report {
    pub fn to_line(&self) -> String {
        match self {
            Report::Ready { scrgb_supported, adapter } => format!("ready {} {adapter}", u8::from(*scrgb_supported)),
            Report::Monitor(name) => format!("monitor {name}"),
            Report::Shown(c) => format!("shown {}", c.to_words()),
            Report::Covered(why) => format!("covered {}", why.replace('\n', " ")),
            Report::Clear => "clear".into(),
            Report::Fullscreen(on) => format!("fullscreen {}", u8::from(*on)),
            Report::Closed => "closed".into(),
            Report::Error(e) => format!("error {}", e.replace('\n', " ")),
        }
    }

    pub fn parse(line: &str) -> Option<Report> {
        let mut it = line.split_whitespace();
        match it.next()? {
            "ready" => {
                let scrgb_supported = parse_bool(it.next())?;
                let adapter = it.collect::<Vec<_>>().join(" ");
                Some(Report::Ready { scrgb_supported, adapter })
            }
            "monitor" => Some(Report::Monitor(rest(line))),
            "shown" => SwapColor::parse(it).map(Report::Shown),
            "covered" => Some(Report::Covered(rest(line))),
            "clear" => Some(Report::Clear),
            "fullscreen" => parse_bool(it.next()).map(Report::Fullscreen),
            "closed" => Some(Report::Closed),
            "error" => Some(Report::Error(rest(line))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_round_trip() {
        for c in [
            Command::Color(SwapColor::Srgb8([255, 0, 7])),
            Command::Color(SwapColor::ScRgb([1.2249, -0.042, 0.0])),
            Command::Title("colorprobe patch — Rec.2020 1.00, 0.00, 0.00".into()),
            Command::Fullscreen(true),
            Command::Guard(true),
            Command::Quit,
        ] {
            assert_eq!(Command::parse(&c.to_line()), Some(c));
        }
    }

    #[test]
    fn reports_round_trip() {
        for r in [
            Report::Ready {
                scrgb_supported: true,
                adapter: "NVIDIA GeForce RTX 4080".into(),
            },
            Report::Monitor(r"\\.\DISPLAY2".into()),
            Report::Shown(SwapColor::Srgb8([1, 2, 3])),
            Report::Shown(SwapColor::ScRgb([1.2249, -0.042, 0.0])),
            Report::Covered("behind the Start menu".into()),
            Report::Clear,
            Report::Fullscreen(false),
            Report::Closed,
            Report::Error("no adapter".into()),
        ] {
            assert_eq!(Report::parse(&r.to_line()), Some(r));
        }
    }

    #[test]
    fn junk_is_ignored() {
        assert_eq!(Command::parse("color srgb8 1 2"), None);
        assert_eq!(Command::parse("dance"), None);
        assert_eq!(Report::parse(""), None);
    }
}
