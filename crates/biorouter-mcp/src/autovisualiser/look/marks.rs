//! Which marks a figure has, which of them a rule picks, and what each then looks like.
//!
//! `figure/look-adapters.json` says where each kind's marks are in its payload. The walk here is the one
//! `figure/look.mjs` runs in the page, so a name the tool result calls unknown is one the page does not
//! draw. Marks only the page knows (a histogram's bins, everything a custom figure draws) are `deferred`
//! and never judged.

use super::js;
use super::{
    clamp, color, counted, get, lower, ordered, quote, quoted, re, Change, Color, Ink, Look, Marks,
    Origin, Palette, Preset, Rule, Set, Table, Test, ADAPTERS_JSON, STYLE, W,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

// ---- Adapters: where a kind's marks are in its payload.

/// A value the payload does not hold itself.
#[derive(Clone, Copy, Debug, Deserialize)]
pub enum Computed {
    /// Up, down or not significant, by the payload's own thresholds.
    #[serde(rename = "volcanoSide")]
    VolcanoSide,
    /// The native VolcanoPlot gives P itself.
    #[serde(rename = "volcanoSideP")]
    VolcanoSideP,
    #[serde(rename = "pow10neg")]
    Pow10Neg,
    /// A choropleth region's value: from the values map by id, else from the named property.
    #[serde(rename = "choroValue")]
    ChoroValue,
    #[serde(rename = "choroName")]
    ChoroName,
}

/// Where a value sits, read from the item being walked.
#[derive(Debug)]
enum Ref {
    /// The first of these that holds something.
    First(Vec<Ref>),
    /// All of these, joined.
    Join(Vec<Ref>, String),
    /// `.`, the item itself.
    Item,
    /// `#`, the item's place in its list.
    Index,
    /// `#depth`, how deep in a tree.
    Depth,
    /// `^2.name`, a key of the second thing on the way down.
    Branch(usize, String),
    /// `../labels/#`, the item's place in a list of something above it.
    Above(usize, String),
    /// `/labels/#` or `/labels/#0`, the place in a list of the payload.
    Root(String, Option<usize>),
    /// `../label` or `properties.name`.
    Path(usize, Vec<String>),
    /// `@choroName`.
    Computed(Computed),
}

impl Ref {
    fn read(v: &Value) -> Result<Self, String> {
        match v {
            Value::Array(items) => Ok(Self::First(
                items.iter().map(Self::read).collect::<Result<_, _>>()?,
            )),
            Value::Object(map) => {
                let of = map.get("of").and_then(Value::as_array);
                let of = of.ok_or("a joined place needs `of`")?;
                let join = map.get("join").and_then(Value::as_str).unwrap_or(" ");
                Ok(Self::Join(
                    of.iter().map(Self::read).collect::<Result<_, _>>()?,
                    join.to_string(),
                ))
            }
            Value::String(s) => Self::read_text(s),
            _ => Err(format!("{v} is not a place")),
        }
    }

    fn read_text(s: &str) -> Result<Self, String> {
        if let Some(name) = s.strip_prefix('@') {
            return serde_json::from_value(name.into())
                .map(Self::Computed)
                .map_err(|e| e.to_string());
        }
        match s {
            "." => return Ok(Self::Item),
            "#" => return Ok(Self::Index),
            "#depth" => return Ok(Self::Depth),
            _ => {}
        }
        let number = |s: &str| s.parse::<usize>().map_err(|e| e.to_string());
        if let Some(m) = re!(r"^\^([0-9]+)\.(.+)$").captures(s) {
            return Ok(Self::Branch(number(&m[1])?, m[2].to_string()));
        }
        if let Some(m) = re!(r"^((?:\.\./)+)(\w+)/#$").captures(s) {
            return Ok(Self::Above(m[1].len() / 3, m[2].to_string()));
        }
        if let Some(m) = re!(r"^/(\w+)/#([0-9]*)$").captures(s) {
            let level = if m[2].is_empty() {
                None
            } else {
                Some(number(&m[2])?)
            };
            return Ok(Self::Root(m[1].to_string(), level));
        }
        let up = s.matches("../").count();
        let path = s.trim_start_matches("../").split('.');
        Ok(Self::Path(up, path.map(str::to_string).collect()))
    }
}

impl<'de> Deserialize<'de> for Ref {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::read(&Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// One step from the payload toward the marks.
#[derive(Debug)]
enum Step {
    /// `**children`: this node and every node below it, depth first.
    Tree(String),
    /// `.data`: into an object, without a list.
    Into(String),
    /// `points`, or `[]` for the list this is.
    Each(Option<String>),
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Field {
    at: Option<Ref>,
    from: Option<String>,
    #[serde(rename = "fn")]
    computed: Option<Computed>,
    label: Option<String>,
    words: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Spec {
    #[serde(deserialize_with = "alternatives")]
    each: Vec<Vec<Step>>,
    of: Option<String>,
    single: bool,
    name: Option<Ref>,
    group: Option<Ref>,
    keep: Option<Ref>,
    rank: Option<String>,
    #[serde(deserialize_with = "ordered")]
    fields: Table<Field>,
    /// What these marks take, where the drawing honors less than the type could.
    can: Option<Vec<String>>,
    /// They go with another mark (its error bar, its raw points), so only a rule that names them changes them.
    pub aside: bool,
    /// The marks carry their own fields, in each mark's `v`: a plot's marks hold the columns of their row.
    open: bool,
}

/// `each` is one way to the marks or a list of ways: the first that finds marks wins.
fn alternatives<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Vec<Step>>, D::Error> {
    fn steps(v: &Value) -> Option<Vec<Step>> {
        let step = |s: &str| {
            if let Some(kid) = s.strip_prefix("**") {
                Step::Tree(kid.into())
            } else if let Some(key) = s.strip_prefix('.') {
                Step::Into(key.into())
            } else {
                Step::Each((s != "[]").then(|| s.into()))
            }
        };
        v.as_array()?.iter().map(|s| s.as_str().map(step)).collect()
    }
    let v = Value::deserialize(deserializer)?;
    let ways = match v.get(0) {
        Some(Value::Array(_)) => v
            .as_array()
            .and_then(|ways| ways.iter().map(steps).collect()),
        _ => steps(&v).map(|one| vec![one]),
    };
    ways.ok_or_else(|| serde::de::Error::custom("`each` is a list of steps"))
}

#[derive(Debug, Deserialize)]
pub struct AxisField {
    pub mark: String,
    pub field: String,
    /// An axis a log scale cannot draw, whatever the values: the word in look-words.json's `idle` that
    /// says why (a survival curve starts at time 0 and is drawn from 0 to 100%).
    #[serde(default)]
    pub linear: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Adapter {
    pub main: String,
    #[serde(deserialize_with = "ordered")]
    pub marks: Table<Spec>,
    #[serde(deserialize_with = "some_ordered")]
    pub axes: Option<Table<AxisField>>,
    /// The axis whose bars start at zero.
    pub zero: Option<String>,
    /// Whether series are named on the plot instead of in a key.
    pub direct_key: Option<bool>,
    pub color_by: Option<String>,
    /// Every mark is known only to the page.
    pub deferred: bool,
    /// These mark types are known only to the page.
    pub computed: Vec<String>,
    pub engine: Option<String>,
    pub note: Option<String>,
    /// A part of the page: it takes the app's tones, never a color.
    pub tone: bool,
    /// Settings and parts of the page that this kind never has.
    idle: Vec<String>,
    /// A bar chart whose bars may stand or lie on their side, and where its payload keeps the names under them
    /// ("labels", or "points.label"). Only these take `bars`.
    pub turns: Option<String>,
}

impl Adapter {
    /// Whether a setting, or a part of the page, changes nothing in this kind: its adapter lists those, and a
    /// kind with no axes or no bars needs no list. Nothing is known of a kind whose drawing is a script's.
    pub fn idle(&self, key: &str) -> bool {
        !self.deferred
            && (self.idle.iter().any(|idle| idle == key)
                || (self.axes.is_none() && ["grid", "tick", "axis"].contains(&key))
                || (key == "gap" && self.main != "bar")
                || (key == "bars" && self.turns.is_none()))
    }

    /// The mark type a type named in words is in this kind: a bar chart's points are its raw ones, its
    /// whiskers are error bars, and a plot's edges are its links. `empty` are the open types with no marks
    /// here, which this figure does not have.
    fn type_in(&self, mark: &'static str, empty: &[&str]) -> &'static str {
        let here = |mark: &str| get(&self.marks, mark).is_some() && !empty.contains(&mark);
        let other = match mark {
            "raw" => "point",
            "point" => "raw",
            "box" => "error",
            "edge" => "link",
            _ => return mark,
        };
        if !here(mark) && here(other) {
            other
        } else {
            mark
        }
    }

    fn type_of(&self, word: &str, empty: &[&str]) -> Option<&'static str> {
        mark_type_of(word).map(|mark| self.type_in(mark, empty))
    }

    /// Whether a selector names a whole mark type by its word.
    fn names_type(&self, sel: &Marks, mark: &str, empty: &[&str]) -> bool {
        let mut words = sel.any.iter().flatten();
        (sel.mark.iter().flatten()).any(|t| self.type_in(t, empty) == mark)
            || words.any(|s| self.type_of(s, empty) == Some(mark))
            || sel.or.iter().any(|part| self.names_type(part, mark, empty))
    }

    fn can(&self, mark: &str) -> Option<Vec<&str>> {
        match get(&self.marks, mark).and_then(|spec| spec.can.as_ref()) {
            Some(own) => Some(own.iter().map(String::as_str).collect()),
            None => can(mark).map(<[_]>::to_vec),
        }
    }

    /// The property a change to these marks sets, or None where they do not take it.
    fn takes(&self, mark: &str, key: &'static str) -> Option<&'static str> {
        let can = self.can(mark)?;
        [Some(key), same_as(mark, key)]
            .into_iter()
            .flatten()
            .find(|key| can.contains(key))
    }
}

fn some_ordered<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Table<AxisField>>, D::Error> {
    ordered(deserializer).map(Some)
}

static ADAPTERS: LazyLock<HashMap<String, Adapter>> = LazyLock::new(|| {
    serde_json::from_str(ADAPTERS_JSON)
        .expect("figure/look-adapters.json says where each kind's marks are")
});

/// The adapter of a kind, or one with no marks for a kind that has none.
pub fn adapter(kind: &str) -> &'static Adapter {
    static NONE: LazyLock<Adapter> = LazyLock::new(|| Adapter {
        main: "point".into(),
        ..Adapter::default()
    });
    ADAPTERS.get(kind).unwrap_or(&NONE)
}

#[cfg(test)]
pub fn kinds() -> impl Iterator<Item = &'static str> {
    ADAPTERS.keys().map(String::as_str)
}

/// What each mark type can take.
const CAN: [(&str, &[&str]); 28] = [
    (
        "point",
        &[
            "color", "size", "shape", "hollow", "opacity", "edge", "label", "hidden", "order",
            "ring", "key",
        ],
    ),
    (
        "line",
        &[
            "color", "width", "dash", "opacity", "label", "hidden", "order", "key",
        ],
    ),
    (
        "bar",
        &[
            "color", "size", "opacity", "edge", "label", "hidden", "ring", "hollow", "key",
        ],
    ),
    ("area", &["color", "opacity", "hidden", "key"]),
    ("box", &["color", "width", "opacity", "hidden"]),
    ("name", &["color", "size", "hidden", "label"]),
    ("rule", &["color", "width", "dash", "opacity", "hidden"]),
    ("cell", &["color", "opacity", "ring", "label", "hidden"]),
    (
        "node",
        &[
            "color", "size", "shape", "hollow", "opacity", "edge", "label", "hidden", "ring", "key",
        ],
    ),
    (
        "edge",
        &["color", "width", "dash", "opacity", "label", "hidden"],
    ),
    (
        "slice",
        &["color", "opacity", "label", "hidden", "ring", "key"],
    ),
    ("region", &["color", "edge", "opacity", "label", "hidden"]),
    ("word", &["color", "size", "hidden"]),
    ("text", &["color", "size", "hidden"]),
    ("panel", &[]),
    ("task", &["color", "label", "hidden", "ring"]),
    ("step", &["color", "label", "hidden", "ring"]),
    ("event", &["color", "label", "hidden", "ring"]),
    ("censor", &["color", "size", "shape", "opacity", "hidden"]),
    ("error", &["color", "width", "opacity", "hidden"]),
    (
        "raw",
        &[
            "color", "size", "shape", "hollow", "opacity", "edge", "hidden",
        ],
    ),
    ("risk", &["color", "size", "hidden"]),
    ("arc", &["color", "width", "opacity"]),
    ("threshold", &["color", "hidden"]),
    ("column", &["color", "hidden", "label", "order"]),
    ("title", &["color", "size", "hidden", "label"]),
    ("axis", &["color", "size", "hidden"]),
    ("tick", &["color", "size", "hidden"]),
];
const CAN_PARTS: [(&str, &[&str]); 2] = [
    ("key", &["size", "hidden"]),
    ("caption", &["size", "hidden"]),
];

/// Strokes and text, which have no fill to carry an edge.
const THIN: [&str; 11] = [
    "line", "rule", "edge", "link", "name", "title", "axis", "tick", "error", "raw", "risk",
];

/// How much of its color a filled mark is drawn with on this ground: a bar's body is a step nearer the ground.
fn body_share(mark: &str, mode: &str) -> f64 {
    let body = match mark {
        "bar" => "area",
        "box" | "area" | "slice" => "region",
        _ => return 1.0,
    };
    let share = (mode == "dark").then(|| STYLE["marks"][body][mode].as_f64());
    share.flatten().unwrap_or(1.0)
}

pub(super) fn can(mark: &str) -> Option<&'static [&'static str]> {
    CAN.iter()
        .chain(&CAN_PARTS)
        .find(|(t, _)| *t == mark)
        .map(|(_, can)| *can)
}

pub fn type_names() -> String {
    let names: Vec<&str> = CAN.iter().chain(&CAN_PARTS).map(|(t, _)| *t).collect();
    names.join(", ")
}

/// A word that means the same for a mark with no such property: "bigger lines" are thicker.
fn same_as(mark: &str, key: &str) -> Option<&'static str> {
    match (mark, key) {
        ("line" | "rule" | "edge" | "link" | "box" | "error", "size") => Some("width"),
        ("title" | "axis" | "tick" | "name" | "risk", "width") => Some("size"),
        _ => None,
    }
}

/// The mark types a rule names outright, or none when it also names something else.
pub fn aims(marks: &Marks) -> Vec<&'static str> {
    let words = marks.any.iter().flatten();
    (marks.mark.iter().flatten())
        .map(|mark| Some(*mark))
        .chain(words.map(|word| mark_type_of(word)))
        .collect::<Option<_>>()
        .unwrap_or_default()
}

/// The mark type a word names ("dots", "curves", "gene names"), or None for any other word.
pub fn mark_type_of(word: &str) -> Option<&'static str> {
    Some(match lower(word).as_str() {
        "point" | "points" | "dot" | "dots" | "circle" | "circles" | "marker" | "markers"
        | "symbols" | "genes" | "samples" => "point",
        "line" | "lines" | "curve" | "curves" | "trace" | "traces" => "line",
        "bar" | "bars" | "column" | "columns" => "bar",
        "area" | "areas" | "band" | "bands" | "fill" => "area",
        "box" | "boxes" | "boxplot" | "boxplots" | "whisker" | "whiskers" => "box",
        "name" | "names" | "label" | "labels" | "annotation" | "annotations" | "gene names"
        | "point labels" => "name",
        "rule" | "rules" | "threshold" | "thresholds" | "threshold lines" | "cutoff"
        | "cutoffs" | "reference line" | "reference lines" | "dashed lines" => "rule",
        "cell" | "cells" | "tile" | "tiles" | "square" | "squares" => "cell",
        "node" | "nodes" => "node",
        "edge" | "edges" | "link" | "links" | "connections" => "edge",
        "slice" | "slices" | "wedge" | "wedges" | "segment" | "segments" | "sector" | "sectors" => {
            "slice"
        }
        "region" | "regions" | "country" | "countries" | "state" | "states" | "counties" => {
            "region"
        }
        "word" | "words" => "word",
        "task" | "tasks" => "task",
        "step" | "steps" | "period" | "periods" => "step",
        "event" | "events" => "event",
        "censor" | "censors" | "censor mark" | "censor marks" | "censor ticks" | "censored" => {
            "censor"
        }
        "error" | "errors" | "error bar" | "error bars" | "errorbar" | "errorbars" => "error",
        "raw" | "raw point" | "raw points" | "raw value" | "raw values" | "raw data"
        | "data points" | "observation" | "observations" | "replicate" | "replicates"
        | "individual points" | "individual values" => "raw",
        "risk" | "at risk" | "risk table" | "at risk table" | "number at risk"
        | "numbers at risk" => "risk",
        "arc" | "dial" | "gauge arc" => "arc",
        "title" | "heading" | "figure title" => "title",
        "axis" | "axes" | "axis title" | "axis titles" | "axis label" | "axis labels" => "axis",
        "tick" | "ticks" | "tick label" | "tick labels" | "numbers" | "axis numbers" => "tick",
        "key" | "legend" | "keys" => "key",
        "caption" | "note" | "notes" | "footnote" => "caption",
        _ => return None,
    })
}

// ---- Items: the marks themselves.

#[derive(Clone, Debug, PartialEq)]
enum Cell {
    Number(f64),
    Text(String),
}

impl Cell {
    fn shown(&self) -> String {
        match self {
            Cell::Number(n) => js::number_text(*n),
            Cell::Text(s) => s.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Item {
    /// Each field's name: the adapter's own, or for an open type a key of the mark's own.
    values: Vec<(Cow<'static, str>, Cell)>,
    name: Option<String>,
    group: Option<String>,
}

impl Item {
    fn cell(&self, field: &str) -> Option<&Cell> {
        self.values.iter().find(|(f, _)| f == field).map(|(_, v)| v)
    }
    fn number(&self, field: &str) -> Option<f64> {
        match self.cell(field) {
            Some(Cell::Number(n)) => Some(*n),
            _ => None,
        }
    }
}

/// A key of an object or a place in a list, where there is one.
fn child<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => map.get(key),
        Value::Array(items) => key.parse::<usize>().ok().and_then(|i| items.get(i)),
        _ => None,
    }
}

/// The way from the payload down to one mark.
struct Walk<'a> {
    root: &'a Value,
    stack: Vec<&'a Value>,
    places: Vec<usize>,
    depth: usize,
}

impl<'a> Walk<'a> {
    fn above(&self, levels: usize) -> Option<&'a Value> {
        self.stack
            .len()
            .checked_sub(levels + 1)
            .map(|i| self.stack[i])
    }

    /// What a place holds. Nothing, null and (in a list of places) an empty string are passed over.
    fn get(&self, r: &Ref) -> Option<Cow<'a, Value>> {
        let place = |level: Option<usize>| match level {
            Some(level) => self.places.get(level).copied(),
            None => self.places.last().copied(),
        };
        let found: Option<&'a Value> = match r {
            Ref::First(refs) => {
                return refs
                    .iter()
                    .filter_map(|r| self.get(r))
                    .find(|v| !v.is_null() && v.as_str() != Some(""));
            }
            Ref::Join(refs, with) => {
                let parts: Vec<String> = refs
                    .iter()
                    .filter_map(|r| self.get(r))
                    .filter(|v| !v.is_null())
                    .map(|v| js::text(&v))
                    .collect();
                return Some(Cow::Owned(Value::from(parts.join(with))));
            }
            Ref::Index => return place(None).map(|i| Cow::Owned(Value::from(i))),
            Ref::Depth => return Some(Cow::Owned(Value::from(self.depth))),
            Ref::Computed(_) => None,
            Ref::Item => self.above(0),
            Ref::Branch(level, key) => self.stack.get(*level).and_then(|v| child(v, key)),
            Ref::Above(levels, key) => self
                .above(*levels)
                .and_then(|v| child(v, key))
                .and_then(|list| list.get(place(None)?)),
            Ref::Root(key, level) => {
                child(self.root, key).and_then(|list| list.get(place(*level)?))
            }
            Ref::Path(levels, path) => path
                .iter()
                .try_fold(self.above(*levels)?, |v, key| child(v, key)),
        };
        found.map(Cow::Borrowed)
    }

    fn down(&mut self, steps: &[Step], node: &'a Value, emit: &mut dyn FnMut(&Self)) {
        let Some((step, rest)) = steps.split_first() else {
            return emit(self);
        };
        match step {
            Step::Tree(kid) => self.tree(kid, node, 0, emit),
            Step::Into(key) => {
                if let Some(x) = child(node, key).filter(|x| x.is_object() || x.is_array()) {
                    self.stack.push(x);
                    self.down(rest, x, emit);
                    self.stack.pop();
                }
            }
            Step::Each(key) => {
                let list = match key {
                    Some(key) => child(node, key),
                    None => Some(node),
                };
                for (i, x) in list
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    self.stack.push(x);
                    self.places.push(i);
                    self.down(rest, x, emit);
                    self.places.pop();
                    self.stack.pop();
                }
            }
        }
    }

    fn tree(&mut self, kid: &str, node: &'a Value, depth: usize, emit: &mut dyn FnMut(&Self)) {
        self.depth = depth;
        emit(self);
        let kids = child(node, kid).and_then(Value::as_array);
        for (i, x) in kids.into_iter().flatten().enumerate() {
            self.stack.push(x);
            self.places.push(i);
            self.tree(kid, x, depth + 1, emit);
            self.places.pop();
            self.stack.pop();
        }
    }
}

/// A value the payload does not hold itself, from the item and the payload.
fn computed(which: Computed, field: Option<&Field>, item: &Item, walk: &Walk<'_>) -> Option<Value> {
    let root = walk.root;
    let setting =
        |key: &str, default: f64| root.get(key).and_then(Value::as_f64).unwrap_or(default);
    let side = |significant: bool, fold: f64| {
        let x = item.number("x").unwrap_or(f64::NAN);
        Some(Value::from(if significant && x >= fold {
            "Up"
        } else if significant && x <= -fold {
            "Down"
        } else {
            "Not significant"
        }))
    };
    let region = walk.above(0);
    let property = |key: &str, default: &str| {
        let name = root.get(key).and_then(Value::as_str).unwrap_or(default);
        region
            .and_then(|f| f.get("properties"))
            .and_then(|p| p.get(name))
            .filter(|v| !v.is_null())
    };
    match which {
        Computed::VolcanoSide => {
            let y = item.number("y").unwrap_or(f64::NAN);
            side(
                y > setting("pThreshold", 1.301),
                setting("fcThreshold", 1.0),
            )
        }
        Computed::VolcanoSideP => {
            let p = item.number("p").unwrap_or(f64::NAN);
            side(
                p < setting("pThreshold", 0.05),
                setting("foldChangeThreshold", 1.0),
            )
        }
        Computed::Pow10Neg => {
            let from = field.and_then(|f| f.from.as_deref()).unwrap_or("y");
            serde_json::Number::from_f64(10f64.powf(-item.number(from)?)).map(Value::Number)
        }
        Computed::ChoroName => property("nameProperty", "name")
            .or_else(|| region.and_then(|f| f.get("properties")?.get("NAME")))
            .filter(|v| !v.is_null())
            .or_else(|| region.and_then(|f| f.get("id")))
            .cloned(),
        Computed::ChoroValue => {
            let id = property("idProperty", "id").or_else(|| region.and_then(|f| f.get("id")));
            id.and_then(|id| root.get("values")?.get(js::text(id)))
                .filter(|v| !v.is_null())
                .or_else(|| property("valueProperty", "value"))
                .filter(|v| v.is_number())
                .cloned()
        }
    }
}

/// A value of the payload as a mark's field: a number where it reads as one.
fn cell(v: &Value) -> Option<Cell> {
    match v {
        Value::Null | Value::Array(_) | Value::Object(_) => None,
        Value::String(s) if s.is_empty() => Some(Cell::Text(String::new())),
        Value::String(s) => {
            let n = js::parse_number(s);
            Some(if n.is_nan() {
                Cell::Text(s.clone())
            } else {
                Cell::Number(n)
            })
        }
        other => Some(Cell::Number(js::to_number(other))),
    }
}

fn extract(spec: &'static Spec, root: &Value) -> Vec<Item> {
    let mut items = Vec::new();
    for steps in &spec.each {
        let mut emit = |walk: &Walk<'_>| {
            if let Some(keep) = &spec.keep {
                if !walk.get(keep).is_some_and(|v| js::truthy(&v)) {
                    return;
                }
            }
            let mut item = Item::default();
            for (name, field) in &spec.fields {
                if field.from.is_some() || field.computed.is_some() {
                    continue;
                }
                let value = field.at.as_ref().and_then(|at| walk.get(at));
                if let Some(value) = value.and_then(|v| cell(&v)) {
                    item.values.push((Cow::Borrowed(name), value));
                }
            }
            let own = walk.above(0).filter(|_| spec.open);
            for (key, value) in own
                .and_then(|node| node.get("v")?.as_object())
                .into_iter()
                .flatten()
            {
                // A key the page cannot hold as a field of its own, or one already read, is passed over.
                if key == "__proto__" || item.cell(key).is_some() {
                    continue;
                }
                if let Some(value) = cell(value) {
                    item.values.push((Cow::Owned(key.clone()), value));
                }
            }
            for (name, field) in &spec.fields {
                let value = field
                    .computed
                    .and_then(|which| computed(which, Some(field), &item, walk));
                if let Some(value) = value.as_ref().and_then(cell) {
                    item.values.push((Cow::Borrowed(name), value));
                }
            }
            let text = |r: &Option<Ref>, item: &Item| {
                let value = match r.as_ref()? {
                    Ref::Computed(which) => computed(*which, None, item, walk).map(Cow::Owned),
                    r => walk.get(r),
                };
                value.filter(|v| !v.is_null())
            };
            item.name = text(&spec.name, &item)
                .filter(|v| !v.is_object() && !v.is_array())
                .map(|v| js::text(&v));
            item.group = text(&spec.group, &item).map(|v| js::text(&v));
            items.push(item);
        };
        let mut walk = Walk {
            root,
            stack: vec![root],
            places: Vec::new(),
            depth: 0,
        };
        walk.down(steps, root, &mut emit);
        if !items.is_empty() {
            break;
        }
    }
    items
}

// ---- Selecting.

/// An open type's fields: its marks' own keys, each once, in the order they first appear.
fn own_fields(items: &[Item]) -> Vec<&str> {
    let mut seen = HashSet::new();
    let keys = items
        .iter()
        .flat_map(|it| it.values.iter().map(|(f, _)| f.as_ref()));
    keys.filter(|f| seen.insert(*f)).collect()
}

/// A field a person named ("p", "fold change", "y") to the kind's own field. An open type's fields are its
/// marks' own keys, each its own name in any case.
fn field_of<'a>(spec: &'static Spec, items: &'a [Item], name: &str) -> Option<&'a str> {
    let name = lower(name);
    let name = name.strip_prefix("the ").unwrap_or(&name);
    let value = name == "value" || name == "v";
    if spec.open {
        let own = own_fields(items);
        let found = own.iter().find(|f| lower(f) == name).copied();
        return found.or_else(|| (value && own.contains(&"value")).then_some("value"));
    }
    let found = spec
        .fields
        .iter()
        .find(|(f, d)| f == name || d.words.iter().any(|w| lower(w) == name));
    match found {
        Some((f, _)) => Some(f),
        None if value => get(&spec.fields, "value").map(|_| "value"),
        None => None,
    }
}

/// A name against a pattern in which `*` stands for any text, whatever the case.
fn wild(pattern: &str, s: &str) -> bool {
    let (p, t) = (lower(pattern), lower(s));
    if !p.contains('*') {
        return p == t;
    }
    let parts: Vec<&str> = p.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    let Some(mut rest) = t.strip_prefix(first) else {
        return false;
    };
    for part in &parts[1..parts.len() - 1] {
        match rest.split_once(part) {
            Some((_, after)) => rest = after,
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// A group or a name is not a field of the kind: a test on one reads the mark itself.
fn own_text(field: &str) -> Option<&'static str> {
    match lower(field).as_str() {
        "group" => Some("group"),
        "name" => Some("name"),
        _ => None,
    }
}

/// Whether a mark passes one test, whose field (`field`, from `field_of`) is resolved once for all marks.
fn holds(t: &Test, field: Option<&str>, item: &Item) -> bool {
    if let Some(own) = own_text(&t.field) {
        let text = if own == "group" {
            &item.group
        } else {
            &item.name
        };
        let same = wild(&t.value(), text.as_deref().unwrap_or(""));
        return same != (t.op == "!=");
    }
    let Some(field) = field else {
        return false;
    };
    let value = item.cell(field);
    if let Some(text) = &t.text {
        let shown = value.map(Cell::shown).unwrap_or_default();
        return if t.op == "!=" {
            lower(&shown) != lower(text)
        } else {
            wild(text, &shown)
        };
    }
    let Some(Cell::Number(x)) = value else {
        return false;
    };
    if !x.is_finite() {
        return false;
    }
    let x = if t.abs { x.abs() } else { *x };
    let a = t.a.unwrap_or(f64::NAN);
    match t.op {
        ">" => x > a,
        "<" => x < a,
        ">=" => x >= a,
        "<=" => x <= a,
        "=" => x == a,
        "!=" => x != a,
        _ => {
            let b = t.b.unwrap_or(f64::NAN);
            // A range with an end that is no number holds nothing, as in JavaScript.
            !a.is_nan() && !b.is_nan() && x >= a.min(b) && x <= a.max(b)
        }
    }
}

/// The marks one of whose own texts is this, by their place. An exact match wins over one that differs only
/// in case.
fn said_by(items: &[Item], s: &str, of: fn(&Item) -> &Option<String>) -> Vec<usize> {
    let matching = |same: &dyn Fn(&str) -> bool| -> Vec<usize> {
        (0..items.len())
            .filter(|i| of(&items[*i]).as_deref().is_some_and(same))
            .collect()
    };
    let exact = if s.contains('*') {
        Vec::new()
    } else {
        matching(&|text| text == s)
    };
    if exact.is_empty() {
        matching(&|text| wild(s, text))
    } else {
        exact
    }
}

/// The marks that hold this in any of their text fields.
fn saying(items: &[Item], s: &str) -> Vec<usize> {
    let says = |it: &Item| {
        let mut texts = it.values.iter();
        texts.any(|(_, v)| matches!(v, Cell::Text(text) if wild(s, text)))
    };
    (0..items.len()).filter(|i| says(&items[*i])).collect()
}

/// The marks of one type a selector picks, by their place.
struct Hit {
    on: Vec<bool>,
}

impl Hit {
    fn none(len: usize) -> Self {
        Self {
            on: vec![false; len],
        }
    }
    fn every(len: usize) -> Self {
        Self {
            on: vec![true; len],
        }
    }
    fn count(&self) -> usize {
        self.on.iter().filter(|on| **on).count()
    }
}

/// Every field a selector names that this mark type lacks.
fn unknown_fields(sel: &Marks, spec: &'static Spec, items: &[Item]) -> Vec<String> {
    let lacks = |field: &str| field_of(spec, items, field).is_none();
    let mut out: Vec<String> = sel
        .tests
        .iter()
        .flatten()
        .filter(|t| own_text(&t.field).is_none() && lacks(&t.field))
        .map(|t| t.field.clone())
        .collect();
    if let Some(by) = sel.by.as_ref().filter(|by| lacks(by)) {
        out.push(by.clone());
    }
    for part in sel.or.iter().chain(sel.not.as_deref()) {
        out.extend(unknown_fields(part, spec, items));
    }
    out
}

fn field_words(spec: &Spec, items: &[Item]) -> String {
    if spec.open {
        return own_fields(items).join(", ");
    }
    let words: Vec<String> = spec
        .fields
        .iter()
        .map(|(f, d)| match &d.label {
            Some(label) => format!("{f} ({label})"),
            None => f.clone(),
        })
        .collect();
    words.join(", ")
}

fn short_number(x: f64) -> String {
    if x != 0.0 && (x.abs() < 1e-3 || x.abs() >= 1e5) {
        js::exponential(x)
    } else {
        js::number_text(js::round(x * 1000.0) / 1000.0)
    }
}

/// A mark type as a reader names it: "boxes", "error bars".
fn type_word(mark: &str) -> String {
    match mark {
        "box" => "boxes".to_string(),
        "error" => "error bars".into(),
        "raw" => "raw points".into(),
        "risk" => "numbers at risk".into(),
        "axis" => "axis titles".into(),
        "tick" => "tick numbers".into(),
        "title" | "key" | "caption" => mark.into(),
        mark => format!("{mark}s"),
    }
}

/// "a, b and c" (or "a, b or c").
fn and_list(words: &[String], and: &str) -> String {
    match words {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} {and} {last}", rest.join(", ")),
    }
}

/// The marks a rule is for, as they are named back to whoever asked: "TP53", "error bars", or
/// "top 2 (10 mg, 20 mg)" where the figure's own marks are at hand.
pub fn called(sel: &Marks, bind: Option<&mut Bind>) -> String {
    let main = bind.as_ref().map(|bind| bind.adapter.main.as_str());
    if sel.main || sel.all {
        let main = main.filter(|_| sel.main).map(type_word);
        return main.unwrap_or_else(|| "all marks".into());
    }
    if !sel.or.is_empty() {
        let parts: Vec<String> = sel.or.iter().map(|part| called(part, None)).collect();
        return super::some_of(&parts, 3);
    }
    let names = sel.name.as_ref().or(sel.group.as_ref());
    let mark = sel.mark.as_ref().map(|mark| {
        let words: Vec<String> = mark.iter().map(|mark| type_word(mark)).collect();
        words.join(" and ")
    });
    let picked = sel.by_value() && sel.not.is_none();
    let words = match (names, &sel.not) {
        _ if picked => {
            let spec = bind
                .as_ref()
                .zip(main)
                .and_then(|(bind, main)| bind.spec(main));
            let words = describe(sel, spec, 0);
            if words.starts_with("Top ") {
                words.replacen("Top", "top", 1)
            } else {
                words.replacen(
                    "Lowest",
                    "lowest",
                    usize::from(words.starts_with("Lowest ")),
                )
            }
        }
        (Some(names), _) if sel.any.is_none() => super::some_of(names, 3),
        (None, Some(not)) if sel.any.is_none() => format!("all but {}", called(not, None)),
        (None, None) if sel.any.is_none() => return mark.unwrap_or_else(|| "some marks".into()),
        _ => super::some_of(sel.any.as_deref().unwrap_or_default(), 3),
    };
    let found = bind.filter(|_| picked).and_then(|bind| bind.picked(sel));
    // Names that hold a comma themselves ("Control, IL-6") are told apart by semicolons.
    let found = found.map_or_else(String::new, |names| {
        let apart = if names.iter().any(|n| n.contains(", ")) {
            "; "
        } else {
            ", "
        };
        format!(" ({})", names.join(apart))
    });
    match mark {
        Some(mark) => format!("{mark} of {words}{found}"),
        None => format!("{words}{found}"),
    }
}

/// A selector in a person's words, for a message.
fn describe(sel: &Marks, spec: Option<&'static Spec>, count: usize) -> String {
    if let Some([one]) = sel.any.as_deref() {
        if let Some(ends) = counted(one) {
            return describe(&ends, spec, count);
        }
    }
    if let Some(names) = sel.any.as_ref().or(sel.name.as_ref()) {
        let mut out = names[..names.len().min(3)].join(", ");
        if names.len() > 3 {
            out.push_str(&format!(" and {} more", names.len() - 3));
        }
        return out;
    }
    if !sel.tests.is_empty() {
        let label = |field: &str| {
            spec.and_then(|spec| get(&spec.fields, field_of(spec, &[], field)?))
                .and_then(|f| f.label.clone())
                .unwrap_or_else(|| field.to_string())
        };
        let test = |t: &Test| {
            let op = match t.op {
                ">=" => "≥",
                "<=" => "≤",
                "!=" => "≠",
                "in" => "from",
                op => op,
            };
            let end = match t.b {
                Some(b) if t.op == "in" => format!(" to {}", js::number_text(b)),
                _ => String::new(),
            };
            format!(
                "{} {op} {}{end}",
                t.field_written(&label(&t.field)),
                t.value()
            )
        };
        let alternatives: Vec<String> = sel
            .tests
            .iter()
            .map(|all| all.iter().map(test).collect::<Vec<_>>().join(", "))
            .collect();
        return alternatives.join(" or ");
    }
    match (sel.top, sel.bottom) {
        (Some(n), _) => format!("Top {n}"),
        (_, Some(n)) => format!("Lowest {n}"),
        _ => format!("{count} marked"),
    }
}

// ---- The colors a figure has in one mode.

/// The default family's colors in one mode, as `figure-core.mjs` answers them. The three families differ
/// only in their inks and grounds, and the check says what moved, not what was drawn.
pub struct Env {
    mode: &'static str,
    series: Vec<String>,
    named: HashMap<String, String>,
}

impl Env {
    pub fn both() -> &'static [Env; 2] {
        static ENVS: LazyLock<[Env; 2]> = LazyLock::new(|| ["light", "dark"].map(Env::new));
        &ENVS
    }

    fn new(mode: &'static str) -> Self {
        let mut named = HashMap::new();
        for part in [&STYLE["families"]["parchment"][mode], &STYLE["modes"][mode]] {
            for (key, v) in js::entries(part) {
                if let Some(hex) = v.as_str() {
                    named.insert(key, hex.to_string());
                }
            }
        }
        let series = STYLE["modes"][mode]["series"].as_array();
        Self {
            mode,
            series: series
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            named,
        }
    }

    fn named(&self, role: &str) -> &str {
        self.named
            .get(role)
            .or_else(|| self.named.get("ink"))
            .map_or("#000000", String::as_str)
    }

    /// A quiet name never uses up a color, and past the tenth a group is gray.
    fn default_colors(&self, names: &[String]) -> Vec<String> {
        let quiet = STYLE["quiet"].as_array();
        let mut next = self.series.iter();
        names
            .iter()
            .map(|name| {
                let name = name.trim().to_lowercase();
                let is_quiet = quiet.is_some_and(|q| q.iter().any(|x| *x == name.as_str()));
                let color = if is_quiet { None } else { next.next() };
                color.map_or_else(|| self.named("other").to_string(), Clone::clone)
            })
            .collect()
    }
}

// ---- One figure's look against its marks.

const PARTS: [&str; 7] = ["title", "axis", "tick", "key", "caption", "name", "rule"];
const SHAPES: [&str; 8] = [
    "circle",
    "square",
    "triangle",
    "diamond",
    "cross",
    "plus",
    "triangle-down",
    "star",
];
const DASHES: [&str; 6] = ["", "6 4", "1.5 3.5", "8 4 2 4", "12 6", "3 3"];

#[derive(Default)]
struct Props {
    every: Option<Set>,
    each: HashMap<usize, Set>,
    /// Marks a rule singled out draw in front and are named first.
    lift: HashSet<usize>,
}

pub struct Bind<'a> {
    look: &'a Look,
    adapter: &'static Adapter,
    payload: &'a Value,
    env: &'a Env,
    marks: f64,
    lines: f64,
    pub shapes: bool,
    items: HashMap<String, Rc<Vec<Item>>>,
    /// The open types with no marks here, which this figure does not have.
    empty: Vec<&'static str>,
    groups: Vec<String>,
    group_set: HashSet<String>,
    clash: Vec<String>,
    done: HashSet<String>,
    props: HashMap<String, Props>,
    group_props: HashMap<String, (Set, String)>,
    hits: Vec<usize>,
    /// An `only` rule that found some marks of a type but none of the main marks, by rule: that type.
    parts_only: HashMap<usize, String>,
    pub said: Vec<String>,
    lifted: Vec<String>,
    /// The groups no word recolored, each with its color and the words that gave it, if a rule did.
    drawn: HashMap<String, (String, Option<String>)>,
    /// The color each word was drawn in, once it had to differ from those.
    stood: Vec<(String, String)>,
    dressed: bool,
    /// The first two words of a palette list that are drawn in one color here ("terracotta", "clay").
    pub one_color: Option<(String, String)>,
    /// The names a palette gives colors to that are no group here, which are then not in force.
    pub strays: Vec<String>,
}

/// A rule's settings over the ones a mark already has.
fn laid_over(set: &Set, on: Option<&Set>) -> Set {
    let mut out = on.cloned().unwrap_or_default();
    for (key, change) in set {
        if change.is_reset() {
            out.retain(|(k, _)| k != key);
        } else {
            super::put(&mut out, key, change.clone());
        }
    }
    out
}

/// The groups a rule holds every mark of.
fn whole_groups<'i>(items: &'i [Item], hit: &Hit) -> Vec<&'i str> {
    let mut counts: HashMap<&str, (usize, usize)> = HashMap::new();
    for (item, on) in items.iter().zip(&hit.on) {
        if let Some(group) = item.group.as_deref() {
            let count = counts.entry(group).or_default();
            count.0 += 1;
            count.1 += usize::from(*on);
        }
    }
    counts
        .into_iter()
        .filter(|(_, (all, on))| all == on)
        .map(|(group, _)| group)
        .collect()
}

/// A rule's settings that a mark type has no use for, with the ones it has.
fn cannot_take(what: &str, r: &Rule, adapter: &Adapter, t: &str) -> String {
    let sets: Vec<&str> = r.set.iter().map(|(k, _)| *k).collect();
    let marks = match &r.marks.mark {
        Some(mark) => mark.join(" or "),
        None => t.to_string(),
    };
    let take = match adapter.can(t) {
        Some(mut can) => {
            can.retain(|key| *key != "key");
            format!("they take {}", can.join(", "))
        }
        None => {
            let types: Vec<&str> = adapter.marks.iter().map(|(t, _)| t.as_str()).collect();
            format!("marks here: {}", types.join(", "))
        }
    };
    format!(
        "{what}: {} does not apply to {marks} marks here ({take})",
        sets.join(", ")
    )
}

/// Why a test found no mark: it wants a word where the marks have numbers, names a field they do not
/// have, or asks for a range they never reach.
fn test_missed(
    sel: &Marks,
    wants: &[&Test],
    (t, spec): (&str, &'static Spec),
    items: &[Item],
) -> Option<String> {
    let texty: Vec<&Test> = wants
        .iter()
        .copied()
        .filter(|c| {
            c.text.is_some()
                && field_of(spec, items, &c.field)
                    .is_some_and(|f| items.iter().any(|it| it.number(f).is_some()))
        })
        .collect();
    if let Some(first) = texty.first() {
        let fields: Vec<&str> = texty.iter().map(|c| c.field.as_str()).collect();
        let numbers = if texty.len() > 1 {
            "are numbers"
        } else {
            "is a number"
        };
        return Some(format!(
            "{} {numbers} here, so \"{} {} {}\" needs a number",
            fields.join(" and "),
            first.field,
            first.op,
            first.value()
        ));
    }
    let bad = unknown_fields(sel, spec, items);
    if !bad.is_empty() {
        return Some(format!(
            "{t} marks have no field {} (fields: {})",
            quoted(&bad).join(" or "),
            field_words(spec, items)
        ));
    }
    // A range the data never reaches: say where it does run, so the next try lands.
    let parts: Vec<String> = (sel.tests.iter().flatten())
        .filter(|c| c.a.is_some())
        .filter_map(|c| {
            let field = field_of(spec, items, &c.field)?;
            let values = items.iter().filter_map(|it| it.number(field));
            let values: Vec<f64> = values.map(|x| if c.abs { x.abs() } else { x }).collect();
            let low = values.iter().copied().reduce(f64::min)?;
            let high = values.iter().copied().reduce(f64::max)?;
            Some(format!(
                "{} here runs from {} to {}",
                c.field_written(&c.field),
                short_number(low),
                short_number(high)
            ))
        })
        .collect();
    (!parts.is_empty()).then(|| {
        format!(
            "no {t} matches {}; {}",
            describe(sel, Some(spec), 0),
            parts.join(", ")
        )
    })
}

/// Why "top" or "bottom" found no mark: the marks hold no value to rank by, so it needs `by`.
fn unranked(sel: &Marks, (t, spec): (&str, &'static Spec), items: &[Item]) -> Option<String> {
    let counted_once = match sel.any.as_deref() {
        Some([one]) => counted(one),
        _ => None,
    };
    let ends = counted_once.as_ref().unwrap_or(sel);
    let (word, n) = match (ends.top, ends.bottom) {
        (Some(n), _) => ("top", n),
        (None, Some(n)) => ("bottom", n),
        _ => return None,
    };
    let such = |first: Option<&str>| {
        first.map_or_else(String::new, |f| {
            format!(", such as {{\"{word}\": {n}, \"by\": {}}}", quote(f))
        })
    };
    if let Some(by) = &ends.by {
        let field = field_of(spec, items, by)?;
        if items.iter().any(|it| it.number(field).is_some()) {
            return None;
        }
        return Some(format!(
            "{t} marks have no numbers in {} to rank by; say a field with numbers{} (fields: {})",
            quote(by),
            such(own_or_declared_number(spec, items)),
            field_words(spec, items)
        ));
    }
    let rank = spec.rank.as_deref()?;
    if items.iter().any(|it| it.number(rank).is_some()) {
        return None;
    }
    let fields = field_words(spec, items);
    let such = such(own_or_declared_number(spec, items));
    Some(format!(
        "{t} marks have no {rank} to rank by; say which field{such} (fields: {fields})"
    ))
}

/// The first field that holds a number on some mark, in the order the fields are listed.
fn own_or_declared_number<'a>(spec: &'static Spec, items: &'a [Item]) -> Option<&'a str> {
    let names: Vec<&'a str> = if spec.open {
        own_fields(items)
    } else {
        spec.fields.iter().map(|(f, _)| f.as_str()).collect()
    };
    names
        .into_iter()
        .find(|f| items.iter().any(|it| it.number(f).is_some()))
}

impl<'a> Bind<'a> {
    pub fn new(look: &'a Look, kind: &str, payload: &'a Value, env: &'a Env) -> Self {
        let times = |of: fn(&Preset) -> Option<f64>| {
            look.presets().filter_map(of).fold(1.0, |k, by| k * by)
        };
        let redundant = look.presets().filter_map(|p| p.redundant).last();
        let mut bind = Self {
            look,
            adapter: adapter(kind),
            payload,
            env,
            marks: times(|p| p.marks),
            lines: times(|p| p.lines),
            shapes: look.shapes.or(redundant).unwrap_or(false),
            items: HashMap::new(),
            empty: Vec::new(),
            groups: Vec::new(),
            group_set: HashSet::new(),
            clash: Vec::new(),
            done: HashSet::new(),
            props: HashMap::new(),
            group_props: HashMap::new(),
            hits: vec![0; look.rules.len()],
            parts_only: HashMap::new(),
            said: Vec::new(),
            lifted: Vec::new(),
            drawn: HashMap::new(),
            stood: Vec::new(),
            dressed: false,
            one_color: None,
            strays: Vec::new(),
        };
        // An open type's fields are known once its marks are, so they are read first, as the page reads them.
        let open = bind
            .types()
            .filter(|t| bind.spec(t).is_some_and(|s| s.open));
        for t in open.collect::<Vec<_>>() {
            if bind.items(t).is_empty() {
                bind.empty.push(t);
            }
        }
        bind
    }

    pub fn adapter(&self) -> &'static Adapter {
        self.adapter
    }

    /// How many marks of a type the payload has.
    #[cfg(test)]
    pub fn found(&mut self, mark: &str) -> usize {
        self.items(mark).len()
    }

    fn spec(&self, mark: &str) -> Option<&'static Spec> {
        get(&self.adapter.marks, mark)
    }

    fn types(&self) -> impl Iterator<Item = &'static str> {
        self.adapter.marks.iter().map(|(t, _)| t.as_str())
    }

    /// Marks that are walked from the payload, not borrowed from another type or a part of the frame.
    fn walked(&self) -> Vec<&'static str> {
        self.types()
            .filter(|t| self.spec(t).is_some_and(|s| !s.each.is_empty()))
            .collect()
    }

    /// Marks only the page knows cannot be judged before drawing.
    pub fn deferred(&self, mark: &str) -> bool {
        self.adapter.deferred || self.adapter.computed.iter().any(|c| c == mark)
    }

    fn items(&mut self, mark: &str) -> Rc<Vec<Item>> {
        if let Some(items) = self.items.get(mark) {
            return Rc::clone(items);
        }
        let spec = self.spec(mark);
        let items = if let Some(of) = spec.and_then(|s| s.of.as_deref()) {
            self.items(of)
        } else {
            let items = match spec {
                Some(spec) if !spec.each.is_empty() => extract(spec, self.payload),
                Some(spec) if spec.single => vec![Item::default()],
                _ => Vec::new(),
            };
            for group in items.iter().filter_map(|it| it.group.as_ref()) {
                if self.group_set.insert(group.clone()) {
                    self.groups.push(group.clone());
                }
            }
            Rc::new(items)
        };
        self.items.insert(mark.to_string(), Rc::clone(&items));
        items
    }

    pub fn groups(&mut self) -> Vec<String> {
        for t in self.walked() {
            self.items(t);
        }
        self.ensure_all();
        self.groups.clone()
    }

    /// The numbers a field holds over a mark type's items.
    pub fn numbers(&mut self, mark: &str, field: &str) -> Vec<f64> {
        if self.spec(mark).is_none() {
            return Vec::new();
        }
        self.items(mark)
            .iter()
            .filter_map(|it| it.number(field))
            .collect()
    }

    /// The lowest value on an axis.
    pub fn lowest(&mut self, axis: &str) -> Option<f64> {
        let field = get(self.adapter.axes.as_ref()?, axis)?;
        let values = self.numbers(&field.mark, &field.field);
        values.into_iter().reduce(f64::min)
    }

    fn pick(&mut self, sel: &Marks, mark: &str, spec: &'static Spec, items: &[Item]) -> Hit {
        if sel.all {
            return Hit::every(items.len());
        }
        if sel.main {
            return if mark == self.adapter.main {
                Hit::every(items.len())
            } else {
                Hit::none(items.len())
            };
        }
        if !sel.or.is_empty() {
            let mut hit = Hit::none(items.len());
            for part in &sel.or {
                let more = self.pick(part, mark, spec, items);
                for (on, also) in hit.on.iter_mut().zip(more.on) {
                    *on |= also;
                }
            }
            return hit;
        }
        if let Some(any) = &sel.any {
            return self.pick_words(any, mark, spec, items);
        }
        let (adapter, empty) = (self.adapter, &self.empty);
        let is_type = |m: &Vec<&'static str>| m.iter().any(|m| adapter.type_in(m, empty) == mark);
        if sel.mark.as_ref().is_some_and(|m| !is_type(m)) {
            return Hit::none(items.len());
        }
        // A plot's layers all hold the data's columns, so "top 10 by CD8" ranks the plot's own marks, not the
        // histogram beside them. look.mjs has the same.
        let ranks = sel.top.is_some() || sel.bottom.is_some();
        if ranks && spec.open && sel.mark.is_none() && mark != adapter.main {
            return Hit::none(items.len());
        }
        // A `name` is a mark's own name first, then any of its words, then its group.
        let named: Option<HashSet<usize>> = sel.name.as_ref().map(|names| {
            let found = names.iter().flat_map(|name| {
                let ways = [
                    said_by(items, name, |it| &it.name),
                    saying(items, name),
                    said_by(items, name, |it| &it.group),
                ];
                ways.into_iter().find(|way| !way.is_empty())
            });
            found.flatten().collect()
        });
        let fields: Vec<Vec<Option<&str>>> = (sel.tests.iter())
            .map(|all| {
                let field = |t: &Test| {
                    own_text(&t.field).map_or_else(|| field_of(spec, items, &t.field), |_| None)
                };
                all.iter().map(field).collect()
            })
            .collect();
        let matches = |names: &Option<Vec<String>>, text: &Option<String>| {
            names.as_ref().is_none_or(|names| {
                text.as_ref()
                    .is_some_and(|text| names.iter().any(|n| wild(n, text)))
            })
        };
        let mut list: Vec<usize> = (0..items.len())
            .filter(|i| {
                let it = &items[*i];
                named.as_ref().is_none_or(|named| named.contains(i))
                    && matches(&sel.group, &it.group)
                    && (sel.tests.is_empty()
                        || (sel.tests.iter().zip(&fields)).any(|(all, fields)| {
                            all.iter()
                                .zip(fields)
                                .all(|(t, field)| holds(t, *field, it))
                        }))
            })
            .collect();
        if let Some(n) = sel.top.or(sel.bottom) {
            let by = match &sel.by {
                Some(by) => field_of(spec, items, by),
                None => spec.rank.as_deref(),
            };
            let value = |i: usize| by.and_then(|by| items[i].number(by));
            list.retain(|i| value(*i).is_some());
            list.sort_by(|p, q| {
                let (p, q) = (value(*p), value(*q));
                let order = if sel.top.is_some() {
                    q.partial_cmp(&p)
                } else {
                    p.partial_cmp(&q)
                };
                order.unwrap_or(std::cmp::Ordering::Equal)
            });
            list.truncate(n);
        }
        let mut hit = Hit::none(items.len());
        for i in list {
            hit.on[i] = true;
        }
        if let Some(not) = &sel.not {
            let no = self.pick(not, mark, spec, items);
            for (on, no) in hit.on.iter_mut().zip(no.on) {
                *on &= !no;
            }
        }
        hit
    }

    /// Marks by plain words: a mark word, else a group, a name, or any text field ("Healthy controls" on a bar
    /// chart), and "top 2" where nothing is called that.
    fn pick_words(
        &mut self,
        any: &[String],
        mark: &str,
        spec: &'static Spec,
        items: &[Item],
    ) -> Hit {
        let mut hit = Hit::none(items.len());
        for s in any {
            // A word that is both a mark word and a name in this figure is the name, and that is said once.
            if let Some(word) = self.adapter.type_of(s, &self.empty) {
                if !self.is_name(s) {
                    if word == mark {
                        hit = Hit::every(items.len());
                    }
                    continue;
                }
                if !self.clash.contains(s) {
                    self.clash.push(s.clone());
                }
            }
            let ways = [
                said_by(items, s, |it| &it.group),
                said_by(items, s, |it| &it.name),
                saying(items, s),
            ];
            let found = ways.into_iter().find(|way| !way.is_empty());
            if let (None, Some(ends)) = (&found, counted(s)) {
                let more = self.pick(&ends, mark, spec, items);
                for (on, also) in hit.on.iter_mut().zip(more.on) {
                    *on |= also;
                }
            }
            for i in found.into_iter().flatten() {
                hit.on[i] = true;
            }
        }
        hit
    }

    /// The names of the main marks a selector picks, where there are few enough to say.
    fn picked(&mut self, sel: &Marks) -> Option<Vec<String>> {
        let main = self.adapter.main.as_str();
        let spec = self.spec(main)?;
        let items = self.items(main);
        let hit = self.pick(sel, main, spec, &items);
        if !(1..=4).contains(&hit.count()) {
            return None;
        }
        let picked = items.iter().zip(&hit.on).filter(|(_, on)| **on);
        picked.map(|(it, _)| self.own_name(it)).collect()
    }

    /// One group's marks go by their own label: "5 mg", not "5 mg, IL-6".
    fn own_name(&self, it: &Item) -> Option<String> {
        match it.cell("category") {
            Some(Cell::Text(label)) if self.groups.len() == 1 => Some(label.clone()),
            _ => it.name.clone(),
        }
    }

    fn is_name(&mut self, word: &str) -> bool {
        let word = lower(word);
        self.groups.iter().any(|g| lower(g) == word)
            || self.walked().into_iter().any(|t| {
                self.items(t)
                    .iter()
                    .any(|it| it.name.as_deref().is_some_and(|name| lower(name) == word))
            })
    }

    fn ensure_all(&mut self) {
        for t in self.types().chain(PARTS).collect::<Vec<_>>() {
            self.ensure(t);
        }
    }

    /// The rules for one mark type, evaluated once, the first time a mark of that type is asked about.
    fn ensure(&mut self, mark: &str) {
        if !self.done.insert(mark.to_string()) {
            return;
        }
        let look = self.look;
        for (n, r) in look.rules.iter().enumerate() {
            self.ensure_rule(mark, n, r);
        }
    }

    /// The marks a rule picks of one type: None where it has nothing to do with the type, and Some(None)
    /// for the whole type, which the page draws without naming each mark.
    fn hit_of(
        &mut self,
        mark: &str,
        r: &Rule,
        typed: bool,
    ) -> Option<Option<(Hit, Rc<Vec<Item>>)>> {
        let spec = self.spec(mark);
        let has_items = spec.is_some_and(|s| !s.each.is_empty() || s.of.is_some() || s.single)
            || self.items.contains_key(mark);
        let borrowed = spec.and_then(|s| s.of.as_deref());
        if !has_items || (borrowed.is_some() && !typed) {
            return typed.then_some(None);
        }
        let items = self.items(mark);
        let fields = match borrowed {
            Some(of) => self.spec(of),
            None => spec,
        };
        static BARE: LazyLock<Spec> = LazyLock::new(Spec::default);
        let hit = self.pick(&r.marks, mark, fields.unwrap_or(&BARE), &items);
        Some(Some((hit, items)))
    }

    /// "only" keeps whole marks in color. One that finds some points of a line but no line would gray the
    /// other points and leave every line as it was, so it is said instead: rule `n` is recorded in
    /// `parts_only` and nothing is laid.
    fn only_finds_parts(
        &mut self,
        mark: &str,
        n: usize,
        r: &Rule,
        typed: bool,
        hit: &Option<(Hit, Rc<Vec<Item>>)>,
    ) -> bool {
        let main = self.adapter.main.as_str();
        let found =
            |hit: &Option<(Hit, Rc<Vec<Item>>)>| hit.as_ref().is_some_and(|(h, _)| h.count() > 0);
        if r.only
            && found(hit)
            && mark != main
            && self.spec(main).is_some_and(|s| !s.each.is_empty())
            && !self.deferred(main)
            && !typed
        {
            let main_typed = self.adapter.names_type(&r.marks, main, &self.empty);
            if !self
                .hit_of(main, r, main_typed)
                .is_some_and(|hit| found(&hit))
            {
                self.parts_only.entry(n).or_insert_with(|| mark.to_string());
                return true;
            }
        }
        false
    }

    fn ensure_rule(&mut self, mark: &str, n: usize, r: &Rule) {
        let spec = self.spec(mark);
        if (spec.is_none() && !PARTS.contains(&mark)) || self.adapter.idle(mark) {
            return;
        }
        let typed = self.adapter.names_type(&r.marks, mark, &self.empty);
        if spec.is_some_and(|s| s.aside) && !typed {
            return;
        }
        let Some(hit) = self.hit_of(mark, r, typed) else {
            return;
        };
        if self.only_finds_parts(mark, n, r, typed, &hit) {
            return;
        }
        // "only" is a rule for everything it does not name, and one that finds nothing grays nothing.
        let mut kept = None;
        let hit = match hit {
            Some((hit, items)) if r.only && hit.count() > 0 => {
                self.hits[n] += hit.count();
                let rest = Hit {
                    on: hit.on.iter().map(|on| !on).collect(),
                };
                kept = Some(hit);
                Some((rest, items))
            }
            hit => hit,
        };
        let size = hit.as_ref().map_or(1, |(hit, _)| hit.count());
        if size == 0 {
            return;
        }
        let mut set: Set = Vec::new();
        for (key, change) in &r.set {
            if let Some(key) = self.adapter.takes(mark, key) {
                super::put(&mut set, key, change.clone());
            }
        }
        if set.is_empty() {
            return;
        }
        self.hits[n] += size;
        let some = hit.as_ref().is_some_and(|(_, items)| {
            size < items.len() && spec.is_some_and(|s| !s.each.is_empty())
        });
        if some && self.adapter.color_by.as_deref() != Some("value") {
            for (key, change) in &mut set {
                if let (&mut "color", Change::Color(c)) = (key, change) {
                    if let Ink::Hue { apart, .. } = &mut c.ink {
                        *apart = true;
                    }
                }
            }
        }
        let laid = |on: Option<&Set>| laid_over(&set, on);
        let props = self.props.entry(mark.to_string()).or_default();
        let Some((hit, items)) = hit else {
            props.every = Some(laid(props.every.as_ref()));
            for own in props.each.values_mut() {
                *own = laid(Some(own));
            }
            return;
        };
        let hits = hit.on.iter().enumerate().filter(|(_, on)| **on);
        for (i, _) in hits.clone() {
            let next = laid(props.each.get(&i).or(props.every.as_ref()));
            props.each.insert(i, next);
        }
        // Names borrow their marks, so a rule for them says nothing about the groups those marks are in. The
        // few names a rule singles out are printed first, so that the change is seen.
        if mark == "name" {
            if size == items.len() {
                props.every = Some(laid(props.every.as_ref()));
            } else if size <= STYLE["marks"]["namesUpTo"].as_u64().unwrap_or(8) as usize {
                props.lift.extend(hits.map(|(i, _)| i));
            }
            return;
        }
        // A rule over whole groups changes their key entry, and with it the color the group is known by.
        let whole = whole_groups(&items, &hit);
        let known_by = mark == self.adapter.main || ["line", "area"].contains(&mark);
        for group in whole.iter().filter(|_| known_by) {
            let next = laid(self.group_props.get(*group).map(|(set, _)| set));
            self.group_props
                .insert((*group).to_string(), (next, mark.to_string()));
        }
        let stands_out = set.iter().any(|(k, c)| {
            ["color", "size", "shape", "ring"].contains(k)
                && !c.is_reset()
                && *c != Change::Flag(false)
        });
        if stands_out
            && (whole.is_empty() || r.marks.by_value())
            && spec.is_some_and(|s| !s.each.is_empty())
            && items.len() > 1
        {
            let front = kept.as_ref().unwrap_or(&hit);
            let front = front.on.iter().enumerate().filter(|(_, on)| **on);
            props.lift.extend(front.map(|(i, _)| i));
        }
    }

    /// Why a rule changed nothing, or None where only the page can tell.
    #[allow(clippy::too_many_lines)]
    fn not_applied(&mut self, r: &Rule) -> Option<String> {
        let what = r.called().unwrap_or_else(|| "the look".into());
        let adapter = self.adapter;
        if adapter.deferred {
            return None;
        }
        let types: Vec<&'static str> = self.types().collect();
        let reach: Vec<&str> = match &r.marks.mark {
            Some(mark) if !mark.is_empty() => mark.clone(),
            _ if r.marks.main => vec![&adapter.main],
            _ => types.clone(),
        };
        let aims: Vec<&str> = (aims(&r.marks).into_iter())
            .map(|t| adapter.type_in(t, &self.empty))
            .collect();
        // Parts a figure has only when its data was sent: error bars, raw points, the risk table.
        let empty: Vec<&str> = ["error", "raw", "risk"]
            .into_iter()
            .filter(|t| aims.contains(t) && self.items(t).is_empty())
            .collect();
        // A plot draws some kinds of marks and not others: a rule for one it lacks says what it draws.
        let open: Vec<&str> = (types.iter().copied())
            .filter(|t| self.spec(t).is_some_and(|s| s.open))
            .collect();
        let undrawn: Vec<&str> = (aims.iter().copied())
            .filter(|t| open.contains(t) && !adapter.idle(t) && self.items(t).is_empty())
            .collect();
        if !aims.is_empty() && undrawn.len() == aims.len() {
            let mut missing: Vec<String> = Vec::new();
            for t in undrawn.iter().map(|t| type_word(t)) {
                if !missing.contains(&t) {
                    missing.push(t);
                }
            }
            let drawn: Vec<String> = (open.iter().copied())
                .filter(|t| !self.items(t).is_empty())
                .map(type_word)
                .collect();
            let drawn = match drawn.is_empty() {
                true => String::new(),
                false => format!(" (it draws {})", and_list(&drawn, "and")),
            };
            return Some(format!(
                "{what}: this figure draws no {}{drawn}",
                and_list(&missing, "or")
            ));
        }
        let unknown = |t: &&str| {
            self.deferred(t)
                || self
                    .spec(t)
                    .and_then(|s| s.of.as_deref())
                    .is_some_and(|of| self.deferred(of))
        };
        let aimed = |test: &dyn Fn(&str) -> bool| !aims.is_empty() && aims.iter().all(|t| test(t));
        if aimed(&|t| adapter.idle(t) || empty.contains(&t)) {
            let why = super::W.idle.get(aims[0]).map_or("", String::as_str);
            return Some(format!("{what}: {why}"));
        }
        let takes = |t: &str| r.set.iter().any(|(key, _)| adapter.takes(t, key).is_some());
        let cannot = |t: &str| Some(cannot_take(&what, r, adapter, t));
        if aimed(&|t| self.spec(t).is_some()) && !aims.iter().any(|t| takes(t)) {
            return cannot(aims[0]);
        }
        if !reach.is_empty() && reach.iter().all(unknown) {
            return if reach.iter().any(|t| takes(t)) {
                None
            } else {
                cannot(reach[0])
            };
        }
        if adapter.engine.as_deref() == Some("mermaid") && self.walked().is_empty() {
            let note = adapter.note.as_deref();
            return Some(format!(
                "{what}: {}",
                note.unwrap_or("this figure styles only as a whole")
            ));
        }
        let words = r.marks.any.as_ref();
        let words = words.filter(|any| any.iter().all(|s| counted(s).is_none()));
        let named = words.or(r.marks.name.as_ref()).or(r.marks.group.as_ref());
        if let Some(named) = named {
            if let Some(why) = self.not_named(named) {
                return Some(format!("{what}: {why}"));
            }
        }
        // The mark type a test was meant for: the first that has every field it names.
        let tests = r.marks.tests.iter().flatten();
        let wants: Vec<&Test> = tests.filter(|t| own_text(&t.field).is_none()).collect();
        let mut meant = None;
        for ty in self.walked().into_iter().filter(|_| !wants.is_empty()) {
            let (spec, items) = (self.spec(ty), self.items(ty));
            let has = |w: &&Test| spec.is_some_and(|s| field_of(s, &items, &w.field).is_some());
            if wants.iter().all(has) {
                meant = Some(ty);
                break;
            }
        }
        let t: &str = r
            .marks
            .mark
            .as_ref()
            .and_then(|m| m.first().copied())
            .or(meant)
            .unwrap_or(&adapter.main);
        let spec = self.spec(t);
        if let Some(spec) = spec {
            let items = self.items(t);
            let why = test_missed(&r.marks, &wants, (t, spec), &items);
            if let Some(why) = why.or_else(|| unranked(&r.marks, (t, spec), &items)) {
                return Some(format!("{what}: {why}"));
            }
        }
        let here = |m: &&str| types.contains(m) || PARTS[..5].contains(m);
        let wrong_mark = r.marks.mark.as_ref().is_some_and(|m| !m.iter().any(here));
        if wrong_mark || !types.iter().any(|t| takes(t)) {
            return cannot(t);
        }
        Some(format!("{what}: no mark matches it"))
    }

    /// Names that nothing here has, with the names there are, nearest first.
    fn not_named(&mut self, named: &[String]) -> Option<String> {
        let mut seen = HashSet::new();
        let mut all: Vec<String> = Vec::new();
        let mut add = |name: &str| {
            if seen.insert(name.to_string()) {
                all.push(name.to_string());
            }
        };
        let groups = self.groups.clone();
        groups.iter().for_each(|g| add(g));
        for t in self.walked() {
            let items = self.items(t);
            let names = items.iter().filter_map(|it| self.own_name(it));
            names
                .filter(|name| !name.is_empty())
                .for_each(|name| add(&name));
        }
        let found = named
            .iter()
            .any(|q| mark_type_of(q).is_some() || all.iter().any(|x| wild(q, x)));
        if found {
            return None;
        }
        let queries: Vec<String> = named.iter().map(|q| lower(q).replace('*', "")).collect();
        let head = |name: &str| {
            let name = lower(name);
            let shared = |q: &String| {
                let (a, b) = (name.encode_utf16(), q.encode_utf16());
                a.zip(b).take_while(|(x, y)| x == y).count()
            };
            queries.iter().map(shared).max().unwrap_or(0)
        };
        let mut near: Vec<(&String, usize)> = all
            .iter()
            .map(|name| (name, head(name)))
            .filter(|(_, k)| *k >= 2)
            .collect();
        near.sort_by_key(|(_, k)| std::cmp::Reverse(*k));
        let mut first: Vec<String> = Vec::new();
        let near = near.into_iter().map(|(name, _)| name).take(4);
        for name in near.chain(&groups).chain(&all) {
            if first.len() < 6 && !first.contains(name) {
                first.push(name.clone());
            }
        }
        let names = if all.is_empty() {
            "(this figure names no marks)".to_string()
        } else {
            let more = if all.len() > 6 {
                format!(" and {} more", all.len() - 6)
            } else {
                String::new()
            };
            format!("(names include {}{more})", quoted(&first).join(", "))
        };
        let asked = quoted(&named[..named.len().min(3)]).join(" or ");
        Some(format!("nothing is named {asked} here {names}"))
    }

    /// The rules that changed nothing, with why.
    pub fn unmatched(&mut self) -> Vec<(Origin, String)> {
        self.ensure_all();
        let look = self.look;
        let mut out = Vec::new();
        for (n, r) in look.rules.iter().enumerate() {
            if self.hits[n] == 0 {
                if let Some(part) = self.parts_only.get(&n) {
                    let what = r.called().unwrap_or_else(|| "the look".into());
                    let main = &self.adapter.main;
                    let some = quoted(&self.groups[..self.groups.len().min(2)]).join(", ");
                    let say = format!(
                        "{what}: this picks {part} marks, not whole {main}s; name the {main}s to keep in color, such as {{\"only\": [{some}]}}"
                    );
                    out.push((r.from, say));
                    continue;
                }
                if let Some(say) = self.not_applied(r) {
                    out.push((r.from, say));
                }
            }
        }
        out
    }

    /// What was done but moved: a color lifted to where it reads, a word read as a name.
    pub fn noted(&mut self) -> Vec<String> {
        self.ensure_all();
        let mut out = std::mem::take(&mut self.lifted);
        for word in &self.clash {
            if let Some(mark) = mark_type_of(word) {
                super::once(
                    &mut out,
                    format!(
                        "{} is both a mark word and a name here, so the name was used; {{\"mark\": \"{mark}\"}} means every {mark}",
                        quote(word)
                    ),
                );
            }
        }
        out
    }

    // ---- Colors.

    /// A color word becomes the palette's own color of that hue and lightness when it has one, else that
    /// hue made at the word's own lightness, moved to where it reads on this ground.
    fn tuned(&self, hue: f64, shade: f64, light: Option<f64>, own: Option<f64>) -> String {
        let series = &self.env.series;
        let mean = || {
            let sum: f64 = series.iter().map(|c| color::lch(c)[0]).sum();
            sum / series.len() as f64
        };
        let want = light.unwrap_or_else(mean);
        let target = if self.env.mode == "light" {
            want.min(0.66)
        } else {
            clamp(want + 0.12, [0.62, 0.86])
        };
        let mut base: Option<String> = None;
        let mut gap = 99.0;
        let sides = [self.env.named("up"), self.env.named("down")];
        for c in series.iter().map(String::as_str).chain(sides) {
            let [l, chroma, h] = color::lch(c);
            let d = color::hue_gap(h, hue);
            let alike = own.is_none_or(|own| (chroma - own).abs() <= 0.03);
            if chroma > 0.06 && d < gap && (l - target).abs() <= 0.12 && alike {
                gap = d;
                base = Some(c.to_string());
            }
        }
        let mut made = match base {
            Some(base) if gap <= 16.0 => base,
            _ => color::from_lch(target, own.unwrap_or(0.13), hue),
        };
        if shade != 0.0 {
            let [l, chroma, h] = color::lch(&made);
            let chroma = if shade > 0.0 {
                chroma * (1.0 - shade * 2.0).max(0.35)
            } else {
                chroma
            };
            made = color::from_lch(clamp(l + shade, [0.08, 0.96]), chroma, h);
        }
        color::reach(&made, self.env.named("ground"), 3.0)
    }

    fn role_color(&self, role: &str) -> String {
        if let Some(n) = role.strip_prefix("series:") {
            let n: usize = n.parse().unwrap_or(0);
            return self.env.series[n % self.env.series.len()].clone();
        }
        // The app's tones are for parts of the page; on a figure each is its own plain color.
        let word = match role {
            "accent" | "info" => "blue",
            "success" => "green",
            "warning" => "amber",
            _ => return self.env.named(role).to_string(),
        };
        let hue = W.hues.get(word).copied().unwrap_or(0.0);
        self.tuned(hue, 0.0, W.hue_light.get(word).copied(), None)
    }

    /// A color as it is drawn in this mode. An exact color is kept except where it would vanish: under 3:1, or
    /// on the light ground under 1.6:1 for a filled mark, whose darker edge carries it there (on the dark ground
    /// the edge is the darker side, so the fill stands alone). Then it is moved until it does read, at 3:1 and
    /// in its own hue, and that is said. A bar is drawn a step nearer the ground than its color, so it is the
    /// drawn color that is measured. `mark` is the mark's type, "line" for a line or text of any kind, and empty
    /// for a fill of none.
    fn paint(&mut self, c: &Color, current: Option<&str>, mark: &str) -> Option<String> {
        self.paint_own(c, current, mark, false)
    }

    /// `picked` is a color chosen for this very mode.
    fn paint_own(
        &mut self,
        c: &Color,
        current: Option<&str>,
        mark: &str,
        picked: bool,
    ) -> Option<String> {
        let mode = self.env.mode;
        let ground = self.env.named("ground").to_string();
        let fill = if THIN.contains(&mark) { 3.0 } else { 1.6 };
        match &c.ink {
            Ink::Pair(light, dark) => {
                let own = if mode == "light" { light } else { dark };
                self.paint_own(own, current, mark, light.said != dark.said)
            }
            Ink::Nothing => Some("none".into()),
            Ink::Reset => current.map(str::to_string),
            Ink::Exact(hex) => {
                let share = body_share(mark, mode);
                let seen = |hex: &str| {
                    let body = color::mix(&ground, hex, share);
                    color::contrast(if share < 1.0 { &body } else { hex }, &ground)
                };
                let need = if mode == "dark" { 3.0 } else { fill };
                if seen(hex) >= need {
                    return Some(hex.clone());
                }
                if picked {
                    // It is the person's: it stays, and what it is like there is said.
                    super::once(
                        &mut self.lifted,
                        format!("{} is hard to see on the {mode} ground", c.said),
                    );
                    return Some(hex.clone());
                }
                let mut moved = color::reach(hex, &ground, 3.0);
                let mut want = 3.1;
                while seen(&moved) < 3.0 && want < 6.0 {
                    moved = color::reach(hex, &ground, want);
                    want += 0.1;
                }
                super::once(
                    &mut self.lifted,
                    format!(
                        "{} would be hard to see on the {mode} ground, so {mode} mode draws it {moved} (give {{\"light\": ..., \"dark\": ...}} to choose)",
                        c.said
                    ),
                );
                Some(moved)
            }
            Ink::Role(role, shade) => {
                let mut drawn = self.role_color(role);
                if *shade != 0.0 {
                    let [l, chroma, h] = color::lch(&drawn);
                    let shaded = color::from_lch(clamp(l + shade, [0.08, 0.96]), chroma, h);
                    drawn = color::reach(&shaded, &ground, 3.0);
                }
                let quiet = role == "other" || role == "muted";
                if quiet || color::contrast(&drawn, &ground) >= fill {
                    return Some(drawn);
                }
                // "white" is the ground's own color: on the light ground it would vanish.
                let moved = color::reach(&drawn, &ground, 3.0);
                super::once(
                    &mut self.lifted,
                    format!(
                        "{} is the {mode} ground's own color, so {mode} mode draws it {moved}",
                        c.said
                    ),
                );
                Some(moved)
            }
            Ink::Hue {
                hue,
                light,
                chroma,
                shade,
                ..
            } => {
                let own = self.tuned(*hue, *shade, *light, *chroma);
                let apart = matches!(c.ink, Ink::Hue { apart: true, .. });
                Some(if apart {
                    self.stand_out(own, *light, &c.said, current)
                } else {
                    own
                })
            }
            Ink::Shade(shade) => {
                let current = current?;
                if current == "none" {
                    return Some("none".into());
                }
                let [l, chroma, h] = color::lch(current);
                let shaded = color::from_lch(clamp(l + shade, [0.08, 0.96]), chroma, h);
                Some(color::reach(&shaded, &ground, 3.0))
            }
        }
    }

    /// A word given to some of the marks must not land on the color the others have ("navy" on a dark page is
    /// the blue a group already has): it then steps toward the word's own lightness, or away from the ground.
    /// The same word gets the same answer everywhere.
    fn stand_out(
        &mut self,
        own: String,
        light: Option<f64>,
        said: &str,
        current: Option<&str>,
    ) -> String {
        let word = lower(said);
        if let Some((_, color)) = self.stood.iter().find(|(known, _)| *known == word) {
            return color.clone();
        }
        let ground = self.env.named("ground");
        let others: Vec<&str> = if self.dressed && !self.groups.is_empty() {
            let others = self.drawn.values();
            let others = others.filter(|(_, by)| by.as_deref() != Some(word.as_str()));
            others.map(|(color, _)| color.as_str()).collect()
        } else {
            current.into_iter().collect()
        };
        let stood = self.stood.iter().map(|(_, color)| color.as_str());
        let taken: Vec<&str> = others
            .into_iter()
            .chain(stood)
            .filter(|c| re!(r"(?i)^#[0-9a-f]{6}$").is_match(c))
            .collect();
        let free = |c: &String| {
            color::contrast(c, ground) >= 3.0 && !taken.iter().any(|t| color::alike(t, c))
        };
        let [l, chroma, hue] = color::lch(&own);
        let toward = match light.map(|light| light - l) {
            Some(gap) if gap.abs() > 0.12 => gap.signum(),
            _ if self.env.mode == "light" => -1.0,
            _ => 1.0,
        };
        let steps = [toward, -toward]
            .into_iter()
            .flat_map(|to| [0.16, 0.24].map(|by| l + to * by))
            .map(|l| color::from_lch(clamp(l, [0.08, 0.96]), chroma, hue));
        let drawn = std::iter::once(own.clone())
            .chain(steps)
            .find(free)
            .unwrap_or(own);
        self.stood.push((word, drawn.clone()));
        drawn
    }

    /// Grays from the ink to a middle gray that still reads, dark and light in turn, so neighbors differ.
    fn grays(&self, n: usize) -> Vec<String> {
        let (ink, ground) = (self.env.named("ink"), self.env.named("ground"));
        let most = if self.env.mode == "light" { 0.6 } else { 0.5 };
        let steps: Vec<String> = (0..n)
            .map(|i| {
                let t = if n == 1 {
                    0.0
                } else {
                    i as f64 / (n - 1) as f64 * most
                };
                color::reach(&color::mix(ink, ground, t), ground, 3.0)
            })
            .collect();
        let mut order = Vec::with_capacity(n);
        let (mut a, mut b) = (0, n);
        while a < b {
            b -= 1;
            order.push(steps[a].clone());
            if b > a {
                order.push(steps[b].clone());
            }
            a += 1;
        }
        order
    }

    fn ramp(stops: &[String], t: f64) -> String {
        let x = t.clamp(0.0, 1.0) * (stops.len() - 1) as f64;
        let k = (x.floor() as usize).min(stops.len() - 2);
        color::mix(&stops[k], &stops[k + 1], x - k as f64)
    }

    /// The color of each group, with the palette laid over the defaults and a rule on a whole group over both.
    pub fn colors(&mut self, names: Vec<String>) -> Vec<String> {
        let base = self.env.default_colors(&names);
        let preset = self.look.presets().filter_map(|p| p.palette.clone()).last();
        let palette = self.look.palette.clone().or(preset.map(Palette::Name));
        let out = match &palette {
            None => base,
            Some(palette) => self.painted(palette, &names, base),
        };
        self.ensure_all();
        self.stood.clear();
        self.dressed = true;
        for (name, c) in names.iter().zip(&out) {
            let own = self.group_color(name).map(|(own, _)| own);
            let apart = own
                .as_ref()
                .is_some_and(|c| matches!(c.ink, Ink::Hue { apart: true, .. }));
            self.drawn.remove(name);
            if !apart && self.group_set.contains(name) {
                let drawn = self.group_paint(name, c.clone());
                let by = own.map(|c| lower(&c.said));
                self.drawn.insert(name.clone(), (drawn, by));
            }
        }
        names
            .iter()
            .zip(out)
            .map(|(name, c)| self.group_paint(name, c))
            .collect()
    }

    /// The color a rule gave the whole of a group, and the type of its marks.
    fn group_color(&self, name: &str) -> Option<(Color, String)> {
        let (set, mark) = self.group_props.get(name)?;
        match get_change(set, "color")? {
            Change::Color(own) => Some((own.clone(), mark.clone())),
            _ => None,
        }
    }

    fn group_paint(&mut self, name: &str, c: String) -> String {
        let Some((own, mark)) = self.group_color(name) else {
            return c;
        };
        self.paint(&own, Some(&c), &mark).unwrap_or(c)
    }

    /// The groups a palette names in its colors, and a line for each name that is no group here.
    fn painted_by_name(
        &mut self,
        map: &[(String, Color)],
        names: &[String],
        base: Vec<String>,
        filled: &str,
    ) -> Vec<String> {
        let mut out = Vec::with_capacity(names.len());
        for (name, base) in names.iter().zip(base) {
            let own = map
                .iter()
                .find(|(g, _)| g == name)
                .or_else(|| map.iter().find(|(g, _)| lower(g) == lower(name)));
            out.push(match own {
                Some((_, c)) => self.paint(c, Some(&base), filled).unwrap_or(base),
                None => base,
            });
        }
        let ends = [
            "low", "high", "negative", "positive", "zero", "below", "above",
        ];
        for (g, _) in map {
            let word = lower(g);
            if !ends.contains(&word.as_str())
                && !names.iter().any(|n| lower(n) == word)
                && names.iter().any(|n| !n.is_empty())
            {
                let groups = quoted(&names[..names.len().min(6)]).join(", ");
                super::once(
                    &mut self.said,
                    format!(
                        "palette names {}, which is not a group here (groups: {groups})",
                        quote(g)
                    ),
                );
                if !self.strays.contains(g) {
                    self.strays.push(g.clone());
                }
            }
        }
        out
    }

    fn painted(&mut self, palette: &Palette, names: &[String], base: Vec<String>) -> Vec<String> {
        let other = self.env.named("other").to_string();
        let ground = self.env.named("ground").to_string();
        // A palette's color is kept on a line as on a fill.
        let main = self.adapter.main.as_str();
        let filled = if THIN.contains(&main) { "" } else { main };
        match palette {
            Palette::Map(map) => self.painted_by_name(map, names, base, filled),
            Palette::List(list) => {
                let mut next = 0;
                let mut seen: Vec<(String, String)> = Vec::new();
                let mut out = Vec::with_capacity(base.len());
                for base in base {
                    if base == other {
                        out.push(base);
                        continue;
                    }
                    next += 1;
                    let c = &list[(next - 1) % list.len()];
                    let drawn = self.paint(c, Some(&base), filled).unwrap_or(base);
                    // Two words that land on one color ("terracotta" and "clay") are named, so the receipt can say so.
                    let word = lower(&c.said);
                    let same = seen.iter().find(|(color, w)| *color == drawn && *w != word);
                    if let Some((_, first)) = same.filter(|_| self.one_color.is_none()) {
                        self.one_color = Some((first.clone(), word.clone()));
                    }
                    seen.push((drawn.clone(), word));
                    out.push(drawn);
                }
                out
            }
            Palette::Name(name) => {
                let Some(def) =
                    get(&W.palettes, name).filter(|d| d.from.as_deref() != Some("style"))
                else {
                    return base;
                };
                let quick = def.from.as_deref() == Some("quick");
                let quick_series: Vec<String> = STYLE["quick"][name.as_str()]["modes"]
                    [self.env.mode]["series"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c.as_str().map(str::to_string))
                    .filter(|_| quick)
                    .collect();
                let fallback = def.fallback.as_ref().and_then(|f| get(&W.palettes, f));
                let count = base.iter().filter(|c| **c != other).count();
                let last = names.len().saturating_sub(1);
                let mut next = 0;
                base.into_iter()
                    .map(|base| {
                        if base == other {
                            return base;
                        }
                        let at = next;
                        next += 1;
                        let pick = |list: &[String]| list[at % list.len()].clone();
                        if !quick_series.is_empty() {
                            pick(&quick_series)
                        } else if let Some(fallback) = fallback.filter(|_| quick) {
                            color::reach(&pick(&fallback.colors), &ground, 3.0)
                        } else if def.grey {
                            self.grays(count)[at].clone()
                        } else if def.exact {
                            let hex = pick(&def.colors);
                            let c = Color {
                                said: format!("{name}'s {hex}"),
                                ink: Ink::Exact(hex),
                            };
                            self.paint(&c, Some(&base), filled).unwrap_or(base)
                        } else if !def.colors.is_empty() {
                            color::reach(&pick(&def.colors), &ground, 3.0)
                        } else if def.ramp.len() > 1 {
                            let t = if last == 0 {
                                0.5
                            } else {
                                at as f64 / last as f64
                            };
                            Self::ramp(&def.ramp, t)
                        } else {
                            base
                        }
                    })
                    .collect()
            }
        }
    }

    // ---- One mark's style.

    /// What a mark looks like, laid over what the drawing would use with no look. `i` is the mark's place,
    /// or None for a part of the frame (the title, an axis).
    pub fn style(
        &mut self,
        mark: &str,
        i: Option<usize>,
        base: &Map<String, Value>,
    ) -> Map<String, Value> {
        self.ensure(mark);
        let mut out = base.clone();
        let size = |map: &Map<String, Value>, key: &str| map.get(key).and_then(Value::as_f64);
        let is_point = mark == "point" || mark == "node";
        let thin = THIN.contains(&mark);
        let walked = self.spec(mark).is_some_and(|s| !s.each.is_empty());
        if let (true, true, Some(i)) = (self.shapes, walked, i) {
            let items = self.items(mark);
            let group = items.get(i).and_then(|it| it.group.as_deref());
            if let Some(k) = group.and_then(|g| self.groups.iter().position(|known| known == g)) {
                if is_point {
                    out.insert("shape".into(), SHAPES[k % SHAPES.len()].into());
                }
                let dash = DASHES[k % DASHES.len()];
                if mark == "line" && !dash.is_empty() {
                    out.insert("dash".into(), dash.into());
                }
            }
        }
        if let Some(px) = size(&out, "size").filter(|_| self.marks != 1.0 && is_point) {
            let px = clamp(px * self.marks, W.limits.point_diameter);
            out.insert("size".into(), js::number(px));
        }
        if let Some(px) = size(&out, "width").filter(|_| self.lines != 1.0 && thin) {
            let px = clamp(px * self.lines, W.limits.line_width);
            out.insert("width".into(), js::number(px));
        }
        let props = self.props.get(mark);
        let own = i.and_then(|i| props.and_then(|p| p.each.get(&i)));
        let set = own.or(props.and_then(|p| p.every.as_ref())).cloned();
        let set = set.unwrap_or_default();
        let lift = i.is_some_and(|i| props.is_some_and(|p| p.lift.contains(&i)));
        self.color_on(mark, &set, &mut out);
        self.size_on(mark, &set, &mut out, size(base, "size"));
        if let Some(Change::Amount(width)) = get_change(&set, "width") {
            let px = width.on(size(&out, "width").unwrap_or(1.0), W.limits.line_width);
            out.insert("width".into(), js::number(px));
        }
        if let Some(Change::Amount(opacity)) = get_change(&set, "opacity") {
            let before = size(&out, "opacity").unwrap_or(1.0);
            let after = opacity
                .abs
                .or(opacity.mul.map(|mul| before * mul))
                .unwrap_or(before);
            out.insert("opacity".into(), js::number(clamp(after, W.limits.opacity)));
            if opacity.mul.is_some_and(|mul| mul > 1.0) && before >= 1.0 {
                super::once(
                    &mut self.said,
                    format!("{mark} marks are already fully opaque"),
                );
            }
        }
        for key in ["shape", "hollow", "dash", "label", "hidden", "order"] {
            if let Some(change) = get_change(&set, key) {
                out.insert(key.into(), change.written(key));
            }
        }
        match get_change(&set, "ring") {
            Some(Change::Flag(true)) => {
                out.insert("ring".into(), self.env.named("ink").into());
            }
            Some(Change::Color(c)) => {
                let ink = self.env.named("ink").to_string();
                if let Some(ring) = self.paint(c, Some(&ink), "line") {
                    out.insert("ring".into(), ring.into());
                }
            }
            _ => {}
        }
        let back = out.get("order").and_then(Value::as_str) == Some("back");
        let hidden = out.get("hidden").is_some_and(js::truthy);
        if lift && !back && !hidden {
            out.insert("lift".into(), true.into());
        }
        out
    }

    fn color_on(&mut self, mark: &str, set: &Set, out: &mut Map<String, Value>) {
        let current = |out: &Map<String, Value>, key: &str| {
            out.get(key).and_then(Value::as_str).map(str::to_string)
        };
        if let Some(Change::Color(c)) = get_change(set, "color") {
            if self.adapter.tone {
                match tone_of(c) {
                    Some(tone) => {
                        out.insert("tone".into(), tone.into());
                    }
                    None => super::once(
                        &mut self.said,
                        format!(
                            "{} is not one of the app's colors, so the text keeps its own; say muted, accent, info, success or warning",
                            quote(&c.said)
                        ),
                    ),
                }
            } else if let Some(hex) = self.paint(c, current(out, "color").as_deref(), mark) {
                out.insert("color".into(), hex.into());
            }
        }
        if let Some(Change::Color(c)) = get_change(set, "edge") {
            let now = current(out, "edge").unwrap_or_else(|| self.env.named("ink").to_string());
            if let Some(hex) = self.paint(c, Some(&now), "line") {
                out.insert("edge".into(), hex.into());
            }
        }
    }

    fn size_on(
        &mut self,
        mark: &str,
        set: &Set,
        out: &mut Map<String, Value>,
        natural: Option<f64>,
    ) {
        let Some(Change::Amount(asked)) = get_change(set, "size") else {
            return;
        };
        let limits = &W.limits;
        let range = match mark {
            "name" | "title" | "axis" | "tick" | "key" | "caption" | "word" | "risk" => limits.text,
            "bar" => [0.05, 3.0],
            _ => limits.point_diameter,
        };
        if let Some(now) = out.get("size").and_then(Value::as_f64) {
            let mut px = asked.on(now, range);
            // A point made larger grows by a step the eye catches among many.
            if let (true, Some(natural), Some(mul)) = (
                ["point", "node", "censor", "raw"].contains(&mark),
                natural,
                asked.mul.filter(|mul| *mul > 1.0),
            ) {
                let step = 6.0 * (mul.min(limits.multiplier[1]) - 1.0);
                px = clamp(px.max(natural * self.marks + step), range);
            }
            out.insert("size".into(), js::number(px));
            if let Some(abs) = asked.abs.filter(|abs| *abs != px) {
                let text = js::number_text;
                super::once(
                    &mut self.said,
                    format!(
                        "{mark} size {} px is outside {} to {} px, so {} px is used",
                        text(abs),
                        text(range[0]),
                        text(range[1]),
                        text(px)
                    ),
                );
            }
        }
        if let Some(mul) = asked.mul {
            let held = clamp(mul, limits.multiplier);
            if held != mul {
                super::once(
                    &mut self.said,
                    format!(
                        "size {} is more than the layer allows, so x{} is used",
                        js::text(&asked.written()),
                        js::number_text(held)
                    ),
                );
            }
        }
    }

    /// Paint every mark of a type once, for what painting says.
    pub fn style_every(&mut self, mark: &str) {
        let first = self.env.series.first().cloned().unwrap_or_default();
        let base = Map::from_iter([
            ("color".to_string(), Value::from(first)),
            ("size".to_string(), Value::from(6)),
            ("width".to_string(), Value::from(1)),
        ]);
        for i in 0..self.items(mark).len() {
            self.style(mark, Some(i), &base);
        }
    }

    pub fn style_part(&mut self, part: &str) {
        let base = Map::from_iter([
            ("color".to_string(), Value::from(self.env.named("ink"))),
            ("size".to_string(), Value::from(14)),
            ("width".to_string(), Value::from(1)),
        ]);
        self.style(part, None, &base);
    }

    /// Whether every mark of a type the figure has is hidden, so none of it is drawn.
    pub fn hides_all(&mut self, mark: &str) -> bool {
        let count = self.items(mark).len();
        count > 0 && self.hidden(mark) == count
    }

    /// How many marks of a type are hidden.
    pub fn hidden(&mut self, mark: &str) -> usize {
        let base = Map::new();
        (0..self.items(mark).len())
            .filter(|i| {
                let style = self.style(mark, Some(*i), &base);
                style.get("hidden").is_some_and(js::truthy)
            })
            .count()
    }

    /// True red with true green, and only where the look brought colors in. The style's own colors never
    /// count: its blue and terracotta were chosen to be told apart, and its terracotta sits near red's hue.
    pub fn red_with_green(&mut self, group_colors: &[String]) -> bool {
        self.ensure_all();
        let look = self.look;
        let ruled: Vec<&Color> = look
            .rules
            .iter()
            .zip(&self.hits)
            .filter(|(r, hits)| **hits > 0 && !r.only)
            .filter_map(|(r, _)| match get_change(&r.set, "color") {
                Some(Change::Color(c)) if c.ink != Ink::Reset => Some(c),
                _ => None,
            })
            .collect();
        let recolored = look.palette.is_some()
            || !ruled.is_empty()
            || look.presets().any(|p| p.palette.is_some());
        if !recolored {
            return false;
        }
        let ink = self.env.named("ink").to_string();
        let mut in_play: Vec<String> = if self.adapter.color_by.as_deref() == Some("value") {
            ["negative", "positive"]
                .map(|role| self.env.named(role).to_string())
                .to_vec()
        } else {
            group_colors.to_vec()
        };
        for c in ruled {
            in_play.extend(self.paint(c, Some(&ink), "point"));
        }
        let sides = ["negative", "positive", "up", "down"].map(|role| self.env.named(role));
        let house: Vec<String> = self
            .env
            .series
            .iter()
            .map(String::as_str)
            .chain(sides)
            .map(str::to_uppercase)
            .collect();
        let near = |hue: f64, width: f64| {
            in_play.iter().any(|c| {
                re!(r"(?i)^#[0-9a-f]{6}$").is_match(c) && !house.contains(&c.to_uppercase()) && {
                    let [_, chroma, h] = color::lch(c);
                    chroma > 0.08 && color::hue_gap(h, hue) < width
                }
            })
        };
        near(27.0, 14.0) && near(145.0, 25.0)
    }
}

fn get_change<'s>(set: &'s Set, key: &str) -> Option<&'s Change> {
    set.iter().find(|(k, _)| *k == key).map(|(_, c)| c)
}

/// Parts of the page take the app's tones, never a color of their own.
fn tone_of(c: &Color) -> Option<&'static str> {
    match &c.ink {
        Ink::Role(role, _) => match role.as_str() {
            "other" | "muted" => Some("muted"),
            "accent" => Some("accent"),
            "info" => Some("info"),
            "success" => Some("success"),
            "warning" => Some("warning"),
            _ => None,
        },
        Ink::Hue { hue, .. } => Some(match *hue {
            h if (200.0..300.0).contains(&h) => "info",
            h if (100.0..200.0).contains(&h) => "success",
            h if (40.0..100.0).contains(&h) => "warning",
            _ => "accent",
        }),
        _ => None,
    }
}

/// A kind's marks with their fields, then the parts of it that have none.
fn marks_of(adapter: &Adapter) -> String {
    let field = |(name, d): &(String, Field)| match &d.label {
        Some(label) => format!("{name} = {label}"),
        None => name.clone(),
    };
    let marks: Vec<String> = adapter
        .marks
        .iter()
        .filter(|(_, spec)| !spec.each.is_empty() && !spec.aside)
        .map(|(mark, spec)| {
            let mut out = mark.clone();
            if *mark == adapter.main {
                out.push_str(" (main)");
            }
            if spec.group.is_some() {
                out.push_str(", by group");
            }
            if let Some(rank) = &spec.rank {
                let label = get(&spec.fields, rank).and_then(|d| d.label.as_ref());
                out.push_str(&format!(", ranked by {}", label.unwrap_or(rank)));
            }
            if spec.open {
                out.push_str("; fields the columns of its data");
            } else if !spec.fields.is_empty() {
                let fields: Vec<String> = spec.fields.iter().map(field).collect();
                out.push_str(&format!("; fields {}", fields.join(", ")));
            }
            out
        })
        .collect();
    let marks = if marks.is_empty() {
        "what the script declares with look.use".to_string()
    } else {
        marks.join(". ")
    };
    let parts: Vec<&str> = adapter
        .marks
        .iter()
        .filter(|(_, spec)| spec.each.is_empty() || spec.aside)
        .map(|(mark, _)| mark.as_str())
        .collect();
    let also = if parts.is_empty() {
        String::new()
    } else {
        format!(". Also {}", parts.join(", "))
    };
    marks + &also
}

/// The long reference `describe_figure` returns for a kind: its marks and fields, then the shared words.
pub fn reference(kind: &str) -> String {
    let adapter = adapter(kind);
    let marks = marks_of(adapter);
    let without: Vec<&str> = ["height", "palette", "legend", "grid", "labels", "shapes"]
        .into_iter()
        .filter(|key| adapter.idle(key))
        .collect();
    let without = if without.is_empty() {
        String::new()
    } else {
        format!(" Not in this kind: {}.", without.join(", "))
    };
    let less: Vec<String> = (adapter.marks.iter())
        .filter(|(_, spec)| spec.can.is_some())
        .map(|(mark, _)| {
            let mut can = adapter.can(mark).unwrap_or_default();
            can.retain(|key| *key != "key");
            format!("{mark}: {}", can.join(", "))
        })
        .collect();
    let less = if less.is_empty() {
        String::new()
    } else {
        format!(" Only some of these: {}.", less.join("; "))
    };
    let on_lines = if adapter.direct_key == Some(true) {
        ""
    } else {
        " (marks only where lines end in names)"
    };
    let axes = if adapter.axes.is_some() {
        AXES
    } else {
        "This kind has no x or y axis."
    };
    let test = if adapter.axes.is_some() {
        "y > 2 and |x| > 1"
    } else {
        "value > 2"
    };
    let gap = if adapter.main == "bar" { GAP } else { "" };
    let bars = if adapter.turns.is_some() { BARS } else { "" };
    [
        format!("Look for {kind}. Send only what differs; the rest stays the default."),
        format!("Marks: {marks}, title, axis, tick, key, caption."),
        SIZES.into(),
        palette_line(on_lines, &without),
        axes.into(),
        rules_line(),
        ONLY.into(),
        marks_line(test, r#""points", "lines", "names", "title""#),
        rule_line(&format!("{gap}{bars}{less}")),
        COLORS.into(),
        NOT_LOOK.into(),
        custom_line(
            "this kind lacks",
            "describe_figure with source: true gives this drawing",
        ),
    ]
    .join("\n")
}

/// The mark words the answer for any kind names; each reads as a mark type (a test holds it).
pub(super) const ANY_MARK_WORDS: [&str; 11] = [
    "points",
    "lines",
    "bars",
    "boxes",
    "names",
    "error bars",
    "raw points",
    "title",
    "axis",
    "key",
    "caption",
];

/// The answer `describe_figure` gives for a look with no kind: every setting a look takes and what it does, its
/// values read from look-words.json.
pub fn reference_any() -> String {
    let words: Vec<String> = ANY_MARK_WORDS.iter().map(|w| format!("\"{w}\"")).collect();
    [
        "A look, for any kind. Send only what differs. Ask again with a `kind` for its marks and fields.".into(),
        SIZES.into(),
        format!(
            "palette: {}; a list [\"navy\", \"gold\"]; or {{\"Treated\": \"#18A0FB\"}}. legend: {}. grid: true or false. labels: {} or a number. shapes: true (a shape per group). font: {} and more. preset: {}.",
            super::names(&W.palettes),
            W.legend.join(", "),
            W.labels.join(", "),
            [0, 3].map(|k| W.fonts[k].as_str()).join(", "),
            super::names(&W.presets)
        ),
        format!("Where a kind has them: {AXES}{GAP}{BARS}"),
        rules_line(),
        ONLY.into(),
        "reset: true takes a stored look back to the default; a list [\"palette\"] takes back only those.".into(),
        format!("marks: a name, a group, a mark word ({}), a list, or {{\"top\": 10, \"group\": [...], \"where\": \"value > 2\"}}.", words.join(", ")),
        r#"A mark word is also a setting: {"error bars": false}, {"points": "terracotta"}, {"caption": {"size": "smaller"}}."#.into(),
        format!(
            "In a rule: {}. shape: {}. dash: {}. order: front or back. label: true, false or text. \"default\" takes a setting back.",
            W.keys.set.join(", "),
            W.shapes.join(", "),
            super::names(&W.dashes)
        ),
        "Colors: a word (green, navy, \"slightly lighter\") takes the palette's own color; #18A0FB or a CSS name is kept; \"other\" is the quiet gray.".into(),
    ]
    .join("\n")
}

const SIZES: &str = "text, width, height: 12, \"8pt\", \"85mm\", \"x1.2\" or \"120%\" of the default, \"+2\", \"larger\" or \"a bit smaller\" than now; width also \"half\"; height also \"4:3\", \"square\".";
const AXES: &str = "x, y: {title, min, max, log, reverse, ticks}.";
const GAP: &str = " gap: the space between bars (\"larger\", \"none\").";
const BARS: &str = " bars: upright or sideways.";
const ONLY: &str =
    "only: what keeps its color, the rest turn gray: \"TP53\", a list or {\"top\": 2}.";
const COLORS: &str = "Colors: a word (green, light blue, navy, \"slightly lighter\") takes the palette's own color; #18A0FB, a CSS name or \"UCSF navy\" is kept, and moved only where it would be hard to see; {\"light\": ..., \"dark\": ...} is always kept; \"other\" is the quiet gray.";
const NOT_LOOK: &str = "Not look: a cut-off or overlapping figure is a fault, say so; dropped points, another kind or new groups change the data; a file or dpi is an export.";

fn palette_line(on_lines: &str, without: &str) -> String {
    format!(
        "palette: {}; or a list [\"navy\", \"gold\"]; or {{\"Treated\": \"#18A0FB\"}}. legend: {}{on_lines}. grid: true or false. labels: {} or a number. shapes: true (a shape per group, a dash per line). font: {} and more. preset: {}.{without}",
        super::names(&W.palettes),
        W.legend.join(", "),
        W.labels.join(", "),
        [0, 3].map(|k| W.fonts[k].as_str()).join(", "),
        super::names(&W.presets)
    )
}

fn rules_line() -> String {
    format!(
        "rules, flat: [{{\"marks\": \"TP53\", \"size\": \"larger\", \"label\": true}}], later wins, at most {}.",
        W.limits.rules
    )
}

fn marks_line(test: &str, words: &str) -> String {
    format!("marks: a name, a group, a mark word ({words}), \"TP*\", a list, or {{\"where\": \"{test}\", \"top\": 10, \"bottom\": 3, \"group\": [...], \"not\": ...}}.")
}

fn rule_line(extra: &str) -> String {
    format!(
        "In a rule: color, size, shape ({}), hollow, opacity, width, dash ({}), label (true, false or text), ring, edge, hidden, order (front, back), key (this rule's name in the key, or false). \"default\" takes any setting or change back.{extra}",
        W.shapes.join(", "),
        super::names(&W.dashes)
    )
}

fn custom_line(lacks: &str, how: &str) -> String {
    format!(
        "When the request needs marks or layers {lacks}, another geometry, or more than {} rules, use kind custom: {how} to start from.",
        W.limits.rules
    )
}
