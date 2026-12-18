//! The fixture matrix #115's acceptance criteria enumerate.
//!
//! Each fixture is built as a real ZIP and run through the real pipeline —
//! `read_zip` → `strip_wrapper` → `plan_from_entries` → `install` — because
//! every defect this module fixes lived in the seam between two of those steps,
//! and a test that hands `plan_from_entries` a hand-built entry list would jump
//! straight over the one that mattered most (the wrapper directory).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use tempfile::TempDir;

use super::archive::{self, WrapperHint};
use super::{install, plan_from_entries, Evidence, ImportKind, ImportPlan, SourceProvenance};

// ---------------------------------------------------------------------------
// Fixtures.
// ---------------------------------------------------------------------------

fn skill_md(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n\nBody.\n")
}

/// Build a real ZIP from `(path, contents)` pairs.
fn zip_of(files: &[(&str, String)]) -> Vec<u8> {
    let mut buffer = Vec::new();
    {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut buffer));
        let options =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (path, contents) in files {
            writer.start_file(*path, options).unwrap();
            writer.write_all(contents.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }
    buffer
}

/// The pipeline as a caller runs it, minus the network.
///
/// ⚠ **Every fixture runs through both readers.** `read_package` inflates only
/// the files a plan reads; `read_zip` + `strip_wrapper` inflates everything.
/// The two must give the same plan, or the same error, for every shape in this
/// matrix, which is what shows that leaving files out changed no plan.
fn plan(
    files: &[(&str, String)],
    hint: WrapperHint<'_>,
    hints: &[&str],
) -> anyhow::Result<ImportPlan> {
    let bytes = zip_of(files);
    let planned = |(entries, wrapper): (Vec<archive::Entry>, Option<String>)| {
        let mut id_hints: Vec<String> = hints.iter().map(|h| h.to_string()).collect();
        if let Some(wrapper) = wrapper {
            id_hints.push(wrapper);
        }
        plan_from_entries(entries, &id_hints, SourceProvenance::default())
    };
    let full = archive::read_zip(&bytes)
        .map(|entries| archive::strip_wrapper(entries, hint))
        .and_then(planned);
    let lean = archive::read_package(&bytes, hint).and_then(planned);
    match (&full, &lean) {
        (Ok(full), Ok(lean)) => assert_eq!(
            format!("{lean:?}"),
            format!("{full:?}"),
            "reading only what a plan uses changed the plan"
        ),
        (Err(full), Err(lean)) => assert_eq!(format!("{lean:#}"), format!("{full:#}")),
        _ => panic!("the two readers disagree: full {full:?}, lean {lean:?}"),
    }
    lean
}

/// HyperFrames as its main branch actually ships: a repository wrapper, a
/// plugin manifest naming the package and its skills path, a component
/// manifest with groups, a router named after the package, and members that do
/// **not** share the package's name prefix.
fn hyperframes(files: usize) -> Vec<(&'static str, String)> {
    let members: &[&str] = &[
        "hyperframes",
        "media-use",
        "slideshow",
        "product-launch-video",
        "faceless-explainer",
    ];
    let mut out: Vec<(&'static str, String)> = vec![
        (
            "hyperframes-main/.codex-plugin/plugin.json",
            r#"{"name":"hyperframes","version":"0.8.12","skills":"./skills/"}"#.to_string(),
        ),
        (
            "hyperframes-main/skills-manifest.json",
            serde_json::json!({
                "source": "heygen-com/hyperframes",
                "entryPoint": "hyperframes",
                "skills": members,
                "groups": {
                    "core": ["hyperframes", "media-use"],
                    "on-demand": ["slideshow", "product-launch-video", "faceless-explainer"],
                },
            })
            .to_string(),
        ),
        (
            "hyperframes-main/README.md",
            "# HyperFrames\n\nRead the router first.\n".to_string(),
        ),
    ];
    // `&'static str` paths, so the member list is spelled out rather than
    // formatted. Kept to five to stay readable; the 20-skill case is asserted
    // separately, by count.
    out.push((
        "hyperframes-main/skills/hyperframes/SKILL.md",
        skill_md("hyperframes", "Mandatory entry point and router"),
    ));
    out.push((
        "hyperframes-main/skills/media-use/SKILL.md",
        skill_md("media-use", "Work with media assets"),
    ));
    out.push((
        "hyperframes-main/skills/slideshow/SKILL.md",
        skill_md("slideshow", "Build a slideshow"),
    ));
    out.push((
        "hyperframes-main/skills/product-launch-video/SKILL.md",
        skill_md("product-launch-video", "Launch video workflow"),
    ));
    out.push((
        "hyperframes-main/skills/faceless-explainer/SKILL.md",
        skill_md("faceless-explainer", "Faceless explainer workflow"),
    ));
    assert_eq!(out.len(), files, "fixture size drifted");
    out
}

fn installed_names(root: &Path) -> Vec<String> {
    let roots = vec![crate::agents::skill_catalog::SkillRoot {
        path: root.to_path_buf(),
        source: crate::agents::skill_catalog::SkillSource::new(
            crate::agents::skill_catalog::SkillSourceKind::Biorouter,
            None,
        ),
    }];
    let catalog = crate::agents::skill_catalog::SkillCatalog::scan(roots, 1);
    let mut names: Vec<String> = catalog
        .skills()
        .values()
        .filter(|skill| skill.directory.starts_with(root))
        .map(|skill| skill.metadata.name.clone())
        .collect();
    names.sort();
    names
}

// ---------------------------------------------------------------------------
// 1. root SKILL.md
// ---------------------------------------------------------------------------

#[test]
fn a_root_skill_md_is_one_skill() {
    let plan = plan(
        &[("SKILL.md", skill_md("solo", "A single skill"))],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    assert_eq!(plan.kind, ImportKind::Single);
    assert_eq!(plan.evidence, Evidence::SingleSkill);
    assert_eq!(plan.id, "solo");
    assert_eq!(plan.components.len(), 1);
    assert!(plan.ambiguity.is_none());
}

// ---------------------------------------------------------------------------
// 2. one folder, one skill
// ---------------------------------------------------------------------------

#[test]
fn one_folder_holding_one_skill_is_still_one_skill_not_a_package_of_one() {
    let plan = plan(
        &[("my-skill/SKILL.md", skill_md("gwas-pipeline", "Run a GWAS"))],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    assert_eq!(plan.kind, ImportKind::Single);
    // Named after the frontmatter, not the folder — the frontmatter is the
    // identity every enablement surface keys on.
    assert_eq!(plan.id, "gwas-pipeline");
    assert_eq!(
        plan.files.iter().filter(|(p, _)| p == "SKILL.md").count(),
        1
    );
}

/// The same shape reached WITHOUT `strip_wrapper` unwrapping it first.
///
/// ⚠ This is the fixture that was missing, and its absence hid a real refusal.
/// `plan()` above hands `<slug>/SKILL.md` to `strip_wrapper`, which unwraps it
/// into the root-SKILL.md case — so every synthetic test jumped over the
/// single-component-under-a-named-folder branch. A zip carrying a `README.md`
/// beside the folder has no single common root, is not unwrapped, and lands
/// squarely on it.
#[test]
fn one_folder_beside_a_readme_is_still_one_skill_and_needs_no_package_name() {
    let plan = plan(
        &[
            ("my-skill/SKILL.md", skill_md("gwas-pipeline", "Run a GWAS")),
            ("my-skill/references/notes.md", "notes".to_string()),
            ("README.md", "# A repository".to_string()),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    assert_eq!(plan.kind, ImportKind::Single);
    assert_eq!(plan.id, "gwas-pipeline");
    assert!(plan.files.iter().any(|(path, _)| path == "SKILL.md"));
    assert!(plan
        .files
        .iter()
        .any(|(path, _)| path == "references/notes.md"));
}

// ---------------------------------------------------------------------------
// 3. the canonical BioRouter bundle
// ---------------------------------------------------------------------------

#[test]
fn a_two_level_bundle_archive_stays_one_bundle_and_keeps_its_name() {
    let plan = plan(
        &[
            (
                "superpowers/brainstorming/SKILL.md",
                skill_md("brainstorming", "Ideas"),
            ),
            ("superpowers/writing/SKILL.md", skill_md("writing", "Prose")),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    assert_eq!(plan.kind, ImportKind::Bundle);
    assert_eq!(plan.id, "superpowers");
    assert_eq!(plan.components.len(), 2);
    // ⚠ The old parser and the `Infer` rule agree here for a reason: unwrapping
    // `superpowers/` would produce two unrelated skills, which is the exact
    // flattening this issue is about.
    assert!(
        plan.ambiguity.is_none(),
        "a named bundle folder is not ambiguous"
    );
}

// ---------------------------------------------------------------------------
// 4. repository wrapper + skills/
// ---------------------------------------------------------------------------

#[test]
fn a_github_source_archive_is_unwrapped_and_read_as_one_package() {
    let files = hyperframes(8);
    let plan = plan(&files, WrapperHint::SourceArchive, &["hyperframes"]).unwrap();

    assert_eq!(plan.kind, ImportKind::Bundle);
    assert_eq!(plan.id, "hyperframes");
    assert_eq!(plan.display_name, "hyperframes");
    assert_eq!(plan.version.as_deref(), Some("0.8.12"));
    assert_eq!(plan.entry_point.as_deref(), Some("hyperframes"));
    assert_eq!(plan.evidence, Evidence::CodexPlugin);
    assert!(
        plan.ambiguity.is_none(),
        "an explicit manifest is not ambiguous"
    );

    let mut names: Vec<&str> = plan.components.iter().map(|c| c.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "faceless-explainer",
            "hyperframes",
            "media-use",
            "product-launch-video",
            "slideshow"
        ]
    );

    // The router is marked, and only the router.
    let routers: Vec<&str> = plan
        .components
        .iter()
        .filter(|c| c.entry_point)
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(routers, vec!["hyperframes"]);
}

/// The prefix trap, stated as a test. `media-use`, `slideshow`,
/// `product-launch-video` and `faceless-explainer` do not begin with
/// `hyperframes-`, so a prefix is neither a usable detector nor something the
/// importer may add.
#[test]
fn component_names_are_preserved_exactly_and_never_prefixed() {
    let files = hyperframes(8);
    let plan = plan(&files, WrapperHint::SourceArchive, &["hyperframes"]).unwrap();
    for component in &plan.components {
        assert!(
            !component.name.starts_with("hyperframes-"),
            "the importer invented a prefix: {}",
            component.name
        );
    }
    assert!(plan.components.iter().any(|c| c.name == "media-use"));
    assert!(plan
        .components
        .iter()
        .any(|c| c.directory == "skills/media-use"));
}

/// Zipping only the `skills/` directory is a thing people do, and the depth
/// parser this replaces would have installed HyperFrames as a bundle named
/// literally "skills", losing the declared package identity.
#[test]
fn a_bare_skills_directory_never_becomes_a_package_called_skills() {
    let files = vec![
        (
            "skills/hyperframes/SKILL.md",
            skill_md("hyperframes", "Router"),
        ),
        ("skills/media-use/SKILL.md", skill_md("media-use", "Media")),
    ];
    let plan = plan(&files, WrapperHint::Infer, &["hyperframes-main"]).unwrap();
    assert_ne!(plan.id, "skills");
    assert_eq!(plan.id, "hyperframes-main");
    assert_eq!(plan.evidence, Evidence::SkillsDirectory);
}

// ---------------------------------------------------------------------------
// 5. plugin manifest with a skills path
// ---------------------------------------------------------------------------

#[test]
fn a_claude_plugin_manifest_is_read_like_a_codex_one() {
    let files = vec![
        (
            ".claude-plugin/plugin.json",
            r#"{"name":"lab-pack","displayName":"Lab Pack","version":"3.1","skills":"./skills"}"#
                .to_string(),
        ),
        ("skills/alpha/SKILL.md", skill_md("alpha", "First")),
        ("skills/beta/SKILL.md", skill_md("beta", "Second")),
    ];
    let plan = plan(&files, WrapperHint::Infer, &[]).unwrap();
    assert_eq!(plan.evidence, Evidence::ClaudePlugin);
    assert_eq!(plan.id, "lab-pack");
    assert_eq!(plan.display_name, "Lab Pack");
    assert_eq!(plan.version.as_deref(), Some("3.1"));
}

// ---------------------------------------------------------------------------
// 6. manifest-defined bundle with a router and groups
// ---------------------------------------------------------------------------

#[test]
fn declared_groups_survive_import_and_a_phantom_member_does_not() {
    let files = vec![
        (
            "skills-manifest.json",
            serde_json::json!({
                "name": "toolkit",
                "router": "toolkit",
                "skills": ["toolkit", "alpha", "never-shipped"],
                "groups": { "core": ["toolkit"], "on-demand": ["alpha", "never-shipped"] },
            })
            .to_string(),
        ),
        ("toolkit/SKILL.md", skill_md("toolkit", "Router")),
        ("alpha/SKILL.md", skill_md("alpha", "First")),
    ];
    let plan = plan(&files, WrapperHint::Infer, &[]).unwrap();
    assert_eq!(plan.evidence, Evidence::SkillsManifest);
    assert_eq!(plan.entry_point.as_deref(), Some("toolkit"));
    assert_eq!(plan.groups["core"], vec!["toolkit"]);
    assert_eq!(
        plan.groups["on-demand"],
        vec!["alpha"],
        "a manifest that over-promises must not put a phantom name in the interface"
    );
    let alpha = plan.components.iter().find(|c| c.name == "alpha").unwrap();
    assert_eq!(alpha.group.as_deref(), Some("on-demand"));
}

// ---------------------------------------------------------------------------
// 7. nested support files
// ---------------------------------------------------------------------------

#[test]
fn a_components_support_files_travel_with_it_and_do_not_become_components() {
    let files = vec![
        (
            ".codex-plugin/plugin.json",
            r#"{"name":"deep","skills":"./skills/"}"#.to_string(),
        ),
        ("skills/alpha/SKILL.md", skill_md("alpha", "First")),
        ("skills/alpha/references/notes.md", "notes".to_string()),
        ("skills/alpha/scripts/run.sh", "echo hi".to_string()),
        // A support file that is itself named SKILL.md, one level too deep to
        // be a component. Matching at any depth would promote it.
        (
            "skills/alpha/references/SKILL.md",
            skill_md("not-a-component", "Should not be imported"),
        ),
        ("skills/beta/SKILL.md", skill_md("beta", "Second")),
    ];
    let plan = plan(&files, WrapperHint::Infer, &[]).unwrap();
    let names: Vec<&str> = plan.components.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.len(), 2, "got {names:?}");
    assert!(!names.contains(&"not-a-component"));
    assert!(plan
        .files
        .iter()
        .any(|(path, _)| path == "skills/alpha/references/notes.md"));
    assert!(plan
        .files
        .iter()
        .any(|(path, _)| path == "skills/alpha/scripts/run.sh"));
}

/// Destiny is a plugin-shaped bundle whose members intentionally reach back to
/// shared package roots (`../../scripts` and `../../references`).  Installing
/// each member at the package root severs that contract even though every
/// `SKILL.md` remains individually loadable.
#[test]
fn a_plugin_bundle_preserves_component_paths_and_shared_package_roots() {
    let files = vec![
        (
            ".claude-plugin/plugin.json",
            r#"{"name":"destiny-skill","skills":"./skills/"}"#.to_string(),
        ),
        (
            "skills/destiny-astrology/SKILL.md",
            format!(
                "{}\nUse ../../references/environment.md and ../../scripts/natal.py.\n",
                skill_md("destiny-astrology", "Compute a chart")
            ),
        ),
        (
            "skills/destiny-mbti/SKILL.md",
            skill_md("destiny-mbti", "Text-only typology"),
        ),
        ("scripts/natal.py", "print('synthetic')".to_string()),
        (
            "references/environment.md",
            "Synthetic environment notes".to_string(),
        ),
        (
            "references/decoy/SKILL.md",
            skill_md("must-not-be-callable", "Shared data, not a component"),
        ),
        ("install.sh", "must not be imported".to_string()),
    ];
    let plan = plan(&files, WrapperHint::SourceArchive, &["destiny-skill"]).unwrap();

    assert!(plan
        .components
        .iter()
        .all(|component| component.directory.starts_with("skills/")));
    for expected in [
        "skills/destiny-astrology/SKILL.md",
        "skills/destiny-mbti/SKILL.md",
        "scripts/natal.py",
        "references/environment.md",
    ] {
        assert!(
            plan.files.iter().any(|(path, _)| path == expected),
            "missing {expected}"
        );
    }
    assert!(!plan.files.iter().any(|(path, _)| path == "install.sh"));

    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills-root");
    let installed = install::install(&plan, &root).unwrap();
    let package_root = root.join("destiny-skill");
    assert_eq!(installed.directory, package_root);
    assert!(package_root.join("scripts/natal.py").is_file());
    assert!(package_root.join("references/environment.md").is_file());

    let roots = vec![crate::agents::skill_catalog::SkillRoot {
        path: root.clone(),
        source: crate::agents::skill_catalog::SkillSource::new(
            crate::agents::skill_catalog::SkillSourceKind::Biorouter,
            None,
        ),
    }];
    let catalog = crate::agents::skill_catalog::SkillCatalog::scan(roots, 1);
    assert!(!catalog.skills().contains_key("must-not-be-callable"));
    let astrology = catalog.skills().get("destiny-astrology").cloned().unwrap();
    assert_eq!(
        astrology.directory,
        package_root.join("skills/destiny-astrology")
    );
    assert_eq!(
        std::fs::canonicalize(astrology.directory.join("../../scripts/natal.py")).unwrap(),
        std::fs::canonicalize(package_root.join("scripts/natal.py")).unwrap()
    );
    assert_eq!(
        std::fs::canonicalize(astrology.directory.join("../../references/environment.md")).unwrap(),
        std::fs::canonicalize(package_root.join("references/environment.md")).unwrap()
    );
    let view = catalog.view(&Default::default());
    let bundle = view
        .bundles
        .iter()
        .find(|bundle| bundle.name == "destiny-skill")
        .unwrap();
    assert_eq!(bundle.directory, package_root);
    assert!(bundle.package.is_some());
}

// ---------------------------------------------------------------------------
// 8. duplicate component names
// ---------------------------------------------------------------------------

#[test]
fn two_components_declaring_one_name_is_refused_rather_than_silently_shadowed() {
    let files = vec![
        (
            ".codex-plugin/plugin.json",
            r#"{"name":"clashy","skills":"./skills/"}"#.to_string(),
        ),
        ("skills/one/SKILL.md", skill_md("same-name", "First")),
        ("skills/two/SKILL.md", skill_md("same-name", "Second")),
    ];
    let error = plan(&files, WrapperHint::Infer, &[])
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("declares the skill `same-name` twice"),
        "{error}"
    );
    assert!(error.contains("shadow"), "{error}");
}

// ---------------------------------------------------------------------------
// 9. malformed manifests, and partial-write rollback
// ---------------------------------------------------------------------------

#[test]
fn a_malformed_manifest_stops_the_import_rather_than_inferring_a_different_identity() {
    let files = vec![
        (".codex-plugin/plugin.json", "{ not json".to_string()),
        ("skills/alpha/SKILL.md", skill_md("alpha", "First")),
    ];
    let error = plan(&files, WrapperHint::Infer, &[])
        .unwrap_err()
        .to_string();
    assert!(error.contains("plugin.json is not valid JSON"), "{error}");
}

#[test]
fn a_source_with_no_skill_md_anywhere_is_refused() {
    let error = plan(
        &[("README.md", "hello".to_string())],
        WrapperHint::Infer,
        &[],
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("no SKILL.md"), "{error}");
}

/// The rollback property, exercised where it actually bites: a plan whose
/// components cannot all be verified from disk after staging.
#[test]
fn a_failed_install_leaves_the_previous_version_exactly_as_it_was() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");

    let good = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("pack/beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    install::install(&good, &root).unwrap();
    assert_eq!(installed_names(&root), vec!["alpha", "beta"]);

    // A plan that claims a component it does not carry: staging writes what it
    // has, verification reads the tree back and finds the claim unmet.
    let mut broken = good.clone();
    broken.components.push(super::PlannedSkill {
        name: "gamma".to_string(),
        description: "Missing".to_string(),
        directory: "gamma".to_string(),
        group: None,
        entry_point: false,
    });
    let error = install::install(&broken, &root).unwrap_err().to_string();
    assert!(error.contains("gamma"), "{error}");

    // The previous install is untouched, and no debris was left behind.
    assert_eq!(installed_names(&root), vec!["alpha", "beta"]);
    let stray: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with(".br-"))
        .collect();
    assert!(stray.is_empty(), "staging debris left behind: {stray:?}");
}

#[test]
fn an_import_that_still_carries_an_unanswered_question_refuses_to_install() {
    let temp = TempDir::new().unwrap();
    let plan = plan(
        &[
            ("alpha/SKILL.md", skill_md("alpha", "First")),
            ("beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &["mixed-bag"],
    )
    .unwrap();
    assert!(plan.ambiguity.is_some());
    let error = install::install(&plan, temp.path())
        .unwrap_err()
        .to_string();
    assert!(error.contains("needs an answer"), "{error}");
}

// ---------------------------------------------------------------------------
// Ambiguity: a question, never a default.
// ---------------------------------------------------------------------------

#[test]
fn sibling_skills_with_no_manifest_ask_instead_of_flattening() {
    let plan = plan(
        &[
            ("alpha/SKILL.md", skill_md("alpha", "First")),
            ("beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &["mixed-bag"],
    )
    .unwrap();
    let ambiguity = plan
        .ambiguity
        .as_ref()
        .expect("this genuinely is ambiguous");
    assert_eq!(ambiguity.components, vec!["alpha", "beta"]);
    assert!(ambiguity.reason.contains("2 skills"));
}

#[test]
fn answering_the_question_either_way_produces_an_installable_plan() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let base = plan(
        &[
            ("alpha/SKILL.md", skill_md("alpha", "First")),
            ("beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &["mixed-bag"],
    )
    .unwrap();

    let bundled = base.clone().as_bundle();
    install::install(&bundled, &root).unwrap();
    assert_eq!(installed_names(&root), vec!["alpha", "beta"]);
    assert!(root
        .join("mixed-bag")
        .join(crate::agents::skill_catalog::PACKAGE_RECORD_FILE)
        .is_file());

    // ...and the other answer gives one top-level skill per component, not a
    // package of one, so `alpha` installs exactly where a single skill would.
    let picked = base.into_individual(&["alpha".to_string()]);
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].kind, ImportKind::Single);
    assert_eq!(picked[0].id, "alpha");
    assert!(picked[0].ambiguity.is_none());

    let solo_root = temp.path().join("solo");
    install::install(&picked[0], &solo_root).unwrap();
    assert!(solo_root.join("alpha/SKILL.md").is_file());
    assert!(
        !solo_root
            .join("alpha")
            .join(crate::agents::skill_catalog::PACKAGE_RECORD_FILE)
            .exists(),
        "a single skill is not a package and gets no package record"
    );
}

// ---------------------------------------------------------------------------
// Install: the record, the layout, and update-in-place.
// ---------------------------------------------------------------------------

#[test]
fn installing_hyperframes_produces_one_expandable_bundle_the_catalog_can_see() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let files = hyperframes(8);
    let mut plan = plan(&files, WrapperHint::SourceArchive, &["hyperframes"]).unwrap();
    plan.source = SourceProvenance {
        url: Some("https://github.com/heygen-com/hyperframes".to_string()),
        reference: Some("main".to_string()),
        resolved_commit: Some("abc1234".to_string()),
        installer: Some("repository".to_string()),
    };

    let installed = install::install(&plan, &root).unwrap();
    assert_eq!(installed.id, "hyperframes");
    assert_eq!(installed.skills.len(), 5);
    assert_eq!(installed.entry_point.as_deref(), Some("hyperframes"));
    assert!(!installed.replaced);

    // The source's component root is preserved because members and shared
    // package assets may refer to one another by relative path.
    assert!(root
        .join("hyperframes/skills/hyperframes/SKILL.md")
        .is_file());
    assert!(root.join("hyperframes/skills/media-use/SKILL.md").is_file());

    let roots = vec![crate::agents::skill_catalog::SkillRoot {
        path: root.clone(),
        source: crate::agents::skill_catalog::SkillSource::new(
            crate::agents::skill_catalog::SkillSourceKind::Biorouter,
            None,
        ),
    }];
    let view = crate::agents::skill_catalog::SkillCatalog::scan(roots, 1)
        .view(&crate::agents::session_skills::SessionSkillOverride::default());
    // ⚠ `KNOWLEDGE_BUNDLE` is injected into every scan by
    // `add_missing_shipped_skills`, so filter to what this test installed.
    let bundles: Vec<_> = view
        .bundles
        .iter()
        .filter(|b| b.name != crate::agents::skills_extension::KNOWLEDGE_BUNDLE)
        .collect();
    assert_eq!(bundles.len(), 1, "one bundle, not five top-level skills");
    let bundle = bundles[0];
    assert_eq!(bundle.name, "hyperframes");
    assert_eq!(bundle.skills.len(), 5);
    let package = bundle.package.as_ref().expect("the record was written");
    assert_eq!(package.entry_point.as_deref(), Some("hyperframes"));
    assert_eq!(package.version.as_deref(), Some("0.8.12"));
    assert_eq!(
        package.source_url.as_deref(),
        Some("https://github.com/heygen-com/hyperframes")
    );
    assert_eq!(package.resolved_commit.as_deref(), Some("abc1234"));
    assert_eq!(package.groups["core"], vec!["hyperframes", "media-use"]);
    // Not one top-level skill per component. Filtered to what came from this
    // root: `SkillCatalog::scan` also injects the shipped skills, which have no
    // bundle and belong to the real config directory.
    let from_here: Vec<&crate::agents::skill_catalog::CatalogSkill> = view
        .skills
        .iter()
        .filter(|s| s.directory.starts_with(&root))
        .collect();
    assert_eq!(from_here.len(), 5);
    assert!(from_here
        .iter()
        .all(|s| s.bundle.as_deref() == Some("hyperframes")));
}

#[test]
fn reinstalling_replaces_the_package_as_one_unit_and_drops_a_removed_component() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");

    let first = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("pack/beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    install::install(&first, &root).unwrap();

    let second = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First, revised")),
            ("pack/gamma/SKILL.md", skill_md("gamma", "Third")),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    let installed = install::install(&second, &root).unwrap();
    assert!(installed.replaced);

    assert_eq!(installed_names(&root), vec!["alpha", "gamma"]);
    assert!(
        !root.join("pack/beta").exists(),
        "an update must replace the package, not merge into it"
    );
}

#[test]
fn removing_a_package_takes_every_component_with_it() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let plan = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("pack/beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    install::install(&plan, &root).unwrap();

    let removed = install::remove_dropping_choices("pack", &root, None).unwrap();
    assert_eq!(removed.id, "pack");
    assert!(installed_names(&root).is_empty());
    assert!(!root.join("pack").exists());
    assert!(install::remove_dropping_choices("pack", &root, None).is_err());
}

/// A package this importer wrote can be re-imported: the record is a manifest,
/// and it is the ladder's top rung.
#[test]
fn an_installed_package_round_trips_through_its_own_record() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let files = hyperframes(8);
    let plan_a = plan(&files, WrapperHint::SourceArchive, &["hyperframes"]).unwrap();
    install::install(&plan_a, &root).unwrap();

    // Re-zip what landed on disk, exactly as an export would.
    let mut exported: Vec<(String, String)> = Vec::new();
    for entry in walkdir::WalkDir::new(root.join("hyperframes"))
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
    {
        let relative = entry
            .path()
            .strip_prefix(root.join("hyperframes"))
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        exported.push((relative, std::fs::read_to_string(entry.path()).unwrap()));
    }
    let borrowed: Vec<(&str, String)> = exported
        .iter()
        .map(|(path, body)| (path.as_str(), body.clone()))
        .collect();

    let plan_b = plan(&borrowed, WrapperHint::Infer, &[]).unwrap();
    assert_eq!(plan_b.evidence, Evidence::BiorouterManifest);
    assert_eq!(plan_b.id, "hyperframes");
    assert_eq!(plan_b.entry_point.as_deref(), Some("hyperframes"));
    assert_eq!(plan_b.components.len(), 5);
    assert!(plan_b
        .components
        .iter()
        .all(|component| component.directory.starts_with("skills/")));
    assert_eq!(plan_b.groups["core"], vec!["hyperframes", "media-use"]);
}

// ---------------------------------------------------------------------------
// Archive safety.
// ---------------------------------------------------------------------------

#[test]
fn an_entry_that_would_escape_the_install_directory_is_refused() {
    for evil in [
        "../outside.md",
        "a/../../outside.md",
        "/etc/passwd",
        "..\\windows.md",
    ] {
        assert!(archive::safe_entry_name(evil).is_err(), "accepted {evil}");
    }
    assert_eq!(
        archive::safe_entry_name("a/b/SKILL.md").unwrap(),
        "a/b/SKILL.md"
    );
    assert_eq!(
        archive::safe_entry_name("a\\b\\SKILL.md").unwrap(),
        "a/b/SKILL.md"
    );
    assert_eq!(
        archive::safe_entry_name("./a/SKILL.md").unwrap(),
        "a/SKILL.md"
    );
}

/// Staging re-checks every path, because a plan can be built by any caller and
/// this is the last point before bytes reach the filesystem.
#[test]
fn install_refuses_a_hand_built_plan_carrying_an_escaping_path() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let mut plan = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("pack/beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &["pack"],
    )
    .unwrap();
    plan.files
        .push(("../escaped.md".to_string(), b"nope".to_vec()));

    assert!(install::install(&plan, &root).is_err());
    assert!(!temp.path().join("escaped.md").exists());
}

#[test]
fn install_refuses_a_hand_built_plan_with_an_escaping_component_directory() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let mut plan = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("pack/beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &["pack"],
    )
    .unwrap();
    plan.components[0].directory = "../outside".to_string();

    assert!(install::install(&plan, &root).is_err());
    assert!(!root.join("pack").exists());
}

#[test]
fn a_bundle_that_gains_a_component_keeps_the_bundle_name_it_had() {
    // Not a property of the importer so much as of the shape it installs into:
    // the per-chat override stores the BUNDLE name, so a package that grows is
    // still covered. Asserted here because this is where the shape is decided.
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let first = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("pack/zeta/SKILL.md", skill_md("zeta", "Placeholder")),
        ],
        WrapperHint::Infer,
        &["pack"],
    )
    .unwrap();
    install::install(&first, &root).unwrap();

    let second = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("pack/beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    assert_eq!(second.id, "pack");
    install::install(&second, &root).unwrap();
    assert_eq!(installed_names(&root), vec!["alpha", "beta"]);
}

// ---------------------------------------------------------------------------
// Wrapper stripping, on its own.
// ---------------------------------------------------------------------------

#[test]
fn inference_strips_a_wrapper_only_when_stripping_reveals_structure() {
    let wrapped_repo = archive::read_zip(&zip_of(&[
        ("repo-main/skills-manifest.json", "{}".to_string()),
        ("repo-main/skills/a/SKILL.md", skill_md("a", "A")),
    ]))
    .unwrap();
    let (_, stripped) = archive::strip_wrapper(wrapped_repo, WrapperHint::Infer);
    assert_eq!(stripped.as_deref(), Some("repo-main"));

    let real_bundle = archive::read_zip(&zip_of(&[
        ("pack/alpha/SKILL.md", skill_md("alpha", "A")),
        ("pack/beta/SKILL.md", skill_md("beta", "B")),
    ]))
    .unwrap();
    let (kept, stripped) = archive::strip_wrapper(real_bundle, WrapperHint::Infer);
    assert_eq!(stripped, None, "a bundle folder is not a wrapper");
    assert!(kept.iter().all(|e| e.name.starts_with("pack/")));
}

/// The same archive, one hint apart. A repository download says "this wraps",
/// and that knowledge beats the inference — which is the only way to tell a
/// repository of loose skills from a bundle directory.
#[test]
fn a_source_archive_hint_strips_a_wrapper_inference_would_have_kept() {
    let files = &[
        ("repo-main/alpha/SKILL.md", skill_md("alpha", "A")),
        ("repo-main/beta/SKILL.md", skill_md("beta", "B")),
    ];
    let (_, inferred) = archive::strip_wrapper(
        archive::read_zip(&zip_of(files)).unwrap(),
        WrapperHint::Infer,
    );
    assert_eq!(inferred, None);

    let (entries, from_source) = archive::strip_wrapper(
        archive::read_zip(&zip_of(files)).unwrap(),
        WrapperHint::SourceArchive,
    );
    assert_eq!(from_source.as_deref(), Some("repo-main"));
    assert!(entries.iter().all(|e| !e.name.starts_with("repo-main/")));
}

// ---------------------------------------------------------------------------
// Size: only what a plan reads counts against the limit.
// ---------------------------------------------------------------------------

/// A source archive's `docs/`, `registry/` and `packages/` belong to no skill.
/// HyperFrames' default branch grew to 327 MB that way while its skills stayed
/// near 14 MB, and inflating every file against the 256 MiB budget refused the
/// documented import outright (rq2-220). The same shape, scaled down: a limit
/// the skills fit under and the whole archive does not.
#[test]
fn an_archive_heavy_outside_its_skills_still_imports() {
    let heavy = "x".repeat(64 * 1024);
    let mut files = hyperframes(8);
    files.push(("hyperframes-main/docs/media/demo.mp4", heavy.clone()));
    files.push((
        "hyperframes-main/registry/blocks/catalog.json",
        heavy.clone(),
    ));
    files.push(("hyperframes-main/packages/core/dist/bundle.js", heavy));
    let limit: u64 = 32 * 1024;
    let total: usize = files.iter().map(|(_, body)| body.len()).sum();
    assert!(
        total as u64 > limit,
        "the fixture must exceed the limit as a whole"
    );
    let bytes = zip_of(&files);

    let (entries, wrapper) =
        archive::read_package_limited(&bytes, WrapperHint::SourceArchive, limit)
            .expect("the skills fit under the limit, so the archive imports");
    assert_eq!(wrapper.as_deref(), Some("hyperframes-main"));
    for prefix in ["docs/", "registry/", "packages/"] {
        assert!(
            entries.iter().all(|entry| !entry.name.starts_with(prefix)),
            "`{prefix}` was inflated although no plan reads it"
        );
    }

    // And the plan is exactly the one the whole archive gives.
    let mut hints = vec!["hyperframes".to_string()];
    hints.extend(wrapper);
    let lean = plan_from_entries(entries, &hints, SourceProvenance::default()).unwrap();
    let (all, wrapper) = archive::strip_wrapper(
        archive::read_zip(&bytes).unwrap(),
        WrapperHint::SourceArchive,
    );
    let mut hints = vec!["hyperframes".to_string()];
    hints.extend(wrapper);
    let full = plan_from_entries(all, &hints, SourceProvenance::default()).unwrap();
    assert_eq!(format!("{lean:?}"), format!("{full:?}"));
}

/// The refusal a person reads when the skills themselves are too large: the
/// limit in a unit people use, and what to import instead. It used to be "the
/// archive expands past the 268435456 byte limit", a raw count with no way on.
#[test]
fn the_over_limit_sentence_names_a_tag_or_subfolder() {
    let mut files = hyperframes(8);
    files.push((
        "hyperframes-main/skills/media-use/assets/clip.mp3",
        "x".repeat(64 * 1024),
    ));
    let limit: u64 = 32 * 1024;
    let error = archive::read_package_limited(&zip_of(&files), WrapperHint::SourceArchive, limit)
        .unwrap_err()
        .to_string();
    assert_eq!(error, archive::too_large_message(limit));
    assert!(error.contains("32 KB"), "{error}");
    assert!(!error.contains("byte"), "a raw byte count: {error}");
    assert!(error.contains("/tree/<tag>"), "no tag to import: {error}");
    assert!(
        error.contains("skills folder"),
        "no folder to import: {error}"
    );

    // The real limit reads in MB.
    let real = archive::too_large_message(archive::MAX_ARCHIVE_BYTES);
    assert!(real.contains("256 MB"), "{real}");
}

#[test]
fn the_groups_map_is_empty_rather_than_absent_when_nothing_declares_one() {
    let plan = plan(
        &[
            ("pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("pack/beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    assert_eq!(plan.groups, BTreeMap::new());
    assert!(plan.components.iter().all(|c| c.group.is_none()));
}

/// ⚠ **A seeded skill or bundle cannot be deleted from ANY surface.**
///
/// `biorouter skill remove` and the Skills pane's Trash both land on
/// `install::remove_dropping_choices`, and before this guard both *succeeded*
/// on a shipped skill: the folder went, the tick and the toast confirmed it, and the next
/// startup rewrote it. That is regression 1 of #77 — a control that reports
/// success and reverts is worse than no control — and it survived the fix on
/// the desktop side because the fix was a UI gate, not a refusal.
///
/// Driven through `refuse_shipped` rather than `remove` so both halves can be
/// stated without setting `BIOROUTER_PATH_ROOT`, whose process-global reach
/// would make this test depend on what ran before it.
#[test]
fn removing_a_shipped_skill_or_bundle_is_refused() {
    use crate::agents::skills_extension::KNOWLEDGE_BUNDLE;

    let seeded = Path::new("/config/biorouter/skills");
    let elsewhere = Path::new("/home/someone/.claude/skills");

    for name in [
        "about-biorouter",
        "develop-biorouter",
        "knowledge-lint",
        "update-soul",
        KNOWLEDGE_BUNDLE,
    ] {
        let refusal = install::refuse_shipped(seeded, seeded, name)
            .unwrap_or_else(|| panic!("{name} can still be deleted, and the seeder undoes it"));
        // The refusal has to name what it refused and what to do instead, or it
        // reads as a bug rather than as a rule.
        assert!(refusal.contains(name), "{refusal}");
        assert!(refusal.contains("disable"), "{refusal}");

        // ⚠ The same name under someone else's skills root is THEIRS. The
        // seeder never writes there, so refusing it would be this guard
        // reaching past its own reason to exist.
        assert!(
            install::refuse_shipped(seeded, elsewhere, name).is_none(),
            "{name} is refused under a root Biorouter does not seed"
        );
    }

    // A user package is removable, so the assertions above are about shipped
    // entries and not about `remove` having stopped working.
    assert!(install::refuse_shipped(seeded, seeded, "hyperframes").is_none());
    // The trap: a name that merely resembles a shipped one.
    assert!(install::refuse_shipped(seeded, seeded, "about-biorouter-notes").is_none());
}

/// ⚠ **The WIRING, not the predicate.** The test above drives
/// `refuse_shipped` directly, so deleting the `bail!` that calls it from
/// `remove` or `install` leaves it green while restoring the exact regression
/// it describes. This one goes through the function bodies themselves.
///
/// ⚠ **No `BIOROUTER_PATH_ROOT`.** `install_in`/`remove_in` take the seeded
/// root as an argument for exactly this reason — the one-line public wrappers
/// supply `Paths::config_dir()`, and everything below that is pure. A previous
/// draft set the env var under a global lock, which contradicted the rationale
/// written on `refuse_shipped` itself and made this test order-dependent on
/// every other test in the binary.
#[test]
fn remove_and_install_both_refuse_a_shipped_name_through_their_own_bodies() {
    let tmp = TempDir::new().unwrap();
    let seeded = tmp.path().join("biorouter-skills");
    let package = seeded.join("about-biorouter");
    std::fs::create_dir_all(&package).unwrap();
    let shipped = "---\nname: about-biorouter\ndescription: Shipped\n---\nBody\n";
    std::fs::write(package.join("SKILL.md"), shipped).unwrap();

    let error = format!(
        "{:#}",
        install::remove_in(&seeded, "about-biorouter", &seeded, None).unwrap_err()
    );
    assert!(error.contains("ships with Biorouter"), "{error}");
    assert!(
        package.join("SKILL.md").is_file(),
        "remove deleted a shipped skill; only the refusal text was missing"
    );

    // ⚠ And the write side. Installing over a shipped name renames the seeded
    // directory aside and deletes it; the seeder then writes `SKILL.md` back
    // inside the user's package, and `remove` above refuses to uninstall the
    // result. A guard on one half of the pair is worse than a guard on neither.
    let mine = plan(
        &[(
            "about-biorouter/SKILL.md",
            skill_md("about-biorouter", "Mine"),
        )],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    let error = format!(
        "{:#}",
        install::install_in(
            &seeded,
            install::Payload::Plan(&mine),
            &seeded,
            &install::InstallOptions::person()
        )
        .unwrap_err()
    );
    assert!(error.contains("ships with Biorouter"), "{error}");
    assert_eq!(
        std::fs::read_to_string(package.join("SKILL.md")).unwrap(),
        shipped,
        "install overwrote a shipped skill"
    );

    // ⚠ And the same package under a root Biorouter does not seed is THEIRS.
    // Without this the guard would be a blanket ban on the name.
    let elsewhere = tmp.path().join("claude-skills");
    std::fs::create_dir_all(&elsewhere).unwrap();
    install::install_in(
        &seeded,
        install::Payload::Plan(&mine),
        &elsewhere,
        &install::InstallOptions::person(),
    )
    .expect("a same-named package under another root must install");
    install::remove_in(&seeded, "about-biorouter", &elsewhere, None)
        .expect("and must be removable again");
}

/// Removing a skill that is a link takes the link away and never what it
/// points to, and a link whose folder is gone can still be removed.
#[cfg(unix)]
#[test]
fn removing_a_link_leaves_its_target() {
    let tmp = TempDir::new().unwrap();
    let seeded = tmp.path().join("seeded");
    let root = tmp.path().join("skills");
    let mine = tmp.path().join("mine/kit-mail");
    std::fs::create_dir_all(&seeded).unwrap();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(
        mine.join("SKILL.md"),
        "---\nname: kit-mail\ndescription: x\n---\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(&mine, root.join("kit-mail")).unwrap();

    install::remove_in(&seeded, "kit-mail", &root, None).expect("the link is removed");
    assert!(std::fs::symlink_metadata(root.join("kit-mail")).is_err());
    assert!(mine.join("SKILL.md").is_file(), "what it pointed to stays");

    std::os::unix::fs::symlink(tmp.path().join("gone"), root.join("dangling")).unwrap();
    install::remove_in(&seeded, "dangling", &root, None).expect("a dangling link is removed");
    assert!(std::fs::symlink_metadata(root.join("dangling")).is_err());
}

/// Every path under `dir`, relative, links not followed.
fn listing(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = walkdir::WalkDir::new(dir)
        .min_depth(1)
        .into_iter()
        .flatten()
        .map(|entry| {
            entry
                .path()
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    out.sort();
    out
}

/// A plugin folder (`.claude-plugin/plugin.json`, its skills in `skills/`)
/// beside a `.mcp.json` and a `.env`, as a person's checkout carries them.
fn write_plugin_folder(dir: &Path, skill: &str) {
    std::fs::create_dir_all(dir.join(".claude-plugin")).unwrap();
    std::fs::write(
        dir.join(".claude-plugin/plugin.json"),
        r#"{"name":"plug","description":"A plugin."}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("skills").join(skill)).unwrap();
    std::fs::write(
        dir.join("skills").join(skill).join("SKILL.md"),
        skill_md(skill, "x"),
    )
    .unwrap();
    std::fs::write(dir.join(".mcp.json"), "{}").unwrap();
    std::fs::write(dir.join(".env"), "TOKEN=not-a-real-value\n").unwrap();
}

/// The catalog shows a plugin folder outside Biorouter's own root with
/// `removal: none`, and the one function that deletes holds to it: every
/// spelling the removal reads as that folder is refused with a
/// [`install::RemovalRefusal`] and nothing in the root changes. The rule is
/// the catalog's, no wider: the same folder in Biorouter's own root goes, and
/// so does a single skill that carries a manifest beside its `SKILL.md`
/// (the catalog's `removal: folder` for it).
#[test]
fn a_plugin_folder_outside_biorouters_root_is_never_removed() {
    let tmp = TempDir::new().unwrap();
    let seeded = tmp.path().join("seeded");
    let root = tmp.path().join("claude-skills");
    std::fs::create_dir_all(&seeded).unwrap();
    write_plugin_folder(&root.join("plug"), "plug-notes");
    #[cfg(unix)]
    {
        let checkout = tmp.path().join("checkout");
        write_plugin_folder(&checkout, "linked-notes");
        std::os::unix::fs::symlink(&checkout, root.join("linked")).unwrap();
    }
    let before = listing(&root);

    let mut refused = vec!["plug", "PLUG", "plug/", "Plug"];
    if cfg!(unix) {
        refused.push("linked");
    }
    for id in refused {
        let error = install::remove_in(&seeded, id, &root, None).expect_err(&format!(
            "`{id}` names a plugin folder Biorouter did not install"
        ));
        let refusal = error
            .downcast_ref::<install::RemovalRefusal>()
            .unwrap_or_else(|| panic!("`{id}`: not a RemovalRefusal: {error:#}"));
        assert!(refusal.0.contains("plugin folder"), "{}", refusal.0);
        assert!(refusal.0.contains("Nothing was removed"), "{}", refusal.0);
    }
    assert_eq!(
        listing(&root),
        before,
        "a refusal changes nothing in the root"
    );

    // A single skill with a manifest beside its SKILL.md is a skill, not a
    // plugin folder, and Remove takes it as before.
    std::fs::create_dir_all(root.join("single/.claude-plugin")).unwrap();
    std::fs::write(root.join("single/.claude-plugin/plugin.json"), "{}").unwrap();
    std::fs::write(root.join("single/SKILL.md"), skill_md("single", "x")).unwrap();
    install::remove_in(&seeded, "single", &root, None).expect("a single skill is removed");
    assert!(!root.join("single").exists());

    // Biorouter's own root: the plugin folder goes, `.mcp.json` and all.
    write_plugin_folder(&seeded.join("plug"), "plug-notes");
    install::remove_in(&seeded, "plug", &seeded, None)
        .expect("a plugin folder in Biorouter's own root is removed");
    assert!(!seeded.join("plug").exists());
    assert_eq!(listing(&root), before);
}

/// The catalog shows every skill and bundle under an installed extension's
/// skills root with `removal: none`, and every door that removes holds to it
/// (`removal_refusal`, which `remove_keeping_choices` asks before anything
/// else): each spelling of a name there is refused with the sentence that
/// says to remove the extension, and nothing under the extension changes.
/// The rule is the catalog's, no wider: a name with nothing there is left for
/// the removal to call not installed, and a skill in Biorouter's own root is
/// removed as before.
///
/// In a process of its own because the door reads the process-wide catalog,
/// whose extension roots come from the sandbox's configuration folder.
#[tokio::test(flavor = "current_thread")]
async fn an_extensions_skill_is_never_removed_by_the_skills_door() {
    use crate::agents::skill_catalog::{self, Removal};

    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let home_text = home.to_str().unwrap();
    let _env = crate::test_sandbox::relocate_path_root_and(
        tmp.path().join("root").to_str().unwrap(),
        [("HOME", Some(home_text)), ("USERPROFILE", Some(home_text))],
    );
    let config = crate::config::paths::Paths::config_dir();
    let extension = config
        .join("extensions")
        .join("biorouter-office")
        .join("skills");
    let own = install::install_root();
    for (dir, name) in [
        (extension.join("word"), "word"),
        (extension.join("sheets/sheets-a"), "sheets-a"),
        (own.join("mine"), "mine"),
    ] {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), skill_md(name, "x")).unwrap();
    }
    skill_catalog::invalidate();

    // What the screens show, so the door below is held to the same answer.
    let view = skill_catalog::current().view(&Default::default());
    let word = view.skills.iter().find(|s| s.name == "word").unwrap();
    assert_eq!(
        (word.source_root.as_path(), word.removal),
        (extension.as_path(), Removal::None)
    );
    let sheets = view.bundles.iter().find(|b| b.name == "sheets").unwrap();
    assert_eq!(sheets.removal, Removal::None);

    let before = listing(&extension);
    for id in ["word", "Word", "word/", "sheets"] {
        let refusal = install::removal_refusal(&extension, id)
            .unwrap_or_else(|| panic!("`{id}` came with an extension and was not refused"));
        assert!(
            refusal.contains("came with the extension `biorouter-office`"),
            "{id}: {refusal}"
        );
        assert!(
            refusal.contains("remove the extension instead"),
            "{id}: {refusal}"
        );
        assert!(refusal.contains("Nothing was removed"), "{id}: {refusal}");
    }
    let manager = crate::session::SessionManager::new(tmp.path().join("sessions"));
    let skills = skill_catalog::current().skills();
    for id in ["word", "sheets"] {
        let error = super::remove_keeping_choices(id, &extension, &skills, &manager)
            .await
            .expect_err(&format!("`{id}` came with an extension and was removed"));
        let refusal = error
            .downcast_ref::<install::RemovalRefusal>()
            .unwrap_or_else(|| panic!("`{id}`: not a RemovalRefusal: {error:#}"));
        assert!(refusal.0.contains("biorouter-office"), "{}", refusal.0);
    }
    assert_eq!(
        listing(&extension),
        before,
        "a refusal changes nothing under the extension"
    );

    // No wider than the catalog: nothing there is the removal's to answer,
    // and Biorouter's own root keeps its Remove.
    assert_eq!(install::removal_refusal(&extension, "absent"), None);
    let missing = super::remove_keeping_choices("absent", &extension, &skills, &manager)
        .await
        .expect_err("nothing named `absent` is installed");
    assert!(
        format!("{missing:#}").contains("no package named `absent`"),
        "{missing:#}"
    );
    assert_eq!(install::removal_refusal(&own, "mine"), None);
    super::remove_keeping_choices("mine", &own, &skills, &manager)
        .await
        .expect("a skill in Biorouter's own root is removed");
    assert!(!own.join("mine").exists());
    assert_eq!(listing(&extension), before);
    skill_catalog::invalidate();
}

/// The extension rule never reaches Biorouter's own root, even under a
/// spelling of it the catalog records as an extension's, and leaves a name
/// with nothing there to the removal. Stated with an explicit catalog and
/// seeded root, so it needs no process of its own.
#[test]
fn the_extension_rule_never_reaches_biorouters_own_root() {
    use crate::agents::skill_catalog::{SkillCatalog, SkillRoot, SkillSource, SkillSourceKind};

    let tmp = TempDir::new().unwrap();
    let seeded = tmp.path().join("seeded");
    let extension = tmp.path().join("extensions").join("office").join("skills");
    for dir in [seeded.join("word"), extension.join("word")] {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), skill_md("word", "x")).unwrap();
    }
    let as_extension = |path: &Path| SkillRoot {
        path: path.to_path_buf(),
        source: SkillSource::new(SkillSourceKind::Extension, Some("office".to_string())),
    };
    let catalog = SkillCatalog::scan(vec![as_extension(&extension)], 1);
    let refusal = install::refuse_extension_folder(&catalog, &seeded, &extension, "word")
        .expect("a folder under an extension's root is refused");
    assert!(refusal.contains("`office`"), "{refusal}");
    assert_eq!(
        install::refuse_extension_folder(&catalog, &seeded, &extension, "absent"),
        None,
        "nothing there is the removal's to answer"
    );

    let catalog = SkillCatalog::scan(vec![as_extension(&seeded)], 2);
    assert_eq!(
        install::refuse_extension_folder(&catalog, &seeded, &seeded, "word"),
        None,
        "Biorouter's own root is never an extension's"
    );
}

// ---------------------------------------------------------------------------
// J-P06: the doors around a redirect stub.
// ---------------------------------------------------------------------------

/// A live skill under a name an installed redirect stub carries is refused by
/// the install itself, not only by `stub_collision` on its own: a second
/// meaning for the name would change what every choice saved for it decides.
/// Nothing is written, and the stub stays.
#[test]
fn installing_a_live_skill_over_an_installed_stubs_name_is_refused_at_the_door() {
    if !crate::test_sandbox::in_a_process_of_its_own() {
        return;
    }
    let tmp = TempDir::new().unwrap();
    let _env = crate::test_sandbox::relocate_path_root(tmp.path().to_str().unwrap());
    let skills =
        crate::agents::skills_extension::skills_root(&crate::config::paths::Paths::config_dir());
    for (dir, body) in [
        ("frontend-design", skill_md("frontend-design", "Frontend")),
        (
            "taste-skill",
            "---\nname: taste-skill\ndescription: \"Moved\"\nmetadata:\n  status: \
             \"superseded_by:frontend-design\"\n---\n\npointer\n"
                .to_string(),
        ),
    ] {
        std::fs::create_dir_all(skills.join(dir)).unwrap();
        std::fs::write(skills.join(dir).join("SKILL.md"), body).unwrap();
    }
    crate::agents::skill_catalog::invalidate();

    let mine = plan(
        &[("my-pack/SKILL.md", skill_md("taste-skill", "Mine, live"))],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    let elsewhere = tmp.path().join("claude-skills");
    let seeded = tmp.path().join("seeded");
    let error = format!(
        "{:#}",
        install::install_in(
            &seeded,
            install::Payload::Plan(&mine),
            &elsewhere,
            &install::InstallOptions::person()
        )
        .unwrap_err()
    );
    assert!(
        error.contains("has moved into 'frontend-design'"),
        "{error}"
    );
    assert!(
        !elsewhere.join(&mine.id).exists(),
        "a refused install wrote its package"
    );
    assert!(skills.join("taste-skill/SKILL.md").is_file());
    let leftovers: Vec<_> = std::fs::read_dir(&elsewhere)
        .map(|entries| entries.flatten().map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(leftovers.is_empty(), "staging left behind: {leftovers:?}");
    crate::agents::skill_catalog::invalidate();
}

/// Every door that removes a package removes through
/// `remove_keeping_choices`, which pins what a redirect stub was carrying
/// first; the plain removal would switch back on what a chat switched off
/// under the old name. Other crates cannot reach it (`pub(crate)`); this holds
/// the core crate to the same rule.
///
/// It matches the two plain functions by their names, which nothing else
/// carries, so a `use super::install::{..}` import followed by a bare call is
/// caught as surely as a qualified one.
#[test]
fn only_the_removal_door_calls_the_plain_remove() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src.clone()];
    let mut callers = Vec::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let relative = path
                .strip_prefix(&src)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let text = std::fs::read_to_string(&path).unwrap();
            for needle in [
                concat!("remove_dropping", "_choices"),
                concat!("remove", "_in("),
            ] {
                let uses = text.matches(needle).count();
                if uses > 0 {
                    callers.push(format!("{relative}: {needle} x{uses}"));
                }
            }
        }
    }
    callers.sort();
    assert_eq!(
        callers,
        [
            // Its definition, the door's call, and five doc links.
            concat!(
                "agents/skill_package/install.rs: remove_dropping",
                "_choices x7"
            ),
            // The plain function's body, and the definition.
            concat!("agents/skill_package/install.rs: remove", "_in( x2"),
            // The removal test, twice, and the shipped-skill test's doc.
            concat!(
                "agents/skill_package/tests.rs: remove_dropping",
                "_choices x3"
            ),
            // The shipped-skill guard's two cases, the two links removed in
            // `removing_a_link_leaves_its_target`, and the three removals of
            // `a_plugin_folder_outside_biorouters_root_is_never_removed`.
            concat!("agents/skill_package/tests.rs: remove", "_in( x7"),
            // The update engine's tests of a folder removed between its survey
            // and its write, and the three of what a removal does to the
            // skill's saved copies (routine ones go; the person's, and any it
            // cannot read, stay): the removal itself, standing in for a door.
            concat!("agents/skill_package/update_tests.rs: remove", "_in( x4"),
        ],
        "a door must remove through `remove_keeping_choices`"
    );
}

// ---------------------------------------------------------------------------
// A bundle keeps the documents at its root (PD7).
// ---------------------------------------------------------------------------

/// The provenance record, README and licence an invented bundle carries at its
/// root, with bytes a copy that normalises text would change.
const ROOT_DOCUMENTS: [(&str, &str); 3] = [
    (
        "PROVENANCE.md",
        "# Provenance\r\n\r\nCredits: Example Lab, example.test.\r\n",
    ),
    ("README.md", "# Example pack\n\nRead alpha first.  \n"),
    ("LICENSE", "Example licence text.\n\tNo warranty.\n"),
];

/// An invented package as a code host serves it: a wrapper, a `skills/` folder
/// of two components, root files no bundle keeps, and, when `with_documents`,
/// the three [`ROOT_DOCUMENTS`] at its root.
fn example_pack(with_documents: bool) -> Vec<(&'static str, String)> {
    let mut files = vec![
        (
            "example-pack-main/skills/alpha/SKILL.md",
            skill_md("alpha", "First"),
        ),
        (
            "example-pack-main/skills/beta/SKILL.md",
            skill_md("beta", "Second"),
        ),
        ("example-pack-main/install.sh", "echo not kept".to_string()),
        ("example-pack-main/CHANGELOG.md", "# Changes\n".to_string()),
        ("example-pack-main/docs/guide.md", "A guide\n".to_string()),
    ];
    if with_documents {
        files.extend([
            (
                "example-pack-main/PROVENANCE.md",
                ROOT_DOCUMENTS[0].1.to_string(),
            ),
            (
                "example-pack-main/README.md",
                ROOT_DOCUMENTS[1].1.to_string(),
            ),
            ("example-pack-main/LICENSE", ROOT_DOCUMENTS[2].1.to_string()),
        ]);
    }
    files
}

/// Every file under `dir`, relative to it, `/`-separated and sorted.
fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in std::fs::read_dir(&current).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(
                    path.strip_prefix(dir)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    out.sort();
    out
}

/// The bundle root's provenance record, README and licence land at the
/// installed package's root exactly as the archive held them, so the credits
/// its components share and its licence text travel with the install, and the
/// catalog finds the record where it looks for a bundle's.
#[test]
fn a_bundle_keeps_the_documents_at_its_root_byte_for_byte() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let plan = plan(
        &example_pack(true),
        WrapperHint::SourceArchive,
        &["example-pack"],
    )
    .unwrap();
    assert_eq!(plan.kind, ImportKind::Bundle);

    let installed = install::install(&plan, &root).unwrap();
    let package_root = root.join("example-pack");
    assert_eq!(installed.directory, package_root);
    for (name, body) in ROOT_DOCUMENTS {
        assert_eq!(
            std::fs::read(package_root.join(name)).ok().as_deref(),
            Some(body.as_bytes()),
            "{name} at the bundle root was not kept as the archive held it"
        );
    }

    let roots = vec![crate::agents::skill_catalog::SkillRoot {
        path: root.clone(),
        source: crate::agents::skill_catalog::SkillSource::new(
            crate::agents::skill_catalog::SkillSourceKind::Biorouter,
            None,
        ),
    }];
    let view = crate::agents::skill_catalog::SkillCatalog::scan(roots, 1)
        .view(&crate::agents::session_skills::SessionSkillOverride::default());
    let bundle = view
        .bundles
        .iter()
        .find(|bundle| bundle.name == "example-pack")
        .unwrap();
    assert_eq!(
        bundle.credits_file.as_deref(),
        Some(package_root.join("PROVENANCE.md").as_path())
    );
}

/// Keeping the three documents adds those three files and nothing else: the
/// plan is otherwise the one the same archive gives without them, and a bundle
/// without them installs exactly the files it always did.
#[test]
fn keeping_the_root_documents_changes_nothing_else_about_a_bundle() {
    let with = plan(
        &example_pack(true),
        WrapperHint::SourceArchive,
        &["example-pack"],
    )
    .unwrap();
    let without = plan(
        &example_pack(false),
        WrapperHint::SourceArchive,
        &["example-pack"],
    )
    .unwrap();
    let is_document = |path: &str| ROOT_DOCUMENTS.iter().any(|(name, _)| *name == path);
    let mut rest = with.clone();
    rest.files.retain(|(path, _)| !is_document(path));
    assert_eq!(format!("{rest:?}"), format!("{without:?}"));
    assert!(!without.files.iter().any(|(path, _)| is_document(path)));

    let temp = TempDir::new().unwrap();
    let with_root = temp.path().join("with");
    let without_root = temp.path().join("without");
    install::install(&with, &with_root).unwrap();
    install::install(&without, &without_root).unwrap();
    let expected = vec![
        crate::agents::skill_catalog::PACKAGE_RECORD_FILE.to_string(),
        "skills/alpha/SKILL.md".to_string(),
        "skills/beta/SKILL.md".to_string(),
    ];
    assert_eq!(files_under(&without_root.join("example-pack")), expected);
    let mut with_files = files_under(&with_root.join("example-pack"));
    with_files.retain(|path| !is_document(path));
    assert_eq!(with_files, expected);
}

/// A package folder named inside the archive is the bundle root: its own
/// documents are kept, and a note beside it at the archive root is not.
#[test]
fn a_named_package_folder_keeps_its_own_root_documents_and_not_the_archive_s() {
    let plan = plan(
        &[
            ("README.md", "# The archive's own note\n".to_string()),
            (
                "example-pack/README.md",
                "# The package README\n".to_string(),
            ),
            (
                "example-pack/LICENSE",
                "Example licence text.\n".to_string(),
            ),
            ("example-pack/alpha/SKILL.md", skill_md("alpha", "First")),
            ("example-pack/beta/SKILL.md", skill_md("beta", "Second")),
        ],
        WrapperHint::Infer,
        &[],
    )
    .unwrap();
    assert_eq!(plan.kind, ImportKind::Bundle);
    assert_eq!(plan.id, "example-pack");
    let readmes: Vec<&[u8]> = plan
        .files
        .iter()
        .filter(|(path, _)| path == "README.md")
        .map(|(_, data)| data.as_slice())
        .collect();
    assert_eq!(readmes, vec![b"# The package README\n".as_slice()]);

    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    install::install(&plan, &root).unwrap();
    let package_root = root.join("example-pack");
    assert_eq!(
        std::fs::read(package_root.join("README.md")).unwrap(),
        b"# The package README\n"
    );
    assert_eq!(
        std::fs::read(package_root.join("LICENSE")).unwrap(),
        b"Example licence text.\n"
    );
}

/// A root document whose name a component folder also holds, in any ASCII
/// case, is left out, so keeping documents never makes an install that writes
/// today fail on the disk.
#[test]
fn a_root_document_a_component_folder_holds_the_name_of_is_left_out() {
    for folder in ["LICENSE", "license"] {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        let skill_path = format!("{folder}/SKILL.md");
        let plan = plan(
            &[
                ("LICENSE", "Example licence text.\n".to_string()),
                (
                    skill_path.as_str(),
                    skill_md("licence-review", "Reviews a licence"),
                ),
                ("alpha/SKILL.md", skill_md("alpha", "First")),
            ],
            WrapperHint::Infer,
            &["example-pack"],
        )
        .unwrap()
        .as_bundle();
        assert!(
            !plan.files.iter().any(|(path, _)| path == "LICENSE"),
            "{folder}: the root LICENSE would land on the component folder"
        );
        install::install(&plan, &root).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("example-pack").join(&skill_path)).unwrap(),
            skill_md("licence-review", "Reviews a licence")
        );
    }
}

/// Installing components as separate skills takes only each component's own
/// files: a bundle's root documents never land in a single skill's folder.
#[test]
fn flattening_a_bundle_carries_no_root_document_into_a_skill() {
    let mut files: Vec<(&str, String)> = ROOT_DOCUMENTS
        .iter()
        .map(|(name, body)| (*name, body.to_string()))
        .collect();
    files.push(("alpha/SKILL.md", skill_md("alpha", "First")));
    files.push(("beta/SKILL.md", skill_md("beta", "Second")));
    let base = plan(&files, WrapperHint::Infer, &["example-pack"]).unwrap();
    assert!(base.ambiguity.is_some());

    let picked = base.into_individual(&["alpha".to_string()]);
    assert_eq!(picked.len(), 1);
    let paths: Vec<&str> = picked[0]
        .files
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(paths, vec!["SKILL.md"]);
}

/// The lean reader inflates a bundle root's documents from what the skills
/// leave of the limit: one that fits is read, and one that does not is left
/// out rather than refusing an archive whose skills fit.
#[test]
fn a_root_document_over_what_the_limit_leaves_is_left_out_and_refuses_nothing() {
    let files = vec![
        (
            "example-pack-main/skills/alpha/SKILL.md",
            skill_md("alpha", "First"),
        ),
        (
            "example-pack-main/skills/beta/SKILL.md",
            skill_md("beta", "Second"),
        ),
        ("example-pack-main/README.md", "x".repeat(64 * 1024)),
        (
            "example-pack-main/LICENSE",
            "Example licence text.\n".to_string(),
        ),
    ];
    let bytes = zip_of(&files);
    let (entries, _) = archive::read_package_limited(&bytes, WrapperHint::SourceArchive, 32 * 1024)
        .expect("the skills fit under the limit, so the archive imports");
    assert!(entries
        .iter()
        .any(|entry| entry.name == "skills/alpha/SKILL.md"));
    assert!(
        !entries.iter().any(|entry| entry.name == "README.md"),
        "a document over what the limit leaves is left out"
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry.name == "LICENSE" && entry.data == b"Example licence text.\n"),
        "a document that fits is read"
    );
}

// ---------------------------------------------------------------------------
// Icons: a bundle keeps the one at its top, and the report says one sentence.
// ---------------------------------------------------------------------------

/// The guide's example: a tube, which the reader accepts.
const GOOD_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" color="#4b7d36" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">
  <rect x="4.25" y="2" width="7.5" height="3" rx="1"/>
  <path d="M5.5 5v4.75L8 14.25l2.5-4.5V5"/>
  <path d="M11.75 3.5h1c.5 0 .75.25.75.75v3"/>
  <path d="M6.6 11h2.8L8 13.4Z" fill="#3a62a3" stroke="none"/>
</svg>
"##;

/// A file the reader refuses: a script is never drawn.
const REFUSED_ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><script>alert(1)</script></svg>
"##;

/// An invented bundle of two skills, with `top` at its top and `alpha_icon`
/// beside alpha's `SKILL.md` when given.
fn iconned_pack(top: Option<&str>, alpha_icon: Option<&str>) -> Vec<(&'static str, String)> {
    let mut files = vec![
        (
            "example-pack-main/skills/alpha/SKILL.md",
            skill_md("alpha", "First"),
        ),
        (
            "example-pack-main/skills/beta/SKILL.md",
            skill_md("beta", "Second"),
        ),
    ];
    if let Some(top) = top {
        files.push(("example-pack-main/icon.svg", top.to_string()));
    }
    if let Some(icon) = alpha_icon {
        files.push(("example-pack-main/skills/alpha/icon.svg", icon.to_string()));
    }
    files
}

/// A bundle's `icon.svg` at its top lands at the installed package's top byte
/// for byte, where its members fall back to it; a member's own lands beside
/// its `SKILL.md`.
#[test]
fn a_bundle_keeps_the_icon_at_its_top_and_a_member_keeps_its_own() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let plan = plan(
        &iconned_pack(Some(GOOD_ICON), Some(GOOD_ICON)),
        WrapperHint::SourceArchive,
        &["example-pack"],
    )
    .unwrap();
    assert_eq!(plan.kind, ImportKind::Bundle);
    install::install(&plan, &root).unwrap();
    let package_root = root.join("example-pack");
    assert_eq!(
        std::fs::read_to_string(package_root.join("icon.svg"))
            .ok()
            .as_deref(),
        Some(GOOD_ICON),
        "the bundle's icon was dropped on install"
    );
    assert_eq!(
        std::fs::read_to_string(package_root.join("skills/alpha/icon.svg"))
            .ok()
            .as_deref(),
        Some(GOOD_ICON)
    );
}

/// A single skill keeps its `icon.svg` beside `SKILL.md`, from the archive's
/// top or from one folder down.
#[test]
fn a_single_skill_keeps_its_icon_beside_its_skill_file() {
    for (skill, icon) in [("SKILL.md", "icon.svg"), ("solo/SKILL.md", "solo/icon.svg")] {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("skills");
        let plan = plan(
            &[
                (skill, skill_md("solo", "Alone")),
                (icon, GOOD_ICON.to_string()),
            ],
            WrapperHint::Infer,
            &["solo"],
        )
        .unwrap();
        assert_eq!(plan.kind, ImportKind::Single);
        assert_eq!(plan.icon_note(), None, "{skill}");
        let installed = install::install(&plan, &root).unwrap();
        assert_eq!(
            std::fs::read_to_string(installed.directory.join("icon.svg"))
                .ok()
                .as_deref(),
            Some(GOOD_ICON),
            "{skill}"
        );
    }
}

/// One sentence, and only when something will show the plain mark: none when
/// every item shows its own icon or its bundle's, "not used" for a file that is
/// there but refused or misnamed, else "no icon yet".
#[test]
fn the_import_report_says_one_fixed_sentence_about_the_icon() {
    use super::{ICON_MISSING_NOTE, ICON_NOT_USED_NOTE};
    let single = |files: &[(&str, String)]| {
        plan(files, WrapperHint::Infer, &["solo"])
            .unwrap()
            .icon_note()
    };
    let skill = ("SKILL.md", skill_md("solo", "Alone"));
    assert_eq!(
        single(std::slice::from_ref(&skill)),
        Some(ICON_MISSING_NOTE)
    );
    assert_eq!(
        single(&[skill.clone(), ("icon.svg", GOOD_ICON.to_string())]),
        None
    );
    assert_eq!(
        single(&[skill.clone(), ("icon.svg", REFUSED_ICON.to_string())]),
        Some(ICON_NOT_USED_NOTE)
    );
    assert_eq!(
        single(&[skill.clone(), ("Icon.svg", GOOD_ICON.to_string())]),
        Some(ICON_NOT_USED_NOTE),
        "a near name is never used"
    );

    let bundle = |top: Option<&str>, alpha: Option<&str>| {
        plan(
            &iconned_pack(top, alpha),
            WrapperHint::SourceArchive,
            &["example-pack"],
        )
        .unwrap()
        .icon_note()
    };
    assert_eq!(
        bundle(Some(GOOD_ICON), None),
        None,
        "members use the bundle's"
    );
    assert_eq!(bundle(Some(GOOD_ICON), Some(GOOD_ICON)), None);
    assert_eq!(
        bundle(None, Some(GOOD_ICON)),
        Some(ICON_MISSING_NOTE),
        "the bundle and beta show the plain mark"
    );
    assert_eq!(
        bundle(Some(GOOD_ICON), Some(REFUSED_ICON)),
        Some(ICON_NOT_USED_NOTE)
    );
    assert_eq!(
        bundle(None, Some(REFUSED_ICON)),
        Some(ICON_NOT_USED_NOTE),
        "a file not used outranks one missing"
    );
}

/// A BAAM release with no `icon.svg` of its own is drawn with the
/// marketplace's icon for its registry id (`icons::sources`), so its report
/// says nothing; it still says "no icon yet" when the marketplace lists none,
/// and "not used" when the package's own file was refused. A component
/// installed on its own reads only its own files, and its receipt names its
/// bundle's release, so the bundle's listing stands in for it.
#[test]
fn a_baam_release_the_marketplace_draws_has_no_icon_note() {
    use super::baam::BaamOrigin;
    use super::receipt::Door;
    use super::{ICON_MISSING_NOTE, ICON_NOT_USED_NOTE};
    use crate::icons::market::MarketIcons;
    use std::sync::Arc;

    let icon = crate::icons::read_icon(
        GOOD_ICON.as_bytes(),
        &crate::icons::ReadOptions::with_own_icons(),
    )
    .unwrap()
    .icon;
    let market = |ids: &[&str]| {
        let icons = ids
            .iter()
            .map(|id| (format!("skill:{id}"), icon.clone()))
            .collect::<BTreeMap<_, _>>();
        Some(Arc::new(MarketIcons { icons, dropped: 0 }))
    };
    let from_baam = |mut plan: ImportPlan, id: &str| {
        plan.baam = Some(BaamOrigin::release(
            id,
            plan.kind,
            None,
            None,
            Door::Settings,
        ));
        plan
    };

    let skill = ("SKILL.md", skill_md("solo", "Alone"));
    let single = |files: &[(&str, String)]| plan(files, WrapperHint::Infer, &["solo"]).unwrap();
    let bare = from_baam(single(std::slice::from_ref(&skill)), "solo");
    assert_eq!(bare.icon_note_with(|| market(&["solo"])), None);
    assert_eq!(
        bare.icon_note_with(|| market(&["other"])),
        Some(ICON_MISSING_NOTE)
    );
    assert_eq!(bare.icon_note_with(|| None), Some(ICON_MISSING_NOTE));
    let refused = from_baam(
        single(&[skill.clone(), ("icon.svg", REFUSED_ICON.to_string())]),
        "solo",
    );
    assert_eq!(
        refused.icon_note_with(|| market(&["solo"])),
        Some(ICON_NOT_USED_NOTE),
        "the maker's own file was not used"
    );
    let not_baam = single(std::slice::from_ref(&skill));
    assert_eq!(
        not_baam.icon_note_with(|| market(&["solo"])),
        Some(ICON_MISSING_NOTE),
        "only a BAAM release has a marketplace icon"
    );

    let pack = |top: Option<&str>| {
        plan(
            &iconned_pack(top, None),
            WrapperHint::SourceArchive,
            &["example-pack"],
        )
        .unwrap()
    };
    let listed_pack = from_baam(pack(None), "example-pack");
    assert_eq!(
        listed_pack.icon_note_with(|| market(&["example-pack"])),
        None
    );

    // Installed on their own, alpha and beta leave the bundle's top icon
    // behind: each is a skill, not a member, and says so unless BAAM lists
    // the release it came from.
    let alone = pack(Some(GOOD_ICON)).into_individual(&["alpha".into()]);
    assert_eq!(alone.len(), 1);
    assert_eq!(alone[0].icon_note(), Some(ICON_MISSING_NOTE));
    let listed_alone =
        from_baam(pack(Some(GOOD_ICON)), "example-pack").into_individual(&["alpha".into()]);
    assert_eq!(
        listed_alone[0]
            .baam
            .as_ref()
            .map(|o| o.registry_id.as_str()),
        Some("example-pack")
    );
    assert_eq!(
        listed_alone[0].icon_note_with(|| market(&["example-pack"])),
        None
    );
}

/// The install answer carries the plan's one sentence as `iconNote`, and an
/// install whose icons are all drawn carries none.
#[test]
fn the_install_answer_carries_the_icon_sentence() {
    use super::ICON_MISSING_NOTE;
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let bare = plan(
        &[("SKILL.md", skill_md("solo", "Alone"))],
        WrapperHint::Infer,
        &["solo"],
    )
    .unwrap();
    let installed = install::install(&bare, &root).unwrap();
    assert_eq!(installed.icon_note.as_deref(), Some(ICON_MISSING_NOTE));
    let wire = serde_json::to_value(&installed).unwrap();
    assert_eq!(wire["iconNote"], ICON_MISSING_NOTE);

    let drawn = plan(
        &[
            ("SKILL.md", skill_md("drawn", "Drawn")),
            ("icon.svg", GOOD_ICON.to_string()),
        ],
        WrapperHint::Infer,
        &["drawn"],
    )
    .unwrap();
    let installed = install::install(&drawn, &root).unwrap();
    assert_eq!(installed.icon_note, None);
    let wire = serde_json::to_value(&installed).unwrap();
    assert!(wire.get("iconNote").is_none(), "{wire}");
}
