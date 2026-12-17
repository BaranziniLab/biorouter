//! What a person or the model asks a figure to look like, beyond its default.
//!
//! The drawing is `figure/look.mjs`, which every page and native chart runs. This file is the half the
//! tool result needs, in Rust: it reads a look (`normalize`), gives it back in the one form that is
//! stored and written into the page (`canonical`), lays a later look over an earlier one (`merge`), and
//! says in one line what could not be done (`check`). The words come from `figure/look-words.json`, the
//! marks of each kind from `figure/look-adapters.json`, and `figure/look-cases.json` holds both
//! languages to the same answers. What only a drawing needs (the key's entries, ramps, sizes in pixels)
//! stays in `look.mjs`.
//!
//! A look never breaks a figure: whatever cannot be read is said and the default stays in its place.

mod color;
mod js;
mod marks;

pub use marks::{reference, reference_any};
use marks::{Bind, Env};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

/// A compiled pattern, kept for the life of the process.
macro_rules! re {
    ($pattern:expr) => {{
        static RE: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($pattern).expect("a valid pattern"));
        &*RE
    }};
}
use re;

// ---- The vocabulary.

pub(super) const WORDS_JSON: &str = include_str!("figure/look-words.json");
pub(super) const ADAPTERS_JSON: &str = include_str!("figure/look-adapters.json");
const STYLE_JSON: &str = include_str!("figure/figure-style.json");

type Table<T> = Vec<(String, T)>;

/// A JSON object read in the order it is written: messages list words in that order.
fn ordered<'de, D, T>(deserializer: D) -> Result<Table<T>, D::Error>
where
    D: Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    Map::<String, Value>::deserialize(deserializer)?
        .into_iter()
        .map(|(k, v)| {
            Ok((
                k,
                serde_json::from_value(v).map_err(serde::de::Error::custom)?,
            ))
        })
        .collect()
}

fn get<'a, T>(table: &'a [(String, T)], key: &str) -> Option<&'a T> {
    table.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn names<T>(table: &[(String, T)]) -> String {
    let names: Vec<&str> = table.iter().map(|(k, _)| k.as_str()).collect();
    names.join(", ")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Limits {
    bytes: usize,
    rules: usize,
    names_per_selector: usize,
    text: [f64; 2],
    print_text: [f64; 2],
    point_diameter: [f64; 2],
    line_width: [f64; 2],
    opacity: [f64; 2],
    multiplier: [f64; 2],
    width: [f64; 2],
    height: [f64; 2],
    aspect: [f64; 2],
    labels_max: f64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Preset {
    text: Option<f64>,
    marks: Option<f64>,
    lines: Option<f64>,
    palette: Option<String>,
    redundant: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PaletteDef {
    from: Option<String>,
    fallback: Option<String>,
    colors: Vec<String>,
    exact: bool,
    grey: bool,
    ramp: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Keys {
    look: Vec<String>,
    #[serde(deserialize_with = "ordered")]
    look_aliases: Table<String>,
    mark_shortcuts: HashMap<String, String>,
    set: Vec<String>,
    #[serde(deserialize_with = "ordered")]
    set_aliases: Table<String>,
    marks: Vec<String>,
    #[serde(deserialize_with = "ordered")]
    marks_aliases: Table<String>,
    tests: HashMap<String, String>,
    not_look: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Words {
    limits: Limits,
    #[serde(deserialize_with = "ordered")]
    steps: Table<f64>,
    #[serde(deserialize_with = "ordered")]
    text_steps: Table<f64>,
    shapes: Vec<String>,
    shape_words: HashMap<String, String>,
    #[serde(deserialize_with = "ordered")]
    dashes: Table<String>,
    dash_words: HashMap<String, String>,
    legend: Vec<String>,
    legend_words: HashMap<String, String>,
    labels: Vec<String>,
    label_words: HashMap<String, String>,
    #[serde(deserialize_with = "ordered")]
    presets: Table<Preset>,
    preset_words: HashMap<String, String>,
    fonts: Vec<String>,
    hues: HashMap<String, f64>,
    hue_light: HashMap<String, f64>,
    hue_shade: HashMap<String, f64>,
    /// The chroma of a muted word (sage, slate), where the palette has no color of its own for it.
    hue_chroma: HashMap<String, f64>,
    shade_words: HashMap<String, f64>,
    roles: HashMap<String, String>,
    brands: HashMap<String, String>,
    css: HashMap<String, String>,
    #[serde(deserialize_with = "ordered")]
    palettes: Table<PaletteDef>,
    palette_words: HashMap<String, String>,
    keys: Keys,
    /// Why a setting or a part of the page changes nothing in a kind that never has it.
    idle: HashMap<String, String>,
}

static W: LazyLock<Words> = LazyLock::new(|| {
    serde_json::from_str(WORDS_JSON).expect("figure/look-words.json holds the look's words")
});
static STYLE: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(STYLE_JSON).expect("figure/figure-style.json is JSON"));

// ---- Small text.

/// Case folded the way people type it, with one space for any run of space or underscore.
fn lower(s: &str) -> String {
    let folded = s
        .trim_matches(js::is_space)
        .to_lowercase()
        .replace('ß', "ss");
    let mut out = String::with_capacity(folded.len());
    let mut gap = false;
    for c in folded.chars() {
        if js::is_space(c) || c == '_' {
            if !gap {
                out.push(' ');
            }
            gap = true;
        } else {
            out.push(c);
            gap = false;
        }
    }
    out
}

/// A name as it is shown and matched: no control characters, cut to a length. It is text everywhere.
fn plain(s: &str, most: usize) -> String {
    let clean: String = s
        .chars()
        .filter(|c| !matches!(c, '\0'..='\u{1f}' | '\u{7f}'))
        .collect();
    js::cut(clean.trim_matches(js::is_space), most)
}

fn quote(s: &str) -> String {
    format!("\"{}\"", plain(s, 40))
}

fn quoted(items: &[String]) -> Vec<String> {
    items.iter().map(|s| quote(s)).collect()
}

/// A value in a message: a string as it is, an object as JSON.
fn shown(v: &Value) -> String {
    match v {
        Value::Null | Value::Object(_) | Value::Array(_) => quote(&js::json(v)),
        _ => quote(&js::text(v)),
    }
}

fn list_of(v: &Value) -> Vec<&Value> {
    match v {
        Value::Array(items) => items.iter().collect(),
        Value::Null => Vec::new(),
        one => vec![one],
    }
}

fn clamp(x: f64, [low, high]: [f64; 2]) -> f64 {
    high.min(low.max(x))
}

// ---- Values.

/// An amount: absolute in pixels, times the default, or added to it; for a size also a share or a shape.
#[derive(Clone, Debug, Default, PartialEq)]
struct Amount {
    abs: Option<f64>,
    unit: Option<&'static str>,
    mul: Option<f64>,
    add: Option<f64>,
    frac: Option<f64>,
    aspect: Option<f64>,
    reset: bool,
    /// Said with a word that compares ("larger"), so it goes on from the size the figure has.
    step: bool,
}

impl Amount {
    fn abs(x: f64) -> Self {
        Self {
            abs: Some(x),
            ..Self::default()
        }
    }
    fn mul(x: f64) -> Self {
        Self {
            mul: Some(x),
            ..Self::default()
        }
    }
    fn add(x: f64) -> Self {
        Self {
            add: Some(x),
            ..Self::default()
        }
    }
    fn aspect(x: f64) -> Self {
        Self {
            aspect: Some(x),
            ..Self::default()
        }
    }
    /// The amount laid on a base: what the figure draws.
    fn on(&self, base: f64, range: [f64; 2]) -> f64 {
        if self.reset {
            return base;
        }
        let value = match (self.abs, self.add, self.mul) {
            (Some(abs), _, _) => abs,
            (_, Some(add), _) => base + add,
            (_, _, Some(mul)) => base * clamp(mul, W.limits.multiplier),
            _ => return base,
        };
        clamp(value, range)
    }
    /// A later amount after this one. A size said outright stands alone, so the same look sent again changes
    /// nothing; only a word that compares goes on from here. `base` is the default in px, where it is known.
    fn then(&self, next: &Self, base: Option<f64>) -> Self {
        let Some(by) = next.mul.filter(|_| next.step && !self.reset) else {
            return next.clone();
        };
        if let Some(abs) = self.abs {
            return Self::abs(abs * by);
        }
        let added = || Some((base? + self.add?) / base?);
        match self.mul.or_else(added) {
            Some(from) => Self::mul(clamp(from * by, W.limits.multiplier)),
            None => next.clone(),
        }
    }
    /// A bare number no size in px could mean (a text of 1.4) is times the default.
    fn or_times(self, under: f64) -> Self {
        match self.abs {
            Some(abs) if self.unit.is_none() && abs > 0.0 && abs <= under => Self::mul(abs),
            _ => self,
        }
    }
    fn written(&self) -> Value {
        if self.reset {
            return json!("default");
        }
        if let Some(abs) = self.abs {
            return match self.unit.filter(|u| *u != "px") {
                Some(unit) => {
                    let n = js::fixed(abs / pixels_per(unit), 2);
                    Value::from(format!("{}{unit}", js::number_text(n)))
                }
                None => js::number(js::fixed(abs, 2)),
            };
        }
        if let Some(mul) = self.mul {
            return Value::from(format!("x{}", js::number_text(js::fixed(mul, 3))));
        }
        let add = self.add.unwrap_or(0.0);
        let sign = if add >= 0.0 { "+" } else { "" };
        Value::from(format!("{sign}{}", js::number_text(js::fixed(add, 2))))
    }
}

const UNITS: [&str; 5] = ["px", "pt", "mm", "cm", "in"];
const SCREEN_UNITS: [&str; 2] = ["px", "pt"];
const PAGE_UNITS: [&str; 4] = ["px", "mm", "cm", "in"];

fn pixels_per(unit: &str) -> f64 {
    match unit {
        "pt" => 96.0 / 72.0,
        "mm" => 96.0 / 25.4,
        "cm" => 96.0 / 2.54,
        "in" => 96.0,
        _ => 1.0,
    }
}

/// Words that take a setting or a change back.
fn is_default_word(v: &Value) -> bool {
    v.is_null()
        || v.as_str().is_some_and(|s| {
            matches!(
                lower(s).as_str(),
                "default" | "normal" | "original" | "reset" | "auto"
            )
        })
}

/// Amounts: a bare number is absolute; "x1.5", "150%" and "twice" are times the default; "+2" adds to it.
/// "larger" is times the default too, and steps on from a size the figure already has.
fn amount(v: &Value, steps: &[(String, f64)], units: &[&str]) -> Option<Amount> {
    if let Some(n) = v.as_f64() {
        return Some(Amount::abs(n));
    }
    let s = lower(v.as_str()?);
    let s = re!(r"^(make it |make them |a size of |size )").replace(&s, "");
    if is_default_word(&Value::from(s.as_ref())) {
        return Some(Amount {
            reset: true,
            ..Amount::default()
        });
    }
    let n =
        |m: &regex::Captures<'_>, i: usize| js::parse_number(m.get(i).map_or("", |g| g.as_str()));
    if let Some(m) = re!(r"^([+-])\s*([0-9]*\.?[0-9]+)\s*(px|pt)?$").captures(&s) {
        let by = n(&m, 2) * pixels_per(m.get(3).map_or("px", |u| u.as_str()));
        return Some(Amount::add(if &m[1] == "-" { -by } else { by }));
    }
    if let Some(m) = re!(r"^([0-9]*\.?[0-9]+)\s*(px|pt|mm|cm|in)?$").captures(&s) {
        let unit = m.get(2).map(|u| u.as_str());
        if unit.is_none_or(|u| units.contains(&u)) {
            let unit = unit.and_then(|u| UNITS.into_iter().find(|known| *known == u));
            return Some(Amount {
                unit,
                ..Amount::abs(n(&m, 1) * pixels_per(unit.unwrap_or("px")))
            });
        }
    }
    if let Some(m) = re!(r"^(?:x|×|\*)\s*([0-9]*\.?[0-9]+)$").captures(&s) {
        return Some(Amount::mul(n(&m, 1)));
    }
    if let Some(m) = re!(
        r"^([0-9]*\.?[0-9]+)\s*(?:x|×|times)(?: (?:as [A-Za-z0-9_]+|bigger|larger|thicker|wider))?$"
    )
    .captures(&s)
    {
        return Some(Amount::mul(n(&m, 1)));
    }
    if let Some(m) = re!(r"^([0-9]*\.?[0-9]+)\s*%$").captures(&s) {
        return Some(Amount::mul(n(&m, 1) / 100.0));
    }
    for (word, by) in [
        ("twice", 2.0),
        ("double", 2.0),
        ("doubled", 2.0),
        ("triple", 3.0),
        ("half", 0.5),
        ("halved", 0.5),
        ("quarter", 0.25),
    ] {
        if s.split(' ').any(|t| t == word) {
            return Some(Amount::mul(by));
        }
    }
    let padded = format!(" {s} ");
    let mut best: Option<&(String, f64)> = None;
    for step in steps {
        if padded.contains(&format!(" {} ", step.0))
            && best.is_none_or(|found| step.0.len() > found.0.len())
        {
            best = Some(step);
        }
    }
    best.map(|(word, by)| Amount {
        step: word.ends_with("er"),
        ..Amount::mul(*by)
    })
}

/// What a color is made of. A plain word takes the palette's own tuned version in each mode; a CSS name,
/// a brand and a hex are exact; a pair pins each mode; a shade alone moves the color that is there.
#[derive(Clone, Debug, PartialEq)]
enum Ink {
    Pair(Box<Color>, Box<Color>),
    Exact(String),
    Nothing,
    Reset,
    Shade(f64),
    Role(String, f64),
    Hue {
        hue: f64,
        light: Option<f64>,
        chroma: Option<f64>,
        shade: f64,
        /// Given to some of the marks, so it must not land on the color the others have.
        apart: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
struct Color {
    ink: Ink,
    said: String,
}

impl Color {
    fn written(&self) -> Value {
        match &self.ink {
            Ink::Pair(light, dark) => json!({"light": light.written(), "dark": dark.written()}),
            _ => Value::from(self.said.as_str()),
        }
    }
}

/// A color's words without the ones that say how light it is, and what those add up to. No words: only
/// the lightness was said.
fn without_shade(mut t: String) -> (Option<String>, f64) {
    let mut shade = 0.0;
    for (pattern, by) in [
        (
            re!(r"(?-u:\b)(slightly|a bit|a little|somewhat|a touch) (lighter|darker)(?-u:\b)"),
            0.05,
        ),
        (
            re!(r"(?-u:\b)(much|far|a lot) (lighter|darker)(?-u:\b)"),
            0.2,
        ),
    ] {
        if let Some(m) = pattern.captures(&t) {
            shade += if &m[2] == "lighter" { by } else { -by };
            t = pattern.replace(&t, " ").into_owned();
        }
    }
    let spaced = t.replace('-', " ");
    let words: Vec<&str> = spaced
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(|w| if w == "gray" { "grey" } else { w })
        .collect();
    shade += words
        .iter()
        .filter_map(|w| W.shade_words.get(*w))
        .sum::<f64>();
    let rest: Vec<&str> = words
        .iter()
        .copied()
        .filter(|w| {
            !W.shade_words.contains_key(*w)
                && ![
                    "slightly", "a", "bit", "little", "more", "shade", "of", "colour", "color",
                    "tone", "ish",
                ]
                .contains(w)
        })
        .collect();
    if rest.is_empty() && shade != 0.0 {
        return (None, shade);
    }
    let word = match (rest.is_empty(), words.as_slice()) {
        (true, [only]) => (*only).to_string(),
        _ => rest.join(" "),
    };
    (Some(word), shade)
}

fn color(v: &Value) -> Option<Color> {
    if let Value::Object(map) = v {
        let (light, dark) = (map.get("light"), map.get("dark"));
        let either =
            |a: Option<&Value>, b: Option<&Value>| a.filter(|x| !x.is_null()).or(b).and_then(color);
        let ink = Ink::Pair(
            Box::new(either(light, dark)?),
            Box::new(either(dark, light)?),
        );
        return Some(Color {
            ink,
            said: "{light, dark}".into(),
        });
    }
    let given = v.as_str()?;
    let made = |ink: Ink| {
        Some(Color {
            ink,
            said: given.to_string(),
        })
    };
    let s = lower(given);
    let s = re!(r"^(make it |in |colou?r )")
        .replace(&s, "")
        .into_owned();
    if let Some(m) = re!(r"^#([0-9a-f]{3})$").captures(&s) {
        let hex: String = m[1].chars().flat_map(|c| [c, c]).collect();
        return made(Ink::Exact(format!("#{}", hex.to_uppercase())));
    }
    if let Some(m) = re!(r"^#([0-9a-f]{6})([0-9a-f]{2})?$").captures(&s) {
        return made(Ink::Exact(format!("#{}", m[1].to_uppercase())));
    }
    if let Some(m) = re!(
        r"^rgba?\(\s*([0-9]{1,3})\s*,\s*([0-9]{1,3})\s*,\s*([0-9]{1,3})\s*(?:,\s*([0-9]*\.?[0-9]+)\s*)?\)$"
    )
    .captures(&s)
    {
        let part = |i: usize| m[i].parse::<u32>().unwrap_or(0).min(255);
        return made(Ink::Exact(format!(
            "#{:02X}{:02X}{:02X}",
            part(1),
            part(2),
            part(3)
        )));
    }
    if let Some(hex) = W.brands.get(&s) {
        return made(Ink::Exact(hex.to_uppercase()));
    }
    if ["none", "transparent", "no", "off"].contains(&s.as_str()) {
        return made(Ink::Nothing);
    }
    if is_default_word(&Value::from(s.as_str())) {
        return Some(Color {
            ink: Ink::Reset,
            said: "default".into(),
        });
    }
    let (word, shade) = without_shade(s);
    let Some(word) = word else {
        return made(Ink::Shade(shade));
    };
    if let Some(role) = W.roles.get(&word) {
        return made(Ink::Role(role.clone(), shade));
    }
    if let Some(hue) = W.hues.get(&word) {
        return made(Ink::Hue {
            hue: *hue,
            light: W.hue_light.get(&word).copied(),
            chroma: W.hue_chroma.get(&word).copied(),
            shade: shade + W.hue_shade.get(&word).copied().unwrap_or(0.0),
            apart: false,
        });
    }
    let css = W.css.get(&word.replace(' ', ""))?;
    made(Ink::Exact(css.clone()))
}

/// A shape by any of its names, and whether the words said it is hollow.
fn shape(v: &Value) -> Option<(String, bool)> {
    if !v.is_string() && !v.is_number() {
        return None;
    }
    let mut s = lower(&js::text(v));
    let hollow = re!(r"^(hollow|open|empty|unfilled) |[- ](open|hollow|empty)$").is_match(&s);
    if hollow {
        s = re!(r"^(hollow|open|empty|unfilled) |[- ](open|hollow|empty)$")
            .replace_all(&s, "")
            .into_owned();
    }
    let s = s.strip_prefix("pch ").unwrap_or(&s);
    let one = s.strip_suffix('s').unwrap_or(s);
    let known = |name: &str| W.shapes.iter().find(|shape| *shape == name);
    known(s)
        .or_else(|| W.shape_words.get(s))
        .or_else(|| W.shape_words.get(one))
        .or_else(|| known(one))
        .map(|name| (name.clone(), hollow))
}

fn dash(v: &Value) -> Option<String> {
    if let Value::Bool(on) = v {
        let dashed = get(&W.dashes, "dashed").cloned().unwrap_or_default();
        return Some(if *on { dashed } else { String::new() });
    }
    let s = lower(&js::text(v));
    if let Some(dash) = get(&W.dashes, &s) {
        return Some(dash.clone());
    }
    if let Some(name) = W.dash_words.get(&s) {
        return get(&W.dashes, name).cloned();
    }
    let parts: Vec<f64> = re!(r"[ ,]+").split(&s).map(js::parse_number).collect();
    ((2..=6).contains(&parts.len()) && parts.iter().all(|x| (0.5..=24.0).contains(x))).then(|| {
        let parts: Vec<String> = parts.into_iter().map(js::number_text).collect();
        parts.join(" ")
    })
}

fn opacity(v: &Value) -> Option<Amount> {
    let share = |x: f64| Amount::abs(clamp(if x > 1.0 { x / 100.0 } else { x }, W.limits.opacity));
    if let Some(n) = v.as_f64() {
        return Some(share(n));
    }
    let s = lower(&js::text(v));
    if re!(r"^(opaque|solid|full|not transparent|no transparency)$").is_match(&s) {
        return Some(Amount::abs(1.0));
    }
    if re!(r"^(less transparent|more solid|more opaque|stronger)$").is_match(&s) {
        return Some(Amount {
            step: true,
            ..Amount::mul(1.5)
        });
    }
    if re!(r"^(slightly |a bit |a little )?(more )?(transparent|see through|translucent|faint|faded|lighter)$")
        .is_match(&s)
    {
        let gently = re!(r"slightly|a bit|a little").is_match(&s);
        let rest = s.replacen("see through", "", 1);
        return Some(Amount {
            step: rest.contains(' ') || rest.contains("lighter"),
            ..Amount::mul(if gently { 0.8 } else { 0.55 })
        });
    }
    let a = amount(&Value::from(s), &[], &SCREEN_UNITS)?;
    if a.mul.is_some() {
        return Some(a);
    }
    a.abs.map(share)
}

/// A key by its name, an alias or either in another case.
fn key_of(
    given: &str,
    known: &'static [String],
    aliases: &'static [(String, String)],
) -> Option<&'static str> {
    let same = |a: &str| a.to_lowercase() == given.to_lowercase();
    known
        .iter()
        .find(|k| *k == given)
        .or_else(|| aliases.iter().find(|(a, _)| same(a)).map(|(_, k)| k))
        .or_else(|| known.iter().find(|k| same(k)))
        .map(String::as_str)
}

// ---- The look.

#[derive(Clone, Debug, PartialEq)]
enum Palette {
    Name(String),
    List(Vec<Color>),
    Map(Vec<(String, Color)>),
}

/// One test of a selector: `field op a`, `field between a and b`, or `field = text`.
#[derive(Clone, Debug, PartialEq)]
struct Test {
    field: String,
    abs: bool,
    op: &'static str,
    a: Option<f64>,
    b: Option<f64>,
    text: Option<String>,
}

/// Which marks a rule is for.
#[derive(Clone, Debug, Default, PartialEq)]
struct Marks {
    all: bool,
    main: bool,
    any: Option<Vec<String>>,
    or: Vec<Marks>,
    mark: Option<Vec<&'static str>>,
    name: Option<Vec<String>>,
    group: Option<Vec<String>>,
    tests: Vec<Vec<Test>>,
    top: Option<usize>,
    bottom: Option<usize>,
    by: Option<String>,
    not: Option<Box<Marks>>,
}

impl Marks {
    fn main() -> Self {
        Self {
            main: true,
            ..Self::default()
        }
    }
    fn every() -> Self {
        Self {
            all: true,
            ..Self::default()
        }
    }
    /// Marks picked by their values ("top 2", where, top, bottom, or all but those), not by their names.
    fn by_value(&self) -> bool {
        (self.any.as_ref()).is_some_and(|any| any.iter().all(|s| counted(s).is_some()))
            || !self.tests.is_empty()
            || self.top.is_some()
            || self.bottom.is_some()
            || self.or.iter().any(Self::by_value)
            || (self.not.is_some()
                && self.any.is_none()
                && self.name.is_none()
                && self.group.is_none())
    }
    /// The selector as it is written in a look, or None for the kind's main marks.
    fn written(&self) -> Option<Value> {
        if self.all {
            return Some(json!("all"));
        }
        if self.main {
            return None;
        }
        if let Some(any) = &self.any {
            return Some(match any.as_slice() {
                [one] => json!(one),
                many => json!(many),
            });
        }
        if !self.or.is_empty() {
            return Some(self.or.iter().filter_map(Self::written).collect());
        }
        let mut out = Map::new();
        if let Some(mark) = &self.mark {
            out.insert(
                "mark".into(),
                match mark.as_slice() {
                    [one] => json!(one),
                    many => json!(many),
                },
            );
        }
        for (key, list) in [("name", &self.name), ("group", &self.group)] {
            if let Some(list) = list {
                out.insert(key.into(), json!(list));
            }
        }
        if !self.tests.is_empty() {
            let alternatives: Vec<String> = self
                .tests
                .iter()
                .map(|all| {
                    let tests: Vec<String> = all.iter().map(Test::written).collect();
                    tests.join(" and ")
                })
                .collect();
            out.insert("where".into(), alternatives.join(" or ").into());
        }
        for (key, n) in [("top", self.top), ("bottom", self.bottom)] {
            if let Some(n) = n {
                out.insert(key.into(), json!(n));
            }
        }
        if let Some(by) = &self.by {
            out.insert("by".into(), json!(by));
        }
        if let Some(not) = self.not.as_ref().and_then(|not| not.written()) {
            out.insert("not".into(), not);
        }
        Some(Value::Object(out))
    }
}

impl Test {
    fn field_written(&self, label: &str) -> String {
        if self.abs {
            format!("|{label}|")
        } else {
            label.to_string()
        }
    }
    fn value(&self) -> String {
        match (self.a, &self.text) {
            (Some(a), _) => js::number_text(a),
            (None, Some(text)) => text.clone(),
            (None, None) => String::new(),
        }
    }
    fn written(&self) -> String {
        let field = self.field_written(&self.field);
        if self.op == "in" {
            let b = js::number_text(self.b.unwrap_or(f64::NAN));
            return format!("{field} between {} and {b}", self.value());
        }
        format!("{field} {} {}", self.op, self.value())
    }
}

/// One change a rule makes.
#[derive(Clone, Debug, PartialEq)]
enum Change {
    Color(Color),
    Amount(Amount),
    Flag(bool),
    Text(String),
    Reset,
}

impl Change {
    fn is_reset(&self) -> bool {
        match self {
            Change::Reset => true,
            Change::Amount(a) => a.reset,
            Change::Color(c) => c.ink == Ink::Reset,
            _ => false,
        }
    }
    /// The change as a person would say it, or None for one that says nothing.
    fn in_words(&self, key: &str) -> Option<String> {
        if self.is_reset() {
            return None;
        }
        Some(match (key, self) {
            ("color", Change::Color(c)) => color_words(c),
            ("label", Change::Flag(on)) => if *on { "named" } else { "not named" }.into(),
            ("label", Change::Text(text)) => format!("named {}", quote(text)),
            ("hollow" | "hidden", Change::Flag(on)) => match (key, on) {
                (_, true) => key.into(),
                ("hidden", _) => "shown".into(),
                _ => "filled".into(),
            },
            ("ring", Change::Flag(false)) => "without a ring".into(),
            ("ring", Change::Flag(true)) => "ringed".into(),
            ("shape", Change::Text(shape)) => format!("as {shape}"),
            ("dash", Change::Text(dash)) => match W.dashes.iter().find(|(_, d)| d == dash) {
                Some((name, _)) => name.clone(),
                None => format!("dash {dash}"),
            },
            ("order", Change::Text(order)) => format!("in {order}"),
            ("key", _) => return None,
            (key, Change::Color(c)) => format!("{key} {}", color_words(c)),
            ("opacity", Change::Amount(a)) => match a.abs {
                Some(abs) => format!("opacity {}", js::number_text(abs)),
                None => format!("opacity {}", sized(a)),
            },
            (key, Change::Amount(a)) => format!("{key} {}", sized(a)),
            (key, Change::Text(text)) => format!("{key} {text}"),
            (_, Change::Flag(_) | Change::Reset) => return None,
        })
    }
    fn written(&self, key: &str) -> Value {
        match self {
            _ if self.is_reset() => json!("default"),
            Change::Color(c) => c.written(),
            // A rule's absolute amount is kept in pixels, whatever unit it was said in.
            Change::Amount(a) => match a.abs {
                Some(abs) => js::number(abs),
                None => a.written(),
            },
            Change::Flag(on) => json!(on),
            Change::Text(text) => {
                debug_assert!(key != "color");
                json!(text)
            }
            Change::Reset => json!("default"),
        }
    }
}

type Set = Vec<(&'static str, Change)>;

fn put(set: &mut Set, key: &'static str, change: Change) {
    match set.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = change,
        None => set.push((key, change)),
    }
}

/// Where a rule came from, which decides how it is named when it matches nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Origin {
    /// The look just sent: rule 1, or a setting written without a rule.
    Now(i32),
    /// The look the figure already had, by the rule's place in it.
    Earlier(usize),
    /// A report's own look, laid under every panel's.
    Report(i32),
}

impl Origin {
    /// What the rule is called, or None for a setting written without one.
    fn called(self) -> Option<String> {
        match self {
            Self::Now(i) | Self::Report(i) if i < 0 => None,
            Self::Now(i) => Some(format!("rule {}", i + 1)),
            Self::Report(i) => Some(format!("rule {} of the report's look", i + 1)),
            Self::Earlier(_) => Some("a rule this figure already had".into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Rule {
    from: Origin,
    /// The marks are the ones that keep their color: what the rule does is for the rest.
    only: bool,
    marks: Marks,
    set: Set,
}

impl Rule {
    /// What the rule is called, or None for a setting written without one.
    fn called(&self) -> Option<String> {
        if self.only && !matches!(self.from, Origin::Earlier(_)) {
            return Some("only".into());
        }
        self.from.called()
    }
}

/// A look that was read: every value is a number, a closed word or a color this file made itself.
#[derive(Clone, Debug, Default, PartialEq)]
struct Look {
    text: Option<Amount>,
    width: Option<Amount>,
    height: Option<Amount>,
    gap: Option<Amount>,
    palette: Option<Palette>,
    legend: Option<String>,
    grid: Option<bool>,
    labels: Option<Value>,
    font: Option<String>,
    x: Option<Map<String, Value>>,
    y: Option<Map<String, Value>>,
    shapes: Option<bool>,
    /// Which way a bar chart's bars run: "upright" or "sideways". Unset, the names decide.
    bars: Option<&'static str>,
    preset: Vec<String>,
    rules: Vec<Rule>,
    reset_all: bool,
    reset: Vec<&'static str>,
}

impl Look {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }
    fn axis(&self, key: &str) -> Option<&Map<String, Value>> {
        if key == "x" {
            self.x.as_ref()
        } else {
            self.y.as_ref()
        }
    }
    fn presets(&self) -> impl Iterator<Item = &'static Preset> + '_ {
        self.preset.iter().filter_map(|p| get(&W.presets, p))
    }
    /// How many times larger the presets draw the words.
    fn text_times(&self) -> f64 {
        self.presets().map(|p| p.text.unwrap_or(1.0)).product()
    }
    fn for_print(&self) -> bool {
        self.width
            .as_ref()
            .and_then(|w| w.unit)
            .is_some_and(|u| ["mm", "cm", "in"].contains(&u))
            || self.preset.iter().any(|p| p == "print")
    }
    /// "larger" on a figure whose report set the size steps on from that size. The figure keeps the size it
    /// came to, so drawing it again changes nothing.
    fn take_steps(&mut self, drawn: &Look) {
        for (own, drawn) in [
            (&mut self.text, &drawn.text),
            (&mut self.width, &drawn.width),
            (&mut self.height, &drawn.height),
        ] {
            if own.as_ref().is_some_and(|size| size.step) {
                own.clone_from(drawn);
            }
        }
        for rule in self.rules.iter_mut().filter(|rule| !rule.only) {
            let same = |other: &&Rule| !other.only && other.marks == rule.marks;
            let Some(same) = drawn.rules.iter().find(same) else {
                continue;
            };
            for (key, change) in &mut rule.set {
                let drawn = same.set.iter().find(|(k, _)| k == key);
                if let (Change::Amount(Amount { step: true, .. }), Some((_, drawn))) =
                    (&change, drawn)
                {
                    *change = drawn.clone();
                }
            }
        }
    }
    fn not_log(&mut self, key: &str) {
        let axis = if key == "x" { &mut self.x } else { &mut self.y };
        if let Some(axis) = axis {
            axis.shift_remove("log");
        }
    }
    fn clear(&mut self, key: &str) {
        match key {
            "text" => self.text = None,
            "width" => self.width = None,
            "height" => self.height = None,
            "gap" => self.gap = None,
            "palette" => self.palette = None,
            "legend" => self.legend = None,
            "grid" => self.grid = None,
            "labels" => self.labels = None,
            "font" => self.font = None,
            "x" => self.x = None,
            "y" => self.y = None,
            "shapes" => self.shapes = None,
            "bars" => self.bars = None,
            "preset" => self.preset.clear(),
            "rules" => self.rules.clear(),
            "only" => self.rules.retain(|rule| !rule.only),
            _ => {}
        }
    }
}

/// Something that was not done as asked. `unread` is a selector nobody could read, so its rule is skipped
/// rather than reach marks nobody named.
#[derive(Debug)]
struct Issue {
    say: String,
    unread: bool,
}

#[derive(Debug, Default)]
struct Issues(Vec<Issue>);

impl Issues {
    fn say(&mut self, say: impl Into<String>) {
        self.0.push(Issue {
            say: say.into(),
            unread: false,
        });
    }
    fn unread(&mut self, say: impl Into<String>) {
        self.0.push(Issue {
            say: say.into(),
            unread: true,
        });
    }
}

/// A look may be anything a model or a stored record holds: it is copied with a depth, a count and a
/// length for every part first, and what is past them leaves the default in place.
fn plain_data(v: &Value) -> Option<Value> {
    fn copy(v: &Value, depth: usize, count: &mut usize) -> Option<Value> {
        *count += 1;
        if *count > 2000 || depth > 8 {
            return None;
        }
        Some(match v {
            Value::String(s) => Value::from(js::cut(s, 2000)),
            Value::Array(items) => items
                .iter()
                .take(256)
                .map(|x| copy(x, depth + 1, count))
                .collect::<Option<Vec<_>>>()?
                .into(),
            Value::Object(map) => {
                let mut out = Map::new();
                for (k, x) in map.iter().take(64).filter(|(k, _)| *k != "__proto__") {
                    out.insert(k.clone(), copy(x, depth + 1, count)?);
                }
                Value::Object(out)
            }
            other => other.clone(),
        })
    }
    copy(v, 0, &mut 0)
}

/// One look that works, given with whatever could not be read, so the next call lands.
const EXAMPLE: &str =
    r#"{"text": "larger", "only": {"top": 2}, "rules": [{"marks": "TP53", "color": "navy"}]}"#;
/// Where the model finds every word a look takes.
const EVERY_WORD: &str = "describe_figure with look: true lists every word";

/// Names of settings nobody has, with the ones to use.
fn say_strange(strange: &[String], issues: &mut Issues) {
    if !strange.is_empty() {
        let are = if strange.len() > 1 {
            "are not look settings"
        } else {
            "is not a look setting"
        };
        issues.say(format!(
            "{} {are}; use text, only, palette or rules, such as {EXAMPLE} ({EVERY_WORD})",
            strange[..strange.len().min(4)].join(" and ")
        ));
    }
}

/// What does the job of a word that is not look at all, such as a file or a dpi.
fn instead(given: &str) -> Option<&'static String> {
    let (word, words) = (lower(given), &W.keys.not_look);
    (words.get(&word)).or_else(|| words.get(word.strip_suffix('s').unwrap_or(&word)))
}

/// Which way a chart's own data says its bars run, read as a look reads `bars`: the key or a word the look takes
/// for it (`orientation`, `direction`), and the same words for each way. A word under `bars` that is no way is
/// said. Under another key it may mean something else, such as an angle, so it is let be.
pub(super) fn bars_said(chart: &Map<String, Value>) -> Result<Option<&'static str>, String> {
    let way = |given: &Value| given.as_str().and_then(bars_of);
    if let Some((key, given)) = chart
        .iter()
        .find(|(key, given)| key.eq_ignore_ascii_case("bars") && !given.is_null())
    {
        return way(given).map(Some).ok_or_else(|| {
            format!(r#"{key} {given} is not upright or sideways; say "bars": "upright" or "bars": "sideways""#)
        });
    }
    let is_bars = |key: &String| key_of(key, &W.keys.look, &W.keys.look_aliases) == Some("bars");
    Ok(chart
        .iter()
        .filter(|(key, _)| is_bars(key))
        .find_map(|(_, given)| way(given)))
}

/// Which way bars run, from a word or a short request ("vertical", "make the bars horizontal", "turn the chart
/// sideways"): one way, and every other word one that only says what is turned. Anything else reads as no way at
/// all. look.mjs has the same.
fn bars_of(given: &str) -> Option<&'static str> {
    const WAYS: [(&str, &[&str]); 2] = [
        (
            "upright",
            &[
                "upright",
                "vertical",
                "vertically",
                "standing",
                "stand",
                "up",
                "column",
                "columns",
            ],
        ),
        (
            "sideways",
            &[
                "sideways",
                "horizontal",
                "horizontally",
                "side",
                "lying",
                "flat",
            ],
        ),
    ];
    const FILLER: [&str; 33] = [
        "make", "the", "bars", "bar", "chart", "charts", "graph", "plot", "figure", "turn",
        "rotate", "flip", "it", "a", "lay", "on", "its", "their", "them", "put", "draw", "show",
        "set", "please", "be", "to", "run", "should", "with", "so", "they", "are", "in",
    ];
    let mut way = None;
    for word in lower(given)
        .split(|c: char| !c.is_ascii_lowercase())
        .filter(|w| !w.is_empty())
    {
        let here = WAYS
            .iter()
            .find(|(_, words)| words.contains(&word))
            .map(|(w, _)| *w);
        match (here, way) {
            (Some(here), Some(was)) if here != was => return None,
            (Some(here), _) => way = Some(here),
            (None, _) if !FILLER.contains(&word) => return None,
            (None, _) => {}
        }
    }
    way
}

/// Past about 9 em (18 letters) a name cannot stand turned under its bar, so the bars may lie down.
const LONG_BAR_NAME: usize = 18;
const SIDEWAYS: &str =
    r#"the bars may run sideways so their names fit, unless the look says {"bars": "upright"}"#;

/// Whether the figure's own data says which way its bars run (a chart's `bars`).
fn told_bars(payload: &Value) -> bool {
    payload["bars"].as_str().and_then(bars_of).is_some()
}

/// Which way a chart's own data says its bars run, for its page to draw as a look's `bars` would (None where it
/// says nothing). A kind whose bars do not turn, such as a line chart, cannot: that is said as a look's `bars` is.
pub fn data_bars(kind: &str, payload: &Value) -> Result<Option<&'static str>, String> {
    let Some(way) = payload["bars"].as_str().and_then(bars_of) else {
        return Ok(None);
    };
    match marks::adapter(kind).turns {
        Some(_) => Ok(Some(way)),
        None => Err(format!(
            "bars: {}",
            W.idle.get("bars").map_or("", String::as_str)
        )),
    }
}

/// What a figure drawn with no look chooses by itself, and how to change it, in one sentence for the model: a bar
/// chart of named groups lays its bars on their side when the names are too long to stand under them. None where
/// it chooses nothing, or its data says which way.
pub fn chosen_by_itself(kind: &str, payload: &Value) -> Option<String> {
    let names = marks::adapter(kind).turns.as_deref()?;
    (!told_bars(payload) && longest_bar_name(names, payload) > LONG_BAR_NAME).then(|| {
        let mut said = SIDEWAYS.to_owned();
        if let Some(first) = said.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        said + "."
    })
}

/// Where in a list of series names the palette has run out: past the tenth color, each one drawn in the gray. A
/// quiet name ("Other", "Background") is gray by intent and never uses up a color. figure-core.mjs colors alike.
pub fn past_the_palette(names: &[String]) -> Vec<usize> {
    let quiet = STYLE["quiet"].as_array();
    let colors = STYLE["modes"]["light"]["series"]
        .as_array()
        .map_or(0, Vec::len);
    let loud = |name: &String| {
        let name = name.trim().to_lowercase();
        !quiet.is_some_and(|q| q.iter().any(|x| *x == name.as_str()))
    };
    (names.iter().enumerate())
        .filter(|(_, name)| loud(name))
        .skip(colors)
        .map(|(at, _)| at)
        .collect()
}

/// Whether a look as written gives a figure other colors: a palette or a preset, by any of their names.
pub fn gives_colors(look: &Value) -> bool {
    match look {
        Value::Object(map) => map.iter().any(|(key, given)| {
            !given.is_null()
                && matches!(
                    key_of(key, &W.keys.look, &W.keys.look_aliases),
                    Some("palette" | "preset")
                )
        }),
        Value::Array(layers) => layers.iter().any(gives_colors),
        Value::String(text) => serde_json::from_str::<Value>(text)
            .is_ok_and(|look| !look.is_string() && gives_colors(&look)),
        _ => false,
    }
}

/// A series' name as a receipt lists it: on one line, at most 40 letters.
pub fn series_name(name: &str) -> String {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        "unnamed".to_owned()
    } else if name.chars().nth(40).is_some() {
        format!("{}…", name.chars().take(40).collect::<String>())
    } else {
        name
    }
}

/// One sentence for a receipt when a figure has more series than colors: which share the gray, named as given (three,
/// and how many more), and what to do. `what` is the word for them, as "Series" or "Groups". None for no names.
pub fn past_the_palette_sentence(what: &str, past: &[String]) -> Option<String> {
    let listed = match past {
        [] => return None,
        [a, b, c, rest @ ..] if !rest.is_empty() => {
            format!("{a}, {b}, {c} and {} more", rest.len())
        }
        all => all.join(", "),
    };
    Some(format!(
        "{what} past the tenth ({listed}) share the gray; group them or split the figure."
    ))
}

/// How long, in letters, the longest name under a chart's bars is. `names` says where the payload keeps them:
/// "labels", or "points.label".
fn longest_bar_name(names: &str, payload: &Value) -> usize {
    let (list, key) = names.split_once('.').unwrap_or((names, ""));
    (payload[list].as_array().into_iter().flatten())
        .filter_map(|x| if key.is_empty() { x } else { &x[key] }.as_str())
        .map(|n| n.chars().count())
        .max()
        .unwrap_or(0)
}

/// A key that names marks the way a model writes one ("error_bars", "errorBars", "error-bars"), with the change
/// after it where one is written ("error_bar_width"): the mark word and the change's name. look.mjs has the same.
fn mark_key(given: &str) -> Option<(String, Option<String>)> {
    let mut spaced = String::with_capacity(given.len() + 4);
    let mut after_small = false;
    for c in given.chars() {
        if c.is_ascii_uppercase() && after_small {
            spaced.push(' ');
        }
        after_small = c.is_ascii_lowercase() || c.is_ascii_digit();
        spaced.push(if c == '-' { ' ' } else { c });
    }
    let folded = lower(&spaced);
    let words: Vec<&str> = folded.split(' ').filter(|w| !w.is_empty()).collect();
    let whole = words.join(" ");
    if marks::mark_type_of(&whole).is_some() {
        return Some((whole, None));
    }
    let changes = |name: &str| key_of(name, &W.keys.set, &W.keys.set_aliases).is_some();
    (1..words.len()).rev().find_map(|cut| {
        let head = words[..cut].join(" ");
        marks::mark_type_of(&head)?;
        let tail = [words[cut..].join(" "), words[cut..].concat()];
        let change = tail.into_iter().find(|name| changes(name))?;
        Some((head, Some(change)))
    })
}

/// What a bare value given to a mark word changes, where that is plain: false hides the marks, a size word or a
/// number sizes them, a color word colors them, a dash or a shape word draws them so. None where it is not plain,
/// or the marks take no such change.
fn mark_change(mark: &str, v: &Value) -> Option<(&'static str, Value)> {
    const HIDE: [&str; 7] = ["hide", "hidden", "none", "off", "no", "remove", "invisible"];
    const SHOW: [&str; 5] = ["show", "shown", "on", "yes", "visible"];
    let can = marks::can(mark)?;
    let sized = ["size", "width"].into_iter().find(|key| can.contains(key));
    let (key, value) = match v {
        Value::Bool(on) => ("hidden", Value::Bool(!on)),
        Value::Number(_) => (sized?, v.clone()),
        Value::String(s) => {
            let word = lower(s);
            if HIDE.contains(&word.as_str()) {
                ("hidden", Value::Bool(true))
            } else if SHOW.contains(&word.as_str()) {
                ("hidden", Value::Bool(false))
            } else if is_default_word(v) {
                return None;
            } else if amount(v, &W.steps, &SCREEN_UNITS).is_some() {
                (sized?, v.clone())
            } else if color(v).is_some_and(|c| c.ink != Ink::Nothing) {
                ("color", v.clone())
            } else if can.contains(&"dash") && dash(v).is_some() {
                ("dash", v.clone())
            } else if can.contains(&"shape") && shape(v).is_some() {
                ("shape", v.clone())
            } else {
                return None;
            }
        }
        _ => return None,
    };
    can.contains(&key).then_some((key, value))
}

/// A setting named for marks, where its meaning is plain: {"error_bars": false}, {"points": "terracotta"},
/// {"error_bar_width": 2} or {"caption": {"size": "smaller"}}. It is the rule a model would have written.
fn mark_rule(given: &str, v: &Value) -> Option<Value> {
    let (word, change) = mark_key(given)?;
    let mark = marks::mark_type_of(&word)?;
    let mut rule = Map::from_iter([("marks".to_string(), Value::from(word))]);
    match (change, v) {
        (Some(change), _) => {
            rule.insert(change, v.clone());
        }
        // An object of changes; one that also says which of the marks ({"top": 3}) is a rule to write out.
        (None, Value::Object(map)) => {
            let selects = |k: &String| {
                SELECTORS.contains(&k.as_str())
                    || (key_of(k, &W.keys.marks, &W.keys.marks_aliases).is_some()
                        && !W.keys.set.contains(k))
            };
            if map.is_empty() || map.keys().any(selects) {
                return None;
            }
            rule.extend(map.clone());
        }
        (None, _) => {
            let (key, value) = mark_change(mark, v)?;
            rule.insert(key.into(), value);
        }
    }
    Some(Value::Object(rule))
}

/// Why a setting named for marks was not read, with the rule that would be.
fn unread_mark_rule(given: &str, v: &Value) -> Option<String> {
    let (word, _) = mark_key(given)?;
    let mark = marks::mark_type_of(&word)?;
    if v.is_object() {
        return Some(format!(
            "{} was not read; to change some of the {word}, write a rule, such as {{\"rules\": [{{\"marks\": {{\"mark\": \"{word}\", \"top\": 3}}, \"color\": \"navy\"}}]}}",
            quote(given)
        ));
    }
    let change = if marks::can(mark).is_some_and(|can| can.contains(&"hidden")) {
        r#""hidden": true"#
    } else {
        r#""color": "navy""#
    };
    Some(format!(
        "{}: {} was not read; to change the {word}, write a rule, such as {{\"rules\": [{{\"marks\": \"{word}\", {change}}}]}}",
        quote(given),
        shown(v)
    ))
}

/// A look (an object, its JSON text, or a bare list of rules) in the form the rest of this file reads.
#[allow(clippy::too_many_lines)]
fn normalize(raw: &Value, issues: &mut Issues) -> Option<Look> {
    let parsed;
    let mut given = raw;
    match raw {
        Value::Null => return None,
        Value::String(s) if s.is_empty() => return None,
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) => {
                parsed = v;
                given = &parsed;
            }
            // A look that is only a request about the bars ("make the bars vertical") is that setting.
            Err(_) => match bars_of(s) {
                Some(way) => {
                    parsed = json!({ "bars": way });
                    given = &parsed;
                }
                None => {
                    issues.say(format!(
                        "look is not JSON, so the default look stays; it takes settings, such as {EXAMPLE} ({EVERY_WORD})"
                    ));
                    return None;
                }
            },
        },
        _ => {}
    }
    let Some(copied) = plain_data(given) else {
        issues.say(format!(
            "look is not usable (nested too deeply or not plain data), so the default look stays; send plain settings, such as {EXAMPLE}"
        ));
        return None;
    };
    let mut map = match copied {
        Value::Array(rules) => Map::from_iter([("rules".to_string(), Value::Array(rules))]),
        Value::Object(map) => map,
        _ => {
            issues.say(format!(
                "look must be an object of settings, such as {EXAMPLE}"
            ));
            return None;
        }
    };
    if !fit(&mut map, issues) {
        return None;
    }

    let mut out = Look::default();
    let mut loose = Map::new();
    let mut reset: Vec<&'static str> = Vec::new();
    let mut strange: Vec<String> = Vec::new();
    let mut only = None;
    // Settings named for marks ({"error_bars": false}) are rules, each with a number of its own below the others'.
    let mut marked: Vec<Rule> = Vec::new();
    fn by_marks(r: &Value, marked: &mut Vec<Rule>, issues: &mut Issues) {
        let i = -3 - marked.len() as i32;
        marked.extend(rule(r, i, issues));
    }
    for (given, v) in &map {
        let key = match key_of(given, &W.keys.look, &W.keys.look_aliases) {
            Some("only") if lists_rules(v) => Some("rules"),
            key => key,
        };
        let Some(key) = key else {
            let change = W
                .keys
                .mark_shortcuts
                .get(given)
                .map(String::as_str)
                .or_else(|| key_of(given, &W.keys.set, &W.keys.set_aliases));
            if change.is_some() {
                loose.insert(given.clone(), v.clone());
                continue;
            }
            if let Some(r) = mark_rule(given, v) {
                by_marks(&r, &mut marked, issues);
                continue;
            }
            match (instead(given), unread_mark_rule(given, v)) {
                (Some(other), _) => {
                    issues.say(format!("{} is not a look setting: {other}", quote(given)))
                }
                (None, Some(unread)) => issues.say(unread),
                (None, None) => strange.push(quote(given)),
            }
            continue;
        };
        // "auto" is a place and an amount of its own for these two; the other words take the setting back.
        let auto = (key == "legend" || key == "labels")
            && v.as_str().map_or(v.is_null(), |s| lower(s) == "auto");
        if key != "rules" && key != "reset" && is_default_word(v) && !auto {
            reset.push(key);
            continue;
        }
        // "bars": "terracotta" is about the bars themselves, not which way they run. A bare number or true is
        // neither, so it is refused as before.
        let no_way = (v.is_string() || v.is_object()) && v.as_str().and_then(bars_of).is_none();
        if let Some(r) = (key == "bars" && no_way)
            .then(|| mark_rule("bars", v))
            .flatten()
        {
            by_marks(&r, &mut marked, issues);
            continue;
        }
        match key {
            "only" if v == &Value::Bool(false) => reset.push(key),
            "only" => only = only_rule(v, -2, issues),
            _ => setting(&mut out, key, v, &mut reset, issues),
        }
    }
    say_strange(&strange, issues);
    if !out.reset_all {
        for key in reset {
            if !out.reset.contains(&key) {
                out.reset.push(key);
            }
        }
    }
    hold_sizes(&mut out, issues);
    // They come before the rules written as rules, so those win.
    if !marked.is_empty() {
        out.rules.splice(..0, marked);
        let over = out.rules.len().saturating_sub(W.limits.rules);
        out.rules.drain(..over);
    }
    // {"color": "green"} with no rule is a rule for the kind's main marks.
    if !loose.is_empty() {
        let mut whole = Map::from_iter([("marks".to_string(), json!("main"))]);
        js::lay_over(&mut whole, &loose);
        if let Some(rule) = rule(&Value::Object(whole), -1, issues) {
            out.rules.insert(0, rule);
            let over = out.rules.len().saturating_sub(W.limits.rules);
            out.rules.drain(..over);
        }
    }
    // `only` is a rule too. It comes first, so the other rules of the same look win.
    out.rules.splice(..0, only);
    (!out.is_empty()).then_some(out)
}

/// `"highlight": [{"marks": ..., "color": ...}]` is a list of rules; `"highlight": ["TP53"]` names what keeps
/// its color.
fn lists_rules(v: &Value) -> bool {
    let change = |name: &String| key_of(name, &W.keys.marks, &W.keys.marks_aliases).is_none();
    list_of(v).into_iter().any(|part| match part {
        Value::Object(map) => map.keys().any(change),
        Value::Array(items) => !items.is_empty(),
        _ => false,
    })
}

/// The marks that keep their color: everything else turns gray.
fn only_rule(v: &Value, i: i32, issues: &mut Issues) -> Option<Rule> {
    let from = issues.0.len();
    let marks = selector(v, issues).filter(|marks| !marks.all)?;
    let gray = Color {
        ink: Ink::Role("other".into(), 0.0),
        said: "other".into(),
    };
    (!issues.0[from..].iter().any(|issue| issue.unread)).then(|| Rule {
        from: Origin::Now(i),
        only: true,
        marks,
        set: vec![("color", Change::Color(gray))],
    })
}

/// Over the size limit, later rules are kept and the earliest dropped until it fits; settings never are.
fn fit(map: &mut Map<String, Value>, issues: &mut Issues) -> bool {
    let most = W.limits.bytes;
    let size = |map: &Map<String, Value>| js::len(&js::json(&Value::Object(map.clone())));
    if size(map) <= most {
        return true;
    }
    let rules = match map.get("rules") {
        Some(Value::Array(rules)) => rules.clone(),
        _ => Vec::new(),
    };
    let mut without = map.clone();
    without.insert("rules".into(), json!([]));
    let mut used = size(&without);
    let sizes: Vec<usize> = rules.iter().map(|r| js::len(&js::json(r))).collect();
    // Every rule kept costs its own text and, after the first, a comma.
    used += sizes.iter().sum::<usize>() + sizes.len().saturating_sub(1);
    let mut cut = 0;
    while cut < rules.len() && used > most {
        used -= sizes[cut] + usize::from(cut + 1 < rules.len());
        cut += 1;
    }
    let kib = most / 1024;
    if used > most {
        issues.say(format!(
            "look is over {kib} KiB even without rules, so the default look stays; send only what differs, such as {EXAMPLE}"
        ));
        return false;
    }
    map.insert("rules".into(), Value::Array(rules[cut..].to_vec()));
    let rules = if cut > 1 { "rules were" } else { "rule was" };
    issues.say(format!(
        "look was over {kib} KiB, so the first {cut} {rules} dropped"
    ));
    true
}

/// On, off or neither, from a flag or the words for one.
fn switch(v: &Value, on: &[&str], off: &[&str]) -> Option<bool> {
    if let Value::Bool(b) = v {
        return Some(*b);
    }
    let s = lower(&js::text(v));
    if on.contains(&s.as_str()) {
        Some(true)
    } else if off.contains(&s.as_str()) {
        Some(false)
    } else {
        None
    }
}

/// The presets a list names, each None where there is none of that name.
fn presets_of(v: &Value) -> Vec<Option<String>> {
    list_of(v)
        .into_iter()
        .map(|p| {
            let s = lower(&js::text(p));
            if get(&W.presets, &s).is_some() {
                Some(s)
            } else {
                W.preset_words.get(&s).cloned()
            }
        })
        .collect()
}

/// One of the settings that say how large something is.
fn size_setting(out: &mut Look, key: &str, v: &Value, issues: &mut Issues) {
    let word = v.as_str().map(lower);
    let word = word.as_deref();
    let expected = |what: String| format!("{key} {} is not {what}", shown(v));
    match key {
        "text" => match amount(v, &W.text_steps, &SCREEN_UNITS) {
            Some(a) => out.text = Some(a.or_times(W.limits.multiplier[1])),
            None => issues.say(expected(
                "a text size (a number of px, \"8pt\", \"larger\", \"x1.2\")".into(),
            )),
        },
        "gap" => {
            let gap = match word {
                Some("none" | "no" | "0" | "touching") => Some(Amount::abs(0.0)),
                _ => amount(v, &W.steps, &SCREEN_UNITS),
            };
            match gap {
                Some(a) => out.gap = Some(a),
                None => issues.say(expected(
                    "a gap between bars (\"larger\", \"x2\", \"smaller\", \"none\")".into(),
                )),
            }
        }
        "width" => {
            let frac = match word {
                Some("full" | "column") => Some(1.0),
                Some("half") => Some(0.5),
                Some("third") => Some(0.34),
                Some("two thirds") => Some(0.67),
                _ => None,
            };
            let width = match frac {
                Some(frac) => Some(Amount {
                    frac: Some(frac),
                    ..Amount::default()
                }),
                None => {
                    amount(v, &W.steps, &PAGE_UNITS).map(|a| a.or_times(W.limits.multiplier[1]))
                }
            };
            match width {
                Some(a) => out.width = Some(a),
                None => issues.say(expected(
                    "a width (px, \"85mm\", \"half\", \"wider\")".into(),
                )),
            }
        }
        "height" => {
            let ratio = re!(r"^([0-9]+(?:\.[0-9]+)?)\s*[:/x]\s*([0-9]+(?:\.[0-9]+)?)$")
                .captures(word.unwrap_or(""))
                .map(|m| js::parse_number(&m[2]) / js::parse_number(&m[1]));
            let aspect = ratio.or(match word {
                Some("square") => Some(1.0),
                Some("wide" | "landscape") => Some(0.5),
                Some("tall" | "portrait") => Some(1.25),
                _ => v.as_f64().filter(|n| *n <= W.limits.aspect[1]),
            });
            let height = match aspect {
                Some(aspect) => Some(Amount::aspect(clamp(aspect, W.limits.aspect))),
                None => amount(v, &W.steps, &PAGE_UNITS),
            };
            match height {
                Some(a) => out.height = Some(a),
                None => issues.say(expected(
                    "a height (px, \"4:3\", \"square\", \"shorter\")".into(),
                )),
            }
        }
        _ => {}
    }
}

/// How many names: a word, or a number.
fn labels_of(v: &Value, choice: &str) -> Option<Value> {
    let count = |n: f64| js::number(js::round(clamp(n, [0.0, W.limits.labels_max])));
    if let Some(n) = v.as_f64() {
        Some(count(n))
    } else if W.labels.iter().any(|l| l == choice) {
        Some(json!(choice))
    } else if let Some(word) = W.label_words.get(choice) {
        Some(json!(word))
    } else if !choice.is_empty() && choice.bytes().all(|b| b.is_ascii_digit()) {
        Some(count(js::parse_number(choice)))
    } else {
        None
    }
}

/// One figure-wide setting.
#[allow(clippy::too_many_lines)]
fn setting(
    out: &mut Look,
    key: &'static str,
    v: &Value,
    reset: &mut Vec<&'static str>,
    issues: &mut Issues,
) {
    let expected = |what: String| format!("{key} {} is not {what}", shown(v));
    // For a place or an amount of names: false is none, true and nothing are auto.
    let choice = match v {
        Value::Bool(false) => "none".to_string(),
        Value::Bool(true) | Value::Null => "auto".to_string(),
        other => lower(&js::text(other)),
    };
    match key {
        "text" | "gap" | "width" | "height" => size_setting(out, key, v, issues),
        "font" => {
            let given = lower(&js::text(v));
            match W.fonts.iter().find(|f| f.to_lowercase() == given) {
                Some(font) => out.font = Some(font.clone()),
                None => issues.say(expected(format!(
                    "a font Biorouter has ({})",
                    W.fonts.join(", ")
                ))),
            }
        }
        "legend" => match W
            .legend
            .iter()
            .find(|p| **p == choice)
            .or_else(|| W.legend_words.get(&choice))
        {
            Some(place) => out.legend = Some(place.clone()),
            None => issues.say(expected(format!("a key place ({})", W.legend.join(", ")))),
        },
        "grid" => {
            let on = ["on", "yes", "true", "show"];
            let off = ["off", "no", "false", "none", "hide", "remove"];
            match switch(v, &on, &off) {
                Some(grid) => out.grid = Some(grid),
                None => issues.say(expected("true or false".into())),
            }
        }
        "labels" => match labels_of(v, &choice) {
            Some(labels) => out.labels = Some(labels),
            None => issues.say(expected(format!(
                "a label amount ({}, or a number)",
                W.labels.join(", ")
            ))),
        },
        "bars" => match v.as_str().and_then(bars_of) {
            Some(way) => out.bars = Some(way),
            None => issues.say(expected("upright or sideways".into())),
        },
        "shapes" => match switch(v, &["on", "yes", "true"], &["off", "no", "false", "none"]) {
            Some(shapes) => out.shapes = Some(shapes),
            None => issues.say(expected("true or false".into())),
        },
        "preset" => {
            let presets = presets_of(v);
            if presets.is_empty() || presets.iter().any(Option::is_none) {
                issues.say(expected(format!("a preset ({})", names(&W.presets))));
            } else {
                out.preset.clear();
                for preset in presets.into_iter().flatten() {
                    if !out.preset.contains(&preset) {
                        out.preset.push(preset);
                    }
                }
            }
        }
        "palette" => {
            if let Some(p) = palette(v, issues) {
                out.palette = Some(p);
            }
        }
        "x" | "y" => {
            if let Some(a) = axis(key, v, issues) {
                *(if key == "x" { &mut out.x } else { &mut out.y }) = Some(a);
            }
        }
        "rules" => {
            let list = list_of(v);
            let first = list.len().saturating_sub(W.limits.rules);
            let rules: Vec<Rule> = list[first..]
                .iter()
                .enumerate()
                .filter_map(|(i, r)| rule(r, (i + first) as i32, issues))
                .collect();
            if first > 0 {
                issues.say(format!("only the last {} rules are used", W.limits.rules));
            }
            if !rules.is_empty() {
                out.rules = rules;
            }
        }
        "reset" => {
            if v == &Value::Bool(true) {
                out.reset_all = true;
            } else {
                reset.extend(
                    list_of(v)
                        .into_iter()
                        .filter_map(|x| key_of(&js::text(x), &W.keys.look, &W.keys.look_aliases)),
                );
            }
        }
        _ => {}
    }
}

/// The text size words have in the answer, where a figure is first seen.
static CHAT_TEXT: LazyLock<f64> = LazyLock::new(|| {
    let size = &STYLE["places"]["chat"]["type"]["text"];
    size.as_f64().unwrap_or(15.0)
});

/// A size past a floor or a ceiling is drawn at it, and said. A relative text size is judged at the size
/// words have in the answer. Text for print (a width in mm, cm or in, or the print preset) may go down to
/// the print floor, since 6 to 7 pt is what journals ask for.
fn hold_sizes(out: &mut Look, issues: &mut Issues) {
    let limits = &W.limits;
    let print = out.for_print();
    let own = *CHAT_TEXT * out.text_times();
    let text = if print {
        limits.print_text
    } else {
        limits.text
    };
    for (key, size, range) in [
        ("text", &mut out.text, text),
        ("width", &mut out.width, limits.width),
        ("height", &mut out.height, limits.height),
    ] {
        let Some(size) = size.as_mut() else { continue };
        let relative = key == "text" && size.abs.is_none();
        let px = if relative {
            size.mul.map(|x| own * x).or(size.add.map(|x| own + x))
        } else {
            size.abs
        };
        let Some(px) = px else { continue };
        let held = clamp(px, range);
        if held == px {
            continue;
        }
        let low = px < held;
        let (side, end) = if low {
            ("below", "floor")
        } else {
            ("above", "ceiling")
        };
        let held_text = js::number_text(held);
        let print_too = if key == "text" && !print && low {
            format!(
                " ({} px when the width is in mm or the preset is print)",
                js::number_text(limits.print_text[0])
            )
        } else {
            String::new()
        };
        let mut asked = format!("{} px", js::number_text(js::fixed(px, 1)));
        if relative {
            asked = format!("{} ({asked})", js::text(&size.written()));
        }
        issues.say(format!(
            "{key} {asked} is {side} the {held_text} px {end}{print_too}, so {held_text} px is used"
        ));
        if relative {
            *size = Amount::abs(held);
        } else {
            size.abs = Some(held);
        }
    }
}

fn axis(key: &str, v: &Value, issues: &mut Issues) -> Option<Map<String, Value>> {
    let word;
    let v = match v {
        Value::String(s) => {
            word = match lower(s).as_str() {
                "log" | "log10" | "log scale" | "logarithmic" => json!({"log": true}),
                "linear" | "lin" => json!({"log": false}),
                "reverse" | "reversed" | "flip" => json!({"reverse": true}),
                _ => json!({ "title": s }),
            };
            &word
        }
        other => other,
    };
    if !v.is_object() && !v.is_array() {
        issues.say(format!(
            "{key} must be an object such as {{\"title\": \"...\", \"log\": true}}"
        ));
        return None;
    }
    let mut out = Map::new();
    for (name, x) in js::entries(v) {
        let part = match name.as_str() {
            "title" | "label" | "name" => "title",
            "min" | "from" | "start" => "min",
            "max" | "to" | "end" => "max",
            "log" | "scale" => "log",
            "zero" => "zero",
            "reverse" | "reversed" => "reverse",
            "ticks" => "ticks",
            _ => {
                issues.say(format!(
                    "{key}.{} is not an axis setting (title, min, max, log, zero, reverse, ticks)",
                    quote(&name)
                ));
                continue;
            }
        };
        let value = match part {
            "title" if x == &Value::Bool(false) => json!(false),
            "title" => json!(plain(&js::text(x), 80)),
            "log" => json!(x == &Value::Bool(true) || lower(&js::text(x)).starts_with("log")),
            "ticks" => {
                let ticks: Vec<Value> = list_of(x)
                    .into_iter()
                    .map(js::to_number)
                    .filter(|n| n.is_finite())
                    .take(12)
                    .map(js::number)
                    .collect();
                if ticks.is_empty() {
                    continue;
                }
                Value::Array(ticks)
            }
            "min" | "max" => {
                let n = js::to_number(x);
                if !n.is_finite() {
                    issues.say(format!("{key}.{part} must be a number"));
                    continue;
                }
                js::number(n)
            }
            _ => json!(js::truthy(x)),
        };
        out.insert(part.into(), value);
    }
    (!out.is_empty()).then_some(out)
}

fn palette(v: &Value, issues: &mut Issues) -> Option<Palette> {
    match v {
        Value::String(given) => {
            let s = lower(given);
            if get(&W.palettes, &s).is_some() {
                return Some(Palette::Name(s));
            }
            if let Some(name) = W.palette_words.get(&s) {
                return Some(Palette::Name(name.clone()));
            }
            if let Some(one) = color(&Value::from(s)) {
                return Some(Palette::List(vec![one]));
            }
            issues.say(format!(
                "palette {} is not known (palettes: {}, a list of colors, or {{\"group\": \"color\"}})",
                quote(given),
                names(&W.palettes)
            ));
            None
        }
        // A list is taken whole or not at all: one word that is no color would otherwise shift every color
        // after it.
        Value::Array(items) => {
            let given = items.iter().take(24);
            let colors: Vec<Option<Color>> = given.clone().map(color).collect();
            let bad: Vec<String> = given
                .zip(&colors)
                .filter(|(_, c)| c.is_none())
                .map(|(item, _)| quote(&js::text(item)))
                .collect();
            if !bad.is_empty() {
                let is = if bad.len() > 1 {
                    "are not colors"
                } else {
                    "is not a color"
                };
                issues.say(format!(
                    "{} {is}, so the palette was not changed",
                    bad[..bad.len().min(4)].join(" and ")
                ));
                return None;
            }
            let colors: Vec<Color> = colors.into_iter().flatten().collect();
            (!colors.is_empty()).then_some(Palette::List(colors))
        }
        Value::Object(map) => {
            let mut out: Vec<(String, Color)> = Vec::new();
            for (group, c) in map {
                match color(c) {
                    Some(c) => {
                        let group = plain(group, 60);
                        match out.iter_mut().find(|(g, _)| *g == group) {
                            Some(slot) => slot.1 = c,
                            None => out.push((group, c)),
                        }
                    }
                    None => issues.say(format!(
                        "{} for {} is not a color",
                        quote(&js::text(c)),
                        quote(group)
                    )),
                }
            }
            (!out.is_empty()).then_some(Palette::Map(out))
        }
        _ => {
            issues.say("palette must be a name, a list of colors, or {\"group\": \"color\"}");
            None
        }
    }
}

/// Where an "and" joins two tests. The "and" of "between 1 and 2" joins nothing: what follows it is a
/// number and no test.
fn split_tests(s: &str) -> Vec<&str> {
    let joint = re!(r"(?i)\s+(?:and|&&|&)\s+");
    let number = re!(r"(?i)^\s*-?[0-9.]+(?:e-?[0-9]+)?\s*(?:$|\s(?:and|&&|&)\s)");
    let mut parts = Vec::new();
    let mut start = 0;
    let mut from = 0;
    while let Some(m) = joint.find_at(s, from) {
        if number.is_match(s.get(m.end()..).unwrap_or_default()) {
            from = m.end();
            continue;
        }
        parts.push(s.get(start..m.start()).unwrap_or_default());
        start = m.end();
        from = m.end();
    }
    parts.push(s.get(start..).unwrap_or_default());
    parts
}

/// One test, added to the others, or a line about why it could not be read.
fn test_of(s: &str, out: &mut Vec<Test>, issues: &mut Issues) {
    let cleaned = s
        .trim_matches(js::is_space)
        .replace('≥', ">=")
        .replace('≤', "<=")
        .replace('−', "-");
    let mut s = cleaned.as_str();
    while let Some(inner) = s.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        if !re!(r"^\(.*\)$").is_match(s) || re!(r"^\(.*\).*\(.*\)$").is_match(s) {
            break;
        }
        s = inner.trim_matches(js::is_space);
    }
    if let Some(m) = re!(
        r"(?i)^(abs\(\s*)?\|?\s*([a-z0-9 _\-.()]+?)\s*\|?\s*\)?\s+between\s+(-?[0-9.]+(?:e-?[0-9]+)?)\s+and\s+(-?[0-9.]+(?:e-?[0-9]+)?)$"
    )
    .captures(s)
    {
        out.push(Test {
            field: m[2].trim_matches(js::is_space).to_string(),
            abs: m.get(1).is_some() || s.starts_with('|'),
            op: "in",
            a: Some(js::parse_number(&m[3])),
            b: Some(js::parse_number(&m[4])),
            text: None,
        });
        return;
    }
    let Some(m) = re!(
        r"(?i)^(abs\(\s*|\|\s*)?([a-z0-9 _\-.]+?(?:\(p\))?)\s*(\)|\|)?\s*(>=|<=|!=|==|=|>|<)\s*(.+)$"
    )
    .captures(s) else {
        issues.unread(format!(
            "where {} is not a test such as \"y > 2\", \"p < 1e-10\" or \"group = Control\"",
            quote(s)
        ));
        return;
    };
    let rhs = m[5].trim_matches(js::is_space);
    let rhs = rhs
        .strip_prefix('(')
        .and_then(|r| r.strip_suffix(')'))
        .unwrap_or(rhs);
    let n = js::parse_number(rhs);
    let is_number = n.is_finite() && !rhs.is_empty();
    let text = rhs.strip_prefix(['"', '\'']).unwrap_or(rhs);
    let text = text.strip_suffix(['"', '\'']).unwrap_or(text);
    out.push(Test {
        field: m[2].trim_matches(js::is_space).to_string(),
        abs: m.get(1).is_some(),
        op: match &m[4] {
            ">=" => ">=",
            "<=" => "<=",
            "!=" => "!=",
            ">" => ">",
            "<" => "<",
            _ => "=",
        },
        a: is_number.then_some(n),
        b: None,
        text: (!is_number).then(|| plain(text, 80)),
    });
}

/// Tests that must all hold: "|log2fc| > 1 and p < 0.05".
fn tests_of(s: &str, issues: &mut Issues) -> Vec<Test> {
    let mut out = Vec::new();
    for part in split_tests(s) {
        test_of(part, &mut out, issues);
    }
    out
}

/// Tests read the way people write them: "y > 2", "|log2fc| > 1 and p < 0.05", "p < 0.01 or y > 8",
/// "group = Control". The answer is a list of alternatives, each a list of tests that must all hold, or
/// None when a test could not be read.
fn tests(v: &Value, issues: &mut Issues) -> Option<Vec<Vec<Test>>> {
    let from = issues.0.len();
    let mut alternatives = Vec::new();
    match v {
        Value::String(s) => {
            for part in re!(r"(?i)\s+(?:or|\|\|)\s+").split(s) {
                alternatives.push(tests_of(part, issues));
            }
        }
        Value::Array(items) => {
            let mut out = Vec::new();
            for s in items.iter().filter_map(Value::as_str) {
                out.extend(tests_of(s, issues));
            }
            alternatives.push(out);
        }
        Value::Object(fields) => {
            let mut out = Vec::new();
            for (field, t) in fields {
                if !t.is_object() && !t.is_array() {
                    let t = js::text(t);
                    let written = if !t.is_empty() && re!(r"^\s*(>=|<=|!=|=|>|<)").is_match(&t) {
                        format!("{field} {t}")
                    } else {
                        format!("{field} = {t}")
                    };
                    test_of(&written, &mut out, issues);
                    continue;
                }
                for (op, n) in js::entries(t) {
                    let tests = &W.keys.tests;
                    let known = tests.get(&op).or_else(|| tests.get(&lower(&op)));
                    let pair = n.as_array().filter(|pair| pair.len() == 2);
                    match (known.map(String::as_str), pair) {
                        (Some("in"), Some(pair)) => test_of(
                            &format!(
                                "{field} between {} and {}",
                                js::text(&pair[0]),
                                js::text(&pair[1])
                            ),
                            &mut out,
                            issues,
                        ),
                        (Some("out"), Some(pair)) => {
                            let (a, b) = (js::to_number(&pair[0]), js::to_number(&pair[1]));
                            for (op, end) in [("<", a.min(b)), (">", a.max(b))] {
                                let test = format!("{field} {op} {}", js::number_text(end));
                                let mut with: Vec<Test> = out.clone();
                                with.extend(tests_of(&test, issues));
                                alternatives.push(with);
                            }
                        }
                        (Some(op), _) if op != "in" && op != "out" => {
                            test_of(&format!("{field} {op} {}", js::text(n)), &mut out, issues);
                        }
                        _ => issues.unread(format!("where test {} is not known", quote(&op))),
                    }
                }
            }
            if !out.is_empty() {
                alternatives.insert(0, out);
            }
        }
        _ => {}
    }
    alternatives.retain(|a| !a.is_empty());
    alternatives.truncate(8);
    if alternatives.is_empty() && issues.0.len() == from {
        let given = if v.is_object() || v.is_array() {
            js::json(v)
        } else {
            js::text(v)
        };
        test_of(&given, &mut Vec::new(), issues);
    }
    (issues.0.len() == from).then_some(alternatives)
}

/// Words for an end of the values.
const ENDS: [(&str, bool); 12] = [
    ("top", true),
    ("tallest", true),
    ("highest", true),
    ("largest", true),
    ("biggest", true),
    ("longest", true),
    ("greatest", true),
    ("bottom", false),
    ("shortest", false),
    ("lowest", false),
    ("smallest", false),
    ("least", false),
];

/// "top 2", "the two tallest bars", "lowest 3": a count from one end of the values.
fn counted(s: &str) -> Option<Marks> {
    const COUNTS: [&str; 10] = [
        "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ];
    let t = lower(s);
    let words: Vec<&str> = t.strip_prefix("the ").unwrap_or(&t).split(' ').collect();
    let end = |word: &str| ENDS.iter().find(|(end, _)| *end == word);
    let number = |word: &str| {
        let digits = !word.is_empty() && word.len() < 5 && word.bytes().all(|b| b.is_ascii_digit());
        match COUNTS.iter().position(|count| *count == word) {
            Some(at) => Some(at + 1),
            None => word.parse().ok().filter(|_| digits),
        }
    };
    let (end, count, rest) = match words.as_slice() {
        [first, second, rest @ ..] if end(first).is_some() && number(second).is_some() => {
            (end(first)?, number(second), rest)
        }
        [first, rest @ ..] if end(first).is_some() => (end(first)?, None, rest),
        [first, second, rest @ ..] => (end(second)?, Some(number(first)?), rest),
        _ => return None,
    };
    let mark = match rest {
        [] => None,
        [mark] => Some(*mark),
        _ => return None,
    };
    let known = |mark: &str| {
        let any = ["value", "values", "one", "ones", "group", "groups"];
        any.contains(&mark) || marks::mark_type_of(mark).is_some()
    };
    let alone = count.is_none() && (mark.is_none() || ["top", "bottom"].contains(&end.0));
    if alone || mark.is_some_and(|mark| !known(mark)) {
        return None;
    }
    let count = Some(count.unwrap_or(1).min(1000)).filter(|count| *count > 0)?;
    let mut out = Marks::default();
    *(if end.1 { &mut out.top } else { &mut out.bottom }) = Some(count);
    Some(out)
}

/// Which marks a rule names.
fn selector(v: &Value, issues: &mut Issues) -> Option<Marks> {
    let everything = ["all", "*", "everything", "all marks"];
    if v.is_null() || v == &Value::Bool(true) || everything.contains(&lower(&js::text(v)).as_str())
    {
        return Some(Marks::every());
    }
    let is_name = |x: &Value| x.is_string() || x.is_number();
    let most = W.limits.names_per_selector;
    if is_name(v) {
        return Some(Marks {
            any: Some(vec![plain(&js::text(v), 80)]),
            ..Marks::default()
        });
    }
    if let Value::Array(items) = v {
        if items.iter().all(is_name) {
            let names = items.iter().take(most);
            return Some(Marks {
                any: Some(names.map(|x| plain(&js::text(x), 80)).collect()),
                ..Marks::default()
            });
        }
        let mut parts: Vec<Marks> = items
            .iter()
            .take(8)
            .filter_map(|x| selector(x, issues))
            .collect();
        return Some(match parts.len() {
            0 => Marks {
                any: Some(Vec::new()),
                ..Marks::default()
            },
            1 => parts.remove(0),
            _ => Marks {
                or: parts,
                ..Marks::default()
            },
        });
    }
    let map = v.as_object()?;
    let from = issues.0.len();
    let mut out = Marks::default();
    for (given, x) in map {
        let names = || -> Vec<String> {
            list_of(x)
                .into_iter()
                .take(most)
                .map(|n| plain(&js::text(n), 80))
                .collect()
        };
        match key_of(given, &W.keys.marks, &W.keys.marks_aliases) {
            None => issues.say(format!(
                "marks.{} is not a selector (mark, name, group, where, top, bottom, by, not), such as {{\"top\": 2}} or {{\"name\": [\"TP53\"]}}",
                quote(given)
            )),
            Some("mark") => {
                let types: Option<Vec<&'static str>> = list_of(x)
                    .into_iter()
                    .map(|t| marks::mark_type_of(&js::text(t)))
                    .collect();
                match types {
                    Some(types) => out.mark = Some(types),
                    None => issues.unread(format!(
                        "mark {} is not a mark type ({})",
                        quote(&js::text(x)),
                        marks::type_names()
                    )),
                }
            }
            Some("name") => out.name = Some(names()),
            Some("group") => out.group = Some(names()),
            Some("where") => {
                if let Some(tests) = tests(x, issues) {
                    out.tests = tests;
                }
            }
            Some(end @ ("top" | "bottom")) => {
                let n = js::round(js::to_number(x));
                if n > 0.0 {
                    let n = Some(n.min(1000.0) as usize);
                    *(if end == "top" {
                        &mut out.top
                    } else {
                        &mut out.bottom
                    }) = n;
                } else {
                    issues.unread(format!("{end} must be a whole number"));
                }
            }
            Some("by") => out.by = Some(plain(&js::text(x), 40)),
            Some("not") => out.not = selector(x, issues).map(Box::new),
            Some(_) => out.all = js::truthy(x),
        }
    }
    if out == Marks::default() {
        if let Some(last) = issues.0[from..].last_mut() {
            last.unread = true;
        }
    }
    Some(out)
}

/// Names a model gives the object its changes sit in, beside "marks" or under it.
const NESTS: [&str; 12] = [
    "changes",
    "change",
    "set",
    "style",
    "styles",
    "with",
    "apply",
    "properties",
    "props",
    "look",
    "do",
    "make",
];
/// Names a model gives the marks.
const SELECTORS: [&str; 13] = [
    "marks",
    "mark",
    "select",
    "selector",
    "target",
    "targets",
    "match",
    "which",
    "for",
    "on",
    "apply_to",
    "applyTo",
    "where_marks",
];

fn rule(r: &Value, i: i32, issues: &mut Issues) -> Option<Rule> {
    let Some(given) = r.as_object() else {
        issues.say(format!(
            "rule {} must be an object such as {{\"marks\": \"TP53\", \"size\": \"larger\"}}",
            i + 1
        ));
        return None;
    };
    if let (true, 1, Some(v)) = (i >= 0, given.len(), given.get("only")) {
        return only_rule(v, i, issues);
    }
    let mark_word = |v: &Value| v.as_str().and_then(marks::mark_type_of);
    let marks_key = SELECTORS.into_iter().find(|k| {
        given
            .get(*k)
            .is_some_and(|v| *k != "mark" || mark_word(v).is_none() || !given.contains_key("marks"))
    });
    let mut flat = given.clone();
    for nest in NESTS {
        if let Some(Value::Object(inner)) = flat.get(nest).cloned() {
            flat.shift_remove(nest);
            js::lay_over(&mut flat, &inner);
        }
    }
    let mut set: Set = Vec::new();
    let mut bits = Map::new();
    let said = issues.0.len();
    for (given, v) in &flat {
        if Some(given.as_str()) == marks_key || ["why", "note", "comment"].contains(&given.as_str())
        {
            continue;
        }
        if marks_key.is_none() {
            let part = key_of(given, &W.keys.marks, &W.keys.marks_aliases);
            if let Some(part) = part.filter(|p| *p != "not") {
                bits.insert(part.into(), v.clone());
                continue;
            }
        }
        let key = W
            .keys
            .mark_shortcuts
            .get(given)
            .map(String::as_str)
            .or_else(|| key_of(given, &W.keys.set, &W.keys.set_aliases));
        match key {
            Some(key) => change(&mut set, key, given, v, issues),
            None => issues.say(format!(
                "{} is not something a rule can set ({}), such as {{\"marks\": \"TP53\", \"color\": \"navy\"}}",
                quote(given),
                W.keys.set.join(", ")
            )),
        }
    }
    // A rule with no change at all is shown one; a change it could not read has already been said.
    let quiet = issues.0.len() == said;
    let from = issues.0.len();
    let chosen = match marks_key.map(|k| (k, &given[k])) {
        Some(("mark", v)) if mark_word(v).is_some() => Some(json!({ "mark": v })),
        Some((_, v)) => Some(v.clone()),
        None if bits.is_empty() => None,
        None => Some(Value::Object(bits)),
    };
    let marks = match &chosen {
        None => Marks::main(),
        Some(v) if v == "main" => Marks::main(),
        Some(v) => selector(v, issues).unwrap_or_else(Marks::every),
    };
    if issues.0[from..].iter().any(|issue| issue.unread) {
        issues.say(format!(
            "rule {} was skipped, since its marks could not be read",
            i + 1
        ));
        return None;
    }
    if set.is_empty() {
        if i >= 0 {
            let example = if quiet {
                r#"; give it a change, such as {"marks": "TP53", "color": "navy"}"#
            } else {
                ""
            };
            issues.say(format!(
                "rule {} sets nothing, so it was skipped{example}",
                i + 1
            ));
        }
        return None;
    }
    Some(Rule {
        from: Origin::Now(i),
        only: false,
        marks,
        set,
    })
}

/// One change of a rule, read into the set.
fn change(set: &mut Set, key: &'static str, given: &str, v: &Value, issues: &mut Issues) {
    let flipped;
    let val = if given == "visible" || given == "filled" {
        flipped = Value::Bool(!js::truthy(v));
        &flipped
    } else {
        v
    };
    let word = || lower(&js::text(val));
    let mut expected = |what: String| issues.say(format!("{key} {} is not {what}", shown(v)));
    match key {
        "color" | "edge" => match color(val) {
            Some(c) => put(set, key, Change::Color(c)),
            None if key == "color" => expected(
                "a color (green, light blue, #1b9e77, a CSS name, {light, dark} or \"default\")"
                    .into(),
            ),
            None => expected("a color or \"none\"".into()),
        },
        "ring" => match (val.as_bool(), color(val)) {
            (Some(on), _) => put(set, key, Change::Flag(on)),
            (_, Some(c)) => put(set, key, Change::Color(c)),
            _ => expected("true, false or a color".into()),
        },
        "size" | "width" => match amount(val, &W.steps, &SCREEN_UNITS) {
            // No mark is as small as 1.99 px, and many a line is.
            Some(a) if key == "size" => put(set, key, Change::Amount(a.or_times(1.99))),
            Some(a) => put(set, key, Change::Amount(a)),
            None => expected("a size (a number of px, \"larger\", \"2x\", \"+2\")".into()),
        },
        "shape" if is_default_word(val) => put(set, key, Change::Reset),
        "shape" => match shape(val) {
            Some((shape, hollow)) => {
                put(set, key, Change::Text(shape));
                if hollow {
                    put(set, "hollow", Change::Flag(true));
                }
            }
            None => expected(format!("a shape ({})", W.shapes.join(", "))),
        },
        "hollow" | "hidden" if !is_default_word(val) => {
            let on = ["true", "yes", "on", "hollow", "open", "hide", "hidden"];
            put(set, key, Change::Flag(on.contains(&word().as_str())));
        }
        _ if is_default_word(val) => put(set, key, Change::Reset),
        "opacity" => match opacity(val) {
            Some(a) => put(set, key, Change::Amount(a)),
            None => expected("an opacity from 0.15 to 1, or \"more transparent\"".into()),
        },
        "dash" => match dash(val) {
            Some(d) => put(set, key, Change::Text(d)),
            None => expected(format!(
                "a dash ({}, or numbers such as \"4 2\")",
                names(&W.dashes)
            )),
        },
        "label" => put(
            set,
            key,
            match word().as_str() {
                "true" | "yes" | "on" | "show" => Change::Flag(true),
                "false" | "no" | "off" | "hide" | "none" => Change::Flag(false),
                _ => Change::Text(plain(&js::text(val), 80)),
            },
        ),
        "order" => match word().as_str() {
            "front" | "top" | "above" | "first" | "raise" => {
                put(set, key, Change::Text("front".into()));
            }
            "back" | "bottom" | "below" | "behind" | "last" | "lower" => {
                put(set, key, Change::Text("back".into()));
            }
            _ => expected(
                "front or back (to put the groups in another order, send the data in that order)"
                    .into(),
            ),
        },
        "key" if val == &Value::Bool(false) => put(set, key, Change::Flag(false)),
        "key" => put(set, key, Change::Text(plain(&js::text(val), 60))),
        _ => {}
    }
}

// ---- Back to JSON: the form stored with the figure, written into its page and shown to the model.

fn canonical(look: &Look) -> Option<Value> {
    let mut out = Map::new();
    let mut put = |key: &str, value: Option<Value>| {
        if let Some(value) = value {
            out.insert(key.into(), value);
        }
    };
    let size = |a: &Option<Amount>| {
        a.as_ref().map(|a| match (a.frac, a.aspect) {
            (Some(frac), _) => json!(match frac {
                1.0 => "full",
                0.5 => "half",
                0.34 => "third",
                _ => "two thirds",
            }),
            (_, Some(aspect)) => js::number(js::fixed(aspect, 3)),
            _ => a.written(),
        })
    };
    put("text", size(&look.text));
    put("width", size(&look.width));
    put("height", size(&look.height));
    put("gap", size(&look.gap));
    put(
        "palette",
        look.palette.as_ref().map(|p| match p {
            Palette::Name(name) => json!(name),
            Palette::List(list) => list.iter().map(Color::written).collect(),
            Palette::Map(map) => Value::Object(
                map.iter()
                    .map(|(group, c)| (group.clone(), c.written()))
                    .collect(),
            ),
        }),
    );
    put("legend", look.legend.as_ref().map(|v| json!(v)));
    put("grid", look.grid.map(|v| json!(v)));
    put("labels", look.labels.clone());
    put("font", look.font.as_ref().map(|v| json!(v)));
    put("x", look.x.clone().map(Value::Object));
    put("y", look.y.clone().map(Value::Object));
    put("shapes", look.shapes.map(|v| json!(v)));
    put("bars", look.bars.map(|v| json!(v)));
    put(
        "preset",
        match look.preset.as_slice() {
            [] => None,
            [one] => Some(json!(one)),
            many => Some(json!(many)),
        },
    );
    let first = look.rules.first().filter(|rule| rule.only);
    put("only", first.and_then(|rule| rule.marks.written()));
    let rules: Vec<Value> = look.rules[usize::from(first.is_some())..]
        .iter()
        .map(|rule| {
            if rule.only {
                return json!({ "only": rule.marks.written() });
            }
            let mut out = Map::new();
            if let Some(marks) = rule.marks.written() {
                out.insert("marks".into(), marks);
            }
            for (key, change) in &rule.set {
                out.insert((*key).into(), change.written(key));
            }
            Value::Object(out)
        })
        .collect();
    put("rules", (!rules.is_empty()).then_some(Value::Array(rules)));
    (!out.is_empty()).then_some(Value::Object(out))
}

/// A later look onto an earlier one: settings replace, a word that compares steps on (and the size is held
/// again), axes merge, rules append.
fn merge(earlier: Option<&Look>, later: Option<&Look>, issues: &mut Issues) -> Option<Look> {
    let Some(b) = later else {
        return earlier.cloned();
    };
    let alone = || {
        let mut rest = b.clone();
        rest.reset_all = false;
        rest.reset.clear();
        (!rest.is_empty()).then_some(rest)
    };
    let Some(a) = earlier.filter(|_| !b.reset_all) else {
        return alone();
    };
    let mut out = a.clone();
    for key in &b.reset {
        out.clear(key);
    }
    // One "only" at a time: the new one stands where it was said, after the rules before it, and they keep
    // what it does not gray.
    if b.rules.iter().any(|rule| rule.only) {
        out.clear("only");
    }
    let compose = |old: &mut Option<Amount>, next: &Option<Amount>, base: Option<f64>| {
        let Some(next) = next else { return };
        let whole = |a: &Amount| a.aspect.is_none() && a.frac.is_none();
        *old = Some(match old.as_ref() {
            Some(old) if whole(old) && whole(next) => old.then(next, base),
            _ => next.clone(),
        });
    };
    let natural = *CHAT_TEXT * out.text_times();
    compose(&mut out.text, &b.text, Some(natural));
    compose(&mut out.width, &b.width, None);
    compose(&mut out.height, &b.height, None);
    fn replace<T: Clone>(old: &mut Option<T>, next: &Option<T>) {
        if next.is_some() {
            old.clone_from(next);
        }
    }
    replace(&mut out.gap, &b.gap);
    replace(&mut out.palette, &b.palette);
    replace(&mut out.legend, &b.legend);
    replace(&mut out.grid, &b.grid);
    replace(&mut out.labels, &b.labels);
    replace(&mut out.font, &b.font);
    replace(&mut out.shapes, &b.shapes);
    replace(&mut out.bars, &b.bars);
    if !b.preset.is_empty() {
        out.preset.clone_from(&b.preset);
    }
    for (old, next) in [(&mut out.x, &b.x), (&mut out.y, &b.y)] {
        if let Some(next) = next {
            js::lay_over(old.get_or_insert_with(Map::new), next);
        }
    }
    // A rule for the same marks as a stored one joins it: its changes win, "default" takes a change away,
    // and a rule left with no change goes.
    for r in &b.rules {
        let same = |x: &Rule| !x.only && !r.only && x.marks == r.marks;
        let Some(same) = out.rules.iter().position(same) else {
            out.rules.push(r.clone());
            continue;
        };
        let mut set = out.rules.remove(same).set;
        for (key, change) in &r.set {
            if change.is_reset() {
                set.retain(|(k, _)| k != key);
                continue;
            }
            let old = set.iter().find(|(k, _)| k == key).map(|(_, old)| old);
            let next = match (old, change) {
                (Some(Change::Amount(old)), Change::Amount(next)) => {
                    Change::Amount(old.then(next, None))
                }
                _ => change.clone(),
            };
            put(&mut set, key, next);
        }
        if set.is_empty() {
            let marks = r.marks.written().unwrap_or_else(|| json!("the main marks"));
            issues.say(format!(
                "the rule for {} now changes nothing, so it was removed",
                js::json(&marks)
            ));
        } else {
            out.rules.push(Rule { set, ..r.clone() });
        }
    }
    let over = out.rules.len().saturating_sub(W.limits.rules);
    if over > 0 {
        let rules = if over > 1 { "rules were" } else { "rule was" };
        issues.say(format!(
            "{over} older {rules} dropped (at most {})",
            W.limits.rules
        ));
        out.rules.drain(..over);
    }
    hold_sizes(&mut out, issues);
    Some(out)
}

// ---- What the tool result says.

/// A look after it was checked against the figure it is for.
#[derive(Clone, Debug, Default)]
pub struct Checked {
    /// What the page draws with: in a report, the figure's own look over the report's.
    pub look: Option<Value>,
    /// The figure's own part, which is stored with it. A rule that matched nothing was said and is left
    /// out, so it is not said again each time the figure is restyled.
    pub own: Option<Value>,
    lines: Vec<String>,
    done: Vec<String>,
    /// What its own look now is, in words. Empty where no look was sent and none was there.
    now: String,
    /// The marks beside the main ones (`error`, `raw`) that the look hides every one of. A caption
    /// written for the figure no longer speaks of them, in a report as in the figure alone.
    pub hides: Vec<String>,
    /// What the report's look alone says about this figure.
    shared: Findings,
    /// With no look at all, what the figure chose by itself and how to choose otherwise ([`chosen_by_itself`]).
    chose: Option<String>,
    /// The series the palette has no color left for, which share the gray ([`past_the_palette_sentence`]).
    pub crowded: Option<String>,
}

impl Checked {
    /// A figure no look was asked of: only what it chose by itself is said.
    pub fn chosen(kind: &str, payload: &Value) -> Self {
        Self {
            chose: chosen_by_itself(kind, payload),
            ..Self::default()
        }
    }

    /// Something the figure's own data asked of its look that it cannot do ([`data_bars`]), said with the rest.
    pub fn not_done(&mut self, said: String) {
        once(&mut self.lines, said);
    }

    /// What was not done as asked, and what is in force now: "Look: now text 1.4 times the default."
    pub fn say(&self) -> String {
        let said = say(&self.lines, &self.done, &self.now);
        match &self.chose {
            Some(chose) if said.is_empty() => chose.clone(),
            _ => said,
        }
    }

    fn tell(&self, name: &str, lines: &mut Vec<String>, done: &mut Vec<String>) {
        lines.extend(self.lines.iter().map(|say| format!("{name}{say}")));
        done.extend(self.done.iter().map(|say| format!("{name}{say}")));
    }
}

/// What one look says about one figure.
#[derive(Clone, Debug, Default)]
struct Findings {
    /// Rules that matched nothing, with where each came from.
    rules: Vec<(Origin, String)>,
    /// Anything else that was not done as asked.
    lines: Vec<String>,
    /// Done as asked, but worth saying.
    done: Vec<String>,
    /// The look without what changes nothing here.
    kept: Look,
}

impl Findings {
    fn without(&mut self, said: &Self) {
        self.rules.retain(|rule| !said.rules.contains(rule));
        self.lines.retain(|say| !said.lines.contains(say));
        self.done.retain(|say| !said.done.contains(say));
    }

    fn is_silent(&self) -> bool {
        self.rules.is_empty() && self.lines.is_empty() && self.done.is_empty()
    }
}

fn once(list: &mut Vec<String>, say: String) {
    if !list.contains(&say) {
        list.push(say);
    }
}

/// A custom figure's script draws what it likes. The page prints its title and caption, and Biorouter's
/// helpers follow a look by themselves; the rest reaches the drawing only through `useLook`. With no such
/// call, this takes what the script will not do out of the look and names it.
fn unread(look: &mut Look, payload: &Value) -> Vec<String> {
    let text = ["html", "css", "script"]
        .map(|part| payload[part].as_str().unwrap_or_default())
        .join("\n");
    let called: HashSet<&str> = re!(r"\b([A-Za-z]+)\s*\(")
        .captures_iter(&text)
        .filter_map(|call| call.get(1))
        .map(|name| name.as_str())
        .collect();
    let calls = |names: &[&str]| names.iter().any(|name| called.contains(name));
    if calls(&["useLook"]) {
        return Vec::new();
    }
    let (figure, axes) = (calls(&["figure"]), calls(&["axes"]));
    let keyed = figure && re!(r"\bkey\b").is_match(&text);
    // Sizes the script fixes itself, as CSS, as an attribute or as a canvas font; and the series colors,
    // which the page recolors.
    let sized = re!(
        r#"(?i)font-?size[^0-9a-z_]{0,4}[0-9.]+ *(?:px|pt|['"`,;)}\s]|$)|\bfont[^0-9a-z_]{1,4}\{[^}]*\bsize[^0-9a-z_]{0,3}[0-9]|\bfont[^0-9a-z_]{1,5}[^;}\n]{0,60}[0-9] *p[xt]\b"#
    )
    .is_match(&text);
    let tones = calls(&["colors", "ramp", "diverge"]);
    let series = tones
        || re!(r"--fig-series|\bstyle\s*\.\s*series|\bseries\b[^;\n]*\bstyle\b").is_match(&text);
    let palette = match look.palette {
        Some(Palette::Map(_)) => tones,
        _ => series,
    };
    let preset = look.presets().all(|p| match p.palette {
        Some(_) => series,
        None => p.redundant != Some(true),
    });
    let linear = |axis: &Option<Map<String, Value>>| {
        axes && axis.as_ref().and_then(|axis| axis.get("log")) != Some(&Value::Bool(true))
    };
    let mut left: Vec<String> = [
        ("text", look.text.is_some(), figure || !sized),
        ("height", look.height.is_some(), figure),
        ("gap", look.gap.is_some(), false),
        ("shapes", look.shapes.is_some(), false),
        ("bars", look.bars.is_some(), false),
        ("palette", look.palette.is_some(), palette),
        ("legend", look.legend.is_some(), keyed),
        ("grid", look.grid.is_some(), axes),
        ("labels", look.labels.is_some(), calls(&["nameMarks"])),
        ("x", look.x.is_some(), linear(&look.x)),
        ("y", look.y.is_some(), linear(&look.y)),
        ("preset", !look.preset.is_empty(), preset),
    ]
    .into_iter()
    .filter(|(_, asked, follows)| *asked && !follows)
    .map(|(key, ..)| key.to_owned())
    .collect();
    for key in &left {
        look.clear(key);
    }
    look.rules.retain(|rule| {
        let words = rule.marks.any.iter().flatten();
        let mut aims = words
            .map(|word| marks::mark_type_of(word))
            .chain(rule.marks.mark.iter().flatten().map(|mark| Some(*mark)))
            .peekable();
        let follows = aims.peek().is_some()
            && aims.all(|aim| match aim {
                Some("title" | "caption") => true,
                Some("key") => keyed,
                Some("axis" | "tick") => axes,
                Some("name") => calls(&["nameMarks", "endLabels"]),
                Some("rule") => calls(&["rule"]),
                _ => false,
            });
        if !follows {
            let keys: Vec<&str> = rule.set.iter().map(|(key, _)| *key).collect();
            once(&mut left, rule.called().unwrap_or_else(|| keys.join(", ")));
        }
        follows
    });
    left
}

/// Takes out of a look what changes nothing in this kind of figure, with a line for each.
fn unfit(look: &mut Look, kind: &str, payload: &Value) -> Vec<String> {
    let adapter = marks::adapter(kind);
    let named = |palette: &Palette| match palette {
        Palette::Name(name) => get(&W.palettes, name),
        _ => None,
    };
    let plain = || {
        let code = payload["code"].as_str().unwrap_or_default();
        kind == "mermaid"
            && re!(r"(?m)^\s*(?:graph|flowchart|sequenceDiagram|classDiagram|stateDiagram|erDiagram|mindmap)")
                .is_match(code)
    };
    let palette = look.palette.as_ref().and_then(|palette| {
        if adapter.idle("palette") {
            Some("palette")
        } else if plain() {
            Some("plain")
        } else {
            let groups = named(palette)
                .is_some_and(|p| !p.colors.is_empty() || p.from.as_deref() == Some("quick"));
            (groups && adapter.color_by.as_deref() == Some("value")).then_some("values")
        }
    });
    let quiet_preset = !look.preset.is_empty()
        && look
            .presets()
            .all(|p| p.redundant == Some(true) && p.palette.is_none());
    let legend = look.legend.as_deref();
    let idle = |key: &'static str| adapter.idle(key).then_some(key);
    let left = [
        ("height", look.height.as_ref().and_then(|_| idle("height"))),
        (
            "labels",
            look.labels.as_ref().and_then(|v| {
                // A figure that shows every name or none takes "none" alone.
                let some = v.is_number() || matches!(v.as_str(), Some("fewer" | "more"));
                idle("labels").or_else(|| idle("some").filter(|_| some))
            }),
        ),
        (
            "shapes",
            look.shapes.filter(|on| *on).and_then(|_| idle("shapes")),
        ),
        ("gap", look.gap.as_ref().and_then(|_| idle("gap"))),
        ("bars", look.bars.and_then(|_| idle("bars"))),
        ("palette", palette),
        (
            "grid",
            look.grid.filter(|on| *on).and_then(|_| idle("grid")),
        ),
        (
            "legend",
            legend.filter(|to| *to != "auto").and_then(|to| {
                let placed = ["bottom", "right"].contains(&to);
                idle("legend").or_else(|| idle("place").filter(|_| placed))
            }),
        ),
        ("preset", idle("shapes").filter(|_| quiet_preset)),
    ];
    left.into_iter()
        .filter_map(|(key, why)| {
            let why = W.idle.get(why?)?;
            look.clear(key);
            Some(format!("{key}: {why}"))
        })
        .collect()
}

/// Axis settings this figure cannot take: each is said, and left out of what is kept.
fn refuse_axes(look: &Look, b: &mut Bind, kept: &mut Look, lines: &mut Vec<String>) {
    let adapter = b.adapter();
    for key in ["x", "y"] {
        let Some(axis) = look.axis(key) else { continue };
        let Some(axes) = &adapter.axes else {
            // A custom figure's axes are known only when its script draws them.
            if !adapter.deferred {
                lines.push(format!(
                    "{key} does not apply: this figure has no {key} axis"
                ));
                kept.clear(key);
            }
            continue;
        };
        let log = axis.get("log") == Some(&Value::Bool(true));
        let why = match get(axes, key) {
            None => Some("log"),
            Some(field) => field.linear.as_deref(),
        };
        if let Some(why) = why.filter(|_| log) {
            let why = W.idle.get(why).map_or("", String::as_str);
            lines.push(format!("{key} log scale: {why}"));
            kept.not_log(key);
            continue;
        }
        if let Some(field) = get(axes, key).filter(|f| log && !b.deferred(&f.mark)) {
            let bad = b
                .numbers(&field.mark, &field.field)
                .into_iter()
                .filter(|v| *v <= 0.0)
                .count();
            if bad > 0 {
                let values = if bad > 1 { "values are" } else { "value is" };
                lines.push(format!(
                    "{key} log scale was not used: {bad} {values} 0 or below"
                ));
                kept.not_log(key);
            }
        }
    }
}

/// The look against the kind's marks and the payload, with every mark painted once in each mode, so a
/// color that had to move on either ground is said.
fn findings(look: &Look, drawn: Drawn) -> Findings {
    let Drawn {
        kind,
        payload,
        unprinted,
    } = drawn;
    let mut out = Findings::default();
    let mut kept = look.clone();
    let mut untaken = if kind == "custom" {
        match unread(&mut kept, payload).split_last() {
            Some((last, rest)) => {
                let and = if rest.is_empty() { "" } else { " and " };
                vec![format!(
                    "this figure's own script does not follow {}{and}{last}; start the script with const look = V.useLook('custom') and draw with look.colors and look.style (describe_figure has the words)",
                    rest.join(", ")
                )]
            }
            None => Vec::new(),
        }
    } else {
        unfit(&mut kept, kind, payload)
    };
    let look = &kept.clone();
    let adapter = marks::adapter(kind);
    let envs = Env::both();
    for (i, env) in envs.iter().enumerate() {
        let mut b = Bind::new(look, kind, payload, env);
        let groups = b.groups();
        b.colors(if groups.is_empty() {
            vec![String::new()]
        } else {
            groups
        });
        for (t, _) in &adapter.marks {
            b.style_every(t);
        }
        for t in ["title", "axis", "tick", "key", "caption", "name", "rule"] {
            b.style_part(t);
        }
        for (from, say) in b.unmatched() {
            if !out.rules.iter().any(|(_, said)| *said == say) {
                out.rules.push((from, say));
            }
        }
        for say in std::mem::take(&mut b.said) {
            once(&mut out.lines, say);
        }
        for say in b.noted() {
            once(&mut out.done, say);
        }
        if i + 1 < envs.len() {
            continue;
        }
        for rule in &look.rules {
            let aims = marks::aims(&rule.marks);
            if !aims.is_empty() && aims.iter().all(|aim| unprinted.contains(aim)) {
                let what = rule.called().unwrap_or_else(|| "the look".into());
                let words = aims.join(" or ");
                let say = format!("{what}: this figure prints no {words} of its own");
                out.rules.push((rule.from, say));
            }
        }
        out.lines.append(&mut untaken);
        refuse_axes(look, &mut b, &mut kept, &mut out.lines);
        // A color for a name that is no group here is said, and is not in force.
        if let Some(Palette::Map(map)) = &mut kept.palette {
            map.retain(|(g, _)| !b.strays.contains(g));
            if map.is_empty() {
                kept.clear("palette");
            }
        }
    }
    if look.legend.as_deref() == Some("marks") && adapter.direct_key != Some(true) {
        let stays = if adapter.direct_key == Some(false) {
            "at the top"
        } else {
            "as it was"
        };
        out.lines.push(format!(
            "legend \"marks\" is not available for {kind}; the key stays {stays}"
        ));
        kept.clear("legend");
    }
    for say in reader_notes(look, kind, payload, &envs[0]) {
        once(&mut out.done, say);
    }
    kept.rules
        .retain(|rule| !out.rules.iter().any(|(from, _)| *from == rule.from));
    out.kept = kept;
    out
}

/// An amount in words: "1.4 times the default", "14 px", "85mm".
fn sized(a: &Amount) -> String {
    match (a.mul, a.written()) {
        (Some(mul), _) => format!("{} times the default", js::number_text(js::fixed(mul, 3))),
        (_, Value::String(text)) if a.abs.is_some() => text,
        (_, Value::String(text)) => format!("{text} px"),
        (_, n) => format!("{} px", js::text(&n)),
    }
}

/// The first few, and how many more.
fn some_of(items: &[String], most: usize) -> String {
    let more = items.len().saturating_sub(most);
    let first = items[..items.len() - more].join(", ");
    if more > 0 {
        format!("{first} and {more} more")
    } else {
        first
    }
}

fn color_words(c: &Color) -> String {
    match &c.ink {
        Ink::Pair(light, dark) => format!("{} ({} in dark)", light.said, dark.said),
        Ink::Role(role, _) if role == "other" => "gray".into(),
        _ => c.said.clone(),
    }
}

/// The look a figure now has, in words a person would use: what a later change starts from.
fn state(look: &Look, drawn: Option<Drawn>) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (key, size) in [
        ("text", &look.text),
        ("width", &look.width),
        ("height", &look.height),
        ("gap", &look.gap),
    ] {
        let Some(size) = size else { continue };
        parts.push(match (size.frac, size.aspect) {
            (Some(frac), _) => format!("width {} of the column", js::number_text(frac)),
            (_, Some(aspect)) => {
                let aspect = js::number_text(js::fixed(aspect, 3));
                format!("height {aspect} times the width")
            }
            _ => format!("{key} {}", sized(size)),
        });
    }
    match &look.palette {
        Some(Palette::Name(name)) => parts.push(format!("palette {name}")),
        Some(Palette::List(list)) => {
            let list: Vec<String> = list.iter().map(color_words).collect();
            parts.push(format!("palette {}", some_of(&list, 4)));
        }
        Some(Palette::Map(map)) => {
            let pairs = map.iter().map(|(g, c)| format!("{g} {}", color_words(c)));
            parts.push(some_of(&pairs.collect::<Vec<_>>(), 4));
        }
        None => {}
    }
    parts.extend(look.legend.as_ref().map(|place| match place.as_str() {
        "none" => "no key".into(),
        place => format!("key {place}"),
    }));
    parts.extend(
        look.grid
            .map(|on| if on { "a grid" } else { "no grid" }.into()),
    );
    parts.extend(
        look.labels
            .as_ref()
            .map(|v| format!("labels {}", js::text(v))),
    );
    parts.extend(look.font.as_ref().map(|font| format!("font {font}")));
    for key in ["x", "y"] {
        let Some(axis) = look.axis(key) else { continue };
        let words: Vec<String> = axis
            .iter()
            .filter_map(|(part, v)| match (part.as_str(), v) {
                // An empty title takes the title away, as the page does.
                ("title", Value::String(title)) if !title.trim().is_empty() => Some(quote(title)),
                ("title", _) => Some("no title".into()),
                ("min", v) => Some(format!("from {}", js::text(v))),
                ("max", v) => Some(format!("to {}", js::text(v))),
                ("ticks", v) => Some(format!("ticks {}", js::text(v))),
                ("log", v) => Some(if js::truthy(v) { "log" } else { "linear" }.into()),
                (part, v) if js::truthy(v) => Some(part.into()),
                _ => None,
            })
            .collect();
        if !words.is_empty() {
            parts.push(format!("{key} axis {}", words.join(" ")));
        }
    }
    parts.extend(look.shapes.map(|on| {
        let on = if on { "a shape per group" } else { "no shapes" };
        on.into()
    }));
    parts.extend(look.bars.map(|way| format!("bars {way}")));
    if !look.preset.is_empty() {
        parts.push(format!("preset {}", look.preset.join(" and ")));
    }
    let mut bind = drawn.map(|drawn| Bind::new(look, drawn.kind, drawn.payload, &Env::both()[0]));
    for rule in &look.rules {
        let marks = marks::called(&rule.marks, bind.as_mut());
        if rule.only {
            parts.push(format!("only {marks} in color, the rest gray"));
            continue;
        }
        let changes: Vec<String> = rule
            .set
            .iter()
            .filter_map(|(key, change)| change.in_words(key))
            .collect();
        if !changes.is_empty() {
            parts.push(format!("{marks} {}", changes.join(" and ")));
        }
    }
    if parts.is_empty() {
        return "the default".into();
    }
    let more = parts.len().saturating_sub(MAX_STATE);
    if more > 0 {
        parts.truncate(MAX_STATE);
        parts.push(format!("{more} more"));
    }
    parts.join("; ")
}

/// How many settings and rules the state of a look names.
const MAX_STATE: usize = 10;

/// Settings that leave the figure as it was. They are said, so nobody is promised a difference they
/// will not see.
fn unchanged(look: &Look, kind: &str) -> Vec<&'static str> {
    let adapter = marks::adapter(kind);
    let mut already: Vec<&'static str> = Vec::new();
    match look.legend.as_deref() {
        Some("marks") if adapter.direct_key == Some(true) => {
            already.push("legend \"marks\" is how this figure already names its series");
        }
        Some("top") if adapter.direct_key == Some(false) => {
            already.push("the key is already at the top");
        }
        Some("auto") => already.push("legend \"auto\" is the default"),
        _ => {}
    }
    if look.grid == Some(false) {
        already.push("the default draws no grid");
    }
    if look.labels == Some(json!("auto")) {
        already.push("labels \"auto\" is the default");
    }
    if look.shapes == Some(false) && !look.presets().any(|p| p.redundant == Some(true)) {
        already.push("shapes are off by default");
    }
    if look.palette == Some(Palette::Name("default".into())) {
        already.push("palette \"default\" is the default");
    }
    if look.width.as_ref().and_then(|w| w.frac) == Some(1.0) {
        already.push("the figure already takes the full width");
    }
    already
}

/// A taller figure than the ceiling allows, at the chat's usual width.
fn held_height(look: &Look) -> Option<String> {
    let height = look
        .height
        .as_ref()
        .filter(|h| !h.reset && h.aspect.is_none())?;
    let size = |key: &str| STYLE["size"][key].as_f64().unwrap_or(0.0);
    let natural = js::round(size("maxHeight").min(size("minHeight").max(720.0 * size("aspect"))));
    let asked = height
        .abs
        .or(height.add.map(|add| natural + add))
        .or(height.mul.map(|mul| natural * mul));
    let most = W.limits.height[1];
    asked
        .filter(|asked| *asked > most)
        .map(|_| format!("the height is held at {} px", js::number_text(most)))
}

/// Changes that are done as asked but may mislead or be hard to read. The page says its own half to the
/// reader; these are what the model is told.
#[allow(clippy::too_many_lines)]
fn reader_notes(look: &Look, kind: &str, payload: &Value, env: &Env) -> Vec<String> {
    let mut out = Vec::new();
    let adapter = marks::adapter(kind);
    let mut b = Bind::new(look, kind, payload, env);
    let marks = adapter.marks.iter();
    let own = marks.filter(|(t, spec)| t != "name" && !spec.aside);
    let hidden: usize = own.map(|(t, _)| b.hidden(t)).sum();
    if hidden > 0 {
        let marks = if hidden == 1 { "mark is" } else { "marks are" };
        out.push(format!("{hidden} hidden {marks} said in the figure's note"));
    }
    if let Some(zero) = &adapter.zero {
        let axis = look.axis(zero);
        let log = axis.is_some_and(|a| a.get("log") == Some(&Value::Bool(true)));
        if log && b.lowest(zero).is_some_and(|low| low > 0.0) {
            out.push("bars on a log axis are said in the figure's note".into());
        }
        let min = axis.and_then(|a| a.get("min")).and_then(Value::as_f64);
        if min.is_some_and(|min| min > 0.0) {
            out.push(format!("the cut {zero} axis is said in the figure's note"));
        }
    }
    let groups = b.groups();
    let colors = if groups.len() > 1 {
        b.colors(groups.clone())
    } else {
        Vec::new()
    };
    let shaped = ["point", "node", "line"].contains(&adapter.main.as_str());
    let would = if shaped {
        "; a shape per group (shapes: true) would"
    } else {
        ""
    };
    if let Some((first, second)) = b.one_color.clone().filter(|_| !b.shapes) {
        out.push(format!(
            "{} and {} are one color here, so color no longer tells every group apart{would}",
            quote(&first),
            quote(&second)
        ));
    } else if colors.len() > 1 && colors.iter().all(|c| *c == colors[0]) && !b.shapes {
        out.push(format!(
            "every group now has one color, so color no longer tells them apart{would}"
        ));
    } else if look.palette.is_some() && adapter.color_by.as_deref() != Some("value") && !b.shapes {
        // A palette with fewer colors than groups starts again from its first: say which share.
        let mut apart = colors.clone();
        apart.sort();
        apart.dedup();
        if apart.len() < colors.len() {
            out.push(format!(
                "{} groups now share {} colors, so color no longer tells every group apart{would}",
                colors.len(),
                apart.len()
            ));
        }
    }
    if b.red_with_green(&colors) && !b.shapes {
        let instead = if shaped {
            "shapes: true would help"
        } else {
            "blue with orange would not be"
        };
        out.push(format!(
            "red with green is hard to tell apart for about 1 in 12 men; {instead}"
        ));
    }
    let width = look.width.clone().unwrap_or_default();
    let narrower = width.frac.is_some_and(|f| f < 1.0) || width.mul.is_some_and(|m| m < 1.0);
    let grows = |amount: &Option<Amount>| {
        (amount.as_ref())
            .is_some_and(|a| a.mul.is_some_and(|m| m > 1.0) || a.add.is_some_and(|by| by > 0.0))
    };
    let set = look.text.as_ref().and_then(|text| text.abs);
    let bigger = grows(&look.text) || set.is_some_and(|px| px > *CHAT_TEXT);
    if narrower && bigger {
        out.push(
            "a narrower figure with larger text holds fewer names, so some labels may drop".into(),
        );
    }
    if adapter.engine.is_some() && grows(&look.height) {
        out.push("a diagram uses more height only where it was shrunk to fit; larger text makes it bigger".into());
    }
    if look.legend.as_deref() == Some("none") && groups.len() > 1 {
        out.push("the key is hidden; the text alternative still names the colors, so say them in your answer if the reader needs them".into());
    }
    out.extend((unchanged(look, kind).iter()).map(|same| format!("{same}{NO_CHANGE}")));
    out.extend(held_height(look));
    // A bar chart lays its bars on their side when the names do not fit under them, at a narrow width or with long
    // names: said, as it was not asked, with how to keep them standing.
    let narrow = width.unit.is_some_and(|u| ["mm", "cm", "in"].contains(&u))
        || width.abs.is_some_and(|w| w < 560.0)
        || narrower;
    if let Some(names) = adapter
        .turns
        .as_deref()
        .filter(|_| look.bars.is_none() && !told_bars(payload))
    {
        if narrow || longest_bar_name(names, payload) > LONG_BAR_NAME {
            out.push(SIDEWAYS.into());
        }
    }
    if leaves_an_axis_untitled(look) {
        out.push("an axis has no title now, which is hard to read".into());
    }
    out
}

/// Whether a look takes an axis's title away: `title: false` on an axis, or a rule hiding an axis.
fn leaves_an_axis_untitled(look: &Look) -> bool {
    let untitled = |axis: &Option<Map<String, Value>>| {
        axis.as_ref()
            .is_some_and(|a| a.get("title") == Some(&Value::Bool(false)))
    };
    let hides_axis = look.rules.iter().any(|r| {
        let axis = r.marks.any.iter().flatten();
        axis.into_iter()
            .any(|s| marks::mark_type_of(s) == Some("axis"))
            && r.set
                .iter()
                .any(|(k, v)| *k == "hidden" && *v != Change::Flag(false))
    });
    untitled(&look.x) || untitled(&look.y) || hides_axis
}

/// How a setting that leaves the figure as it was ends.
const NO_CHANGE: &str = ", so nothing changed there";

/// Several settings that changed nothing are said as one.
fn joined(done: &[String]) -> Vec<String> {
    let same: Vec<&str> = done
        .iter()
        .filter_map(|say| say.strip_suffix(NO_CHANGE))
        .collect();
    let mut all = Some(format!("{}{NO_CHANGE}", same.join("; ")));
    done.iter()
        .filter_map(|say| {
            if say.ends_with(NO_CHANGE) {
                all.take()
            } else {
                Some(say.clone())
            }
        })
        .collect()
}

/// The one line: what was not done as asked, what was done but is worth saying, and what is in force now.
fn say(lines: &[String], done: &[String], now: &str) -> String {
    let mut parts = Vec::new();
    if !lines.is_empty() {
        parts.push(format!("Not applied as asked: {}.", lines.join("; ")));
    }
    if !done.is_empty() {
        parts.push(format!("Done as asked, but {}.", joined(done).join("; ")));
    }
    if !now.is_empty() {
        let word = if parts.is_empty() { "now" } else { "Now" };
        parts.push(format!("{word} {now}."));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("Look: {}", parts.join(" "))
    }
}

/// What one call asks of one figure's look.
#[derive(Clone, Copy, Default)]
pub struct Asked<'a> {
    pub given: Option<&'a Value>,
    /// The look the figure already had, which the new one is laid over.
    pub stored: Option<&'a Value>,
    /// The look of the report the figure is in, which lies under both.
    pub report: Option<&'a ReportLook>,
    /// The data is what the figure already had, so what its earlier look did not do was said before.
    pub redrawn: bool,
    /// The words (`title`, `caption`) this page does not print.
    pub unprinted: &'a [&'static str],
}

/// What a look is judged against.
#[derive(Clone, Copy)]
struct Drawn<'a> {
    kind: &'a str,
    payload: &'a Value,
    unprinted: &'a [&'static str],
}

/// A look for a figure of this kind with this payload.
pub fn check(
    given: Option<&Value>,
    stored: Option<&Value>,
    kind: &str,
    payload: &Value,
) -> Checked {
    let asked = Asked {
        given,
        stored,
        ..Asked::default()
    };
    check_panel(&asked, kind, payload)
}

/// The same for a figure that is drawn again, or is one of a report.
pub fn check_panel(asked: &Asked, kind: &str, payload: &Value) -> Checked {
    let mut issues = Issues::default();
    let mut own = Layers::read(asked.given, asked.stored, &mut issues);
    let drawn = Drawn {
        kind,
        payload,
        unprinted: asked.unprinted,
    };
    let under = asked.report.map(|report| &report.layers);
    let mentioned = asked.given.is_some() || asked.stored.is_some();
    let Some(look) = merge(
        under.and_then(|under| under.look.as_ref()),
        own.look.as_ref(),
        &mut Issues::default(),
    ) else {
        return Checked {
            lines: issues.lines(),
            now: if mentioned { "the default" } else { "" }.into(),
            ..Checked::default()
        };
    };
    if let Some(own) = &mut own.look {
        own.take_steps(&look);
    }
    let found = findings(&look, drawn);
    let mut shared = under
        .and_then(|under| under.look.as_ref())
        .map_or_else(Findings::default, |look| findings(look, drawn));
    let mut fresh = found.clone();
    fresh.without(&shared);
    if asked.redrawn {
        let before = under.and_then(|under| under.earlier.as_ref());
        fresh.without(&own.said_before(before, drawn));
        if let Some(under) = under {
            shared.without(&under.said_before(None, drawn));
        }
    }
    let mut lines = issues.lines();
    let rules = fresh
        .rules
        .into_iter()
        .filter(|(from, _)| !matches!(from, Origin::Report(_)))
        .map(|(_, say)| say);
    for line in rules.chain(fresh.lines) {
        once(&mut lines, line);
    }
    let matched = |look: &Look| {
        let mut look = look.clone();
        look.rules
            .retain(|rule| !found.rules.iter().any(|(from, _)| *from == rule.from));
        canonical(&look)
    };
    let now = match (&own.look, under) {
        _ if !mentioned => String::new(),
        (None, _) => "the default".into(),
        (Some(_), None) => state(&found.kept, Some(drawn)),
        // What a report's look does is said once, for the report.
        (Some(own), Some(_)) => state(&findings(own, drawn).kept, Some(drawn)),
    };
    Checked {
        look: matched(&look),
        own: own.look.as_ref().and_then(matched),
        now,
        hides: hidden_asides(&look, kind, payload),
        lines,
        done: fresh.done,
        shared,
        chose: None,
        crowded: None,
    }
}

/// The marks beside the main ones that a look hides every one of. Hidden or not does not hang on the
/// mode, so one is asked.
fn hidden_asides(look: &Look, kind: &str, payload: &Value) -> Vec<String> {
    let adapter = marks::adapter(kind);
    let mut b = Bind::new(look, kind, payload, &Env::both()[0]);
    let asides = adapter.marks.iter().filter(|(_, spec)| spec.aside);
    asides
        .map(|(mark, _)| mark.clone())
        .filter(|mark| b.hides_all(mark))
        .collect()
}

/// The look just sent over the one already there, and each alone.
#[derive(Debug, Default)]
struct Layers {
    look: Option<Look>,
    earlier: Option<Look>,
    given: Option<Look>,
}

impl Layers {
    fn read(given: Option<&Value>, stored: Option<&Value>, issues: &mut Issues) -> Self {
        let given = given.and_then(|given| normalize(given, issues));
        let mut earlier = stored.and_then(|stored| normalize(stored, &mut Issues::default()));
        for (i, rule) in earlier
            .iter_mut()
            .flat_map(|look| &mut look.rules)
            .enumerate()
        {
            rule.from = Origin::Earlier(i);
        }
        Self {
            look: merge(earlier.as_ref(), given.as_ref(), issues),
            earlier,
            given,
        }
    }

    /// What was already said of this figure when it was drawn with the look it had, `under` being its
    /// report's then. What the look just sent brings by itself is not among it: that was asked for again.
    fn said_before(&self, under: Option<&Look>, drawn: Drawn) -> Findings {
        let earlier = merge(under, self.earlier.as_ref(), &mut Issues::default());
        let mut said = earlier.map_or_else(Findings::default, |look| findings(&look, drawn));
        if let (Some(given), false) = (&self.given, said.is_silent()) {
            said.without(&findings(given, drawn));
        }
        said
    }
}

/// The look a whole report was given, read once for all its figures.
#[derive(Debug, Default)]
pub struct ReportLook {
    layers: Layers,
    lines: Vec<String>,
    /// Whether a look was sent or was there, even one that came to nothing.
    mentioned: bool,
}

/// What one line says of several looks, at most.
const MAX_ITEMS: usize = 12;

impl ReportLook {
    pub fn read(given: Option<&Value>, stored: Option<&Value>) -> Self {
        let mut issues = Issues::default();
        let mut layers = Layers::read(given, stored, &mut issues);
        let rules = layers.look.iter_mut().flat_map(|look| &mut look.rules);
        let mut number = 0..;
        for rule in rules {
            // A setting written without a rule has no number to be called by.
            rule.from = Origin::Report(match rule.from {
                Origin::Now(i) if i < 0 => i,
                _ => number.next().unwrap_or(0),
            });
        }
        Self {
            layers,
            lines: issues.lines(),
            mentioned: given.is_some() || stored.is_some(),
        }
    }

    /// The look to store with the report, and one line for all its figures, which are given with their
    /// numbers. A rule of the report's is said only when no figure has the mark, and a setting only when no
    /// figure takes it: the rest of the report did as asked.
    pub fn close(&self, figures: &[(usize, Checked)]) -> (Option<Value>, String) {
        let everywhere = |has: &dyn Fn(&Findings) -> bool| {
            !figures.is_empty() && figures.iter().all(|(_, figure)| has(&figure.shared))
        };
        let mut look = self.layers.look.clone();
        let mut lines = self.lines.clone();
        let mut done = Vec::new();
        if let Some((_, first)) = figures.first() {
            let missed =
                |from: &Origin, f: &Findings| f.rules.iter().any(|(other, _)| other == from);
            for (from, say) in &first.shared.rules {
                if everywhere(&|f| missed(from, f)) {
                    once(&mut lines, say.clone());
                }
            }
            for say in &first.shared.lines {
                if everywhere(&|f| f.lines.contains(say)) {
                    once(&mut lines, say.clone());
                }
            }
            if let Some(look) = &mut look {
                look.rules
                    .retain(|rule| !everywhere(&|f| missed(&rule.from, f)));
            }
        }
        for say in figures.iter().flat_map(|(_, figure)| &figure.shared.done) {
            once(&mut done, say.clone());
        }
        for (number, figure) in figures {
            figure.tell(&format!("figure {number}: "), &mut lines, &mut done);
        }
        let mut now = Vec::new();
        if self.mentioned {
            now.push(match &look {
                Some(look) => state(look, None),
                None => "the default".into(),
            });
        }
        for (number, figure) in figures.iter().filter(|(_, figure)| !figure.now.is_empty()) {
            now.push(format!("figure {number}: {}", figure.now));
        }
        let said = say_many(lines, done, now);
        // What the figures no look was asked of chose by themselves, each said once with the figures it is for.
        let mut chose: Vec<(&String, Vec<String>)> = Vec::new();
        for (number, said) in figures
            .iter()
            .filter_map(|(n, f)| Some((n, f.chose.as_ref()?)))
        {
            match chose.iter_mut().find(|(same, _)| *same == said) {
                Some((_, numbers)) => numbers.push(number.to_string()),
                None => chose.push((said, vec![number.to_string()])),
            }
        }
        let chose = chose.into_iter().filter_map(|(said, numbers)| {
            let which = match numbers.split_last()? {
                (one, []) => format!("Figure {one}"),
                (last, rest) => format!("Figures {} and {last}", rest.join(", ")),
            };
            Some(format!("{which}: {said}"))
        });
        let said = [said]
            .into_iter()
            .chain(chose)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        (look.as_ref().and_then(canonical), said)
    }

    /// Whether the figures have anything to take from it.
    pub fn asks(&self) -> bool {
        self.layers.look.is_some()
    }
}

/// One line for several looks, each known by a name, on what was not done as asked. They belong to a view that
/// is sent whole, so what is in force is what was just written.
pub fn say_each(looks: &[(String, Checked)]) -> String {
    if let [(_, only)] = looks {
        return say(&only.lines, &only.done, "");
    }
    let (mut lines, mut done) = (Vec::new(), Vec::new());
    for (name, checked) in looks {
        checked.tell(&format!("{name}: "), &mut lines, &mut done);
    }
    say_many(lines, done, Vec::new())
}

/// The one line, held to a length worth reading: the rest comes when the first ones are fixed.
fn say_many(mut lines: Vec<String>, mut done: Vec<String>, mut now: Vec<String>) -> String {
    for list in [&mut lines, &mut done, &mut now] {
        let more = list.len().saturating_sub(MAX_ITEMS);
        if more > 0 {
            list.truncate(MAX_ITEMS);
            list.push(format!("{more} more like these"));
        }
    }
    say(&lines, &done, &now.join("; "))
}

impl Issues {
    fn lines(&self) -> Vec<String> {
        self.0.iter().map(|issue| issue.say.clone()).collect()
    }
}

#[cfg(test)]
mod tests;
