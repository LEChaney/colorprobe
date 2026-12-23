//! Turning sensor ticks into sensor frequencies.
//!
//! Inside the instrument are three light-to-frequency converters, each behind
//! a different colored filter. Each one outputs a square wave whose
//! frequency is proportional to how much light reaches it. So "measuring"
//! means finding three frequencies, in Hz. There are two ways to do that:
//!
//! * **Frequency mode** — count edges for a fixed time. Great for bright
//!   patches (lots of edges, good precision), poor for dark ones (a handful
//!   of edges means big rounding error).
//! * **Period mode** — wait for a fixed number of edges and time how long it
//!   took using the 12 MHz clock. Precise for dark patches, but the wait can
//!   be long when there is almost no light.
//!
//! The instrument picks between them per channel: count first, then time the
//! edges of every channel whose count is too coarse. Nearly dark channels are
//! counted for longer in between, because timing a channel that sees no
//! light at all never finishes.
//!
//! The pure helper functions are separate from the code that talks to the
//! device so they can be unit tested.

use std::time::Duration;

use super::protocol::CLOCK_HZ;

/// Above this frequency a sensor is close to saturating (≈16 000 cd/m²
/// according to ArgyllCMS). Readings this high are not trustworthy.
pub const SATURATION_HZ: f64 = 250_000.0;

/// A count can be off by one edge. From this many on that hardly matters
/// (0.05%); below, the channel is measured again in period mode.
pub const EXACT_EDGES: u32 = 2000;

/// Below this count a channel is dim: its edges are timed for longer, to
/// average out noise.
pub const DIM_EDGES: u32 = 200;

/// Below this count they are timed for as long as the settings allow.
pub const VERY_DIM_EDGES: u32 = 20;

/// Below this count it is unclear how dim a channel is, or whether it sees
/// any light. It is counted again for longer, up to twice.
pub const FEW_EDGES: u32 = 3;

/// Fewer edges than this in the longer count are too few to time.
pub const MIN_TIMED_EDGES: u32 = 4;

/// Settings for one measurement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeasureSettings {
    /// Integration time for the frequency-mode pass.
    pub integration: Duration,
    /// Longest time we are willing to spend on a dark channel.
    pub max_dark_time: Duration,
    /// Re-measure dim channels in period mode.
    pub adaptive: bool,
}

impl MeasureSettings {
    /// For room light. Lamps on mains power flicker at 100 or 120 Hz, and
    /// half a second averages over a whole number of both cycles.
    pub fn ambient() -> Self {
        Self {
            integration: Duration::from_millis(500),
            ..Self::default()
        }
    }
}

impl Default for MeasureSettings {
    fn default() -> Self {
        Self {
            // ArgyllCMS's default. Long enough to average over the refresh
            // flicker of most displays.
            integration: Duration::from_millis(200),
            max_dark_time: Duration::from_secs(3),
            adaptive: true,
        }
    }
}

/// How a channel's frequency was obtained, for display to the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelMethod {
    /// Counted `edges` sensor edges during the integration time.
    Frequency { edges: u32 },
    /// Timed `edges` sensor edges, which took `ticks` clock ticks.
    Period { edges: u16, ticks: u32 },
}

/// The result of one raw measurement: three sensor frequencies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SensorReading {
    /// Sensor output frequency per channel (R, G, B filter), in Hz.
    pub hz: [f64; 3],
    pub methods: [ChannelMethod; 3],
    /// True when any channel was near saturation.
    pub saturated: bool,
    /// Whether the light stayed the same during the reading.
    pub steady: bool,
}

/// Integration time in 12 MHz clock ticks.
pub fn duration_to_ticks(d: Duration) -> u32 {
    (d.as_secs_f64() * CLOCK_HZ).round() as u32
}

/// Frequency-mode counts to Hz.
///
/// The count includes both rising and falling edges, so there are two edges
/// per cycle of the square wave — hence the factor ½.
pub fn frequency_mode_hz(edges: u32, integration_s: f64) -> f64 {
    0.5 * f64::from(edges) / integration_s
}

/// Does a count agree with the frequency measured around the same time? A
/// flickering screen makes counts vary by a few percent, and a count can
/// always be off by an edge or two.
pub fn count_agrees(edges: u32, integration_s: f64, hz: f64) -> bool {
    let expected = 2.0 * hz * integration_s;
    (f64::from(edges) - expected).abs() <= 2.0 + 0.05 * expected
}

/// Period-mode result to Hz: `edges` edges took `ticks` clock ticks.
pub fn period_mode_hz(edges: u16, ticks: u32) -> f64 {
    if ticks == 0 {
        return 0.0;
    }
    0.5 * f64::from(edges) * CLOCK_HZ / f64::from(ticks)
}

/// Choose the number of edges for a period measurement that should take about
/// `target_s` seconds given an estimated frequency. The device wants an even
/// count between 2 and 65534.
pub fn edges_for_target(estimated_hz: f64, target_s: f64) -> u16 {
    let wanted = (2.0 * estimated_hz * target_s).floor();
    let clamped = wanted.clamp(2.0, 65534.0) as u16;
    clamped & !1
}

/// A single edge can come from a sensor in the dark that happened to switch
/// just then, so it isn't evidence of light.
pub fn without_stray_edge(count: u32) -> u32 {
    if count <= 1 { 0 } else { count }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequency_conversion() {
        // 2000 edges in 0.2 s = 1000 cycles in 0.2 s = 5000 Hz.
        assert_eq!(frequency_mode_hz(2000, 0.2), 5000.0);
    }

    #[test]
    fn period_conversion() {
        // 2 edges (one cycle) in 12 000 ticks (1 ms) = 1000 Hz.
        assert_eq!(period_mode_hz(2, 12_000), 1000.0);
        assert_eq!(period_mode_hz(2, 0), 0.0);
    }

    #[test]
    fn edge_choice_is_even_and_clamped() {
        assert_eq!(edges_for_target(0.1, 1.0), 2);
        assert_eq!(edges_for_target(1e9, 1.0), 65534);
        assert_eq!(edges_for_target(10.5, 1.0) % 2, 0);
        assert_eq!(edges_for_target(100.0, 1.0), 200);
    }

    #[test]
    fn ticks() {
        assert_eq!(duration_to_ticks(Duration::from_millis(200)), 2_400_000);
    }
}
