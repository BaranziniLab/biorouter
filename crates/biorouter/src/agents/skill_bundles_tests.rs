//! Skill bundles on temporary trees shaped like a person's own: one folder of
//! skill folders beside a private `corpus/` and a `README.md`, linked one by
//! one into a skills root. The decoys hold marker text that must never reach
//! a catalog row, a list, a load, a supporting-file list or the inventory.

use super::*;
use crate::agents::session_skills::SessionSkillOverride;
use crate::agents::skill_catalog::{
    Composition, Removal, SkillCatalog, SkillRoot, SkillSource, SkillSourceKind, SwitchState,
};
use crate::agents::skills_extension::SkillsClient;
use std::fs;
use tempfile::TempDir;

const CORPUS_MARKER: &str = "DECOY-CORPUS-7731";
const README_MARKER: &str = "DECOY-README-5521";

fn write_skill(dir: &Path, name: &str, description: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n\nBody of {name}.\n"),
    )
    .unwrap();
}

fn no_taken(_: &str) -> bool {
    false
}

fn root_of(path: &Path) -> SkillRoot {
    SkillRoot {
        path: path.to_path_buf(),
        source: SkillSource::new(SkillSourceKind::ClaudeHome, None),
    }
}

/// A skill outside any folder, for the choice tests.
fn fixture(name: &str, bundle: Option<&str>, links: bool) -> Skill {
    Skill {
        metadata: crate::agents::skills_extension::SkillMetadata {
            name: name.to_string(),
            description: format!("About {name}."),
            superseded_by: None,
            retired: false,
            credit: None,
        },
        body: String::new(),
        directory: PathBuf::from("/skills").join(name),
        supporting_files: Vec::new(),
        bundle_name: bundle.map(str::to_string),
        source_root: PathBuf::from("/skills"),
        links_bundle_dir: links.then(|| PathBuf::from("/people/folder")),
    }
}

fn fixtures(rows: &[(&str, Option<&str>, bool)]) -> HashMap<String, Skill> {
    rows.iter()
        .map(|(name, bundle, links)| (name.to_string(), fixture(name, *bundle, *links)))
        .collect()
}

#[cfg(unix)]
mod shaped {
    use super::*;
    use std::os::unix::fs::symlink;

    const MEMBERS: [&str; 6] = [
        "pen-kit",
        "pen-kit-email",
        "pen-kit-figure",
        "pen-kit-paper",
        "pen-kit-review",
        "pen-kit-slides",
    ];

    /// A person's folder `pen-kit/` of six skill folders, one named after
    /// the folder, beside a private `corpus/` and a `README.md`; each skill
    /// linked into `skills/`. One member links out to `../corpus`.
    struct Shape {
        _temp: TempDir,
        root: PathBuf,
        kit: PathBuf,
    }

    impl Shape {
        fn corpus(&self) -> PathBuf {
            real_path(&self.kit).join("corpus")
        }
    }

    fn owner_shape(members: &[&str], namesake_skill: bool) -> Shape {
        let temp = TempDir::new().unwrap();
        let kit = temp.path().join("pen-kit");
        let root = temp.path().join("skills");
        fs::create_dir_all(&root).unwrap();
        for member in members {
            if *member == "pen-kit" && !namesake_skill {
                continue;
            }
            write_skill(
                &kit.join(member),
                member,
                &format!("Use {member} to write."),
            );
            symlink(kit.join(member), root.join(member)).unwrap();
        }
        let corpus = kit.join("corpus");
        fs::create_dir_all(corpus.join("thread-1")).unwrap();
        fs::write(corpus.join("thread-1/message.eml"), CORPUS_MARKER).unwrap();
        fs::write(corpus.join("notes.md"), CORPUS_MARKER).unwrap();
        fs::write(
            kit.join("README.md"),
            format!("# Kit\n\n{README_MARKER} is the first sentence. Another.\n"),
        )
        .unwrap();
        if members.contains(&"pen-kit-email") {
            symlink(kit.join("corpus"), kit.join("pen-kit-email/examples")).unwrap();
            fs::write(kit.join("pen-kit-email/style.md"), "notes").unwrap();
        }
        Shape {
            _temp: temp,
            root,
            kit,
        }
    }

    fn discover(shape: &Shape) -> HashMap<String, Skill> {
        SkillsClient::discover_skills_in_directories(std::slice::from_ref(&shape.root))
    }

    #[test]
    fn links_into_one_folder_are_one_bundle() {
        let shape = owner_shape(&MEMBERS, true);
        let skills = discover(&shape);
        assert_eq!(skills.len(), 6, "{:?}", skills.keys().collect::<Vec<_>>());
        for skill in skills.values() {
            assert_eq!(skill.bundle_name.as_deref(), Some("pen-kit"));
            assert_eq!(skill.links_bundle_dir, Some(real_path(&shape.kit)));
            // A links member keeps its bare name; the bundle is `<id>/`.
            assert_eq!(skill.choice(), skill.metadata.name);
            assert_eq!(skill.bundle_choice().as_deref(), Some("pen-kit/"));
        }
    }

    /// The decoys never reach any surface: not as a skill, a supporting
    /// file, a catalog row, a list row, a load or the inventory.
    #[test]
    fn the_corpus_and_readme_appear_nowhere() {
        let shape = owner_shape(&MEMBERS, true);
        let skills = discover(&shape);
        let corpus = shape.corpus();
        let readme = real_path(&shape.kit).join("README.md");
        assert!(!skills.contains_key("corpus"));
        for skill in skills.values() {
            assert!(!is_inside(&real_path(&skill.directory), &corpus));
            for file in &skill.supporting_files {
                let file = real_path(file);
                assert!(!is_inside(&file, &corpus), "{} listed", file.display());
                assert_ne!(file, readme);
            }
            let load = SkillsClient::skill_load_text(skill, None);
            for decoy in [CORPUS_MARKER, README_MARKER, "corpus", "README"] {
                assert!(
                    !load.contains(decoy),
                    "{decoy} in the load of {}",
                    skill.metadata.name
                );
            }
        }
        // The member's own file is still listed.
        assert!(skills["pen-kit-email"]
            .supporting_files
            .iter()
            .any(|file| file.ends_with("style.md")));

        let catalog = SkillCatalog::scan(vec![root_of(&shape.root)], 1);
        let view = catalog.view(&SessionSkillOverride::default());
        let rows = serde_json::to_string(&view).unwrap();
        let entries: Vec<(&String, &Skill)> = skills.iter().collect();
        let sources: HashMap<PathBuf, SkillSource> = HashMap::from([(
            shape.root.clone(),
            SkillSource::new(SkillSourceKind::ClaudeHome, None),
        )]);
        let list = serde_json::to_string(&SkillsClient::list_rows(&entries, &sources)).unwrap();
        let bundle = view.bundles.iter().find(|b| b.name == "pen-kit").unwrap();
        let inventory = crate::agents::skills_extension::render_grouped_skill_inventory(
            Vec::new(),
            BTreeMap::from([("pen-kit".to_string(), bundle.skills.clone())]),
            Vec::new(),
            BTreeMap::new(),
        );
        for (surface, text) in [
            ("catalog", &rows),
            ("list", &list),
            ("inventory", &inventory),
        ] {
            for decoy in [CORPUS_MARKER, README_MARKER] {
                assert!(!text.contains(decoy), "{decoy} in the {surface}");
            }
            for path in [&corpus, &readme, &shape.kit.join("corpus")] {
                assert!(
                    !text.contains(&*path.to_string_lossy()),
                    "{} in the {surface}",
                    path.display()
                );
            }
        }
        assert_eq!(
            bundle.summary, None,
            "a links folder's README is never read"
        );
    }

    #[test]
    fn the_catalog_shows_the_bundle_once_with_its_choice_and_no_removal() {
        let shape = owner_shape(&MEMBERS, true);
        let catalog = SkillCatalog::scan(vec![root_of(&shape.root)], 1);
        let view = catalog.view(&SessionSkillOverride::default());
        let bundles: Vec<_> = view
            .bundles
            .iter()
            .filter(|b| b.name == "pen-kit")
            .collect();
        assert_eq!(bundles.len(), 1);
        let bundle = bundles[0];
        assert_eq!(bundle.choice, "pen-kit/");
        assert_eq!(bundle.removal, Removal::None);
        assert_eq!(bundle.switch_state, SwitchState::On);
        assert_eq!(bundle.directory, real_path(&shape.kit));
        assert_eq!(bundle.skills.len(), 6);
        assert_eq!(bundle.skills[0], "pen-kit", "the namesake leads");
        assert_eq!(
            bundle.description.as_deref(),
            Some("Use pen-kit to write."),
            "the namesake describes the bundle"
        );
        for member in view
            .skills
            .iter()
            .filter(|s| s.bundle.as_deref() == Some("pen-kit"))
        {
            assert_eq!(member.choice, member.name);
            assert_eq!(member.removal, Removal::None);
            assert_eq!(member.slash.as_deref(), Some(&*format!("/{}", member.name)));
        }
        assert_eq!(
            catalog
                .links_bundle_holding(&shape.root, "pen-kit-email")
                .as_deref(),
            Some("pen-kit")
        );
        assert_eq!(catalog.links_bundle_holding(&shape.root, "solo"), None);
        // Compared the way the file system finds the folder: where it folds
        // case, another spelling opens the same link and is held the same.
        assert_eq!(
            catalog
                .links_bundle_holding(&shape.root, "PEN-KIT-EMAIL")
                .is_some(),
            cfg!(any(target_os = "macos", windows))
        );

        let over = SessionSkillOverride {
            add: Vec::new(),
            remove: vec!["pen-kit-email".to_string()],
        };
        let some = catalog.view(&over);
        let bundle = some.bundles.iter().find(|b| b.name == "pen-kit").unwrap();
        assert_eq!(bundle.switch_state, SwitchState::Some);
    }

    #[test]
    fn a_links_bundle_switch_reaches_every_member_and_the_namesake_stays_its_own() {
        let shape = owner_shape(&MEMBERS, true);
        let skills = discover(&shape);
        let state = |over: &SessionSkillOverride, name: &str| {
            Composition::new(&skills, &HashSet::new(), HashSet::new(), over)
                .state(name, Some("pen-kit"))
                .effective
        };
        let off = SessionSkillOverride {
            add: Vec::new(),
            remove: vec!["pen-kit/".to_string()],
        };
        for member in MEMBERS {
            assert!(!state(&off, member), "{member} stays on");
        }
        let namesake_only = SessionSkillOverride {
            add: Vec::new(),
            remove: vec!["pen-kit".to_string()],
        };
        assert!(!state(&namesake_only, "pen-kit"));
        assert!(state(&namesake_only, "pen-kit-email"));
        let by_member_spelling = SessionSkillOverride {
            add: Vec::new(),
            remove: vec!["pen-kit/pen-kit-email".to_string()],
        };
        assert!(!state(&by_member_spelling, "pen-kit-email"));
        assert!(state(&by_member_spelling, "pen-kit-paper"));
    }

    #[test]
    fn a_links_bundle_off_also_saves_each_member() {
        let shape = owner_shape(&MEMBERS, true);
        let catalog = SkillCatalog::scan(vec![root_of(&shape.root)], 1);
        let (write, _) = catalog.session_switches(&[], &["pen-kit/".to_string()]);
        let mut expected = vec!["pen-kit/".to_string()];
        expected.extend(MEMBERS.iter().map(|m| m.to_string()));
        assert_eq!(write.remove, expected);
        assert!(write.clear.contains(&"pen-kit-email".to_string()));
        assert!(!write.clear.contains(&"pen-kit/".to_string()));
        // Typed by a model, the bare word is the skill of that name.
        let (typed, _) = catalog.typed_session_switches(&[], &["pen-kit".to_string()]);
        assert_eq!(typed.remove, vec!["pen-kit".to_string()]);
        assert!(typed.clear.is_empty());
    }

    #[test]
    fn a_slash_command_names_a_skill_or_the_bundle() {
        let shape = owner_shape(&MEMBERS, true);
        let skills = discover(&shape);
        let taken = |word: &str| word == "compact";
        let resolve = |text: &str| resolve_skill_command_with(text, &skills, &taken);
        assert_eq!(
            resolve("/pen-kit-email draft a note").as_deref(),
            Some("pen-kit-email")
        );
        assert_eq!(
            resolve("  /pen-kit-figure").as_deref(),
            Some("pen-kit-figure")
        );
        assert_eq!(resolve("/pen-kit please").as_deref(), Some("pen-kit"));
        assert_eq!(
            resolve("/pen-kit:pen-kit-paper go").as_deref(),
            Some("pen-kit-paper")
        );
        for plain in [
            "/Users/someone/file.txt",
            "/tmp",
            "/pen-kit-email/x",
            "/compact",
            "please /pen-kit-email",
            "/skill:pen-kit-email",
            "/other:pen-kit-paper",
            "/pen-kit-emailx",
        ] {
            assert_eq!(resolve(plain), None, "{plain}");
        }
    }

    #[test]
    fn without_a_namesake_or_manifest_the_links_stay_single() {
        let shape = owner_shape(&MEMBERS, false);
        let skills = discover(&shape);
        assert_eq!(skills.len(), 5);
        for skill in skills.values() {
            assert_eq!(skill.bundle_name, None, "a README is not evidence");
        }
        let catalog = SkillCatalog::scan(vec![root_of(&shape.root)], 1);
        let view = catalog.view(&SessionSkillOverride::default());
        let email = view
            .skills
            .iter()
            .find(|s| s.name == "pen-kit-email")
            .unwrap();
        assert_eq!(
            email.removal,
            Removal::Link,
            "one link is removed as a link"
        );
    }

    #[test]
    fn a_plugin_manifest_is_evidence_and_names_the_bundle() {
        let shape = owner_shape(&MEMBERS, false);
        fs::create_dir_all(shape.kit.join(".claude-plugin")).unwrap();
        fs::write(
            shape.kit.join(".claude-plugin/plugin.json"),
            r#"{"name":"inkwell","description":"Writing in one voice.","interface":{"displayName":"Inkwell"}}"#,
        )
        .unwrap();
        let skills = discover(&shape);
        for skill in skills.values() {
            assert_eq!(skill.bundle_name.as_deref(), Some("inkwell"));
        }
        let catalog = SkillCatalog::scan(vec![root_of(&shape.root)], 1);
        let view = catalog.view(&SessionSkillOverride::default());
        let bundle = view.bundles.iter().find(|b| b.name == "inkwell").unwrap();
        assert_eq!(bundle.display_name, "Inkwell");
        assert_eq!(bundle.description.as_deref(), Some("Writing in one voice."));
        assert_eq!(
            resolve_skill_command_with("/inkwell write", &skills, &no_taken).as_deref(),
            Some("inkwell/")
        );
    }

    #[test]
    fn a_folder_that_is_itself_a_skill_or_a_repository_is_not_grouped() {
        let shape = owner_shape(&MEMBERS, true);
        write_skill(&shape.kit, "kit-itself", "The folder is a skill.");
        assert!(discover(&shape).values().all(|s| s.bundle_name.is_none()));

        let shape = owner_shape(&MEMBERS, true);
        fs::create_dir_all(shape.kit.join(".git")).unwrap();
        assert!(discover(&shape).values().all(|s| s.bundle_name.is_none()));
    }

    #[test]
    fn one_link_alone_is_a_single_skill() {
        let shape = owner_shape(&["pen-kit"], true);
        let skills = discover(&shape);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills["pen-kit"].bundle_name, None);
    }

    #[test]
    fn links_into_another_skills_root_stay_single() {
        let temp = TempDir::new().unwrap();
        let other = temp.path().join("other-skills");
        let root = temp.path().join("skills");
        fs::create_dir_all(&root).unwrap();
        for name in ["other-skills", "other-a", "other-b"] {
            write_skill(&other.join(name), name, "x");
            symlink(other.join(name), root.join(name)).unwrap();
        }
        let skills = SkillsClient::discover_skills_in_directories(&[other.clone(), root.clone()]);
        assert!(skills.values().all(|s| s.links_bundle_dir.is_none()));
    }

    #[test]
    fn an_id_a_folder_bundle_holds_is_not_taken_by_links() {
        let shape = owner_shape(&MEMBERS, false);
        fs::create_dir_all(shape.kit.join(".claude-plugin")).unwrap();
        fs::write(
            shape.kit.join(".claude-plugin/plugin.json"),
            r#"{"name":"inkwell"}"#,
        )
        .unwrap();
        write_skill(&shape.root.join("inkwell/inner"), "inner", "x");
        let skills = discover(&shape);
        assert_eq!(skills["inner"].bundle_name.as_deref(), Some("inkwell"));
        assert_eq!(skills["pen-kit-email"].bundle_name, None);
    }

    #[test]
    fn a_repeated_root_is_read_once_under_its_first_source() {
        let temp = TempDir::new().unwrap();
        let real = temp.path().join("skills");
        fs::create_dir_all(&real).unwrap();
        let alias = temp.path().join("alias");
        symlink(&real, &alias).unwrap();
        let roots = crate::agents::skill_catalog::without_repeats(vec![
            root_of(&real),
            SkillRoot {
                path: alias,
                source: SkillSource::new(SkillSourceKind::Project, None),
            },
        ]);
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].source.kind, SkillSourceKind::ClaudeHome);
    }
}

#[test]
fn biorouter_temporary_folders_and_caches_are_never_read() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    write_skill(&root.join(".br-import-123"), "half-written", "x");
    write_skill(&root.join("solo"), "solo", "x");
    fs::create_dir_all(root.join("solo/.git")).unwrap();
    fs::write(root.join("solo/.git/config"), "x").unwrap();
    fs::create_dir_all(root.join("solo/node_modules/pkg")).unwrap();
    fs::write(root.join("solo/node_modules/pkg/index.js"), "x").unwrap();
    fs::write(root.join("solo/notes.md"), "x").unwrap();
    let skills = SkillsClient::discover_skills_in_directories(&[root]);
    assert_eq!(skills.len(), 1);
    let files = &skills["solo"].supporting_files;
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].ends_with("notes.md"));
}

#[test]
fn a_folder_bundle_namesake_saves_its_own_choice_and_the_readme_is_a_summary() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    write_skill(&root.join("kit/kit"), "kit", "");
    write_skill(&root.join("kit/kit-a"), "kit-a", "x");
    fs::write(
        root.join("kit/README.md"),
        "# Kit\n\n![badge](x.svg)\n\nKit helps you write. More text.\n",
    )
    .unwrap();
    let skills = SkillsClient::discover_skills_in_directories(std::slice::from_ref(&root));
    assert_eq!(skills["kit"].choice(), "kit/kit");
    assert_eq!(skills["kit-a"].choice(), "kit-a");
    assert_eq!(skills["kit"].bundle_choice().as_deref(), Some("kit"));

    let catalog = SkillCatalog::scan(vec![root_of(&root)], 1);
    let view = catalog.view(&SessionSkillOverride::default());
    let bundle = view.bundles.iter().find(|b| b.name == "kit").unwrap();
    assert_eq!(bundle.choice, "kit");
    assert_eq!(bundle.description, None);
    assert_eq!(bundle.summary.as_deref(), Some("Kit helps you write."));
    assert_eq!(bundle.removal, Removal::Folder);

    // The bundle's switch and the namesake's are two switches.
    let state = |over: SessionSkillOverride, name: &str| {
        Composition::new(&skills, &HashSet::new(), HashSet::new(), &over)
            .state(name, Some("kit"))
            .effective
    };
    let namesake_off = || SessionSkillOverride {
        add: Vec::new(),
        remove: vec!["kit/kit".to_string()],
    };
    assert!(!state(namesake_off(), "kit"));
    assert!(state(namesake_off(), "kit-a"));
    let bundle_off = || SessionSkillOverride {
        add: Vec::new(),
        remove: vec!["kit".to_string()],
    };
    assert!(!state(bundle_off(), "kit"));
    assert!(!state(bundle_off(), "kit-a"));
}

#[test]
fn a_bundle_switch_clears_its_members_entries() {
    let skills = fixtures(&[
        ("kit", Some("kit"), false),
        ("kit-a", Some("kit"), false),
        ("solo", None, false),
    ]);
    let index = ChoiceIndex::new(&skills);
    let target = index.resolve_choice("kit").unwrap();
    let write = index.session_write(&[(target, true)]);
    assert_eq!(write.add, vec!["kit".to_string()]);
    assert!(write.remove.is_empty());
    for cleared in ["kit/kit", "kit-a", "kit/"] {
        assert!(write.clear.contains(&cleared.to_string()), "{cleared}");
    }
    assert!(!write.clear.contains(&"kit".to_string()));
    // A model's bare word is the skill first; the bundle by `<id>/`.
    assert!(matches!(
        index.resolve_typed("solo"),
        Some(SwitchTarget::Skill { .. })
    ));
    assert!(matches!(
        index.resolve_typed("kit/"),
        Some(SwitchTarget::Bundle { .. })
    ));
    assert!(matches!(
        index.resolve_typed("kit"),
        Some(SwitchTarget::Skill { .. })
    ));
    assert!(matches!(
        index.resolve_choice("kit"),
        Some(SwitchTarget::Bundle { .. })
    ));
    assert_eq!(index.canonical("kit/kit-a"), "kit-a");
    assert_eq!(index.canonical("kit:kit-a"), "kit-a");
    assert_eq!(index.canonical("gone"), "gone");
}

#[derive(serde::Deserialize)]
struct Cases {
    skills: Vec<CaseSkill>,
    machine: Vec<MachineCase>,
}

#[derive(serde::Deserialize)]
struct CaseSkill {
    name: String,
    bundle: Option<String>,
    links: bool,
}

#[derive(serde::Deserialize)]
struct MachineCase {
    case: String,
    disabled: Vec<String>,
    target: String,
    on: bool,
    expect: Vec<String>,
}

/// The machine-wide write the desktop shares (`skill_choice_cases.json`).
#[test]
fn the_shared_machine_write_cases_hold() {
    let cases: Cases = serde_json::from_str(include_str!("skill_choice_cases.json")).unwrap();
    let skills: HashMap<String, Skill> = cases
        .skills
        .iter()
        .map(|s| {
            (
                s.name.clone(),
                fixture(&s.name, s.bundle.as_deref(), s.links),
            )
        })
        .collect();
    let index = ChoiceIndex::new(&skills);
    assert!(!cases.machine.is_empty());
    for case in cases.machine {
        let target = index
            .resolve_choice(&case.target)
            .unwrap_or_else(|| panic!("{}: no target {}", case.case, case.target));
        assert_eq!(
            index.machine_write(&case.disabled, &target, case.on),
            case.expect,
            "{}",
            case.case
        );
    }
}

#[test]
fn a_command_is_the_name_unless_something_holds_it() {
    let taken = |word: &str| word == "compact" || word == "crew";
    assert_eq!(
        slash_for("pen-a", Some("pen"), &taken).as_deref(),
        Some("/pen-a")
    );
    assert_eq!(
        slash_for("compact", Some("pen"), &taken).as_deref(),
        Some("/pen:compact")
    );
    assert_eq!(
        slash_for("crew", None, &taken).as_deref(),
        Some("/skill:crew")
    );
    assert_eq!(slash_for("two words", None, &taken), None);
    assert_eq!(slash_for("a:b", None, &taken), None);
    assert_eq!(slash_for("a/b", None, &taken), None);
    assert!(is_taken_command("crew"));
    assert!(is_taken_command("compact"));
}

#[test]
fn readme_sentence_skips_headings_badges_and_code() {
    let temp = TempDir::new().unwrap();
    fs::write(
        temp.path().join("README.md"),
        "<!-- note -->\n# Title\n\n> quoted\n\n[![b](x)](y)\n\n```\ncode. here\n```\n\n| a | b |\n\nThe *kit* writes [notes](x). Then more.\n",
    )
    .unwrap();
    assert_eq!(
        readme_sentence(temp.path()).as_deref(),
        Some("The kit writes notes.")
    );
}

#[test]
fn a_plugin_folder_in_a_skills_root_is_one_bundle() {
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("skills");
    let plugin = root.join("quill");
    fs::create_dir_all(plugin.join(".codex-plugin")).unwrap();
    fs::write(
        plugin.join(".codex-plugin/plugin.json"),
        r#"{"name":"quill","description":"Notes in one voice.","interface":{"displayName":"Quill"}}"#,
    )
    .unwrap();
    write_skill(&plugin.join("skills/quill-notes"), "quill-notes", "x");
    write_skill(&plugin.join("skills/quill-mail"), "quill-mail", "x");
    fs::write(plugin.join("README.md"), format!("{README_MARKER} here.")).unwrap();

    let skills = SkillsClient::discover_skills_in_directories(std::slice::from_ref(&root));
    assert_eq!(skills.len(), 2);
    assert!(skills
        .values()
        .all(|s| s.bundle_name.as_deref() == Some("quill") && s.links_bundle_dir.is_none()));

    // Outside Biorouter's own root a plugin folder is the person's checkout:
    // nothing offers to delete it.
    let view = SkillCatalog::scan(vec![root_of(&root)], 1).view(&SessionSkillOverride::default());
    let bundle = view.bundles.iter().find(|b| b.name == "quill").unwrap();
    assert_eq!(bundle.display_name, "Quill");
    assert_eq!(bundle.description.as_deref(), Some("Notes in one voice."));
    assert_eq!(
        bundle.summary, None,
        "a description makes the README unread"
    );
    assert_eq!(bundle.removal, Removal::None);
    assert!(!serde_json::to_string(&view)
        .unwrap()
        .contains(README_MARKER));

    let own = SkillRoot {
        path: root.clone(),
        source: SkillSource::new(SkillSourceKind::Biorouter, None),
    };
    let view = SkillCatalog::scan(vec![own], 1).view(&SessionSkillOverride::default());
    let bundle = view.bundles.iter().find(|b| b.name == "quill").unwrap();
    assert_eq!(bundle.removal, Removal::Folder);

    // The removal refusal reads the same test as this classification
    // (`is_plugin_folder`): the plugin folder is one, and a single skill
    // that carries a manifest beside its SKILL.md is not, so it keeps its
    // Remove (`a_plugin_folder_outside_biorouters_root_is_never_removed`).
    assert!(crate::agents::skill_catalog::is_plugin_folder(&plugin));
    let single = root.join("single");
    write_skill(&single, "single", "x");
    fs::create_dir_all(single.join(".claude-plugin")).unwrap();
    fs::write(single.join(".claude-plugin/plugin.json"), "{}").unwrap();
    assert!(!crate::agents::skill_catalog::is_plugin_folder(&single));
    let view = SkillCatalog::scan(vec![root_of(&root)], 2).view(&SessionSkillOverride::default());
    let row = view.skills.iter().find(|s| s.name == "single").unwrap();
    assert_eq!(
        (row.bundle.as_deref(), row.removal),
        (None, Removal::Folder)
    );

    // A plugin folder that Biorouter did not install is named only by each
    // skill's own folder, never as a package root that holds its README.
    let load = SkillsClient::skill_load_text(&skills["quill-mail"], None);
    assert!(!load.contains("Package root"), "{load}");
    assert!(load.contains("Paths that start with ../"), "{load}");
}
