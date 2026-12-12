//! Plain-language notes for the Color spaces tab: what each coordinate
//! system is, and what each adaptation model does.

use crate::color::adaptation::{Coordinates, Method};

/// A short explanation of a coordinate system.
pub fn coordinates(c: Coordinates) -> &'static str {
    match c {
        Coordinates::Xyz => {
            "XYZ is the standard observer's matching space. Two lights with the same X, Y, Z look \
             identical side by side. Y is luminance; X and Z were chosen so every visible color is \
             positive, which makes them 'imaginary' primaries no light can produce on its own. The \
             colored curve is pure single-wavelength light of equal power: every color you can see \
             is a positive mix of these, so the rays from black through the curve enclose all \
             visible colors. Display gamuts are tilted boxes inside that cone."
        }
        Coordinates::XyY => {
            "xyY splits XYZ into chromaticity (x, y: which color, regardless of brightness) and \
             luminance Y. Flatten it along Y and you get the familiar horseshoe diagram. It is \
             not linear: straight mixes of two lights stay straight in x, y, but the solid bends, \
             and black has no chromaticity at all (it sits under white here)."
        }
        Coordinates::CieRgb => {
            "CIE 1931 RGB is what the original experiments measured: how much of three real \
             lights (700, 546.1 and 435.8 nm) an observer needed to match each wavelength. Some \
             colors needed a negative amount of red, meaning red had to be added to the target \
             instead. You can see the curve dip below zero on the R axis. XYZ is a linear \
             transform of this space chosen to remove those negatives."
        }
        Coordinates::Cones => {
            "Cone responses: how strongly the long (L), medium (M) and short (S) wavelength cones \
             in the eye respond, here the Hunt–Pointer–Estevez estimate. Still a linear transform \
             of XYZ. L and M overlap heavily, so most colors sit close to the L = M plane; S is \
             almost independent. Adaptation is the eye turning each cone's gain up or down, so in \
             this space it is a simple stretch along each axis."
        }
        Coordinates::Bradford => {
            "Bradford's space looks like cones, but it was fitted (Lam, 1985) to experiments where \
             people matched colors seen under one light to colors under another. Its channels are \
             'sharpened': narrower and less overlapping than real cones, which even goes negative \
             in places. With these channels a plain per-axis scaling predicts how colors look \
             after adaptation best, so ICC profiles use it."
        }
        Coordinates::Lab => {
            "CIELAB stretches XYZ so that equal distances look roughly equally different. L* is \
             lightness (black 0 to white 100, drawn here as 0 to 1), a* runs green to red and b* \
             blue to yellow, so every gray sits on the central axis. It is not linear: a cube root \
             squeezes the bright end and spreads out the dark one, so the gamut boxes bend, and \
             mixes of two lights are no longer straight lines. Lab needs a white to count as \
             neutral. Here that is the viewer's white below (so with D65 chosen, D65 sits on the \
             gray axis). Lab itself adapts by scaling X, Y and Z, the weakest model; this view \
             adapts first with the model you pick. Color differences (ΔE) are measured in Lab."
        }
    }
}

/// A short explanation of an adaptation model.
pub fn method(m: Method) -> &'static str {
    match m {
        Method::Bradford => {
            "Converts to Bradford's sharpened cones, multiplies each channel by its gain, converts \
             back. View it in Bradford coordinates and everything only stretches along the axes; \
             view it in XYZ and the same operation shears it. ICC profiles use this to restate \
             colors for a D50-adapted eye."
        }
        Method::VonKries => {
            "The same recipe with real cone responses. Close to Bradford, slightly worse at predicting \
             what people actually see."
        }
        Method::XyzScaling => {
            "Scales X, Y and Z directly. The viewer's white still lands on E, but because X mixes \
             the cones together, saturated colors go to the wrong places. Compare with Bradford."
        }
    }
}
