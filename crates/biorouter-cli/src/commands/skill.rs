//! `biorouter skill` subcommands — install a skill or skill package from a
//! `.zip` or a repository URL, list installed skills with their enabled state,
//! enable/disable a skill without removing it, and remove one.
//!
//! ⚠ **Install and remove go through
//! `biorouter::agents::skill_package`**, the one import pipeline the daemon,
//! the interface and the marketplace also use. This module used to carry its
//! own archive parser — a near-copy of the daemon's, recognising three shapes
//! by counting slashes — and the two drifted, which is how a repository archive
//! came to install as one flattened skill per `SKILL.md` in the terminal and in
//! the app alike (#115). It was deleted rather than kept in step.
//!
//! Discovery and frontmatter parsing are the backend's own
//! (`biorouter::agents::skills_extension::SkillsClient`) — same roots
//! (`~/.claude/skills`, `~/.config/agents/skills`, the Biorouter config
//! skills dir, extension `skills/` subdirs, project-local dirs), same YAML
//! semantics — so `skill list` shows exactly what the agent can load.
//!
//! Enable/disable state lives in `~/.config/biorouter/skills-config.json`
//! (`{"disabled": [...]}`), shared with the desktop GUI's per-skill toggles.
//! The backend (`skills_extension.rs`) matches entries against the skill's
//! frontmatter `name` and its bundle directory name — never the on-disk slug —
//! so `enable`/`disable` here resolve whatever the user typed to the
//! identifier the backend actually filters on.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use biorouter::agents::skill_bundles::{ChoiceIndex, SwitchTarget};
use biorouter::agents::skill_redirects::{Redirect, Redirects, Replacement, ReplacementKind};
use biorouter::agents::skills_extension::{
    skills_root as biorouter_skills_root, Skill, SkillsClient,
};
use biorouter::config::paths::Paths;
use console::{style, Color};

const ACCENT: Color = Color::Color256(137);

/// The skills root this CLI installs into and removes from.
///
/// A thin wrapper over the library's `skills_root` rather than a second
/// spelling of the same join: a CLI that removed from a directory the daemon
/// does not discover would report success and change nothing.
fn skills_root() -> PathBuf {
    biorouter_skills_root(&Paths::config_dir())
}

// ──────────────────────────────────────────────────────────────────────────────
// install
// ──────────────────────────────────────────────────────────────────────────────

/// `biorouter skill install <path-or-url>`.
///
/// ⚠ **The same pipeline the daemon, the interface and the marketplace use**
/// (`biorouter::agents::skill_package`). This function used to carry its own
/// depth-counting archive parser — a near-copy of the daemon's, and it drifted
/// from it — which is why a repository archive installed as one flattened skill
/// per `SKILL.md` here and in the app alike (#115).
pub async fn handle_install(source: String, force: bool, choice: Option<String>) -> Result<()> {
    use biorouter::agents::skill_package::{self, ImportSource};

    let import_source = if source.starts_with("http://") || source.starts_with("https://") {
        ImportSource::Url {
            url: source.clone(),
            reference: None,
        }
    } else {
        let path = PathBuf::from(&source);
        if !path.exists() {
            bail!("File not found: {}", path.display());
        }
        ImportSource::Archive { path }
    };

    let fetched = skill_package::fetch(&import_source).await?;
    let digest = fetched.archive_sha256.clone();
    let mut plan =
        skill_package::plan_from_entries(fetched.entries, &fetched.id_hints, fetched.source)?;
    // A copy of a BAAM release is installed with a receipt, so it is kept up
    // to date like one installed from Browse.
    skill_package::baam::recognise_by_digest(
        &mut plan,
        &digest,
        &biorouter::marketplace_declarations::current_load().declarations,
        skill_package::receipt::Door::Cli,
    );

    // A terminal has no dialog, so an unanswered question is printed and the
    // command stops. It is NOT resolved by picking one — that is the flattening
    // this replaced.
    let plans = match (choice.as_deref(), plan.ambiguity.clone()) {
        (Some("bundle"), _) => vec![plan.as_bundle()],
        (Some("individual"), _) => {
            let keep: Vec<String> = plan.components.iter().map(|c| c.name.clone()).collect();
            plan.into_individual(&keep)
        }
        (Some(other), _) => bail!("--as must be 'bundle' or 'individual', not '{other}'"),
        (None, Some(ambiguity)) => {
            println!("  {} {}", style("?").yellow().bold(), ambiguity.reason);
            for name in &ambiguity.components {
                println!("    {} {}", style("·").dim(), style(name).dim());
            }
            bail!(
                "Re-run with `--as bundle` to install them as one package, or `--as individual` \
                 to install them separately."
            );
        }
        (None, None) => vec![plan],
    };

    let root = skills_root();
    refuse_before_installing(&plans, &root, force)?;

    for plan in &plans {
        // On a blocking thread, as every door runs it: an install waits up to
        // 10 seconds for an update of the same folder in flight.
        let (unit, at) = (plan.clone(), root.clone());
        let installed = tokio::task::spawn_blocking(move || skill_package::install(&unit, &at))
            .await
            .context("the install stopped")??;
        match installed.kind {
            skill_package::ImportKind::Single => {
                let component = &plan.components[0];
                report_single(
                    &component.name,
                    &component.description,
                    &installed.id,
                    &installed.directory,
                    plan.files.len(),
                );
            }
            skill_package::ImportKind::Bundle => {
                println!(
                    "  {} installed skill package {} {}",
                    style(if installed.replaced { "↻" } else { "✓" }).green(),
                    style(&installed.display_name).fg(ACCENT).bold(),
                    style(format!(
                        "({} skills, {} files)",
                        installed.skills.len(),
                        plan.files.len()
                    ))
                    .dim()
                );
                for component in &plan.components {
                    let marker = if component.entry_point { "→" } else { "·" };
                    let group = component
                        .group
                        .as_deref()
                        .map(|g| format!(" [{g}]"))
                        .unwrap_or_default();
                    println!(
                        "    {} {}{}",
                        style(marker).dim(),
                        style(&component.name).dim(),
                        style(group).dim()
                    );
                }
                println!(
                    "    {} {}",
                    style("path:").dim(),
                    style(installed.directory.display()).dim()
                );
            }
        }
        if let Some(note) = &installed.icon_note {
            println!("    {} {}", style("·").dim(), note);
        }
    }
    Ok(())
}

/// Every refusal an install can know about before it writes anything, for
/// every plan, so a multi-plan install stops before its first write rather
/// than halfway through.
///
/// ⚠ **The shipped-name refusal comes FIRST, from the installer's own guard.**
/// This used to check only "already exists", and answered a shipped name with
/// "Re-run with --force to replace it" — advertising an escape hatch that
/// `skill_package::install` then refuses (`refuse_shipped`), so following the
/// advice earned a second refusal (QA-D F10). A shipped name is refused
/// whatever `--force` says, so the advice must never be offered for one. The
/// verdict comes from `shipped_refusal`, the same predicate `install` applies,
/// rather than a copy of the rule here that could drift from it.
fn refuse_before_installing(
    plans: &[biorouter::agents::skill_package::ImportPlan],
    root: &Path,
    force: bool,
) -> Result<()> {
    for plan in plans {
        if let Some(refusal) =
            biorouter::agents::skill_package::install::shipped_refusal(plan, root)
        {
            bail!(refusal);
        }
        if !force && plan.destination(root).exists() {
            bail!(
                "Already installed at {}. Re-run with --force to replace it.",
                plan.destination(root).display()
            );
        }
    }
    Ok(())
}

fn report_single(name: &str, description: &str, slug: &str, dest: &Path, files: usize) {
    println!(
        "  {} installed skill {} {}",
        style("✓").green(),
        style(slug).fg(ACCENT).bold(),
        style(format!("({} files)", files)).dim()
    );
    println!("    {} {}", style("name:").dim(), name);
    if !description.is_empty() {
        println!("    {} {}", style("desc:").dim(), style(description).dim());
    }
    println!(
        "    {} {}",
        style("path:").dim(),
        style(dest.display()).dim()
    );
}

// ──────────────────────────────────────────────────────────────────────────────
// discovery (shared by list / enable / disable)
// ──────────────────────────────────────────────────────────────────────────────

/// An installed skill exactly as the backend's skills extension discovered
/// it. The backend's disabled set matches the frontmatter `name` and the
/// bundle directory name — never the on-disk slug. Files the backend rejects
/// (unparseable frontmatter) never appear here, because the backend will
/// never load them and toggling them would have no effect.
#[derive(Debug, Clone)]
struct InstalledSkill {
    /// Directory path relative to its skills root
    /// (e.g. `my-skill` or `superpowers/brainstorming`).
    slug: String,
    /// Frontmatter `name` — the identifier the backend filters on.
    name: String,
    description: String,
    /// Top-level bundle directory name when the skill is part of a bundle, or
    /// a links bundle's id.
    bundle: Option<String>,
    /// The skill sits in a links bundle: links in a skills root into one
    /// folder, whose switch saves `<id>/`.
    links: bool,
    /// The skills root directory this skill was discovered under.
    source_root: PathBuf,
    /// When this skill is a redirect stub whose replacement is installed: the
    /// installed skill or bundle it resolves to (J-P06). Its row then shows the
    /// replacement's state, and a switch naming it is saved under the
    /// replacement.
    replacement: Option<Replacement>,
    /// The library's one sentence about this stub, when it is one.
    moved_notice: Option<String>,
    /// The stub's redirect as the library resolved it, so the machine-wide
    /// rule is the library's own (`Redirects::expand_disabled`).
    redirect: Option<Redirect>,
}

/// Discover skills with the backend's own routine over the backend's own
/// roots (`SkillsClient::get_default_skill_directories`), so the CLI sees the
/// same set — including shared, extension-provided, and project-local skills
/// — with identical YAML frontmatter semantics and identical later-root-wins
/// shadowing.
fn collect_installed_skills() -> Vec<InstalledSkill> {
    let directories: Vec<PathBuf> = SkillsClient::get_default_skill_directories()
        .into_iter()
        .filter(|d| d.exists())
        .collect();
    installed_from_backend(SkillsClient::discover_skills_in_directories(&directories))
}

/// A slug is a LOGICAL identifier, not a path, so its separator is `/` on
/// every platform: `superpowers/brainstorming` on macOS, Linux **and**
/// Windows. That is what `skill list` prints, what the user types back at
/// `skill enable`, and what [`collect_candidates`] splits on to get the last
/// component. `Path::to_string_lossy` hands back `superpowers\brainstorming`
/// on Windows, and every one of those three then quietly stops working: the
/// printed slug is untypeable, an exact-slug query never matches, and
/// `rsplit('/')` returns the whole slug so bundle sub-skills stop colliding
/// on their shared last component — turning a real ambiguity into a silent
/// "no match", which `enable` reads as a stale entry and deletes.
///
/// ⚠ Joining `components()` rather than `replace('\\', "/")` is deliberate:
/// a backslash is a legal character in a Unix directory name, so the blunt
/// replacement would invent a separator inside a real one-component name.
fn slug_from_relative_path(relative: &Path) -> String {
    relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Map the backend's discovery result into rows for listing/resolution,
/// sorted by (source root, slug) for stable grouped output.
fn installed_from_backend(skills: HashMap<String, Skill>) -> Vec<InstalledSkill> {
    let redirects = Redirects::from_skills(&skills);
    let mut out: Vec<InstalledSkill> = skills
        .into_values()
        .map(|skill| {
            let redirect = redirects.get(&skill.metadata.name);
            let slug = slug_from_relative_path(
                skill
                    .directory
                    .strip_prefix(&skill.source_root)
                    .unwrap_or(&skill.directory),
            );
            InstalledSkill {
                slug,
                links: skill.links_bundle_dir.is_some(),
                name: skill.metadata.name,
                description: skill.metadata.description,
                bundle: skill.bundle_name,
                source_root: skill.source_root,
                replacement: redirect.and_then(|redirect| redirect.replacement.clone()),
                moved_notice: redirect.map(|redirect| redirect.notice()),
                redirect: redirect.cloned(),
            }
        })
        .collect();
    out.sort_by(|a, b| (&a.source_root, &a.slug).cmp(&(&b.source_root, &b.slug)));
    out
}

// ──────────────────────────────────────────────────────────────────────────────
// skills-config.json (shared with the GUI's per-skill toggles)
// ──────────────────────────────────────────────────────────────────────────────

fn skills_config_path() -> PathBuf {
    Paths::config_dir().join("skills-config.json")
}

/// Read `skills-config.json` as a raw JSON value so unknown fields written by
/// other surfaces (the GUI, future versions) survive a read-modify-write.
fn load_skills_config(path: &Path) -> Result<serde_json::Value> {
    if !path.exists() {
        return Ok(serde_json::json!({}));
    }
    let content =
        fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    if content.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    let value: serde_json::Value = serde_json::from_str(&content)
        .with_context(|| format!("{} is not valid JSON. Fix or remove it", path.display()))?;
    if !value.is_object() {
        bail!("{} must contain a JSON object", path.display());
    }
    Ok(value)
}

/// Add or remove `identifier` in the config's `disabled` array, touching
/// nothing else. Idempotent; returns `true` when the config changed.
fn set_disabled_state(
    config: &mut serde_json::Value,
    identifier: &str,
    disable: bool,
) -> Result<bool> {
    let obj = config
        .as_object_mut()
        .ok_or_else(|| anyhow!("skills-config.json must contain a JSON object"))?;
    let entry = obj
        .entry("disabled")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    let arr = entry.as_array_mut().ok_or_else(|| {
        anyhow!("the 'disabled' field in skills-config.json must be an array of skill names")
    })?;
    let present = arr.iter().any(|v| v.as_str() == Some(identifier));
    if disable {
        if present {
            return Ok(false);
        }
        arr.push(serde_json::Value::String(identifier.to_string()));
    } else {
        if !present {
            return Ok(false);
        }
        arr.retain(|v| v.as_str() != Some(identifier));
    }
    Ok(true)
}

/// Write the config atomically — the GUI writes the same file, so never
/// leave a half-written JSON behind. The temp file is uniquely named
/// (`tempfile`) so two concurrent writers can never scribble into the same
/// staging file, and `persist` renames it over the target in one step.
fn write_skills_config(path: &Path, config: &serde_json::Value) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)?;
    let body = serde_json::to_string_pretty(config)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("creating a temp file in {}", parent.display()))?;
    std::io::Write::write_all(&mut tmp, body.as_bytes())
        .with_context(|| format!("writing {}", tmp.path().display()))?;
    tmp.persist(path)
        .with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// Advisory cross-process lock serializing every read-modify-write of
/// `skills-config.json`. Held on a sibling `.lock` file — never on the
/// config itself, whose inode is replaced by each atomic rename, which would
/// make the lock worthless. Released when the returned handle drops.
fn lock_skills_config(path: &Path) -> Result<fs::File> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent directory", path.display()))?;
    fs::create_dir_all(parent)?;
    let lock_path = path.with_extension("json.lock");
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .with_context(|| format!("opening lock file {}", lock_path.display()))?;
    file.lock()
        .with_context(|| format!("locking {}", lock_path.display()))?;
    Ok(file)
}

/// The one way to change skills-config.json: take the advisory lock,
/// re-read the file fresh under it (another process — GUI or a second CLI —
/// may have written since any earlier read), apply `mutate`, and atomically
/// replace the file only when something changed. Returns whether the config
/// changed plus the final config.
fn mutate_skills_config<F>(path: &Path, mutate: F) -> Result<(bool, serde_json::Value)>
where
    F: FnOnce(&mut serde_json::Value) -> Result<bool>,
{
    let _lock = lock_skills_config(path)?;
    let mut config = load_skills_config(path)?;
    let changed = mutate(&mut config)?;
    if changed {
        write_skills_config(path, &config)?;
    }
    Ok((changed, config))
}

fn disabled_set(config: &serde_json::Value) -> HashSet<String> {
    config
        .get("disabled")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Each installed skill's and bundle's saved spelling, as the daemon reads
/// them (`skill_bundles::ChoiceIndex`).
fn choice_index(skills: &[InstalledSkill]) -> ChoiceIndex {
    ChoiceIndex::from_parts(
        skills
            .iter()
            .map(|skill| (skill.name.clone(), skill.bundle.clone(), skill.links)),
    )
}

/// `disabled` in the catalog's spelling: `<id>/` and `<id>/<member>` read as
/// what they name, and an entry nothing answers to kept as it is.
fn canonical_disabled(skills: &[InstalledSkill], disabled: &HashSet<String>) -> HashSet<String> {
    let index = choice_index(skills);
    disabled
        .iter()
        .map(|entry| index.canonical(entry))
        .collect()
}

/// The switch a resolved target makes, in the shared index's terms.
fn switch_of(index: &ChoiceIndex, target: &ResolvedTarget) -> Option<SwitchTarget> {
    match target {
        ResolvedTarget::Skill { name, .. } => index.skill_target(name),
        ResolvedTarget::Bundle { name, .. } => index.bundle_target_by_id(name),
    }
}

/// Write one machine-wide switch with the rule the desktop shares
/// (`skill_choice_cases.json`): a bundle's switch replaces its members'
/// entries, and a member switched on while its bundle is off keeps the
/// others off. Returns whether the config changed.
fn write_machine_switch(
    config: &mut serde_json::Value,
    index: &ChoiceIndex,
    target: &SwitchTarget,
    on: bool,
) -> Result<bool> {
    let obj = config
        .as_object_mut()
        .ok_or_else(|| anyhow!("skills-config.json must contain a JSON object"))?;
    let entry = obj
        .entry("disabled")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    let arr = entry.as_array_mut().ok_or_else(|| {
        anyhow!("the 'disabled' field in skills-config.json must be an array of skill names")
    })?;
    let current: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let next = index.machine_write(&current, target, on);
    if next == current {
        return Ok(false);
    }
    // Anything that is not a name is kept where it was written.
    let mut kept: Vec<serde_json::Value> = arr.iter().filter(|v| !v.is_string()).cloned().collect();
    kept.extend(next.into_iter().map(serde_json::Value::String));
    *arr = kept;
    Ok(true)
}

/// The exact machine-wide test the backend applies (`skill_catalog::Composition`):
/// a skill is disabled when its frontmatter name or its bundle name is listed,
/// after an old name listed there is carried to its replacement
/// ([`carried_disabled`]), and a redirect stub answers for its replacement.
fn is_enabled(skill: &InstalledSkill, disabled: &HashSet<String>, index: &ChoiceIndex) -> bool {
    let (name, bundle) = match &skill.replacement {
        Some(replacement) => (replacement.name.as_str(), replacement.bundle.as_deref()),
        None => (skill.name.as_str(), skill.bundle.as_deref()),
    };
    let (choice, bundle_choice) = index.choice_of(name, bundle);
    let name_disabled = disabled.contains(&choice);
    let bundle_disabled = bundle_choice.is_some_and(|b| disabled.contains(&b));
    !(name_disabled || bundle_disabled)
}

/// `disabled` with every old name it lists, and every other bundle an old name
/// sat in, also switching the installed replacement off: the library's
/// `Redirects::expand_disabled`, over the rows this command holds (J-P06).
fn carried_disabled(skills: &[InstalledSkill], disabled: &HashSet<String>) -> HashSet<String> {
    redirects_of(skills).expand_disabled(disabled)
}

fn redirects_of(skills: &[InstalledSkill]) -> Redirects {
    Redirects::from_redirects(skills.iter().filter_map(|skill| skill.redirect.clone()))
}

/// The line `enable` prints when an old bundle still keeps `name` off.
fn kept_off_by_old_bundle(name: &str, bundle: &str, mark: &str) -> String {
    format!(
        "  {mark} {name} stays off while the bundle {bundle} is disabled: a skill that moved \
         into {name} was in that bundle, and the choice to switch it off carries. Run \
         `biorouter skill enable {bundle}`, or switch {name} on in a chat"
    )
}

/// What `skill list` prints after a moved row's name: where its content went.
fn moved_note(skill: &InstalledSkill) -> Option<String> {
    match (&skill.replacement, &skill.moved_notice) {
        (Some(replacement), _) => Some(format!(
            "moved into {}, whose state it shows",
            replacement.name
        )),
        (None, Some(notice)) => Some(notice.clone()),
        (None, None) => None,
    }
}

/// The target a switch is saved under: a redirect stub's installed
/// replacement, with the notice to print, or the target itself.
fn switch_target(
    skills: &[InstalledSkill],
    target: ResolvedTarget,
) -> (ResolvedTarget, Option<String>) {
    let ResolvedTarget::Skill { name, .. } = &target else {
        return (target, None);
    };
    let Some(stub) = skills.iter().find(|skill| &skill.name == name) else {
        return (target, None);
    };
    let notice = stub.moved_notice.clone();
    let Some(replacement) = &stub.replacement else {
        return (target, notice);
    };
    let redirected = match replacement.kind {
        ReplacementKind::Bundle => ResolvedTarget::Bundle {
            name: replacement.name.clone(),
            skills: skills
                .iter()
                .filter(|skill| skill.bundle.as_deref() == Some(replacement.name.as_str()))
                .count(),
        },
        ReplacementKind::Skill => ResolvedTarget::Skill {
            name: replacement.name.clone(),
            slug: skills
                .iter()
                .find(|skill| skill.name == replacement.name)
                .map_or_else(|| replacement.name.clone(), |skill| skill.slug.clone()),
            bundle: replacement.bundle.clone(),
            via_slug: false,
        },
    };
    (redirected, notice)
}

// ──────────────────────────────────────────────────────────────────────────────
// identifier resolution (name / bundle / slug → what the backend matches on)
// ──────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum ResolvedTarget {
    /// A single skill, identified by its frontmatter name.
    Skill {
        name: String,
        slug: String,
        bundle: Option<String>,
        /// True when the query matched the on-disk slug rather than the
        /// frontmatter name (worth surfacing the mapping to the user).
        via_slug: bool,
    },
    /// A whole bundle, identified by its top-level directory name.
    Bundle { name: String, skills: usize },
}

/// Typed outcome of [`resolve_identifier`], so callers can tell a genuine
/// zero-match (the ONLY state where `handle_enable`'s stale-entry cleanup may
/// mutate the config) from every other failure — ambiguity, empty query —
/// which must surface to the user, never be swallowed by cleanup (Codex B2
/// finding 3).
#[derive(Debug)]
enum ResolveError {
    /// No installed skill or bundle matched the query in any namespace.
    NoMatch(anyhow::Error),
    /// A real resolution failure (ambiguous or empty query): report it,
    /// change nothing.
    Fatal(anyhow::Error),
}

impl ResolveError {
    fn into_inner(self) -> anyhow::Error {
        match self {
            ResolveError::NoMatch(err) | ResolveError::Fatal(err) => err,
        }
    }
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::NoMatch(err) | ResolveError::Fatal(err) => err.fmt(f),
        }
    }
}

/// Resolve what the user typed — frontmatter name, bundle name, or directory
/// slug — to the identifier the backend's disabled set matches on.
///
/// Candidates are collected across ALL identifier namespaces at once
/// (frontmatter name, bundle directory, full slug, slug last component) and
/// deduplicated when they refer to the same skill. Distinct targets are an
/// error listing every candidate — never a silent precedence pick, which
/// would mutate skill A when the user meant skill B whose slug happens to
/// equal A's name (Codex B2 finding 2). Exact matches (in any namespace) win
/// over case-insensitive ones.
fn resolve_identifier(
    skills: &[InstalledSkill],
    query: &str,
) -> Result<ResolvedTarget, ResolveError> {
    let q = query.trim();
    if q.is_empty() {
        return Err(ResolveError::Fatal(anyhow!("Empty skill name.")));
    }
    let ql = q.to_lowercase();

    let exact = collect_candidates(skills, &|id: &str| id == q);
    let candidates = if exact.is_empty() {
        collect_candidates(skills, &|id: &str| id.to_lowercase() == ql)
    } else {
        exact
    };

    match candidates.len() {
        1 => Ok(candidates.into_iter().next().expect("len checked")),
        0 => Err(ResolveError::NoMatch(no_match_error(skills, q, &ql))),
        _ => {
            let listed: Vec<String> = candidates.iter().map(candidate_label).collect();
            Err(ResolveError::Fatal(anyhow!(
                "'{q}' is ambiguous. It matches {} distinct targets: {}. \
                 Use the full slug or <bundle>/<name> for a skill, or <bundle>/ for a whole bundle.",
                candidates.len(),
                listed.join("; ")
            )))
        }
    }
}

/// Every target the predicate selects, across all identifier namespaces: one
/// candidate per matched skill (a skill matched via both its name and its
/// slug is a single target, reported via the name) plus one per matched
/// bundle directory.
fn collect_candidates(
    skills: &[InstalledSkill],
    matches: &dyn Fn(&str) -> bool,
) -> Vec<ResolvedTarget> {
    let mut out = Vec::new();
    for skill in skills {
        // `<bundle>/<name>` and `<bundle>:<name>` name one skill of a bundle.
        let spelled = skill.bundle.as_deref().is_some_and(|bundle| {
            matches(&format!("{bundle}/{}", skill.name))
                || matches(&format!("{bundle}:{}", skill.name))
        });
        let by_name = matches(&skill.name) || spelled;
        let last = skill.slug.rsplit('/').next().unwrap_or(&skill.slug);
        let by_slug = matches(&skill.slug) || matches(last);
        if by_name || by_slug {
            out.push(ResolvedTarget::Skill {
                name: skill.name.clone(),
                slug: skill.slug.clone(),
                bundle: skill.bundle.clone(),
                via_slug: !by_name,
            });
        }
    }
    let mut bundles: Vec<&str> = skills.iter().filter_map(|s| s.bundle.as_deref()).collect();
    bundles.sort_unstable();
    bundles.dedup();
    for bundle in bundles {
        // `<id>/` always names the whole bundle.
        if matches(bundle) || matches(&format!("{bundle}/")) {
            let count = skills
                .iter()
                .filter(|s| s.bundle.as_deref() == Some(bundle))
                .count();
            out.push(ResolvedTarget::Bundle {
                name: bundle.to_string(),
                skills: count,
            });
        }
    }
    out
}

/// How a candidate is presented in the ambiguity error.
fn candidate_label(target: &ResolvedTarget) -> String {
    match target {
        ResolvedTarget::Skill { name, slug, .. } => format!("skill '{name}' ({slug})"),
        ResolvedTarget::Bundle { name, skills } => {
            format!("bundle '{name}' ({skills} skills; type {name}/)")
        }
    }
}

/// Nothing matched in any namespace — the error text, with close-identifier
/// suggestions when any exist.
fn no_match_error(skills: &[InstalledSkill], q: &str, ql: &str) -> anyhow::Error {
    let mut bundles: Vec<&str> = skills.iter().filter_map(|s| s.bundle.as_deref()).collect();
    bundles.sort_unstable();
    bundles.dedup();
    let mut suggestions: Vec<String> = skills
        .iter()
        .flat_map(|s| {
            let mut ids = vec![s.slug.clone()];
            if s.name != s.slug {
                ids.push(s.name.clone());
            }
            ids
        })
        .chain(bundles.iter().map(|b| b.to_string()))
        .filter(|c| {
            let cl = c.to_lowercase();
            cl.contains(ql) || ql.contains(&cl)
        })
        .collect();
    suggestions.sort();
    suggestions.dedup();
    if suggestions.is_empty() {
        anyhow!(
            "No installed skill or bundle matches '{q}'. Run `biorouter skill list` to see installed skills (slug, name, and enabled state)."
        )
    } else {
        anyhow!(
            "No installed skill or bundle matches '{q}'. Did you mean: {}?",
            suggestions.join(", ")
        )
    }
}

fn target_identifier(target: &ResolvedTarget) -> &str {
    match target {
        ResolvedTarget::Skill { name, .. } => name,
        ResolvedTarget::Bundle { name, .. } => name,
    }
}

fn target_label(target: &ResolvedTarget) -> String {
    match target {
        ResolvedTarget::Skill { name, .. } => {
            format!("skill {}", style(name).fg(ACCENT).bold())
        }
        ResolvedTarget::Bundle { name, skills } => {
            let count = if *skills == 1 {
                "(1 skill)".to_string()
            } else {
                format!("({skills} skills)")
            };
            format!(
                "bundle {} {}",
                style(name).fg(ACCENT).bold(),
                style(count).dim()
            )
        }
    }
}

/// When the user passed a slug, show which backend identifier it mapped to.
fn slug_mapping_note(target: &ResolvedTarget) -> Option<String> {
    match target {
        ResolvedTarget::Skill {
            name,
            slug,
            via_slug: true,
            ..
        } if name != slug => Some(format!(
            "  {} slug {} → skill name {}",
            style("·").dim(),
            style(slug).bold(),
            style(name).fg(ACCENT).bold()
        )),
        _ => None,
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// list
// ──────────────────────────────────────────────────────────────────────────────

/// One rendered row of `skill list`: (slug, display name, enabled).
fn list_rows(skills: &[InstalledSkill], disabled: &HashSet<String>) -> Vec<(String, String, bool)> {
    let index = choice_index(skills);
    let disabled = carried_disabled(skills, &canonical_disabled(skills, disabled));
    skills
        .iter()
        .map(|skill| {
            (
                skill.slug.clone(),
                skill.name.clone(),
                is_enabled(skill, &disabled, &index),
            )
        })
        .collect()
}

/// One line of `skill list` for a root: a skill on its own, or a bundle with
/// its members, by the bundle's id. Indices are into the skill rows.
enum ListEntry {
    Single(usize),
    Bundle {
        id: String,
        links: bool,
        members: Vec<usize>,
    },
}

/// The entries of one root, in name order: each bundle once.
fn list_entries(skills: &[InstalledSkill], indices: &[usize]) -> Vec<(String, ListEntry)> {
    let mut entries: Vec<(String, ListEntry)> = Vec::new();
    let mut bundles: HashMap<String, usize> = HashMap::new();
    for &i in indices {
        let skill = &skills[i];
        match &skill.bundle {
            Some(id) => match bundles.get(id) {
                Some(&at) => {
                    if let ListEntry::Bundle { members, .. } = &mut entries[at].1 {
                        members.push(i);
                    }
                }
                None => {
                    bundles.insert(id.clone(), entries.len());
                    entries.push((
                        id.clone(),
                        ListEntry::Bundle {
                            id: id.clone(),
                            links: skill.links,
                            members: vec![i],
                        },
                    ));
                }
            },
            None => entries.push((skill.slug.clone(), ListEntry::Single(i))),
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, entry) in &mut entries {
        if let ListEntry::Bundle { id, members, .. } = entry {
            // The member named after the bundle leads, then by name.
            members.sort_by_key(|&i| (skills[i].name != *id, skills[i].name.clone()));
        }
    }
    entries
}

/// `~`-shortened path for display.
fn display_root(root: &Path) -> String {
    if let Ok(home) = etcetera::home_dir() {
        if let Ok(rel) = root.strip_prefix(&home) {
            return format!("~/{}", rel.display());
        }
    }
    root.display().to_string()
}

pub async fn handle_list(backups: bool) -> Result<()> {
    println!("  {} {}", style("▌").fg(ACCENT), style("Skills").bold());
    let skills = collect_installed_skills();
    if skills.is_empty() {
        println!("    {}", style("none installed").dim());
        if backups {
            print_backups(&biorouter::agents::skill_package::update::UpdateEnv::biorouter());
        }
        return Ok(());
    }
    let update_env = biorouter::agents::skill_package::update::UpdateEnv::biorouter();
    let baam = biorouter::agents::skill_package::update::summaries(&update_env);

    let disabled = match load_skills_config(&skills_config_path()) {
        Ok(config) => disabled_set(&config),
        Err(err) => {
            println!("    {}", style(format!("warning: {err:#}")).yellow());
            HashSet::new()
        }
    };

    let rows = list_rows(&skills, &disabled);
    let slug_width = rows.iter().map(|(s, _, _)| s.len()).max().unwrap_or(0);
    let name_width = rows.iter().map(|(_, n, _)| n.len()).max().unwrap_or(0);
    let print_row = |i: usize, indent: &str| {
        let (slug, name, enabled) = &rows[i];
        let skill = &skills[i];
        let dot = if *enabled {
            style("●").green().to_string()
        } else {
            style("○").dim().to_string()
        };
        // Pad the raw strings first: styling adds invisible ANSI bytes that
        // would break `{:<width$}` alignment when styles differ per row.
        let slug_cell = style(format!("{slug:<slug_width$}")).bold();
        let name_cell = if *enabled {
            style(format!("{name:<name_width$}")).to_string()
        } else {
            style(format!("{name:<name_width$}")).dim().to_string()
        };
        let description = match moved_note(skill) {
            Some(note) => format!(
                "{} {}",
                style(format!("→ {note}")).yellow(),
                style(&skill.description).dim()
            ),
            None => style(&skill.description).dim().to_string(),
        };
        let description = match baam_note(skill, &update_env.root, &baam) {
            Some(note) => format!("{} {}", style(note).fg(ACCENT), description),
            None => description,
        };
        println!(
            "{indent}{} {}  {}  {}",
            dot, slug_cell, name_cell, description
        );
    };
    // Rows are sorted by (source root, slug); print a dim root header per
    // group so the user can tell where each skill is loaded from, then each
    // bundle once with its skills under it.
    let mut start = 0;
    while start < skills.len() {
        let root = skills[start].source_root.as_path();
        let end = skills[start..]
            .iter()
            .position(|skill| skill.source_root != root)
            .map_or(skills.len(), |offset| start + offset);
        println!("    {}", style(display_root(root)).dim().underlined());
        let indices: Vec<usize> = (start..end).collect();
        for (_, entry) in list_entries(&skills, &indices) {
            match entry {
                ListEntry::Single(i) => print_row(i, "    "),
                ListEntry::Bundle { id, links, members } => {
                    let on = members.iter().filter(|&&i| rows[i].2).count();
                    let dot = if on == members.len() {
                        style("●").green().to_string()
                    } else if on == 0 {
                        style("○").dim().to_string()
                    } else {
                        style("◐").yellow().to_string()
                    };
                    let switch = if links { format!("{id}/") } else { id.clone() };
                    let count = match members.len() {
                        1 => "1 skill".to_string(),
                        n => format!("{n} skills"),
                    };
                    println!(
                        "    {} {}  {}",
                        dot,
                        style(&switch).bold(),
                        style(format!("bundle · {count} · switch it with `{switch}`")).dim()
                    );
                    for i in members {
                        print_row(i, "      ");
                    }
                }
            }
        }
        start = end;
    }
    if backups {
        print_backups(&update_env);
    }
    Ok(())
}

/// The BAAM version and, when it is not simply up to date, the update state,
/// for a skill in Biorouter's own root that carries a BAAM receipt.
fn baam_note(
    skill: &InstalledSkill,
    root: &Path,
    baam: &HashMap<String, biorouter::agents::skill_package::update::BaamSummary>,
) -> Option<String> {
    if skill.source_root != root {
        return None;
    }
    let install_id = skill.slug.split('/').next()?;
    let summary = baam.get(install_id)?;
    let version = summary
        .version
        .as_deref()
        .map(|v| format!(" {v}"))
        .unwrap_or_default();
    let state = summary
        .state
        .filter(|state| *state != biorouter::agents::skill_package::update::UpdateState::UpToDate)
        .map(|state| {
            format!(
                ", {}",
                state_words(state, summary.available_version.as_deref())
            )
        })
        .unwrap_or_default();
    let stopped = if summary.updates == biorouter::agents::skill_package::receipt::UpdatesMode::Off
        && state.is_empty()
    {
        ", updates stopped"
    } else {
        ""
    };
    Some(format!("[BAAM{version}{state}{stopped}]"))
}

fn print_backups(env: &biorouter::agents::skill_package::update::UpdateEnv) {
    use biorouter::agents::skill_package::backup;
    let root = env.backup_root();
    let ids = backup::ids(&root);
    println!();
    println!(
        "  {} {}",
        style("▌").fg(ACCENT),
        style("Kept copies").bold()
    );
    if ids.is_empty() {
        println!("    {}", style("none").dim());
        return;
    }
    println!("    {}", style(display_root(&root)).dim().underlined());
    for id in ids {
        for entry in backup::list(&root, &id) {
            let from = entry.meta.from.version.as_deref().unwrap_or("unknown");
            let to = entry.meta.to.version.as_deref().unwrap_or("unknown");
            println!(
                "    {}  {}",
                style(&entry.name).bold(),
                style(format!(
                    "{} · {from} → {to} · {} KB",
                    backup_reason_words(entry.meta.reason),
                    entry.size.div_ceil(1024)
                ))
                .dim()
            );
        }
    }
    println!(
        "    {}",
        style("Put one back with `biorouter skill update --restore <id> --backup <name>`.").dim()
    );
    println!(
        "    {}",
        style("Delete them with `biorouter skill update --delete-backups <id>` (add --backup <name> for one).").dim()
    );
}

fn backup_reason_words(
    reason: biorouter::agents::skill_package::backup::BackupReason,
) -> &'static str {
    use biorouter::agents::skill_package::backup::BackupReason;
    match reason {
        BackupReason::Update => "before an update",
        BackupReason::Adopted => "your copy before BAAM's",
        BackupReason::Switch => "before switching",
        BackupReason::Changed => "your changed copy",
        BackupReason::Restore => "before a restore",
        BackupReason::Replaced => "before a reinstall",
    }
}

// ──────────────────────────────────────────────────────────────────────────────
// enable / disable
// ──────────────────────────────────────────────────────────────────────────────

pub async fn handle_disable(query: String) -> Result<()> {
    let skills = collect_installed_skills();
    disable_with(&skills, &skills_config_path(), &query)
}

/// The whole disable flow over already-discovered skills and an explicit
/// config path, split from `handle_disable` for the same reason as
/// [`enable_with`].
fn disable_with(skills: &[InstalledSkill], path: &Path, query: &str) -> Result<()> {
    let target = resolve_identifier(skills, query).map_err(ResolveError::into_inner)?;
    if let Some(note) = slug_mapping_note(&target) {
        println!("{note}");
    }
    let (target, moved) = switch_target(skills, target);
    if let Some(moved) = moved {
        println!("  {} {moved}", style("·").dim());
    }

    let index = choice_index(skills);
    let Some(switch) = switch_of(&index, &target) else {
        bail!("{} is not installed", target_identifier(&target));
    };
    let (changed, _) = mutate_skills_config(path, |config| {
        write_machine_switch(config, &index, &switch, false)
    })?;
    if changed {
        println!(
            "  {} disabled {}",
            style("✓").green(),
            target_label(&target)
        );
    } else {
        println!(
            "  {} {} is already disabled",
            style("·").dim(),
            target_label(&target)
        );
    }
    Ok(())
}

pub async fn handle_enable(query: String) -> Result<()> {
    let skills = collect_installed_skills();
    for line in enable_with(&skills, &skills_config_path(), &query)? {
        println!("{line}");
    }
    Ok(())
}

/// The whole enable flow over already-discovered skills and an explicit
/// config path — split from `handle_enable` so tests can drive it against a
/// temp tree and temp config file. Returns the lines to print, so a test can
/// read what the person is told.
fn enable_with(skills: &[InstalledSkill], path: &Path, query: &str) -> Result<Vec<String>> {
    let mut lines = Vec::new();
    let target = match resolve_identifier(skills, query) {
        Ok(target) => target,
        Err(ResolveError::NoMatch(err)) => {
            // Nothing installed matches, but a stale entry (e.g. from a skill
            // removed after being disabled) can still be cleaned up when the
            // raw query matches it exactly. Genuine zero-match ONLY: an
            // ambiguity (or any other resolution failure) must surface, not
            // silently mutate the config and claim nothing matched.
            let (cleaned, _) = mutate_skills_config(path, |config| {
                set_disabled_state(config, query.trim(), false)
            })?;
            if cleaned {
                lines.push(format!(
                    "  {} removed stale disabled entry {} (no installed skill matches it)",
                    style("✓").green(),
                    style(query.trim()).bold()
                ));
                return Ok(lines);
            }
            return Err(err);
        }
        Err(ResolveError::Fatal(err)) => return Err(err),
    };
    if let Some(note) = slug_mapping_note(&target) {
        lines.push(note);
    }
    let (target, moved) = switch_target(skills, target);
    if let Some(moved) = moved {
        lines.push(format!("  {} {moved}", style("·").dim()));
    }

    // J-P06: an old name still listed would keep its replacement off, so
    // enabling the replacement clears every old name that resolves to it.
    let identifier = target_identifier(&target).to_string();
    let old_names: Vec<String> = skills
        .iter()
        .filter(|skill| {
            skill
                .replacement
                .as_ref()
                .is_some_and(|replacement| replacement.name == identifier)
        })
        .map(|skill| skill.name.clone())
        .collect();
    let index = choice_index(skills);
    let switch = switch_of(&index, &target);
    let (changed, config) = mutate_skills_config(path, |config| {
        let mut changed = match &switch {
            Some(switch) => write_machine_switch(config, &index, switch, true)?,
            None => set_disabled_state(config, &identifier, false)?,
        };
        for old in &old_names {
            changed |= set_disabled_state(config, old, false)?;
        }
        Ok(changed)
    })?;

    // J-P06: a component that moved out of a bundle stays off while that
    // bundle is, and clearing the bundle here would switch the rest of it on.
    // ⚠ Then neither "enabled" nor "already enabled" is true, so neither is
    // said: the warning below is the whole answer about the switch.
    let kept_off = redirects_of(skills).bundles_keeping_off(&identifier, &disabled_set(&config));
    if kept_off.is_empty() {
        if changed {
            lines.push(format!(
                "  {} enabled {}",
                style("✓").green(),
                target_label(&target)
            ));
        } else {
            lines.push(format!(
                "  {} {} is already enabled",
                style("·").dim(),
                target_label(&target)
            ));
        }
    } else if changed {
        lines.push(format!(
            "  {} removed {} from the disabled list",
            style("✓").green(),
            target_label(&target)
        ));
    }
    for bundle in kept_off {
        lines.push(kept_off_by_old_bundle(
            &identifier,
            &bundle,
            &style("!").yellow().to_string(),
        ));
    }

    // Enabling a sub-skill is moot while its whole bundle stays disabled.
    if let ResolvedTarget::Skill {
        bundle: Some(bundle),
        ..
    } = &target
    {
        let bundle_choice = index.bundle_choice(bundle).unwrap_or(bundle);
        if canonical_disabled(skills, &disabled_set(&config)).contains(bundle_choice) {
            lines.push(format!(
                "  {} its bundle {} is still disabled. Run `biorouter skill enable {}` to re-enable the whole bundle",
                style("!").yellow(),
                style(bundle).bold(),
                bundle
            ));
        }
    }
    Ok(lines)
}

// ──────────────────────────────────────────────────────────────────────────────
// remove
// ──────────────────────────────────────────────────────────────────────────────

/// Remove an installed skill or package, and every component with it.
///
/// Goes through the shared remover, which renames the directory aside before
/// deleting it — so it leaves the catalog's view in one step rather than
/// emptying out underneath a scan in flight.
///
/// A redirect stub's saved choices are pinned onto its replacement first, in
/// every chat and machine-wide (`skill_package::remove_keeping_choices`), so
/// removing a stub switches nothing back on.
pub async fn handle_remove(slug: String) -> Result<()> {
    // What the catalog shows as `removal: none` (one link of several into one
    // folder, a plugin folder Biorouter did not install) is never removed,
    // and says so in the words every door uses, without the `skill list` hint.
    if let Some(refusal) = biorouter::agents::skill_package::removal_refusal(&skills_root(), &slug)
    {
        bail!("{refusal}");
    }
    let before = biorouter::agents::skill_catalog::current().skills();
    let sessions = biorouter::session::SessionManager::instance();
    let removed = biorouter::agents::skill_package::remove_keeping_choices(
        &slug,
        &skills_root(),
        &before,
        &sessions,
    )
    .await
    .map_err(|e| {
        // ⚠ Only add the separator when the message does not already end a
        // sentence. Some of these are one clause ("no package named `x` is
        // installed") and some are several sentences of advice; appending
        // unconditionally gave the latter a visible `..`.
        let message = format!("{e:#}");
        let separator = if message.trim_end().ends_with(['.', '!', '?']) {
            ""
        } else {
            "."
        };
        anyhow!("{message}{separator} Run `biorouter skill list`.")
    })?;
    let (removed, kept) = removed;
    println!(
        "  {} removed {}",
        style("✓").green(),
        style(&removed.display_name).bold()
    );
    if let Some(line) = kept_choices_line(&kept) {
        println!("  {} {line}", style("·").dim());
    }
    let env = biorouter::agents::skill_package::update::UpdateEnv::biorouter();
    let folder = biorouter::agents::skill_package::sanitize_package_id(&slug).unwrap_or(slug);
    if let Some(line) = kept_copies_line(&env, &folder) {
        println!("  {} {line}", style("·").dim());
    }
    Ok(())
}

/// What `remove` says when saved copies of the person's edits outlive the
/// removal (routine copies go with the skill), or nothing. Each is an earlier
/// copy, taken when an update replaced the edits, so the words say so.
fn kept_copies_line(
    env: &biorouter::agents::skill_package::update::UpdateEnv,
    id: &str,
) -> Option<String> {
    let kept = biorouter::agents::skill_package::backup::list(&env.backup_root(), id).len();
    (kept > 0).then(|| {
        format!(
            "{kept} earlier {} of your edits {} kept; delete {} on the Skills page or with \
             `biorouter skill update --delete-backups {id}`",
            if kept == 1 { "copy" } else { "copies" },
            if kept == 1 { "is" } else { "are" },
            if kept == 1 { "it" } else { "them" },
        )
    })
}

/// The saved copies of skills no longer installed in Biorouter's own skills
/// folder: copies of the person's edits a removal kept, and anything an older
/// build's removal left. Sorted by id, newest copy first.
fn removed_skill_copies(
    env: &biorouter::agents::skill_package::update::UpdateEnv,
) -> Vec<(
    String,
    Vec<biorouter::agents::skill_package::backup::BackupEntry>,
)> {
    use biorouter::agents::skill_package::backup;
    let root = env.backup_root();
    backup::ids(&root)
        .into_iter()
        .filter(|id| std::fs::symlink_metadata(env.root.join(id)).is_err())
        .map(|id| {
            let list = backup::list(&root, &id);
            (id, list)
        })
        .filter(|(_, list)| !list.is_empty())
        .collect()
}

/// `skill update`'s section for [`removed_skill_copies`], printed only when
/// there are some.
fn print_removed_skill_copies(env: &biorouter::agents::skill_package::update::UpdateEnv) {
    let removed = removed_skill_copies(env);
    if removed.is_empty() {
        return;
    }
    println!();
    println!(
        "  {} {}",
        style("▌").fg(ACCENT),
        style("Saved copies of removed skills").bold()
    );
    for (id, list) in &removed {
        println!("    {} {}", style("·").dim(), style(id).bold());
        for entry in list {
            let from = entry.meta.from.version.as_deref().unwrap_or("unknown");
            println!(
                "      {}  {}",
                entry.name,
                style(format!(
                    "{} · {from} · {} KB",
                    backup_reason_words(entry.meta.reason),
                    entry.size.div_ceil(1024)
                ))
                .dim()
            );
        }
    }
    println!(
        "    {}",
        style("Put one back with `biorouter skill update --restore <id> --backup <name>`.").dim()
    );
    println!(
        "    {}",
        style("Delete them with `biorouter skill update --delete-backups <id>` (add --backup <name> for one).").dim()
    );
}

/// What `remove` says when it pinned choices a removed stub was carrying.
fn kept_choices_line(kept: &biorouter::agents::skill_redirects::KeptChoices) -> Option<String> {
    let mut parts = Vec::new();
    let chats = kept.sessions.len();
    if chats > 0 {
        parts.push(format!(
            "kept the skill choices of {chats} chat{} that named a removed old name",
            if chats == 1 { "" } else { "s" }
        ));
    }
    if !kept.machine_disabled.is_empty() {
        parts.push(format!(
            "kept {} switched off machine-wide",
            kept.machine_disabled.join(", ")
        ));
    }
    // The person's own terminal, so each chat that failed is named by its id,
    // as the daemon's log names it.
    let problems = kept.all_problems();
    if !problems.is_empty() {
        parts.push(format!(
            "could not keep every saved choice: {}",
            problems.join("; ")
        ));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

// ──────────────────────────────────────────────────────────────────────────────
// update (docs/extensions/skill-updates.md)
// ──────────────────────────────────────────────────────────────────────────────

/// `biorouter skill update`'s flags.
#[derive(Debug, Clone, Default)]
pub struct UpdateArgs {
    pub ids: Vec<String>,
    pub check: bool,
    pub yes: bool,
    pub stop: Option<String>,
    pub resume: Option<String>,
    pub restore: Option<String>,
    pub delete_backups: Option<String>,
    pub backup: Option<String>,
    pub history: bool,
}

/// A few plain words for a state, as `skill list` and `skill update` print it.
fn state_words(
    state: biorouter::agents::skill_package::update::UpdateState,
    available: Option<&str>,
) -> String {
    use biorouter::agents::skill_package::update::UpdateState as S;
    let to = available.map(|v| format!(" {v}")).unwrap_or_default();
    match state {
        S::UpToDate => "up to date".into(),
        S::Updated => format!("updated to{to}"),
        S::Adopted => "now kept up to date".into(),
        S::AdoptedUpdated => format!("updated to{to}, your old copy kept"),
        S::Switched => "switched to its replacement".into(),
        S::UpdateListed => format!("update{to} listed"),
        S::Superseded => "superseded".into(),
        S::ChangedLocally => format!("you changed it; BAAM has{to}"),
        S::SwitchWaiting => "waiting to switch".into(),
        S::NewerThanBaam => "newer than BAAM's".into(),
        S::WaitingForBaam => "waiting for BAAM".into(),
        S::Failed => "update failed".into(),
        S::Retired => "retired from BAAM".into(),
        S::NotListed => "not listed in BAAM".into(),
        S::NotInRelease => "no longer in its bundle".into(),
        S::NotTracked => "not tracked: nothing shows it came from BAAM".into(),
        S::Stopped => "updates stopped".into(),
    }
}

/// The question asked about one waiting skill, defaulting to no.
fn update_question(item: &biorouter::agents::skill_package::update::SkillUpdateItem) -> String {
    use biorouter::agents::skill_package::update::{PersonAction, UpdateState};
    let id = &item.install_id;
    let to = item
        .available_version
        .as_deref()
        .map(|v| format!(" to {v}"))
        .unwrap_or_default();
    match (item.state, item.action) {
        (UpdateState::ChangedLocally, Some(PersonAction::Switch)) => {
            format!("Switch {id} to the skill that replaced it and keep a copy of your version?")
        }
        (UpdateState::ChangedLocally, _) => {
            format!("Update {id}{to} and keep a copy of your version?")
        }
        _ => format!("Try updating {id}{to} again?"),
    }
}

/// Ask a yes or no question on the terminal, defaulting to no.
async fn ask_default_no(question: String) -> Result<bool> {
    tokio::task::spawn_blocking(move || {
        use std::io::Write;
        print!("  {} {} [y/N] ", style("?").yellow().bold(), question);
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        Ok(matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "y" | "yes"
        ))
    })
    .await
    .context("the question stopped")?
}

fn print_item(item: &biorouter::agents::skill_package::update::SkillUpdateItem) {
    use biorouter::agents::skill_package::update::UpdateState;
    let marker = match item.state {
        UpdateState::Failed => style("✕").red().bold().to_string(),
        state if state.needs_person() => style("?").yellow().bold().to_string(),
        UpdateState::Updated
        | UpdateState::AdoptedUpdated
        | UpdateState::Adopted
        | UpdateState::Switched => style("↻").green().to_string(),
        _ => style("·").dim().to_string(),
    };
    let version = item
        .installed_version
        .as_deref()
        .map(|v| format!(" {v}"))
        .unwrap_or_default();
    println!(
        "    {} {}{}  {}",
        marker,
        style(&item.install_id).bold(),
        style(version).dim(),
        style(state_words(item.state, item.available_version.as_deref())).dim()
    );
    if let Some(reason) = item.reason.as_deref() {
        println!("      {}", style(reason).dim());
    }
}

fn print_history(lines: &[biorouter::agents::skill_package::update::HistoryLine]) {
    println!(
        "  {} {}",
        style("▌").fg(ACCENT),
        style("Skill update history").bold()
    );
    if lines.is_empty() {
        println!("    {}", style("nothing yet").dim());
        return;
    }
    for line in lines {
        let result = serde_json::to_value(line.result)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        let from = line.from.version.as_deref().unwrap_or("");
        let to = line.to.version.as_deref().unwrap_or("");
        let versions = match (from.is_empty(), to.is_empty()) {
            (true, true) => String::new(),
            (true, false) => format!(" {to}"),
            (false, true) => format!(" {from}"),
            (false, false) => format!(" {from} → {to}"),
        };
        println!(
            "    {}  {} {}{}",
            style(&line.time).dim(),
            style(&line.skill).bold(),
            result,
            style(versions).dim()
        );
        if let Some(reason) = line.reason.as_deref() {
            println!("      {}", style(reason).dim());
        }
        if let Some(backup) = line.backup.as_deref() {
            println!("      {}", style(format!("kept copy: {backup}")).dim());
        }
    }
}

/// `biorouter skill update`.
#[allow(clippy::too_many_lines)]
pub async fn handle_update(args: UpdateArgs) -> Result<()> {
    use biorouter::agents::skill_package::receipt::UpdatesMode;
    use biorouter::agents::skill_package::update::{self, RunMode, UpdateEnv};

    let env = UpdateEnv::biorouter();
    if args.history {
        let history_env = env.clone();
        let mut lines =
            tokio::task::spawn_blocking(move || update::history(&history_env, None)).await?;
        if !args.ids.is_empty() {
            lines.retain(|line| args.ids.contains(&line.skill));
        }
        print_history(&lines);
        return Ok(());
    }

    let sessions = biorouter::session::SessionManager::instance();
    let fetcher = biorouter::agents::skill_package::baam::HttpAssetFetcher;
    let engine = update::Engine {
        env: env.clone(),
        fetcher: &fetcher,
        sessions: Some(&sessions),
        turns: None,
    };
    if let Some(id) = args.stop.as_deref() {
        engine.set_updates(id, UpdatesMode::Off, false).await?;
        println!(
            "  {} automatic updates stopped for {}",
            style("✓").green(),
            style(id).bold()
        );
        return Ok(());
    }
    if let Some(id) = args.resume.as_deref() {
        engine.set_updates(id, UpdatesMode::Auto, false).await?;
        println!(
            "  {} automatic updates resumed for {}",
            style("✓").green(),
            style(id).bold()
        );
        // Falls through to a run, which brings it current now rather than at
        // the next scheduled one.
    }
    if let Some(id) = args.restore.as_deref() {
        let restored = engine.restore(id, args.backup.as_deref()).await?;
        println!(
            "  {} put back {} {}",
            style("✓").green(),
            style(id).bold(),
            style(format!("({restored}); its automatic updates are stopped")).dim()
        );
        return Ok(());
    }
    if let Some(id) = args.delete_backups.as_deref() {
        let deleted = engine.delete_backups(id, args.backup.as_deref()).await?;
        println!(
            "  {} deleted {} kept {} of {}",
            style("✓").green(),
            deleted.len(),
            if deleted.len() == 1 { "copy" } else { "copies" },
            style(id).bold()
        );
        return Ok(());
    }

    // A run in this process: repair what a killed process left first.
    let repair_env = env.clone();
    tokio::task::spawn_blocking(move || update::repair_at_start(&repair_env)).await?;
    let load = update::fresh_load().await;
    let live = load.is_live_within(update::LIVE_WITHIN);
    let mode = if args.check {
        RunMode::DISPLAY
    } else {
        RunMode::PERSON
    };
    let report = update::check_now(
        &env,
        &load,
        mode,
        Some(std::time::Duration::from_secs(30)),
        Some(&sessions),
    )
    .await?;

    let wanted = |id: &str| args.ids.is_empty() || args.ids.iter().any(|w| w == id);
    let unknown: Vec<&String> = args
        .ids
        .iter()
        .filter(|id| !report.items.iter().any(|i| &i.install_id == *id))
        .collect();
    println!(
        "  {} {}",
        style("▌").fg(ACCENT),
        style("BAAM skills").bold()
    );
    if !live {
        println!(
            "    {}",
            style("BAAM's listing could not be reached, so nothing was changed.").yellow()
        );
    }
    let shown: Vec<_> = report
        .items
        .iter()
        .filter(|i| wanted(&i.install_id))
        .collect();
    if shown.is_empty() {
        println!("    {}", style("no skills installed from BAAM").dim());
    }
    for item in &shown {
        print_item(item);
    }
    for id in &unknown {
        println!(
            "    {} {}",
            style("·").dim(),
            style(format!("{id} is not a skill Biorouter tracks from BAAM")).dim()
        );
    }
    if args.ids.is_empty() {
        print_removed_skill_copies(&env);
    }
    if args.check {
        return failed_exit(
            shown
                .iter()
                .any(|i| i.state == biorouter::agents::skill_package::update::UpdateState::Failed),
        );
    }

    let waiting: Vec<_> = shown
        .iter()
        .filter(|i| i.state.needs_person())
        .map(|i| (*i).clone())
        .collect();
    let mut chosen = Vec::new();
    if !waiting.is_empty() && live {
        use std::io::IsTerminal;
        let can_ask = std::io::stdin().is_terminal();
        for item in &waiting {
            let yes = args.yes || (can_ask && ask_default_no(update_question(item)).await?);
            if yes {
                chosen.push(item.install_id.clone());
            }
        }
        if !args.yes && !can_ask {
            println!(
                "    {}",
                style("Run `biorouter skill update --yes` to apply these, keeping a copy of each.")
                    .dim()
            );
        }
    }
    let mut failed = report.failed;
    if !chosen.is_empty() {
        let applied = update::apply_now(&env, &load, &chosen, Some(&sessions)).await?;
        failed = applied.failed;
        for item in applied
            .items
            .iter()
            .filter(|i| chosen.contains(&i.install_id))
        {
            print_item(item);
        }
    }
    failed_exit(failed)
}

fn failed_exit(failed: bool) -> Result<()> {
    if failed {
        bail!("Some skills could not be updated. Run `biorouter skill update` again, or see `biorouter skill update --history`.");
    }
    Ok(())
}

/// The one dim line an interactive session prints before its first prompt
/// about the skill notices the terminal has not shown, or nothing.
pub fn session_notice_line(
    notices: &[biorouter::agents::skill_package::update::SkillNotice],
) -> Option<String> {
    use biorouter::agents::skill_package::update::NoticeKind;
    let names = |kind: NoticeKind| -> Vec<&str> {
        let mut names: Vec<&str> = notices
            .iter()
            .filter(|n| n.kind == kind)
            .map(|n| n.install_id.as_str())
            .collect();
        names.sort();
        names.dedup();
        names
    };
    let (changed, failed) = (names(NoticeKind::Changed), names(NoticeKind::Failed));
    let mut parts = Vec::new();
    match changed.len() {
        0 => {}
        1 => parts.push(format!(
            "{} was not updated because you changed it",
            changed[0]
        )),
        _ => parts.push(format!(
            "{} were not updated because you changed them",
            changed.join(", ")
        )),
    }
    match failed.len() {
        0 => {}
        1 => parts.push(format!("{} could not be updated", failed[0])),
        _ => parts.push(format!("{} could not be updated", failed.join(", "))),
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!(
        "Skills: {}. Run `biorouter skill update` to review.",
        parts.join(", and ")
    ))
}

/// How often a terminal session looks whether its own turn has ended before
/// it applies skill updates. A turn in a terminal is short, so this is much
/// shorter than the daemon's five minutes; each look reads one atomic.
const SESSION_DEFER_STEP: std::time::Duration = std::time::Duration::from_secs(5);

/// What one terminal session's skill update run did.
#[derive(Debug)]
pub(crate) enum SessionSkillRun {
    /// A run that could act finished within the daemon's cadence (a day, or an
    /// hour after an offline one), or another Biorouter has claimed the next
    /// one: nothing was fetched or read.
    NotDue,
    /// The session's turn did not end within the deferral limit; left for the
    /// next run.
    Deferred,
    /// The run, as `update::run_between_turns` answered.
    Ran(anyhow::Result<biorouter::agents::skill_package::update::RunReport>),
}

/// The run a terminal session makes: only when the daemon's cadence says one
/// is due ([`update::scheduled_run_due`]), only once `turns` (the session's
/// own) are not running, as the daemon defers for its turns, and only when
/// this session is the one that claims it
/// ([`update::claim_scheduled_run`]), so sessions opened together make one run
/// between them. `load` fetches the declarations, and is not called unless the
/// run goes ahead. The person may send a message at any point after that, so
/// the run looks again before each folder it changes
/// ([`update::run_between_turns`]).
pub(crate) async fn session_skill_run<L, F>(
    env: &biorouter::agents::skill_package::update::UpdateEnv,
    sessions: Option<&biorouter::session::SessionManager>,
    turns: &biorouter::agents::skill_package::update::Turns,
    step: std::time::Duration,
    limit: std::time::Duration,
    load: L,
) -> SessionSkillRun
where
    L: FnOnce() -> F,
    F: std::future::Future<Output = biorouter::marketplace_declarations::DeclarationsLoad>,
{
    use biorouter::agents::skill_package::update;
    let due_env = env.clone();
    let due = tokio::task::spawn_blocking(move || update::scheduled_run_due(&due_env))
        .await
        .unwrap_or(false);
    if !due {
        return SessionSkillRun::NotDue;
    }
    if !update::wait_until_idle(|| turns.running(), step, limit).await {
        return SessionSkillRun::Deferred;
    }
    let claim_env = env.clone();
    match tokio::task::spawn_blocking(move || update::claim_scheduled_run(&claim_env)).await {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) => return SessionSkillRun::NotDue,
        Ok(Err(error)) => return SessionSkillRun::Ran(Err(error)),
        Err(error) => return SessionSkillRun::Ran(Err(error.into())),
    }
    let load = load().await;
    match update::run_between_turns(env, &load, sessions, turns, step, limit).await {
        Some(result) => SessionSkillRun::Ran(result),
        None => SessionSkillRun::Deferred,
    }
}

/// The turns a terminal session keeps its skill updates clear of: its own
/// agent's. A turn in another terminal session, or in the desktop app, is in
/// another process and is not seen.
pub(crate) fn session_turns(
    agent: std::sync::Arc<biorouter::agents::Agent>,
) -> biorouter::agents::skill_package::update::Turns {
    use biorouter::agents::loop_phase::LoopPhase;
    biorouter::agents::skill_package::update::Turns::new(move || {
        agent.loop_phase_snapshot().0 != LoopPhase::Idle
    })
}

/// A turn this terminal session runs on its agent, from the message being sent
/// until this is dropped, however the turn ends. The agent's loop marks itself
/// idle only when it runs to its end: a turn the person cancels (its stream is
/// dropped), one that fails, and a slash command that answers without the loop
/// all leave the phase where it was, and [`session_turns`] would wait for a
/// turn that is over.
pub(crate) struct SessionTurn(std::sync::Arc<biorouter::agents::Agent>);

impl SessionTurn {
    pub(crate) fn start(agent: &std::sync::Arc<biorouter::agents::Agent>) -> Self {
        agent.loop_phase_prologue();
        Self(agent.clone())
    }
}

impl Drop for SessionTurn {
    fn drop(&mut self) {
        self.0.mark_loop_idle();
    }
}

/// What an interactive `biorouter session` does about skill updates: claim
/// the notices the terminal has not shown and print one dim line, then, when
/// the daemon's cadence says a run is due and no other Biorouter has taken it,
/// make the same run the daemon makes, in this process and silently, between
/// this session's turns. Only when standard input and output are both terminals.
pub fn start_session_skill_updates(
    sessions: std::sync::Arc<biorouter::session::SessionManager>,
    agent: std::sync::Arc<biorouter::agents::Agent>,
) {
    use biorouter::agents::skill_package::update::{self, NoticeSurface, UpdateEnv};
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return;
    }
    let env = UpdateEnv::biorouter();
    match update::claim_notices(&env, NoticeSurface::Terminal) {
        Ok(notices) => {
            if let Some(line) = session_notice_line(&notices) {
                println!("{}", style(line).dim());
            }
        }
        Err(error) => tracing::debug!(%error, "could not read the skill update notices"),
    }
    tokio::spawn(async move {
        let repair_env = env.clone();
        let _ = tokio::task::spawn_blocking(move || update::repair_at_start(&repair_env)).await;
        let run = session_skill_run(
            &env,
            Some(&*sessions),
            &session_turns(agent),
            SESSION_DEFER_STEP,
            update::DEFER_LIMIT,
            update::fresh_load,
        )
        .await;
        match run {
            SessionSkillRun::NotDue | SessionSkillRun::Ran(Ok(_)) => {}
            SessionSkillRun::Deferred => {
                tracing::debug!(
                    "skill updates waited for this session's turn; left for the next run"
                )
            }
            SessionSkillRun::Ran(Err(error)) => {
                tracing::debug!(error = %format!("{error:#}"), "skill update run in this session")
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    /// A saved copy of `id` in `env`'s backup root, routine or the person's.
    fn plant_copy(
        env: &biorouter::agents::skill_package::update::UpdateEnv,
        id: &str,
        stamp: &str,
        routine: bool,
    ) {
        use biorouter::agents::skill_package::backup;
        let name = format!(
            "{id}/{stamp}-{}",
            if routine { "update" } else { "changed" }
        );
        let folder = backup::folder_of(&env.backup_root(), &name).unwrap();
        fs::create_dir_all(folder.join(backup::TREE)).unwrap();
        fs::write(folder.join(backup::TREE).join("SKILL.md"), "copy\n").unwrap();
        backup::write_meta(
            &folder,
            &backup::BackupMeta {
                reason: if routine {
                    backup::BackupReason::Update
                } else {
                    backup::BackupReason::Changed
                },
                from: Default::default(),
                to: Default::default(),
                registry_id: Some(id.to_owned()),
                routine,
                time: stamp.to_owned(),
            },
        )
        .unwrap();
    }

    /// `remove` says when copies of the person's edits outlive the removal,
    /// and `skill update` lists the copies of skills no longer installed,
    /// never those of one still installed.
    #[test]
    fn copies_of_removed_skills_are_said_and_listed() {
        let tmp = TempDir::new().unwrap();
        let env = biorouter::agents::skill_package::update::UpdateEnv {
            root: tmp.path().join("skills"),
            seeded_root: tmp.path().join("seeded"),
            state_dir: tmp.path().join("state"),
            legacy: Default::default(),
        };
        fs::create_dir_all(env.root.join("installed")).unwrap();
        assert_eq!(kept_copies_line(&env, "gone"), None);
        assert!(removed_skill_copies(&env).is_empty());

        plant_copy(&env, "gone", "20261101T000000Z", false);
        plant_copy(&env, "installed", "20261101T000000Z", true);
        let line = kept_copies_line(&env, "gone").unwrap();
        assert!(
            line.starts_with("1 earlier copy of your edits is kept"),
            "{line}"
        );
        assert!(line.contains("on the Skills page"), "{line}");
        assert!(line.contains("--delete-backups gone"), "{line}");
        plant_copy(&env, "gone", "20261102T000000Z", false);
        assert!(kept_copies_line(&env, "gone")
            .unwrap()
            .starts_with("2 earlier copies of your edits are kept"));

        let removed = removed_skill_copies(&env);
        assert_eq!(
            removed
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            vec!["gone"]
        );
        assert_eq!(removed[0].1.len(), 2);
    }

    fn write_skill(root: &Path, rel: &str, name: &str, desc: &str) {
        let dir = root.join(rel);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {desc}\n---\nBody\n"),
        )
        .unwrap();
    }

    /// Run the shared backend discovery over explicit roots and map into CLI
    /// rows — what `collect_installed_skills` does, minus the global default
    /// directories (which unit tests must not touch).
    fn installed_at(roots: &[PathBuf]) -> Vec<InstalledSkill> {
        installed_from_backend(SkillsClient::discover_skills_in_directories(roots))
    }

    /// A skills tree with every shape the backend discovers: single skill,
    /// bundle sub-skills, an ambiguous last-component slug, broken
    /// frontmatter, and one dir nested too deep for the backend to see.
    fn sample_tree() -> (TempDir, Vec<InstalledSkill>) {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_skill(root, "my-skill", "My Skill", "A single skill");
        write_skill(root, "superpowers/brainstorming", "brainstorming", "Ideas");
        write_skill(root, "superpowers/debugging", "debugging", "Bugs");
        write_skill(root, "pack-a/tool", "alpha-tool", "Ambiguous a");
        write_skill(root, "pack-b/tool", "beta-tool", "Ambiguous b");
        write_skill(
            root,
            "too/deep/skill",
            "invisible",
            "Backend never sees this",
        );
        let broken = root.join("broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("SKILL.md"), "no frontmatter here").unwrap();
        let skills = installed_at(&[root.to_path_buf()]);
        (tmp, skills)
    }

    // ── discovery ────────────────────────────────────────────────────────────

    #[test]
    fn discovery_is_the_backends_own() {
        let (tmp, skills) = sample_tree();
        let slugs: Vec<&str> = skills.iter().map(|s| s.slug.as_str()).collect();
        assert_eq!(
            slugs,
            vec![
                "my-skill",
                "pack-a/tool",
                "pack-b/tool",
                "superpowers/brainstorming",
                "superpowers/debugging",
            ],
            "three-deep SKILL.md and backend-rejected frontmatter must be \
             invisible, exactly like in the backend"
        );

        let single = skills.iter().find(|s| s.slug == "my-skill").unwrap();
        assert_eq!(single.name, "My Skill");
        assert_eq!(single.bundle, None);
        assert_eq!(
            single.source_root,
            tmp.path(),
            "each skill must carry the root it was discovered under"
        );

        let sub = skills
            .iter()
            .find(|s| s.slug == "superpowers/brainstorming")
            .unwrap();
        assert_eq!(sub.name, "brainstorming");
        assert_eq!(sub.bundle.as_deref(), Some("superpowers"));
    }

    /// A slug is a logical identifier with a `/` separator on every platform,
    /// not a rendered path.
    ///
    /// ⚠ The first assertion is the one that was failing, and it can only
    /// FAIL on Windows: `Path::join` is what makes the relative path
    /// multi-component, and only there does the native separator differ from
    /// `/`. On Unix it passes against the broken `to_string_lossy`
    /// implementation too, so treat a green run here as no evidence — the
    /// mutation check for it lives on Windows CI.
    ///
    /// The second assertion is the one with teeth everywhere: it rejects the
    /// tempting `replace('\\', "/")` shortcut. A backslash is a legal
    /// character in a Unix directory name, so that version would split one
    /// real component into a fake two and hand the user a slug that resolves
    /// to nothing.
    #[test]
    fn a_slug_separator_is_a_slash_on_every_platform() {
        assert_eq!(
            slug_from_relative_path(&Path::new("superpowers").join("brainstorming")),
            "superpowers/brainstorming",
            "a nested slug joins its components with '/', never the platform separator"
        );

        #[cfg(unix)]
        assert_eq!(
            slug_from_relative_path(Path::new("odd\\name")),
            "odd\\name",
            "a backslash inside a single Unix directory name is part of the name, \
             not a separator to rewrite"
        );

        assert_eq!(
            slug_from_relative_path(Path::new("my-skill")),
            "my-skill",
            "a one-component slug is unchanged"
        );
    }

    // Finding 6 parity: the backend's YAML parser accepts frontmatter the old
    // line-based CLI parser could not (e.g. a folded multi-line description),
    // and the CLI must see the identical identifier + description.
    #[test]
    fn discovery_applies_backend_yaml_frontmatter_semantics() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("folded");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            "---\nname: folded-skill\ndescription: >-\n  Line one\n  and line two\n---\nBody\n",
        )
        .unwrap();

        let skills = installed_at(&[tmp.path().to_path_buf()]);
        assert_eq!(skills.len(), 1);
        assert_eq!(skills[0].name, "folded-skill");
        assert_eq!(
            skills[0].description, "Line one and line two",
            "folded YAML scalar must parse exactly as the backend parses it"
        );
    }

    // Finding 5 parity: multiple roots, later root wins by frontmatter name —
    // the CLI must report the same winner the backend loads.
    #[test]
    fn discovery_scans_multiple_roots_with_later_root_winning() {
        let tmp = TempDir::new().unwrap();
        let early = tmp.path().join("early");
        let late = tmp.path().join("late");
        write_skill(&early, "shared", "shared-skill", "From early root");
        write_skill(&late, "shared", "shared-skill", "From late root");
        write_skill(&early, "only-early", "only-early", "Unshadowed");

        let skills = installed_at(&[early.clone(), late.clone()]);
        assert_eq!(skills.len(), 2);
        let shared = skills.iter().find(|s| s.name == "shared-skill").unwrap();
        assert_eq!(shared.description, "From late root");
        assert_eq!(shared.source_root, late, "later root must shadow earlier");
        let unshadowed = skills.iter().find(|s| s.name == "only-early").unwrap();
        assert_eq!(unshadowed.source_root, early);
    }

    // ── identifier resolution ────────────────────────────────────────────────

    #[test]
    fn resolves_frontmatter_name_directly() {
        let (_tmp, skills) = sample_tree();
        let target = resolve_identifier(&skills, "My Skill").unwrap();
        assert_eq!(
            target,
            ResolvedTarget::Skill {
                name: "My Skill".into(),
                slug: "my-skill".into(),
                bundle: None,
                via_slug: false,
            }
        );
        assert_eq!(target_identifier(&target), "My Skill");
        assert!(slug_mapping_note(&target).is_none());
    }

    #[test]
    fn resolves_name_case_insensitively_but_writes_exact_name() {
        let (_tmp, skills) = sample_tree();
        let target = resolve_identifier(&skills, "MY SKILL").unwrap();
        assert_eq!(target_identifier(&target), "My Skill");
    }

    #[test]
    fn resolves_slug_to_frontmatter_name_with_mapping_note() {
        let (_tmp, skills) = sample_tree();
        let target = resolve_identifier(&skills, "my-skill").unwrap();
        match &target {
            ResolvedTarget::Skill { name, via_slug, .. } => {
                assert_eq!(name, "My Skill");
                assert!(via_slug);
            }
            other => panic!("expected skill, got {other:?}"),
        }
        let note = slug_mapping_note(&target).expect("slug → name mapping must be surfaced");
        assert!(note.contains("my-skill") && note.contains("My Skill"));
    }

    #[test]
    fn resolves_bundle_name_to_bundle_target() {
        let (_tmp, skills) = sample_tree();
        let target = resolve_identifier(&skills, "superpowers").unwrap();
        assert_eq!(
            target,
            ResolvedTarget::Bundle {
                name: "superpowers".into(),
                skills: 2,
            }
        );
        assert_eq!(target_identifier(&target), "superpowers");
    }

    #[test]
    fn resolves_bundle_sub_skill_by_name() {
        let (_tmp, skills) = sample_tree();
        let target = resolve_identifier(&skills, "brainstorming").unwrap();
        match target {
            ResolvedTarget::Skill {
                name,
                bundle,
                via_slug,
                ..
            } => {
                assert_eq!(name, "brainstorming");
                assert_eq!(bundle.as_deref(), Some("superpowers"));
                assert!(!via_slug, "name match wins over slug match");
            }
            other => panic!("expected skill, got {other:?}"),
        }
    }

    #[test]
    fn ambiguous_slug_component_is_rejected_with_candidates() {
        let (_tmp, skills) = sample_tree();
        let err = resolve_identifier(&skills, "tool").unwrap_err().to_string();
        assert!(err.contains("ambiguous"), "{err}");
        assert!(
            err.contains("pack-a/tool") && err.contains("pack-b/tool"),
            "{err}"
        );
    }

    // Finding 2: a frontmatter-name match must not silently shadow a
    // different skill whose slug equals that name — collect across
    // namespaces and report distinct targets.
    #[test]
    fn name_matching_another_skills_slug_is_ambiguous_across_namespaces() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        // Skill at slug `alpha` is NAMED "shadow"; a different skill LIVES at
        // slug `shadow`. The old tiered resolution silently picked the first.
        write_skill(root, "alpha", "shadow", "Name is shadow");
        write_skill(root, "shadow", "something-else", "Slug is shadow");
        let skills = installed_at(&[root.to_path_buf()]);

        let err = resolve_identifier(&skills, "shadow")
            .unwrap_err()
            .to_string();
        assert!(err.contains("ambiguous"), "{err}");
        assert!(
            err.contains("skill 'shadow' (alpha)")
                && err.contains("skill 'something-else' (shadow)"),
            "both distinct targets must be listed as candidates: {err}"
        );
    }

    #[test]
    fn name_matching_a_bundle_directory_is_ambiguous_across_namespaces() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_skill(root, "sp", "superpowers", "A skill named like the bundle");
        write_skill(root, "superpowers/brainstorming", "brainstorming", "Ideas");
        let skills = installed_at(&[root.to_path_buf()]);

        let err = resolve_identifier(&skills, "superpowers")
            .unwrap_err()
            .to_string();
        assert!(err.contains("ambiguous"), "{err}");
        assert!(
            err.contains("skill 'superpowers' (sp)") && err.contains("bundle 'superpowers'"),
            "skill and bundle candidates must both be listed: {err}"
        );
    }

    #[test]
    fn same_skill_matched_via_name_and_slug_is_a_single_target() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        // name == slug for the same skill: two namespace hits, one target.
        write_skill(root, "solo", "solo", "Name equals slug");
        let skills = installed_at(&[root.to_path_buf()]);

        let target = resolve_identifier(&skills, "solo").unwrap();
        match &target {
            ResolvedTarget::Skill { name, via_slug, .. } => {
                assert_eq!(name, "solo");
                assert!(!via_slug, "name match must be the reported route");
            }
            other => panic!("expected skill, got {other:?}"),
        }
    }

    #[test]
    fn full_slug_disambiguates() {
        let (_tmp, skills) = sample_tree();
        let target = resolve_identifier(&skills, "pack-a/tool").unwrap();
        assert_eq!(target_identifier(&target), "alpha-tool");
    }

    #[test]
    fn unknown_identifier_gets_suggestions() {
        let (_tmp, skills) = sample_tree();
        let err = resolve_identifier(&skills, "brainstorm")
            .unwrap_err()
            .to_string();
        assert!(err.contains("Did you mean"), "{err}");
        assert!(err.contains("brainstorming"), "{err}");

        let err = resolve_identifier(&skills, "zzz-nothing")
            .unwrap_err()
            .to_string();
        assert!(err.contains("biorouter skill list"), "{err}");
    }

    #[test]
    fn backend_rejected_skill_is_invisible_and_not_resolvable() {
        // The backend never loads a SKILL.md whose frontmatter fails to
        // parse, so toggling it would be a silent no-op — the CLI reports it
        // as not installed instead of listing a phantom entry.
        let (_tmp, skills) = sample_tree();
        assert!(
            !skills.iter().any(|s| s.slug == "broken"),
            "backend-rejected file must not be listed"
        );
        let err = resolve_identifier(&skills, "broken")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("No installed skill or bundle matches"),
            "{err}"
        );
    }

    // ── typed resolution errors + stale-entry cleanup gating ─────────────────

    // Finding 3: only a genuine zero-match may trigger handle_enable's
    // stale-entry cleanup; ambiguity and other failures must surface.
    #[test]
    fn resolution_errors_are_typed_no_match_vs_fatal() {
        let (_tmp, skills) = sample_tree();
        assert!(
            matches!(
                resolve_identifier(&skills, "zzz-nothing"),
                Err(ResolveError::NoMatch(_))
            ),
            "unknown identifier is a genuine zero-match"
        );
        assert!(
            matches!(
                resolve_identifier(&skills, "tool"),
                Err(ResolveError::Fatal(_))
            ),
            "ambiguity is fatal, never a stale-cleanup trigger"
        );
        assert!(
            matches!(
                resolve_identifier(&skills, "   "),
                Err(ResolveError::Fatal(_))
            ),
            "empty query is fatal"
        );
    }

    #[test]
    fn enable_does_not_treat_ambiguity_as_a_stale_entry() {
        let (_tmp, skills) = sample_tree();
        let cfg = TempDir::new().unwrap();
        let path = cfg.path().join("skills-config.json");
        // 'tool' is ambiguous (pack-a/tool vs pack-b/tool) AND present in the
        // disabled list — the old code deleted it and reported "no installed
        // skill matches", suppressing the ambiguity error.
        fs::write(&path, r#"{"disabled":["tool"],"future":{"keep":1}}"#).unwrap();

        let err = enable_with(&skills, &path, "tool").unwrap_err().to_string();
        assert!(err.contains("ambiguous"), "ambiguity must surface: {err}");

        let reread: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            reread["disabled"],
            json!(["tool"]),
            "config must be untouched on a fatal resolution error"
        );
        assert_eq!(reread["future"], json!({"keep": 1}));
    }

    #[test]
    fn enable_cleans_up_stale_entry_only_on_genuine_zero_match() {
        let (_tmp, skills) = sample_tree();
        let cfg = TempDir::new().unwrap();
        let path = cfg.path().join("skills-config.json");
        fs::write(&path, r#"{"disabled":["ghost-skill"]}"#).unwrap();

        enable_with(&skills, &path, "ghost-skill").unwrap();
        let reread: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(reread["disabled"], json!([]), "stale entry cleaned up");
    }

    // ── skills-config.json mutation ──────────────────────────────────────────

    #[test]
    fn disable_and_enable_are_idempotent() {
        let mut config = json!({});
        assert!(set_disabled_state(&mut config, "My Skill", true).unwrap());
        assert!(
            !set_disabled_state(&mut config, "My Skill", true).unwrap(),
            "second disable must be a no-op"
        );
        assert_eq!(config["disabled"], json!(["My Skill"]));

        assert!(set_disabled_state(&mut config, "My Skill", false).unwrap());
        assert!(
            !set_disabled_state(&mut config, "My Skill", false).unwrap(),
            "second enable must be a no-op"
        );
        assert_eq!(config["disabled"], json!([]));
    }

    #[test]
    fn mutation_preserves_unknown_fields_and_other_entries() {
        let mut config = json!({
            "disabled": ["keep-me"],
            "future": {"nested": true},
            "note": "GUI forward-compat"
        });
        set_disabled_state(&mut config, "My Skill", true).unwrap();
        assert_eq!(config["disabled"], json!(["keep-me", "My Skill"]));
        assert_eq!(config["future"], json!({"nested": true}));
        assert_eq!(config["note"], json!("GUI forward-compat"));

        set_disabled_state(&mut config, "keep-me", false).unwrap();
        assert_eq!(config["disabled"], json!(["My Skill"]));
        assert_eq!(config["future"], json!({"nested": true}));
    }

    #[test]
    fn malformed_disabled_field_is_an_error_not_a_clobber() {
        let mut config = json!({"disabled": "not-an-array"});
        let err = set_disabled_state(&mut config, "x", true).unwrap_err();
        assert!(err.to_string().contains("array"), "{err}");
        assert_eq!(
            config["disabled"], "not-an-array",
            "the malformed value must be left untouched"
        );
    }

    #[test]
    fn load_write_round_trip_preserves_unknown_fields_on_disk() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("skills-config.json");
        fs::write(
            &path,
            r#"{"disabled":["a"],"future":{"keep":1},"note":"hi"}"#,
        )
        .unwrap();

        let mut config = load_skills_config(&path).unwrap();
        set_disabled_state(&mut config, "b", true).unwrap();
        write_skills_config(&path, &config).unwrap();

        let reread: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(reread["disabled"], json!(["a", "b"]));
        assert_eq!(reread["future"], json!({"keep": 1}));
        assert_eq!(reread["note"], json!("hi"));
    }

    #[test]
    fn load_handles_absent_empty_and_invalid_files() {
        let tmp = TempDir::new().unwrap();

        let absent = tmp.path().join("absent.json");
        assert_eq!(load_skills_config(&absent).unwrap(), json!({}));

        let empty = tmp.path().join("empty.json");
        fs::write(&empty, "  \n").unwrap();
        assert_eq!(load_skills_config(&empty).unwrap(), json!({}));

        let invalid = tmp.path().join("invalid.json");
        fs::write(&invalid, "{ not json").unwrap();
        assert!(load_skills_config(&invalid).is_err(), "must not clobber");

        let non_object = tmp.path().join("array.json");
        fs::write(&non_object, "[1,2]").unwrap();
        assert!(load_skills_config(&non_object).is_err());
    }

    #[test]
    fn write_creates_parent_dirs_and_valid_json() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("nested/dir/skills-config.json");
        write_skills_config(&path, &json!({"disabled": ["x"]})).unwrap();
        let reread: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(reread, json!({"disabled": ["x"]}));
        assert!(
            !path.with_extension("json.tmp").exists(),
            "temp file must be renamed away"
        );
    }

    // ── locked read-modify-write (finding 1) ─────────────────────────────────

    // Concurrent writers must serialize on the advisory lock: every update
    // lands, unknown fields survive. With the old fixed `.json.tmp` staging
    // name and no lock, concurrent writers could clobber each other's temp
    // file and drop updates.
    #[test]
    fn concurrent_locked_mutations_lose_no_updates() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("skills-config.json");
        fs::write(&path, r#"{"disabled":[],"note":"keep"}"#).unwrap();

        let threads: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    mutate_skills_config(&path, |config| {
                        set_disabled_state(config, &format!("skill-{i}"), true)
                    })
                    .unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }

        let reread: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let disabled = disabled_set(&reread);
        for i in 0..8 {
            assert!(
                disabled.contains(&format!("skill-{i}")),
                "update for skill-{i} was lost: {reread}"
            );
        }
        assert_eq!(reread["note"], json!("keep"), "unknown fields must survive");
    }

    // The mutation must re-read the file fresh under the lock — a write by
    // another surface (GUI, second CLI) after any earlier read still lands in
    // the final file.
    #[test]
    fn mutation_rereads_the_file_fresh_under_the_lock() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("skills-config.json");
        fs::write(&path, r#"{"disabled":["a","external"],"gui":true}"#).unwrap();

        let (changed, _) =
            mutate_skills_config(&path, |config| set_disabled_state(config, "b", true)).unwrap();
        assert!(changed);

        let reread: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(reread["disabled"], json!(["a", "external", "b"]));
        assert_eq!(reread["gui"], json!(true));
    }

    // ── list output ──────────────────────────────────────────────────────────

    #[test]
    fn list_rows_reflect_backend_enabled_semantics() {
        let (_tmp, skills) = sample_tree();

        // Disable one skill by frontmatter name and one whole bundle.
        let disabled: HashSet<String> = ["My Skill".to_string(), "superpowers".to_string()]
            .into_iter()
            .collect();
        let rows = list_rows(&skills, &disabled);
        let by_slug = |slug: &str| rows.iter().find(|(s, _, _)| s == slug).unwrap();

        let (_, name, enabled) = by_slug("my-skill");
        assert_eq!(name, "My Skill");
        assert!(!enabled, "name-disabled skill must show as disabled");

        assert!(
            !by_slug("superpowers/brainstorming").2 && !by_slug("superpowers/debugging").2,
            "bundle disable must cover every sub-skill"
        );

        assert!(by_slug("pack-a/tool").2, "untouched skill stays enabled");
    }

    // ── J-P06: superseded names ──────────────────────────────────────────────

    /// `viz-old-tracks` merged into `viz-new-tracks`, its folder holding the
    /// redirect stub biorouter-skills generates.
    fn merged_tree() -> (TempDir, Vec<InstalledSkill>) {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_skill(root, "viz/new-tracks", "viz-new-tracks", "Tracks");
        let stub = root.join("viz/old-tracks");
        fs::create_dir_all(&stub).unwrap();
        fs::write(
            stub.join("SKILL.md"),
            "---\nname: viz-old-tracks\ndescription: \"Moved: now part of viz-new-tracks.\"\n\
             metadata:\n  status: \"superseded_by:viz/viz-new-tracks\"\n---\n\npointer\n",
        )
        .unwrap();
        let skills = installed_at(&[root.to_path_buf()]);
        (tmp, skills)
    }

    fn disabled_on_disk(path: &Path) -> serde_json::Value {
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(path).unwrap()).unwrap()
            ["disabled"]
            .clone()
    }

    #[test]
    fn a_machine_wide_entry_under_a_superseded_name_lists_its_replacement_as_off() {
        let (_tmp, skills) = merged_tree();
        let disabled: HashSet<String> = ["viz-old-tracks".to_string()].into_iter().collect();
        let rows = list_rows(&skills, &disabled);
        let replacement = rows.iter().find(|(_, n, _)| n == "viz-new-tracks").unwrap();
        assert!(
            !replacement.2,
            "skill list must show what the agent will do: the old name's entry switches its replacement off"
        );
    }

    #[test]
    fn disabling_a_superseded_name_writes_its_replacement() {
        let (_tmp, skills) = merged_tree();
        let cfg = TempDir::new().unwrap();
        let path = cfg.path().join("skills-config.json");

        disable_with(&skills, &path, "viz-old-tracks").unwrap();
        assert_eq!(disabled_on_disk(&path), json!(["viz-new-tracks"]));
    }

    #[test]
    fn enabling_a_replacement_clears_the_old_names_that_keep_it_off() {
        let (_tmp, skills) = merged_tree();
        let cfg = TempDir::new().unwrap();
        let path = cfg.path().join("skills-config.json");
        fs::write(&path, r#"{"disabled":["viz-old-tracks","other"]}"#).unwrap();

        enable_with(&skills, &path, "viz-new-tracks").unwrap();
        assert_eq!(disabled_on_disk(&path), json!(["other"]));
    }

    /// `skill list` marks a moved row, so a switch on it that changes another
    /// row is not a surprise.
    #[test]
    fn skill_list_marks_a_moved_row() {
        let (_tmp, skills) = merged_tree();
        let stub = skills.iter().find(|s| s.name == "viz-old-tracks").unwrap();
        assert_eq!(
            moved_note(stub).as_deref(),
            Some("moved into viz-new-tracks, whose state it shows")
        );
        let live = skills.iter().find(|s| s.name == "viz-new-tracks").unwrap();
        assert_eq!(moved_note(live), None);
    }

    /// A component that moved into another bundle stays off while the bundle
    /// it sat in is off, and `enable` says so instead of claiming it is on:
    /// the test drives `enable_with` and reads what it prints.
    #[test]
    fn a_disabled_old_bundle_keeps_a_component_that_moved_out_off() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_skill(root, "single/cells", "single-cells", "Cells");
        write_skill(root, "crispr/perturb", "crispr-perturb", "Perturb");
        let stub = root.join("single/perturb");
        fs::create_dir_all(&stub).unwrap();
        fs::write(
            stub.join("SKILL.md"),
            "---\nname: single-perturb\ndescription: \"Moved\"\nmetadata:\n  status: \
             \"superseded_by:crispr/crispr-perturb\"\n---\n\npointer\n",
        )
        .unwrap();
        let skills = installed_at(&[root.to_path_buf()]);
        let disabled: HashSet<String> = ["single".to_string()].into_iter().collect();

        let rows = list_rows(&skills, &disabled);
        let perturb = rows.iter().find(|(_, n, _)| n == "crispr-perturb").unwrap();
        assert!(!perturb.2, "skill list shows what the agent will do");
        assert_eq!(
            redirects_of(&skills).bundles_keeping_off("crispr-perturb", &disabled),
            ["single"]
        );
        assert!(kept_off_by_old_bundle("crispr-perturb", "single", "!")
            .contains("Run `biorouter skill enable single`"));

        // `enable` itself: neither "enabled" nor "already enabled", which would
        // both be false, and the reason it stays off.
        let path = tmp.path().join("skills-config.json");
        fs::write(&path, r#"{"disabled":["single"]}"#).unwrap();
        let said = enable_with(&skills, &path, "crispr-perturb")
            .unwrap()
            .join("\n");
        assert!(!said.contains("already enabled"), "{said}");
        assert!(!said.contains("enabled skill"), "{said}");
        assert!(
            said.contains("crispr-perturb stays off while the bundle single is disabled"),
            "{said}"
        );
        assert_eq!(
            disabled_set(&serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap()),
            HashSet::from(["single".to_string()]),
            "the old bundle is left alone: clearing it would switch the rest of it on"
        );

        // With its own entry cleared, it says what changed and still why.
        fs::write(&path, r#"{"disabled":["single","crispr-perturb"]}"#).unwrap();
        let said = enable_with(&skills, &path, "crispr-perturb")
            .unwrap()
            .join("\n");
        assert!(said.contains("from the disabled list"), "{said}");
        assert!(!said.contains("enabled skill"), "{said}");
        assert!(said.contains("stays off while the bundle single"), "{said}");
    }

    #[test]
    fn disabled_set_reads_the_exact_gui_written_shape() {
        // The GUI writes {"disabled": [...]} via JSON.stringify(..., 2).
        let config: serde_json::Value =
            serde_json::from_str("{\n  \"disabled\": [\n    \"a\",\n    \"b\"\n  ]\n}").unwrap();
        let set = disabled_set(&config);
        assert!(set.contains("a") && set.contains("b"));
        assert_eq!(disabled_set(&json!({})), HashSet::new());
    }

    fn plan_named(id: &str) -> biorouter::agents::skill_package::ImportPlan {
        use biorouter::agents::skill_package::{Evidence, ImportKind, ImportPlan, PlannedSkill};
        ImportPlan {
            kind: ImportKind::Single,
            id: id.to_string(),
            display_name: id.to_string(),
            version: None,
            entry_point: None,
            groups: Default::default(),
            components: vec![PlannedSkill {
                name: id.to_string(),
                description: "a package that shadows a name".to_string(),
                directory: id.to_string(),
                group: None,
                entry_point: false,
            }],
            evidence: Evidence::SingleSkill,
            ambiguity: None,
            source: Default::default(),
            origin: None,
            baam: None,
            shadows: Vec::new(),
            files: vec![("SKILL.md".to_string(), b"---\nname: x\n---\n".to_vec())],
        }
    }

    /// QA-D F10: over a SHIPPED name the pre-install check must never
    /// recommend `--force` — the installer refuses a shipped name whatever
    /// `--force` says — and must answer with the installer's own refusal,
    /// with or without the flag, before anything is written.
    ///
    /// Under the process-wide environment lock with the root pinned to a temp
    /// tree, like every test here that resolves `Paths`: the installer's guard
    /// reads the seeded root from `Paths`, and an unpinned read could land on
    /// the developer's real skills directory or race a test that moved it.
    #[test]
    fn a_shipped_name_is_never_answered_with_force_advice() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let _guard = crate::test_sandbox::relocate_path_root(tmp.path());
        let root = skills_root();
        assert!(
            root.starts_with(tmp.path()),
            "the fixture resolved to {} — refusing to write there",
            root.display()
        );
        let shipped = "about-biorouter";
        assert!(
            biorouter::agents::skills_extension::is_shipped_entry_name(shipped),
            "the fixture must use a name Biorouter really ships, or this proves nothing"
        );

        // The state the QA run met: the seeded copy is on disk, so the old
        // "exists → re-run with --force" branch was reachable.
        fs::create_dir_all(root.join(shipped)).unwrap();
        for force in [false, true] {
            let err = refuse_before_installing(&[plan_named(shipped)], &root, force)
                .unwrap_err()
                .to_string();
            assert!(!err.contains("--force"), "force={force}: {err}");
            assert!(err.contains("ships with Biorouter"), "force={force}: {err}");
        }

        // The positive controls: an ordinary name that exists still gets the
        // advice, and `--force` still lets it through.
        fs::create_dir_all(root.join("my-own-skill")).unwrap();
        let err = refuse_before_installing(&[plan_named("my-own-skill")], &root, false)
            .unwrap_err()
            .to_string();
        assert!(err.contains("Re-run with --force"), "{err}");
        refuse_before_installing(&[plan_named("my-own-skill")], &root, true).unwrap();

        // …and the shipped refusal belongs to Biorouter's own root only: the
        // same name under another root is somebody else's to install over.
        let elsewhere = tmp.path().join("elsewhere");
        refuse_before_installing(&[plan_named(shipped)], &elsewhere, false).unwrap();
    }

    fn notice(
        kind: biorouter::agents::skill_package::update::NoticeKind,
        id: &str,
    ) -> biorouter::agents::skill_package::update::SkillNotice {
        biorouter::agents::skill_package::update::SkillNotice {
            key: format!("{kind:?}:{id}:sha256-fixture"),
            install_id: id.to_string(),
            kind,
            text: format!("{id} notice text"),
            created_at: "2026-12-05T00:00:00Z".to_string(),
            shown: Default::default(),
        }
    }

    /// An interactive session prints at most one dim line about skill
    /// notices: names in a stable order, each once, and nothing when there is
    /// nothing to say.
    #[test]
    fn the_session_notice_line_is_one_line_or_nothing() {
        use biorouter::agents::skill_package::update::NoticeKind::{Changed, Failed};

        assert_eq!(session_notice_line(&[]), None);
        assert_eq!(
            session_notice_line(&[notice(Changed, "example-skill")]).as_deref(),
            Some(
                "Skills: example-skill was not updated because you changed it. \
                 Run `biorouter skill update` to review."
            )
        );
        let line = session_notice_line(&[
            notice(Failed, "example-c"),
            notice(Changed, "example-b"),
            notice(Changed, "example-a"),
            // A second notice for the same skill (a later release) names it once.
            notice(Changed, "example-b"),
        ])
        .expect("a line");
        assert_eq!(
            line,
            "Skills: example-a, example-b were not updated because you \
             changed them, and example-c could not be updated. Run `biorouter skill update` \
             to review."
        );
        assert!(!line.contains('\n'), "one line: {line}");
    }

    /// Skill folders and their update state of their own, under `tmp`.
    fn update_env(
        tmp: &TempDir,
        name: &str,
    ) -> biorouter::agents::skill_package::update::UpdateEnv {
        let env = biorouter::agents::skill_package::update::UpdateEnv {
            root: tmp.path().join(name).join("skills"),
            seeded_root: tmp.path().join(name).join("seeded"),
            state_dir: tmp.path().join(name).join("state"),
            legacy: Default::default(),
        };
        fs::create_dir_all(&env.root).unwrap();
        env
    }

    /// Declarations that list nothing, from a live copy.
    fn live_declarations() -> biorouter::marketplace_declarations::DeclarationsLoad {
        biorouter::marketplace_declarations::DeclarationsLoad {
            declarations: Default::default(),
            source: biorouter::marketplace::MarketplaceCatalogSource::Live,
            fetched_at: Some(std::time::SystemTime::now()),
        }
    }

    /// Terminal sessions opened together make one run between them: each finds
    /// it due and none is in a turn, but only the one that claims it fetches
    /// anything, however long that takes.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn sessions_opened_together_fetch_once() {
        use biorouter::agents::skill_package::update::{self, Turns};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use std::time::Duration;

        let tmp = TempDir::new().unwrap();
        let env = update_env(&tmp, "together");
        assert!(update::scheduled_run_due(&env));
        let fetched = Arc::new(AtomicUsize::new(0));
        let sessions: Vec<_> = (0..6)
            .map(|_| {
                let (env, fetched) = (env.clone(), fetched.clone());
                tokio::spawn(async move {
                    session_skill_run(
                        &env,
                        None,
                        &Turns::new(|| false),
                        Duration::from_millis(10),
                        Duration::from_millis(60),
                        move || async move {
                            fetched.fetch_add(1, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(300)).await;
                            live_declarations()
                        },
                    )
                    .await
                })
            })
            .collect();
        let mut ran = 0;
        for session in sessions {
            match session.await.unwrap() {
                SessionSkillRun::Ran(Ok(report)) => {
                    assert!(report.acted);
                    ran += 1;
                }
                SessionSkillRun::NotDue => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(
            (fetched.load(Ordering::SeqCst), ran),
            (1, 1),
            "sessions opened together each fetched"
        );
        assert!(!update::scheduled_run_due(&env));
    }

    /// A real agent, as a terminal session holds one, on a store of its own.
    fn session_agent(tmp: &TempDir) -> std::sync::Arc<biorouter::agents::Agent> {
        use biorouter::agents::{Agent, AgentConfig};
        use biorouter::config::permission::PermissionManager;
        use std::sync::Arc;
        Arc::new(Agent::with_config(AgentConfig::new(
            Arc::new(biorouter::session::SessionManager::new(
                tmp.path().join("sessions"),
            )),
            PermissionManager::instance(),
            None,
            biorouter::config::BioRouterMode::Auto,
        )))
    }

    /// What `start_session_skill_updates` passes as the session's turns: they
    /// run while this session's agent does, so its updates wait for exactly
    /// that, and no longer, however the turn ended.
    #[tokio::test]
    async fn a_sessions_updates_wait_for_its_own_turn() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        let tmp = TempDir::new().unwrap();
        let env = update_env(&tmp, "own-turn");
        let agent = session_agent(&tmp);
        let turns = session_turns(agent.clone());
        let fetched = AtomicUsize::new(0);
        let run = || {
            session_skill_run(
                &env,
                None,
                &turns,
                Duration::from_millis(10),
                Duration::from_millis(60),
                || async {
                    fetched.fetch_add(1, Ordering::SeqCst);
                    live_declarations()
                },
            )
        };

        assert!(
            !turns.running(),
            "a session that never had a turn is in one"
        );
        let turn = SessionTurn::start(&agent);
        assert!(turns.running(), "a running turn is not seen");
        let deferred = run().await;
        assert!(
            matches!(deferred, SessionSkillRun::Deferred),
            "{deferred:?}"
        );
        assert_eq!(fetched.load(Ordering::SeqCst), 0, "fetched under the turn");

        // The turn is over: the same session's updates run.
        drop(turn);
        assert!(!turns.running(), "a turn that ended is still seen");
        match run().await {
            SessionSkillRun::Ran(Ok(report)) => assert!(report.acted),
            other => panic!("{other:?}"),
        }
        assert_eq!(fetched.load(Ordering::SeqCst), 1);

        // Another session's agent in this process is not this session's turn.
        let _other = SessionTurn::start(&session_agent(&tmp));
        assert!(!turns.running());
    }

    /// `start_session_skill_updates` only runs in a terminal, so what it passes
    /// is read here: this session's own turns, and the daemon's cadence.
    #[test]
    fn a_terminal_session_passes_its_own_turns() {
        let here = include_str!("skill.rs");
        let body = here
            .split_once("pub fn start_session_skill_updates(")
            .unwrap()
            .1;
        let body = body.split_once("\n}\n").unwrap().0;
        let call = body.split_once("session_skill_run(").unwrap().1;
        let call: String = call.split_whitespace().collect();
        assert!(
            call.starts_with(
                "&env,Some(&*sessions),&session_turns(agent),SESSION_DEFER_STEP,\
                 update::DEFER_LIMIT,update::fresh_load,)"
            ),
            "{call}"
        );
        // Both interfaces hold a turn open from before the message is sent.
        for (file, function) in [
            (
                include_str!("../session/mod.rs"),
                "async fn process_agent_response(",
            ),
            (
                include_str!("../session/tui/mod.rs"),
                "async fn drive_response(",
            ),
        ] {
            let body = file.split_once(function).unwrap().1;
            let start = body.find("SessionTurn::start(&").expect(function);
            let reply = body.find(".reply(").expect(function);
            assert!(start < reply, "{function}");
        }
    }

    /// A terminal session makes the daemon's run at the daemon's cadence, and
    /// not while its own turn runs. Sessions opened one after another cost one
    /// fetch and one walk a day (an hour after a run with no live copy), and a
    /// session whose turn never ends leaves the run for later without
    /// fetching anything.
    #[tokio::test]
    async fn a_terminal_session_runs_skill_updates_at_the_daemons_cadence() {
        use biorouter::agents::skill_package::update::{self, Turns};
        use biorouter::marketplace::MarketplaceCatalogSource;
        use biorouter::marketplace_declarations::{Declarations, DeclarationsLoad};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;
        use std::time::{Duration, SystemTime};

        let tmp = TempDir::new().unwrap();
        let env_in = |name: &str| update_env(&tmp, name);
        let idle = Turns::new(|| false);
        let fetched = Arc::new(AtomicUsize::new(0));
        let load = |source: MarketplaceCatalogSource| {
            let fetched = fetched.clone();
            move || async move {
                fetched.fetch_add(1, Ordering::SeqCst);
                DeclarationsLoad {
                    declarations: Arc::new(Declarations::default()),
                    source,
                    fetched_at: (source == MarketplaceCatalogSource::Live).then(SystemTime::now),
                }
            }
        };
        let (step, limit) = (Duration::from_millis(10), Duration::from_millis(60));
        let fetches = || fetched.load(Ordering::SeqCst);

        // A turn that never ends: the run waits, then is left for later, and
        // nothing was fetched.
        let env = env_in("busy");
        let run = session_skill_run(
            &env,
            None,
            &Turns::new(|| true),
            step,
            limit,
            load(MarketplaceCatalogSource::Live),
        )
        .await;
        assert!(matches!(run, SessionSkillRun::Deferred), "{run:?}");
        assert_eq!(fetches(), 0);
        assert!(update::scheduled_run_due(&env));

        // A turn the person starts while the declarations download is waited
        // for too: nothing is applied, and the run this session claimed is due
        // again once its claim lapses.
        let started = env_in("started");
        let turn = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let in_turn = turn.clone();
        let fetch = load(MarketplaceCatalogSource::Live);
        let run = session_skill_run(
            &started,
            None,
            &Turns::new(move || in_turn.load(Ordering::SeqCst)),
            step,
            limit,
            move || {
                turn.store(true, Ordering::SeqCst);
                fetch()
            },
        )
        .await;
        assert!(matches!(run, SessionSkillRun::Deferred), "{run:?}");
        assert_eq!(fetches(), 1);
        assert!(!update::scheduled_run_due(&started));
        assert!(update::scheduled_run_due_at(
            &started,
            chrono::Utc::now() + chrono::Duration::minutes(61)
        ));
        fetched.store(0, Ordering::SeqCst);

        // A live run, then every session that day: nothing fetched or read.
        let run = session_skill_run(
            &env,
            None,
            &idle,
            step,
            limit,
            load(MarketplaceCatalogSource::Live),
        )
        .await;
        match run {
            SessionSkillRun::Ran(Ok(report)) => assert!(report.acted),
            other => panic!("{other:?}"),
        }
        assert_eq!(fetches(), 1);
        for _ in 0..3 {
            let run = session_skill_run(
                &env,
                None,
                &idle,
                step,
                limit,
                load(MarketplaceCatalogSource::Live),
            )
            .await;
            assert!(matches!(run, SessionSkillRun::NotDue), "{run:?}");
        }
        assert_eq!(fetches(), 1, "a session within the day fetched again");
        let now = chrono::Utc::now();
        assert!(!update::scheduled_run_due_at(
            &env,
            now + chrono::Duration::hours(23)
        ));
        assert!(update::scheduled_run_due_at(
            &env,
            now + chrono::Duration::hours(25)
        ));
        // A clock moved back reads as due, never as never.
        assert!(update::scheduled_run_due_at(
            &env,
            now - chrono::Duration::hours(1)
        ));

        // A run without a live copy is tried again after an hour, not a day.
        let env = env_in("offline");
        let run = session_skill_run(
            &env,
            None,
            &idle,
            step,
            limit,
            load(MarketplaceCatalogSource::Embedded),
        )
        .await;
        match run {
            SessionSkillRun::Ran(Ok(report)) => assert!(!report.acted),
            other => panic!("{other:?}"),
        }
        assert!(!update::scheduled_run_due(&env));
        assert!(update::scheduled_run_due_at(
            &env,
            now + chrono::Duration::minutes(61)
        ));
    }

    /// Every state has words, and the ones that name a version name the
    /// available one.
    #[test]
    fn every_update_state_has_plain_words() {
        use biorouter::agents::skill_package::update::UpdateState as S;
        for state in [
            S::UpToDate,
            S::Updated,
            S::Adopted,
            S::AdoptedUpdated,
            S::Switched,
            S::UpdateListed,
            S::Superseded,
            S::ChangedLocally,
            S::SwitchWaiting,
            S::NewerThanBaam,
            S::WaitingForBaam,
            S::Failed,
            S::Retired,
            S::NotListed,
            S::NotInRelease,
            S::NotTracked,
            S::Stopped,
        ] {
            let words = state_words(state, Some("1.2.0"));
            assert!(!words.is_empty(), "{state:?}");
            assert!(!words.contains('—'), "{state:?}: {words}");
        }
        assert_eq!(state_words(S::Updated, Some("1.2.0")), "updated to 1.2.0");
        assert_eq!(
            state_words(S::ChangedLocally, Some("1.2.0")),
            "you changed it; BAAM has 1.2.0"
        );
        assert_eq!(state_words(S::Updated, None), "updated to");
        assert_eq!(state_words(S::UpToDate, Some("1.2.0")), "up to date");
    }

    /// The question for a waiting skill says what will happen to the person's
    /// copy, and a switch is asked as a switch.
    #[test]
    fn a_waiting_skill_is_asked_about_in_its_own_words() {
        use biorouter::agents::skill_package::update::{
            PersonAction, SkillUpdateItem, UpdateState,
        };
        let item = |state, action| SkillUpdateItem {
            install_id: "example-skill".to_string(),
            registry_id: Some("example-skill".to_string()),
            shape: None,
            installed_version: Some("1.1.0".to_string()),
            available_version: Some("1.2.0".to_string()),
            digest: None,
            state,
            reason: None,
            updates: None,
            managed: true,
            action,
            checked_at: String::new(),
        };
        assert_eq!(
            update_question(&item(
                UpdateState::ChangedLocally,
                Some(PersonAction::Update)
            )),
            "Update example-skill to 1.2.0 and keep a copy of your version?"
        );
        assert_eq!(
            update_question(&item(
                UpdateState::ChangedLocally,
                Some(PersonAction::Switch)
            )),
            "Switch example-skill to the skill that replaced it and keep a copy of your version?"
        );
        assert_eq!(
            update_question(&item(UpdateState::Failed, Some(PersonAction::Update))),
            "Try updating example-skill to 1.2.0 again?"
        );
    }

    /// A person's folder of skill folders, one named after it, beside a
    /// private `corpus/` and a README, linked one by one into a skills root.
    #[cfg(unix)]
    fn linked_folder() -> (TempDir, PathBuf, Vec<InstalledSkill>) {
        let tmp = TempDir::new().unwrap();
        let kit = tmp.path().join("pen-kit");
        let root = tmp.path().join("skills");
        fs::create_dir_all(&root).unwrap();
        for name in ["pen-kit", "pen-kit-email", "pen-kit-figure"] {
            write_skill(&kit, name, name, "Writes.");
            std::os::unix::fs::symlink(kit.join(name), root.join(name)).unwrap();
        }
        fs::create_dir_all(kit.join("corpus")).unwrap();
        fs::write(kit.join("corpus/mail.eml"), "private").unwrap();
        fs::write(kit.join("README.md"), "A kit.").unwrap();
        let skills = installed_at(std::slice::from_ref(&root));
        (tmp, root, skills)
    }

    #[cfg(unix)]
    #[test]
    fn skill_list_shows_a_links_bundle_once_and_never_its_loose_files() {
        let (_tmp, _root, skills) = linked_folder();
        assert_eq!(skills.len(), 3);
        assert!(skills
            .iter()
            .all(|s| s.bundle.as_deref() == Some("pen-kit") && s.links));
        assert!(skills
            .iter()
            .all(|s| !s.name.contains("corpus") && !s.slug.contains("corpus")));
        let indices: Vec<usize> = (0..skills.len()).collect();
        let entries = list_entries(&skills, &indices);
        assert_eq!(entries.len(), 1, "one entry for the bundle");
        match &entries[0].1 {
            ListEntry::Bundle { id, links, members } => {
                assert_eq!(id, "pen-kit");
                assert!(links);
                assert_eq!(skills[members[0]].name, "pen-kit", "the namesake leads");
                assert_eq!(members.len(), 3);
            }
            ListEntry::Single(_) => panic!("expected the bundle"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_links_bundle_switches_by_its_id_with_a_slash() {
        let (_tmp, _root, skills) = linked_folder();
        let cfg = TempDir::new().unwrap();
        let path = cfg.path().join("skills-config.json");

        disable_with(&skills, &path, "pen-kit/").unwrap();
        assert_eq!(
            disabled_on_disk(&path),
            json!(["pen-kit/", "pen-kit", "pen-kit-email", "pen-kit-figure"])
        );
        let rows = list_rows(&skills, &disabled_set(&load_skills_config(&path).unwrap()));
        assert!(rows.iter().all(|(_, _, on)| !on));

        enable_with(&skills, &path, "pen-kit/").unwrap();
        assert_eq!(disabled_on_disk(&path), json!([]));

        // The bare word is the skill named after the folder, not the bundle.
        disable_with(&skills, &path, "pen-kit").unwrap_err();
        disable_with(&skills, &path, "pen-kit/pen-kit").unwrap();
        assert_eq!(disabled_on_disk(&path), json!(["pen-kit"]));
        let rows = list_rows(&skills, &disabled_set(&load_skills_config(&path).unwrap()));
        assert_eq!(rows.iter().filter(|(_, _, on)| *on).count(), 2);
    }

    #[test]
    fn a_folder_bundle_member_named_after_it_has_its_own_switch() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        write_skill(root, "kit/kit", "kit", "The router.");
        write_skill(root, "kit/kit-a", "kit-a", "A mode.");
        let skills = installed_at(&[root.to_path_buf()]);
        let cfg = TempDir::new().unwrap();
        let path = cfg.path().join("skills-config.json");

        disable_with(&skills, &path, "kit/kit").unwrap();
        assert_eq!(disabled_on_disk(&path), json!(["kit/kit"]));
        let rows = list_rows(&skills, &disabled_set(&load_skills_config(&path).unwrap()));
        let on = |name: &str| rows.iter().find(|(_, n, _)| n == name).unwrap().2;
        assert!(!on("kit") && on("kit-a"));

        // A member switched on while its bundle is off keeps the rest off.
        fs::write(&path, r#"{"disabled":["kit"]}"#).unwrap();
        enable_with(&skills, &path, "kit-a").unwrap();
        assert_eq!(disabled_on_disk(&path), json!(["kit/kit"]));

        let err = resolve_identifier(&skills, "kit").unwrap_err().to_string();
        assert!(err.contains("kit/"), "{err}");
    }
}
