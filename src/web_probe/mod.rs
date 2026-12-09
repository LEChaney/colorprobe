//! The web probe: a small HTTP server that shows test patches in any
//! browser on the local network, so the colorimeter can measure phones,
//! tablets, handhelds and other computers, not just this PC's displays.
//!
//! The device opens `http://<this PC>:<port>/`. The page polls for the
//! current patch, draws it, and tells the server once it is on screen; the
//! app then measures. Patches can be plain CSS colors (including
//! `color(display-p3 …)` and `color(rec2020 …)`), or PNG images, which can
//! be tagged with `cICP` to ask for HDR: PQ-encoded BT.2020 pixels request an
//! absolute luminance in cd/m².
//!
//! The page also reports what the browser says about the screen
//! (`color-gamut`, `dynamic-range`, size, user agent).

pub mod analysis;
pub mod png;
pub mod suite;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use png::{Primaries, Transfer};

use crate::color::rgb_space::TransferFunction;

/// What the page should show.
#[derive(Debug, Clone, PartialEq)]
pub enum WebPatch {
    /// A CSS color, e.g. `rgb(128 128 128)` or `color(display-p3 1 0 0)`.
    Css(String),
    /// An 8-bit PNG, untagged (sRGB by the web's rules) or tagged.
    Png8 { rgb: [u8; 3], tag: Option<(Primaries, Transfer)> },
    /// A 16-bit PNG, usually tagged (e.g. BT.2020 + PQ for HDR).
    Png16 { rgb: [u16; 3], tag: Option<(Primaries, Transfer)> },
    /// A gray square with a crosshair, for placing the sensor.
    Target,
}

impl WebPatch {
    /// A neutral (D65) gray at an absolute luminance, as a BT.2020 PQ PNG.
    pub fn pq_gray(nits: f64) -> WebPatch {
        let code = (TransferFunction::Pq.encode(nits / 10_000.0) * 65_535.0).round() as u16;
        WebPatch::Png16 { rgb: [code; 3], tag: Some((Primaries::Bt2020, Transfer::Pq)) }
    }

    /// An 8-bit gray as a CSS color (sRGB).
    pub fn css_gray(level: u8) -> WebPatch {
        WebPatch::Css(format!("rgb({level} {level} {level})"))
    }

    /// Short description for logs.
    /// Plain SDR white (CSS white or an untagged white PNG): measured several
    /// times per run, so it shows whether the screen's brightness drifted.
    pub fn is_sdr_white(&self) -> bool {
        match self {
            WebPatch::Css(c) => c == "#fff" || c == "rgb(255 255 255)",
            WebPatch::Png8 { rgb: [255, 255, 255], tag: None } => true,
            _ => false,
        }
    }

    pub fn label(&self) -> String {
        match self {
            WebPatch::Css(c) => format!("CSS {c}"),
            WebPatch::Png8 { rgb, tag } => format!("PNG8 {rgb:?} {}", tag_label(*tag)),
            WebPatch::Png16 { rgb, tag } => format!("PNG16 {rgb:?} {}", tag_label(*tag)),
            WebPatch::Target => "positioning target".into(),
        }
    }

    fn png(&self) -> Option<Vec<u8>> {
        match self {
            WebPatch::Css(_) | WebPatch::Target => None,
            WebPatch::Png8 { rgb, tag } => Some(png::solid8(*rgb, 16, *tag)),
            WebPatch::Png16 { rgb, tag } => Some(png::solid16(*rgb, 16, *tag)),
        }
    }
}

fn tag_label(tag: Option<(Primaries, Transfer)>) -> String {
    tag.map_or("untagged".into(), |(p, t)| format!("{p:?}/{t:?}"))
}

/// What the browser reported about itself, as sent (JSON).
#[derive(Debug, Clone, PartialEq)]
pub struct ClientInfo {
    pub address: String,
    pub json: String,
}

impl ClientInfo {
    /// A field from the JSON, as text (good enough for flat string/bool values).
    pub fn field(&self, name: &str) -> Option<String> {
        let key = format!("\"{name}\":");
        let rest = &self.json[self.json.find(&key)? + key.len()..];
        let rest = rest.trim_start();
        if let Some(s) = rest.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = s.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => out.extend(chars.next()),
                    '"' => break,
                    c => out.push(c),
                }
            }
            Some(out)
        } else {
            Some(rest.split([',', '}']).next()?.trim().to_owned())
        }
    }
}

#[derive(Default)]
struct State {
    seq: u64,
    patch: Option<WebPatch>,
    area: f64,
    png: Option<Vec<u8>>,
    shown: u64,
    client: Option<ClientInfo>,
    last_poll: Option<Instant>,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

/// A running web probe server.
pub struct WebProbe {
    shared: Arc<Shared>,
    port: u16,
    /// Listening only on this PC (loopback)?
    local_only: bool,
}

const PAGE: &str = include_str!("page.html");

impl WebProbe {
    /// Listen at `bind` (e.g. "0.0.0.0" for every network interface, or
    /// "127.0.0.1" for this PC only) and `port` (0 = any free port).
    pub fn start(bind: &str, port: u16) -> std::io::Result<WebProbe> {
        let listener = TcpListener::bind((bind, port))?;
        let port = listener.local_addr()?.port();
        let local_only = listener.local_addr()?.ip().is_loopback();
        let shared = Arc::new(Shared {
            state: Mutex::new(State { area: 1.0, ..State::default() }),
            changed: Condvar::new(),
        });
        let s = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let s = s.clone();
                std::thread::spawn(move || {
                    let _ = handle(stream, &s);
                });
            }
        });
        Ok(WebProbe { shared, port, local_only })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Addresses a device on the network can open.
    pub fn urls(&self) -> Vec<String> {
        let mut urls = Vec::new();
        // Connecting a UDP socket sends nothing; it just picks the outgoing interface.
        if !self.local_only
            && let Ok(sock) = UdpSocket::bind("0.0.0.0:0")
            && sock.connect("192.0.2.1:9").is_ok()
            && let Ok(addr) = sock.local_addr()
        {
            urls.push(format!("http://{}:{}/", addr.ip(), self.port));
        }
        urls.push(format!("http://localhost:{}/", self.port));
        urls
    }

    /// Ask the page to show a patch covering `area` (0..1) of the screen,
    /// centered on black. Returns its sequence number for [`WebProbe::shown`].
    pub fn set(&self, patch: &WebPatch, area: f64) -> u64 {
        let seq = {
            let Ok(mut st) = self.shared.state.lock() else { return 0 };
            st.seq += 1;
            st.png = patch.png();
            st.patch = Some(patch.clone());
            st.area = area.clamp(0.01, 1.0);
            st.seq
        };
        self.shared.changed.notify_all();
        seq
    }

    /// Has the page drawn patch `seq` (or a later one)?
    pub fn shown(&self, seq: u64) -> bool {
        self.shared.state.lock().is_ok_and(|st| st.shown >= seq)
    }

    /// Show a patch (see [`WebProbe::set`]) and wait until the page says it is drawn.
    pub fn show(&self, patch: &WebPatch, area: f64, timeout: Duration) -> Result<(), String> {
        let seq = self.set(patch, area);
        let deadline = Instant::now() + timeout;
        let mut st = self.shared.state.lock().map_err(|_| "server state poisoned")?;
        while st.shown < seq {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err("the browser did not show the patch in time (is the page still open?)".into());
            }
            st = self.shared.changed.wait_timeout(st, left).map_err(|_| "server state poisoned")?.0;
        }
        Ok(())
    }

    /// Wait until a browser has connected and reported itself.
    pub fn wait_for_client(&self, timeout: Duration) -> Option<ClientInfo> {
        let deadline = Instant::now() + timeout;
        let mut st = self.shared.state.lock().ok()?;
        while st.client.is_none() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            st = self.shared.changed.wait_timeout(st, left).ok()?.0;
        }
        st.client.clone()
    }

    /// The last client report, and how long ago the page last polled.
    pub fn client(&self) -> (Option<ClientInfo>, Option<Duration>) {
        self.shared
            .state
            .lock()
            .map(|st| (st.client.clone(), st.last_poll.map(|t| t.elapsed())))
            .unwrap_or((None, None))
    }
}

fn handle(stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let peer = stream.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("/"));
    let mut length = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            length = v.trim().parse().unwrap_or(0).min(64 * 1024);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let (path, query) = target.split_once('?').unwrap_or((target, ""));

    let mut out = stream;
    match (method, path) {
        ("GET", "/") => respond(&mut out, "200 OK", "text/html; charset=utf-8", PAGE.as_bytes()),
        ("GET", "/state") => {
            let json = {
                let mut st = shared.state.lock().map_err(|_| std::io::Error::other("poisoned"))?;
                st.last_poll = Some(Instant::now());
                state_json(&st)
            };
            respond(&mut out, "200 OK", "application/json", json.as_bytes())
        }
        ("GET", p) if p.starts_with("/patch/") => {
            let seq: u64 = p.trim_start_matches("/patch/").trim_end_matches(".png").parse().unwrap_or(0);
            let png = shared.state.lock().ok().and_then(|st| (st.seq == seq).then(|| st.png.clone()).flatten());
            match png {
                Some(png) => respond(&mut out, "200 OK", "image/png", &png),
                None => respond(&mut out, "404 Not Found", "text/plain", b"gone"),
            }
        }
        ("POST", "/shown") => {
            let seq: u64 = query.strip_prefix("seq=").and_then(|s| s.parse().ok()).unwrap_or(0);
            if let Ok(mut st) = shared.state.lock() {
                st.shown = st.shown.max(seq);
            }
            shared.changed.notify_all();
            respond(&mut out, "204 No Content", "text/plain", b"")
        }
        ("POST", "/info") => {
            if let Ok(mut st) = shared.state.lock() {
                st.client = Some(ClientInfo { address: peer, json: String::from_utf8_lossy(&body).into_owned() });
            }
            shared.changed.notify_all();
            respond(&mut out, "204 No Content", "text/plain", b"")
        }
        _ => respond(&mut out, "404 Not Found", "text/plain", b"not found"),
    }
}

fn respond(out: &mut TcpStream, status: &str, kind: &str, body: &[u8]) -> std::io::Result<()> {
    write!(
        out,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    out.write_all(body)?;
    out.flush()
}

fn state_json(st: &State) -> String {
    let area = st.area;
    match &st.patch {
        None => format!("{{\"seq\":{},\"kind\":\"none\",\"area\":{area}}}", st.seq),
        Some(WebPatch::Css(css)) => {
            let css: String = css.chars().filter(|c| !matches!(c, '"' | '\\' | '<' | '>')).collect();
            format!("{{\"seq\":{},\"kind\":\"css\",\"css\":\"{css}\",\"area\":{area}}}", st.seq)
        }
        Some(WebPatch::Target) => format!("{{\"seq\":{},\"kind\":\"target\",\"area\":{area}}}", st.seq),
        Some(_) => format!("{{\"seq\":{0},\"kind\":\"img\",\"src\":\"/patch/{0}.png\",\"area\":{area}}}", st.seq),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pq_gray_codes() {
        // 100 cd/m² is PQ code ≈ 0.508; 10000 is 1.0.
        let WebPatch::Png16 { rgb, .. } = WebPatch::pq_gray(100.0) else { panic!() };
        assert!((f64::from(rgb[0]) / 65535.0 - 0.508).abs() < 0.001);
        let WebPatch::Png16 { rgb, .. } = WebPatch::pq_gray(10_000.0) else { panic!() };
        assert_eq!(rgb[0], 65535);
    }

    #[test]
    fn reads_client_fields() {
        let c = ClientInfo { address: "x".into(), json: r#"{"ua":"Mozilla \"x\"","hdr":true,"dpr":3}"#.into() };
        assert_eq!(c.field("ua").as_deref(), Some("Mozilla \"x\""));
        assert_eq!(c.field("hdr").as_deref(), Some("true"));
        assert_eq!(c.field("dpr").as_deref(), Some("3"));
    }

    #[test]
    fn serves_a_patch_end_to_end() {
        let probe = WebProbe::start("127.0.0.1", 0).unwrap();
        let port = probe.port();
        let get = |path: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut r = Vec::new();
            s.read_to_end(&mut r).unwrap();
            String::from_utf8_lossy(&r).into_owned()
        };
        assert!(get("/").contains("colorprobe"));
        // A fake browser: acknowledge whatever is current.
        std::thread::spawn(move || {
            for _ in 0..50 {
                std::thread::sleep(Duration::from_millis(20));
                let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(s, "GET /state HTTP/1.1\r\n\r\n").unwrap();
                let mut r = String::new();
                s.read_to_string(&mut r).unwrap();
                if let Some(i) = r.find("\"seq\":") {
                    let seq: String = r[i + 6..].chars().take_while(char::is_ascii_digit).collect();
                    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
                    write!(s, "POST /shown?seq={seq} HTTP/1.1\r\nContent-Length: 0\r\n\r\n").unwrap();
                    let _ = s.read_to_end(&mut Vec::new());
                }
            }
        });
        probe.show(&WebPatch::pq_gray(203.0), 0.1, Duration::from_secs(5)).unwrap();
        assert!(get("/state").contains("\"kind\":\"img\""));
        assert!(get("/patch/1.png").contains("image/png"));
    }
}
