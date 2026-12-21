//! Compact table and mark bindings for the same offline renderer as native Vega-Lite.

use chrono::{DateTime, NaiveDate};
use serde::{de::IgnoredAny, Deserialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Chart<'a> {
    #[serde(borrow)]
    fields: Vec<&'a str>,
    // Validate cells in place before allocating the expanded table.
    #[serde(rename = "rows")]
    _rows: IgnoredAny,
    layers: Vec<Layer<'a>>,
    title: Option<&'a str>,
    subtitle: Option<&'a str>,
    #[serde(default)]
    types: BTreeMap<&'a str, &'a str>,
    #[serde(default)]
    labels: BTreeMap<&'a str, &'a str>,
    facet: Option<&'a str>,
    columns: Option<usize>,
    width: Option<usize>,
    height: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Layer<'a> {
    mark: &'a str,
    x: Option<&'a str>,
    y: Option<&'a str>,
    x2: Option<&'a str>,
    y2: Option<&'a str>,
    color: Option<&'a str>,
    text: Option<&'a str>,
    shape: Option<&'a str>,
    size: Option<&'a str>,
    dash: Option<&'a str>,
}

struct Field<'a> {
    index: usize,
    kind: &'a str,
    title: Option<&'a str>,
    nullable: bool,
}

type Fields<'a> = BTreeMap<&'a str, Field<'a>>;

fn discrete(kind: &str) -> bool {
    matches!(kind, "nominal" | "ordinal")
}

fn utc_ms(s: &str) -> Option<i64> {
    if s.len() == 10 {
        let day = NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?;
        Some(day.and_hms_opt(0, 0, 0)?.and_utc().timestamp_millis())
    } else {
        let instant = DateTime::parse_from_rfc3339(s).ok()?;
        (instant.timestamp_subsec_millis() < 1000).then(|| instant.timestamp_millis())
    }
}

impl Field<'_> {
    // Different JSON spellings of the same coordinate occupy one band in Vega.
    fn key(&self, row: &Value) -> String {
        let value = &row[self.index];
        if self.kind == "temporal" {
            if let Some(ms) = value.as_str().and_then(utc_ms) {
                return ms.to_string();
            }
        }
        match value.as_f64() {
            Some(0.0) => "0".into(),
            Some(n) => n.to_string(),
            None => value.to_string(),
        }
    }
}

fn fields<'a>(chart: &Chart<'a>, rows: &[Value]) -> Result<Fields<'a>, String> {
    if rows
        .iter()
        .any(|r| r.as_array().map(Vec::len) != Some(chart.fields.len()))
    {
        return Err("Each row must be an array with one value per field, in field order.".into());
    }
    let mut fields = BTreeMap::new();
    // The worker accepts at most 2 MiB including the theme and generated encodings.
    let mut bytes = 0;
    for (index, &name) in chart.fields.iter().enumerate() {
        if name.trim().is_empty()
            || name.len() > 128
            || name.contains(['.', '[', ']', '\\'])
            || name.chars().any(char::is_control)
            || matches!(name, "__proto__" | "constructor" | "prototype")
            || fields.contains_key(name)
        {
            return Err(
                "Use unique short field names without paths, brackets or reserved keys.".into(),
            );
        }
        let sample = rows
            .iter()
            .map(|r| &r[index])
            .find(|v| !v.is_null())
            .ok_or_else(|| format!("Field {} has no values.", index + 1))?;
        let mut nullable = false;
        bytes += rows.len() * (2 * name.len() + 6);
        for row in rows {
            let value = &row[index];
            bytes += match value {
                Value::Number(n)
                    if n.as_f64().is_some_and(|v| {
                        v.is_finite() && (n.is_f64() || v.abs() < 9_007_199_254_740_992.0)
                    }) =>
                {
                    24
                }
                Value::String(s) if s.len() <= 1024 => value.to_string().len(),
                Value::Bool(_) | Value::Null => 5,
                _ => {
                    return Err(format!(
                        "Field {} needs scalar values. Send large integer IDs as strings.",
                        index + 1
                    ))
                }
            };
            if bytes > 1024 * 1024 {
                return Err("The expanded table is too large. Use fewer or shorter fields or split the figure.".into());
            }
            if value.is_null() {
                nullable = true;
            } else if std::mem::discriminant(sample) != std::mem::discriminant(value) {
                return Err(format!(
                    "Field {} mixes value types. Use one type per column.",
                    index + 1
                ));
            }
        }
        let numeric = sample.is_number();
        let kind = chart.types.get(name).copied().unwrap_or(if numeric {
            "quantitative"
        } else {
            "nominal"
        });
        match kind {
            "quantitative" if numeric => {}
            "nominal" | "ordinal" => {}
            "temporal" if rows.iter().all(|row| row[index].as_str().and_then(utc_ms).is_some()) => {}
            _ => return Err(format!("Check field {}. Use nominal, ordinal, quantitative for numbers or temporal for ISO dates.", index + 1)),
        }
        fields.insert(
            name,
            Field {
                index,
                kind,
                title: chart.labels.get(name).copied(),
                nullable,
            },
        );
    }
    if chart
        .types
        .keys()
        .chain(chart.labels.keys())
        .any(|name| !fields.contains_key(name))
    {
        return Err("Each types or labels key must name an existing field.".into());
    }
    Ok(fields)
}

impl Layer<'_> {
    fn encode(
        &self,
        fields: &Fields<'_>,
        rows: &[Value],
        facet: Option<&Field<'_>>,
    ) -> Result<Value, String> {
        let single_axis = match self.mark {
            "rule" | "tick" => true,
            "point" | "line" | "text" | "bar" | "area" | "rect" => false,
            _ => return Err("Use point, line, rule, text, bar, area, rect or tick.".into()),
        };
        if self.x.is_none() && self.y.is_none() {
            return Err("Supply x or y.".into());
        }
        if !single_axis && (self.x.is_none() || self.y.is_none()) {
            return Err("Supply both x and y.".into());
        }
        if self.x2.is_some() && self.y2.is_some() && matches!(self.mark, "bar" | "area") {
            return Err("Use a single interval axis on bars and areas.".into());
        }
        if self.text.is_some() != (self.mark == "text")
            || (self.shape.is_some() || self.size.is_some()) && self.mark != "point"
            || self.dash.is_some() && !matches!(self.mark, "line" | "rule")
        {
            return Err(
                "Bind text on text marks, shape and size on points, and dash on lines or rules."
                    .into(),
            );
        }
        let mut layer = json!({"mark":self.mark, "encoding":{}});
        for (channel, name) in [
            ("x", self.x),
            ("y", self.y),
            ("color", self.color),
            ("text", self.text),
            ("shape", self.shape),
            ("size", self.size),
            ("strokeDash", self.dash),
        ] {
            let Some(name) = name else { continue };
            let field = fields
                .get(name)
                .ok_or_else(|| format!("{channel} must name an existing field."))?;
            if field.nullable {
                if channel != "text" {
                    return Err(format!("Missing values on {channel}. Use native Vega-Lite to specify how to handle them."));
                }
                layer["transform"] = json!([{"filter":{"not":{"field":name, "equal":null}}}]);
            }
            if matches!(channel, "shape" | "strokeDash") && !discrete(field.kind) {
                return Err("Use nominal or ordinal fields for shape and dash.".into());
            }
            if channel == "size"
                && (field.kind != "quantitative"
                    || rows
                        .iter()
                        .any(|row| row[field.index].as_f64() <= Some(0.0)))
            {
                return Err("Point size must reference positive quantitative values.".into());
            }
            let mut def = json!({"field":name, "type":field.kind});
            if let Some(title) = field.title {
                def["title"] = json!(title);
            }
            if matches!(channel, "x" | "y") {
                if self.mark == "rect"
                    && !discrete(field.kind)
                    && ((channel == "x" && self.x2.is_none())
                        || (channel == "y" && self.y2.is_none()))
                {
                    return Err("Use ordinal or nominal matrix coordinates, or supply both numeric bounds of each continuous rectangle axis.".into());
                }
                if field.kind == "temporal" {
                    def["scale"] = json!({"type":"utc"});
                }
                // Group color must never turn separate measurements into cumulative sums.
                if matches!(self.mark, "area" | "bar") && field.kind == "quantitative" {
                    def["stack"] = Value::Null;
                }
            }
            layer["encoding"][channel] = def;
        }
        for (channel, lower, upper) in [("x2", self.x, self.x2), ("y2", self.y, self.y2)] {
            let Some(upper) = upper else { continue };
            let pair = lower
                .and_then(|name| fields.get(name))
                .zip(fields.get(upper));
            let Some((lo, hi)) = pair else {
                return Err(format!("Bind both fields of the {channel} interval."));
            };
            if !matches!(self.mark, "rule" | "area" | "rect" | "bar")
                || lo.kind != "quantitative"
                || hi.kind != "quantitative"
                || hi.nullable
                || rows
                    .iter()
                    .any(|row| row[lo.index].as_f64() > row[hi.index].as_f64())
            {
                return Err(format!("Use {channel} on a rule, area, rect or bar with numeric bounds in lower, upper order."));
            }
            layer["encoding"][channel] = json!({"field":upper});
        }
        if self.mark == "area" && (self.x2.is_some() || self.y2.is_some()) {
            layer["mark"] = json!({"type":"area", "opacity":0.23});
        }
        self.validate_groups(fields, rows, facet)?;
        Ok(layer)
    }

    fn validate_groups(
        &self,
        fields: &Fields<'_>,
        rows: &[Value],
        facet: Option<&Field<'_>>,
    ) -> Result<(), String> {
        let bindings = match self.mark {
            "rect" => [self.x, self.y, self.x2, self.y2],
            // Vega splits paths by color and dash even for quantitative
            // encodings. A lone vertex in one such group is invisible.
            "line" | "area" => [self.color, self.dash, None, None],
            _ => return Ok(()),
        };
        let groups = bindings.map(|name| name.map(|g| &fields[g]));
        let mut counts = BTreeMap::new();
        for row in rows {
            let key = (
                facet.map(|f| f.key(row)),
                groups.map(|f| f.map(|field| field.key(row))),
            );
            *counts.entry(key).or_insert(0) += 1;
        }
        if self.mark == "rect" {
            if counts.values().any(|&count| count > 1) {
                return Err("Multiple rows occupy the same cell. Facet the data or supply a single value for each cell.".into());
            }
        } else if counts.values().any(|&count| count < 2) {
            return Err("Each line or area needs at least two rows per facet, color and dash. Use points for individual observations.".into());
        }
        Ok(())
    }
}

// Layers share a scale. A short rule must not force daily ticks over years
// of measurements or strip the time of day off another layer's labels.
fn calendar_axis(
    channel: &str,
    layers: &[Value],
    fields: &Fields<'_>,
    rows: &[Value],
) -> Option<Value> {
    let mut first = i64::MAX;
    let mut last = i64::MIN;
    for layer in layers {
        let def = &layer["encoding"][channel];
        if def["type"] != "temporal" {
            continue;
        }
        let field = fields.get(def["field"].as_str()?)?;
        for row in rows {
            let date = row[field.index].as_str()?;
            if date.len() != 10 {
                return None;
            }
            let ms = utc_ms(date)?;
            first = first.min(ms);
            last = last.max(ms);
        }
    }
    if first > last {
        return None;
    }
    let mut axis = json!({"format":"%b %d, %Y", "labelOverlap":"greedy"});
    if last - first <= 31 * 86_400_000_i64 {
        axis["tickCount"] = json!("day");
    }
    Some(axis)
}

// A colored bar must not cover a second group at the same category. Keep the
// group's error bars, points and labels centered on the same band.
fn group_bars(
    chart: &Chart<'_>,
    fields: &Fields<'_>,
    rows: &[Value],
    layers: &mut [Value],
    facet: Option<&Field<'_>>,
) -> Result<(), String> {
    let mut bars = chart.layers.iter().filter(|l| l.mark == "bar");
    let Some(bar) = bars.next() else {
        return Ok(());
    };
    if bars.next().is_some() {
        return Err("Multiple bar layers can hide observations. Use one bar layer with a row per group and color bound to the group, or native Vega-Lite with explicit offsets.".into());
    }
    let (Some(x), Some(y)) = (bar.x, bar.y) else {
        return Err("Supply both x and y for bars.".into());
    };
    let (axis, offset, category, measure) =
        if bar.x2.is_some() || (bar.y2.is_none() && fields[y].kind != "quantitative") {
            ("y", "yOffset", y, x)
        } else {
            ("x", "xOffset", x, y)
        };
    if fields[measure].kind != "quantitative" {
        return Err("Bars require a quantitative measurement.".into());
    }
    let position = &fields[category];
    let group = bar
        .color
        .filter(|&name| discrete(position.kind) && discrete(fields[name].kind));
    let mut bands = BTreeMap::<_, BTreeSet<_>>::new();
    for row in rows {
        let key = (facet.map(|f| f.key(row)), position.key(row));
        let band = bands.entry(key).or_default();
        if !band.insert(group.map(|g| fields[g].key(row))) {
            return Err("Bars would hide observations. Use distinct categories and group colors, facet the data or show individual points.".into());
        }
    }
    let Some(group) = group.filter(|_| bands.values().any(|v| v.len() > 1)) else {
        return Ok(());
    };
    for layer in layers {
        let enc = &mut layer["encoding"];
        if enc[axis]["field"] == category {
            enc[offset] = json!({"field":group,"type":fields[group].kind});
        }
    }
    Ok(())
}

fn parse_chart(input: &Value) -> Result<(Chart<'_>, &[Value]), String> {
    let rows = input["rows"]
        .as_array()
        .ok_or("Supply rows as an array of arrays.")?;
    let count = |key: &str| input[key].as_array().map_or(0, Vec::len);
    if rows.is_empty()
        || !(1..=32).contains(&count("fields"))
        || !(1..=12).contains(&count("layers"))
        || rows.len() * count("layers") > 3500
        || rows.len() * count("fields") > 32_768
    {
        return Err(
            "Supply 1–32 fields, 1–12 layers and rows totaling at most 3500 marks and 32768 cells."
                .into(),
        );
    }
    if ["types", "labels"].iter().any(|&key| {
        input[key]
            .as_object()
            .is_some_and(|map| map.len() > count("fields"))
    }) {
        return Err("Each types or labels key must name an existing field.".into());
    }
    let chart = Chart::deserialize(input).map_err(|_| "Use fields, rows and layers. Each layer binds a mark to field names. See describe_figure for the available options.")?;
    if chart
        .title
        .into_iter()
        .chain(chart.subtitle)
        .chain(chart.labels.values().copied())
        .any(|s| s.trim().is_empty() || s.len() > 256)
        || [chart.width, chart.height]
            .into_iter()
            .flatten()
            .any(|n| !(48..=1200).contains(&n))
    {
        return Err(
            "Use short nonempty titles and labels, and dimensions between 48 and 1200 px.".into(),
        );
    }
    Ok((chart, rows))
}

fn compile_panels(chart: &Chart<'_>, rows: &[Value]) -> Result<Value, String> {
    let fields = fields(chart, rows)?;
    let facet = chart
        .facet
        .map(|name| {
            fields
                .get(name)
                .filter(|f| !f.nullable)
                .ok_or("Facet must name a field with no missing values.")
        })
        .transpose()?;
    let mut panel = json!({});
    let mut layers = chart
        .layers
        .iter()
        .enumerate()
        .map(|(i, layer)| {
            layer
                .encode(&fields, rows, facet)
                .map_err(|e| format!("Layer {}. {e}", i + 1))
        })
        .collect::<Result<Vec<_>, _>>()?;
    group_bars(chart, &fields, rows, &mut layers, facet)?;
    for channel in ["x", "y"] {
        if let Some(axis) = calendar_axis(channel, &layers, &fields, rows) {
            for layer in &mut layers {
                if layer["encoding"][channel]["type"] == "temporal" {
                    layer["encoding"][channel]["axis"] = axis.clone();
                }
            }
        }
    }
    panel["layer"] = Value::Array(layers);
    let spec = if let Some(field) = facet {
        let name = chart.fields[field.index];
        let groups = rows
            .iter()
            .map(|r| field.key(r))
            .collect::<BTreeSet<_>>()
            .len();
        let columns = chart
            .columns
            .unwrap_or(if groups > 4 { 3 } else { groups.min(2) });
        if !(1..=3).contains(&columns) || groups > columns * 3 {
            return Err("Use up to three facet columns and three rows of panels.".into());
        }
        panel["width"] = json!(chart.width.unwrap_or(570 / columns));
        panel["height"] = json!(chart
            .height
            .unwrap_or((480 / groups.div_ceil(columns)).min(310)));
        let kind = chart.types.get(name).copied().unwrap_or("nominal");
        let mut chart = json!({"facet":{"field":name,"type":kind},"columns":columns});
        if let Some(title) = field.title {
            chart["facet"]["title"] = json!(title);
        }
        chart["spec"] = panel;
        chart
    } else {
        if chart.columns.is_some() {
            return Err("Use columns only with a facet field.".into());
        }
        if let Some(width) = chart.width {
            panel["width"] = json!(width);
        }
        if let Some(height) = chart.height {
            panel["height"] = json!(height);
        }
        panel
    };
    Ok(spec)
}

pub(super) fn compile(input: &Value) -> Result<Value, String> {
    let (chart, rows) = parse_chart(input)?;
    let mut spec = compile_panels(&chart, rows)?;
    match (chart.title, chart.subtitle) {
        (Some(title), Some(subtitle)) => spec["title"] = json!({"text":title, "subtitle":subtitle}),
        (Some(title), None) => spec["title"] = json!(title),
        (None, Some(_)) => return Err("Supply a title with the subtitle.".into()),
        (None, None) => {}
    }
    spec["data"]["values"] = Value::Array(
        rows.iter()
            .map(|row| {
                Value::Object(
                    chart
                        .fields
                        .iter()
                        .enumerate()
                        .map(|(i, &name)| (name.to_owned(), row[i].clone()))
                        .collect(),
                )
            })
            .collect(),
    );
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series() -> Value {
        json!({
            "fields":["day", "level", "arm", "lo", "hi", "note"],
            "rows":[[1, 7, "A", 5, 8, null], [2, 9.5, "A", 8, 11, "Peak"]],
            "labels":{"level":"Concentration (mg/L)"},
            "layers":[
                {"mark":"area","x":"day","y":"lo","y2":"hi","color":"arm"},
                {"mark":"line","x":"day","y":"level","dash":"arm","color":"arm"},
                {"mark":"point","x":"day","y":"level","shape":"arm","size":"hi"},
                {"mark":"text","x":"day","y":"level","text":"note"}
            ]
        })
    }

    #[test]
    fn one_table_retains_every_measurement_and_bound_across_layers() {
        let mut input = series();
        input["title"] = json!("Concentration over time");
        input["subtitle"] = json!("Shading shows the measured range.");
        let spec = compile(&input).unwrap();
        assert_eq!(spec["title"]["text"], input["title"]);
        assert_eq!(spec["title"]["subtitle"], input["subtitle"]);
        for (i, row) in input["rows"].as_array().unwrap().iter().enumerate() {
            for (j, field) in input["fields"].as_array().unwrap().iter().enumerate() {
                assert_eq!(row[j], spec["data"]["values"][i][field.as_str().unwrap()]);
            }
        }
        let layers = &spec["layer"];
        assert_eq!(layers[0]["encoding"]["y2"], json!({"field":"hi"}));
        assert_eq!(layers[0]["encoding"]["y"]["stack"], Value::Null);
        assert_eq!(layers[1]["encoding"]["y"]["title"], "Concentration (mg/L)");
        assert_eq!(layers[1]["encoding"]["strokeDash"]["field"], "arm");
        assert_eq!(layers[2]["encoding"]["shape"]["type"], "nominal");
        assert_eq!(layers[2]["encoding"]["size"]["type"], "quantitative");
        assert!(layers[2].get("transform").is_none());
        assert_eq!(
            layers[3]["transform"][0]["filter"],
            json!({"not":{"field":"note", "equal":null}})
        );
        assert!(input.to_string().len() < spec.to_string().len());
    }

    #[test]
    fn facets_share_a_table_and_preserve_declared_types_and_units() {
        let input = json!({
            "fields":["Visit date","Arm ID","rate"],"types":{"Visit date":"temporal","Arm ID":"nominal"},
            "rows":[["2024-02-29",1,45],["2024-03-08",2,61]],
            "layers":[{"mark":"bar","x":"Visit date","y":"rate","color":"Arm ID"}],
            "title":"Recovery","labels":{"rate":"Rate (%)"},"width":250,"facet":"Arm ID"
        });
        let spec = compile(&input).unwrap();
        assert_eq!(spec["columns"], 2);
        assert_eq!(spec["title"], "Recovery");
        assert_eq!(spec["facet"]["field"], "Arm ID");
        assert_eq!(spec["spec"]["width"], 250);
        assert_eq!(spec["data"]["values"][0]["Visit date"], "2024-02-29");
        let encoding = &spec["spec"]["layer"][0]["encoding"];
        assert_eq!(encoding["x"]["scale"]["type"], "utc");
        assert_eq!(encoding["color"]["type"], "nominal");
        assert_eq!(encoding["y"]["title"], "Rate (%)");
        assert_eq!(encoding["y"].get("stack"), Some(&Value::Null));
    }

    #[test]
    fn calendar_dates_do_not_label_both_midnight_and_noon() {
        let mut input = json!({
            "fields":["date","value"],"types":{"date":"temporal"},
            "rows":[["2024-02-29",1],["2024-03-01",2]],
            "layers":[{"mark":"line","x":"date","y":"value"}]
        });
        let axis =
            |chart: &Value| compile(chart).unwrap()["layer"][0]["encoding"]["x"]["axis"].clone();
        assert_eq!(axis(&input)["tickCount"], "day");
        input["rows"][1][0] = json!("2026-03-01");
        assert!(axis(&input).get("tickCount").is_none());
        input["rows"][1][0] = json!("2024-02-29T12:00:00Z");
        assert!(axis(&input).is_null());
    }

    #[test]
    fn calendar_ticks_cover_the_shared_domain_across_layers() {
        let mut input = json!({
            "fields":["date","event","value"],
            "types":{"date":"temporal","event":"temporal"},
            "rows":[["2000-01-01","2024-03-01",1],["2026-01-01","2024-03-01",2]],
            "layers":[{"mark":"rule","x":"event"},{"mark":"line","x":"date","y":"value"}]
        });
        let spec = compile(&input).unwrap();
        for layer in spec["layer"].as_array().unwrap() {
            let axis = &layer["encoding"]["x"]["axis"];
            assert_eq!(axis["labelOverlap"], "greedy");
            assert!(axis.get("tickCount").is_none());
        }
        input["rows"][0][0] = json!("2024-03-01T12:00:00Z");
        let spec = compile(&input).unwrap();
        for layer in spec["layer"].as_array().unwrap() {
            assert!(layer["encoding"]["x"].get("axis").is_none());
        }
    }

    #[test]
    fn daily_ticks_are_bounded_per_axis_on_tall_charts() {
        let mut input = json!({
            "fields":["clock","date"], "types":{"clock":"temporal","date":"temporal"},
            "rows":[["2024-01-01T10:00:00Z","2024-01-01"],["2024-01-01T10:01:00Z","2024-01-09"]],
            "height":1200,"layers":[{"mark":"point","x":"clock","y":"date"}]
        });
        for (end, daily) in [
            ("2024-01-09", true),
            ("2024-02-01", true),
            ("2024-02-02", false),
        ] {
            input["rows"][1][1] = json!(end);
            let spec = compile(&input).unwrap();
            let enc = &spec["layer"][0]["encoding"];
            assert!(enc["x"].get("axis").is_none());
            assert_eq!(enc["y"]["axis"]["tickCount"] == "day", daily);
        }
    }

    #[test]
    fn horizontal_intervals_and_reference_rules_are_composable() {
        let mut input = series();
        input["layers"] = json!([
            {"mark":"rule","x":"lo","x2":"hi","y":"arm"},
            {"mark":"tick","x":"level","y":"arm"},
            {"mark":"rule","x":"day"}
        ]);
        let spec = compile(&input).unwrap();
        assert_eq!(spec["layer"][0]["encoding"]["x2"], json!({"field":"hi"}));
        assert_eq!(spec["layer"][1]["mark"], "tick");
        assert!(spec["layer"][2]["encoding"].get("y").is_none());
    }

    #[test]
    fn grouped_bars_and_intervals_get_matching_offsets() {
        let input = json!({
            "fields":["day","group","mean","lo","hi"],
            "rows":[["Pre","A",42,40,44],["Pre","B",55,50,60]],
            "layers":[
                {"mark":"bar","x":"day","y":"mean","color":"group"},
                {"mark":"rule","x":"day","y":"lo","y2":"hi"},
                {"mark":"rule","y":"mean"}
            ]
        });
        let spec = compile(&input).unwrap();
        let layers = &spec["layer"];
        for i in [0, 1] {
            assert_eq!(layers[i]["encoding"]["xOffset"]["field"], "group");
        }
        assert!(layers[2]["encoding"].get("xOffset").is_none());
    }

    #[test]
    fn separate_bar_layers_cannot_obscure_a_paired_measurement() {
        let input = json!({
            "fields":["arm","before","after"], "rows":[["A",2,9],["B",3,8]],
            "layers":[
                {"mark":"bar","x":"arm","y":"before"},
                {"mark":"bar","x":"arm","y":"after"}
            ]
        });
        let error = compile(&input).unwrap_err();
        assert!(error.contains("row per group") && error.contains("explicit offsets"));
    }

    #[test]
    fn duplicate_bars_are_checked_at_display_coordinates_in_each_facet() {
        let mut input = json!({
            "fields":["level","arm","dose"],
            "rows":[[1,"A",15],[1.0,"B",25]],
            "layers":[{"mark":"bar","y":"level","x":"dose"}],
            "types":{"level":"ordinal"}
        });
        assert!(compile(&input).unwrap_err().contains("hide observations"));
        input["facet"] = json!("arm");
        let spec = compile(&input).unwrap();
        assert!(spec["spec"]["layer"][0]["encoding"]
            .get("yOffset")
            .is_none());
        input["layers"][0]["color"] = json!("arm");
        input["facet"] = Value::Null;
        let spec = compile(&input).unwrap();
        assert_eq!(spec["layer"][0]["encoding"]["yOffset"]["field"], "arm");
    }

    #[test]
    fn refuses_invisible_singleton_paths_and_overlaid_matrix_cells() {
        let mut input = series();
        input["layers"][1]["color"] = json!("day");
        assert!(compile(&input).unwrap_err().contains("at least two rows"));
        input["layers"][1]["color"] = json!("arm");
        input["facet"] = json!("day");
        assert!(compile(&input).unwrap_err().contains("at least two rows"));

        let mut matrix = json!({
            "fields":["i","j","level"], "rows":[[1,1,7],[1,2,14]],
            "layers":[{"mark":"rect","x":"i","y":"j","color":"level"}]
        });
        assert!(compile(&matrix).unwrap_err().contains("matrix"));
        matrix["types"] = json!({"i":"ordinal","j":"ordinal"});
        assert_eq!(compile(&matrix).unwrap()["layer"][0]["mark"], "rect");
        matrix["rows"][1][1] = json!(1);
        assert!(compile(&matrix).unwrap_err().contains("same cell"));
        matrix["facet"] = json!("level");
        assert!(compile(&matrix).is_ok());
    }

    #[test]
    fn refuses_lossy_tables_and_unsupported_instructions_without_repeating_input() {
        for (path, value) in [
            ("/fields/1", json!("day")),
            ("/fields/2", json!("__proto__")),
            ("/fields/2", json!("arm[0]")),
            ("/rows/0", json!([1, 2])),
            ("/rows/0/1", json!("PRIVATE")),
            ("/rows/0/1", Value::Null),
            ("/rows/0/1", json!(9_007_199_254_740_993_u64)),
            ("/rows/0/1", json!({"value":1})),
            ("/rows/0/3", json!(9)),
            ("/rows/0/4", Value::Null),
            ("/layers/0/y2", json!("arm")),
            ("/layers/0/y2", json!("absent")),
            ("/layers/1/mark", json!("image")),
            ("/layers/1/dash", json!("level")),
            ("/layers/1", json!({"mark":"line","href":"PRIVATE"})),
            ("/layers/3/text", json!("absent")),
            ("/labels", json!({"PRIVATE":"other"})),
        ] {
            let mut input = series();
            *input.pointer_mut(path).unwrap() = value;
            let error = compile(&input).unwrap_err();
            assert!(!error.contains("PRIVATE"));
        }
        for (key, value) in [
            ("types", json!({"arm":"temporal"})),
            ("columns", json!(1)),
            ("width", json!(5000)),
            ("facet", json!("absent")),
            ("transform", json!([])),
            ("config", json!({})),
        ] {
            let mut input = series();
            input[key] = value;
            assert!(compile(&input).is_err(), "{key}");
        }
    }

    #[test]
    fn refuses_oversized_expansions_and_excess_panels() {
        let mut input = series();
        input["rows"] = json!(vec![&input["rows"][0]; 900]);
        assert!(compile(&input).is_err());
        input["layers"] = json!([{"mark":"point","x":"day","y":"level"}]);
        input["rows"] = json!(vec![json!([1, 7, "A", 5, 8, "x".repeat(1024)]); 1000]);
        assert!(compile(&input).unwrap_err().contains("expanded table"));
        input["facet"] = json!("arm");
        input["rows"] = Value::Array((0..10).map(|i| json!([1, 7, i, 5, 8, "x"])).collect());
        assert!(compile(&input).unwrap_err().contains("facet columns"));
    }
}
