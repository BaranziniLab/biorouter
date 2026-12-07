use rustyline::completion::{Completer, FilenameCompleter, Pair};
use rustyline::highlight::{CmdKind, Highlighter};
use rustyline::hint::Hinter;
use rustyline::validate::Validator;
use rustyline::{Context, Helper, Result};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::CompletionCache;
use biorouter::agents::resource_refs::{reference_marker, RefKind};
use biorouter::config::paths::Paths;

/// Available in-session slash commands, in the order they should be offered.
/// Keep in sync with `input::handle_slash_command` and with the agent-side
/// commands in `biorouter::agents::execute_commands::list_commands()`, which
/// the classic CLI forwards to the agent unparsed (a test pins the latter).
///
/// ⚠ Order is behaviour: the ghost autofill (here and in the TUI's
/// `App::ghost`) offers the FIRST entry the typed prefix matches, so `/bug`
/// sits before `/builtin` to make `/b` ghost to the command people mean.
pub(crate) const SLASH_COMMANDS: &[&str] = &[
    "/help",
    "/folder-access",
    "/clear",
    "/compact",
    "/diverge",
    // After `/diverge`, so `/d` and `/di` still ghost to it and `/dic` reaches these.
    #[cfg(feature = "dictation")]
    "/dictate",
    #[cfg(feature = "dictation")]
    "/dictate status",
    #[cfg(feature = "dictation")]
    "/dictate retry",
    #[cfg(feature = "dictation")]
    "/dictate install",
    #[cfg(feature = "dictation")]
    "/dictionary add",
    #[cfg(feature = "dictation")]
    "/dictionary review",
    "/rename",
    "/goal",
    "/loop",
    "/schedule",
    "/effort",
    "/bug",
    "/mode",
    // After `/mode`, so `/m` and `/mo` still ghost to it.
    "/model",
    "/plan",
    "/endplan",
    "/workflow",
    "/extension",
    "/builtin",
    "/t",
    "/r",
    "/exit",
    "/quit",
    "/?",
];

fn strip_yaml_quotes(value: &str) -> String {
    let value = value.trim();
    if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        return inner.trim().to_string();
    }
    if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return inner.trim().to_string();
    }
    value.to_string()
}

fn frontmatter_name(contents: &str) -> Option<String> {
    let mut lines = contents.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }

    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            break;
        }
        if let Some(value) = trimmed.strip_prefix("name:") {
            let name = strip_yaml_quotes(value);
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn skill_name_from_file(skill_md: &Path, fallback: &str) -> String {
    std::fs::read_to_string(skill_md)
        .ok()
        .and_then(|contents| frontmatter_name(&contents))
        .unwrap_or_else(|| fallback.to_string())
}

fn configured_skill_dirs() -> Vec<PathBuf> {
    let mut dirs = BTreeSet::new();

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.insert(home.join(".config/biorouter/skills"));
        dirs.insert(home.join(".claude/skills"));
        dirs.insert(home.join(".config/agents/skills"));
    }
    dirs.insert(biorouter::agents::skills_extension::skills_root(
        &Paths::config_dir(),
    ));

    dirs.into_iter().collect()
}

fn skill_reference_names_from_dirs(dirs: &[PathBuf]) -> Vec<String> {
    let mut names = BTreeSet::new();

    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let folder = entry.path();
            if !folder.is_dir() {
                continue;
            }
            let fallback = entry.file_name().to_string_lossy().to_string();
            let skill_md = folder.join("SKILL.md");
            if skill_md.is_file() {
                names.insert(skill_name_from_file(&skill_md, &fallback));
                continue;
            }

            let Ok(sub_entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            if sub_entries
                .flatten()
                .any(|sub| sub.path().join("SKILL.md").is_file())
            {
                names.insert(fallback);
            }
        }
    }

    names.into_iter().collect()
}

pub(crate) fn list_skill_reference_names() -> Vec<String> {
    skill_reference_names_from_dirs(&configured_skill_dirs())
}

/// One extension a `/ext:` reference can name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExtensionReference {
    pub(super) name: String,
    /// The person's own extension under a built-in key, told by its
    /// configuration, never by its name: it is shown by its own name, and the
    /// built-in that shares its key is not offered beside it.
    persons_own: bool,
}

impl ExtensionReference {
    /// The reference for a chat's extension. An extension under a built-in's
    /// key that is not one of Biorouter's own clients (a platform capability
    /// or a built-in server) is the person's own.
    pub(super) fn of(config: &biorouter::agents::ExtensionConfig) -> Self {
        let name = config.name();
        let persons_own = !matches!(
            config,
            biorouter::agents::ExtensionConfig::Platform { .. }
                | biorouter::agents::ExtensionConfig::Builtin { .. }
        ) && biorouter::agents::extension_manager::resolve_bundled_extension(&name).is_some();
        Self { name, persons_own }
    }

    /// The key a built-in shares with this name, when one does.
    fn bundled_key(&self) -> Option<String> {
        biorouter::agents::extension_manager::resolve_bundled_extension(&self.name)
            .map(|target| target.key().to_string())
    }

    pub(super) fn label(&self) -> String {
        if self.persons_own {
            return self.name.clone();
        }
        extension_reference_label(&self.name)
    }

    pub(super) fn search_terms(&self) -> String {
        if self.persons_own {
            return self.name.to_lowercase();
        }
        extension_reference_search_terms(&self.name)
    }
}

impl From<String> for ExtensionReference {
    fn from(name: String) -> Self {
        Self {
            name,
            persons_own: false,
        }
    }
}

impl From<&str> for ExtensionReference {
    fn from(name: &str) -> Self {
        name.to_string().into()
    }
}

pub(super) fn extension_reference_names<R: Into<ExtensionReference>>(
    enabled: impl IntoIterator<Item = R>,
) -> Vec<ExtensionReference> {
    let mut names: Vec<ExtensionReference> = enabled
        .into_iter()
        .map(Into::into)
        .filter(|reference| reference.persons_own || reference.bundled_key().is_none())
        .collect();
    // A built-in cannot share a chat with the person's own extension under its key.
    let held: Vec<String> = names
        .iter()
        .filter(|reference| reference.persons_own)
        .filter_map(ExtensionReference::bundled_key)
        .collect();
    let built_in = biorouter_mcp::BUILTIN_EXTENSIONS
        .keys()
        .map(|name| (*name).to_string())
        .chain(
            biorouter::agents::extension::PLATFORM_EXTENSIONS
                .keys()
                // Registered before their hosts land, and offering nothing until then.
                .filter(|name| !biorouter::agents::extension::is_not_yet_offered(name))
                .map(|name| name.to_string()),
        )
        .map(ExtensionReference::from)
        .filter(|reference| {
            reference
                .bundled_key()
                .is_none_or(|key| !held.contains(&key))
        });
    names.extend(built_in);
    names.sort_by(|a, b| a.name.cmp(&b.name));
    let mut seen = std::collections::HashSet::new();
    names.retain(|reference| {
        seen.insert(
            reference
                .bundled_key()
                .unwrap_or_else(|| reference.name.clone()),
        )
    });
    names
}

pub(super) fn extension_reference_label(name: &str) -> String {
    let Some(target) = biorouter::agents::extension_manager::resolve_bundled_extension(name) else {
        return name.to_string();
    };
    target.display_name().to_string()
}

pub(super) fn extension_reference_search_terms(name: &str) -> String {
    let mut terms = vec![name.to_lowercase()];
    let label = extension_reference_label(name).to_lowercase();
    if label != terms[0] {
        terms.push(label);
    }
    if name == "autovisualiser" {
        terms.push("autovisualizer".to_string());
    }
    terms.join(" ")
}

/// The reference to insert for an extension named `name` (issue #65, CLI half —
/// the desktop composer shares the rule via `resource_refs::reference_marker`).
///
/// The names offered here are `ExtensionConfig::name()`, which for a Platform
/// extension is its DISPLAY string, and two of those contain a space
/// (`Extension Manager`, `Chat Recall`); a user extension may have one too, and
/// a user *skill* may contain anything a YAML scalar can hold.
///
/// #60 handled the spaced case by deleting the whitespace, which worked only
/// because every `/ext:` consumer re-normalises whitespace away — a coincidence
/// that does not hold for skills, where `loadSkill` matches the frontmatter name
/// exactly. `reference_marker` replaces that with one rule for all three kinds:
/// keep the compact marker when the real extractor proves it round-trips, and
/// emit the canonical `<biorouter-ref …>` tag when it does not.
pub(super) fn extension_marker(name: &str) -> String {
    if name == "computercontroller" {
        return reference_marker(
            RefKind::Extension,
            biorouter::agents::extension_manager::COPILOT_REFERENCE_ALIAS,
        );
    }
    reference_marker(RefKind::Extension, name)
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    if needle.is_empty() {
        return true;
    }

    let mut chars = needle.chars();
    let Some(mut current) = chars.next() else {
        return true;
    };
    for hay in haystack.chars() {
        if hay == current {
            if let Some(next) = chars.next() {
                current = next;
            } else {
                return true;
            }
        }
    }
    false
}

fn reference_matches_query(query: &str, key: &str, name: &str, kind: &str) -> bool {
    if query.is_empty() {
        return true;
    }

    let searchable = format!("{key} {kind} {name}").to_lowercase();
    let compact_searchable = searchable
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | '_' | '/' | ' '))
        .collect::<String>();
    let compact_query = query
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | '_' | '/' | ' '))
        .collect::<String>();

    searchable.contains(query) || is_subsequence(&compact_query, &compact_searchable)
}

fn reference_pairs_from_names<I, J>(line: &str, skills: I, extensions: J) -> Vec<Pair>
where
    I: IntoIterator<Item = String>,
    J: IntoIterator,
    J::Item: Into<ExtensionReference>,
{
    let query = line.trim_start_matches('/').to_lowercase();
    let mut pairs = Vec::new();

    for name in skills {
        let key = format!("skill:{name}");
        if reference_matches_query(&query, &key.to_lowercase(), &name.to_lowercase(), "skill") {
            pairs.push(Pair {
                display: format!("/{key}"),
                replacement: format!("{} ", reference_marker(RefKind::Skill, &name)),
            });
        }
    }

    for reference in extensions {
        let reference: ExtensionReference = reference.into();
        let label = reference.label();
        let name = reference.name.as_str();
        let key = format!("ext:{name}");
        if reference_matches_query(
            &query,
            &key.to_lowercase(),
            &reference.search_terms(),
            "extension",
        ) {
            pairs.push(Pair {
                // The display keeps the full name — that is what the user is
                // picking and filtering on. Only the INSERTED text may differ;
                // see `extension_marker`.
                display: format!("/ext:{label}"),
                replacement: format!("{} ", extension_marker(name)),
            });
        }
    }

    pairs
}

/// Completion pairs for `/kb:<id>` knowledge-base references, matching how the
/// TUI sources them: list bases, drop hidden ones, and fuzzy-match on id + name.
/// Degrades to no completions if the knowledge store is missing or unreadable.
fn kb_reference_pairs(line: &str) -> Vec<Pair> {
    use biorouter::knowledge::service::KnowledgeService;

    let query = line.trim_start_matches('/').to_lowercase();
    let mut pairs = Vec::new();

    let Ok(service) = KnowledgeService::new_default() else {
        return pairs;
    };
    let Ok(bases) = service.list_bases() else {
        return pairs;
    };
    let hidden = service.get_hidden_persisted().unwrap_or_default();

    for base in bases.into_iter().filter(|b| !hidden.contains(&b.id)) {
        let key = format!("kb:{}", base.id);
        let searchable_name = format!("{} {}", base.id, base.name);
        if reference_matches_query(
            &query,
            &key.to_lowercase(),
            &searchable_name.to_lowercase(),
            "knowledge",
        ) {
            pairs.push(Pair {
                display: format!("/{key}"),
                replacement: format!("{} ", reference_marker(RefKind::KnowledgeBase, &base.id)),
            });
        }
    }

    pairs
}

/// Completer for biorouter CLI commands
pub struct BioRouterCompleter {
    completion_cache: Arc<std::sync::RwLock<CompletionCache>>,
    filename_completer: FilenameCompleter,
}

impl BioRouterCompleter {
    /// Create a new BioRouterCompleter with a reference to the Session's completion cache
    pub fn new(completion_cache: Arc<std::sync::RwLock<CompletionCache>>) -> Self {
        Self {
            completion_cache,
            filename_completer: FilenameCompleter::new(),
        }
    }

    /// Complete flags for the /mode command
    fn complete_mode_flags(&self, line: &str) -> Result<(usize, Vec<Pair>)> {
        let modes = ["auto", "approve", "smart_approve", "chat"];

        let parts: Vec<&str> = line.split_whitespace().collect();

        // If we're just after "/mode" with a space, show all options
        if line == "/mode " {
            return Ok((
                line.len(),
                modes
                    .iter()
                    .map(|mode| Pair {
                        display: mode.to_string(),
                        replacement: format!("{} ", mode),
                    })
                    .collect(),
            ));
        }

        // If we're typing a mode name, show the flags for that mode
        if parts.len() == 2 {
            let partial = parts[1].to_lowercase();
            return Ok((
                line.len() - partial.len(),
                modes
                    .iter()
                    .filter(|mode| mode.to_lowercase().starts_with(&partial.to_lowercase()))
                    .map(|mode| Pair {
                        display: mode.to_string(),
                        replacement: format!("{} ", mode),
                    })
                    .collect(),
            ));
        }

        // No completions available
        Ok((line.len(), vec![]))
    }

    /// Complete slash commands
    fn complete_slash_commands(&self, line: &str) -> Result<(usize, Vec<Pair>)> {
        // Find commands that match the prefix
        let mut matching_commands: Vec<Pair> = SLASH_COMMANDS
            .iter()
            .filter(|cmd| cmd.starts_with(line))
            .map(|cmd| Pair {
                display: cmd.to_string(),
                replacement: format!("{} ", cmd), // Add a space after the command
            })
            .collect();

        if matching_commands
            .iter()
            .any(|candidate| candidate.display == line)
        {
            return Ok((0, matching_commands));
        }

        matching_commands.extend(
            biorouter::slash_commands::list_commands()
                .into_iter()
                .filter_map(|mapping| {
                    let command = format!("/{}", mapping.command);
                    command.starts_with(line).then(|| Pair {
                        display: command.clone(),
                        replacement: format!("{command} "),
                    })
                }),
        );
        matching_commands.extend(reference_pairs_from_names(
            line,
            list_skill_reference_names(),
            extension_reference_names(
                self.completion_cache
                    .read()
                    .unwrap()
                    .extensions
                    .clone(),
            ),
        ));
        matching_commands.extend(kb_reference_pairs(line));

        if !matching_commands.is_empty() {
            return Ok((0, matching_commands));
        }

        // No command completions available
        Ok((line.len(), vec![]))
    }

    /// Complete file paths
    fn complete_file_path(&self, line: &str, ctx: &Context) -> Result<(usize, Vec<Pair>)> {
        let parts: Vec<&str> = line.split_whitespace().collect();

        if let Some(last_part) = parts.last() {
            // Skip filename completion for words starting with special characters
            if last_part.starts_with('/') && last_part.len() == 1 {
                // Just a slash - no completion
                return Ok((line.len(), vec![]));
            }

            if last_part.starts_with('-') || last_part.contains('=') {
                // Skip flag or key-value pairs
                return Ok((line.len(), vec![]));
            }

            // Complete the partial path
            let pos = line.len() - last_part.len();
            let (start, candidates) =
                self.filename_completer
                    .complete(last_part, last_part.len(), ctx)?;

            // Return the completion results, with adjusted position
            return Ok((pos + start, candidates));
        }

        Ok((line.len(), vec![]))
    }
}

impl Completer for BioRouterCompleter {
    type Candidate = Pair;

    fn complete(
        &self,
        line: &str,
        pos: usize,
        ctx: &Context<'_>,
    ) -> Result<(usize, Vec<Self::Candidate>)> {
        // If the cursor is not at the end of the line, don't try to complete
        if pos < line.len() {
            return Ok((pos, vec![]));
        }

        // `/mode` and its names; `/model` is a command of its own.
        if line == "/mode" || line.starts_with("/mode ") {
            return self.complete_mode_flags(line);
        }

        let token_start = line
            .char_indices()
            .rev()
            .find(|(_, ch)| ch.is_whitespace())
            .map(|(index, ch)| index + ch.len_utf8())
            .unwrap_or(0);
        let token = line.get(token_start..).unwrap_or("");
        if let Some(token_body) = token.strip_prefix('/') {
            if token_body.contains('/') {
                return self.complete_file_path(line, ctx);
            }
            let (_, candidates) = self.complete_slash_commands(token)?;
            return Ok((token_start, candidates));
        }

        // For normal text (not slash commands), try file path completion
        self.complete_file_path(line, ctx)
    }
}

// Implement the Helper trait which is required by rustyline
impl Helper for BioRouterCompleter {}

// Implement required traits with default implementations
impl Hinter for BioRouterCompleter {
    type Hint = String;

    fn hint(&self, line: &str, pos: usize, _ctx: &Context<'_>) -> Option<Self::Hint> {
        // Inline "ghost" autofill for slash commands: as the user types `/co`,
        // show the dim remainder (`mpact`) of the first matching command. Tab
        // still opens the full candidate list.
        if pos != line.len() {
            return None;
        }
        slash_ghost(line).map(str::to_string)
    }
}

/// The dim remainder the ghost autofill shows for `line`: the rest of the
/// first slash command it is a strict prefix of.
fn slash_ghost(line: &str) -> Option<&'static str> {
    if !line.starts_with('/') || line.contains(' ') || line.len() < 2 {
        return None;
    }
    SLASH_COMMANDS
        .iter()
        .find(|cmd| cmd.starts_with(line) && **cmd != line)
        .and_then(|cmd| cmd.get(line.len()..))
}

impl Highlighter for BioRouterCompleter {
    fn highlight_prompt<'b, 's: 'b, 'p: 'b>(
        &'s self,
        prompt: &'p str,
        _default: bool,
    ) -> Cow<'b, str> {
        Cow::Borrowed(prompt)
    }

    fn highlight_hint<'h>(&self, hint: &'h str) -> Cow<'h, str> {
        // Style the hint text with a dim color
        let styled = console::Style::new().dim().apply_to(hint).to_string();
        Cow::Owned(styled)
    }

    fn highlight<'l>(&self, line: &'l str, _pos: usize) -> Cow<'l, str> {
        Cow::Borrowed(line)
    }

    fn highlight_char(&self, _line: &str, _pos: usize, _cmd_kind: CmdKind) -> bool {
        false
    }
}

impl Validator for BioRouterCompleter {
    fn validate(
        &self,
        _ctx: &mut rustyline::validate::ValidationContext,
    ) -> Result<rustyline::validate::ValidationResult> {
        Ok(rustyline::validate::ValidationResult::Valid(None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use biorouter::agents::resource_refs::extracted_refs;
    use std::sync::{Arc, RwLock};

    // Helper function to create a test completion cache
    fn create_test_cache() -> Arc<RwLock<CompletionCache>> {
        Arc::new(RwLock::new(CompletionCache::new()))
    }

    #[test]
    fn test_complete_slash_commands() {
        let cache = create_test_cache();
        let completer = BioRouterCompleter::new(cache);

        // Test complete match
        let (pos, candidates) = completer.complete_slash_commands("/exit").unwrap();
        assert_eq!(pos, 0);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].display, "/exit");
        assert_eq!(candidates[0].replacement, "/exit ");

        // Test partial match
        let (pos, candidates) = completer.complete_slash_commands("/e").unwrap();
        assert_eq!(pos, 0);
        // There might be multiple commands starting with "e" like "/exit" and "/extension"
        assert!(!candidates.is_empty());

        // Test multiple matches
        let (pos, candidates) = completer.complete_slash_commands("/").unwrap();
        assert_eq!(pos, 0);
        assert!(candidates.len() > 1);

        // Test no match
        let (_pos, candidates) = completer.complete_slash_commands("/nonexistent").unwrap();
        assert_eq!(candidates.len(), 0);
    }

    #[test]
    fn every_agent_command_is_offered_by_the_classic_cli() {
        for def in biorouter::agents::execute_commands::list_commands() {
            let command = format!("/{}", def.name);
            assert!(
                SLASH_COMMANDS.contains(&command.as_str()),
                "{command} is handled by the agent but missing from SLASH_COMMANDS"
            );
        }
    }

    /// rq2-074: `/model` is a command of its own. It is offered beside `/mode`,
    /// `/m` still ghosts to `/mode`, and a line that starts with `/model` is no
    /// longer read as `/mode` (which offered it nothing).
    #[test]
    fn model_completes_as_its_own_command() {
        let completer = BioRouterCompleter::new(create_test_cache());
        let history = rustyline::history::DefaultHistory::new();
        let ctx = Context::new(&history);

        let (_, candidates) = completer.complete("/mo", 3, &ctx).unwrap();
        let offered: Vec<&str> = candidates.iter().map(|c| c.display.as_str()).collect();
        assert!(
            offered.contains(&"/mode") && offered.contains(&"/model"),
            "{offered:?}"
        );
        let (_, candidates) = completer.complete("/model", 6, &ctx).unwrap();
        assert!(
            candidates.iter().any(|c| c.replacement == "/model "),
            "{:?}",
            candidates.iter().map(|c| &c.display).collect::<Vec<_>>()
        );
        let (_, candidates) = completer.complete("/mode ", 6, &ctx).unwrap();
        assert!(candidates.iter().any(|c| c.display == "approve"));
        assert_eq!(slash_ghost("/m"), Some("ode"));
    }

    #[test]
    fn b_ghosts_to_bug_and_bui_still_ghosts_to_builtin() {
        assert_eq!(slash_ghost("/b"), Some("ug"));
        assert_eq!(slash_ghost("/bu"), Some("g"));
        assert_eq!(slash_ghost("/bug"), None);
        assert_eq!(slash_ghost("/bui"), Some("ltin"));
        assert_eq!(slash_ghost("/bug "), None);
    }

    #[test]
    fn test_reference_pairs_complete_to_routed_markers() {
        let pairs = reference_pairs_from_names(
            "/skill:lit",
            vec!["literature-review".to_string(), "debugging".to_string()],
            vec!["pubmed".to_string()],
        );

        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].display, "/skill:literature-review");
        assert_eq!(pairs[0].replacement, "/skill:literature-review ");

        let pairs = reference_pairs_from_names(
            "/pm",
            vec!["literature-review".to_string()],
            vec!["pubmed".to_string()],
        );
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].replacement, "/ext:pubmed ");
    }

    /// Issue #60's case, now held to issue #65's standard.
    ///
    /// The names come from `enabled_extension_reference_names`, which is
    /// `get_enabled_extensions().map(|e| e.name())`, and a Platform extension's
    /// `name` is its DISPLAY string: `chatrecall` is registered as
    /// `"Chat Recall"` (`agents::chatrecall_extension::EXTENSION_NAME`). It is
    /// not one of the three names `COMPACT_EXTENSION_CANONICALS` swaps for a
    /// compact alias, so nothing rescues it — and any user extension may have a
    /// space too.
    ///
    /// #60 inserted `/ext:ChatRecall`, deleting the whitespace. That resolved,
    /// but only because every `/ext:` consumer re-normalises whitespace away;
    /// it is not the name the user picked, and the same trick applied to a
    /// skill resolves to nothing. The insert is now the canonical tag, which
    /// carries `Chat Recall` exactly — a strictly stronger guarantee than the
    /// assertion this test used to make.
    ///
    /// The display string keeps its space either way: that is what the user is
    /// picking and filtering on.
    #[test]
    fn extension_completion_carries_a_spaced_name_intact() {
        let pairs = reference_pairs_from_names(
            "/chat",
            Vec::<String>::new(),
            vec!["Chat Recall".to_string()],
        );

        assert_eq!(
            pairs.len(),
            1,
            "expected the Chat Recall extension; got {:?}",
            pairs
                .iter()
                .map(|p| p.replacement.clone())
                .collect::<Vec<_>>()
        );
        assert_eq!(pairs[0].display, "/ext:Chat Recall");
        assert_eq!(
            extracted_refs(RefKind::Extension, &pairs[0].replacement),
            vec!["Chat Recall".to_string()]
        );

        // ...and nothing but whitespace is collapsed.
        let pairs = reference_pairs_from_names(
            "/my_tool",
            Vec::<String>::new(),
            vec!["my_tool".to_string()],
        );
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].replacement, "/ext:my_tool ");
    }

    /// Issue #65, the CLI half — and the guard that supersedes the two tests
    /// above.
    ///
    /// #60 asked a weaker question: does the inserted marker survive
    /// `extract_inline_refs`' whitespace split *as a token*. `/ext:ChatRecall`
    /// passes that and still resolves, because every `/ext:` consumer
    /// re-normalises whitespace away anyway. Skills have no such escape hatch —
    /// `loadSkill` looks the frontmatter name up exactly — so the question this
    /// completer actually has to answer is the strict one: does what it inserts
    /// come back out of the agent's extractor as the EXACT name the user
    /// picked. Anything less is how `/skill:my skill` became `my`.
    ///
    /// Asserted against `resource_refs::extracted_refs`, i.e. the real
    /// extractor, so this cannot drift from the parser the way a hand-copied
    /// rule would.
    #[test]
    fn every_offered_completion_round_trips_to_the_exact_name() {
        let skills = vec![
            "literature-review".to_string(),
            "my skill".to_string(),
            r#"say "hi""#.to_string(),
            "tom & jerry".to_string(),
            "trailing dot.".to_string(),
        ];
        let extensions = vec![
            "developer".to_string(),
            "my_tool".to_string(),
            "my-tool".to_string(),
            "Chat Recall".to_string(),
            "Extension Manager".to_string(),
            "Biorouter Copilot".to_string(),
            "my spaced tool".to_string(),
        ];

        let pairs = reference_pairs_from_names("/", skills.clone(), extensions.clone());
        assert_eq!(pairs.len(), skills.len() + extensions.len());

        let expected = skills
            .iter()
            .map(|name| (RefKind::Skill, name))
            .chain(extensions.iter().map(|name| (RefKind::Extension, name)));

        for (pair, (kind, name)) in pairs.iter().zip(expected) {
            assert_eq!(
                extracted_refs(kind, &pair.replacement),
                vec![name.clone()],
                "inserting `{}` for `{name}` does not reach the agent as `{name}`",
                pair.replacement
            );
        }
    }

    /// The other half of the rule, and the one a well-meaning simplification
    /// would break: the tag is used only where it is *needed*.
    ///
    /// Exactness is guarded above. This guards readability — a terminal has no
    /// chip to render a tag into, so collapsing `reference_marker` to "always
    /// emit the tag" would leave every CLI completion pasting 45 characters of
    /// markup into the user's prompt line for a name that never needed it.
    #[test]
    fn a_completion_uses_the_tag_only_when_the_compact_marker_cannot_carry_it() {
        let compact = vec![
            "developer".to_string(),
            "my_tool".to_string(),
            "my-tool".to_string(),
            "agentdrafter".to_string(),
        ];
        for pair in reference_pairs_from_names("/", Vec::<String>::new(), compact.clone()) {
            assert!(
                pair.replacement.starts_with("/ext:"),
                "`{}` did not need a tag",
                pair.replacement
            );
        }

        let needs_a_tag = vec![
            "Chat Recall".to_string(),
            "Extension Manager".to_string(),
            "Biorouter Copilot".to_string(),
            "my spaced tool".to_string(),
        ];
        for pair in reference_pairs_from_names("/", Vec::<String>::new(), needs_a_tag) {
            assert!(
                pair.replacement.starts_with("<biorouter-ref "),
                "`{}` would reach the resolver truncated",
                pair.replacement
            );
        }
    }

    #[test]
    fn test_slash_references_complete_mid_sentence() {
        let cache = create_test_cache();
        let completer = BioRouterCompleter::new(cache);
        let history = rustyline::history::DefaultHistory::new();
        let ctx = Context::new(&history);

        let (pos, candidates) = completer
            .complete("please use /agentdra", 20, &ctx)
            .unwrap();
        assert_eq!(pos, "please use ".len());
        assert!(candidates
            .iter()
            .any(|candidate| candidate.replacement == "/ext:agent_drafter "));
    }

    #[test]
    fn test_skill_reference_names_match_desktop_skill_layout() {
        let temp_dir = tempfile::tempdir().unwrap();
        let root = temp_dir.path().join("skills");
        std::fs::create_dir(&root).unwrap();

        let single = root.join("lit-review");
        std::fs::create_dir(&single).unwrap();
        std::fs::write(
            single.join("SKILL.md"),
            "---\nname: literature-review\ndescription: Search papers\n---\n",
        )
        .unwrap();

        let bundle = root.join("analysis-bundle");
        let bundled_skill = bundle.join("summarize");
        std::fs::create_dir_all(&bundled_skill).unwrap();
        std::fs::write(
            bundled_skill.join("SKILL.md"),
            "---\nname: summarizer\ndescription: Summarize\n---\n",
        )
        .unwrap();

        let names = skill_reference_names_from_dirs(&[root]);
        assert_eq!(
            names,
            vec![
                "analysis-bundle".to_string(),
                "literature-review".to_string()
            ]
        );
    }
    #[test]
    fn completions_use_current_labels_and_resolvable_markers() {
        let pairs = reference_pairs_from_names(
            "/copilot",
            Vec::<String>::new(),
            vec!["computercontroller".to_string()],
        );
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].display, "/ext:Biorouter Copilot");
        assert_eq!(pairs[0].replacement, "/ext:BiorouterCopilot ");
        let reference = extracted_refs(RefKind::Extension, &pairs[0].replacement);
        assert_eq!(reference, ["BiorouterCopilot"]);
        assert_eq!(
            biorouter::agents::extension_manager::resolve_bundled_extension(&reference[0])
                .unwrap()
                .key(),
            "computercontroller"
        );
        assert!(SLASH_COMMANDS.contains(&"/effort"));
        let aliases = reference_pairs_from_names(
            "/ext:autovisualizer",
            Vec::<String>::new(),
            vec!["autovisualiser".to_string()],
        );
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].replacement, "/ext:autovisualiser ");
    }

    #[test]
    fn catalog_includes_platform_capabilities_and_session_only_extensions_without_duplicates() {
        let names: Vec<String> = extension_reference_names(vec![
            "Session Tool".to_string(),
            "Extension Manager".to_string(),
            "Biorouter Copilot".to_string(),
            "agentdrafter".to_string(),
            "autovisualizer".to_string(),
        ])
        .into_iter()
        .map(|reference| reference.name)
        .collect();
        assert!(names.contains(&"Session Tool".to_string()));
        assert!(!names.contains(&"Biorouter Copilot".to_string()));
        assert!(names.contains(&"computercontroller".to_string()));
        assert!(names.contains(&"agent_drafter".to_string()));
        assert!(names.contains(&"autovisualiser".to_string()));
        assert!(!names.contains(&"agentdrafter".to_string()));
        assert!(!names.contains(&"autovisualizer".to_string()));
        for id in [
            "workspace",
            "skills",
            "code_execution",
            "todo",
            "chatrecall",
            "extensionmanager",
        ] {
            assert_eq!(
                names
                    .iter()
                    .filter(
                        |name| biorouter::agents::extension_manager::resolve_bundled_extension(
                            name
                        )
                        .is_some_and(|target| target.key() == id)
                    )
                    .count(),
                1,
                "{id}"
            );
        }
    }

    /// Model setup and Settings are registered before their hosts land and offer nothing
    /// until then, so the catalogue does not suggest them.
    #[test]
    fn catalog_leaves_out_capabilities_not_yet_offered() {
        let names: Vec<String> = extension_reference_names(Vec::<String>::new())
            .into_iter()
            .map(|reference| reference.name)
            .collect();
        for id in biorouter::agents::extension::NOT_YET_OFFERED {
            assert!(
                !names.iter().any(|name| {
                    biorouter::agents::extension_manager::resolve_bundled_extension(name)
                        .is_some_and(|target| target.key() == *id)
                }),
                "{id} is suggested: {names:?}"
            );
        }
        assert!(names.contains(&"crew".to_string()));
    }

    /// A person's own extension under a built-in capability's key is told by its
    /// configuration, never by its name: it keeps its own name, and the capability
    /// that gives way to it is not offered beside it under the capability's label.
    #[test]
    fn a_persons_own_extension_under_a_capability_key_is_shown_as_their_own() {
        let config = |value: serde_json::Value| -> biorouter::agents::ExtensionConfig {
            serde_json::from_value(value).unwrap()
        };
        let own = config(serde_json::json!({
            "type": "stdio", "name": "models", "description": "mine",
            "cmd": "my-models", "args": []
        }));
        let capability = config(serde_json::json!({
            "type": "platform", "name": "models", "description": "Model setup"
        }));
        let capability_label = extension_reference_label("models");
        assert_ne!(capability_label, "models", "the capability has its own label");

        let mine = extension_reference_names([ExtensionReference::of(&own)]);
        let models: Vec<&ExtensionReference> =
            mine.iter().filter(|r| r.name == "models").collect();
        assert_eq!(models.len(), 1, "{mine:?}");
        assert_eq!(models[0].label(), "models");
        let pairs = reference_pairs_from_names("/ext:models", Vec::<String>::new(), mine.clone());
        assert!(pairs.iter().all(|pair| pair.display != format!("/ext:{capability_label}")));
        assert!(pairs.iter().any(|pair| pair.display == "/ext:models"));

        let theirs = extension_reference_names([ExtensionReference::of(&capability)]);
        let models: Vec<&ExtensionReference> =
            theirs.iter().filter(|r| r.name == "models").collect();
        assert_eq!(models.len(), 1, "{theirs:?}");
        assert_eq!(models[0].label(), capability_label);
    }
}
