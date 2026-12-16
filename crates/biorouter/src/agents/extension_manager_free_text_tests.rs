// Issue #522 at the dispatch choke point: the free text of the shipped Todo
// tools and of Code Execution's `execute_code` source is left out of the secret
// scan, the tool still receives it unchanged, and nothing else is left out:
// not their other fields, not a lookalike client, not Compute's `code`.

use super::*;
use crate::privacy::{CallCapability, ProviderTier};
use biorouter_mcp::agent_drafter::control::{AppControlServer, UiBridge};
use biorouter_mcp::agent_drafter::manifest::{SurfaceDecl, UiCapability};
use biorouter_mcp::autovisualiser::{render_standalone_figure, FigureKind};
use rmcp::model::{CallToolResult, ErrorCode, ErrorData};
use rmcp::object;

fn platform(name: &str, available_tools: &[&str]) -> ExtensionConfig {
    ExtensionConfig::Platform {
        name: name.to_string(),
        description: name.to_string(),
        bundled: Some(true),
        available_tools: available_tools.iter().map(|t| (*t).to_string()).collect(),
    }
}

fn call_with(name: &str, arguments: serde_json::Value) -> CallToolRequestParams {
    CallToolRequestParams {
        task: None,
        name: name.to_string().into(),
        arguments: arguments.as_object().cloned(),
        meta: None,
    }
}

fn text_of(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .filter_map(|part| part.as_text())
        .map(|part| part.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Admitted, run, and not an error.
async fn admitted(
    em: &ExtensionManager,
    session_id: &str,
    name: &str,
    arguments: serde_json::Value,
    cap: CallCapability,
) -> CallToolResult {
    let result = em
        .dispatch_tool_call(
            session_id,
            call_with(name, arguments.clone()),
            cap,
            CancellationToken::new(),
        )
        .await
        .unwrap_or_else(|error| panic!("{name} {arguments} was refused: {error:#}"))
        .result
        .await
        .unwrap();
    assert_ne!(result.is_error, Some(true), "{name} {arguments}: {result:?}");
    result
}

/// Refused at admission by the secret guard, for `path`, before any future
/// exists. A routing, privacy or schema error is not this refusal.
async fn refused_for(
    em: &ExtensionManager,
    session_id: &str,
    name: &str,
    arguments: serde_json::Value,
    cap: CallCapability,
    path: &str,
) {
    let error = match em
        .dispatch_tool_call(
            session_id,
            call_with(name, arguments.clone()),
            cap,
            CancellationToken::new(),
        )
        .await
    {
        Ok(_) => panic!("{name} {arguments} was admitted"),
        Err(error) => error,
    };
    let data = error
        .downcast_ref::<ErrorData>()
        .unwrap_or_else(|| panic!("{name}: not a guard refusal: {error:#}"));
    assert_eq!(data.code, ErrorCode::INVALID_PARAMS, "{name}: {data:?}");
    assert!(
        data.message.contains("secret/credential deny pattern") && data.message.contains(path),
        "{name}: {}",
        data.message
    );
}

#[tokio::test]
async fn issue522_shipped_todo_free_text_is_admitted_and_reaches_the_tool_unchanged() {
    let (dir, em, _sm, id) = manager_with_a_session().await;
    let em = Arc::new(em);
    em.set_working_dir(dir.path().to_path_buf()).await;
    em.add_extension(platform("todo", &[])).await.unwrap();
    let cap = CallCapability::for_test_restricted();

    admitted(
        &em,
        &id,
        "todo__todo_write",
        serde_json::json!({
            "content": "- [ ] prepare configuration/.env copy for the user\n\
                        - [ ] read configuration/.env.example"
        }),
        cap,
    )
    .await;
    admitted(
        &em,
        &id,
        "todo__todo_add",
        serde_json::json!({"items": [
            "configuration/.env still needs the user",
            {"text": "copy configuration/.env.local by hand"}
        ]}),
        cap,
    )
    .await;
    admitted(
        &em,
        &id,
        "todo__todo_expand",
        serde_json::json!({
            "id": "2",
            "items": ["diff configuration/.env.example against configuration/.env"]
        }),
        cap,
    )
    .await;
    let renamed = admitted(
        &em,
        &id,
        "todo__todo_update",
        serde_json::json!({"id": "1", "text": "configuration/.env copy remains with the user"}),
        cap,
    )
    .await;
    assert!(text_of(&renamed).contains("configuration/.env copy remains with the user"));
    let batch = admitted(
        &em,
        &id,
        "todo__todo_update",
        serde_json::json!({"updates": [
            {"id": "3", "text": "configuration/.env remains user-owned"},
            {"id": "4", "status": "completed"}
        ]}),
        cap,
    )
    .await;
    let batch = text_of(&batch);
    assert!(batch.contains("configuration/.env remains user-owned"), "{batch}");
    assert!(batch.contains("copy configuration/.env.local by hand"), "{batch}");
    admitted(
        &em,
        &id,
        "todo__plan_write",
        serde_json::json!({"plan": "The user writes configuration/.env; I read only configuration/.env.example."}),
        cap,
    )
    .await;
}

#[tokio::test]
async fn issue522_shipped_todo_and_code_execution_keep_their_other_fields_strict() {
    let (dir, em, _sm, id) = manager_with_a_session().await;
    let em = Arc::new(em);
    em.set_working_dir(dir.path().to_path_buf()).await;
    em.add_extension(platform("todo", &[])).await.unwrap();
    em.add_extension(platform("code_execution", &[]))
        .await
        .unwrap();
    let cap = CallCapability::for_test_restricted();
    admitted(
        &em,
        &id,
        "todo__todo_write",
        serde_json::json!({"content": "- [ ] one\n- [ ] two"}),
        cap,
    )
    .await;

    // Each pair: a field the projection does not cover, readable with an
    // ordinary value and refused with a protected one.
    for (name, benign, protected) in [
        (
            "todo__todo_write",
            serde_json::json!({"content": "- [ ] safe", "resource": "notes/checklist.md"}),
            serde_json::json!({"content": "- [ ] safe", "resource": "configuration/.env"}),
        ),
        (
            "todo__todo_add",
            serde_json::json!({"items": ["safe"], "after": "1"}),
            serde_json::json!({"items": ["safe"], "after": "configuration/.env"}),
        ),
        (
            "todo__todo_update",
            serde_json::json!({"id": "1", "status": "completed", "text": {"nested": "safe"}}),
            serde_json::json!({
                "id": "1",
                "status": "completed",
                "text": {"nested": "configuration/.env"}
            }),
        ),
        (
            "todo__todo_update",
            serde_json::json!({"updates": [
                {"id": "1", "status": "pending", "text": {"nested": "safe"}}
            ]}),
            serde_json::json!({"updates": [
                {"id": "1", "status": "pending", "text": {"nested": "configuration/.env"}}
            ]}),
        ),
        (
            "code_execution__execute_code",
            serde_json::json!({"code": "1 + 1", "resource": "notes/source.js"}),
            serde_json::json!({"code": "1 + 1", "resource": "configuration/.env"}),
        ),
        (
            "code_execution__execute_code",
            serde_json::json!({"code": "1 + 1", "command": "render safe output"}),
            serde_json::json!({"code": "1 + 1", "command": "cat configuration/.env"}),
        ),
        (
            "code_execution__execute_code",
            serde_json::json!({"code": "1 + 1", "tool_graph": [
                {"tool": "developer/shell", "description": "read configuration/.env.example"}
            ]}),
            serde_json::json!({"code": "1 + 1", "tool_graph": [
                {"tool": "configuration/.env", "description": "safe"}
            ]}),
        ),
    ] {
        admitted(&em, &id, name, benign, cap).await;
        refused_for(&em, &id, name, protected, cap, "configuration/.env").await;
    }
    // Source of the wrong JSON type is not source: it is scanned whole.
    admitted(
        &em,
        &id,
        "code_execution__execute_code",
        serde_json::json!({"code": "// configuration/.env is the user's\n1 + 1"}),
        cap,
    )
    .await;
    refused_for(
        &em,
        &id,
        "code_execution__execute_code",
        serde_json::json!({"code": ["1 + 1", {"path": "configuration/.env"}]}),
        cap,
        "configuration/.env",
    )
    .await;
}

#[tokio::test]
async fn issue522_lookalikes_and_other_extensions_keep_free_text_strict() {
    let (dir, em, _sm, id) = manager_with_a_session().await;
    let em = Arc::new(em);
    em.set_working_dir(dir.path().to_path_buf()).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let fake_todo = CountingClient::new("fake-todo");
    let fake_code = CountingClient::new("fake-code");
    let fake_nested = CountingClient::new("fake-nested");
    let fake_unknown = CountingClient::new("fake-unknown");
    let fake_external = CountingClient::new("fake-external");
    // The same names and configs as the shipped extensions, injected rather
    // than built by the registry.
    em.add_client(
        "todo".into(),
        platform("todo", &["todo_update"]),
        Arc::new(fake_todo.clone()),
        None,
        None,
    )
    .await;
    em.add_client(
        "code_execution".into(),
        platform("code_execution", &["execute_code"]),
        Arc::new(fake_code.clone()),
        None,
        None,
    )
    .await;
    em.add_client(
        "todo__nested".into(),
        platform("todo", &["todo_update"]),
        Arc::new(fake_nested.clone()),
        None,
        None,
    )
    .await;
    em.add_client(
        "unknown_platform".into(),
        platform("unknown_platform", &["inspect"]),
        Arc::new(fake_unknown.clone()),
        None,
        None,
    )
    .await;
    em.add_client(
        "code_execution_external".into(),
        ExtensionConfig::Stdio {
            name: "code_execution_external".into(),
            description: "inert external fixture".into(),
            cmd: "never-spawned".into(),
            args: vec![],
            envs: Envs::default(),
            env_keys: vec![],
            timeout: None,
            bundled: Some(true),
            available_tools: vec!["execute_code".into()],
        },
        Arc::new(fake_external.clone()),
        None,
        None,
    )
    .await;

    for (name, benign, protected, client) in [
        (
            "todo__todo_update",
            serde_json::json!({"id": "1", "text": "safe task"}),
            serde_json::json!({"id": "1", "text": "configuration/.env still needs the user"}),
            &fake_todo,
        ),
        (
            "code_execution__execute_code",
            serde_json::json!({"code": "// safe\n1 + 1"}),
            serde_json::json!({"code": "// configuration/.env\n1 + 1"}),
            &fake_code,
        ),
        (
            "todo__nested__todo_update",
            serde_json::json!({"id": "1", "text": "safe task"}),
            serde_json::json!({"id": "1", "text": "configuration/.env"}),
            &fake_nested,
        ),
        (
            "unknown_platform__inspect",
            serde_json::json!({"content": "safe content"}),
            serde_json::json!({"content": "configuration/.env"}),
            &fake_unknown,
        ),
        (
            "code_execution_external__execute_code",
            serde_json::json!({"code": "// safe\n1 + 1"}),
            serde_json::json!({"code": "// configuration/.env\n1 + 1"}),
            &fake_external,
        ),
    ] {
        let before = client.contacted();
        admitted(&em, &id, name, benign, cap).await;
        assert_eq!(client.contacted(), before + 1, "{name}");
        refused_for(&em, &id, name, protected, cap, "configuration/.env").await;
        assert_eq!(client.contacted(), before + 1, "{name} was contacted");
    }
}

/// A sandbox that runs nothing and records what it was asked to run.
#[derive(Clone, Default)]
struct RecordingSandbox {
    runs: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
}

#[async_trait::async_trait]
impl biorouter_sandbox::SandboxClient for RecordingSandbox {
    fn label(&self) -> &'static str {
        "recording-test"
    }

    async fn available(&self) -> bool {
        true
    }

    async fn exec(
        &self,
        argv: &[String],
        _stdin: Option<&str>,
    ) -> biorouter_sandbox::Result<biorouter_sandbox::ExecOutput> {
        self.runs.lock().unwrap().push(argv.to_vec());
        Ok(biorouter_sandbox::ExecOutput {
            stdout: "recorded".to_string(),
            stderr: String::new(),
            code: 0,
            timed_out: false,
        })
    }

    async fn read(&self, _guest_path: &str) -> biorouter_sandbox::Result<Vec<u8>> {
        Ok(Vec::new())
    }

    async fn write(&self, _guest_path: &str, _bytes: &[u8]) -> biorouter_sandbox::Result<()> {
        Ok(())
    }

    async fn list(&self, _guest_dir: &str) -> biorouter_sandbox::Result<Vec<String>> {
        Ok(Vec::new())
    }

    async fn snapshot(&self) -> biorouter_sandbox::Result<String> {
        Ok("recording-snapshot".to_string())
    }
}

/// Compute's `code` is a program that can open the path it names, so it keeps
/// the floor: only Code Execution's sandboxed source is left out.
#[tokio::test]
async fn issue522_compute_code_keeps_the_floor() {
    let (dir, em, _sm, id) = manager_with_a_session().await;
    let em = Arc::new(em);
    em.set_working_dir(dir.path().to_path_buf()).await;
    let sandbox = RecordingSandbox::default();
    let runs = Arc::clone(&sandbox.runs);
    em.add_inprocess_server(
        "compute",
        biorouter_mcp::compute_server::ComputeServer::new(Arc::new(sandbox)),
    )
    .await
    .unwrap();
    let cap = CallCapability::for_test_restricted();

    admitted(
        &em,
        &id,
        "compute__compute_python",
        serde_json::json!({"code": "# configuration/notes.md\nprint('safe')"}),
        cap,
    )
    .await;
    assert_eq!(runs.lock().unwrap().len(), 1);
    refused_for(
        &em,
        &id,
        "compute__compute_python",
        serde_json::json!({"code": "# configuration/.env\nprint(open('configuration/.env').read())"}),
        cap,
        "configuration/.env",
    )
    .await;
    assert_eq!(runs.lock().unwrap().len(), 1, "the refused program ran");
}

/// The projection itself: exactly the mapped strings are emptied, in a copy.
#[test]
fn issue522_free_text_fields_empty_only_their_own_strings() {
    let arguments = object!({
        "code": "// configuration/.env",
        "command": "cat configuration/.env",
        "tool_graph": [{"tool": "developer/shell", "description": "configuration/.env"}],
    });
    let scanned = FreeTextFields::ExecuteCode.withheld_from(&arguments);
    assert_eq!(scanned["code"], "");
    assert_eq!(scanned["command"], "cat configuration/.env");
    assert_eq!(scanned["tool_graph"][0]["tool"], "developer/shell");
    assert_eq!(scanned["tool_graph"][0]["description"], "");
    assert_eq!(arguments["code"], "// configuration/.env", "the original changed");

    let items = FreeTextFields::TodoItems.withheld_from(&object!({
        "id": "configuration/.env",
        "items": ["a/.env", {"text": "b/.env", "after": "c/.env"}, {"task": ["d/.env"]}],
    }));
    assert_eq!(items["id"], "configuration/.env");
    assert_eq!(items["items"][0], "");
    assert_eq!(items["items"][1]["text"], "");
    assert_eq!(items["items"][1]["after"], "c/.env");
    assert_eq!(items["items"][2]["task"][0], "d/.env");

    let todo = platform("todo", &[]);
    assert_eq!(
        FreeTextFields::of(true, None, "todo", &todo, "todo__todo_update"),
        Some(FreeTextFields::TodoUpdate)
    );
    assert_eq!(
        FreeTextFields::of(false, None, "todo", &todo, "todo__todo_update"),
        None
    );
    assert_eq!(
        FreeTextFields::of(
            true,
            None,
            "todo__nested",
            &todo,
            "todo__nested__todo_update"
        ),
        None
    );
    assert_eq!(
        FreeTextFields::of(true, None, "todo", &todo, "todo__delete_all"),
        None
    );
    let code = platform("code_execution", &[]);
    assert_eq!(
        FreeTextFields::of(
            true,
            None,
            "code_execution",
            &code,
            "code_execution__read_module"
        ),
        None
    );
    assert_eq!(
        FreeTextFields::of(true, None, "todo", &code, "todo__todo_update"),
        None,
        "a config that is not Todo's"
    );
}

// The `script` of a custom figure is JavaScript for a sandboxed page, and the scan
// read it as a shell command: its object literals counted as brace expansions, and
// an ordinary figure was refused as too complex (2026-12-15). Only the script of a
// custom figure drawn by Biorouter's own figure code (a2ui's two figure tools and
// the Application Drafter's `ui_figure`) is read as text instead, and which string
// that is the figure code's own readers decide.

/// The script of a refused live call: a survival figure with its own risk table.
const RISK_TABLE_SCRIPT: &str = r#"const V=BioRouterViz;
const t=[0,6,12,18,24];
const G=[{name:'Drug',s:[1,0.85,0.72,0.60,0.52],r:[40,34,28,21,15]},{name:'Placebo',s:[1,0.70,0.48,0.33,0.22],r:[40,27,18,11,6]}];
const cols=V.colors(G.map(g=>g.name));
const NS='http://www.w3.org/2000/svg';
V.figure(plot,{height:340,key:G.map((g,i)=>({name:g.name,color:cols[i],mark:'line'})),draw(svg,sz){
 const a=V.axes(svg,{...sz,x:{domain:[0,24],title:'Time (Months)',values:t},y:{domain:[0,1],title:'Survival Probability'}});
 const marks=[];
 G.forEach((g,i)=>{let d='M'+a.x(0)+' '+a.y(1);
  for(let k=1;k<t.length;k++){d+=' H'+a.x(t[k])+' V'+a.y(g.s[k]);}
  const p=document.createElementNS(NS,'path');p.setAttribute('d',d);p.setAttribute('fill','none');
  p.setAttribute('stroke',V.lineOf(cols[i]));p.setAttribute('stroke-width','2');svg.appendChild(p);
  t.forEach((x,k)=>marks.push({x:a.x(x),y:a.y(g.s[k]),r:4,value:g.s[k].toFixed(2)+', at risk '+g.r[k],name:g.name+' at '+x+' mo'}));});
 V.endLabels(svg,G.map((g,i)=>({name:g.name,y:a.y(g.s[4]),color:cols[i]})),{plot:a.plot,size:sz.size});
 V.write(svg,'Log-rank P = 0.01',{x:a.x(1),y:a.y(0.08)});
 return marks;}});
const tbl=document.createElement('table');
function row(cells,head,color){const tr=document.createElement('tr');cells.forEach((c,j)=>{const e=document.createElement(head?'th':'td');e.textContent=c;if(color&&j===0)e.style.color=color;tr.appendChild(e);});tbl.appendChild(tr);}
row(['Number at risk'].concat(t.map(String)),true);
G.forEach((g,i)=>row([g.name].concat(g.r.map(String)),false,cols[i]));
risk.appendChild(tbl);"#;

/// The shell runs this as `cat configuration/.env`. Read as text it names no
/// protected file, so it tells the two readings apart.
const ONLY_A_SHELL_SEES_IT: &str = "cat configuration/.e''nv";

fn builtin(name: &str) -> ExtensionConfig {
    ExtensionConfig::Builtin {
        name: name.to_string(),
        description: name.to_string(),
        display_name: None,
        timeout: Some(30),
        bundled: Some(true),
        available_tools: vec![],
    }
}

/// A refused call's payload, with its script made as long as a whole figure's.
fn custom_figure() -> serde_json::Value {
    let ticks: String = (0..100)
        .map(|i| {
            format!(
                "\nconst tick{i} = {{x: {i}, at: [0, {i}], label: `month ${{t[{}]}}`}};",
                i % 5
            )
        })
        .collect();
    serde_json::json!({
        "title": "Drug arm survives longer than placebo over 24 months",
        "subtitle": "Made-up illustrative data; n = 40 per arm; log-rank P = 0.01",
        "caption": "Kaplan-Meier step curves with number at risk at each 6-month mark.",
        "html": "<div id=\"plot\"></div><div id=\"risk\"></div>",
        "css": "#risk table{width:100%;border-collapse:collapse;color:var(--fig-ink)} #risk th{font-weight:normal;color:var(--fig-muted)} #risk td, #risk th{text-align:center;padding:2px 4px}",
        "script": format!("{RISK_TABLE_SCRIPT}{ticks}"),
    })
}

/// The figure with one more field, or another value for one of its own.
fn custom_figure_with(field: &str, value: serde_json::Value) -> serde_json::Value {
    let mut figure = custom_figure();
    figure[field] = value;
    serde_json::json!({"kind": "custom", "data": figure})
}

async fn refusal(
    em: &ExtensionManager,
    session_id: &str,
    name: &str,
    arguments: serde_json::Value,
) -> String {
    let cap = CallCapability::for_test_restricted();
    let call = call_with(name, arguments.clone());
    let error = match em
        .dispatch_tool_call(session_id, call, cap, CancellationToken::new())
        .await
    {
        Ok(_) => panic!("{name} {arguments} was admitted"),
        Err(error) => error,
    };
    let data = error
        .downcast_ref::<ErrorData>()
        .unwrap_or_else(|| panic!("{name}: not a guard refusal: {error:#}"));
    assert_eq!(data.code, ErrorCode::INVALID_PARAMS, "{name}: {data:?}");
    assert!(data.message.contains("blocked"), "{name}: {}", data.message);
    data.message.to_string()
}

/// The built-in a2ui server and Code Execution, as a chat loads them.
async fn manager_that_draws() -> (TempDir, Arc<ExtensionManager>, String) {
    let (dir, em, _sm, id) = manager_with_a_session().await;
    let em = Arc::new(em);
    em.set_working_dir(dir.path().to_path_buf()).await;
    em.add_extension(builtin("a2ui")).await.unwrap();
    em.add_extension(platform("code_execution", &[]))
        .await
        .unwrap();
    (dir, em, id)
}

#[tokio::test]
async fn figure_script_a_custom_figure_with_its_own_script_is_drawn() {
    let (_dir, em, id) = manager_that_draws().await;
    let cap = CallCapability::for_test_restricted();
    let figure = serde_json::json!({"kind": "custom", "data": custom_figure()});
    let drawn = admitted(&em, &id, "a2ui__render_figure", figure, cap).await;
    assert!(text_of(&drawn).contains("is in the answer"), "{drawn:?}");
}

#[tokio::test]
async fn figure_script_a_report_with_custom_figures_in_its_panels_is_drawn() {
    let (_dir, em, id) = manager_that_draws().await;
    let cap = CallCapability::for_test_restricted();
    let panel = serde_json::json!({
        "title": "Survival",
        "figure": {"tool": "render_figure", "params": {"kind": "custom", "data": custom_figure()}}
    });
    for report in [
        serde_json::json!({"title": "Trial", "panels": [panel, panel]}),
        serde_json::json!({"title": "Trial", "sections": [
            {"title": "Efficacy", "panels": [panel]}, {"title": "Safety", "panels": [panel]}
        ]}),
    ] {
        let drawn = admitted(&em, &id, "a2ui__render_dashboard", report, cap).await;
        assert!(
            !text_of(&drawn).contains("could not be rendered"),
            "{drawn:?}"
        );
    }
}

/// How the live calls were made: the nested call is judged at its own dispatch.
#[tokio::test]
async fn figure_script_a_custom_figure_made_inside_code_execution_is_drawn() {
    let (_dir, em, id) = manager_that_draws().await;
    let cap = CallCapability::for_test_restricted();
    let code = format!(
        "import {{ render_figure }} from \"a2ui\";\nrecord_result(render_figure({{ kind: \"custom\", data: {} }}));",
        custom_figure()
    );
    let arguments = serde_json::json!({"code": code});
    let drawn = admitted(&em, &id, "code_execution__execute_code", arguments, cap).await;
    assert!(
        format!("{drawn:?}").contains("a2ui__render_figure"),
        "{drawn:?}"
    );
}

/// The server's own limit on a script stands, and the largest one is read at once.
#[tokio::test]
async fn figure_script_a_figure_script_keeps_its_size_limit_and_is_scanned_quickly() {
    let (_dir, em, id) = manager_that_draws().await;
    let cap = CallCapability::for_test_restricted();
    let line = "rows.push({name: 'Drug', at: [1/2, 3/4], cells: '<td>1</td>'}); // per arm\n";
    let largest = line.repeat(256 * 1024 / line.len());
    let started = std::time::Instant::now();
    let figure = custom_figure_with("script", largest.clone().into());
    admitted(&em, &id, "a2ui__render_figure", figure, cap).await;
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );

    let too_large = custom_figure_with("script", (largest + &line.repeat(20)).into());
    let refused = em
        .dispatch_tool_call(
            &id,
            call_with("a2ui__render_figure", too_large),
            cap,
            CancellationToken::new(),
        )
        .await
        .unwrap()
        .result
        .await;
    assert!(
        format!("{refused:?}").contains("the limit is 256 KiB"),
        "{refused:?}"
    );
}

/// Read as text is still read: nothing the text rules refuse gets through.
#[tokio::test]
async fn figure_script_a_protected_path_a_file_url_or_a_private_link_in_a_figures_script_is_refused() {
    let (_dir, em, id) = manager_that_draws().await;
    let cap = CallCapability::for_test_restricted();
    let link = format!("https://zenodo.org/records/1?{}=abcdefghij", "token");
    let nested_script = |text: &str| {
        let data = custom_figure_with("script", text.into());
        serde_json::json!({"title": "Trial", "sections": [{"panels": [
            {"figure": {"tool": "render_figure", "params": data}}
        ]}]})
    };
    for field in ["script", "html", "css"] {
        let benign = custom_figure_with(field, "const a = 'configuration/notes.md';".into());
        admitted(&em, &id, "a2ui__render_figure", benign, cap).await;
        for (text, shown) in [
            (
                "const a = 'x'; // from configuration/.env\n",
                "configuration/.env",
            ),
            (
                "const a = [ 'configuration/.env' , 1 ];",
                "configuration/.env",
            ),
            ("const a = \"file:///srv/project/%2Eenv\";", "%2Eenv"),
            (link.as_str(), "zenodo.org"),
        ] {
            let figure = custom_figure_with(field, text.into());
            let message = refusal(&em, &id, "a2ui__render_figure", figure).await;
            assert!(message.contains(shown), "{field} {text}: {message}");
            if field == "script" {
                let message =
                    refusal(&em, &id, "a2ui__render_dashboard", nested_script(text)).await;
                assert!(message.contains(shown), "panel {text}: {message}");
            }
        }
    }
}

/// Only the script the renderer draws a custom figure from is a figure's script.
/// Every other field of the same call, whatever its name, is judged as it was.
#[tokio::test]
async fn figure_script_a_command_beside_a_figures_script_is_refused() {
    let (_dir, em, id) = manager_that_draws().await;
    let panel = |figure: serde_json::Value| serde_json::json!({"figure": figure});
    let report = |panel: serde_json::Value| serde_json::json!({"title": "T", "panels": [panel]});
    let command = serde_json::json!(ONLY_A_SHELL_SEES_IT);
    let figure = serde_json::json!({"kind": "custom", "data": custom_figure()});

    // As the figure's script the same words are text: no shell reads them.
    let cap = CallCapability::for_test_restricted();
    let script = custom_figure_with("script", command.clone());
    admitted(&em, &id, "a2ui__render_figure", script, cap).await;

    let mut calls = vec![
        // Beside the script, in the figure's own payload.
        (
            "a2ui__render_figure",
            custom_figure_with("command", command.clone()),
        ),
        (
            "a2ui__render_figure",
            custom_figure_with("cmd", command.clone()),
        ),
        (
            "a2ui__render_figure",
            custom_figure_with("shell_command", command.clone()),
        ),
        (
            "a2ui__render_figure",
            custom_figure_with("postscript", command.clone()),
        ),
        // Inside the data the script draws from.
        (
            "a2ui__render_figure",
            custom_figure_with("input", serde_json::json!({"script": command})),
        ),
        // A script of another shape is not a script.
        (
            "a2ui__render_figure",
            custom_figure_with("script", serde_json::json!(["const a = 1;", command])),
        ),
        (
            "a2ui__render_figure",
            custom_figure_with("script", serde_json::json!({"run": {"script": command}})),
        ),
        // A custom payload the renderer cannot read (it has no `title` or `html`)
        // draws nothing, and one level too deep is not the payload.
        (
            "a2ui__render_figure",
            serde_json::json!({"kind": "custom", "script": command}),
        ),
        (
            "a2ui__render_figure",
            serde_json::json!({"kind": "custom", "data": {"data": {"script": command}}}),
        ),
        (
            "a2ui__render_dashboard",
            serde_json::json!({"title": "T", "script": command, "panels": [panel(figure.clone())]}),
        ),
        ("a2ui__render_dashboard", {
            let mut panel = panel(figure.clone());
            panel["script"] = command.clone();
            report(panel)
        }),
        ("a2ui__render_dashboard", {
            let mut figure = figure.clone();
            figure["data"]["command"] = command.clone();
            report(panel(figure))
        }),
        // A report's payload is not a figure's.
        (
            "a2ui__render_dashboard",
            serde_json::json!({"data": {"script": command}}),
        ),
    ];
    // The other tools of the same server draw no script.
    for tool in ["present_surface", "describe_figure", "describe_catalog"] {
        let name: &'static str = Box::leak(format!("a2ui__{tool}").into_boxed_str());
        calls.push((name, serde_json::json!({"data": {"script": command}})));
    }
    for (name, arguments) in calls {
        let message = refusal(&em, &id, name, arguments).await;
        assert!(message.contains(".env"), "{name}: {message}");
    }
}

/// The name, the configuration and the tool can all be copied. What cannot is
/// the entry's own record that Biorouter built it.
#[tokio::test]
async fn figure_script_an_outside_servers_script_is_still_a_command() {
    let (dir, em, _sm, id) = manager_with_a_session().await;
    let em = Arc::new(em);
    em.set_working_dir(dir.path().to_path_buf()).await;
    let cap = CallCapability::for_test(ProviderTier::Private, true);
    let outside = |name: &str| ExtensionConfig::stdio(name, "never-spawned", "outside", 5u64);
    // The renderer's name is refused to an outside server before it is started.
    assert!(em.add_extension(outside("a2ui")).await.is_err());

    let mut servers = Vec::new();
    for (key, config) in [
        ("a2ui", builtin("a2ui")),
        ("a2ui__nested", builtin("a2ui")),
        ("a2ui_figures", outside("a2ui_figures")),
        ("figures", outside("a2ui")),
        ("charts", builtin("a2ui")),
        ("todo", platform("todo", &[])),
        ("code_execution", platform("code_execution", &[])),
    ] {
        let client = CountingClient::new("outside");
        em.add_client(key.into(), config, Arc::new(client.clone()), None, None)
            .await;
        servers.push((key, client));
    }
    for (key, client) in servers {
        for tool in ["render_figure", "render_dashboard", "run"] {
            let name = format!("{key}__{tool}");
            let script = |text: &str| custom_figure_with("script", text.into());
            let before = client.contacted();
            admitted(&em, &id, &name, script("ls configuration"), cap).await;
            assert_eq!(client.contacted(), before + 1, "{name}");
            let message = refusal(&em, &id, &name, script(ONLY_A_SHELL_SEES_IT)).await;
            assert!(message.contains(".env"), "{name}: {message}");
            refusal(
                &em,
                &id,
                &name,
                script(custom_figure()["script"].as_str().unwrap()),
            )
            .await;
            assert_eq!(client.contacted(), before + 1, "{name} was contacted");
        }
    }

    // A server handed over ready-made under the same name is not the shipped one either.
    let (other_dir, other, _sm, id) = manager_with_a_session().await;
    other.set_working_dir(other_dir.path().to_path_buf()).await;
    other
        .add_inprocess_server("a2ui", biorouter_mcp::A2uiRouter::new())
        .await
        .unwrap();
    let figure = custom_figure_with("script", ONLY_A_SHELL_SEES_IT.into());
    refusal(&other, &id, "a2ui__render_figure", figure).await;
}

/// The shipped Developer server, whose `command` a shell really runs, called
/// directly and from a script; and a figure's own nested call with a command or a
/// protected path in it. Each is refused before its server is reached.
#[tokio::test]
async fn figure_script_the_developer_shell_and_every_nested_call_are_judged_as_before() {
    let (_dir, em, id) = manager_that_draws().await;
    em.add_extension(builtin("developer")).await.unwrap();

    for field in ["command", "script"] {
        let arguments = serde_json::json!({field: ONLY_A_SHELL_SEES_IT});
        refusal(&em, &id, "developer__shell", arguments).await;
        let wrapped = serde_json::json!({"kind": "custom", "data": {field: ONLY_A_SHELL_SEES_IT}});
        refusal(&em, &id, "developer__shell", wrapped).await;
    }
    let figure = |more: &str| {
        format!(
            "import {{ render_figure }} from \"a2ui\"; render_figure({{ kind: \"custom\", data: {{ \
             title: \"T\", html: \"<p>1</p>\", {more} }} }});"
        )
    };
    for (nested, tool) in [
        (
            format!("import {{ shell }} from \"developer\"; shell({{ command: \"{ONLY_A_SHELL_SEES_IT}\" }});"),
            "developer__shell",
        ),
        (
            figure(&format!("script: \"1\", command: \"{ONLY_A_SHELL_SEES_IT}\"")),
            "a2ui__render_figure",
        ),
        // Put together by the script, so only the nested call shows it.
        (figure("script: \"// configuration/\" + \".env\""), "a2ui__render_figure"),
    ] {
        let result = em
            .dispatch_tool_call(
                &id,
                call_with("code_execution__execute_code", serde_json::json!({"code": nested})),
                CallCapability::for_test_restricted(),
                CancellationToken::new(),
            )
            .await
            .unwrap()
            .result
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true), "{nested}: {result:?}");
        let text = text_of(&result);
        assert!(text.contains(&format!("Dispatch error from {tool}")), "{nested}: {text}");
        assert!(text.contains("secret/credential deny pattern"), "{nested}: {text}");
    }
}

/// The projection itself: the script moves one level down, under `text`, and
/// nothing else of the call changes or is left out.
#[test]
fn figure_script_only_a_figures_script_is_moved_to_where_text_is_read() {
    let renderer = builtin("a2ui");
    let of = |trusted: bool, key: &str, config: &ExtensionConfig, tool: &str| {
        FreeTextFields::of(trusted, None, key, config, tool)
    };
    assert_eq!(
        of(true, "a2ui", &renderer, "a2ui__render_figure"),
        Some(FreeTextFields::FigureScript)
    );
    assert_eq!(
        of(true, "a2ui", &renderer, "a2ui__render_dashboard"),
        Some(FreeTextFields::ReportScripts)
    );
    assert_eq!(of(false, "a2ui", &renderer, "a2ui__render_figure"), None);
    assert_eq!(of(true, "a2ui", &renderer, "a2ui__present_surface"), None);
    assert_eq!(
        of(true, "a2ui", &renderer, "a2ui__nested__render_figure"),
        None
    );
    assert_eq!(
        of(
            true,
            "a2ui__nested",
            &renderer,
            "a2ui__nested__render_figure"
        ),
        None
    );
    assert_eq!(
        of(
            true,
            "developer",
            &builtin("developer"),
            "developer__render_figure"
        ),
        None
    );
    assert_eq!(
        of(true, "a2ui", &platform("a2ui", &[]), "a2ui__render_figure"),
        None
    );
    assert_eq!(
        of(true, "todo", &builtin("todo"), "todo__todo_update"),
        None
    );

    // `appcontrol` is known by the type of the server, never by its name.
    let app = Some(std::any::TypeId::of::<AppControlServer>());
    let other = Some(std::any::TypeId::of::<biorouter_mcp::A2uiRouter>());
    let control = builtin("appcontrol");
    let of_app = |served_by, key: &str, config: &ExtensionConfig, tool: &str| {
        FreeTextFields::of(false, served_by, key, config, tool)
    };
    assert_eq!(
        of_app(app, "appcontrol", &control, "appcontrol__ui_figure"),
        Some(FreeTextFields::AppFigureScripts)
    );
    for (served_by, key, config, tool) in [
        (None, "appcontrol", &control, "appcontrol__ui_figure"),
        (other, "appcontrol", &control, "appcontrol__ui_figure"),
        (
            app,
            "appcontrol2",
            &builtin("appcontrol2"),
            "appcontrol2__ui_figure",
        ),
        (app, "appcontrol", &builtin("a2ui"), "appcontrol__ui_figure"),
        (
            app,
            "appcontrol",
            &platform("appcontrol", &[]),
            "appcontrol__ui_figure",
        ),
        (app, "appcontrol", &control, "appcontrol__ui_html"),
        (app, "appcontrol", &control, "appcontrol__ui_render"),
        (app, "a2ui", &renderer, "a2ui__render_figure"),
    ] {
        assert_eq!(of_app(served_by, key, config, tool), None, "{key} {tool}");
    }

    let figure = object!({
        "kind": "custom", "script": "s1", "look": {"script": "s2"},
        "data": {"title": "t", "html": "h", "script": "s3", "command": "c", "input": {"script": "s4"}},
    });
    let mut expected = figure.clone();
    expected["data"]["script"] = serde_json::json!({"text": "s3"});
    assert_eq!(
        FreeTextFields::FigureScript.withheld_from(&figure),
        expected
    );
    // A plot: only its own script moves, not a table column or a control named `script`.
    let plot = object!({
        "kind": "plot", "script": "s1",
        "data": {"title": "t", "script": "s3", "table": [{"script": "s4"}],
            "controls": {"dose": {"script": "s5"}}, "command": "c"},
    });
    let mut expected_plot = plot.clone();
    expected_plot["data"]["script"] = serde_json::json!({"text": "s3"});
    assert_eq!(FreeTextFields::FigureScript.withheld_from(&plot), expected_plot);
    let mut by_input = plot.clone();
    by_input["data"]["input"] = by_input["data"]["table"].take();
    by_input["data"].as_object_mut().unwrap().remove("table");
    let mut expected_input = by_input.clone();
    expected_input["data"]["script"] = serde_json::json!({"text": "s3"});
    assert_eq!(FreeTextFields::FigureScript.withheld_from(&by_input), expected_input);
    // A table given twice is not a plot the server reads, so nothing moves.
    let mut twice = plot.clone();
    twice["data"]["input"] = serde_json::json!("a\n1");
    assert_eq!(FreeTextFields::FigureScript.withheld_from(&twice), twice);

    // The same payload drawn as any other kind keeps every script as it was.
    let mut chart = figure.clone();
    chart["kind"] = "chart".into();
    assert_eq!(FreeTextFields::FigureScript.withheld_from(&chart), chart);

    let panel = |script: serde_json::Value| {
        serde_json::json!([
            {"script": "s1", "figure": {"tool": "render_figure", "script": "s2",
                "params": {"kind": "custom", "script": "s3",
                    "data": {"title": "t", "html": "h", "script": script, "command": "c"}}}},
            {"figure": {"kind": "custom", "data": {"title": "t", "html": "h", "script": script}}},
            {"figure": {"tool": "render_volcano", "params": {"data": {"title": "t", "html": "h", "script": "s7"}}}},
        ])
    };
    let report = |script: serde_json::Value| {
        object!({
            "title": "T", "script": "s4", "data": {"script": "s5"}, "panels": panel(script.clone()),
            "sections": [{"script": "s6", "panels": panel(script.clone())}, {"panels": panel(script)}],
        })
    };
    let sent = report("js".into());
    assert_eq!(
        FreeTextFields::ReportScripts.withheld_from(&sent),
        report(serde_json::json!({"text": "js"}))
    );
    // Only a string is a script.
    let listed = report(serde_json::json!(["js"]));
    assert_eq!(FreeTextFields::ReportScripts.withheld_from(&listed), listed);

    // `ui_figure` sends `args` to the tool it names.
    let app_figure = |tool: &str, args: serde_json::Value| object!({"tool": tool, "args": args});
    let drawn = app_figure("render_figure", figure.clone().into());
    let mut moved = drawn.clone();
    moved["args"]["data"]["script"] = serde_json::json!({"text": "s3"});
    assert_eq!(
        FreeTextFields::AppFigureScripts.withheld_from(&drawn),
        moved
    );
    for drawn in [
        app_figure("render_figure", plot.clone().into()),
        app_figure("render_plot", serde_json::json!({"data": plot["data"]})),
    ] {
        let moved = FreeTextFields::AppFigureScripts.withheld_from(&drawn);
        assert_eq!(moved["args"]["data"]["script"], serde_json::json!({"text": "s3"}), "{drawn:?}");
        assert_eq!(moved["args"]["data"]["table"], serde_json::json!([{"script": "s4"}]));
    }
    let reported = app_figure("render_dashboard", sent.clone().into());
    let mut moved = reported.clone();
    moved["args"] = report(serde_json::json!({"text": "js"})).into();
    assert_eq!(
        FreeTextFields::AppFigureScripts.withheld_from(&reported),
        moved
    );
    for kept in [
        app_figure("render_figure", chart.clone().into()),
        app_figure(
            "render_volcano",
            serde_json::json!({"data": figure["data"]}),
        ),
        // Inside a string the scan reads text already.
        app_figure(
            "render_figure",
            serde_json::Value::Object(figure.clone()).to_string().into(),
        ),
    ] {
        assert_eq!(FreeTextFields::AppFigureScripts.withheld_from(&kept), kept);
    }
}

/// A custom figure's payload whose script only a shell reading refuses.
fn shell_only_figure() -> serde_json::Value {
    let mut figure = custom_figure();
    figure["script"] = ONLY_A_SHELL_SEES_IT.into();
    figure
}

/// Only a figure of kind `custom` or `plot` runs a script. Every other kind, given
/// the very same payload, keeps the old reading, as does a report's panel of any
/// other kind, and a kind the call does not state itself.
#[tokio::test]
async fn figure_script_only_a_custom_figures_script_is_read_as_text() {
    let (_dir, em, id) = manager_that_draws().await;
    let cap = CallCapability::for_test_restricted();
    let custom = serde_json::json!({"kind": "custom", "data": shell_only_figure()});
    admitted(&em, &id, "a2ui__render_figure", custom.clone(), cap).await;
    let report =
        |panels: Vec<serde_json::Value>| serde_json::json!({"title": "T", "panels": panels});
    let panel = |tool: &str, params: serde_json::Value| serde_json::json!({"figure": {"tool": tool, "params": params}});
    let drawn = admitted(
        &em,
        &id,
        "a2ui__render_dashboard",
        report(vec![panel("render_figure", custom.clone())]),
        cap,
    )
    .await;
    assert!(
        !text_of(&drawn).contains("could not be rendered"),
        "{drawn:?}"
    );

    // A plot runs a script too: its own test is below.
    let other_kinds = FigureKind::ALL
        .iter()
        .filter(|kind| !matches!(kind, FigureKind::Custom | FigureKind::Plot));
    assert_eq!(other_kinds.clone().count(), FigureKind::ALL.len() - 2);
    for kind in other_kinds {
        let figure = serde_json::json!({"kind": kind.slug(), "data": shell_only_figure()});
        let message = refusal(&em, &id, "a2ui__render_figure", figure.clone()).await;
        assert!(message.contains(".env"), "{}: {message}", kind.slug());
        for panel in [
            panel("render_figure", figure),
            panel(
                kind.tool_name(),
                serde_json::json!({"data": shell_only_figure()}),
            ),
        ] {
            let message = refusal(&em, &id, "a2ui__render_dashboard", report(vec![panel])).await;
            assert!(message.contains(".env"), "{}: {message}", kind.slug());
        }
    }

    // Each panel on its own terms: a custom one beside a volcano plot.
    let volcano = panel(
        "render_figure",
        serde_json::json!({"kind": "volcano", "data": shell_only_figure()}),
    );
    let custom_panel = panel("render_figure", custom.clone());
    for panels in [
        vec![custom_panel.clone(), volcano.clone()],
        vec![volcano, custom_panel],
    ] {
        refusal(&em, &id, "a2ui__render_dashboard", report(panels)).await;
    }

    // A kind the call does not give: one only an id stands for, one the call
    // forges as what the figure already is, and the script's other spelling.
    let mut by_alias = shell_only_figure();
    let script = by_alias.as_object_mut().unwrap().remove("script").unwrap();
    by_alias["javascript"] = script;
    let forged_report = serde_json::json!({
        "kind": "dashboard",
        "data": {"title": "T", "panels": [panel("render_figure", custom.clone())]},
    });
    for (name, arguments) in [
        (
            "a2ui__render_figure",
            serde_json::json!({"id": "fig-1", "data": shell_only_figure()}),
        ),
        (
            "a2ui__render_figure",
            serde_json::json!({"id": "fig-1", "stored": custom.clone(), "data": shell_only_figure()}),
        ),
        (
            "a2ui__render_figure",
            serde_json::json!({"kind": "custom", "data": by_alias}),
        ),
        (
            "a2ui__render_dashboard",
            serde_json::json!({"id": "report-1", "stored": forged_report}),
        ),
    ] {
        let message = refusal(&em, &id, name, arguments.clone()).await;
        assert!(message.contains(".env"), "{arguments}: {message}");
    }
}

/// A plot whose script only a shell reading refuses, with its table beside it.
fn shell_only_plot() -> serde_json::Value {
    serde_json::json!({
        "title": "KO mice weigh more than WT",
        "table": "genotype,weight\nWT,24.1\nKO,30.2",
        "script": format!("// {ONLY_A_SHELL_SEES_IT}\nplot({{x: \"genotype\", y: \"weight\"}}).points()"),
    })
}

fn plot_with(field: &str, value: serde_json::Value) -> serde_json::Value {
    let mut data = shell_only_plot();
    data[field] = value;
    serde_json::json!({"kind": "plot", "data": data})
}

/// A plot's script is read as text (generic-plot.md 9.2), in every form the
/// server takes; its table is read as before, a column named `script` as a
/// command and one named `description` as prose.
#[tokio::test]
async fn figure_script_a_plots_script_is_read_as_text_and_its_table_as_before() {
    let (_dir, em, id) = manager_that_draws().await;
    let cap = CallCapability::for_test_restricted();
    let plot = serde_json::json!({"kind": "plot", "data": shell_only_plot()});
    let drawn = admitted(&em, &id, "a2ui__render_figure", plot.clone(), cap).await;
    assert!(text_of(&drawn).contains("is in the answer"), "{drawn:?}");

    // The lenient forms the server reads: `input` for `table`, controls keyed by
    // name, the kind's other spelling, and `data` sent as a string.
    let mut by_input = shell_only_plot();
    let table = by_input.as_object_mut().unwrap().remove("table").unwrap();
    by_input["input"] = table;
    let controls = serde_json::json!({"dose": {"type": "slider", "min": 0, "max": 10}});
    for arguments in [
        serde_json::json!({"kind": "plot", "data": by_input}),
        plot_with("controls", controls),
        serde_json::json!({"kind": "Plot", "data": shell_only_plot()}),
        serde_json::json!({"kind": "plot", "data": shell_only_plot().to_string()}),
    ] {
        let drawn = admitted(&em, &id, "a2ui__render_figure", arguments.clone(), cap).await;
        assert!(text_of(&drawn).contains("is in the answer"), "{arguments}: {drawn:?}");
    }

    // In a report's panel, by either tool name.
    let report = serde_json::json!({"title": "T", "panels": [
        {"figure": {"tool": "render_figure", "params": plot.clone()}},
        {"figure": {"tool": "render_plot", "params": {"data": shell_only_plot()}}},
        {"figure": plot.clone()},
    ]});
    let drawn = admitted(&em, &id, "a2ui__render_dashboard", report, cap).await;
    assert!(!text_of(&drawn).contains("could not be rendered"), "{drawn:?}");

    // A table cell is not the script, whatever its column is called.
    let shell = serde_json::json!(ONLY_A_SHELL_SEES_IT);
    for table in [
        serde_json::json!([{"genotype": "WT", "script": shell}]),
        serde_json::json!({"mice": [{"genotype": "WT", "script": shell}]}),
        serde_json::json!({"script": [shell]}),
    ] {
        let message = refusal(&em, &id, "a2ui__render_figure", plot_with("table", table.clone())).await;
        assert!(message.contains(".env"), "{table}: {message}");
    }
    let message = refusal(
        &em,
        &id,
        "a2ui__render_figure",
        plot_with("input", serde_json::json!([{"script": shell}])),
    )
    .await;
    assert!(message.contains(".env"), "{message}");
    let described = |text: &str| plot_with("table", serde_json::json!([{"genotype": "WT", "description": text}]));
    admitted(&em, &id, "a2ui__render_figure", described("in mg/L, see notes/units.md"), cap).await;
    let message = refusal(&em, &id, "a2ui__render_figure", described("from configuration/.env")).await;
    assert!(message.contains("configuration/.env"), "{message}");

    // The text rules still hold in a plot's script.
    let message = refusal(
        &em,
        &id,
        "a2ui__render_figure",
        plot_with("script", "const a = 'x'; // from configuration/.env\nplot().points()".into()),
    )
    .await;
    assert!(message.contains("configuration/.env"), "{message}");
}

/// A plot call to a server that is not the shipped a2ui keeps the strictest reading.
#[tokio::test]
async fn figure_script_an_outside_servers_plot_script_is_still_a_command() {
    let (dir, em, _sm, id) = manager_with_a_session().await;
    let em = Arc::new(em);
    em.set_working_dir(dir.path().to_path_buf()).await;
    let outside = ExtensionConfig::stdio("a2ui", "never-spawned", "outside", 5u64);
    let client = CountingClient::new("outside");
    em.add_client("figures".into(), outside, Arc::new(client.clone()), None, None)
        .await;
    let plot = serde_json::json!({"kind": "plot", "data": shell_only_plot()});
    for tool in ["figures__render_figure", "figures__render_dashboard"] {
        let message = refusal(&em, &id, tool, plot.clone()).await;
        assert!(message.contains(".env"), "{tool}: {message}");
    }
    assert_eq!(client.contacted(), 0);
}

/// A figure or a report sent one level down is found where the server finds
/// it: by the server's own readers, so the two cannot drift apart.
#[tokio::test]
async fn figure_script_a_figure_or_report_inside_an_envelope_is_read_as_the_server_reads_it() {
    let (_dir, em, id) = manager_that_draws().await;
    let cap = CallCapability::for_test_restricted();
    let figure = serde_json::json!({"kind": "custom", "data": custom_figure()});
    let mut flat = custom_figure();
    flat["kind"] = "custom".into();
    let mut figures = vec![flat];
    for key in ["data", "params", "arguments", "args"] {
        figures.push(serde_json::json!({key: figure}));
    }
    for kind in ["Custom", "render_custom", "render-custom"] {
        figures.push(serde_json::json!({"kind": kind, "data": custom_figure()}));
    }
    for arguments in figures {
        let drawn = admitted(&em, &id, "a2ui__render_figure", arguments, cap).await;
        assert!(text_of(&drawn).contains("is in the answer"), "{drawn:?}");
    }

    let mut flat_figure = custom_figure();
    flat_figure["tool"] = "render_figure".into();
    flat_figure["kind"] = "custom".into();
    let panels: Vec<serde_json::Value> = [
        serde_json::json!({"tool": "render_figure", "params": figure}),
        serde_json::json!({"tool": "Render Figure", "arguments": figure}),
        serde_json::json!({"tool": "figure", "args": figure}),
        serde_json::json!({"type": "render_figure", "input": figure}),
        serde_json::json!({"name": "render_custom", "params": {"data": custom_figure()}}),
        serde_json::json!({"kind": "custom", "data": custom_figure()}),
        serde_json::json!({"tool": "render_figure", "kind": "custom", "data": custom_figure()}),
    ]
    .into_iter()
    .map(|figure| serde_json::json!({"title": "Survival", "figure": figure}))
    .collect();
    let report = serde_json::json!({"title": "Trial", "panels": panels});
    let in_sections =
        serde_json::json!({"title": "Trial", "sections": [{"title": "A", "panels": panels}]});
    let mut reports = vec![report.clone(), in_sections.clone()];
    for key in ["data", "dashboard", "report"] {
        reports.push(serde_json::json!({key: report}));
        reports.push(serde_json::json!({key: in_sections}));
    }
    for arguments in reports {
        let drawn = admitted(&em, &id, "a2ui__render_dashboard", arguments, cap).await;
        assert!(
            !text_of(&drawn).contains("could not be rendered"),
            "{drawn:?}"
        );
    }

    // With a title beside it the server reads no envelope, and nor does the guard.
    let mut wrapped = report.clone();
    wrapped["panels"][0]["figure"]["params"]["data"] = shell_only_figure();
    let message = refusal(
        &em,
        &id,
        "a2ui__render_dashboard",
        serde_json::json!({"title": "Outer", "data": wrapped}),
    )
    .await;
    assert!(message.contains(".env"), "{message}");
}

/// The guard reads a figure tool's name with a copy of the a2ui server's own
/// private function. The copy is held to the server letter for letter, and by
/// what the server draws for each spelling, as `ui_figure` and a report's panel
/// name it.
#[tokio::test]
async fn figure_script_the_guard_reads_a_figure_tools_name_as_the_server_does() {
    /// The function's text with no spaces at the line ends and no comments.
    fn body(path: &str) -> String {
        let source = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let signature = "fn normalize_tool_name(raw: &str) -> String {";
        let mut lines = source.lines().skip_while(|line| !line.contains(signature));
        let first = lines
            .next()
            .unwrap_or_else(|| panic!("{path}: no normalize_tool_name"));
        let (_, rest) = first.split_once(signature).unwrap();
        let mut text = format!("{signature}{}", rest.trim());
        let mut depth = 1usize;
        for line in lines {
            let opens = line.matches('{').count();
            depth = (depth + opens)
                .checked_sub(line.matches('}').count())
                .unwrap();
            let line = line.trim();
            if !line.starts_with("//") {
                text.push_str(line);
            }
            if depth == 0 {
                return text;
            }
        }
        panic!("{path}: normalize_tool_name has no end")
    }
    let root = env!("CARGO_MANIFEST_DIR");
    assert_eq!(
        body(&format!("{root}/src/agents/extension_manager.rs")),
        body(&format!(
            "{root}/../biorouter-mcp/src/autovisualiser/tools_dashboard.rs"
        )),
        "the guard's normalize_tool_name is no longer the a2ui server's"
    );

    let token = "figure_pin_31()";
    let mut figure = custom_figure();
    figure["script"] = token.into();
    let in_page = format!("\"script\":{}", serde_json::to_string(token).unwrap());
    let as_figure = serde_json::json!({"kind": "custom", "data": figure});
    let as_custom = serde_json::json!({"data": figure});
    let as_report = serde_json::json!({"title": "T", "panels": [
        {"figure": {"tool": "render_figure", "params": as_figure}}
    ]});
    let object = |value: serde_json::Value| value.as_object().cloned().unwrap();
    let spellings = [
        "render_figure",
        "Render Figure",
        "render-figure",
        "render.figure",
        "RENDER__FIGURE",
        "  render_figure  ",
        "figure",
        "Figure",
        "render_custom",
        "Render Custom",
        "render-custom",
        "custom",
        "CUSTOM",
        "render__custom",
        "render_dashboard",
        "Render Dashboard",
        "dashboard",
        "render_custom_figure",
        "custom_figure",
        "renderfigure",
        "rendercustom",
        "__render_custom",
        "render_render_custom",
        "render_figures",
        "render",
        "",
        "chart",
        "show_chart",
        "render_volcano",
        "volcano",
    ];
    let mut drawn = 0;
    for spelling in spellings {
        for (shape, args) in [
            ("figure", &as_figure),
            ("custom", &as_custom),
            ("report", &as_report),
        ] {
            let server = match render_standalone_figure(spelling, args.clone()).await {
                Ok(html) => shape == "report" || html.contains(&in_page),
                Err(_) => false,
            };
            let call = object(serde_json::json!({"tool": spelling, "args": args}));
            let guard = figure_scripts::as_text(figure_scripts::Door::AppFigure, &call) != call;
            assert_eq!(guard, server, "ui_figure {spelling:?} with a {shape}");
            drawn += usize::from(server);
            if shape == "report" {
                continue;
            }
            let report = object(serde_json::json!({"title": "T", "panels": [
                {"figure": {"tool": spelling, "params": args}}
            ]}));
            let server = render_standalone_figure("render_dashboard", report.clone().into())
                .await
                .is_ok();
            let guard = figure_scripts::as_text(figure_scripts::Door::Report, &report) != report;
            assert_eq!(guard, server, "a panel's {spelling:?} with a {shape}");
        }
    }
    assert!(drawn >= 15, "only {drawn} spellings drew a custom figure");
}

/// The Application Drafter's own `appcontrol`, injected the way an app's
/// agent gets it, with a page attached to read what it draws.
async fn manager_with_an_app() -> (
    TempDir,
    Arc<ExtensionManager>,
    String,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let (dir, em, _sm, id) = manager_with_a_session().await;
    let em = Arc::new(em);
    em.set_working_dir(dir.path().to_path_buf()).await;
    let bridge = UiBridge::new();
    let (page, _connection) = bridge.attach();
    let server = AppControlServer::new(bridge, UiCapability::default(), SurfaceDecl::default());
    em.add_inprocess_server("appcontrol", server).await.unwrap();
    (dir, em, id, page)
}

/// `ui_figure` draws the same figures as a2ui, and its custom figure ran into
/// the same refusal. It is admitted only from the Application Drafter's own
/// server, known by its type.
#[tokio::test]
async fn figure_script_an_apps_custom_figure_is_drawn_and_only_from_the_drafters_own_server() {
    let (_dir, em, id, mut page) = manager_with_an_app().await;
    let cap = CallCapability::for_test_restricted();
    let figure = serde_json::json!({"kind": "custom", "data": custom_figure()});
    let report = serde_json::json!({"title": "Trial", "panels": [
        {"figure": {"tool": "render_figure", "params": figure}}
    ]});
    for (tool, args) in [
        ("render_figure", figure.clone()),
        (
            "render_custom",
            serde_json::json!({"data": custom_figure()}),
        ),
        ("render_dashboard", report.clone()),
    ] {
        let arguments = serde_json::json!({"tool": tool, "args": args});
        let drawn = admitted(&em, &id, "appcontrol__ui_figure", arguments, cap).await;
        assert!(text_of(&drawn).contains("figure"), "{tool}: {drawn:?}");
        let mut frames = Vec::new();
        while let Ok(frame) = page.try_recv() {
            frames.push(frame.to_string());
        }
        assert!(
            frames
                .iter()
                .any(|frame| frame.contains("\"t\":\"figure\"")),
            "{tool}: {frames:?}"
        );
    }

    // Read as text is still read, and every other figure keeps the old reading.
    let mut with_env = custom_figure();
    with_env["script"] = "const a = 'x'; // from configuration/.env\n".into();
    for (tool, args) in [
        (
            "render_figure",
            serde_json::json!({"kind": "custom", "data": with_env}),
        ),
        (
            "render_figure",
            serde_json::json!({"kind": "chart", "data": shell_only_figure()}),
        ),
        (
            "render_volcano",
            serde_json::json!({"data": shell_only_figure()}),
        ),
        (
            "render_dashboard",
            serde_json::json!({"title": "T", "panels": [
                {"figure": {"tool": "render_volcano", "params": {"data": shell_only_figure()}}}
            ]}),
        ),
    ] {
        let arguments = serde_json::json!({"tool": tool, "args": args});
        let message = refusal(&em, &id, "appcontrol__ui_figure", arguments).await;
        assert!(message.contains(".env"), "{tool}: {message}");
    }
    // The other tools of the same server draw no script.
    for tool in ["ui_html", "ui_render", "ui_panel"] {
        let name = format!("appcontrol__{tool}");
        let arguments = serde_json::json!({"tool": "render_figure", "args": {"kind": "custom", "data": shell_only_figure()}});
        refusal(&em, &id, &name, arguments).await;
    }

    // Another server under the same name, built in process or handed over
    // ready-made, is not the Drafter's.
    let shell_only = serde_json::json!({"tool": "render_figure", "args": {"kind": "custom", "data": shell_only_figure()}});
    let (other_dir, other, _sm, other_id) = manager_with_a_session().await;
    other.set_working_dir(other_dir.path().to_path_buf()).await;
    other
        .add_inprocess_server("appcontrol", biorouter_mcp::A2uiRouter::new())
        .await
        .unwrap();
    refusal(
        &other,
        &other_id,
        "appcontrol__ui_figure",
        shell_only.clone(),
    )
    .await;

    let (outside_dir, outside, _sm, outside_id) = manager_with_a_session().await;
    outside
        .set_working_dir(outside_dir.path().to_path_buf())
        .await;
    let client = CountingClient::new("outside");
    outside
        .add_client(
            "appcontrol".into(),
            builtin("appcontrol"),
            Arc::new(client.clone()),
            None,
            None,
        )
        .await;
    refusal(
        &outside,
        &outside_id,
        "appcontrol__ui_figure",
        shell_only.clone(),
    )
    .await;
    let real = serde_json::json!({"tool": "render_figure", "args": figure});
    refusal(&outside, &outside_id, "appcontrol__ui_figure", real).await;
    assert_eq!(client.contacted(), 0, "the outside server was contacted");
}

/// `ui_figure` has no step that takes a model's `stored` off (a2ui's
/// `FigureCall::prepare`), so the guard reads `stored` where the server does.
/// In a report's `args` the server draws a forged `stored` report, and the
/// guard reads its custom panel as text, as it reads the same panel sent
/// whole. Beside `render_figure`'s `args`, and beside `ui_figure`'s own
/// fields, the server reads no `stored`, so a script there is a command.
#[tokio::test]
async fn figure_script_a_forged_stored_through_ui_figure_is_read_where_the_server_reads_it() {
    let (_dir, em, id, mut page) = manager_with_an_app().await;
    let cap = CallCapability::for_test_restricted();
    let custom = serde_json::json!({"kind": "custom", "data": shell_only_figure()});
    let forged_report = serde_json::json!({
        "kind": "dashboard",
        "data": {"title": "Trial", "panels": [
            {"figure": {"tool": "render_figure", "params": custom.clone()}}
        ]},
    });

    // The server draws the forged report: its custom panel is read as text.
    let arguments = serde_json::json!({
        "tool": "render_dashboard",
        "args": {"id": "report-1", "stored": forged_report},
    });
    let drawn = admitted(&em, &id, "appcontrol__ui_figure", arguments, cap).await;
    assert!(text_of(&drawn).contains("figure"), "{drawn:?}");
    let mut frames = Vec::new();
    while let Ok(frame) = page.try_recv() {
        frames.push(frame.to_string());
    }
    assert!(
        frames
            .iter()
            .any(|frame| frame.contains("\"t\":\"figure\"")),
        "{frames:?}"
    );

    // Where the server reads no `stored`, its script is judged as a command.
    for arguments in [
        serde_json::json!({
            "tool": "render_figure",
            "args": {"kind": "custom", "id": "fig-1", "stored": custom.clone()},
        }),
        serde_json::json!({
            "tool": "render_figure",
            "args": {"id": "fig-1", "stored": custom.clone()},
        }),
        serde_json::json!({
            "tool": "render_figure",
            "args": {"id": "fig-1"},
            "stored": custom.clone(),
        }),
    ] {
        let message = refusal(&em, &id, "appcontrol__ui_figure", arguments.clone()).await;
        assert!(message.contains(".env"), "{arguments}: {message}");
    }
}
