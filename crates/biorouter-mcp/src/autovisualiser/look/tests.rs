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
        return (Value::Null, say(&issues.lines(), &[]));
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
        say(&lines, &found.done),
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

/// A stored look with a later one laid over it, both as JSON.
fn merge_looks(stored: Option<&Value>, later: Option<&Value>) -> Option<Value> {
    let read = |v: Option<&Value>| v.and_then(|v| normalize(v, &mut Issues::default()));
    let merged = merge(
        read(stored).as_ref(),
        read(later).as_ref(),
        &mut Issues::default(),
    );
    merged.as_ref().and_then(canonical)
}

#[test]
fn every_shared_merge_gives_what_the_page_gives() {
    for m in CASES["merges"].as_array().unwrap() {
        let merged = merge_looks(m.get("stored"), m.get("next")).unwrap_or(Value::Null);
        assert!(same(&merged, &m["merged"]), "{}: {merged}", m["name"]);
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
    assert_eq!(next.say(), "");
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
        let reference = case.get("reference").is_none_or(|r| *r == reference(kind));
        if !same(&canonical, &case["canonical"]) || say != case["say"] || !reference {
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
        let merged = merge_looks(Some(&m["stored"]), Some(&m["next"])).unwrap_or(Value::Null);
        if !same(&merged, &m["merged"]) {
            wrong += 1;
            if wrong <= 12 {
                println!("merge {m}\n  rust {merged}");
            }
        }
    }
    assert_eq!(wrong, 0, "of {}", all.len() + merges.len());
}
