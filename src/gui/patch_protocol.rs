//! Messages between the app and the patch window process.
//!
//! The patch window runs as a child process (`colorprobe patch-window`)
//! because it needs a swapchain format the GUI toolkit can't give it. The two
//! talk in plain text lines over stdin/stdout, which keeps the protocol easy
//! to read and to test by hand.
//!
//! App → window: `color srgb8 255 0 0`, `color scrgb 1.2 -0.04 -0.02`,
//! `title <text>`, `fullscreen 1`, `quit`.
//!
//! Window → app: `ready <scrgb supported 0/1> <adapter name>`,
//! `monitor \\.\DISPLAY1`, `fullscreen 0`, `closed`, `error <text>`.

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
    Quit,
}

/// A message from the patch window to the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    /// The window is up. Says whether scRGB output is possible on this GPU.
    Ready { scrgb_supported: bool, adapter: String },
    /// The window is now mostly on this monitor (GDI name).
    Monitor(String),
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

impl Command {
    pub fn to_line(&self) -> String {
        match self {
            Command::Color(SwapColor::Srgb8([r, g, b])) => format!("color srgb8 {r} {g} {b}"),
            Command::Color(SwapColor::ScRgb([r, g, b])) => format!("color scrgb {r} {g} {b}"),
            Command::Title(t) => format!("title {}", t.replace('\n', " ")),
            Command::Fullscreen(on) => format!("fullscreen {}", u8::from(*on)),
            Command::Quit => "quit".into(),
        }
    }

    pub fn parse(line: &str) -> Option<Command> {
        let mut it = line.split_whitespace();
        match it.next()? {
            "color" => match it.next()? {
                "srgb8" => parse_three(it).map(|c| Command::Color(SwapColor::Srgb8(c))),
                "scrgb" => parse_three(it).map(|c| Command::Color(SwapColor::ScRgb(c))),
                _ => None,
            },
            "title" => Some(Command::Title(rest(line))),
            "fullscreen" => parse_bool(it.next()).map(Command::Fullscreen),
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
