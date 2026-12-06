//! Planning a BAAM release: the pinned address, the digest, and the marker
//! that counts as evidence a folder came from BAAM.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Mutex;

use tempfile::TempDir;

use super::*;
use crate::marketplace_declarations::SkillReleaseStatus;

const CURATOR: &str = "Curated and organized by Wanjun Gu, Baranzini Lab, UCSF.";

fn marked_skill(name: &str, version: &str) -> String {
    format!(
        "---\nname: {name}\ndescription: A test skill.\nmetadata:\n  version: \"{version}\"\n  origin: \"in-house\"\n  curated_by: \"{CURATOR}\"\n---\n\n# {name}\n"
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

fn single_release(id: &str, version: &str) -> Vec<u8> {
    zip_of(&[
        (format!("{id}/SKILL.md"), marked_skill(id, version)),
        (
            format!("{id}/references/notes.md"),
            format!("notes {version}\n"),
        ),
    ])
}

fn row(id: &str, version: &str, bytes: &[u8], kind: SkillReleaseKind) -> SkillRelease {
    SkillRelease {
        id: id.to_owned(),
        version: semver::Version::parse(version).unwrap(),
        sha256: super::super::receipt::sha256_hex(bytes),
        kind,
        status: SkillReleaseStatus::Active,
        replacement: None,
        components: Vec::new(),
    }
}

struct Fetcher {
    files: BTreeMap<String, Vec<u8>>,
    asked: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl AssetFetcher for Fetcher {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        self.asked.lock().unwrap().push(url.to_owned());
        self.files
            .get(url)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("offline"))
    }
}

#[test]
fn a_release_whose_digest_matches_plans_with_its_declared_version() {
    let bytes = single_release("demo", "1.2.0");
    let release = row("demo", "1.2.0", &bytes, SkillReleaseKind::Skill);
    let plan = plan_release_bytes("demo", &bytes, Some(&release), true, Door::Update).unwrap();
    let origin = plan.baam.clone().unwrap();
    assert_eq!(origin.registry_id, "demo");
    assert_eq!(origin.shape, ReceiptShape::Single);
    assert_eq!(
        origin.archive_sha256.as_deref(),
        Some(release.sha256.as_str())
    );
    assert_eq!(origin.declared_version.as_deref(), Some("1.2.0"));
    assert_eq!(
        plan.source.url.as_deref(),
        Some(skill_release_address("demo").as_str())
    );
}

#[test]
fn a_digest_mismatch_is_refused_when_required_and_unverified_otherwise() {
    let bytes = single_release("demo", "1.2.0");
    let mut release = row("demo", "1.2.0", &bytes, SkillReleaseKind::Skill);
    release.sha256 = "0".repeat(64);
    let error = plan_release_bytes("demo", &bytes, Some(&release), true, Door::Update).unwrap_err();
    assert!(
        error.downcast_ref::<DigestMismatch>().is_some(),
        "{error:#}"
    );

    let plan = plan_release_bytes("demo", &bytes, Some(&release), false, Door::Settings).unwrap();
    let origin = plan.baam.unwrap();
    assert_eq!(
        origin.declared_version, None,
        "an unverified plan declares no version"
    );
    assert_eq!(
        origin.archive_sha256.as_deref(),
        Some(super::super::receipt::sha256_hex(&bytes).as_str())
    );
}

#[test]
fn a_release_that_plans_under_another_name_is_refused() {
    let bytes = single_release("other", "1.0.0");
    let error = plan_release_bytes("demo", &bytes, None, false, Door::Settings).unwrap_err();
    assert!(error.to_string().contains("plans as"), "{error:#}");
}

#[tokio::test]
async fn a_registry_row_at_any_other_address_is_refused_before_anything_is_fetched() {
    let bytes = single_release("demo", "1.2.0");
    let fetcher = Fetcher {
        files: BTreeMap::from([("https://example.com/demo.zip".to_owned(), bytes.clone())]),
        asked: Mutex::new(Vec::new()),
    };
    let declarations = Declarations::default();
    let error = plan_for_registry_row(
        "demo",
        "https://example.com/demo.zip",
        &fetcher,
        &declarations,
        Door::Settings,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("release address"), "{error:#}");
    assert!(
        fetcher.asked.lock().unwrap().is_empty(),
        "a poisoned address was fetched"
    );

    let pinned = Fetcher {
        files: BTreeMap::from([(skill_release_address("demo"), bytes.clone())]),
        asked: Mutex::new(Vec::new()),
    };
    let mut declarations = Declarations::default();
    declarations.skills.insert(
        "demo".into(),
        row("demo", "1.2.0", &bytes, SkillReleaseKind::Skill),
    );
    let plan = plan_for_registry_row(
        "demo",
        &skill_release_address("demo"),
        &pinned,
        &declarations,
        Door::Settings,
    )
    .await
    .unwrap();
    assert_eq!(
        plan.baam.unwrap().declared_version.as_deref(),
        Some("1.2.0")
    );
}

#[test]
fn recognition_by_digest_needs_the_published_digest_and_kind() {
    let bytes = single_release("demo", "1.2.0");
    let mut declarations = Declarations::default();
    declarations.skills.insert(
        "demo".into(),
        row("demo", "1.2.0", &bytes, SkillReleaseKind::Skill),
    );
    let digest = super::super::receipt::sha256_hex(&bytes);
    let mut plan = plan_release_bytes("demo", &bytes, None, false, Door::Cli).unwrap();
    plan.baam = None;

    let mut other = plan.clone();
    assert!(!recognise_by_digest(
        &mut other,
        &"1".repeat(64),
        &declarations,
        Door::Cli
    ));
    assert!(other.baam.is_none());

    declarations.skills.get_mut("demo").unwrap().kind = SkillReleaseKind::Bundle;
    let mut wrong_kind = plan.clone();
    assert!(!recognise_by_digest(
        &mut wrong_kind,
        &digest,
        &declarations,
        Door::Cli
    ));
    declarations.skills.get_mut("demo").unwrap().kind = SkillReleaseKind::Skill;

    assert!(recognise_by_digest(
        &mut plan,
        &digest,
        &declarations,
        Door::Cli
    ));
    assert_eq!(plan.baam.unwrap().door, Door::Cli);
}

#[test]
fn the_marker_needs_every_skill_to_agree_and_a_generated_provenance() {
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("demo");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("SKILL.md"), marked_skill("demo", "1.0.0")).unwrap();
    let (version, names) = folder_marker(&folder, SkillReleaseKind::Skill).unwrap();
    assert_eq!(version, semver::Version::new(1, 0, 0));
    assert_eq!(names, vec!["demo".to_owned()]);

    std::fs::write(folder.join("PROVENANCE.md"), "# My notes\n").unwrap();
    assert!(folder_marker(&folder, SkillReleaseKind::Skill).is_none());
    std::fs::write(
        folder.join("PROVENANCE.md"),
        format!("{PROVENANCE_HEADING}demo\n\n{PROVENANCE_GENERATED}\n"),
    )
    .unwrap();
    assert!(folder_marker(&folder, SkillReleaseKind::Skill).is_some());

    // A person's own skill: no marker.
    std::fs::write(
        folder.join("SKILL.md"),
        "---\nname: demo\ndescription: mine\n---\n",
    )
    .unwrap();
    assert!(folder_marker(&folder, SkillReleaseKind::Skill).is_none());

    // A bundle whose components disagree on the version.
    let bundle = temp.path().join("pack");
    for (name, version) in [("alpha", "1.0.0"), ("beta", "1.1.0")] {
        std::fs::create_dir_all(bundle.join(name)).unwrap();
        std::fs::write(
            bundle.join(name).join("SKILL.md"),
            marked_skill(name, version),
        )
        .unwrap();
    }
    std::fs::write(
        bundle.join(PACKAGE_RECORD_FILE),
        r#"{"id":"pack","components":[{"name":"alpha","directory":"alpha"},{"name":"beta","directory":"beta"}]}"#,
    )
    .unwrap();
    assert!(folder_marker(&bundle, SkillReleaseKind::Bundle).is_none());
    std::fs::write(bundle.join("beta/SKILL.md"), marked_skill("beta", "1.0.0")).unwrap();
    let (_, names) = folder_marker(&bundle, SkillReleaseKind::Bundle).unwrap();
    assert_eq!(names, vec!["alpha".to_owned(), "beta".to_owned()]);
    assert_eq!(recorded_id(&bundle).as_deref(), Some("pack"));
}

/// An archive can never carry its own receipt: a file named like one, in any
/// spelling and at any depth, is dropped from the plan, and the install then
/// writes Biorouter's own. A bundle's components are held to the same rule.
#[test]
fn an_archive_cannot_carry_its_own_receipt_at_any_depth_or_shape() {
    let planted = r#"{"format":1,"registryId":"demo","updates":"auto"}"#;
    let single = zip_of(&[
        ("demo/SKILL.md".to_owned(), marked_skill("demo", "1.0.0")),
        (
            "demo/.biorouter-receipt.json".to_owned(),
            planted.to_owned(),
        ),
        (
            "demo/references/.Biorouter-Receipt.json".to_owned(),
            planted.to_owned(),
        ),
        (
            "demo/scripts/.BIOROUTER-RECEIPT.JSON".to_owned(),
            planted.to_owned(),
        ),
        ("demo/references/notes.md".to_owned(), "notes\n".to_owned()),
    ]);
    let release = row("demo", "1.0.0", &single, SkillReleaseKind::Skill);
    let plan = plan_release_bytes("demo", &single, Some(&release), true, Door::Settings).unwrap();
    let names: Vec<&str> = plan.files.iter().map(|(name, _)| name.as_str()).collect();
    assert!(
        !names
            .iter()
            .any(|n| super::super::receipt::path_is_receipt(n)),
        "a planted receipt reached the plan: {names:?}"
    );
    assert!(
        names.iter().any(|n| n.ends_with("references/notes.md")),
        "{names:?}"
    );

    let bundle = zip_of(&[
        (
            "pack/alpha/SKILL.md".to_owned(),
            marked_skill("alpha", "1.0.0"),
        ),
        (
            "pack/alpha/.biorouter-receipt.json".to_owned(),
            planted.to_owned(),
        ),
        (
            "pack/beta/SKILL.md".to_owned(),
            marked_skill("beta", "1.0.0"),
        ),
        (
            "pack/.Biorouter-receipt.json".to_owned(),
            planted.to_owned(),
        ),
    ]);
    let release = row("pack", "1.0.0", &bundle, SkillReleaseKind::Bundle);
    let plan = plan_release_bytes("pack", &bundle, Some(&release), true, Door::Settings).unwrap();
    let plan = if plan.kind == ImportKind::Bundle {
        plan.as_bundle()
    } else {
        plan
    };
    assert!(
        !plan
            .files
            .iter()
            .any(|(name, _)| super::super::receipt::path_is_receipt(name)),
        "a planted receipt reached the bundle plan: {:?}",
        plan.files.iter().map(|(n, _)| n).collect::<Vec<_>>()
    );
    for part in plan
        .clone()
        .into_individual(&["alpha".to_owned(), "beta".to_owned()])
    {
        assert!(
            !part
                .files
                .iter()
                .any(|(name, _)| super::super::receipt::path_is_receipt(name)),
            "a planted receipt reached a component plan"
        );
    }
}

/// The table of pre-marker trees is compiled in, parses, and names only
/// registry ids with SHA-256 digests. A table that failed to parse would
/// silently adopt nothing (`LegacyTrees::embedded` falls back to empty).
#[test]
fn the_legacy_tree_table_is_compiled_in_and_well_formed() {
    let table = LegacyTrees::from_json(LEGACY_TREES).unwrap();
    let ids: Vec<&str> = table.ids().collect();
    assert!(ids.len() >= 100, "only {} ids", ids.len());
    for id in &ids {
        assert_eq!(
            crate::agents::skill_package::sanitize_package_id(id).as_deref(),
            Some(*id),
            "{id} is not a registry id"
        );
    }
    let mut count = 0;
    for (id, tree) in table.trees() {
        assert_eq!(tree.len(), 64, "{id}: {tree}");
        assert!(
            tree.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "{id}: {tree}"
        );
        count += 1;
    }
    assert!(count >= ids.len());
    assert_eq!(LegacyTrees::embedded().trees().count(), count);
    assert!(LegacyTrees::from_json("{\"format\":2,\"trees\":{}}").is_err());
}
