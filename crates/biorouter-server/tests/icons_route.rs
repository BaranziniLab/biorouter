//! `GET /icons`: every item's icon, read from the files packages ship, answered as numbers and hex
//! colours only.
//!
//! One test, because the catalog, the configuration and the stores it reads are process-wide: it lays
//! out one of each kind in this binary's sandbox (`test_sandbox`), then asks the route until it is no
//! longer pending, and checks every rule against the one answer.
//!
//! The marketplace's map may be the copy compiled in, the last good one or, on a machine that reaches
//! the website, the live one: every check that uses it reads the map from the same answer, so the
//! test holds whichever it is, and never needs the network.

#[path = "../src/test_sandbox.rs"]
mod test_sandbox;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::Router;
use biorouter::agents::skill_package::receipt::{self, Receipt, ReceiptShape};
use biorouter::config::paths::Paths;
use biorouter::icons::{builtin_icon, read_icon, BuiltinKind, ReadOptions};
use biorouter_server::auth;
use biorouter_server::state::AppState;
use serde_json::{json, Value};
use tower::ServiceExt;

const SECRET: &str = "fixture-daemon-secret";

/// A notebook, as BAAM's Benchling listing draws it.
const NOTEBOOK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <path d="M1.75 4.25L4.25 4.25"/>
  <path d="M1.75 6.75L4.25 6.75"/>
  <path d="M1.75 9.25L4.25 9.25"/>
  <path d="M1.75 11.75L4.25 11.75"/>
  <path d="M4.25 1.75L11.75 1.75A1.25 1.25 0 0 1 13 3L13 13A1.25 1.25 0 0 1 11.75 14.25L4.25 14.25A1.25 1.25 0 0 1 3 13L3 3A1.25 1.25 0 0 1 4.25 1.75Z"/>
  <path d="M10.5 1.75L10.5 14.25"/>
</svg>
"##;

/// Two read lengths with an accent, as BAAM's alignment-files listing draws them.
const READS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <path d="M1.75 2.25H8.75L10.25 3.75 8.75 5.25H1.75Z"/>
  <path d="M4.75 7.5H12.75L14.25 9 12.75 10.5H4.75Z"/>
  <path d="M1.75 13.25H14.25"/>
  <rect x="5.75" y="2.25" width="1.75" height="3" fill="#ad7208" stroke="none"/>
  <rect x="5.75" y="7.5" width="1.75" height="3" fill="#ad7208" stroke="none"/>
</svg>
"##;

/// A bar chart, the guide's first example.
const BARS: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#2a7d75" fill="none" stroke="currentColor"><path d="M2.5 13.5h11M4 11V6M8 11V3M12 11V8"/></svg>
"##;

/// What the reader serves for `svg`.
fn wire(svg: &str) -> Value {
    let read = read_icon(svg.as_bytes(), &ReadOptions::with_own_icons()).expect("a good icon");
    serde_json::to_value(read.icon).unwrap()
}

fn skill(folder: &Path, name: &str, icon: Option<&str>) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(
        folder.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: A fixture skill for the icons route.\n---\n\nDo the thing.\n"),
    )
    .unwrap();
    if let Some(icon) = icon {
        std::fs::write(folder.join("icon.svg"), icon).unwrap();
    }
}

fn baam_receipt(folder: &Path, registry_id: &str) {
    receipt::write_new(
        folder,
        &Receipt {
            format: receipt::RECEIPT_FORMAT,
            source: receipt::RECEIPT_SOURCE.to_owned(),
            install_id: registry_id.to_owned(),
            registry_id: registry_id.to_owned(),
            shape: ReceiptShape::Single,
            component: None,
            selection: None,
            download: biorouter::marketplace_declarations::skill_release_address(registry_id),
            archive_sha256: Some("a".repeat(64)),
            declared_version: Some("1.0.0".to_owned()),
            skill_versions: BTreeMap::new(),
            files: BTreeMap::new(),
            installed_at: receipt::now_rfc3339(),
            door: receipt::Door::Settings,
            updates: receipt::UpdatesMode::Off,
        },
    )
    .unwrap();
}

fn stdio_extension(name: &str) {
    let config = serde_json::from_value(json!({
        "type": "stdio",
        "name": name,
        "description": "A fixture extension for the icons route.",
        "cmd": "true",
        "args": [],
    }))
    .unwrap();
    biorouter::config::extensions::set_extension(biorouter::config::ExtensionEntry {
        enabled: true,
        config,
    });
}

fn provenance(name: &str, registry_id: &str, install_dir: Option<&Path>) {
    biorouter::privacy::provenance::record(
        name,
        biorouter::privacy::provenance::ExtensionProvenance {
            registry_id: registry_id.to_owned(),
            install_dir: install_dir.map(|d| d.to_string_lossy().into_owned()),
            ..Default::default()
        },
    )
    .unwrap();
}

/// The first id the answer's market lists under `kind`, other than `not`.
fn listed(answer: &Value, kind: &str, not: &[&str]) -> String {
    answer["market"]
        .as_object()
        .unwrap()
        .keys()
        .filter_map(|key| key.strip_prefix(&format!("{kind}:")))
        .find(|id| !not.contains(id))
        .unwrap_or_else(|| panic!("the market lists no {kind}"))
        .to_owned()
}

async fn ask(app: &Router, secret: Option<&str>) -> (StatusCode, String) {
    let mut request = Request::get("/icons");
    if let Some(secret) = secret {
        request = request.header("x-secret-key", secret);
    }
    let response = app
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// Ask until the answer is no longer pending.
async fn settled(app: &Router) -> (Value, String) {
    for _ in 0..100 {
        let (status, body) = ask(app, Some(SECRET)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let answer: Value = serde_json::from_str(&body).unwrap();
        if answer.get("pending").is_none() {
            return (answer, body);
        }
        assert_eq!(answer["pending"], json!(true), "pending is true or absent");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("GET /icons was still pending after ten seconds");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_kind_is_answered_from_its_own_file_then_its_fallbacks() {
    // The router as the daemon serves it: merged by `routes::configure`, behind the secret key.
    let state = AppState::new().await.unwrap();
    let app = biorouter_server::routes::configure(Arc::clone(&state), SECRET.to_owned())
        .layer(from_fn_with_state(SECRET.to_owned(), auth::check_token));

    // Without the secret, nothing.
    for secret in [None, Some("wrong")] {
        let (status, body) = ask(&app, secret).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(!body.contains("marks"), "{body}");
    }

    // One answer first, to learn which ids the market lists.
    let (first, _) = settled(&app).await;
    let listed_skill = listed(&first, "skill", &[]);
    let other_listed_skill = listed(&first, "skill", &[&listed_skill]);
    let listed_extension = listed(&first, "extension", &[]);

    let skills_root = biorouter::agents::skills_extension::skills_root(&Paths::config_dir());

    // A skill with its own file, and one with a near-name file that is never read.
    skill(&skills_root.join("route-own"), "route-own", Some(READS));
    let near = skills_root.join("route-near");
    skill(&near, "route-near", None);
    std::fs::write(near.join("Icon.svg"), READS).unwrap();
    // One with a refused file (a script), and one whose file is a link to a good icon.
    skill(
        &skills_root.join("route-refused"),
        "route-refused",
        Some("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 16 16\"><script>alert(1)</script></svg>"),
    );
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("icon.svg"), READS).unwrap();
    let linked = skills_root.join("route-linked");
    skill(&linked, "route-linked", None);
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path().join("icon.svg"), linked.join("icon.svg")).unwrap();

    // Installed from BAAM: with no icon of its own it wears the market's; with one, its own.
    let from_baam = skills_root.join(&listed_skill);
    skill(&from_baam, "route-from-baam", None);
    baam_receipt(&from_baam, &listed_skill);
    let baam_with_own = skills_root.join(&other_listed_skill);
    skill(&baam_with_own, "route-baam-own", Some(BARS));
    baam_receipt(&baam_with_own, &other_listed_skill);

    // A bundle with its own file: one member with an icon, one without.
    let bundle = skills_root.join("route-kit");
    skill(&bundle.join("alpha"), "route-kit-alpha", Some(BARS));
    skill(&bundle.join("beta"), "route-kit-beta", None);
    std::fs::write(bundle.join("icon.svg"), NOTEBOOK).unwrap();
    biorouter::agents::skill_catalog::invalidate();

    // An extension with its own file, one from BAAM without one, one with neither, and one that
    // takes the key of Biorouter's own `memory`.
    let installs = Paths::config_dir().join("extensions");
    let own_dir = installs.join("route-ext-own");
    std::fs::create_dir_all(&own_dir).unwrap();
    std::fs::write(own_dir.join("icon.svg"), NOTEBOOK).unwrap();
    stdio_extension("route-ext-own");
    provenance("route-ext-own", "route-ext-own", Some(&own_dir));
    let baam_dir = installs.join("route-ext-baam");
    std::fs::create_dir_all(&baam_dir).unwrap();
    stdio_extension("route-ext-baam");
    provenance("route-ext-baam", &listed_extension, Some(&baam_dir));
    stdio_extension("route-ext-plain");
    stdio_extension("memory");

    // A workflow with its icon, one with none, and one whose icon is refused.
    let workflows = Paths::config_dir().join("workflows");
    std::fs::create_dir_all(&workflows).unwrap();
    let indented: String = BARS.lines().map(|l| format!("  {l}\n")).collect();
    let with_icon = workflows.join("route-with-icon.yaml");
    std::fs::write(
        &with_icon,
        format!("version: 1.0.0\ntitle: Route with icon\ndescription: A fixture.\ninstructions: Do the thing.\nicon: |\n{indented}"),
    )
    .unwrap();
    let without_icon = workflows.join("route-without-icon.yaml");
    std::fs::write(
        &without_icon,
        "version: 1.0.0\ntitle: Route without icon\ndescription: A fixture.\ninstructions: Do the thing.\n",
    )
    .unwrap();
    let bad_icon = workflows.join("route-bad-icon.yaml");
    std::fs::write(
        &bad_icon,
        "version: 1.0.0\ntitle: Route bad icon\ndescription: A fixture.\ninstructions: Do the thing.\nicon: |\n  <svg><image href=\"https://example.com/a.png\"/></svg>\n",
    )
    .unwrap();

    // An application with its icon, and one without.
    let store = biorouter_mcp::agent_drafter::store::ArtifactStore::new(
        biorouter_mcp::agent_drafter::default_root(),
    );
    let kind = biorouter_mcp::agent_drafter::store::ArtifactKind::Static;
    let files = [("index.html".to_owned(), "<p>Plates</p>".to_owned())];
    let app_with = store
        .create("Route plate map", "", kind, "index.html", &files)
        .unwrap();
    std::fs::write(store.root().join(&app_with.id).join("icon.svg"), READS).unwrap();
    let app_without = store
        .create("Route plain app", "", kind, "index.html", &files)
        .unwrap();

    let (answer, body) = settled(&app).await;

    // Only numbers and colours: no SVG, no file path, no data URI.
    for leak in ["<", "xmlns", "data:image", "href", "javascript:"] {
        assert!(!body.contains(leak), "the answer holds {leak:?}");
    }
    let root = Paths::config_dir();
    assert!(
        !body.contains(root.to_string_lossy().as_ref()),
        "a path leaked"
    );
    assert!(answer["revision"].as_str().is_some_and(|r| r.len() == 16));

    let skills = &answer["skills"];
    assert_eq!(skills["route-own"], wire(READS), "an item's own file");
    for none in ["route-near", "route-refused", "route-linked"] {
        assert!(
            skills.get(none).is_none(),
            "{none} is drawn plain: {}",
            skills[none]
        );
    }
    assert_eq!(
        skills["route-from-baam"],
        answer["market"][format!("skill:{listed_skill}")],
        "a BAAM skill without its own file wears the market's"
    );
    assert_eq!(
        skills["route-baam-own"],
        wire(BARS),
        "its own file beats the market's"
    );
    assert_eq!(answer["bundles"]["route-kit"], wire(NOTEBOOK));
    assert_eq!(skills["route-kit-alpha"], wire(BARS), "a member's own file");
    assert_eq!(
        skills["route-kit-beta"],
        wire(NOTEBOOK),
        "a member wears its bundle's"
    );

    let extensions = &answer["extensions"];
    assert_eq!(extensions["route-ext-own"], wire(NOTEBOOK));
    assert_eq!(
        extensions["route-ext-baam"],
        answer["market"][format!("extension:{listed_extension}")]
    );
    assert!(extensions.get("route-ext-plain").is_none());
    assert!(
        extensions.get("memory").is_none(),
        "an extension that is not Biorouter's own never wears a built-in icon"
    );
    let developer = builtin_icon(BuiltinKind::Extension, "developer").unwrap();
    assert_eq!(
        extensions["developer"],
        serde_json::to_value(developer).unwrap()
    );

    // Keyed as the Workflows page keys them: by the path the listing found, its folder resolved.
    let workflows = &answer["workflows"];
    let id = |path: &PathBuf| {
        let found = path.canonicalize().unwrap();
        biorouter::workflow::service::short_id_from_path(found.to_string_lossy().as_ref())
    };
    assert_eq!(workflows[id(&with_icon)], wire(BARS));
    assert!(workflows.get(id(&without_icon)).is_none());
    assert!(workflows.get(id(&bad_icon)).is_none());

    assert_eq!(answer["applications"][&app_with.id], wire(READS));
    assert!(answer["applications"].get(&app_without.id).is_none());

    // Nothing changed, nothing new to draw.
    let (again, _) = settled(&app).await;
    if again["market"] == answer["market"] {
        assert_eq!(again["revision"], answer["revision"]);
    }

    // A changed file is read again.
    std::fs::write(skills_root.join("route-own").join("icon.svg"), NOTEBOOK).unwrap();
    let (changed, _) = settled(&app).await;
    assert_eq!(changed["skills"]["route-own"], wire(NOTEBOOK));
    assert_ne!(changed["revision"], answer["revision"]);
}
