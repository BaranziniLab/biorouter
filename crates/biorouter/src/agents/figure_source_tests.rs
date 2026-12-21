//! An id names a figure of its own chat, as it is now, whoever drew it. Run against the real A2UI server, through
//! the one dispatch every tool call passes.

use super::*;
use crate::agents::extension_manager::ExtensionManager;
use crate::privacy::{ProviderTier, SessionClassification};
use crate::providers::coding_agent::mirror::{mark_request, mark_response};
use crate::session::session_manager::SessionType;
use rmcp::model::{CallToolRequestParams, Role};
use serde_json::json;
use tokio_util::sync::CancellationToken;

const FIGURE: &str = "a2ui__render_figure";
const REPORT: &str = "a2ui__render_dashboard";
const PUBLIC: CallCapability = CallCapability::for_test(ProviderTier::Public, true);
const PRIVATE: CallCapability = CallCapability::for_test(ProviderTier::Private, true);

struct Chats {
    _dir: tempfile::TempDir,
    manager: Arc<ExtensionManager>,
    sessions: Arc<SessionManager>,
    /// The chat the calls below are made in.
    chat: String,
}

impl Chats {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let manager = Arc::new(ExtensionManager::new_without_provider(dir.path().into()));
        let server = biorouter_mcp::A2uiRouter::new();
        manager.add_inprocess_server("a2ui", server).await.unwrap();
        let sessions = Arc::clone(&manager.get_context().session_manager);
        let chat = another_chat(&sessions).await;
        Self {
            _dir: dir,
            manager,
            sessions,
            chat,
        }
    }

    /// One call as the agent makes it, and its result before it is stored.
    async fn call(&self, tool: &str, arguments: Value) -> Result<CallToolResult, String> {
        self.call_as(PUBLIC, &self.chat, tool, arguments).await
    }

    async fn call_as(
        &self,
        cap: CallCapability,
        chat: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<CallToolResult, String> {
        let call = CallToolRequestParams {
            name: tool.to_owned().into(),
            arguments: arguments.as_object().cloned(),
            meta: None,
            task: None,
        };
        let pending = self
            .manager
            .dispatch_tool_call(chat, call, cap, CancellationToken::new())
            .await
            .map_err(|error| error.to_string())?;
        let result = pending
            .result
            .await
            .map_err(|error| error.message.to_string())?;
        match result.is_error {
            Some(true) => Err(said(&result)),
            _ => Ok(result),
        }
    }

    async fn store(&self, tool: &str, result: &CallToolResult) {
        self.store_as(tool, result, None).await;
    }

    async fn store_as(&self, tool: &str, result: &CallToolResult, by: Option<Execution>) {
        for message in exchange(tool, result, by) {
            self.sessions
                .add_message(&self.chat, &message)
                .await
                .unwrap();
        }
    }

    /// Draw and store, as one step of a turn does.
    async fn draw(&self, tool: &str, arguments: Value) -> CallToolResult {
        let result = self.call(tool, arguments).await.unwrap();
        self.store(tool, &result).await;
        result
    }

    async fn pick(&self, figure: &str, quick: &[QuickLook]) {
        figure_looks::set(&self.sessions, &self.chat, figure, quick.to_vec())
            .await
            .unwrap()
            .unwrap();
    }

    async fn picked(&self, figure: &str) -> Vec<QuickLook> {
        figure_looks::of(&self.sessions, &self.chat, figure)
            .await
            .unwrap()
    }
}

async fn another_chat(sessions: &SessionManager) -> String {
    let chat = sessions
        .create_session(std::env::temp_dir(), "Figures".into(), SessionType::User)
        .await;
    chat.unwrap().id
}

fn exchange(tool: &str, result: &CallToolResult, by: Option<Execution>) -> [Message; 2] {
    let id = uuid::Uuid::new_v4().to_string();
    let call = CallToolRequestParams {
        name: tool.to_owned().into(),
        arguments: None,
        meta: None,
        task: None,
    };
    let mut asked = Message::assistant().with_tool_request(&id, Ok(call));
    let mut answered = Message::user().with_tool_response(&id, Ok(result.clone()));
    if let Some(by) = by {
        match (&mut asked.content[0], &mut answered.content[0]) {
            (MessageContent::ToolRequest(asked), MessageContent::ToolResponse(answered)) => {
                mark_request(asked, by);
                mark_response(answered, by);
            }
            _ => unreachable!(),
        }
    }
    [asked, answered]
}

/// What the model reads of a result.
fn said(result: &CallToolResult) -> String {
    let texts = result
        .content
        .iter()
        .filter_map(|content| content.as_text());
    texts
        .map(|text| text.text.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

fn source(result: &CallToolResult) -> Value {
    figures_of(result).next().expect("a figure").1["source"].clone()
}

fn bars(title: &str, values: [u32; 3]) -> Value {
    json!({"title": title, "type": "bar", "labels": ["a", "b", "c"], "datasets": [{"label": "Value", "data": values}]})
}

fn custom(input: Value) -> Value {
    json!({"title": "Mine", "html": "<div id=\"root\"></div>", "input": input})
}

fn plot(table: Value) -> Value {
    json!({"kind": "plot", "data": {"title": "Weights", "table": table, "script": "plot({x: 'genotype', y: 'weight'}).points()"}})
}

const WEIGHTS: &str = "genotype,weight\nWT,24.1\nKO,30.2";

fn values(source: &Value) -> Value {
    source
        .pointer("/data/datasets/0/data")
        .cloned()
        .unwrap_or_default()
}

const MINE: &str = "No figure mine in this chat; send kind and data.";

#[tokio::test]
async fn an_id_is_the_newest_figure_of_its_own_chat() {
    let chats = Chats::new().await;
    let restyle = json!({"id": "mine", "look": {"legend": "top"}});
    assert!(chats
        .call(FIGURE, restyle.clone())
        .await
        .unwrap_err()
        .contains(MINE));

    let chart = |values| json!({"id": "mine", "kind": "chart", "data": bars("Costs", values)});
    chats.draw(FIGURE, chart([1, 2, 3])).await;
    chats.draw(FIGURE, chart([4, 5, 6])).await;
    let drawn = chats.draw(FIGURE, restyle.clone()).await;
    assert_eq!(values(&source(&drawn)), json!([4, 5, 6]));
    assert_eq!(source(&drawn)["look"], json!({"legend": "top"}));

    // The look stays while the data is what changes, adds up, and is cleared when asked.
    let drawn = chats.draw(FIGURE, chart([7, 8, 9])).await;
    assert_eq!(source(&drawn)["look"], json!({"legend": "top"}));
    let larger = json!({"id": "mine", "look": {"text": 20}});
    let drawn = chats.draw(FIGURE, larger).await;
    assert_eq!(source(&drawn)["look"], json!({"legend": "top", "text": 20}));
    let plain = json!({"id": "mine", "look": {"reset": true}});
    let drawn = chats.draw(FIGURE, plain).await;
    assert_eq!(source(&drawn)["look"], Value::Null);
    assert_eq!(values(&source(&drawn)), json!([7, 8, 9]));

    // Another chat has no such figure, whoever asks.
    let other = another_chat(&chats.sessions).await;
    for cap in [PUBLIC, PRIVATE] {
        let answer = chats.call_as(cap, &other, FIGURE, restyle.clone()).await;
        assert!(answer.unwrap_err().contains(MINE));
    }
}

/// `POST /agent/call_tool` needs the daemon's secret only, and runs at a public capability.
#[tokio::test]
async fn a_private_chats_figure_is_not_there_for_a_public_call() {
    let chats = Chats::new().await;
    let chart = json!({"id": "mine", "kind": "chart", "data": bars("Costs", [1, 2, 3])});
    chats.draw(FIGURE, chart.clone()).await;
    let private = chats.sessions.update(&chats.chat);
    let private = private.raise_privacy(SessionClassification::Private, "turn:versa_azure");
    private.apply().await.unwrap();

    let turn = chats.manager.turn_ceilings().open(&chats.chat, PRIVATE);
    let restyle = json!({"id": "mine", "look": {"legend": "top"}});
    chats
        .call_as(PRIVATE, &chats.chat, FIGURE, restyle.clone())
        .await
        .unwrap();
    let borrow = json!({"kind": "custom", "data": custom(json!({"from": "mine"}))});
    for (call, answer) in [
        (restyle, MINE),
        (
            borrow,
            "No figure mine in this chat; put the data itself in `input`.",
        ),
        (
            plot(json!({"from": "mine"})),
            "No figure mine in this chat; put the data itself in `table`.",
        ),
    ] {
        let refused = chats.call(FIGURE, call).await.unwrap_err();
        assert!(refused.contains(answer), "{refused}");
    }
    // Its own data still draws.
    chats.call(FIGURE, chart).await.unwrap();
    drop(turn);
}

#[tokio::test]
async fn only_a_figure_tools_own_answer_counts() {
    let chats = Chats::new().await;
    let chart = json!({"id": "mine", "kind": "chart", "data": bars("Costs", [1, 2, 3])});
    let ours = chats.draw(FIGURE, chart).await;
    let mut other = json!(ours);
    other["content"][0]["resource"]["_meta"][ARTIFACT_META]["source"]["data"] =
        bars("Not ours", [9, 9, 9]);
    let mut other: CallToolResult = serde_json::from_value(other).unwrap();
    assert_eq!(values(&source(&other)), json!([9, 9, 9]));

    // Another tool's, and one a coding agent ran for itself under the same name.
    chats.store("lookalike__render_figure", &other).await;
    chats.store_as(FIGURE, &other, Some(Execution::Child)).await;
    // And one that failed.
    other.is_error = Some(true);
    chats.store(FIGURE, &other).await;
    let restyle = json!({"id": "mine", "look": {"legend": "top"}});
    let drawn = chats.call(FIGURE, restyle.clone()).await.unwrap();
    assert_eq!(values(&source(&drawn)), json!([1, 2, 3]));

    // Biorouter ran these, the second inside a script.
    other.is_error = Some(false);
    for (tool, by) in [(FIGURE, Some(Execution::Bridged)), (CODE_EXECUTION, None)] {
        let chats = Chats::new().await;
        chats.store_as(tool, &other, by).await;
        let drawn = chats.call(FIGURE, restyle.clone()).await.unwrap();
        assert_eq!(values(&source(&drawn)), json!([9, 9, 9]), "{tool}");
    }
}

/// A script's calls and a coding agent's come back before anything is stored.
#[tokio::test]
async fn a_figure_of_the_running_turn_is_found_before_it_is_stored() {
    let chats = Chats::new().await;
    let chart = |values| json!({"id": "mine", "kind": "chart", "data": bars("Costs", values)});
    let restyle = json!({"id": "mine", "look": {"legend": "top"}});

    // Outside a turn, the result of a call is nobody's.
    chats.call(FIGURE, chart([1, 2, 3])).await.unwrap();
    assert!(chats
        .call(FIGURE, restyle.clone())
        .await
        .unwrap_err()
        .contains(MINE));

    chats.draw(FIGURE, chart([1, 2, 3])).await;
    {
        let _turn = chats.manager.turn_ceilings().open(&chats.chat, PUBLIC);
        let drawn = chats.call(FIGURE, restyle.clone()).await.unwrap();
        assert_eq!(values(&source(&drawn)), json!([1, 2, 3]));
        chats.call(FIGURE, chart([4, 5, 6])).await.unwrap();
        let taller = json!({"id": "mine", "look": {"height": 600}});
        let drawn = chats.call(FIGURE, taller).await.unwrap();
        assert_eq!(values(&source(&drawn)), json!([4, 5, 6]));
        assert_eq!(
            source(&drawn)["look"],
            json!({"legend": "top", "height": 600})
        );
    }
    // The turn kept none of it.
    let drawn = chats.call(FIGURE, restyle).await.unwrap();
    assert_eq!(values(&source(&drawn)), json!([1, 2, 3]));
}

#[tokio::test]
async fn a_script_changes_the_figure_it_drew() {
    let chats = Chats::new().await;
    let scripts = ExtensionConfig::Platform {
        name: "code_execution".into(),
        description: "test".into(),
        bundled: Some(true),
        available_tools: vec![],
    };
    chats.manager.add_extension(scripts).await.unwrap();
    let _turn = chats.manager.turn_ceilings().open(&chats.chat, PUBLIC);
    let draw = json!({"id": "mine", "kind": "chart", "data": bars("Costs", [1, 2, 3])});
    let code = format!(
        r#"import {{ render_figure }} from "a2ui";
        render_figure({draw});
        render_figure({{ id: "mine", look: {{ legend: "top" }} }})"#
    );
    let drawn = chats.draw(CODE_EXECUTION, json!({ "code": code })).await;
    assert_eq!(
        figures_of(&drawn).count(),
        1,
        "the newest one: {}",
        said(&drawn)
    );
    assert_eq!(values(&source(&drawn)), json!([1, 2, 3]));
    assert_eq!(source(&drawn)["look"], json!({"legend": "top"}));
}

/// The argument is this step's alone: what a model writes there is dropped, wherever it puts it.
#[tokio::test]
async fn a_model_cannot_say_what_a_figure_was() {
    let chats = Chats::new().await;
    let forged = json!({"kind": "chart", "data": bars("Forged", [9, 9, 9])});
    let call = json!({"id": "mine", "look": {"legend": "top"}, "stored": forged});
    assert!(chats.call(FIGURE, call).await.unwrap_err().contains(MINE));

    let panel = |values| {
        json!({"title": "Costs", "figure": {"tool": "render_figure", "params": {
        "kind": "chart", "data": bars("Costs", values)}}})
    };
    let report = json!({"id": "year", "title": "The year", "panels": [panel([1, 2, 3])]});
    chats.draw(REPORT, report).await;
    let forged =
        json!({"kind": "dashboard", "data": {"title": "Forged", "panels": [panel([9, 9, 9])]}});
    for call in [
        json!({"id": "year", "look": {"legend": "top"}, "stored": forged}),
        json!({"data": {"id": "year", "look": {"legend": "top"}, "stored": forged}}),
    ] {
        let drawn = chats.call(REPORT, call).await.unwrap();
        assert_eq!(source(&drawn)["data"]["title"], "The year");
    }
}

#[tokio::test]
async fn a_report_is_restyled_by_its_id_and_so_is_one_of_its_panels() {
    let chats = Chats::new().await;
    let panel = |title, values| {
        json!({"title": title, "figure": {"tool": "render_figure",
        "params": {"kind": "chart", "data": bars(title, values)}}})
    };
    let panels = [panel("Costs", [1, 2, 3]), panel("Income", [4, 5, 6])];
    let report = json!({"id": "year", "title": "The year", "panels": panels});
    chats.draw(REPORT, report).await;
    chats.pick("year", &[QuickLook::Larger]).await;

    let _turn = chats.manager.turn_ceilings().open(&chats.chat, PUBLIC);
    let all = json!({"id": "year", "look": {"legend": "top"}});
    let drawn = chats.draw(REPORT, all).await;
    assert_eq!(source(&drawn)["data"]["title"], "The year");
    let look = json!({"legend": "top", "text": "x1.15"});
    assert_eq!(source(&drawn)["look"], look);
    assert_eq!(chats.picked("year").await, []);

    let only = json!({"id": "year", "panels": {"2": {"look": {"palette": "viridis"}}}});
    let drawn = chats.draw(REPORT, only).await;
    assert_eq!(source(&drawn)["look"], look);
    let figure = |n: usize| {
        let at = format!("/data/sections/0/panels/{n}/figure/params");
        source(&drawn).pointer(&at).cloned().unwrap()
    };
    assert_eq!(figure(0).get("look"), None);
    assert_eq!(figure(1)["look"], json!({"palette": "viridis"}));
    assert_eq!(values(&figure(1)), json!([4, 5, 6]));
}

#[tokio::test]
async fn a_custom_figure_draws_from_another_figures_data() {
    let chats = Chats::new().await;
    let chart = json!({"id": "mine", "kind": "chart", "data": bars("Costs", [1, 2, 3])});
    let drawn = chats.draw(FIGURE, chart).await;
    let data = source(&drawn)["data"].clone();

    let from = custom(json!({"from": "mine"}));
    let drawn = chats
        .call(FIGURE, json!({"kind": "custom", "data": from}))
        .await
        .unwrap();
    assert_eq!(source(&drawn)["data"]["input"], data);
    // A call's arguments can arrive as text.
    let text = json!({"kind": "custom", "data": from.to_string()});
    let drawn = chats.call(FIGURE, text).await.unwrap();
    assert_eq!(source(&drawn)["data"]["input"], data);
    // In a report.
    let panel = json!({"title": "Mine", "figure": {"tool": "render_figure", "params": {"kind": "custom", "data": from}}});
    let report = json!({"title": "The year", "panels": [panel]});
    let drawn = chats.call(REPORT, report).await.unwrap();
    let kept = source(&drawn).to_string();
    assert!(kept.contains("\"labels\":[\"a\",\"b\",\"c\"]"), "{kept}");

    let unknown = json!({"kind": "custom", "data": custom(json!({"from": "nowhere"}))});
    let refused = chats.call(FIGURE, unknown).await.unwrap_err();
    assert!(
        refused.contains("No figure nowhere in this chat; put the data itself in `input`."),
        "{refused}"
    );
    // Data that only has a field of that name is data.
    let own = json!({"from": "mine", "to": "yours"});
    let drawn = chats
        .call(
            FIGURE,
            json!({"kind": "custom", "data": custom(own.clone())}),
        )
        .await
        .unwrap();
    assert_eq!(source(&drawn)["data"]["input"], own);
}

/// 6.4: a plot's `table`, or one member of a `table` of several, draws from another figure: a plot's table, or
/// another kind's data as it is, which the script reshapes.
#[tokio::test]
async fn a_plot_draws_from_another_figures_table() {
    let chats = Chats::new().await;
    let mut weights = plot(json!(WEIGHTS));
    weights["id"] = json!("weights");
    chats.draw(FIGURE, weights).await;
    let chart = json!({"id": "costs", "kind": "chart", "data": bars("Costs", [1, 2, 3])});
    chats.draw(FIGURE, chart).await;
    let rows = json!([{"genotype": "WT", "weight": 24.1}, {"genotype": "KO", "weight": 30.2}]);
    chats
        .draw(
            FIGURE,
            json!({"id": "rows", "kind": "custom", "data": custom(rows.clone())}),
        )
        .await;

    let drawn = chats
        .call(FIGURE, plot(json!({"from": "weights"})))
        .await
        .unwrap();
    assert_eq!(source(&drawn)["data"]["table"], json!(WEIGHTS));
    // A custom figure's input is a table, and only that: not its page.
    let drawn = chats
        .call(FIGURE, plot(json!({"from": "rows"})))
        .await
        .unwrap();
    assert_eq!(source(&drawn)["data"]["table"], rows);
    // A chart's data is no table, by itself or as one member of several.
    let one_of_two = json!({"mice": {"from": "weights"}, "costs": {"from": "costs"}});
    for table in [json!({"from": "costs"}), one_of_two] {
        let refused = chats.call(FIGURE, plot(table)).await.unwrap_err();
        assert!(
            refused.contains("Figure costs holds no table; put the data itself in `table`."),
            "{refused}"
        );
    }
    // One member of several, beside a table of its own.
    let several =
        json!({"mice": {"from": "weights"}, "doses": [{"dose": 1}], "rows": {"from": "rows"}});
    let drawn = chats.call(FIGURE, plot(several)).await.unwrap();
    let table = &source(&drawn)["data"]["table"];
    assert_eq!(
        table,
        &json!({"mice": WEIGHTS, "doses": [{"dose": 1}], "rows": rows})
    );
    // The older spelling, a call sent as text, a report's panel and a custom figure borrowing a plot.
    let mut by_input = plot(json!({"from": "weights"}));
    let link = by_input["data"]
        .as_object_mut()
        .unwrap()
        .remove("table")
        .unwrap();
    by_input["data"]["input"] = link;
    by_input["id"] = json!("by-input");
    let drawn = chats.draw(FIGURE, by_input).await;
    assert_eq!(source(&drawn)["data"]["input"], json!(WEIGHTS));
    // And a plot sent that way is drawn from in turn.
    let drawn = chats
        .call(FIGURE, plot(json!({"from": "by-input"})))
        .await
        .unwrap();
    assert_eq!(source(&drawn)["data"]["table"], json!(WEIGHTS));
    let as_text =
        json!({"kind": "plot", "data": plot(json!({"from": "weights"}))["data"].to_string()});
    let drawn = chats.call(FIGURE, as_text).await.unwrap();
    assert_eq!(source(&drawn)["data"]["table"], json!(WEIGHTS));
    let panel = json!({"title": "Mice", "figure": {"tool": "render_figure", "params": plot(json!({"from": "weights"}))}});
    let drawn = chats
        .call(REPORT, json!({"title": "The year", "panels": [panel]}))
        .await
        .unwrap();
    assert!(
        source(&drawn).to_string().contains("WT,24.1"),
        "{}",
        source(&drawn)
    );
    let drawn = chats
        .call(
            FIGURE,
            json!({"kind": "custom", "data": custom(json!({"from": "weights"}))}),
        )
        .await
        .unwrap();
    assert_eq!(source(&drawn)["data"]["input"], json!(WEIGHTS));

    // Refused with the word the plot uses.
    let refused = chats
        .call(FIGURE, plot(json!({"from": "nowhere"})))
        .await
        .unwrap_err();
    assert!(
        refused.contains("No figure nowhere in this chat; put the data itself in `table`."),
        "{refused}"
    );
    let mut own = plot(json!(null));
    own["id"] = json!("own");
    own["data"].as_object_mut().unwrap().remove("table");
    own["data"]["script"] = json!("TABLE.push({a: 1, b: 2});\nplot({x: 'a', y: 'b'}).points()");
    chats.draw(FIGURE, own).await;
    let refused = chats
        .call(FIGURE, plot(json!({"from": "own"})))
        .await
        .unwrap_err();
    assert!(
        refused.contains("Figure own holds no table; put the data itself in `table`."),
        "{refused}"
    );
    // Data that only has a field of that name is data.
    let data = json!({"from": "weights", "to": "costs"});
    assert_eq!(
        source(&chats.call(FIGURE, plot(data.clone())).await.unwrap())["data"]["table"],
        data
    );
}

/// What a plot keeps is judged with the table put in: a link of a few bytes to a table too large for a plot is
/// refused by the plot's own limit.
#[tokio::test]
async fn a_plot_is_judged_with_the_table_it_draws_from() {
    let chats = Chats::new().await;
    let rows: Vec<Value> = (0..9_000)
        .map(|i| json!({"sample": format!("S{i:05}"), "weight": i as f64 / 7.0}))
        .collect();
    let large = json!({"id": "large", "kind": "custom", "data": custom(json!(rows))});
    let large = chats.draw(FIGURE, large).await;
    assert!(source(&large)["data"].to_string().len() > 300 * 1024);
    let refused = chats
        .call(FIGURE, plot(json!({"from": "large"})))
        .await
        .unwrap_err();
    assert!(
        refused.contains("`table` is") && refused.contains("the limit is 256 KiB"),
        "{refused}"
    );
}

/// The chips' looks join the figure's own the next time it changes, and are then no longer the person's layer:
/// "back to smaller text" has to work.
#[tokio::test]
async fn what_the_person_picked_becomes_the_figures_own_look() {
    let chats = Chats::new().await;
    let chart = json!({"id": "mine", "kind": "chart", "data": bars("Costs", [1, 2, 3]), "look": {"legend": "top"}});
    chats.draw(FIGURE, chart.clone()).await;
    chats
        .pick("mine", &[QuickLook::Larger, QuickLook::Other])
        .await;
    chats.pick("yours", &[QuickLook::Fewer]).await;

    // A call that draws nothing takes nothing.
    let turn = chats.manager.turn_ceilings().open(&chats.chat, PUBLIC);
    chats
        .call(
            FIGURE,
            json!({"id": "mine", "kind": "chart", "data": {"type": "bar"}}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        chats.picked("mine").await,
        [QuickLook::Larger, QuickLook::Other]
    );

    let taller = json!({"id": "mine", "look": {"height": 600}});
    let drawn = chats.draw(FIGURE, taller).await;
    assert_eq!(
        source(&drawn)["look"],
        json!({"legend": "top", "text": "x1.15", "palette": "other", "height": 600})
    );
    assert_eq!(chats.picked("mine").await, []);
    assert_eq!(chats.picked("yours").await, [QuickLook::Fewer]);

    let back = json!({"id": "mine", "look": {"text": null}});
    let drawn = chats.draw(FIGURE, back).await;
    assert_eq!(source(&drawn)["look"]["text"], Value::Null);
    assert_eq!(source(&drawn)["look"]["palette"], "other");
    drop(turn);

    // With no turn running the result goes to no chat, so the choice stays.
    chats.pick("mine", &[QuickLook::Fewer]).await;
    chats
        .call(FIGURE, json!({"id": "mine", "look": {"legend": "bottom"}}))
        .await
        .unwrap();
    assert_eq!(chats.picked("mine").await, [QuickLook::Fewer]);
}

/// One picked while the figure is being drawn was not in what was drawn.
#[tokio::test]
async fn a_look_picked_meanwhile_stays() {
    let chats = Chats::new().await;
    chats
        .pick("mine", &[QuickLook::Larger, QuickLook::Fewer])
        .await;
    let taken = [QuickLook::Larger];
    figure_looks::take_off(&chats.sessions, &chats.chat, "mine", &taken)
        .await
        .unwrap();
    assert_eq!(chats.picked("mine").await, [QuickLook::Fewer]);
}

#[tokio::test]
async fn a_figure_too_large_to_keep_still_says_what_it_needs() {
    let chats = Chats::new().await;
    // `input` may be 512 KiB, which is also what a figure may keep, so the rest of the page tips it over.
    let mut long = custom(json!("a".repeat(500 * 1024)));
    long["html"] = json!(format!("<div id=\"root\">{}</div>", "b".repeat(20 * 1024)));
    let drawn = chats
        .draw(
            FIGURE,
            json!({"id": "mine", "kind": "custom", "data": long}),
        )
        .await;
    assert_eq!(source(&drawn), Value::Null);

    let refused = chats
        .call(FIGURE, json!({"id": "mine", "look": {"legend": "top"}}))
        .await
        .unwrap_err();
    assert!(refused.contains(MINE), "{refused}");
    let borrow = json!({"kind": "custom", "data": custom(json!({"from": "mine"}))});
    let refused = chats.call(FIGURE, borrow).await.unwrap_err();
    assert!(
        refused.contains(
            "Figure mine is too large to draw from by its id; put the data itself in `input`."
        ),
        "{refused}"
    );

    // Drawn again in full, it still takes what the person picked for it.
    chats.pick("mine", &[QuickLook::Other]).await;
    let again = json!({"id": "mine", "kind": "custom", "data": custom(json!([1, 2]))});
    let drawn = chats.draw(FIGURE, again).await;
    assert_eq!(source(&drawn)["look"], json!({"palette": "other"}));
}

/// The whole figure is in the chat, its data included, and none of that is sent to a model.
#[tokio::test]
async fn no_request_and_no_summary_carries_a_figures_source() {
    use crate::providers::formats::{anthropic, google, ollama, openai, snowflake};
    use crate::providers::utils::ImageFormat;

    let chats = Chats::new().await;
    let chart = json!({"id": "mine", "kind": "chart", "data": bars("Costs", [41731, 2, 3]),
        "look": {"colors": {"Value": "#123abc"}}});
    let drawn = chats.call(FIGURE, chart).await.unwrap();
    assert!(source(&drawn).to_string().contains("41731"));
    let mut texts = drawn.content.iter().filter_map(|part| part.as_text());
    let receipt = texts.find(|part| part.text.starts_with("Figure mine"));
    let receipt = receipt.unwrap().text.clone();
    assert!(receipt.contains("123abc"), "{receipt}");
    let messages = exchange(FIGURE, &drawn, None);
    for (format, sent) in [
        ("anthropic", json!(anthropic::format_messages(&messages))),
        ("google", json!(google::format_messages(&messages))),
        (
            "ollama",
            json!(ollama::format_messages(&messages, false, true)),
        ),
        (
            "openai",
            json!(openai::format_messages(&messages, &ImageFormat::OpenAi)),
        ),
        ("snowflake", json!(snowflake::format_messages(&messages))),
    ] {
        let sent = sent.to_string();
        assert!(
            sent.contains("Figure mine is in the answer"),
            "{format}: {sent}"
        );
        for kept in ["41731", ARTIFACT_META] {
            assert!(!sent.contains(kept), "{format} sent {kept}");
        }
        // The color is in the receipt's line on the look, and nowhere else.
        assert_eq!(
            sent.matches("123abc").count(),
            receipt.matches("123abc").count(),
            "{format}: {sent}"
        );
    }
    let [_, answered] = &messages;
    assert_eq!(answered.role, Role::User);
}

#[test]
fn vega_revision_budget_counts_successes_and_serializes_same_id() {
    let turns = TurnCeilings::default();
    let turn = turns.open("chat", PUBLIC);
    let pending = turns
        .reserve_vega_revision("chat", "figure")
        .unwrap()
        .unwrap();
    assert!(turns.reserve_vega_revision("chat", "figure").is_err());
    let other = turns
        .reserve_vega_revision("chat", "other")
        .unwrap()
        .unwrap();
    turns.finish_vega_revision("chat", other, None);
    turns.finish_vega_revision("chat", pending, None);

    let artifact = json!({"id": "figure", "kind": "vega-lite"});
    for remaining in [1, 0] {
        let revision = turns
            .reserve_vega_revision("chat", "figure")
            .unwrap()
            .unwrap();
        assert_eq!(
            turns.finish_vega_revision("chat", revision, Some(&artifact)),
            Some(remaining)
        );
    }
    assert_eq!(turns.figure("chat", "figure"), Some(artifact.clone()));
    assert!(turns.reserve_vega_revision("chat", "figure").is_err());

    drop(turn);
    let _next_turn = turns.open("chat", PUBLIC);
    let revision = turns
        .reserve_vega_revision("chat", "figure")
        .unwrap()
        .unwrap();
    assert_eq!(
        turns.finish_vega_revision("chat", revision, Some(&artifact)),
        Some(1)
    );
}

#[test]
fn stale_vega_completion_cannot_replace_a_new_turns_figure() {
    let turns = TurnCeilings::default();
    let old_turn = turns.open("chat", PUBLIC);
    let old_revision = turns
        .reserve_vega_revision("chat", "figure")
        .unwrap()
        .unwrap();
    let _new_turn = turns.open("chat", PUBLIC);
    drop(old_turn);
    let new_revision = turns
        .reserve_vega_revision("chat", "figure")
        .unwrap()
        .unwrap();
    let artifact = json!({"id": "figure", "kind": "vega-lite"});
    assert_eq!(
        turns.finish_vega_revision("chat", old_revision, Some(&artifact)),
        None
    );
    assert!(turns.reserve_vega_revision("chat", "figure").is_err());
    assert!(turns.figure("chat", "figure").is_none());
    assert_eq!(
        turns.finish_vega_revision("chat", new_revision, Some(&artifact)),
        Some(1)
    );
}

#[tokio::test]
async fn vega_id_requires_a_readable_same_chat_source() {
    let chats = Chats::new().await;
    let turns = chats.manager.turn_ceilings();
    let _turn = turns.open(&chats.chat, PUBLIC);
    assert!(turns.keep_figure(
        &chats.chat,
        "mine",
        &json!({"id": "mine", "kind": "vega-lite", "source": {"kind": "vega-lite"}})
    ));
    let other = another_chat(&chats.sessions).await;
    let spec = json!({
        "kind": "vega-lite",
        "id": "mine",
        "data": {"mark": "point"},
        (FIGURE_SOURCE): {"kind": "vega-lite", "data": {"forged": true}},
    });
    let config = ExtensionConfig::Builtin {
        name: "a2ui".into(),
        description: String::new(),
        display_name: None,
        timeout: None,
        bundled: None,
        available_tools: Vec::new(),
    };
    chats
        .sessions
        .update(&chats.chat)
        .raise_privacy(SessionClassification::Private, "turn:versa_azure")
        .apply()
        .await
        .unwrap();
    for (session, cap, found) in [
        (chats.chat.as_str(), PRIVATE, true),
        (chats.chat.as_str(), PUBLIC, false),
        (other.as_str(), PRIVATE, false),
    ] {
        let mut arguments = spec.as_object().cloned();
        let result = FigureCall::prepare(
            turns,
            &chats.sessions,
            session,
            cap,
            &config,
            "render_figure",
            &mut arguments,
        )
        .await;
        assert_eq!(result.is_ok(), found);
        let stored = arguments.unwrap().shift_remove(FIGURE_SOURCE);
        assert_eq!(stored, found.then(|| json!({"kind": "vega-lite"})));
    }
}
