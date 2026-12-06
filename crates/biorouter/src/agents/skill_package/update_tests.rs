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
        let options =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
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
        }
    }

    /// [`Self::engine`] with the session store the switch pins choices into.
    fn engine_with<'a>(&'a self, sessions: &'a crate::session::SessionManager) -> Engine<'a> {
        Engine {
            env: self.env.clone(),
            fetcher: &self.fetcher,
            sessions: Some(sessions),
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
    let names: Vec<String> = survey(&world.env.root, &published)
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
