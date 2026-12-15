// Issue #522 at the dispatch choke point: the free text of the shipped Todo
// tools and of Code Execution's `execute_code` source is left out of the secret
// scan, the tool still receives it unchanged, and nothing else is left out:
// not their other fields, not a lookalike client, not Compute's `code`.

use super::*;
use crate::privacy::{CallCapability, ProviderTier};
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
        FreeTextFields::of(true, "todo", &todo, "todo__todo_update"),
        Some(FreeTextFields::TodoUpdate)
    );
    assert_eq!(FreeTextFields::of(false, "todo", &todo, "todo__todo_update"), None);
    assert_eq!(
        FreeTextFields::of(true, "todo__nested", &todo, "todo__nested__todo_update"),
        None
    );
    assert_eq!(FreeTextFields::of(true, "todo", &todo, "todo__delete_all"), None);
    let code = platform("code_execution", &[]);
    assert_eq!(
        FreeTextFields::of(true, "code_execution", &code, "code_execution__read_module"),
        None
    );
    assert_eq!(
        FreeTextFields::of(true, "todo", &code, "todo__todo_update"),
        None,
        "a config that is not Todo's"
    );
}

// The `script` of a custom figure is JavaScript for a sandboxed page, and the scan
// read it as a shell command: its object literals counted as brace expansions, and
// an ordinary figure was refused as too complex (2026-12-15). Only the script of
// Biorouter's own a2ui server is read as text instead.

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

/// Only a string at `data.script` is a figure's script. Every other field of the
/// same call, whatever its name, is judged as it was.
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
        // A field the renderer does not draw from.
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
        FreeTextFields::of(trusted, key, config, tool)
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

    let figure = object!({
        "kind": "custom", "script": "s1", "look": {"script": "s2"},
        "data": {"script": "s3", "command": "c", "html": "h", "input": {"script": "s4"}},
    });
    let mut expected = figure.clone();
    expected["data"]["script"] = serde_json::json!({"text": "s3"});
    assert_eq!(
        FreeTextFields::FigureScript.withheld_from(&figure),
        expected
    );

    let panel = |script: serde_json::Value| {
        serde_json::json!([
            {"script": "s1", "figure": {"tool": "render_figure", "script": "s2",
                "params": {"script": "s3", "data": {"script": script, "command": "c"}}}},
            {"figure": {"kind": "custom", "data": {"script": script}}},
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
}
