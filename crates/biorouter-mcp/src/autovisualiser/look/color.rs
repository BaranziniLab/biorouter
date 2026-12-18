//! The color arithmetic of `figure/look.mjs` (OKLab): enough to tune a color word to the palette and to
//! move a color until it reads on the ground it is drawn on. A color is `#RRGGBB` throughout.

type Triple = [f64; 3];

fn linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn encoded(v: f64) -> f64 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn rgb_of(hex: &str) -> Triple {
    [1, 3, 5].map(|i| {
        let byte = hex
            .get(i..i + 2)
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .unwrap_or(0);
        linear(f64::from(byte) / 255.0)
    })
}

fn lab(hex: &str) -> Triple {
    let [r, g, b] = rgb_of(hex);
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s,
    ]
}

fn rgb_from_lab([l0, m0, n0]: Triple) -> Triple {
    let l = (l0 + 0.396_337_777_4 * m0 + 0.215_803_757_3 * n0).powi(3);
    let m = (l0 - 0.105_561_345_8 * m0 - 0.063_854_172_8 * n0).powi(3);
    let s = (l0 - 0.089_484_177_5 * m0 - 1.291_485_548 * n0).powi(3);
    [
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
    ]
}

fn hex_of(rgb: Triple) -> String {
    let [r, g, b] = rgb.map(|v| super::js::round(255.0 * encoded(v.clamp(0.0, 1.0))) as u8);
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Lightness, chroma and hue (in degrees).
pub fn lch(hex: &str) -> Triple {
    let [l, a, b] = lab(hex);
    [
        l,
        a.hypot(b),
        (b.atan2(a).to_degrees() + 360.0).rem_euclid(360.0),
    ]
}

/// The nearest color inside sRGB with this lightness and hue: chroma comes down until it fits.
pub fn from_lch(l: f64, chroma: f64, hue: f64) -> String {
    let angle = hue.to_radians();
    let mut c = chroma;
    loop {
        let rgb = rgb_from_lab([l, c * angle.cos(), c * angle.sin()]);
        if c < 0.002 || rgb.iter().all(|v| *v > -1e-4 && *v < 1.0 + 1e-4) {
            return hex_of(rgb);
        }
        c *= 0.94;
    }
}

fn luminance(hex: &str) -> f64 {
    let [r, g, b] = rgb_of(hex);
    r * 0.2126 + g * 0.7152 + b * 0.0722
}

pub fn contrast(a: &str, b: &str) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// Lighter on a dark ground, darker on a light one, until the color reads at `want`:1. Hue and chroma stay.
pub fn reach(hex: &str, ground: &str, want: f64) -> String {
    if contrast(hex, ground) >= want {
        return hex.to_string();
    }
    let [l0, c, h] = lch(hex);
    let up = luminance(ground) < 0.18;
    let step = if up { 0.01 } else { -0.01 };
    // White on white and black on black start just inside the range, so they move too.
    let mut l = l0.clamp(0.02, 0.99);
    while (0.02..=0.99).contains(&l) {
        let moved = from_lch(l, c, h);
        if contrast(&moved, ground) >= want {
            return moved;
        }
        l += step;
    }
    if up { "#FFFFFF" } else { "#000000" }.to_string()
}

pub fn mix(a: &str, b: &str, t: f64) -> String {
    let (x, y) = (lab(a), lab(b));
    hex_of(rgb_from_lab(std::array::from_fn(|i| {
        x[i] + (y[i] - x[i]) * t
    })))
}

/// Whether two colors are too close to tell one mark from another.
pub fn alike(a: &str, b: &str) -> bool {
    let (x, y) = (lab(a), lab(b));
    x.iter()
        .zip(y)
        .map(|(x, y)| (x - y).powi(2))
        .sum::<f64>()
        .sqrt()
        < 0.04
}

pub fn hue_gap(a: f64, b: f64) -> f64 {
    ((a - b + 540.0) % 360.0 - 180.0).abs()
}
