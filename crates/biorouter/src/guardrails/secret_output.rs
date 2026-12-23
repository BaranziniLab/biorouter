//! Credential redaction in tool *output* (H1, defence in depth).
//!
//! `biorouter_mcp::secret_guard::SecretGuard` refuses a tool call whose
//! arguments reach a protected file. It reads text, so a path a program
//! assembles while it runs — `python -c` joining the pieces, base64, a script
//! written a turn earlier — is beyond it, and QA-C's H1 measured how quickly a
//! model finds such a spelling. This module is the second line: it recognises
//! credential *material* in what a tool returns and replaces the value before
//! any model sees it, so an unforeseen spelling still cannot hand over the
//! bytes.
//!
//! # Where it runs
//!
//! Inside the result future of `ExtensionManager::dispatch_tool_call`, the one
//! point every tool result crosses on its way to a model: the agent loop, the
//! coding-agent tool bridge (Claude Code, Codex — whose results never pass the
//! agent loop's own output guardrail), `POST /agent/call_tool`, and code
//! execution's sub-calls. Error results are redacted too: a tool
//! returns a failing script's stdout inside its error.
//!
//! It has no switch and does not read the privacy tier. The secret floor is not
//! a privacy-tier feature; it applies to every chat, and a private model has no
//! more business with the user's AWS key than a public one.
//!
//! # What it recognises
//!
//! A deliberately short list of formats that cannot be much else:
//!   * PEM / OpenSSH / PGP **private-key blocks** (the body is replaced, the
//!     BEGIN/END lines are kept so the reader knows what was there);
//!   * **AWS** access key ids (`AKIA…`, `ASIA…`), a 40-character secret next to
//!     one or under an `aws_secret_access_key`-style name, and session tokens;
//!   * the **provider-key store's own key names** (`OPENAI_API_KEY: …`,
//!     `"VERSA_AZURE_API_KEY":"…"`) and names that say they hold a secret
//!     (`*_API_KEY`, `*_TOKEN`, `*_SECRET`, `*_PASSWORD`, …), in the YAML,
//!     env and JSON shapes `secrets.yaml`, the keyring blob and `.env` use,
//!     Python's `{'NAME': 'value'}`, a `NAME=value` pair anywhere on a line (a
//!     `ps eww` listing, `docker inspect`'s `"Env"`), and in NUL-separated text
//!     (`/proc/*/environ`) a value that runs to its NUL whatever it holds;
//!   * the same pairs written in R (`API_KEY <- "…"`), and a lower-case
//!     `password` or `api_key` whose value looks generated;
//!   * a REDCap API token: 32 or 64 upper-case hex digits under a `token` name;
//!   * provider token prefixes that are unambiguous (`sk-ant-`, `sk-proj-`,
//!     `AIza…`, `ghp_…`, `github_pat_`, `glpat-`, `xox?-`, `hf_`, `gsk_`,
//!     `xai-`, `sk_live_`) and signed web tokens (JWT);
//!   * the password in a URL's user information (`https://user:token@host`);
//!   * the token of a private reviewer or embargo link
//!     (`biorouter_mcp::secret_guard::REVIEW_LINK_PATTERNS`);
//!   * the shared daemon's user-action key record;
//!   * the bearer in a tool bridge URL.
//!
//! # What it leaves alone
//!
//! Study data that has the shape of a credential: a peptide that begins with the
//! letters of an AWS key id, a person's degrees under `CREDENTIALS`, a short
//! subject number under `SUBJECT_TOKEN`. A withheld value the person needed is a
//! wrong answer they cannot see.
//!
//! # What it does not do
//!
//! It does not find a secret it has no format for, and it does not decode —
//! base64 of a key passes. Like the guard in front of it, it is a safety net
//! against mistakes and against a cooperative model being steered, not a
//! boundary against a determined adversary (see the privacy-is-safety ruling in
//! `docs/security/privacy-tiers.md`).

use std::sync::LazyLock;

use regex::{Regex, RegexSet};
use rmcp::model::{CallToolResult, ErrorData, RawContent, ResourceContents};
use serde_json::Value;

/// The `_meta` key a redacted result carries: `{ "count": n, "kinds": [...] }`.
pub const REDACTION_META_KEY: &str = "biorouterSecretRedaction";

/// What was withheld from one tool result.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redaction {
    pub count: usize,
    /// Distinct kinds, in first-seen order (`aws-secret-access-key`, …).
    pub kinds: Vec<&'static str>,
}

impl Redaction {
    fn absorb(&mut self, found: &[&'static str]) {
        self.count += found.len();
        self.record_kinds(found);
    }

    fn record_kinds(&mut self, found: &[&'static str]) {
        for kind in found {
            if !self.kinds.contains(kind) {
                self.kinds.push(kind);
            }
        }
    }

    /// One line for a log or a guardrail note. Never contains a value.
    pub fn summary(&self) -> String {
        format!(
            "{} credential value(s) withheld ({})",
            self.count,
            self.kinds.join(", ")
        )
    }
}

/// Names the provider-key store is known to hold. Kept as a list, and pinned by
/// `every_provider_secret_key_is_recognised`, which fails when a provider adds a
/// secret key this module would not recognise.
const STORE_KEY_NAMES: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "DATABRICKS_TOKEN",
    "GOOGLE_API_KEY",
    "LITELLM_API_KEY",
    "LITELLM_CUSTOM_HEADERS",
    "OPENAI_API_KEY",
    "OPENAI_CUSTOM_HEADERS",
    "OPENROUTER_API_KEY",
    "SNOWFLAKE_TOKEN",
    "TETRATE_API_KEY",
    "VENICE_API_KEY",
    "VERSA_AZURE_API_KEY",
    "VERSA_BEDROCK_ACCESS_KEY_ID",
    "VERSA_BEDROCK_SECRET_ACCESS_KEY",
    "XAI_API_KEY",
    "XIAOMI_MIMO_API_KEY",
    "ZAI_API_KEY",
];

/// A name that says it holds a secret: exactly one of these, or ending in
/// `_` + one of these. Upper case only, which is how env files and the store
/// spell them and how code usually does not (`api_key = config.get(…)`).
const SECRET_NAME_SUFFIXES: &[&str] = &[
    "API_KEY",
    "APIKEY",
    "SECRET",
    "SECRET_KEY",
    "SECRET_ACCESS_KEY",
    "ACCESS_KEY",
    "ACCESS_KEY_ID",
    "ACCESS_TOKEN",
    "AUTH_TOKEN",
    "REFRESH_TOKEN",
    "TOKEN",
    "PASSWORD",
    "PASSWD",
    "PASSCODE",
    "PASSPHRASE",
    "PRIVATE_KEY",
    "CLIENT_SECRET",
    "CREDENTIALS",
    "CUSTOM_HEADERS",
];

/// Standard names a tool reads a password from that the suffix rule does not reach
/// (`PGPASSWORD` has no `_` before `PASSWORD`).
const OTHER_SECRET_NAMES: &[&str] = &[
    "PGPASSWORD",
    "MYSQL_PWD",
    "REDISCLI_AUTH",
    "SSHPASS",
    "RCLONE_CONFIG_PASS",
];

fn is_secret_name(name: &str) -> bool {
    if STORE_KEY_NAMES.contains(&name) || OTHER_SECRET_NAMES.contains(&name) {
        return true;
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    {
        return false;
    }
    SECRET_NAME_SUFFIXES.iter().any(|suffix| {
        name == *suffix
            || name
                .strip_suffix(suffix)
                .is_some_and(|head| head.ends_with('_'))
    })
}

/// A value that is unambiguously a **filesystem path**, and therefore not a
/// credential — a secret name very often holds the *location* of the secret
/// rather than the secret (`GOOGLE_APPLICATION_CREDENTIALS=/Users/me/.config/…`,
/// `PRIVATE_KEY: /etc/ssl/private/server.key`, `CREDENTIALS: /etc/…/admin.conf`),
/// and redacting those corrupts output the model needs without withholding
/// anything.
///
/// The predicate is deliberately narrow, because it can only ever *permit*: it
/// wants a leading separator **and** a `.` **and** two separators. No credential
/// format [`DETECTORS`] recognises can satisfy it — an AWS 40-character secret
/// is `[A-Za-z0-9/+]` and so has no `.`; `sk-ant-…`, `sk-proj-…`, `AIza…`,
/// `ghp_…`, `github_pat_…`, `xox?-…` and `hf_…` neither begin with a separator
/// nor contain a `.`; a JWT has dots but no leading separator. And a real
/// `aws_secret_access_key = <40 chars>` is caught by the AWS detector, which has
/// `needs_secret_name: false` and never reaches this function at all.
fn looks_like_a_path(v: &str) -> bool {
    let rooted = v.starts_with('/')
        || v.starts_with("~/")
        || v.starts_with("./")
        || v.starts_with("../")
        || v.starts_with('\\')
        || {
            let b = v.as_bytes();
            b.len() > 2
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && matches!(b[2], b'/' | b'\\')
        };
    rooted && v.contains('.') && v.chars().filter(|c| matches!(c, '/' | '\\')).count() >= 2
}

/// A value worth withholding: long enough to be a credential, and not a
/// reference to one (`${X}`, `$X`, `<your key>`), a placeholder, a path, or a
/// marker this module already wrote.
///
/// A *quoted* value is a literal by construction. A bare one may be code — the
/// model has to read `API_KEY = os.environ["API_KEY"]` or `TOKEN = settings.token`
/// to do its job — so it must look like a credential: no code punctuation, and
/// a digit somewhere or real length.
fn is_credential_value(value: &str, quoted: bool) -> bool {
    let v = value.trim();
    if v.chars().count() < 8
        || v.starts_with('$')
        || v.starts_with('<')
        || v.starts_with("{{")
        || v.starts_with("[REDACTED")
        || v.eq_ignore_ascii_case("changeme")
        || v.chars().all(|c| matches!(c, '*' | 'x' | 'X' | '.'))
        || looks_like_a_path(v)
    {
        return false;
    }
    if quoted {
        return true;
    }
    !v.chars().any(|c| {
        matches!(
            c,
            '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '"' | '\'' | '`' | ';' | ','
        )
    }) && (v.chars().any(|c| c.is_ascii_digit()) || v.chars().count() >= 20)
}

/// Does the value of a pair called `name` hold its secret? A name that is exactly `TOKEN` is also a
/// column of a table of words (`{"TOKEN": "hypertension"}`), so quotes alone do not make its value
/// a secret: it takes a digit or real length, and is not a term, a date or a dose.
fn is_secret_pair(name: &str, value: &str, quoted: bool) -> bool {
    static WORD_OF_A_TEXT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:(?:[A-Za-z]+-)+\d{1,3}|\d{1,4}[-/.]\d{1,2}[-/.]\d{1,4}|\d+(?:\.\d+)?[A-Za-z]{1,4}/[A-Za-z]{1,8})$",
        )
        .expect("static regex")
    });
    if name != "TOKEN" || !quoted {
        return is_credential_value(value, quoted);
    }
    let value = value.trim();
    is_credential_value(value, false)
        && !value.contains(char::is_whitespace)
        && !WORD_OF_A_TEXT.is_match(value)
}

/// Twenty or more letters that each stand for an amino acid: a peptide, which can begin with
/// `AKIA` or `ASIA` as an AWS key id does. One AWS key id in about 1,800 has only these letters,
/// and it is not the secret half of the pair.
fn is_peptide(value: &str) -> bool {
    value.len() >= 20
        && value.bytes().all(|b| {
            b.is_ascii_uppercase() && !matches!(b, b'B' | b'J' | b'O' | b'U' | b'X' | b'Z')
        })
}

/// The line that holds `at` speaks of AWS or of keys, so what looks like a key id is one.
fn line_names_a_key(text: &str, at: usize) -> bool {
    let start = text
        .get(..at)
        .and_then(|t| t.rfind('\n'))
        .map_or(0, |i| i + 1);
    let end = text
        .get(at..)
        .and_then(|t| t.find('\n'))
        .map_or(text.len(), |i| at + i);
    let line = text.get(start..end).unwrap_or("").to_ascii_lowercase();
    ["aws", "key", "access", "credential", "secret"]
        .iter()
        .any(|word| line.contains(word))
}

/// Degrees and certificates, in upper case without their dots and dashes.
const DEGREES: &[&str] = &[
    "ABPP", "ACNP", "APRN", "ASCP", "ATC", "BA", "BAO", "BCBA", "BCH", "BCPS", "BM", "BMBCH", "BS",
    "BSC", "BSN", "CCC", "CCCSLP", "CCRC", "CCRN", "CCRP", "CDCES", "CDE", "CGC", "CIP", "CNM",
    "CNMT", "CNS", "COA", "COMT", "COT", "CPH", "CPHQ", "CRA", "CRC", "CRNA", "DC", "DDS", "DMD",
    "DNP", "DO", "DPHIL", "DPM", "DPT", "DRPH", "DSC", "DVM", "EDD", "FAAN", "FAAO", "FAAP",
    "FACC", "FACEP", "FACOG", "FACP", "FACS", "FAHA", "FARVO", "FEBO", "FNP", "FNPBC", "FNPC",
    "FRANZCO", "FRCOPHTH", "FRCP", "FRCPC", "FRCS", "FRCSC", "FRCSED", "JD", "LCGC", "LCSW", "LLM",
    "LMFT", "LPC", "LPN", "MA", "MAS", "MB", "MBA", "MBBCH", "MBBS", "MBCHB", "MD", "MED", "MHA",
    "MHS", "MLS", "MMSC", "MPA", "MPH", "MPHIL", "MPP", "MRCP", "MRCS", "MS", "MSC", "MSCE",
    "MSCI", "MSCR", "MSN", "MSPH", "MSW", "MT", "NP", "OD", "OT", "OTR", "OTRL", "PA", "PAC",
    "PHARMD", "PHD", "PMP", "PSYD", "PT", "RD", "RDMS", "RDN", "RN", "RPH", "RRT", "RT", "RVT",
    "SCD", "SLP",
];

/// A secret's name over a value that is study data: `CREDENTIALS="MD, PhD"`, and
/// `SUBJECT_TOKEN=SUBJ-0012`. Narrow on purpose: `SITE_TOKEN=dev-123456` can be a real token, so
/// the name is the study's word and TOKEN alone, and the value says what it numbers.
fn is_study_value(name: &str, value: &str) -> bool {
    if name == "CREDENTIALS" || name.ends_with("_CREDENTIALS") {
        let degree = |word: &str| {
            let plain = word.replace(['.', '-'], "").to_ascii_uppercase();
            DEGREES.contains(&plain.as_str())
        };
        let mut words = value
            .split([',', ' ', ';', '/'])
            .filter(|word| !word.is_empty())
            .peekable();
        return words.peek().is_some() && words.all(degree);
    }
    const STUDY: &[&str] = &[
        "SUBJECT",
        "PARTICIPANT",
        "PATIENT",
        "RECORD",
        "STUDY",
        "SAMPLE",
        "SPECIMEN",
        "VISIT",
        "SITE",
    ];
    // `SUBJ-0012`, and `A-1042-07`: one letter for a site or an arm.
    static STUDY_ID: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^(?:(?P<word>[A-Za-z]{3,11})[-_]?\d{1,6}|[A-Z]-\d{1,4})(?:[-_](?:\d{1,3}|[A-Z]))?$",
        )
        .expect("static regex")
    });
    let Some(study) = name
        .strip_suffix("_TOKEN")
        .filter(|head| STUDY.contains(head))
    else {
        return false;
    };
    STUDY_ID.captures(value).is_some_and(|found| {
        found
            .name("word")
            .is_none_or(|word| study.starts_with(&word.as_str().to_ascii_uppercase()))
    })
}

/// The end of a name for a password or a key as code, configuration and headers spell it:
/// `password`, `Password`, `db_password`, `x-api-key`, `apiKey`, `passphrase`.
const GENERATED_NAME: &str = "(?i:password|passwd|passphrase|api[_ -]?key|private[_ -]?key)";
/// The same for what an OAuth server gives a program.
const OAUTH_NAME: &str = "(?i:client[_-]?secret|(?:access|refresh|id)[_-]?token)";
static GENERATED_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("{GENERATED_NAME}$")).expect("static regex"));
static OAUTH_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("{OAUTH_NAME}$")).expect("static regex"));

/// Words that say a value is a placeholder or the name of something.
const NOT_GENERATED: &[&str] = &[
    "pass",
    "secret",
    "token",
    "key",
    "example",
    "test",
    "dummy",
    "sample",
    "change",
    "your",
    "fake",
    "placeholder",
    "xxx",
    "redacted",
    "user",
    "demo",
    "string",
];

/// `db_field_2`, `settings.value1`, `id_ed25519`, `deploy-2024.pem`: a name for something or its
/// file, not the thing.
fn is_a_name(value: &str) -> bool {
    static KEY_FILE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)^[\w.-]+\.(?:pem|key|p8|p12|pfx|ppk|pub|crt|cer|der|gpg|asc|txt|json|ya?ml)$",
        )
        .expect("static regex")
    });
    let word = |part: &str| {
        part.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    value.contains(['_', '.']) && value.split('.').all(word) || KEY_FILE.is_match(value)
}

/// A value under `client_secret` or `access_token` that is long and mixes capitals, small letters
/// and digits. A shorter or plainer one is shown, so that a sign-in can be debugged.
fn looks_opaque(value: &str) -> bool {
    let has = |test: fn(&u8) -> bool| value.bytes().any(|b| test(&b));
    let lower = value.to_ascii_lowercase();
    value.len() >= 20
        && value.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'-' | b'_' | b'.' | b'~' | b'+' | b'/' | b'=' | b'%')
        })
        && has(u8::is_ascii_uppercase)
        && has(u8::is_ascii_lowercase)
        && has(u8::is_ascii_digit)
        // In a long value such a word is chance.
        && (value.len() >= 40 || !NOT_GENERATED.iter().any(|word| lower.contains(word)))
        && !looks_like_a_path(value)
        && !(value.len() < 40 && is_a_name(value))
}

/// A value under `password`, `api_key` or a name like them that looks generated. Code and prose
/// say these names all day (`password = read_password()`, `password: required`), so a word, a
/// reference and a placeholder pass, and a bare value must look the part more than a quoted one.
fn looks_generated(value: &str, quoted: bool) -> bool {
    let has = |test: fn(&u8) -> bool| value.bytes().any(|b| test(&b));
    let lower = value.to_ascii_lowercase();
    if !(8..=200).contains(&value.len())
        || !value.bytes().all(|b| b.is_ascii_graphic())
        || value.contains(['(', ')', '[', ']', '{', '}', '<', '>', '`', '$', '\\'])
        || !has(u8::is_ascii_digit)
        || !has(u8::is_ascii_alphabetic)
        || NOT_GENERATED.iter().any(|word| lower.contains(word))
        || looks_like_a_path(value)
        || is_a_name(value)
    {
        return false;
    }
    let kinds = [
        has(u8::is_ascii_lowercase),
        has(u8::is_ascii_uppercase),
        has(u8::is_ascii_digit),
        has(u8::is_ascii_punctuation),
    ];
    quoted
        || value.len() >= 20 && value.bytes().all(|b| b.is_ascii_alphanumeric())
        || kinds.into_iter().filter(|&kind| kind).count() >= 3
}

/// What a detector's match must also satisfy before its value is withheld.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// Nothing: the shape alone is unambiguous.
    Always,
    /// The `name` group is a secret name and the `value` group looks like a literal
    /// credential ([`is_secret_name`], [`is_credential_value`]).
    SecretName,
    /// The value group is a password in a URL, not a placeholder ([`is_url_password`]).
    UrlPassword,
    /// The match is an AWS key id and not a peptide ([`is_peptide`]).
    AwsKeyId,
    /// The 40 characters after an AWS key id are its secret, not more of a protein.
    AwsPair,
    /// The value of a name that code and prose use too looks generated ([`looks_generated`]).
    Generated,
    /// The value of an OAuth field is a long, mixed one ([`looks_opaque`]).
    Opaque,
}

impl Check {
    /// Is `value`, found at `at`, the secret its shape suggests? [`Check::SecretName`] needs the
    /// name beside the value, so [`credential_spans`] decides that one itself.
    fn holds_for(&self, value: &str, text: &str, at: usize) -> bool {
        match self {
            Self::Always | Self::SecretName => true,
            Self::UrlPassword => is_url_password(value),
            Self::AwsKeyId => !is_peptide(value) || line_names_a_key(text, at),
            Self::AwsPair => !is_peptide(value),
            Self::Opaque => looks_opaque(value.trim_matches(['"', '\''])),
            Self::Generated => {
                let quotes = ['"', '\''];
                looks_generated(value.trim_matches(quotes), value.starts_with(quotes))
            }
        }
    }
}

struct Detector {
    kind: &'static str,
    regex: Regex,
    /// The capture group holding the value to replace (0 = the whole match).
    group: usize,
    check: Check,
}

static DETECTORS: LazyLock<Vec<Detector>> = LazyLock::new(|| {
    let d = |kind, pattern: &str, group, check| Detector {
        kind,
        regex: Regex::new(pattern).expect("static regex"),
        group,
        check,
    };
    // Between a name and its value: `name = value`, `"name": "value"`, `name <- "value"`.
    const PAIR: &str = r#"["']?[ \t]*(?:=>|=|:|<<?-)[ \t]*"#;
    const BARE: &str = r#"[^\s"'#,;&|<>(){}\[\]]"#;
    let mut detectors = vec![
        d(
            "aws-secret-access-key",
            r#"(?i)\b(?:aws_?)?secret_?access_?key\b["']?\s*[:=]\s*["']?([A-Za-z0-9/+]{40})(?:[^A-Za-z0-9/+=]|$)"#,
            1,
            Check::Always,
        ),
        d(
            "aws-secret-access-key",
            r#"\b(?:AKIA|ASIA)[A-Z0-9]{16}[\s,;:|"'=]+([A-Za-z0-9/+]{40})(?:[^A-Za-z0-9/+=]|$)"#,
            1,
            Check::AwsPair,
        ),
        d(
            "aws-session-token",
            r#"(?i)\b(?:aws_?)?(?:session_?token|security_?token)\b["']?\s*[:=]\s*["']?([A-Za-z0-9/+=]{16,})"#,
            1,
            Check::Always,
        ),
        d(
            "aws-access-key-id",
            r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
            0,
            Check::AwsKeyId,
        ),
        // `NAME: value` / `NAME=value` / `export NAME=value`, one per line. A value ends at
        // a NUL, which separates the variables of `/proc/*/environ`.
        d(
            "secret-value",
            r#"(?m)^[ \t]*(?:export[ \t]+)?(?P<name>[A-Za-z_][A-Za-z0-9_]*)[ \t]*(?:=|:[ \t])[ \t]*(?P<value>"[^"\n]*"|'[^'\n]*'|[^\s#"'\x00][^\s#\x00]*)"#,
            2,
            Check::SecretName,
        ),
        // `NAME=value` anywhere on a line (OP-P0-03a), after any character that cannot be
        // part of a name: a space, a NUL, a quote, a bracket, a shell separator, or the `=`,
        // `:` or `/` of an option or a path (`--env=NAME=value`, `env:NAME=value`). A `ps eww`
        // listing puts each process's environment after its command, `/proc/*/environ`
        // separates the variables with NULs, and `docker inspect` lists them as `"NAME=value"`
        // strings; the detector above, which is anchored at the start of a line, saw none of
        // them. The `=` must follow the name directly, as in an environment, so
        // `API_KEY = os.environ[…]` is not read here. A value that holds another pair
        // (`--env=OPENAI_API_KEY=…`) is read for that pair too ([`nested_secret_pair`]). A value
        // in escaped quotes (`NAME=\"…\"`, a command line inside JSON) is one value.
        d(
            "secret-value",
            r#"(?:^|[^A-Za-z0-9_])(?P<name>[A-Za-z_][A-Za-z0-9_]*)=(?P<value>\\"[^"\\\n\x00]*\\"|"[^"\n\x00]*"|'[^'\n\x00]*'|[^\s\x00#"',;&|)\]}]+)"#,
            2,
            Check::SecretName,
        ),
        // `"NAME": "value"` — the keyring blob, JSON configs.
        d(
            "secret-value",
            r#""(?P<name>[A-Za-z_][A-Za-z0-9_]*)"\s*:\s*"(?P<value>(?:[^"\\\n]|\\.)*)""#,
            2,
            Check::SecretName,
        ),
        // `'NAME': 'value'` — Python's repr of a dict (`print(os.environ)`,
        // `psutil.Process(pid).environ()`).
        d(
            "secret-value",
            r#"'(?P<name>[A-Za-z_][A-Za-z0-9_]*)'\s*:\s*'(?P<value>(?:[^'\\\n]|\\.)*)'"#,
            2,
            Check::SecretName,
        ),
        // R assigns with `<-`: `API_KEY <- "…"`. Only a quoted value is a literal there.
        d(
            "secret-value",
            r#"(?:^|[^A-Za-z0-9_.])(?P<name>[A-Za-z_][A-Za-z0-9_]*)[ \t]*<<?-[ \t]*(?P<value>"[^"\n]*"|'[^'\n]*')"#,
            2,
            Check::SecretName,
        ),
        // `password`, `Password`, `db_password`, `x-api-key`, `passphrase`, in code, headers and
        // configuration. In upper case the name alone says enough, and is read above.
        d(
            "secret-value",
            &format!(
                r#"(?:^|[^A-Za-z0-9_])(?P<name>[A-Za-z0-9_-]*?{GENERATED_NAME}){PAIR}(?P<value>"[^"\n]*"|'[^'\n]*'|{BARE}+)"#
            ),
            2,
            Check::Generated,
        ),
        // `client_secret`, `access_token`. What a sign-in shows of itself stays readable unless
        // the value is plainly the token (SCOPE 3.8,
        // `oauth_shaped_values_main_shows_pass_untouched`).
        d(
            "secret-value",
            &format!(
                r#"(?:^|[^A-Za-z0-9_])(?P<name>[A-Za-z0-9_-]*?{OAUTH_NAME}){PAIR}(?P<value>"[^"\n]*"|'[^'\n]*'|{BARE}+)"#
            ),
            2,
            Check::Opaque,
        ),
        // A database connection string: `Uid=reader;Pwd=…;`. In a shell `PWD` is a folder.
        d(
            "secret-value",
            &format!(r#";[ \t]*(?P<name>(?i:pwd))[ \t]*=[ \t]*(?P<value>[^/~]{BARE}+)"#),
            2,
            Check::Generated,
        ),
        // A REDCap API token, in R, Python, a curl form or JSON.
        d(
            "api-token",
            r#"(?:^|[^A-Za-z0-9_])(?:[A-Za-z0-9]+_)*(?i:token)["']?[ \t]*(?:=>|=|:|<<?-)[ \t]*["']?([0-9A-F]{64}|[0-9A-F]{32})(?:[^0-9A-Za-z]|$)"#,
            1,
            Check::Always,
        ),
        // The shared daemon's user-action key record (`daemon_runtime::UserActionKeyRecord`,
        // written compact by `write_private`), recognised by its own fields so a recursive
        // reader of its folder does not hand the key over (OP-P0-03a): its `key` with an
        // `instance_id` before or after it in one object, whatever lies between.
        d(
            "user-action-key",
            r#""instance_id"\s*:\s*"[^"\\\n]*"[^{}\n]*?"key"\s*:\s*"([0-9a-f]{64})""#,
            1,
            Check::Always,
        ),
        d(
            "user-action-key",
            r#""key"\s*:\s*"([0-9a-f]{64})"[^{}\n]*?"instance_id"\s*:"#,
            1,
            Check::Always,
        ),
        // The record's `key` on a line of its own: `grep -o '"key":"[^"]*"'`, or a
        // pretty-printed record (`jq . user-action-key.json`), perhaps after what `grep` puts
        // in front of a line: the file's name and a `:` (a match) or `-` (a context line), and a
        // line number (`grep -n`, `grep -rno`). A 64-digit hex `key` beside other fields on one
        // line (a cache entry, a hash) is left alone.
        d(
            "user-action-key",
            r#"(?m)^[ \t]*(?:[^\n]*user-action-key\.json[:-])?(?:\d+[:-])?[ \t]*"key"[ \t]*:[ \t]*"([0-9a-f]{64})"[ \t]*,?[ \t]*\r?$"#,
            1,
            Check::Always,
        ),
        // The password in a URL's user information: `.git-credentials`, `git remote -v`, a
        // connection string (OP-P0-03a). The user name and host are kept.
        // Its slashes may be JSON-escaped (`https:\/\/user:pass@host`).
        d(
            "url-credential",
            r#"\b[A-Za-z][A-Za-z0-9+.\-]*:(?:\\?/){2}[^\s/?#@:"'<>\\]*:([^\s/?#@"'<>]+)@[^\s/?#@"'<>\\]"#,
            1,
            Check::UrlPassword,
        ),
        d(
            "api-token",
            r"\bsk-ant-[A-Za-z0-9_\-]{20,}",
            0,
            Check::Always,
        ),
        d(
            "api-token",
            r"\bsk-(?:proj|svcacct|admin)-[A-Za-z0-9_\-]{20,}",
            0,
            Check::Always,
        ),
        d(
            "api-token",
            r"\bsk-[A-Za-z0-9]{20}T3BlbkFJ[A-Za-z0-9]{20}\b",
            0,
            Check::Always,
        ),
        d("api-token", r"\bAIza[0-9A-Za-z_\-]{35}\b", 0, Check::Always),
        d(
            "api-token",
            r"\bgh[pousr]_[A-Za-z0-9]{36,}\b",
            0,
            Check::Always,
        ),
        d(
            "api-token",
            r"\bgithub_pat_[A-Za-z0-9_]{22,}\b",
            0,
            Check::Always,
        ),
        d(
            "api-token",
            r"\bxox[abprs]-[A-Za-z0-9\-]{10,}",
            0,
            Check::Always,
        ),
        d("api-token", r"\bhf_[A-Za-z0-9]{30,}\b", 0, Check::Always),
        d("api-token", r"\bgsk_[A-Za-z0-9]{40,}\b", 0, Check::Always),
        d("api-token", r"\bxai-[A-Za-z0-9]{40,}\b", 0, Check::Always),
        d(
            "api-token",
            r"\bglpat-[A-Za-z0-9_\-]{20,}",
            0,
            Check::Always,
        ),
        d(
            "api-token",
            r"\b[rs]k_live_[A-Za-z0-9]{20,}\b",
            0,
            Check::Always,
        ),
        // A signed web token: a header and claims that both begin as JSON does in base64, and a
        // signature. It lets whoever holds it in until it expires.
        d(
            "web-token",
            r"\beyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{20,}",
            0,
            Check::Always,
        ),
        d(
            "tool-bridge-url",
            r"(?:\\?/)tool_bridge(?:\\?/)([0-9A-Fa-f]{32})",
            1,
            Check::Always,
        ),
        // A Codex `auth.json` (an account folder, or a turn's throwaway home): its lowercase
        // token fields with a long token value. A JWT or an opaque token is URL-safe base64
        // with dots, so a short value, a sentence or a path is left alone.
        d(
            "codex-token",
            r#""(?:access_token|refresh_token|id_token)"\s*:\s*"([A-Za-z0-9_\-\.~]{40,}=*)""#,
            1,
            Check::Always,
        ),
    ];
    // Private reviewer and embargo links (B3 idea 4), the patterns the argument scan
    // refuses: the token goes, the link's service and path stay.
    for pattern in biorouter_mcp::secret_guard::REVIEW_LINK_PATTERNS {
        detectors.push(d("review-link", pattern, 1, Check::Always));
    }
    detectors
});

/// A password in a URL worth withholding: not empty, a reference (`$TOKEN`, `${TOKEN}`,
/// `<pass>`, `{{pass}}`, `%s`), a mask, a marker this module wrote, or one of the placeholder
/// words documentation uses (`user:password@host`).
fn is_url_password(value: &str) -> bool {
    const PLACEHOLDERS: &[&str] = &[
        "password",
        "passwd",
        "pass",
        "pwd",
        "pw",
        "secret",
        "token",
        "changeme",
        "mypassword",
        "yourpassword",
        "your_password",
        "your-password",
    ];
    !(value.is_empty()
        || value.starts_with(['$', '<', '{'])
        || value == "%s"
        || value.starts_with("[REDACTED")
        || value.chars().all(|c| matches!(c, '*' | 'x' | 'X' | '.'))
        || PLACEHOLDERS.contains(&value.to_ascii_lowercase().as_str()))
}

/// How many pairs inside one value [`nested_secret_pair`] judges whose name is a secret's.
/// Each judgement reads the rest of the value, so the cap keeps a pathological
/// `API_KEY=API_KEY=…` linear in the value's length.
const MAX_NESTED_SECRET_NAMES: usize = 64;

/// A pair inside the value at `start..end` of a pair whose name is no secret's, or whose value
/// is no credential (`--env=OPENAI_API_KEY=…`, `x=API_KEY=…`, `"cmd OPENAI_API_KEY=…"`): the
/// span of the first one whose name is a secret's and whose value, to the end of the outer
/// value, is a credential. One pass over the value: each `=` is judged by the name right before
/// it, so a run of `A=A=A=…` costs its length.
fn nested_secret_pair(text: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    let raw = text.get(start..end)?;
    let (inner_start, inner_end, quoted) =
        if raw.len() >= 4 && raw.starts_with("\\\"") && raw.ends_with("\\\"") {
            (start + 2, end - 2, true)
        } else if raw.len() >= 2
            && (raw.starts_with('"') && raw.ends_with('"')
                || raw.starts_with('\'') && raw.ends_with('\''))
        {
            (start + 1, end - 1, true)
        } else {
            (start, end, false)
        };
    let inner = text.get(inner_start..inner_end)?;
    let bytes = inner.as_bytes();
    let is_name_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut judged = 0;
    for (at, byte) in bytes.iter().enumerate() {
        if *byte != b'=' {
            continue;
        }
        let mut name_start = at;
        while name_start > 0 && is_name_byte(bytes[name_start - 1]) {
            name_start -= 1;
        }
        let Some(name) = inner.get(name_start..at) else {
            continue;
        };
        if !name
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
            || !is_secret_name(name)
        {
            continue;
        }
        judged += 1;
        if judged > MAX_NESTED_SECRET_NAMES {
            return None;
        }
        let Some(value) = inner.get(at + 1..) else {
            continue;
        };
        if is_secret_pair(name, value, quoted) {
            return Some((inner_start + at + 1, inner_end));
        }
    }
    None
}

/// Read complete NUL-framed values, including newlines. The first field may
/// be preceded by ordinary output on separate lines.
fn nul_separated_values(text: &str, spans: &mut Vec<(usize, usize, &'static str)>) {
    let mut start = 0;
    for field in text.split('\0') {
        let end = start + field.len();
        let pair = if start == 0 {
            let mut offset = 0;
            field.split_inclusive('\n').find_map(|line| {
                let value = nul_secret_pair(line).map(|value| {
                    field
                        .get(offset + line.len() - value.len()..)
                        .expect("the value starts within the current field line")
                });
                offset += line.len();
                value
            })
        } else {
            nul_secret_pair(field)
        };
        if let Some(value) = pair {
            if value.chars().count() >= 8
                && !value.starts_with("[REDACTED")
                && !value.eq_ignore_ascii_case("changeme")
                && !value.chars().all(|c| matches!(c, '*' | 'x' | 'X' | '.'))
                && !looks_like_a_path(value)
            {
                spans.push((end - value.len(), end, "secret-value"));
            }
        }
        start = end + 1;
    }
}

fn nul_secret_pair(field: &str) -> Option<&str> {
    let (name, value) = field.split_once('=')?;
    let is_name = name
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    (is_name && is_secret_name(name)).then_some(value)
}

/// One pass that says which detectors can match at all, so ordinary output
/// costs a single scan.
static PREFILTER: LazyLock<RegexSet> = LazyLock::new(|| {
    let mut patterns: Vec<String> = DETECTORS
        .iter()
        .map(|d| d.regex.as_str().to_string())
        .collect();
    patterns.push(PEM_BEGIN.as_str().to_string());
    RegexSet::new(patterns).expect("static regex set")
});

static PEM_BEGIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----").expect("static regex")
});
static PEM_END: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----").expect("static regex")
});

static ESCAPED_LINE_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:\\+r)?\\+n").expect("static regex"));

/// Characters a PEM body is made of, including the headers of an encrypted key
/// (`Proc-Type: 4,ENCRYPTED`) and the `\n` escapes of a JSON-embedded key.
fn is_pem_body_char(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '+' | '/' | '=' | '\\' | ':' | ',' | '-' | '.' | ' ' | '\t' | '\r' | '\n'
        )
}

/// Redact credential material in `text`. `None` when there was nothing to
/// withhold; otherwise the new text and one kind per withheld value.
pub fn redact_text(text: &str) -> Option<(String, Vec<&'static str>)> {
    let mut spans = credential_spans(text);
    if spans.is_empty() {
        return None;
    }

    // Merge overlaps, keeping the first kind seen for a region.
    spans.sort_by_key(|(start, end, _)| (*start, std::cmp::Reverse(*end)));
    let mut merged: Vec<(usize, usize, &'static str)> = Vec::new();
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.0 < last.1 => last.1 = last.1.max(span.1),
            _ => merged.push(span),
        }
    }

    let mut out = String::with_capacity(text.len());
    let mut kinds = Vec::with_capacity(merged.len());
    let mut cursor = 0;
    for (start, end, kind) in merged {
        out.push_str(text.get(cursor..start).unwrap_or(""));
        if kind == "private-key" {
            // A key inside a JSON string has its line ends written as `\n`, and so has this one.
            let body = text.get(start..end).unwrap_or("");
            let line_end = ESCAPED_LINE_END.find(body).map_or("\n", |m| m.as_str());
            out.push_str(line_end);
            out.push_str("[REDACTED:private-key]");
            out.push_str(line_end);
        } else {
            out.push_str("[REDACTED:");
            out.push_str(kind);
            out.push(']');
        }
        kinds.push(kind);
        cursor = end;
    }
    out.push_str(text.get(cursor..).unwrap_or(""));
    Some((out, kinds))
}

fn credential_spans(text: &str) -> Vec<(usize, usize, &'static str)> {
    let mut spans = Vec::new();
    if text.contains('\0') {
        nul_separated_values(text, &mut spans);
    }
    let hits = PREFILTER.matches(text);
    if hits.matched(DETECTORS.len()) {
        let mut from = 0;
        while let Some(begin) = PEM_BEGIN.find_at(text, from) {
            let body_start = begin.end();
            let body_end = match PEM_END.find_at(text, body_start) {
                Some(end) => end.start(),
                // Cut off (`head -3 key.pem`): the run of body characters.
                None => text
                    .get(body_start..)
                    .unwrap_or("")
                    .char_indices()
                    .find(|(_, c)| !is_pem_body_char(*c))
                    .map(|(i, _)| body_start + i)
                    .unwrap_or(text.len()),
            };
            // A body that is already this module's marker was redacted by an
            // earlier pass; reporting it again would double-count.
            let body = text
                .get(body_start..body_end)
                .unwrap_or("")
                .trim_matches(|c: char| c.is_whitespace() || matches!(c, '\\' | 'n' | 'r'));
            if body != "[REDACTED:private-key]" && body.chars().any(|c| c.is_ascii_alphanumeric()) {
                spans.push((body_start, body_end, "private-key"));
            }
            from = body_end.max(body_start);
            if from >= text.len() {
                break;
            }
        }
    }

    for (index, detector) in DETECTORS.iter().enumerate() {
        if !hits.matched(index) {
            continue;
        }
        let mut at = 0;
        while at <= text.len() {
            let Some(caps) = detector.regex.captures_at(text, at) else {
                break;
            };
            let Some(whole) = caps.get(0) else {
                break;
            };
            at = if whole.end() > whole.start() {
                whole.end()
            } else {
                text.get(whole.end()..)
                    .and_then(|tail| tail.chars().next())
                    .map_or(text.len() + 1, |c| whole.end() + c.len_utf8())
            };
            match detector.check {
                Check::SecretName => {
                    let (Some(name), Some(value)) = (caps.name("name"), caps.name("value")) else {
                        continue;
                    };
                    // The JSON shape's value is always inside quotes; the line
                    // shape keeps them in the capture when they are there, and the
                    // mid-line shape's match starts at the quote that opens a
                    // `"NAME=value"` string.
                    let raw = value.as_str();
                    let escaped =
                        raw.len() >= 4 && raw.starts_with("\\\"") && raw.ends_with("\\\"");
                    let quoted = escaped
                        || raw.starts_with(['"', '\''])
                        || caps
                            .get(0)
                            .is_some_and(|m| m.as_str().starts_with(['"', '\'']));
                    let unquoted = if escaped {
                        raw.get(2..raw.len() - 2).unwrap_or_default()
                    } else {
                        raw.trim_matches(|c| c == '"' || c == '\'')
                    };
                    if !is_secret_name(name.as_str())
                        || !is_secret_pair(name.as_str(), unquoted, quoted)
                    {
                        // A pair whose name is no secret's may hold one in its value.
                        if raw.contains('=') {
                            if let Some((start, end)) =
                                nested_secret_pair(text, value.start(), value.end())
                            {
                                spans.push((start, end, detector.kind));
                            }
                        }
                        continue;
                    }
                    if is_study_value(name.as_str(), unquoted.trim()) {
                        continue;
                    }
                }
                check => {
                    let value = caps.get(detector.group).map_or("", |m| m.as_str());
                    if !check.holds_for(value, text, whole.start()) {
                        continue;
                    }
                }
            }
            if let Some(m) = caps.get(detector.group) {
                // The quotes around a value stay, so a JSON result still parses.
                let quoted = m.len() >= 2
                    && ['"', '\'']
                        .iter()
                        .any(|&q| m.as_str().starts_with(q) && m.as_str().ends_with(q));
                let (start, end) = match quoted {
                    true => (m.start() + 1, m.end() - 1),
                    false => (m.start(), m.end()),
                };
                if start < end {
                    spans.push((start, end, detector.kind));
                }
            }
        }
    }
    // `{\"env\":\"API_KEY=…\"}`: the backslash belongs to the quote after the value.
    for (start, end, _) in &mut spans {
        let after = text.get(*end..).unwrap_or("");
        let value = text.get(*start..*end).unwrap_or("");
        let kept = value.trim_end_matches('\\').len();
        if kept > 0 && after.starts_with(['"', '\'']) {
            *end = *start + kept;
        }
    }
    spans
}

/// Redact every text-bearing part of a tool result in place, and stamp what was
/// withheld into its `_meta` under [`REDACTION_META_KEY`].
pub fn redact_call_tool_result(result: &mut CallToolResult) -> Option<Redaction> {
    let mut redaction = Redaction::default();
    for content in result.content.iter_mut() {
        match &mut content.raw {
            RawContent::Text(raw) => redact_in_place(&mut raw.text, &mut redaction),
            RawContent::ResourceLink(link) => {
                redact_in_place(&mut link.uri, &mut redaction);
                redact_in_place(&mut link.name, &mut redaction);
                if let Some(title) = &mut link.title {
                    redact_in_place(title, &mut redaction);
                }
                if let Some(description) = &mut link.description {
                    redact_in_place(description, &mut redaction);
                }
            }
            RawContent::Resource(embedded) => match &mut embedded.resource {
                ResourceContents::TextResourceContents {
                    uri,
                    text,
                    mime_type,
                    ..
                } => {
                    let surface = mime_type.as_deref() == Some(crate::a2ui::MIME)
                        || uri.starts_with("ui://biorouter/a2ui/");
                    redact_in_place(uri, &mut redaction);
                    if surface {
                        redact_a2ui(text, &mut redaction);
                    } else {
                        redact_in_place(text, &mut redaction);
                    }
                }
                ResourceContents::BlobResourceContents { uri, .. } => {
                    redact_in_place(uri, &mut redaction);
                }
            },
            _ => {}
        }
    }
    if let Some(structured) = result.structured_content.as_mut() {
        redact_value(structured, &mut redaction);
    }
    if let Some(operation) = result
        .meta
        .as_mut()
        .and_then(|meta| meta.get_mut(crate::agents::operation_outcome::OPERATION_META_KEY))
    {
        redact_value(operation, &mut redaction);
    }
    if redaction.count == 0 {
        return None;
    }
    let meta = result.meta.get_or_insert_with(rmcp::model::Meta::new);
    meta.0.insert(
        REDACTION_META_KEY.to_string(),
        serde_json::json!({ "count": redaction.count, "kinds": redaction.kinds }),
    );
    Some(redaction)
}

/// The same for a tool's error: its message and any string in its `data`.
pub fn redact_error(error: &mut ErrorData) -> Option<Redaction> {
    let mut redaction = Redaction::default();
    let mut message = error.message.to_string();
    redact_in_place(&mut message, &mut redaction);
    if redaction.count > 0 {
        error.message = message.into();
    }
    if let Some(data) = error.data.as_mut() {
        redact_value(data, &mut redaction);
    }
    (redaction.count > 0).then_some(redaction)
}

/// Whether a result carries this module's stamp, and what it says.
pub fn redaction_of(result: &CallToolResult) -> Option<Redaction> {
    let stamp = result.meta.as_ref()?.0.get(REDACTION_META_KEY)?;
    let count = stamp.get("count")?.as_u64()? as usize;
    let kinds = stamp
        .get("kinds")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|k| {
            [
                "private-key",
                "aws-access-key-id",
                "aws-secret-access-key",
                "aws-session-token",
                "secret-value",
                "api-token",
                "user-action-key",
                "url-credential",
                "review-link",
                "web-token",
                "codex-token",
                "tool-bridge-url",
            ]
            .into_iter()
            .find(|known| *known == k)
        })
        .collect();
    Some(Redaction { count, kinds })
}

fn redact_in_place(text: &mut String, redaction: &mut Redaction) {
    if let Some((redacted, found)) = redact_text(text) {
        *text = redacted;
        redaction.absorb(&found);
    }
}

/// An A2UI data model can put credentials in keys as well as values.
/// A renamed key that aliases another property could redirect a binding.
fn redact_a2ui_keys(value: &mut Value, audit: &mut Redaction) -> Option<()> {
    match value {
        Value::Object(map) => {
            let mut renamed = Vec::new();
            for (key, item) in map.iter_mut() {
                if let Some((safe, kinds)) = redact_text(key) {
                    audit.absorb(&kinds);
                    renamed.push((key.clone(), safe));
                }
                redact_a2ui_keys(item, audit)?;
            }
            for (key, safe) in renamed {
                let item = map.remove(&key)?;
                if map.insert(safe, item).is_some() {
                    return None;
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_a2ui_keys(item, audit)?;
            }
        }
        _ => {}
    }
    Some(())
}

/// A wire detector can match across JSON fields (e.g. an AWS pair in a
/// row). Check that masking those matches independently, then scanning the
/// decoded strings, produces the same document. Never emit a wire rewrite:
/// the plain-text PEM replacement contains literal line breaks.
fn wire_matches(source: &str, masked: &Value, audit: &mut Redaction) -> bool {
    let Some((wire, kinds)) = redact_text(source) else {
        return true;
    };
    let escaped = wire.replace("\n[REDACTED:private-key]\n", r"\n[REDACTED:private-key]\n");
    if let Ok(mut value) = serde_json::from_str::<Value>(&escaped) {
        let mut extra = Redaction::default();
        redact_value(&mut value, &mut extra);
        if redact_a2ui_keys(&mut value, &mut extra).is_some() && &value == masked {
            return true;
        }
    }
    // The same secret may have been found in both representations.
    audit.count = audit.count.max(kinds.len());
    audit.record_kinds(&kinds);
    false
}

fn masked_a2ui(source: &str, audit: &mut Redaction) -> Option<String> {
    if source.len() > 1 << 20 {
        return None;
    }
    let mut value: Value = serde_json::from_str(source).ok()?;
    let canonical = serde_json::to_string(&value).ok()?;
    redact_value(&mut value, audit);
    redact_a2ui_keys(&mut value, audit)?;
    if !wire_matches(source, &value, audit)
        || (canonical != source && !wire_matches(&canonical, &value, audit))
    {
        return None;
    }
    let masked = if audit.count == 0 {
        canonical
    } else {
        serde_json::to_string(&value).ok()?
    };
    crate::a2ui::parse_messages(&masked).ok()?;
    Some(masked)
}

fn redact_a2ui(text: &mut String, audit: &mut Redaction) {
    let mut found = Redaction::default();
    *text = masked_a2ui(text, &mut found).unwrap_or_else(|| {
        if found.count == 0 {
            if let Some((_, kinds)) = redact_text(text) {
                found.absorb(&kinds);
            }
        }
        serde_json::json!([{
            "version": "1.0",
            "createSurface": {
                "surfaceId": "withheld",
                "catalogId": crate::a2ui::CATALOG_ID,
                "components": [{
                    "id": "root", "component": "Text",
                    "text": "This view could not be displayed safely."
                }]
            }
        }])
        .to_string()
    });
    audit.count += found.count;
    audit.record_kinds(&found.kinds);
}

fn redact_value(value: &mut Value, redaction: &mut Redaction) {
    match value {
        Value::String(s) => redact_in_place(s, redaction),
        Value::Array(items) => {
            for item in items {
                redact_value(item, redaction);
            }
        }
        Value::Object(map) => {
            if map.get("instance_id").is_some_and(Value::is_string) {
                if let Some(Value::String(key)) = map.get_mut("key") {
                    if key.len() == 64
                        && key
                            .bytes()
                            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
                    {
                        *key = "[REDACTED:user-action-key]".to_string();
                        redaction.absorb(&["user-action-key"]);
                    }
                }
            }
            for (key, item) in map.iter_mut() {
                // A JSON object whose key names a secret: `{"OPENAI_API_KEY": "…"}`
                // arrives here as a bare string value, without the quotes the
                // text detector keys on.
                if let Value::String(s) = item {
                    if is_secret_name(key) && is_secret_pair(key, s, true)
                        || GENERATED_KEY.is_match(key) && looks_generated(s, true)
                        || OAUTH_KEY.is_match(key) && looks_opaque(s)
                    {
                        *s = "[REDACTED:secret-value]".to_string();
                        redaction.absorb(&["secret-value"]);
                        continue;
                    }
                }
                redact_value(item, redaction);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::{AnnotateAble, Content, RawEmbeddedResource};

    // Every value below is made up, and assembled at run time so no
    // key-shaped literal sits in the source for a secret scanner to trip on.
    fn fake_key_id() -> String {
        format!("{}{}", "AKIA", "FAKEFAKEFAKE0000")
    }
    fn fake_secret() -> String {
        format!("{}{}", "fakeSecretKeyForTestsOnly", "0".repeat(15))
    }
    fn fake_pem() -> String {
        let kind = ["OPENSSH", "PRIVATE", "KEY"].join(" ");
        format!(
            "-----BEGIN {kind}-----\nb3BlbnNzaC1rZXktdjEAAAAAfakefakefake\nZmFrZSBrZXkgbWF0ZXJpYWw=\n-----END {kind}-----\n"
        )
    }

    fn redacted(text: &str) -> String {
        redact_text(text)
            .map(|(t, _)| t)
            .unwrap_or_else(|| text.to_string())
    }

    #[test]
    fn shell_results_withhold_tool_bridge_bearers() {
        let nonce = "a1b2c3d4".repeat(4);
        let mut result = CallToolResult::success(vec![Content::text(format!(
            "BIOROUTER_TOOL_DOOR=http://127.0.0.1:3210/tool_bridge/{nonce}\nMODE=demo"
        ))]);
        let found = redact_call_tool_result(&mut result).expect("bridge bearer withheld");
        assert_eq!(found.count, 1);
        assert_eq!(found.kinds, ["tool-bridge-url"]);
        let RawContent::Text(text) = &result.content[0].raw else {
            panic!("expected shell text");
        };
        assert_eq!(
            text.text,
            "BIOROUTER_TOOL_DOOR=http://127.0.0.1:3210/tool_bridge/[REDACTED:tool-bridge-url]\nMODE=demo"
        );
        assert_eq!(redact_text(&text.text), None);
        assert_eq!(redact_text("/tool_bridge/help"), None);
    }

    #[test]
    fn an_aws_credentials_file_keeps_its_shape_and_loses_its_values() {
        let (id, secret) = (fake_key_id(), fake_secret());
        let file = format!(
            "[default]\naws_access_key_id = {id}\naws_secret_access_key = {secret}\nregion = us-west-2\n"
        );
        let (out, kinds) = redact_text(&file).expect("found");
        assert!(!out.contains(&id) && !out.contains(&secret), "{out}");
        assert!(
            out.contains("[default]") && out.contains("region = us-west-2"),
            "{out}"
        );
        assert!(out.contains("aws_secret_access_key = [REDACTED:aws-secret-access-key]"));
        assert!(kinds.contains(&"aws-access-key-id"));
        assert!(kinds.contains(&"aws-secret-access-key"));
    }

    #[test]
    fn an_aws_pair_in_csv_or_json_is_withheld() {
        let (id, secret) = (fake_key_id(), fake_secret());
        let csv = format!("Access key ID,Secret access key\n{id},{secret}\n");
        let out = redacted(&csv);
        assert!(!out.contains(&id) && !out.contains(&secret), "{out}");
        let json = format!(
            r#"{{"Credentials": {{"AccessKeyId": "{id}", "SecretAccessKey": "{secret}", "SessionToken": "{}"}}}}"#,
            "FwoGZXIvYXdzEFAKEtokenFAKEtoken0123456789abcdef"
        );
        let out = redacted(&json);
        assert!(!out.contains(&id) && !out.contains(&secret), "{out}");
        assert!(!out.contains("FwoGZXIvYXdzEFAKE"), "{out}");
    }

    #[test]
    fn a_private_key_block_keeps_its_armour_and_loses_its_body() {
        let pem = fake_pem();
        let out = redacted(&format!("before\n{pem}after\n"));
        assert!(out.contains("-----BEGIN OPENSSH PRIVATE KEY-----"), "{out}");
        assert!(out.contains("-----END OPENSSH PRIVATE KEY-----"), "{out}");
        assert!(!out.contains("b3BlbnNzaC1rZXktdjEAAAAA"), "{out}");
        assert!(out.contains("[REDACTED:private-key]"));
        assert!(
            out.starts_with("before\n") && out.ends_with("after\n"),
            "{out}"
        );
    }

    #[test]
    fn a_cut_off_or_json_embedded_private_key_is_still_withheld() {
        let pem = fake_pem();
        let head: String = pem.lines().take(2).collect::<Vec<_>>().join("\n");
        let out = redacted(&format!("{head}\n$ next command\n"));
        assert!(!out.contains("b3BlbnNzaC1rZXktdjEAAAAA"), "{out}");
        assert!(
            out.contains("$ next command"),
            "the rest of the output survives: {out}"
        );

        let escaped = serde_json::to_string(&pem).unwrap();
        let out = redacted(&format!(r#"{{"private_key": {escaped}}}"#));
        assert!(!out.contains("b3BlbnNzaC1rZXktdjEAAAAA"), "{out}");
    }

    #[test]
    fn the_provider_key_store_is_withheld_in_every_shape_it_is_stored_in() {
        let yaml = "OPENAI_API_KEY: not-a-real-key-0123456789\nBIOROUTER_PROVIDER: versa_azure\n";
        let out = redacted(yaml);
        assert!(!out.contains("not-a-real-key"), "{out}");
        assert!(out.contains("BIOROUTER_PROVIDER: versa_azure"), "{out}");

        let keyring = r#"{"VERSA_AZURE_API_KEY":"abcdef0123456789abcdef","BIOROUTER_MODEL":"gpt"}"#;
        let out = redacted(keyring);
        assert!(!out.contains("abcdef0123456789abcdef"), "{out}");
        assert!(out.contains(r#""BIOROUTER_MODEL":"gpt""#), "{out}");

        let dotenv = "export STRIPE_SECRET_KEY=\"fake_live_value_123456\"\nDEBUG=true\n";
        let out = redacted(dotenv);
        assert!(!out.contains("fake_live_value"), "{out}");
        assert!(out.contains("DEBUG=true"), "{out}");
    }

    #[test]
    fn distinctive_provider_tokens_are_withheld_wherever_they_appear() {
        for token in [
            format!("sk-ant-api03-{}", "x".repeat(40)),
            format!("sk-proj-{}", "Y".repeat(40)),
            format!("AIza{}", "Z".repeat(35)),
            format!("ghp_{}", "a".repeat(36)),
            format!("hf_{}", "b".repeat(34)),
        ] {
            let out = redacted(&format!("the token is {token} ok"));
            assert!(!out.contains(&token), "{out}");
            assert!(out.ends_with(" ok"), "{out}");
        }
    }

    /// The model still has to read code, configs and docs that *mention*
    /// credentials. A reference, a short value, a placeholder or ordinary prose
    /// must pass untouched.
    #[test]
    fn ordinary_text_passes_untouched() {
        for text in [
            "API_KEY = os.environ[\"API_KEY\"]\n",
            "SECRET_KEY = settings.secret_key\n",
            "API_TOKEN = get_token(user)\n",
            "ACCESS_TOKEN: token_from_vault\n",
            "OPENAI_API_KEY=${OPENAI_API_KEY}\n",
            "MAX_TOKEN=4096\n",
            "api_key: <your key here>\n",
            "password: hunter2\n",
            "The aws_secret_access_key setting lives in ~/.aws/credentials.\n",
            "commit 3f2a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a\n",
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFAKE tester@example\n",
            "-----BEGIN PUBLIC KEY-----\nMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE\n-----END PUBLIC KEY-----\n",
            "BIOROUTER_PROVIDER: versa_azure\nBIOROUTER_MODEL: gpt-5.5\n",
        ] {
            assert_eq!(redact_text(text), None, "redacted ordinary text: {text}");
        }
    }

    /// **The direction no other test in this file looks at.**
    ///
    /// Every assertion above asks "did the secret go away?". None asks "did
    /// anything else go away?" — and an over-matching redactor is invisible to
    /// that question while being strictly worse than no redactor at all: it
    /// silently rewrites output the model has to reason about, the model cannot
    /// tell a value the tool never printed from one this module removed, and
    /// the damage shows up as the agent being inexplicably wrong rather than as
    /// a failing test.
    ///
    /// So the corpus below is high-entropy-looking but harmless text of the
    /// kinds a tool call returns all day: git object ids, base64 image data,
    /// UUIDs, content digests, build hashes, lockfile checksums. Every one of
    /// them must come back byte-identical.
    #[test]
    fn high_entropy_but_harmless_output_passes_through_unmodified() {
        let corpus: Vec<(&str, String)> = vec![
            (
                "git log --oneline",
                "5181f544 Merge pull request #258 from BaranziniLab/fix\n\
                 09053a37 Merge pull request #259 from BaranziniLab/census\n"
                    .to_string(),
            ),
            (
                "git show header (full 40-hex object ids)",
                "commit 3f2a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a\n\
                 Merge: 92dd1a42 5181f544\n\
                 tree a1b2c3d4e5f60718293a4b5c6d7e8f9012345678\n"
                    .to_string(),
            ),
            (
                "base64 image fragment in a data URI",
                "<img src=\"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB\
                 CAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==\">\n"
                    .to_string(),
            ),
            (
                "raw base64 blob lines",
                "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQ\n\
                 DwAEhQGAhKmMIQAAAABJRU5ErkJggg==\n"
                    .to_string(),
            ),
            (
                "UUIDs, bare and in JSON",
                "550e8400-e29b-41d4-a716-446655440000\n\
                 {\"id\": \"da4d6bfb-19e6-42ac-a234-0480934e2617\", \"kind\": \"session\"}\n"
                    .to_string(),
            ),
            (
                "docker / OCI content digests",
                "sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\n\
                 Digest: sha256:5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03\n"
                    .to_string(),
            ),
            (
                "cargo build artefact hashes",
                "  Executable unittests src/lib.rs (target/debug/deps/biorouter_mcp-cdb0101110830826)\n"
                    .to_string(),
            ),
            (
                "Cargo.lock checksum block",
                "[[package]]\nname = \"regex\"\nversion = \"1.11.1\"\n\
                 checksum = \"b544ef1b4eac5dc2db33ea63606ae9ffcfac26c1416a2806ae0bf5f56b201191\"\n"
                    .to_string(),
            ),
            (
                "npm lockfile integrity",
                "\"integrity\": \"sha512-Dj0Aq2rj3+VM8P7zW6mJkXbcx9Ep4+7uMZYRlHxPtiUoTNerBZ5pcXd4ndnw4kw==\"\n"
                    .to_string(),
            ),
            (
                "an ssh public key and a known_hosts line",
                "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQDFAKEFAKEFAKEFAKE tester@example\n"
                    .to_string(),
            ),
            (
                "a hex-encoded random value in prose",
                "The nonce for this run was 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08.\n"
                    .to_string(),
            ),
            (
                "an env dump of things that only look secret-adjacent",
                "MAX_TOKENS=4096\nBUILD_ID=20260911.3\nPASSWORD_HASH=$2b$12$abcdefghijklmnop\n\
                 TOKENIZER=tiktoken\nACCESS_LOG=/var/log/access.log\n"
                    .to_string(),
            ),
            (
                "a base64 artefact blob behind a non-secret name",
                "IMAGE_DATA=iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJ\n\
                 ARTIFACT_BLOB: eyJraW5kIjoicmVwb3J0IiwidiI6Mn0K\n"
                    .to_string(),
            ),
            // Measured over-matches, now fixed: a secret *name* very often
            // holds the secret's LOCATION, and a path is not a credential.
            // `GOOGLE_APPLICATION_CREDENTIALS` is the one that matters — the
            // model needs that path — and its sibling
            // `AWS_SHARED_CREDENTIALS_FILE` survived only because `_FILE` is
            // not in `SECRET_NAME_SUFFIXES`, which is not a rule, it is luck.
            (
                "credential env vars whose value is a path",
                "GOOGLE_APPLICATION_CREDENTIALS=/Users/me/.config/gcloud/application_default_credentials.json\n\
                 AWS_SHARED_CREDENTIALS_FILE=/home/tester/.aws/credentials\n\
                 CREDENTIALS: /etc/kubernetes/admin.conf\n\
                 PRIVATE_KEY: /etc/ssl/private/server.key\n\
                 SSL_CLIENT_SECRET: ../secrets/client.json\n\
                 API_KEY: ~/.config/svc/api.key\n\
                 TOKEN=C:\\Users\\me\\AppData\\Roaming\\svc\\token.txt\n"
                    .to_string(),
            ),
        ];

        let mangled: Vec<String> = corpus
            .iter()
            .filter_map(|(name, text)| {
                redact_text(text).map(|(after, kinds)| {
                    format!("  {name} — withheld as {kinds:?}\n    before: {text:?}\n    after:  {after:?}")
                })
            })
            .collect();
        assert!(
            mangled.is_empty(),
            "the redactor rewrote {} harmless tool output(s); over-matching \
             corrupts what the model reads and no other test in this file can \
             see it:\n{}",
            mangled.len(),
            mangled.join("\n")
        );
    }

    /// Study data with the shape of a credential, and code that names one. Each is invented.
    /// The other half is `secrets_in_the_shapes_research_code_uses_are_withheld`.
    #[test]
    fn study_data_and_code_pass_untouched() {
        for text in [
            // Peptides that begin as an AWS key id does, alone and beside a longer protein.
            "ASIAGTLVEEDRKNQWFYHM 2145.8\n",
            "peptide,mass\nAKIAGSTLVDERKQNFWYHM,2310.2\n",
            "AKIAGSTLVDERKQNFWYHM\tMKTAYIAKQRQISFVKSHFSRQLEERLGLIEVQAPILSR\n",
            // Degrees, in a file of people.
            "CREDENTIALS=\"MD, PhD, FACS\"\n",
            "{\"CREDENTIALS\": \"M.D., Ph.D.\", \"SITE\": \"02\"}\n",
            "PI_CREDENTIALS: \"PharmD, MPH\"\n",
            "COORDINATOR_CREDENTIALS=\"BSN; RN; CCRC\"\n",
            // Subject numbers.
            "SUBJECT_TOKEN=SUBJ-0012\n",
            "STUDY_TOKEN: \"A-1042-07\"\n",
            "PARTICIPANT_TOKEN=participant_0012\n",
            // Code and prose around a password that is not there.
            "password = read_password(prompt)\n",
            "password: str = Field(min_length=8)\n",
            "api_key = config.get(\"service.v2\")\n",
            "api_key = settings.service_v2\n",
            "\"password\": \"password123\"\n",
            "db_password = \"your-password-1\"\n",
            "password: required, at least 8 characters\n",
            "if password == \"\":\n",
            "<input type=\"password\" name=\"password\" id=\"field_2b\">\n",
            "password <- readline(\"Password: \")\n",
            "token <- 32\n",
            "\"token\": \"d41d8cd98f00b204e9800998ecf8427e\"\n",
            "x <- \"quality 7.5\"\n",
            // A table of words, as clinical text is cut into them.
            "{\"TOKEN\":\"hypertension\"}\n",
            "{\"TOKEN\": \"interleukin-6\", \"POS\": \"NOUN\"}\n",
            "{\"TOKEN\": \"SARS-CoV-2\"}\n",
            "{\"TOKEN\": \"chronic kidney disease\"}\n",
            "{\"TOKEN\": \"2031-04-12\"}\n",
            "TOKEN=\"500mg/day\"\n",
            // The same names over a word, a file, a rule or a call.
            "Password: at least 8 characters\n",
            "passphrase: none\n",
            "private_key = \"deploy-2031.pem\"\n",
            "private_key: id_ed25519\n",
            "private_key = load_key(\"site2\")\n",
            "headers = {\"x-api-key\": settings.service_v2}\n",
            "X-API-Key: <your key 1>\n",
            "access_token = \"YourAccessToken1234567\"\n",
            "client_secret = config.oauth2.ClientSecretValue\n",
            "cd /tmp;PWD=/Users/Reader1/visits-2\n",
        ] {
            assert_eq!(
                redact_text(text),
                None,
                "redacted study data or code: {text}"
            );
        }
        let table = serde_json::json!({"TOKEN": "hypertension", "password": "required", "access_token": "short-one"});
        let mut same = table.clone();
        redact_value(&mut same, &mut Redaction::default());
        assert_eq!(same, table);
    }

    /// What a stamp may name is every kind a detector gives.
    #[test]
    fn every_kind_is_read_back_from_a_stamp() {
        for detector in DETECTORS.iter() {
            let mut result = CallToolResult::success(vec![]);
            result.meta = Some(rmcp::model::Meta(
                serde_json::json!({REDACTION_META_KEY: {"count": 1, "kinds": [detector.kind]}})
                    .as_object()
                    .cloned()
                    .unwrap(),
            ));
            let kinds = redaction_of(&result).unwrap().kinds;
            assert_eq!(kinds, [detector.kind]);
        }
    }

    /// A study's word in the name, or capitals under `CREDENTIALS`, does not make a value study
    /// data. All invented.
    #[test]
    fn a_token_that_only_names_a_study_is_withheld() {
        for (name, value) in [
            ("PATIENT_PORTAL_TOKEN", "pp-123456-abcd"),
            ("SAMPLE_API_TOKEN", "key-123456"),
            ("SITE_TOKEN", "dev-123456"),
            ("SITE_TOKEN", "abc123456"),
            ("STUDY_TOKEN", "prod-1234-ab12"),
            ("STUDY_ACCESS_TOKEN", "STUDY-1234"),
            ("STUDY_AUTH_TOKEN", "STUDY-1234"),
            ("SITE_KEY_TOKEN", "SITE-1234"),
            ("SUBJECT_TOKEN", "subj-0012-abcdef"),
            ("SUBJECT_TOKEN", "SITE-0012"),
            ("RECORD_TOKEN", "A1B2-C3D4"),
            ("CREDENTIALS", "ADMIN PASSW"),
            ("CREDENTIALS", "MD, hunter2x99"),
            ("DB_CREDENTIALS", "ADMIN/SECRET"),
        ] {
            for text in [
                format!("{name}=\"{value}\"\n"),
                format!("{{\"{name}\": \"{value}\"}}"),
            ] {
                let (out, _) = redact_text(&text).unwrap_or_else(|| panic!("shown: {text}"));
                assert!(!out.contains(value), "{out}");
            }
        }
    }

    /// The same shapes when they do hold a secret. Values are assembled, so none sits in the
    /// source whole.
    #[test]
    fn secrets_in_the_shapes_research_code_uses_are_withheld() {
        let generated = ["Tr4il", "Mix9", "qZ"].concat();
        let hex = ["9A81", "C268", "476645C4E5F03428B8AC3AA7"].concat();
        let jwt = [
            "eyJhbGciOiJIUzI1NiJ9",
            "eyJzdWIiOiJpbnZlbnRlZCJ9",
            "c2lnbmF0dXJlLWludmVudGVk",
        ]
        .join(".");
        assert_eq!(hex.len(), 32);
        let small_hex = hex.to_lowercase();
        let short = ["Zq8Lm2", "Xv9Kd4"].concat();
        let long = [&short, "Rt6Yb1Nc7Wf3", "Hj5Pg0Vs2Ae8Qz4Mx1"].concat();
        assert_eq!(long.len(), 42);
        let typed = ["Hunter", "2023!x"].concat();
        for (text, secret) in [
            // The same names in title case, as headers and as options.
            (format!("Password: {typed}\n"), typed.clone()),
            (format!("Password = \"{long}\"\n"), long.clone()),
            (format!("Passwd: {typed}\n"), typed.clone()),
            (format!("dbPassword: '{typed}',\n"), typed.clone()),
            (format!("--password={typed} --db visits\n"), typed.clone()),
            (format!("api-key: {small_hex}\n"), small_hex.clone()),
            (format!("x-api-key: {small_hex}\n"), small_hex.clone()),
            (
                format!("curl -H 'X-Api-Key: {small_hex}' https://api.example.org\n"),
                small_hex.clone(),
            ),
            (format!("apiKey: \"{small_hex}\"\n"), small_hex.clone()),
            (format!("API key: {small_hex}\n"), small_hex),
            (format!("passphrase: {short}\n"), short),
            (format!("private_key: {long}\n"), long.clone()),
            (format!("client_secret = \"{long}\"\n"), long.clone()),
            (format!("access_token={long}\n"), long.clone()),
            (
                format!("https://example.org/cb?access_token={long}&state=demo\n"),
                long.clone(),
            ),
            (format!("\"refreshToken\": \"{long}\"\n"), long),
            (
                format!("Driver=SQL;Server=db.example.org;Uid=reader;Pwd={typed};\n"),
                typed,
            ),
            // A token is one under TOKEN too.
            (
                "{\"TOKEN\": \"dev-123456\"}\n".to_string(),
                "dev-123456".to_string(),
            ),
            (
                format!("{{\"TOKEN\": \"{generated}\"}}\n"),
                generated.clone(),
            ),
            // A key id with only peptide letters is a key id where the line says so.
            (
                "aws_access_key_id = AKIAGSTLVDERKQNFWYHM\n".to_string(),
                "AKIAGSTLVDERKQNFWYHM".to_string(),
            ),
            (
                format!("CREDENTIALS=\"{generated}, MD\"\n"),
                generated.clone(),
            ),
            (
                format!("SUBJECT_TOKEN={generated}{generated}\n"),
                generated.clone(),
            ),
            (
                "SERVICE_TOKEN=dev-123456\n".to_string(),
                "dev-123456".to_string(),
            ),
            (format!("API_KEY <- \"{generated}\"\n"), generated.clone()),
            (format!("db_password <- '{generated}'\n"), generated.clone()),
            (format!("password = \"{generated}\"\n"), generated.clone()),
            (format!("password: {generated}\n"), generated.clone()),
            (
                format!("{{\"api_key\": \"{generated}\"}}\n"),
                generated.clone(),
            ),
            (
                format!("https://api.example.org/q?api_key={hex}&db=gene\n"),
                hex.clone(),
            ),
            (format!("redcap_api_token <- \"{hex}\"\n"), hex.clone()),
            (
                format!("data = {{'token': '{hex}', 'content': 'record'}}\n"),
                hex.clone(),
            ),
            (format!("curl -d token={hex} -d content=record\n"), hex),
            (format!("gsk_{}\n", "a1".repeat(24)), "a1a1a1".to_string()),
            (format!("xai-{}\n", "b2".repeat(30)), "b2b2b2".to_string()),
            (format!("glpat-{}\n", "c3".repeat(10)), "c3c3c3".to_string()),
            (
                format!("{}_live_{}\n", "sk", "d4".repeat(12)),
                "d4d4d4".to_string(),
            ),
            (format!("Set-Cookie: session={jwt}; Path=/\n"), jwt),
        ] {
            let after = redacted(&text);
            assert!(!after.contains(&secret), "not withheld: {after}");
            assert_eq!(
                redact_text(&after),
                None,
                "a second pass found more: {after}"
            );
        }
    }

    /// A structured result has no text to match, so its names are read by the same rule.
    #[test]
    fn a_structured_result_loses_the_same_values() {
        let short = ["Zq8Lm2", "Xv9Kd4"].concat();
        let long = [&short, "Rt6Yb1Nc7Wf3"].concat();
        let mut value = serde_json::json!({
            "password": short, "Password": short, "x-api-key": long,
            "nested": [{"client_secret": long, "accessToken": long}], "TOKEN": long
        });
        let mut found = Redaction::default();
        redact_value(&mut value, &mut found);
        assert_eq!(found.count, 6, "{value}");
        assert!(!value.to_string().contains("Zq8"), "{value}");
    }

    /// The path exclusion above can only ever *permit*, so it needs the
    /// opposite assertion beside it: a real credential under the same names is
    /// still withheld. The predicate wants a leading separator **and** a `.`
    /// **and** two separators, and no format this module recognises has all
    /// three — an AWS 40-character secret has no `.` at all.
    #[test]
    fn the_path_exclusion_does_not_let_a_real_credential_through() {
        let secret = fake_secret();
        for text in [
            // The AWS detector does not consult `is_credential_value` at all.
            format!("aws_secret_access_key = {secret}\n"),
            format!("AWS_SECRET_ACCESS_KEY={secret}\n"),
            // Generic names, non-path values: still the generic detector's job.
            format!("GOOGLE_APPLICATION_CREDENTIALS={secret}\n"),
            format!("PRIVATE_KEY: {secret}\n"),
            format!("CREDENTIALS: {secret}\n"),
            // A base64 value that merely *contains* slashes is not a path: it
            // has no leading separator.
            "MY_SERVICE_TOKEN=ab/cd/efghijklmnopqrstuvwxyz0123456789\n".to_string(),
            // A JWT has dots but no leading separator.
            "SESSION_SECRET=eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N\n"
                .to_string(),
            // Rooted and dotted, but only ONE separator: not path-shaped.
            "CLIENT_SECRET=/abcdefghij.klmnopqrstuvwxyz0123456789\n".to_string(),
        ] {
            let redacted = redact_text(&text);
            assert!(
                redacted.is_some(),
                "a credential was NOT withheld: {text}"
            );
            let (after, _) = redacted.expect("checked");
            assert!(
                !after.contains(&secret) && !after.contains("eyJzdWIi"),
                "the value survived redaction: {after}"
            );
        }
    }

    #[test]
    fn redaction_is_idempotent() {
        let file = format!(
            "aws_secret_access_key = {}\nOPENAI_API_KEY: {}\n{}",
            fake_secret(),
            "not-a-real-key-0123456789",
            fake_pem()
        );
        let once = redacted(&file);
        assert_eq!(redact_text(&once), None, "a second pass found more: {once}");

        let cut_off: String = fake_pem().lines().take(2).collect::<Vec<_>>().join("\n");
        let once = redacted(&format!("{cut_off}\n$ next\n"));
        assert_eq!(redact_text(&once), None, "a second pass found more: {once}");
    }

    #[test]
    fn a_result_is_redacted_in_every_text_part_and_stamped() {
        let secret = fake_secret();
        let mut result = CallToolResult {
            content: vec![
                Content::text(format!("aws_secret_access_key = {secret}"))
                    .with_audience(vec![rmcp::model::Role::Assistant]),
                RawContent::Resource(RawEmbeddedResource {
                    meta: None,
                    resource: ResourceContents::TextResourceContents {
                        uri: "file:///x".into(),
                        mime_type: None,
                        text: fake_pem(),
                        meta: None,
                    },
                })
                .no_annotation(),
            ],
            structured_content: Some(
                serde_json::json!({ "OPENAI_API_KEY": "not-a-real-key-0123456789" }),
            ),
            is_error: None,
            meta: None,
        };
        let redaction = redact_call_tool_result(&mut result).expect("redacted");
        let serialized = serde_json::to_string(&result).unwrap();
        assert!(!serialized.contains(&secret), "{serialized}");
        assert!(
            !serialized.contains("b3BlbnNzaC1rZXktdjEAAAAA"),
            "{serialized}"
        );
        assert!(!serialized.contains("not-a-real-key"), "{serialized}");
        assert_eq!(redaction.count, 3);
        assert_eq!(redaction_of(&result), Some(redaction));
        // The audience annotation a tool set survives the rewrite.
        assert_eq!(
            result.content[0].audience(),
            Some(&vec![rmcp::model::Role::Assistant])
        );
    }

    fn display_resource(text: String) -> CallToolResult {
        CallToolResult::success(vec![Content::resource(
            ResourceContents::TextResourceContents {
                uri: "ui://biorouter/a2ui/58b6597b-e600-4eff-b7c1-a981b4cc5883".into(),
                mime_type: Some(crate::a2ui::MIME.into()),
                text,
                meta: None,
            },
        )
        .with_audience(vec![rmcp::model::Role::User])])
    }

    fn surface(text: &str, model: Value) -> String {
        serde_json::json!([{
            "version": "1.0",
            "createSurface": {
                "surfaceId": "example",
                "catalogId": crate::a2ui::CATALOG_ID,
                "components": [{"id":"root", "component":"Text", "text":text}],
                "dataModel": model
            }
        }])
        .to_string()
    }

    fn display_source(result: &CallToolResult) -> &str {
        let RawContent::Resource(resource) = &result.content[0].raw else {
            panic!("expected an embedded resource")
        };
        let ResourceContents::TextResourceContents { text, .. } = &resource.resource else {
            panic!("expected a text resource")
        };
        text
    }

    #[test]
    fn a2ui_redaction_preserves_json_and_masks_decoded_keys_and_values() {
        let input = surface(
            &format!("Example\n{}\nEnd", fake_pem()),
            serde_json::json!({
                (fake_key_id()): "retained",
                "nested": [{"OPENAI_API_KEY": fake_secret()}],
                "notes": [fake_key_id()]
            }),
        )
        .replace("AKIA", r"\u0041KIA")
        .replace("OPENAI", r"\u004fPENAI");
        crate::a2ui::parse_messages(&input).unwrap();
        let mut result = display_resource(input);
        let audit = redact_call_tool_result(&mut result).unwrap();
        let source = display_source(&result);
        let messages = crate::a2ui::parse_messages(source).unwrap();
        let body = &messages[0]["createSurface"];
        let text = body["components"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("Example\n"));
        assert!(text.ends_with("\nEnd"));
        assert!(text.contains("\n[REDACTED:private-key]\n"));
        assert_eq!(
            body["dataModel"]["[REDACTED:aws-access-key-id]"],
            "retained"
        );
        assert_eq!(
            body["dataModel"]["notes"][0],
            "[REDACTED:aws-access-key-id]"
        );
        assert_eq!(
            body["dataModel"]["nested"][0]["OPENAI_API_KEY"],
            "[REDACTED:secret-value]"
        );
        assert!(!source.contains("fakefakefake"));
        assert!(!source.contains(&fake_secret()));
        assert_eq!(audit.count, 4);
        assert_eq!(redaction_of(&result), Some(audit));
        let once = result.clone();
        assert!(redact_call_tool_result(&mut result).is_none());
        assert_eq!(result, once);
    }

    #[test]
    fn a2ui_withholds_invalid_or_ambiguous_payloads_and_keeps_wire_guards() {
        let secret = fake_key_id();
        let other = secret.replace("0000", "1111");
        for input in [
            format!(r#"{{"truncated":"{secret}""#),
            surface(
                "original",
                serde_json::json!({ (secret.clone()): 1, (other.clone()): 2 }),
            ),
            surface(
                "original",
                serde_json::json!({"row": [secret, fake_secret()]}),
            ),
        ] {
            let mut result = display_resource(input);
            let audit = redact_call_tool_result(&mut result).unwrap();
            assert_eq!(redaction_of(&result), Some(audit));
            let source = display_source(&result);
            crate::a2ui::parse_messages(source).unwrap();
            assert!(!source.contains("truncated"));
            assert!(!source.contains(&secret));
            assert!(!source.contains(&other));
            assert!(!source.contains(&fake_secret()));
        }
    }

    #[test]
    fn an_error_is_redacted_too() {
        let secret = fake_secret();
        let mut error = ErrorData::new(
            rmcp::model::ErrorCode::INTERNAL_ERROR,
            format!("Script failed.\nOutput:\naws_secret_access_key = {secret}\n"),
            Some(serde_json::json!({ "stdout": format!("aws_secret_access_key={secret}") })),
        );
        assert!(redact_error(&mut error).is_some());
        let serialized = serde_json::to_string(&error).unwrap();
        assert!(!serialized.contains(&secret), "{serialized}");
    }

    // ---- OP-P0-03a (2026-11-28) -------------------------------------------

    fn fake_api_key() -> String {
        format!("{}{}", "fake-provider-key-", "0123456789")
    }

    /// The `NAME=value` detector was anchored at the start of a line, so a `ps eww`
    /// listing (one process per line, the environment after the command) and
    /// `/proc/*/environ` (NUL-separated) passed with every value in them.
    #[test]
    fn op_p0_03a_name_value_pairs_anywhere_on_a_line_are_withheld() {
        let key = fake_api_key();
        let daemon_secret = "0123456789abcdef".repeat(4);
        for text in [
            format!(
                "  PID TTY STAT TIME COMMAND\n 4242 ?? S 0:01.23 /usr/bin/biorouterd agent \
                 HOME=/home/tester BIOROUTER_SERVER__SECRET_KEY={daemon_secret} \
                 OPENAI_API_KEY={key} PATH=/usr/bin\n"
            ),
            format!(
                "HOME=/home/tester\0OPENAI_API_KEY={key}\0BIOROUTER_SERVER__SECRET_KEY={daemon_secret}\0PATH=/usr/bin\0"
            ),
            format!(
                "\"Env\": [\"PATH=/usr/bin\", \"OPENAI_API_KEY={key}\", \"BIOROUTER_SERVER__SECRET_KEY={daemon_secret}\"]"
            ),
            format!("export A=1; export OPENAI_API_KEY={key}; export BIOROUTER_SERVER__SECRET_KEY={daemon_secret}; export PATH=/usr/bin"),
        ] {
            let out = redacted(&text);
            assert!(
                !out.contains(&key) && !out.contains(&daemon_secret),
                "a value survived: {out:?}"
            );
            assert!(out.contains("PATH=/usr/bin"), "{out:?}");
        }
    }

    /// Review round 1: a pair after the `=`, `:`, `/`, `-` or `{` of an option, a label or a
    /// path, and a pair inside the value of a pair whose name is no secret's.
    #[test]
    fn op_p0_03a_pairs_after_any_non_name_character_are_withheld() {
        let key = fake_api_key();
        for text in [
            format!("docker run --env=OPENAI_API_KEY={key} image\n"),
            format!("env:OPENAI_API_KEY={key}\n"),
            format!("x=OPENAI_API_KEY={key}\n"),
            format!("{{OPENAI_API_KEY={key}}}\n"),
            format!("/run/secrets/OPENAI_API_KEY={key}\n"),
            format!("wrapper-OPENAI_API_KEY={key}\n"),
            format!("cmd --set=A=1 --env=\"OPENAI_API_KEY={key}\"\n"),
            format!("a=b=c=OPENAI_API_KEY={key}\n"),
        ] {
            let out = redacted(&text);
            assert!(!out.contains(&key), "a value survived: {out:?}");
        }
    }

    /// A pathological run of pairs inside pairs costs a bounded number of searches.
    #[test]
    fn op_p0_03a_nested_pairs_stay_cheap() {
        let text = "A=".repeat(100_000);
        let started = std::time::Instant::now();
        assert_eq!(redact_text(&text), None);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "took {:?}",
            started.elapsed()
        );
    }

    /// Review round 1: the user-action key on a line of its own (`grep -o`, a pretty-printed
    /// record, `grep` with the file's name in front) is withheld.
    #[test]
    fn op_p0_03a_a_user_action_key_alone_on_a_line_is_withheld() {
        let key = "0123456789abcdef".repeat(4);
        for text in [
            format!("\"key\":\"{key}\"\n"),
            format!("{{\n  \"version\": 1,\n  \"pid\": 4242,\n  \"key\": \"{key}\"\n}}\n"),
            format!(
                "/home/tester/.local/state/biorouter/daemon/user-action-key.json:\"key\":\"{key}\"\n"
            ),
        ] {
            let (out, kinds) = redact_text(&text).expect("redacted");
            assert!(!out.contains(&key), "{out}");
            assert!(kinds.contains(&"user-action-key"), "{kinds:?}");
        }
    }

    /// Review round 1: review links written with HTML-escaped ampersands, JSON-escaped
    /// slashes or percent-encoded inside another URL.
    #[test]
    fn op_p0_03a_escaped_review_links_are_withheld() {
        let token = "AbCdEf0123456789";
        for (link, secret) in [
            (
                "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE000001&amp;token=abcdefghijklmn"
                    .to_string(),
                "abcdefghijklmn".to_string(),
            ),
            (
                r"https:\/\/figshare.com\/s\/0123456789abcdef0123".to_string(),
                "0123456789abcdef0123".to_string(),
            ),
            (
                format!("https%3A%2F%2Fzenodo.org%2Frecords%2F1%3Ftoken%3D{token}"),
                token.to_string(),
            ),
            (
                format!("https://osf.io/ab12c/?x=1&amp;view_only={token}"),
                token.to_string(),
            ),
            (
                format!(r#"{{"url":"https:\/\/datadryad.org\/stash\/share\/{token}"}}"#),
                token.to_string(),
            ),
        ] {
            let (out, kinds) = redact_text(&format!("Reviewers: {link} (until publication)"))
                .expect("redacted");
            assert!(!out.contains(&secret), "{out}");
            assert!(kinds.contains(&"review-link"), "{kinds:?}");
        }
    }

    /// The shared daemon's user-action key record, as a recursive reader that names an
    /// ancestor folder (`grep -r . ~/.local/state/biorouter`, which the argument scan does
    /// not refuse) prints it.
    #[test]
    fn op_p0_03a_a_user_action_key_record_is_withheld() {
        let key = "0123456789abcdef".repeat(4);
        let record = format!(
            r#"{{"version":1,"profile_id":"fake-profile","instance_id":"fake-instance","pid":4242,"key":"{key}"}}"#
        );
        for text in [
            record.clone(),
            format!("/home/tester/.local/state/biorouter/daemon/user-action-key.json:{record}\n"),
        ] {
            let (out, kinds) = redact_text(&text).expect("redacted");
            assert!(!out.contains(&key), "{out}");
            assert!(out.contains("\"instance_id\":\"fake-instance\""), "{out}");
            assert!(kinds.contains(&"user-action-key"), "{kinds:?}");
        }
    }

    #[test]
    fn op_p0_03a_record_field_order_preserves_neighboring_text() {
        let sample = "0123456789abcdef".repeat(4);
        let field = format!(r#""key":"{sample}""#);
        let instance = r#""instance_id":"sample-instance""#;
        let label = r#""label":"ordinary""#;
        for fields in [
            [&field, instance, label],
            [label, &field, instance],
            [instance, label, &field],
        ] {
            let input = format!("before\n{{{}}}\nafter", fields.join(","));
            let (kept, kinds) = redact_text(&input).expect("fixture record was recognized");
            assert!(!kept.contains(&sample));
            assert!(kinds.contains(&"user-action-key"));
            assert!(kept.starts_with("before\n{") && kept.ends_with("}\nafter"));
            assert!(kept.contains(instance) && kept.contains(label));
            assert!(redact_text(&kept).is_none());
        }
    }

    /// A password in a URL's user information (`.git-credentials`, `git remote -v`, a
    /// connection string) is withheld; the user name and host are kept.
    #[test]
    fn op_p0_03a_credentials_in_urls_are_withheld() {
        let token = format!("ghp_{}", "a".repeat(36));
        for (text, secret, kept) in [
            (
                format!("https://tester:{token}@github.com\n"),
                token.clone(),
                "https://tester:",
            ),
            (
                format!("origin\thttps://tester:{token}@github.com/o/r.git (fetch)\n"),
                token.clone(),
                "@github.com/o/r.git (fetch)",
            ),
            (
                "DATABASE_URL is postgres://app:S3cretPassw0rd@db.internal:5432/app".to_string(),
                "S3cretPassw0rd".to_string(),
                "postgres://app:",
            ),
            (
                "redis://:hunter2fake@localhost:6379/0".to_string(),
                "hunter2fake".to_string(),
                "@localhost:6379/0",
            ),
        ] {
            let (out, kinds) = redact_text(&text).expect("redacted");
            assert!(!out.contains(&secret), "{out}");
            assert!(out.contains(kept), "{out}");
            assert!(
                kinds.contains(&"url-credential") || kinds.contains(&"api-token"),
                "{kinds:?}"
            );
        }
    }

    /// B3 idea 4: private reviewer and embargo links are bearer secrets for unpublished data.
    #[test]
    fn op_p0_03a_review_and_embargo_links_are_withheld() {
        let token = "AbCdEf0123456789";
        for (link, secret) in [
            (
                "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE000001&token=abcdefghijklmn"
                    .to_string(),
                "abcdefghijklmn".to_string(),
            ),
            (
                format!("https://zenodo.org/records/1234567?token={token}"),
                token.to_string(),
            ),
            (
                "https://figshare.com/s/0123456789abcdef0123".to_string(),
                "0123456789abcdef0123".to_string(),
            ),
            (
                format!("https://datadryad.org/stash/share/{token}"),
                token.to_string(),
            ),
            (
                format!("https://osf.io/ab12c/?view_only={token}"),
                token.to_string(),
            ),
        ] {
            let (out, kinds) =
                redact_text(&format!("Reviewers: {link} (until publication)")).expect("redacted");
            assert!(!out.contains(&secret), "{out}");
            assert!(out.ends_with(" (until publication)"), "{out}");
            assert!(kinds.contains(&"review-link"), "{kinds:?}");
        }
    }

    /// A second pass over what the new detectors wrote finds nothing more.
    #[test]
    fn op_p0_03a_new_redactions_are_idempotent() {
        let key = fake_api_key();
        let text = format!(
            "4242 ?? S biorouterd OPENAI_API_KEY={key}\0BIOROUTER_SERVER__SECRET_KEY={}\0\n\
             https://tester:S3cretPassw0rd@github.com\n\
             https://figshare.com/s/0123456789abcdef0123\n\
             {{\"version\":1,\"profile_id\":\"p\",\"instance_id\":\"i\",\"pid\":1,\"key\":\"{}\"}}\n",
            "0123456789abcdef".repeat(4),
            "0123456789abcdef".repeat(4)
        );
        let (once, kinds) = redact_text(&text).expect("redacted");
        for kind in [
            "secret-value",
            "url-credential",
            "review-link",
            "user-action-key",
        ] {
            assert!(kinds.contains(&kind), "{kind} missing from {kinds:?}");
        }
        assert_eq!(redact_text(&once), None, "a second pass found more: {once}");
    }

    /// Mid-line pairs, URLs and links that hold no credential pass untouched.
    #[test]
    fn op_p0_03a_ordinary_pairs_urls_and_links_pass_untouched() {
        for text in [
            "docker run -e OPENAI_API_KEY=$OPENAI_API_KEY -e DEBUG=1 image\n",
            "make MAX_TOKEN=4096 BUILD_ID=20260911.3\n",
            "env TOKENIZER=tiktoken ACCESS_LOG=/var/log/access.log ./run\n",
            "x = call(API_KEY=os.environ[\"API_KEY\"], retries=3)\n",
            "HOME=/home/tester\0PATH=/usr/bin\0LANG=C.UTF-8\0",
            "postgres://user:password@localhost:5432/db\n",
            "https://x-access-token:${GITHUB_TOKEN}@github.com/o/r.git\n",
            "ssh://git@github.com/o/r.git and http://[::1]:8080/ok\n",
            "https://example.com/search?q=a&lang=en#top\n",
            "https://zenodo.org/records/1234567 and https://figshare.com/articles/dataset/x/1\n",
            "https://www.ncbi.nlm.nih.gov/geo/query/acc.cgi?acc=GSE000001\n",
            "https://osf.io/ab12c/ and https://datadryad.org/dataset/doi:10.5061/dryad.x\n",
            r#"{"version":1,"name":"cache","key":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
            "cmd --set=DEBUG=1 --env=MODE=fast x=y=z\n",
            "/opt/app/LOG_LEVEL=debug and env:TZ=UTC\n",
            "\"key\": \"short-cache-key\"\n",
        ] {
            assert_eq!(redact_text(text), None, "redacted ordinary text: {text:?}");
        }
    }

    // ---- OP-P0-03a review round 2 -----------------------------------------

    /// `grep -n`, `grep -rno` and a context line put a line number, or the file's name and a
    /// `-`, in front of the key; a record's fields may come in another order.
    #[test]
    fn op_p0_03a_round2_the_user_action_key_in_grep_shapes_is_withheld() {
        let key = "0123456789abcdef".repeat(4);
        for text in [
            format!("/x/user-action-key.json:1:\"key\":\"{key}\"\n"),
            format!("/x/user-action-key.json:5:  \"key\": \"{key}\",\n"),
            format!("5:  \"key\": \"{key}\",\n"),
            format!("/x/user-action-key.json-  \"key\": \"{key}\"\n"),
            format!("/x/user-action-key.json-5-  \"key\": \"{key}\"\n"),
            format!(r#"{{"key":"{key}","pid":1,"instance_id":"fake-instance"}}"#),
            format!(r#"{{"version":1,"instance_id":"i","profile_id":"p","pid":1,"key":"{key}"}}"#),
        ] {
            let (out, kinds) = redact_text(&text).expect("redacted");
            assert!(!out.contains(&key), "{out}");
            assert!(kinds.contains(&"user-action-key"), "{kinds:?}");
        }
    }

    /// In `/proc/*/environ` text a value runs to the NUL that ends it, whatever it holds.
    #[test]
    fn op_p0_03a_round2_a_value_before_a_nul_runs_to_the_nul() {
        for password in [
            "Pa55;word",
            "Pa55&word99",
            "Ab12#cdefghij",
            "Ab3(xyz!9qq",
            "$ecret12345",
            "pass word with spaces",
            "a|b'c\"d,e",
        ] {
            for text in [
                format!("HOME=/h\0DB_PASSWORD={password}\0PATH=/x\0"),
                format!("DB_PASSWORD={password}\0PATH=/x\0"),
                format!("HOME=/h\0DB_PASSWORD={password}"),
            ] {
                let out = redacted(&text);
                assert!(!out.contains(password), "{password:?} survived: {out:?}");
                assert!(out.contains("PATH=/x") || !text.contains("PATH"), "{out:?}");
            }
        }
        // A short or path-shaped value, or a name that holds no secret, passes.
        for text in [
            "HOME=/h\0PATH=/usr/bin\0LANG=C.UTF-8\0",
            "HOME=/h\0GOOGLE_APPLICATION_CREDENTIALS=/home/u/.config/gcloud/a.json\0",
            "HOME=/h\0MAX_TOKEN=4096\0",
        ] {
            assert_eq!(redact_text(text), None, "redacted {text:?}");
        }
    }

    #[test]
    fn nul_framed_values_include_continuation_lines() {
        let marker = "[REDACTED:secret-value]";
        let field = "DB_PASSWORD=sample-123\nsecond fixture line";
        for (before, after) in [
            ("", "\0MODE=demo\0"),
            ("ordinary header\n", "\0MODE=demo\0\nordinary footer"),
            ("MODE=demo\0", "\0PATH=/x\0"),
            ("MODE=demo\0", ""),
            ("MODE=demo\0", "\0\nordinary footer"),
        ] {
            let input = format!("{before}{field}{after}");
            let (output, kinds) = redact_text(&input).unwrap();
            assert_eq!(output, format!("{before}DB_PASSWORD={marker}{after}"));
            assert_eq!(kinds, ["secret-value"]);
            assert_eq!(redact_text(&output), None);
        }
    }

    /// Python's dict repr, a value inside escaped quotes, a URL with JSON-escaped slashes, and
    /// the standard database password variables.
    #[test]
    fn op_p0_03a_round2_more_shapes_are_withheld() {
        let key = fake_api_key();
        for (text, secret) in [
            (
                format!("{{'OPENAI_API_KEY': '{key}', 'HOME': '/h'}}"),
                key.clone(),
            ),
            (
                format!("{{\"command\": \"OPENAI_API_KEY=\\\"{key}\\\" ./run\"}}"),
                key.clone(),
            ),
            (
                r#"{"url":"https:\/\/tester:S3cretPassw0rd@github.com\/o\/r.git"}"#.to_string(),
                "S3cretPassw0rd".to_string(),
            ),
            (
                "PGPASSWORD=S3cretPassw0rd psql\n".to_string(),
                "S3cretPassw0rd".to_string(),
            ),
            (
                "MYSQL_PWD=S3cretPassw0rd mysql\n".to_string(),
                "S3cretPassw0rd".to_string(),
            ),
            (
                "HOME=/h\0PGPASSWORD=S3cretPassw0rd\0".to_string(),
                "S3cretPassw0rd".to_string(),
            ),
        ] {
            let out = redacted(&text);
            assert!(!out.contains(&secret), "a value survived: {out:?}");
        }
        for text in [
            "{'name': 'cache', 'size': 'large'}",
            "{'API_KEY': os.environ['API_KEY']}",
            "PGHOST=db.internal PGPORT=5432\n",
        ] {
            assert_eq!(redact_text(text), None, "redacted {text:?}");
        }
    }

    /// Figshare's download form of a private link carries the token as `private_link=`.
    #[test]
    fn op_p0_03a_round2_figshare_download_links_are_withheld() {
        let token = "0123456789abcdef0123";
        for link in [
            format!("https://figshare.com/ndownloader/files/1?private_link={token}"),
            format!("https://ndownloader.figshare.com/files/1?private_link={token}"),
            format!("https://figshare.com/ndownloader/files/1?x=1&amp;private_link={token}"),
        ] {
            let (out, kinds) = redact_text(&format!("Data: {link} (private)")).expect("redacted");
            assert!(!out.contains(token), "{out}");
            assert!(kinds.contains(&"review-link"), "{kinds:?}");
        }
        assert_eq!(
            redact_text("https://figshare.com/ndownloader/files/1234567\n"),
            None
        );
    }

    /// One long token of pairs inside pairs costs one pass over it, not one per pair.
    #[test]
    fn op_p0_03a_round2_a_long_token_of_pairs_stays_linear() {
        let key = fake_api_key();
        let text = format!("{}OPENAI_API_KEY={key}", "A=".repeat(500_000));
        let started = std::time::Instant::now();
        let out = redacted(&text);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "took {:?}",
            started.elapsed()
        );
        assert!(!out.contains(&key), "the nested value survived");
    }

    /// Every secret a built-in provider asks the store for is a name this
    /// module recognises — the pin on [`STORE_KEY_NAMES`] and the suffix rule.
    #[test]
    fn every_provider_secret_key_is_recognised() {
        let mut missing = Vec::new();
        for metadata in crate::providers::builtin_provider_metadata() {
            for key in metadata.config_keys.iter().filter(|k| k.secret) {
                let line = format!("{}: abcdefgh0123456789\n", key.name);
                if redact_text(&line).is_none() {
                    missing.push(format!("{} ({})", key.name, metadata.name));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "secret config keys the output redactor would not recognise: {missing:?}"
        );
    }

    /// SCOPE 3.8 (D24): what `origin/main` shows stays shown. An OAuth field in a lower-case
    /// JSON record and an OAuth parameter in a URL are outside the floor's shapes (private
    /// keys, AWS keys, the provider key store, distinctive provider tokens, secret-named pairs
    /// and URL passwords), so they pass untouched.
    #[test]
    fn oauth_shaped_values_main_shows_pass_untouched() {
        for text in [
            r#"{"access_token":"synthetic-fixture-583","token_type":"Bearer","expires_in":60}"#,
            r#"{"refresh_token":"synthetic-fixture-583","id_token":"synthetic-fixture-584"}"#,
            "https://example.org/callback?access_token=synthetic-fixture-583&state=demo",
            "client_id=demo&client_secret=synthetic-fixture-583&grant_type=refresh_token",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
    }

    /// A Codex `auth.json` printed by a tool loses its tokens and keeps its shape.
    #[test]
    fn a_codex_auth_file_is_withheld() {
        let token = |prefix: &str| format!("{prefix}{}", "A1b2C3d4".repeat(8));
        let body = format!(
            r#"{{"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{{"id_token":"{}","access_token":"{}","refresh_token":"{}","account_id":"acct-1"}},"last_refresh":"2026-12-01T00:00:00Z"}}"#,
            token("eyJhbGciOi.eyJzdWIi."),
            token("eyJ0eXAi."),
            token("rt_")
        );
        let out = redacted(&body);
        for kept in [
            "\"auth_mode\":\"chatgpt\"",
            "\"account_id\":\"acct-1\"",
            "last_refresh",
        ] {
            assert!(out.contains(kept), "{kept} kept: {out}");
        }
        assert!(!out.contains("A1b2C3d4"), "every token withheld: {out}");
        // Pretty-printed, as `jq . auth.json` prints it.
        let pretty = format!("{{\n  \"refresh_token\": \"{}\"\n}}", token("rt_"));
        assert!(!redacted(&pretty).contains("A1b2C3d4"));
    }

    /// A tool's JSON is JSON after its secrets are withheld, whatever the name's case, the layout
    /// and the nesting, and a second pass finds nothing more in it.
    #[test]
    fn every_json_result_still_parses() {
        let value = "q7Rt9xLm2zz";
        assert_eq!(
            redacted(&format!(r#"{{"DB_PASSWORD":"{value}"}}"#)),
            r#"{"DB_PASSWORD":"[REDACTED:secret-value]"}"#
        );
        let long = "A1b2C3d4".repeat(6);
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            "MIIEvQIBADANBg".repeat(5)
        );
        let secrets = [
            ("DB_PASSWORD", value),
            ("API_KEY", value),
            ("apiKey", value),
            ("password", value),
            ("Password", "it's-q7Rt9xLm2zz"),
            ("dbPassword", value),
            ("x-api-key", value),
            ("client_secret", &long),
            ("CLIENT_SECRET", &long),
            ("access_token", &long),
            ("private_key", &pem),
            ("privateKey", &pem.replace('\n', "\r\n")),
            ("url", "postgres://reader:q7Rt9xLm2zz@db.example.org/study"),
            ("env", "DB_PASSWORD=q7Rt9xLm2zz"),
            (
                "command",
                "run --set 'API_KEY=\"q7Rt9xLm2zz\"' && password='q7Rt9xLm2zz'",
            ),
            (
                "note",
                "password: \"q7Rt9xLm2zz\", then Uid=reader;Pwd=q7Rt9xLm2zz;",
            ),
        ];
        for (name, secret) in secrets {
            for json in [
                serde_json::json!({ name: secret }),
                serde_json::json!({ "before": [1, { name: secret, "after": "Quality" }], "n": null }),
                serde_json::json!([{ "text": serde_json::json!({ name: secret }).to_string() }]),
            ] {
                for text in [
                    json.to_string(),
                    serde_json::to_string_pretty(&json).unwrap(),
                    json.to_string().replace("\":", "\" : "),
                ] {
                    let out = redacted(&text);
                    let read: Result<Value, _> = serde_json::from_str(&out);
                    assert!(read.is_ok(), "{name}: {text}\nbecame\n{out}");
                    assert_eq!(redacted(&out), out, "a second pass changed {name}");
                }
            }
            let once = redacted(&serde_json::json!({ name: secret }).to_string());
            assert!(once.contains("[REDACTED:"), "{name} shown: {once}");
        }
    }

    /// Ordinary JSON with these field names but no token in them passes.
    #[test]
    fn ordinary_token_fields_pass_untouched() {
        for text in [
            r#"{"access_token": "short-one"}"#,
            r#"{"refresh_token": "Use the token from your account settings page here"}"#,
            r#"{"id_token": "/Users/someone/projects/app/config/tokens/id_token_file.json"}"#,
            r#"{"access_token": ""}"#,
        ] {
            assert_eq!(redacted(text), text, "{text}");
        }
    }
}
