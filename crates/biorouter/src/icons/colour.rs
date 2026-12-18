//! Colour. The maker picks a hue; Biorouter holds its lightness and strength to the family's, so
//! every tile and line passes 4.5:1 and every accent 3:1 in all three theme families, light and dark.
//!
//! A port of section 3 of the website's reader, `landing/scripts/lib/icon-check.mjs`. OKLab is
//! Björn Ottosson's; the mixes are the ones `PackageIcon` draws with CSS `color-mix(in oklab, ...)`.

use super::measure::{js, js_hypot};

fn lin(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn gam(c: f64) -> f64 {
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// `#rrggbb` to three channels in 0..1. The caller has checked the form.
pub(crate) fn rgb(hex: &str) -> [f64; 3] {
    let channel = |i: usize| {
        hex.get(i..i + 2)
            .and_then(|h| u8::from_str_radix(h, 16).ok())
            .map_or(0.0, |v| v as f64 / 255.0)
    };
    [channel(1), channel(3), channel(5)]
}

/// Rounds half up, as JavaScript's `Math.round` does (Rust's rounds half away from zero).
pub(crate) fn js_round(v: f64) -> f64 {
    let f = v.floor();
    if v - f >= 0.5 {
        f + 1.0
    } else {
        f
    }
}

pub(crate) fn hex_of(c: [f64; 3]) -> String {
    let mut out = String::with_capacity(7);
    out.push('#');
    for v in c {
        let v = js_round(v.clamp(0.0, 1.0) * 255.0);
        let v = if v.is_finite() { v as u8 } else { 0 };
        out.push_str(&format!("{v:02x}"));
    }
    out
}

fn cube(v: f64) -> f64 {
    v.powf(3.0)
}

/// `#rrggbb` to OKLab.
pub fn oklab(hex: &str) -> [f64; 3] {
    let [r, g, b] = rgb(hex).map(lin);
    let l = js::cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
    let m = js::cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
    let s = js::cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
    [
        0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
    ]
}

/// OKLab to linear sRGB, unclamped.
fn from_oklab([l0, a, b]: [f64; 3]) -> [f64; 3] {
    let l = cube(l0 + 0.3963377774 * a + 0.2158037573 * b);
    let m = cube(l0 - 0.1055613458 * a - 0.0638541728 * b);
    let s = cube(l0 - 0.0894841775 * a - 1.291485548 * b);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
    ]
}

fn in_gamut(lab: [f64; 3]) -> bool {
    from_oklab(lab).iter().all(|v| *v > -0.0005 && *v < 1.0005)
}

fn to_hex(linear: [f64; 3]) -> String {
    hex_of(linear.map(|v| gam(v.max(0.0))))
}

/// `share` of `a` mixed into `b`, in OKLab, as CSS `color-mix(in oklab, a share, b)` does.
pub fn mix(a: &str, b: &str, share: f64) -> String {
    let (p, q) = (oklab(a), oklab(b));
    to_hex(from_oklab(
        [0, 1, 2].map(|i| p[i] * share + q[i] * (1.0 - share)),
    ))
}

fn luminance(hex: &str) -> f64 {
    let [r, g, b] = rgb(hex).map(lin);
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The WCAG contrast ratio of two colours.
pub fn contrast(a: &str, b: &str) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    let (hi, lo) = if x >= y { (x, y) } else { (y, x) };
    (hi + 0.05) / (lo + 0.05)
}

/// The lightness and strength (OKLCH) a kind of colour is held to.
#[derive(Debug, Clone, Copy)]
pub struct Band {
    pub light: [f64; 2],
    pub strength: [f64; 2],
}

/// A tile's colour.
pub const TILE: Band = Band {
    light: [0.48, 0.56],
    strength: [0.028, 0.117],
};

/// An accent's colour.
pub const ACCENT: Band = Band {
    light: [0.5, 0.6],
    strength: [0.028, 0.13],
};

/// A colour held to a band, keeping its hue. A grey becomes slate.
pub fn hold(hex: &str, band: Band) -> String {
    let [big_l, a, b] = oklab(hex);
    let big_c = js_hypot(&[a, b]);
    let hue = if big_c < 0.008 {
        (255.0 * std::f64::consts::PI) / 180.0
    } else {
        js::atan2(b, a)
    };
    let l = band.light[1].min(band.light[0].max(big_l));
    let mut c = band.strength[1].min(band.strength[0].max(big_c));
    if l == big_l && c == big_c {
        return hex.to_string();
    }
    while c > band.strength[0] && !in_gamut([l, c * js::cos(hue), c * js::sin(hue)]) {
        c -= 0.002;
    }
    to_hex(from_oklab([l, c * js::cos(hue), c * js::sin(hue)]))
}

/// A theme family's grounds and inks: `(light ground, light text, dark ground, dark text)`, from
/// `ui/desktop/themes/*.theme.mjs`.
pub const FAMILIES: [(&str, [&str; 2], [&str; 2]); 3] = [
    ("Parchment", ["#ffffff", "#2a2520"], ["#1b1b19", "#f4f0e6"]),
    ("Alma Mater", ["#ffffff", "#052049"], ["#052049", "#f2f3f4"]),
    (
        "Roche Limit",
        ["#ffffff", "#1f1e1c"],
        ["#1b1b19", "#ededea"],
    ),
];

/// Light or dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

/// The tile, the line and the accents as `PackageIcon` draws them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub tile: String,
    pub ink: String,
    pub accents: Vec<String>,
}

/// The ground and the text of a family in a mode, by family index into [`FAMILIES`].
pub fn grounds(family: usize, mode: Mode) -> [&'static str; 2] {
    let (_, light, dark) = FAMILIES[family.min(FAMILIES.len() - 1)];
    match mode {
        Mode::Light => light,
        Mode::Dark => dark,
    }
}

/// The tile's own mixes: 11% and 80% light, 24% and 42% dark; an accent is itself in light and
/// 75% into the text in dark.
pub fn tile_for(color: &str, accents: &[String], family: usize, mode: Mode) -> Tile {
    let [ground, text] = grounds(family, mode);
    let (fill, line, own) = match mode {
        Mode::Light => (0.11, 0.8, 1.0),
        Mode::Dark => (0.24, 0.42, 0.75),
    };
    Tile {
        tile: mix(color, ground, fill),
        ink: mix(color, text, line),
        accents: accents.iter().map(|a| mix(a, text, own)).collect(),
    }
}

/// The lowest contrast of the line, and of each accent, over the six tiles.
pub fn measure_contrast(color: &str, accents: &[String]) -> (f64, Vec<f64>) {
    let mut line = 99.0f64;
    let mut low = vec![99.0f64; accents.len()];
    for family in 0..FAMILIES.len() {
        for mode in [Mode::Light, Mode::Dark] {
            let t = tile_for(color, accents, family, mode);
            line = line.min(contrast(&t.ink, &t.tile));
            for (i, a) in t.accents.iter().enumerate() {
                low[i] = low[i].min(contrast(a, &t.tile));
            }
        }
    }
    (line, low)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_is_javascripts() {
        assert_eq!(js_round(2.5), 3.0);
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(0.49999999999999994), 0.0);
        assert_eq!(js_round(-0.4), 0.0);
    }

    #[test]
    fn a_colour_inside_the_band_is_kept_and_one_outside_is_moved() {
        assert_eq!(hold("#2a7d75", TILE), "#2a7d75");
        let pale = hold("#ffeeee", TILE);
        let [l, a, b] = oklab(&pale);
        assert!((0.47..=0.57).contains(&l), "{pale} lightness {l}");
        assert!(js_hypot(&[a, b]) <= 0.118);
        // A grey becomes slate, not a hue picked by rounding noise.
        let grey = hold("#808080", TILE);
        let [_, a, b] = oklab(&grey);
        assert!(b < 0.0 && a < 0.0, "{grey} is a cool grey");
    }

    #[test]
    fn every_held_hue_passes_on_every_tile() {
        // The guide promises 4.5:1 for the line and 3:1 for an accent on all six tiles.
        for hue in (0..360).step_by(15) {
            let h = (hue as f64).to_radians();
            let lab = [0.7, 0.12 * h.cos(), 0.12 * h.sin()];
            let hex = to_hex(from_oklab(lab));
            let tile = hold(&hex, TILE);
            let accent = hold(&hex, ACCENT);
            let (line, accents) = measure_contrast(&tile, std::slice::from_ref(&accent));
            assert!(line >= 4.5, "{hex} as {tile}: line {line}");
            assert!(
                accents[0] >= 3.0,
                "{hex} as {accent}: accent {}",
                accents[0]
            );
        }
    }
}
