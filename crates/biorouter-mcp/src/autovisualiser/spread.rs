//! The spread of a chart's values: error bars, and the raw values behind a mean.
//!
//! People write these in many ways: `error`, `sd`, `sem`, a pair of ends, a list in the order of the
//! labels or an object keyed by them, or a column of a long table. This module reads them all into the
//! one shape the page draws: `low` and `high` on the value axis (with `error` beside them where both
//! sides are the same length) and `points`, one list of raw values for each value.

use serde_json::{json, Map, Value};
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Error,
    Low,
    High,
    Raw,
}

/// Letters and digits only, so `error_bars`, `errorBars` and "Error bars" are one word.
fn squash(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// What a key or a name for the error bars means, and what it says they show.
fn word(key: &str) -> Option<(Part, Option<&'static str>)> {
    use Part::*;
    Some(match squash(key).as_str() {
        "error" | "errors" | "err" | "yerr" | "errorbar" | "errorbars" | "spread" => (Error, None),
        "sd" | "std" | "stdev" | "stddev" | "standarddeviation" => (Error, Some("SD")),
        "sem" | "standarderrorofthemean" => (Error, Some("SEM")),
        "se" | "stderr" | "standarderror" => (Error, Some("SE")),
        "ci" | "ci95" | "95ci" | "confidenceinterval" | "95confidenceinterval" => {
            (Error, Some("95% CI"))
        }
        "low" | "lower" | "ymin" | "errorlow" | "errorlower" | "lowerbound" => (Low, None),
        "high" | "upper" | "ymax" | "errorhigh" | "errorupper" | "upperbound" => (High, None),
        "cilow" | "cilower" | "lowerci" | "lcl" | "ci95low" | "ci95lower" => (Low, Some("95% CI")),
        "cihigh" | "ciupper" | "upperci" | "ucl" | "ci95high" | "ci95upper" => {
            (High, Some("95% CI"))
        }
        "min" => (Low, Some("the range")),
        "max" => (High, Some("the range")),
        "points" | "raw" | "rawvalues" | "rawdata" | "rawpoints" | "samples" | "replicates"
        | "observations" | "singlevalues" | "individualvalues" => (Raw, None),
        _ => return None,
    })
}

/// What the error bars show, in the usual spelling where it has one.
fn meaning(value: &Value) -> Option<String> {
    let said = value.as_str()?.trim();
    let known = word(said).and_then(|(_, is)| is).map(str::to_owned);
    let own = || said.chars().take(80).collect::<String>();
    (!said.is_empty()).then(|| known.unwrap_or_else(own))
}

fn is_meaning(key: &str) -> bool {
    ["erroris", "errortype", "errorlabel", "errorbartype"].contains(&squash(key).as_str())
}

fn number(value: &Value) -> Option<f64> {
    let text = |s: &str| s.trim().trim_start_matches(['±', '+']).trim().parse().ok();
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(text))
        .filter(|v: &f64| v.is_finite())
}

/// A sum of two numbers, without the noise of binary fractions.
fn clean(v: f64) -> f64 {
    format!("{v:.12e}").parse().unwrap_or(v)
}

/// Whether `points` here are raw values, one list for each value, rather than the series itself.
pub fn is_raw(points: &Value) -> bool {
    match points {
        Value::Array(lists) => !lists.is_empty() && lists.iter().all(Value::is_array),
        Value::Object(lists) => !lists.is_empty() && lists.values().all(Value::is_array),
        _ => false,
    }
}

/// Whether a row of a long table brings raw values.
pub fn has_raw(row: &Map<String, Value>) -> bool {
    row.iter()
        .any(|(key, value)| value.is_array() && matches!(word(key), Some((Part::Raw, _))))
}

/// Carry the spread columns of a long table over to its series, one list in the order of the rows.
pub fn carry(rows: &[Value], dataset: &mut Map<String, Value>) {
    let keys: Vec<&String> = rows
        .iter()
        .filter_map(Value::as_object)
        .flat_map(Map::keys)
        .filter(|key| word(key).is_some())
        .collect();
    for key in keys {
        if !dataset.contains_key(key) {
            let column = rows.iter().map(|row| row[key].clone()).collect();
            dataset.insert(key.clone(), Value::Array(column));
        }
    }
}

/// One entry for each value, from a list in their order, an object keyed by their labels, or one
/// entry that stands for all.
fn column(given: Value, labels: &[String], count: usize, what: &str) -> Result<Vec<Value>, String> {
    let list = match given {
        Value::Array(list) => list,
        Value::Object(map) => {
            if let Some(odd) = map.keys().find(|key| !labels.contains(key)) {
                return Err(format!(
                    "{what} names \"{odd}\", which is not one of the labels"
                ));
            }
            let own = |label: &String| map.get(label).cloned().unwrap_or(Value::Null);
            labels.iter().map(own).collect()
        }
        one if number(&one).is_some() && (count == 1 || what.ends_with("error")) => {
            vec![one; count]
        }
        _ => {
            return Err(format!(
                "{what} is a list, one number for each value in the order of the labels"
            ))
        }
    };
    if list.len() != count {
        let (has, wants) = (list.len(), count);
        return Err(format!("{what} has {has} entries for {wants} values"));
    }
    Ok(list)
}

/// The mean of raw values, and how far they spread.
fn summary(raw: &[f64], show: &str) -> (Option<f64>, Option<f64>) {
    let n = raw.len() as f64;
    if raw.is_empty() {
        return (None, None);
    }
    let mean = raw.iter().sum::<f64>() / n;
    let sd = (raw.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    let spread = match show {
        "SD" => sd,
        "SEM" | "SE" => sd / n.sqrt(),
        _ => f64::NAN,
    };
    let kept = |v: f64| v.is_finite().then(|| clean(v));
    (kept(mean), kept(spread))
}

/// Three figures, as the figure itself writes them.
pub fn short(v: f64) -> String {
    let digits = if v == 0.0 {
        0
    } else {
        2 - v.abs().log10().floor() as i32
    };
    let places = digits.clamp(0, 6) as usize;
    let text = format!("{v:.places$}");
    match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => text,
    }
}

/// Read the spread of every dataset into the shape the page draws. What was worked out here rather
/// than given comes back as a sentence, since nobody has seen those numbers yet.
pub fn settle(chart: &mut Map<String, Value>) -> Result<Option<String>, String> {
    let own_key = chart.keys().find(|key| is_meaning(key)).cloned();
    let mut shows = own_key
        .and_then(|key| chart.remove(&key))
        .and_then(|value| meaning(&value));
    if !chart.contains_key("labels") {
        // `points: {"Control": [..], "Treated": [..]}` names the groups itself.
        let sets = chart.get("datasets").and_then(Value::as_array);
        let named = sets.into_iter().flatten().find_map(|set| {
            set.as_object()?.iter().find_map(|(key, value)| {
                let own = key == "data" || matches!(word(key), Some((Part::Raw, _)));
                own.then(|| value.as_object())?
            })
        });
        if let Some(named) = named {
            let names: Vec<&String> = named.keys().collect();
            chart.insert("labels".to_owned(), json!(names));
        }
    }
    let labels: Vec<String> = chart
        .get("labels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|label| {
            label
                .as_str()
                .map_or_else(|| label.to_string(), str::to_owned)
        })
        .collect();
    // Written beside the one dataset there is, or keyed by dataset, rather than inside it. A lone
    // `yMin` there is a wish about the axis.
    let beside: Vec<String> = chart
        .iter()
        .filter(|(key, value)| {
            word(key).is_some_and(|(part, _)| part == Part::Error || !value.is_number())
        })
        .map(|(key, _)| key.clone())
        .collect();
    let Some(Value::Array(mut sets)) = chart.remove("datasets") else {
        return Ok(None);
    };
    for key in beside {
        let value = chart.remove(&key).unwrap_or_default();
        let named = |set: &Value| {
            let own = set.get("label").and_then(Value::as_str).unwrap_or_default();
            value.get(own).is_some() && !labels.iter().any(|label| label == own)
        };
        match sets.as_mut_slice() {
            [one] if !named(one) => {
                if let Some(one) = one.as_object_mut() {
                    one.entry(key).or_insert(value);
                }
            }
            sets if value.is_object() => {
                let mut by_name = value;
                for set in sets.iter_mut().filter_map(Value::as_object_mut) {
                    let label = set.get("label").and_then(Value::as_str);
                    let own = label.and_then(|label| by_name.as_object_mut()?.remove(label));
                    if let Some(own) = own {
                        set.entry(key.clone()).or_insert(own);
                    }
                }
            }
            _ => {
                return Err(format!(
                    "\"{key}\" belongs inside each dataset, beside its data"
                ))
            }
        }
    }
    let mut worked = Vec::new();
    let mut any = false;
    for set in sets.iter_mut().filter_map(Value::as_object_mut) {
        any |= settle_one(set, &labels, &mut shows, &mut worked)?;
    }
    let raw = sets.iter().any(|set| set.get("points").is_some());
    chart.insert("datasets".to_owned(), Value::Array(sets));
    if let Some(shows) = &shows {
        if !any {
            return Err(no_spread_given(shows, raw));
        }
        chart.insert("error_is".to_owned(), json!(shows));
    }
    let more = worked.len().saturating_sub(12);
    worked.truncate(12);
    Ok((!worked.is_empty()).then(|| {
        let what = shows.map_or_else(|| "mean".to_owned(), |shows| format!("mean ± {shows}"));
        let rest = if more > 0 {
            format!("; and {more} more")
        } else {
            String::new()
        };
        format!(
            "Worked out from points ({what}): {}{rest}.",
            worked.join("; ")
        )
    }))
}

/// The refusal of an `error_is` that no dataset gives a spread for. Raw points give a spread only for
/// the two that are worked out from them, so the refusal of any other says so.
fn no_spread_given(shows: &str, raw: bool) -> String {
    let worked = ["SD", "SEM", "SE"].contains(&shows);
    let why = if raw && !worked {
        format!(
            ". Only SD and SEM are worked out from raw points; {shows} needs `error`, or `low` and \
             `high`"
        )
    } else {
        String::new()
    };
    format!(
        "error_is says the error bars show {shows}, but no dataset has `error` (one number for each \
         value) or `low` and `high`{why}"
    )
}

/// The chart a payload draws, when it may have a spread.
fn chart_of(data: &Value) -> Option<super::ChartData> {
    let sets = ["datasets", "series", "dataSets"]
        .iter()
        .find_map(|key| data.get(key));
    let rows = data.get("data").or_else(|| sets?.get(0)?.get("data"));
    let first = rows.and_then(|rows| rows.get(0));
    [Some(data), sets.and_then(|sets| sets.get(0)), first]
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .any(|map| map.keys().any(|key| word(key).is_some() || is_meaning(key)))
        .then(|| serde_json::from_value(data.clone()).ok())?
}

/// The spread in the one line that stands for a chart in text: "error bars (SD)", "raw points".
pub fn details(data: &Value) -> Vec<String> {
    let Some(chart) = chart_of(data) else {
        return Vec::new();
    };
    let mut all = Vec::new();
    if chart.datasets.iter().any(|set| set.low.is_some()) {
        all.push(match &chart.error_is {
            Some(shows) => format!("error bars ({shows})"),
            None => "error bars".to_owned(),
        });
    }
    if chart.datasets.iter().any(|set| set.points.is_some()) {
        all.push("raw points".to_owned());
    }
    all
}

/// What a chart's own words must still say: what its error bars show, and that not every raw value is
/// drawn. `said` is every title and caption printed around it, and `hidden` the marks its look hides
/// every one of (`error`, `raw`), which it then says nothing of.
pub fn note(data: &Value, said: &[Option<&str>], hidden: &[String]) -> Option<String> {
    let chart = chart_of(data)?;
    let said = [
        &chart.title,
        &chart.subtitle,
        &chart.x_axis_label,
        &chart.y_axis_label,
    ]
    .map(Option::as_deref)
    .iter()
    .chain(said)
    .copied()
    .flatten()
    .map(|words| format!(" {} ", words.to_lowercase()))
    .collect::<String>();
    let says = |word: &str| {
        let mut at = said.match_indices(word);
        let edge = |c: Option<char>| !c.is_some_and(char::is_alphanumeric);
        at.any(|(from, word)| {
            let (before, rest) = said.split_at(from);
            let after = rest.strip_prefix(word).and_then(|rest| rest.chars().next());
            edge(before.chars().next_back()) && edge(after)
        })
    };
    let gone = |mark: &str| hidden.iter().any(|h| h == mark);
    let shows = chart.error_is.filter(|_| !gone("error")).filter(|is| {
        let words: &[&str] = match is.as_str() {
            "SD" => &["sd", "s.d", "standard deviation", "standard deviations"],
            "SEM" | "SE" => &["sem", "se", "s.e.m", "standard error", "standard errors"],
            "95% CI" => &["ci", "cis", "confidence interval", "confidence intervals"],
            _ => &[],
        };
        !words.iter().any(|word| says(word)) && !says(&is.to_lowercase())
    });
    let most = |set: &super::ChartDataset| {
        let lists = set.points.iter().flatten();
        lists.map(Vec::len).max().unwrap_or(0)
    };
    let cut = !gone("raw") && chart.datasets.iter().map(most).max() > Some(*DRAWN);
    let mut notes = Vec::new();
    if let Some(shows) = shows {
        let stop = if shows.ends_with('.') { "" } else { "." };
        notes.push(format!("Error bars show {shows}{stop}"));
    }
    if cut {
        notes.push(format!(
            "At most {} of each group's points are drawn.",
            *DRAWN
        ));
    }
    (!notes.is_empty()).then(|| notes.join(" "))
}

/// How many raw values of one group a chart draws; the style says it, and the page reads it there too.
static DRAWN: LazyLock<usize> = LazyLock::new(|| {
    let style: Value =
        serde_json::from_str(include_str!("figure/figure-style.json")).expect("figure style");
    style["marks"]["rawUpTo"].as_u64().expect("marks.rawUpTo") as usize
});

/// What a dataset gives for its spread and its raw values, taken out of it, under whatever name it is written.
fn written(
    set: &mut Map<String, Value>,
    labels: &[String],
    shows: &mut Option<String>,
    name: &str,
) -> Result<Vec<(Part, Value)>, String> {
    let mut given: Vec<(Part, Value)> = Vec::new();
    let keys: Vec<String> = set.keys().cloned().collect();
    for key in keys {
        let Some((part, is)) = word(&key) else {
            continue;
        };
        let value = set.remove(&key).unwrap_or_default();
        if value.is_null() || value.is_boolean() {
            continue;
        }
        // `error: "SD"` says what the bars show, not how long they are.
        if let (Part::Error, Some(own)) =
            (part, meaning(&value).filter(|_| number(&value).is_none()))
        {
            shows.get_or_insert(own);
            continue;
        }
        if let Some(is) = is {
            let known = shows.get_or_insert_with(|| is.to_owned());
            if known != is && given.iter().any(|(p, _)| *p == part) {
                return Err(format!(
                    "\"{name}\" gives both {known} and {is}; one figure's error bars show one of them"
                ));
            }
        }
        // `error: {low: [..], high: [..]}` is the two ends under one name.
        match value {
            Value::Object(ends)
                if part == Part::Error
                    && ends.keys().all(|key| {
                        matches!(word(key), Some((Part::Low | Part::High, _)))
                            && !labels.contains(key)
                    }) =>
            {
                given.extend(
                    ends.into_iter()
                        .filter_map(|(key, value)| Some((word(&key)?.0, value))),
                )
            }
            value => given.push((part, value)),
        }
    }
    Ok(given)
}

/// The raw values behind each value of a dataset, one list for each.
fn raw_lists(
    lists: Value,
    data: Option<&Vec<Value>>,
    labels: &[String],
    what: &dyn Fn(&str) -> String,
) -> Result<Vec<Vec<f64>>, String> {
    let count = match (&lists, data) {
        (_, Some(data)) => data.len(),
        (Value::Object(_), None) => labels.len(),
        (lists, None) => lists.as_array().map_or(0, Vec::len),
    };
    // The raw values of the only bar there is need no list around them.
    let flat = lists
        .as_array()
        .is_some_and(|l| l.iter().all(|v| number(v).is_some()));
    let lists = if flat && count == 1 {
        json!([lists])
    } else {
        lists
    };
    let of = |list: &Value| -> Option<Vec<f64>> {
        let values = list.as_array()?.iter().filter(|v| !v.is_null());
        values.map(number).collect()
    };
    let lists = column(lists, labels, count, &what("points"))?;
    let lists: Option<Vec<_>> = lists
        .iter()
        .map(|list| {
            if list.is_null() {
                Some(Vec::new())
            } else {
                of(list)
            }
        })
        .collect();
    lists.ok_or_else(|| {
        what("points is one list of raw values for each label, such as [[4.1, 5.2], [6.0, 7.3]]")
    })
}

/// Where an error bar ends on the axis: its low side and its high one.
type Ends = (Option<f64>, Option<f64>);

/// The ends of every error bar, and whether its two sides are always as long as each other.
fn ends_of(
    [error, low, high]: [Option<Value>; 3],
    values: &[Option<f64>],
    from_raw: &[Option<f64>],
    labels: &[String],
    what: &dyn Fn(&str) -> String,
) -> Result<(Vec<Ends>, bool), String> {
    let count = values.len();
    let mut ends: Vec<Ends> = vec![(None, None); count];
    let mut same = true;
    if let Some(error) = error {
        for (j, entry) in column(error, labels, count, &what("error"))?
            .iter()
            .enumerate()
        {
            let Some(value) = values[j] else { continue };
            ends[j] = match (entry, entry.as_array().map(Vec::as_slice), number(entry)) {
                (Value::Null, ..) => (None, None),
                (_, Some([low, high]), _) => {
                    same = false;
                    (number(low), number(high))
                }
                (_, _, Some(by)) if by >= 0.0 => (Some(clean(value - by)), Some(clean(value + by))),
                _ => {
                    return Err(what(&format!(
                    "error is the length of one side of the bar, a number from 0 up; got {entry}"
                )))
                }
            };
        }
    } else if low.is_some() || high.is_some() {
        same = false;
        for (given, is_low) in [(low, true), (high, false)] {
            let Some(given) = given else { continue };
            let what = what(if is_low { "low" } else { "high" });
            for (j, entry) in column(given, labels, count, &what)?.iter().enumerate() {
                if is_low {
                    ends[j].0 = number(entry);
                } else {
                    ends[j].1 = number(entry);
                }
            }
        }
    } else {
        for (j, by) in from_raw.iter().enumerate() {
            if let (Some(value), Some(by)) = (values[j], by) {
                ends[j] = (Some(clean(value - by)), Some(clean(value + by)));
            }
        }
    }
    for (j, (low, high)) in ends.iter().enumerate() {
        let Some(value) = values[j] else { continue };
        let near = 1e-9 * value.abs().max(1.0);
        if low.is_some_and(|low| low > value + near) || high.is_some_and(|high| high < value - near)
        {
            return Err(what(&format!(
                "low and high are where the bar ends on the axis, around the value {}; for a length \
                 use error",
                short(value)
            )));
        }
    }
    Ok((ends, same))
}

/// One dataset. Answers whether it has error bars.
fn settle_one(
    set: &mut Map<String, Value>,
    labels: &[String],
    shows: &mut Option<String>,
    worked: &mut Vec<String>,
) -> Result<bool, String> {
    if let Some(by_label) = set.get("data").filter(|data| data.is_object()).cloned() {
        let list = column(by_label, labels, labels.len(), "data")?;
        set.insert("data".to_owned(), Value::Array(list));
    }
    let name = set
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or("Value")
        .to_owned();
    if let Some(key) = set.keys().find(|key| is_meaning(key)).cloned() {
        let own = set.remove(&key).as_ref().and_then(meaning);
        *shows = shows.take().or(own);
    }
    let mut given = written(set, labels, shows, &name)?;
    let mut take = |part: Part| {
        let at = given.iter().position(|(p, _)| *p == part)?;
        Some(given.remove(at).1)
    };
    let what = |part: &str| format!("\"{name}\": {part}");

    let raw = match take(Part::Raw) {
        None => None,
        Some(lists) => {
            let data = set.get("data").and_then(Value::as_array);
            Some(raw_lists(lists, data, labels, &what)?)
        }
    };
    let (error, low, high) = (take(Part::Error), take(Part::Low), take(Part::High));
    let spread_given = error.is_some() || low.is_some() || high.is_some();

    // With raw values the mean, and the spread `error_is` names, need not be given.
    let mut from_raw: Vec<Option<f64>> = Vec::new();
    if let Some(raw) = &raw {
        let show = shows.clone().unwrap_or_default();
        let found: Vec<_> = raw.iter().map(|raw| summary(raw, &show)).collect();
        let missing = match set.get("data").and_then(Value::as_array) {
            Some(data) => data.iter().any(Value::is_null),
            None => true,
        };
        if missing {
            if let Some(empty) = found.iter().position(|(mean, _)| mean.is_none()) {
                let label = labels
                    .get(empty)
                    .cloned()
                    .unwrap_or_else(|| (empty + 1).to_string());
                return Err(what(&format!(
                    "\"{label}\" has neither a value nor raw points"
                )));
            }
            let means: Vec<_> = found.iter().map(|(mean, _)| json!(mean)).collect();
            set.insert("data".to_owned(), Value::Array(means));
        }
        if !spread_given {
            from_raw = found.iter().map(|(_, spread)| *spread).collect();
        }
        let has_spread = from_raw.iter().any(Option::is_some);
        if missing || has_spread {
            for (j, (mean, spread)) in found.iter().enumerate() {
                let label = labels
                    .get(j)
                    .cloned()
                    .unwrap_or_else(|| (j + 1).to_string());
                let mean = mean.map_or_else(|| "no value".to_owned(), short);
                let spread = spread
                    .filter(|_| has_spread)
                    .map(|s| format!(" ± {}", short(s)));
                let n = raw[j].len();
                worked.push(format!(
                    "{name}, {label} {mean}{}, n = {n}",
                    spread.unwrap_or_default()
                ));
            }
        }
    }

    let values: Vec<Option<f64>> = set
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|v| number(v).or_else(|| number(v.get("y")?)))
        .collect();
    let count = values.len();
    let (ends, same) = ends_of([error, low, high], &values, &from_raw, labels, &what)?;
    let has = ends
        .iter()
        .any(|(low, high)| low.is_some() || high.is_some());
    if has {
        let list = |of: &dyn Fn(usize) -> Option<f64>| (0..count).map(of).collect::<Vec<_>>();
        set.insert("low".to_owned(), json!(list(&|j| ends[j].0)));
        set.insert("high".to_owned(), json!(list(&|j| ends[j].1)));
        if same {
            let by = list(&|j| Some(clean(ends[j].1? - values[j]?)));
            set.insert("error".to_owned(), json!(by));
        }
    }
    if let Some(raw) = raw.filter(|raw| raw.iter().any(|list| !list.is_empty())) {
        set.insert("points".to_owned(), json!(raw));
    }
    Ok(has)
}

#[cfg(test)]
mod tests {
    use super::super::ChartData;
    use serde_json::{json, Value};

    fn read(data: Value) -> ChartData {
        serde_json::from_value(data).unwrap()
    }

    fn refused(data: Value) -> String {
        serde_json::from_value::<ChartData>(data)
            .unwrap_err()
            .to_string()
    }

    /// Every way a person writes a spread says the same chart.
    #[test]
    fn a_spread_is_read_however_it_is_written() {
        let chart = |spread: Value| {
            let mut data = json!({"type": "bar", "labels": ["Control", "Treated"]});
            let mut set = json!({"label": "IL-6", "data": [4, 7]});
            for (key, value) in spread.as_object().unwrap() {
                match key.strip_prefix("chart.") {
                    Some(key) => data[key] = value.clone(),
                    None => set[key] = value.clone(),
                }
            }
            data["datasets"] = json!([set]);
            read(data)
        };
        for spread in [
            json!({"error": [0.5, 1], "chart.error_is": "SD"}),
            json!({"error": {"Control": 0.5, "Treated": 1}, "chart.errorIs": "standard deviation"}),
            json!({"error": ["±0.5", "1"], "error_is": "sd"}),
            json!({"sd": [0.5, 1]}),
            json!({"SD": {"Treated": 1, "Control": 0.5}}),
            json!({"yerr": [0.5, 1], "chart.error_type": "Standard Deviation"}),
            json!({"error_bars": [0.5, 1], "error": "SD"}),
            json!({"chart.sd": [0.5, 1]}),
            json!({"chart.sd": {"IL-6": [0.5, 1]}}),
            json!({"error": [[3.5, 4.5], [6, 8]], "error_is": "SD"}),
            json!({"low": [3.5, 6], "high": [4.5, 8], "error_is": "SD"}),
            json!({"error": {"low": [3.5, 6], "high": [4.5, 8]}, "error_is": "SD"}),
        ] {
            let read = chart(spread.clone());
            let set = &read.datasets[0];
            assert_eq!(set.low, Some(vec![Some(3.5), Some(6.0)]), "{spread}");
            assert_eq!(set.high, Some(vec![Some(4.5), Some(8.0)]), "{spread}");
            assert_eq!(read.error_is.as_deref(), Some("SD"), "{spread}");
        }
        for (key, is) in [
            ("sem", "SEM"),
            ("se", "SE"),
            ("ci", "95% CI"),
            ("ci95", "95% CI"),
        ] {
            assert_eq!(
                chart(json!({ key: [0.5, 1] })).error_is.as_deref(),
                Some(is),
                "{key}"
            );
        }
        let ends = chart(json!({"ci_lower": [3, 5], "ci_upper": [6, 9]}));
        assert_eq!(ends.error_is.as_deref(), Some("95% CI"));
        assert!(ends.datasets[0].error.is_none(), "the two sides differ");
        let own = chart(json!({"error": [1, 1], "error_is": "Bootstrap interval, 2,000 draws"}));
        assert_eq!(
            own.error_is.as_deref(),
            Some("Bootstrap interval, 2,000 draws")
        );
        let some = chart(json!({"error": [null, 1], "error_is": "SD"}));
        assert_eq!(some.datasets[0].high, Some(vec![None, Some(8.0)]));
        let one_side = chart(json!({"high": [5, 9], "error_is": "SD"}));
        assert_eq!(one_side.datasets[0].low, Some(vec![None, None]));
    }

    #[test]
    fn rows_of_a_table_bring_their_spread() {
        let rows = json!([{"label": "Control", "value": 4, "sd": 0.5}, {"label": "Treated", "value": 7, "sd": 1}]);
        for data in [
            json!({"type": "bar", "data": rows}),
            json!({"type": "bar", "datasets": [{"label": "IL-6", "data": rows}]}),
            json!({"type": "bar", "data": [{"group": "Control", "mean": 4, "sd": 0.5}, {"group": "Treated", "mean": 7, "sd": 1}]}),
        ] {
            let read = read(data.clone());
            assert_eq!(
                read.labels,
                Some(vec!["Control".to_owned(), "Treated".to_owned()]),
                "{data}"
            );
            assert_eq!(
                read.datasets[0].high,
                Some(vec![Some(4.5), Some(8.0)]),
                "{data}"
            );
            assert_eq!(read.error_is.as_deref(), Some("SD"), "{data}");
        }
        let scatter = read(
            json!({"type": "scatter", "datasets": [{"label": "Dose", "data": [
            {"x": 1, "y": 4, "sem": 0.5}, {"x": 3, "y": 7, "sem": 1}]}]}),
        );
        assert_eq!(scatter.datasets[0].low, Some(vec![Some(3.5), Some(6.0)]));
        assert_eq!(scatter.error_is.as_deref(), Some("SEM"));
    }

    #[test]
    fn raw_points_give_the_mean_and_the_spread_asked_for() {
        let raw = json!({"Control": [4, 5, 6], "Treated": [7, 9, 11]});
        for data in [
            json!({"type": "bar", "error_is": "SD", "datasets": [{"label": "IL-6", "points": raw}]}),
            json!({"type": "bar", "error_is": "SD", "labels": ["Control", "Treated"],
                "datasets": [{"label": "IL-6", "points": [[4, 5, 6], [7, 9, 11]]}]}),
            json!({"type": "bar", "error_is": "SD", "data": [
                {"label": "Control", "points": [4, 5, 6]}, {"label": "Treated", "points": [7, 9, 11]}]}),
        ] {
            let read = read(data.clone());
            let set = serde_json::to_value(&read.datasets[0]).unwrap();
            assert_eq!(set["data"], json!([5.0, 9.0]), "{data}");
            assert_eq!(set["high"], json!([6.0, 11.0]), "{data}");
            assert_eq!(
                set["points"],
                json!([[4.0, 5.0, 6.0], [7.0, 9.0, 11.0]]),
                "{data}"
            );
            let said = read.worked_out.unwrap();
            assert!(
                said.contains("(mean ± SD)") && said.contains("Treated 9 ± 2, n = 3"),
                "{said}"
            );
        }
        let given = read(json!({"type": "bar", "labels": ["a"],
            "datasets": [{"data": [5], "error": [1], "error_is": "SD", "points": [4, 5, 6]}]}));
        assert!(given.worked_out.is_none());
        assert_eq!(given.datasets[0].points, Some(vec![vec![4.0, 5.0, 6.0]]));
        // A plain list under `points` is still the series itself.
        let series =
            read(json!({"type": "line", "labels": ["a", "b"], "datasets": [{"points": [1, 2]}]}));
        assert!(series.datasets[0].points.is_none());
    }

    #[test]
    fn a_spread_that_cannot_be_drawn_is_refused_in_words() {
        let chart = |set: Value| {
            let mut data = json!({"type": "bar", "labels": ["a", "b"], "datasets": [{"label": "S", "data": [4, 7]}]});
            for (key, value) in set.as_object().unwrap() {
                data["datasets"][0][key] = value.clone();
            }
            refused(data)
        };
        assert!(chart(json!({"error": [1]})).contains("\"S\": error has 1 entries for 2 values"));
        assert!(chart(json!({"error": {"c": 1}}))
            .contains("names \"c\", which is not one of the labels"));
        assert!(chart(json!({"error": [-1, 1]})).contains("a number from 0 up"));
        assert!(chart(json!({"low": [1, 1], "high": [2, 2]}))
            .contains("where the bar ends on the axis"));
        assert!(chart(json!({"error_is": "SD"})).contains("no dataset has `error`"));
        // Raw points give SD and SEM, and the refusal of any other says so.
        for shows in ["95% CI", "IQR", "range"] {
            let said = chart(json!({"error_is": shows, "points": [[3, 4, 5], [6, 7, 8]]}));
            let why = format!(
                "Only SD and SEM are worked out from raw points; {shows} needs `error`, or `low` and `high`"
            );
            assert!(said.contains(&why), "{said}");
        }
        let plain = chart(json!({"error_is": "95% CI"}));
        assert!(!plain.contains("raw points"), "{plain}");
        assert!(chart(json!({"points": [["x"], ["y"]]})).contains("one list of raw values"));
    }
}
