//! The update engine against fake releases, offline.
//!
//! Each test builds a real release archive, publishes its digest in a
//! declarations copy the test states, and serves the bytes from a fetcher
//! that never reaches the network. The negative controls are the point: a
//! person's own skill of the same name, a shipped name, an edited copy, a
//! digest that does not match, and a lease someone else holds are each
//! checked to leave the folder exactly as it was.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use tempfile::TempDir;

use super::*;
use crate::marketplace::MarketplaceCatalogSource;
use crate::marketplace_declarations::skill_release_address;

const CURATOR: &str = "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.";

fn marked_skill(name: &str, version: &str, body: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: A test skill.\nmetadata:\n  version: \"{version}\"\n  origin: \"in-house\"\n  curated_by: \"{CURATOR}\"\n---\n\n# {name}\n\n{body}\n"
    )
}

fn stub_skill(name: &str, target: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: Moved.\nmetadata:\n  version: \"9.0.0\"\n  status: \"superseded_by:{target}\"\n---\n\nThis skill moved to {target}.\n"
    )
}

fn zip_of(files: &[(String, String)]) -> Vec<u8> {
    let mut buffer = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut buffer));
        // Installed and published copies of a release must have the same digest
        // even if their construction straddles a two-second ZIP clock tick.
        let options = zip::write::FileOptions::default()
            .last_modified_time(zip::DateTime::default())
            .compression_method(zip::CompressionMethod::Deflated);
        for (path, contents) in files {
            writer.start_file(path.as_str(), options).unwrap();
            writer.write_all(contents.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }
    buffer
}

fn single(id: &str, version: &str, body: &str) -> Vec<u8> {
    zip_of(&[
        (format!("{id}/SKILL.md"), marked_skill(id, version, body)),
        (
            format!("{id}/references/notes.md"),
            format!("notes {version}\n"),
        ),
    ])
}

fn bundle(id: &str, version: &str, components: &[(&str, &str)]) -> Vec<u8> {
    let files: Vec<(String, String)> = components
        .iter()
        .map(|(name, body)| {
            (
                format!("{id}/{name}/SKILL.md"),
                marked_skill(name, version, body),
            )
        })
        .collect();
    zip_of(&files)
}

fn row(id: &str, version: &str, bytes: &[u8], kind: SkillReleaseKind) -> SkillRelease {
    SkillRelease {
        id: id.to_owned(),
        version: semver::Version::parse(version).unwrap(),
        sha256: receipt::sha256_hex(bytes),
        kind,
        status: SkillReleaseStatus::Active,
        replacement: None,
        components: Vec::new(),
    }
}

/// Something to do once, while a run downloads the release at an address: a
/// person's edit landing between the survey and the write.
type OnFetch = Box<dyn FnOnce() + Send>;

struct Fetcher {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    asked: Mutex<Vec<String>>,
    on_fetch: Mutex<BTreeMap<String, OnFetch>>,
}

#[async_trait::async_trait]
impl AssetFetcher for Fetcher {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        self.asked.lock().unwrap().push(url.to_owned());
        let hook = self.on_fetch.lock().unwrap().remove(url);
        if let Some(hook) = hook {
            hook();
        }
        self.files
            .lock()
            .unwrap()
            .get(url)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("offline"))
    }
}

struct World {
    _temp: TempDir,
    env: UpdateEnv,
    fetcher: Fetcher,
    rows: Mutex<BTreeMap<String, SkillRelease>>,
}

impl World {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let env = UpdateEnv {
            root: temp.path().join("skills"),
            seeded_root: temp.path().join("seeded"),
            state_dir: temp.path().join("state").join(STATE_SUBDIR),
            legacy: baam::LegacyTrees::default(),
        };
        std::fs::create_dir_all(&env.root).unwrap();
        Self {
            _temp: temp,
            env,
            fetcher: Fetcher {
                files: Mutex::new(BTreeMap::new()),
                asked: Mutex::new(Vec::new()),
                on_fetch: Mutex::new(BTreeMap::new()),
            },
            rows: Mutex::new(BTreeMap::new()),
        }
    }

    /// Put `bytes` at `id`'s release address and publish `release` for it.
    fn publish(&self, release: SkillRelease, bytes: &[u8]) {
        self.fetcher
            .files
            .lock()
            .unwrap()
            .insert(skill_release_address(&release.id), bytes.to_vec());
        self.rows
            .lock()
            .unwrap()
            .insert(release.id.clone(), release);
    }

    fn load(&self, source: MarketplaceCatalogSource) -> DeclarationsLoad {
        let declarations = Declarations {
            skills: self.rows.lock().unwrap().clone(),
            ..Default::default()
        };
        DeclarationsLoad {
            declarations: Arc::new(declarations),
            source,
            fetched_at: (source == MarketplaceCatalogSource::Live).then(SystemTime::now),
        }
    }

    /// A world whose skills root is Biorouter's own under the relocated path
    /// root, so the process-wide catalog the switch reads sees what this world
    /// installs. Only in a process of its own, after `relocate_path_root`.
    fn in_biorouter_root() -> Self {
        let mut world = Self::new();
        world.env.root = install::install_root();
        std::fs::create_dir_all(&world.env.root).unwrap();
        crate::agents::skill_catalog::invalidate();
        world
    }

    fn engine(&self) -> Engine<'_> {
        Engine {
            env: self.env.clone(),
            fetcher: &self.fetcher,
            sessions: None,
            turns: None,
        }
    }

    /// [`Self::engine`] as the schedule runs it: between `turns`.
    async fn run_between(&self, turns: &Turns) -> RunReport {
        Engine {
            turns: Some(turns.clone()),
            ..self.engine()
        }
        .run(
            &self.load(MarketplaceCatalogSource::Live),
            RunMode::SCHEDULED,
        )
        .await
        .unwrap()
    }

    /// [`Self::engine`] with the session store the switch pins choices into.
    fn engine_with<'a>(&'a self, sessions: &'a crate::session::SessionManager) -> Engine<'a> {
        Engine {
            env: self.env.clone(),
            fetcher: &self.fetcher,
            sessions: Some(sessions),
            turns: None,
        }
    }

    /// Run `hook` once, when a run downloads `id`'s release.
    fn on_fetch(&self, id: &str, hook: impl FnOnce() + Send + 'static) {
        self.fetcher
            .on_fetch
            .lock()
            .unwrap()
            .insert(skill_release_address(id), Box::new(hook));
    }

    async fn run(&self, mode: RunMode) -> RunReport {
        self.engine()
            .run(&self.load(MarketplaceCatalogSource::Live), mode)
            .await
            .unwrap()
    }

    async fn selected(&self, ids: &[&str]) -> RunReport {
        self.engine()
            .check(
                &self.load(MarketplaceCatalogSource::Live),
                Check::Selected(&strings(ids)),
            )
            .await
            .unwrap()
    }

    /// Install a release the way Settings does: from its pinned address,
    /// checked against its published digest.
    fn install(&self, id: &str, bytes: &[u8], release: &SkillRelease) {
        let plan =
            baam::plan_release_bytes(id, bytes, Some(release), true, Door::Settings).unwrap();
        let plan = if plan.kind == ImportKind::Bundle {
            plan.as_bundle()
        } else {
            plan
        };
        install::install_in(
            &self.env.seeded_root,
            Payload::Plan(&plan),
            &self.env.root,
            &InstallOptions::person(),
        )
        .unwrap();
    }

    fn folder(&self, id: &str) -> PathBuf {
        self.env.root.join(id)
    }

    fn asked(&self) -> usize {
        self.fetcher.asked.lock().unwrap().len()
    }
}

fn item<'a>(report: &'a RunReport, id: &str) -> &'a SkillUpdateItem {
    report
        .items
        .iter()
        .find(|i| i.install_id == id)
        .unwrap_or_else(|| panic!("no item for {id}: {:?}", report.items))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// A turn a test starts and ends, and what a run asks about it.
fn turn() -> (Arc<AtomicBool>, Turns) {
    let running = Arc::new(AtomicBool::new(false));
    let seen = running.clone();
    (running, Turns::new(move || seen.load(Ordering::SeqCst)))
}

/// A turn that starts once a run has looked `looks` times, and never ends.
fn turn_after(looks: usize) -> Turns {
    let asked = AtomicUsize::new(0);
    Turns::new(move || asked.fetch_add(1, Ordering::SeqCst) >= looks)
}

fn tree(path: &Path) -> BTreeMap<String, String> {
    FolderScan::of(path).unwrap().files
}

// ---------------------------------------------------------------------------
// Updating.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn an_older_release_is_updated_with_a_backup_and_one_history_line() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );

    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    let report = world.run(RunMode::SCHEDULED).await;

    assert_eq!(item(&report, "demo").state, UpdateState::Updated);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("new"));
    let receipt = receipt::read(&world.folder("demo")).valid().unwrap();
    assert_eq!(receipt.declared_version.as_deref(), Some("1.1.0"));
    assert_eq!(receipt.door, Door::Update);

    let backups = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].meta.reason, BackupReason::Update);
    let kept = backup::folder_of(&world.env.backup_root(), &backups[0].name).unwrap();
    assert!(read(&kept.join(backup::TREE).join("SKILL.md")).contains("old"));

    let lines = history(&world.env, Some("demo"));
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].result, HistoryResult::Updated);
    assert_eq!(lines[0].backup.as_deref(), Some(backups[0].name.as_str()));

    // The next run finds the digest equal and downloads nothing.
    let asked = world.asked();
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::UpToDate);
    assert_eq!(
        world.asked(),
        asked,
        "an up-to-date skill was downloaded again"
    );
    assert_eq!(history(&world.env, Some("demo")).len(), 1);
}

async fn listed_skills(ids: &[&str]) -> World {
    let world = World::new();
    for &id in ids {
        let old = single(id, "1.0.0", "old");
        world.install(id, &old, &row(id, "1.0.0", &old, SkillReleaseKind::Skill));
        let new = single(id, "1.1.0", "new");
        world.publish(row(id, "1.1.0", &new, SkillReleaseKind::Skill), &new);
    }
    world.run(RunMode::DISPLAY).await;
    world
}

#[tokio::test]
async fn a_selected_check_never_becomes_a_full_run() {
    let world = listed_skills(&["alpha", "beta", "gamma"]).await;
    let load = world.load(MarketplaceCatalogSource::Live);
    let before = read_state(&world.env);
    assert!(world
        .engine()
        .check(&load, Check::Selected(&[]))
        .await
        .is_err());
    let offline = world
        .engine()
        .check(
            &world.load(MarketplaceCatalogSource::LastGood),
            Check::Selected(&strings(&["alpha"])),
        )
        .await
        .unwrap();
    assert!(!offline.acted);
    assert_eq!(item(&offline, "alpha").state, UpdateState::UpdateListed);
    assert_eq!(world.asked(), 0);
    let beta = tree(&world.folder("beta"));
    let report = world.selected(&["gamma", "alpha", "alpha"]).await;
    assert_eq!(report.changed, strings(&["alpha", "gamma"]));
    assert_eq!(report.items.len(), 2);
    assert_eq!(world.asked(), 2);
    assert_eq!(tree(&world.folder("beta")), beta);
    assert!(history(&world.env, Some("beta")).is_empty());
    assert!(backup::list(&world.env.backup_root(), "beta").is_empty());
    let after = read_state(&world.env);
    assert_eq!(after.items["beta"], before.items["beta"]);
    assert_eq!(after.last_run, before.last_run);
    assert!(after.last_applying_run.is_none());

    // An empty intersection (a stale page or a retry) must not widen either.
    assert!(world.selected(&["alpha"]).await.items.is_empty());
    assert_eq!(world.asked(), 2);
    assert_eq!(world.run(RunMode::PERSON).await.changed, strings(&["beta"]));
}

#[tokio::test]
async fn a_selected_check_holds_edits_and_respects_stops_before_and_during_download() {
    let world = listed_skills(&["early", "late", "stopped", "stopping", "clean"]).await;
    let early = world.folder("early").join("SKILL.md");
    let late = world.folder("late").join("SKILL.md");
    std::fs::write(&early, "person's edits").unwrap();
    world
        .engine()
        .set_updates("stopped", UpdatesMode::Off, true)
        .await
        .unwrap();
    world.on_fetch("late", {
        let late = late.clone();
        move || std::fs::write(late, "new edits").unwrap()
    });
    let env = world.env.clone();
    world.on_fetch("stopping", move || {
        meanwhile(env, |engine| {
            block_on(engine.set_updates("stopping", UpdatesMode::Off, true)).unwrap();
        });
    });

    let ids = ["early", "late", "stopped", "stopping", "clean"];
    let report = world.selected(&ids).await;
    assert_eq!(report.changed, strings(&["clean"]));
    assert_eq!(read(&early), "person's edits");
    assert_eq!(read(&late), "new edits");
    for id in ["early", "late"] {
        assert_eq!(item(&report, id).state, UpdateState::ChangedLocally);
        assert!(backup::list(&world.env.backup_root(), id).is_empty());
    }
    for id in ["stopped", "stopping"] {
        let row = row_in_state(&world, id);
        assert_eq!(row.updates, Some(UpdatesMode::Off));
        assert_eq!(row.state, UpdateState::Stopped);
        assert!(read(&world.folder(id).join("SKILL.md")).contains("old"));
    }
    assert_eq!(world.asked(), 3);
    assert!(world.selected(&ids).await.items.is_empty());
    assert_eq!(pending_notices(&world.env, NoticeSurface::Desktop).len(), 2);
}

#[tokio::test]
async fn a_selected_check_cannot_switch_or_adopt_a_changed_target() {
    let world = listed_skills(&["old-skill", "unmanaged"]).await;
    publish_switch(&world, "old-skill", "replacement");
    std::fs::remove_file(world.folder("unmanaged").join(receipt::RECEIPT_FILE)).unwrap();
    let report = world.selected(&["old-skill", "unmanaged"]).await;
    assert!(report.changed.is_empty());
    assert_eq!(item(&report, "old-skill").state, UpdateState::Superseded);
    assert!(!world.folder("replacement").exists());
    assert!(receipt::read(&world.folder("unmanaged")).valid().is_none());
    assert_eq!(world.asked(), 0);
}

#[tokio::test]
async fn a_copy_that_is_not_live_computes_states_and_changes_nothing() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);

    let before = tree(&world.folder("demo"));
    for source in [
        MarketplaceCatalogSource::LastGood,
        MarketplaceCatalogSource::Embedded,
    ] {
        let report = world
            .engine()
            .run(&world.load(source), RunMode::SCHEDULED)
            .await
            .unwrap();
        assert!(!report.acted);
        assert_eq!(item(&report, "demo").state, UpdateState::UpdateListed);
    }
    let report = world.run(RunMode::DISPLAY).await;
    assert_eq!(item(&report, "demo").state, UpdateState::UpdateListed);
    assert_eq!(tree(&world.folder("demo")), before);
    assert_eq!(world.asked(), 0);
}

#[tokio::test]
async fn an_installed_newer_version_is_never_downgraded() {
    let world = World::new();
    let newer = single("demo", "2.0.0", "newer");
    world.install(
        "demo",
        &newer,
        &row("demo", "2.0.0", &newer, SkillReleaseKind::Skill),
    );
    let older = single("demo", "1.5.0", "older");
    world.publish(
        row("demo", "1.5.0", &older, SkillReleaseKind::Skill),
        &older,
    );

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::NewerThanBaam);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("newer"));
    assert_eq!(world.asked(), 0);
}

#[tokio::test]
async fn an_equal_version_with_a_new_digest_is_still_an_update() {
    let world = World::new();
    let first = single("demo", "1.0.0", "first build");
    world.install(
        "demo",
        &first,
        &row("demo", "1.0.0", &first, SkillReleaseKind::Skill),
    );
    let rebuilt = single("demo", "1.0.0", "rebuilt");
    world.publish(
        row("demo", "1.0.0", &rebuilt, SkillReleaseKind::Skill),
        &rebuilt,
    );

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Updated);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("rebuilt"));
}

/// A release whose archive ships files tools make on their own.
fn with_tool_files(id: &str, version: &str, body: &str) -> Vec<u8> {
    zip_of(&[
        (format!("{id}/SKILL.md"), marked_skill(id, version, body)),
        (
            format!("{id}/scripts/run.py"),
            format!("print('{version}')\n"),
        ),
        (
            format!("{id}/scripts/__pycache__/run.cpython-312.pyc"),
            format!("compiled {version}"),
        ),
        (format!("{id}/.DS_Store"), "finder".to_owned()),
    ])
}

/// A release may ship a stale `__pycache__/*.pyc` or a `.DS_Store`. The
/// receipt never lists them, so Python or Finder removing or rewriting one is
/// not the person's edit: the next release still applies, with no notice; and
/// a copy without a receipt that holds the release is still the same files.
#[tokio::test]
async fn tool_made_files_a_release_ships_never_hold_an_update() {
    let world = World::new();
    let old = with_tool_files("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let folder = world.folder("demo");
    assert!(folder
        .join("scripts/__pycache__/run.cpython-312.pyc")
        .is_file());
    let installed = receipt::read(&folder).valid().unwrap();
    assert_eq!(
        installed.files.keys().cloned().collect::<Vec<_>>(),
        strings(&["SKILL.md", "scripts/run.py"])
    );
    std::fs::remove_dir_all(folder.join("scripts/__pycache__")).unwrap();
    std::fs::write(folder.join(".DS_Store"), "rewritten by Finder").unwrap();

    let new = with_tool_files("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Updated);
    assert!(read(&folder.join("SKILL.md")).contains("new"));
    assert!(pending_notices(&world.env, NoticeSurface::Desktop).is_empty());
    assert_eq!(
        backup::list(&world.env.backup_root(), "demo")[0]
            .meta
            .reason,
        BackupReason::Update,
        "an unedited copy is a routine backup"
    );

    // The same release unpacked by an older Biorouter, with no receipt.
    let world = World::new();
    unpack_without_receipt(&world, "demo", &new);
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Adopted);
}

#[tokio::test]
async fn a_retired_skill_keeps_working_and_a_stopped_one_is_left_alone() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let new = single("demo", "1.1.0", "new");
    let mut retired = row("demo", "1.1.0", &new, SkillReleaseKind::Skill);
    retired.status = SkillReleaseStatus::Retired;
    world.publish(retired, &new);

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Retired);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));

    // Stopped, then resumed.
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    world
        .engine()
        .set_updates("demo", UpdatesMode::Off, false)
        .await
        .unwrap();
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Stopped);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    assert_eq!(world.asked(), 0);

    world
        .engine()
        .set_updates("demo", UpdatesMode::Auto, false)
        .await
        .unwrap();
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Updated);
    let results: Vec<HistoryResult> = history(&world.env, Some("demo"))
        .into_iter()
        .map(|l| l.result)
        .collect();
    assert_eq!(
        results,
        vec![
            HistoryResult::Updated,
            HistoryResult::Resumed,
            HistoryResult::Stopped,
            HistoryResult::Retired
        ]
    );
}

// ---------------------------------------------------------------------------
// Negative controls.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_persons_own_skill_of_the_same_name_is_never_touched() {
    let world = World::new();
    let folder = world.folder("demo");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("SKILL.md"),
        "---\nname: demo\ndescription: mine\n---\n\nMine.\n",
    )
    .unwrap();
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);

    let report = world.run(RunMode::PERSON).await;
    // Shown as not tracked, so the person can see why it never updates, and
    // left exactly as it was.
    let shown = item(&report, "demo");
    assert_eq!(shown.state, UpdateState::NotTracked);
    assert!(!shown.state.needs_person());
    assert!(!shown.managed);
    assert!(read(&folder.join("SKILL.md")).contains("Mine."));
    assert!(matches!(receipt::read(&folder), ReceiptRead::Absent));
    assert_eq!(world.asked(), 0, "a person's own skill was looked up");
    assert!(claim_notices(&world.env, NoticeSurface::Desktop)
        .unwrap()
        .is_empty());
    let applied = world
        .engine()
        .apply_waiting(&world.load(MarketplaceCatalogSource::Live), &[])
        .await
        .unwrap();
    assert!(applied.changed.is_empty());
    assert!(read(&folder.join("SKILL.md")).contains("Mine."));

    // Nor a folder that carries the marker but a version the release does not
    // know as older and files it never had, under a name a bundle component
    // could hold.
    let pack = bundle("pack", "1.0.0", &[("demo", "component"), ("other", "x")]);
    let mut pack_row = row("pack", "1.0.0", &pack, SkillReleaseKind::Bundle);
    pack_row.components = vec!["demo".into(), "other".into()];
    world.publish(pack_row, &pack);
    std::fs::write(
        folder.join("SKILL.md"),
        marked_skill("demo", "1.0.0", "marked"),
    )
    .unwrap();
    let report = world.run(RunMode::SCHEDULED).await;
    assert!(report.items.iter().all(|i| i.install_id != "demo"));
    assert!(read(&folder.join("SKILL.md")).contains("marked"));
}

#[tokio::test]
async fn a_shipped_name_is_never_touched_or_installed_over() {
    let world = World::new();
    let env = UpdateEnv {
        seeded_root: world.env.root.clone(),
        ..world.env.clone()
    };
    let shipped = "about-biorouter";
    let folder = env.root.join(shipped);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("SKILL.md"),
        marked_skill(shipped, "1.0.0", "shipped"),
    )
    .unwrap();
    let bytes = single(shipped, "1.1.0", "from baam");
    world.publish(
        row(shipped, "1.1.0", &bytes, SkillReleaseKind::Skill),
        &bytes,
    );

    let engine = Engine {
        env: env.clone(),
        fetcher: &world.fetcher,
        sessions: None,
        turns: None,
    };
    let report = engine
        .run(&world.load(MarketplaceCatalogSource::Live), RunMode::PERSON)
        .await
        .unwrap();
    assert!(report.items.iter().all(|i| i.install_id != shipped));
    assert!(read(&folder.join("SKILL.md")).contains("shipped"));

    let plan = baam::plan_release_bytes(shipped, &bytes, None, false, Door::Settings).unwrap();
    assert!(install::install_in(
        &env.seeded_root,
        Payload::Plan(&plan),
        &env.root,
        &InstallOptions::person()
    )
    .is_err());
}

#[tokio::test]
async fn an_edited_copy_is_held_and_a_person_can_apply_the_update() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    std::fs::write(
        world.folder("demo").join("references/notes.md"),
        "my notes\n",
    )
    .unwrap();
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);

    let report = world.run(RunMode::SCHEDULED).await;
    let held = item(&report, "demo");
    assert_eq!(held.state, UpdateState::ChangedLocally);
    assert_eq!(held.action, Some(PersonAction::Update));
    assert_eq!(
        read(&world.folder("demo").join("references/notes.md")),
        "my notes\n"
    );

    // Said once per surface.
    let desktop = claim_notices(&world.env, NoticeSurface::Desktop).unwrap();
    assert_eq!(desktop.len(), 1);
    assert_eq!(desktop[0].kind, NoticeKind::Changed);
    assert!(claim_notices(&world.env, NoticeSurface::Desktop)
        .unwrap()
        .is_empty());
    assert_eq!(
        pending_notices(&world.env, NoticeSurface::Terminal).len(),
        1
    );
    // A second run says it again nowhere, and logs nothing new.
    world.run(RunMode::SCHEDULED).await;
    assert!(claim_notices(&world.env, NoticeSurface::Desktop)
        .unwrap()
        .is_empty());
    assert_eq!(history(&world.env, Some("demo")).len(), 1);
    assert_eq!(overview(&world.env).needs_you, 1);

    let report = world
        .engine()
        .apply_waiting(
            &world.load(MarketplaceCatalogSource::Live),
            &["demo".to_owned()],
        )
        .await
        .unwrap();
    assert_eq!(item(&report, "demo").state, UpdateState::Updated);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("new"));
    let backups = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(backups[0].meta.reason, BackupReason::Changed);
    assert!(
        !backups[0].meta.routine,
        "a person's changed copy is kept in its own pool"
    );
    let kept = backup::folder_of(&world.env.backup_root(), &backups[0].name).unwrap();
    assert_eq!(
        read(&kept.join(backup::TREE).join("references/notes.md")),
        "my notes\n"
    );
    assert_eq!(overview(&world.env).needs_you, 0);
}

#[tokio::test]
async fn a_digest_that_does_not_match_waits_then_fails_after_seven_days() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let served = single("demo", "1.1.0", "poisoned");
    let mut listed = row("demo", "1.1.0", &served, SkillReleaseKind::Skill);
    listed.sha256 = "f".repeat(64);
    world.publish(listed, &served);

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::WaitingForBaam);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    assert!(pending_notices(&world.env, NoticeSurface::Desktop).is_empty());

    // Eight days later the same digest still does not match.
    with_state(&world.env, |state| {
        let record = state.items.get_mut("demo").unwrap();
        let (digest, _) = record.unmatched_since.clone().unwrap();
        let earlier = chrono::Utc::now() - chrono::Duration::days(8);
        record.unmatched_since = Some((digest, earlier.to_rfc3339()));
    })
    .unwrap();
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Failed);
    assert!(report.failed);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    assert_eq!(pending_notices(&world.env, NoticeSurface::Desktop).len(), 1);

    // A retry of a failed download still cannot approve an intervening edit.
    let fixed = single("demo", "1.1.0", "new");
    world.publish(
        row("demo", "1.1.0", &fixed, SkillReleaseKind::Skill),
        &fixed,
    );
    std::fs::write(world.folder("demo").join("mine.md"), "mine").unwrap();
    let retry = world.selected(&["demo"]).await;
    assert_eq!(item(&retry, "demo").state, UpdateState::ChangedLocally);
    assert_eq!(read(&world.folder("demo").join("mine.md")), "mine");
}

#[tokio::test]
async fn a_lease_someone_else_holds_defers_the_update_and_a_removal_wins() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);

    // A removal (or an install) holds the lease: the scheduled run skips.
    let held = super::super::lease::acquire(&world.env.root, "demo", Contention::Skip).unwrap();
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::UpdateListed);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    drop(held);

    // The folder the run surveyed is removed before it acts: the install
    // refuses rather than putting it back.
    let surveyed = FolderState::of(&world.folder("demo")).unwrap();
    install::remove_in(&world.env.seeded_root, "demo", &world.env.root, None).unwrap();
    let plan = baam::plan_release_bytes(
        "demo",
        &new,
        Some(&row("demo", "1.1.0", &new, SkillReleaseKind::Skill)),
        true,
        Door::Update,
    )
    .unwrap();
    let options = InstallOptions {
        expect: Expect::Receipt(surveyed),
        backup: Some(BackupReason::Update),
        contention: Contention::Skip,
        registry_hint: Some("demo".into()),
        turns: None,
    };
    let error = install::install_in(
        &world.env.seeded_root,
        Payload::Plan(&plan),
        &world.env.root,
        &options,
    )
    .unwrap_err();
    assert!(
        matches!(
            error.downcast_ref::<InstallRefusal>(),
            Some(InstallRefusal::Gone(_))
        ),
        "{error:#}"
    );
    assert!(!world.folder("demo").exists(), "a removed skill came back");

    let report = world.run(RunMode::SCHEDULED).await;
    assert!(report.items.iter().all(|i| i.install_id != "demo"));
    assert!(!world.folder("demo").exists());
}

#[tokio::test]
async fn a_folder_that_changed_since_the_survey_is_not_overwritten() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    let release = row("demo", "1.0.0", &old, SkillReleaseKind::Skill);
    world.install("demo", &old, &release);
    let surveyed = FolderState::of(&world.folder("demo")).unwrap();
    std::fs::write(world.folder("demo").join("mine.md"), "mine\n").unwrap();

    let new = single("demo", "1.1.0", "new");
    let plan = baam::plan_release_bytes(
        "demo",
        &new,
        Some(&row("demo", "1.1.0", &new, SkillReleaseKind::Skill)),
        true,
        Door::Update,
    )
    .unwrap();
    let options = InstallOptions {
        expect: Expect::Receipt(surveyed),
        backup: Some(BackupReason::Update),
        contention: Contention::Skip,
        registry_hint: Some("demo".into()),
        turns: None,
    };
    let error = install::install_in(
        &world.env.seeded_root,
        Payload::Plan(&plan),
        &world.env.root,
        &options,
    )
    .unwrap_err();
    assert!(
        matches!(
            error.downcast_ref::<InstallRefusal>(),
            Some(InstallRefusal::Changed(_))
        ),
        "{error:#}"
    );
    assert_eq!(read(&world.folder("demo").join("mine.md")), "mine\n");
}

// ---------------------------------------------------------------------------
// Adoption.
// ---------------------------------------------------------------------------

/// Unpack a release into a folder with no receipt, as an older Biorouter did.
fn unpack_without_receipt(world: &World, id: &str, bytes: &[u8]) {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let name = file.name().to_owned();
        let relative = name
            .strip_prefix(&format!("{id}/"))
            .unwrap_or(&name)
            .to_owned();
        if relative.is_empty() || name.ends_with('/') {
            continue;
        }
        let target = world.folder(id).join(&relative);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let mut out = std::fs::File::create(target).unwrap();
        std::io::copy(&mut file, &mut out).unwrap();
    }
}

#[tokio::test]
async fn a_pre_existing_baam_copy_is_adopted_in_place_when_its_files_match() {
    let world = World::new();
    let current = single("demo", "1.1.0", "current");
    unpack_without_receipt(&world, "demo", &current);
    world.publish(
        row("demo", "1.1.0", &current, SkillReleaseKind::Skill),
        &current,
    );
    let before = tree(&world.folder("demo"));

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Adopted);
    assert_eq!(
        tree(&world.folder("demo")),
        before,
        "adopting rewrote files"
    );
    let receipt = receipt::read(&world.folder("demo")).valid().unwrap();
    assert_eq!(receipt.door, Door::Adopted);
    assert_eq!(receipt.declared_version.as_deref(), Some("1.1.0"));
    assert!(backup::list(&world.env.backup_root(), "demo").is_empty());
}

#[tokio::test]
async fn an_older_pre_existing_baam_copy_is_updated_and_kept_as_a_backup() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    unpack_without_receipt(&world, "demo", &old);
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::AdoptedUpdated);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("new"));
    let backups = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(backups[0].meta.reason, BackupReason::Adopted);
    assert!(!backups[0].meta.routine);
}

#[tokio::test]
async fn a_pre_existing_copy_with_extra_files_is_held_and_one_kept_is_never_adopted() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    unpack_without_receipt(&world, "demo", &old);
    std::fs::write(world.folder("demo").join("mine.md"), "mine\n").unwrap();
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::ChangedLocally);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));

    // Keep my version: a kept receipt, and never adopted again.
    world
        .engine()
        .set_updates("demo", UpdatesMode::Off, true)
        .await
        .unwrap();
    let receipt = receipt::read(&world.folder("demo")).valid().unwrap();
    assert_eq!(receipt.door, Door::Kept);
    assert_eq!(receipt.updates, UpdatesMode::Off);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Stopped);
    assert_eq!(read(&world.folder("demo").join("mine.md")), "mine\n");
}

// ---------------------------------------------------------------------------
// A bundle's top icon, dropped by a Biorouter before the icon reader.
// ---------------------------------------------------------------------------

const TOP_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.25">
  <rect x="3" y="3" width="10" height="10" rx="2"/>
</svg>
"##;

/// A bundle release with an `icon.svg` at its top, as the icon releases ship.
fn bundle_with_top_icon(id: &str, version: &str, components: &[(&str, &str)]) -> Vec<u8> {
    let mut files: Vec<(String, String)> = components
        .iter()
        .map(|(name, body)| {
            (
                format!("{id}/{name}/SKILL.md"),
                marked_skill(name, version, body),
            )
        })
        .collect();
    files.push((
        format!("{id}/{}", crate::icons::ICON_FILE),
        TOP_ICON.to_owned(),
    ));
    zip_of(&files)
}

/// Publish and install `pack` 1.0.0 with a top icon, then take the icon away
/// as Biorouter 1.96.0 and older never wrote it.
fn pack_without_its_top_icon(world: &World) -> SkillRelease {
    let v1 = bundle_with_top_icon("pack", "1.0.0", &[("alpha", "a1"), ("beta", "b1")]);
    let mut r1 = row("pack", "1.0.0", &v1, SkillReleaseKind::Bundle);
    r1.components = strings(&["alpha", "beta"]);
    world.publish(r1.clone(), &v1);
    world.install("pack", &v1, &r1);
    let icon = world.folder("pack").join(crate::icons::ICON_FILE);
    assert_eq!(read(&icon), TOP_ICON, "this tree installs the top icon");
    std::fs::remove_file(icon).unwrap();
    r1
}

/// Publish `pack` 1.1.0, with its top icon.
fn publish_pack_1_1(world: &World) {
    let v2 = bundle_with_top_icon("pack", "1.1.0", &[("alpha", "a2"), ("beta", "b2")]);
    let mut r2 = row("pack", "1.1.0", &v2, SkillReleaseKind::Bundle);
    r2.components = strings(&["alpha", "beta"]);
    world.publish(r2, &v2);
}

#[tokio::test]
async fn a_bundle_copy_without_a_receipt_missing_only_its_top_icon_is_adopted() {
    let world = World::new();
    pack_without_its_top_icon(&world);
    std::fs::remove_file(world.folder("pack").join(receipt::RECEIPT_FILE)).unwrap();
    let before = tree(&world.folder("pack"));

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "pack").state, UpdateState::Adopted);
    assert_eq!(
        tree(&world.folder("pack")),
        before,
        "adopting rewrote files"
    );
    let receipt = receipt::read(&world.folder("pack")).valid().unwrap();
    assert_eq!(receipt.door, Door::Adopted);
    assert!(
        !receipt.files.contains_key(crate::icons::ICON_FILE),
        "the receipt lists an icon the folder does not have"
    );
    assert!(FolderScan::of(&world.folder("pack"))
        .unwrap()
        .edits(&receipt.files)
        .is_empty());
    assert!(backup::list(&world.env.backup_root(), "pack").is_empty());

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "pack").state, UpdateState::UpToDate);

    // The next release is an ordinary update, never held, and brings the icon.
    publish_pack_1_1(&world);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "pack").state, UpdateState::Updated);
    assert_eq!(
        read(&world.folder("pack").join(crate::icons::ICON_FILE)),
        TOP_ICON
    );
    assert!(read(&world.folder("pack").join("alpha").join("SKILL.md")).contains("a2"));
}

#[tokio::test]
async fn a_bundle_copy_whose_receipt_never_listed_its_top_icon_is_up_to_date() {
    let world = World::new();
    pack_without_its_top_icon(&world);
    // The receipt 1.96.0 writes: the files it wrote, without the top icon.
    let folder = world.folder("pack");
    let mut written = receipt::read(&folder).valid().unwrap();
    assert!(written.files.remove(crate::icons::ICON_FILE).is_some());
    receipt::replace(&folder, &written).unwrap();

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "pack").state, UpdateState::UpToDate);
    assert!(!folder.join(crate::icons::ICON_FILE).exists());

    publish_pack_1_1(&world);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "pack").state, UpdateState::Updated);
    assert_eq!(read(&folder.join(crate::icons::ICON_FILE)), TOP_ICON);
    let receipt = receipt::read(&folder).valid().unwrap();
    assert!(receipt.files.contains_key(crate::icons::ICON_FILE));
}

#[tokio::test]
async fn a_bundle_copy_whose_receipt_lists_its_top_icon_is_held_when_the_icon_is_gone() {
    let world = World::new();
    pack_without_its_top_icon(&world);
    let folder = world.folder("pack");
    let receipt = receipt::read(&folder).valid().unwrap();
    assert!(receipt.files.contains_key(crate::icons::ICON_FILE));
    let before = tree(&folder);

    publish_pack_1_1(&world);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "pack").state, UpdateState::ChangedLocally);
    assert_eq!(tree(&folder), before, "a held copy was changed");
    assert!(read(&folder.join("alpha").join("SKILL.md")).contains("a1"));
}

// ---------------------------------------------------------------------------
// Restore and switch.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn restoring_a_backup_brings_back_the_old_copy_with_updates_off() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    world.run(RunMode::SCHEDULED).await;

    let restored = world.engine().restore("demo", None).await.unwrap();
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    let receipt = receipt::read(&world.folder("demo")).valid().unwrap();
    assert_eq!(receipt.updates, UpdatesMode::Off);
    // The replaced copy is a backup now, and the restored one is gone.
    let backups = backup::list(&world.env.backup_root(), "demo");
    assert!(backups.iter().all(|b| b.name != restored));
    assert!(backups
        .iter()
        .any(|b| b.meta.reason == BackupReason::Restore));

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Stopped);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    assert_eq!(
        history(&world.env, Some("demo"))[0].result,
        HistoryResult::Restored
    );
}

#[tokio::test]
async fn a_superseded_skill_switches_replacement_first_then_becomes_its_stub() {
    let world = World::new();
    let old = single("old-skill", "1.0.0", "old");
    world.install(
        "old-skill",
        &old,
        &row("old-skill", "1.0.0", &old, SkillReleaseKind::Skill),
    );

    let replacement = single("new-skill", "1.0.0", "replacement");
    world.publish(
        row("new-skill", "1.0.0", &replacement, SkillReleaseKind::Skill),
        &replacement,
    );
    let stub = zip_of(&[(
        "old-skill/SKILL.md".to_owned(),
        stub_skill("old-skill", "new-skill"),
    )]);
    let mut superseded = row("old-skill", "9.0.0", &stub, SkillReleaseKind::Skill);
    superseded.status = SkillReleaseStatus::Superseded;
    superseded.replacement = Some(SkillReplacement::Catalog("new-skill".into()));
    world.publish(superseded, &stub);

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "old-skill").state, UpdateState::Switched);
    let new_receipt = receipt::read(&world.folder("new-skill")).valid().unwrap();
    assert_eq!(new_receipt.door, Door::Switch);
    assert!(read(&world.folder("new-skill").join("SKILL.md")).contains("replacement"));
    let set = install::stub_set(&world.folder("old-skill"));
    assert!(set
        .iter()
        .all(|(_, target, _)| target.as_deref() == Some("new-skill")));
    let backups = backup::list(&world.env.backup_root(), "old-skill");
    assert_eq!(backups[0].meta.reason, BackupReason::Switch);

    // The stub's digest now matches: nothing more happens.
    let asked = world.asked();
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "old-skill").state, UpdateState::UpToDate);
    assert_eq!(world.asked(), asked);
}

#[tokio::test]
async fn a_switch_waits_while_another_skill_holds_the_replacements_name() {
    let world = World::new();
    let old = single("old-skill", "1.0.0", "old");
    world.install(
        "old-skill",
        &old,
        &row("old-skill", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let mine = world.folder("new-skill");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(
        mine.join("SKILL.md"),
        "---\nname: new-skill\ndescription: mine\n---\n",
    )
    .unwrap();

    let replacement = single("new-skill", "1.0.0", "replacement");
    world.publish(
        row("new-skill", "1.0.0", &replacement, SkillReleaseKind::Skill),
        &replacement,
    );
    let stub = zip_of(&[(
        "old-skill/SKILL.md".to_owned(),
        stub_skill("old-skill", "new-skill"),
    )]);
    let mut superseded = row("old-skill", "9.0.0", &stub, SkillReleaseKind::Skill);
    superseded.status = SkillReleaseStatus::Superseded;
    superseded.replacement = Some(SkillReplacement::Catalog("new-skill".into()));
    world.publish(superseded, &stub);

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "old-skill").state, UpdateState::SwitchWaiting);
    assert!(read(&world.folder("old-skill").join("SKILL.md")).contains("old"));
    assert!(read(&mine.join("SKILL.md")).contains("mine"));
}

/// Publish `new` as an active skill and `old` as superseded by it, with its
/// redirect stub as `old`'s release.
fn publish_switch(world: &World, old: &str, new: &str) {
    let replacement = single(new, "1.0.0", "replacement");
    world.publish(
        row(new, "1.0.0", &replacement, SkillReleaseKind::Skill),
        &replacement,
    );
    let stub = zip_of(&[(format!("{old}/SKILL.md"), stub_skill(old, new))]);
    let mut superseded = row(old, "9.0.0", &stub, SkillReleaseKind::Skill);
    superseded.status = SkillReleaseStatus::Superseded;
    superseded.replacement = Some(SkillReplacement::Catalog(new.into()));
    world.publish(superseded, &stub);
}

/// A chat with these saved skill choices (none: no saved state at all).
async fn chat(
    manager: &crate::session::SessionManager,
    dir: &Path,
    add: &[&str],
    remove: &[&str],
) -> String {
    let session = manager
        .create_session(
            dir.to_path_buf(),
            "switch".into(),
            crate::session::SessionType::User,
        )
        .await
        .unwrap();
    if !add.is_empty() || !remove.is_empty() {
        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        crate::agents::session_skills::apply(manager, &session.id, &names(add), &names(remove))
            .await
            .unwrap();
    }
    session.id
}

/// A chat's saved choices, `(add, remove)`.
async fn choices(manager: &crate::session::SessionManager, id: &str) -> (Vec<String>, Vec<String>) {
    let over = crate::agents::session_skills::for_session(manager, id)
        .await
        .unwrap();
    (over.add, over.remove)
}

fn skills_config() -> PathBuf {
    crate::config::paths::Paths::config_dir().join("skills-config.json")
}

/// `skills-config.json`'s machine-wide `disabled[]`.
fn machine_disabled() -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(skills_config()) else {
        return Vec::new();
    };
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    value["disabled"]
        .as_array()
        .map(|names| {
            names
                .iter()
                .filter_map(|n| n.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn strings(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// Decision 6 and decision 5's per-chat state: a switch pins every choice
/// saved under the old name onto the replacement, per chat and machine-wide,
/// before the old folder becomes the stub, and leaves a chat that saved
/// nothing alone. The engine is given the session store, as the daemon and the
/// terminal give it.
#[tokio::test(flavor = "current_thread")]
async fn a_switch_carries_every_saved_choice_to_the_replacement() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let _env = crate::test_sandbox::relocate_path_root(temp.path().to_str().unwrap());
    let world = World::in_biorouter_root();
    let manager = crate::session::SessionManager::new(temp.path().join("sessions"));
    let old = single("switch-old", "1.0.0", "old");
    world.install(
        "switch-old",
        &old,
        &row("switch-old", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    std::fs::create_dir_all(skills_config().parent().unwrap()).unwrap();
    std::fs::write(skills_config(), r#"{"disabled":["switch-old"]}"#).unwrap();
    let off = chat(&manager, temp.path(), &[], &["switch-old"]).await;
    let on = chat(&manager, temp.path(), &["switch-old"], &[]).await;
    let silent = chat(&manager, temp.path(), &[], &[]).await;
    publish_switch(&world, "switch-old", "switch-new");

    let report = world
        .engine_with(&manager)
        .run(
            &world.load(MarketplaceCatalogSource::Live),
            RunMode::SCHEDULED,
        )
        .await
        .unwrap();

    assert_eq!(item(&report, "switch-old").state, UpdateState::Switched);
    assert_eq!(
        install::stub_set(&world.folder("switch-old")),
        [(
            "switch-old".to_owned(),
            Some("switch-new".to_owned()),
            false
        )]
        .into_iter()
        .collect()
    );
    assert_eq!(
        receipt::read(&world.folder("switch-new"))
            .valid()
            .unwrap()
            .door,
        Door::Switch
    );
    assert_eq!(
        choices(&manager, &off).await,
        (vec![], strings(&["switch-old", "switch-new"])),
        "a chat that had the old skill off has the replacement off"
    );
    assert_eq!(
        choices(&manager, &on).await,
        (strings(&["switch-old", "switch-new"]), vec![]),
        "a chat that had the old skill on has the replacement on"
    );
    assert_eq!(
        choices(&manager, &silent).await,
        (vec![], vec![]),
        "a chat that saved nothing was given a choice"
    );
    assert_eq!(
        machine_disabled(),
        strings(&["switch-old", "switch-new"]),
        "machine-wide, the replacement stays off where the old skill was off"
    );
}

/// A switch pins the choices before it writes the stub, so a stub that then
/// cannot be written (the old skill's lease is held, or the person edited it
/// while the stub downloaded) leaves pins behind. They must be harmless: the
/// old skill keeps working with every choice it had, the pins name only the
/// replacement, and the switch that lands later pins nothing more.
#[tokio::test(flavor = "current_thread")]
async fn a_switch_that_stops_after_pinning_leaves_the_old_skill_working() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let _env = crate::test_sandbox::relocate_path_root(temp.path().to_str().unwrap());
    let world = World::in_biorouter_root();
    let manager = crate::session::SessionManager::new(temp.path().join("sessions"));
    // Two superseded skills: one whose lease someone else holds, one the
    // person edits while its stub downloads.
    for id in ["held-old", "edited-old"] {
        let old = single(id, "1.0.0", "old");
        world.install(id, &old, &row(id, "1.0.0", &old, SkillReleaseKind::Skill));
    }
    let off = chat(&manager, temp.path(), &[], &["held-old", "edited-old"]).await;
    let on = chat(&manager, temp.path(), &["held-old", "edited-old"], &[]).await;
    publish_switch(&world, "held-old", "held-new");
    publish_switch(&world, "edited-old", "edited-new");
    let held_before = tree(&world.folder("held-old"));
    let held = super::super::lease::acquire(&world.env.root, "held-old", Contention::Skip).unwrap();
    let edited = world.folder("edited-old");
    world.on_fetch("edited-old", move || {
        std::fs::write(edited.join("mine.md"), "mine\n").unwrap();
    });

    let report = world
        .engine_with(&manager)
        .run(
            &world.load(MarketplaceCatalogSource::Live),
            RunMode::SCHEDULED,
        )
        .await
        .unwrap();

    // Neither stub was written: LeaseBusy waits for the next check, Changed
    // waits for the person.
    assert_eq!(item(&report, "held-old").state, UpdateState::UpdateListed);
    let waiting = item(&report, "edited-old");
    assert_eq!(waiting.state, UpdateState::ChangedLocally);
    assert_eq!(waiting.action, Some(PersonAction::Switch));
    assert_eq!(tree(&world.folder("held-old")), held_before);
    assert_eq!(read(&world.folder("edited-old").join("mine.md")), "mine\n");
    for id in ["held-old", "edited-old"] {
        assert_eq!(
            install::stub_set(&world.folder(id)),
            [(id.to_owned(), None, false)].into_iter().collect(),
            "{id} became a stub although its switch stopped"
        );
        assert!(backup::list(&world.env.backup_root(), id).is_empty());
        let catalog = crate::agents::skill_catalog::refresh().skills();
        assert!(!catalog[id].is_stub(), "{id} stopped working");
    }
    // The replacements were installed and the pins written (in survey order,
    // each once); the old names' own choices are exactly what the person
    // saved.
    let pinned_off = strings(&["held-old", "edited-old", "edited-new", "held-new"]);
    assert_eq!(choices(&manager, &off).await, (vec![], pinned_off.clone()));
    assert_eq!(choices(&manager, &on).await, (pinned_off.clone(), vec![]));
    assert!(machine_disabled().is_empty());

    // The lease is released and the person approves the edited one: both
    // switches land, and pin nothing more.
    drop(held);
    let report = world
        .engine_with(&manager)
        .apply_waiting(
            &world.load(MarketplaceCatalogSource::Live),
            &strings(&["held-old", "edited-old"]),
        )
        .await
        .unwrap();
    assert_eq!(item(&report, "held-old").state, UpdateState::Switched);
    assert_eq!(item(&report, "edited-old").state, UpdateState::Switched);
    let kept = backup::list(&world.env.backup_root(), "edited-old");
    assert_eq!(kept[0].meta.reason, BackupReason::Changed);
    let kept = backup::folder_of(&world.env.backup_root(), &kept[0].name).unwrap();
    assert_eq!(read(&kept.join(backup::TREE).join("mine.md")), "mine\n");
    assert_eq!(choices(&manager, &off).await, (vec![], pinned_off.clone()));
    assert_eq!(choices(&manager, &on).await, (pinned_off, vec![]));
}

// ---------------------------------------------------------------------------
// Components.
// ---------------------------------------------------------------------------

fn install_components(world: &World, bytes: &[u8], release: &SkillRelease, keep: &[&str]) {
    let plan = baam::plan_release_bytes(&release.id, bytes, Some(release), true, Door::Settings)
        .unwrap()
        .as_bundle();
    let keep: Vec<String> = keep.iter().map(|k| k.to_string()).collect();
    for sub in plan.into_individual(&keep) {
        install::install_in(
            &world.env.seeded_root,
            Payload::Plan(&sub),
            &world.env.root,
            &InstallOptions::person(),
        )
        .unwrap();
    }
}

#[tokio::test]
async fn a_selected_component_check_cannot_add_or_update_siblings() {
    let world = World::new();
    let v1 = bundle("pack", "1.0.0", &[("alpha", "a1"), ("beta", "b1")]);
    let mut r1 = row("pack", "1.0.0", &v1, SkillReleaseKind::Bundle);
    r1.components = strings(&["alpha", "beta"]);
    install_components(&world, &v1, &r1, &["alpha", "beta"]);
    let v2 = bundle("pack", "1.1.0", &[("alpha", "a2"), ("beta", "b2")]);
    let mut r2 = row("pack", "1.1.0", &v2, SkillReleaseKind::Bundle);
    r2.components = r1.components.clone();
    world.publish(r2, &v2);
    world.run(RunMode::DISPLAY).await;
    let beta = tree(&world.folder("beta"));
    let report = world.selected(&["alpha"]).await;
    assert_eq!(report.changed, strings(&["alpha"]));
    assert_eq!(tree(&world.folder("beta")), beta);
    assert_eq!(
        row_in_state(&world, "beta").state,
        UpdateState::UpdateListed
    );

    let v3 = bundle(
        "pack",
        "1.2.0",
        &[("alpha", "a3"), ("beta", "b3"), ("gamma", "g3")],
    );
    let mut r3 = row("pack", "1.2.0", &v3, SkillReleaseKind::Bundle);
    r3.components = strings(&["alpha", "beta", "gamma"]);
    world.publish(r3, &v3);
    let report = world.selected(&["beta"]).await;
    assert!(report.changed.is_empty());
    assert_eq!(tree(&world.folder("beta")), beta);
    assert!(!world.folder("gamma").exists());
    world.run(RunMode::PERSON).await;
    assert!(
        world.folder("gamma").is_dir(),
        "All still takes new members"
    );
}

#[tokio::test]
async fn chosen_components_follow_their_bundle_and_all_takes_new_ones() {
    let world = World::new();
    let v1 = bundle("pack", "1.0.0", &[("alpha", "a1"), ("beta", "b1")]);
    let mut r1 = row("pack", "1.0.0", &v1, SkillReleaseKind::Bundle);
    r1.components = vec!["alpha".into(), "beta".into()];
    install_components(&world, &v1, &r1, &["alpha"]);
    let receipt = receipt::read(&world.folder("alpha")).valid().unwrap();
    assert_eq!(receipt.shape, ReceiptShape::Component);
    assert_eq!(
        receipt.selection.as_ref().unwrap().mode,
        SelectionMode::Chosen
    );

    let v2 = bundle(
        "pack",
        "1.1.0",
        &[("alpha", "a2"), ("beta", "b2"), ("gamma", "g2")],
    );
    let mut r2 = row("pack", "1.1.0", &v2, SkillReleaseKind::Bundle);
    r2.components = vec!["alpha".into(), "beta".into(), "gamma".into()];
    world.publish(r2.clone(), &v2);

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "alpha").state, UpdateState::Updated);
    assert!(read(&world.folder("alpha").join("SKILL.md")).contains("a2"));
    assert!(
        !world.folder("beta").exists(),
        "a component the person left out was added"
    );
    assert!(
        !world.folder("gamma").exists(),
        "a new component joined a chosen selection"
    );
    let receipt = receipt::read(&world.folder("alpha")).valid().unwrap();
    assert_eq!(
        receipt.selection.unwrap().release_components,
        vec!["alpha".to_owned(), "beta".to_owned(), "gamma".to_owned()]
    );

    // A second world with every component chosen takes gamma.
    let world = World::new();
    install_components(&world, &v1, &r1, &["alpha", "beta"]);
    world.publish(r2, &v2);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "beta").state, UpdateState::Updated);
    assert!(read(&world.folder("gamma").join("SKILL.md")).contains("g2"));
    let gamma = receipt::read(&world.folder("gamma")).valid().unwrap();
    assert_eq!(gamma.selection.unwrap().mode, SelectionMode::All);
}

/// A component its bundle's new release no longer carries is left installed
/// and working, untouched, and waits for no one. (The new release keeps two
/// components: an archive of one component and no manifest plans as a single
/// skill, as `plan_from_entries` rules.)
#[tokio::test]
async fn a_component_its_bundle_dropped_is_left_installed() {
    let world = World::new();
    let v1 = bundle(
        "pack",
        "1.0.0",
        &[("alpha", "a1"), ("beta", "b1"), ("delta", "d1")],
    );
    let mut r1 = row("pack", "1.0.0", &v1, SkillReleaseKind::Bundle);
    r1.components = strings(&["alpha", "beta", "delta"]);
    install_components(&world, &v1, &r1, &["alpha", "beta", "delta"]);
    let beta_before = tree(&world.folder("beta"));
    let beta_receipt = receipt::read(&world.folder("beta")).valid().unwrap();

    let v2 = bundle("pack", "1.1.0", &[("alpha", "a2"), ("delta", "d2")]);
    let mut r2 = row("pack", "1.1.0", &v2, SkillReleaseKind::Bundle);
    r2.components = strings(&["alpha", "delta"]);
    world.publish(r2, &v2);
    let report = world.run(RunMode::SCHEDULED).await;

    assert_eq!(item(&report, "alpha").state, UpdateState::Updated);
    assert_eq!(item(&report, "delta").state, UpdateState::Updated);
    assert!(read(&world.folder("delta").join("SKILL.md")).contains("d2"));
    let dropped = item(&report, "beta");
    assert_eq!(dropped.state, UpdateState::NotInRelease);
    assert!(!dropped.state.needs_person());
    assert_eq!(tree(&world.folder("beta")), beta_before);
    assert_eq!(
        receipt::read(&world.folder("beta")).valid().unwrap(),
        beta_receipt
    );
    assert!(backup::list(&world.env.backup_root(), "beta").is_empty());
    assert!(pending_notices(&world.env, NoticeSurface::Desktop).is_empty());
}

/// An `all` selection takes a component its bundle added even while another
/// of its components waits for the person, and never brings back one the
/// person removed.
#[tokio::test]
async fn an_all_selection_takes_a_new_component_while_another_is_held() {
    let world = World::new();
    let v1 = bundle(
        "pack",
        "1.0.0",
        &[("alpha", "a1"), ("beta", "b1"), ("charlie", "c1")],
    );
    let mut r1 = row("pack", "1.0.0", &v1, SkillReleaseKind::Bundle);
    r1.components = strings(&["alpha", "beta", "charlie"]);
    install_components(&world, &v1, &r1, &["alpha", "beta", "charlie"]);
    std::fs::remove_dir_all(world.folder("charlie")).unwrap();
    std::fs::write(world.folder("alpha").join("mine.md"), "mine\n").unwrap();
    let alpha_before = tree(&world.folder("alpha"));

    let v2 = bundle(
        "pack",
        "1.1.0",
        &[
            ("alpha", "a2"),
            ("beta", "b2"),
            ("charlie", "c2"),
            ("gamma", "g2"),
        ],
    );
    let mut r2 = row("pack", "1.1.0", &v2, SkillReleaseKind::Bundle);
    r2.components = strings(&["alpha", "beta", "charlie", "gamma"]);
    world.publish(r2, &v2);
    let report = world.run(RunMode::SCHEDULED).await;

    assert_eq!(item(&report, "alpha").state, UpdateState::ChangedLocally);
    assert_eq!(tree(&world.folder("alpha")), alpha_before);
    assert_eq!(item(&report, "beta").state, UpdateState::Updated);
    assert_eq!(item(&report, "gamma").state, UpdateState::Updated);
    assert!(read(&world.folder("gamma").join("SKILL.md")).contains("g2"));
    let gamma = receipt::read(&world.folder("gamma")).valid().unwrap();
    let selection = gamma.selection.unwrap();
    assert_eq!(selection.mode, SelectionMode::All);
    assert_eq!(
        selection.release_components,
        strings(&["alpha", "beta", "charlie", "gamma"])
    );
    assert!(
        !world.folder("charlie").exists(),
        "a component the person removed came back"
    );

    // The next run adds nothing more and still holds alpha.
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "gamma").state, UpdateState::UpToDate);
    assert_eq!(item(&report, "alpha").state, UpdateState::ChangedLocally);
    assert!(!world.folder("charlie").exists());
}

/// `pack` 1.0.0 (`alpha`, `beta`, `gamma`) with `alpha` and `beta` installed
/// as skills of their own (a chosen selection, so `gamma` is not installed);
/// then `kit` published with a new home for each, and `pack` 9.0.0 superseded
/// by `kit`, its release a redirect stub per component naming that home.
fn publish_superseded_pack(world: &World) {
    let v1 = bundle(
        "pack",
        "1.0.0",
        &[("alpha", "a1"), ("beta", "b1"), ("gamma", "g1")],
    );
    let mut r1 = row("pack", "1.0.0", &v1, SkillReleaseKind::Bundle);
    r1.components = strings(&["alpha", "beta", "gamma"]);
    install_components(world, &v1, &r1, &["alpha", "beta"]);

    let kit = bundle(
        "kit",
        "1.0.0",
        &[
            ("alpha-two", "a-new"),
            ("beta-two", "b-new"),
            ("gamma-two", "g-new"),
        ],
    );
    let mut kit_row = row("kit", "1.0.0", &kit, SkillReleaseKind::Bundle);
    kit_row.components = strings(&["alpha-two", "beta-two", "gamma-two"]);
    world.publish(kit_row, &kit);

    let stubs = zip_of(&[
        (
            "pack/alpha/SKILL.md".to_owned(),
            stub_skill("alpha", "kit/alpha-two"),
        ),
        (
            "pack/beta/SKILL.md".to_owned(),
            stub_skill("beta", "kit/beta-two"),
        ),
        (
            "pack/gamma/SKILL.md".to_owned(),
            stub_skill("gamma", "kit/gamma-two"),
        ),
    ]);
    let mut superseded = row("pack", "9.0.0", &stubs, SkillReleaseKind::Bundle);
    superseded.components = strings(&["alpha", "beta", "gamma"]);
    superseded.status = SkillReleaseStatus::Superseded;
    superseded.replacement = Some(SkillReplacement::Catalog("kit".into()));
    world.publish(superseded, &stubs);
}

/// Decision 6 for components: a component whose bundle is superseded gets its
/// replacement first (here the part of the replacement bundle its stub names,
/// installed as a skill of its own with the same selection), and only then
/// becomes the stub, with its working copy kept as a switch backup. Nothing is
/// added for a component the person never chose, and the next run finds
/// nothing to do.
#[tokio::test]
async fn a_superseded_bundles_components_switch_replacement_first_then_become_stubs() {
    let world = World::new();
    publish_superseded_pack(&world);

    let report = world.run(RunMode::SCHEDULED).await;
    for (old, new, body) in [("alpha", "alpha-two", "a"), ("beta", "beta-two", "b")] {
        let switched = item(&report, old);
        assert_eq!(switched.state, UpdateState::Switched, "{old}");
        assert!(!switched.state.needs_person());
        // The replacement, from BAAM, a component of its own.
        let receipt = receipt::read(&world.folder(new)).valid().unwrap();
        assert_eq!(receipt.registry_id, "kit");
        assert_eq!(receipt.shape, ReceiptShape::Component);
        assert_eq!(receipt.component.as_deref(), Some(new));
        assert_eq!(receipt.door, Door::Switch);
        assert_eq!(
            receipt.selection.unwrap().mode,
            SelectionMode::Chosen,
            "the replacement took another selection than the person's"
        );
        assert!(read(&world.folder(new).join("SKILL.md")).contains(&format!("{body}-new")));
        // Then the stub, naming it.
        assert_eq!(
            install::stub_set(&world.folder(old)),
            [(old.to_owned(), Some(format!("kit/{new}")), false)]
                .into_iter()
                .collect()
        );
        // The working copy is kept, as a routine copy.
        let backups = backup::list(&world.env.backup_root(), old);
        assert_eq!(backups.len(), 1);
        assert_eq!(backups[0].meta.reason, BackupReason::Switch);
        assert!(backups[0].meta.routine);
        let kept = backup::folder_of(&world.env.backup_root(), &backups[0].name).unwrap();
        assert!(read(&kept.join(backup::TREE).join("SKILL.md")).contains(&format!("{body}1")));
    }
    assert!(
        !world.folder("gamma").exists() && !world.folder("gamma-two").exists(),
        "a component the person never chose was added"
    );
    assert_eq!(
        history(&world.env, Some("alpha"))[0].result,
        HistoryResult::Switched
    );

    // Every digest matches now: nothing more is fetched or changed.
    let asked = world.asked();
    let report = world.run(RunMode::SCHEDULED).await;
    for id in ["alpha", "beta", "alpha-two", "beta-two"] {
        assert_eq!(item(&report, id).state, UpdateState::UpToDate, "{id}");
    }
    assert_eq!(world.asked(), asked);
    assert!(report.changed.is_empty());
}

/// The negative control: a component the person edited is never switched on a
/// schedule. It waits for the person with the switch as its action, its tree
/// untouched, no backup taken and no replacement installed. A person's word
/// then switches it the same way, keeping their edit as their own copy.
#[tokio::test]
async fn an_edited_component_of_a_superseded_bundle_waits_for_the_person() {
    let world = World::new();
    publish_superseded_pack(&world);
    std::fs::write(world.folder("beta").join("mine.md"), "mine\n").unwrap();
    let beta_before = tree(&world.folder("beta"));

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "alpha").state, UpdateState::Switched);
    let held = item(&report, "beta");
    assert_eq!(held.state, UpdateState::ChangedLocally);
    assert_eq!(held.action, Some(PersonAction::Switch));
    assert_eq!(tree(&world.folder("beta")), beta_before);
    assert!(backup::list(&world.env.backup_root(), "beta").is_empty());
    assert!(
        !world.folder("beta-two").exists(),
        "the replacement was installed before the person's word"
    );
    // A second scheduled run still holds it.
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "beta").state, UpdateState::ChangedLocally);
    assert_eq!(tree(&world.folder("beta")), beta_before);

    let report = world
        .engine()
        .apply_waiting(
            &world.load(MarketplaceCatalogSource::Live),
            &strings(&["beta"]),
        )
        .await
        .unwrap();
    assert_eq!(item(&report, "beta").state, UpdateState::Switched);
    assert!(read(&world.folder("beta-two").join("SKILL.md")).contains("b-new"));
    assert_eq!(
        install::stub_set(&world.folder("beta")),
        [("beta".to_owned(), Some("kit/beta-two".to_owned()), false)]
            .into_iter()
            .collect()
    );
    let backups = backup::list(&world.env.backup_root(), "beta");
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].meta.reason, BackupReason::Changed);
    assert!(
        !backups[0].meta.routine,
        "a person's edited copy is kept in their own pool"
    );
    let kept = backup::folder_of(&world.env.backup_root(), &backups[0].name).unwrap();
    assert_eq!(read(&kept.join(backup::TREE).join("mine.md")), "mine\n");
}

/// The replacement comes first: while a person's own skill holds the name a
/// component's replacement would take, the component waits, untouched and
/// working, and is never turned into a stub that leads nowhere.
#[tokio::test]
async fn a_component_waits_while_another_skill_holds_its_replacements_name() {
    let world = World::new();
    publish_superseded_pack(&world);
    let mine = world.folder("alpha-two");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(
        mine.join("SKILL.md"),
        "---\nname: alpha-two\ndescription: mine\n---\n",
    )
    .unwrap();
    let alpha_before = tree(&world.folder("alpha"));

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "alpha").state, UpdateState::SwitchWaiting);
    assert_eq!(tree(&world.folder("alpha")), alpha_before);
    assert!(install::stub_set(&world.folder("alpha"))
        .iter()
        .all(|(_, target, _)| target.is_none()));
    assert!(backup::list(&world.env.backup_root(), "alpha").is_empty());
    assert!(read(&mine.join("SKILL.md")).contains("mine"));
    assert_eq!(item(&report, "beta").state, UpdateState::Switched);
}

/// Install `kit` 0.9.0 whole, with these components, and edit it, so no run
/// brings it to the release `publish_superseded_pack` lists.
fn install_older_kit(world: &World, components: &[(&str, &str)]) {
    let kit = bundle("kit", "0.9.0", components);
    let mut kit_row = row("kit", "0.9.0", &kit, SkillReleaseKind::Bundle);
    kit_row.components = components.iter().map(|(n, _)| n.to_string()).collect();
    world.install("kit", &kit, &kit_row);
    std::fs::write(world.folder("kit").join("mine.md"), "mine\n").unwrap();
}

/// `id` is the working copy it was: its files, no backup, no stub, and a
/// sentence that says why it did not move.
fn still_working(
    world: &World,
    report: &RunReport,
    id: &str,
    before: &BTreeMap<String, String>,
    why: &str,
) {
    let kept = item(report, id);
    assert_eq!(kept.state, UpdateState::Superseded, "{id}");
    assert!(!kept.state.needs_person(), "{id}");
    assert_eq!(kept.reason.as_deref(), Some(why), "{id}");
    assert_eq!(&tree(&world.folder(id)), before, "{id}");
    assert!(!folder_is_a_stub(&world.folder(id)), "{id} leads nowhere");
    assert!(
        backup::list(&world.env.backup_root(), id).is_empty(),
        "{id}"
    );
}

/// A replacement bundle installed whole is a home for a component only if it
/// has it: an older copy without the part leaves the component working, and
/// nothing is installed beside the bundle. The part it does have (beta's) is
/// switched to inside it, and once the bundle has the other, so is that.
#[tokio::test]
async fn a_whole_bundle_without_the_part_is_not_the_replacement() {
    let world = World::new();
    publish_superseded_pack(&world);
    install_older_kit(&world, &[("beta-two", "b-old"), ("gamma-two", "g-old")]);
    let alpha_before = tree(&world.folder("alpha"));

    let report = world.run(RunMode::SCHEDULED).await;
    still_working(
        &world,
        &report,
        "alpha",
        &alpha_before,
        "Moved in BAAM to kit/alpha-two, which kit does not have here yet. This copy keeps \
         working.",
    );
    assert!(!world.folder("alpha-two").exists());
    // beta's home is in the installed bundle.
    assert_eq!(item(&report, "beta").state, UpdateState::Switched);
    assert_eq!(
        install::stub_set(&world.folder("beta")),
        [("beta".to_owned(), Some("kit/beta-two".to_owned()), false)]
            .into_iter()
            .collect()
    );
    assert!(
        !world.folder("beta-two").exists(),
        "a second copy of the part was installed"
    );

    // The person takes kit's update: the next run switches alpha.
    world
        .engine()
        .apply_waiting(
            &world.load(MarketplaceCatalogSource::Live),
            &strings(&["kit"]),
        )
        .await
        .unwrap();
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "alpha").state, UpdateState::Switched);
    assert!(folder_is_a_stub(&world.folder("alpha")));
}

/// Nor is a whole bundle whose part is a redirect stub itself.
#[tokio::test]
async fn a_whole_bundle_whose_part_is_a_stub_is_not_the_replacement() {
    let world = World::new();
    publish_superseded_pack(&world);
    install_older_kit(&world, &[("alpha-two", "a-old"), ("beta-two", "b-old")]);
    std::fs::write(
        world.folder("kit").join("alpha-two/SKILL.md"),
        stub_skill("alpha-two", "elsewhere"),
    )
    .unwrap();
    let alpha_before = tree(&world.folder("alpha"));

    let report = world.run(RunMode::SCHEDULED).await;
    still_working(
        &world,
        &report,
        "alpha",
        &alpha_before,
        "Moved in BAAM to kit/alpha-two, which kit does not have here yet. This copy keeps \
         working.",
    );
    assert_eq!(item(&report, "beta").state, UpdateState::Switched);
}

/// Nor is the part installed as a skill of its own, once that is a stub.
#[tokio::test]
async fn a_part_that_is_a_stub_itself_is_not_the_replacement() {
    let world = World::new();
    publish_superseded_pack(&world);
    let kit = bundle(
        "kit",
        "1.0.0",
        &[("alpha-two", "a-new"), ("beta-two", "b-new")],
    );
    let kit_row = world.rows.lock().unwrap()["kit"].clone();
    let mut installed = row("kit", "1.0.0", &kit, SkillReleaseKind::Bundle);
    installed.components = kit_row.components.clone();
    install_components(&world, &kit, &installed, &["alpha-two"]);
    std::fs::write(
        world.folder("alpha-two").join("SKILL.md"),
        stub_skill("alpha-two", "elsewhere"),
    )
    .unwrap();
    let alpha_before = tree(&world.folder("alpha"));

    let report = world.run(RunMode::SCHEDULED).await;
    still_working(
        &world,
        &report,
        "alpha",
        &alpha_before,
        "Moved in BAAM to kit/alpha-two, which was itself replaced. This copy keeps working.",
    );
    assert_eq!(item(&report, "beta").state, UpdateState::Switched);
}

/// A whole skill's replacement is held to the same: installed, and neither a
/// stub itself nor without the part its stub names.
#[tokio::test]
async fn a_replacement_that_would_not_work_is_not_switched_to() {
    // The installed replacement is a stub itself.
    let world = World::new();
    let old = single("old-skill", "1.0.0", "old");
    let r_old = row("old-skill", "1.0.0", &old, SkillReleaseKind::Skill);
    world.install("old-skill", &old, &r_old);
    let new = single("new-skill", "0.9.0", "older");
    world.install(
        "new-skill",
        &new,
        &row("new-skill", "0.9.0", &new, SkillReleaseKind::Skill),
    );
    std::fs::write(
        world.folder("new-skill").join("SKILL.md"),
        stub_skill("new-skill", "newest"),
    )
    .unwrap();
    publish_switch(&world, "old-skill", "new-skill");
    let before = tree(&world.folder("old-skill"));
    let report = world.run(RunMode::SCHEDULED).await;
    still_working(
        &world,
        &report,
        "old-skill",
        &before,
        "Moved in BAAM to new-skill, which was itself replaced. This copy keeps working.",
    );

    // The published replacement is a stub itself: it is not installed either.
    let world = World::new();
    world.install("old-skill", &old, &r_old);
    publish_switch(&world, "old-skill", "new-skill");
    let stub = zip_of(&[(
        "new-skill/SKILL.md".to_owned(),
        stub_skill("new-skill", "newest"),
    )]);
    world.publish(
        row("new-skill", "1.0.0", &stub, SkillReleaseKind::Skill),
        &stub,
    );
    let report = world.run(RunMode::SCHEDULED).await;
    still_working(
        &world,
        &report,
        "old-skill",
        &before,
        "Moved in BAAM to new-skill, which was itself replaced. This copy keeps working.",
    );
    assert!(!world.folder("new-skill").exists());

    // A stub that names a part of the replacement bundle: the installed copy
    // without it, the published one without it, and the one that has it.
    let part_switch = |world: &World, kit: &[(&str, &str)]| {
        world.install("old-skill", &old, &r_old);
        let kit = bundle("kit", "1.0.0", kit);
        world.publish(row("kit", "1.0.0", &kit, SkillReleaseKind::Bundle), &kit);
        let stub = zip_of(&[(
            "old-skill/SKILL.md".to_owned(),
            stub_skill("old-skill", "kit/part"),
        )]);
        let mut superseded = row("old-skill", "9.0.0", &stub, SkillReleaseKind::Skill);
        superseded.status = SkillReleaseStatus::Superseded;
        superseded.replacement = Some(SkillReplacement::Catalog("kit".into()));
        world.publish(superseded, &stub);
    };
    let why = "Moved in BAAM to kit/part, which kit does not have here yet. This copy keeps \
               working.";
    let world = World::new();
    part_switch(&world, &[("part", "p"), ("other", "o")]);
    install_older_kit(&world, &[("other", "o"), ("third", "t")]);
    let report = world.run(RunMode::SCHEDULED).await;
    still_working(&world, &report, "old-skill", &before, why);

    let world = World::new();
    part_switch(&world, &[("other", "o"), ("third", "t")]);
    let report = world.run(RunMode::SCHEDULED).await;
    still_working(&world, &report, "old-skill", &before, why);
    assert!(!world.folder("kit").exists());

    let world = World::new();
    part_switch(&world, &[("part", "p"), ("other", "o")]);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "old-skill").state, UpdateState::Switched);
    assert!(read(&world.folder("kit").join("part/SKILL.md")).contains("# part"));
}

/// Decision 6's choices for components: a chat's choice saved under a
/// component of a superseded bundle is pinned onto the replacement's name
/// before the stub takes the folder, and a chat that saved nothing is left
/// alone.
#[tokio::test(flavor = "current_thread")]
async fn a_component_switch_carries_its_saved_choices() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let _env = crate::test_sandbox::relocate_path_root(temp.path().to_str().unwrap());
    let world = World::in_biorouter_root();
    let manager = crate::session::SessionManager::new(temp.path().join("sessions"));
    publish_superseded_pack(&world);
    let off = chat(&manager, temp.path(), &[], &["alpha"]).await;
    let on = chat(&manager, temp.path(), &["beta"], &[]).await;
    let silent = chat(&manager, temp.path(), &[], &[]).await;

    let report = world
        .engine_with(&manager)
        .run(
            &world.load(MarketplaceCatalogSource::Live),
            RunMode::SCHEDULED,
        )
        .await
        .unwrap();

    assert_eq!(item(&report, "alpha").state, UpdateState::Switched);
    assert_eq!(item(&report, "beta").state, UpdateState::Switched);
    assert_eq!(
        choices(&manager, &off).await,
        (vec![], strings(&["alpha", "alpha-two"])),
        "a chat that had the component off has its replacement off"
    );
    assert_eq!(
        choices(&manager, &on).await,
        (strings(&["beta", "beta-two"]), vec![]),
        "a chat that had the component on has its replacement on"
    );
    assert_eq!(choices(&manager, &silent).await, (vec![], vec![]));
}

/// A component its still-active bundle retires is left installed and
/// working: never replaced by the retired notice, never backed up, said once
/// in the history. Its sibling updates as usual.
#[tokio::test]
async fn a_component_its_bundle_retires_keeps_working() {
    let world = World::new();
    let v1 = bundle("pack", "1.0.0", &[("alpha", "a1"), ("beta", "b1")]);
    let mut r1 = row("pack", "1.0.0", &v1, SkillReleaseKind::Bundle);
    r1.components = strings(&["alpha", "beta"]);
    install_components(&world, &v1, &r1, &["alpha", "beta"]);
    let alpha_before = tree(&world.folder("alpha"));

    let retired = "---\nname: alpha\ndescription: Retired.\nmetadata:\n  version: \"1.1.0\"\n  \
                   status: \"retired\"\n---\n\nThis skill is retired.\n";
    let v2 = zip_of(&[
        ("pack/alpha/SKILL.md".to_owned(), retired.to_owned()),
        (
            "pack/beta/SKILL.md".to_owned(),
            marked_skill("beta", "1.1.0", "b2"),
        ),
    ]);
    let mut r2 = row("pack", "1.1.0", &v2, SkillReleaseKind::Bundle);
    r2.components = strings(&["alpha", "beta"]);
    world.publish(r2, &v2);

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "alpha").state, UpdateState::Retired);
    assert_eq!(tree(&world.folder("alpha")), alpha_before);
    assert!(install::stub_set(&world.folder("alpha"))
        .iter()
        .all(|(_, target, retired)| target.is_none() && !retired));
    assert!(backup::list(&world.env.backup_root(), "alpha").is_empty());
    assert_eq!(item(&report, "beta").state, UpdateState::Updated);
    assert!(read(&world.folder("beta").join("SKILL.md")).contains("b2"));

    world.run(RunMode::SCHEDULED).await;
    assert_eq!(tree(&world.folder("alpha")), alpha_before);
    assert_eq!(
        history(&world.env, Some("alpha"))
            .iter()
            .filter(|line| line.result == HistoryResult::Retired)
            .count(),
        1
    );
}

/// Only a whole run that applies (or would have, with a live copy) sets the
/// cadence the daemon and a terminal session keep: one that only computed
/// states for display does not, and neither does a person's approval of a few
/// waiting items.
#[tokio::test]
async fn only_a_run_that_could_apply_sets_the_schedules_cadence() {
    let world = World::new();
    assert!(scheduled_run_due(&world.env));
    world.run(RunMode::DISPLAY).await;
    assert!(scheduled_run_due(&world.env), "a display run counted");
    world
        .engine()
        .apply_waiting(&world.load(MarketplaceCatalogSource::Live), &[])
        .await
        .unwrap();
    assert!(scheduled_run_due(&world.env), "an approval counted");

    world.run(RunMode::SCHEDULED).await;
    assert!(!scheduled_run_due(&world.env));
    let now = chrono::Utc::now();
    assert!(!scheduled_run_due_at(
        &world.env,
        now + chrono::Duration::hours(23)
    ));
    assert!(scheduled_run_due_at(
        &world.env,
        now + chrono::Duration::hours(24) + chrono::Duration::minutes(1)
    ));

    // Without a live copy, an hour.
    let world = World::new();
    world
        .engine()
        .run(
            &world.load(MarketplaceCatalogSource::LastGood),
            RunMode::SCHEDULED,
        )
        .await
        .unwrap();
    assert!(!scheduled_run_due(&world.env));
    assert!(scheduled_run_due_at(
        &world.env,
        chrono::Utc::now() + chrono::Duration::minutes(61)
    ));
}

/// Sessions that start together make one scheduled run between them: the
/// first takes it before it fetches, the rest find it taken. A run that
/// applies clears the claim; a session that closed before its run finished
/// holds it for an hour; and a claim from a clock that moved back holds
/// nothing.
#[tokio::test]
async fn one_caller_claims_a_scheduled_run() {
    let world = World::new();
    let callers: Vec<_> = (0..8)
        .map(|_| {
            let env = world.env.clone();
            std::thread::spawn(move || claim_scheduled_run(&env).unwrap())
        })
        .collect();
    let won = callers
        .into_iter()
        .map(|c| c.join().unwrap())
        .filter(|won| *won)
        .count();
    assert_eq!(won, 1, "{won} callers took the same run");
    assert!(
        !scheduled_run_due(&world.env),
        "a run being made is still due"
    );

    // The claim lapses after an hour, and only then.
    let now = chrono::Utc::now();
    assert!(!claim_scheduled_run_at(&world.env, now + chrono::Duration::minutes(55)).unwrap());
    let later = now + chrono::Duration::minutes(61);
    assert!(scheduled_run_due_at(&world.env, later));
    assert!(claim_scheduled_run_at(&world.env, later).unwrap());
    // That claim is an hour ahead of the clock now, so it holds nothing.
    assert!(scheduled_run_due(&world.env));
    assert!(claim_scheduled_run(&world.env).unwrap());

    // A run that only computes states leaves the claim; one that applies
    // clears it, and sets the cadence instead.
    world.run(RunMode::DISPLAY).await;
    assert!(read_state(&world.env).run_claim.is_some());
    world.run(RunMode::SCHEDULED).await;
    assert!(read_state(&world.env).run_claim.is_none());
    let at = |minutes: i64| chrono::Utc::now() + chrono::Duration::minutes(minutes);
    assert!(!claim_scheduled_run_at(&world.env, at(61)).unwrap());
    assert!(claim_scheduled_run_at(&world.env, at(24 * 60 + 1)).unwrap());
}

// ---------------------------------------------------------------------------
// Turns.
// ---------------------------------------------------------------------------

/// Install `id` 1.0.0 and publish 1.1.0 of it.
fn publish_update(world: &World, id: &str) {
    let old = single(id, "1.0.0", "old");
    world.install(id, &old, &row(id, "1.0.0", &old, SkillReleaseKind::Skill));
    let new = single(id, "1.1.0", "new");
    world.publish(row(id, "1.1.0", &new, SkillReleaseKind::Skill), &new);
}

/// A turn that starts while a run applies ends the run's changes there: the
/// folder about to be moved is left exactly as it was, nothing after it is
/// even downloaded, and the run is not the one the cadence counts from. The
/// next run does the rest.
#[tokio::test]
async fn a_turn_that_starts_while_a_run_applies_ends_its_changes() {
    let world = World::new();
    for id in ["aaa", "bbb", "ccc"] {
        publish_update(&world, id);
    }
    let (running, turns) = turn();
    // The turn starts as the second download lands: after the run last looked
    // before this skill, and before its folder is moved.
    let start = running.clone();
    world.on_fetch("bbb", move || start.store(true, Ordering::SeqCst));
    let before: Vec<_> = ["bbb", "ccc"]
        .iter()
        .map(|id| tree(&world.folder(id)))
        .collect();

    let report = world.run_between(&turns).await;

    assert!(report.deferred);
    assert_eq!(report.changed, strings(&["aaa"]));
    assert_eq!(item(&report, "aaa").state, UpdateState::Updated);
    for (id, before) in ["bbb", "ccc"].iter().zip(&before) {
        assert_eq!(item(&report, id).state, UpdateState::UpdateListed, "{id}");
        assert_eq!(
            &tree(&world.folder(id)),
            before,
            "{id} was swapped under a turn"
        );
        assert!(
            backup::list(&world.env.backup_root(), id).is_empty(),
            "{id}"
        );
        assert!(
            leftovers(&world, id).is_empty(),
            "{:?}",
            leftovers(&world, id)
        );
    }
    assert_eq!(world.asked(), 2, "a run kept downloading under a turn");
    assert!(
        scheduled_run_due(&world.env),
        "a run that left work counted as the day's run"
    );
    assert!(pending_notices(&world.env, NoticeSurface::Desktop).is_empty());

    running.store(false, Ordering::SeqCst);
    let report = world.run_between(&turns).await;
    assert!(!report.deferred);
    assert_eq!(report.changed, strings(&["bbb", "ccc"]));
    assert!(!scheduled_run_due(&world.env));
}

/// A turn running when a run starts: nothing is downloaded or changed.
#[tokio::test]
async fn a_run_changes_nothing_while_a_turn_runs() {
    let world = World::new();
    publish_update(&world, "demo");
    let (running, turns) = turn();
    running.store(true, Ordering::SeqCst);
    let report = world.run_between(&turns).await;
    assert!(report.deferred);
    assert!(report.changed.is_empty());
    assert_eq!(item(&report, "demo").state, UpdateState::UpdateListed);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    assert_eq!(world.asked(), 0);

    // Through the functions the daemon and a terminal call, which hand the
    // turns on: a turn at the start, and one that starts once the wait for it
    // is over.
    let load = world.load(MarketplaceCatalogSource::Live);
    let report = check_between_turns(&world.env, &load, None, None, &turns)
        .await
        .unwrap();
    assert!(report.deferred && report.changed.is_empty());
    let step = Duration::from_millis(1);
    let report = run_between_turns(
        &world.env,
        &load,
        None,
        &turn_after(1),
        step,
        Duration::ZERO,
    )
    .await
    .unwrap()
    .unwrap();
    assert!(report.deferred && report.changed.is_empty());
    assert!(
        run_between_turns(&world.env, &load, None, &turns, step, Duration::ZERO)
            .await
            .is_none()
    );
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));

    // A person's own check does not wait for it.
    let report = world.run(RunMode::PERSON).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Updated);
}

/// The last look is right before the folder moves, after a backup that had to
/// be copied to another file system; a swap that stops there takes that copy
/// back with it.
#[tokio::test]
async fn a_swap_a_turn_stops_leaves_no_copy_behind() {
    let world = World::new();
    publish_update(&world, "demo");
    let before = tree(&world.folder("demo"));
    let new = single("demo", "1.1.0", "new");
    let plan = baam::plan_release_bytes(
        "demo",
        &new,
        Some(&row("demo", "1.1.0", &new, SkillReleaseKind::Skill)),
        true,
        Door::Update,
    )
    .unwrap();
    for other_device in [false, true] {
        let options = InstallOptions {
            expect: Expect::Receipt(FolderState::of(&world.folder("demo")).unwrap()),
            backup: Some(BackupReason::Update),
            contention: Contention::Skip,
            registry_hint: Some("demo".into()),
            turns: Some(Turns::new(|| true)),
        };
        backup::other_device::force(other_device);
        let stopped = install::install_in(
            &world.env.seeded_root,
            Payload::Plan(&plan),
            &world.env.root,
            &options,
        );
        backup::other_device::force(false);
        assert!(turn_running(&stopped.unwrap_err()));
        assert_eq!(tree(&world.folder("demo")), before);
        let kept = world.env.backup_root().join("demo");
        assert!(
            !kept.exists() || std::fs::read_dir(&kept).unwrap().next().is_none(),
            "a swap that never happened kept a copy (other device: {other_device})"
        );
        assert!(
            leftovers(&world, "demo").is_empty(),
            "{:?}",
            leftovers(&world, "demo")
        );
    }
}

/// Wherever a turn stops a bundle's update, the next run finishes the same
/// one: an `all` selection still takes every component the bundle added, and
/// each receipt lists the whole release.
#[tokio::test]
async fn an_all_selection_a_turn_stopped_still_takes_every_new_component() {
    let whole = strings(&["alpha", "beta", "delta", "gamma"]);
    let mut stopped = 0;
    for looks in 0..24 {
        let world = World::new();
        let v1 = bundle("pack", "1.0.0", &[("alpha", "a1"), ("beta", "b1")]);
        let mut r1 = row("pack", "1.0.0", &v1, SkillReleaseKind::Bundle);
        r1.components = strings(&["alpha", "beta"]);
        install_components(&world, &v1, &r1, &["alpha", "beta"]);
        let v2 = bundle(
            "pack",
            "1.1.0",
            &[
                ("alpha", "a2"),
                ("beta", "b2"),
                ("gamma", "g2"),
                ("delta", "d2"),
            ],
        );
        let mut r2 = row("pack", "1.1.0", &v2, SkillReleaseKind::Bundle);
        r2.components = whole.clone();
        world.publish(r2, &v2);

        let report = world.run_between(&turn_after(looks)).await;
        stopped += usize::from(report.deferred);
        assert_eq!(report.deferred, scheduled_run_due(&world.env));
        // A component at the new release is whole; the rest are untouched.
        for (id, old) in [("alpha", "a1"), ("beta", "b1")] {
            let text = read(&world.folder(id).join("SKILL.md"));
            let updated = report.changed.contains(&id.to_owned());
            assert_eq!(text.contains(old), !updated, "{id} after {looks} looks");
        }

        world.run(RunMode::SCHEDULED).await;
        for id in &whole {
            let text = read(&world.folder(id).join("SKILL.md"));
            assert!(text.contains("1.1.0"), "{id} after {looks} looks: {text}");
            let mut listed = receipt::read(&world.folder(id))
                .valid()
                .unwrap()
                .selection
                .unwrap()
                .release_components;
            listed.sort();
            assert_eq!(listed, whole, "{id} after {looks} looks");
        }
    }
    // The sweep reached both ends: a turn at each look, and none at all.
    assert!((8..24).contains(&stopped), "{stopped} runs were stopped");
}

/// Wherever a turn stops a switch, no skill is left leading nowhere: each is
/// its own working copy or a stub whose replacement is installed, and the next
/// run finishes the switch.
#[tokio::test]
async fn a_switch_a_turn_stopped_leaves_every_skill_working() {
    let mut stopped = 0;
    for looks in 0..24 {
        let world = World::new();
        publish_superseded_pack(&world);
        let old = single("old-skill", "1.0.0", "old");
        world.install(
            "old-skill",
            &old,
            &row("old-skill", "1.0.0", &old, SkillReleaseKind::Skill),
        );
        publish_switch(&world, "old-skill", "new-skill");

        let report = world.run_between(&turn_after(looks)).await;
        stopped += usize::from(report.deferred);
        for (id, new) in [
            ("alpha", "alpha-two"),
            ("beta", "beta-two"),
            ("old-skill", "new-skill"),
        ] {
            let stub = folder_is_a_stub(&world.folder(id));
            assert!(
                !stub || world.folder(new).is_dir(),
                "{id} leads nowhere after {looks} looks"
            );
            assert_eq!(
                stub,
                report.changed.contains(&id.to_owned()),
                "{id} after {looks} looks"
            );
            assert!(
                leftovers(&world, id).is_empty() && leftovers(&world, new).is_empty(),
                "{id} after {looks} looks"
            );
        }

        world.run(RunMode::SCHEDULED).await;
        for (id, new) in [
            ("alpha", "alpha-two"),
            ("beta", "beta-two"),
            ("old-skill", "new-skill"),
        ] {
            assert!(
                folder_is_a_stub(&world.folder(id)),
                "{id} after {looks} looks"
            );
            assert!(world.folder(new).is_dir(), "{new} after {looks} looks");
            assert_eq!(
                backup::list(&world.env.backup_root(), id).len(),
                1,
                "{id} after {looks} looks"
            );
        }
    }
    assert!((8..24).contains(&stopped), "{stopped} runs were stopped");
}

/// A switch a turn stops before the folder moves pins no choice: the chat
/// keeps exactly what it saved until the replacement is really there.
#[tokio::test(flavor = "current_thread")]
async fn a_switch_a_turn_stopped_pins_no_choice() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let temp = TempDir::new().unwrap();
    let _env = crate::test_sandbox::relocate_path_root(temp.path().to_str().unwrap());
    let world = World::in_biorouter_root();
    let manager = crate::session::SessionManager::new(temp.path().join("sessions"));
    let old = single("switch-old", "1.0.0", "old");
    world.install(
        "switch-old",
        &old,
        &row("switch-old", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let off = chat(&manager, temp.path(), &[], &["switch-old"]).await;
    publish_switch(&world, "switch-old", "switch-new");
    let (running, turns) = turn();
    // The turn starts while the replacement downloads.
    let start = running.clone();
    world.on_fetch("switch-new", move || start.store(true, Ordering::SeqCst));
    let run = || async {
        Engine {
            turns: Some(turns.clone()),
            ..world.engine_with(&manager)
        }
        .run(
            &world.load(MarketplaceCatalogSource::Live),
            RunMode::SCHEDULED,
        )
        .await
        .unwrap()
    };

    let report = run().await;
    assert!(report.deferred);
    assert_eq!(item(&report, "switch-old").state, UpdateState::Superseded);
    assert!(!world.folder("switch-new").exists());
    assert_eq!(
        choices(&manager, &off).await,
        (vec![], strings(&["switch-old"]))
    );

    running.store(false, Ordering::SeqCst);
    let report = run().await;
    assert_eq!(item(&report, "switch-old").state, UpdateState::Switched);
    assert_eq!(
        choices(&manager, &off).await,
        (vec![], strings(&["switch-old", "switch-new"]))
    );

    // The same where the replacement is there already, so nothing is installed
    // between the look at the turns and the choices: a whole skill, whose turn
    // starts while its stub downloads, and a component, whose turn starts while
    // the bundle that has its replacement does.
    let old = single("ready-old", "1.0.0", "old");
    world.install(
        "ready-old",
        &old,
        &row("ready-old", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let new = single("ready-new", "1.0.0", "replacement");
    world.install(
        "ready-new",
        &new,
        &row("ready-new", "1.0.0", &new, SkillReleaseKind::Skill),
    );
    publish_switch(&world, "ready-old", "ready-new");
    publish_superseded_pack(&world);
    let kit = world.rows.lock().unwrap()["kit"].clone();
    let archive = world.fetcher.files.lock().unwrap()[&skill_release_address("kit")].clone();
    install_components(&world, &archive, &kit, &["alpha-two"]);
    for (old, new, fetched) in [
        ("ready-old", "ready-new", "ready-old"),
        ("alpha", "alpha-two", "kit"),
    ] {
        let off = chat(&manager, temp.path(), &[], &[old]).await;
        let start = running.clone();
        world.on_fetch(fetched, move || start.store(true, Ordering::SeqCst));
        let report = run().await;
        assert!(report.deferred, "{old}");
        assert_eq!(item(&report, old).state, UpdateState::Superseded);
        assert!(world.folder(new).is_dir());
        assert_eq!(
            choices(&manager, &off).await,
            (vec![], strings(&[old])),
            "{old}"
        );
        running.store(false, Ordering::SeqCst);
    }
}

/// The schedule's run waits for the turns, runs again each time one that
/// started meanwhile ends, says everything it did in one report, and gives up
/// at its limit. With no live copy it changes nothing, so it waits for none.
#[tokio::test(start_paused = true)]
async fn the_schedules_run_goes_between_turns() {
    const STEP: Duration = Duration::from_secs(5);
    const LIMIT: Duration = Duration::from_secs(60);
    let report = |id: &str, deferred: bool| RunReport {
        changed: strings(&[id]),
        changed_skills: strings(&[id]),
        failed: deferred,
        deferred,
        ..Default::default()
    };

    // Waits for the turn, runs, is stopped by the next one, runs again.
    let (running, turns) = turn();
    running.store(true, Ordering::SeqCst);
    let ends = running.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(12)).await;
        ends.store(false, Ordering::SeqCst);
    });
    let runs = AtomicUsize::new(0);
    let done = between_turns(&turns, true, STEP, LIMIT, || {
        assert!(!turns.running(), "a run started under a turn");
        let n = runs.fetch_add(1, Ordering::SeqCst);
        async move { Ok(report(if n == 0 { "first" } else { "second" }, n == 0)) }
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 2);
    assert!(!done.deferred);
    assert!(done.failed, "a failure before the turn was forgotten");
    assert_eq!(done.changed, strings(&["first", "second"]));
    assert_eq!(done.changed_skills, strings(&["first", "second"]));

    // The turns never stop: nothing runs.
    let (running, turns) = turn();
    running.store(true, Ordering::SeqCst);
    let never = between_turns(&turns, true, STEP, LIMIT, || async {
        panic!("a run started under a turn")
    })
    .await;
    assert!(never.is_none());
    // Without a live copy nothing can change, so it runs at once.
    let offline = between_turns(&turns, false, STEP, LIMIT, || async {
        Ok(report("states", false))
    })
    .await;
    assert!(offline.unwrap().is_ok());

    // A turn at every look: it stops at the limit with what it did.
    let (_running, turns) = turn();
    let started = tokio::time::Instant::now();
    let done = between_turns(&turns, true, STEP, LIMIT, || async {
        Ok(report("again", true))
    })
    .await
    .unwrap()
    .unwrap();
    assert!(done.deferred);
    assert!(started.elapsed() <= LIMIT + STEP);

    // The rest of a run failing keeps what the first part did.
    let runs = AtomicUsize::new(0);
    let done = between_turns(&turns, true, STEP, LIMIT, || {
        let n = runs.fetch_add(1, Ordering::SeqCst);
        async move {
            match n {
                0 => Ok(report("first", true)),
                _ => Err(anyhow::anyhow!("held")),
            }
        }
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(done.changed, strings(&["first"]));
}

#[test]
fn only_the_installer_takes_the_lease() {
    // The lease has exactly four callers, all in install.rs; this module
    // must never take it (docs/extensions/skill-updates.md, "One owner").
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agents/skill_package");
    let mut callers = Vec::new();
    for entry in std::fs::read_dir(&here).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "tests.rs" {
            continue;
        }
        let text = std::fs::read_to_string(entry.path()).unwrap();
        let count = text.matches("lease::acquire(").count();
        if count > 0 {
            callers.push((name, count));
        }
    }
    callers.sort();
    // install_in, remove_in, delete_backups_in, and the start repair.
    assert_eq!(callers, vec![("install.rs".to_owned(), 4)]);
}

// ---------------------------------------------------------------------------
// Start repair and backup pools.
// ---------------------------------------------------------------------------

/// Every `.br-*` folder and intent file `id` has left behind.
fn leftovers(world: &World, id: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(&world.env.root)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .filter(|name| name.starts_with(".br-") && name.contains(id))
        .collect();
    names.extend(
        backup::intents(&world.env.backup_root(), id)
            .into_iter()
            .map(|(path, _)| path.display().to_string()),
    );
    names.sort();
    names
}

#[tokio::test]
async fn a_kill_between_the_two_renames_is_repaired_at_start() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let before = tree(&world.folder("demo"));

    // A swap killed after moving the old tree aside and before renaming the
    // staged tree in: the skill is only in `.br-replaced-*`, and the staging
    // folder is half written. An older leftover of an earlier crash is there
    // too.
    std::fs::rename(
        world.folder("demo"),
        world.env.root.join(".br-replaced-demo-0100"),
    )
    .unwrap();
    std::fs::create_dir_all(world.env.root.join(".br-replaced-demo-00ff")).unwrap();
    std::fs::write(
        world.env.root.join(".br-replaced-demo-00ff/SKILL.md"),
        "older\n",
    )
    .unwrap();
    std::fs::create_dir_all(world.env.root.join(".br-import-demo-0101")).unwrap();
    std::fs::write(
        world.env.root.join(".br-import-demo-0101/SKILL.md"),
        "half\n",
    )
    .unwrap();

    repair_at_start(&world.env);

    assert_eq!(
        tree(&world.folder("demo")),
        before,
        "the newest replaced tree came back whole"
    );
    assert!(receipt::read(&world.folder("demo")).valid().is_some());
    assert!(
        leftovers(&world, "demo").is_empty(),
        "{:?}",
        leftovers(&world, "demo")
    );

    // Negative control: a skill that is in place keeps its folder, and a
    // repair with nothing to do changes nothing.
    repair_at_start(&world.env);
    assert_eq!(tree(&world.folder("demo")), before);
}

#[tokio::test]
async fn an_intent_file_finishes_a_backup_move() {
    let world = World::new();
    let new = single("demo", "1.1.0", "new");
    world.install(
        "demo",
        &new,
        &row("demo", "1.1.0", &new, SkillReleaseKind::Skill),
    );
    let installed = tree(&world.folder("demo"));

    // A swap killed after the new tree was in place and before the old one,
    // still in `.br-replaced-*`, moved into the backup its intent names.
    let replaced = world.env.root.join(".br-replaced-demo-0200");
    std::fs::create_dir_all(&replaced).unwrap();
    std::fs::write(replaced.join("SKILL.md"), "the old release\n").unwrap();
    let backups = world.env.backup_root();
    let name = "demo/20261201T000000Z-update".to_owned();
    let meta = backup::BackupMeta {
        reason: BackupReason::Update,
        from: VersionDigest {
            version: Some("1.0.0".into()),
            sha256: None,
        },
        to: VersionDigest {
            version: Some("1.1.0".into()),
            sha256: None,
        },
        registry_id: Some("demo".into()),
        routine: true,
        time: "2026-12-01T00:00:00Z".into(),
    };
    backup::write_intent(
        &backups,
        "demo",
        &backup::Intent {
            replaced: ".br-replaced-demo-0200".into(),
            backup: name.clone(),
            meta: meta.clone(),
        },
    )
    .unwrap();

    repair_at_start(&world.env);

    let kept = backup::list(&backups, "demo");
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].name, name);
    assert_eq!(kept[0].meta, meta);
    let folder = backup::folder_of(&backups, &name).unwrap();
    assert_eq!(
        read(&folder.join(backup::TREE).join("SKILL.md")),
        "the old release\n"
    );
    assert_eq!(
        tree(&world.folder("demo")),
        installed,
        "the installed tree was left alone"
    );
    assert!(
        leftovers(&world, "demo").is_empty(),
        "{:?}",
        leftovers(&world, "demo")
    );
}

/// With the backup root on another file system a backup cannot be a rename:
/// the folder is copied into its backup and the copy checked before anything
/// moves, no intent file is written, and the copy can be restored.
#[tokio::test]
async fn a_backup_on_another_file_system_is_copied_and_checked_first() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let before = tree(&world.folder("demo"));
    let new = single("demo", "1.1.0", "new");
    let plan = baam::plan_release_bytes(
        "demo",
        &new,
        Some(&row("demo", "1.1.0", &new, SkillReleaseKind::Skill)),
        true,
        Door::Update,
    )
    .unwrap();
    let options = InstallOptions {
        expect: Expect::Receipt(FolderState::of(&world.folder("demo")).unwrap()),
        backup: Some(BackupReason::Update),
        contention: Contention::Skip,
        registry_hint: Some("demo".into()),
        turns: None,
    };

    backup::other_device::force(true);
    assert!(!backup::same_device(&world.env.root, &world.env.root));
    let installed = install::install_in(
        &world.env.seeded_root,
        Payload::Plan(&plan),
        &world.env.root,
        &options,
    );
    backup::other_device::force(false);
    installed.unwrap();

    assert!(read(&world.folder("demo").join("SKILL.md")).contains("new"));
    let kept = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].meta.reason, BackupReason::Update);
    assert!(kept[0].meta.routine);
    let folder = backup::folder_of(&world.env.backup_root(), &kept[0].name).unwrap();
    assert_eq!(tree(&folder.join(backup::TREE)), before);
    assert!(
        leftovers(&world, "demo").is_empty(),
        "{:?}",
        leftovers(&world, "demo")
    );

    world.engine().restore("demo", None).await.unwrap();
    assert_eq!(tree(&world.folder("demo")), before);
}

/// A complete backup folder of `id` with the given time and pool.
fn plant_backup(world: &World, id: &str, stamp: &str, routine: bool) -> String {
    let name = format!(
        "{id}/{stamp}-{}",
        if routine { "update" } else { "changed" }
    );
    let folder = backup::folder_of(&world.env.backup_root(), &name).unwrap();
    std::fs::create_dir_all(folder.join(backup::TREE)).unwrap();
    std::fs::write(
        folder.join(backup::TREE).join("SKILL.md"),
        format!("{stamp}\n"),
    )
    .unwrap();
    backup::write_meta(
        &folder,
        &backup::BackupMeta {
            reason: if routine {
                BackupReason::Update
            } else {
                BackupReason::Changed
            },
            from: VersionDigest::default(),
            to: VersionDigest::default(),
            registry_id: Some(id.to_owned()),
            routine,
            time: stamp.to_owned(),
        },
    )
    .unwrap();
    name
}

#[test]
fn routine_updates_never_push_out_a_persons_copy() {
    let world = World::new();
    let mine = plant_backup(&world, "demo", "20261101T000000Z", false);
    for day in 2..=6 {
        plant_backup(&world, "demo", &format!("2026110{day}T000000Z"), true);
    }
    let backups = world.env.backup_root();
    let deleted = backup::prune(&backups, "demo");
    assert_eq!(deleted.len(), 2, "{deleted:?}");
    assert!(
        !deleted.contains(&mine),
        "a routine update evicted the person's copy"
    );
    let names: Vec<String> = backup::list(&backups, "demo")
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(
        names,
        vec![
            "demo/20261106T000000Z-update".to_owned(),
            "demo/20261105T000000Z-update".to_owned(),
            "demo/20261104T000000Z-update".to_owned(),
            mine,
        ]
    );
}

#[test]
fn each_pool_keeps_its_newest_three() {
    let world = World::new();
    for day in 1..=5 {
        plant_backup(&world, "demo", &format!("2026110{day}T000000Z"), false);
    }
    let backups = world.env.backup_root();
    backup::prune(&backups, "demo");
    let left: Vec<String> = backup::list(&backups, "demo")
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(
        left,
        vec![
            "demo/20261105T000000Z-changed".to_owned(),
            "demo/20261104T000000Z-changed".to_owned(),
            "demo/20261103T000000Z-changed".to_owned(),
        ]
    );
    // Negative control: another skill's backups are never counted or pruned.
    plant_backup(&world, "other", "20261001T000000Z", false);
    backup::prune(&backups, "demo");
    assert_eq!(backup::list(&backups, "other").len(), 1);
}

#[test]
fn backup_names_are_relative_to_the_backup_root() {
    let root = Path::new("/backups");
    assert_eq!(
        backup::folder_of(root, "demo/20261201T000000Z-update").unwrap(),
        root.join("demo").join("20261201T000000Z-update")
    );
    for name in [
        "../demo",
        "demo/..",
        "demo/../x",
        "/etc/passwd",
        "demo/.intent-1.json",
        "demo",
        "demo/a/b",
        "demo/a b",
        "",
    ] {
        assert!(
            backup::folder_of(root, name).is_err(),
            "`{name}` was accepted"
        );
    }
}

#[test]
fn a_second_run_skips_while_the_run_lock_is_held() {
    let world = World::new();
    let held = acquire_run_lock(&world.env, None).unwrap();
    let error = acquire_run_lock(&world.env, None).unwrap_err();
    assert!(error.downcast_ref::<RunBusy>().is_some(), "{error:#}");
    // A person's run waits, and gets the lock once the first run lets go.
    let waiting = {
        let env = world.env.clone();
        std::thread::spawn(move || acquire_run_lock(&env, Some(std::time::Duration::from_secs(10))))
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    drop(held);
    assert!(
        waiting.join().unwrap().is_ok(),
        "the waiting run never got the lock"
    );
}

/// The next run gets the lock at once, even while a program started during the
/// last one still holds a copy of its file.
#[test]
fn a_finished_run_lets_go_of_the_lock_whoever_holds_a_copy_of_the_file() {
    let world = World::new();
    let held = acquire_run_lock(&world.env, None).unwrap();
    let copy = held.0.try_clone().unwrap();
    drop(held);
    let next = acquire_run_lock(&world.env, None);
    drop(copy);
    assert!(next.is_ok(), "{:#}", next.unwrap_err());
}

// ---------------------------------------------------------------------------
// Review round 1: a person's check, restores that stop part way, which
// folders are read, saved copies, and copies from before the marker.
// ---------------------------------------------------------------------------

/// A person's "Check now" waits for leases, and nothing more: an edited copy
/// is held exactly as a scheduled run holds it, whether it has a receipt and
/// was superseded, or has no receipt and states the release's own version.
/// Only the person's approval (`apply_waiting`) writes over it.
#[tokio::test]
async fn a_persons_check_never_overwrites_an_edited_copy() {
    let world = World::new();

    // A receipt-bearing skill the person edited, superseded in BAAM.
    let old = single("old-skill", "1.0.0", "old");
    world.install(
        "old-skill",
        &old,
        &row("old-skill", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    std::fs::write(world.folder("old-skill").join("mine.md"), "mine\n").unwrap();
    let replacement = single("new-skill", "1.0.0", "replacement");
    world.publish(
        row("new-skill", "1.0.0", &replacement, SkillReleaseKind::Skill),
        &replacement,
    );
    let stub = zip_of(&[(
        "old-skill/SKILL.md".to_owned(),
        stub_skill("old-skill", "new-skill"),
    )]);
    let mut superseded = row("old-skill", "9.0.0", &stub, SkillReleaseKind::Skill);
    superseded.status = SkillReleaseStatus::Superseded;
    superseded.replacement = Some(SkillReplacement::Catalog("new-skill".into()));
    world.publish(superseded, &stub);

    // A copy with no receipt that carries the marker at the release's own
    // version, with a file the release does not have.
    let current = single("demo", "1.1.0", "current");
    unpack_without_receipt(&world, "demo", &current);
    std::fs::write(world.folder("demo").join("mine.md"), "mine\n").unwrap();
    world.publish(
        row("demo", "1.1.0", &current, SkillReleaseKind::Skill),
        &current,
    );
    let (old_before, demo_before) = (
        tree(&world.folder("old-skill")),
        tree(&world.folder("demo")),
    );

    let report = world.run(RunMode::PERSON).await;
    let held = item(&report, "old-skill");
    assert_eq!(held.state, UpdateState::ChangedLocally);
    assert_eq!(held.action, Some(PersonAction::Switch));
    let held = item(&report, "demo");
    assert_eq!(held.state, UpdateState::ChangedLocally);
    assert_eq!(held.action, Some(PersonAction::Update));
    assert_eq!(tree(&world.folder("old-skill")), old_before);
    assert_eq!(tree(&world.folder("demo")), demo_before);
    assert!(!world.folder("new-skill").exists());
    assert!(matches!(
        receipt::read(&world.folder("demo")),
        ReceiptRead::Absent
    ));
    assert!(backup::ids(&world.env.backup_root()).is_empty());

    // The person's approval applies both, keeping their copies.
    let applied = world
        .engine()
        .apply_waiting(&world.load(MarketplaceCatalogSource::Live), &[])
        .await
        .unwrap();
    assert!(applied.changed.contains(&"old-skill".to_owned()));
    assert!(applied.changed.contains(&"demo".to_owned()));
    let kept = backup::list(&world.env.backup_root(), "old-skill");
    assert_eq!(kept[0].meta.reason, BackupReason::Changed);
    let kept = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(kept[0].meta.reason, BackupReason::Changed);
    assert!(!world.folder("demo").join("mine.md").exists());
    assert!(receipt::read(&world.folder("demo")).valid().is_some());
}

/// A restore that stops after staging (a killed process) leaves the backup
/// whole: the start repair deletes the staging, and the backup still restores.
#[tokio::test]
async fn a_restore_that_stops_part_way_keeps_the_backup() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    world.run(RunMode::SCHEDULED).await;
    let name = backup::list(&world.env.backup_root(), "demo")[0]
        .name
        .clone();

    install::fail_point::arm(install::fail_point::AFTER_RESTORE_STAGED);
    install::install_in(
        &world.env.seeded_root,
        Payload::Backup(name.clone()),
        &world.env.root,
        &InstallOptions::person(),
    )
    .unwrap_err();
    assert!(leftovers(&world, "demo")
        .iter()
        .any(|n| n.starts_with(".br-import-demo-")));
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("new"));

    install::repair_leftovers(&world.env.root);
    assert!(leftovers(&world, "demo").is_empty());
    let backups = backup::list(&world.env.backup_root(), "demo");
    assert!(
        backups.iter().any(|b| b.name == name),
        "the backup was lost"
    );
    let folder = backup::folder_of(&world.env.backup_root(), &name).unwrap();
    assert!(read(&folder.join(backup::TREE).join("SKILL.md")).contains("old"));

    world.engine().restore("demo", Some(&name)).await.unwrap();
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
}

/// The run never opens a folder without a receipt unless BAAM publishes a
/// skill of its name. Receipt-bearing folders are always read.
#[test]
fn only_folders_named_like_a_published_skill_are_read() {
    let world = World::new();
    for id in ["mine", "demo"] {
        let folder = world.folder(id);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("SKILL.md"), format!("---\nname: {id}\n---\n")).unwrap();
    }
    let old = single("kept", "1.0.0", "old");
    world.install(
        "kept",
        &old,
        &row("kept", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let published: BTreeSet<String> = ["demo".to_owned()].into_iter().collect();
    let names: Vec<String> = survey(&world.env.root, &published, None)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, vec!["demo".to_owned(), "kept".to_owned()]);
}

/// Removing a skill deletes its routine copies with it (unedited releases an
/// update replaced, which BAAM can serve again), and the skill's folder in the
/// backup root once nothing is left in it.
#[tokio::test]
async fn removing_a_skill_deletes_its_routine_copies() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    world.run(RunMode::SCHEDULED).await;
    let backups = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(backups.len(), 1);
    assert!(backups[0].meta.routine);

    install::remove_in(&world.env.seeded_root, "demo", &world.env.root, None).unwrap();
    assert!(!world.folder("demo").exists());
    assert!(backup::list(&world.env.backup_root(), "demo").is_empty());
    assert!(!backup::ids(&world.env.backup_root()).contains(&"demo".to_owned()));
    assert!(!world.env.backup_root().join("demo").exists());
}

/// The negative control: removing a skill never deletes a copy of the
/// person's own edits. Only the routine copy goes; the person's copy stays,
/// listed under the removed skill's copies, and can be restored or deleted.
#[tokio::test]
async fn removing_a_skill_keeps_the_copies_of_a_persons_edits() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    std::fs::write(
        world.folder("demo").join("references/notes.md"),
        "my notes\n",
    )
    .unwrap();
    // The person approves an update over their edit (their own copy), and a
    // later update on the schedule keeps a routine one.
    let v2 = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &v2, SkillReleaseKind::Skill), &v2);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::ChangedLocally);
    world
        .engine()
        .apply_waiting(
            &world.load(MarketplaceCatalogSource::Live),
            &strings(&["demo"]),
        )
        .await
        .unwrap();
    let v3 = single("demo", "1.2.0", "newer");
    world.publish(row("demo", "1.2.0", &v3, SkillReleaseKind::Skill), &v3);
    world.run(RunMode::SCHEDULED).await;
    let before = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(before.len(), 2);
    let edited = before
        .iter()
        .find(|b| !b.meta.routine)
        .expect("the person's copy")
        .clone();
    assert_eq!(edited.meta.reason, BackupReason::Changed);

    install::remove_in(&world.env.seeded_root, "demo", &world.env.root, None).unwrap();
    assert!(!world.folder("demo").exists());
    let left = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(
        left.iter().map(|b| b.name.clone()).collect::<Vec<_>>(),
        vec![edited.name.clone()],
        "removal deleted a copy of the person's edits, or kept a routine one"
    );
    let listed = overview(&world.env);
    let leftover = listed
        .items
        .iter()
        .find(|s| s.item.install_id == "demo")
        .expect("a removed skill's kept copies are listed");
    assert_eq!(leftover.backups.len(), 1);
    assert!(!leftover.backups[0].meta.routine);

    // Restore brings the person's edited copy back.
    world
        .engine()
        .restore("demo", Some(&edited.name))
        .await
        .unwrap();
    assert_eq!(
        read(&world.folder("demo").join("references/notes.md")),
        "my notes\n"
    );
}

/// Removal deletes only the copies it knows are routine. A copy whose
/// `backup.json` is damaged, or from a build that wrote other fields, may hold
/// the person's edits, so it stays on disk, whole; and the skill's folder in
/// the backup root goes only once it is empty.
#[tokio::test]
async fn removing_a_skill_keeps_a_copy_whose_metadata_cannot_be_read() {
    let world = World::new();
    let backups = world.env.backup_root();
    for (i, damage) in [
        Some("{\"reason\": \"chan"),
        Some("{\"reason\": \"changed\"}"),
        Some(""),
        None,
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("demo-{i}");
        let bytes = single(&id, "1.0.0", "installed");
        world.install(
            &id,
            &bytes,
            &row(&id, "1.0.0", &bytes, SkillReleaseKind::Skill),
        );
        let routine = plant_backup(&world, &id, "20261102T000000Z", true);
        let mine = plant_backup(&world, &id, "20261101T000000Z", false);
        let mine = backup::folder_of(&backups, &mine).unwrap();
        match damage {
            Some(text) => std::fs::write(mine.join("backup.json"), text).unwrap(),
            None => std::fs::remove_file(mine.join("backup.json")).unwrap(),
        }
        assert_eq!(
            backup::list(&backups, &id).len(),
            1,
            "the copy under test is still readable"
        );

        install::remove_in(&world.env.seeded_root, &id, &world.env.root, None).unwrap();
        assert!(!world.folder(&id).exists());
        assert!(
            !backup::folder_of(&backups, &routine).unwrap().exists(),
            "the routine copy outlived its skill"
        );
        assert_eq!(
            read(&mine.join(backup::TREE).join("SKILL.md")),
            "20261101T000000Z\n",
            "removal deleted a copy it could not read ({damage:?})"
        );
    }
}

/// Saved copies can be deleted one at a time or all at once, including the
/// ones a skill removed before this change left behind, which the overview
/// lists so they can be found.
#[tokio::test]
async fn saved_copies_can_be_deleted_one_or_all() {
    let world = World::new();
    let first = plant_backup(&world, "gone", "20261101T000000Z", false);
    plant_backup(&world, "gone", "20261102T000000Z", true);
    let listed = overview(&world.env);
    let orphan = listed
        .items
        .iter()
        .find(|s| s.item.install_id == "gone")
        .expect("a removed skill's copies are listed");
    assert_eq!(orphan.backups.len(), 2);

    let engine = world.engine();
    let deleted = engine.delete_backups("gone", Some(&first)).await.unwrap();
    assert_eq!(deleted, vec![first.clone()]);
    assert_eq!(backup::list(&world.env.backup_root(), "gone").len(), 1);
    assert!(engine.delete_backups("gone", Some(&first)).await.is_err());
    assert!(engine
        .delete_backups(
            "other",
            Some(&format!("gone/{}", "20261102T000000Z-update"))
        )
        .await
        .is_err());

    engine.delete_backups("gone", None).await.unwrap();
    assert!(backup::list(&world.env.backup_root(), "gone").is_empty());
    assert!(overview(&world.env)
        .items
        .iter()
        .all(|s| s.item.install_id != "gone"));
    assert!(engine.delete_backups("gone", None).await.is_err());
}

/// An unmarked folder is not a dead end: when its whole tree is a BAAM
/// release from before the marker, it is updated like any older BAAM copy.
/// One changed byte makes it not tracked, and it is left alone.
#[tokio::test]
async fn a_copy_from_before_the_marker_is_found_by_its_whole_tree() {
    let mut world = World::new();
    let unmarked = |body: &str| -> Vec<u8> {
        zip_of(&[
            (
                "demo/SKILL.md".to_owned(),
                format!("---\nname: demo\ndescription: A test skill.\n---\n\n# demo\n\n{body}\n"),
            ),
            ("demo/references/notes.md".to_owned(), "notes\n".to_owned()),
        ])
    };
    unpack_without_receipt(&world, "demo", &unmarked("legacy"));
    let legacy_tree = receipt::tree_digest(&tree(&world.folder("demo")));
    world.env.legacy = baam::LegacyTrees::from_json(&format!(
        "{{\"format\":1,\"trees\":{{\"demo\":[\"{legacy_tree}\"]}}}}"
    ))
    .unwrap();
    let new = single("demo", "1.0.0", "new");
    world.publish(row("demo", "1.0.0", &new, SkillReleaseKind::Skill), &new);

    let report = world.run(RunMode::SCHEDULED).await;
    let adopted = item(&report, "demo");
    assert_eq!(adopted.state, UpdateState::AdoptedUpdated);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("new"));
    let receipt = receipt::read(&world.folder("demo")).valid().unwrap();
    assert_eq!(receipt.door, Door::Adopted);
    let kept = backup::list(&world.env.backup_root(), "demo");
    assert_eq!(kept[0].meta.reason, BackupReason::Adopted);
    let line = &history(&world.env, Some("demo"))[0];
    assert_eq!(line.result, HistoryResult::AdoptedUpdated);
    assert_eq!(line.from.version, None);

    // The same folder with one byte changed: no evidence, never touched.
    let world = {
        let mut other = World::new();
        other.env.legacy = world.env.legacy.clone();
        other
    };
    unpack_without_receipt(&world, "demo", &unmarked("legacy"));
    std::fs::write(world.folder("demo").join("references/notes.md"), "Notes\n").unwrap();
    world.publish(row("demo", "1.0.0", &new, SkillReleaseKind::Skill), &new);
    let before = tree(&world.folder("demo"));
    let report = world.run(RunMode::PERSON).await;
    assert_eq!(item(&report, "demo").state, UpdateState::NotTracked);
    assert_eq!(tree(&world.folder("demo")), before);
    assert_eq!(world.asked(), 0);
}

// ---------------------------------------------------------------------------
// A person acting while a run is going.
// ---------------------------------------------------------------------------

/// Do what a person does from a window while a run is going: the stop, resume
/// and restore doors take a folder's lease, never the run lock, so they land
/// in the middle of a run. On a thread of its own, as another request would.
fn meanwhile(env: UpdateEnv, act: impl FnOnce(Engine<'_>) + Send + 'static) {
    std::thread::spawn(move || {
        let fetcher = Fetcher {
            files: Mutex::new(BTreeMap::new()),
            asked: Mutex::new(Vec::new()),
            on_fetch: Mutex::new(BTreeMap::new()),
        };
        act(Engine {
            env,
            fetcher: &fetcher,
            sessions: None,
            turns: None,
        });
    })
    .join()
    .unwrap();
}

fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn row_in_state(world: &World, id: &str) -> SkillUpdateItem {
    read_state(&world.env)
        .items
        .get(id)
        .and_then(|r| r.item.clone())
        .unwrap_or_else(|| panic!("no row for {id}"))
}

/// A run decides each row from the survey it made at the start. A person who
/// stops, resumes or restores a skill before the run writes its rows keeps
/// what they did, in `state.json` and in the run's report, whether the run
/// reached that skill before or after they acted.
#[tokio::test]
async fn what_a_person_does_while_a_run_is_going_stands_after_it() {
    let world = World::new();
    for id in ["a-stop", "b-resume", "c-restore", "m-due", "z-stop"] {
        let bytes = single(id, "1.0.0", "old");
        let release = row(id, "1.0.0", &bytes, SkillReleaseKind::Skill);
        world.install(id, &bytes, &release);
        world.publish(release, &bytes);
    }
    // c-restore is updated once, so it has a copy to restore.
    let newer = single("c-restore", "1.1.0", "new");
    world.publish(
        row("c-restore", "1.1.0", &newer, SkillReleaseKind::Skill),
        &newer,
    );
    world.run(RunMode::SCHEDULED).await;
    assert_eq!(
        row_in_state(&world, "c-restore")
            .installed_version
            .as_deref(),
        Some("1.1.0")
    );
    world
        .engine()
        .set_updates("b-resume", UpdatesMode::Off, false)
        .await
        .unwrap();
    for id in ["b-resume", "m-due"] {
        let bytes = single(id, "1.1.0", "new");
        world.publish(row(id, "1.1.0", &bytes, SkillReleaseKind::Skill), &bytes);
    }

    // The run reaches m-due's download after it has decided a-stop, b-resume
    // and c-restore, and before z-stop.
    let env = world.env.clone();
    world.on_fetch("m-due", move || {
        meanwhile(env, |engine| {
            block_on(async {
                engine
                    .set_updates("a-stop", UpdatesMode::Off, false)
                    .await
                    .unwrap();
                engine
                    .set_updates("b-resume", UpdatesMode::Auto, false)
                    .await
                    .unwrap();
                engine.restore("c-restore", None).await.unwrap();
                engine
                    .set_updates("z-stop", UpdatesMode::Off, false)
                    .await
                    .unwrap();
            })
        })
    });
    let report = world.run(RunMode::SCHEDULED).await;

    for id in ["a-stop", "z-stop"] {
        for row in [row_in_state(&world, id), item(&report, id).clone()] {
            assert_eq!(row.state, UpdateState::Stopped, "{id}: {row:?}");
            assert_eq!(row.updates, Some(UpdatesMode::Off), "{id}: {row:?}");
        }
    }
    for row in [
        row_in_state(&world, "b-resume"),
        item(&report, "b-resume").clone(),
    ] {
        assert_eq!(row.updates, Some(UpdatesMode::Auto), "{row:?}");
        // Not Stopped beside automatic updates: the run decided it Stopped before the
        // person resumed, and 1.1.0 is listed, so the row says a release is waiting.
        assert_eq!(row.state, UpdateState::UpdateListed, "{row:?}");
    }
    for row in [
        row_in_state(&world, "c-restore"),
        item(&report, "c-restore").clone(),
    ] {
        assert_eq!(row.state, UpdateState::Stopped, "{row:?}");
        assert_eq!(row.updates, Some(UpdatesMode::Off), "{row:?}");
        assert_eq!(row.installed_version.as_deref(), Some("1.0.0"), "{row:?}");
    }
    assert!(read(&world.folder("c-restore").join("SKILL.md")).contains("old"));
    // The run's own work is kept.
    assert_eq!(row_in_state(&world, "m-due").state, UpdateState::Updated);
    assert!(read(&world.folder("m-due").join("SKILL.md")).contains("new"));
    // And the next run agrees with the receipts.
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "a-stop").state, UpdateState::Stopped);
    assert_eq!(item(&report, "b-resume").state, UpdateState::Updated);
}

/// A resumed skill's row no longer says Stopped, with no run after the resume (the agent
/// tool's resume runs none, and the route's check can fail offline). Until the next run it
/// says what the row's last run saw: the installed copy is the published one, or another
/// release is listed.
#[tokio::test]
async fn a_resumed_skill_does_not_read_stopped_before_the_next_run() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    let release = row("demo", "1.0.0", &old, SkillReleaseKind::Skill);
    world.install("demo", &old, &release);
    world.publish(release, &old);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::UpToDate);

    let engine = world.engine();
    engine
        .set_updates("demo", UpdatesMode::Off, false)
        .await
        .unwrap();
    world.run(RunMode::SCHEDULED).await;
    assert_eq!(row_in_state(&world, "demo").state, UpdateState::Stopped);
    engine
        .set_updates("demo", UpdatesMode::Auto, false)
        .await
        .unwrap();
    let resumed = row_in_state(&world, "demo");
    assert_eq!(resumed.updates, Some(UpdatesMode::Auto), "{resumed:?}");
    assert_eq!(resumed.state, UpdateState::UpToDate, "{resumed:?}");

    // Stopped while a newer release was listed: resumed, it says that release waits.
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    engine
        .set_updates("demo", UpdatesMode::Off, false)
        .await
        .unwrap();
    world.run(RunMode::SCHEDULED).await;
    assert_eq!(row_in_state(&world, "demo").state, UpdateState::Stopped);
    engine
        .set_updates("demo", UpdatesMode::Auto, false)
        .await
        .unwrap();
    let resumed = row_in_state(&world, "demo");
    assert_eq!(resumed.state, UpdateState::UpdateListed, "{resumed:?}");
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    // The next run brings it current.
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Updated);
}

/// A person who stops a skill while its update downloads stopped it: the run
/// finds the receipt changed, and says the skill is stopped, not that the
/// person changed their copy. No notice, and no held line in the history.
#[tokio::test]
async fn a_skill_stopped_while_its_update_downloads_is_stopped_not_held() {
    let world = World::new();
    let old = single("demo", "1.0.0", "old");
    world.install(
        "demo",
        &old,
        &row("demo", "1.0.0", &old, SkillReleaseKind::Skill),
    );
    let new = single("demo", "1.1.0", "new");
    world.publish(row("demo", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    let env = world.env.clone();
    world.on_fetch("demo", move || {
        meanwhile(env, |engine| {
            block_on(engine.set_updates("demo", UpdatesMode::Off, false)).unwrap()
        })
    });

    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "demo").state, UpdateState::Stopped);
    assert_eq!(row_in_state(&world, "demo").state, UpdateState::Stopped);
    assert!(read(&world.folder("demo").join("SKILL.md")).contains("old"));
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    assert!(read_state(&world.env).notices.is_empty());
    let results: Vec<HistoryResult> = history(&world.env, Some("demo"))
        .into_iter()
        .map(|l| l.result)
        .collect();
    assert_eq!(results, vec![HistoryResult::Stopped]);
}

/// Approving one skill writes that skill's row, and leaves every other row as
/// it is now: a skill the person stopped while the approval ran stays stopped.
#[tokio::test]
async fn approving_one_skill_leaves_the_rows_of_the_others_alone() {
    let world = World::new();
    for id in ["held", "other"] {
        let bytes = single(id, "1.0.0", "old");
        world.install(
            id,
            &bytes,
            &row(id, "1.0.0", &bytes, SkillReleaseKind::Skill),
        );
    }
    let other = single("other", "1.0.0", "old");
    world.publish(
        row("other", "1.0.0", &other, SkillReleaseKind::Skill),
        &other,
    );
    std::fs::write(world.folder("held").join("mine.md"), "mine\n").unwrap();
    let new = single("held", "1.1.0", "new");
    world.publish(row("held", "1.1.0", &new, SkillReleaseKind::Skill), &new);
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "held").state, UpdateState::ChangedLocally);
    assert_eq!(item(&report, "other").state, UpdateState::UpToDate);

    let env = world.env.clone();
    world.on_fetch("held", move || {
        meanwhile(env, |engine| {
            block_on(engine.set_updates("other", UpdatesMode::Off, false)).unwrap()
        })
    });
    let report = world
        .engine()
        .apply_waiting(
            &world.load(MarketplaceCatalogSource::Live),
            &["held".to_owned()],
        )
        .await
        .unwrap();
    assert_eq!(item(&report, "held").state, UpdateState::Updated);
    assert_eq!(row_in_state(&world, "held").state, UpdateState::Updated);
    let other = row_in_state(&world, "other");
    assert_eq!(other.state, UpdateState::Stopped, "{other:?}");
    assert_eq!(other.updates, Some(UpdatesMode::Off));
}

/// `state.json`'s lock is let go when its guard drops, as the run lock is,
/// whoever holds a copy of the file and whether or not the closure returns.
#[test]
fn the_state_lock_is_let_go_whatever_happens_inside() {
    let world = World::new();
    let lock_path = world.env.state_dir.join("state.json.lock");
    let held = lock_state(&world.env).unwrap();
    let copy = held.0.try_clone().unwrap();
    drop(held);
    let other = std::fs::File::open(&lock_path).unwrap();
    let free = fs2::FileExt::try_lock_exclusive(&other);
    drop(copy);
    assert!(free.is_ok(), "{:?}", free.unwrap_err());
    fs2::FileExt::unlock(&other).unwrap();

    let env = world.env.clone();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _ = with_state(&env, |_| panic!("a closure that fails"));
    }));
    assert!(panicked.is_err());
    let again = std::fs::File::open(&lock_path).unwrap();
    assert!(fs2::FileExt::try_lock_exclusive(&again).is_ok());
}

// ---------------------------------------------------------------------------
// A check that only looks.
// ---------------------------------------------------------------------------

/// A check that only looks (`biorouter skill update --check`, a run deferred
/// for a turn, a copy that is not live) says what a run that acts would say
/// about a copy the person changed: it is held, for an update or a switch.
/// Nothing is downloaded or changed, and the history line and the notice are
/// left to the run that holds it, which says them once.
#[tokio::test]
async fn a_check_that_only_looks_says_a_changed_copy_is_held() {
    let world = World::new();
    for id in ["edited", "plain", "moved"] {
        let bytes = single(id, "1.0.0", "old");
        world.install(
            id,
            &bytes,
            &row(id, "1.0.0", &bytes, SkillReleaseKind::Skill),
        );
    }
    for id in ["edited", "plain"] {
        let bytes = single(id, "1.1.0", "new");
        world.publish(row(id, "1.1.0", &bytes, SkillReleaseKind::Skill), &bytes);
    }
    publish_switch(&world, "moved", "moved-on");
    for id in ["edited", "moved"] {
        std::fs::write(world.folder(id).join("mine.md"), "mine\n").unwrap();
    }
    let before: Vec<_> = ["edited", "plain", "moved"]
        .iter()
        .map(|id| tree(&world.folder(id)))
        .collect();

    for report in [
        world.run(RunMode::DISPLAY).await,
        world
            .engine()
            .run(
                &world.load(MarketplaceCatalogSource::LastGood),
                RunMode::SCHEDULED,
            )
            .await
            .unwrap(),
    ] {
        let edited = item(&report, "edited");
        assert_eq!(edited.state, UpdateState::ChangedLocally);
        assert_eq!(edited.action, Some(PersonAction::Update));
        assert!(
            edited
                .reason
                .as_deref()
                .is_some_and(|r| r.contains("You changed your copy")),
            "{edited:?}"
        );
        let moved = item(&report, "moved");
        assert_eq!(moved.state, UpdateState::ChangedLocally);
        assert_eq!(moved.action, Some(PersonAction::Switch));
        assert_eq!(item(&report, "plain").state, UpdateState::UpdateListed);
        assert!(report.notices.is_empty(), "{:?}", report.notices);
    }
    let after: Vec<_> = ["edited", "plain", "moved"]
        .iter()
        .map(|id| tree(&world.folder(id)))
        .collect();
    assert_eq!(after, before);
    assert!(!world.folder("moved-on").exists());
    assert_eq!(world.asked(), 0);
    assert!(history(&world.env, None).is_empty());
    assert!(read_state(&world.env).notices.is_empty());

    // The run that acts holds both and says so once each.
    let report = world.run(RunMode::SCHEDULED).await;
    assert_eq!(item(&report, "edited").state, UpdateState::ChangedLocally);
    assert_eq!(item(&report, "moved").state, UpdateState::ChangedLocally);
    assert_eq!(report.notices.len(), 2, "{:?}", report.notices);
    assert_eq!(history(&world.env, Some("edited")).len(), 1);
    // A check after it keeps the notice waiting rather than dropping it.
    world.run(RunMode::DISPLAY).await;
    assert_eq!(read_state(&world.env).notices.len(), 2);
}
