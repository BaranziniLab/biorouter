//! Credential rows declared as data, and the copy of the declarations channel
//! this release embeds.
//!
//! Item-specific credential stores and token commands are not compiled into the
//! guard. They travel in `landing/declarations.json`, which the BAAM build
//! writes from `landing/catalog/credentials.json` and publishes beside
//! `registry.json`. That document, not the registry, carries them because
//! registry v2 is parsed with `deny_unknown_fields`: one new key there makes
//! every released app reject the live registry.
//!
//! This module is the one parser and validator of the `credentials` field.
//! [`embedded_credential_rows`] parses the copy embedded here once per process,
//! at first use, so any reader in a process that links this crate gets those
//! rows with no call to load anything. The daemon's loader
//! (`biorouter::marketplace_declarations`) parses the live document's rows
//! through these same functions, so the two crates cannot disagree.
//!
//! The reader is tolerant where registry v2 is strict:
//!
//! - unknown fields are ignored at every level, so a newer document never
//!   breaks an older app;
//! - a row whose known fields fail the floors is dropped on its own, and the
//!   drop is logged once per process;
//! - a `format` above [`DECLARATIONS_FORMAT`] refuses the whole document, and
//!   the caller keeps its last good copy.
//!
//! The floors are held identical to the build check
//! (`landing/scripts/lib/declarations.mjs`) by one case table,
//! `landing/scripts/lib/declarations-cases.json`, which both test suites read.
//! The limits, the shared folders and the ordinary-file ceiling below are
//! pinned to that table by the tests at the end of this file.
//!
//! # The set in force
//!
//! The guard reads one set of rows, [`Declared`], built in every process at the
//! guard's first use ([`current`]) and never shrinking while the process runs:
//!
//! 1. the compiled floor ([`Declared::floor_only`]): the AWS, Azure and Google
//!    Cloud command lines' stores and the four cloud and code-host command
//!    lines' token commands, as rows of the same shape as any other, so one
//!    reader judges them all;
//! 2. the rows of the copy this release embeds ([`embedded_credential_rows`]);
//! 3. the rows of the last good copy on disk, when one loads;
//! 4. each row the daemon declares after a live load
//!    ([`declare_credentials`], called by `biorouter::marketplace_declarations`).
//!
//! A row a newer document no longer carries keeps applying until the process
//! ends; the next process starts from the copies on disk. Every row is checked
//! again against the floors as it is added, whoever adds it.

use std::collections::HashSet;
use std::fmt;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};

use serde_json::{json, Map, Value};

/// The declarations format this release reads.
pub const DECLARATIONS_FORMAT: u64 = 1;
/// The largest declarations document any reader accepts, live or on disk.
pub const MAX_DECLARATIONS_BYTES: usize = 1024 * 1024;
/// Where the last good copy lives, under the state folder.
pub const LAST_GOOD_SUBPATH: &str = "marketplace/declarations-last-good.json";
/// The declarations document this release shipped with.
pub static EMBEDDED_DECLARATIONS: &[u8] = include_bytes!("../../../../landing/declarations.json");

pub const MAX_ID_BYTES: usize = 128;
pub const MAX_GLOB_CHARS: usize = 256;
pub const MAX_GLOBS_PER_ROW: usize = 32;
pub const MAX_GLOB_CHARS_PER_ROW: usize = 2048;
pub const MAX_USED_BY_PER_ROW: usize = 64;
pub const MAX_TOKEN_COMMANDS_PER_ROW: usize = 16;
pub const MAX_PROGRAMS_PER_COMMAND: usize = 16;
pub const MAX_PROGRAM_CHARS: usize = 64;
pub const MAX_PATH_LEVELS: usize = 4;
pub const MAX_PATH_WORDS: usize = 8;
pub const MAX_WORD_CHARS: usize = 64;
pub const MAX_FLAG_NAMES: usize = 8;

/// Folders many tools share. They do not count toward a store glob's anchor,
/// so `**/.config/*` cannot pass as specific.
pub const SHARED_FOLDERS: &[&str] = &[
    ".config",
    ".local",
    ".cache",
    "share",
    "state",
    "Library",
    "Application Support",
    "Preferences",
    "AppData",
    "Roaming",
    "Local",
];

/// A fixture home of files that are never credentials, across macOS, Linux and
/// Windows layouts. A declared store glob that matches one of them, or a
/// folder above one, is dropped: that catches what a shape rule cannot, such
/// as a glob naming an example environment file.
pub const ORDINARY_FILES: &[&str] = &[
    "project/package.json",
    "project/package-lock.json",
    "project/config.json",
    "project/settings.json",
    "project/.env.example",
    "project/README.md",
    "project/Cargo.toml",
    "project/pyproject.toml",
    "project/tsconfig.json",
    "project/.gitignore",
    "project/.editorconfig",
    "project/.prettierrc",
    "project/.vscode/settings.json",
    "project/.vscode/extensions.json",
    "project/.github/workflows/ci.yml",
    "project/src/main.rs",
    "project/docs/index.md",
    "project/data/results.csv",
    "project/config/settings.yaml",
    "project/node_modules/example-lib/package.json",
    "project/.venv/pyvenv.cfg",
    ".gitignore",
    ".editorconfig",
    ".bashrc",
    ".bash_profile",
    ".zshrc",
    ".profile",
    ".vimrc",
    ".tmux.conf",
    ".config/git/ignore",
    ".config/fish/config.fish",
    ".config/nvim/init.lua",
    ".config/starship.toml",
    ".config/example-app/config.json",
    ".local/share/applications/mimeapps.list",
    ".local/state/example-app/history.json",
    ".cache/example-app/index.json",
    "Library/Preferences/example.app.plist",
    "Library/Application Support/Code/User/settings.json",
    "Library/Application Support/example-app/config.json",
    "AppData/Roaming/Code/User/settings.json",
    "AppData/Roaming/example-app/settings.json",
    "AppData/Local/Temp/install.log",
    "Documents/notes.txt",
    "Downloads/archive.zip",
];

/// One credential row: the stores a command line tool keeps its sign-in in,
/// and the commands that print its token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRow {
    pub id: String,
    pub used_by: Vec<String>,
    pub stores: Vec<String>,
    pub token_commands: Vec<TokenCommand>,
}

/// A command that prints a token: one of `programs`, then one word from each
/// level of `path` in order, and, when `flag` is given, that flag set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenCommand {
    pub programs: Vec<String>,
    pub path: Vec<Vec<String>>,
    pub flag: Option<Flag>,
}

/// A flag a token command needs, by any of its names (written without dashes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flag {
    pub names: Vec<String>,
    pub boolean: bool,
}

/// Why a whole document is not loaded. Its reason is the word the shared case
/// table uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentRefusal {
    TooLarge,
    Json,
    Document,
    Format,
    FormatTooNew,
    Extensions,
    ToolKinds,
    Credentials,
}

impl DocumentRefusal {
    pub fn reason(self) -> &'static str {
        match self {
            Self::TooLarge => "too-large",
            Self::Json => "json",
            Self::Document => "document",
            Self::Format => "format",
            Self::FormatTooNew => "format-too-new",
            Self::Extensions => "extensions",
            Self::ToolKinds => "tool_kinds",
            Self::Credentials => "credentials",
        }
    }
}

impl fmt::Display for DocumentRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::TooLarge => "the declarations document is larger than 1 MiB",
            Self::Json => "the declarations document is not JSON",
            Self::Document => "the declarations document is not a JSON object",
            Self::Format => "the declarations document has no usable format",
            Self::FormatTooNew => {
                "the declarations document is a newer format than this release reads"
            }
            Self::Extensions => "the declarations document's extensions field is not an object",
            Self::ToolKinds => "the declarations document's tool_kinds field is not a list",
            Self::Credentials => "the declarations document's credentials field is not a list",
        };
        f.write_str(text)
    }
}

impl std::error::Error for DocumentRefusal {}

/// The top level of a declarations document, checked: a JSON object no larger
/// than [`MAX_DECLARATIONS_BYTES`], of a format this release reads, whose
/// known fields have their container types. Rows are not judged here.
pub fn parse_document(bytes: &[u8]) -> Result<Map<String, Value>, DocumentRefusal> {
    if bytes.len() > MAX_DECLARATIONS_BYTES {
        return Err(DocumentRefusal::TooLarge);
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|_| DocumentRefusal::Json)?;
    let Value::Object(document) = value else {
        return Err(DocumentRefusal::Document);
    };
    match document.get("format").and_then(Value::as_u64) {
        Some(format) if format > DECLARATIONS_FORMAT => return Err(DocumentRefusal::FormatTooNew),
        Some(format) if format >= 1 => {}
        _ => return Err(DocumentRefusal::Format),
    }
    if document.get("extensions").is_some_and(|v| !v.is_object()) {
        return Err(DocumentRefusal::Extensions);
    }
    if document.get("tool_kinds").is_some_and(|v| !v.is_array()) {
        return Err(DocumentRefusal::ToolKinds);
    }
    if document.get("credentials").is_some_and(|v| !v.is_array()) {
        return Err(DocumentRefusal::Credentials);
    }
    Ok(document)
}

/// The credential rows of a checked document that pass the floors. Each row
/// that fails them is dropped on its own and logged once.
pub fn credential_rows(document: &Map<String, Value>) -> Vec<CredentialRow> {
    let Some(Value::Array(rows)) = document.get("credentials") else {
        return Vec::new();
    };
    rows.iter()
        .enumerate()
        .filter_map(|(index, value)| match credential_row_from_value(value) {
            Ok(row) => Some(row),
            Err(reason) => {
                log_dropped_once("credentials", &row_key(value, index), reason);
                None
            }
        })
        .collect()
}

/// The rows of the copy this release embeds, parsed once per process at first
/// use. Active in every process that links the guard, with no call needed.
pub fn embedded_credential_rows() -> &'static [CredentialRow] {
    static ROWS: LazyLock<Vec<CredentialRow>> =
        LazyLock::new(|| match parse_document(EMBEDDED_DECLARATIONS) {
            Ok(document) => credential_rows(&document),
            Err(refusal) => {
                tracing::error!("the embedded declarations.json is not loaded: {refusal}");
                Vec::new()
            }
        });
    &ROWS
}

/// The id of every row of the compiled floor.
pub const FLOOR_ROW_ID: &str = "compiled-floor";
/// The catalog item the compiled floor's rows are used by: Biorouter itself.
const FLOOR_USED_BY: &str = "biorouter";
/// The most rows the set in force holds. A row past it is dropped and logged,
/// so a hostile document cannot grow the guard's matchers without limit.
pub const MAX_EFFECTIVE_ROWS: usize = 4096;

/// The account stores compiled into the guard (OP-P0-03): the AWS CLI's
/// IAM Identity Center, role and `aws login` caches, the Azure CLI's token
/// caches and service principal secrets, and the Google Cloud CLI's sign-ins.
/// `DEFAULT_SECRET_PATTERNS` carries each of them too, a test holds that, and
/// this row repeats them so the floor is a row like any declared one.
pub const FLOOR_STORES: &[&str] = &[
    "**/.aws/sso/cache",
    "**/.aws/sso/cache/**",
    "**/.aws/cli/cache",
    "**/.aws/cli/cache/**",
    "**/.aws/login/cache",
    "**/.aws/login/cache/**",
    "**/.azure/msal_token_cache.*",
    "**/.azure/service_principal_entries.*",
    "**/.azure/accesstokens.json",
    "**/gcloud/credentials.db",
    "**/gcloud/access_tokens.db",
    "**/gcloud/application_default_credentials.json",
    "**/gcloud/legacy_credentials",
    "**/gcloud/legacy_credentials/**",
];

/// The token commands compiled into the guard: the Google Cloud CLI's
/// `auth print-access-token`, `auth print-identity-token`, their
/// `application-default` forms and `config config-helper`, each also on a
/// release track (`gcloud beta auth print-access-token`); the AWS CLI's
/// `configure export-credentials`; the Azure CLI's `account get-access-token`;
/// and the GitHub CLI's `auth token`, and `auth status` with `--show-token`
/// (`-t`).
fn floor_token_commands() -> Vec<TokenCommand> {
    const TRACKS: &[&str] = &["alpha", "beta", "preview"];
    const PRINTS: &[&str] = &["print-access-token", "print-identity-token"];
    fn command(program: &str, path: &[&[&str]], flag: Option<Flag>) -> TokenCommand {
        TokenCommand {
            programs: vec![program.to_string()],
            path: path
                .iter()
                .map(|level| level.iter().map(|word| word.to_string()).collect())
                .collect(),
            flag,
        }
    }
    let mut commands = Vec::new();
    for path in [
        &[&["auth"][..], PRINTS][..],
        &[&["auth"][..], &["application-default"][..], PRINTS][..],
        &[&["config"][..], &["config-helper"][..]][..],
    ] {
        commands.push(command("gcloud", path, None));
        let mut on_a_track: Vec<&[&str]> = vec![TRACKS];
        on_a_track.extend_from_slice(path);
        commands.push(command("gcloud", &on_a_track, None));
    }
    commands.push(command(
        "aws",
        &[&["configure"], &["export-credentials"]],
        None,
    ));
    commands.push(command("az", &[&["account"], &["get-access-token"]], None));
    commands.push(command("gh", &[&["auth"], &["token"]], None));
    commands.push(command(
        "gh",
        &[&["auth"], &["status"]],
        Some(Flag {
            names: vec!["show-token".to_string(), "t".to_string()],
            boolean: true,
        }),
    ));
    commands
}

/// The compiled floor as rows.
fn floor_rows() -> Vec<CredentialRow> {
    vec![CredentialRow {
        id: FLOOR_ROW_ID.to_string(),
        used_by: vec![FLOOR_USED_BY.to_string()],
        stores: FLOOR_STORES.iter().map(|glob| glob.to_string()).collect(),
        token_commands: floor_token_commands(),
    }]
}

/// The credential rows in force: the compiled floor's, then each declared row
/// in the order it was added, each kept once. See the module documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declared {
    rows: Vec<CredentialRow>,
    /// How many times the set in force has grown in this process; 0 for a set
    /// built on its own. A cached guard is stamped with it.
    generation: u64,
}

impl Declared {
    /// The compiled floor alone.
    pub fn floor_only() -> Self {
        Self {
            rows: floor_rows(),
            generation: 0,
        }
    }

    /// The set a process starts with: the floor, the rows this release embeds,
    /// and the rows of the last good copy at `last_good`, when one is given and
    /// loads. A copy that does not load is logged and the rest stand.
    pub fn at_first_use(last_good: Option<&Path>) -> Self {
        let mut set = Self::floor_only();
        set.add(embedded_credential_rows());
        if let Some(bytes) = last_good.and_then(|path| read_bounded(path, MAX_DECLARATIONS_BYTES)) {
            match parse_document(&bytes) {
                Ok(document) => {
                    set.add(&credential_rows(&document));
                }
                Err(refusal) => {
                    tracing::warn!("the last good declarations copy is not loaded: {refusal}");
                }
            }
        }
        set
    }

    /// Add each row not already held, after checking it against the floors
    /// again. Whether the set grew.
    fn add(&mut self, rows: &[CredentialRow]) -> bool {
        let mut grew = false;
        for row in rows {
            let checked = match credential_row_from_value(&row_to_value(row)) {
                Ok(checked) => checked,
                Err(reason) => {
                    log_dropped_once("credentials", &row.id, reason);
                    continue;
                }
            };
            if self.rows.contains(&checked) {
                continue;
            }
            if self.rows.len() >= MAX_EFFECTIVE_ROWS {
                log_dropped_once("credentials", &checked.id, "limit");
                continue;
            }
            self.rows.push(checked);
            grew = true;
        }
        grew
    }

    /// How many times the set in force had grown when this copy was taken.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Every row, the floor's first.
    pub fn rows(&self) -> &[CredentialRow] {
        &self.rows
    }

    /// Every store glob of every row.
    pub fn store_globs(&self) -> impl Iterator<Item = &str> {
        self.rows
            .iter()
            .flat_map(|row| row.stores.iter().map(String::as_str))
    }

    /// Every token command of every row.
    pub fn token_commands(&self) -> impl Iterator<Item = &TokenCommand> {
        self.rows.iter().flat_map(|row| row.token_commands.iter())
    }

    /// The file name of every token command's program, a program glob's last
    /// segment included, each once: what a program glob in a command could
    /// name where its folder is too large to list.
    pub fn program_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for program in self.token_commands().flat_map(|c| c.programs.iter()) {
            let name = program.rsplit('/').next().unwrap_or(program).to_string();
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }

    /// Whether any token command names its program by a path glob.
    pub fn has_program_globs(&self) -> bool {
        self.token_commands()
            .flat_map(|c| c.programs.iter())
            .any(|program| program.starts_with("**/"))
    }
}

/// The set in force in this process, built at first use from the floor, the
/// embedded rows and the last good copy under the state folder.
static EFFECTIVE: LazyLock<RwLock<Arc<Declared>>> = LazyLock::new(|| {
    let last_good = crate::paths::in_state_dir(LAST_GOOD_SUBPATH);
    RwLock::new(Arc::new(Declared::at_first_use(Some(&last_good))))
});

/// The set in force in this process. Building it is synchronous, at the
/// first call, so the first guard of a process that loads nothing (a
/// built-in server spawned on its own) already applies the embedded rows.
pub fn current() -> Arc<Declared> {
    let slot = EFFECTIVE.read().unwrap_or_else(PoisonError::into_inner);
    Arc::clone(&slot)
}

/// Add `rows` to the set in force, each checked against the floors again; a
/// row already held, or one the floors refuse, is skipped. The set never
/// shrinks. Returns whether it grew, in which case every guard built after
/// this call sees the new rows and the guard cache rebuilds what it holds.
pub fn declare_credentials(rows: &[CredentialRow]) -> bool {
    let mut slot = EFFECTIVE.write().unwrap_or_else(PoisonError::into_inner);
    let mut next = Declared::clone(&slot);
    if !next.add(rows) {
        return false;
    }
    next.generation = slot.generation.saturating_add(1);
    *slot = Arc::new(next);
    true
}

/// A row as the declarations document writes it, the inverse of
/// [`credential_row_from_value`] for a row that passes the floors. Empty
/// lists are left out, as the build writes them.
pub fn row_to_value(row: &CredentialRow) -> Value {
    let mut out = Map::new();
    out.insert("id".to_string(), Value::from(row.id.clone()));
    out.insert("used_by".to_string(), Value::from(row.used_by.clone()));
    if !row.stores.is_empty() {
        out.insert("stores".to_string(), Value::from(row.stores.clone()));
    }
    if !row.token_commands.is_empty() {
        let commands = row.token_commands.iter().map(token_command_to_value);
        out.insert(
            "token_commands".to_string(),
            Value::Array(commands.collect()),
        );
    }
    Value::Object(out)
}

fn token_command_to_value(command: &TokenCommand) -> Value {
    let mut out = Map::new();
    out.insert(
        "programs".to_string(),
        Value::from(command.programs.clone()),
    );
    if !command.path.is_empty() {
        out.insert("path".to_string(), Value::from(command.path.clone()));
    }
    if let Some(flag) = &command.flag {
        out.insert(
            "flag".to_string(),
            json!({ "names": flag.names, "boolean": flag.boolean }),
        );
    }
    Value::Object(out)
}

/// One credentials row, judged by the floors in the case table's order: row,
/// id, used_by, stores, token_commands, empty. Unknown fields are ignored.
pub fn credential_row_from_value(value: &Value) -> Result<CredentialRow, &'static str> {
    let Value::Object(row) = value else {
        return Err("row");
    };
    let id = match row.get("id") {
        Some(Value::String(id)) if is_catalog_id(id) => id.clone(),
        _ => return Err("id"),
    };
    let used_by = match row.get("used_by") {
        Some(Value::Array(items)) if !items.is_empty() && items.len() <= MAX_USED_BY_PER_ROW => {
            items
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|id| is_catalog_id(id))
                        .map(str::to_owned)
                })
                .collect::<Option<Vec<_>>>()
                .ok_or("used_by")?
        }
        _ => return Err("used_by"),
    };
    let stores = match row.get("stores") {
        None => Vec::new(),
        Some(Value::Array(items)) if items.len() <= MAX_GLOBS_PER_ROW => {
            let globs = items
                .iter()
                .map(|item| {
                    item.as_str()
                        .filter(|glob| store_glob_refusal(glob).is_none())
                        .map(str::to_owned)
                })
                .collect::<Option<Vec<_>>>()
                .ok_or("stores")?;
            if globs.iter().map(String::len).sum::<usize>() > MAX_GLOB_CHARS_PER_ROW {
                return Err("stores");
            }
            globs
        }
        Some(_) => return Err("stores"),
    };
    let token_commands = match row.get("token_commands") {
        None => Vec::new(),
        Some(Value::Array(items)) if items.len() <= MAX_TOKEN_COMMANDS_PER_ROW => items
            .iter()
            .map(|item| token_command_from_value(item).ok())
            .collect::<Option<Vec<_>>>()
            .ok_or("token_commands")?,
        Some(_) => return Err("token_commands"),
    };
    if stores.is_empty() && token_commands.is_empty() {
        return Err("empty");
    }
    Ok(CredentialRow {
        id,
        used_by,
        stores,
        token_commands,
    })
}

/// One token command, judged in the case table's order: command, programs,
/// program, flag, path. Unknown fields are ignored.
pub fn token_command_from_value(value: &Value) -> Result<TokenCommand, &'static str> {
    let Value::Object(command) = value else {
        return Err("command");
    };
    let programs = match command.get("programs") {
        Some(Value::Array(items))
            if !items.is_empty() && items.len() <= MAX_PROGRAMS_PER_COMMAND =>
        {
            items
        }
        _ => return Err("programs"),
    };
    let programs = programs
        .iter()
        .map(|item| {
            item.as_str()
                .filter(|program| program_refusal(program).is_none())
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()
        .ok_or("program")?;
    let flag = match command.get("flag") {
        None => None,
        Some(value) => Some(flag_from_value(value).ok_or("flag")?),
    };
    let path = match command.get("path") {
        None => Vec::new(),
        Some(Value::Array(levels)) if levels.len() <= MAX_PATH_LEVELS => levels
            .iter()
            .map(path_level)
            .collect::<Option<Vec<_>>>()
            .ok_or("path")?,
        Some(_) => return Err("path"),
    };
    if path.is_empty() && flag.is_none() {
        return Err("path");
    }
    Ok(TokenCommand {
        programs,
        path,
        flag,
    })
}

fn flag_from_value(value: &Value) -> Option<Flag> {
    let Value::Object(flag) = value else {
        return None;
    };
    let boolean = flag.get("boolean")?.as_bool()?;
    let Some(Value::Array(names)) = flag.get("names") else {
        return None;
    };
    if names.is_empty() || names.len() > MAX_FLAG_NAMES {
        return None;
    }
    let names = names
        .iter()
        .map(|name| {
            name.as_str()
                .filter(|name| is_flag_name(name))
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Flag { names, boolean })
}

fn path_level(value: &Value) -> Option<Vec<String>> {
    let Value::Array(words) = value else {
        return None;
    };
    if words.is_empty() || words.len() > MAX_PATH_WORDS {
        return None;
    }
    words
        .iter()
        .map(|word| {
            word.as_str()
                .filter(|word| is_path_word(word))
                .map(str::to_owned)
        })
        .collect()
}

fn starts_alphanumeric(text: &str) -> bool {
    text.bytes()
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric())
}

/// A path word: 1 to 64 characters of `[A-Za-z0-9._+-]`, starting with a
/// letter or digit.
fn is_path_word(word: &str) -> bool {
    word.len() <= MAX_WORD_CHARS
        && starts_alphanumeric(word)
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
}

/// A flag name: 1 to 64 characters of `[A-Za-z0-9-]`, starting with a letter
/// or digit.
fn is_flag_name(name: &str) -> bool {
    name.len() <= MAX_WORD_CHARS
        && starts_alphanumeric(name)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A bare program name: 1 to 64 characters of `[A-Za-z0-9._+-]`, not only dots.
fn is_bare_program(program: &str) -> bool {
    !program.is_empty()
        && program.len() <= MAX_PROGRAM_CHARS
        && program
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
        && !program.bytes().all(|b| b == b'.')
}

/// The reason a program is refused (`"program"`), or `None`. A program is a
/// bare name, or a `**/` glob with a literal folder segment and a bare name as
/// its last segment, which covers a generically named binary identified only
/// by its folder.
pub fn program_refusal(program: &str) -> Option<&'static str> {
    if is_bare_program(program) {
        return None;
    }
    if !program.starts_with("**/") {
        return Some("program");
    }
    let Ok(segments) = glob_basics(program) else {
        return Some("program");
    };
    let Some((last, folders)) = segments.split_last() else {
        return Some("program");
    };
    if folders.is_empty() || !is_bare_program(last) || folders.iter().all(|s| has_wildcard(s)) {
        return Some("program");
    }
    None
}

/// The catalog id rule, the one the registry reader applies to every id: 1 to
/// 128 bytes of `a-z`, `0-9`, `-`, `_` and `.`, starting and ending with a
/// letter or digit, with no `..`.
pub fn is_catalog_id(value: &str) -> bool {
    let edge = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    !value.is_empty()
        && value.len() <= MAX_ID_BYTES
        && value.bytes().next().is_some_and(edge)
        && value.bytes().last().is_some_and(edge)
        && !value.contains("..")
        && value.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

fn has_wildcard(segment: &str) -> bool {
    segment.bytes().any(|b| matches!(b, b'*' | b'?' | b'['))
}

/// The checks a store glob and a program glob share, in the case table's
/// order: characters, length, negation, backslash, prefix, segment, class.
/// Returns the segments after the leading `**`.
fn glob_basics(glob: &str) -> Result<Vec<&str>, &'static str> {
    if !glob.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err("characters");
    }
    if glob.len() > MAX_GLOB_CHARS {
        return Err("length");
    }
    if glob.contains('!') {
        return Err("negation");
    }
    if glob.contains('\\') {
        return Err("backslash");
    }
    let Some(rest) = glob.strip_prefix("**/") else {
        return Err("prefix");
    };
    let segments: Vec<&str> = rest.split('/').collect();
    if segments
        .iter()
        .any(|s| s.is_empty() || *s == "." || *s == "..")
    {
        return Err("segment");
    }
    if !segments.iter().all(|s| classes_close(s)) {
        return Err("class");
    }
    Ok(segments)
}

/// Every `[` in a segment closes with a `]` after at least one other character.
fn classes_close(segment: &str) -> bool {
    let bytes = segment.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if i + 1 >= bytes.len() || bytes[i + 1] == b']' {
                return false;
            }
            match bytes[i + 2..].iter().position(|&b| b == b']') {
                Some(offset) => i += 2 + offset,
                None => return false,
            }
        }
        i += 1;
    }
    true
}

/// The reason a declared store glob is refused, or `None` when it passes. The
/// reasons are the case table's: characters, length, negation, backslash,
/// prefix, segment, class, anchor and ordinary-file.
pub fn store_glob_refusal(glob: &str) -> Option<&'static str> {
    let segments = match glob_basics(glob) {
        Ok(segments) => segments,
        Err(reason) => return Some(reason),
    };
    if !anchor_holds(&segments) {
        return Some("anchor");
    }
    if ORDINARY_FILES
        .iter()
        .any(|path| glob_matches_path(glob, path))
    {
        return Some("ordinary-file");
    }
    None
}

fn is_shared_folder(segment: &str) -> bool {
    SHARED_FOLDERS
        .iter()
        .any(|folder| folder.eq_ignore_ascii_case(segment))
}

/// The anchor is the run of literal segments before the first wildcard. It
/// holds with two or more segments of which one counts, or with one counted
/// segment that starts with `.`.
fn anchor_holds(segments: &[&str]) -> bool {
    let literal: Vec<&str> = segments
        .iter()
        .take_while(|s| !has_wildcard(s))
        .copied()
        .collect();
    let counted = literal.iter().filter(|s| !is_shared_folder(s)).count();
    if literal.len() >= 2 {
        counted >= 1
    } else {
        literal.len() == 1 && counted == 1 && literal[0].starts_with('.')
    }
}

enum Token {
    Literal(u8),
    One,
    Run,
}

fn segment_tokens(pattern: &str) -> Vec<Token> {
    let bytes = pattern.as_bytes();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'*' => {
                if !matches!(tokens.last(), Some(Token::Run)) {
                    tokens.push(Token::Run);
                }
            }
            b'?' => tokens.push(Token::One),
            b'[' => match bytes
                .get(i + 2..)
                .and_then(|rest| rest.iter().position(|&b| b == b']'))
            {
                // A class matches one character, whatever it lists:
                // over-matching only refuses more.
                Some(offset) => {
                    tokens.push(Token::One);
                    i += 2 + offset;
                }
                None => tokens.push(Token::Literal(b'[')),
            },
            byte => tokens.push(Token::Literal(byte.to_ascii_lowercase())),
        }
        i += 1;
    }
    tokens
}

/// Does one glob segment match one path segment, without ASCII case?
pub fn segment_matches(pattern: &str, name: &str) -> bool {
    let tokens = segment_tokens(pattern);
    let text: Vec<u8> = name.bytes().map(|b| b.to_ascii_lowercase()).collect();
    let (mut t, mut n) = (0, 0);
    let mut star: Option<usize> = None;
    let mut mark = 0;
    while n < text.len() {
        match tokens.get(t) {
            Some(Token::One) => {
                t += 1;
                n += 1;
            }
            Some(Token::Literal(byte)) if *byte == text[n] => {
                t += 1;
                n += 1;
            }
            Some(Token::Run) => {
                star = Some(t);
                t += 1;
                mark = n;
            }
            _ => match star {
                Some(s) => {
                    t = s + 1;
                    mark += 1;
                    n = mark;
                }
                None => return false,
            },
        }
    }
    while matches!(tokens.get(t), Some(Token::Run)) {
        t += 1;
    }
    t == tokens.len()
}

/// Does `glob` match `path`, or a folder above it? A `**` segment matches zero
/// or more segments. Used for the ordinary-file ceiling only.
pub fn glob_matches_path(glob: &str, path: &str) -> bool {
    fn go(pattern: &[&str], parts: &[&str]) -> bool {
        let Some((first, rest)) = pattern.split_first() else {
            return true;
        };
        if *first == "**" {
            return go(rest, parts) || (!parts.is_empty() && go(pattern, &parts[1..]));
        }
        match parts.split_first() {
            Some((part, others)) => segment_matches(first, part) && go(rest, others),
            None => false,
        }
    }
    let pattern: Vec<&str> = glob.split('/').collect();
    let parts: Vec<&str> = path.split('/').collect();
    go(&pattern, &parts)
}

/// Does `glob` match `path` itself, a `/`-separated path, absolute or not? A
/// `**` segment matches zero or more segments and every other segment one,
/// without ASCII case. For a program glob, which names a file and never a
/// folder above it.
pub fn glob_matches_exactly(glob: &str, path: &str) -> bool {
    fn go(pattern: &[&str], parts: &[&str]) -> bool {
        let Some((first, rest)) = pattern.split_first() else {
            return parts.is_empty();
        };
        if *first == "**" {
            return go(rest, parts) || (!parts.is_empty() && go(pattern, &parts[1..]));
        }
        match parts.split_first() {
            Some((part, others)) => segment_matches(first, part) && go(rest, others),
            None => false,
        }
    }
    let pattern: Vec<&str> = glob.split('/').collect();
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    go(&pattern, &parts)
}

/// The segments a store glob names below the folder it is found in, for a
/// reader that walks folders: its segments after the leading `**/`, up to the
/// first `**`, since a folder whose whole tree is a store is the store.
pub fn store_glob_segments(glob: &str) -> Vec<&str> {
    glob.strip_prefix("**/")
        .unwrap_or(glob)
        .split('/')
        .take_while(|segment| *segment != "**")
        .collect()
}

/// A path a store glob names, relative to a home folder: the glob after its
/// `**/`, each wildcard written as `x` and each class as its first character,
/// so a test can read every declared store without naming one.
pub fn example_path(glob: &str) -> String {
    glob.strip_prefix("**/")
        .unwrap_or(glob)
        .split('/')
        .map(example_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn example_segment(segment: &str) -> String {
    if segment == "**" {
        return "x".to_string();
    }
    let mut out = String::new();
    let mut chars = segment.chars();
    while let Some(c) = chars.next() {
        match c {
            '*' | '?' => out.push('x'),
            '[' => {
                let class: String = chars.by_ref().take_while(|c| *c != ']').collect();
                match class.chars().next() {
                    Some(first) if first != '^' => out.push(first),
                    _ => out.push('x'),
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// The first of [`example_commands`]: the command line for a token command's first program.
pub fn example_command(command: &TokenCommand) -> String {
    example_commands(command)
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// The command lines a token command names, one per program in the row's order: the program
/// (a program glob written below `/opt`, as one shell word), the first word of each level of
/// its path, and its flag by its first name, so a test can run every program of every declared
/// token command without naming one.
pub fn example_commands(command: &TokenCommand) -> Vec<String> {
    let mut rest: Vec<String> = command
        .path
        .iter()
        .filter_map(|level| level.first().cloned())
        .collect();
    if let Some(name) = command.flag.as_ref().and_then(|flag| flag.names.first()) {
        let dashes = if name.len() == 1 { "-" } else { "--" };
        rest.push(format!("{dashes}{name}"));
    }
    command
        .programs
        .iter()
        .map(|program| {
            let word = match program.strip_prefix("**/") {
                Some(_) => shell_word(&format!("/opt/{}", example_path(program))),
                None => program.clone(),
            };
            std::iter::once(word)
                .chain(rest.iter().cloned())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

/// `text` as one shell word: as it is when every character is one a shell reads as itself in
/// a path, else in single quotes, each `'` written `'\''`. A program glob's folders may hold
/// blanks and other printable characters.
fn shell_word(text: &str) -> String {
    let plain = text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'/' | b'-'));
    if plain {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// A row's name for the log: its id when it has a string one, else its index.
pub fn row_key(value: &Value, index: usize) -> String {
    match value.get("id") {
        Some(Value::String(id)) => id.clone(),
        _ => index.to_string(),
    }
}

/// Log a dropped row once per process. The set is bounded, so a hostile
/// document cannot grow it without limit.
pub fn log_dropped_once(field: &str, key: &str, reason: &str) {
    const MAX_REMEMBERED: usize = 1024;
    static SEEN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
    let note = format!("{field}\u{0}{key}\u{0}{reason}");
    let Ok(mut seen) = SEEN.lock() else {
        return;
    };
    if seen.len() >= MAX_REMEMBERED || !seen.insert(note) {
        return;
    }
    tracing::warn!(
        field,
        key,
        reason,
        "a declarations row fails the floors and is dropped"
    );
}

/// The file at `path` when it exists and holds at most `limit` bytes. Reads at
/// most `limit + 1` bytes, so a planted large file costs one bounded read.
pub fn read_bounded(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod moved_entries_tests;
