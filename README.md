# colorprobe

Point an i1Display Pro family colorimeter at any patch on your screen and see
what the display actually emits: luminance in nits, chromaticity, color
temperature, where the color falls relative to sRGB, Display P3 and
Rec.2020, and a plain-language explanation of what the numbers mean.

Supported instruments: X-Rite i1Display Pro / Pro Plus, Calibrite
ColorChecker Display / Pro / Plus / **HL**, and other members of the
"i1d3" family (USB `0765:5020`). Developed and tested with a Calibrite
Display Pro HL on Windows 11.

![Probe tab](docs/screenshots/probe.png)

## What it is for

* **Probe any patch.** Show a color in the patch window (written to the screen
  without color management) or point the sensor at another app's content and
  measure it.
* **Test color management.** Measure a red patch and the app compares it with
  where sRGB red *should* be. Too saturated means a wide-gamut display showing
  sRGB values unmanaged. Matching sRGB means something is converting colors
  for you.
* **Characterize a display.** The Display check measures white, black, red,
  green and blue, then reports peak brightness, contrast, white point, gamut
  coverage of sRGB / P3 / Rec.2020, and whether the primaries add up.
* **Understand the instrument.** The Sensor tab shows the raw sensor
  frequencies, the calibration matrix and this unit's factory-measured sensor
  curves next to the human eye's curves. The gap between the two is the reason
  spectral corrections exist.
* **Learn.** Short articles on why displays have different reds, what a white
  point is (D65 vs D50 vs "equal energy"), transfer functions, and CCSS / CCMX
  corrections.

![Sensor tab](docs/screenshots/sensor.png)

## Getting started

You need [Rust](https://rustup.rs) (stable, 2024 edition).

```sh
git clone https://github.com/LEChaney/colorprobe
cd colorprobe
cargo run --release
```

Then:

1. Plug in the instrument and close other calibration software
   (calibrite PROFILER, DisplayCAL) so it isn't holding the device.
2. If the top bar says the instrument is **locked**, press **Unlock with
   ArgyllCMS** (see [Unlocking](#unlocking)).
3. In the Probe tab, tick **Show the patch window**, drag the window onto the
   display you want to test, lay the sensor flat on it (diffuser arm swung
   away from the lens), and press **Measure**.
4. Under **Spectral correction**, pick the CCSS file that matches your
   display's technology (files DisplayCAL already downloaded are listed). Note
   how much the white point moves: that is the error a wrong choice causes.

### Command line

```text
colorprobe                      open the GUI (default)
colorprobe info                 identity, firmware, sensor peaks
colorprobe unlock               unlock once via ArgyllCMS
colorprobe measure [--ccss FILE] [--rgb 255,0,0] [--count N] [--ms 200]
colorprobe explain [TOPIC]      read an explanation in the terminal
```

## Unlocking

i1Display Pro family instruments boot **locked**: they refuse to measure until
software answers a challenge with a vendor key. Each brand (X-Rite, Calibrite,
NEC, ...) has its own key.

**This repository ships no keys.** The instrument vendor has asked open-source
projects not to publish them. There are two ways to unlock instead:

* **ArgyllCMS (easiest).** If ArgyllCMS is installed (DisplayCAL downloads it
  automatically), colorprobe runs its `spotread` once. That unlocks the
  instrument, and it stays unlocked until it is unplugged. colorprobe looks in
  `PATH`, DisplayCAL's download folder and `C:\Program Files\Argyll*`.
* **Your own key.** Put a key for your instrument (16 hex digits, the two
  32-bit words `k0` then `k1`) in `%APPDATA%\colorprobe\unlock_keys.txt` (one
  per line, `#` comments allowed), or in the `COLORPROBE_UNLOCK_KEYS`
  environment variable. The key file is ignored by git.

## How it works

```
src/
├── device/        talks to the instrument; knows nothing about color
│   ├── protocol   64-byte HID packet layouts (pure, tested)
│   ├── transport  USB HID via hidapi
│   ├── unlock     challenge/response algorithm, user key loading
│   ├── argyll     unlock via an installed ArgyllCMS
│   ├── eeprom     serial number + factory sensor spectral curves
│   └── measure    frequency vs period measurement strategy
├── color/         color science; knows nothing about hardware
│   ├── spectrum, observer (CIE 1931 2°), xyz (XYZ, xy, u′v′)
│   ├── temperature (Planck, daylight, CCT, Duv), locus (dominant wavelength)
│   ├── rgb_space (sRGB, P3, Adobe RGB, Rec.2020, transfer curves), gamut
│   ├── ccss (CCSS file parser) and calibration (sensor → XYZ matrix)
├── explain/       numbers → plain-language insights and articles
├── session.rs     connect + unlock + calibrate + measure (shared by GUI and CLI)
└── gui/           egui app: worker thread, tabs, diagram, patch window
```

A measurement goes like this:

1. The instrument counts edges from three light-to-frequency sensors behind
   red-, green- and blue-ish filters (`device::measure`). Bright channels use
   a fixed 200 ms count; dim ones are re-timed edge by edge for precision.
2. A 3×3 matrix converts the three frequencies to XYZ in cd/m²
   (`color::calibration`). The matrix is computed, not stored: the
   instrument holds its own sensors' spectral sensitivity curves (380–730 nm),
   and the matrix is fitted so that, for a set of display spectra, predicted
   sensor readings map onto what the CIE observer would see. With a CCSS file
   those spectra come from your display type; without one, the sensor curves
   themselves are used (the same default ArgyllCMS uses).
3. `explain` turns XYZ into insights: luminance in context, CCT/Duv for
   whites, dominant wavelength and purity for colors, gamut membership, and
   the comparison with the requested sRGB value.

### Accuracy check

On the Display Pro HL, colorprobe's readings were compared with ArgyllCMS
`spotread` taken immediately after, on the same light, with the generic
calibration: luminance agreed within 0.1% and xy within 0.0004.

Run the unit tests with `cargo test` (55 tests covering packet layouts, unlock
math, EEPROM decoding, color math against published reference values, CCSS
parsing, calibration fitting and the explanation logic).

## Known limitations

* Refresh-rate-synchronized measurement (for PWM-dimmed or flickery
  displays) is not implemented yet; use a longer integration time instead.
* The instrument's stored black-level offset is not subtracted, so very dark
  readings may read a touch high.
* Only the CIE 1931 2° observer is included.
* The ambient-light (diffuser) mode is detected but not supported.
* Tested on Windows 11 only; Linux/macOS should work via hidapi but are
  untested.

## Credits

The USB protocol is not publicly documented. Everything here builds on
reverse engineering by Graeme Gill for [ArgyllCMS](https://www.argyllcms.com)
(`spectro/i1d3.c`) and on Etienne Dechamps's Wireshark dissector
(`packet-usb-i1d3.c`). CIE 1931 color matching function data from CIE 015 /
ISO 11664-1.

## License

GPL-3.0-or-later (see [LICENSE](LICENSE)), compatible with the GPL-2.0-or-later
ArgyllCMS sources this work is based on.
