use super::marks::kinds;
use super::*;

/// The cases `figureCore.test.ts` holds `look.mjs` to.
static CASES: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../figure/look-cases.json")).expect("the shared cases")
});

/// Whole numbers compare equal however they are kept, and key order does not count.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|other| same(v, other)))
        }
        _ => a == b,
    }
}

/// What `look.mjs`'s `check` answers: the look as it was read and the one line, before this side leaves
/// out the rules that matched nothing.
fn read(raw: &Value, kind: &str, payload: &Value) -> (Value, String) {
    let mut issues = Issues::default();
    let Some(look) = normalize(raw, &mut issues) else {
        return (Value::Null, say(&issues.lines(), &[], ""));
    };
    let drawn = Drawn {
        kind,
        payload,
        unprinted: &[],
    };
    let found = findings(&look, drawn);
    let mut lines = issues.lines();
    for line in found.rules.into_iter().map(|(_, s)| s).chain(found.lines) {
        once(&mut lines, line);
    }
    (
        canonical(&look).unwrap_or(Value::Null),
        say(&lines, &found.done, ""),
    )
}

#[test]
fn every_shared_case_reads_as_the_page_reads_it() {
    let mut wrong = Vec::new();
    for case in CASES["cases"].as_array().unwrap() {
        let name = &case["name"];
        let kind = case["kind"].as_str().unwrap();
        let payload = &CASES["payloads"][case["payload"].as_str().unwrap()];
        let raw = case.get("look").unwrap_or(&Value::Null);
        let (canonical, say) = read(raw, kind, payload);
        if !same(&canonical, &case["canonical"]) {
            wrong.push(format!(
                "{name} look\n  {canonical}\n  {}",
                case["canonical"]
            ));
        }
        if say != case["say"] {
            wrong.push(format!("{name} says\n  {say}\n  {}", case["say"]));
        }
        let Some(look) = normalize(raw, &mut Issues::default()) else {
            continue;
        };
        let [light, dark] = Env::both();
        if !case["colors"].is_null() && !case["labels"].is_null() {
            let mut b = Bind::new(&look, kind, payload, light);
            let groups = b.groups();
            let colors = json!(b.colors(groups));
            if colors != case["colors"] {
                wrong.push(format!("{name} colors\n  {colors}\n  {}", case["colors"]));
            }
        }
        for style in case["styles"].as_array().into_iter().flatten() {
            let env = if style["mode"] == "light" {
                light
            } else {
                dark
            };
            let mut b = Bind::new(&look, kind, payload, env);
            let groups = b.groups();
            b.colors(groups);
            let i = style["i"].as_u64().map(|i| i as usize);
            let base = style["base"].as_object().unwrap();
            let out = Value::Object(b.style(style["type"].as_str().unwrap(), i, base));
            if !same(&out, &style["out"]) {
                wrong.push(format!("{name} {style}\n  {out}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The owner's own color words are colors: terracotta and clay land on the style's own terracotta in
/// both modes, and the muted names are read rather than refused.
#[test]
fn terracotta_clay_and_the_muted_names_are_colors() {
    let look = json!({"palette": ["terracotta", "clay"]});
    let look = normalize(&look, &mut Issues::default()).unwrap();
    for (env, mode) in Env::both().iter().zip(["light", "dark"]) {
        let mut b = Bind::new(&look, "chart.bar", &CASES["payloads"]["bar"], env);
        let groups = b.groups();
        let own = STYLE["modes"][mode]["series"][1]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(b.colors(groups), vec![own.clone(), own], "{mode}");
    }
    let words = [
        "terracotta",
        "terra cotta",
        "clay",
        "rust",
        "brick",
        "copper",
        "mustard",
        "sage",
        "moss",
        "slate",
        "denim",
        "mauve",
        "burgundy",
        "sand",
    ];
    for word in words {
        let mut issues = Issues::default();
        let look = normalize(&json!({"palette": [word]}), &mut issues);
        assert!(look.is_some() && issues.lines().is_empty(), "{word}");
    }
}

/// A stored look with a later one laid over it, both as JSON, and what was said of it.
fn merge_looks(stored: Option<&Value>, later: Option<&Value>) -> (Value, Vec<String>) {
    let read = |v: Option<&Value>| v.and_then(|v| normalize(v, &mut Issues::default()));
    let mut issues = Issues::default();
    let merged = merge(read(stored).as_ref(), read(later).as_ref(), &mut issues);
    let merged = merged.as_ref().and_then(canonical).unwrap_or(Value::Null);
    (
        merged,
        issues.0.into_iter().map(|issue| issue.say).collect(),
    )
}

#[test]
fn every_shared_merge_gives_what_the_page_gives() {
    for m in CASES["merges"].as_array().unwrap() {
        let (merged, said) = merge_looks(m.get("stored"), m.get("next"));
        assert!(same(&merged, &m["merged"]), "{}: {merged}", m["name"]);
        if let Some(say) = m.get("say") {
            assert_eq!(json!(said), *say, "{}", m["name"]);
        }
    }
}

#[test]
fn a_stored_look_reads_back_unchanged() {
    for case in CASES["cases"].as_array().unwrap() {
        if case["canonical"].is_null() {
            continue;
        }
        let look = normalize(&case["canonical"], &mut Issues::default()).unwrap();
        let again = canonical(&look).unwrap();
        assert!(
            same(&again, &case["canonical"]),
            "{}: {again}",
            case["name"]
        );
    }
}

#[test]
fn a_rule_that_matched_nothing_is_said_once_and_not_stored() {
    let payload = &CASES["payloads"]["volcano"];
    let first = check(
        Some(&json!({"text": "larger", "rules": [{"marks": "Nobody", "color": "red"}]})),
        None,
        "volcano",
        payload,
    );
    assert!(
        first.say().contains("nothing is named \"Nobody\""),
        "{}",
        first.say()
    );
    assert_eq!(first.look, Some(json!({"text": "x1.2"})));
    let next = check(
        Some(&json!({"legend": "right"})),
        first.look.as_ref(),
        "volcano",
        payload,
    );
    assert_eq!(
        next.say(),
        "Look: now text 1.2 times the default; key right."
    );
    assert_eq!(next.look, Some(json!({"text": "x1.2", "legend": "right"})));
}

#[test]
fn a_rule_the_figure_already_had_is_not_called_by_a_number_the_caller_never_used() {
    let payload = &CASES["payloads"]["volcano"];
    let stored = json!({"rules": [{"marks": "Gone", "color": "red"}]});
    let checked = check(
        Some(&json!({"rules": [{"marks": "AlsoGone", "size": "larger"}]})),
        Some(&stored),
        "volcano",
        payload,
    );
    assert!(
        checked
            .say()
            .contains("a rule this figure already had: nothing is named \"Gone\"")
            && checked
                .say()
                .contains("rule 1: nothing is named \"AlsoGone\""),
        "{}",
        checked.say()
    );
}

/// One rule that found nothing goes; the figure's other rules stay.
#[test]
fn only_the_stored_rule_that_matches_nothing_is_dropped() {
    let payload = &CASES["payloads"]["volcano"];
    let stored =
        json!({"rules": [{"marks": "Gone", "color": "red"}, {"marks": "TP53", "size": "x1.2"}]});
    let checked = check(
        Some(&json!({"legend": "right"})),
        Some(&stored),
        "volcano",
        payload,
    );
    assert_eq!(
        checked.own.unwrap()["rules"],
        json!([{"marks": "TP53", "size": "x1.2"}])
    );
}

/// A report's look lies under each figure's own, and what it cannot do is said once for the report.
#[test]
fn a_reports_look_is_said_once_and_a_figures_own_look_wins() {
    let volcano = &CASES["payloads"]["volcano"];
    let line = json!({"type": "line", "labels": ["a", "b"], "datasets": [{"label": "Cost", "data": [1, 2]}]});
    let given = json!({"text": "larger", "legend": "right", "rules": [
        {"marks": "TP53", "size": "larger"}, {"marks": "Nobody", "color": "navy"}
    ]});
    let report = ReportLook::read(Some(&given), None);
    let own = json!({"text": 18, "rules": [{"marks": "AlsoNobody", "color": "navy"}]});
    let of_report = |given| Asked {
        given,
        report: Some(&report),
        ..Asked::default()
    };
    let first = check_panel(&of_report(Some(&own)), "volcano", volcano);
    let second = check_panel(&of_report(None), "chart.line", &line);
    let page = first.look.clone().unwrap();
    assert_eq!(
        (&page["text"], &page["legend"]),
        (&json!(18), &json!("right"))
    );
    assert_eq!(page["rules"], json!([{"marks": "TP53", "size": "x1.5"}]));
    assert_eq!(first.own, Some(json!({"text": 18})));
    assert_eq!(second.own, None);
    assert_eq!(
        second.look,
        Some(json!({"text": "x1.2", "legend": "right"}))
    );

    let (stored, said) = report.close(&[(1, first), (2, second)]);
    assert_eq!(
        stored.unwrap()["rules"],
        json!([{"marks": "TP53", "size": "x1.5"}]),
        "a rule no figure has the mark for is not kept"
    );
    assert_eq!(said.matches("Nobody\" here").count(), 2, "{said}");
    assert!(
        said.contains("rule 2 of the report's look: nothing is named \"Nobody\""),
        "{said}"
    );
    assert!(
        said.contains("figure 1: rule 1: nothing is named \"AlsoNobody\""),
        "{said}"
    );
    assert!(!said.contains("TP53\" here"), "{said}");
}

/// The receipt says the look there is, not the step that was taken, so the next change starts from it.
#[test]
fn the_receipt_says_the_look_as_it_is_now() {
    let bars = json!({"type": "bar", "labels": ["1 mg", "5 mg", "10 mg", "20 mg"],
        "datasets": [{"label": "IL-6", "data": [4, 9, 21, 26]}]});
    let say = |given: Value, stored: Option<&Value>| {
        let read = check(Some(&given), stored, "chart.bar", &bars);
        (read.say(), read.own)
    };
    let (said, stored) = say(
        json!({"text": "140%", "only": "the two tallest bars"}),
        None,
    );
    assert_eq!(
        said,
        "Look: now text 1.4 times the default; only top 2 (10 mg, 20 mg) in color, the rest gray."
    );
    // The same size said again changes nothing, and a word that compares goes on from it.
    let (again, _) = say(json!({"text": 1.4}), stored.as_ref());
    assert_eq!(again, said);
    let (more, _) = say(json!({"text": "larger"}), stored.as_ref());
    assert!(more.contains("text 1.68 times the default"), "{more}");
    for (given, now) in [
        (json!({}), "the default"),
        (json!({"reset": true}), "the default"),
        (
            json!({"palette": {"IL-6": "navy"}, "legend": "none", "y": {"title": "pg/mL", "max": 30}}),
            "IL-6 navy; no key; y axis \"pg/mL\" to 30",
        ),
        (
            json!({"width": "85mm", "height": "4:3", "preset": "print", "rules": [
                {"marks": "20 mg", "color": "#C0603B", "label": true}, {"marks": "bars", "opacity": 0.5},
                {"marks": {"where": "value < 5"}, "hidden": true}
            ]}),
            "width 85mm; height 0.75 times the width; preset print; 20 mg #C0603B and named; \
             bars opacity 0.5; value < 5 (1 mg) hidden",
        ),
        // What changes nothing here is not called a part of the look.
        (
            json!({"rules": [{"marks": "Nobody", "color": "red"}], "x": "log"}),
            "the default",
        ),
    ] {
        let (said, _) = say(given.clone(), None);
        assert!(
            said.ends_with(&format!("ow {now}.")),
            "{given}\n  {said}\n  {now}"
        );
    }
    let quiet = check(None, None, "chart.bar", &bars);
    assert_eq!(quiet.say(), "", "no look was asked for and none is there");
}

/// "larger" on one figure of a report goes on from the report's size, and the figure keeps what it came to.
#[test]
fn a_step_on_one_figure_of_a_report_starts_from_the_reports_size() {
    let volcano = &CASES["payloads"]["volcano"];
    let report = ReportLook::read(
        Some(
            &json!({"text": "x1.4", "only": "TP53", "rules": [{"marks": "points", "size": "x1.5"}]}),
        ),
        None,
    );
    let own = json!({"text": "larger", "rules": [{"marks": "points", "size": "larger"}]});
    let asked = |given, stored| Asked {
        given,
        stored,
        report: Some(&report),
        ..Asked::default()
    };
    let first = check_panel(&asked(Some(&own), None), "volcano", volcano);
    let kept = json!({"text": "x1.68", "rules": [{"marks": "points", "size": "x2.25"}]});
    assert_eq!(first.own, Some(kept.clone()));
    let again = check_panel(&asked(None, Some(&kept)), "volcano", volcano);
    assert_eq!(again.look, first.look);
    let (_, said) = report.close(&[(1, first)]);
    assert!(
        said.contains(
            "ow text 1.4 times the default; only TP53 in color, the rest gray; points size 1.5 times \
             the default; figure 1: text 1.68 times the default; points size 2.25 times the default."
        ),
        "{said}"
    );
}

#[test]
fn a_look_can_only_ever_be_numbers_closed_words_and_colors() {
    let payload = &CASES["payloads"]["volcano"];
    for hostile in [
        json!({"color": "url(https://example.org/x)"}),
        json!({"color": "</script><script>alert(1)</script>"}),
        json!({"color": "expression(alert(1))"}),
        json!({"font": "Arial; background: url(x)"}),
        json!({"rules": [{"marks": "all", "edge": "var(--x)", "dash": "1;2"}]}),
        json!({"palette": ["red;}", {"light": "javascript:alert(1)"}]}),
        json!({"legend": "top\"onload=\"x"}),
    ] {
        let checked = check(Some(&hostile), None, "volcano", payload);
        assert_eq!(checked.look, None, "{hostile}");
        assert!(
            checked.say().starts_with("Look: Not applied as asked: "),
            "{hostile}"
        );
        assert!(checked.say().len() < 1500, "{}", checked.say());
    }
}

#[test]
fn a_look_past_any_use_is_cut_or_refused_and_never_slow() {
    let payload = &CASES["payloads"]["volcano"];
    let started = std::time::Instant::now();
    let rules: Vec<Value> = (0..10_000)
        .map(|i| json!({"marks": format!("G{i}"), "color": "red"}))
        .collect();
    let many = check(
        Some(&json!({"text": "larger", "rules": rules})),
        None,
        "volcano",
        payload,
    );
    assert_eq!(many.look, Some(json!({"text": "x1.2"})));
    assert!(
        many.say().contains("only the last 24 rules are used"),
        "{}",
        many.say()
    );

    let rules: Vec<Value> = (0..200)
        .map(|i| json!({"marks": format!("Gene number {i:03}, which is not here"), "color": "red"}))
        .collect();
    let long = check(Some(&json!({"rules": rules})), None, "volcano", payload);
    assert!(
        long.say().contains("dropped") && long.say().contains("only the last 24 rules"),
        "{}",
        long.say()
    );

    let huge = check(
        Some(&json!({"font": "a".repeat(1 << 20)})),
        None,
        "volcano",
        payload,
    );
    assert_eq!(huge.look, None);
    assert!(huge.say().len() < 400, "{}", huge.say());

    let mut deep = json!({"color": "red"});
    for _ in 0..100 {
        deep = json!({ "rules": [deep] });
    }
    let deep = check(Some(&deep), None, "volcano", payload);
    assert_eq!(deep.look, None);
    assert!(deep.say().contains("nested too deeply"), "{}", deep.say());

    // A payload of the size a genome-wide plot has.
    let points: Vec<Value> = (0..60_000)
        .map(|i| json!({"log2fc": (i % 13) as f64 - 6.0, "negLog10P": (i % 97) as f64 / 10.0, "label": format!("G{i}")}))
        .collect();
    let large = json!({ "points": points });
    let look = json!({"rules": [{"marks": {"where": "y > 9", "top": 20}, "label": true}, {"marks": "Nobody", "size": "larger"}]});
    let large = check(Some(&look), None, "volcano", &large);
    assert!(large.say().contains("and 59997 more"), "{}", large.say());
    let took = started.elapsed();
    assert!(took.as_secs() < 20, "{took:?}");
}

/// The marks the plot kit lists for `01` (bars of means, their error bars and the points behind them) and
/// `02` (a scatter with a histogram on each side), which `plotKit.test.ts` holds equal to the kit.
static PLOT_MARKS: LazyLock<[Value; 2]> = LazyLock::new(|| {
    [
        include_str!("../../../tests/fixtures/figure-marks/plot-marks-01.json"),
        include_str!("../../../tests/fixtures/figure-marks/plot-marks-02.json"),
    ]
    .map(|text| serde_json::from_str(text).expect("the plot kit's marks"))
});

/// A plot's look is judged as its page binds it: the entry of its main mark, against the marks it drew.
fn plot_seen(fixture: &Value) -> (String, Value) {
    let main = fixture["main"].as_str().unwrap();
    let seen = json!({"main": main, "marks": fixture["marks"]});
    (format!("plot.{main}"), seen)
}

/// One entry per main mark, each with every mark type the kit makes, walked from `marks` (generic-plot.md 6.1).
#[test]
fn a_plot_has_one_entry_per_main_mark_and_each_takes_every_kit_mark() {
    const TYPES: [&str; 10] = [
        "point", "bar", "line", "area", "cell", "box", "error", "link", "name", "raw",
    ];
    let all: Value = serde_json::from_str(ADAPTERS_JSON).unwrap();
    let plots: Vec<&String> = (all.as_object().unwrap().keys())
        .filter(|kind| kind.starts_with("plot."))
        .collect();
    assert_eq!(plots.len(), 6, "{plots:?}");
    for kind in plots {
        let entry = &all[kind];
        let main = kind.strip_prefix("plot.").unwrap();
        assert_eq!(entry["main"], main, "{kind}");
        assert!(
            entry.get("deferred").is_none(),
            "{kind} is judged, not deferred"
        );
        for axis in ["x", "y"] {
            assert_eq!(
                entry["axes"][axis],
                json!({"mark": main, "field": axis}),
                "{kind}"
            );
        }
        let marks = entry["marks"].as_object().unwrap();
        assert_eq!(marks.keys().collect::<Vec<_>>(), TYPES, "{kind}");
        for (mark, spec) in marks {
            assert_eq!(spec["each"], json!([".marks", mark]), "{kind} {mark}");
            assert_eq!(spec["open"], true, "{kind} {mark}");
            // An open type's fields are its marks' own, so it names none of its own.
            assert!(spec.get("fields").is_none(), "{kind} {mark}");
            let aside = ["error", "raw"].contains(&mark.as_str());
            assert_eq!(
                spec.get("aside").is_some_and(|a| a == true),
                aside,
                "{kind} {mark}"
            );
        }
    }
    // Every mark type the kit listed is one of them.
    for fixture in PLOT_MARKS.iter() {
        for mark in fixture["marks"].as_object().unwrap().keys() {
            assert!(TYPES.contains(&mark.as_str()), "{mark}");
        }
    }
}

/// Every entry finds every mark the kit listed: six bars in `01` through `plot.bar`, every point of `02`
/// through `plot.point`, and none of a type the kit did not draw.
#[test]
fn every_plot_entry_finds_each_mark_the_kit_lists() {
    let look = Look::default();
    let env = &Env::both()[0];
    for fixture in PLOT_MARKS.iter() {
        let (_, seen) = plot_seen(fixture);
        for kind in kinds().filter(|kind| kind.starts_with("plot.")) {
            let mut b = Bind::new(&look, kind, &seen, env);
            for (mark, _) in &marks::adapter(kind).marks {
                let listed = fixture["marks"][mark].as_array().map_or(0, Vec::len);
                assert_eq!(
                    b.found(mark),
                    listed,
                    "{kind} {mark} of {}",
                    fixture["case"]
                );
            }
        }
    }
    let found = |fixture: &Value, mark: &str| {
        let (kind, seen) = plot_seen(fixture);
        Bind::new(&look, &kind, &seen, env).found(mark)
    };
    assert_eq!(found(&PLOT_MARKS[0], "bar"), 6);
    let points = PLOT_MARKS[1]["marks"]["point"].as_array().unwrap().len();
    assert_eq!(points, 320);
    assert_eq!(found(&PLOT_MARKS[1], "point"), points);
}

/// `only: {"top": 3}` on the bars of `01`: nothing is said, and the three smallest means turn gray while
/// their error bars and points keep their color.
#[test]
fn only_the_top_three_bars_of_a_plot_keep_their_color() {
    let (kind, seen) = plot_seen(&PLOT_MARKS[0]);
    let raw = json!({"only": {"top": 3}});
    let checked = check(Some(&raw), None, &kind, &seen);
    assert!(
        checked.lines.is_empty() && checked.done.is_empty(),
        "{}",
        checked.say()
    );
    let look = normalize(&raw, &mut Issues::default()).unwrap();
    let base = Map::from_iter([("color".to_string(), json!("#5083B2"))]);
    for (mode, env) in ["light", "dark"].into_iter().zip(Env::both()) {
        let mut b = Bind::new(&look, &kind, &seen, env);
        let groups = b.groups();
        b.colors(groups);
        let mut gray = Vec::new();
        for (i, bar) in PLOT_MARKS[0]["marks"]["bar"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            if b.style("bar", Some(i), &base)["color"] != base["color"] {
                gray.push(format!(
                    "{} {}",
                    bar["name"].as_str().unwrap(),
                    bar["group"].as_str().unwrap()
                ));
            }
        }
        assert_eq!(gray, ["WT Vehicle", "WT Drug", "Het Drug"], "{mode}");
        for mark in ["error", "raw"] {
            for i in 0..b.found(mark) {
                assert_eq!(b.style(mark, Some(i), &base), base, "{mark} {i}");
            }
        }
    }
}

#[test]
fn the_reference_for_a_kind_lists_every_mark_type_it_has() {
    for kind in kinds() {
        let text = reference(kind);
        for (mark, _) in &marks::adapter(kind).marks {
            assert!(
                text.lines()
                    .nth(1)
                    .is_some_and(|line| line.contains(mark.as_str())),
                "{kind} does not list {mark}"
            );
        }
        assert!(text.contains("okabe-ito"), "{kind}");
    }
    // A figure with axes gets the long form; its length is what a model pays when it asks.
    let volcano = reference("volcano");
    assert!(volcano.len() < 3_400, "{}", volcano.len());
}

/// Looks made at random by `look.mjs` itself, with what it answered, at a path named by the caller. A run
/// of it is how a change to either side is compared past the shared cases.
#[test]
#[ignore = "reads BIOROUTER_LOOK_FUZZ, a file of looks and what look.mjs says about them"]
fn random_looks_read_as_the_page_reads_them() {
    let path = std::env::var("BIOROUTER_LOOK_FUZZ").expect("BIOROUTER_LOOK_FUZZ");
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut wrong = 0;
    let all = cases["cases"].as_array().unwrap();
    for case in all {
        let kind = case["kind"].as_str().unwrap();
        let payload = &cases["payloads"][kind];
        let (canonical, say) = read(&case["look"], kind, payload);
        if !same(&canonical, &case["canonical"]) || say != case["say"] {
            wrong += 1;
            if wrong <= 12 {
                println!(
                    "{kind} {}\n  rust {canonical}\n  page {}\n  rust {say}\n  page {}",
                    case["look"], case["canonical"], case["say"]
                );
            }
        }
    }
    let merges = cases["merges"].as_array().unwrap();
    for m in merges {
        let (merged, said) = merge_looks(Some(&m["stored"]), Some(&m["next"]));
        let told = m.get("say").is_none_or(|say| *say == json!(said));
        if !same(&merged, &m["merged"]) || !told {
            wrong += 1;
            if wrong <= 12 {
                println!("merge {m}\n  rust {merged}");
            }
        }
    }
    assert_eq!(wrong, 0, "of {}", all.len() + merges.len());
}

/// Every `{...}` written in a line of text, as JSON.
fn objects_in(line: &str) -> Vec<Value> {
    let (mut out, mut depth, mut start) = (Vec::new(), 0, 0);
    for (at, c) in line.char_indices() {
        match c {
            '{' => {
                if depth == 0 {
                    start = at;
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    out.extend(
                        line.get(start..=at)
                            .and_then(|text| serde_json::from_str::<Value>(text).ok()),
                    );
                }
            }
            _ => {}
        }
    }
    out
}

/// What `describe_figure` gives for a look with no kind names every setting look-words.json has, each with
/// what it takes; its mark words are mark words, and the settings named for marks it shows are read as rules.
#[test]
fn the_words_for_any_kind_name_every_setting_a_look_takes() {
    let text = reference_any();
    for key in &W.keys.look {
        let named = regex::Regex::new(&format!(r"(?m)(^|[\s(]){key}[:,]")).unwrap();
        assert!(named.is_match(&text), "{key} is not named: {text}");
    }
    let in_a_rule = text
        .lines()
        .find(|line| line.starts_with("In a rule:"))
        .unwrap();
    for key in &W.keys.set {
        assert!(in_a_rule.contains(key.as_str()), "{key}: {in_a_rule}");
    }
    for word in marks::ANY_MARK_WORDS {
        assert!(
            marks::mark_type_of(word).is_some(),
            "{word} is no mark word"
        );
    }
    let shown = text
        .lines()
        .find(|line| line.starts_with("A mark word is also a setting"))
        .unwrap();
    let examples = objects_in(shown);
    assert_eq!(examples.len(), 3, "{shown}");
    for example in examples {
        let mut issues = Issues::default();
        let look = normalize(&example, &mut issues).expect("a look");
        assert!(issues.lines().is_empty(), "{example}: {:?}", issues.lines());
        assert_eq!(look.rules.len(), 1, "{example}");
    }
}

/// A setting named for marks, as a model writes it, is the rule it would have written, in either spelling
/// and with the change in its name; one whose meaning is not plain is said with the rule to write instead.
#[test]
fn a_setting_named_for_marks_is_read_as_its_rule() {
    let rule_of = |look: Value| {
        let mut issues = Issues::default();
        let read =
            normalize(&look, &mut issues).map(|look| canonical(&look).unwrap_or(Value::Null));
        (read.unwrap_or(Value::Null), issues.lines())
    };
    for (look, rule) in [
        (
            json!({"error_bars": false}),
            json!({"marks": "error bars", "hidden": true}),
        ),
        (
            json!({"errorBars": "thicker"}),
            json!({"marks": "error bars", "width": "x1.5"}),
        ),
        (
            json!({"error-bars": "hide"}),
            json!({"marks": "error bars", "hidden": true}),
        ),
        (
            json!({"error_bar_width": 2}),
            json!({"marks": "error bar", "width": 2}),
        ),
        (
            json!({"points": "terracotta"}),
            json!({"marks": "points", "color": "terracotta"}),
        ),
        (
            json!({"caption": false}),
            json!({"marks": "caption", "hidden": true}),
        ),
        (
            json!({"title": "larger"}),
            json!({"marks": "title", "size": "x1.5"}),
        ),
        (
            json!({"lines": "dashed"}),
            json!({"marks": "lines", "dash": "6 4"}),
        ),
        (
            json!({"points": "triangle"}),
            json!({"marks": "points", "shape": "triangle"}),
        ),
        (
            json!({"bars": "terracotta"}),
            json!({"marks": "bars", "color": "terracotta"}),
        ),
        (
            json!({"raw points": {"size": "smaller", "opacity": 0.5}}),
            json!({"marks": "raw points", "size": "x0.7", "opacity": 0.5}),
        ),
    ] {
        let (read, said) = rule_of(look.clone());
        assert_eq!(read, json!({"rules": [rule]}), "{look}");
        assert!(said.is_empty(), "{look}: {said:?}");
    }
    // Still the setting it always was.
    assert_eq!(
        rule_of(json!({"bars": "sideways"})).0,
        json!({"bars": "sideways"})
    );
    // A rule written as one wins over a setting named for the same marks.
    let (read, _) =
        rule_of(json!({"points": "navy", "rules": [{"marks": "points", "color": "gold"}]}));
    assert_eq!(
        read["rules"],
        json!([{"marks": "points", "color": "navy"}, {"marks": "points", "color": "gold"}])
    );
    for (look, said) in [
        (
            json!({"error_bars": "sparkly"}),
            r#""error_bars": "sparkly" was not read; to change the error bars, write a rule, such as {"rules": [{"marks": "error bars", "hidden": true}]}"#,
        ),
        (
            json!({"points": {"top": 3, "color": "red"}}),
            r#""points" was not read; to change some of the points, write a rule, such as {"rules": [{"marks": {"mark": "points", "top": 3}, "color": "navy"}]}"#,
        ),
        (
            json!({"title": "Response by dose"}),
            r#""title" is not a look setting: the title is the figure's own text (the title argument); its look is a rule such as {"marks": "title", "size": "larger"}"#,
        ),
    ] {
        let (read, lines) = rule_of(look.clone());
        assert_eq!(read, Value::Null, "{look}");
        assert_eq!(lines, [said], "{look}");
    }
    // Every example these sentences give is a look that is read whole.
    for line in [
        rule_of(json!({"error_bars": "sparkly"})).1,
        rule_of(json!({"points": {"top": 3}})).1,
        rule_of(json!(42)).1,
        rule_of(json!({"sparkle": true})).1,
        rule_of(json!("make it nicer")).1,
        rule_of(json!({"rules": [{"marks": "TP53"}]})).1,
    ]
    .concat()
    {
        let examples = objects_in(&line);
        assert!(!examples.is_empty(), "{line}");
        for example in examples {
            let whole = if example.get("marks").is_some() {
                json!({ "rules": [example] })
            } else {
                example
            };
            let (read, said) = rule_of(whole.clone());
            assert!(
                read.is_object() && said.is_empty(),
                "{line}: {whole} gives {said:?}"
            );
        }
    }
}
