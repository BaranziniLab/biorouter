//! The supporting files Biorouter ships beside its built-in skills.
//!
//! Every file under `<skill>/references/` in `builtin_skills/` is compiled
//! into the binary through one `include_dir!` and appended, as text, to the
//! skill's body under "Shipped supporting files" whenever the skill is served
//! from its seeded place. Shipping a page is adding the file: there is no
//! table to edit and no digest to pin. The budget the folder is held to
//! (lines per `SKILL.md`, bytes per file and per skill, nothing executable)
//! is checked by the tests below against the same embedded tree the binary
//! carries.
//!
//! Nothing here writes to disk. The seeder writes one `SKILL.md` per skill,
//! so these files reach the model only as text.

use include_dir::{include_dir, Dir, File};

use super::Skill;

/// Every file under `builtin_skills/`, as this binary carries it.
///
/// ⚠ Not the parent module's `BUILTIN_SKILLS`, the table of flat Contexts
/// and their `SKILL.md` text. This is the whole folder, Contexts, knowledge
/// skills and supporting files alike.
///
/// `include_dir!` reads each file through `include_bytes!`, so editing a file
/// rebuilds the crate, but a file ADDED since the last build is not seen until
/// something else rebuilds it. A clean build, which CI and a release are, always
/// sees it, and `the_embedded_skills_match_the_source_tree` fails on a stale
/// incremental one.
static BUILTIN_SKILLS: Dir<'static> = include_dir!("$CARGO_MANIFEST_DIR/src/agents/builtin_skills");

/// The folder under a skill whose files are served as its supporting text.
const REFERENCES: &str = "references";

/// Append the shipped supporting files of the built-in skill `name` to its
/// body. The caller has already established that the skill is served from its
/// seeded place, from the text this binary carries.
pub(super) fn append_text(skill: &mut Skill, name: &str) {
    if let Some(text) = supporting_text(&BUILTIN_SKILLS, name) {
        skill.body.push_str(&text);
    }
}

/// The "Shipped supporting files" section of `skill` in `tree`, or `None` when
/// it ships none. Pages are in path order, a folder down included, each under a
/// heading naming its path from the skill's folder. A file that is not UTF-8 is
/// left out here and refused by the budget test.
fn supporting_text<'a>(tree: &'a Dir<'a>, skill: &str) -> Option<String> {
    let folder = tree.get_dir(format!("{skill}/{REFERENCES}"))?;
    let mut files = Vec::new();
    collect_files(folder, &mut files);
    let mut pages: Vec<(String, &str)> = files
        .into_iter()
        .filter_map(|file| {
            let relative = file.path().strip_prefix(skill).ok()?;
            let relative = relative.to_string_lossy().replace('\\', "/");
            Some((relative, file.contents_utf8()?))
        })
        .collect();
    if pages.is_empty() {
        return None;
    }
    pages.sort();
    let mut text = String::from("\n\n## Shipped supporting files");
    for (relative, contents) in pages {
        text.push_str("\n\n### ");
        text.push_str(&relative);
        text.push_str("\n\n");
        text.push_str(contents);
    }
    Some(text)
}

/// Every file in `folder` and the folders below it.
fn collect_files<'a>(folder: &'a Dir<'a>, files: &mut Vec<&'a File<'a>>) {
    files.extend(folder.files());
    for child in folder.dirs() {
        collect_files(child, files);
    }
}

/// A built-in skill that ships supporting files, and a heading only those
/// files carry, for tests that must not name a skill.
#[cfg(test)]
pub(super) fn a_skill_with_references() -> (&'static str, &'static str) {
    BUILTIN_SKILLS
        .dirs()
        .find_map(|skill| {
            let name = skill.path().to_str()?;
            let own = skill
                .get_file(format!("{name}/SKILL.md"))?
                .contents_utf8()?;
            let references = skill.get_dir(format!("{name}/{REFERENCES}"))?;
            let mut files = Vec::new();
            collect_files(references, &mut files);
            files.sort_by_key(|file| file.path());
            files
                .into_iter()
                .find_map(|file| {
                    file.contents_utf8()?
                        .lines()
                        .find(|line| line.starts_with('#') && !own.contains(line))
                })
                .map(|line| (name, line))
        })
        .expect("a built-in skill ships a supporting file with a heading of its own")
}

#[cfg(test)]
mod tests {
    use super::*;
    use include_dir::DirEntry;
    use std::collections::BTreeMap;
    use std::path::Path;

    /// The budget every built-in skill is held to. The line count is the one
    /// `docs/extensions/skill-catalog.md` records.
    const MAX_SKILL_LINES: usize = 500;
    const MAX_FILE_BYTES: usize = 64 * 1024;
    const MAX_SKILL_BYTES: usize = 256 * 1024;
    const EXECUTABLE_EXTENSIONS: &[&str] = &["sh", "py", "js"];

    fn every_file<'a>(tree: &'a Dir<'a>) -> Vec<&'a File<'a>> {
        let mut files = Vec::new();
        collect_files(tree, &mut files);
        files
    }

    fn display(path: &Path) -> String {
        path.to_string_lossy().replace('\\', "/")
    }

    /// Every way `tree` breaks the budget, one line each, each starting with
    /// the path it is about. Empty when the tree fits.
    fn budget_problems<'a>(tree: &'a Dir<'a>) -> Vec<String> {
        let mut problems = Vec::new();
        for file in every_file(tree) {
            let path = display(file.path());
            let extension = file
                .path()
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or("");
            if EXECUTABLE_EXTENSIONS
                .iter()
                .any(|refused| extension.eq_ignore_ascii_case(refused))
            {
                problems.push(format!("{path}: a .{extension} file is executable"));
            }
            if file.contents().starts_with(b"#!") {
                problems.push(format!("{path}: starts with #!, so it is executable"));
            }
        }
        for file in tree.files() {
            problems.push(format!(
                "{}: a file outside every skill folder",
                display(file.path())
            ));
        }
        for skill in tree.dirs() {
            let name = display(skill.path());
            let own = format!("{name}/SKILL.md");
            match skill.get_file(&own).map(File::contents_utf8) {
                None => problems.push(format!("{name}: no SKILL.md")),
                Some(None) => problems.push(format!("{own}: not UTF-8")),
                Some(Some(text)) => {
                    let lines = text.lines().count();
                    if lines > MAX_SKILL_LINES {
                        problems.push(format!("{own}: {lines} lines, over {MAX_SKILL_LINES}"));
                    }
                }
            }
            let served = format!("{name}/{REFERENCES}/");
            let mut total = 0;
            for file in every_file(skill) {
                let path = display(file.path());
                if path == own {
                    continue;
                }
                if !path.starts_with(&served) {
                    problems.push(format!(
                        "{path}: outside {REFERENCES}/, so it is never served"
                    ));
                }
                if file.contents_utf8().is_none() {
                    problems.push(format!("{path}: not UTF-8"));
                }
                let bytes = file.contents().len();
                if bytes > MAX_FILE_BYTES {
                    problems.push(format!("{path}: {bytes} bytes, over {MAX_FILE_BYTES}"));
                }
                total += bytes;
            }
            if total > MAX_SKILL_BYTES {
                problems.push(format!(
                    "{name}: {total} bytes of supporting files, over {MAX_SKILL_BYTES}"
                ));
            }
        }
        problems
    }

    const EXAMPLE_SKILL: &[u8] =
        b"---\nname: example-guide\ndescription: An invented skill for these tests.\n---\n\nRead the pages below.\n";

    /// One invented skill: a SKILL.md, a stray file beside it, and two
    /// reference pages, one of them a folder down. No table names any of them.
    static EXAMPLE_TREE: Dir<'static> = Dir::new("", {
        const ENTRIES: &[DirEntry<'static>] = &[DirEntry::Dir(Dir::new("example-guide", {
            const ENTRIES: &[DirEntry<'static>] = &[
                DirEntry::File(File::new("example-guide/SKILL.md", EXAMPLE_SKILL)),
                DirEntry::File(File::new("example-guide/notes.md", b"Never served.\n")),
                DirEntry::Dir(Dir::new("example-guide/references", {
                    const ENTRIES: &[DirEntry<'static>] = &[
                        DirEntry::File(File::new(
                            "example-guide/references/new-page.md",
                            b"# A new page\n\nADDED-WITHOUT-A-TABLE\n",
                        )),
                        DirEntry::Dir(Dir::new("example-guide/references/deeper", {
                            const ENTRIES: &[DirEntry<'static>] = &[DirEntry::File(File::new(
                                "example-guide/references/deeper/second-page.md",
                                b"# A second page\n\nNESTED-PAGE\n",
                            ))];
                            ENTRIES
                        })),
                    ];
                    ENTRIES
                })),
            ];
            ENTRIES
        }))];
        ENTRIES
    });

    const TOOLS_SKILL: &[u8] =
        b"---\nname: example-tools\ndescription: An invented skill for these tests.\n---\n\nBody.\n";

    static EXECUTABLE_TREE: Dir<'static> = Dir::new("", {
        const ENTRIES: &[DirEntry<'static>] = &[DirEntry::Dir(Dir::new("example-tools", {
            const ENTRIES: &[DirEntry<'static>] = &[
                DirEntry::File(File::new("example-tools/SKILL.md", TOOLS_SKILL)),
                DirEntry::Dir(Dir::new("example-tools/references", {
                    const ENTRIES: &[DirEntry<'static>] = &[
                        DirEntry::File(File::new("example-tools/references/run.sh", b"echo run\n")),
                        DirEntry::File(File::new(
                            "example-tools/references/tool.py",
                            b"print(1)\n",
                        )),
                        DirEntry::File(File::new("example-tools/references/app.js", b"void 0;\n")),
                        DirEntry::File(File::new(
                            "example-tools/references/launcher",
                            b"#!/bin/sh\necho run\n",
                        )),
                        DirEntry::File(File::new(
                            "example-tools/references/plain.md",
                            b"# Plain text\n",
                        )),
                    ];
                    ENTRIES
                })),
            ];
            ENTRIES
        }))];
        ENTRIES
    });

    const SMALL_SKILL: &[u8] =
        b"---\nname: example\ndescription: An invented skill for these tests.\n---\n\nBody.\n";
    const SIXTY_KIB: &[u8] = &[b'a'; 60 * 1024];

    /// One invented skill per way to break the budget, and one loose file.
    static OVER_BUDGET_TREE: Dir<'static> = Dir::new("", {
        const ENTRIES: &[DirEntry<'static>] = &[
            DirEntry::File(File::new("loose.md", b"# Loose\n")),
            DirEntry::Dir(Dir::new("example-long", {
                const ENTRIES: &[DirEntry<'static>] = &[DirEntry::File(File::new(
                    "example-long/SKILL.md",
                    &[b'\n'; 501],
                ))];
                ENTRIES
            })),
            DirEntry::Dir(Dir::new("example-large", {
                const ENTRIES: &[DirEntry<'static>] = &[
                    DirEntry::File(File::new("example-large/SKILL.md", SMALL_SKILL)),
                    DirEntry::Dir(Dir::new("example-large/references", {
                        const ENTRIES: &[DirEntry<'static>] = &[DirEntry::File(File::new(
                            "example-large/references/large.md",
                            &[b'a'; 64 * 1024 + 1],
                        ))];
                        ENTRIES
                    })),
                ];
                ENTRIES
            })),
            DirEntry::Dir(Dir::new("example-heavy", {
                const ENTRIES: &[DirEntry<'static>] = &[
                    DirEntry::File(File::new("example-heavy/SKILL.md", SMALL_SKILL)),
                    DirEntry::Dir(Dir::new("example-heavy/references", {
                        const ENTRIES: &[DirEntry<'static>] = &[
                            DirEntry::File(File::new("example-heavy/references/1.md", SIXTY_KIB)),
                            DirEntry::File(File::new("example-heavy/references/2.md", SIXTY_KIB)),
                            DirEntry::File(File::new("example-heavy/references/3.md", SIXTY_KIB)),
                            DirEntry::File(File::new("example-heavy/references/4.md", SIXTY_KIB)),
                            DirEntry::File(File::new("example-heavy/references/5.md", SIXTY_KIB)),
                        ];
                        ENTRIES
                    })),
                ];
                ENTRIES
            })),
            DirEntry::Dir(Dir::new("example-binary", {
                const ENTRIES: &[DirEntry<'static>] = &[
                    DirEntry::File(File::new("example-binary/SKILL.md", SMALL_SKILL)),
                    DirEntry::Dir(Dir::new("example-binary/references", {
                        const ENTRIES: &[DirEntry<'static>] = &[DirEntry::File(File::new(
                            "example-binary/references/data.md",
                            &[0xff, 0xfe, 0x00],
                        ))];
                        ENTRIES
                    })),
                ];
                ENTRIES
            })),
            DirEntry::Dir(Dir::new("example-stray", {
                const ENTRIES: &[DirEntry<'static>] = &[
                    DirEntry::File(File::new("example-stray/SKILL.md", SMALL_SKILL)),
                    DirEntry::File(File::new("example-stray/notes.md", b"# Notes\n")),
                ];
                ENTRIES
            })),
        ];
        ENTRIES
    });

    /// A reference page is shipped by adding the file: no table lists it and
    /// no digest pins it. Pages are served in path order, a folder down as
    /// well, and nothing outside `references/` is served.
    #[test]
    fn a_new_reference_file_is_shipped_without_a_table_edit() {
        let text = supporting_text(&EXAMPLE_TREE, "example-guide")
            .expect("the invented skill ships two pages");
        assert!(
            text.starts_with("\n\n## Shipped supporting files"),
            "{text}"
        );
        let nested = text
            .find("\n\n### references/deeper/second-page.md\n\n")
            .expect("the page a folder down is served");
        let top = text
            .find("\n\n### references/new-page.md\n\n")
            .expect("the new page is served");
        assert!(nested < top, "the pages are not in path order: {text}");
        assert!(text.contains("ADDED-WITHOUT-A-TABLE"), "{text}");
        assert!(text.contains("NESTED-PAGE"), "{text}");
        assert!(
            !text.contains("Never served."),
            "a file outside references/ was served: {text}"
        );
        assert!(
            !text.contains("name: example-guide"),
            "the SKILL.md was served as a supporting file: {text}"
        );
        assert_eq!(supporting_text(&EXAMPLE_TREE, "example-missing"), None);

        // The real tree: every file under a built-in's references/ is served
        // with that skill, and a skill with none gets no section.
        let mut served = 0;
        for skill in BUILTIN_SKILLS.dirs() {
            let name = display(skill.path());
            let Some(references) = skill.get_dir(format!("{name}/{REFERENCES}")) else {
                assert_eq!(supporting_text(&BUILTIN_SKILLS, &name), None, "{name}");
                continue;
            };
            let text = supporting_text(&BUILTIN_SKILLS, &name)
                .unwrap_or_else(|| panic!("{name} ships references but serves none"));
            for file in every_file(references) {
                let relative = display(file.path().strip_prefix(&name).unwrap());
                assert!(
                    text.contains(&format!("\n\n### {relative}\n\n")),
                    "{relative} of {name} is not served"
                );
                assert!(
                    text.contains(file.contents_utf8().unwrap()),
                    "{relative} of {name} is not served whole"
                );
                served += 1;
            }
        }
        assert!(served > 0, "no built-in skill ships a reference page");
    }

    /// The binary carries exactly the files in the source folder, byte for
    /// byte, and each shipped `SKILL.md` is the text the seeder writes.
    ///
    /// `include_dir!` reads every file with `include_bytes!`, so an edit
    /// rebuilds the crate, but a file ADDED since the last build is not seen
    /// until something else does. A stale incremental build fails here; a
    /// clean build, which is what CI and a release do, never does.
    #[test]
    fn the_embedded_skills_match_the_source_tree() {
        fn walk(root: &Path, folder: &Path, found: &mut BTreeMap<String, Vec<u8>>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(root, &path, found);
                } else {
                    let relative = display(path.strip_prefix(root).unwrap());
                    found.insert(relative, std::fs::read(&path).unwrap());
                }
            }
        }
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/agents/builtin_skills");
        let mut on_disk = BTreeMap::new();
        walk(&source, &source, &mut on_disk);
        let embedded: BTreeMap<String, Vec<u8>> = every_file(&BUILTIN_SKILLS)
            .into_iter()
            .map(|file| (display(file.path()), file.contents().to_vec()))
            .collect();
        assert_eq!(
            embedded.keys().collect::<Vec<_>>(),
            on_disk.keys().collect::<Vec<_>>(),
            "a file was added to or removed from the folder since this crate was built"
        );
        for (path, bytes) in &on_disk {
            assert!(
                embedded[path] == *bytes,
                "{path} differs from its embedded copy"
            );
        }

        for (name, text) in crate::agents::skills_extension::shipped_skills() {
            let file = BUILTIN_SKILLS
                .get_file(format!("{name}/SKILL.md"))
                .unwrap_or_else(|| panic!("{name} is shipped but has no folder"));
            assert_eq!(file.contents(), text.as_bytes(), "{name}");
        }
    }

    /// Nothing executable ships beside a built-in skill: no `.sh`, `.py` or
    /// `.js` file and nothing that starts with `#!`, whatever its name.
    #[test]
    fn an_executable_supporting_file_is_refused() {
        let problems = budget_problems(&EXECUTABLE_TREE);
        for path in [
            "example-tools/references/run.sh",
            "example-tools/references/tool.py",
            "example-tools/references/app.js",
            "example-tools/references/launcher",
        ] {
            assert!(
                problems
                    .iter()
                    .any(|problem| problem.starts_with(&format!("{path}:"))),
                "{path} was not refused: {problems:?}"
            );
        }
        assert_eq!(problems.len(), 4, "{problems:?}");

        let real: Vec<_> = budget_problems(&BUILTIN_SKILLS)
            .into_iter()
            .filter(|problem| problem.contains("executable"))
            .collect();
        assert!(real.is_empty(), "{real:?}");
    }

    /// Every built-in skill fits the budget: a `SKILL.md` of at most
    /// [`MAX_SKILL_LINES`] lines, supporting files that are UTF-8 text of at
    /// most [`MAX_FILE_BYTES`] each and [`MAX_SKILL_BYTES`] together, all of
    /// them under `references/`, and no file loose at the top.
    #[test]
    fn every_builtin_skill_fits_the_budget() {
        let problems = budget_problems(&BUILTIN_SKILLS);
        assert!(
            problems.is_empty(),
            "the built-in skills break the budget:\n{}",
            problems.join("\n")
        );
        assert!(
            BUILTIN_SKILLS.dirs().count() > 0,
            "no built-in skill is embedded"
        );

        let over = budget_problems(&OVER_BUDGET_TREE);
        for expected in [
            "loose.md: a file outside every skill folder",
            "example-long/SKILL.md: 501 lines, over 500",
            "example-large/references/large.md: 65537 bytes, over 65536",
            "example-heavy: 307200 bytes of supporting files, over 262144",
            "example-binary/references/data.md: not UTF-8",
            "example-stray/notes.md: outside references/, so it is never served",
        ] {
            assert!(
                over.iter().any(|problem| problem == expected),
                "missing {expected:?} in {over:?}"
            );
        }
        assert_eq!(over.len(), 6, "{over:?}");
    }
}
