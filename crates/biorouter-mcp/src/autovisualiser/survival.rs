//! What stands behind a survival figure: the follow-up of each subject, and how many are at risk.
//!
//! A group is either a curve that was worked out elsewhere (`points`) or the follow-up itself: one time
//! for each subject and whether the event happened then. From the follow-up this module works out the
//! Kaplan-Meier estimate, its 95% interval and the numbers at risk, so that a model never has to. The
//! numbers at risk come in the shapes people write them in and leave as `times` and one row for each arm.

use serde_json::{json, Map, Value};

/// More columns than this are not read on any page.
const MAX_TIMES: usize = 60;

const TIMES: &[&str] = &[
    "times",
    "time",
    "durations",
    "duration",
    "followup",
    "followuptime",
    "survivaltime",
];
const EVENTS: &[&str] = &[
    "events", "event", "status", "died", "death", "deaths", "observed",
];
const ARMS: &[&str] = &["label", "name", "arm", "group", "treatment"];
const AT_RISK: &[&str] = &[
    "atrisk",
    "numberatrisk",
    "numbersatrisk",
    "risktable",
    "nrisk",
];
const COUNTS: &[&str] = &[
    "rows", "arms", "groups", "numbers", "counts", "values", "n", "atrisk",
];

/// Letters and digits only, so `at_risk`, `atRisk` and "At risk" are one word.
fn squash(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn key_of<'a>(map: &'a Map<String, Value>, words: &[&str]) -> Option<&'a String> {
    words
        .iter()
        .find_map(|word| map.keys().find(|key| squash(key) == *word))
}

fn find<'a>(map: &'a Map<String, Value>, words: &[&str]) -> Option<&'a Value> {
    key_of(map, words).map(|key| &map[key])
}

fn take(map: &mut Map<String, Value>, words: &[&str]) -> Option<Value> {
    let key = key_of(map, words)?.clone();
    map.remove(&key)
}

fn number(value: &Value) -> Option<f64> {
    let text = |s: &str| s.trim().parse().ok();
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(text))
        .filter(|v: &f64| v.is_finite())
}

fn numbers(value: &Value, what: &str) -> Result<Vec<f64>, String> {
    let list = value
        .as_array()
        .ok_or_else(|| format!("{what} is a list of numbers"))?;
    list.iter()
        .map(|v| number(v).ok_or_else(|| format!("{what} holds {v}, which is not a number")))
        .collect()
}

/// Whether each subject had the event: 1 or true. A column that holds 2 is the older 1 and 2 coding.
fn happened(given: &Value, name: &str) -> Result<Vec<bool>, String> {
    let odd = || {
        format!("the events of \"{name}\" are 1 (it happened) or 0 (censored), one for each time")
    };
    let list = given.as_array().ok_or_else(odd)?;
    let codes = list
        .iter()
        .map(|v| match v {
            Value::Bool(yes) => Some(f64::from(u8::from(*yes))),
            Value::String(s)
                if matches!(
                    squash(s).as_str(),
                    "event" | "dead" | "died" | "yes" | "true"
                ) =>
            {
                Some(1.0)
            }
            Value::String(s)
                if matches!(squash(s).as_str(), "censored" | "alive" | "no" | "false") =>
            {
                Some(0.0)
            }
            other => number(other),
        })
        .collect::<Option<Vec<f64>>>()
        .ok_or_else(odd)?;
    if codes.iter().any(|v| ![0.0, 1.0, 2.0].contains(v))
        || codes.contains(&0.0) && codes.contains(&2.0)
    {
        return Err(odd());
    }
    let yes = if codes.contains(&2.0) { 2.0 } else { 1.0 };
    Ok(codes.iter().map(|v| *v == yes).collect())
}

/// The follow-up of one arm.
struct Arm {
    subjects: Vec<(f64, bool)>,
}

impl Arm {
    fn read(times: &Value, events: &Value, name: &str) -> Result<Self, String> {
        let times = numbers(times, &format!("the times of \"{name}\""))?;
        let events = happened(events, name)?;
        if times.len() != events.len() {
            return Err(format!(
                "\"{name}\" has {} times and {} events; give one of each for every subject",
                times.len(),
                events.len()
            ));
        }
        if times.is_empty() || times.iter().any(|t| *t < 0.0) {
            return Err(format!(
                "\"{name}\" needs times from zero on, one for every subject"
            ));
        }
        let mut subjects: Vec<(f64, bool)> = times.into_iter().zip(events).collect();
        subjects.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(Self { subjects })
    }

    /// Still followed just before `t`.
    fn at_risk(&self, t: f64) -> usize {
        self.subjects.len() - self.subjects.partition_point(|(own, _)| *own < t)
    }

    /// The estimate after each time something happened, with the 95% interval on the log scale that R's
    /// `survfit` gives, and the median where the curve reaches it.
    fn curve(&self) -> (Vec<Value>, Option<f64>) {
        let short = |v: f64| (v * 1e6).round() / 1e6;
        let mut points = vec![json!({"time": 0.0, "survival": 1.0, "lower": 1.0, "upper": 1.0})];
        let (mut survival, mut variance, mut median) = (1.0_f64, 0.0_f64, None);
        let mut rest = self.subjects.as_slice();
        while let Some((t, _)) = rest.first().copied() {
            let left = rest.len() as f64;
            let (now, later) = rest.split_at(rest.partition_point(|(own, _)| *own <= t));
            let events = now.iter().filter(|(_, event)| *event).count() as f64;
            survival *= 1.0 - events / left;
            if left > events {
                variance += events / (left * (left - events));
            }
            if median.is_none() && events > 0.0 && survival <= 0.5 + 1e-9 {
                median = Some(t);
            }
            let mut point = json!({"time": t, "survival": short(survival)});
            // No interval is known once nobody is left.
            if survival > 1e-12 {
                let reach = 1.959_964 * variance.sqrt();
                point["lower"] = json!(short(survival * (-reach).exp()));
                point["upper"] = json!(short((survival * reach.exp()).min(1.0)));
            }
            if now.iter().any(|(_, event)| !event) {
                point["censored"] = json!(true);
            }
            if t == 0.0 {
                points.clear();
            }
            points.push(point);
            rest = later;
        }
        (points, median)
    }
}

/// Times that read well under an axis from zero to `end`: years and half years where months are counted.
fn even_times(end: f64, title: &str) -> Vec<f64> {
    let months = title.to_lowercase().contains("month") && end >= 12.0;
    let step = if months {
        let steps = [3.0, 6.0, 12.0, 24.0, 60.0, 120.0];
        steps
            .into_iter()
            .find(|step| end / step <= 8.0)
            .unwrap_or(240.0)
    } else {
        let ten = 10f64.powf((end / 8.0).max(1e-9).log10().floor());
        let steps = [1.0, 2.0, 5.0, 10.0].map(|step| step * ten);
        steps
            .into_iter()
            .find(|step| end / step <= 8.0)
            .unwrap_or(end)
    };
    let count = (end / step + 1e-9).floor() as usize;
    let clean = |v: f64| format!("{v:.9e}").parse().unwrap_or(v);
    (0..=count).map(|k| clean(k as f64 * step)).collect()
}

/// The place of the arm a row names: its exact name, the same letters, or the name before a bracket,
/// since arms are often written "Placebo (n=212)".
fn place(name: &str, arms: &[String]) -> Option<usize> {
    let only = |same: &dyn Fn(&String) -> bool| {
        let mut found = arms.iter().enumerate().filter(|(_, arm)| same(arm));
        found
            .next()
            .filter(|_| found.next().is_none())
            .map(|(k, _)| k)
    };
    let head = |text: &str| squash(text.split('(').next().unwrap_or_default());
    only(&|arm| arm == name)
        .or_else(|| only(&|arm| squash(arm) == squash(name)))
        .or_else(|| only(&|arm| !head(name).is_empty() && head(arm) == head(name)))
}

fn named(arms: &[String]) -> String {
    let quoted: Vec<String> = arms.iter().map(|arm| format!("\"{arm}\"")).collect();
    quoted.join(", ")
}

/// One record for each time, `{time, Drug: 120, Placebo: 118}` or `{time, arm, n}`, as times and rows.
fn by_arm(given: Value) -> Value {
    let records = given.as_array().filter(|rows| {
        !rows.is_empty()
            && rows.iter().all(|row| {
                row.as_object()
                    .is_some_and(|row| find(row, TIMES).is_some())
            })
    });
    let Some(records) = records else {
        return given;
    };
    let mut times: Vec<Value> = Vec::new();
    let mut rows: Map<String, Value> = Map::new();
    for record in records.iter().filter_map(Value::as_object) {
        let mut record = record.clone();
        let time = take(&mut record, TIMES).unwrap_or_default();
        let at = times.iter().position(|t| *t == time).unwrap_or_else(|| {
            times.push(time);
            times.len() - 1
        });
        if let (Some(Value::String(arm)), Some(n)) =
            (take(&mut record, ARMS), find(&record, COUNTS).cloned())
        {
            record = Map::from_iter([(arm, n)]);
        }
        for (arm, n) in record {
            let row = rows.entry(arm).or_insert_with(|| json!([]));
            if let Some(row) = row.as_array_mut() {
                row.resize(row.len().max(at + 1), Value::Null);
                row[at] = n;
            }
        }
    }
    json!({"times": times, "rows": rows})
}

/// The table as it was given, in the order of the arms.
fn given_table(given: Value, arms: &[String], follow_up: &[Option<Arm>]) -> Result<Value, String> {
    let shape = || {
        let rows: Map<String, Value> = arms
            .iter()
            .map(|arm| (arm.clone(), json!([120, 98, 60])))
            .collect();
        format!(
            "at_risk takes the times and one row for each arm, such as {}",
            json!({"times": [0, 12, 24], "rows": rows})
        )
    };
    let Value::Object(mut map) = by_arm(given) else {
        return Err(shape());
    };
    let times = take(&mut map, TIMES).or_else(|| take(&mut map, &["columns", "at", "x"]));
    let times = numbers(&times.ok_or_else(shape)?, "at_risk.times")?;
    if times.is_empty() || times.len() > MAX_TIMES {
        return Err(format!("at_risk.times needs 1 to {MAX_TIMES} times"));
    }
    let rows = match key_of(&map, COUNTS).cloned() {
        Some(key) if place(&key, arms).is_none() => map.remove(&key),
        // The arms stand beside the times.
        _ => (!map.is_empty()).then_some(Value::Object(map)),
    };
    let mut table: Vec<Option<Vec<Value>>> = vec![None; arms.len()];
    let mut put = |k: usize, values: &Value| {
        let values = values.as_array().ok_or_else(shape)?;
        let name = &arms[k];
        if values.len() != times.len() {
            let (has, wants) = (values.len(), times.len());
            return Err(format!(
                "at_risk has {has} numbers for \"{name}\" and {wants} times"
            ));
        }
        let counts = values.iter().map(|v| match number(v) {
            Some(n) if n >= 0.0 && n.fract() == 0.0 => Ok(json!(n as u64)),
            None if v.is_null() => Ok(Value::Null),
            _ => Err(format!(
                "at_risk holds {v} for \"{name}\"; it counts subjects"
            )),
        });
        table[k] = Some(counts.collect::<Result<_, _>>()?);
        Ok(())
    };
    let unknown = |name: &str| format!("at_risk names \"{name}\"; the arms are {}", named(arms));
    match rows {
        None => {
            for (k, arm) in follow_up.iter().enumerate() {
                let arm = arm.as_ref().ok_or_else(shape)?;
                put(k, &times.iter().map(|t| arm.at_risk(*t)).collect())?;
            }
        }
        Some(Value::Object(rows)) => {
            for (name, values) in &rows {
                put(place(name, arms).ok_or_else(|| unknown(name))?, values)?;
            }
        }
        Some(Value::Array(rows)) if rows.iter().all(Value::is_object) => {
            for row in rows.iter().filter_map(Value::as_object) {
                let name = find(row, ARMS).and_then(Value::as_str).ok_or_else(shape)?;
                let values = find(row, COUNTS).ok_or_else(shape)?;
                put(place(name, arms).ok_or_else(|| unknown(name))?, values)?;
            }
        }
        Some(Value::Array(rows)) if rows.iter().all(Value::is_array) => {
            if rows.len() != arms.len() {
                let (has, wants) = (rows.len(), arms.len());
                return Err(format!(
                    "at_risk has {has} rows for {wants} arms: {}",
                    named(arms)
                ));
            }
            for (k, values) in rows.iter().enumerate() {
                put(k, values)?;
            }
        }
        Some(one @ Value::Array(_)) if arms.len() == 1 => put(0, &one)?,
        Some(_) => return Err(shape()),
    }
    let missing: Vec<String> = table
        .iter()
        .zip(arms)
        .filter(|(row, _)| row.is_none())
        .map(|(_, arm)| arm.clone())
        .collect();
    if !missing.is_empty() {
        return Err(format!("at_risk has no row for {}", named(&missing)));
    }
    let table: Vec<Vec<Value>> = table.into_iter().flatten().collect();
    Ok(ordered(&times, &table, arms))
}

/// The table in the shape the page draws, its times going up.
fn ordered(times: &[f64], table: &[Vec<Value>], arms: &[String]) -> Value {
    let mut order: Vec<usize> = (0..times.len()).collect();
    order.sort_by(|a, b| times[*a].total_cmp(&times[*b]));
    let rows: Vec<Value> = arms
        .iter()
        .zip(table)
        .map(|(arm, row)| {
            let values: Vec<&Value> = order.iter().map(|k| &row[*k]).collect();
            json!({"label": arm, "values": values})
        })
        .collect();
    let times: Vec<f64> = order.iter().map(|k| times[*k]).collect();
    json!({"times": times, "rows": rows})
}

/// Arms given as an object keyed by name, or as one long table of subjects, become a list of groups.
fn list_groups(data: &mut Map<String, Value>) {
    for word in ["arms", "curves", "series", "datasets"] {
        if !data.contains_key("groups") {
            if let Some(groups) = take(data, &[word]) {
                data.insert("groups".to_owned(), groups);
            }
        }
    }
    if let Some(Value::Object(named)) = data.get("groups") {
        let groups: Vec<Value> = named
            .iter()
            .map(|(name, group)| {
                let mut group = match group {
                    Value::Array(points) => Map::from_iter([("points".to_owned(), json!(points))]),
                    Value::Object(group) => group.clone(),
                    other => return other.clone(),
                };
                group.entry("label").or_insert_with(|| json!(name));
                Value::Object(group)
            })
            .collect();
        data.insert("groups".to_owned(), Value::Array(groups));
    }
    if data.contains_key("groups") {
        return;
    }
    let Some(Value::Array(rows)) = take(data, &["data", "subjects", "patients", "rows"]) else {
        return;
    };
    let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
    for row in rows {
        let arm = row.as_object().and_then(|row| find(row, ARMS)).cloned();
        let arm = arm.map_or_else(
            || "All".to_owned(),
            |arm| arm.as_str().map_or_else(|| arm.to_string(), str::to_owned),
        );
        match groups.iter_mut().find(|(name, _)| *name == arm) {
            Some((_, rows)) => rows.push(row),
            None => groups.push((arm, vec![row])),
        }
    }
    let groups = groups
        .into_iter()
        .map(|(label, points)| json!({"label": label, "points": points}));
    data.insert("groups".to_owned(), groups.collect());
}

/// The follow-up a group holds, taken out of it: two lists, or one `{time, event}` for each subject.
fn follow_up(group: &mut Map<String, Value>, name: &str) -> Result<Option<Arm>, String> {
    if let Some(events) = take(group, EVENTS) {
        let times = take(group, TIMES)
            .ok_or_else(|| format!("\"{name}\" has events and no times; give one time for each"))?;
        return Arm::read(&times, &events, name).map(Some);
    }
    let rows = group.get("points").and_then(Value::as_array);
    let Some(rows) = rows.filter(|rows| {
        !rows.is_empty()
            && rows.iter().all(|row| {
                row.as_object()
                    .is_some_and(|row| !row.contains_key("survival") && find(row, EVENTS).is_some())
            })
    }) else {
        return Ok(None);
    };
    let column = |words: &[&str]| {
        let own = |row: &Value| row.as_object().and_then(|row| find(row, words)).cloned();
        Value::Array(
            rows.iter()
                .map(|row| own(row).unwrap_or_default())
                .collect(),
        )
    };
    Arm::read(&column(TIMES), &column(EVENTS), name).map(Some)
}

/// Read the groups and the numbers at risk into the shape the page draws. What was worked out here rather
/// than given comes back as a sentence, since nobody has seen those numbers yet.
pub fn settle(data: &mut Map<String, Value>) -> Result<Option<String>, String> {
    let mut asked = take(data, AT_RISK);
    list_groups(data);
    let title = data.get("xAxisLabel").and_then(Value::as_str);
    let title = title.unwrap_or_default().to_owned();
    let Some(Value::Array(groups)) = data.get_mut("groups") else {
        return Ok(None);
    };
    let mut arms = Vec::new();
    let mut raw = Vec::new();
    let mut beside = Vec::new();
    let mut said = Vec::new();
    for (k, group) in groups.iter_mut().enumerate() {
        let Some(group) = group.as_object_mut() else {
            return Ok(None);
        };
        if !group.contains_key("label") {
            let name = take(group, ARMS).unwrap_or_else(|| json!(format!("Group {}", k + 1)));
            group.insert("label".to_owned(), name);
        }
        let name = match &group["label"] {
            Value::String(name) => name.clone(),
            other => other.to_string(),
        };
        group.insert("label".to_owned(), json!(name));
        beside.extend(take(group, AT_RISK).map(|row| (name.clone(), row)));
        let arm = follow_up(group, &name)?;
        if let Some(arm) = &arm {
            let (points, median) = arm.curve();
            let events = arm.subjects.iter().filter(|(_, event)| *event).count();
            let median = median.map_or_else(|| "not reached".to_owned(), super::spread::short);
            said.push(format!(
                "{name} {events} events in {} subjects, median {median}",
                arm.subjects.len()
            ));
            group.insert("points".to_owned(), Value::Array(points));
        }
        arms.push(name);
        raw.push(arm);
    }
    // Two intervals can be told apart; more cover each other and the curves.
    if arms.len() > 2 {
        for group in groups.iter_mut().zip(&raw).filter(|(_, arm)| arm.is_some()) {
            let points = group.0["points"].as_array_mut().into_iter().flatten();
            for point in points.filter_map(Value::as_object_mut) {
                point.remove("lower");
                point.remove("upper");
            }
        }
    }
    // A row written inside each group, beside times of its own or of the whole table.
    if !beside.is_empty() && asked.as_ref().is_none_or(Value::is_array) {
        let times = asked
            .take()
            .or_else(|| take(data, &["atrisktimes", "risktimes"]));
        let times = times.or_else(|| beside[0].1.get("times").cloned());
        let rows: Map<String, Value> = beside
            .into_iter()
            .map(|(name, row)| match row {
                Value::Object(row) => (name, find(&row, COUNTS).cloned().unwrap_or_default()),
                row => (name, row),
            })
            .collect();
        asked = Some(json!({"times": times, "rows": rows}));
    }
    let all_raw = raw.iter().all(Option::is_some) && !raw.is_empty();
    let table = match asked {
        Some(Value::Bool(false)) => None,
        Some(Value::Bool(true) | Value::String(_)) if !all_raw => return Err(format!(
            "at_risk cannot be worked out from curves: give the numbers, such as {}, or give each \
                 group times and events (1 it happened, 0 censored)",
            json!({"times": [0, 12, 24], "rows": {arms.first().map_or("Drug", String::as_str): [120, 98, 60]}})
        )),
        Some(Value::Null | Value::Bool(true) | Value::String(_)) | None => all_raw.then(|| {
            let last = |arm: &Arm| arm.subjects.last().map_or(0.0, |(t, _)| *t);
            let end = raw.iter().flatten().map(last).fold(0.0, f64::max);
            let times = even_times(end, &title);
            let row = |arm: &Arm| times.iter().map(|t| json!(arm.at_risk(*t))).collect();
            let table: Vec<Vec<Value>> = raw.iter().flatten().map(row).collect();
            ordered(&times, &table, &arms)
        }),
        Some(given) => Some(given_table(given, &arms, &raw)?),
    };
    if let Some(table) = table {
        data.insert("at_risk".to_owned(), table);
    }
    Ok((!said.is_empty())
        .then(|| format!("Worked out from times and events: {}.", said.join("; "))))
}

/// The numbers at risk in the one line that stands for a figure in text.
pub fn details(data: &Value) -> Option<String> {
    let mut data = data.as_object()?.clone();
    settle(&mut data).ok()?;
    data.contains_key("at_risk")
        .then(|| "number at risk".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(data: Value) -> Result<(Value, Option<String>), String> {
        let mut data = data.as_object().unwrap().clone();
        let said = settle(&mut data)?;
        Ok((Value::Object(data), said))
    }

    /// The maintained arm of the leukemia trial that R's `survival` package ships, against its `survfit`.
    #[test]
    fn a_curve_worked_out_here_is_the_one_survfit_gives() {
        let (data, said) = read(json!({"groups": [{
            "label": "Maintained",
            "times": [9, 13, 13, 18, 23, 28, 31, 34, 45, 48, 161],
            "events": [1, 1, 0, 1, 1, 0, 1, 1, 0, 1, 0]
        }]}))
        .unwrap();
        let points = data["groups"][0]["points"].as_array().unwrap();
        let near = |a: &Value, b: f64| (a.as_f64().unwrap() - b).abs() < 6e-4;
        for (time, survival, lower, upper) in [
            (9.0, 0.909, 0.7541, 1.0),
            (13.0, 0.818, 0.6192, 1.0),
            (18.0, 0.716, 0.4884, 1.0),
            (23.0, 0.614, 0.3769, 0.999),
            (31.0, 0.491, 0.2549, 0.946),
            (34.0, 0.368, 0.1549, 0.875),
            (48.0, 0.184, 0.0359, 0.944),
        ] {
            let point = points.iter().find(|p| p["time"] == time).unwrap();
            assert!(
                near(&point["survival"], survival)
                    && near(&point["lower"], lower)
                    && near(&point["upper"], upper),
                "{point}"
            );
        }
        let ticks = points.iter().filter(|p| p["censored"] == true);
        assert_eq!(ticks.count(), 4);
        assert_eq!(
            data["at_risk"],
            json!({"times": [0.0, 50.0, 100.0, 150.0], "rows": [{"label": "Maintained", "values": [11, 1, 1, 1]}]})
        );
        assert_eq!(
            said.unwrap(),
            "Worked out from times and events: Maintained 7 events in 11 subjects, median 31."
        );
        // What was settled once reads back as it is.
        assert_eq!(read(data.clone()).unwrap(), (data, None));
    }

    #[test]
    fn numbers_at_risk_are_read_however_they_are_written() {
        let curve = json!([{"time": 0, "survival": 1}, {"time": 24, "survival": 0.4}]);
        let wants = json!({"times": [0.0, 12.0, 24.0], "rows": [
            {"label": "Drug (n=120)", "values": [120, 98, 60]}, {"label": "Placebo", "values": [118, 80, 41]}
        ]});
        let (drug, placebo) = (json!([120, 98, 60]), json!([118, 80, 41]));
        for (key, given) in [
            (
                "at_risk",
                json!({"times": [0, 12, 24], "rows": {"Drug": drug, "placebo": placebo}}),
            ),
            (
                "atRisk",
                json!({"times": [0, 12, 24], "Placebo": placebo, "Drug": drug}),
            ),
            (
                "risk_table",
                json!({"time": [0, 12, 24], "counts": [drug, placebo]}),
            ),
            (
                "Number at risk",
                json!({"times": [24, 12, 0], "rows": [
                    {"name": "Placebo", "n": [41, 80, 118]}, {"arm": "Drug", "numbers": ["60", 98.0, 120]}
                ]}),
            ),
            (
                "at_risk",
                json!([
                    {"time": 0, "Drug": 120, "Placebo": 118}, {"time": 12, "Drug": 98, "Placebo": 80},
                    {"time": 24, "Drug": 60, "Placebo": 41}
                ]),
            ),
            (
                "at_risk",
                json!([
                    {"time": 0, "arm": "Drug", "n": 120}, {"time": 12, "arm": "Drug", "n": 98},
                    {"time": 24, "arm": "Drug", "n": 60}, {"time": 0, "arm": "Placebo", "n": 118},
                    {"time": 12, "arm": "Placebo", "n": 80}, {"time": 24, "arm": "Placebo", "n": 41}
                ]),
            ),
        ] {
            let mut data = json!({"groups": [
                {"label": "Drug (n=120)", "points": curve}, {"label": "Placebo", "points": curve}
            ]});
            data[key] = given;
            assert_eq!(read(data).unwrap().0["at_risk"], wants, "{key}");
        }
        let inside = json!({"at_risk": [0, 12, 24], "groups": {
            "Drug (n=120)": {"points": curve, "at_risk": drug}, "Placebo": {"points": curve, "n_risk": placebo}
        }});
        assert_eq!(read(inside).unwrap().0["at_risk"], wants);
    }

    #[test]
    fn a_table_that_does_not_fit_the_arms_is_refused_by_name() {
        let curve = json!([{"time": 0, "survival": 1}, {"time": 24, "survival": 0.4}]);
        for (given, says) in [
            (json!({"times": [0, 12], "rows": {"Drug": [120, 98]}}), "at_risk has no row for \"Placebo\""),
            (json!({"times": [0, 12], "rows": {"Drug": [120], "Placebo": [118, 80]}}), "1 numbers for \"Drug\" and 2 times"),
            (json!({"times": [0], "rows": {"Dose": [120], "Placebo": [118]}}), "names \"Dose\"; the arms are \"Drug\", \"Placebo\""),
            (json!({"times": [0], "rows": [[120.5], [118]]}), "holds 120.5 for \"Drug\"; it counts subjects"),
            (json!({"times": [0], "rows": [[120]]}), "1 rows for 2 arms"),
            (json!([120, 98]), "such as {\"times\":[0,12,24],\"rows\":{\"Drug\":[120,98,60],\"Placebo\":[120,98,60]}}"),
            (json!(true), "cannot be worked out from curves"),
        ] {
            let data = json!({"at_risk": given, "groups": [
                {"label": "Drug", "points": curve}, {"label": "Placebo", "points": curve}
            ]});
            let refused = read(data).unwrap_err();
            assert!(refused.contains(says), "{refused}");
        }
    }

    #[test]
    fn follow_up_is_read_from_lists_subjects_or_one_long_table() {
        let (lists, _) = read(json!({"xAxisLabel": "Months", "groups": [
            {"label": "Drug", "times": [5, 20, 30], "events": [true, false, true]},
            {"label": "Placebo", "times": [3, 8, 14], "events": [1, 1, 0]}
        ]}))
        .unwrap();
        assert_eq!(
            lists["at_risk"],
            json!({"times": [0.0, 6.0, 12.0, 18.0, 24.0, 30.0], "rows": [
                {"label": "Drug", "values": [3, 2, 2, 2, 1, 1]}, {"label": "Placebo", "values": [3, 2, 1, 0, 0, 0]}
            ]})
        );
        let (table, _) = read(json!({"xAxisLabel": "Months", "data": [
            {"arm": "Drug", "time": 5, "status": 2}, {"arm": "Placebo", "time": 3, "status": 2},
            {"arm": "Drug", "time": 20, "status": 1}, {"arm": "Placebo", "time": 8, "status": 2},
            {"arm": "Drug", "time": 30, "status": 2}, {"arm": "Placebo", "time": 14, "status": 1}
        ]}))
        .unwrap();
        assert_eq!(table["groups"], lists["groups"]);
        // The table can be left out, or asked for at times of its own.
        let group = json!({"label": "Drug", "times": [5, 20], "events": [1, 0]});
        let (none, _) = read(json!({"at_risk": false, "groups": [group]})).unwrap();
        assert!(none.get("at_risk").is_none());
        let (own, _) = read(json!({"at_risk": {"times": [0, 10]}, "groups": [group]})).unwrap();
        assert_eq!(own["at_risk"]["rows"][0]["values"], json!([2, 1]));
        for (group, says) in [
            (
                json!({"label": "Drug", "times": [5, 20], "events": [1]}),
                "2 times and 1 events",
            ),
            (
                json!({"label": "Drug", "events": [1]}),
                "events and no times",
            ),
            (
                json!({"label": "Drug", "times": [5], "events": [7]}),
                "1 (it happened) or 0 (censored)",
            ),
            (
                json!({"label": "Drug", "times": [-5], "events": [1]}),
                "times from zero on",
            ),
        ] {
            let refused = read(json!({"groups": [group]})).unwrap_err();
            assert!(refused.contains(says), "{refused}");
        }
    }
}
