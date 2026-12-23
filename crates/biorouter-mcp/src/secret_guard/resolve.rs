//! From a command, or a path argument, to a verdict: could the shell reach a
//! path in the secret deny set?
//!
//! [`super::lex`] and [`super::expand`] turn a command into every string each
//! word could become. This module follows the command from start to end,
//! keeping the set of directories it may be in (`cd ~/.aws && head
//! credentials`), the values assigned along the way (`H=$HOME; cat
//! $H/.aws/credentials`) and the scripts it hands to another shell
//! (`bash -c '…'`, a here-document, `eval`), and judges every word against the
//! deny set **by path component, after resolution** — never by the raw token.
//!
//! # Fail closed
//!
//! A path that matches the deny set is refused whether or not it exists. The
//! old guard asked `exists()` of the unexpanded token, which is why `~/…` and
//! `$HOME/…` walked straight through (QA-C H1). Existence is consulted in
//! exactly two places, and in both it can only *add* a refusal: globs are
//! expanded against the real directory (so `cred*` finds `credentials`), and
//! symlinks are canonicalised (so a link into `~/.aws` is judged as `~/.aws`).
//!
//! When part of a path cannot be known before the command runs (a command
//! substitution, a variable nobody set, `cd` into one of those) the path is
//! refused if the directory it would land in holds a protected file, or if its
//! known end could complete a deny pattern.
//!
//! A certain path the scan cannot verify inside its budgets is refused too
//! ([`Reason::TooComplex`]): past [`MAX_CANONICALIZE`] resolutions, a link, a
//! name the disk could spell another way, or a folder never seen before (see
//! `Resolver::physical`).
//!
//! # What this cannot see
//!
//! A path computed at run time by something other than the shell — `python -c`
//! building it from pieces, base64, a script file written earlier — is beyond
//! any static check. That residue is why tool *output* is also scanned for
//! credential material (`biorouter::guardrails::secret_output`). Recursive
//! readers (`grep -r`, `tar`, `cp -r`, `find … -exec cat`) that name only an
//! ancestor directory are the other known gap, for the same reason.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use once_cell::sync::Lazy;
use regex::Regex;

use super::declared;
use super::desktop;
use super::expand::{self, Atom, ExpandCtx, Globbing, ShellEnv, Template};
use super::glob::{self, Tok};
use super::lex::{self, Piece, Token, Word, UNKNOWN};
use super::SecretGuard;

const MAX_CWDS: usize = 16;
const MAX_NESTING: u8 = 4;
const MAX_CANONICALIZE: u32 = 512;
/// How many parents of one path are looked up one after another before the search for
/// the nearest real one halves what is left ([`nearest_real`]).
const MAX_PARENTS_IN_TURN: usize = 32;
const MAX_LISTINGS: u32 = 64;
const MAX_LISTING_ENTRIES: usize = 4096;
const MAX_GLOB_MATCHES: usize = 1024;
const MAX_WALK_DIRS: usize = 256;
const MAX_WALK_ENTRIES: usize = 8192;
const MAX_WALK_DEPTH: usize = 8;
const MAX_CODE_LITERALS: usize = 2048;
/// The most fields of one word the shell splits that are judged on their own
/// ([`Resolver::split_fields`]); the rest are left to the whole word, as `main` judges every
/// field. A list of file names in a variable stays well under it.
const MAX_FIELDS: usize = 1024;

/// The lexical grammars one input has to be judged under, most likely first.
///
/// `\` is a POSIX escape in `sh`/`bash`/`zsh` and an ordinary character — a
/// path separator — in `cmd.exe`/PowerShell. A **Windows host reaches both**:
/// `git-bash`, WSL, MSYS and the coding-agent bridge all hand the Developer
/// server POSIX command lines, and the desktop app runs on the same machine as
/// `cmd.exe`. Choosing one reading by `cfg!(windows)` therefore made the
/// guard's answer a property of the host rather than of the input, and it chose
/// wrongly in the direction that **fails open**: under the Windows reading a
/// POSIX `'\''` splice stays four literal characters, so `sh -c '…sh -c '\''…'`
/// never parses as nesting, [`MAX_NESTING`] is never reached, and a command the
/// guard cannot verify is let through. (Measured as
/// `h1_nesting_past_the_limit_fails_closed` failing on `test (windows-latest)`.)
///
/// So a Windows build judges the input under **both** readings and refuses if
/// **either** lands on a secret — a union, never a choice. Two short-circuits
/// keep that from costing anything measurable:
///
/// * an input with no `\` in it lexes **identically** under both readings —
///   every site in [`super::lex`] that consults the flag is inside a `'\'`
///   match arm — so there is nothing to gain from a second pass, and
/// * the caller stops at the first grammar that refuses, so the second pass
///   runs only when the first already said "allowed".
///
/// How many grammars [`grammars_for`] would run for this input on this host —
/// the observable half of the two short-circuits, so a test can assert the
/// second pass is not paid for when it cannot change the answer.
#[cfg(test)]
pub(crate) fn grammars_for_tests(input: &str, windows_host: bool) -> usize {
    grammars_for(input, windows_host).len()
}

/// The grammars for a host of the given kind, so the union is exercisable on any
/// machine — the same reason [`super::lex::lex_for`] takes its flag. Without
/// this the Windows-only behaviour would be testable only on Windows, which is
/// how the fail-open survived review in the first place. A scan asks it for the
/// host it judges for, its `windows_host`; a unix host keeps exactly one reading,
/// so its cost is unchanged.
fn grammars_for(input: &str, windows_host: bool) -> &'static [bool] {
    if !windows_host {
        return &[false];
    }
    if input.contains('\\') {
        // Host-native reading first: it is the likelier one and, when it
        // refuses, the second pass never runs.
        &[true, false]
    } else {
        &[true]
    }
}

/// Where a relative path is resolved from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Base {
    Dir(PathBuf),
    /// A directory the guard cannot name (after `cd "$(…)"`).
    Unknown,
}

/// Why a scan refused.
#[derive(Debug, Clone)]
pub(crate) struct Finding {
    /// The word as written in the command.
    pub shown: String,
    /// What it resolved to, when it resolved to something.
    pub path: Option<PathBuf>,
    pub reason: Reason,
    /// The word was in a here-document body, read this way (#546). The
    /// refusal says so, because the model wrote the body as text and would
    /// otherwise look for the word among its commands.
    pub heredoc: Option<BodyReading>,
}

/// How the here-document body that held a refused word was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyReading {
    /// As a script this command may run (any body that is not data).
    Script,
    /// As the content of a file ([`data_heredocs`]).
    Data,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    /// The resolved path matches the deny set.
    Pattern,
    /// Part of the path is unknowable before the command runs, and the
    /// directory it would be in holds a protected file.
    UnresolvedInSecretDirectory,
    /// Part of the path is unknowable, and its known end could complete a deny
    /// pattern (`cd "$(…)" && cat credentials`).
    PatternTail,
    /// Too large or too deeply nested to verify.
    TooComplex,
    /// The command runs `biorouterd browser-key`, the helper only the desktop app may start
    /// (BB-23). See [`HelperSighting`].
    BrowserKeyHelper,
    /// The command starts Biorouter Copilot's engine, which holds the person's Accessibility and
    /// Screen Recording permissions (AD-12). See [`HelperSighting`].
    CopilotEngine,
    /// The command starts an app bundle inside Biorouter's extensions folder, whose helper may
    /// hold the same permissions. See [`Resolver::refuse_extension_app`].
    ExtensionApp,
    /// The command copies, moves or links such a bundle, and a copy keeps those permissions.
    /// See [`Resolver::refuse_copying`].
    ExtensionAppCopy,
    /// The command runs `ps` with an option that prints each process's environment
    /// (OP-P0-03a). See [`Resolver::refuse_secret_reader`].
    ProcessEnvironment,
    /// The command reads the operating system's credential store (OP-P0-03a). See
    /// [`Resolver::refuse_secret_reader`].
    CredentialStore,
    /// An argument holds a private reviewer or embargo link (B3 idea 4). See
    /// [`super::REVIEW_LINK_PATTERNS`].
    ReviewLink,
    /// The command reads, copies or archives every file in a folder that holds a credential
    /// store (OP-P0-03a). See [`Resolver::refuse_store_folder_read`].
    StoreFolder,
    /// The command captures the screen, reads which app or window is in front or lists other
    /// apps' windows, or fakes clicks or key presses (wave 1e). See [`desktop`].
    Desktop,
}

/// What a scan has seen of the browser-key helper (BB-23), across every word, nested script
/// and code string of one tool call.
///
/// The helper reads the key Chrome encrypts its cookies with, and a person who once answered the
/// macOS Keychain prompt with **Always Allow** has allowed `biorouterd` to read it silently. So a
/// command that runs it is refused in any spelling the scan can read: a path, quotes, `env` and
/// other wrappers, variables, `sh -c` and `eval`, here-documents, an alias body, a command
/// substitution, a string handed to `subprocess` or `system`. It is judged by its words, not its
/// path: the subcommand `browser-key`, together with either the program `biorouterd` (any path,
/// any case, `.exe`) or the `--source` option the helper cannot run without. `browser-key` on its
/// own (a `grep` of this code) is not refused.
///
/// This stops a model that was told to run the helper. It is not what keeps the key from a
/// determined program: the helper itself runs only for Electron main (`browser_key.rs`).
///
/// Biorouter Copilot's engine is the counterpart (AD-12 in docs/design/copilot-agent-desktop.md):
/// the operating system grants Accessibility and Screen Recording to the Biorouter Copilot
/// bundle, so a shell that started it would observe and control the desktop with no Copilot
/// consent. Its executable path inside the bundle or the install's `computer-use` folder is
/// refused on sight; its bundle name or identifier is refused together with a launcher (`open`,
/// `osascript`). A copy of the engine the person installed themselves is not refused: it gets
/// its permissions from whoever starts it, and Biorouter holds none.
#[derive(Default)]
struct HelperSighting {
    subcommand: bool,
    companion: bool,
    copilot_path: bool,
    copilot_name: bool,
    launcher: bool,
}

impl HelperSighting {
    fn note(&mut self, text: &str) {
        let lowered = text.to_lowercase();
        if lowered.contains("copilot.app/contents/macos")
            || lowered.contains("computer-use/agent-desktop")
            || lowered.contains("computer-use\\agent-desktop")
        {
            self.copilot_path = true;
        }
        if lowered.contains("org.biorouter.computer-use")
            || lowered.contains("biorouter copilot")
            || lowered.contains("copilot.app")
        {
            self.copilot_name = true;
        }
        for token in text
            .split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '\\')))
            .filter(|token| !token.is_empty())
        {
            let token = token.to_lowercase();
            if token == "browser-key" {
                self.subcommand = true;
            }
            let program = token.rsplit(['/', '\\']).next().unwrap_or_default();
            if matches!(program, "biorouterd" | "biorouterd.exe") || token == "--source" {
                self.companion = true;
            }
            if matches!(program, "open" | "osascript") {
                self.launcher = true;
            }
        }
    }

    fn seen(&self) -> bool {
        self.subcommand && self.companion
    }

    fn copilot(&self) -> bool {
        self.copilot_path || (self.copilot_name && self.launcher)
    }
}

/// What [`Resolver::denied_resolved`] concluded about one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Clear,
    Denied,
    /// A certain path with a link the budget no longer covers.
    Unverifiable,
}

pub(crate) type Scan = Result<(), Finding>;

#[derive(Clone)]
enum Listing {
    Names(Arc<Vec<String>>),
    /// Not a readable directory: nothing in it can be reached through a glob.
    Unavailable,
    /// Too large, or the listing budget is spent.
    Unverifiable,
}

/// How a component of a path will be treated.
enum Kind {
    Literal(String),
    Glob(Vec<Tok>),
    /// `**`
    Recursive,
    /// Contains a value that cannot be known.
    Hole,
}

enum Root {
    Absolute(PathBuf),
    Relative,
    Unknown,
}

struct Redirect {
    target: Option<Word>,
    body: Option<String>,
    /// The body is data written straight to a file (#546): see
    /// [`data_heredocs`] and [`Resolver::read_data_body`].
    data: bool,
    /// A here-string (`<<<`): its target is also text the command reads, like a
    /// here-document's body, so a shell runs it (`bash <<< 'ps eww'`).
    here_string: bool,
}

#[derive(Clone)]
pub(crate) struct State {
    cwds: Vec<Base>,
    vars: HashMap<String, Vec<Template>>,
    depth: u8,
}

impl State {
    pub(crate) fn new(bases: &[Base]) -> Self {
        let mut cwds = Vec::new();
        for base in bases {
            if !cwds.contains(base) {
                cwds.push(base.clone());
            }
        }
        if cwds.is_empty() {
            cwds.push(Base::Unknown);
        }
        Self {
            cwds,
            vars: HashMap::new(),
            depth: 0,
        }
    }
}

pub(crate) struct Resolver<'a> {
    guard: &'a SecretGuard,
    env: &'a ShellEnv,
    /// The first word with more readings than the scan can hold, as the refusal it becomes.
    unread: RefCell<Option<Finding>>,
    canonicalize_left: u32,
    listings_left: u32,
    listings: HashMap<PathBuf, Listing>,
    secret_dirs: HashMap<PathBuf, bool>,
    /// A folder as a word named it, mapped to where it really is, recorded
    /// while the symlink budget lasts so that a plain file in a known folder
    /// can still be judged after it runs out (see [`Self::physical`]).
    resolved_dirs: HashMap<PathBuf, PathBuf>,
    /// Whether the word being judged is certainly a path the command uses
    /// (a shell word, a redirect target, a path argument) rather than a
    /// path-looking string pulled out of code. Only a certain path fails closed
    /// when it cannot be verified.
    strict: bool,
    /// The command turned on dot-file globbing (`shopt -s dotglob`, a
    /// `GLOBIGNORE`, `setopt globdots`, a zsh `(D)` qualifier), so `*` reaches
    /// `.env`. Once seen it stays on for the rest of the scan.
    dotglob: bool,
    /// Which reading of `\` this pass is lexing under. Set by
    /// [`Self::under_each_grammar`] for the length of one pass and never read
    /// from the host: see [`grammars_for`].
    windows_lexing: bool,
    /// Whether the scan judges for a Windows host, whose shells read `\` two ways
    /// ([`grammars_for`]): this build's own kind, except where a test asks what the
    /// other kind answers ([`Self::for_host`]).
    windows_host: bool,
    /// Inside a here-document body that is data, not a script this command
    /// runs (#546). Set only by [`Self::read_data_body`], for the length of
    /// that body.
    reading_data: bool,
    /// The browser-key helper's words seen so far in this tool call (BB-23).
    helper: HelperSighting,
    /// The app bundles in Biorouter's extensions folder, found once per scan and only when a
    /// command names an app rather than a path (`open -a`, `open -b`, `osascript`).
    extension_bundles: Option<Vec<ExtensionBundle>>,
    /// Inside [`Self::scan_code_in`]'s walk of the strings code hands to a shell, which ignores
    /// the shell's quoting: the desktop rule stays quiet there, so a commit message naming
    /// `screencapture` in backquotes is not refused (wave 1e).
    desktop_quiet: bool,
    /// The script files a code reader runs, each read once per scan and judged by the desktop
    /// rule, keyed by the file and whether it is read as compiled AppleScript
    /// ([`desktop::judge_script`]).
    desktop_scripts: HashMap<(PathBuf, bool), Option<String>>,
    /// The whole command this scan reads, judged as a script a code reader runs when the command
    /// names that script again and so may write it first ([`Self::refuse_desktop_scripts`]).
    desktop_input: String,
}

/// An app bundle found in Biorouter's extensions folder, and the names it may be started by.
struct ExtensionBundle {
    path: PathBuf,
    /// Lower-cased: the bundle's file name without `.app`, and the `CFBundleName`,
    /// `CFBundleDisplayName` and `CFBundleExecutable` an XML `Info.plist` gives.
    names: Vec<String>,
    /// Lower-cased: the `CFBundleIdentifier` an XML `Info.plist` gives.
    identifiers: Vec<String>,
    /// Lower-cased bytes of a binary `Info.plist`, whose identifier is matched by containment.
    binary_plist: Option<Vec<u8>>,
}

/// How deep into the extensions folder bundles are looked for, and how much of it is read.
const MAX_BUNDLE_DEPTH: usize = 6;
const MAX_INFO_PLIST_BYTES: u64 = 256 * 1024;

impl<'a> Resolver<'a> {
    pub(crate) fn new(guard: &'a SecretGuard, env: &'a ShellEnv) -> Self {
        Self {
            guard,
            env,
            unread: RefCell::new(None),
            canonicalize_left: MAX_CANONICALIZE,
            listings_left: MAX_LISTINGS,
            listings: HashMap::new(),
            secret_dirs: HashMap::new(),
            resolved_dirs: HashMap::new(),
            strict: true,
            dotglob: false,
            windows_lexing: cfg!(windows),
            windows_host: cfg!(windows),
            reading_data: false,
            helper: HelperSighting::default(),
            extension_bundles: None,
            desktop_quiet: false,
            desktop_scripts: HashMap::new(),
            desktop_input: String::new(),
        }
    }

    /// This resolver judging for a host of the given kind, so a test on any machine can ask
    /// what a Windows build answers through every entry point, the dispatch scan's included.
    #[cfg(test)]
    pub(crate) fn for_host(mut self, windows_host: bool) -> Self {
        self.windows_host = windows_host;
        self.windows_lexing = windows_host;
        self
    }

    /// Refuse once the call has named the browser-key helper (BB-23) or started Biorouter
    /// Copilot's engine (AD-12).
    fn refuse_helper(&self) -> Scan {
        if self.helper.copilot() {
            return Err(Finding {
                shown: "Biorouter Copilot".to_string(),
                path: None,
                reason: Reason::CopilotEngine,
                heredoc: None,
            });
        }
        if self.helper.seen() {
            return Err(Finding {
                shown: "biorouterd browser-key".to_string(),
                path: None,
                reason: Reason::BrowserKeyHelper,
                heredoc: None,
            });
        }
        Ok(())
    }

    /// Run one scan under every grammar `input` could be read with, refusing if
    /// **any** of them lands on a secret. See [`grammars_for`] for why this is a
    /// union rather than a choice, and for the two short-circuits.
    fn under_each_grammar(&mut self, input: &str, scan: impl FnMut(&mut Self) -> Scan) -> Scan {
        self.under_grammars(grammars_for(input, self.windows_host), scan)
    }

    fn under_grammars(
        &mut self,
        grammars: &[bool],
        mut scan: impl FnMut(&mut Self) -> Scan,
    ) -> Scan {
        let mut result = Ok(());
        for windows in grammars {
            self.windows_lexing = *windows;
            // Each grammar gets the WHOLE budget, not a share of it. Both
            // budgets fail *closed* for a certain path when they run out (a
            // link `denied_resolved` can no longer resolve, or a directory
            // `list` can no longer read, is refused as too complex) and open
            // for a path-looking string pulled out of code. A second pass
            // running on the drain of the first would therefore answer
            // differently from the first for the same input, which is
            // precisely the asymmetry the union exists to remove. The
            // `listings`, `secret_dirs` and `resolved_dirs` caches are
            // deliberately *not* reset: they memoise facts about the
            // filesystem, which no grammar changes, so the second pass reuses
            // them for free.
            self.canonicalize_left = MAX_CANONICALIZE;
            self.listings_left = MAX_LISTINGS;
            self.unread.take();
            result = scan(self);
            if let Some(finding) = self.unread.take() {
                return Err(finding);
            }
            if result.is_err() {
                break;
            }
        }
        result
    }

    /// A shell command line or script, run from any of `bases`.
    pub(crate) fn scan_command(&mut self, command: &str, bases: &[Base]) -> Scan {
        self.scan_command_under(grammars_for(command, self.windows_host), command, bases)
    }

    /// [`Self::scan_command`] against an explicit host's grammar set, so a test
    /// on any machine can ask what a Windows build would do — both what the
    /// Windows reading alone answers (the fail-open) and what the union
    /// answers.
    #[cfg(test)]
    pub(crate) fn scan_command_as_host(
        &mut self,
        command: &str,
        bases: &[Base],
        windows_host: bool,
    ) -> Scan {
        self.scan_command_under(grammars_for(command, windows_host), command, bases)
    }

    /// One grammar, chosen by the caller: the shape the guard had before the
    /// union, so a test can pin what a single reading misses.
    #[cfg(test)]
    pub(crate) fn under_one_grammar_for_tests(
        &mut self,
        windows: bool,
        command: &str,
        bases: &[Base],
    ) -> Scan {
        self.scan_command_under(&[windows], command, bases)
    }

    /// [`Self::scan_code`] against an explicit host's grammar set, for the reason
    /// [`Self::scan_command_as_host`] exists.
    #[cfg(test)]
    pub(crate) fn scan_code_as_host(
        &mut self,
        text: &str,
        bases: &[Base],
        windows_host: bool,
    ) -> Scan {
        self.under_grammars(grammars_for(text, windows_host), |me| {
            let state = State::new(bases);
            me.scan_code_in(text, &state)
        })?;
        self.refuse_helper()
    }

    fn scan_command_under(&mut self, grammars: &[bool], command: &str, bases: &[Base]) -> Scan {
        // The text with the shell's quoting taken out (`bio"router"d`, `browser\-key`), for the
        // spellings no word reading recovers, such as a substitution the expander leaves unknown.
        // It includes a here-document body that is data (#546): the guard still reads such a
        // body, because the file it writes can be run later.
        self.helper
            .note(&command.replace(['\'', '"', '\\', '`'], ""));
        self.desktop_input = command.to_string();
        self.under_grammars(grammars, |me| {
            // Which here-documents are data is decided once per grammar, from
            // this pass's own tokens, and everything below uses that one
            // answer: the walk reads those bodies as data, and the two readings
            // of the whole command (the dot-glob detection and the code pass)
            // see the command with those bodies blanked, because the walk has
            // already read them (#546).
            let tokens = lex::lex_for(command, me.windows_lexing);
            let data = data_heredocs(&tokens);
            let outside_data = blank_spans(command, data.iter().map(|(_, span)| span));
            // Before the walk, and for every entry point alike: a test asking
            // what another host would do must not silently lose the dot-glob
            // detection the production path performs.
            if dot_qualifier(&outside_data) {
                me.dotglob = true;
            }
            let data_tokens: Vec<usize> = data.iter().map(|(index, _)| *index).collect();
            let mut state = State::new(bases);
            me.walk_tokens(tokens, &data_tokens, &mut state)?;
            me.scan_code_in(&outside_data, &state)?;
            // The Windows Developer shell runs PowerShell, whose lines the walk reads with shell
            // grammars: a line that looks like PowerShell is also read as code (wave 1e).
            if desktop::looks_like_powershell(&outside_data) {
                me.refuse_desktop_code(&outside_data)?;
            }
            Ok(())
        })?;
        self.refuse_helper()
    }

    /// A string a tool will treat as a path.
    pub(crate) fn scan_path_value(&mut self, value: &str, bases: &[Base]) -> Scan {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        self.under_each_grammar(trimmed, |me| {
            let state = State::new(bases);
            // As the tool receives it (tools commonly expand a leading `~`)…
            me.check_template(&expand::literal(trimmed), &state, trimmed)?;
            // …and as a shell would read it, for `$HOME/…` and `~user/…`.
            let word = lex_single_word(trimmed, me.windows_lexing);
            me.check_word(&word, &state, trimmed)
        })
    }

    /// Code in some other language (a Ruby or PowerShell script): every
    /// path-looking literal, and every string it hands to a shell.
    pub(crate) fn scan_code(&mut self, text: &str, bases: &[Base]) -> Scan {
        self.under_each_grammar(text, |me| {
            let state = State::new(bases);
            me.scan_code_in(text, &state)
        })?;
        self.refuse_helper()
    }

    // ---- the walk ---------------------------------------------------------

    fn walk(&mut self, script: &str, state: &mut State) -> Scan {
        if state.depth > MAX_NESTING {
            return Err(Finding {
                shown: shorten(script),
                path: None,
                reason: Reason::TooComplex,
                heredoc: None,
            });
        }
        let tokens = lex::lex_for(script, self.windows_lexing);
        self.walk_tokens(tokens, &[], state)
    }

    /// Follow a lexed script. `data` holds the indices, in `tokens`, of the
    /// here-document redirects whose bodies are data ([`data_heredocs`]);
    /// only the top-level command of a scan has any.
    fn walk_tokens(&mut self, tokens: Vec<Token>, data: &[usize], state: &mut State) -> Scan {
        let mut words: Vec<Word> = Vec::new();
        let mut redirects: Vec<Redirect> = Vec::new();
        let mut awaiting_target = false;
        // The command before a `|`, whose output the next command reads.
        let mut piped_from: Option<Vec<Word>> = None;
        for (index, token) in tokens.into_iter().enumerate() {
            match token {
                Token::Word(word) => {
                    if awaiting_target {
                        if let Some(last) = redirects.last_mut() {
                            last.target = Some(word);
                        }
                        awaiting_target = false;
                    } else {
                        words.push(word);
                    }
                }
                Token::Redirect { op, body, .. } => {
                    let heredoc = op == "<<" || op == "<<-";
                    redirects.push(Redirect {
                        target: None,
                        body,
                        data: heredoc && data.contains(&index),
                        here_string: op == "<<<",
                    });
                    awaiting_target = !heredoc;
                }
                Token::Op(op) => {
                    awaiting_target = false;
                    self.piped_script(piped_from.as_deref(), &words, state)?;
                    self.simple_command(&words, &redirects, state)?;
                    piped_from = matches!(op, "|" | "|&").then(|| std::mem::take(&mut words));
                    words.clear();
                    redirects.clear();
                }
            }
        }
        self.piped_script(piped_from.as_deref(), &words, state)?;
        self.simple_command(&words, &redirects, state)
    }

    /// `echo 'ps eww' | sh`: a shell that reads its script from the pipe runs what the command
    /// before it prints, when that is `echo`, `printf` or `print` ([`Self::printed_scripts`]).
    fn piped_script(&mut self, from: Option<&[Word]>, words: &[Word], state: &mut State) -> Scan {
        let Some(from) = from else {
            return Ok(());
        };
        let start = words
            .iter()
            .position(|w| split_assignment(w).is_none())
            .unwrap_or(words.len());
        let Some(program) = words.get(start) else {
            return Ok(());
        };
        // Text printed into a program that reads code is code (`echo 'import pyautogui' |
        // python3`), judged by the desktop rule (wave 1e).
        if reads_code(&program_name(program)) {
            let mut printed = Vec::new();
            self.printed_by(from, state, &mut printed);
            for text in &printed {
                self.refuse_desktop_code(text)?;
            }
        }
        let reads_stdin = program_candidates(program)
            .iter()
            .any(|name| is_shell(name))
            && c_script(&words[start + 1..]).is_none()
            && words[start + 1..]
                .iter()
                .all(|w| plain_text(w).is_some_and(|t| t.starts_with('-') || t == "/dev/stdin"));
        let sources_stdin = matches!(program_name(program).as_str(), "source" | ".")
            && words
                .get(start + 1)
                .and_then(plain_text)
                .is_some_and(|t| t == "/dev/stdin" || t == "-");
        if !(reads_stdin || sources_stdin) {
            return Ok(());
        }
        let mut scripts = Vec::new();
        self.printed_by(from, state, &mut scripts);
        for script in scripts {
            self.nested(&script, state)?;
        }
        Ok(())
    }

    fn nested(&mut self, script: &str, state: &mut State) -> Scan {
        state.depth += 1;
        let result = self.walk(script, state);
        state.depth -= 1;
        result
    }

    fn simple_command(
        &mut self,
        words: &[Word],
        redirects: &[Redirect],
        state: &mut State,
    ) -> Scan {
        // Every word as the shell will pass it: quotes removed, variables and assignments made
        // earlier expanded, an alias body or an `env` prefix included.
        for word in words {
            for reading in self.readings_as_text(word, state) {
                self.helper.note(&reading);
            }
        }
        let mut i = 0;
        while let Some(word) = words.get(i) {
            match plain_text(word).as_deref() {
                Some(
                    "!" | "{" | "}" | "if" | "then" | "else" | "elif" | "fi" | "do" | "done"
                    | "while" | "until" | "esac" | "coproc" | "[[" | "]]",
                ) => i += 1,
                // A function's definition, `NAME() {` or `NAME(){` (one word to the lexer) and
                // `function NAME [()] {`: the body after it is a command that runs when the
                // function is called (`p(){ security dump-keychain; }; p`).
                Some(text) if is_function_head(text) => i += 1,
                // The name may be missing: `function` alone is a syntax error to the shell.
                Some("function") => i = (i + 2).min(words.len()),
                // bash's `time [-p] pipeline`.
                Some("time") => {
                    i += 1;
                    while matches!(
                        words.get(i).and_then(plain_text).as_deref(),
                        Some("-p" | "--")
                    ) {
                        i += 1;
                    }
                }
                Some("for" | "select") => return self.for_loop(&words[i + 1..], state),
                Some("case") => {
                    if let Some(subject) = words.get(i + 1) {
                        self.check_word(subject, state, &word_text(subject))?;
                    }
                    return Ok(());
                }
                _ => break,
            }
        }
        while let Some((name, value, append)) = words.get(i).and_then(split_assignment) {
            // `KEY=$(security find-generic-password -w …)`: the substitution runs, as one after
            // a command word does ([`Self::check_word`] walks those).
            self.walk_substitutions(&value, state)?;
            self.assign(&name, &value, append, state)?;
            i += 1;
        }
        let args = &words[i..];
        // The program behind its wrappers, read on a copy of the state before its
        // words are judged. The reader pass checks archive arguments in operand order.
        let preview = if args.is_empty() {
            None
        } else {
            let mut scratch = state.clone();
            self.program_at(args, &mut scratch)
                .ok()
                .map(|at| (at, scratch))
        };
        let mut word_count = args.len();
        if let Some((at, scratch)) = &preview {
            if is_archiver_with_dirs(&at.name) {
                word_count = at.index + 1;
            } else {
                for base in &scratch.cwds {
                    add_cwd(state, base.clone());
                }
            }
        }
        for (j, word) in args.iter().take(word_count).enumerate() {
            if let Err(whole) = self.check_word(word, state, &word_text(word)) {
                return Err(self.name_inside_script(args, j, whole, state));
            }
        }
        // A here-string is a script only to a shell or `source` (`bash <<< 'ps eww'`); to any
        // other program it is data (`tr a-z A-Z <<< '…'`). An unknown program counts as one.
        let runs_here_string = preview.as_ref().is_none_or(|(at, _)| {
            at.name.is_empty() || is_shell(&at.name) || matches!(at.name.as_str(), "source" | ".")
        });
        for redirect in redirects {
            if let Some(target) = &redirect.target {
                self.check_word(target, state, &word_text(target))?;
                if redirect.here_string && runs_here_string {
                    for text in self.readings_as_text(target, state) {
                        self.nested(&text, state)?;
                    }
                }
                if redirect.here_string {
                    let program = preview.as_ref().map(|(at, _)| at.name.as_str());
                    self.refuse_desktop_here_string(program, target, state)?;
                }
            }
            if let Some(body) = &redirect.body {
                self.here_document(body, redirect.data, state)?;
            }
        }
        if args.is_empty() {
            return Ok(());
        }
        self.program_semantics(args, state)
    }

    /// Judge a here-document body, as `data` or as a script, and say in a refusal which it was.
    fn here_document(&mut self, body: &str, data: bool, state: &mut State) -> Scan {
        let unread_before = self.unread.get_mut().is_some();
        let (read, reading) = if data {
            (self.read_data_body(body, state), BodyReading::Data)
        } else {
            // A here-document is either data or a script (`bash
            // <<EOF`, `cat <<EOF | sh`, `ssh host <<EOF`). Read it as
            // both, and as code read from stdin (`python3 - <<EOF`).
            let read = self
                .nested(body, state)
                .and_then(|()| self.scan_code_in(body, state))
                .and_then(|()| self.scan_code_strings(body, state))
                .and_then(|()| self.refuse_desktop_code(body));
            (read, BodyReading::Script)
        };
        // The outermost body wins: it is the one the caller wrote.
        if let Some(finding) = self.unread.get_mut().as_mut().filter(|_| !unread_before) {
            finding.heredoc = Some(reading);
        }
        read.map_err(|finding| Finding {
            heredoc: Some(reading),
            ..finding
        })
    }

    /// A quoted here-document body written straight to a file (#546; which
    /// bodies qualify is [`data_heredocs`]).
    ///
    /// The shell hands the body to `cat` as text, so this command neither
    /// expands nor runs anything in it. It is still read as a script and as
    /// code, exactly as any other body is, because a file written here can be
    /// run later, where the guard cannot see inside it: a protected path in
    /// any spelling the resolver knows, a link into a secret store, an unknown
    /// name in a directory that holds a secret, a script nested too deeply and
    /// a link past the symlink budget are all still refused. Two refusals are
    /// dropped, both of them guesses about text this command does not run:
    ///
    /// * the known end of a partly unknown word is not matched against the
    ///   floor ([`Self::tails`]): `res$IHS[is.finite(res$IHS)]` in R and
    ///   `` `…` `` in Markdown are data;
    /// * a literal path that names nothing on disk is not resolved
    ///   ([`Self::denied_resolved`]), so prose does not spend the symlink
    ///   budget that links and real files still answer to.
    ///
    /// The body gets its own copy of the state, one level deeper, as a script
    /// nested anywhere else does, and nothing it changes (a `cd`, a `shopt -s
    /// dotglob`, a zsh `(D)`) reaches the commands around it.
    fn read_data_body(&mut self, body: &str, state: &State) -> Scan {
        let mut local = State {
            cwds: state.cwds.clone(),
            vars: state.vars.clone(),
            depth: state.depth + 1,
        };
        let reading_data = std::mem::replace(&mut self.reading_data, true);
        let dotglob = self.dotglob;
        if dot_qualifier(body) {
            self.dotglob = true;
        }
        let result = self
            .walk(body, &mut local)
            .and_then(|()| self.scan_code_in(body, &local));
        self.reading_data = reading_data;
        self.dotglob = dotglob;
        result
    }

    fn program_semantics(&mut self, args: &[Word], state: &mut State) -> Scan {
        let mut scratch = state.clone();
        let at = self.program_at(args, &mut scratch)?;
        if is_archiver_with_dirs(&at.name) {
            self.refuse_extension_app(args, &at, &scratch)?;
            self.refuse_secret_reader(args, &at, &scratch)?;
            for script in &at.split_strings {
                self.nested(script, &mut scratch)?;
            }
            return self.shell_scripts(args, &mut scratch);
        }
        *state = scratch;
        self.refuse_extension_app(args, &at, state)?;
        self.refuse_secret_reader(args, &at, state)?;
        // `env -S 'prog args'`: env splits the string into the program it runs.
        for script in &at.split_strings {
            self.nested(script, state)?;
        }
        let (index, program) = (at.index, at.name);
        let rest = args.get(index + 1..).unwrap_or(&[]);
        // Code an interpreter runs from its command line (`python3 -c "open('notes.txt')"`)
        // names a file by a quoted string with no `/` in it, which the code scan does not
        // look for: each such string is judged as a path, as in a here-document's body.
        for code in interpreter_code(&program, rest) {
            for text in self.readings_as_text(code, state) {
                self.scan_code_strings(&text, state)?;
            }
        }
        match program.as_str() {
            "cd" | "chdir" => self.change_dir(rest, state, true)?,
            "pushd" => self.change_dir(rest, state, false)?,
            "export" | "declare" | "typeset" | "local" | "readonly" => {
                for word in rest {
                    if let Some((name, value, append)) = split_assignment(word) {
                        self.assign(&name, &value, append, state)?;
                    }
                }
            }
            "unset" => {
                for name in rest.iter().filter_map(plain_text) {
                    if is_identifier(&name) {
                        self.push_var(state, &name, Vec::new());
                    }
                }
            }
            "read" | "mapfile" | "readarray" | "getopts" | "vared" => {
                for name in rest.iter().filter_map(plain_text) {
                    if is_identifier(&name) {
                        self.push_var(state, &name, vec![Atom::Unknown]);
                    }
                }
            }
            "eval" => {
                for script in self.joined_readings(rest, state) {
                    self.nested(&script, state)?;
                }
            }
            "find" => self.find_names(rest, state)?,
            "shopt" | "setopt" | "set" => {
                let options: Vec<String> = rest
                    .iter()
                    .filter_map(plain_text)
                    .map(|o| o.to_ascii_lowercase().replace('_', ""))
                    .collect();
                if options.iter().any(|o| o == "dotglob" || o == "globdots") {
                    self.dotglob = true;
                }
                // `set -- a b` and `set a b` set the positional parameters.
                if program == "set" {
                    let after = match rest
                        .iter()
                        .position(|w| plain_text(w).as_deref() == Some("--"))
                    {
                        Some(k) => Some(&rest[k + 1..]),
                        None => rest
                            .first()
                            .and_then(plain_text)
                            .is_some_and(|first| !first.starts_with(['-', '+']))
                            .then_some(rest),
                    };
                    if let Some(values) = after {
                        self.set_positional(values, state, 1);
                    }
                }
            }
            _ => {}
        }
        self.scripts_run_later(&program, rest, state)?;
        self.shell_scripts(args, state)
    }

    /// Command lines a program runs as scripts besides `sh -c`: `trap`'s action, an `alias`
    /// body, `su -c`, the command `ssh` runs on this machine and a `tmux` command.
    fn scripts_run_later(&mut self, program: &str, rest: &[Word], state: &mut State) -> Scan {
        match program {
            // `trap 'COMMAND' SIGNAL` runs COMMAND later.
            "trap" => {
                if let Some(action) = rest
                    .iter()
                    .find(|w| plain_text(w).is_none_or(|t| !(t.starts_with('-') && t.len() > 1)))
                {
                    for text in self.readings_as_text(action, state) {
                        self.nested(&text, state)?;
                    }
                }
            }
            // `alias p='ps eww'`: the body runs wherever `p` is the program.
            "alias" => {
                for word in rest {
                    if let Some((_, value, _)) = split_assignment(word) {
                        for text in self.readings_as_text(&value, state) {
                            self.nested(&text, state)?;
                        }
                    }
                }
            }
            // `su -c 'COMMAND'`, `runuser USER -c 'COMMAND'`.
            "su" | "runuser" | "ksu" => {
                for text in self.command_option_values(rest, state) {
                    self.nested(&text, state)?;
                }
            }
            // `ssh localhost COMMAND`: the command runs on this machine.
            "ssh" => {
                if let Some(k) = ssh_local_command(rest) {
                    for script in self.joined_readings(&rest[k..], state) {
                        self.nested(&script, state)?;
                    }
                }
            }
            // `tmux new-session 'COMMAND'` and the other subcommands that run a shell command.
            "tmux" => {
                if let Some(k) = tmux_command_start(rest) {
                    let words: Vec<&Word> = rest[k..]
                        .iter()
                        .filter(|w| plain_text(w).is_none_or(|t| !t.starts_with('-')))
                        .collect();
                    for word in &words {
                        for text in self.readings_as_text(word, state) {
                            self.nested(&text, state)?;
                        }
                    }
                    let owned: Vec<Word> = words.into_iter().cloned().collect();
                    for script in self.joined_readings(&owned, state) {
                        self.nested(&script, state)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Every script a shell in `args` runs: the one `-c` names, and what an `echo` or `printf`
    /// in a process substitution prints.
    fn shell_scripts(&mut self, args: &[Word], state: &mut State) -> Scan {
        // `sh -c SCRIPT` wherever it appears: `find … -exec sh -c`, `xargs bash
        // -c`, `sudo -u x zsh -c`, `env FOO=1 bash -lc`. The words after the script are its
        // `$0`, `$1`, …: `sh -c 'ps "$1"' _ eww`.
        for (k, word) in args.iter().enumerate() {
            let runs_scripts = program_candidates(word)
                .iter()
                .any(|name| is_shell(name) || matches!(name.as_str(), "source" | "."));
            if !runs_scripts {
                continue;
            }
            let after = &args[k + 1..];
            if let Some(script) = c_script(after) {
                let at_script = after
                    .iter()
                    .position(|w| std::ptr::eq(w, script))
                    .map_or(after.len(), |p| p + 1);
                // Set where every later word can read them too, which can only refuse more.
                self.set_positional(&after[at_script..], state, 0);
                for text in self.readings_as_text(script, state) {
                    self.nested(&text, state)?;
                }
            }
            // `bash <(echo 'ps eww')`, `source <(…)`: what the substitution prints is the
            // script. When it is `echo` or `printf`, their words are.
            for argument in after {
                for piece in argument {
                    if let Piece::Subst { source, .. } = piece {
                        for script in self.printed_scripts(source, state) {
                            self.nested(&script, state)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// `$0`, `$1`, … (from `first`) for each of `values`, for a script that reads them.
    fn set_positional(&self, values: &[Word], state: &mut State, first: usize) {
        for (k, value) in values.iter().enumerate().take(10 - first) {
            let templates = self.expand(value, state, false);
            for template in templates {
                self.push_var(state, &(first + k).to_string(), template);
            }
        }
    }

    /// The scripts the commands in `source` print, where one is `echo`, `printf` or `print`
    /// (`echo 'ps eww'`, `printf 'security …\n'`): its words after its options, joined, with
    /// `\n` and `\t` read as the line break and tab they print.
    fn printed_scripts(&self, source: &str, state: &State) -> Vec<String> {
        let mut out = Vec::new();
        let mut words: Vec<Word> = Vec::new();
        for token in lex::lex_for(source, self.windows_lexing) {
            match token {
                Token::Word(word) => words.push(word),
                Token::Op(_) => {
                    self.printed_by(&words, state, &mut out);
                    words.clear();
                }
                Token::Redirect { .. } => {}
            }
        }
        self.printed_by(&words, state, &mut out);
        out
    }

    /// [`Self::printed_scripts`] for one command's words.
    fn printed_by(&self, words: &[Word], state: &State, out: &mut Vec<String>) {
        let start = words
            .iter()
            .position(|w| split_assignment(w).is_none())
            .unwrap_or(words.len());
        let Some(program) = words.get(start) else {
            return;
        };
        if !matches!(program_name(program).as_str(), "echo" | "printf" | "print") {
            return;
        }
        let operands: Vec<Word> = words[start + 1..]
            .iter()
            .filter(|w| plain_text(w).is_none_or(|t| !(t.starts_with('-') && t.len() > 1)))
            .cloned()
            .collect();
        for script in self.joined_readings(&operands, state) {
            let script = script.replace("\\n", "\n").replace("\\t", "\t");
            self.extend_readings(out, [script]);
        }
    }

    /// The values of a `-c COMMAND` option (`-c CMD`, `-cCMD`, `-lc CMD`, `--command=CMD`,
    /// `--command CMD`, `--session-command …`), each reading of each.
    fn command_option_values(&self, rest: &[Word], state: &State) -> Vec<String> {
        let mut out = Vec::new();
        for (k, word) in rest.iter().enumerate() {
            let text = plain_text(word).unwrap_or_else(|| leading_text(word));
            let next = || {
                rest.get(k + 1)
                    .map(|value| self.readings_as_text(value, state))
                    .unwrap_or_default()
            };
            if let Some(long) = text.strip_prefix("--") {
                let written = long.split_once('=').map_or(long, |(written, _)| written);
                if is_long_prefix(written, "command", 2)
                    || is_long_prefix(written, "session-command", 2)
                {
                    if long.contains('=') {
                        let skip = 2 + written.chars().count() + 1;
                        self.extend_readings(
                            &mut out,
                            self.readings_as_text(word, state)
                                .into_iter()
                                .map(|r| r.chars().skip(skip).collect()),
                        );
                    } else {
                        self.extend_readings(&mut out, next());
                    }
                }
                continue;
            }
            let Some(cluster) = text.strip_prefix('-') else {
                continue;
            };
            if let Some(at) = cluster.find('c') {
                if at + 1 == cluster.len() && plain_text(word).is_some() {
                    self.extend_readings(&mut out, next());
                } else {
                    let skip = at + 2;
                    self.extend_readings(
                        &mut out,
                        self.readings_as_text(word, state)
                            .into_iter()
                            .map(|r| r.chars().skip(skip).collect()),
                    );
                }
            }
        }
        out
    }

    // ---- secret readers ---------------------------------------------------

    /// Refuse a command that prints a secret by what it runs rather than by a path it names
    /// (OP-P0-03a, AR-11): `ps` with an option that adds each process's environment, where the
    /// background service's secret and the extensions' tokens live, the readers of the
    /// operating system's credential store ([`Reader`]), and a recursive reader of a folder
    /// that holds a credential store ([`Self::refuse_store_folder_read`]).
    ///
    /// The program is the one behind wrappers ([`Self::program_at`]), and the commands a
    /// runner starts are read the same way ([`Self::runner_children`]: `xargs`, `find -exec`,
    /// `fd -x`, `gdb --args`, `lldb --`, `runuser -u`). Each word is read with its variables
    /// expanded and split as the shell splits it ([`Self::argument_lines`]), so `F=eww; ps $F`
    /// and `A='-p 1 eww'; ps $A` are refused, and a program word read through a variable or a
    /// glob is read as each program it may be, split into words as the shell splits it
    /// ([`Self::program_lines`]: `GREP=grep; $GREP -r …`, `X='ps eww'; $X`, `/bin/?s eww`). A
    /// word whose value cannot be known is not refused (`ps "$(…)"`), as elsewhere in the scan,
    /// except where it stands for a store reader's subcommand; what such a command prints still
    /// passes the output redaction.
    fn refuse_secret_reader(&mut self, args: &[Word], at: &ProgramAt, state: &State) -> Scan {
        self.refuse_reading(args, at, state, 0)
    }

    /// [`Self::refuse_secret_reader`] for one command line whose program is `args[at.index]`.
    fn refuse_reading(&mut self, args: &[Word], at: &ProgramAt, state: &State, depth: u8) -> Scan {
        self.refuse_desktop_package(args, at, state)?;
        let Some(program) = args.get(at.index) else {
            return Ok(());
        };
        let rest = &args[at.index + 1..];
        if let Some(lines) = self.program_lines(program, state)? {
            for mut line in lines {
                line.extend(rest.iter().cloned());
                self.refuse_reading_line(&line, state, depth + 1)?;
            }
            return Ok(());
        }
        self.refuse_reader_at(&at.name, program, rest, state)?;
        self.refuse_desktop_at(args, at, rest, state, depth)?;
        self.refuse_store_folder_read(&at.name, rest, state)?;
        // The word read as the program may be the value of an option a wrapper's table does
        // not know, as in `refuse_extension_app`: read the next word as the program too.
        if at.after_unknown_option && !rest.is_empty() {
            self.refuse_reading_line(rest, state, depth + 1)?;
        }
        for child in self.runner_children(&at.name, rest)? {
            self.refuse_reading_line(&child, state, depth + 1)?;
        }
        Ok(())
    }

    /// [`Self::refuse_reading`] for a command line whose program is not yet found.
    fn refuse_reading_line(&mut self, line: &[Word], state: &State, depth: u8) -> Scan {
        let Some(first) = line.first() else {
            return Ok(());
        };
        if depth > MAX_RUNNER_DEPTH {
            return Err(self.finding(&word_text(first), None, Reason::TooComplex));
        }
        let mut scratch = State {
            cwds: state.cwds.clone(),
            vars: state.vars.clone(),
            depth: state.depth,
        };
        let at = self.program_at(line, &mut scratch)?;
        self.refuse_reading(line, &at, &scratch, depth)
    }

    // ---- the screen, the front app and fake input (wave 1e, [`desktop`]) --

    /// The desktop rule for one command line whose program is `args[at.index]`: the program
    /// and its arguments (Rule P), the command line a launcher starts (`cmd /c`, `start`,
    /// `Start-Process`), and the code it runs (Rule C): an interpreter's inline code, every word
    /// after a program whose every word is code (`osascript -e …`), `python -m MODULE` as
    /// `import MODULE`, and the script files a code reader runs. Quiet in a data body, in
    /// [`Self::scan_code_in`]'s own walk, and for a lookup (`command -v xdotool`).
    fn refuse_desktop_at(
        &mut self,
        args: &[Word],
        at: &ProgramAt,
        rest: &[Word],
        state: &State,
        depth: u8,
    ) -> Scan {
        let Some(program) = args.get(at.index) else {
            return Ok(());
        };
        let before: Vec<String> = args[..at.index].iter().map(word_text).collect();
        if self.reading_data || self.desktop_quiet || desktop::is_lookup(&before) {
            return Ok(());
        }
        let name = desktop::bare_name(&at.name);
        let lines = self.argument_lines(rest, state);
        if lines
            .iter()
            .any(|line| desktop::program_controls_desktop(&name, line))
        {
            let shown = std::iter::once(program)
                .chain(rest)
                .map(word_text)
                .collect::<Vec<_>>()
                .join(" ");
            return Err(self.finding(&shown, None, Reason::Desktop));
        }
        if let Some(first) = lines.first() {
            let words: Vec<String> = first
                .iter()
                .map(|readings| readings.first().cloned().unwrap_or_default())
                .collect();
            for line in desktop::launched(&name, &words) {
                let line: Vec<Word> = line.iter().map(|word| literal_word(word)).collect();
                self.refuse_desktop_line(&line, state, depth + 1)?;
            }
        }
        for code in interpreter_code(&at.name, rest) {
            for text in self.readings_as_text(code, state) {
                self.refuse_desktop_code(&text)?;
            }
        }
        if desktop::JUDGE_ARGUMENTS.contains(&name.as_str()) {
            for text in self.joined_readings(rest, state) {
                self.refuse_desktop_code(&text)?;
            }
        }
        if desktop::is_python(&name) {
            if let Some(module) = python_module(rest) {
                for text in self.readings_as_text(module, state) {
                    self.refuse_desktop_code(&format!("import {text}"))?;
                }
            }
        }
        self.refuse_desktop_scripts(&name, program, rest, state)
    }

    /// A package runner at or before the program ([`desktop::package_runner`]: `npx -y robotjs`,
    /// `uvx mss@9.0.1`, `sudo pipx run mss==9`): every word after it is code, and the package it
    /// fetches is read as an import. Asked before the program is required, because the wrapper
    /// reading of `uvx mss==9.0.1` takes the package for an assignment and finds no program.
    fn refuse_desktop_package(&mut self, args: &[Word], at: &ProgramAt, state: &State) -> Scan {
        if self.reading_data || self.desktop_quiet {
            return Ok(());
        }
        let names: Vec<String> = args
            .iter()
            .map(|word| desktop::bare_name(&word_text(word)))
            .collect();
        for start in 0..names.len().min(at.index + 1) {
            let Some(own) = desktop::package_runner(&names[start..]) else {
                continue;
            };
            let after = args.get(start + 1 + own..).unwrap_or(&[]);
            for text in self.joined_readings(after, state) {
                self.refuse_desktop_code(&text)?;
            }
            let package = after
                .iter()
                .filter_map(plain_text)
                .find(|word| !word.starts_with('-'));
            if let Some(package) = package {
                self.refuse_desktop_code(&desktop::package_import(&package))?;
            }
            return Ok(());
        }
        Ok(())
    }

    /// [`Self::refuse_desktop_at`] for a command line a launcher starts, whose program is not
    /// yet found. Only the desktop rule reads it: the secret readers are not extended to
    /// launchers.
    fn refuse_desktop_line(&mut self, line: &[Word], state: &State, depth: u8) -> Scan {
        let Some(first) = line.first() else {
            return Ok(());
        };
        if depth > MAX_RUNNER_DEPTH {
            return Err(self.finding(&word_text(first), None, Reason::TooComplex));
        }
        let mut scratch = state.clone();
        let at = self.program_at(line, &mut scratch)?;
        let rest = line.get(at.index + 1..).unwrap_or(&[]);
        self.refuse_desktop_at(line, &at, rest, &scratch, depth)
    }

    /// A here-string is code to a program that reads code (`python3 <<< 'import pyautogui'`),
    /// and is judged by the desktop rule. An unknown program counts as one.
    fn refuse_desktop_here_string(
        &self,
        program: Option<&str>,
        target: &Word,
        state: &State,
    ) -> Scan {
        if program.is_some_and(|name| !name.is_empty() && !reads_code(name)) {
            return Ok(());
        }
        for text in self.readings_as_text(target, state) {
            self.refuse_desktop_code(&text)?;
        }
        Ok(())
    }

    /// The desktop rule over code text ([`desktop::code_controls_desktop`]). Quiet where
    /// [`Self::refuse_desktop_at`] is.
    fn refuse_desktop_code(&self, text: &str) -> Scan {
        if self.reading_data || self.desktop_quiet {
            return Ok(());
        }
        match desktop::code_controls_desktop(text) {
            Some(words) => Err(self.finding(&words, None, Reason::Desktop)),
            None => Ok(()),
        }
    }

    /// The desktop rule over a dispatch argument that is code a tool runs (`code`, `*_code`).
    pub(crate) fn scan_desktop_code(&self, text: &str) -> Scan {
        self.refuse_desktop_code(text)
    }

    /// The desktop rule over a dispatch argument under any other name, judged by what it says
    /// ([`desktop::read_value`]): text that reads as code by Rule C
    /// ([`desktop::code_value_controls_desktop`]), text that reads as a shell script as the command
    /// it is ([`Self::scan_command`], the rules a command argument gets), and text that reads as
    /// prose not at all. On a Windows host a script is read both ways, `\` as an escape and `\` as
    /// a path separator, by every rule, and refused if either reading refuses, whatever its first
    /// line says: cmd fails on a `#!` line and goes on to the next, and PowerShell reads it as a
    /// comment, so `#!/bin/sh`, then `cd \`, then `scrot a.png` runs scrot there. That refuses
    /// `apt-get install -y \` then `  xdotool` on a Windows host (a package's name read as a
    /// command), an over-block on the safe side. `read_as_command` says the argument's name
    /// already had it read as a command: then the script is not read twice, and a line both
    /// readings claim (`X=1 rg pyautogui src/`) is left to the command's reading. Quiet where
    /// [`Self::refuse_desktop_at`] is.
    pub(crate) fn scan_desktop_value(
        &mut self,
        text: &str,
        bases: &[Base],
        read_as_command: bool,
    ) -> Scan {
        if self.reading_data || self.desktop_quiet {
            return Ok(());
        }
        let reading = desktop::read_value(text);
        if reading.code && !(read_as_command && reading.shell) {
            if let Some(words) = desktop::code_value_controls_desktop(text) {
                return Err(self.finding(&words, None, Reason::Desktop));
            }
        }
        if reading.shell && !read_as_command {
            self.scan_command(text, bases)?;
        }
        Ok(())
    }

    /// The script files a program runs, read and judged by the desktop rule
    /// ([`desktop::judge_script`]): the program word itself when it names a file by a path
    /// (`./shot.sh`) or by a script's extension (`uv run shot.py`), and each operand of a
    /// program that reads code (Python's up to `-m` or `-c`; for `cmd`, not the `/` options).
    /// What `osascript` and `osacompile` run is read as possibly compiled. At most
    /// [`desktop::MAX_SCRIPT_FILES`] files per scan, each read once.
    ///
    /// The same command may write the script before it runs it (`echo … > x.py && python3
    /// x.py`, `… | tee x.py`, `Set-Content x.py …`), so the file on disk is not what runs. When
    /// the command names the script's file anywhere but in the word that runs it, the command's
    /// own text is judged as the script too, whoever writes it, with `\n` read as a line break as
    /// `printf` and `echo -e` write it.
    fn refuse_desktop_scripts(
        &mut self,
        name: &str,
        program: &Word,
        rest: &[Word],
        state: &State,
    ) -> Scan {
        let by_extension = desktop::has_script_extension(&word_text(program));
        let mut files: Vec<(PathBuf, bool, &Word)> = self
            .word_paths(program, state, !by_extension)
            .into_iter()
            .map(|path| (path, false, program))
            .collect();
        if reads_code(name) {
            let compiled = matches!(name, "osascript" | "osacompile");
            for word in rest {
                let text = plain_text(word).unwrap_or_else(|| leading_text(word));
                if desktop::is_python(name) && matches!(text.as_str(), "-m" | "-c") {
                    break;
                }
                if text.starts_with('-') || (name == "cmd" && text.starts_with('/')) {
                    continue;
                }
                let paths = self.word_paths(word, state, false);
                files.extend(paths.into_iter().map(|path| (path, compiled, word)));
            }
        }
        for (path, compiled, word) in files {
            let file = basename(&path.to_string_lossy()).to_string();
            // Whole names only: `./s` is not named again by every `s` in the command.
            let edge =
                |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || "_.-".contains(c));
            let named = |text: &str| {
                text.match_indices(file.as_str())
                    .filter(|(at, _)| {
                        edge(text.get(..*at).and_then(|s| s.chars().next_back()))
                            && edge(text.get(at + file.len()..).and_then(|s| s.chars().next()))
                    })
                    .count()
            };
            if !file.is_empty() && named(&self.desktop_input) > named(&word_text(word)) {
                let text = self.desktop_input.replace("\\n", "\n");
                if let Some(found) = desktop::code_controls_desktop(&text) {
                    let shown = format!("{found} in the command that runs {file}");
                    return Err(self.finding(&shown, None, Reason::Desktop));
                }
            }
            let key = (path, compiled);
            if !key.0.is_file() {
                continue;
            }
            let verdict = match self.desktop_scripts.get(&key) {
                Some(verdict) => verdict.clone(),
                None if self.desktop_scripts.len() >= desktop::MAX_SCRIPT_FILES => continue,
                None => {
                    let verdict = desktop::judge_script(&key.0, key.1);
                    self.desktop_scripts.insert(key, verdict.clone());
                    verdict
                }
            };
            if let Some(shown) = verdict {
                return Err(self.finding(&shown, None, Reason::Desktop));
            }
        }
        Ok(())
    }

    /// The command lines a program word may begin, when it is not one plain name: each reading
    /// of a word with an expansion in it, split on white space as the shell splits an unquoted
    /// value (`X='ps eww'; $X`), and, for a name with glob characters in it (`/bin/?s`,
    /// `/usr/bin/secur*`), each program the glob names ([`Self::program_glob_names`]). `None`
    /// for a plain name with no glob character, which is read as it is.
    fn program_lines(
        &mut self,
        program: &Word,
        state: &State,
    ) -> Result<Option<Vec<Vec<Word>>>, Finding> {
        let readings = match plain_text(program) {
            Some(text) if !has_glob_char(basename(&text)) => return Ok(None),
            Some(text) => vec![text],
            None => self.readings_as_text(program, state),
        };
        let mut lines = Vec::new();
        for reading in readings {
            let mut parts = reading.split_whitespace();
            let Some(first) = parts.next() else {
                continue;
            };
            let name = basename(first);
            if name.is_empty() || name.contains(UNKNOWN) {
                continue;
            }
            let tail: Vec<Word> = parts.map(literal_word).collect();
            let candidates: Vec<String> = if has_glob_char(name) {
                self.program_glob_names(first, state)
            } else {
                vec![first.to_string()]
            };
            for candidate in candidates {
                let mut line = vec![literal_word(&candidate)];
                line.extend(tail.iter().cloned());
                if !lines.contains(&line) {
                    if lines.len() >= expand::MAX_TEMPLATES {
                        return Err(self.finding(&word_text(program), None, Reason::TooComplex));
                    }
                    lines.push(line);
                }
            }
        }
        Ok(Some(lines))
    }

    /// The programs a program word with glob characters in its last component names, as the
    /// shell expands it: the files the glob matches in its folder. When that folder is too
    /// large to list, each program the scan knows ([`KNOWN_PROGRAMS`]) the glob could match.
    fn program_glob_names(&mut self, text: &str, state: &State) -> Vec<String> {
        let template = expand::literal(text);
        let mut names: Vec<String> = self
            .concrete_paths(&template, state)
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        let last_separator = template
            .iter()
            .rposition(|atom| matches!(atom, Atom::Ch(c, _) if is_separator(*c)));
        let folders: Vec<PathBuf> = match last_separator {
            None => state
                .cwds
                .iter()
                .filter_map(|base| match base {
                    Base::Dir(dir) => Some(dir.clone()),
                    Base::Unknown => None,
                })
                .collect(),
            Some(0) => vec![PathBuf::from(expand::render(&template[..1]))],
            Some(at) => self.concrete_paths(&template[..at].to_vec(), state),
        };
        let too_large = folders
            .iter()
            .any(|folder| matches!(self.list(folder), Listing::Unverifiable));
        if too_large {
            let pattern = glob::parse_pattern(basename(text));
            names.extend(
                known_programs()
                    .filter(|known| glob::matches(&pattern, known, false))
                    .map(|known| known.to_string()),
            );
        }
        names.sort();
        names.dedup();
        names
    }

    /// The command lines a runner starts, each with the words it supplies itself standing for
    /// values that cannot be known: `xargs` (its replacement string, or one more word at the
    /// end), `find -exec` and the like (`{}`), `fd -x`/`-X` (its placeholders, or one more word),
    /// `gdb --args`, `lldb --` and `runuser -u USER`. `xargs` running `ps` with no word of its
    /// own (`echo eww | xargs ps`) is refused here: every option it gets comes from data.
    fn runner_children(&self, name: &str, rest: &[Word]) -> Result<Vec<Vec<Word>>, Finding> {
        let name = name.strip_suffix(".exe").unwrap_or(name);
        let unknown = || vec![Piece::Unknown];
        let texts: Vec<String> = rest
            .iter()
            .map(|word| plain_text(word).unwrap_or_default())
            .collect();
        let mut children = Vec::new();
        match name {
            "xargs" | "gxargs" => {
                let Some(k) = program_index_after_options(rest, XARGS_WITH_VALUE) else {
                    return Ok(children);
                };
                let replace = xargs_replace_string(&texts[..k]);
                let mut child: Vec<Word> = rest[k..].to_vec();
                match &replace {
                    Some(placeholder) => {
                        for (word, text) in child.iter_mut().zip(&texts[k..]) {
                            if text.contains(placeholder.as_str()) {
                                *word = unknown();
                            }
                        }
                    }
                    None => {
                        if child.len() == 1
                            && Reader::of(&program_name(&child[0])) == Some(Reader::Ps)
                        {
                            return Err(self.finding(
                                &format!("xargs {}", word_text(&child[0])),
                                None,
                                Reason::ProcessEnvironment,
                            ));
                        }
                        child.push(unknown());
                    }
                }
                children.push(child);
            }
            "find" | "gfind" | "bfind" => children.extend(find_children(rest, &texts)),
            "fd" | "fdfind" => children.extend(fd_children(rest, &texts)),
            "gdb" | "cgdb" => {
                if let Some(k) = texts.iter().position(|t| t == "--args") {
                    children.push(rest[k + 1..].to_vec());
                }
            }
            "lldb" => {
                if let Some(k) = texts.iter().position(|t| t == "--") {
                    children.push(rest[k + 1..].to_vec());
                }
            }
            "runuser" => {
                let names_user = texts.iter().any(|t| {
                    t == "-u"
                        || (t.starts_with("-u") && !t.starts_with("--"))
                        || is_long_option(t, "user")
                });
                if names_user {
                    if let Some(k) = program_index_after_options(rest, RUNUSER_WITH_VALUE) {
                        children.push(rest[k..].to_vec());
                    }
                }
            }
            _ => {}
        }
        Ok(children)
    }

    /// Refuse a recursive reader (`grep -r`, `rg`, `find … -exec`, `fd -x`, `cp -r`, `rsync -a`,
    /// `scp -r`, `tar c`, `zip -r`, `7z a`, `pax -w`, …, [`recursive_read_folders`]) of a
    /// folder that holds one of the credential stores [`Self::store_files`] lists (OP-P0-03a):
    /// `grep -r . ~/.local/state/biorouter` reads the daemon's user-action key, `cp -r ~/.aws
    /// /tmp/x` copies the AWS keys, and `tar cf - ~/.ssh | base64` hands every private key over
    /// in a shape the output redaction cannot read. No word names the protected file, so the
    /// argument scan alone let them all through.
    ///
    /// Only a store that exists counts, since a folder with none of them gives nothing away.
    /// The home folder itself and the folders above it are never refused here: they hold the
    /// person's whole work, and refusing every recursive search of them would refuse ordinary
    /// tasks. What such a read prints still passes the output redaction (see "Known gaps" in
    /// `docs/security/secret-guard.md`). A folder named relative to `tar -C DIR` is read from
    /// there by [`Self::archive_paths`].
    fn refuse_store_folder_read(&mut self, name: &str, rest: &[Word], state: &State) -> Scan {
        let (candidates, names) = if is_archiver_with_dirs(name) {
            let paths = self.archive_paths(name, rest, state, archive_writes(name, rest))?;
            (paths, None)
        } else {
            let Some(read) = recursive_read_folders(name, rest) else {
                return Ok(());
            };
            let candidates = self.recursive_candidate_paths(&read, state);
            let names: Option<Vec<Vec<Template>>> = read.names.map(|words| {
                words
                    .into_iter()
                    .map(|word| self.expand(word, state, false))
                    .collect()
            });
            (candidates, names)
        };
        if candidates.is_empty() {
            return Ok(());
        }
        let stores = self.store_files();
        if stores.is_empty() {
            return Ok(());
        }
        let home = self.env.home().map(|home| {
            let lexical = lexical_normalize(home);
            let physical = canonical_prefix(&lexical);
            (lexical, physical)
        });
        let at_or_above_home = |folder: &Path| {
            home.as_ref().is_some_and(|(lexical, physical)| {
                lexical.starts_with(folder) || physical.starts_with(folder)
            })
        };
        for (shown, path) in candidates {
            let lexical = lexical_normalize(&path);
            let physical = canonical_prefix(&lexical);
            if at_or_above_home(&lexical) || at_or_above_home(&physical) {
                continue;
            }
            for (store_lexical, store_physical) in &stores {
                let below = if store_lexical != &lexical && store_lexical.starts_with(&lexical) {
                    Some((&lexical, store_lexical))
                } else if store_physical != &physical && store_physical.starts_with(&physical) {
                    Some((&physical, store_physical))
                } else {
                    None
                };
                let Some((folder, store)) = below else {
                    continue;
                };
                if let Some(names) = &names {
                    if !find_names_can_reach(names, folder, store) {
                        continue;
                    }
                }
                return Err(self.finding(
                    &format!("{name} {shown}"),
                    Some(store_lexical.clone()),
                    Reason::StoreFolder,
                ));
            }
        }
        Ok(())
    }

    fn recursive_candidate_paths(
        &mut self,
        read: &FolderRead<'_>,
        state: &State,
    ) -> Vec<(String, PathBuf)> {
        let mut candidates: Vec<(String, PathBuf)> = Vec::new();
        for word in &read.folders {
            for path in self.word_paths(word, state, false) {
                candidates.push((word_text(word), path));
            }
        }
        if read.reads_cwd {
            for base in &state.cwds {
                if let Base::Dir(dir) = base {
                    candidates.push((".".to_string(), dir.clone()));
                }
            }
        }
        candidates
    }

    /// The credential stores a recursive reader of a folder above them must not reach
    /// ([`Self::refuse_store_folder_read`]), each as written and with its links resolved, that
    /// exist now: the files on the floor that sit in a folder of their own below the home folder
    /// (the AWS keys, SSH private keys, the Kubernetes and Docker configs, the GitHub CLI's
    /// hosts, the coding agents' sign-ins, Biorouter's `secrets.yaml`), the shared daemon's
    /// user-action key, wherever `XDG_STATE_HOME`, `XDG_CONFIG_HOME` and `BIOROUTER_PATH_ROOT`
    /// put it, and every store glob of the declared set in force, found below each folder a
    /// tool keeps its sign-in in ([`Self::declared_store_files`]). A folder that is a store
    /// itself counts as one.
    fn store_files(&self) -> Vec<(PathBuf, PathBuf)> {
        const BELOW_HOME: &[&str] = &[
            ".aws/credentials",
            ".ssh/id_rsa",
            ".ssh/id_dsa",
            ".ssh/id_ecdsa",
            ".ssh/id_ed25519",
            ".kube/config",
            ".docker/config.json",
            ".config/gh/hosts.yml",
            ".codex/auth.json",
            ".claude/.credentials.json",
            ".config/biorouter/secrets.yaml",
            ".local/state/biorouter/daemon/user-action-key.json",
        ];
        let mut files: Vec<PathBuf> = Vec::new();
        if let Some(home) = self.env.home() {
            files.extend(BELOW_HOME.iter().map(|rel| home.join(rel)));
        }
        let var = |name: &str| {
            self.env
                .get(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        // The folder that holds every Claude Code and Codex account Biorouter keeps, a store
        // folder as a whole: nothing in an account folder is for a model.
        const NATIVE_ACCOUNTS: &str = "provider_profiles/native";
        if let Some(home) = self.env.home() {
            files.push(home.join(".config/biorouter").join(NATIVE_ACCOUNTS));
        }
        if let Some(state_home) = var("XDG_STATE_HOME") {
            files.push(state_home.join("biorouter/daemon/user-action-key.json"));
        }
        if let Some(config_home) = var("XDG_CONFIG_HOME") {
            files.push(config_home.join("biorouter/secrets.yaml"));
            files.push(config_home.join("biorouter").join(NATIVE_ACCOUNTS));
        }
        if let Some(root) = var("BIOROUTER_PATH_ROOT") {
            files.push(root.join("state/daemon/user-action-key.json"));
            files.push(root.join("config/secrets.yaml"));
            files.push(root.join("config").join(NATIVE_ACCOUNTS));
        }
        if let Some(app_data) = var("APPDATA") {
            files.push(app_data.join("UCSF/biorouter/config/secrets.yaml"));
            files.push(app_data.join("UCSF/biorouter/data/daemon/user-action-key.json"));
            files.push(app_data.join("UCSF/biorouter/config").join(NATIVE_ACCOUNTS));
        }
        if let Some(local_app_data) = var("LOCALAPPDATA") {
            files.push(
                local_app_data
                    .join("UCSF/biorouter/data")
                    .join(NATIVE_ACCOUNTS),
            );
        }
        // A Codex turn's throwaway home under the temporary folder: its `auth.json` may be a
        // copy, so it is a store of its own.
        for name in ["TMPDIR", "TEMP", "TMP"] {
            if let Some(temp) = var(name) {
                files.extend(
                    listed(&temp, |entry| entry.starts_with("biorouter-codex-home-"))
                        .into_iter()
                        .map(|home| home.join("auth.json")),
                );
            }
        }
        files.extend(self.declared_store_files());
        let mut out: Vec<(PathBuf, PathBuf)> = Vec::new();
        for file in files {
            if std::fs::symlink_metadata(&file).is_err() {
                continue;
            }
            let lexical = lexical_normalize(&file);
            let physical = canonical_prefix(&lexical);
            if !out.iter().any(|(seen, _)| *seen == lexical) {
                out.push((lexical, physical));
            }
        }
        out
    }

    /// The files and folders the declared set's store globs name below each folder a command
    /// line tool keeps its sign-in in: the home folder, its `.config`, `.local/share`,
    /// `Library/Application Support`, `AppData/Roaming` and `AppData/Local`, and
    /// `XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `APPDATA` and `LOCALAPPDATA`. Each glob is walked a
    /// segment at a time from each folder: a plain segment by its name, in any case, and a
    /// segment with a wildcard by listing the folder, at most [`MAX_STORE_LISTING`] entries,
    /// each folder listed once per call. A `**` ends the walk, since the folder it starts in is
    /// the store. Whether each one exists is asked by [`Self::store_files`].
    fn declared_store_files(&self) -> Vec<PathBuf> {
        let mut bases: Vec<PathBuf> = Vec::new();
        if let Some(home) = self.env.home() {
            bases.push(home.to_path_buf());
            for rel in [
                ".config",
                ".local/share",
                "Library/Application Support",
                "AppData/Roaming",
                "AppData/Local",
            ] {
                bases.push(home.join(rel));
            }
        }
        for name in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "APPDATA",
            "LOCALAPPDATA",
        ] {
            if let Some(dir) = self.env.get(name).filter(|v| !v.is_empty()) {
                bases.push(PathBuf::from(dir));
            }
        }
        bases.dedup();
        let declared = Arc::clone(self.guard.declared());
        // Each folder's entries, by lower-case name, listed once.
        let mut listings: HashMap<PathBuf, Vec<(String, PathBuf)>> = HashMap::new();
        let mut entries = |dir: &Path| -> Vec<(String, PathBuf)> {
            listings
                .entry(dir.to_path_buf())
                .or_insert_with(|| {
                    listed(dir, |_| true)
                        .into_iter()
                        .map(|path| {
                            let name = path
                                .file_name()
                                .map(|name| name.to_string_lossy().to_lowercase())
                                .unwrap_or_default();
                            (name, path)
                        })
                        .collect()
                })
                .clone()
        };
        let mut files = Vec::new();
        for glob in declared.store_globs() {
            let segments = declared::store_glob_segments(glob);
            if segments.is_empty() {
                continue;
            }
            for base in &bases {
                let mut here = vec![base.clone()];
                for segment in &segments {
                    let wanted = segment.to_ascii_lowercase();
                    let mut next = Vec::new();
                    for dir in &here {
                        if declared_has_wildcard(segment) {
                            next.extend(
                                entries(dir)
                                    .into_iter()
                                    .filter(|(name, _)| declared::segment_matches(&wanted, name))
                                    .map(|(_, path)| path),
                            );
                            continue;
                        }
                        let exact = dir.join(segment);
                        if std::fs::symlink_metadata(&exact).is_ok() {
                            next.push(exact);
                        } else {
                            next.extend(
                                entries(dir)
                                    .into_iter()
                                    .filter(|(name, _)| *name == wanted)
                                    .map(|(_, path)| path),
                            );
                        }
                    }
                    if next.len() > MAX_STORE_LISTING {
                        next.truncate(MAX_STORE_LISTING);
                    }
                    here = next;
                    if here.is_empty() {
                        break;
                    }
                }
                files.extend(here);
            }
        }
        files
    }

    /// [`Self::refuse_secret_reader`] for one program, `name`, and the words after it, read as
    /// every argument list the shell may give it ([`Self::argument_lines`]).
    fn refuse_reader_at(
        &mut self,
        name: &str,
        program: &Word,
        rest: &[Word],
        state: &State,
    ) -> Scan {
        let Some(reader) = Reader::of(name.strip_suffix(".exe").unwrap_or(name)) else {
            return Ok(());
        };
        for words in self.argument_lines(rest, state) {
            if let Some(reason) = reader.prints_a_secret(&words) {
                let shown = std::iter::once(program)
                    .chain(rest)
                    .map(word_text)
                    .collect::<Vec<_>>()
                    .join(" ");
                return Err(self.finding(&shown, None, reason));
            }
        }
        Ok(())
    }

    /// The argument lists the words after a program may become once the shell has expanded
    /// them (OP-P0-03), each a run of words, each word every reading it may have. The first is
    /// always the words as `main` reads them: each word one argument with every reading it may
    /// have. A word the shell splits ([`WordShape`]: a variable or a substitution outside double
    /// quotes) is also read as the fields of each reading, cut where an expansion put a blank
    /// or a value of `IFS` the guard knows ([`split_template`], [`separators_for`]), so
    /// `A='-p 1 eww'; ps $A` reads as `ps -p 1 eww` and `B=; keyring "get x"$B` stays
    /// `keyring "get x"`; and a brace expansion is also read as one word per alternative, in
    /// order. Lists past [`expand::MAX_TEMPLATES`] are left to the first.
    fn argument_lines(&self, words: &[Word], state: &State) -> Vec<Vec<Vec<String>>> {
        let separators = self.field_separators(state);
        let expanded: Vec<Vec<Template>> = words
            .iter()
            .map(|word| self.expand(word, state, false))
            .collect();
        let whole: Vec<Vec<String>> = expanded
            .iter()
            .map(|templates| templates.iter().map(|t| expand::render(t)).collect())
            .collect();
        let mut lines: Vec<Vec<Vec<String>>> = vec![Vec::new()];
        for ((word, templates), readings) in words.iter().zip(&expanded).zip(&whole) {
            let variants = word_variants(
                templates,
                readings,
                WordShape::of(word),
                &separators_for(word, &separators),
            );
            if let [only] = variants.as_slice() {
                for line in &mut lines {
                    line.extend(only.iter().cloned());
                }
                continue;
            }
            let mut grown = Vec::with_capacity(lines.len() * variants.len());
            'grow: for line in &lines {
                for variant in &variants {
                    if grown.len() >= expand::MAX_TEMPLATES {
                        break 'grow;
                    }
                    let mut next = line.clone();
                    next.extend(variant.iter().cloned());
                    grown.push(next);
                }
            }
            lines = grown;
        }
        if !lines.contains(&whole) {
            lines.insert(0, whole);
        }
        lines
    }

    /// The sets of characters the shell may split an unquoted expansion at: blanks (space,
    /// tab, newline), and each value the command gives `IFS`, or the environment holds for it,
    /// that the guard knows. A value it cannot know adds no set, so a word split at it is
    /// judged whole, as `main` judges it, and at blanks.
    fn field_separators(&self, state: &State) -> Vec<String> {
        let mut sets = vec![" \t\n".to_string()];
        let values: Vec<String> = match state.vars.get("IFS") {
            Some(templates) => templates.iter().map(|t| expand::render(t)).collect(),
            None => self
                .env
                .get("IFS")
                .map(str::to_string)
                .into_iter()
                .collect(),
        };
        for value in values {
            if !value.is_empty() && !value.contains(UNKNOWN) && !sets.contains(&value) {
                sets.push(value);
            }
        }
        sets
    }

    // ---- extension apps ---------------------------------------------------

    /// Refuse a command that starts an app bundle inside Biorouter's extensions folder.
    ///
    /// An installed extension may ship a helper app that the person granted macOS Accessibility
    /// and Screen Recording, so a shell that started it would observe and control the desktop
    /// with none of the extension's own consent. Starting means: the program (`args[index]`, the
    /// real one behind `sudo`, `env`, `exec` and the like, or the program `xargs`, `arch` or
    /// `find -exec` runs) is a path inside a bundle there, or `open` opens one (by path, by
    /// `-a` with its name or path, by `-b` with its identifier), or `osascript` names one as an
    /// application. Paths resolve as every other word does: `~`, variables, globs, `cd`, links.
    ///
    /// A copy of a bundle keeps the person's grants (macOS keys them to the code signature, not
    /// the path) and a link to one starts the bundle itself, so `cp`, `mv`, `ln`, `ditto`,
    /// `rsync` and `install` are refused when a source is such a bundle, a program or folder
    /// inside one, or a folder in the extensions folder that holds one
    /// ([`Self::refuse_copying`]).
    ///
    /// Generic on purpose: it names no extension, and it never touches reading or listing,
    /// which are words in no program's place (`ls`, `cat`, `find`, `plutil -p`, `codesign -dv`),
    /// nor `open` on something that does not start ([`Self::refuse_opening`]). It cannot see a
    /// path whose start is unknown until the command runs, a copy made some other way (an
    /// archive, another language) or of a folder above the extensions folder, nor a program
    /// string built in another language.
    fn refuse_extension_app(&mut self, args: &[Word], at: &ProgramAt, state: &State) -> Scan {
        if self.guard.extension_roots().is_empty() {
            return Ok(());
        }
        let Some(word) = args.get(at.index) else {
            return Ok(());
        };
        self.refuse_starting(word, state, true)?;
        // The word read as the program may be the value of an option no table knows: read the
        // next word as the program too, unless the first is a path, which is a program.
        let is_path = plain_text(word).is_some_and(|text| text.chars().any(is_separator));
        if at.after_unknown_option && !is_path {
            if let Some(next) = args.get(at.index + 1) {
                self.refuse_starting(next, state, true)?;
            }
        }
        let rest = &args[at.index + 1..];
        match at.name.as_str() {
            "cp" | "gcp" | "mv" | "gmv" | "ln" | "gln" | "link" | "ditto" | "rsync" | "install"
            | "ginstall" => self.refuse_copying(&at.name, rest, state),
            "open" => self.refuse_opening(rest, state),
            "osascript" => self.refuse_scripted_app(rest, state),
            "xargs" => match program_after_options(rest, XARGS_WITH_VALUE) {
                Some(next) => self.refuse_starting(next, state, true),
                None => Ok(()),
            },
            "find" => {
                for (k, word) in rest.iter().enumerate() {
                    let flag = plain_text(word).unwrap_or_default();
                    if matches!(flag.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                        if let Some(next) = rest.get(k + 1) {
                            self.refuse_starting(next, state, true)?;
                        }
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Every path `word` could name now ([`Self::concrete_paths`]), leaving out a reading that
    /// starts with `-` (an option). A word in a program's place (`program`) only counts as a
    /// path when it holds a separator: a bare name is looked up on `PATH`.
    fn word_paths(&mut self, word: &Word, state: &State, program: bool) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let templates = self.expand(word, state, false);
        // Each field of a word the shell splits is a path of its own (`A="/tmp/x $HOME/.y";
        // cp -r $A /dest`), beside the whole word.
        let fields = self.split_fields(word, &templates, state);
        for template in templates.into_iter().chain(fields) {
            if matches!(template.first(), Some(Atom::Ch('-', _))) {
                continue;
            }
            if program
                && !template
                    .iter()
                    .any(|atom| matches!(atom, Atom::Ch(c, _) if is_separator(*c)))
            {
                continue;
            }
            out.extend(self.concrete_paths(&template, state));
        }
        out
    }

    /// Refuse `word` when it resolves inside an extension's app bundle.
    fn refuse_starting(&mut self, word: &Word, state: &State, program: bool) -> Scan {
        for path in self.word_paths(word, state, program) {
            if let Some((bundle, _)) = self.in_extension_bundle(&path) {
                return Err(self.finding(&word_text(word), Some(bundle), Reason::ExtensionApp));
            }
        }
        Ok(())
    }

    /// `open`'s operands, and the app its `-a` or `-b` names.
    ///
    /// The app `-a` or `-b` names is started whatever else the command says. An operand is
    /// started only when it is an app bundle (the extension's own, or one nested in it) or a
    /// file that can run (Terminal runs it), or cannot be read: a folder opens in the Finder
    /// and any other file in the app that reads it. `-R` (reveal in the Finder), `-e` and `-t`
    /// (open in a text editor) and `-f` start no operand at all. An operand may be a `file:`
    /// URL, here or as `-u`'s value.
    fn refuse_opening(&mut self, rest: &[Word], state: &State) -> Scan {
        let mut operands: Vec<&Word> = Vec::new();
        let mut starts_no_operand = false;
        let mut i = 0;
        while let Some(word) = rest.get(i) {
            i += 1;
            let text = plain_text(word).unwrap_or_default();
            if text == "--args" {
                break;
            }
            if text.starts_with("--") {
                if matches!(
                    text.as_str(),
                    "--env" | "--stdin" | "--stdout" | "--stderr" | "--arch"
                ) {
                    i += 1;
                }
                continue;
            }
            if text.starts_with('-') && text.len() > 1 {
                if text
                    .chars()
                    .skip(1)
                    .any(|c| matches!(c, 'R' | 'e' | 't' | 'f'))
                {
                    starts_no_operand = true;
                }
                // A flag cluster: the value of its last flag, when that flag takes one, is the
                // next word (`-na Name`, `-b id`).
                let value = rest.get(i);
                match text.chars().last() {
                    Some('a') => {
                        if let Some(value) = value {
                            i += 1;
                            self.refuse_starting(value, state, false)?;
                            self.refuse_named_app(value, state, "open -a")?;
                        }
                    }
                    Some('b') => {
                        if let Some(value) = value {
                            i += 1;
                            self.refuse_identified_app(value, state, "open -b")?;
                        }
                    }
                    Some('u') => {
                        if let Some(value) = value {
                            i += 1;
                            operands.push(value);
                        }
                    }
                    Some('s') => i += 1,
                    _ => {}
                }
                continue;
            }
            operands.push(word);
        }
        if starts_no_operand {
            return Ok(());
        }
        for word in operands {
            let mut paths = self.word_paths(word, state, false);
            for text in self.readings_as_text(word, state) {
                paths.extend(
                    file_url_paths(&text).map_err(|reason| self.finding(&text, None, reason))?,
                );
            }
            for path in paths {
                if let Some((bundle, found)) = self.in_extension_bundle(&path) {
                    if is_app_bundle(&found)
                        || matches!(entry_kind(&found), Entry::Runnable | Entry::Unknown)
                    {
                        return Err(self.finding(
                            &format!("open {}", word_text(word)),
                            Some(bundle),
                            Reason::ExtensionApp,
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    /// `cp`, `mv`, `ln`, `link`, `ditto`, `rsync` and `install` (and the `g` coreutils
    /// spellings) whose source is an extension's app bundle, or a folder or a file that can run
    /// inside one, or a folder in the extensions folder that holds one. A copy keeps the
    /// person's grants, since macOS keys them to the code signature and not the path, and a
    /// link starts the bundle itself; the start rule cannot follow either, because the copy or
    /// the link does not exist yet when the command is read.
    ///
    /// The sources are every operand but the last (the destination), or every operand when
    /// there is only one (`ln -s bundle`) or a target folder is given (`-t DIR`). An option's
    /// value is read as an operand too, which can only refuse more. A file inside a bundle that
    /// cannot run (an `Info.plist`, a resource) copies as data, and a destination is never
    /// judged: copying into the folder starts nothing.
    fn refuse_copying(&mut self, verb: &str, rest: &[Word], state: &State) -> Scan {
        let gnu_target = matches!(
            verb,
            "cp" | "gcp" | "mv" | "gmv" | "ln" | "gln" | "install" | "ginstall"
        );
        let mut operands: Vec<&Word> = Vec::new();
        let mut target_folder = false;
        let mut options = true;
        for word in rest {
            if let Some(text) = plain_text(word).filter(|_| options) {
                if text == "--" {
                    options = false;
                    continue;
                }
                if let Some(long) = text.strip_prefix("--") {
                    target_folder |= gnu_target && long.starts_with("target-directory");
                    continue;
                }
                if text.starts_with('-') && text.len() > 1 {
                    target_folder |= gnu_target && text.chars().skip(1).any(|c| c == 't');
                    continue;
                }
            }
            operands.push(word);
        }
        let sources = if target_folder || operands.len() == 1 {
            &operands[..]
        } else {
            &operands[..operands.len().saturating_sub(1)]
        };
        for word in sources {
            for path in self.word_paths(word, state, false) {
                let found = match self.in_extension_bundle(&path) {
                    Some((bundle, found)) => (entry_kind(&found) != Entry::Inert).then_some(bundle),
                    None => self.bundle_beneath(&path),
                };
                if let Some(bundle) = found {
                    return Err(self.finding(
                        &format!("{verb} {}", word_text(word)),
                        Some(bundle),
                        Reason::ExtensionAppCopy,
                    ));
                }
            }
        }
        Ok(())
    }

    /// An extension's app bundle inside `path`, when `path` is a folder at or below an
    /// extensions folder (the folder itself, an extension's own folder or one of its
    /// versions), as written or once links are resolved. A folder above the extensions folder
    /// (the config folder, the home folder) is not looked into: copying it is a backup.
    fn bundle_beneath(&mut self, path: &Path) -> Option<PathBuf> {
        let lexical = lexical_normalize(path);
        if let Some(bundle) = self.bundle_beneath_spelling(&lexical) {
            return Some(bundle);
        }
        let physical = self.physical(&lexical)?;
        if physical == lexical {
            return None;
        }
        self.bundle_beneath_spelling(&physical)
    }

    fn bundle_beneath_spelling(&mut self, folder: &Path) -> Option<PathBuf> {
        if !self.guard.in_extension_roots(folder) {
            return None;
        }
        self.extension_bundles()
            .iter()
            .find(|bundle| super::starts_with_folded(&bundle.path, folder))
            .map(|bundle| bundle.path.clone())
    }

    /// An application `osascript -e` names: `application "Name"`, `app "Name"`,
    /// `application id "id"`, or JavaScript's `Application("Name")`.
    fn refuse_scripted_app(&mut self, rest: &[Word], state: &State) -> Scan {
        static NAMED: Lazy<Regex> = Lazy::new(|| {
            Regex::new(r#"(?i)\b(?:application|app)\s*(\bid\s*)?\(?\s*["']([^"']+)["']"#)
                .expect("static regex")
        });
        let mut scripts = Vec::new();
        for (k, word) in rest.iter().enumerate() {
            if plain_text(word).as_deref() == Some("-e") {
                if let Some(script) = rest.get(k + 1) {
                    scripts.extend(self.readings_as_text(script, state));
                }
            }
        }
        for script in scripts {
            for capture in NAMED.captures_iter(&script) {
                let named = capture[2].to_string();
                let shown = format!("osascript {}", capture[0].trim());
                // JavaScript's `Application("…")` takes a name or an identifier alike.
                let found = if capture.get(1).is_some() {
                    self.bundle_with_identifier(&named)
                } else if named.contains('/') {
                    self.in_extension_bundle(Path::new(&named))
                        .map(|(bundle, _)| bundle)
                } else {
                    self.bundle_named(&named)
                        .or_else(|| self.bundle_with_identifier(&named))
                };
                if let Some(bundle) = found {
                    return Err(self.finding(&shown, Some(bundle), Reason::ExtensionApp));
                }
            }
        }
        Ok(())
    }

    fn refuse_named_app(&mut self, word: &Word, state: &State, how: &str) -> Scan {
        for name in self.readings_as_text(word, state) {
            if let Some(bundle) = self.bundle_named(&name) {
                return Err(self.finding(
                    &format!("{how} {}", word_text(word)),
                    Some(bundle),
                    Reason::ExtensionApp,
                ));
            }
        }
        Ok(())
    }

    fn refuse_identified_app(&mut self, word: &Word, state: &State, how: &str) -> Scan {
        for identifier in self.readings_as_text(word, state) {
            if let Some(bundle) = self.bundle_with_identifier(&identifier) {
                return Err(self.finding(
                    &format!("{how} {}", word_text(word)),
                    Some(bundle),
                    Reason::ExtensionApp,
                ));
            }
        }
        Ok(())
    }

    /// The bundle a path is in, as written and once links are resolved, and the spelling of
    /// the path it was found under (the link's target for a link).
    fn in_extension_bundle(&mut self, path: &Path) -> Option<(PathBuf, PathBuf)> {
        let lexical = lexical_normalize(path);
        if let Some(bundle) = self.guard.extension_bundle_of(&lexical) {
            return Some((bundle, lexical));
        }
        let physical = self.physical(&lexical)?;
        let bundle = self.guard.extension_bundle_of(&physical)?;
        Some((bundle, physical))
    }

    /// Every path a word could name, as far as it can be known now: each glob expanded
    /// against the directory it is in, and nothing for a part that cannot be known yet.
    fn concrete_paths(&mut self, template: &Template, state: &State) -> Vec<PathBuf> {
        let mut readings = vec![template.clone()];
        if matches!(template.first(), Some(Atom::Ch('~', _))) {
            let expanded = tilde_at_start(template, self.env);
            if &expanded != template {
                readings.push(expanded);
            }
        }
        let mut out = Vec::new();
        for reading in readings {
            let (root, comps) = split(&reading);
            let starts: Vec<PathBuf> = match root {
                Root::Absolute(prefix) => vec![prefix],
                Root::Relative => state
                    .cwds
                    .iter()
                    .filter_map(|base| match base {
                        Base::Dir(dir) => Some(dir.clone()),
                        Base::Unknown => None,
                    })
                    .collect(),
                Root::Unknown => Vec::new(),
            };
            for start in starts {
                self.concrete_from(start, &comps, &mut out);
            }
        }
        out
    }

    fn concrete_from(&mut self, dir: PathBuf, comps: &[Template], out: &mut Vec<PathBuf>) {
        if out.len() >= MAX_GLOB_MATCHES {
            return;
        }
        let mut names = PathBuf::new();
        for (k, comp) in comps.iter().enumerate() {
            match classify(comp) {
                Kind::Literal(name) => push_component(&mut names, &name),
                Kind::Glob(tokens) => {
                    let cur = joined(dir, &names);
                    if let Listing::Names(names) = self.list(&cur) {
                        for name in names.iter() {
                            if glob::matches(&tokens, name, !self.dotglob) {
                                self.concrete_from(cur.join(name), &comps[k + 1..], out);
                            }
                        }
                    }
                    return;
                }
                // The rest of the path is not known yet; what is known so far may already be
                // inside a bundle (`…/Helper.app/**`).
                Kind::Recursive | Kind::Hole => break,
            }
        }
        out.push(joined(dir, &names));
    }

    /// The extension bundles, found on first use.
    fn extension_bundles(&mut self) -> &[ExtensionBundle] {
        if self.extension_bundles.is_none() {
            let found = discover_extension_bundles(self.guard.extension_roots());
            self.extension_bundles = Some(found);
        }
        self.extension_bundles.as_deref().unwrap_or_default()
    }

    /// The bundle `open -a` or `osascript` would start for `name`: a bundle whose file name,
    /// or whose `Info.plist` name, it is (case folded, `.app` optional).
    fn bundle_named(&mut self, name: &str) -> Option<PathBuf> {
        let name = name.trim().trim_end_matches('/').to_lowercase();
        let name = name.strip_suffix(".app").unwrap_or(&name).to_string();
        let tail = name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_string();
        if tail.is_empty() {
            return None;
        }
        self.extension_bundles()
            .iter()
            .find(|bundle| bundle.names.contains(&tail))
            .map(|bundle| bundle.path.clone())
    }

    /// The bundle whose identifier `open -b` or `osascript … id` names.
    fn bundle_with_identifier(&mut self, identifier: &str) -> Option<PathBuf> {
        let identifier = identifier.trim().to_lowercase();
        if identifier.len() < 3 || !identifier.contains('.') {
            return None;
        }
        self.extension_bundles()
            .iter()
            .find(|bundle| {
                bundle.identifiers.contains(&identifier)
                    || bundle.binary_plist.as_ref().is_some_and(|bytes| {
                        bytes
                            .windows(identifier.len())
                            .any(|window| window == identifier.as_bytes())
                    })
            })
            .map(|bundle| bundle.path.clone())
    }

    /// The real program behind wrappers (`sudo`, `env X=1`, `command`, …).
    fn program_of(&mut self, args: &[Word], state: &mut State) -> Result<(usize, String), Finding> {
        let at = self.program_at(args, state)?;
        Ok((at.index, at.name))
    }

    /// [`Self::program_of`], with what the wrappers' options said on the way.
    ///
    /// Each wrapper's options are read as its `getopt` reads them ([`wrapper_spec`]): an option
    /// that takes a value takes the next word with it (`nice -n 10`, `sudo -u root`,
    /// `env -u FOO`, `timeout -s KILL 5`) unless the value is attached (`-n10`,
    /// `--user=root`), in a cluster the first such letter ends the cluster (`sudo -Eu root`),
    /// `--` ends the options, and `timeout`'s duration is one more word before the program.
    /// Until 1.94.6 every option was read as taking no value, so the value was taken for the
    /// program and the real program went unread.
    fn program_at(&mut self, args: &[Word], state: &mut State) -> Result<ProgramAt, Finding> {
        let mut at = ProgramAt {
            index: args.len(),
            name: String::new(),
            after_unknown_option: false,
            split_strings: Vec::new(),
        };
        let mut i = 0;
        while let Some(word) = args.get(i) {
            let name = program_name(word);
            let (spec, subcommand_words) =
                match subcommand_wrapper(&name, args.get(i + 1..).unwrap_or(&[])) {
                    Some(found) => (found.1, found.0),
                    None => match wrapper_spec(&name) {
                        Some(spec) => (spec, 0),
                        None => {
                            at.index = i;
                            at.name = name;
                            return Ok(at);
                        }
                    },
                };
            at.after_unknown_option = false;
            i += 1 + subcommand_words;
            let mut operands = spec.operands;
            let mut options = true;
            while let Some(next) = args.get(i) {
                if let Some((n, value, append)) = split_assignment(next) {
                    self.assign(&n, &value, append, state)?;
                    // Whether or not an unknown option took it as its value, the program
                    // comes after it.
                    at.after_unknown_option = false;
                    i += 1;
                    continue;
                }
                // A word with an expansion in it is read by its literal start, with the rest
                // standing for a value attached to it (`--chdir=$HOME/x`, `-C"$DIR"`).
                let text = plain_text(next).unwrap_or_else(|| {
                    let lead = leading_text(next);
                    if lead.is_empty() {
                        lead
                    } else {
                        format!("{lead}{UNKNOWN}")
                    }
                });
                if options && text == "--" {
                    options = false;
                    i += 1;
                    continue;
                }
                if options && text.starts_with('-') {
                    let read = spec.read(&text);
                    at.after_unknown_option = read.unknown;
                    // `env -C DIR`, `sudo -D DIR`: the program's relative paths start there.
                    if let Some(chdir) = &read.chdir {
                        self.enter_wrapper_dirs(chdir, next, args.get(i + 1), state);
                    }
                    if let Some(split) = read.split {
                        match split {
                            Split::Attached(prefix) => {
                                self.extend_readings(
                                    &mut at.split_strings,
                                    self.readings_as_text(next, state).into_iter().filter_map(
                                        |r| r.strip_prefix(&prefix).map(str::to_string),
                                    ),
                                );
                            }
                            Split::Next => {
                                if let Some(value) = args.get(i + 1) {
                                    self.extend_readings(
                                        &mut at.split_strings,
                                        self.readings_as_text(value, state),
                                    );
                                }
                            }
                        }
                    }
                    i += 1 + usize::from(read.takes_next);
                    continue;
                }
                if operands > 0 {
                    operands -= 1;
                    at.after_unknown_option = false;
                    i += 1;
                    continue;
                }
                break;
            }
            // `watch ps eww` is also `sh -c 'ps eww'`, and `watch 'ps eww'` is only that.
            if spec.joins_rest && i < args.len() {
                self.extend_readings(
                    &mut at.split_strings,
                    self.joined_readings(&args[i..], state),
                );
            }
        }
        Ok(at)
    }

    fn enter_wrapper_dirs(
        &mut self,
        chdir: &Split,
        option: &Word,
        following: Option<&Word>,
        state: &mut State,
    ) {
        let dirs: Vec<Template> = match chdir {
            Split::Attached(prefix) => self
                .expand(option, state, false)
                .into_iter()
                .filter_map(|t| t.get(prefix.chars().count()..).map(<[Atom]>::to_vec))
                .filter(|t| !t.is_empty())
                .collect(),
            Split::Next => following
                .map(|value| self.expand(value, state, false))
                .unwrap_or_default(),
        };
        self.enter_dirs(dirs, state);
    }

    /// The refusal for `args[index]`, a word [`Self::check_word`] refused as
    /// one path (`whole`), named for what it really is.
    ///
    /// W1-50: a script handed to a shell (`bash -c 'cat ~/.aws/credentials'`,
    /// `eval '…'`, `find … -exec sh -c '…'`) is also a word of the outer
    /// command, so it was judged as a path before [`Self::program_semantics`]
    /// read it as a script, and the refusal named the whole script resolved
    /// against the working directory ("<cwd>/cat ~/.aws/credentials"). Here the
    /// script is read the way `program_semantics` reads it, and the first path
    /// it refuses, with that path's own resolution, is the one named.
    ///
    /// Only the NAME changes: every arm returns a refusal. When the script
    /// names nothing (it nests too deeply to read, or its text matched only as
    /// a whole), the whole-word refusal stands as the fail-closed fallback,
    /// without a resolution, because a script resolved as a path names no
    /// file. A word that is not a script keeps `whole` exactly.
    fn name_inside_script(
        &mut self,
        args: &[Word],
        index: usize,
        whole: Finding,
        state: &mut State,
    ) -> Finding {
        let Some(word) = args.get(index) else {
            return whole;
        };
        let handed_to_a_shell = args.iter().enumerate().take(index).any(|(k, shell)| {
            is_shell(&program_name(shell))
                && c_script(&args[k + 1..]).is_some_and(|script| std::ptr::eq(script, word))
        });
        let scripts = if handed_to_a_shell {
            self.readings_as_text(word, state)
        } else {
            // `program_of` records `env X=1` assignments; this reading is only
            // for the name, so it works on a copy.
            let mut scratch = State {
                cwds: state.cwds.clone(),
                vars: state.vars.clone(),
                depth: state.depth,
            };
            match self.program_of(args, &mut scratch) {
                Ok((program, name)) if name == "eval" && index > program => {
                    self.joined_readings(&args[program + 1..], &scratch)
                }
                _ => return whole,
            }
        };
        for script in scripts {
            if let Err(inner) = self.nested(&script, state) {
                if inner.reason != Reason::TooComplex {
                    return inner;
                }
            }
        }
        Finding {
            path: None,
            ..whole
        }
    }

    fn change_dir(&mut self, rest: &[Word], state: &mut State, is_cd: bool) -> Scan {
        let target = rest.iter().find(|w| {
            plain_text(w).is_none_or(|t| {
                // Not an option flag like `-L`: `cd -L dir`, `pushd -n dir`.
                let is_flag = t.strip_prefix('-').is_some_and(|after| {
                    !after.is_empty() && !after.chars().all(|c| c.is_ascii_digit())
                });
                !is_flag
            })
        });
        let mut new_bases = Vec::new();
        match target {
            None if is_cd => new_bases.push(match self.env.home() {
                Some(home) => Base::Dir(home.to_path_buf()),
                None => Base::Unknown,
            }),
            // `pushd` alone swaps the top two, both already in the set.
            None => {}
            Some(word) => {
                let text = plain_text(word).unwrap_or_default();
                let stack_index = text
                    .strip_prefix(['+', '-'])
                    .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
                // `cd -` and `pushd +N` return to a directory already in the
                // set, because the set only ever grows.
                if text != "-" && !stack_index {
                    let templates = self.expand(word, state, false);
                    let cdpath: Vec<String> = self
                        .env
                        .get("CDPATH")
                        .map(|c| {
                            c.split(':')
                                .filter(|s| !s.is_empty())
                                .map(String::from)
                                .collect()
                        })
                        .unwrap_or_default();
                    for template in templates {
                        for base in state.cwds.clone() {
                            new_bases.extend(self.resolve_dir(&template, &base));
                        }
                        let rendered = expand::render(&template);
                        if !rendered.starts_with('.') && !rendered.starts_with('/') {
                            for entry in &cdpath {
                                let entry = PathBuf::from(entry);
                                if entry.is_absolute() {
                                    new_bases
                                        .extend(self.resolve_dir(&template, &Base::Dir(entry)));
                                } else {
                                    // A relative CDPATH entry is relative to where `cd` runs.
                                    for base in state.cwds.clone() {
                                        let from = match base {
                                            Base::Dir(dir) => Base::Dir(dir.join(&entry)),
                                            Base::Unknown => Base::Unknown,
                                        };
                                        new_bases.extend(self.resolve_dir(&template, &from));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        for base in new_bases {
            add_cwd(state, base);
        }
        Ok(())
    }

    /// Add each folder in `templates`, from every folder the command may run in, to the set a
    /// later relative path is resolved against: the folder a wrapper moves to before it reads a path (`env -C DIR`, `sudo -D DIR`).
    fn enter_dirs(&mut self, templates: Vec<Template>, state: &mut State) {
        let mut new_bases = Vec::new();
        for template in templates {
            for base in state.cwds.clone() {
                new_bases.extend(self.resolve_dir(&template, &base));
            }
        }
        for base in new_bases {
            add_cwd(state, base);
        }
    }

    /// Judge archive members from the directories effective at their positions.
    fn archive_paths(
        &mut self,
        name: &str,
        rest: &[Word],
        state: &State,
        writes: bool,
    ) -> Result<Vec<(String, PathBuf)>, Finding> {
        let jar = name.strip_suffix(".exe").unwrap_or(name) == "jar";
        let mut current = state.clone();
        let mut candidates = Vec::new();
        let mut words = rest.iter();
        let mut options = true;
        let mut archive_file = false;
        while let Some(word) = words.next() {
            let shown = word_text(word);
            if archive_file {
                self.check_word(word, state, &shown)?;
                archive_file = false;
                continue;
            }
            if options && plain_text(word).as_deref() == Some("--") {
                options = false;
                continue;
            }
            if options {
                if let Some(option) = archiver_dir_option(word) {
                    let (word, skip) = match option {
                        DirOption::Next => match words.next() {
                            Some(value) => (value, 0),
                            None => break,
                        },
                        DirOption::Attached(skip) => (word, skip),
                    };
                    if jar {
                        current.cwds.clone_from(&state.cwds);
                    }
                    self.change_archive_dir(word, skip, state, &mut current)?;
                    continue;
                }
                if let Some(option) = archive_file_option(word, std::ptr::eq(word, &rest[0])) {
                    match option {
                        FileOption::Next => archive_file = true,
                        FileOption::Attached(skip) => {
                            for template in self.expand(word, state, false) {
                                if let Some(path) = template.get(skip..) {
                                    self.check_template(&path.to_vec(), state, &shown)?;
                                }
                            }
                        }
                    }
                    self.walk_substitutions(word, state)?;
                    continue;
                }
                if plain_text(word).is_some_and(|text| text.starts_with('-') && text.len() > 1) {
                    self.check_word(word, state, &shown)?;
                    continue;
                }
            }
            self.walk_substitutions(word, state)?;
            for template in self.expand(word, state, false) {
                self.check_template(&template, &current, &shown)?;
                if has_code_chars(&template) {
                    self.scan_code_in(&expand::render(&template), state)?;
                }
                if writes {
                    candidates.extend(
                        self.concrete_paths(&template, &current)
                            .into_iter()
                            .map(|path| (shown.clone(), path)),
                    );
                }
            }
            if jar {
                current.cwds.clone_from(&state.cwds);
            }
        }
        Ok(candidates)
    }

    fn change_archive_dir(
        &mut self,
        word: &Word,
        skip: usize,
        shell: &State,
        current: &mut State,
    ) -> Scan {
        let shown = word_text(word);
        self.walk_substitutions(word, shell)?;
        let mut next = State::new(&[]);
        next.cwds.clear();
        for template in self.expand(word, shell, false) {
            let Some(dir) = template.get(skip..).filter(|dir| !dir.is_empty()) else {
                continue;
            };
            let dir = dir.to_vec();
            self.check_template(&dir, current, &shown)?;
            for base in &current.cwds {
                for resolved in self.resolve_dir(&dir, base) {
                    add_cwd(&mut next, resolved);
                }
            }
        }
        if next.cwds.is_empty() {
            next.cwds.push(Base::Unknown);
        }
        current.cwds = next.cwds;
        Ok(())
    }

    /// Where `cd TEMPLATE` from `base` may land.
    fn resolve_dir(&mut self, template: &Template, base: &Base) -> Vec<Base> {
        let (root, comps) = split(template);
        let start = match root {
            Root::Unknown => return vec![Base::Unknown],
            Root::Absolute(prefix) => prefix,
            Root::Relative => match base {
                Base::Dir(dir) => dir.clone(),
                Base::Unknown => return vec![Base::Unknown],
            },
        };
        let mut dirs = vec![start];
        // The names every one of `dirs` still gets.
        let mut names = PathBuf::new();
        for comp in &comps {
            let mut next = Vec::new();
            match classify(comp) {
                Kind::Literal(name) => {
                    push_component(&mut names, &name);
                    continue;
                }
                Kind::Glob(tokens) => {
                    let below = std::mem::take(&mut names);
                    for dir in dirs {
                        let dir = joined(dir, &below);
                        match self.list(&dir) {
                            Listing::Names(names) => {
                                for name in names.iter() {
                                    if glob::matches(&tokens, name, !self.dotglob) {
                                        next.push(dir.join(name));
                                    }
                                }
                            }
                            Listing::Unavailable => {}
                            Listing::Unverifiable => return vec![Base::Unknown],
                        }
                    }
                }
                Kind::Recursive | Kind::Hole => return vec![Base::Unknown],
            }
            if next.len() > MAX_CWDS {
                return vec![Base::Unknown];
            }
            dirs = next;
        }
        dirs.into_iter()
            .map(|dir| Base::Dir(lexical_normalize(&joined(dir, &names))))
            .collect()
    }

    fn for_loop(&mut self, words: &[Word], state: &mut State) -> Scan {
        let Some(name) = words
            .first()
            .and_then(plain_text)
            .filter(|n| is_identifier(n))
        else {
            return Ok(());
        };
        let mut values = Vec::new();
        if words.get(1).and_then(plain_text).as_deref() == Some("in") {
            for word in &words[2..] {
                // Each list item is a path the body may use: judge it here,
                // globs expanded, whatever the body later does with `$f`.
                self.check_word(word, state, &word_text(word))?;
                values.extend(self.expand(word, state, false));
            }
        } else {
            values.push(vec![Atom::Unknown]);
        }
        for value in values {
            self.push_var(state, &name, value);
        }
        Ok(())
    }

    fn assign(&mut self, name: &str, value: &Word, append: bool, state: &mut State) -> Scan {
        // Setting GLOBIGNORE turns on bash's dotglob as a side effect.
        if name == "GLOBIGNORE" {
            self.dotglob = true;
        }
        let shown = format!("{name}={}", word_text(value));
        // The value is judged as a path with its unquoted characters globbing, which no shell
        // does to an assignment but which can only refuse more; it is stored as the text the
        // shell stores, so its use decides whether it globs (`F=tok*; cd ~/.x; cat "$F"` reads
        // the one name `tok*`).
        for template in &self.expand(value, state, true) {
            self.check_template(template, state, &shown)?;
        }
        if append {
            self.push_var(state, name, vec![Atom::Unknown]);
        }
        for template in self.expand_as(value, state, true, Globbing::Stored) {
            self.push_var(state, name, template);
        }
        Ok(())
    }

    /// `find … -name PATTERN` finds files by a name the command never spells
    /// out as a path. Refuse a pattern that could name a protected file.
    fn find_names(&mut self, rest: &[Word], state: &State) -> Scan {
        let mut i = 0;
        while i < rest.len() {
            let flag = plain_text(&rest[i]).unwrap_or_default();
            if matches!(
                flag.as_str(),
                "-name" | "-iname" | "-path" | "-ipath" | "-wholename" | "-iwholename"
            ) {
                if let Some(value) = rest.get(i + 1) {
                    let shown = format!("{flag} {}", word_text(value));
                    for template in self.expand(value, state, false) {
                        let pattern = expand::literal(&expand::render(&template));
                        let (_, comps) = split(&pattern);
                        self.eval_unknown_root(&comps, &shown)?;
                    }
                }
                i += 2;
            } else {
                i += 1;
            }
        }
        Ok(())
    }

    // ---- words ------------------------------------------------------------

    fn expand(&self, word: &Word, state: &State, assignment: bool) -> Vec<Template> {
        self.expand_as(word, state, assignment, Globbing::AtUse)
    }

    fn expand_as(
        &self,
        word: &Word,
        state: &State,
        assignment: bool,
        globbing: Globbing,
    ) -> Vec<Template> {
        let pwd: Vec<Template> = state
            .cwds
            .iter()
            .map(|b| match b {
                Base::Dir(d) => expand::literal(&d.to_string_lossy()),
                Base::Unknown => vec![Atom::Unknown],
            })
            .collect();
        let ctx = ExpandCtx {
            env: self.env,
            vars: &state.vars,
            pwd: &pwd,
        };
        match expand::expand_word(word, &ctx, assignment, globbing) {
            Ok(templates) => templates,
            Err(_) => {
                self.leave_unread(&word_text(word));
                Vec::new()
            }
        }
    }

    /// Refuse the scan for a word it could not read in full ([`Self::under_grammars`]).
    fn leave_unread(&self, shown: &str) {
        self.unread
            .borrow_mut()
            .get_or_insert_with(|| self.finding(shown, None, Reason::TooComplex));
    }

    fn push_var(&self, state: &mut State, name: &str, value: Template) {
        let entry = state.vars.entry(name.to_string()).or_default();
        if expand::push_distinct(entry, value).is_err() {
            self.leave_unread(&format!("${name}"));
        }
    }

    /// Walk every command substitution in `pieces` as the command it is, in a `${X:-…}` or
    /// `${X:+…}` default too: `cat $(echo ~/.aws/credentials)`, `KEY=$(security …)`,
    /// `x=${Y:-$(ps eww)}`.
    fn walk_substitutions(&mut self, pieces: &[Piece], state: &State) -> Scan {
        for piece in pieces {
            match piece {
                Piece::Subst { source, .. } => {
                    let mut nested = State {
                        cwds: state.cwds.clone(),
                        vars: state.vars.clone(),
                        depth: state.depth + 1,
                    };
                    self.walk(source, &mut nested)?;
                }
                Piece::Param {
                    op: lex::ParamOp::OrDefault(default) | lex::ParamOp::IfSet(default),
                    ..
                } => self.walk_substitutions(default, state)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn check_word(&mut self, word: &Word, state: &State, shown: &str) -> Scan {
        // Substitutions are commands in their own right: `cat $(echo ~/.aws/credentials)`.
        self.walk_substitutions(word, state)?;
        let templates = self.expand(word, state, false);
        // Each field of a word the shell splits reaches the program as an argument of its own:
        // `A="$HOME/.aws/credentials /dev/null"; cat $A` reads the credentials.
        let fields = self.split_fields(word, &templates, state);
        let readings = templates
            .iter()
            .map(|template| (template, true))
            .chain(fields.iter().map(|field| (field, false)));
        for (template, whole) in readings {
            if template.is_empty() {
                continue;
            }
            let option = matches!(template.first(), Some(Atom::Ch('-', _)));
            self.check_reading(template, state, shown)?;
            // A field is part of a whole reading, whose code has been read already. An option's
            // code is not read: only its value is a path.
            if whole && !option && has_code_chars(template) {
                if let Err(code) = self.scan_code_in(&expand::render(template), state) {
                    return Err(self.name_split_field(&fields, state, shown, code));
                }
            }
        }
        Ok(())
    }

    /// Judge one reading of a word as the path a program receives: an option's value after
    /// `=` (`--config=~/.aws/credentials`, its `~` expanded as the program may), any other
    /// reading whole. An option with no `=` names no path.
    fn check_reading(&mut self, template: &Template, state: &State, shown: &str) -> Scan {
        if !matches!(template.first(), Some(Atom::Ch('-', _))) {
            return self.check_template(template, state, shown);
        }
        match template
            .iter()
            .position(|a| *a == Atom::Ch('=', true) || *a == Atom::Ch('=', false))
        {
            Some(eq) => {
                let value = tilde_at_start(&template[eq + 1..], self.env);
                self.check_template(&value, state, shown)
            }
            None => Ok(()),
        }
    }

    /// The refusal for a word whose whole reading [`Self::scan_code_in`] refused (`code`),
    /// named for the field of it the program receives.
    ///
    /// The code reading takes path-shaped literals out of the text, and a literal stops at a
    /// backslash. For a split word whose value holds one, such as every Windows home folder
    /// (`C:\Users\…`), it found only the tail after the last backslash and resolved it against
    /// the working folder: `A="$HOME/.aws/credentials /dev/null"; cat $A` was refused as
    /// `<cwd>/home/.aws/credentials`, a file the command never reads. In POSIX `sh` a backslash
    /// a parameter expansion produces is a plain character, so the program receives
    /// `<HOME>/.aws/credentials`, which is what [`Self::split_fields`] gives. The fields are
    /// judged after the whole readings, so the code reading refused first and its name stood.
    ///
    /// Only the NAME changes, as in [`Self::name_inside_script`]: this runs only once the word
    /// is refused, it returns a refusal on every arm, and the checks that decide whether the
    /// word is refused run in the order they always did. Each field is judged as
    /// [`Self::check_word`] judges it, and the first refused for a reason other than
    /// [`Reason::TooComplex`] is named; with none, the code reading's refusal stands.
    fn name_split_field(
        &mut self,
        fields: &[Template],
        state: &State,
        shown: &str,
        code: Finding,
    ) -> Finding {
        for field in fields {
            if let Err(finding) = self.check_reading(field, state, shown) {
                if finding.reason != Reason::TooComplex {
                    return finding;
                }
            }
        }
        code
    }

    /// The fields the shell may cut the readings of `word` into before a program sees them
    /// (OP-P0-03, third review round). For a word the shell splits ([`WordShape`]: a variable
    /// or a substitution outside double quotes, `"$@"`, an expansion the guard does not
    /// emulate), each of `templates` is cut where an expansion put a blank or a value of `IFS`
    /// the guard knows ([`split_template`], [`separators_for`]), and every field that is not
    /// already one of `templates` is returned, unknown parts kept as holes, up to
    /// [`MAX_FIELDS`] of them. Each is a path to the program, so [`Self::check_word`] and
    /// [`Self::word_paths`] judge it as one, beside the whole reading, which is judged as
    /// `main` judges it. Nothing when the word does not split.
    fn split_fields(&self, word: &Word, templates: &[Template], state: &State) -> Vec<Template> {
        let mut fields: Vec<Template> = Vec::new();
        if !WordShape::of(word).splits {
            return fields;
        }
        let separators = separators_for(word, &self.field_separators(state));
        for template in templates {
            for set in &separators {
                for field in split_template(template, set) {
                    if templates.iter().any(|whole| whole.as_slice() == field)
                        || fields.iter().any(|seen| seen.as_slice() == field)
                    {
                        continue;
                    }
                    if fields.len() >= MAX_FIELDS {
                        return fields;
                    }
                    fields.push(field.to_vec());
                }
            }
        }
        fields
    }

    fn extend_readings(&self, out: &mut Vec<String>, readings: impl IntoIterator<Item = String>) {
        for reading in readings {
            if expand::push_distinct(out, reading.clone()).is_err() {
                self.leave_unread(&reading);
                return;
            }
        }
    }

    fn joined_readings(&self, words: &[Word], state: &State) -> Vec<String> {
        let mut out = vec![String::new()];
        for word in words {
            let readings: Vec<String> = self
                .expand(word, state, false)
                .iter()
                .map(|t| expand::render(t))
                .collect();
            let mut next = Vec::new();
            for prefix in &out {
                for reading in &readings {
                    let mut joined = prefix.clone();
                    if !joined.is_empty() {
                        joined.push(' ');
                    }
                    joined.push_str(reading);
                    if expand::push_distinct(&mut next, joined).is_err() {
                        self.leave_unread(&word_text(word));
                        return Vec::new();
                    }
                }
            }
            out = next;
        }
        out
    }

    fn readings_as_text(&self, word: &Word, state: &State) -> Vec<String> {
        self.expand(word, state, false)
            .iter()
            .map(|t| expand::render(t))
            .collect()
    }

    /// Path-looking literals in code, and the strings code hands to a shell.
    fn scan_code_in(&mut self, text: &str, state: &State) -> Scan {
        // `subprocess.run(["biorouterd", "browser-key", ...])` names the helper as list items.
        self.helper.note(text);
        static CODE_PATH: Lazy<Regex> = Lazy::new(|| {
            Regex::new(r"[A-Za-z0-9._\-~$+@%:{}*?\[\]]*/[A-Za-z0-9._\-~$+@%:{}*?\[\]/]*")
                .expect("static regex")
        });
        static SHELL_OUT_DQ: Lazy<Regex> = Lazy::new(|| {
            Regex::new(
                r#"(?:do\s+shell\s+script|\b(?:system|popen|shell_exec|passthru|execSync|spawnSync|check_output|check_call|getoutput|getstatusoutput|Popen|subprocess\.run|subprocess\.call)\s*\(\s*[rbuf]?)\s*"((?:[^"\\]|\\.)*)""#,
            )
            .expect("static regex")
        });
        static SHELL_OUT_SQ: Lazy<Regex> = Lazy::new(|| {
            Regex::new(
                r#"\b(?:system|popen|shell_exec|passthru|execSync|spawnSync|check_output|check_call|getoutput|getstatusoutput|Popen|subprocess\.run|subprocess\.call)\s*\(\s*[rbuf]?'((?:[^'\\]|\\.)*)'"#,
            )
            .expect("static regex")
        });

        let was_strict = std::mem::replace(&mut self.strict, false);
        let result = (|| -> Scan {
            for (n, m) in CODE_PATH.find_iter(text).enumerate() {
                if n >= MAX_CODE_LITERALS {
                    break;
                }
                let literal = m.as_str().trim_end_matches(['.', ':']);
                // A URL names no local file, except a `file:` URL, which
                // `check_template` decodes.
                if literal.len() < 2 || (literal.contains("://") && !is_file_url(literal)) {
                    continue;
                }
                let word = lex_single_word(literal, self.windows_lexing);
                for template in self.expand(&word, state, false) {
                    self.check_template(&template, state, literal)?;
                }
            }
            // Where `\` separates a path, code names a file with it too
            // (`open(r"C:\Users\me\.aws\credentials")`). The Windows reading is the
            // pass a Windows host runs, and the one no other host runs, so a unix
            // host's answer is unchanged. Each path is judged in its `/` spelling,
            // which lexes alike under both readings.
            if self.windows_lexing {
                let runs = BACKSLASH_RUN
                    .find_iter(text)
                    .map(|m| m.as_str())
                    .filter(|run| run.contains('\\'))
                    .take(MAX_CODE_LITERALS);
                for run in runs {
                    let literal = run.trim_end_matches(['.', ':']);
                    for reading in backslash_code_path_readings(literal) {
                        let word = lex_single_word(&reading, self.windows_lexing);
                        for template in self.expand(&word, state, false) {
                            self.check_template(&template, state, literal)?;
                        }
                    }
                }
            }
            Ok(())
        })();
        self.strict = was_strict;
        result?;

        // Ruby, Perl and shell backquotes run their body in a shell.
        static BACKQUOTED: Lazy<Regex> =
            Lazy::new(|| Regex::new(r"`([^`\n]+)`").expect("static regex"));

        if state.depth < MAX_NESTING {
            let mut scripts: Vec<String> = Vec::new();
            for caps in SHELL_OUT_DQ.captures_iter(text).take(64) {
                scripts.push(unescape_code_string(&caps[1]));
            }
            for caps in SHELL_OUT_SQ.captures_iter(text).take(64) {
                scripts.push(unescape_code_string(&caps[1]));
            }
            for caps in BACKQUOTED.captures_iter(text).take(64) {
                scripts.push(caps[1].to_string());
            }
            // This walk ignores the shell's quoting, so the desktop rule stays quiet in it
            // (`git commit -m 'Document `scrot`'` runs nothing); the token walk and the code
            // rule read what really runs (wave 1e).
            let quiet = std::mem::replace(&mut self.desktop_quiet, true);
            let walked = scripts.iter().try_for_each(|script| {
                let mut nested = State {
                    cwds: state.cwds.clone(),
                    vars: state.vars.clone(),
                    depth: state.depth + 1,
                };
                self.walk(script, &mut nested)
            });
            self.desktop_quiet = quiet;
            walked?;
        }
        Ok(())
    }

    /// The quoted strings in a here-document body that is not data (#546).
    ///
    /// Code read from stdin (`python3 - <<'EOF'` with `open('.env')`) names a
    /// file by a string with no `/` in it, which [`Self::scan_code_in`] does
    /// not look for and the shell reading of the body sees as one word with
    /// parentheses. Each single- or double-quoted string on one line is judged
    /// as one path, taken literally (no glob, no expansion), the way a code
    /// literal is: refused when it names a protected file, never refused for
    /// being unverifiable. A data body skips this, because writing a file that
    /// mentions `.env` reads nothing.
    fn scan_code_strings(&mut self, text: &str, state: &State) -> Scan {
        static STRING: Lazy<Regex> = Lazy::new(|| {
            Regex::new(r#"'([^'\\\n]*(?:\\.[^'\\\n]*)*)'|"([^"\\\n]*(?:\\.[^"\\\n]*)*)""#)
                .expect("static regex")
        });
        let was_strict = std::mem::replace(&mut self.strict, false);
        let result = (|| -> Scan {
            for caps in STRING.captures_iter(text).take(MAX_CODE_LITERALS) {
                let raw = caps
                    .get(1)
                    .or_else(|| caps.get(2))
                    .map_or("", |m| m.as_str());
                let unescaped = unescape_code_string(raw);
                let literal = unescaped.trim();
                if literal.len() < 2
                    || literal.contains(['\n', UNKNOWN])
                    || (literal.contains("://") && !is_file_url(literal))
                {
                    continue;
                }
                let template: Template = literal.chars().map(|c| Atom::Ch(c, false)).collect();
                self.check_template(&template, state, literal)?;
            }
            Ok(())
        })();
        self.strict = was_strict;
        result
    }

    // ---- judging one path -------------------------------------------------

    fn check_template(&mut self, template: &Template, state: &State, shown: &str) -> Scan {
        let mut readings = vec![template.clone()];
        // A `file:` URL is also the paths it names, globbed and decoded the way the
        // tool that takes it reads it (B3 defect 7), and then judged like any other
        // path, its links resolved.
        readings.extend(
            file_url_templates(template).map_err(|reason| self.finding(shown, None, reason))?,
        );
        // A `~` that no shell expanded (a value, an option, a code string) may
        // still be expanded by the program that receives it.
        for k in 0..readings.len() {
            if matches!(readings[k].first(), Some(Atom::Ch('~', _))) {
                let expanded = tilde_at_start(&readings[k], self.env);
                if expanded != readings[k] {
                    readings.push(expanded);
                }
            }
        }
        for reading in readings {
            let (root, comps) = split(&reading);
            match root {
                Root::Unknown => self.eval_unknown_root(&comps, shown)?,
                Root::Absolute(prefix) => self.eval_path(prefix, &comps, shown)?,
                Root::Relative => {
                    for base in &state.cwds {
                        match base {
                            Base::Dir(dir) => self.eval_path(dir.clone(), &comps, shown)?,
                            Base::Unknown => {
                                let mut with_hole = vec![vec![Atom::Unknown]];
                                with_hole.extend(comps.iter().cloned());
                                self.eval_unknown_root(&with_hole, shown)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn eval_path(&mut self, dir: PathBuf, comps: &[Template], shown: &str) -> Scan {
        // The whole path with glob characters and holes taken literally: this
        // alone catches `/Users/*/.aws/credentials`, `~/.ssh/*.pem` and
        // `$X/.aws/credentials`, whatever the directory holds.
        let literal = literalize(&dir, comps);
        if self.guard.is_denied(&lexical_normalize(&literal)) {
            return Err(self.finding(shown, Some(literal), Reason::Pattern));
        }
        self.eval_from(dir, comps, shown)
    }

    fn eval_from(&mut self, dir: PathBuf, comps: &[Template], shown: &str) -> Scan {
        let mut names = PathBuf::new();
        for (k, comp) in comps.iter().enumerate() {
            let rest = &comps[k + 1..];
            match classify(comp) {
                Kind::Literal(name) => push_component(&mut names, &name),
                Kind::Glob(tokens) => {
                    return self.eval_glob(joined(dir, &names), &tokens, rest, shown)
                }
                // `**` only recurses when a `/` follows it; at the end it is `*`.
                Kind::Recursive if rest.is_empty() => {
                    return self.eval_glob(joined(dir, &names), &[Tok::Star], &[], shown)
                }
                Kind::Recursive => return self.eval_recursive(joined(dir, &names), rest, shown),
                Kind::Hole => return self.eval_hole(joined(dir, &names), &comps[k..], shown),
            }
        }
        let cur = joined(dir, &names);
        match self.denied_resolved(&cur) {
            Verdict::Clear => Ok(()),
            Verdict::Denied => Err(self.finding(shown, Some(cur), Reason::Pattern)),
            Verdict::Unverifiable => Err(self.finding(shown, Some(cur), Reason::TooComplex)),
        }
    }

    fn eval_glob(&mut self, dir: PathBuf, tokens: &[Tok], rest: &[Template], shown: &str) -> Scan {
        match self.list(&dir) {
            Listing::Names(names) => {
                let mut matched = 0usize;
                for name in names.iter() {
                    if !glob::matches(tokens, name, !self.dotglob) {
                        continue;
                    }
                    matched += 1;
                    if matched > MAX_GLOB_MATCHES {
                        return self.unexpandable(&dir, rest, shown);
                    }
                    self.eval_from(dir.join(name), rest, shown)?;
                }
                Ok(())
            }
            Listing::Unavailable => Ok(()),
            Listing::Unverifiable => self.unexpandable(&dir, rest, shown),
        }
    }

    /// `**`: zero or more directories, found by a bounded walk that follows
    /// zsh's rules (no dot-directories unless asked, no symlinked directories).
    fn eval_recursive(&mut self, dir: PathBuf, rest: &[Template], shown: &str) -> Scan {
        self.eval_from(dir.clone(), rest, shown)?;
        let dot_ok = self.dotglob
            || rest
                .first()
                .is_some_and(|c| matches!(c.first(), Some(Atom::Ch('.', _))));
        let mut queue = VecDeque::from([(dir.clone(), 0usize)]);
        let (mut dirs_seen, mut entries_seen) = (0usize, 0usize);
        let mut truncated = false;
        while let Some((current, depth)) = queue.pop_front() {
            let Ok(entries) = std::fs::read_dir(&current) else {
                continue;
            };
            dirs_seen += 1;
            let mut names = Vec::new();
            for entry in entries.flatten() {
                entries_seen += 1;
                if entries_seen > MAX_WALK_ENTRIES || dirs_seen > MAX_WALK_DIRS {
                    return self.unexpandable(&dir, rest, shown);
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
                if is_dir && (dot_ok || !name.starts_with('.')) {
                    if depth + 1 < MAX_WALK_DEPTH {
                        queue.push_back((current.join(&name), depth + 1));
                    } else {
                        truncated = true;
                    }
                }
                names.push(name);
            }
            self.listings
                .insert(current.clone(), Listing::Names(Arc::new(names)));
            if current != dir {
                self.eval_from(current, rest, shown)?;
            }
        }
        if truncated {
            return self.unexpandable(&dir, rest, shown);
        }
        Ok(())
    }

    /// A component holds a value nobody can know yet.
    fn eval_hole(&mut self, dir: PathBuf, comps: &[Template], shown: &str) -> Scan {
        if self.holds_secret(&dir) {
            return Err(self.finding(shown, Some(dir), Reason::UnresolvedInSecretDirectory));
        }
        self.tails(comps, shown)
    }

    /// A glob that could not be expanded: the operator's rule — refuse when the
    /// directory it would expand in holds a protected file — plus the check on
    /// whatever follows it.
    fn unexpandable(&mut self, dir: &Path, rest: &[Template], shown: &str) -> Scan {
        if self.holds_secret(dir) {
            return Err(self.finding(
                shown,
                Some(dir.to_path_buf()),
                Reason::UnresolvedInSecretDirectory,
            ));
        }
        self.tails(rest, shown)
    }

    /// A path whose beginning is unknown.
    fn eval_unknown_root(&mut self, comps: &[Template], shown: &str) -> Scan {
        let literal = literalize(Path::new(""), comps);
        if self.guard.is_denied(&lexical_normalize(&literal)) {
            return Err(self.finding(shown, Some(literal), Reason::Pattern));
        }
        self.tails(comps, shown)
    }

    /// Could the known end of `comps` be the end of a protected path?
    ///
    /// Judged against the built-in floor only. A project's `.biorouterignore`
    /// is also used for build output (`target/`, `*.log`), and treating those
    /// as "could be" matches would refuse `find . -name target`; a project rule
    /// still refuses a *literal* suffix it names, through `is_denied` below.
    fn tails(&mut self, comps: &[Template], shown: &str) -> Scan {
        // (tokens, whether the shell's leading-dot rule applies to them)
        let mut suffix: Vec<(Vec<Tok>, bool)> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let mut all_literal = true;
        for comp in comps.iter().rev() {
            match classify(comp) {
                Kind::Literal(name) => {
                    if name.is_empty() || name == "." {
                        continue;
                    }
                    let chars: Vec<(char, bool)> = name.chars().map(|c| (c, false)).collect();
                    suffix.push((glob::parse(&chars), true));
                    names.push(name);
                }
                Kind::Glob(tokens) => {
                    suffix.push((tokens, !self.dotglob));
                    all_literal = false;
                }
                Kind::Recursive => break,
                Kind::Hole => {
                    // `$(…).pem`: the known end of a component with a hole. The
                    // hole may start with a dot, so no leading-dot rule.
                    let mut after: Vec<(char, bool)> = comp
                        .iter()
                        .rev()
                        .take_while(|a| !matches!(a, Atom::Unknown))
                        .filter_map(|a| match a {
                            Atom::Ch(c, g) => Some((*c, *g)),
                            Atom::Unknown => None,
                        })
                        .collect();
                    after.reverse();
                    if !after.is_empty() {
                        let mut tokens = vec![Tok::Star];
                        tokens.extend(glob::parse(&after));
                        suffix.push((tokens, false));
                        all_literal = false;
                    }
                    break;
                }
            }
        }
        if suffix.is_empty() {
            return Ok(());
        }
        suffix.reverse();
        names.reverse();
        if all_literal {
            let relative: PathBuf = names.iter().collect();
            if self.guard.is_denied(&relative) {
                return Err(self.finding(shown, Some(relative), Reason::PatternTail));
            }
        }
        if self.reading_data {
            // A guess about where an unknown value lands, in text this
            // command does not run (#546, `Self::read_data_body`).
            return Ok(());
        }
        // A known final name that is a conventional `.env` template (issue #522)
        // cannot end a floor path: the only floor pattern whose last component
        // reaches it is `**/.env.*`, and the template exceptions reopen exactly
        // that name, in any case. Asked of the guard as well, so a
        // `.biorouterignore` that denies the template again still goes on to the
        // comparison below.
        if let Some(name) = suffix.last().and_then(|(tokens, _)| literal_of(tokens)) {
            if is_env_template_name(&name) && !self.guard.is_denied(Path::new(&name)) {
                return Ok(());
            }
        }
        // The declared set's store globs count as floor here too: they are
        // statements about this machine, like the compiled table.
        let declared: Vec<Vec<Vec<Tok>>> = self
            .guard
            .declared()
            .store_globs()
            .filter(|glob| !super::DEFAULT_SECRET_PATTERNS.contains(glob))
            .map(pattern_components)
            .collect();
        for pattern in floor_components().iter().chain(&declared) {
            // Align the two right-anchored: the candidate's known tail against
            // the deny pattern's last components. Whichever is shorter is the
            // overlap that must match end-to-end.
            let (m, k) = (pattern.len(), suffix.len());
            let overlap = m.min(k);
            let suffix_tail = &suffix[k - overlap..];
            let pattern_tail = &pattern[m - overlap..];
            let matches_end =
                suffix_tail
                    .iter()
                    .zip(pattern_tail)
                    .all(|((candidate, dot_rule), denied)| {
                        component_could_match(candidate, *dot_rule, denied)
                    });
            if matches_end && !only_the_folder_wildcard_lines_up(k, pattern) {
                return Err(self.finding(shown, None, Reason::PatternTail));
            }
        }
        Ok(())
    }

    // ---- the filesystem ---------------------------------------------------

    /// Denied lexically, or once symlinks are resolved; or, for a certain path
    /// whose links the budget no longer covers, unverifiable.
    fn denied_resolved(&mut self, path: &Path) -> Verdict {
        let lexical = lexical_normalize(path);
        if self.guard.is_denied(&lexical) {
            return Verdict::Denied;
        }
        if self.reading_data && names_nothing(path) {
            // A word of a data body (#546) that names nothing on disk. Asked
            // of the path as written, through the same lookup `open` makes,
            // so a link anywhere on the way, a case-insensitive match or a
            // spelling Windows shortens all find the file and are resolved
            // below like any other path. Only "not found" skips; any other
            // answer is resolved, and fails closed past the budget.
            return Verdict::Clear;
        }
        let Some(physical) = self.physical(path) else {
            // Out of budget with a link, an unusual name or an unknown folder
            // still to resolve. A certain path fails closed (SG-30: 700 benign
            // links and then one to `.netrc` used to read the password); a
            // path-looking string pulled out of code keeps the lexical
            // verdict, as it does for every other budget.
            return if self.strict {
                Verdict::Unverifiable
            } else {
                Verdict::Clear
            };
        };
        if physical != lexical && self.guard.is_denied(&physical) {
            Verdict::Denied
        } else {
            Verdict::Clear
        }
    }

    /// Where `path` really is, or `None` when that would take a symlink
    /// resolution the budget no longer has.
    ///
    /// Inside the budget this is [`canonical_prefix`], exactly as it always
    /// was, and each answer also records where the word's folder really is
    /// (free, unless the word is itself a link). Past the budget a path is
    /// composed from a folder recorded that way, one `lstat` per component and
    /// no resolution at all, which is exact unless something on the way needs
    /// one: a link, or a name the disk could spell differently
    /// ([`is_stable_name`]), because `realpath` is what turns `credentialſ` or
    /// `CREDEN~1` into `credentials` on a case-insensitive or short-name
    /// filesystem. Those, and a path under no folder seen before, answer
    /// `None`.
    fn physical(&mut self, path: &Path) -> Option<PathBuf> {
        if self.canonicalize_left > 0 {
            self.canonicalize_left -= 1;
            let physical = canonical_prefix(path);
            self.remember_folder(path, &physical);
            return Some(physical);
        }
        self.composed(path)
    }

    /// Record where `path`'s folder really is, given where `path` really is.
    /// Only for a path that is not itself a link: a link's resolution names
    /// its target's folder, not its own.
    fn remember_folder(&mut self, path: &Path, physical: &Path) {
        let (Some(_), Some(parent), Some(folder)) =
            (path.file_name(), path.parent(), physical.parent())
        else {
            return;
        };
        if parent.as_os_str().is_empty() || self.resolved_dirs.contains_key(parent) || is_link(path)
        {
            return;
        }
        self.resolved_dirs
            .insert(parent.to_path_buf(), folder.to_path_buf());
    }

    /// `path` from the nearest folder already resolved, past the budget. See
    /// [`Self::physical`].
    ///
    /// That folder is found by comparing paths and the walk goes down from it, so a
    /// path of any depth is read in time that follows its length.
    fn composed(&self, path: &Path) -> Option<PathBuf> {
        let parent = path.parent()?;
        let (known, real) = self.resolved_dirs.get_key_value(parent).or_else(|| {
            self.resolved_dirs
                .iter()
                .filter(|(folder, _)| parent.starts_with(folder))
                .max_by_key(|(folder, _)| folder.components().count())
        })?;
        let names = path.strip_prefix(known).ok()?;
        if !names.iter().all(is_stable_name) {
            return None;
        }
        let mut below = known.clone();
        for name in names {
            below.push(name);
            match std::fs::symlink_metadata(&below) {
                Ok(named) if named.file_type().is_symlink() => return None,
                // Nothing is below a folder that is not there. One that only keeps its
                // answer back may still hold a link.
                Err(error) if error.kind() != std::io::ErrorKind::PermissionDenied => break,
                _ => {}
            }
        }
        Some(joined(real.clone(), names))
    }

    /// Does `dir` directly hold a protected file, or sit under a directory
    /// the user's own `.biorouterignore` protects?
    fn holds_secret(&mut self, dir: &Path) -> bool {
        let dir = lexical_normalize(dir);
        if let Some(known) = self.secret_dirs.get(&dir) {
            return *known;
        }
        if self.guard.is_denied(&dir) {
            self.secret_dirs.insert(dir, true);
            return true;
        }
        let verdict = match self.list(&dir) {
            Listing::Names(names) => names.iter().any(|n| self.guard.is_denied(&dir.join(n))),
            Listing::Unavailable => false,
            // Not cached: it depends on the budget and on `strict`, and a later
            // strict question must not inherit a lenient answer.
            Listing::Unverifiable => return self.strict,
        };
        self.secret_dirs.insert(dir, verdict);
        verdict
    }

    fn list(&mut self, dir: &Path) -> Listing {
        if let Some(listing) = self.listings.get(dir) {
            return listing.clone();
        }
        if self.listings_left == 0 {
            return if self.strict {
                Listing::Unverifiable
            } else {
                Listing::Unavailable
            };
        }
        self.listings_left -= 1;
        let listing = match std::fs::read_dir(dir) {
            Ok(entries) => {
                let mut names = Vec::new();
                let mut too_large = false;
                for entry in entries.flatten() {
                    if names.len() >= MAX_LISTING_ENTRIES {
                        too_large = true;
                        break;
                    }
                    names.push(entry.file_name().to_string_lossy().into_owned());
                }
                if too_large {
                    Listing::Unverifiable
                } else {
                    Listing::Names(Arc::new(names))
                }
            }
            Err(_) => Listing::Unavailable,
        };
        self.listings.insert(dir.to_path_buf(), listing.clone());
        listing
    }

    fn finding(&self, shown: &str, path: Option<PathBuf>, reason: Reason) -> Finding {
        Finding {
            shown: shorten(shown),
            path,
            reason,
            heredoc: None,
        }
    }
}

// ---- helpers ---------------------------------------------------------------

/// A zsh glob qualifier that turns on dot-file matching (`*(D)`, `*(.D)`).
fn dot_qualifier(text: &str) -> bool {
    static DOT_QUALIFIER: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"\([^()|]*D[^()|]*\)").expect("static regex"));
    DOT_QUALIFIER.is_match(text)
}

/// Whether `path` certainly names nothing: `lstat` answers "not found". A
/// relative path is never asked, because the process does not run where the
/// command does.
fn names_nothing(path: &Path) -> bool {
    path.is_absolute()
        && matches!(
            std::fs::symlink_metadata(path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound
        )
}

/// #546: the here-documents of a top-level command whose bodies are data, as
/// `(index of the redirect token, byte span of the body)`.
///
/// A body is data only when the shell will hand it, unexpanded, to a program
/// that writes it to a file and runs nothing, and when nothing else in the
/// same input can run that file. So every simple command in the input has
/// to be exactly `cat > FILE <<'DELIM'` (see [`data_write`]), joined only by
/// newlines, `;`, `&&`, `||` or `&`, or a read-only look at the files those
/// commands write (see [`inspection`]). One command of any other shape, a
/// pipe or a subshell, and no body in the input is data: `cat > x.sh <<'EOF'
/// … EOF` followed by `bash x.sh` keeps today's reading, as does any receiver
/// the guard cannot classify (`sh`, `python3 -`, `xargs`, `while read`,
/// `at`, `docker exec -i`).
///
/// A look (`ls -l a.html`, `wc -c a.html`, `test -s a.html`) has to name
/// only files a write in the same input writes, spelled the same way, and
/// the input then has to be joined only by newlines, `;`, `&&` or `||`. It
/// reads no file a write did not just write and runs nothing, so it cannot
/// run a body. Its words are still judged by the ordinary walk, so a written
/// name that is a link into a secret store is still refused.
///
/// Only a scan's top-level command is classified. A command nested anywhere
/// (`bash -c`, `eval`, a substitution, another body) may have its output
/// captured or run, so its bodies stay scripts.
fn data_heredocs(tokens: &[Token]) -> Vec<(usize, Range<usize>)> {
    let mut found = Vec::new();
    // The files the writes write, by a spelling no shell expands.
    let mut written: HashSet<String> = HashSet::new();
    // The files each look names.
    let mut looked_at: Vec<String> = Vec::new();
    let mut looks = false;
    let mut background = false;
    let mut start = 0;
    let mut classify = |command: &[Token], offset: usize| -> bool {
        if let Some(write) = data_write(command, offset) {
            found.push((write.redirect, write.body));
            written.extend(write.target);
            return true;
        }
        match inspection(command) {
            Some(files) => {
                looks = true;
                looked_at.extend(files);
                true
            }
            None => false,
        }
    };
    for (index, token) in tokens.iter().enumerate() {
        let Token::Op(op) = token else {
            continue;
        };
        if !matches!(*op, "\n" | ";" | "&&" | "||" | "&") {
            return Vec::new();
        }
        background |= *op == "&";
        if index > start && !classify(&tokens[start..index], start) {
            return Vec::new();
        }
        start = index + 1;
    }
    if tokens.len() > start && !classify(&tokens[start..], start) {
        return Vec::new();
    }
    if looks && (background || !looked_at.iter().all(|file| written.contains(file))) {
        return Vec::new();
    }
    found
}

/// What [`data_write`] found in one `cat > FILE <<'DELIM'`.
struct DataWrite {
    /// The index of the here-document redirect in the whole token list.
    redirect: usize,
    /// The body's byte span in the lexed input.
    body: Range<usize>,
    /// The file written, when no shell could expand its spelling
    /// ([`inert_name`]); only such a file can be named by an [`inspection`].
    target: Option<String>,
}

/// One simple command that is exactly bare `cat`, one output redirection to
/// a literal file (`>`, `>>` or `>|`) and one here-document whose delimiter is
/// quoted, read the same way by every POSIX shell, and ended by its line.
/// `offset` is the index of `command[0]` in the whole token list.
fn data_write(command: &[Token], offset: usize) -> Option<DataWrite> {
    let mut program = false;
    let mut output = None;
    let mut heredoc = None;
    let mut awaiting_target = false;
    for (index, token) in command.iter().enumerate() {
        match token {
            Token::Word(word) if awaiting_target => {
                let literal =
                    !word.is_empty() && word.iter().all(|piece| matches!(piece, Piece::Lit { .. }));
                if !literal || output.is_some() {
                    return None;
                }
                output = Some(inert_name(word));
                awaiting_target = false;
            }
            Token::Word(word) => {
                if bare_program(word) != Some("cat") || program {
                    return None;
                }
                program = true;
            }
            Token::Redirect {
                op,
                heredoc: Some(found),
                ..
            } if op == "<<" || op == "<<-" => {
                let plain_text =
                    found.delimiter_quoted && !found.delimiter_unsupported && found.terminated;
                let span = found.body_span.clone().filter(|_| plain_text)?;
                if heredoc.is_some() || awaiting_target {
                    return None;
                }
                heredoc = Some((offset + index, span));
            }
            Token::Redirect { op, .. } if matches!(op.as_str(), ">" | ">>" | ">|") => {
                if awaiting_target {
                    return None;
                }
                awaiting_target = true;
            }
            _ => return None,
        }
    }
    if awaiting_target || !program {
        return None;
    }
    let target = output?;
    let (redirect, body) = heredoc?;
    Some(DataWrite {
        redirect,
        body,
        target,
    })
}

/// A read-only look at files, from a closed list: `ls`, `wc`, `stat` or
/// `file` with flags that take no value, or `test` and `[ … ]` with `-s`,
/// `-f`, `-e` or `-r`, each naming at least one file by a spelling no shell
/// expands ([`inert_name`]). The files it names, or `None` for any other
/// command: an interpreter, `source`, `eval`, `head`, `cat` reading, a
/// redirect, a variable, a substitution or a glob.
///
/// Each flag set leaves out every flag that takes a value or reads names
/// from a file (`file -f`, `wc --files0-from`, `stat -f FORMAT`), so every
/// word that is not a flag is a file the command looks at.
fn inspection(command: &[Token]) -> Option<Vec<String>> {
    let mut words = Vec::with_capacity(command.len());
    for token in command {
        let Token::Word(word) = token else {
            return None;
        };
        words.push(word);
    }
    let (program, args) = words.split_first()?;
    let flag =
        |word: &Word, set: &[&str]| literal_text(word).is_some_and(|t| set.contains(&t.as_str()));
    const TEST_FLAGS: &[&str] = &["-s", "-f", "-e", "-r"];
    let letters = match bare_program(program)? {
        "test" => {
            return match args {
                [test, file] if flag(test, TEST_FLAGS) => Some(vec![inert_name(file)?]),
                _ => None,
            };
        }
        "[" => {
            return match args {
                [test, file, close] if flag(test, TEST_FLAGS) && flag(close, &["]"]) => {
                    Some(vec![inert_name(file)?])
                }
                _ => None,
            };
        }
        "ls" => "1AadFhlns",
        "wc" => "clmw",
        "stat" => "L",
        "file" => "bhiL",
        _ => return None,
    };
    let mut files = Vec::new();
    for arg in args {
        let text = literal_text(arg)?;
        match text.strip_prefix('-') {
            Some(cluster) => {
                if cluster.is_empty() || !cluster.chars().all(|c| letters.contains(c)) {
                    return None;
                }
            }
            None => files.push(inert_name(arg)?),
        }
    }
    (!files.is_empty()).then_some(files)
}

/// The program name of a word that is one unquoted literal (`cat`, not
/// `\cat` or `'cat'`, which skip an alias or a function of that name).
fn bare_program(word: &Word) -> Option<&str> {
    match word.as_slice() {
        [Piece::Lit {
            text,
            quoted: false,
        }] => Some(text.as_str()),
        _ => None,
    }
}

/// A word made only of literal text, with the quotes taken out.
fn literal_text(word: &Word) -> Option<String> {
    let mut text = String::new();
    for piece in word {
        let Piece::Lit { text: part, .. } = piece else {
            return None;
        };
        text.push_str(part);
    }
    Some(text)
}

/// A file name every shell reads as written: literal text in which each
/// unquoted part holds only letters, digits and `._/+,@%:-`, so no glob,
/// brace, `~` or `=` expansion can change it, and which is not empty and
/// does not start with `-`. Two such words name the same file exactly when
/// their texts are equal and they run from the same folder.
fn inert_name(word: &Word) -> Option<String> {
    let mut text = String::new();
    for piece in word {
        let Piece::Lit { text: part, quoted } = piece else {
            return None;
        };
        let plain = |c: char| c.is_ascii_alphanumeric() || "._/+,@%:-".contains(c);
        if !quoted && !part.chars().all(plain) {
            return None;
        }
        text.push_str(part);
    }
    (!text.is_empty() && !text.starts_with('-')).then_some(text)
}

/// `text` with each span's characters turned to spaces, newlines kept, so
/// nothing in a span can join text on either side of it into a new word.
fn blank_spans<'t, 'r>(
    text: &'t str,
    spans: impl Iterator<Item = &'r Range<usize>>,
) -> Cow<'t, str> {
    let mut spans: Vec<&Range<usize>> = spans.collect();
    if spans.is_empty() {
        return Cow::Borrowed(text);
    }
    spans.sort_by_key(|span| span.start);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for span in spans {
        let (start, end) = (span.start.max(at), span.end.min(text.len()));
        // A span always comes from lexing `text` itself, so both slices exist;
        // if one did not, the span would stay visible, which only adds
        // refusals.
        let (Some(before), Some(inside)) = (text.get(at..start), text.get(start..end)) else {
            continue;
        };
        out.push_str(before);
        out.extend(inside.chars().map(|c| if c == '\n' { '\n' } else { ' ' }));
        at = end;
    }
    out.push_str(text.get(at..).unwrap_or_default());
    Cow::Owned(out)
}

fn add_cwd(state: &mut State, base: Base) {
    if state.cwds.contains(&base) {
        return;
    }
    if state.cwds.len() >= MAX_CWDS {
        if !state.cwds.contains(&Base::Unknown) {
            state.cwds.push(Base::Unknown);
        }
        return;
    }
    state.cwds.push(base);
}

/// Where [`Resolver::program_at`] found the program, and what the wrappers before it said.
struct ProgramAt {
    index: usize,
    name: String,
    /// The word right before the program is an option the wrapper's table does not know. It
    /// may take a value, in which case the word read as the program is that value and the real
    /// program is the word after it ([`Resolver::refuse_extension_app`] reads that one too).
    after_unknown_option: bool,
    /// The command lines `env -S` / `--split-string` hands over: `env` splits each one into a
    /// program and its arguments, so each is scanned as a script of its own.
    split_strings: Vec<String>,
}

/// How a wrapper's options read, as its `getopt` (GNU and BSD together) reads them.
struct WrapperSpec {
    /// Short options that take a value.
    short_value: &'static str,
    /// Short options that take none.
    short_flag: &'static str,
    /// Long options (without `--`) that take a value.
    long_value: &'static [&'static str],
    /// Long options that take none, or only an attached one (`--preserve-env=LIST`).
    long_flag: &'static [&'static str],
    /// The option whose value is a command line the wrapper splits (`env -S`).
    split: Option<(char, &'static str)>,
    /// Words after the options and before the program (`timeout`'s duration).
    operands: usize,
    /// The wrapper joins the program and its arguments into one command line and hands it to
    /// `sh -c` (`watch`), so the words after its options are also scanned as a script.
    joins_rest: bool,
    /// The option, short and long, whose value is the folder the program runs in (`env -C`,
    /// `sudo -D`, `unshare --wd`): a relative path is then resolved from there too.
    chdir: (Option<char>, &'static str),
    /// Options written with one dash and a whole word (`arch -arm64`, `xcrun -sdk NAME`),
    /// each with whether it takes the next word as its value. Any other one-dash word is a
    /// flag that takes none.
    dash_words: Option<&'static [(&'static str, bool)]>,
}

/// What one option word told [`Resolver::program_at`].
struct OptionRead {
    /// The option's value is the next word.
    takes_next: bool,
    /// The word holds an option the table does not know.
    unknown: bool,
    /// The word is the split-string option, with its value attached or in the next word.
    split: Option<Split>,
    /// The word is the change-folder option, with its value attached or in the next word.
    chdir: Option<Split>,
}

enum Split {
    /// The value is the word's text after this prefix (`-S'cmd'`, `--split-string=cmd`).
    Attached(String),
    /// The value is the next word.
    Next,
}

impl WrapperSpec {
    /// Read one word that starts with `-`.
    fn read(&self, text: &str) -> OptionRead {
        let mut read = OptionRead {
            takes_next: false,
            unknown: false,
            split: None,
            chdir: None,
        };
        if let Some(words) = self.dash_words {
            if !text.starts_with("--") {
                read.takes_next = words.iter().any(|(word, value)| *word == text && *value);
                return read;
            }
        }
        if let Some(long) = text.strip_prefix("--") {
            let (written, attached) = match long.split_once('=') {
                Some((written, _)) => (written, true),
                None => (long, false),
            };
            // getopt_long takes the full name or an unambiguous prefix of it.
            let all = || self.long_value.iter().chain(self.long_flag.iter()).copied();
            let full: Option<&'static str> = all().find(|name| *name == written).or_else(|| {
                let mut prefixed =
                    all().filter(|name| !written.is_empty() && name.starts_with(written));
                match (prefixed.next(), prefixed.next()) {
                    (Some(name), None) => Some(name),
                    _ => None,
                }
            });
            let Some(full) = full else {
                read.unknown = true;
                return read;
            };
            if self.chdir.1 == full {
                if attached {
                    read.chdir = Some(Split::Attached(format!("--{written}=")));
                } else if self.long_value.contains(&full) {
                    read.chdir = Some(Split::Next);
                }
            }
            if self.long_value.contains(&full) {
                read.takes_next = !attached;
                if self.split.is_some_and(|(_, split)| split == full) {
                    read.split = Some(if attached {
                        Split::Attached(format!("--{written}="))
                    } else {
                        Split::Next
                    });
                }
            }
            return read;
        }
        let cluster = text.get(1..).unwrap_or_default();
        // `nice -10`, the old spelling of `-n 10`; and a lone `-` (`env -`).
        if cluster.chars().all(|c| c.is_ascii_digit()) {
            return read;
        }
        for (at, c) in cluster.char_indices() {
            let rest = cluster.get(at + c.len_utf8()..).unwrap_or_default();
            let prefix = || {
                text.get(..1 + at + c.len_utf8())
                    .unwrap_or_default()
                    .to_string()
            };
            if self.chdir.0 == Some(c) {
                if !rest.is_empty() {
                    read.chdir = Some(Split::Attached(prefix()));
                    // A flag whose only value is attached (`nsenter -w/path`) ends here too.
                    return read;
                }
                if self.short_value.contains(c) {
                    read.chdir = Some(Split::Next);
                }
            }
            if self.short_value.contains(c) {
                read.takes_next = rest.is_empty();
                if self.split.is_some_and(|(short, _)| short == c) {
                    read.split = Some(if rest.is_empty() {
                        Split::Next
                    } else {
                        Split::Attached(prefix())
                    });
                }
                return read;
            }
            if !self.short_flag.contains(c) {
                read.unknown = true;
            }
        }
        read
    }
}

// The long options of the wrappers below, GNU and BSD together.
const TIME_LONG_FLAG: &[&str] = &[
    "append",
    "portability",
    "quiet",
    "verbose",
    "help",
    "version",
];
const SUDO_LONG_VALUE: &[&str] = &[
    "auth-type",
    "chdir",
    "chroot",
    "close-from",
    "command-timeout",
    "group",
    "host",
    "login-class",
    "other-user",
    "prompt",
    "role",
    "type",
    "user",
];
const SUDO_LONG_FLAG: &[&str] = &[
    "askpass",
    "background",
    "bell",
    "edit",
    "help",
    "list",
    "login",
    "no-update",
    "non-interactive",
    "preserve-env",
    "preserve-groups",
    "remove-timestamp",
    "reset-timestamp",
    "set-home",
    "shell",
    "stdin",
    "validate",
    "version",
];
const ENV_LONG_FLAG: &[&str] = &[
    "block-signal",
    "debug",
    "default-signal",
    "help",
    "ignore-environment",
    "ignore-signal",
    "list-signal-handling",
    "null",
    "version",
];
const TIMEOUT_LONG_FLAG: &[&str] = &[
    "foreground",
    "preserve-status",
    "verbose",
    "help",
    "version",
];
const HELP: &[&str] = &["help", "version"];
const SETSID_LONG_FLAG: &[&str] = &["ctty", "fork", "wait", "help", "version"];
const FLOCK_LONG_FLAG: &[&str] = &[
    "shared",
    "exclusive",
    "unlock",
    "nonblock",
    "nb",
    "close",
    "no-fork",
    "verbose",
    "help",
    "version",
];
const CHRT_LONG_FLAG: &[&str] = &[
    "all-tasks",
    "batch",
    "deadline",
    "ext",
    "fifo",
    "idle",
    "max",
    "other",
    "pid",
    "reset-on-fork",
    "rr",
    "verbose",
    "help",
    "version",
];
const UNSHARE_LONG_VALUE: &[&str] = &[
    "setuid",
    "setgid",
    "root",
    "wd",
    "load-interp",
    "propagation",
    "setgroups",
    "map-user",
    "map-group",
    "map-users",
    "map-groups",
    "monotonic",
    "boottime",
];
const UNSHARE_LONG_FLAG: &[&str] = &[
    "mount",
    "uts",
    "ipc",
    "net",
    "pid",
    "user",
    "cgroup",
    "time",
    "fork",
    "map-root-user",
    "map-current-user",
    "map-auto",
    "mount-proc",
    "mount-binfmt",
    "keep-caps",
    "kill-child",
    "help",
    "version",
];
const SYSTEMD_RUN_LONG_VALUE: &[&str] = &[
    "unit",
    "property",
    "setenv",
    "description",
    "slice",
    "machine",
    "host",
    "uid",
    "gid",
    "nice",
    "working-directory",
    "service-type",
    "on-active",
    "on-boot",
    "on-startup",
    "on-unit-active",
    "on-unit-inactive",
    "on-calendar",
    "on-clock-change",
    "on-timezone-change",
    "timer-property",
    "path-property",
    "socket-property",
    "expand-environment",
];
const SYSTEMD_RUN_LONG_FLAG: &[&str] = &[
    "user",
    "system",
    "scope",
    "pty",
    "pipe",
    "quiet",
    "collect",
    "shell",
    "wait",
    "remain-after-exit",
    "send-sighup",
    "no-block",
    "no-ask-password",
    "same-dir",
    "slice-inherit",
    "help",
    "version",
];
const NSENTER_LONG_VALUE: &[&str] = &["target", "setuid", "setgid", "wdns"];
const NSENTER_LONG_FLAG: &[&str] = &[
    "root",
    "wd",
    "mount",
    "uts",
    "ipc",
    "net",
    "pid",
    "user",
    "cgroup",
    "time",
    "all",
    "no-fork",
    "follow-context",
    "preserve-credentials",
    "env",
    "help",
    "version",
];
const SCRIPT_LONG_VALUE: &[&str] = &[
    "command",
    "echo",
    "log-in",
    "log-out",
    "log-io",
    "log-timing",
    "logging-format",
    "output-limit",
];
const SCRIPT_LONG_FLAG: &[&str] = &[
    "append", "return", "flush", "force", "quiet", "timing", "help", "version",
];
const WATCH_LONG_VALUE: &[&str] = &["interval", "equexit", "shotsdir"];
const WATCH_LONG_FLAG: &[&str] = &[
    "differences",
    "chgexit",
    "errexit",
    "beep",
    "color",
    "no-color",
    "no-title",
    "no-wrap",
    "exec",
    "precise",
    "no-rerun",
    "help",
    "version",
];

/// A wrapper whose options read only as these four lists say.
const fn wrapper_of(
    short_value: &'static str,
    short_flag: &'static str,
    long_value: &'static [&'static str],
    long_flag: &'static [&'static str],
) -> WrapperSpec {
    WrapperSpec {
        short_value,
        short_flag,
        long_value,
        long_flag,
        split: None,
        operands: 0,
        joins_rest: false,
        chdir: (None, ""),
        dash_words: None,
    }
}

const FLOCK_WRAPPER: WrapperSpec = WrapperSpec {
    split: Some(('c', "command")),
    operands: 1,
    ..wrapper_of(
        "cwE",
        "sxeunoFhV",
        &["command", "timeout", "conflict-exit-code"],
        FLOCK_LONG_FLAG,
    )
};

/// The wrappers [`Resolver::program_at`] looks through, and how their options read. A name
/// not here is the program.
fn wrapper_spec(name: &str) -> Option<WrapperSpec> {
    use wrapper_of as spec;
    Some(match name {
        "builtin" | "nohup" | "noglob" => spec("", "", &[], HELP),
        // Multiplexers: the next word is the applet that runs (`busybox ps eww`).
        "busybox" | "toybox" => spec("", "", &[], HELP),
        // util-linux's `setsid [-cfw] PROGRAM`.
        "setsid" => spec("", "cfwhV", &[], SETSID_LONG_FLAG),
        // `flock [options] FILE COMMAND` and `flock [options] FILE -c 'COMMAND'`.
        "flock" => FLOCK_WRAPPER,
        // `ionice [-c CLASS] [-n LEVEL] [-t] COMMAND`.
        "ionice" => spec(
            "cnpPu",
            "thV",
            &["class", "classdata", "pid", "pgid", "uid"],
            HELP,
        ),
        // `chrt [options] PRIORITY COMMAND`.
        "chrt" => WrapperSpec {
            operands: 1,
            ..spec(
                "TPD",
                "abdefimoprRvhV",
                &["sched-runtime", "sched-period", "sched-deadline"],
                CHRT_LONG_FLAG,
            )
        },
        // `taskset [options] MASK COMMAND`; its `-c` reads MASK as a list, not a command.
        "taskset" => WrapperSpec {
            operands: 1,
            ..spec(
                "",
                "acphV",
                &[],
                &["all-tasks", "cpu-list", "pid", "help", "version"],
            )
        },
        "unshare" => WrapperSpec {
            chdir: (Some('w'), "wd"),
            ..spec(
                "SGRwl",
                "muinpUCTfrcah",
                UNSHARE_LONG_VALUE,
                UNSHARE_LONG_FLAG,
            )
        },
        "systemd-run" => WrapperSpec {
            chdir: (None, "working-directory"),
            ..spec(
                "upEMH",
                "tPqGSrdh",
                SYSTEMD_RUN_LONG_VALUE,
                SYSTEMD_RUN_LONG_FLAG,
            )
        },
        // `nsenter`'s namespace options take a file only when it is attached (`-m/path`), and
        // so does `-w`/`--wd`, the folder.
        "nsenter" => WrapperSpec {
            chdir: (Some('w'), "wd"),
            ..spec(
                "tSG",
                "rwmuinpUCTaFZehV",
                NSENTER_LONG_VALUE,
                NSENTER_LONG_FLAG,
            )
        },
        // util-linux `script [options] [FILE]` runs `-c`'s command line; BSD and macOS
        // `script [-adeFkqr] [-t TIME] [FILE [COMMAND …]]` run the words after FILE.
        "script" => WrapperSpec {
            split: Some(('c', "command")),
            operands: 1,
            ..spec(
                "cEIOBTmot",
                "adeFfkqrphV",
                SCRIPT_LONG_VALUE,
                SCRIPT_LONG_FLAG,
            )
        },
        // `watch [options] COMMAND…` joins the words and runs them with `sh -c`.
        "watch" => WrapperSpec {
            joins_rest: true,
            ..spec("nqs", "dgebcCtwxprhv", WATCH_LONG_VALUE, WATCH_LONG_FLAG)
        },
        "command" => spec("", "pvV", &[], &[]),
        // bash's `exec [-cl] [-a name]`.
        "exec" => spec("a", "cl", &[], &[]),
        // `/usr/bin/time`; the `time` keyword is read in `simple_command`.
        "time" => spec("fo", "ahlpqvV", &["format", "output"], TIME_LONG_FLAG),
        "nice" => spec("n", "", &["adjustment"], HELP),
        "sudo" => WrapperSpec {
            chdir: (Some('D'), "chdir"),
            ..spec(
                "aCcDgpRrTtUu",
                "ABbEeHhiKklNnPSsVv",
                SUDO_LONG_VALUE,
                SUDO_LONG_FLAG,
            )
        },
        "doas" => spec("aCu", "Lns", &[], &[]),
        // `env -S STRING` splits STRING into the program and its arguments.
        "env" => WrapperSpec {
            split: Some(('S', "split-string")),
            chdir: (Some('C'), "chdir"),
            ..spec(
                "CLPSUu",
                "0iv",
                &["chdir", "split-string", "unset"],
                ENV_LONG_FLAG,
            )
        },
        _ => return other_wrapper_spec(name),
    })
}

/// [`wrapper_spec`] for the runners the second review round of OP-P0-03a added.
fn other_wrapper_spec(name: &str) -> Option<WrapperSpec> {
    use wrapper_of as spec;
    Some(match name {
        "caffeinate" => spec("tw", "dimsu", &[], &[]),
        "stdbuf" => spec("eio", "", &["error", "input", "output"], HELP),
        // `timeout [options] DURATION COMMAND`.
        "timeout" => WrapperSpec {
            operands: 1,
            ..spec("ks", "v", &["kill-after", "signal"], TIMEOUT_LONG_FLAG)
        },
        "unbuffer" => spec("", "p", &[], &[]),
        // macOS `arch [-ARCH | -arch ARCH]… [-e VAR=VALUE] [-d VAR] [-c] PROGRAM`.
        "arch" => WrapperSpec {
            dash_words: Some(&[("-arch", true), ("-e", true), ("-d", true)]),
            ..spec("", "", &[], &[])
        },
        // `xcrun [-sdk NAME] [-toolchain NAME] [-l] [-r] TOOL …` runs the tool.
        "xcrun" => WrapperSpec {
            dash_words: Some(&[("-sdk", true), ("-toolchain", true)]),
            ..spec("", "", &["sdk", "toolchain"], XCRUN_LONG_FLAG)
        },
        // `sandbox-exec [-f FILE | -n NAME | -p TEXT] [-D KEY=VALUE]… COMMAND`.
        "sandbox-exec" => spec("fnpD", "", &[], &[]),
        "pkexec" => spec(
            "",
            "",
            &["user"],
            &["disable-internal-agent", "keep-cwd", "help", "version"],
        ),
        // `chroot [options] NEWROOT [COMMAND …]`.
        "chroot" => WrapperSpec {
            operands: 1,
            ..spec(
                "",
                "",
                &["userspec", "groups"],
                &["skip-chdir", "help", "version"],
            )
        },
        "strace" => spec("abeIoOpPsSuUXE", "cCdDfFhiknqrtTvVwxyYzZ", &[], &[]),
        // Every option of `firejail` is a long one with its value attached.
        "firejail" => spec("", "", &[], &[]),
        "proxychains" | "proxychains4" => spec("f", "q", &[], &[]),
        "torsocks" => spec(
            "uapP",
            "dqi",
            &["user", "pass", "address", "port"],
            &["isolate", "debug", "quiet", "shell", "help", "version"],
        ),
        "fakeroot" => spec(
            "lisb",
            "uhv",
            &["lib", "faked"],
            &["unknown-is-real", "help", "version"],
        ),
        // `screen [-dmS NAME] COMMAND …` starts the command in a new window.
        "screen" => spec("cehpsStTX", "aAdDfilLmOqQrRUvx", &[], &[]),
        // `parallel [options] COMMAND ::: ARGS` runs the command with each argument appended.
        "parallel" => spec(
            "jSadEINnLls",
            "kquvX0",
            PARALLEL_LONG_VALUE,
            PARALLEL_LONG_FLAG,
        ),
        // `uvx [options] TOOL …` runs a Python package's command (`uvx keyring get …`).
        "uvx" => spec("pw", "nqvV", UV_LONG_VALUE, UV_LONG_FLAG),
        _ => return None,
    })
}

/// A program that runs another only after a subcommand (`launchctl asuser UID COMMAND`,
/// `pipx run APP`, `uv run COMMAND`, `uv tool run TOOL`), how many words the subcommand takes,
/// and how the options after it read.
fn subcommand_wrapper(name: &str, after: &[Word]) -> Option<(usize, WrapperSpec)> {
    let word = |k: usize| after.get(k).and_then(plain_text);
    use wrapper_of as plain;
    match (name, word(0).as_deref()) {
        ("launchctl", Some("asuser" | "bsexec")) => Some((
            1,
            WrapperSpec {
                operands: 1,
                ..plain("", "", &[], &[])
            },
        )),
        ("pipx", Some("run")) => Some((
            1,
            plain(
                "",
                "qv",
                &["spec", "python", "pip-args", "index-url"],
                &["no-cache", "pypackages", "verbose", "quiet", "help"],
            ),
        )),
        ("uv", Some("run")) => Some((1, plain("pw", "nqvV", UV_LONG_VALUE, UV_LONG_FLAG))),
        ("uv", Some("tool")) if word(1).as_deref() == Some("run") => {
            Some((2, plain("pw", "nqvV", UV_LONG_VALUE, UV_LONG_FLAG)))
        }
        _ => None,
    }
}

const XCRUN_LONG_FLAG: &[&str] = &[
    "log",
    "find",
    "run",
    "no-cache",
    "kill-cache",
    "verbose",
    "show-sdk-path",
    "show-sdk-version",
    "show-sdk-build-version",
    "show-sdk-platform-path",
    "show-sdk-platform-version",
    "help",
    "version",
];
const PARALLEL_LONG_VALUE: &[&str] = &[
    "jobs",
    "sshlogin",
    "arg-file",
    "delimiter",
    "colsep",
    "max-args",
    "max-lines",
    "joblog",
    "results",
    "timeout",
    "tmpdir",
    "workdir",
    "env",
];
const PARALLEL_LONG_FLAG: &[&str] = &[
    "keep-order",
    "quiet",
    "ungroup",
    "verbose",
    "xargs",
    "null",
    "dry-run",
    "pipe",
    "tag",
    "help",
    "version",
];
const UV_LONG_VALUE: &[&str] = &[
    "from",
    "with",
    "with-editable",
    "with-requirements",
    "python",
    "index",
    "default-index",
    "index-url",
    "extra-index-url",
    "find-links",
    "directory",
    "project",
    "package",
    "env-file",
    "group",
    "extra",
    "config-file",
    "cache-dir",
];
const UV_LONG_FLAG: &[&str] = &[
    "isolated",
    "no-project",
    "no-cache",
    "quiet",
    "verbose",
    "offline",
    "frozen",
    "locked",
    "help",
    "version",
];

/// The program a runner such as `xargs` or `arch` starts: its first word after its options,
/// the options in `with_value` taking the next word as their value.
fn program_after_options<'w>(rest: &'w [Word], with_value: &[&str]) -> Option<&'w Word> {
    program_index_after_options(rest, with_value).and_then(|i| rest.get(i))
}

/// [`program_after_options`], as the program's index in `rest`.
fn program_index_after_options(rest: &[Word], with_value: &[&str]) -> Option<usize> {
    let mut i = 0;
    while let Some(word) = rest.get(i) {
        let text = plain_text(word).unwrap_or_default();
        if text == "--" {
            return (i + 1 < rest.len()).then_some(i + 1);
        }
        if text.starts_with('-') && text.len() > 1 {
            i += if with_value.contains(&text.as_str()) {
                2
            } else {
                1
            };
            continue;
        }
        return Some(i);
    }
    None
}

/// The options of `xargs` that take the next word as their value.
const XARGS_WITH_VALUE: &[&str] = &[
    "-n", "-L", "-I", "-P", "-s", "-d", "-E", "-a", "-R", "-S", "-J",
];

/// The options of `runuser` that take the next word as their value.
const RUNUSER_WITH_VALUE: &[&str] = &[
    "-u",
    "--user",
    "-g",
    "--group",
    "-G",
    "--supp-group",
    "-s",
    "--shell",
    "-w",
    "--whitelist-environment",
];

/// How deep [`Resolver::refuse_reading`] follows runners and program words read through a
/// variable or a glob.
const MAX_RUNNER_DEPTH: u8 = 6;

/// The programs a glob in a program word is matched against ([`Resolver::program_lines`]):
/// every program the secret readers' rules name, the recursive readers, the runners and
/// wrappers, and the shells. A glob that could name none of them is read as no program here.
const KNOWN_PROGRAMS: &[&str] = &[
    // Readers.
    "ps",
    "security",
    "secret-tool",
    "lssecret",
    "kwallet-query",
    "kwalletcli",
    "kwalletcli_getpin",
    "qdbus",
    "qdbus-qt5",
    "qdbus6",
    "dbus-send",
    "gdbus",
    "busctl",
    "keyring",
    "python",
    "python3",
    "py",
    "pypy3",
    // Recursive readers.
    "grep",
    "egrep",
    "fgrep",
    "ggrep",
    "rg",
    "rga",
    "ag",
    "ack",
    "ack-grep",
    "ugrep",
    "ug",
    "sift",
    "pt",
    "find",
    "gfind",
    "bfind",
    "fd",
    "fdfind",
    "cp",
    "gcp",
    "ditto",
    "rsync",
    "scp",
    "tar",
    "gtar",
    "bsdtar",
    "jar",
    "zip",
    "7z",
    "7za",
    "7zz",
    "7zr",
    "pax",
    "xar",
    "hdiutil",
    "rclone",
    // Runners and wrappers.
    "xargs",
    "gxargs",
    "gdb",
    "lldb",
    "runuser",
    "su",
    "env",
    "sudo",
    "doas",
    "nice",
    "nohup",
    "timeout",
    "setsid",
    "flock",
    "ionice",
    "chrt",
    "taskset",
    "unshare",
    "systemd-run",
    "nsenter",
    "script",
    "watch",
    "busybox",
    "toybox",
    "command",
    "exec",
    "time",
    "stdbuf",
    "caffeinate",
    "unbuffer",
    "arch",
    "xcrun",
    "sandbox-exec",
    "pkexec",
    "chroot",
    "strace",
    "firejail",
    "proxychains",
    "proxychains4",
    "torsocks",
    "fakeroot",
    "screen",
    "parallel",
    "uvx",
    // Shells.
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "mksh",
    "ash",
    "yash",
    "fish",
    "csh",
    "tcsh",
    "rbash",
];

/// [`KNOWN_PROGRAMS`] and the programs the desktop rule names ([`desktop::known_programs`]).
fn known_programs() -> impl Iterator<Item = &'static str> {
    KNOWN_PROGRAMS
        .iter()
        .copied()
        .chain(desktop::known_programs())
}

/// The last component of a path as written, `/` and `\` both separating.
fn basename(text: &str) -> &str {
    text.rsplit(['/', '\\']).next().unwrap_or_default()
}

fn has_glob_char(text: &str) -> bool {
    text.contains(['*', '?', '['])
}

/// Whether `text` is `--NAME` or `--NAME=…`, or an abbreviation of `NAME` of two or more
/// characters ([`is_long_prefix`]).
fn is_long_option(text: &str, name: &str) -> bool {
    text.strip_prefix("--").is_some_and(|long| {
        let written = long.split_once('=').map_or(long, |(written, _)| written);
        is_long_prefix(written, name, 2)
    })
}

/// The string `xargs` replaces in its command with each input item, when it runs in that
/// mode (`-I STR`, `-ISTR`, `-i`, `--replace[=STR]`, BSD's `-J STR`), from the words before
/// the command.
fn xargs_replace_string(options: &[String]) -> Option<String> {
    let mut k = 0;
    while let Some(text) = options.get(k) {
        k += 1;
        if text == "-I" || text == "-J" {
            return Some(options.get(k).cloned().unwrap_or_else(|| "{}".to_string()));
        }
        if let Some(value) = text.strip_prefix("-I").or_else(|| text.strip_prefix("-J")) {
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
        if text == "-i" {
            return Some("{}".to_string());
        }
        if let Some(value) = text.strip_prefix("-i") {
            if !value.starts_with('-') && !value.is_empty() {
                return Some(value.to_string());
            }
        }
        if is_long_option(text, "replace") {
            return Some(
                text.split_once('=')
                    .map_or("{}".to_string(), |(_, value)| value.to_string()),
            );
        }
    }
    None
}

/// The commands `find -exec`, `-execdir`, `-ok` and `-okdir` run, `{}` standing for a value
/// that cannot be known ([`Resolver::runner_children`]).
fn find_children(rest: &[Word], texts: &[String]) -> Vec<Vec<Word>> {
    let mut children = Vec::new();
    for (k, text) in texts.iter().enumerate() {
        if !matches!(text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
            continue;
        }
        let after = &rest[k + 1..];
        let end = after
            .iter()
            .position(|w| matches!(plain_text(w).as_deref(), Some(";" | "+")))
            .unwrap_or(after.len());
        let child: Vec<Word> = after[..end]
            .iter()
            .map(|word| {
                if plain_text(word).is_some_and(|t| t.contains("{}")) {
                    vec![Piece::Unknown]
                } else {
                    word.clone()
                }
            })
            .collect();
        if !child.is_empty() {
            children.push(child);
        }
    }
    children
}

/// The commands `fd -x`, `-X`, `--exec` and `--exec-batch` run, its placeholders standing for
/// a value that cannot be known, or one such value at the end when it has none.
fn fd_children(rest: &[Word], texts: &[String]) -> Vec<Vec<Word>> {
    let mut children = Vec::new();
    for (k, text) in texts.iter().enumerate() {
        if !is_fd_exec(text) {
            continue;
        }
        let after = &rest[k + 1..];
        let end = after
            .iter()
            .position(|w| plain_text(w).as_deref() == Some(";"))
            .unwrap_or(after.len());
        let mut placeholder = false;
        let mut child: Vec<Word> = after[..end]
            .iter()
            .map(|word| {
                let is_placeholder = plain_text(word).is_some_and(|t| {
                    ["{}", "{/}", "{//}", "{.}", "{/.}"]
                        .iter()
                        .any(|p| t.contains(p))
                });
                placeholder |= is_placeholder;
                if is_placeholder {
                    vec![Piece::Unknown]
                } else {
                    word.clone()
                }
            })
            .collect();
        if !placeholder {
            child.push(vec![Piece::Unknown]);
        }
        if child.len() > 1 {
            children.push(child);
        }
    }
    children
}

/// Whether `text` is `fd`'s option that runs a command on what it finds.
fn is_fd_exec(text: &str) -> bool {
    matches!(text, "-x" | "-X")
        || is_long_option(text, "exec")
        || is_long_option(text, "exec-batch")
}

/// What a recursive reader reads ([`recursive_read_folders`]).
struct FolderRead<'w> {
    /// The words it takes as folders whose every file it reads, copies or archives.
    folders: Vec<&'w Word>,
    /// It also reads the folder it runs in.
    reads_cwd: bool,
    /// For `find`: its `-name` and `-iname` patterns, every one of which a file must match
    /// before its action gets the file, when no operator makes them optional
    /// ([`find_names_can_reach`]). `None` when nothing keeps the action off any file.
    names: Option<Vec<&'w Word>>,
}

/// The words a recursive reader takes as folders whose every file it reads, copies or
/// archives, and whether it also reads the folder it runs in; `None` when `program` with these
/// words reads no folder that way ([`Resolver::refuse_store_folder_read`]). Over-approximate:
/// an operand that is a pattern or an archive's name is also returned, and names no store. A
/// long option is matched by any abbreviation of two or more characters, as `getopt_long`
/// takes one (`grep --rec`, `cp --arch`, `tar --cre`).
fn recursive_read_folders<'w>(program: &str, rest: &'w [Word]) -> Option<FolderRead<'w>> {
    let program = program.strip_suffix(".exe").unwrap_or(program);
    let texts: Vec<Option<String>> = rest.iter().map(plain_text).collect();
    let text = |k: usize| texts[k].as_deref().unwrap_or_default();
    // Every word that is not an option (a `-` word, `--` included).
    let operands = || {
        let mut out = Vec::new();
        let mut options = true;
        for (k, word) in rest.iter().enumerate() {
            let t = text(k);
            if options && t == "--" {
                options = false;
                continue;
            }
            if options && t.starts_with('-') && t.len() > 1 {
                continue;
            }
            out.push(word);
        }
        out
    };
    let short_has = |letters: &[char]| {
        (0..rest.len()).any(|k| {
            let t = text(k);
            !t.starts_with("--")
                && t.strip_prefix('-')
                    .is_some_and(|cluster| cluster.contains(letters))
        })
    };
    let long_is = |names: &[&str]| {
        (0..rest.len()).any(|k| names.iter().any(|name| is_long_option(text(k), name)))
    };
    // All operands but the last, a copy's destination, unless a target folder is named.
    let sources = |all: Vec<&'w Word>, target_named: bool| {
        if target_named || all.len() <= 1 {
            all
        } else {
            all[..all.len() - 1].to_vec()
        }
    };
    let first_text = texts.first().and_then(|t| t.as_deref()).unwrap_or_default();
    let read = |folders: Vec<&'w Word>, reads_cwd: bool| FolderRead {
        folders,
        reads_cwd,
        names: None,
    };
    match program {
        "grep" | "egrep" | "fgrep" | "ggrep" => {
            let recursive = short_has(&['r', 'R'])
                || long_is(&["recursive", "dereference-recursive"])
                || (0..rest.len()).any(|k| {
                    let t = text(k);
                    let next = || k + 1 < rest.len() && text(k + 1) == "recurse";
                    (t == "-d" && next())
                        || t == "-drecurse"
                        || t.strip_prefix("--")
                            .is_some_and(|long| match long.split_once('=') {
                                Some((written, value)) => {
                                    is_long_prefix(written, "directories", 2) && value == "recurse"
                                }
                                None => is_long_prefix(long, "directories", 2) && next(),
                            })
                });
            recursive.then(|| read(operands(), true))
        }
        "rg" | "rga" | "ag" | "ack" | "ack-grep" | "ugrep" | "ug" | "sift" | "pt" => {
            Some(read(operands(), true))
        }
        "find" | "gfind" | "bfind" => find_reads(rest, &texts),
        "fd" | "fdfind" => fd_reads(rest, &texts),
        "cp" | "gcp" => {
            let recursive = short_has(&['r', 'R', 'a']) || long_is(&["recursive", "archive"]);
            let target = short_has(&['t']) || long_is(&["target-directory"]);
            recursive.then(|| read(sources(operands(), target), false))
        }
        "ditto" => Some(read(sources(operands(), false), false)),
        "rsync" => {
            let recursive = short_has(&['r', 'a']) || long_is(&["recursive", "archive"]);
            recursive.then(|| read(sources(operands(), false), false))
        }
        "scp" => short_has(&['r']).then(|| read(sources(operands(), false), false)),
        "zip" => {
            let recursive =
                short_has(&['r', 'R']) || long_is(&["recurse-paths", "recurse-patterns"]);
            recursive.then(|| read(operands(), false))
        }
        "7z" | "7za" | "7zz" | "7zr" => {
            (texts.first().and_then(|t| t.as_deref()) == Some("a")).then(|| read(operands(), true))
        }
        // `pax -w` writes an archive of its operands, `xar -c` creates one, `hdiutil create
        // -srcfolder DIR` an image of a folder.
        "pax" => short_has(&['w']).then(|| read(operands(), false)),
        "xar" => short_has(&['c']).then(|| read(operands(), false)),
        "hdiutil" => (first_text == "create").then(|| read(operands(), false)),
        "rclone" => matches!(
            first_text,
            "copy" | "copyto" | "sync" | "move" | "moveto" | "bisync" | "cat" | "check"
        )
        .then(|| read(sources(operands(), false), false)),
        _ => None,
    }
}

/// [`recursive_read_folders`] for `find`: its starting points, when it has an action that runs
/// a command, and the name tests that keep the action off a file.
fn find_reads<'w>(rest: &'w [Word], texts: &[Option<String>]) -> Option<FolderRead<'w>> {
    let text = |k: usize| texts[k].as_deref().unwrap_or_default();
    let first_action =
        (0..rest.len()).find(|k| matches!(text(*k), "-exec" | "-execdir" | "-ok" | "-okdir"))?;
    // The starting points: the words before the first test, action or operator.
    let starts: Vec<&Word> = rest
        .iter()
        .enumerate()
        .take_while(|(k, _)| {
            let t = text(*k);
            !(t.starts_with('-') || t == "(" || t == "!" || t == ")")
                || matches!(t, "-H" | "-L" | "-P")
        })
        .filter(|(k, _)| !matches!(text(*k), "-H" | "-L" | "-P"))
        .map(|(_, word)| word)
        .collect();
    let reads_cwd = starts.is_empty();
    // Only `-name` and `-iname` before the first action keep it off a file, and only when no
    // operator (`-o`, `!`, `-not`, `,`) can make them optional. A path or regex test (`-path`,
    // `-regex`, `-lname`, …) keeps nothing off: what it matches is not judged here.
    let optional = (0..rest.len()).any(|k| matches!(text(k), "-o" | "-or" | "!" | "-not" | ","));
    let names: Vec<&Word> = (0..first_action)
        .filter(|k| matches!(text(*k), "-name" | "-iname"))
        .filter_map(|k| rest.get(k + 1))
        .collect();
    Some(FolderRead {
        folders: starts,
        reads_cwd,
        names: (!optional && !names.is_empty()).then_some(names),
    })
}

/// [`recursive_read_folders`] for `fd`: only with a command to run on what it finds, the
/// folders being its operands outside that command; it searches the folder it runs in when it
/// names none.
fn fd_reads<'w>(rest: &'w [Word], texts: &[Option<String>]) -> Option<FolderRead<'w>> {
    let text = |k: usize| texts[k].as_deref().unwrap_or_default();
    let mut folders = Vec::new();
    let mut runs = false;
    let mut k = 0;
    while k < rest.len() {
        let t = text(k);
        if is_fd_exec(t) {
            runs = true;
            k += 1;
            while k < rest.len() && text(k) != ";" {
                k += 1;
            }
            k += 1;
            continue;
        }
        if !(t.starts_with('-') && t.len() > 1) {
            folders.push(&rest[k]);
        }
        k += 1;
    }
    runs.then_some(FolderRead {
        folders,
        reads_cwd: true,
        names: None,
    })
}

fn archive_writes(program: &str, rest: &[Word]) -> bool {
    let first = rest.first().and_then(plain_text).unwrap_or_default();
    let first_letters = first.trim_start_matches('-');
    let mode_in_first = !first.starts_with("--")
        && first_letters.chars().all(|c| c.is_ascii_alphanumeric())
        && first_letters.contains(['c', 'r', 'u']);
    mode_in_first
        || (program.strip_suffix(".exe").unwrap_or(program) != "jar"
            && rest.iter().filter_map(plain_text).any(|text| {
                if text.starts_with("--") {
                    ["create", "append", "update"]
                        .iter()
                        .any(|name| is_long_option(&text, name))
                } else {
                    text.strip_prefix('-')
                        .is_some_and(|cluster| cluster.contains(['c', 'r', 'u']))
                }
            }))
}

enum FileOption {
    Next,
    Attached(usize),
}

/// An archive file is relative to the invocation's directory.
fn archive_file_option(word: &Word, first: bool) -> Option<FileOption> {
    let lead = leading_text(word);
    if let Some(long) = lead.strip_prefix("--") {
        let (name, attached) = long
            .split_once('=')
            .map_or((long, false), |(name, _)| (name, true));
        if !is_long_prefix(name, "file", 2) {
            return None;
        }
        return if attached {
            Some(FileOption::Attached(name.len() + 3))
        } else {
            Some(FileOption::Next)
        };
    }
    if let Some(cluster) = lead.strip_prefix('-') {
        let index = cluster.find('f')? + 2;
        return if lead.len() == index && plain_text(word).is_some() {
            Some(FileOption::Next)
        } else {
            Some(FileOption::Attached(index))
        };
    }
    (first
        && !lead.is_empty()
        && lead.chars().all(|c| c.is_ascii_alphanumeric())
        && lead.contains('f')
        && plain_text(word).is_some())
    .then_some(FileOption::Next)
}

/// Whether `find`'s action can get the store at `store`, or a folder holding it, given the
/// `-name` and `-iname` patterns (every reading of each word) a file must all match: some
/// component from `folder`'s own name down to the store's matches every pattern. A pattern
/// whose value cannot be known matches anything.
fn find_names_can_reach(names: &[Vec<Template>], folder: &Path, store: &Path) -> bool {
    let mut chain: Vec<String> = folder
        .file_name()
        .map(|name| vec![name.to_string_lossy().into_owned()])
        .unwrap_or_default();
    if let Ok(below) = store.strip_prefix(folder) {
        chain.extend(
            below
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned()),
        );
    }
    chain.iter().any(|component| {
        names.iter().all(|readings| {
            readings.is_empty()
                || readings.iter().any(|template| {
                    template.iter().any(|atom| matches!(atom, Atom::Unknown))
                        || glob::matches(
                            &glob::parse_pattern(&expand::render(template)),
                            component,
                            false,
                        )
                })
        })
    })
}

/// The words of `rest` an interpreter runs as code: `python -c CODE`, `ruby -e`, `perl -ne`,
/// `node -e` or `--eval`, `Rscript -e`, `php -r`, `lua -e`, `julia -e`, `deno eval`. The
/// option may end a cluster of flags (`python3 -Ic`, `perl -lne`).
fn interpreter_code<'w>(program: &str, rest: &'w [Word]) -> Vec<&'w Word> {
    let program = program.strip_suffix(".exe").unwrap_or(program);
    let (short, long): (&[char], &[&str]) = match program {
        p if p == "py" || p.starts_with("python") || p.starts_with("pypy") => (&['c'], &[]),
        "ruby" | "jruby" | "lua" | "luajit" => (&['e'], &[]),
        "perl" => (&['e', 'E'], &[]),
        "node" | "nodejs" | "bun" => (&['e', 'p'], &["eval", "print"]),
        // Program names arrive lowercased (`program_name`): `Rscript` is `rscript`.
        "rscript" | "r" => (&['e'], &[]),
        "julia" => (&['e', 'E'], &["eval", "print"]),
        "php" => (&['r'], &[]),
        "deno" => {
            return match rest.first().and_then(plain_text).as_deref() {
                Some("eval") => rest.get(1).into_iter().collect(),
                _ => Vec::new(),
            };
        }
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    for (k, word) in rest.iter().enumerate() {
        let Some(text) = plain_text(word) else {
            continue;
        };
        let takes_code = match text.strip_prefix("--") {
            Some(name) => long.contains(&name),
            None => text
                .strip_prefix('-')
                .and_then(|cluster| cluster.chars().last())
                .is_some_and(|last| short.contains(&last)),
        };
        if takes_code {
            if let Some(code) = rest.get(k + 1) {
                out.push(code);
            }
        }
    }
    out
}

/// A program that can print a secret by what it runs (OP-P0-03a), whatever path it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reader {
    /// `ps`, with an option that adds each process's environment.
    Ps,
    /// macOS `security`: the Keychain.
    Security,
    /// `secret-tool`: the Secret Service (GNOME Keyring, KeePassXC and the like).
    SecretTool,
    /// KDE's wallet.
    KWallet,
    /// `lssecret`, which lists the Secret Service's items and, with `-s`, their secrets.
    LsSecret,
    /// A D-Bus caller, which can reach either store.
    DBus,
    /// Python's `keyring` command line, which reads whichever store the platform has.
    Keyring,
    /// A Python interpreter, which runs `keyring` as `-m keyring`.
    Python,
}

impl Reader {
    /// The reader `program` (a lowercase file name without `.exe`) is, if any.
    fn of(program: &str) -> Option<Self> {
        Some(match program {
            "ps" => Self::Ps,
            "security" => Self::Security,
            "secret-tool" => Self::SecretTool,
            "kwallet-query" | "kwalletcli" | "kwalletcli_getpin" => Self::KWallet,
            "lssecret" => Self::LsSecret,
            "qdbus" | "qdbus-qt5" | "qdbus6" | "dbus-send" | "gdbus" | "busctl" => Self::DBus,
            "keyring" => Self::Keyring,
            name if name == "py" || name.starts_with("python") || name.starts_with("pypy") => {
                Self::Python
            }
            _ => return None,
        })
    }

    /// Why the program prints a secret given every reading of each word after it, or `None`.
    fn prints_a_secret(self, words: &[Vec<String>]) -> Option<Reason> {
        let every_reading = || words.iter().flatten();
        let reads_store = match self {
            Self::Ps => {
                return ps_shows_environment(words).then_some(Reason::ProcessEnvironment);
            }
            Self::Security => security_reads_secret(words),
            Self::SecretTool => words.first().is_some_and(|first| {
                first.iter().any(|reading| {
                    !matches!(
                        reading.as_str(),
                        "store" | "clear" | "lock" | "-h" | "--help" | "--version"
                    )
                })
            }),
            Self::KWallet | Self::LsSecret => every_reading().any(|reading| {
                !matches!(
                    reading.as_str(),
                    "-h" | "--help" | "--help-all" | "-v" | "--version"
                )
            }),
            Self::DBus => every_reading().any(|reading| {
                let reading = reading.to_ascii_lowercase();
                reading.contains("kwallet")
                    || reading.contains("org.freedesktop.secret")
                    || reading.contains("org.gnome.keyring")
            }),
            Self::Keyring => keyring_cli_reads(words),
            Self::Python => python_keyring_reads(words),
        };
        reads_store.then_some(Reason::CredentialStore)
    }
}

/// What the shell may do to one word beyond giving it a value ([`Resolver::argument_lines`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WordShape {
    /// The shell splits its value into words: it holds a variable or a substitution outside
    /// double quotes, `"$@"`, an expansion the guard does not emulate (`"${A[@]}"`, which is
    /// one word per element even in quotes), or text the guard cannot know.
    splits: bool,
    /// It holds a brace expansion, which the shell writes as one word per alternative.
    spreads: bool,
}

impl WordShape {
    fn of(word: &Word) -> Self {
        let mut shape = Self {
            splits: false,
            spreads: false,
        };
        for piece in word {
            match piece {
                Piece::Lit { text, quoted } => {
                    shape.splits |= text.contains(UNKNOWN);
                    shape.spreads |= !quoted && text.contains('{');
                }
                Piece::Param { name, op, quoted } => {
                    shape.splits |= !quoted || name == "@" || matches!(op, lex::ParamOp::Opaque);
                }
                Piece::Subst { quoted, .. } => shape.splits |= !quoted,
                Piece::Unknown => shape.splits = true,
            }
        }
        shape
    }
}

/// The ways one word, expanded as `templates` and read as `readings` (the same, rendered),
/// may reach the program: each a run of words, each word every reading it may have
/// ([`Resolver::argument_lines`]). A word that neither splits nor spreads, or that splits into
/// one field whatever its value, stays one word with every reading, as `main` reads it. Past
/// [`expand::MAX_TEMPLATES`] ways the rest are left to that reading, which
/// [`Resolver::argument_lines`] always keeps.
fn word_variants(
    templates: &[Template],
    readings: &[String],
    shape: WordShape,
    separators: &[String],
) -> Vec<Vec<Vec<String>>> {
    // Each form is a run of words with one reading each.
    let mut forms: Vec<Vec<String>> = Vec::new();
    if shape.splits {
        for template in templates {
            for set in separators {
                let form: Vec<String> = split_template(template, set)
                    .into_iter()
                    .map(expand::render)
                    .collect();
                if !forms.contains(&form) {
                    forms.push(form);
                }
            }
        }
    } else {
        forms = readings.iter().map(|r| vec![r.clone()]).collect();
    }
    let mut variants: Vec<Vec<Vec<String>>> = Vec::new();
    if forms.iter().all(|form| form.len() == 1) {
        let mut word: Vec<String> = Vec::new();
        for mut form in forms {
            let reading = form.remove(0);
            if !word.contains(&reading) {
                word.push(reading);
            }
        }
        variants.push(vec![word]);
    } else {
        for form in forms {
            variants.push(form.into_iter().map(|w| vec![w]).collect());
        }
    }
    if shape.spreads && readings.len() > 1 {
        variants.push(readings.iter().map(|r| vec![r.clone()]).collect());
    }
    variants.truncate(expand::MAX_TEMPLATES);
    variants
}

/// The fields the shell cuts `template` into at the characters of `set`, empty ones dropped.
/// Only a character an expansion put in the word outside double quotes splits it: those are
/// the characters the expansion leaves free to glob ([`Atom::Ch`] with its flag set). A
/// character the command wrote in quotes or after a backslash, and a tilde's home folder,
/// never split a word, as in the shell; a character the command wrote without quotes is
/// left to [`separators_for`].
fn split_template<'t>(template: &'t [Atom], set: &str) -> Vec<&'t [Atom]> {
    template
        .split(|atom| matches!(atom, Atom::Ch(c, true) if set.contains(*c)))
        .filter(|field| !field.is_empty())
        .collect()
}

/// The sets of `separators` that may split `word`: blanks always, since no word holds a
/// blank the command wrote without quotes, and a set of `IFS` characters only when the word
/// writes none of them without quotes. The shell splits only what an expansion produced, and
/// once the word is expanded the guard cannot tell such a character from one an unquoted
/// expansion put there (`IFS=:; cat /tmp/a:b$B` is the one argument `/tmp/a:b`), so such a
/// word is judged whole for that set, as `main` judges it.
fn separators_for(word: &Word, separators: &[String]) -> Vec<String> {
    separators
        .iter()
        .filter(|set| {
            !word.iter().any(|piece| {
                matches!(
                    piece,
                    Piece::Lit { text, quoted: false } if text.chars().any(|c| set.contains(c))
                )
            })
        })
        .cloned()
        .collect()
}

/// How `ps` reads one of its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PsWord {
    /// An option that adds each process's environment to the listing.
    Environment,
    /// An option whose value is the next word (`-o user`, `-p 42`, `U eve`).
    TakesNext,
    Other,
}

/// Whether `ps`, given these words, prints the environment of the processes it lists.
///
/// The environment is the BSD option letter `e` in a word with no dash (`ps e`, `ps eww`,
/// `ps auxe`, procps and macOS alike), `E` in such a word on macOS (`ps axwwE`, `ps Eax`), and
/// macOS's `-E`. A value an option takes is skipped, so `ps -o user` and
/// `ps -u eve` stay allowed; a word skipped only when every reading of the option before it
/// takes a value. `-e`, which selects every process on both systems, is not an environment
/// option. A reading that cannot be known is not judged.
fn ps_shows_environment(words: &[Vec<String>]) -> bool {
    let mut i = 0;
    while let Some(readings) = words.get(i) {
        let mut every_reading_takes_next = !readings.is_empty();
        for reading in readings {
            if reading.contains(UNKNOWN) {
                every_reading_takes_next = false;
                if ps_partial_word_shows_environment(reading) {
                    return true;
                }
                continue;
            }
            match ps_word(reading) {
                PsWord::Environment => return true,
                PsWord::TakesNext => {}
                PsWord::Other => every_reading_takes_next = false,
            }
        }
        i += if every_reading_takes_next { 2 } else { 1 };
    }
    false
}

/// Whether a `ps` word only partly known (`eww"$X"`, `"$X"eww`) shows the environment by the
/// letters that are known: its known start read as a word, or, in a word with no dash, an `e`
/// or `E` among letters and digits.
fn ps_partial_word_shows_environment(reading: &str) -> bool {
    let known_start: String = reading.chars().take_while(|c| *c != UNKNOWN).collect();
    if !known_start.is_empty() && ps_word(&known_start) == PsWord::Environment {
        return true;
    }
    let known: Vec<char> = reading.chars().filter(|c| *c != UNKNOWN).collect();
    !reading.starts_with('-')
        && !known.is_empty()
        && known.iter().all(|c| c.is_ascii_alphanumeric())
        && known.iter().any(|c| matches!(c, 'e' | 'E'))
}

/// One word of a `ps` command line, as procps and macOS `ps` read it.
fn ps_word(text: &str) -> PsWord {
    // Option letters whose value is the rest of the word, or the next word.
    const DASH_VALUE: &str = "GgOopqstUu";
    const BSD_VALUE: &str = "OopqtUk";
    const LONG_VALUE: &[&str] = &[
        "cols",
        "columns",
        "format",
        "group",
        "Group",
        "lines",
        "pid",
        "ppid",
        "quick-pid",
        "rows",
        "sid",
        "sort",
        "tty",
        "user",
        "User",
        "width",
    ];
    if let Some(long) = text.strip_prefix("--") {
        return if !long.contains('=') && LONG_VALUE.contains(&long) {
            PsWord::TakesNext
        } else {
            PsWord::Other
        };
    }
    // After a dash the environment is macOS's `-E` (`-e` selects every process). In a word
    // with no dash it is `e` (procps and macOS) or `E` (macOS: `ps axwwE`, `ps Eax`).
    let (cluster, value_letters, environment): (&str, &str, &[char]) = match text.strip_prefix('-')
    {
        Some(cluster) => (cluster, DASH_VALUE, &['E']),
        // A BSD-style option word has no dash: letters, perhaps digits, never only digits
        // (a process id).
        None if text.chars().all(|c| c.is_ascii_alphanumeric())
            && text.chars().any(|c| c.is_ascii_alphabetic()) =>
        {
            (text, BSD_VALUE, &['e', 'E'])
        }
        None => return PsWord::Other,
    };
    let count = cluster.chars().count();
    for (k, letter) in cluster.chars().enumerate() {
        if environment.contains(&letter) {
            return PsWord::Environment;
        }
        if value_letters.contains(letter) {
            return if k + 1 == count {
                PsWord::TakesNext
            } else {
                PsWord::Other
            };
        }
    }
    PsWord::Other
}

/// The `security` subcommands that print or export a secret, or let another program read one
/// without asking (the partition lists).
const SECURITY_READERS: &[&str] = &[
    "find-generic-password",
    "find-internet-password",
    "find-key",
    "dump-keychain",
    "export",
    "export-smartcard",
    "set-generic-password-partition-list",
    "set-internet-password-partition-list",
    "set-key-partition-list",
];

/// Whether macOS `security` reads a secret: its subcommand is one of [`SECURITY_READERS`] or a
/// prefix of one (`security` runs the first subcommand a prefix names, so `security find-g` is
/// `find-generic-password`), it is interactive (`-i`, or `-p`, which implies it) and reads its
/// commands from stdin, or its subcommand cannot be known.
fn security_reads_secret(words: &[Vec<String>]) -> bool {
    for readings in words {
        let mut only_options = true;
        for reading in readings {
            if reading.contains(UNKNOWN) {
                return true;
            }
            match reading.strip_prefix('-') {
                Some(flags) if !flags.is_empty() => {
                    if flags.contains(['i', 'p']) {
                        return true;
                    }
                }
                _ => {
                    only_options = false;
                    let subcommand = reading.to_ascii_lowercase();
                    if !subcommand.is_empty()
                        && SECURITY_READERS
                            .iter()
                            .any(|reader| reader.starts_with(subcommand.as_str()))
                    {
                        return true;
                    }
                }
            }
        }
        if !only_options {
            return false;
        }
    }
    false
}

/// Whether Python's `keyring` command line reads a secret: `keyring get`, or a subcommand that
/// cannot be known.
fn keyring_cli_reads(words: &[Vec<String>]) -> bool {
    words
        .iter()
        .flatten()
        .any(|reading| reading == "get" || reading.contains(UNKNOWN))
}

/// `python -m keyring get …` (and `-mkeyring`).
fn python_keyring_reads(words: &[Vec<String>]) -> bool {
    let is_keyring = |module: &str| module == "keyring" || module.starts_with("keyring.");
    for (k, readings) in words.iter().enumerate() {
        if readings.iter().any(|reading| reading == "-m")
            && words
                .get(k + 1)
                .is_some_and(|next| next.iter().any(|module| is_keyring(module)))
        {
            return keyring_cli_reads(words.get(k + 2..).unwrap_or_default());
        }
        if readings
            .iter()
            .any(|reading| reading.strip_prefix("-m").is_some_and(is_keyring))
        {
            return keyring_cli_reads(words.get(k + 1..).unwrap_or_default());
        }
    }
    false
}

/// What is at a path inside an extension's bundle, as far as starting it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Folder,
    /// A file that can run: on Unix, one with an execute bit.
    Runnable,
    /// A file that cannot run (an `Info.plist`, a resource).
    Inert,
    /// Nothing can be read there, which counts as able to run.
    Unknown,
}

fn entry_kind(path: &Path) -> Entry {
    match std::fs::metadata(path) {
        Err(_) => Entry::Unknown,
        Ok(meta) if meta.is_dir() => Entry::Folder,
        Ok(meta) if can_run(&meta) => Entry::Runnable,
        Ok(_) => Entry::Inert,
    }
}

#[cfg(unix)]
fn can_run(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

/// No execute bit to read; the grants this rule protects are macOS's.
#[cfg(not(unix))]
fn can_run(_: &std::fs::Metadata) -> bool {
    false
}

/// Whether `path` names an app bundle itself (its last component is `*.app`).
fn is_app_bundle(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .is_some_and(|name| name.len() > 4 && name.ends_with(".app"))
}

/// The local paths a `file:` URL names, percent-decoded ([`file_url_templates`]).
fn file_url_paths(text: &str) -> Result<Vec<PathBuf>, Reason> {
    Ok(file_url_templates(&expand::literal(text))?
        .into_iter()
        .filter(|decoded| !decoded.iter().any(|atom| matches!(atom, Atom::Unknown)))
        .map(|decoded| PathBuf::from(expand::render(&decoded)))
        .collect())
}

/// Whether `text` starts with the `file:` scheme, in any case.
fn is_file_url(text: &str) -> bool {
    text.get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"))
}

/// The local paths a `file:` URL names, as the tool that takes the URL will open it (B3
/// defect 7): `file:///…`, `file://localhost/…` and `file://HOST/…` (the host is dropped, so
/// the path is judged here as well, which can only refuse more), the single-slash `file:/…`
/// and a bare `file:NAME`, a scheme in any case, cut at the query (`?`) or fragment (`#`),
/// and percent-decoded, `%2F` included. A decoded character is literal, never glob syntax; a
/// hole the shell leaves (`file://$X/…`) stays a hole. On Windows `file:///C:/…` names `C:/…`.
/// An empty set when `template` is not a `file:` URL.
///
/// `curl` expands its own URL globs first ([`curl_globs`]), before it decodes anything, so
/// `file:///…/{.netrc}` and `file:///…/.net[q-s]c` are each read as every URL they expand
/// to, and the original spelling is kept as well. Other tools take the braces literally, and
/// an extra reading can only add a refusal.
///
/// MarkItDown, `curl` and Python's `urlopen` decode the URL and follow the links in the path,
/// while the scan used to read `file:///…/%2Enetrc` as a relative name that matched nothing,
/// and never resolved the links in a `file:` URL that named one.
fn file_url_templates(template: &[Atom]) -> Result<Vec<Template>, Reason> {
    let Some(scheme) = template.get(..5) else {
        return Ok(Vec::new());
    };
    let is_file = scheme
        .iter()
        .zip("file:".chars())
        .all(|(atom, want)| matches!(atom, Atom::Ch(c, _) if c.eq_ignore_ascii_case(&want)));
    if !is_file {
        return Ok(Vec::new());
    }
    let after_scheme = &template[5..];
    let mut spellings = vec![after_scheme.to_vec()];
    for globbed in curl_globs(after_scheme) {
        if !spellings.contains(&globbed) {
            spellings.push(globbed);
        }
    }
    let mut out = Vec::new();
    for spelling in spellings {
        let decoded = decode_file_url(&spelling, cfg!(windows))?;
        if !out.contains(&decoded) {
            out.push(decoded);
        }
    }
    Ok(out)
}

/// The ordinary drive or UNC path inside a Windows verbatim path. Its namespace
/// marker contains a question mark that belongs to the path.
fn windows_namespace_path(path: &[Atom]) -> Result<Option<Template>, Reason> {
    let separators = path
        .iter()
        .take_while(|atom| matches!(atom, Atom::Ch('/' | '\\', _)))
        .count();
    if separators < 2 {
        return Ok(None);
    }
    let [Atom::Ch('?', _), Atom::Ch('/' | '\\', _), tail @ ..] = &path[separators..] else {
        return Ok(None);
    };
    match tail {
        [Atom::Ch(letter, _), Atom::Ch(':', _), Atom::Ch('/' | '\\', _), ..]
            if letter.is_ascii_alphabetic() =>
        {
            Ok(Some(tail.to_vec()))
        }
        [Atom::Ch('U' | 'u', _), Atom::Ch('N' | 'n', _), Atom::Ch('C' | 'c', _), Atom::Ch('/' | '\\', _), rest @ ..] =>
        {
            let mut unc = vec![Atom::Ch('/', false), Atom::Ch('/', false)];
            unc.extend_from_slice(rest);
            Ok(Some(unc))
        }
        _ => Err(Reason::TooComplex),
    }
}

fn valid_unc_component(atoms: &[Atom]) -> bool {
    !atoms.is_empty()
        && !matches!(atoms, [Atom::Ch('.', _)] | [Atom::Ch('.', _), Atom::Ch('.', _)])
        && atoms.iter().all(|atom| {
            matches!(atom, Atom::Ch(c, active)
                if !(c.is_control() || matches!(c, '/' | '\\' | '%' | '?' | '#' | ':' | '@' | '<' | '>' | '|' | '"' | '*')
                    || (*active && matches!(c, '[' | ']'))))
        })
}

/// [`file_url_templates`] for one spelling of what follows `file:`.
fn decode_file_url(after_scheme: &[Atom], windows: bool) -> Result<Template, Reason> {
    let slash = |atom: Option<&Atom>| matches!(atom, Some(Atom::Ch('/', _)));
    let (authority, path) = if slash(after_scheme.first()) && slash(after_scheme.get(1)) {
        let authority_and_path = &after_scheme[2..];
        let end = authority_and_path
            .iter()
            .position(|atom| matches!(atom, Atom::Ch('/' | '?' | '#', _)))
            .unwrap_or(authority_and_path.len());
        authority_and_path.split_at(end)
    } else {
        (&[][..], after_scheme)
    };
    let local = authority.is_empty() || expand::render(authority).eq_ignore_ascii_case("localhost");
    let namespace = if windows && local {
        match windows_namespace_path(after_scheme)? {
            Some(path) => Some(path),
            None => windows_namespace_path(path)?,
        }
    } else {
        None
    };
    let rest = namespace.as_deref().unwrap_or(path);
    let end = rest
        .iter()
        .position(|atom| matches!(atom, Atom::Ch('?' | '#', _)))
        .unwrap_or(rest.len());
    let rest = &rest[..end];

    fn flush(bytes: &mut Vec<u8>, out: &mut Template) {
        if !bytes.is_empty() {
            out.extend(
                String::from_utf8_lossy(bytes)
                    .chars()
                    .map(|c| Atom::Ch(c, false)),
            );
            bytes.clear();
        }
    }
    let mut out = Template::with_capacity(rest.len());
    if windows && !local {
        if !valid_unc_component(authority) {
            return Err(Reason::TooComplex);
        }
        out.extend([Atom::Ch('/', false), Atom::Ch('/', false)]);
        out.extend_from_slice(authority);
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut i = 0;
    while let Some(atom) = rest.get(i) {
        if let (Atom::Ch('%', _), Some(Atom::Ch(high, _)), Some(Atom::Ch(low, _))) =
            (atom, rest.get(i + 1), rest.get(i + 2))
        {
            if let (Some(high), Some(low)) = (high.to_digit(16), low.to_digit(16)) {
                bytes.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        flush(&mut bytes, &mut out);
        out.push(atom.clone());
        i += 1;
    }
    flush(&mut bytes, &mut out);
    if windows {
        let separator = |atom: &Atom| matches!(atom, Atom::Ch('/' | '\\', _));
        if out.first().is_some_and(separator) && out.get(1).is_some_and(separator) {
            let mut components = out[2..].split(separator);
            if !components.next().is_some_and(valid_unc_component)
                || !components.next().is_some_and(valid_unc_component)
            {
                return Err(Reason::TooComplex);
            }
        } else if let [Atom::Ch('/', _), Atom::Ch(letter, _), Atom::Ch(':', _), ..] = out.as_slice()
        {
            if letter.is_ascii_alphabetic() {
                out.remove(0);
            }
        }
    }
    Ok(out)
}

/// Every URL `curl`'s globbing makes of `url` (`man curl`, "URL globbing"), which it does
/// before it reads the URL, whatever the shell quoted: a set `{a,b}`, one item alone
/// included (`{.netrc}` is `.netrc`), and a range `[a-z]`, `[0-9]` or `[01-10:2]`. A `\`
/// before a brace, a bracket or a comma makes it literal. A bracket that is no range curl
/// knows (`[.]`, `[abc]`) is read as each character it holds, since a tool may still read it
/// as a class. Past [`expand::MAX_TEMPLATES`] readings a set or range is a hole instead, which
/// is still judged.
///
/// Only the readings that differ from `url` itself are returned, and none when it holds no
/// brace or bracket.
fn curl_globs(url: &[Atom]) -> Vec<Template> {
    let special = |atom: &Atom| matches!(atom, Atom::Ch('{' | '}' | '[' | ']', _));
    if !url.iter().any(special) {
        return Vec::new();
    }
    let mut out: Vec<Template> = vec![Template::new()];
    let mut i = 0;
    while let Some(atom) = url.get(i) {
        if let (Atom::Ch('\\', _), Some(next @ Atom::Ch('{' | '}' | '[' | ']' | ',', _))) =
            (atom, url.get(i + 1))
        {
            for reading in &mut out {
                reading.push(next.clone());
            }
            i += 2;
            continue;
        }
        let group = match atom {
            Atom::Ch('{', _) => curl_set(url, i),
            Atom::Ch('[', _) => curl_range(url, i),
            _ => None,
        };
        let Some((close, items)) = group else {
            for reading in &mut out {
                reading.push(atom.clone());
            }
            i += 1;
            continue;
        };
        if out.len().saturating_mul(items.len().max(1)) > expand::MAX_TEMPLATES {
            for reading in &mut out {
                reading.push(Atom::Unknown);
            }
        } else {
            let mut next = Vec::with_capacity(out.len() * items.len());
            for reading in &out {
                for item in &items {
                    let mut combined = reading.clone();
                    combined.extend(item.iter().cloned());
                    next.push(combined);
                }
            }
            out = next;
        }
        i = close + 1;
    }
    out.retain(|reading| reading.as_slice() != url);
    out
}

/// The items of the `curl` set opening at `open` (`{a,b}`, `{a}`), and where it closes. Sets
/// do not nest; a `{` inside one makes it no set.
fn curl_set(url: &[Atom], open: usize) -> Option<(usize, Vec<Template>)> {
    let mut items = vec![Template::new()];
    let mut i = open + 1;
    while let Some(atom) = url.get(i) {
        match atom {
            Atom::Ch('}', _) => return Some((i, items)),
            Atom::Ch('{', _) => return None,
            Atom::Ch(',', _) => items.push(Template::new()),
            Atom::Ch('\\', _) if matches!(url.get(i + 1), Some(Atom::Ch(_, _))) => {
                items.last_mut()?.push(url[i + 1].clone());
                i += 1;
            }
            other => items.last_mut()?.push(other.clone()),
        }
        i += 1;
    }
    None
}

/// The values of the `curl` range opening at `open` (`[a-z]`, `[0-9]`, `[001-100:5]`), and
/// where it closes. Anything else between the brackets is each character it holds.
fn curl_range(url: &[Atom], open: usize) -> Option<(usize, Vec<Template>)> {
    let close = open
        + 1
        + url
            .get(open + 1..)?
            .iter()
            .position(|atom| matches!(atom, Atom::Ch(']', _)))?;
    let inner = &url[open + 1..close];
    if inner.iter().any(|atom| matches!(atom, Atom::Unknown)) {
        return Some((close, vec![vec![Atom::Unknown]]));
    }
    let text: String = inner
        .iter()
        .map(|atom| match atom {
            Atom::Ch(c, _) => *c,
            Atom::Unknown => UNKNOWN,
        })
        .collect();
    let literal =
        |value: String| -> Template { value.chars().map(|c| Atom::Ch(c, false)).collect() };
    let (range, step) = match text.split_once(':') {
        Some((range, step)) => (range, step.parse::<u64>().ok().filter(|s| *s > 0)),
        None => (text.as_str(), Some(1)),
    };
    // `Err(())`: a well-formed range with more values than the budget, a part that cannot be
    // known; `Ok(None)`: no range curl knows.
    let values: Result<Option<Vec<String>>, ()> = (|| {
        let Some(step) = step else {
            return Ok(None);
        };
        let Some((low, high)) = range.split_once('-') else {
            return Ok(None);
        };
        let (mut a, mut b) = (low.chars(), high.chars());
        if let (Some(x), None, Some(y), None) = (a.next(), a.next(), b.next(), b.next()) {
            if x.is_ascii_alphabetic() && y.is_ascii_alphabetic() && x <= y {
                let values: Vec<String> = (x as u32..=y as u32)
                    .step_by(step as usize)
                    .filter_map(char::from_u32)
                    .map(String::from)
                    .collect();
                return if values.len() > expand::MAX_TEMPLATES {
                    Err(())
                } else {
                    Ok(Some(values))
                };
            }
        }
        let (Ok(lo), Ok(hi)) = (low.parse::<u64>(), high.parse::<u64>()) else {
            return Ok(None);
        };
        if lo > hi {
            return Ok(None);
        }
        let last_index = (hi - lo) / step;
        if last_index >= expand::MAX_TEMPLATES as u64 {
            return Err(());
        }
        // A range written with leading zeros keeps that width (`[001-100]`).
        let width = if low.starts_with('0') { low.len() } else { 0 };
        Ok(Some(
            (0..=last_index)
                .map(|k| lo + k * step)
                .map(|v| format!("{v:0width$}"))
                .collect(),
        ))
    })();
    let items: Vec<Template> = match values {
        Err(()) => vec![vec![Atom::Unknown]],
        Ok(Some(values)) => values.into_iter().map(literal).collect(),
        Ok(None) => {
            let mut chars: Vec<char> = Vec::new();
            for c in text.chars() {
                if !chars.contains(&c) {
                    chars.push(c);
                }
            }
            if chars.is_empty() || chars.len() > expand::MAX_TEMPLATES {
                vec![vec![Atom::Unknown]]
            } else {
                chars
                    .into_iter()
                    .map(|c| vec![Atom::Ch(c, false)])
                    .collect()
            }
        }
    };
    Some((close, items))
}

/// Every `*.app` bundle under the extensions folders, within the same walk budgets as `**`.
/// A bundle is not walked into, and links are not followed.
fn discover_extension_bundles(roots: &[PathBuf]) -> Vec<ExtensionBundle> {
    let mut bundles: Vec<ExtensionBundle> = Vec::new();
    let mut queue: VecDeque<(PathBuf, usize)> =
        roots.iter().map(|root| (root.clone(), 0)).collect();
    let (mut dirs_seen, mut entries_seen) = (0usize, 0usize);
    while let Some((dir, depth)) = queue.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        dirs_seen += 1;
        if dirs_seen > MAX_WALK_DIRS {
            break;
        }
        for entry in entries.flatten() {
            entries_seen += 1;
            if entries_seen > MAX_WALK_ENTRIES {
                return bundles;
            }
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if let Some(stem) = name.strip_suffix(".app").filter(|stem| !stem.is_empty()) {
                if bundles.iter().any(|known| known.path == path) {
                    continue;
                }
                bundles.push(read_bundle(path, stem));
            } else if depth + 1 < MAX_BUNDLE_DEPTH {
                queue.push_back((path, depth + 1));
            }
        }
    }
    bundles
}

/// A bundle's names and identifier from its `Info.plist`, when it can be read.
fn read_bundle(path: PathBuf, stem: &str) -> ExtensionBundle {
    static KEYED: Lazy<Regex> = Lazy::new(|| {
        Regex::new(
            r"<key>\s*(CFBundleIdentifier|CFBundleName|CFBundleDisplayName|CFBundleExecutable)\s*</key>\s*<string>\s*([^<]+?)\s*</string>",
        )
        .expect("static regex")
    });
    let mut bundle = ExtensionBundle {
        names: vec![stem.to_string()],
        identifiers: Vec::new(),
        binary_plist: None,
        path,
    };
    let plist = bundle.path.join("Contents").join("Info.plist");
    let bytes = std::fs::File::open(&plist).ok().and_then(|file| {
        use std::io::Read;
        let mut bytes = Vec::new();
        file.take(MAX_INFO_PLIST_BYTES)
            .read_to_end(&mut bytes)
            .ok()
            .map(|_| bytes)
    });
    let Some(bytes) = bytes else {
        return bundle;
    };
    if bytes.starts_with(b"bplist") {
        bundle.binary_plist = Some(bytes.to_ascii_lowercase());
        return bundle;
    }
    let text = String::from_utf8_lossy(&bytes);
    for capture in KEYED.captures_iter(&text) {
        let value = capture[2].to_lowercase();
        if &capture[1] == "CFBundleIdentifier" {
            bundle.identifiers.push(value);
        } else if !bundle.names.contains(&value) {
            bundle.names.push(value);
        }
    }
    bundle
}

/// A word with no expansions, as text.
fn plain_text(word: &Word) -> Option<String> {
    let mut out = String::new();
    for piece in word {
        match piece {
            Piece::Lit { text, .. } => out.push_str(text),
            _ => return None,
        }
    }
    Some(out)
}

/// Whether a word opens a function's definition: `NAME()` or `NAME(){`.
fn is_function_head(text: &str) -> bool {
    let head = text
        .strip_suffix("(){")
        .or_else(|| text.strip_suffix("()"))
        .unwrap_or_default();
    !head.is_empty() && !head.contains(['/', '\\', '(', ')', '=', '$'])
}

/// The literal text a word starts with, up to its first expansion.
fn leading_text(word: &Word) -> String {
    let mut out = String::new();
    for piece in word {
        match piece {
            Piece::Lit { text, .. } => out.push_str(text),
            _ => break,
        }
    }
    out
}

/// A word that is this text, taken literally.
fn literal_word(text: &str) -> Word {
    vec![Piece::Lit {
        text: text.to_string(),
        quoted: true,
    }]
}

/// Whether `written` is `name` or an abbreviation of it `getopt_long` would take: at least
/// `min` characters (or all of `name`). Which other options share the prefix is not known, so
/// an ambiguous abbreviation counts too, which can only refuse more.
fn is_long_prefix(written: &str, name: &str, min: usize) -> bool {
    !written.is_empty() && written.len() >= min.min(name.len()) && name.starts_with(written)
}

/// An archiver that reads its later operands from the folder `-C` names.
fn is_archiver_with_dirs(name: &str) -> bool {
    matches!(
        name.strip_suffix(".exe").unwrap_or(name),
        "tar" | "gtar" | "bsdtar" | "jar"
    )
}

/// Where an archiver's change-folder option keeps its folder.
enum DirOption {
    /// In the next word (`-C DIR`, `--directory DIR`).
    Next,
    /// In this word, after this many characters (`-CDIR`, `--directory=DIR`).
    Attached(usize),
}

/// Whether `word` is an archiver's change-folder option ([`Resolver::archive_paths`]).
fn archiver_dir_option(word: &Word) -> Option<DirOption> {
    let lead = leading_text(word);
    let whole = plain_text(word).is_some();
    if lead == "-C" && whole {
        return Some(DirOption::Next);
    }
    if let Some(long) = lead.strip_prefix("--") {
        let (written, attached) = match long.split_once('=') {
            Some((written, _)) => (written, true),
            None => (long, false),
        };
        if !is_long_prefix(written, "directory", 3) {
            return None;
        }
        return if attached {
            Some(DirOption::Attached(2 + written.chars().count() + 1))
        } else if whole {
            Some(DirOption::Next)
        } else {
            None
        };
    }
    (lead.starts_with("-C") && (lead.len() > 2 || !whole)).then_some(DirOption::Attached(2))
}

/// A word as the user wrote it, near enough for a message.
fn word_text(word: &Word) -> String {
    word.iter()
        .map(|piece| match piece {
            Piece::Lit { text, .. } => text.clone(),
            Piece::Param { name, .. } => format!("${name}"),
            Piece::Subst { source, .. } => format!("$({source})"),
            Piece::Unknown => UNKNOWN.to_string(),
        })
        .collect()
}

/// How many entries [`listed`] reads from one folder.
const MAX_STORE_LISTING: usize = 256;

/// Whether a declared store glob's segment has a wildcard in it, as the declarations floor
/// reads one.
fn declared_has_wildcard(segment: &str) -> bool {
    segment.contains(['*', '?', '['])
}

/// The entries of `dir` whose lower-case name `keep` accepts, reading at most
/// [`MAX_STORE_LISTING`] entries. A folder that cannot be read lists nothing.
fn listed(dir: &Path, keep: impl Fn(&str) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .take(MAX_STORE_LISTING)
        .filter_map(Result::ok)
        .filter(|entry| keep(&entry.file_name().to_string_lossy().to_lowercase()))
        .map(|entry| entry.path())
        .collect()
}

fn program_name(word: &Word) -> String {
    plain_text(word)
        .map(|t| {
            t.rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
}

/// A program that reads code: a shell, `source`, an interpreter ([`desktop::runs_code`]).
fn reads_code(name: &str) -> bool {
    is_shell(name) || desktop::runs_code(name)
}

/// The module `python -m MODULE` runs, when `-m` comes before the script or the code.
fn python_module(rest: &[Word]) -> Option<&Word> {
    for (k, word) in rest.iter().enumerate() {
        match plain_text(word)?.as_str() {
            "-m" => return rest.get(k + 1),
            "-c" | "-" | "--" => return None,
            option if option.starts_with('-') => {}
            _ => return None,
        }
    }
    None
}

fn is_shell(name: &str) -> bool {
    let name = name.strip_suffix(".exe").unwrap_or(name);
    matches!(
        name,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ksh"
            | "mksh"
            | "ash"
            | "yash"
            | "fish"
            | "csh"
            | "tcsh"
            | "rbash"
    )
}

/// The programs a program word may name: its own name, or, for a name with glob characters
/// in it (`/bin/?ash`), each program in [`KNOWN_PROGRAMS`] the glob could match.
fn program_candidates(word: &Word) -> Vec<String> {
    let name = program_name(word);
    if !has_glob_char(&name) {
        return vec![name];
    }
    let pattern = glob::parse_pattern(&name);
    known_programs()
        .filter(|known| glob::matches(&pattern, known, false))
        .map(|known| known.to_string())
        .collect()
}

/// Where the command `ssh` runs starts, when it runs it on this machine (`ssh localhost CMD`,
/// `ssh -p 22 me@127.0.0.1 CMD`): the index in `rest` of the word after the host.
fn ssh_local_command(rest: &[Word]) -> Option<usize> {
    const WITH_VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";
    let mut k = 0;
    while let Some(word) = rest.get(k) {
        let text = plain_text(word)?;
        if text == "--" {
            k += 1;
            continue;
        }
        if let Some(cluster) = text.strip_prefix('-').filter(|c| !c.is_empty()) {
            // The first letter that takes a value ends the cluster; its value is the rest or
            // the next word.
            let takes = cluster
                .char_indices()
                .find(|(_, c)| WITH_VALUE.contains(*c))
                .is_some_and(|(at, c)| at + c.len_utf8() == cluster.len());
            k += 1 + usize::from(takes);
            continue;
        }
        let host = text.rsplit('@').next().unwrap_or_default();
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        let local = host == "localhost"
            || host.ends_with(".localhost")
            || host.starts_with("127.")
            || host == "::1"
            || host == "0.0.0.0";
        return (local && k + 1 < rest.len()).then_some(k + 1);
    }
    None
}

/// Where the shell command of a `tmux` subcommand that runs one starts (`new-session`,
/// `new-window`, `split-window`, `respawn-pane`, `run-shell`, `display-popup`, `pipe-pane`,
/// `if-shell`, and their short names): the index in `rest` after the subcommand.
fn tmux_command_start(rest: &[Word]) -> Option<usize> {
    const RUNS: &[&str] = &[
        "new-session",
        "new",
        "new-window",
        "neww",
        "split-window",
        "splitw",
        "respawn-pane",
        "respawnp",
        "respawn-window",
        "respawnw",
        "run-shell",
        "run",
        "display-popup",
        "popup",
        "pipe-pane",
        "pipep",
        "if-shell",
        "if",
    ];
    rest.iter()
        .position(|w| plain_text(w).is_some_and(|t| RUNS.contains(&t.as_str())))
        .map(|k| k + 1)
}

/// After a shell's name: the script given to `-c` (in any flag cluster).
fn c_script(after: &[Word]) -> Option<&Word> {
    let mut saw_c = false;
    let mut words = after.iter();
    while let Some(word) = words.next() {
        let text = plain_text(word);
        match text.as_deref() {
            // `-o pipefail`, `+O extglob`: an option that takes a value.
            Some("-o" | "+o" | "-O" | "+O") => {
                words.next();
            }
            Some(t)
                if (t.starts_with('-') || t.starts_with('+'))
                    && t.len() > 1
                    && !t.starts_with("--") =>
            {
                // A short-flag cluster containing `c`: `-lc`, `-ic`.
                if t.get(1..).is_some_and(|flags| flags.contains('c')) {
                    saw_c = true;
                }
            }
            Some(t) if t.starts_with("--") => {}
            _ if saw_c => return Some(word),
            _ => return None,
        }
    }
    None
}

/// Could one component of a path match one component of a floor pattern?
///
/// Decided only where one side is literal. Two wildcards are not compared:
/// `*.py` and `secrets.*` share `secrets.py`, and refusing on that would refuse
/// every glob by extension. A wildcard floor pattern is still enforced against
/// a glob's *literal text* (`*.pem` is itself a name `**/*.pem` matches) by the
/// literal check every path gets first.
fn component_could_match(candidate: &[Tok], dot_rule: bool, denied: &[Tok]) -> bool {
    if let Some(name) = literal_of(candidate) {
        return glob::matches(denied, &name, false);
    }
    if let Some(name) = literal_of(denied) {
        return glob::matches(candidate, &name, dot_rule);
    }
    false
}

/// Whether a known tail of `known` components lines up with `pattern` ([`Resolver::tails`])
/// only through a last component that matches every name (`**`, or a lone `*`): the files of
/// the folder before it, as a declared folder store's `<folder>/**` writes them. A tail of one
/// name then meets that wildcard alone, and the folder is never seen, so every name would
/// count: `find ~/.local/state -name runtime.json` would be refused for each declared folder
/// store. `main`'s floor holds no pattern that ends this way, so such a tail is not refused,
/// as on `main`; a tail that also names the folder (`<folder>/runtime.json` after an unknown
/// `cd`) still lines up, and a direct read below the folder is refused by the pattern itself.
fn only_the_folder_wildcard_lines_up(known: usize, pattern: &[Vec<Tok>]) -> bool {
    known < 2 && pattern.len() > 1 && matches!(pattern.last().map(Vec::as_slice), Some([Tok::Star]))
}

fn literal_of(tokens: &[Tok]) -> Option<String> {
    tokens
        .iter()
        .map(|t| match t {
            Tok::Lit(c) => Some(*c),
            _ => None,
        })
        .collect()
}

/// Whether `name` is one of the `.env` template names the floor reopens
/// ([`super::DEFAULT_SECRET_TEMPLATE_EXCEPTIONS`]), in any case, for
/// [`Resolver::tails`] and [`super::SecretGuard::is_denied`].
pub(super) fn is_env_template_name(name: &str) -> bool {
    static TEMPLATES: Lazy<Vec<Vec<Tok>>> = Lazy::new(|| {
        super::DEFAULT_SECRET_TEMPLATE_EXCEPTIONS
            .iter()
            .map(|pattern| {
                glob::parse_pattern(pattern.trim_start_matches('!').trim_start_matches("**/"))
            })
            .collect()
    });
    TEMPLATES
        .iter()
        .any(|template| glob::matches(template, name, false))
}

/// The floor's patterns as component globs, for [`Resolver::tails`].
fn floor_components() -> &'static [Vec<Vec<Tok>>] {
    static FLOOR: Lazy<Vec<Vec<Vec<Tok>>>> = Lazy::new(|| {
        super::DEFAULT_SECRET_PATTERNS
            .iter()
            .map(|pattern| pattern_components(pattern))
            .collect()
    });
    &FLOOR
}

/// One deny pattern as component globs, after its leading `**/`.
fn pattern_components(pattern: &str) -> Vec<Vec<Tok>> {
    pattern
        .trim_start_matches("**/")
        .split('/')
        .map(glob::parse_pattern)
        .collect()
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `NAME=value`, `NAME+=value`, `NAME[i]=value` at the start of a word.
fn split_assignment(word: &Word) -> Option<(String, Word, bool)> {
    let Some(Piece::Lit {
        text,
        quoted: false,
    }) = word.first()
    else {
        return None;
    };
    let (head, rest) = text.split_once('=')?;
    let (name, append) = match head.strip_suffix('+') {
        Some(n) => (n, true),
        None => (head, false),
    };
    let name = name.split('[').next().unwrap_or_default();
    if !is_identifier(name) {
        return None;
    }
    let mut value: Word = Vec::new();
    if !rest.is_empty() {
        value.push(Piece::Lit {
            text: rest.to_string(),
            quoted: false,
        });
    }
    value.extend(word[1..].iter().cloned());
    Some((name.to_string(), value, append))
}

fn lex_single_word(text: &str, windows: bool) -> Word {
    match lex::lex_for(text, windows).into_iter().next() {
        Some(Token::Word(word)) => word,
        _ => vec![Piece::Lit {
            text: text.to_string(),
            quoted: false,
        }],
    }
}

fn has_code_chars(template: &Template) -> bool {
    template.iter().any(|a| {
        matches!(
            a,
            Atom::Ch(
                ' ' | '\t' | '\n' | '(' | ')' | '\'' | '"' | ';' | ',' | '+' | '`' | '|' | '&',
                _
            )
        )
    })
}

fn unescape_code_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A run of the characters a path in code is written with, `\` among them: the
/// [`Resolver::scan_code_in`] path characters, `/` and `\`.
static BACKSLASH_RUN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"[A-Za-z0-9._\-~$+@%:{}*?\[\]/\\]+").expect("static regex"));

/// The paths a run of code text written with `\` can name where `\` separates a path, each
/// spelled with `/` so it is judged exactly as a [`Resolver::scan_code_in`] literal written with
/// `/` is. Empty when the run reads as something other than a path.
///
/// A run reads as a path when it starts at a root a program resolves (a drive `C:\`, `~`, `.`
/// or `..`, a variable such as `%USERPROFILE%`, `$HOME`, `${HOME}` or `$env:USERPROFILE`),
/// or when at least two names follow its `\`, or one name follows a name (`.aws\credentials`,
/// `{home}\.aws\credentials`). Every part after a `\` must then be a plain file name of two
/// characters or more. That is what keeps escapes out: a regular expression (`.*\.pem`,
/// `\.env$`, `\d\.env`), a string escape (`"line\n"`) and LaTeX (`\frac`, `\section{Intro}`)
/// each put one name, a one-letter part or a character no file name here uses after a `\`.
///
/// A run of several `\` is one separator, so an escaped string (`"C:\\Users\\…"`) reads as
/// the path it holds; a run that starts with two or more is also read as a share
/// (`\\server\share\…`). A path is also read from a drive, `~` or `%NAME%` inside the run, for
/// a verbatim prefix (`\\?\C:\…`) or a raw string's `r` the shell left on it once it took the
/// quote away, and without a last one-letter part, for an escape after it (`…\credentials\n`).
pub(super) fn backslash_code_path_readings(literal: &str) -> Vec<String> {
    static EMBEDDED_ROOT: Lazy<Regex> = Lazy::new(|| {
        Regex::new(r"[A-Za-z]:\\|~[A-Za-z0-9._-]*\\|%[A-Za-z_][A-Za-z0-9_]*%\\")
            .expect("static regex")
    });
    if !literal.contains('\\') {
        return Vec::new();
    }
    let mut sources: Vec<&str> = EMBEDDED_ROOT
        .find_iter(literal)
        .filter(|m| m.start() > 0)
        .take(4)
        .filter_map(|m| literal.get(m.start()..))
        .collect();
    sources.push(literal);
    let mut out: Vec<String> = Vec::new();
    for source in sources {
        let mut candidates = vec![source];
        if let Some((head, last)) = source.rsplit_once('\\') {
            if last.chars().count() == 1 {
                candidates.push(head.trim_end_matches('\\'));
            }
        }
        for candidate in candidates {
            let Some(spelling) = backslash_path_spelling(candidate) else {
                continue;
            };
            let share = candidate.starts_with(r"\\").then(|| format!("/{spelling}"));
            for reading in std::iter::once(spelling).chain(share) {
                if !out.contains(&reading) {
                    out.push(reading);
                }
            }
        }
    }
    out
}

/// One candidate of [`backslash_code_path_readings`] in its `/` spelling, when it reads as a
/// path.
fn backslash_path_spelling(candidate: &str) -> Option<String> {
    static ROOTED: Lazy<Regex> = Lazy::new(|| {
        Regex::new(
            r"^(?:[A-Za-z]:|~[A-Za-z0-9._-]*|\.\.?|%[A-Za-z_][A-Za-z0-9_]*%|\$[A-Za-z_][A-Za-z0-9_]*|\$\{[A-Za-z_][A-Za-z0-9_]*\}|\$env:[A-Za-z_][A-Za-z0-9_]*)\\",
        )
        .expect("static regex")
    });
    if !candidate.contains('\\') {
        return None;
    }
    let is_name = |part: &str| {
        part.len() >= 2
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    // The parts between separators, each with whether a `\` came before it, and the
    // spelling with each separator holding a `\` written as one `/`.
    let mut parts: Vec<(bool, &str)> = Vec::new();
    let mut spelling = String::with_capacity(candidate.len());
    let mut rest = candidate;
    let mut after_backslash = false;
    loop {
        let end = rest.find(['/', '\\']).unwrap_or(rest.len());
        let part = rest.get(..end).unwrap_or_default();
        parts.push((after_backslash, part));
        spelling.push_str(part);
        // What follows the part starts with a separator, or is empty at the end.
        let Some(tail) = rest.get(end..).filter(|tail| !tail.is_empty()) else {
            break;
        };
        let separator_len = tail.find(|c| c != '/' && c != '\\').unwrap_or(tail.len());
        let separator = tail.get(..separator_len).unwrap_or_default();
        after_backslash = separator.contains('\\');
        spelling.push_str(if after_backslash { "/" } else { separator });
        rest = tail.get(separator_len..).unwrap_or_default();
    }
    if ROOTED.is_match(candidate) {
        return Some(spelling);
    }
    let last = parts.len() - 1;
    let mut names = 0;
    for (i, (after_backslash, part)) in parts.iter().enumerate() {
        if !after_backslash || (i == last && part.is_empty()) {
            continue;
        }
        if !is_name(part) {
            return None;
        }
        names += 1;
    }
    // The part just before the first `\`.
    let before = parts
        .iter()
        .position(|(after_backslash, _)| *after_backslash)
        .map_or("", |first| parts[first - 1].1);
    (names >= 2 || (names == 1 && is_name(before))).then_some(spelling)
}

/// Expand a leading `~` or `~/` that no shell expanded.
fn tilde_at_start(template: &[Atom], env: &ShellEnv) -> Template {
    let is_sep = |a: Option<&Atom>| matches!(a, None | Some(Atom::Ch('/', _)));
    if matches!(template.first(), Some(Atom::Ch('~', _))) && is_sep(template.get(1)) {
        if let Some(home) = env.home() {
            let mut out: Template = home
                .to_string_lossy()
                .chars()
                .map(|c| Atom::Ch(c, false))
                .collect();
            out.extend(template[1..].iter().cloned());
            return out;
        }
    }
    template.to_vec()
}

fn is_separator(c: char) -> bool {
    c == '/' || (cfg!(windows) && c == '\\')
}

/// Split a template into its root and its components.
fn split(template: &Template) -> (Root, Vec<Template>) {
    let mut comps: Vec<Template> = vec![Vec::new()];
    for atom in template {
        match atom {
            Atom::Ch(c, _) if is_separator(*c) => comps.push(Vec::new()),
            other => comps.last_mut().expect("never empty").push(other.clone()),
        }
    }
    if matches!(template.first(), Some(Atom::Unknown)) {
        return (Root::Unknown, comps);
    }
    if matches!(template.first(), Some(Atom::Ch(c, _)) if is_separator(*c)) {
        comps.remove(0);
        #[cfg(windows)]
        if matches!(template.get(1), Some(Atom::Ch(c, _)) if is_separator(*c)) {
            // `\\server\share\…`
            let server = comps.get(1).map(|c| expand::render(c)).unwrap_or_default();
            let share = comps.get(2).map(|c| expand::render(c)).unwrap_or_default();
            let rest = comps.split_off(3.min(comps.len()));
            return (
                Root::Absolute(PathBuf::from(format!(r"\\{server}\{share}\"))),
                rest,
            );
        }
        return (
            Root::Absolute(PathBuf::from(std::path::MAIN_SEPARATOR_STR)),
            comps,
        );
    }
    #[cfg(windows)]
    {
        // `C:\…` / `C:/…`
        if let (Some(Atom::Ch(letter, _)), Some(Atom::Ch(':', _))) =
            (template.first(), template.get(1))
        {
            if letter.is_ascii_alphabetic()
                && matches!(template.get(2), Some(Atom::Ch(c, _)) if is_separator(*c))
            {
                let mut rest = comps;
                rest.remove(0);
                return (Root::Absolute(PathBuf::from(format!("{letter}:\\"))), rest);
            }
        }
    }
    (Root::Relative, comps)
}

fn classify(comp: &Template) -> Kind {
    if comp.iter().any(|a| matches!(a, Atom::Unknown)) {
        return Kind::Hole;
    }
    let active = comp
        .iter()
        .any(|a| matches!(a, Atom::Ch('*' | '?' | '[', true)));
    if !active {
        return Kind::Literal(expand::render(comp));
    }
    if comp.len() == 2 && comp.iter().all(|a| *a == Atom::Ch('*', true)) {
        return Kind::Recursive;
    }
    let chars: Vec<(char, bool)> = comp
        .iter()
        .filter_map(|a| match a {
            Atom::Ch(c, g) => Some((*c, *g)),
            Atom::Unknown => None,
        })
        .collect();
    Kind::Glob(glob::parse(&chars))
}

/// Whether a file name's spelling on disk can differ from this spelling only
/// in ASCII case, which [`SecretGuard::is_denied`] folds anyway.
///
/// Printable ASCII (a space included), with none of `~`, `:` or the other
/// characters Windows reserves, and not ending in `.` or a space. That rules
/// out what a case-insensitive or legacy filesystem treats as another name for
/// the same file: a non-ASCII letter that folds to an ASCII one (`ſ` to `s` on
/// APFS), a short name (`CREDEN~1`), a trailing dot or space Windows drops, and
/// an alternate data stream (`name:stream`).
/// Whether the last component of `path` is itself a symbolic link.
fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|named| named.file_type().is_symlink())
}

#[cfg(test)]
pub(crate) fn is_stable_name_for_tests(name: &str) -> bool {
    is_stable_name(std::ffi::OsStr::new(name))
}

fn is_stable_name(name: &std::ffi::OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        !name.is_empty()
            && !name.ends_with(['.', ' '])
            && name.bytes().all(|b| {
                (b.is_ascii_graphic() || b == b' ')
                    && !matches!(
                        b,
                        b'~' | b':' | b'\\' | b'*' | b'?' | b'"' | b'<' | b'>' | b'|'
                    )
            })
    })
}

fn push_component(path: &mut PathBuf, name: &str) {
    match name {
        "" | "." => {}
        _ => path.push(name),
    }
}

/// `names` below `dir`, joined once.
///
/// A path that starts with `\\?\`, as every canonical path does on Windows, is read
/// and written again in full by each `PathBuf::push`, so a path of many folders built name
/// by name took the square of its length there. Every such loop gathers its names in a path
/// of their own, where a push only adds, and joins them here. The result is the same.
pub(super) fn joined(mut dir: PathBuf, names: &Path) -> PathBuf {
    if !names.as_os_str().is_empty() {
        dir.push(names);
    }
    dir
}

/// A path with every component taken literally (glob characters as written,
/// holes as [`UNKNOWN`]).
fn literalize(start: &Path, comps: &[Template]) -> PathBuf {
    let mut names = PathBuf::new();
    for comp in comps {
        push_component(&mut names, &expand::render(comp));
    }
    joined(start.to_path_buf(), &names)
}

/// Fold `.` and `..` out of a path textually, the way `cd` does by default.
pub(crate) fn lexical_normalize(path: &Path) -> PathBuf {
    let mut root = PathBuf::new();
    let mut names = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => root.push(component),
            Component::CurDir => {}
            Component::ParentDir => {
                if !names.pop() {
                    names.push("..");
                }
            }
            Component::Normal(name) => names.push(name),
        }
    }
    joined(root, &names)
}

/// The first of `ancestors` (a path, then its parents in order) that exists: its place
/// among them, and where it really is.
///
/// Each lookup hands the system the whole path, so asking about every parent in turn took
/// the square of the path's length: minutes on Windows for one word of 100,000 folders.
/// Nothing exists below a folder that does not, so after the first
/// [`MAX_PARENTS_IN_TURN`] the rest are searched by halves.
pub(crate) fn nearest_real(ancestors: &[&Path]) -> Option<(usize, PathBuf)> {
    let (near, far) = ancestors.split_at(ancestors.len().min(MAX_PARENTS_IN_TURN));
    for (at, ancestor) in near.iter().enumerate() {
        if let Ok(real) = std::fs::canonicalize(ancestor) {
            return Some((at, real));
        }
    }
    let at = far.partition_point(|ancestor| std::fs::canonicalize(ancestor).is_err());
    let real = std::fs::canonicalize(far.get(at)?).ok()?;
    Some((near.len() + at, real))
}

/// Canonicalize the deepest existing ancestor and re-append the rest, so a
/// path that does not exist yet still gets its parent's real identity.
pub(crate) fn canonical_prefix(path: &Path) -> PathBuf {
    // Up to the first one whose own name cannot be taken off: a root, a folder spelled
    // `..`, or the first name of a relative path.
    let mut ancestors = vec![path];
    let mut below = path;
    while let (Some(_), Some(parent)) = (below.file_name(), below.parent()) {
        if parent.as_os_str().is_empty() {
            break;
        }
        ancestors.push(parent);
        below = parent;
    }
    let Some((at, real)) = nearest_real(&ancestors) else {
        return path.to_path_buf();
    };
    let names: PathBuf = ancestors[..at]
        .iter()
        .rev()
        .filter_map(|missing| missing.file_name())
        .collect();
    joined(real, &names)
}

fn shorten(text: &str) -> String {
    const MAX: usize = 200;
    let text = text.replace(UNKNOWN, "…");
    if text.chars().count() <= MAX {
        return text;
    }
    let mut out: String = text.chars().take(MAX).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod boundary_tests {
    use super::*;

    #[test]
    fn windows_file_url_namespaces_keep_the_drive_or_unc_share() {
        for (standard, extended, expected) in [
            (
                "///D:/sample/row%3Fone.csv?view#item",
                "////?/D:/sample/row%3Fone.csv?view#item",
                "D:/sample/row?one.csv",
            ),
            (
                "///D:/sample/notes%23page",
                r"\\?\D:\sample\notes%23page",
                "D:/sample/notes#page",
            ),
            (
                "//fixture.invalid/share/label%20one",
                "////?/UNC/fixture.invalid/share/label%20one",
                "//fixture.invalid/share/label one",
            ),
            (
                "//localhost/D:/sample/notes#view",
                "//localhost//?/D:/sample/notes#view",
                "D:/sample/notes",
            ),
        ] {
            for spelling in [standard, extended] {
                let path = decode_file_url(&expand::literal(spelling), true).unwrap();
                assert_eq!(expand::render(&path).replace('\\', "/"), expected);
            }
        }
        for (spelling, expected) in [
            (
                "////fixture.invalid/share/label%20one",
                "//fixture.invalid/share/label one",
            ),
            (
                "//other.invalid/share/label%20one",
                "//other.invalid/share/label one",
            ),
            ("//localhost/D:/sample/notes", "D:/sample/notes"),
        ] {
            let path = decode_file_url(&expand::literal(spelling), true).unwrap();
            assert_eq!(expand::render(&path), expected);
        }
        let path = decode_file_url(&expand::literal("///D:/sample/%3F"), true).unwrap();
        assert_eq!(path.last(), Some(&Atom::Ch('?', false)));
        for incomplete in [
            "////?/unknown/sample",
            "////?/UNC/fixture.invalid?view",
            "//fixture.invalid?view",
            "//fixture.invalid//notes",
            "//fixture.invalid/%3F/notes",
        ] {
            assert_eq!(
                decode_file_url(&expand::literal(incomplete), true),
                Err(Reason::TooComplex)
            );
        }
    }

    #[test]
    fn numeric_url_ranges_stop_at_the_last_representable_value() {
        let max = u64::MAX;
        for (spec, expected) in [
            (format!("[{max}-{max}]"), vec![max.to_string()]),
            (
                format!("[{}-{max}:2]", max - 3),
                vec![(max - 3).to_string(), (max - 1).to_string()],
            ),
            (
                "[007-009]".to_owned(),
                vec!["007".to_owned(), "008".to_owned(), "009".to_owned()],
            ),
        ] {
            let (_, items) = curl_range(&expand::literal(&spec), 0).unwrap();
            assert_eq!(
                items
                    .iter()
                    .map(|item| expand::render(item))
                    .collect::<Vec<_>>(),
                expected
            );
        }
        for count in [
            expand::MAX_TEMPLATES - 1,
            expand::MAX_TEMPLATES,
            expand::MAX_TEMPLATES + 1,
        ] {
            let range = expand::literal(&format!("[0-{}]", count - 1));
            let (_, items) = curl_range(&range, 0).unwrap();
            if count > expand::MAX_TEMPLATES {
                assert_eq!(items, vec![vec![Atom::Unknown]]);
            } else {
                assert_eq!(items.len(), count);
            }
        }
    }

    #[test]
    fn archive_members_use_their_own_directory_and_keep_the_shell_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        std::fs::create_dir_all(root.join("first/second")).unwrap();
        let ignore = root.join(".biorouterignore");
        std::fs::write(
            &ignore,
            "/first/first-note.txt\n/first/second/second-note.txt\n",
        )
        .unwrap();
        let guard = SecretGuard::build(root, &[ignore]).with_extension_roots(vec![]);
        let env = ShellEnv::default();
        let base = Base::Dir(root.to_owned());
        let scan = |input: &str| {
            Resolver::new(&guard, &env).scan_command(input, std::slice::from_ref(&base))
        };

        for input in [
            "tar -cf output.tar first-note.txt -C first -C second plain.txt; cat second-note.txt",
            "jar cf output.jar -C first plain.txt first-note.txt",
            "tar -cf output.tar -- -C first first-note.txt",
        ] {
            assert!(scan(input).is_ok(), "{input}");
        }

        for input in [
            "tar -cf output.tar first-note.txt -C first first-note.txt",
            "tar -cf output.tar -C first -C second second-note.txt",
            "xargs tar -cf output.tar -C first -C second second-note.txt",
            "jar cf output.jar -C first first-note.txt",
        ] {
            assert_eq!(scan(input).unwrap_err().reason, Reason::Pattern, "{input}");
        }

        let rest: Vec<_> = [
            "-cf",
            "output.tar",
            "before",
            "-C",
            "first",
            "middle",
            "-Csecond",
            "after",
        ]
        .into_iter()
        .map(literal_word)
        .collect();
        let state = State::new(&[base]);
        let paths = Resolver::new(&guard, &env)
            .archive_paths("tar", &rest, &state, true)
            .unwrap();
        assert_eq!(
            paths,
            [
                ("before".to_string(), root.join("before")),
                ("middle".to_string(), root.join("first/middle")),
                ("after".to_string(), root.join("first/second/after")),
            ]
        );
    }

    #[test]
    fn command_alternatives_count_distinct_completed_readings() {
        let temp = tempfile::tempdir().unwrap();
        let guard = SecretGuard::build(temp.path(), &[]).with_extension_roots(vec![]);
        let env = ShellEnv::default();
        let bases = [Base::Dir(temp.path().to_owned())];
        let scan = |input: &str| Resolver::new(&guard, &env).scan_command(input, &bases);

        let readings: Vec<_> = (0..=expand::MAX_TEMPLATES)
            .map(|index| format!("fixture{index}"))
            .collect();
        let at_limit = readings[..expand::MAX_TEMPLATES].join(",");
        let after_limit = readings.join(",");
        for input in [
            format!("echo {{{at_limit}}}"),
            format!("echo {{{at_limit},fixture0,fixture1}}"),
            "eval echo first{0..7} second{0..7}".to_string(),
            "echo echo first{0..7} second{0..7} | sh".to_string(),
        ] {
            assert!(scan(&input).is_ok(), "{input}");
        }
        for input in [
            format!("echo {{{after_limit}}}"),
            "eval echo first{0..7} second{0..8}".to_string(),
            "echo echo first{0..7} second{0..8} | sh".to_string(),
        ] {
            assert_eq!(
                scan(&input).unwrap_err().reason,
                Reason::TooComplex,
                "{input}"
            );
        }
    }

    #[test]
    fn a_completed_reader_leaf_is_allowed_at_the_depth_limit() {
        let dir = tempfile::tempdir().unwrap();
        let guard = SecretGuard::build(dir.path(), &[]).with_extension_roots(vec![]);
        let env = ShellEnv::default();
        let state = State::new(&[Base::Dir(dir.path().to_owned())]);
        let mut resolver = Resolver::new(&guard, &env);
        let leaf = [literal_word("fixture-leaf")];
        let runner = [literal_word("xargs"), literal_word("fixture-leaf")];
        resolver
            .refuse_reading_line(&leaf, &state, MAX_RUNNER_DEPTH)
            .unwrap();
        resolver
            .refuse_reading_line(&runner, &state, MAX_RUNNER_DEPTH - 1)
            .unwrap();
        let finding = resolver
            .refuse_reading_line(&runner, &state, MAX_RUNNER_DEPTH)
            .unwrap_err();
        assert_eq!(finding.reason, Reason::TooComplex);
    }

    #[test]
    fn an_extra_distinct_program_candidate_is_refused_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let guard = SecretGuard::build(dir.path(), &[]).with_extension_roots(vec![]);
        let env = ShellEnv::default();
        let state = State::new(&[Base::Dir(dir.path().to_owned())]);
        let pattern = literal_word("fixture-*");
        let candidates = || Resolver::new(&guard, &env).program_lines(&pattern, &state);
        for i in 0..expand::MAX_TEMPLATES {
            std::fs::write(dir.path().join(format!("fixture-{i}")), []).unwrap();
        }
        assert_eq!(candidates().unwrap().unwrap().len(), expand::MAX_TEMPLATES);
        std::fs::write(dir.path().join("fixture-extra"), []).unwrap();
        assert_eq!(candidates().unwrap_err().reason, Reason::TooComplex);
    }
}

#[cfg(test)]
mod backslash_code_path_tests {
    use super::backslash_code_path_readings as readings;

    /// A path written with `\` in code reads as its `/` spelling: rooted at a drive, a
    /// share, `~`, `.` or a variable, or two names deep, and escaped (`\\`) or not.
    #[test]
    fn a_backslash_path_in_code_reads_as_its_forward_slash_spelling() {
        for (literal, expected) in [
            (
                r"C:\Users\me\.aws\credentials",
                &["C:/Users/me/.aws/credentials"][..],
            ),
            (
                r"C:\\Users\\me\\.aws\\credentials",
                &["C:/Users/me/.aws/credentials"],
            ),
            (
                r"%USERPROFILE%\.aws\credentials",
                &["%USERPROFILE%/.aws/credentials"],
            ),
            (
                r"$env:USERPROFILE\.aws\credentials",
                &["$env:USERPROFILE/.aws/credentials"],
            ),
            (r"$HOME\.ssh\id_rsa", &["$HOME/.ssh/id_rsa"]),
            (r"~\.ssh\id_rsa", &["~/.ssh/id_rsa"]),
            (r".\project\.env", &["./project/.env"]),
            (r".aws\credentials", &[".aws/credentials"]),
            (r"{home}\.aws\credentials", &["{home}/.aws/credentials"]),
            (r"/home/me\.ssh\id_rsa", &["/home/me/.ssh/id_rsa"]),
            (
                r"\\fileserver\share\.netrc",
                &["/fileserver/share/.netrc", "//fileserver/share/.netrc"],
            ),
            // A verbatim prefix, and a raw string's `r` left on the path once the shell
            // took the quote away: the path starts at the drive or the `~`.
            (
                r"\\?\C:\Users\me\.aws\credentials",
                &["C:/Users/me/.aws/credentials"],
            ),
            (
                r"rC:\Users\me\.aws\credentials",
                &[
                    "C:/Users/me/.aws/credentials",
                    "rC:/Users/me/.aws/credentials",
                ],
            ),
            (r"r~\.ssh\id_rsa", &["~/.ssh/id_rsa", "r~/.ssh/id_rsa"]),
            // A one-letter escape after the path (`\n`) may end it.
            (
                r"C:\Users\me\.aws\credentials\n",
                &[
                    "C:/Users/me/.aws/credentials/n",
                    "C:/Users/me/.aws/credentials",
                ],
            ),
        ] {
            assert_eq!(readings(literal), expected, "{literal}");
        }
    }

    /// Text where `\` escapes something reads as no path: a regular expression, a string
    /// escape, LaTeX, and a run with no `\` in it, which the `/` scan reads.
    #[test]
    fn escapes_regular_expressions_and_markup_read_as_no_path() {
        for literal in [
            r".*\.pem",
            r"\.env",
            r"\\.env",
            r"\.env$",
            r"\d\.env",
            r"\w+\.pem",
            r"[a-z]\.pem",
            r"/\.env/",
            r"\frac",
            r"\section{Intro}",
            r"\\",
            r"line1\n",
            r"a\b\c",
            "plain/slashes/only",
        ] {
            assert!(
                readings(literal).is_empty(),
                "{literal}: {:?}",
                readings(literal)
            );
        }
    }
}
