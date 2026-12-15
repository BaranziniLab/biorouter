//! Skill bundles found on disk, and the one spelling each switch saves.
//!
//! A **bundle** is one catalog entry that holds several skills. Biorouter has
//! always read two kinds, a folder of skill folders (`<root>/<id>/<x>/SKILL.md`)
//! and an installed package (`biorouter-package.json`). This module adds the
//! two kinds people already keep their skills in
//! (`docs/extensions/skill-catalog.md`, "Bundles"):
//!
//! - a **plugin folder**: `.claude-plugin/plugin.json` or
//!   `.codex-plugin/plugin.json` with its skills in `skills/<x>/SKILL.md`;
//! - **links into one folder**: several links in one skills root, each to a
//!   skill folder, all of them siblings in one real folder P. Biorouter groups
//!   them when P shows it is one thing (a plugin manifest, or a member named
//!   after P). Claude Code and Codex keep such links as separate skills; this
//!   grouping is Biorouter's own.
//!
//! It also holds the **choice**: the exact text a switch saves for a skill or
//! a bundle. A links bundle's member keeps its bare name, so the bundle saves
//! `<id>/`; a folder bundle saves its bare id, so a member named after it saves
//! `<id>/<name>`. Every reader and writer goes through [`ChoiceIndex`], so the
//! two never have to be spelled by hand.
//!
//! ⚠ Nothing here opens a file in a bundle folder other than the evidence it
//! names (`SKILL.md`, `.git`, the two manifests) and, for the person's screen
//! only, the first sentence of a `README.md`. Loose files beside the skills
//! (a `corpus/` folder of private mail, say) are never listed, read or sent.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use super::skills_extension::Skill;

/// The two plugin manifest files, relative to a plugin folder.
pub const PLUGIN_MANIFESTS: [&str; 2] = [".claude-plugin/plugin.json", ".codex-plugin/plugin.json"];

const MANIFEST_CAP: u64 = 256 * 1024;
const README_CAP: u64 = 64 * 1024;
const SUMMARY_CHARS: usize = 200;

/// Biorouter's own temporary folders in a skills root (staging, replaced and
/// removing folders), which discovery never reads. Other names that start
/// with a dot are read as they always were.
pub fn is_temporary_name(name: &str) -> bool {
    name.starts_with(".br-")
}

/// `path` with links followed and, on Windows, the `\\?\` prefix removed. The
/// path itself when it cannot be resolved (a root that does not exist).
pub fn real_path(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A path folded for comparison: case is folded where the file system
/// usually ignores it (macOS and Windows).
fn folded(path: &Path) -> PathBuf {
    if cfg!(any(target_os = "macos", windows)) {
        PathBuf::from(path.to_string_lossy().to_lowercase())
    } else {
        path.to_path_buf()
    }
}

/// `child` is `parent` or inside it, comparing folded paths.
pub fn is_inside(child: &Path, parent: &Path) -> bool {
    folded(child).starts_with(folded(parent))
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    folded(a) == folded(b)
}

fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// A regular file at `path` that is not a link, read without following links
/// and without blocking. `whole` refuses a file larger than `cap`; otherwise
/// only its first `cap` bytes are read. `None` on any error, and nothing of the
/// content is logged.
pub(crate) fn read_small_regular_file(path: &Path, cap: u64, whole: bool) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a link itself, never its target.
        options.custom_flags(0x0020_0000);
    }
    let file = options.open(path).ok()?;
    let opened = file.metadata().ok()?;
    if !opened.is_file() || (whole && opened.len() > cap) {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(cap).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// `dir` has a plugin manifest that is a regular file.
pub fn has_plugin_manifest(dir: &Path) -> bool {
    PLUGIN_MANIFESTS.iter().any(|relative| {
        std::fs::symlink_metadata(dir.join(relative)).is_ok_and(|meta| meta.file_type().is_file())
    })
}

/// What a plugin manifest says about its bundle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BundleManifest {
    pub name: Option<String>,
    pub display_name: Option<String>,
    pub description: Option<String>,
}

/// The first plugin manifest in `dir` that reads, Claude's before Codex's.
pub fn read_bundle_manifest(dir: &Path) -> Option<BundleManifest> {
    PLUGIN_MANIFESTS.iter().find_map(|relative| {
        let bytes = read_small_regular_file(&dir.join(relative), MANIFEST_CAP, true)?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let text = |value: Option<&serde_json::Value>| {
            value
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
        };
        Some(BundleManifest {
            name: text(value.get("name")),
            display_name: text(value.pointer("/interface/displayName"))
                .or_else(|| text(value.get("displayName"))),
            description: text(value.get("description")),
        })
    })
}

/// The first sentence of `dir/README.md` as plain text, at most 200
/// characters. For the person's screen only: never put it in anything a model
/// reads, a log or an export.
pub fn readme_sentence(dir: &Path) -> Option<String> {
    let bytes = read_small_regular_file(&dir.join("README.md"), README_CAP, false)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut in_comment = false;
    let mut in_fence = false;
    let mut paragraph = String::new();
    for line in text.lines() {
        let line = line.trim();
        if in_comment {
            in_comment = !line.contains("-->");
            continue;
        }
        if line.starts_with("```") || line.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        if line.starts_with("<!--") {
            in_comment = !line.contains("-->");
            continue;
        }
        if line.is_empty() {
            if paragraph.is_empty() {
                continue;
            }
            break;
        }
        let skipped = line.starts_with('#')
            || line.starts_with('>')
            || line.starts_with('<')
            || line.starts_with("![")
            || line.starts_with("[![")
            || line.starts_with('|')
            || line.starts_with("---")
            || line.starts_with("===");
        if skipped {
            if paragraph.is_empty() {
                continue;
            }
            break;
        }
        if !paragraph.is_empty() {
            paragraph.push(' ');
        }
        paragraph.push_str(line);
    }
    let plain = plain_markdown(&paragraph);
    let sentence = match plain.split_once(". ") {
        Some((head, _)) => format!("{head}."),
        None => plain,
    };
    let sentence: String = sentence.trim().chars().take(SUMMARY_CHARS).collect();
    (!sentence.is_empty()).then_some(sentence)
}

/// `[text](url)` becomes `text`; `*` emphasis and code marks are dropped. An
/// underscore stays, since it is as often part of a name.
fn plain_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ']' if chars.peek() == Some(&'(') => {
                for next in chars.by_ref() {
                    if next == ')' {
                        break;
                    }
                }
            }
            '[' | '*' | '`' => {}
            _ => out.push(c),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A link in a skills root that gave one skill, waiting to be grouped.
pub(crate) struct LinkCandidate {
    /// Index of the entry in the root's discovery list.
    pub index: usize,
    /// The skill folder the link resolves to.
    pub real: PathBuf,
}

/// Folders that are never one bundle: the person's own top folders.
fn is_forbidden_folder(folder: &Path, roots_real: &[PathBuf]) -> bool {
    if folder.parent().is_none() {
        return true;
    }
    if roots_real.iter().any(|root| same_path(root, folder)) {
        return true;
    }
    if let Some(home) = crate::config::paths::Paths::home_dir() {
        let home = real_path(&home);
        if same_path(&home, folder) {
            return true;
        }
        for top in ["Desktop", "Documents", "Downloads"] {
            if same_path(&real_path(&home.join(top)), folder) {
                return true;
            }
        }
    }
    false
}

/// An id a bundle can use: a manifest's name passes only when it is one plain
/// word of a folder name.
fn usable_id(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_whitespace)
}

/// Group the links of one skills root into bundles
/// (`docs/extensions/skill-catalog.md`, "Links into one folder"). Members get
/// the bundle's id in `bundle_name` and its real folder in
/// `links_bundle_dir`; every other link stays a single skill. Returns the ids
/// it formed. `taken` holds the ids no group may use.
pub(crate) fn group_links(
    root: &Path,
    roots_real: &[PathBuf],
    found: &mut [Vec<Skill>],
    candidates: &[LinkCandidate],
    taken: &HashSet<String>,
) -> Vec<String> {
    let root_real = real_path(root);
    let mut groups: BTreeMap<PathBuf, Vec<&LinkCandidate>> = BTreeMap::new();
    for candidate in candidates {
        let real = &candidate.real;
        // The root itself or an ancestor of it, inside any skills root, or
        // nothing to group under: stays single.
        if is_inside(&root_real, real) || roots_real.iter().any(|r| is_inside(real, r)) {
            continue;
        }
        let Some(mut folder) = real.parent().map(Path::to_path_buf) else {
            continue;
        };
        if folder.file_name().is_some_and(|name| name == "skills") {
            match folder.parent() {
                Some(up) if has_plugin_manifest(up) => folder = up.to_path_buf(),
                _ => continue,
            }
        }
        groups.entry(folder).or_default().push(candidate);
    }

    let mut formed = Vec::new();
    let mut used: HashSet<String> = taken.clone();
    for (folder, members) in groups {
        let mut reals: Vec<String> = members
            .iter()
            .map(|m| folded(&m.real).to_string_lossy().into_owned())
            .collect();
        reals.sort();
        reals.dedup();
        if reals.len() < 2
            || folder.join("SKILL.md").exists()
            || is_forbidden_folder(&folder, roots_real)
        {
            continue;
        }
        let manifest = read_bundle_manifest(&folder);
        if manifest.is_none() && std::fs::symlink_metadata(folder.join(".git")).is_ok() {
            continue;
        }
        let Some(folder_name) = folder.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let id = manifest
            .as_ref()
            .and_then(|m| m.name.clone())
            .filter(|name| usable_id(name))
            .unwrap_or_else(|| folder_name.clone());
        let namesake = members.iter().any(|m| {
            m.real
                .file_name()
                .is_some_and(|n| n.to_string_lossy() == folder_name)
                || found[m.index].first().is_some_and(|skill| {
                    skill.metadata.name == id || skill.metadata.name == folder_name
                })
        });
        if (manifest.is_none() && !namesake) || used.contains(&id) {
            continue;
        }
        for member in &members {
            let Some(skill) = found[member.index].first_mut() else {
                continue;
            };
            skill.bundle_name = Some(id.clone());
            skill.links_bundle_dir = Some(folder.clone());
            // A file the skill links out to, inside P but outside its own
            // folder, is never listed: that is how `../corpus` would reach a
            // model.
            let own = member.real.clone();
            skill.supporting_files.retain(|file| {
                let file = real_path(file);
                !is_inside(&file, &folder) || is_inside(&file, &own)
            });
        }
        used.insert(id.clone());
        formed.push(id);
    }
    formed
}

/// The paths whose change regroups a links folder: the folder and each piece
/// of evidence, present or not.
pub fn evidence_paths(folder: &Path) -> Vec<PathBuf> {
    let mut paths = vec![
        folder.to_path_buf(),
        folder.join("SKILL.md"),
        folder.join(".git"),
    ];
    paths.extend(
        PLUGIN_MANIFESTS
            .iter()
            .map(|relative| folder.join(relative)),
    );
    paths
}

/// The folder a single linked skill resolves into, when it is one: the folder
/// a links group would be read from.
pub fn link_parent(skill_dir: &Path) -> Option<PathBuf> {
    if !is_link(skill_dir) {
        return None;
    }
    real_path(skill_dir).parent().map(Path::to_path_buf)
}

// ---------------------------------------------------------------------------
// Choices.
// ---------------------------------------------------------------------------

/// What a switch names, resolved against the installed skills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchTarget {
    Skill {
        name: String,
        choice: String,
        /// The choice of the bundle it sits in.
        bundle: Option<String>,
    },
    Bundle {
        id: String,
        choice: String,
        links: bool,
        /// Each member's choice, in name order.
        members: Vec<String>,
    },
}

impl SwitchTarget {
    pub fn choice(&self) -> &str {
        match self {
            Self::Skill { choice, .. } | Self::Bundle { choice, .. } => choice,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct BundleChoice {
    id: String,
    links: bool,
    /// (name, choice), in name order.
    members: Vec<(String, String)>,
}

/// The saved spelling of every skill and bundle among one set of skills.
#[derive(Debug, Clone, Default)]
pub struct ChoiceIndex {
    /// Skill name → (choice, bundle id, bundle choice).
    by_name: HashMap<String, (String, Option<String>, Option<String>)>,
    /// Skill choice → skill name.
    skill_choices: HashMap<String, String>,
    /// Bundle choice → bundle.
    bundles: BTreeMap<String, BundleChoice>,
    /// Bundle id → its choice (the first, when two kinds share an id).
    bundle_ids: BTreeMap<String, String>,
}

impl ChoiceIndex {
    pub fn new(skills: &HashMap<String, Skill>) -> Self {
        Self::from_parts(skills.values().map(|skill| {
            (
                skill.metadata.name.clone(),
                skill.bundle_name.clone(),
                skill.links_bundle_dir.is_some(),
            )
        }))
    }

    /// The index over `(name, bundle id, in a links bundle)` rows, for a
    /// caller that holds rows rather than [`Skill`]s (the CLI).
    pub fn from_parts(rows: impl IntoIterator<Item = (String, Option<String>, bool)>) -> Self {
        let mut rows: Vec<(String, Option<String>, bool)> = rows.into_iter().collect();
        rows.sort();
        let mut index = Self::default();
        for (name, bundle, links) in rows {
            let choice = match &bundle {
                Some(id) if !links && *id == name => format!("{id}/{name}"),
                _ => name.clone(),
            };
            let bundle_choice = bundle.as_ref().map(|id| match links {
                true => format!("{id}/"),
                false => id.clone(),
            });
            if let (Some(id), Some(bundle_choice)) = (&bundle, &bundle_choice) {
                let entry = index
                    .bundles
                    .entry(bundle_choice.clone())
                    .or_insert_with(|| BundleChoice {
                        id: id.clone(),
                        links,
                        members: Vec::new(),
                    });
                entry.members.push((name.clone(), choice.clone()));
                index
                    .bundle_ids
                    .entry(id.clone())
                    .or_insert_with(|| bundle_choice.clone());
            }
            index.skill_choices.insert(choice.clone(), name.clone());
            index.by_name.insert(name, (choice, bundle, bundle_choice));
        }
        index
    }

    /// The choice of the skill `name` and of its bundle. A name the index
    /// does not hold, or one in another bundle, is returned as it came.
    pub fn choice_of(&self, name: &str, bundle: Option<&str>) -> (String, Option<String>) {
        match self.by_name.get(name) {
            Some((choice, id, bundle_choice)) if id.as_deref() == bundle => {
                (choice.clone(), bundle_choice.clone())
            }
            _ => (name.to_string(), bundle.map(str::to_string)),
        }
    }

    /// The choice of the bundle `id`, when one of that id is installed.
    pub fn bundle_choice(&self, id: &str) -> Option<&str> {
        self.bundle_ids.get(id).map(String::as_str)
    }

    /// A saved entry as the catalog spells it now: `<id>/` and `<id>/<member>`
    /// are read for every kind of bundle. An entry the index does not know is
    /// kept exactly as it is, never pruned.
    pub fn canonical(&self, entry: &str) -> String {
        if self.skill_choices.contains_key(entry) || self.bundles.contains_key(entry) {
            return entry.to_string();
        }
        match self.spelling(entry) {
            Some(target) => target.choice().to_string(),
            None => entry.to_string(),
        }
    }

    fn bundle_target(&self, choice: &str) -> Option<SwitchTarget> {
        let bundle = self.bundles.get(choice)?;
        Some(SwitchTarget::Bundle {
            id: bundle.id.clone(),
            choice: choice.to_string(),
            links: bundle.links,
            members: bundle.members.iter().map(|(_, c)| c.clone()).collect(),
        })
    }

    /// The whole bundle `id`, when one of that id is installed.
    pub fn bundle_target_by_id(&self, id: &str) -> Option<SwitchTarget> {
        let choice = self.bundle_choice(id)?.to_string();
        self.bundle_target(&choice)
    }

    /// The skill `name`, when it is installed.
    pub fn skill_target(&self, name: &str) -> Option<SwitchTarget> {
        let (choice, _, bundle) = self.by_name.get(name)?;
        Some(SwitchTarget::Skill {
            name: name.to_string(),
            choice: choice.clone(),
            bundle: bundle.clone(),
        })
    }

    /// `<id>/`, `<id>/<member>` or `<id>:<member>`.
    fn spelling(&self, text: &str) -> Option<SwitchTarget> {
        if let Some(id) = text.strip_suffix('/') {
            if !id.contains('/') {
                return self.bundle_target(self.bundle_choice(id)?);
            }
        }
        let (id, member) = text.split_once('/').or_else(|| text.split_once(':'))?;
        let (_, member_bundle, _) = self.by_name.get(member)?;
        (member_bundle.as_deref() == Some(id))
            .then(|| self.skill_target(member))
            .flatten()
    }

    /// What a saved or sent choice names: the exact choice of a skill or a
    /// bundle first, then the spellings. The HTTP route and the CLI's
    /// machine-wide writer read entries this way.
    pub fn resolve_choice(&self, text: &str) -> Option<SwitchTarget> {
        if let Some(name) = self.skill_choices.get(text) {
            return self.skill_target(name);
        }
        if self.bundles.contains_key(text) {
            return self.bundle_target(text);
        }
        self.spelling(text)
    }

    /// What a name a model typed means: the skill first, then a spelling,
    /// then a bundle by its id. So `superpowers` is the skill of that name
    /// when one is installed, and `superpowers/` the whole bundle.
    pub fn resolve_typed(&self, text: &str) -> Option<SwitchTarget> {
        if let Some(target) = self.skill_target(text) {
            return Some(target);
        }
        if let Some(target) = self.spelling(text) {
            return Some(target);
        }
        if let Some(choice) = self.bundle_choice(text) {
            return self.bundle_target(choice);
        }
        self.resolve_choice(text)
    }

    /// The per-chat write for these switches: names to clear from both lists
    /// first, then to add and to remove (`docs/extensions/skill-catalog.md`,
    /// "Two scopes").
    pub fn session_write(&self, switches: &[(SwitchTarget, bool)]) -> SessionWrite {
        let mut write = SessionWrite::default();
        for (target, on) in switches {
            match target {
                SwitchTarget::Skill { choice, .. } => {
                    if *on {
                        write.add.push(choice.clone());
                    } else {
                        write.remove.push(choice.clone());
                    }
                }
                SwitchTarget::Bundle {
                    id,
                    choice,
                    links,
                    members,
                } => {
                    write.clear.extend(members.iter().cloned());
                    // Spellings saved by hand or by an older writer.
                    write.clear.push(format!("{id}/"));
                    write
                        .clear
                        .extend(self.member_spellings(choice).map(|s| format!("{id}/{s}")));
                    write.clear.retain(|name| name != choice);
                    if *on {
                        write.add.push(choice.clone());
                    } else {
                        write.remove.push(choice.clone());
                        if *links {
                            // Kept off if the group ever dissolves, and in
                            // versions that do not read `<id>/`.
                            write.remove.extend(members.iter().cloned());
                        }
                    }
                }
            }
        }
        for list in [&mut write.clear, &mut write.add, &mut write.remove] {
            let mut seen = HashSet::new();
            list.retain(|name| seen.insert(name.clone()));
        }
        write
    }

    fn member_spellings(&self, bundle_choice: &str) -> impl Iterator<Item = &str> {
        self.bundles
            .get(bundle_choice)
            .into_iter()
            .flat_map(|bundle| bundle.members.iter().map(|(name, _)| name.as_str()))
    }

    /// `skills-config.json`'s `disabled[]` after one machine-wide switch, as
    /// the desktop and the CLI both write it. The cases they share are
    /// `skill_choice_cases.json`.
    pub fn machine_write(
        &self,
        disabled: &[String],
        target: &SwitchTarget,
        on: bool,
    ) -> Vec<String> {
        let canon: Vec<String> = disabled.iter().map(|entry| self.canonical(entry)).collect();
        let mut keep: Vec<(String, String)> = disabled.iter().cloned().zip(canon).collect();
        let has =
            |keep: &Vec<(String, String)>, choice: &str| keep.iter().any(|(_, c)| c == choice);
        let drop =
            |keep: &mut Vec<(String, String)>, choice: &str| keep.retain(|(_, c)| c != choice);
        let push = |keep: &mut Vec<(String, String)>, choice: &str| {
            if !keep.iter().any(|(_, c)| c == choice) {
                keep.push((choice.to_string(), choice.to_string()));
            }
        };
        match target {
            SwitchTarget::Skill { choice, bundle, .. } => {
                if on {
                    drop(&mut keep, choice);
                    if let Some(bundle) = bundle {
                        if has(&keep, bundle) {
                            drop(&mut keep, bundle);
                            if let Some(SwitchTarget::Bundle { members, .. }) =
                                self.bundle_target(bundle)
                            {
                                for member in members.iter().filter(|m| *m != choice) {
                                    push(&mut keep, member);
                                }
                            }
                        }
                    }
                } else if !bundle.as_deref().is_some_and(|b| has(&keep, b)) {
                    push(&mut keep, choice);
                }
            }
            SwitchTarget::Bundle {
                choice,
                links,
                members,
                ..
            } => {
                for member in members {
                    drop(&mut keep, member);
                }
                drop(&mut keep, choice);
                if !on {
                    push(&mut keep, choice);
                    if *links {
                        for member in members {
                            push(&mut keep, member);
                        }
                    }
                }
            }
        }
        keep.into_iter().map(|(entry, _)| entry).collect()
    }
}

/// One per-chat write: clear these from both lists, then add and remove.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionWrite {
    pub clear: Vec<String>,
    pub add: Vec<String>,
    pub remove: Vec<String>,
}

// ---------------------------------------------------------------------------
// Slash commands.
// ---------------------------------------------------------------------------

/// A name that can follow `/` as one word.
fn typeable(name: &str) -> bool {
    !name.is_empty()
        && !name
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '\\' | ':'))
}

/// A word Biorouter's own commands, reserved words or the person's workflows
/// already answer to.
pub fn is_taken_command(word: &str) -> bool {
    word.eq_ignore_ascii_case("crew")
        || crate::slash_commands::is_reserved_workflow_command(word)
        || crate::slash_commands::list_commands()
            .iter()
            .any(|mapping| {
                mapping
                    .command
                    .trim_start_matches('/')
                    .eq_ignore_ascii_case(word)
            })
}

/// The command that loads one skill: `/name`, `/<bundle>:<name>` when the
/// name is taken by a command or a workflow, `/skill:<name>` for a single
/// skill in that case, and `None` when the name cannot be typed.
pub fn slash_for(name: &str, bundle: Option<&str>, taken: &dyn Fn(&str) -> bool) -> Option<String> {
    if !typeable(name) {
        return None;
    }
    if !taken(name) {
        return Some(format!("/{name}"));
    }
    match bundle {
        Some(bundle) if typeable(bundle) => Some(format!("/{bundle}:{name}")),
        _ => Some(format!("/skill:{name}")),
    }
}

/// The skill a message's first word names as a command, for `loadSkill`: the
/// skill's name, or `<id>/` for a bundle. Only `/`, an exact name and then a
/// space or the end count, so `/Users/x` and `/tmp` are plain text. A command,
/// a reserved word or a workflow of that name wins, and `execute_command` has
/// answered those before this is asked.
///
/// The catalog is read only for a message that starts with `/` and a word, so
/// an ordinary message costs nothing and never starts a scan deep in a turn.
pub fn resolve_skill_command(text: &str) -> Option<String> {
    command_token(text)?;
    let skills = crate::agents::skill_catalog::current().skills();
    resolve_skill_command_with(text, &skills, &is_taken_command)
}

/// The first word of `text` after a leading `/`, when it could name a skill.
fn command_token(text: &str) -> Option<&str> {
    let rest = text.trim_start().strip_prefix('/')?;
    let token = rest.split(char::is_whitespace).next()?;
    (!token.is_empty() && !token.contains(['/', '\\'])).then_some(token)
}

pub(crate) fn resolve_skill_command_with(
    text: &str,
    skills: &HashMap<String, Skill>,
    taken: &dyn Fn(&str) -> bool,
) -> Option<String> {
    let token = command_token(text)?;
    if let Some((bundle, member)) = token.split_once(':') {
        if ["skill", "ext", "kb"].contains(&bundle) || member.is_empty() {
            return None;
        }
        return skills
            .get(member)
            .filter(|skill| skill.bundle_name.as_deref() == Some(bundle))
            .map(|skill| skill.metadata.name.clone());
    }
    if taken(token) {
        return None;
    }
    if skills.contains_key(token) {
        return Some(token.to_string());
    }
    skills
        .values()
        .any(|skill| skill.bundle_name.as_deref() == Some(token))
        .then(|| format!("{token}/"))
}

#[cfg(test)]
#[path = "skill_bundles_tests.rs"]
mod tests;
