//! What a room light reading means, mostly for the display standing in it.

use std::f64::consts::PI;

use crate::color::temperature;
use crate::color::xyz::Xyz;

use super::reading::{Context, Insight, Tone};

/// sRGB's reference viewing room, in lux (IEC 61966-2-1).
const SRGB_ROOM_LUX: f64 = 64.0;
/// Below this, the color of the light is mostly sensor noise.
const MIN_LUX_FOR_COLOR: f64 = 0.5;

/// Luminance in cd/m² of a perfectly white matte surface lit by `lux`.
///
/// A matte surface spreads the light it receives evenly over the half sphere
/// in front of it, which works out to a division by π.
pub fn paper_white_nits(lux: f64) -> f64 {
    lux / PI
}

/// Describe an illuminance with everyday reference points.
pub fn describe_lux(lux: f64) -> &'static str {
    match lux {
        l if l < 1.0 => "practically dark",
        l if l < 20.0 => "a dark room, like a home cinema",
        l if l < 100.0 => "a dimly lit room",
        l if l < 300.0 => "normal home lighting",
        l if l < 750.0 => "a well-lit office or desk",
        l if l < 2_000.0 => "a very bright room, or a spot near a window",
        l if l < 25_000.0 => "daylight without direct sun",
        _ => "direct sunlight",
    }
}

/// Explain a reading taken through the diffuser. `xyz.y` is in lux.
pub fn explain(ctx: &Context, xyz: Xyz) -> Vec<Insight> {
    let lux = xyz.y.max(0.0);
    let paper = paper_white_nits(lux);
    let mut out = vec![Insight::new(
        "Room brightness",
        format!(
            "{lux:.1} lux: {}. Lux counts the light falling on a surface, while cd/m² counts the \
             light coming off it. sRGB was designed for a {SRGB_ROOM_LUX:.0} lux room.",
            describe_lux(lux)
        ),
        Tone::Info,
    )];
    out.push(light_color(ctx, xyz));
    out.push(Insight::new(
        "White paper in this light",
        format!(
            "About {paper:.0} cd/m² (lux ÷ π), a little less for real paper. A screen white of that \
             brightness matches paper lying where the sensor is, which is what you want when \
             comparing with prints. For everything else, a brighter screen is fine."
        ),
        Tone::Info,
    ));
    out.push(Insight::new(
        "Effect on your screen's black",
        format!(
            "If this light falls on the screen, every 1% the screen's surface scatters back adds \
             {:.2} cd/m² to everything it shows. Blacks suffer most. Readings with the sensor flat on \
             the screen don't include this, because the sensor blocks the room's light.",
            paper * 0.01
        ),
        Tone::Info,
    ));
    out
}

fn light_color(ctx: &Context, xyz: Xyz) -> Insight {
    const HEADING: &str = "Color of the light";
    let Some(xy) = xyz.xy().filter(|_| xyz.y >= MIN_LUX_FOR_COLOR) else {
        return Insight::new(HEADING, "Too little light to tell its color.", Tone::Warning);
    };
    let Some(cct) = temperature::cct(&ctx.observer, xy).filter(|c| c.duv.abs() < 0.02) else {
        return Insight::new(
            HEADING,
            format!("xy ({:.4}, {:.4}): a colored light, too far from white for a color temperature.", xy.x, xy.y),
            Tone::Info,
        );
    };
    let (name, screen) = match cct.kelvin {
        k if k < 3500.0 => ("warm, like an incandescent lamp", "A D65 screen looks bluish next to things lit by it"),
        k if k < 5500.0 => ("neutral white", "A D65 screen looks slightly bluish next to things lit by it"),
        k if k < 7500.0 => ("daylight white", "A D65 screen looks about the same white"),
        _ => ("bluish, like a clear sky", "A D65 screen looks slightly yellowish next to things lit by it"),
    };
    let tint = match cct.duv {
        d if d > 0.006 => ", with a green tint",
        d if d < -0.006 => ", with a pink tint",
        _ => "",
    };
    Insight::new(
        HEADING,
        format!(
            "≈{:.0} K (Duv {:+.4}): {name}{tint}. {screen}. D65 is still the right calibration target, \
             because images and websites are made for it.",
            cct.kelvin, cct.duv
        ),
        Tone::Info,
    )
}

/// How to use the paint colors of [`crate::color::paint`] (heading, text).
pub const PAINTING: &[(&str, &str)] = &[
    (
        "What the reading is",
        "The dome collects light from the whole half sphere in front of it and counts light from the \
         side less, by the cosine of its angle. A matte surface does the same, so this is the light a \
         matte surface gets when it faces the same way as the dome, in the same place.",
    ),
    (
        "How to paint with it",
        "Fill a multiply layer with this color over the material's own color, painted as it looks in \
         neutral white light. In an ordinary sRGB document use the sRGB values. In a linear document \
         (gamma 1.0) type the linear ones. The two give nearly the same picture, but ordinary \
         documents come out slightly too light in the darkest tones.",
    ),
    (
        "Several surfaces",
        "Turn the dome to face the way each surface faces. Measure the brightest one first and make it \
         the full light; the others then come out darker and tinted in the right proportion. Without a \
         full light, each reading is scaled to be as bright as paint allows, so only its color counts.",
    ),
    (
        "White balance",
        "Off: the light keeps its color, as a daylight-balanced camera would record it. On: the full \
         light counts as white, as it looks once your eyes have adapted, and other light is tinted \
         relative to it. In a warm lit room, light from a window then turns blue.",
    ),
    (
        "What it leaves out",
        "Highlights and reflections, which depend on where you look from, and light that shines \
         through skin or leaves. Lamps with uneven spectra can also shift some materials' colors in a \
         way three channels can't predict.",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explains_a_warm_living_room() {
        // A real reading by ArgyllCMS's spotread -a: 172.5 lux, 3018 K.
        let insights = explain(&Context::new(), Xyz { x: 185.289, y: 172.450, z: 65.998 });
        assert!(insights[0].text.contains("normal home lighting"), "{}", insights[0].text);
        assert!(insights[1].text.contains("≈30"), "{}", insights[1].text);
        assert!(insights[1].text.contains("warm"));
        assert!(insights[2].text.contains("55 cd/m²"), "{}", insights[2].text);
    }

    #[test]
    fn darkness_has_no_color() {
        let insights = explain(&Context::new(), Xyz { x: 0.0, y: 0.0, z: 0.0 });
        assert_eq!(insights[1].tone, Tone::Warning);
    }
}
