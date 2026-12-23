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

* **Probe any patch.** Show a color in the patch window, either as an
  ordinary 8-bit value (what almost every app sends) or as a wide-gamut scRGB
  color written in sRGB, Display P3, Rec.2020 or raw scRGB. Or point the sensor
  at another app's content and measure it.
* **Test color management.** The app knows how Windows treats each display
  (SDR, Auto Color Management, or HDR) and compares each reading with where the
  requested color *should* be. Too saturated means a wide-gamut panel showing
  sRGB values unmanaged; matching sRGB means something is converting colors for
  you; a Rec.2020 color that falls short shows where the panel's gamut ends.
* **Characterize a display.** The Display check measures white, black, red,
  green and blue, then reports peak brightness, contrast, white point, gamut
  coverage of sRGB / P3 / Rec.2020, and whether the primaries add up. Each
  primary is requested as an scRGB color far outside any panel's gamut, so
  Windows' conversion clamps it to exactly the panel's full red, green or blue
  even under Auto Color Management or HDR. It is then requested again twice as
  far out, and the check confirms both readings agree. Optionally the check
  switches ACM off for its duration (and back on afterwards), so white and
  black are the panel's own too.
* **Find the right spectral correction.** After the native check, every CCSS
  file found (DisplayCAL, ArgyllCMS) is ranked by a sensor fingerprint: how
  each of the panel's primaries splits across the three sensors, compared with
  how each file's spectra would split. **Get more corrections** adds the
  thousands users have shared in DisplayCAL's online database. Since their
  technology labels are often wrong, colorprobe reads each file's backlight
  from its spectra. It suggests the closest file made for the display's model,
  else the closest of the most common backlight among the 10 closest models,
  and says how often such suggestions were right in a test on 1,000 displays.
  With only the files on this computer, it suggests the closest match, allowing
  for how common each backlight is. Measure in the native color mode: a mode
  that imitates sRGB can match the wrong kind of backlight very closely. Each
  row shows how far its reading of the display's white is from the suggested
  correction's. The Sensor tab plots the spectra inside any CCSS file.
* **See where Windows gets each display's colors.** The Display check's third
  section reads the display's EDID, default profile (primaries, vcgt, MHC2)
  and the colorimetry Windows reports to apps (DXGI), names the installed
  profile that matches it, compares them with the measured primaries, and predicts the sRGB test
  under each description to show which one Windows used. **Compare without
  the profile** reruns the sRGB test with the display's profile associations
  removed, then restores them.
* **Check color space accuracy.** The Display check's second test shows 15
  colors (white, grays, primaries, secondaries, muted colors) from each of
  sRGB, Display P3, Adobe RGB and Rec.2020, and scores each one with CIEDE2000
  against the space's definition, both absolutely and with the white point
  error removed. sRGB goes out as ordinary 8-bit values, like most apps; the
  wide spaces go out as scRGB, like color-managed wide-gamut apps. Colors
  outside the panel's measured native gamut are listed separately instead of
  counted as errors.
* **Measure the room's light.** Swing the white diffuser dome over the sensor and
  the Room light tab shows illuminance in lux, the light's color temperature, how
  bright white paper looks in that light, and how much the light can raise your
  screen's black. The paper brightness can become the calibration's target. It also
  gives the light's color in sRGB and linear sRGB (or a wider space if needed), to
  paint on a multiply layer and light a matte material the same way.
* **Understand the instrument.** The Sensor tab shows the raw sensor
  frequencies, the calibration matrix and this unit's factory-measured sensor
  curves next to the human eye's curves. The gap between the two is the reason
  spectral corrections exist.
* **See color spaces in 3D.** The Color spaces tab shows the visible colors
  (the spectrum as rays from black), the sRGB, P3, Rec.2020 and your
  measured panel gamuts, and the D65 and D50 whites in XYZ, xyY, CIE 1931 RGB,
  cone (LMS), Bradford or CIELAB coordinates. One slider morphs XYZ into the chosen
  space; another picks the white the viewer is adapted to (Bradford, von
  Kries or plain XYZ scaling) and shows the eye's per-channel gains.
* **Measure other devices through their browser.** The Web probe tab serves a
  patch page on your network. Open it on a phone, tablet, handheld or laptop,
  put the colorimeter on its screen, and measure how it decodes SDR (piecewise
  sRGB vs gamma 2.2 / 2.4 / BT.1886), which CSS color spaces it reproduces,
  and how closely it follows HDR's PQ curve (BT.2020 PQ PNGs from 1 to
  10,000 cd/m²).
* **Learn.** Short articles on why displays have different reds, how the suggested correction is chosen, what a white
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
   To measure another app instead, leave the patch window off and, if you know
   the color it is meant to show, enter it in sRGB, Display P3, Adobe RGB or
   Rec.2020.
4. The line under the patch controls says how Windows treats that display.
   With **Auto color management** or **HDR** on, 8-bit colors are treated as
   sRGB and converted for the panel, so they measure as sRGB. Switch the patch
   to **Wide (scRGB)** and pick Display P3 or Rec.2020 to go beyond sRGB.
   The **Auto color management** tickbox switches ACM for that display (the
   same toggle as in Windows Settings; it stays until switched back).
5. Under **Spectral correction**, pick the CCSS file that matches your
   display's technology (files DisplayCAL already downloaded are listed). Note
   how much the white point moves: that is the error a wrong choice causes.
   The app asks you to confirm the choice before the first reading.

### Portable copy

To run colorprobe on another PC without installing anything:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\make-portable.ps1
```

It builds `dist\colorprobe-portable` and a zip of it: `colorprobe.exe` (one
file, with the C runtime built in, for 64-bit Windows 10 or 11), ArgyllCMS's
`spotread.exe` from your PC for unlocking, and your `.ccss` corrections in a
`ccss` folder. colorprobe looks for all three next to itself, and also for an
`unlock_keys.txt`, which the script never copies. The corrections and
ArgyllCMS have their own licenses, so keep the zip for your own use.

### Command line

```text
colorprobe                      open the GUI (default)
colorprobe info                 identity, firmware, sensor peaks
colorprobe unlock               unlock once via ArgyllCMS
colorprobe measure [--ccss FILE] [--rgb 255,0,0] [--count N] [--ms 200]
colorprobe ambient [--count N]  room light in lux, with the diffuser over the sensor
colorprobe explain [TOPIC]      read an explanation in the terminal
colorprobe displays             each display's color mode, EDID, DXGI colorimetry and profiles
colorprobe profile FILE         what a display profile contains (primaries, vcgt, MHC2 matrix and curves)
colorprobe clear-curves DISPLAY2   remove leftover calibration curves (vcgt) from the graphics card
colorprobe reload-profile DISPLAY2 after switching profiles in Windows: reload the conversion and clear leftover curves
colorprobe apply-test --display DISPLAY2 [--profile NAME] [--ccss FILE]   does Windows apply MHC2 profiles here? (curves and matrix tested apart; with --profile, also that profile; restores the default)
colorprobe preset-test NAME [--display DISPLAY2] [--ccss FILE]
                                sRGB accuracy of the monitor preset you selected, with no profile, ACM off and on
colorprobe ramp [--from R,G,B] [--to R,G,B] [--steps N]
                                step through 8-bit colors and flag codes whose color jumps
colorprobe web-probe [--suites sdr,gamut,hdr,images] [--area 0.1] [--port 8723]
                                serve the patch page and measure the device that opens it
colorprobe calibrate [--white d65|native] [--tone srgb|2.2] [--adjust-white [--brightness 120]]
                                measure the display and install an MHC2 calibration profile, SDR (ACM on or off) or HDR (experimental;
                                also in the app: Display check → Calibrate)
colorprobe get-corrections      download the corrections shared in DisplayCAL's online database (about 35 MB)
colorprobe test-display [--ccss FILE] [--spaces srgb,p3,adobe,rec2020|all|none] [--no-native] [--profile-ab] [--display DISPLAY2] [--convert]
                                native gamut + color space accuracy, patch window fullscreen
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
  its own folder, `PATH`, DisplayCAL's download folder and `C:\Program Files\Argyll*`.
* **Your own key.** Put a key for your instrument (16 hex digits, the two
  32-bit words `k0` then `k1`) in `%APPDATA%\colorprobe\unlock_keys.txt` or next to
  colorprobe.exe (one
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
│   ├── difference (CIELAB, CIEDE2000)
│   ├── ccss_match (which correction fits: sensor fingerprint)
│   ├── ccss_database (DisplayCAL's online corrections), backlight (kind from spectra)
│   └── patch_color (what is asked of the display: 8-bit untagged or scRGB)
├── explain/       numbers → plain-language insights and articles
├── platform/      what the OS does to colors (Windows SDR / ACM / HDR per display)
├── session.rs     connect + unlock + calibrate + measure (shared by GUI and CLI)
└── gui/           egui app: worker thread, tabs, diagram
    ├── patch          the app's side of the patch window
    ├── patch_window   the patch window process (wgpu: 8-bit or scRGB swapchain)
    └── patch_protocol text messages between the two
```

### Windows color management and the patch window

Windows treats an app's pixels differently depending on the display's mode:

| Mode | 8-bit untagged pixels | scRGB (FP16 linear) pixels |
| --- | --- | --- |
| SDR | sent to the panel unchanged (wide-gamut panels over-saturate sRGB) | clipped to sRGB |
| Auto Color Management | assumed sRGB, converted to the panel's primaries | converted; beyond-panel colors clip to its limits |
| HDR | assumed sRGB, shown at the SDR brightness slider level | converted; 1.0 = 80 cd/m² (rescaled by the app so 1.0 = SDR white) |

The GUI toolkit only presents 8-bit untagged frames, so the patch window is a
small separate process (`colorprobe patch-window`, started by the GUI) that
drives wgpu directly. It only ever clears its swapchain to one color: an
8-bit `Bgra8Unorm` swapchain for 8-bit requests, or an `Rgba16Float` swapchain
tagged `DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709` (scRGB) for everything else.
The display's mode comes from `DisplayConfigGetDeviceInfo`.

In plain SDR, where Windows converts nothing, the app can do what a
color-managed app does: **Convert patches with the display's profile** (Probe
page and accuracy test) runs every requested color through the default
profile's matrix and tone curves and sends the resulting 8-bit values. It is
on by default. Off, the patch window behaves like an app without color management.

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
   the comparison with the requested color, worded for the display's mode.

People can keep using the computer during a run. If anything hides the middle of
the patch window (the Start menu, Alt+Tab, another window, the lock screen), the
run pauses, says why, and measures that color again once the patch is back. A
reading is also repeated once if the light changes while it is taken. Windows
that let clicks through, such as screen dimmers, can't be noticed.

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
* Room light readings use the sensor's generic calibration, so lamps with spiky
  spectra can be somewhat off. Use them to compare lighting, not as a certified
  light meter.
* Tested on Windows 11 only; Linux/macOS should work via hidapi but are
  untested. The display color-mode detection is Windows-only.
* A swapchain can't opt out of Windows color management (there is no DXGI
  pass-through color space), which is why native primaries are found by
  clamping. The Display check flags any primary whose two readings disagree.

## Credits

The USB protocol is not publicly documented. Everything here builds on
reverse engineering by Graeme Gill for [ArgyllCMS](https://www.argyllcms.com)
(`spectro/i1d3.c`) and on Etienne Dechamps's Wireshark dissector
(`packet-usb-i1d3.c`). CIE 1931 color matching function data from CIE 015 /
ISO 11664-1.

## License

GPL-3.0-or-later (see [LICENSE](LICENSE)), compatible with the GPL-2.0-or-later
ArgyllCMS sources this work is based on.
