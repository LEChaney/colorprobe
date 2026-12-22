//! Background explanations shown in the "Learn" tab and by `colorprobe explain`.
//!
//! Each topic is plain text so it can be shown in the GUI and the terminal
//! alike. Keep the writing concrete: tie every idea to something the user
//! can measure with this app.

/// One explanation topic.
#[derive(Debug, Clone, Copy)]
pub struct Topic {
    /// Short id for the command line, e.g. `primaries`.
    pub id: &'static str,
    pub title: &'static str,
    /// One-line summary.
    pub summary: &'static str,
    /// Sections of (heading, text). Paragraphs are separated by blank lines.
    pub sections: &'static [(&'static str, &'static str)],
}

/// All topics, in a sensible reading order.
pub fn all() -> &'static [Topic] {
    TOPICS
}

/// Look up a topic by id.
pub fn find(id: &str) -> Option<&'static Topic> {
    TOPICS.iter().find(|t| t.id.eq_ignore_ascii_case(id))
}

/// The id of the topic the Learn tab adds figures to, one per section.
pub const MATCHING: &str = "matching";

const TOPICS: &[Topic] = &[
    Topic {
        id: "measuring",
        title: "What the colorimeter actually measures",
        summary: "Three filtered light sensors, a matrix, and out comes XYZ.",
        sections: &[
            (
                "Inside the puck",
                "The Display Pro HL contains three light-to-frequency sensors, each behind a \
                 different colored glass filter (roughly reddish, greenish and bluish). Each \
                 sensor outputs a square wave whose frequency rises with the amount of light \
                 it receives. The instrument reports nothing but these three frequencies, in \
                 Hz. The \"Sensor\" tab shows them raw.",
            ),
            (
                "From frequencies to XYZ",
                "The filters were designed to imitate the human eye's three color matching \
                 functions (often written x-bar, y-bar and z-bar). If they matched perfectly, the three frequencies would \
                 be X, Y and Z after a simple scale. They match only approximately, so the \
                 software multiplies the three frequencies by a 3×3 matrix to estimate XYZ.\n\n\
                 XYZ is the standard way to describe a light as an average human sees it. Y is \
                 luminance (brightness) in cd/m², also called nits. X and Z together with Y \
                 carry the color.",
            ),
            (
                "What it cannot tell you",
                "A colorimeter does not see the spectrum. Two lights with very different \
                 spectra can give the same three sensor readings. That is why the matrix has \
                 to be chosen to suit the display (see \"Spectral corrections\"). A \
                 spectrometer, which measures power wavelength by wavelength, does not have \
                 this problem, but it is slower, noisier in the dark and far more expensive.",
            ),
        ],
    },
    Topic {
        id: "primaries",
        title: "Why one display's red can be redder than another's",
        summary: "A primary is a mix of wavelengths, and brightness never moves a color on the xy diagram.",
        sections: &[
            (
                "Red is not one wavelength (on a display)",
                "A laser emits one wavelength. A display's red subpixel does not: it emits a \
                 band of wavelengths. A typical LCD red is a hump from about 580 to 700 nm; a \
                 quantum-dot or OLED red is a narrower peak near 625–635 nm. A broad band \
                 includes some orange and yellow light, which makes the red look slightly \
                 less pure (more washed toward orange or white).",
            ),
            (
                "Brightness and color are separate axes",
                "XYZ has three numbers. If you divide out the brightness you get the \
                 chromaticity xy, which is what the horseshoe diagram shows. Turning a \
                 display's brightness up or down scales X, Y and Z together, so x and y do not \
                 change at all: the point on the diagram stays put. Brightness can't turn \
                 a less pure red into a purer red, because purity is about the shape of the \
                 spectrum, not its height.",
            ),
            (
                "What the edge of the horseshoe means",
                "The curved edge of the diagram is where single wavelengths land (the \
                 spectral locus). Every mixture lands inside it. The narrower a primary's \
                 spectrum, the closer to the edge it sits. sRGB's red, at xy (0.64, 0.33), \
                 has a dominant wavelength of about 611 nm and is clearly inside the edge. \
                 Rec.2020's red, (0.708, 0.292), is on the edge: it is defined as pure \
                 630 nm light.",
            ),
            (
                "So how does a wide-gamut display show sRGB red?",
                "The display's three primaries form a triangle. It can produce any color \
                 inside that triangle by mixing them. If its red primary sits outside the sRGB \
                 triangle, sRGB red is a point inside the display's triangle, reachable by \
                 mixing mostly its red with a little green and blue. Color management does \
                 that conversion. Without it, the app's (255, 0, 0) simply drives the \
                 display's own red at full power, and you see the more saturated native red. \
                 On Windows with Auto Color Management or HDR on, Windows does the conversion \
                 for every app, so 8-bit red measures as sRGB red. To see the panel's own red \
                 there, ask for a color beyond it (Rec.2020 red on the patch's scRGB path): \
                 Windows clips it to the panel's limit.",
            ),
        ],
    },
    Topic {
        id: "whitepoint",
        title: "White point: which white is \"white\"?",
        summary: "There is no single physical white; D65 is a standardized average daylight.",
        sections: &[
            (
                "Your intuition, made precise",
                "You described white as a light whose spectrum is equal at all wavelengths. \
                 That light exists in colorimetry: it is called Illuminant E (equal energy), \
                 at xy (0.3333, 0.3333). It is a perfectly good definition, but it is not \
                 what people usually mean by white, and it looks slightly pinkish-warm next \
                 to daylight.",
            ),
            (
                "White is an adaptation, not a spectrum",
                "Your visual system adapts to the prevailing light. Under candlelight, paper \
                 looks white; under overcast sky, the same paper looks white again, although \
                 the light reflected from it is very different. So \"white\" is whatever \
                 your eyes are adapted to. Standards pick a reference so everyone agrees.",
            ),
            (
                "D65, D50, D55: standardized daylights",
                "The D-series illuminants are averages of many measured real daylight \
                 spectra, standardized by the CIE. The number is roughly the correlated color \
                 temperature in hundreds of kelvin: D50 ≈ 5000 K (warm, horizon daylight; \
                 used for print and ICC profiles), D55 ≈ 5500 K (photographic daylight), \
                 D65 ≈ 6500 K (average noon daylight; the white of sRGB, Rec.709, Rec.2020 \
                 and Display P3). They are not black bodies: they sit slightly on the green \
                 side of the black body curve.",
            ),
            (
                "What the display's white point means",
                "A display's white point is the chromaticity it produces for R = G = B. It \
                 does not need to have a D65 spectrum, only the same xy. A white LED \
                 backlight's spectrum is very lumpy, yet it can land exactly on D65. That is \
                 a metamer: different spectrum, same color to the standard observer.",
            ),
            (
                "Color temperature and Duv",
                "CCT says how warm or cool a white is, by finding the closest black body \
                 temperature. Duv says how far off the black body curve it is: positive is \
                 greenish, negative is pinkish. D65 has CCT ≈ 6504 K and Duv ≈ +0.003. Two \
                 whites with equal CCT but different Duv can look clearly different.",
            ),
        ],
    },
    Topic {
        id: "eotf",
        title: "Transfer functions (EOTF / OETF / gamma)",
        summary: "How code values become light, and how to check your display's curve.",
        sections: &[
            (
                "Why code values are not linear",
                "Human brightness perception is roughly logarithmic: we notice the step from \
                 1 to 2 nits far more than from 100 to 101. So images store values on a curve \
                 that spends more codes on the darks. The EOTF (electro-optical transfer \
                 function) maps a code value to light output; the OETF is the camera-side \
                 inverse.",
            ),
            (
                "Common curves",
                "sRGB: a short linear toe then a 2.4 power, close to an overall 2.2 gamma. \
                 BT.1886 (video): a pure 2.4 power on an ideal display. PQ (SMPTE ST 2084, \
                 HDR10): absolute, code values map to fixed nits up to 10 000.",
            ),
            (
                "Measuring it",
                "Show grays at several levels (e.g. 0%, 25%, 50%, 75%, 100%) and measure Y. \
                 Divide by white's Y to get relative luminance and compare to the curve. On \
                 an sRGB-like display, 50% gray (128) should give about 21% of white's \
                 luminance. The Probe tab prints the expected value next to each gray you \
                 measure.",
            ),
        ],
    },
    Topic {
        id: "ccss",
        title: "Spectral corrections (CCSS / CCMX) and why apps ask for them",
        summary: "The best sensor-to-XYZ matrix depends on the display's spectrum.",
        sections: &[
            (
                "The problem",
                "Because the sensor filters don't exactly match the eye's curves, the sensor \
                 and the eye weight wavelengths a little differently. For a broad, smooth \
                 spectrum the differences average out. For narrow spikes (white LED blue, \
                 quantum dots, OLED, laser projectors) a spike may fall exactly where the \
                 sensor over- or under-reads. One matrix cannot be right for every display.",
            ),
            (
                "The clever part of this instrument",
                "At the factory, each i1Display Pro unit has its three sensors' spectral \
                 sensitivity measured from 380 to 730 nm, and the curves are stored inside \
                 the instrument. This app reads them out (see the Sensor tab). Given those \
                 curves and a few spectra of your display, software can predict exactly what \
                 the sensors would read and what the eye would see, and fit the matrix that \
                 makes them agree.",
            ),
            (
                "CCSS vs CCMX",
                "A CCSS file holds display spectra (typically red, green, blue and white, \
                 measured with a spectrometer). Combined with any instrument's stored \
                 sensor curves, it yields a matrix for that instrument. A CCMX file is a \
                 ready-made 3×3 matrix for one specific colorimeter model on one display, \
                 made by measuring with both a colorimeter and a spectrometer. The two \
                 are alternative routes to the same matrix; never use both.",
            ),
            (
                "Choosing one",
                "Pick the CCSS whose technology matches your display: WLED for most office \
                 and gaming LCDs, a QD/PFS file for quantum-dot or KSF-phosphor LCDs, OLED \
                 for OLED, and so on. Without one, this app uses a generic matrix derived \
                 from the sensor curves alone. Load a CCSS in the Probe tab and measure the \
                 same patch: the change in the reported white point is the size of the \
                 error a wrong choice would cause.",
            ),
            (
                "How to be sure",
                "Strongest to weakest evidence: (1) a CCSS measured with a spectrometer on \
                 your exact model (DisplayCAL's online correction database is searchable \
                 by model; the Display check's Get more corrections downloads it); (2) the panel's backlight type from its datasheet or a review \
                 that measured its spectrum; (3) the Display check's fingerprint test, which \
                 measures how each of the panel's primaries splits across the three sensors \
                 and ranks every CCSS file by how closely its spectra would split the same \
                 way. A clear winner of the same technology as the datasheet is about as \
                 certain as you can get without a spectrometer. Only a spectrometer \
                 measures the spectrum itself; a colorimeter sees a blurred, three-number \
                 view of it.",
            ),
        ],
    },
    Topic {
        id: MATCHING,
        title: "How the suggested correction is chosen",
        summary: "Files whose light would split across the sensors like your display's light did.",
        sections: &[
            (
                "1. The colorimeter sees light through three filters",
                "Each sensor responds strongly to some wavelengths and weakly to others. The \
                 curves overlap and slope, so a small shift in a light's wavelengths changes how \
                 much of it each sensor picks up. A correction file stores the light of a \
                 display's red, green and blue, wavelength by wavelength.",
            ),
            (
                "2. Each color becomes three shares",
                "For your display, the shares come from the Display check's readings: how much \
                 of the total signal came from each sensor. For a file, the app works out what \
                 your colorimeter's sensors would have read from the stored light. Only the \
                 shares count, so brightness doesn't matter.",
            ),
            (
                "3. The score is how far apart the shares are",
                "Take the difference in each of the three shares, in percentage points, square \
                 them, add them up and take the square root. Do that for red, green and blue, \
                 and average the three. Lower is closer.",
            ),
            (
                "4. The closest displays vote",
                "A file made for your display's own model is used if there is one. Otherwise \
                 the 10 closest display models vote with the kind of backlight their light \
                 shows. The closest file of the winning kind is suggested, skipping those whose \
                 white doesn't agree with the group: white isn't part of the score, and it's \
                 what you notice most.\n\n\
                 With only the few files on this computer there is no vote. The closest wins, \
                 but a rare kind of backlight has to be clearly closer than a common one.",
            ),
            (
                "Why it's only a guide",
                "Three numbers can't describe a whole spectrum. A smooth hump and a set of thin \
                 lines can give nearly the same shares. That is why the app takes a vote instead \
                 of trusting the best score, and why it tells you how often suggestions like \
                 yours were right when tested on other displays.\n\n\
                 Measure in the monitor's native or widest color mode. A mode that imitates sRGB \
                 mixes the three primaries, and the mixtures can match the wrong kind of \
                 backlight very closely.",
            ),
        ],
    },
    Topic {
        id: "adaptation",
        title: "Chromatic adaptation and D50 in ICC profiles",
        summary: "Why every ICC profile restates its colors as if lit by D50, and how.",
        sections: &[
            (
                "Your eye does it first",
                "A sheet of paper looks white under warm indoor light and under bluish daylight, \
                 although the light reaching your eye is very different. Your visual system \
                 rescales its three kinds of cones (long, medium, short wavelength) until the \
                 brightest neutral thing in view reads as white. Every other color is judged \
                 relative to that white. This is chromatic adaptation: what matters for how a \
                 color looks is where it sits relative to the white you are adapted to, not its \
                 absolute XYZ.",
            ),
            (
                "Why profiles need one shared white",
                "An ICC profile translates between a device's numbers (RGB, CMYK) and a shared \
                 color language, the Profile Connection Space (PCS). Color management chains two \
                 profiles through it: camera to PCS to display, or display to PCS to printer. \
                 For that to work, every profile has to speak about colors the same way. But a \
                 D65 monitor's white and a paper's white under D50 lighting have different XYZ. \
                 Chaining their absolute XYZ would make the monitor's white come out bluish on \
                 paper, although both are \"white\" to someone looking at each. So the ICC \
                 decided that the PCS describes colors as they would appear to an eye adapted to \
                 one reference white, D50 (the graphic arts viewing standard). Every profile maker \
                 restates its device's colors that way, and the device's own white becomes D50 \
                 in the PCS. Then white maps to white across devices, and every other color keeps \
                 its place relative to white. That is the \"relative colorimetric\" behavior \
                 you get by default.",
            ),
            (
                "How the shift is done",
                "The adaptation is a scaling, not a sliding. A von Kries style transform (Bradford \
                 is the one ICC profiles normally use): (1) convert XYZ to three cone-like \
                 responses with a fixed 3×3 matrix; (2) multiply each response by the ratio \
                 'reference white ÷ device white' for that cone; (3) convert back to XYZ. The \
                 three steps multiply into a single 3×3 matrix, which the profile stores (the \
                 `chad` tag; DisplayCAL writes it as `arts`). Because it is multiplicative in cone \
                 space, black stays black, white lands exactly on D50, and a color halfway to \
                 white stays halfway. Thinking of it as \"take each color's offset from white and \
                 move it onto D50\" is close in spirit, but the offsets are scaled per cone rather \
                 than added, so each color moves by a different amount and direction on the xy \
                 diagram depending on its cone mix. On the Artist Pro 24, adapting from its D65 \
                 white to D50 moved green and blue about four times as far as red.",
            ),
            (
                "Getting the real colors back",
                "Because the matrix is stored, it can be inverted. A program that wants the \
                 display's actual primaries reads them from the profile (from the rXYZ, gXYZ, \
                 bXYZ tags, or from the corners of the A2B0 table) and applies the inverse of \
                 `chad`. The white point tag (`wtpt`) holds the display's real white for the same \
                 purpose. colorprobe does this for the Profile row. Windows does not for LUT \
                 profiles: it reports and uses the table corners still adapted to D50, alongside \
                 the real white, which mixes two conventions. See the ACM topic, \"The D50 \
                 oddity\".",
            ),
            (
                "Why D50 and not D65?",
                "History. ICC profiles came from print, where proofs are judged in viewing booths \
                 lit to D50 (about 5000 K). D50 is only the reference the PCS is expressed in; it \
                 does not mean your display should be D50 or that anything is shown at D50. A \
                 D65 display's profile simply restates D65-relative colors in D50-relative terms, \
                 and the inverse brings them back exactly.",
            ),
        ],
    },
    Topic {
        id: "acm",
        title: "How Windows Auto Color Management knows your display",
        summary: "ACM converts colors to the panel's primaries; it learns them from a profile or the EDID.",
        sections: &[
            (
                "What ACM does",
                "With Auto Color Management (or HDR) on, Windows composes the whole desktop in \
                 scRGB: linear light with sRGB's primaries and D65 white, with values allowed \
                 below 0 and above 1 for colors outside sRGB. Apps that don't say what color \
                 space they use are treated as sRGB. At the end, Windows converts the result \
                 to the panel's own red, green and blue. For that last step it must know where \
                 the panel's primaries are.",
            ),
            (
                "Where the primaries come from",
                "Microsoft's rule: the display's default color profile, if one is set; \
                 otherwise the colorimetry in the EDID, the block of data every monitor sends \
                 over HDMI or DisplayPort. The EDID holds the xy of red, green, blue and white \
                 as 10-bit numbers, entered by the manufacturer for the model. It is not \
                 measured on your unit, it can be copied from another model, and it is \
                 sometimes plainly wrong (one of your monitors lists green and blue swapped). \
                 Newer DisplayID data can carry more, but SDR monitors rarely do better.",
            ),
            (
                "Profiles and MHC2",
                "The officially supported way to describe a display to ACM is a profile with \
                 an MHC2 tag (Microsoft Hardware Color v2): the display's luminance range, a \
                 3×4 matrix and per-channel curves that the graphics hardware applies after \
                 composition. Manufacturers can ship one for factory-calibrated displays, and \
                 calibration software can make one. Classic ICC profiles from DisplayCAL and \
                 similar tools have no MHC2 tag. Windows still reads the primaries, white and \
                 peak luminance from them (the Display check's third section shows which \
                 numbers it took), but it does not apply their calibration curves under ACM. \
                 A new default is picked up reliably when you change it in Windows Settings; \
                 apps may only notice when they next redraw.",
            ),
            (
                "One profile, ACM on or off",
                "With ACM on, Windows converts every app's colors to the display's, using the \
                 profile. With ACM off, color-managed apps do the same conversion themselves, from \
                 the same profile, and other apps don't convert at all. colorprobe's SDR \
                 calibrations are built so both conversions end in the same light: the profile \
                 states the panel's real primaries, and the white and tone corrections sit in the \
                 MHC2 curves, which the graphics card applies either way. The profile says its \
                 tone curve is sRGB even when you calibrate to gamma 2.2, because sRGB is what \
                 ACM encodes with; the curves then turn that into 2.2 for everyone. With ACM off, \
                 apps without color management get the right grays and white, but the panel's own \
                 red, green and blue.",
            ),
            (
                "The D50 oddity",
                "An ICC profile does not store a display's colors as measured. It stores them \
                 as they would look after your eyes adapted to a standard white, D50 (a warm, \
                 5000 K daylight), the profile connection space every ICC profile shares. The \
                 profile maker measures red, green, blue and white under the display's own \
                 white (here about D65), then applies a chromatic adaptation that moves the \
                 display's white onto D50 and drags every other color along by the same \
                 amount. The adaptation used is recorded in the profile (a `chad` tag, or \
                 DisplayCAL's `arts` tag), so anyone reading the profile can undo it and get \
                 the real colors back.\n\nMatrix profiles keep the primaries in three tags \
                 (rXYZ, gXYZ, bXYZ). LUT profiles, like DisplayCAL's XYZLUT, describe the \
                 display mainly with a table (A2B0) that maps every RGB value to a color. \
                 Windows reads a LUT profile's primaries by looking up pure red, green and \
                 blue in that table, and reports those numbers as they are: still adapted to \
                 D50. The white it reports comes from the separate white point tag, which is \
                 the real, unadapted white. So the report mixes two conventions.\n\nOn your \
                 Artist Pro 24 the profile's real green is 0.2032, 0.7131; the table, adapted \
                 to D50, says 0.2239, 0.7047, and that is what Windows reports. Undo the \
                 adaptation and you get 0.2032, 0.7131 back exactly. The shift is largest \
                 for green and blue because adapting a cool white to a warm one moves bluish \
                 colors the most. colorprobe always shows the real (adaptation undone) \
                 primaries in the Profile row, and shows Windows' numbers separately.",
            ),
            (
                "White is not corrected",
                "ACM sends sRGB white to the panel's full white. If the panel's native white \
                 is greenish or blue, every color shifts with it; ACM only fixes the \
                 primaries. Correcting white takes a calibration: the profile's vcgt curves \
                 (the graphics card's gamma table) in plain SDR, or the MHC2 curves under ACM.",
            ),
            (
                "Do you need a colorimeter?",
                "Without one, ACM is only as good as the EDID or the manufacturer's profile. \
                 On a panel whose EDID is close to reality, colors will be close; where it is \
                 off by a few hundredths in xy, saturated colors visibly shift. Measuring the \
                 panel and making an MHC2 profile is the only way to make ACM accurate for \
                 your unit. Apps that use their own color management (photo editors, \
                 browsers) read the profile through Windows' APIs, which report \"no \
                 profile\" (sRGB) while advanced color is on, so they hand the job to ACM.",
            ),
        ],
    },
    Topic {
        id: "diagram",
        title: "Reading the chromaticity diagram",
        summary: "Horseshoe, triangles, and what distances mean.",
        sections: &[
            (
                "The pieces",
                "The colored horseshoe is every color a human can see, at full brightness \
                 normalized away. Its curved edge is pure wavelengths (labelled in nm); its \
                 straight bottom edge is the purples, mixtures of red and violet with no \
                 single wavelength. The triangles are color spaces: their corners are the \
                 primaries. The dotted curve is the black body (Planckian) locus, and the \
                 cross marks D65.",
            ),
            (
                "Distances are uneven",
                "xy distances do not match perceived differences well: greens are stretched \
                 out, blues squeezed. This app reports differences in u′v′ instead, where a \
                 Δu′v′ of about 0.004 is a just-noticeable difference for whites side by side. \
                 Saturated colors tolerate a bit more.",
            ),
            (
                "Careful with the colors in the picture",
                "Your screen cannot show most of the horseshoe: the fill colors outside your \
                 display's own triangle are clipped. Treat the fill as a map legend, not as \
                 the actual colors.",
            ),
        ],
    },
    Topic {
        id: "colormanagement",
        title: "Is an app color managed? How to test it",
        summary: "What Windows does to colors, and how to tell whether an app color manages.",
        sections: &[
            (
                "Two ways to send a color",
                "Almost every app sends 8-bit values with no color space attached. A few \
                 (games, browsers, photo editors in HDR or wide-color mode) send scRGB: 16-bit \
                 floating point, linear light, with sRGB's primaries and white, where values \
                 below 0 or above 1 reach colors outside sRGB. Display P3 red, for example, \
                 is about (1.22, −0.04, −0.02) in scRGB. The patch window can do both: \
                 \"8-bit\" or \"Wide (scRGB)\".",
            ),
            (
                "What Windows does with them",
                "Each display runs in one of three modes, and the Probe tab shows which. \
                 SDR: 8-bit values go to the panel unchanged, so on a wide-gamut panel (255, 0, 0) \
                 is the panel's own, more saturated red; scRGB is clipped to sRGB. Auto Color \
                 Management (ACM): Windows composes the desktop in scRGB and converts it to the \
                 panel's primaries using the display's color profile. 8-bit values without a \
                 color space are assumed to be sRGB, so they look (and measure) like sRGB even \
                 on a wide-gamut panel; scRGB can use the panel's whole gamut. HDR: like ACM, \
                 and 8-bit content is shown at the \"SDR content brightness\" level, while \
                 scRGB 1.0 means 80 cd/m² (this app rescales so 1.0 stays at SDR white).",
            ),
            (
                "Measuring the panel's native gamut",
                "Under ACM or HDR, 8-bit primaries measure as sRGB's, which hides how wide the \
                 panel really is. Ask for a color beyond the panel instead: Rec.2020 red on the \
                 scRGB path lies outside every real panel, so Windows clips it to the panel's \
                 own red. The Display check does this for you, and in SDR mode the same values \
                 clip to full red, so it measures the native gamut in every mode.",
            ),
            (
                "Testing another app",
                "Open an sRGB red image or page in the other app, put the sensor on it, and \
                 press \"Measure\" in the Probe tab with \"Patch window\" off, entering the \
                 value that app is showing and the display the sensor is on. On a wide-gamut \
                 display in SDR mode, a color-managed app's red measures close to sRGB red \
                 (0.64, 0.33), and an unmanaged app's red matches this app's 8-bit red patch. \
                 Under ACM or HDR, Windows manages 8-bit content anyway, so every app's sRGB \
                 red should measure as sRGB; there the interesting test is whether an app that \
                 claims wide color (e.g. a P3 image) really goes beyond sRGB.",
            ),
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_findable() {
        for t in all() {
            assert_eq!(find(t.id).unwrap().title, t.title);
            assert_eq!(all().iter().filter(|o| o.id == t.id).count(), 1);
        }
    }
}
