// The figure runtime every page carries, and what a look does on its way through the tools.

/// The example payload of a kind, the one the desktop's picture test draws too.
fn example(kind: FigureKind) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/figures")
        .join(format!("{}.json", kind.slug()));
    let text = std::fs::read_to_string(&path).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["data"].take()
}

/// A figure drawn as the daemon draws it: a plot with its dry run's answer (`fixture_runner`).
async fn figure(call: Value) -> CallToolResult {
    let params = serde_json::from_value(call.clone()).unwrap();
    plot_runner::scoped(
        Some(fixture_runner()),
        A2uiRouter::new().render_figure(Parameters(params)),
    )
    .await
    .unwrap_or_else(|e| panic!("{call}: {}", e.message))
}

async fn report(call: Value) -> CallToolResult {
    let params = serde_json::from_value(call.clone()).unwrap();
    A2uiRouter::new()
        .render_dashboard(Parameters(params))
        .await
        .unwrap_or_else(|e| panic!("{call}: {}", e.message))
}

fn receipt(result: &CallToolResult) -> String {
    result.content[1].as_text().unwrap().text.clone()
}

/// Every text a figure comes with, the description that stands for it included.
fn all_text(result: &CallToolResult) -> String {
    let texts = result
        .content
        .iter()
        .filter_map(|content| content.as_text());
    texts
        .map(|text| text.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The line of the receipt on the look, which a structured client and a script get too.
fn whole_look_line(result: &CallToolResult) -> Option<String> {
    let receipt = receipt(result);
    let line = receipt.lines().find(|line| line.starts_with("Look: "));
    let structured = &result.structured_content.as_ref().unwrap()["look"];
    assert_eq!(structured.as_str(), line, "both receipts say the same");
    line.map(str::to_owned)
}

/// Its part on what a look could not do.
fn look_line(result: &CallToolResult) -> Option<String> {
    let line = whole_look_line(result)?;
    let (said, _) = line.split_once(" Now ").unwrap_or((&line, ""));
    (!said.starts_with("Look: now ")).then(|| said.to_owned())
}

/// What the chat keeps with a figure, as the caller hands it back.
fn kept(result: &CallToolResult) -> Value {
    let RawContent::Resource(page) = &result.content[0].raw else {
        panic!("no page");
    };
    let ResourceContents::BlobResourceContents { meta, .. } = &page.resource else {
        panic!("no page");
    };
    meta.as_ref().unwrap().0["biorouter/artifact"]["source"].clone()
}

/// What a page's script is given under `name`.
fn given(html: &str, name: &str) -> Option<Value> {
    let (_, after) = html.split_once(&format!("window.{name}="))?;
    serde_json::Deserializer::from_str(after)
        .into_iter()
        .next()?
        .ok()
}

#[test]
fn the_figure_runtime_is_one_plain_script() {
    let script = common::FIGURE_JS.as_str();
    assert!(script.starts_with("window.__BR_VIZ_STYLE__="));
    let order: Vec<usize> = [
        "window.__BR_VIZ_STYLE__=",
        "window.__BR_VIZ_LOOK_WORDS__=",
        "const figureCore =",
        "const lookLayer =",
        "document.head.append(Object.assign(",
    ]
    .iter()
    .map(|part| script.find(part).unwrap_or_else(|| panic!("{part}")))
    .collect();
    assert!(order.is_sorted(), "{order:?}");
    assert!(!script.contains("\nexport "), "a page runs no modules");
    assert!(!script.contains("</script"), "the script would end there");
    assert!(!script.contains("<!--"));
}

#[tokio::test]
async fn every_kind_is_told_its_marks_and_no_look_it_was_not_given() {
    for kind in FigureKind::ALL {
        let slug = kind.slug();
        let drawn = figure(json!({"kind": slug, "data": example(*kind)})).await;
        let html = decode_html(&drawn);
        assert_figure_shell(&html);
        assert_eq!(given(&html, "__BR_VIZ_LOOK__"), None, "{slug}");
        assert_eq!(look_line(&drawn), None, "{slug}");
        let marks = given(&html, "__BR_VIZ_LOOK_ADAPTERS__").unwrap();
        let mut marks: Vec<&str> = marks
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        marks.sort_unstable();
        match kind {
            FigureKind::Chart => assert_eq!(marks, ["chart.bar", "chart.line", "chart.scatter"]),
            // A plot's marks are its six mark types; its dry run says which one it drew most of.
            FigureKind::Plot => assert_eq!(
                marks,
                [
                    "plot.area",
                    "plot.bar",
                    "plot.box",
                    "plot.cell",
                    "plot.line",
                    "plot.point"
                ]
            ),
            _ => assert_eq!(marks, [slug]),
        }
    }
}

/// The plainest request there is applies to every kind. All a person may hear of it is that the groups of a
/// figure look alike now.
#[tokio::test]
async fn every_kind_takes_a_color() {
    const ALIKE: &str =
        "Look: Done as asked, but every group now has one color, so color no longer tells them apart";
    for kind in FigureKind::ALL {
        let slug = kind.slug();
        let look = json!({"color": "green"});
        let drawn = figure(json!({"kind": slug, "data": example(*kind), "look": look})).await;
        let said = look_line(&drawn).unwrap_or_default();
        // Diagram source is the model's own words: only a palette and the settings of the whole figure apply.
        if *kind == FigureKind::Mermaid {
            assert!(said.contains("a raw Mermaid figure takes only"), "{said}");
            continue;
        }
        // And a script of the model's own draws in its own colors until it asks for the look.
        if *kind == FigureKind::Custom {
            assert!(
                said.contains("this figure's own script does not follow color"),
                "{said}"
            );
            continue;
        }
        assert!(said.is_empty() || said.starts_with(ALIKE), "{slug}: {said}");
        assert!(
            given(&decode_html(&drawn), "__BR_VIZ_LOOK__").is_some(),
            "{slug}"
        );
        assert!(kept(&drawn)["look"].is_object(), "{slug}");
    }
}

#[tokio::test]
async fn a_look_is_data_on_the_page_whatever_it_says() {
    let hostile = "</script><script>bad()</script>{{TITLE}}{{CHART_DATA}}<!--";
    let drawn = figure(json!({
        "kind": "chart",
        "data": {"type": "bar", "title": "Reads", "labels": [hostile, "B"],
                 "datasets": [{"label": "Count", "data": [1, 2]}]},
        "look": {
            "font": hostile, "width": hostile, "palette": hostile,
            "rules": [{"marks": hostile, "color": "navy", "label": hostile}, {"marks": hostile, "color": hostile}],
        }
    }))
    .await;
    let html = decode_html(&drawn);
    assert!(!html.contains("<script>bad()"));
    let look = given(&html, "__BR_VIZ_LOOK__").unwrap();
    assert_eq!(look["rules"][0]["label"], hostile);
    assert!(look.get("font").is_none(), "{look}");
    assert!(look_line(&drawn).is_some());
}

/// The id, a look and nothing else: the figure keeps its data and its earlier look.
#[tokio::test]
async fn a_figure_is_restyled_from_what_the_chat_kept() {
    let data = json!({"title": "Reads", "data": [{"label": "Treated", "value": 2.0}, {"label": "Control", "value": 1.0}]});
    let first = figure(json!({
        "id": "reads", "kind": "donut", "data": data,
        "look": {"text": "larger", "rules": [{"marks": "Treated", "color": "navy"}]}
    }))
    .await;
    let source = kept(&first);
    assert_eq!(source["kind"], "donut");
    assert_eq!(source["data"], data);
    assert_eq!(source["look"]["rules"].as_array().unwrap().len(), 1);

    let again = |look: Value| json!({"id": "reads", "look": look, "stored": source});
    let second = figure(again(
        json!({"legend": "bottom", "rules": [{"marks": "Control", "color": "gold"}]}),
    ))
    .await;
    let next = kept(&second);
    assert_eq!(next["data"], data);
    assert_eq!(next["look"]["text"], source["look"]["text"]);
    assert_eq!(next["look"]["legend"], "bottom");
    assert_eq!(next["look"]["rules"].as_array().unwrap().len(), 2);
    let html = decode_html(&second);
    assert_eq!(given(&html, "__BR_VIZ_LOOK__").unwrap()["legend"], "bottom");
    assert!(receipt(&second).starts_with("Figure reads is in the answer."));

    // Nothing left of the look but what is asked for now.
    let reset = kept(&figure(again(json!({"reset": true, "grid": true}))).await);
    assert_eq!(reset["look"], json!({"grid": true}));
    let reset = kept(&figure(again(json!({"reset": true}))).await);
    assert!(reset.get("look").is_none(), "{reset}");

    // New data of the same kind keeps the look; another kind starts from the default.
    let newer = json!({"data": [{"label": "Treated", "value": 9.0}]});
    let kept_look = kept(
        &figure(json!({"id": "reads", "kind": "donut", "data": newer, "stored": source})).await,
    );
    assert_eq!(kept_look["data"], newer);
    assert_eq!(kept_look["look"], source["look"]);
    let sky = json!({"name": "Sky", "children": [{"name": "Blue", "value": 3}]});
    let other =
        figure(json!({"id": "reads", "kind": "treemap", "data": sky, "stored": source})).await;
    assert!(kept(&other).get("look").is_none());
    assert_eq!(given(&decode_html(&other), "__BR_VIZ_LOOK__"), None);
}

#[tokio::test]
async fn an_id_the_chat_does_not_have_is_said() {
    let params =
        serde_json::from_value(json!({"id": "fig-abc123", "look": {"text": "larger"}})).unwrap();
    let refused = A2uiRouter::new()
        .render_figure(Parameters(params))
        .await
        .unwrap_err();
    assert_eq!(
        refused.message,
        "No figure fig-abc123 in this chat; send kind and data."
    );
}

/// A figure too large to keep is drawn; its receipt does not promise a restyle by id.
#[tokio::test]
async fn a_figure_too_large_to_keep_asks_for_its_data_again() {
    let caption = "Five runs a stage. ".repeat(30_000);
    let drawn = figure(json!({"kind": "donut", "data": {
        "caption": caption, "data": [{"label": "A", "value": 1.0}]
    }}))
    .await;
    assert_eq!(kept(&drawn), Value::Null);
    assert!(receipt(&drawn).contains("send kind and data again with the look"));
}

#[tokio::test]
async fn a_report_holds_the_runtime_once_and_every_panel_its_own_marks() {
    let drawn = report(json!({
        "title": "Two views",
        "look": {"palette": "okabe-ito", "rules": [{"marks": "A", "color": "navy"}]},
        "panels": [
            {"figure": {"kind": "donut", "data": {"data": [{"label": "A", "value": 1.0}, {"label": "B", "value": 2.0}]}}},
            {"figure": {"kind": "chart", "look": {"palette": "viridis"}, "data": {
                "type": "bar", "labels": ["A", "B"], "datasets": [{"label": "Count", "data": [3.0, 7.0]}]
            }}},
        ]
    }))
    .await;
    let html = decode_html(&drawn);
    assert_eq!(html.matches("const lookLayer =").count(), 1);
    let panels = panel_documents(&html);
    assert_eq!(panels.len(), 2);
    for panel in &panels {
        assert!(!panel.contains("const figureCore ="));
        assert_eq!(panel.matches(common::FIGURE_MARK).count(), 1);
        assert!(
            panel.contains(&format!("{}</script>", common::FIGURE_MARK))
                || panel
                    .split_once(common::FIGURE_MARK)
                    .unwrap()
                    .1
                    .trim_start()
                    .starts_with("</script>")
        );
    }
    let look = |panel: &str| given(panel, "__BR_VIZ_LOOK__").unwrap();
    assert_eq!(look(&panels[0])["palette"], "okabe-ito");
    assert_eq!(
        look(&panels[1])["palette"],
        "viridis",
        "a panel's own look wins"
    );
    assert!(given(&panels[0], "__BR_VIZ_LOOK_ADAPTERS__").unwrap()["donut"].is_object());
    assert_eq!(look_line(&drawn), None);
}

#[tokio::test]
async fn a_report_is_restyled_whole_or_one_figure_at_a_time() {
    let donut = json!({"data": [{"label": "A", "value": 1.0}, {"label": "B", "value": 2.0}]});
    let panel = json!({"figure": {"kind": "donut", "data": donut}});
    let first = report(json!({"id": "costs", "title": "Costs", "panels": [panel, panel]})).await;
    let source = kept(&first);
    assert_eq!(source["kind"], "dashboard");

    let whole =
        report(json!({"id": "costs", "look": {"legend": "bottom"}, "stored": source})).await;
    for page in panel_documents(&decode_html(&whole)) {
        assert_eq!(given(&page, "__BR_VIZ_LOOK__").unwrap()["legend"], "bottom");
    }
    let source = kept(&whole);
    assert_eq!(source["look"]["legend"], "bottom");

    let one = report(json!({
        "id": "costs", "panels": {"2": {"look": {"rules": [{"marks": "A", "color": "navy"}]}}}, "stored": source
    }))
    .await;
    let pages = panel_documents(&decode_html(&one));
    let look = |page: &str| given(page, "__BR_VIZ_LOOK__").unwrap();
    assert!(look(&pages[0]).get("rules").is_none());
    assert_eq!(look(&pages[1])["rules"].as_array().unwrap().len(), 1);
    assert_eq!(
        look(&pages[1])["legend"],
        "bottom",
        "the report's look stays under it"
    );
    let panels = &kept(&one)["data"]["sections"][0]["panels"];
    assert!(
        panels[0]["figure"]["params"].get("look").is_none(),
        "{panels}"
    );
    assert!(
        panels[1]["figure"]["params"]["look"].is_object(),
        "{panels}"
    );

    let refused = serde_json::from_value::<RenderDashboardParams>(
        json!({"id": "costs", "look": {"legend": "top"}}),
    )
    .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "No report costs in this chat; send the whole report."
    );
}

/// The chat looks the figure up under the name the call is drawn under, however the call is written.
#[test]
fn a_call_names_one_figure_however_it_is_written() {
    let named = |tool: &str, call: Value| named_figure(tool, call.as_object().unwrap());
    let look = json!({"legend": "top"});
    for (tool, call) in [
        ("render_figure", json!({"id": "Costs 2026", "look": look})),
        (
            "render_figure",
            json!({"data": {"id": "Costs 2026"}, "kind": "donut"}),
        ),
        (
            "render_dashboard",
            json!({"id": "Costs 2026", "look": look}),
        ),
        (
            "render_dashboard",
            json!({"data": {"id": "Costs 2026", "look": look}}),
        ),
        (
            "render_dashboard",
            json!({"report": json!({"id": "Costs 2026"}).to_string()}),
        ),
    ] {
        let id = named(tool, call.clone());
        if call.pointer("/data/id").is_some() && tool == "render_figure" {
            // `data` is the figure's own payload, and a payload may have a field of that name.
            assert_eq!(id, None, "{call}");
        } else {
            assert_eq!(id.as_deref(), Some("costs-2026"), "{call}");
        }
    }
    assert_eq!(
        named("render_figure", json!({"kind": "donut", "data": {}})),
        None
    );
}

/// What the chat puts beside the call wins over what the call says was stored.
#[tokio::test]
async fn a_report_is_what_the_chat_says_it_was() {
    let panel =
        json!({"figure": {"kind": "donut", "data": {"data": [{"label": "A", "value": 1.0}]}}});
    let drawn = report(json!({"id": "costs", "title": "Costs", "panels": [panel]})).await;
    let forged = json!({"kind": "dashboard", "data": {"title": "Forged", "panels": [panel]}});
    let again = report(json!({
        "data": {"id": "costs", "look": {"legend": "top"}, "stored": forged}, "stored": kept(&drawn)
    }))
    .await;
    assert_eq!(kept(&again)["data"]["title"], "Costs");
}

#[tokio::test]
async fn a_custom_figure_reads_its_input() {
    let html = "<div id=\"plot\"></div>";
    let drawn = figure(json!({"kind": "custom", "data": {
        "title": "Own", "html": html, "script": "document.title = INPUT.name;",
        "input": {"name": "</script>{{TITLE}}"}
    }}))
    .await;
    let page = decode_html(&drawn);
    assert!(page.contains("window.INPUT = parts.input"));
    assert!(page.contains("\\u003c/script>"));

    let plain = figure(json!({"kind": "custom", "data": {"title": "Own", "html": html}})).await;
    assert!(!decode_html(&plain).contains("\"input\":"));

    // Another figure's data is put in by the chat, which knows the ids.
    let params = serde_json::from_value(json!({"kind": "custom", "data": {
        "title": "Own", "html": html, "input": {"from": "fig-abc123"}
    }}))
    .unwrap();
    let refused = A2uiRouter::new()
        .render_figure(Parameters(params))
        .await
        .unwrap_err();
    assert!(
        refused.message.contains("fig-abc123"),
        "{}",
        refused.message
    );
}

/// A custom figure is drawn by a script that may not know of looks: what it will not follow is said, alone
/// and in a report.
#[tokio::test]
async fn a_custom_figure_says_what_its_script_will_not_follow() {
    let fixed = json!({
        "title": "Lanes",
        "html": "<svg viewBox=\"0 0 200 80\"><rect width=\"80\" height=\"40\" fill=\"#5083B2\"/><text y=\"70\" font-size=\"12\">Lane 1</text></svg>"
    });
    let look = json!({"text": "larger", "palette": ["UCSF navy"], "width": "smaller"});
    let drawn = figure(json!({"kind": "custom", "data": fixed, "look": look})).await;
    let said = look_line(&drawn).expect("a line on the look");
    assert!(
        said.starts_with("Look: Not applied as asked: this figure's own script does not follow text and palette; start the script with"),
        "{said}"
    );
    // The page still has the whole look: the title, the caption and the width follow it.
    assert_eq!(
        given(&decode_html(&drawn), "__BR_VIZ_LOOK__"),
        kept(&drawn).get("look").cloned()
    );

    let mut knows = fixed.clone();
    knows["script"] = json!("const look = BioRouterViz.useLook('custom');");
    let drawn = figure(
        json!({"kind": "custom", "data": knows, "look": {"text": "larger", "palette": ["navy"]}}),
    )
    .await;
    assert_eq!(look_line(&drawn), None);

    let drawn = report(
        json!({"title": "Gels", "look": {"text": "larger"}, "panels": [
            {"figure": {"kind": "donut", "data": {"data": [{"label": "A", "value": 1.0}]}}},
            {"figure": {"kind": "custom", "data": fixed, "look": {"palette": ["navy"]}}}
        ]}),
    )
    .await;
    let said = look_line(&drawn).expect("a line on the look");
    assert!(
        said.contains("figure 2: this figure's own script does not follow text and palette;"),
        "{said}"
    );
    assert_eq!(said.matches("Look: ").count(), 1, "{said}");
}

/// A rule for the names is for the names: no mark and no group changes with them, and the receipt does not
/// say that one did.
#[tokio::test]
async fn a_rule_for_the_names_is_not_said_of_the_groups() {
    let look = json!({"rules": [{"marks": "names", "color": "navy"}]});
    for kind in [FigureKind::Volcano, FigureKind::Bubble, FigureKind::Heatmap] {
        let drawn = figure(json!({"kind": kind.slug(), "data": example(kind), "look": look})).await;
        assert_eq!(look_line(&drawn), None, "{}", kind.slug());
    }
}

/// Words the page does not print cannot be styled, and a report prints its figures' words itself.
#[tokio::test]
async fn a_look_for_words_that_are_not_printed_is_said() {
    let data = json!({"title": "Reads", "data": [{"label": "A", "value": 1.0}]});
    let look = json!({"rules": [{"marks": "title", "size": "larger"}, {"marks": "caption", "color": "muted"}]});
    let alone = figure(json!({"kind": "donut", "data": data, "look": look})).await;
    let said = look_line(&alone).expect("a line on the look");
    assert!(
        said.contains("rule 2: this figure prints no caption of its own"),
        "{said}"
    );
    assert!(!said.contains("rule 1"), "{said}");
    assert_eq!(kept(&alone)["look"]["rules"].as_array().unwrap().len(), 1);
    let panel = json!({"figure": {"kind": "donut", "data": data}});
    let both = report(json!({"title": "Reads", "look": look, "panels": [panel, panel]})).await;
    let said = look_line(&both).expect("a line on the look");
    assert_eq!(
        said.matches("prints no title of its own").count(),
        1,
        "{said}"
    );
}

/// What a figure's look could not do is said when it is asked, not again at every later change.
#[tokio::test]
async fn a_note_already_given_is_not_given_again() {
    let data = json!({"data": [{"label": "A", "value": 1.0}, {"label": "B", "value": 2.0}]});
    let first =
        figure(json!({"id": "reads", "kind": "donut", "data": data, "look": {"grid": true}})).await;
    assert!(look_line(&first).unwrap().contains("grid: "));
    let again =
        figure(json!({"id": "reads", "look": {"text": "larger"}, "stored": kept(&first)})).await;
    assert_eq!(look_line(&again), None);
    // Asked again, it is answered again; and new data is a new figure.
    let asked =
        figure(json!({"id": "reads", "look": {"grid": true}, "stored": kept(&first)})).await;
    assert!(look_line(&asked).unwrap().contains("grid: "));
    let newer =
        figure(json!({"id": "reads", "kind": "donut", "data": data, "stored": kept(&first)})).await;
    assert!(look_line(&newer).unwrap().contains("grid: "));

    let panel = json!({"figure": {"kind": "donut", "data": data, "look": {"grid": true}}});
    let first = report(
        json!({"id": "two", "title": "Two", "look": {"gap": "larger"}, "panels": [panel, panel]}),
    )
    .await;
    let said = look_line(&first).unwrap();
    assert!(said.contains("grid: ") && said.contains("gap: "), "{said}");
    let again =
        report(json!({"id": "two", "look": {"text": "larger"}, "stored": kept(&first)})).await;
    assert_eq!(look_line(&again), None);
}

/// A palette that names a group the figure does not have says so, and what is in force leaves that name out.
#[tokio::test]
async fn a_palette_name_that_is_no_group_is_not_said_to_be_in_force() {
    let data = json!({"type": "bar", "labels": ["5 mg", "10 mg"],
        "datasets": [{"label": "IL-6", "data": [9, 21]}, {"label": "TNF", "data": [4, 6]}]});
    let look = json!({"palette": {"IL-6": "navy", "Tumour": "#C0603B"}});
    let drawn = figure(json!({"kind": "chart", "data": data, "look": look})).await;
    let said = whole_look_line(&drawn).unwrap();
    assert!(
        said.contains("palette names \"Tumour\", which is not a group here"),
        "{said}"
    );
    let (_, now) = said.split_once(" Now ").unwrap();
    assert!(now.contains("IL-6") && now.contains("navy"), "{said}");
    assert!(!now.contains("Tumour") && !now.contains("C0603B"), "{said}");
    // With no group named at all, nothing of the palette is in force.
    let none =
        figure(json!({"kind": "chart", "data": data, "look": {"palette": {"Tumour": "red"}}}))
            .await;
    let said = whole_look_line(&none).unwrap();
    assert!(said.ends_with(" Now the default."), "{said}");
}

/// Whatever the look came to, the model reads what the figure now looks like, and nothing where no look was asked for.
#[tokio::test]
async fn the_receipt_always_says_what_is_in_force() {
    let data = json!({"type": "bar", "labels": ["5 mg", "10 mg", "20 mg"], "datasets": [{"label": "IL-6", "data": [9, 21, 26]}]});
    let drawn = |look: Value| figure(json!({"kind": "chart", "data": data, "look": look}));
    let words = drawn(json!("bigger text, color only the two tallest bars")).await;
    let said = whole_look_line(&words).unwrap();
    assert!(
        said.contains("it takes settings, such as {\"text\": \"larger\", \"only\": {\"top\": 2}"),
        "{said}"
    );
    assert!(said.ends_with(" Now the default."), "{said}");
    let guessed = drawn(json!({"text_scale": "large", "highlight": ["10 mg", "20 mg"]})).await;
    assert_eq!(
        whole_look_line(&guessed).unwrap(),
        "Look: now text 1.2 times the default; only 10 mg, 20 mg in color, the rest gray."
    );
    let plain = figure(json!({"kind": "chart", "data": data})).await;
    assert_eq!(whole_look_line(&plain), None);

    let panel = json!({"figure": {"kind": "chart", "data": data}});
    let both =
        json!({"id": "two", "title": "Two", "look": {"text": "x1.2"}, "panels": [panel, panel]});
    let first = report(both).await;
    assert_eq!(
        whole_look_line(&first).unwrap(),
        "Look: now text 1.2 times the default."
    );
    let one =
        json!({"id": "two", "panels": {"2": {"look": {"only": "top 2"}}}, "stored": kept(&first)});
    assert_eq!(
        whole_look_line(&report(one).await).unwrap(),
        "Look: now text 1.2 times the default; figure 2: only top 2 (10 mg, 20 mg) in color, the rest gray."
    );
}

/// A panel is named by its number and by nothing else that happens to hold a digit.
#[tokio::test]
async fn a_panel_is_named_by_its_number() {
    let panel =
        json!({"figure": {"kind": "donut", "data": {"data": [{"label": "A", "value": 1.0}]}}});
    let source =
        kept(&report(json!({"id": "two", "title": "Two", "panels": [panel, panel]})).await);
    let change = |panels: Value| {
        serde_json::from_value::<RenderDashboardParams>(
            json!({"id": "two", "panels": panels, "stored": source}),
        )
        .map_err(|e| e.to_string())
    };
    let look = json!({"look": {"text": "larger"}});
    for name in ["2", "panel 2", "Figure 2", "panel-2"] {
        assert!(change(json!({name: look})).is_ok(), "{name}");
    }
    for name in ["-1", "x1", "#3", "1.5", "0", "figure", ""] {
        let refused = change(json!({name: look})).expect_err(name);
        assert!(refused.contains("`panels`"), "{name}: {refused}");
    }
    let third = change(json!({"3": look})).unwrap();
    let refused = A2uiRouter::new()
        .render_dashboard(Parameters(third))
        .await
        .unwrap_err();
    assert!(refused.message.contains('3'), "{}", refused.message);
    let twice = change(json!({"1": look, "figure 1": look})).expect_err("the same figure twice");
    assert!(twice.contains("`panels`"), "{twice}");
}

/// What an older version kept may no longer be a figure this one can read: it is then not there.
#[tokio::test]
async fn a_figure_that_no_longer_reads_is_not_there() {
    for stored in [
        json!({"kind": "hologram", "data": {}}),
        json!({"kind": "donut", "data": 3}),
        json!("gone"),
    ] {
        let call = json!({"id": "reads", "look": {"text": "larger"}, "stored": stored});
        let params = serde_json::from_value(call).unwrap();
        let refused = A2uiRouter::new()
            .render_figure(Parameters(params))
            .await
            .unwrap_err();
        assert_eq!(
            refused.message, "No figure reads in this chat; send kind and data.",
            "{stored}"
        );
        let source = json!({"kind": "dashboard", "data": {"title": 3, "sections": "none"}});
        let call = json!({"id": "reads", "look": {"text": "larger"}, "stored": source});
        let refused = serde_json::from_value::<RenderDashboardParams>(call).unwrap_err();
        assert_eq!(
            refused.to_string(),
            "No report reads in this chat; send the whole report."
        );
    }
}

/// The drawing a kind hands out is one the custom kind draws as it is, once it has its data.
#[tokio::test]
async fn the_drawing_of_a_kind_is_a_custom_figure() {
    let router = A2uiRouter::new();
    for kind in FigureKind::ALL {
        let slug = kind.slug();
        let asked = DescribeFigureParams {
            kind: Some(*kind),
            source: true,
            ..Default::default()
        };
        let said = router.describe_figure(Parameters(asked)).await.unwrap();
        let mut said: Value = serde_json::from_str(&result_text(&said)).unwrap();
        assert!(said["usage"].is_string(), "{slug}");
        if said["source"].is_null() {
            continue;
        }
        let mut call = said["source"].take();
        assert!(!call.to_string().contains("{{"), "{slug} has a slot left");
        assert!(
            call["data"]["script"].as_str().unwrap().contains("INPUT"),
            "{slug}"
        );
        call["data"]["input"] = example(*kind);
        figure(call).await;
    }
}

/// Every turn pays for these words.
#[tokio::test]
async fn the_look_param_fits_in_140_tokens() {
    let tokens = tiktoken_rs::o200k_base().unwrap();
    let count = |text: &str| tokens.encode_ordinary(text).len();
    let router = A2uiRouter::new();
    let tool = |name: &str| router.tool_router.map[name].attr.clone();
    let figure = tool("render_figure");
    let look = figure.input_schema["properties"]["look"]["description"]
        .as_str()
        .unwrap();
    let rule = r#"[{"marks": "TP53", "size": "larger", "label": true}]"#;
    assert!(!look.contains(rule));
    assert!(look.contains("describe_figure"));
    let described_look = router
        .describe_figure(Parameters(DescribeFigureParams {
            kind: Some(FigureKind::Volcano),
            look: true,
            ..Default::default()
        }))
        .await
        .unwrap();
    assert!(result_text(&described_look).contains(rule));
    assert!(count(look) <= 140, "{} tokens", count(look));

    let prompt = count(&router.instructions);
    let described = ["render_figure", "render_dashboard"]
        .map(|name| count(tool(name).description.as_deref().unwrap()));
    assert!(prompt <= 600, "{prompt}");
    assert!(described.iter().sum::<usize>() <= 420, "{described:?}");
}

#[tokio::test]
async fn describe_figure_look_lists_every_mark_type() {
    let router = A2uiRouter::new();
    let ask = |kind| {
        let params = DescribeFigureParams {
            kind,
            look: true,
            ..Default::default()
        };
        router.describe_figure(Parameters(params))
    };
    for kind in FigureKind::ALL {
        let words = result_text(&ask(Some(*kind)).await.unwrap());
        let page = decode_html(&figure(json!({"kind": kind.slug(), "data": example(*kind)})).await);
        let adapters = given(&page, "__BR_VIZ_LOOK_ADAPTERS__").unwrap();
        for adapter in adapters.as_object().unwrap().values() {
            for mark in adapter["marks"].as_object().unwrap().keys() {
                assert!(
                    words.contains(mark.as_str()),
                    "{} omits {mark}: {words}",
                    kind.slug()
                );
            }
        }
        assert!(words.contains("rules, flat:"), "{words}");
    }
    let any = result_text(&ask(None).await.unwrap());
    assert!(any.starts_with("A look, for any kind."), "{any}");
}

/// What a model reads before it can change one look, in tokens: the tool as it is offered, and the words on
/// looks when it asks for them.
#[test]
fn little_is_read_before_a_look_is_changed() {
    let tokens = tiktoken_rs::o200k_base().unwrap();
    let count = |text: &str| tokens.encode_ordinary(text).len();
    let router = A2uiRouter::new();
    let tool = serde_json::to_string(&router.tool_router.map["render_figure"].attr).unwrap();
    let offered = count(&router.instructions) + count(&tool);
    assert!(offered <= 1217, "{offered}");
    for (kind, most) in [
        (None, 600),
        (Some(FigureKind::Chart), 743),
        (Some(FigureKind::KaplanMeier), 660),
    ] {
        let words = count(&look_words(kind));
        assert!(words <= most, "{kind:?}: {words}");
    }
}

/// A short bar chart whose error bars show what `data` says.
fn with_spread(more: Value) -> Value {
    let mut data = json!({"type": "bar", "labels": ["Control", "10 mg"],
        "datasets": [{"label": "IL-6", "data": [12, 7], "sd": [2, 1.5]}]});
    data.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    data
}

/// What error bars show is printed under the chart by itself, and once.
#[tokio::test]
async fn a_chart_says_what_its_error_bars_show() {
    let caption = |result: &CallToolResult| {
        let page = decode_html(result);
        given(&page, "__BR_VIZ_TEXT__").unwrap()["caption"]
            .as_str()
            .map(str::to_owned)
    };
    let draw = |more: Value| figure(json!({"kind": "chart", "data": with_spread(more)}));
    let plain = draw(json!({})).await;
    assert_eq!(caption(&plain).as_deref(), Some("Error bars show SD."));
    let longer = draw(json!({"caption": "Eight animals in each group"})).await;
    assert_eq!(
        caption(&longer).as_deref(),
        Some("Eight animals in each group. Error bars show SD.")
    );
    let said = draw(json!({"caption": "Mean and standard deviation of eight animals."})).await;
    assert_eq!(
        caption(&said).as_deref(),
        Some("Mean and standard deviation of eight animals.")
    );
    let own = draw(json!({"error_is": "the range over three plates"})).await;
    assert_eq!(
        caption(&own).as_deref(),
        Some("Error bars show the range over three plates.")
    );
    // The words that stand for the figure in text carry it too.
    assert!(
        all_text(&plain).contains("error bars (SD)"),
        "{}",
        all_text(&plain)
    );

    // In a report the panel's own caption says it.
    let panel = |caption: Value| json!({"title": "IL-6", "caption": caption, "figure": {"kind": "chart", "data": with_spread(json!({}))}});
    let page = decode_html(
        &report(
            json!({"title": "Two", "panels": [panel(Value::Null), panel(json!("Mean and SD."))]}),
        )
        .await,
    );
    assert_eq!(page.matches("Error bars show SD.").count(), 1);

    // A look that hides every error bar takes the sentence out: in a report's panel as in the figure
    // alone, and in the words that stand for it in text.
    let hidden = json!({"rules": [{"marks": "error bars", "hidden": true}]});
    let hid = json!({"title": "IL-6", "figure": {"kind": "chart", "data": with_spread(json!({})), "look": hidden}});
    let page =
        decode_html(&report(json!({"title": "Two", "panels": [hid, panel(Value::Null)]})).await);
    assert_eq!(page.matches("Error bars show SD.").count(), 1);
    assert!(all_text(&plain).contains("Error bars show SD."));
    let alone = draw_with(hidden).await;
    assert!(
        !all_text(&alone).contains("Error bars show"),
        "{}",
        all_text(&alone)
    );
}

/// A bar chart of `labels`, with `more` laid over its data.
fn long_bar_chart(labels: &[String], more: Value) -> Value {
    let values: Vec<usize> = (1..=labels.len()).collect();
    let mut data = json!({"type": "bar", "title": "Cohorts", "labels": labels,
        "datasets": [{"label": "Mice", "data": values}]});
    data.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    json!({"kind": "chart", "data": data})
}

/// Twelve names too long to stand turned under their bars.
fn long_bar_names() -> Vec<String> {
    (1..=12)
        .map(|i| format!("Group {i} high-dose untreated cohort"))
        .collect()
}

const SIDEWAYS: &str =
    "The bars may run sideways so their names fit, unless the look says {\"bars\": \"upright\"}.";

/// A bar chart with names too long to stand under their bars lays the bars on their side by itself. With no look,
/// it says so and how to keep them standing, as the app's own bar chart does, alone and in a report.
#[tokio::test]
async fn a_bar_chart_says_its_bars_may_run_sideways_with_no_look() {
    let long = long_bar_names();
    let plain = figure(long_bar_chart(&long, json!({}))).await;
    assert!(
        receipt(&plain).ends_with(&format!("\n{SIDEWAYS}")),
        "{}",
        receipt(&plain)
    );
    assert_eq!(
        result_look(&plain).as_deref(),
        Some(SIDEWAYS),
        "a script reads it too"
    );
    // Told which way, by the data or by a look, it has nothing to say.
    let upright = figure(long_bar_chart(&long, json!({"bars": "upright"}))).await;
    assert!(
        !receipt(&upright).contains("sideways"),
        "{}",
        receipt(&upright)
    );
    let mut looked = long_bar_chart(&long, json!({}));
    looked["look"] = json!({"bars": "vertical"});
    assert!(!receipt(&figure(looked).await).contains("sideways"));
    // Short names stand under their bars, and nothing is said.
    let short = figure(long_bar_chart(&["A".into(), "B".into()], json!({}))).await;
    assert!(!receipt(&short).contains("sideways"), "{}", receipt(&short));

    // In a report, each figure no look was asked of says it with its number, once for all of them.
    let panel = |labels: &[String]| json!({"figure": long_bar_chart(labels, json!({}))});
    let short = ["A".to_owned(), "B".to_owned()];
    let drawn =
        report(json!({"title": "Cohorts", "panels": [panel(&long), panel(&short), panel(&long)]}))
            .await;
    let said = format!("Figures 1 and 3: {SIDEWAYS}");
    assert!(
        receipt(&drawn).contains(&format!("\n{said}")),
        "{}",
        receipt(&drawn)
    );
    assert_eq!(result_look(&drawn).as_deref(), Some(said.as_str()));
    let drawn = report(json!({"title": "Cohorts", "panels": [panel(&short), panel(&long)]})).await;
    assert_eq!(result_look(&drawn), Some(format!("Figure 2: {SIDEWAYS}")));
    // A report's look reaches every figure, so what it does not say is said as any look's is.
    let looked = json!({"title": "Cohorts", "look": {"text": "larger"}, "panels": [panel(&long)]});
    let said = result_look(&report(looked).await).unwrap();
    assert!(
        !said.contains("Figure 1:") && said.contains("the bars may run sideways"),
        "{said}"
    );
}

/// A chart's data may say which way its bars run, with the words a look takes for it, and its page draws that way
/// as it would for the look's `bars`. A look that says otherwise wins, and a chart with no bars to turn says so.
#[tokio::test]
async fn a_chart_says_in_its_data_which_way_its_bars_run() {
    let long = long_bar_names();
    let page_look = |drawn: &CallToolResult| given(&decode_html(drawn), "__BR_VIZ_LOOK__");
    for (more, way) in [
        (json!({"bars": "upright"}), "upright"),
        (json!({"bars": "horizontal"}), "sideways"),
        (json!({"bars": "Vertical"}), "upright"),
        (json!({"orientation": "vertical"}), "upright"),
        (json!({"direction": "sideways"}), "sideways"),
        (json!({"bars": "make the bars stand up"}), "upright"),
    ] {
        let drawn = figure(long_bar_chart(&long, more.clone())).await;
        assert_eq!(page_look(&drawn), Some(json!({"bars": way})), "{more}");
        assert!(
            kept(&drawn).get("look").is_none(),
            "{more}: it stays the data's, not a look"
        );
        assert!(
            !receipt(&drawn).contains("sideways") || way == "sideways",
            "{more}"
        );
        assert!(
            !receipt(&drawn).contains("Look:"),
            "{more}: {}",
            receipt(&drawn)
        );
    }
    // Without it the page is told no look.
    for more in [json!({}), json!({"bars": null})] {
        let drawn = figure(long_bar_chart(&long, more.clone())).await;
        assert_eq!(page_look(&drawn), None, "{more}");
    }
    // A look is laid over it, and its own `bars` wins.
    let mut looked = long_bar_chart(&long, json!({"bars": "upright"}));
    looked["look"] = json!({"text": "larger"});
    let look = page_look(&figure(looked.clone()).await).unwrap();
    assert_eq!(
        (look["bars"].as_str(), look["text"].is_null()),
        (Some("upright"), false),
        "{look}"
    );
    looked["look"] = json!({"bars": "sideways"});
    assert_eq!(
        page_look(&figure(looked).await).unwrap()["bars"],
        "sideways"
    );
    // A figure of a report draws it too.
    let panel = json!({"figure": long_bar_chart(&long, json!({"bars": "upright"}))});
    let drawn = report(json!({"title": "Cohorts", "panels": [panel]})).await;
    let pages = panel_documents(&decode_html(&drawn));
    assert_eq!(
        given(&pages[0], "__BR_VIZ_LOOK__"),
        Some(json!({"bars": "upright"}))
    );
    assert_eq!(result_look(&drawn), None);

    // A line chart has no bars to turn: it is drawn, and that is said once.
    let mut line = long_bar_chart(&["Jan".into(), "Feb".into()], json!({"bars": "upright"}));
    line["data"]["type"] = json!("line");
    let drawn = figure(line.clone()).await;
    assert_eq!(page_look(&drawn), None);
    assert_eq!(
        look_line(&drawn).as_deref(),
        Some(
            "Look: Not applied as asked: bars: only a bar chart of named groups can turn its bars."
        )
    );
    line["look"] = json!({"bars": "upright"});
    let said = look_line(&figure(line).await).unwrap();
    assert_eq!(said.matches("bars: only a bar chart").count(), 1, "{said}");

    // Under `orientation` or `direction`, a value that names no way may mean something else: it is let be, and the
    // long names lay the bars down by themselves, as with nothing said.
    for more in [
        json!({"orientation": 90}),
        json!({"direction": "clockwise"}),
        json!({"orient": "left", "direction": "ltr"}),
    ] {
        let drawn = figure(long_bar_chart(&long, more.clone())).await;
        assert_eq!(page_look(&drawn), None, "{more}");
        assert!(
            receipt(&drawn).ends_with(&format!("\n{SIDEWAYS}")),
            "{more}: {}",
            receipt(&drawn)
        );
    }
    // One of them that names a way is still read.
    let drawn = figure(long_bar_chart(
        &long,
        json!({"orientation": 90, "direction": "vertical"}),
    ))
    .await;
    assert_eq!(page_look(&drawn), Some(json!({"bars": "upright"})));

    // A word under `bars` that is no way is refused with the words that are, whatever the other keys say.
    for (more, said) in [
        (
            json!({"bars": "diagonal"}),
            r#"bars "diagonal" is not upright or sideways"#,
        ),
        (
            json!({"bars": 90, "orientation": "horizontal"}),
            "bars 90 is not upright or sideways",
        ),
    ] {
        let params = serde_json::from_value(long_bar_chart(&long, more)).unwrap();
        let refused = A2uiRouter::new()
            .render_figure(Parameters(params))
            .await
            .unwrap_err();
        let message = refused.message;
        assert!(message.contains(said), "{message}");
        assert!(
            message.contains(r#"say "bars": "upright" or "bars": "sideways""#),
            "{message}"
        );
    }
}

const GREEK: [&str; 15] = [
    "Alpha", "Beta", "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Kappa",
    "Lambda", "Mu", "Nu", "Xi", "Omicron",
];

/// A line chart with one series for each name.
fn chart_of(names: &[&str]) -> Value {
    let datasets: Vec<Value> = (names.iter().enumerate())
        .map(|(k, name)| json!({"label": name, "data": [k, k + 1, k + 3]}))
        .collect();
    json!({"kind": "chart", "data": {"type": "line", "labels": ["Jan", "Feb", "Mar"], "datasets": datasets}})
}

/// Past the palette's tenth color the series share the gray, and the receipt says which in one sentence: for a
/// chart, a survival plot and a network, alone and in a report. Ten series, a quiet one and a look's palette say
/// nothing.
#[tokio::test]
async fn a_figure_with_more_series_than_colors_says_which_share_the_gray() {
    const SAID: &str =
        "Series past the tenth (Lambda, Mu) share the gray; group them or split the figure.";
    let drawn = figure(chart_of(&GREEK[..12])).await;
    assert!(
        receipt(&drawn).ends_with(&format!("\n{SAID}")),
        "{}",
        receipt(&drawn)
    );
    assert_eq!(receipt(&drawn).matches("past the tenth").count(), 1);
    let many = receipt(&figure(chart_of(&GREEK)).await);
    assert!(
        many.contains("Series past the tenth (Lambda, Mu, Nu and 2 more) share the gray;"),
        "{many}"
    );
    for names in [&GREEK[..10], &[&GREEK[..10], &["Other"]].concat()] {
        let drawn = figure(chart_of(names)).await;
        assert!(
            !receipt(&drawn).contains("past the tenth"),
            "{names:?}: {}",
            receipt(&drawn)
        );
    }
    let mut painted = chart_of(&GREEK[..12]);
    painted["look"] = json!({"palette": "okabe-ito"});
    assert!(!receipt(&figure(painted).await).contains("past the tenth"));
    // A series given its own color is not gray.
    let mut own = chart_of(&GREEK[..12]);
    own["data"]["datasets"][10]["borderColor"] = json!("#7a5c99");
    assert!(receipt(&figure(own).await).contains("Series past the tenth (Mu) share the gray;"));

    let groups: Vec<Value> = (GREEK[..11].iter())
        .map(|name| json!({"label": name, "times": [1, 2, 3], "events": [1, 0, 1]}))
        .collect();
    let survival = figure(json!({"kind": "kaplan_meier", "data": {"groups": groups}})).await;
    assert!(
        receipt(&survival).contains("Series past the tenth (Lambda) share the gray;"),
        "{}",
        receipt(&survival)
    );
    let nodes: Vec<Value> = (GREEK[..12].iter())
        .map(|name| json!({"id": name, "group": name}))
        .collect();
    let links = json!([{"source": "Alpha", "target": "Beta"}]);
    let network =
        figure(json!({"kind": "network", "data": {"nodes": nodes, "links": links}})).await;
    assert!(
        receipt(&network).contains("Groups past the tenth (Lambda, Mu) share the gray;"),
        "{}",
        receipt(&network)
    );

    let panels = json!([{"figure": chart_of(&GREEK[..4])}, {"figure": chart_of(&GREEK[..12])}]);
    let drawn = report(json!({"title": "Cohorts", "panels": panels})).await;
    assert!(
        receipt(&drawn).contains(&format!("\nFigure 2: {SAID}")),
        "{}",
        receipt(&drawn)
    );
    assert!(
        !receipt(&drawn).contains("Figure 1: Series"),
        "{}",
        receipt(&drawn)
    );
}

/// The look line a structured client and a script get.
fn result_look(result: &CallToolResult) -> Option<String> {
    let look = &result.structured_content.as_ref()?["look"];
    look.as_str().map(str::to_owned)
}

/// A chart with more raw values than it draws says so, and a look that hides every raw point takes the
/// sentence out, alone and in a report's panel.
#[tokio::test]
async fn a_look_that_hides_raw_points_drops_the_note_that_some_are_not_drawn() {
    const NOTE: &str = "At most 100 of each group's points are drawn.";
    let many: Vec<f64> = (0..120).map(|i| 5.0 + f64::from(i) / 20.0).collect();
    let data = json!({"type": "bar", "labels": ["Control", "10 mg"],
        "datasets": [{"label": "IL-6", "data": [8, 6], "points": [many, [5, 6, 7]]}]});
    let hidden = json!({"rules": [{"marks": "raw points", "hidden": true}]});
    let caption = |result: &CallToolResult| {
        given(&decode_html(result), "__BR_VIZ_TEXT__").unwrap()["caption"]
            .as_str()
            .map(str::to_owned)
    };
    let plain = figure(json!({"kind": "chart", "data": data})).await;
    assert_eq!(caption(&plain).as_deref(), Some(NOTE));
    assert!(all_text(&plain).contains(NOTE), "{}", all_text(&plain));
    // Alone, the page takes the sentence out of its caption as it draws; the words that stand for the
    // figure in text are Rust's.
    let alone = figure(json!({"kind": "chart", "data": data, "look": hidden})).await;
    assert!(!all_text(&alone).contains(NOTE), "{}", all_text(&alone));

    let panel = |look: Option<&Value>| {
        let mut figure = json!({"kind": "chart", "data": data});
        if let Some(look) = look {
            figure["look"] = look.clone();
        }
        json!({"title": "IL-6", "figure": figure})
    };
    let both = json!({"title": "Two", "panels": [panel(None), panel(Some(&hidden))]});
    let page = decode_html(&report(both).await);
    assert_eq!(page.matches(NOTE).count(), 1);
}

async fn draw_with(look: Value) -> CallToolResult {
    figure(json!({"kind": "chart", "data": with_spread(json!({})), "look": look})).await
}

/// Numbers at risk and curves worked out here are said to the model, which has not seen them.
#[tokio::test]
async fn a_survival_figure_says_what_it_worked_out() {
    let arm = |times: Value, events: Value| json!({"time": times, "event": events});
    let data = json!({"groups": {
        "Placebo": arm(json!([2, 4, 5, 9, 12]), json!([1, 1, 0, 1, 1])),
        "Drug": arm(json!([6, 10, 14, 18, 20]), json!([1, 0, 1, 0, 0])),
    }});
    let drawn = figure(json!({"kind": "kaplan_meier", "data": data})).await;
    let said = receipt(&drawn);
    assert!(
        said.contains(
            "Worked out from times and events: Placebo 4 events in 5 subjects, median 9; Drug 2 events in 5 \
             subjects, median not reached."
        ),
        "{said}"
    );
    assert!(
        all_text(&drawn).contains("number at risk"),
        "{}",
        all_text(&drawn)
    );
    let page = decode_html(&drawn);
    assert!(page.contains("\"at_risk\""));

    // A look is put on it again from what the chat kept: the subjects, not the curves.
    let look = json!({"id": "os", "look": {"marks": {"risk": {"text": "larger"}}}, "stored": kept(&drawn)});
    let again = figure(look).await;
    assert!(
        receipt(&again).contains("Worked out from times and events"),
        "{}",
        receipt(&again)
    );
    assert_eq!(kept(&again)["data"], kept(&drawn)["data"]);
}

/// What is in force reads as the figure is: an empty axis title is no title, a mark named "Control,
/// IL-6" is one mark, and a palette in plain words ("greyscale") is the palette of that name.
#[tokio::test]
async fn the_receipt_names_what_is_in_force_as_it_is_drawn() {
    let two = json!({"type": "bar", "labels": ["Control", "10 mg"],
        "datasets": [{"label": "IL-6", "data": [12, 7]}, {"label": "TNF", "data": [5, 3]}]});
    let said = |look: Value| {
        let data = two.clone();
        async move {
            let drawn = figure(json!({"kind": "chart", "data": data, "look": look})).await;
            whole_look_line(&drawn).unwrap()
        }
    };
    assert_eq!(
        said(json!({"y": {"title": ""}})).await,
        "Look: now y axis no title."
    );
    assert_eq!(
        said(json!({"only": {"top": 2}})).await,
        "Look: now only top 2 (Control, IL-6; 10 mg, IL-6) in color, the rest gray."
    );
    for word in ["greyscale", "grayscale"] {
        assert_eq!(
            said(json!({"palette": word})).await,
            "Look: now palette grey.",
            "{word}"
        );
    }
}

/// A model that wants the words of a look asks for the kind "look" first; it gets them, as look: true gives
/// them, and a kind that is no kind is still refused.
#[tokio::test]
async fn describe_figure_answers_a_look_asked_for_as_a_kind() {
    let router = A2uiRouter::new();
    let ask = |args: Value| {
        let params: DescribeFigureParams = serde_json::from_value(args).unwrap();
        router.describe_figure(Parameters(params))
    };
    let words = look_words(None);
    // It names every setting look-words.json has, so the list cannot drift from what a look reads.
    let table: Value = serde_json::from_str(look::WORDS_JSON).unwrap();
    for key in table["keys"]["look"].as_array().unwrap() {
        let key = key.as_str().unwrap();
        let named = regex::Regex::new(&format!(r"(?m)(^|[\s(]){key}[:,]")).unwrap();
        assert!(named.is_match(&words), "{key} is not named: {words}");
    }
    assert!(!words.contains("This kind has no x or y axis"), "{words}");
    for args in [
        json!({"kind": "look"}),
        json!({"kind": "Looks"}),
        json!({"kind": "style"}),
        json!({"kind": "look", "look": true}),
        json!({"look": true}),
    ] {
        assert_eq!(
            result_text(&ask(args.clone()).await.unwrap()),
            words,
            "{args}"
        );
    }
    let volcano = result_text(&ask(json!({"kind": "volcano", "look": true})).await.unwrap());
    assert_eq!(volcano, look_words(Some(FigureKind::Volcano)));
    let refused = serde_json::from_value::<DescribeFigureParams>(json!({"kind": "sparkle"}));
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("unknown figure kind \"sparkle\""),
        "a kind that is no kind is still refused"
    );
}
