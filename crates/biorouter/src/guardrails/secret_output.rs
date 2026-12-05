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
//!   * provider token prefixes; Google (`ya29.`, `1//0`, `GOCSPX-`), Slack
//!     (`xoxe`, `xapp-`) and Dropbox (`sl.`) account tokens; OAuth fields
//!     (`access_token`, `refreshToken`, `client_secret`, …) as the quoted key of
//!     a record or a URL or form parameter, never as a name in code; the
//!     `secret` of an MSAL token cache entry; signed JWT shapes; and explicitly
//!     labeled XOAUTH2 initial responses;
//!   * the password in a URL's user information (`https://user:token@host`);
//!   * the token of a private reviewer or embargo link
//!     (`biorouter_mcp::secret_guard::REVIEW_LINK_PATTERNS`);
//!   * the shared daemon's user-action key record.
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

/// The OAuth fields that hold a token or a client secret, in the lower-case and camel-case
/// spellings OAuth responses, SDK caches and the AWS, Azure and Box CLIs' files use. These
/// count as a secret's name only as a quoted key of a record (JSON, Python's dict repr,
/// structured content), a NUL-framed `name=value` (a process's `environ`), or a parameter
/// (`name=value` after a URL's `?`, `&`, `#` or `;`, a quote, a blank, a NUL, an option's
/// dash, a colon, a slash or an outer pair's `=`; [`is_record_secret_name`]), because code
/// spells them the same way (`access_token = self._session.access_token_value`).
const OAUTH_SECRET_NAMES: &[&str] = &[
    "access_token",
    "accessToken",
    "bearer_token",
    "bearerToken",
    "client_secret",
    "clientSecret",
    "id_token",
    "idToken",
    "refresh_token",
    "refreshToken",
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

/// A secret's name as the quoted key of a record, a parameter or a NUL-framed pair: a
/// [`is_secret_name`] name or one of the [`OAUTH_SECRET_NAMES`].
fn is_record_secret_name(name: &str) -> bool {
    is_secret_name(name) || OAUTH_SECRET_NAMES.contains(&name)
}

/// Whether the text at `start..end` does not continue a run of base64 on either side: no
/// letter, digit, `+` or `/` before it, and none of those, `_` or `-` after it. A Google
/// refresh token (`1//0…`) stands alone; a `1//0` inside base64 data (`…+1//0…`) does not.
fn stands_alone(text: &str, start: usize, end: usize) -> bool {
    let base64 = |c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '/');
    let before = text.get(..start).and_then(|head| head.chars().next_back());
    let after = text.get(end..).and_then(|tail| tail.chars().next());
    !before.is_some_and(base64) && !after.is_some_and(|c| base64(c) || matches!(c, '_' | '-'))
}

/// A value worth withholding as a Dropbox token: one with a digit, an upper-case and a
/// lower-case letter after its `sl.` prefix, which a long identifier after `sl.` (a module
/// alias's attribute) does not have.
fn is_mixed_token(token: &str) -> bool {
    let body = token.split_once('.').map_or("", |(_, body)| body);
    body.chars().any(|c| c.is_ascii_digit())
        && body.chars().any(|c| c.is_ascii_uppercase())
        && body.chars().any(|c| c.is_ascii_lowercase())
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

/// What a detector's match must also satisfy before its value is withheld.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// Nothing: the shape alone is unambiguous.
    Always,
    /// The `name` group is a secret name and the `value` group looks like a literal
    /// credential ([`is_secret_name`], [`is_credential_value`]).
    SecretName,
    /// As [`Check::SecretName`], for the quoted key of a record, where an OAuth field's name
    /// counts too ([`is_record_secret_name`]).
    RecordName,
    /// The `value` group of an OAuth parameter looks like a credential, with a digit in it.
    /// A bare value is read as code is (no code punctuation), so `access_token=YOUR_TOKEN`,
    /// `refresh_token={token}` and `f(a, refresh_token=value2)` stay; a quoted one loses its
    /// quotes and is read as a literal.
    UrlParameter,
    /// The value group is a literal credential, not a reference, a placeholder or a marker
    /// this module wrote ([`is_credential_value`] of a quoted value).
    Literal,
    /// The whole match is a token with a digit, an upper-case and a lower-case letter after
    /// its prefix ([`is_mixed_token`]).
    MixedToken,
    /// The match does not continue a run of base64 on either side ([`stands_alone`]).
    Standalone,
    /// The value group is a password in a URL, not a placeholder ([`is_url_password`]).
    UrlPassword,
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
            Check::Always,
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
            Check::Always,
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
        // `"NAME": "value"`: the keyring blob, JSON configs, an OAuth response or token
        // cache (`"refresh_token": "…"`, `"accessToken": "…"`).
        d(
            "secret-value",
            r#""(?P<name>[A-Za-z_][A-Za-z0-9_]*)"\s*:\s*"(?P<value>(?:[^"\\\n]|\\.)*)""#,
            2,
            Check::RecordName,
        ),
        // `'NAME': 'value'` — Python's repr of a dict (`print(os.environ)`,
        // `psutil.Process(pid).environ()`).
        d(
            "secret-value",
            r#"'(?P<name>[A-Za-z_][A-Za-z0-9_]*)'\s*:\s*'(?P<value>(?:[^'\\\n]|\\.)*)'"#,
            2,
            Check::RecordName,
        ),
        // An OAuth token as a parameter (OP-P0-03): an implicit grant's redirect
        // (`#access_token=…`), a token request (`refresh_token=…`), a `curl -d` body, an
        // `export`, a `ps eww` line, a process's `environ`. The parameter starts the text or
        // a line or follows `?`, `&`, `#`, `;`, a quote, a blank, a NUL, a dash (an option,
        // `--refresh_token=…`), a colon (`env:refresh_token=…`), a slash or an `=` (an outer
        // pair, `--env=access_token=…`), in either spelling of [`OAUTH_SECRET_NAMES`], and its
        // value may be quoted. An attribute (`self.refresh_token=…`) and a keyword argument in
        // code (`f(refresh_token=value)`) follow a dot or a bracket and are not read here; one
        // after a comma and a space (`f(a, refresh_token=value2)`) is, and
        // [`Check::UrlParameter`] keeps it.
        d(
            "secret-value",
            oauth_parameter_pattern().as_str(),
            2,
            Check::UrlParameter,
        ),
        // A token in an MSAL token cache (the Azure CLI's `msal_token_cache.json`, OP-P0-03):
        // the `secret` of an entry whose `credential_type` names a token (`AccessToken`,
        // `RefreshToken`, `IdToken`), before or after it in one object, across lines, since
        // MSAL writes the cache indented.
        d(
            "secret-value",
            r#""credential_type"\s*:\s*"[A-Za-z_]*Token[A-Za-z_]*"[^{}]*?"secret"\s*:\s*"([^"\\\s]+)""#,
            1,
            Check::Literal,
        ),
        d(
            "secret-value",
            r#""secret"\s*:\s*"([^"\\\s]+)"[^{}]*?"credential_type"\s*:\s*"[A-Za-z_]*Token[A-Za-z_]*""#,
            1,
            Check::Literal,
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
        // Google: an OAuth access token (`ya29.`, with dots in a service account's,
        // `ya29.c.…`), a refresh token (`1//0…`) and an OAuth client secret (`GOCSPX-`). A
        // refresh token's `1//0` must not continue a run of base64 on either side (`…+1//0…`,
        // `…/1//0…`), which is checked beside the match rather than matched, so two tokens one
        // space apart are each found.
        d(
            "api-token",
            r"\bya29\.[A-Za-z0-9_-][A-Za-z0-9._-]{18,}[A-Za-z0-9_-]",
            0,
            Check::Always,
        ),
        d("api-token", r"1//0[A-Za-z0-9_-]{20,}", 0, Check::Standalone),
        d(
            "api-token",
            r"\bGOCSPX-[A-Za-z0-9_-]{20,}",
            0,
            Check::Always,
        ),
        d(
            "api-token",
            r"\b(?:xoxe\.xox[pb]-|xoxe[-.]|xapp-)[A-Za-z0-9-]{10,}",
            0,
            Check::Always,
        ),
        // Dropbox's short-lived access token (`sl.…`, and `sl.u.…` with dots in it), with a
        // digit, an upper-case and a lower-case letter, unlike an identifier after `sl.`.
        d(
            "api-token",
            r"\bsl\.[A-Za-z0-9_-][A-Za-z0-9._-]{30,}[A-Za-z0-9_-]",
            0,
            Check::MixedToken,
        ),
        d(
            "jwt",
            r"\b(eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{16,})(?:[^A-Za-z0-9_-]|$)",
            1,
            Check::Always,
        ),
        d(
            "xoauth2",
            r"(?i)\bAUTHENTICATE[ \t]+XOAUTH2[ \t]+([A-Za-z0-9+/]{24,}={0,2})(?:[^A-Za-z0-9+/=]|$)",
            1,
            Check::Always,
        ),
        d("api-token", r"\bhf_[A-Za-z0-9]{30,}\b", 0, Check::Always),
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
        if is_credential_value(value, quoted) {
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
    (is_name && is_record_secret_name(name)).then_some(value)
}

/// The pattern of [`Check::UrlParameter`]'s detector: an [`OAUTH_SECRET_NAMES`] name after
/// the start of a line, `?`, `&`, `#`, `;`, a quote, a blank, a NUL, `:`, `/`, `=` or `-`,
/// then `=` and a value in double quotes, in single quotes, or bare up to the next `&`,
/// blank, `#`, quote, `<`, `>`, `;` or NUL.
fn oauth_parameter_pattern() -> String {
    format!(
        r#"(?m)(?:^|[?&#;"' \t\x00:/=-])(?P<name>{})=(?P<value>"[^"\n\x00]*"|'[^'\n\x00]*'|[^&\s#"'<>;\x00]+)"#,
        OAUTH_SECRET_NAMES.join("|")
    )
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
            out.push_str("\n[REDACTED:private-key]\n");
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
            let body = text.get(body_start..body_end).unwrap_or("").trim();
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
                Check::Always => {}
                Check::Literal => {
                    if !caps
                        .get(detector.group)
                        .is_some_and(|m| is_credential_value(m.as_str(), true))
                    {
                        continue;
                    }
                }
                Check::MixedToken => {
                    if !caps
                        .get(detector.group)
                        .is_some_and(|m| is_mixed_token(m.as_str()))
                    {
                        continue;
                    }
                }
                Check::Standalone => {
                    if !stands_alone(text, whole.start(), whole.end()) {
                        continue;
                    }
                }
                Check::UrlParameter => {
                    if !caps.name("value").is_some_and(|m| {
                        let raw = m.as_str();
                        let inner = raw
                            .strip_prefix('"')
                            .and_then(|v| v.strip_suffix('"'))
                            .or_else(|| raw.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')));
                        let (value, quoted) = inner.map_or((raw, false), |inner| (inner, true));
                        is_credential_value(value, quoted)
                            && value.chars().any(|c| c.is_ascii_digit())
                    }) {
                        continue;
                    }
                }
                Check::SecretName | Check::RecordName => {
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
                    let named = if detector.check == Check::RecordName {
                        is_record_secret_name(name.as_str())
                    } else {
                        is_secret_name(name.as_str())
                    };
                    if !named || !is_credential_value(unquoted, quoted) {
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
                }
                Check::UrlPassword => {
                    if !caps
                        .get(detector.group)
                        .is_some_and(|m| is_url_password(m.as_str()))
                    {
                        continue;
                    }
                }
            }
            if let Some(m) = caps.get(detector.group) {
                if !m.as_str().is_empty() {
                    spans.push((m.start(), m.end(), detector.kind));
                }
            }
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
                ResourceContents::TextResourceContents { uri, text, .. } => {
                    redact_in_place(uri, &mut redaction);
                    redact_in_place(text, &mut redaction);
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

fn redact_value(value: &mut Value, redaction: &mut Redaction) {
    match value {
        Value::String(s) => redact_in_place(s, redaction),
        Value::Array(items) => {
            for item in items {
                redact_value(item, redaction);
            }
        }
        Value::Object(map) => {
            // An MSAL token cache entry (OP-P0-03): its `secret` is the token when its
            // `credential_type` names one.
            if map
                .get("credential_type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind.contains("Token"))
            {
                if let Some(Value::String(secret)) = map.get_mut("secret") {
                    if is_credential_value(secret, true) {
                        *secret = "[REDACTED:secret-value]".to_string();
                        redaction.absorb(&["secret-value"]);
                    }
                }
            }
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
                    if is_record_secret_name(key) && is_credential_value(s, true) {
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

    #[test]
    fn oauth_token_fields_are_withheld_in_json_records() {
        let sample = "synthetic-fixture-583";
        for name in [
            "access_token",
            "accessToken",
            "bearer_token",
            "bearerToken",
            "client_secret",
            "clientSecret",
            "id_token",
            "idToken",
            "refresh_token",
            "refreshToken",
        ] {
            let text = format!(r#"{{"{name}":"{sample}","token_type":"Bearer","expires_in":60}}"#);
            let expected = format!(
                r#"{{"{name}":"[REDACTED:secret-value]","token_type":"Bearer","expires_in":60}}"#
            );
            let (output, kinds) = redact_text(&text).unwrap();
            assert_eq!(output, expected);
            assert_eq!(kinds, ["secret-value"]);
            assert_eq!(redact_text(&output), None);
        }
    }

    #[test]
    fn account_token_shapes_are_withheld_from_diagnostic_text() {
        let body = "SyntheticFixture0123456789SyntheticFixture";
        for prefix in [
            "ya29.",
            "1//0",
            "GOCSPX-",
            "xoxe-",
            "xoxe.",
            "xoxe.xoxp-",
            "xapp-",
            "sl.",
        ] {
            let text = format!("fixture returned {prefix}{body}, done");
            let (output, kinds) = redact_text(&text).unwrap();
            assert_eq!(output, "fixture returned [REDACTED:api-token], done");
            assert_eq!(kinds, ["api-token"]);
            assert_eq!(redact_text(&output), None);
        }

        let jwt = format!("eyJFixtureHead.eyJFixtureBody.{body}");
        let text = format!("Bearer {jwt}");
        assert_eq!(
            redact_text(&text),
            Some(("Bearer [REDACTED:jwt]".into(), vec!["jwt"]))
        );
        let text = format!("A1 AUTHENTICATE XOAUTH2 {body}==\r\n");
        assert_eq!(
            redact_text(&text),
            Some((
                "A1 AUTHENTICATE XOAUTH2 [REDACTED:xoauth2]\r\n".into(),
                vec!["xoauth2"]
            ))
        );
    }

    #[test]
    fn ordinary_diagnostics_with_oauth_terms_pass_untouched() {
        for text in [
            r#"{"token":"short","access_token":"$ACCESS_TOKEN","accessToken":"/home/demo/.config/token"}"#,
            "JWT has the form header.payload.signature; eyJ.demo.example is a placeholder",
            "AUTHENTICATE XOAUTH2 <initial-response>",
            "image data SyntheticFixture0123456789SyntheticFixture==",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
    }

    #[test]
    fn account_redactions_round_trip_through_tool_result_metadata() {
        let mut result = CallToolResult {
            content: vec![
                Content::text(format!(
                    "Bearer eyJFixtureHead.eyJFixtureBody.{}",
                    "SyntheticFixture0123456789"
                )),
                Content::text(format!(
                    "A1 AUTHENTICATE XOAUTH2 {}==",
                    "SyntheticFixture0123456789"
                )),
            ],
            structured_content: Some(serde_json::json!({
                "accessToken": "synthetic-fixture-access",
                "client_secret": "synthetic-fixture-secret",
                "expires_in": 60,
            })),
            is_error: None,
            meta: None,
        };
        let redaction = redact_call_tool_result(&mut result).unwrap();
        assert_eq!(redaction.count, 4);
        assert_eq!(redaction.kinds, ["jwt", "xoauth2", "secret-value"]);
        assert_eq!(redaction_of(&result), Some(redaction));
        assert_eq!(
            result.structured_content,
            Some(serde_json::json!({
                "accessToken": "[REDACTED:secret-value]",
                "client_secret": "[REDACTED:secret-value]",
                "expires_in": 60,
            }))
        );
        assert_eq!(redact_call_tool_result(&mut result), None);
    }

    // ---- OP-P0-03 (2026-12-03): account tokens --------------------------------
    //
    // Every value is made up. Each detector is paired with the ordinary text beside it that
    // must come back byte for byte.

    /// A Google service account's access token has dots in it (`ya29.c.…`), and so does a
    /// Dropbox short-lived token since its `sl.u.` form: the whole token goes, not a prefix.
    #[test]
    fn op_p0_03_dotted_account_tokens_are_withheld_whole() {
        let body = "SyntheticFixture0123456789_SyntheticFixture-0123456789";
        for token in [
            format!("ya29.c.{body}.{body}"),
            format!("ya29.a0{body}"),
            format!("sl.u.{body}.{body}"),
            format!("sl.B{body}"),
        ] {
            let text = format!("token: {token}\n");
            let (output, kinds) = redact_text(&text).unwrap_or_else(|| panic!("kept {token}"));
            assert_eq!(output, "token: [REDACTED:api-token]\n", "{token}");
            assert_eq!(kinds, ["api-token"]);
            assert_eq!(redact_text(&output), None);
        }
    }

    /// A Google refresh token begins `1//0`, which base64 data can hold after a `+` or a
    /// `/`. Only a `1//0` that does not continue a base64 run is read as one.
    #[test]
    fn op_p0_03_a_refresh_token_prefix_inside_base64_passes() {
        for text in [
            "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAAB+1//0AbCdEfGhIjKlMnOpQrStUvWxYz0123456789",
            "iVBORw0KGgoAAAANSUhEUg/1//0AbCdEfGhIjKlMnOpQrStUvWxYz+AAAA==",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
        let token = format!("1//0{}", "SyntheticFixture0123456789-_abc");
        for text in [
            format!("refresh {token}\n"),
            format!("{{\"refresh_token\": \"{token}\"}}"),
            format!("grant_type=refresh_token&refresh_token={token}"),
        ] {
            let out = redacted(&text);
            assert!(!out.contains(&token), "{out}");
            assert_eq!(redact_text(&out), None, "{out}");
        }
    }

    /// Two refresh tokens one space apart are each withheld: the check beside a match does not
    /// consume the space the next one needs.
    #[test]
    fn op_p0_03_refresh_tokens_one_space_apart_are_each_withheld() {
        let first = format!("1//0{}", "SyntheticFixtureFirst0123456789");
        let second = format!("1//0{}", "SyntheticFixtureSecond0123456789");
        let text = format!("{first} {second}\n");
        let (out, kinds) = redact_text(&text).expect("both tokens are withheld");
        assert_eq!(out, "[REDACTED:api-token] [REDACTED:api-token]\n");
        assert_eq!(kinds, ["api-token", "api-token"]);
    }

    /// A long identifier after `sl.` is not a Dropbox token: one has a digit, an upper-case
    /// and a lower-case letter in it.
    #[test]
    fn op_p0_03_identifiers_after_sl_dot_pass() {
        for text in [
            "import seaborn as sl; sl.set_theme_with_a_very_long_option_name()\n",
            "sl.SomethingVeryLongIdentifierNameHereToo()\n",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
    }

    /// Code that names an OAuth field is code. A lower-case or camel-case OAuth name counts
    /// as a secret's only as a quoted key of a record (JSON, Python's dict repr, structured
    /// content) or as a URL or form parameter.
    #[test]
    fn op_p0_03_oauth_names_in_code_pass_untouched() {
        for text in [
            "access_token = self._session.access_token_value\n",
            "    refresh_token=stored_refresh_token_value,\n",
            "client = Client(client_secret=client_secret_from_settings)\n",
            "accessToken: this.accessTokenFromStorage\n",
            "const { accessToken, refreshToken } = response.data;\n",
            "if refresh_token is None: raise ValueError('refresh_token is required')\n",
            "access_token expired; calling refresh() with the stored refresh_token\n",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
    }

    /// The Azure CLI's MSAL token cache (`~/.azure/msal_token_cache.json`), as MSAL Python
    /// writes it with an indent: each token is a `secret` in one object with a
    /// `credential_type` that names a token, before or after it.
    #[test]
    fn op_p0_03_msal_token_cache_secrets_are_withheld() {
        let access = format!("opaque-access-{}", "SyntheticFixture0123456789");
        let refresh = format!("1.AXoA{}", "SyntheticFixture0123456789".repeat(3));
        let cache = format!(
            r#"{{
    "AccessToken": {{
        "fixture-home-login.microsoftonline.com-accesstoken": {{
            "credential_type": "AccessToken",
            "secret": "{access}",
            "home_account_id": "fixture-home",
            "environment": "login.microsoftonline.com",
            "client_id": "00000000-0000-0000-0000-000000000000",
            "target": "https://management.core.windows.net//.default",
            "token_type": "Bearer"
        }}
    }},
    "RefreshToken": {{
        "fixture-home-login.microsoftonline.com-refreshtoken": {{
            "secret": "{refresh}",
            "credential_type": "RefreshToken",
            "home_account_id": "fixture-home"
        }}
    }},
    "Account": {{
        "fixture-home-login.microsoftonline.com": {{
            "username": "someone@example.org",
            "authority_type": "MSSTS"
        }}
    }}
}}"#
        );
        let (out, kinds) = redact_text(&cache).expect("the cache's secrets are withheld");
        assert!(!out.contains(&access), "{out}");
        assert!(!out.contains(&refresh), "{out}");
        assert_eq!(
            out.matches("\"secret\": \"[REDACTED:secret-value]\"")
                .count(),
            2
        );
        assert!(
            out.contains("\"credential_type\": \"AccessToken\""),
            "{out}"
        );
        assert!(out.contains("login.microsoftonline.com"), "{out}");
        assert!(out.contains("someone@example.org"), "{out}");
        assert_eq!(kinds, ["secret-value", "secret-value"]);
        assert_eq!(redact_text(&out), None, "{out}");
    }

    #[test]
    fn op_p0_03_msal_secrets_are_withheld_in_structured_content() {
        let refresh = format!("1.AXoA{}", "SyntheticFixture0123456789");
        let mut value = serde_json::json!({
            "RefreshToken": {
                "k": {
                    "credential_type": "RefreshToken",
                    "secret": refresh,
                    "home_account_id": "fixture-home",
                }
            },
            "Other": { "secret": "fixture-secret-name", "kind": "Secret" },
        });
        let mut redaction = Redaction::default();
        redact_value(&mut value, &mut redaction);
        assert_eq!(
            value["RefreshToken"]["k"]["secret"],
            "[REDACTED:secret-value]"
        );
        assert_eq!(
            value["RefreshToken"]["k"]["home_account_id"],
            "fixture-home"
        );
        assert_eq!(value["Other"]["secret"], "fixture-secret-name");
        assert_eq!(redaction.kinds, ["secret-value"]);
        assert_eq!(redaction.count, 1);
    }

    /// A `secret` field outside a token entry, and the bare word `token`, are not credentials.
    #[test]
    fn op_p0_03_secret_and_token_fields_outside_a_token_entry_pass() {
        for text in [
            r#"{"secret": "fixture-secret-name", "kind": "Secret"}"#,
            r#"{"credential_type": "Password", "secret": "fixture-secret-name"}"#,
            r#"{"token": "short"}"#,
            r#"{"token": "/var/run/secrets/kubernetes.io/serviceaccount/token"}"#,
            r#"{"token": "./token.txt", "tokenizer": "cl100k_base"}"#,
            "Run `gcloud auth print-access-token` yourself and paste only what the task needs.\n",
            "The refresh_token grant failed: invalid_grant (the token expired).\n",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
    }

    /// An OAuth token in a URL's query or fragment or in a form body goes, and the parameters
    /// around it stay; a reference or a placeholder stays.
    #[test]
    fn op_p0_03_oauth_parameters_in_urls_and_forms_are_withheld() {
        let token = "SyntheticFixture0123456789abc";
        for text in [
            format!(
                "http://localhost:8085/#access_token={token}&token_type=Bearer&expires_in=3599"
            ),
            format!("grant_type=refresh_token&refresh_token={token}&client_id=fixture"),
            format!("https://example.org/callback?code=abc&id_token={token}"),
            format!("client_id=fixture&client_secret={token}"),
        ] {
            let out = redacted(&text);
            assert!(!out.contains(token), "{out}");
            assert!(out.contains("[REDACTED:secret-value]"), "{out}");
            assert_eq!(redact_text(&out), None, "{out}");
        }
        for text in [
            "https://example.org/cb#access_token={token}&state=x",
            "?access_token=$ACCESS_TOKEN",
            "grant_type=refresh_token&refresh_token=YOUR_REFRESH_TOKEN",
            "response_type=token&access_type=offline",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
    }

    /// Whole files the account stores hold, as each tool writes them, lose every token and
    /// keep their shape; a one-line `ps eww` listing loses its secret too.
    #[test]
    fn op_p0_03_account_store_files_lose_their_tokens() {
        let t = |label: &str| format!("synthetic-{label}-0123456789-fixture");
        let adc_secret = format!("GOCSPX-{}", "SyntheticFixture0123456789");
        let adc_refresh = format!("1//0{}", "SyntheticFixture0123456789-_");
        let files: Vec<(&str, String, Vec<String>, &str)> = vec![
            (
                "gcloud application default credentials",
                format!(
                    r#"{{
  "account": "",
  "client_id": "000000000000-fixture.apps.googleusercontent.com",
  "client_secret": "{adc_secret}",
  "quota_project_id": "demo-project",
  "refresh_token": "{adc_refresh}",
  "type": "authorized_user",
  "universe_domain": "googleapis.com"
}}"#
                ),
                vec![adc_secret.clone(), adc_refresh.clone()],
                "\"type\": \"authorized_user\"",
            ),
            (
                "AWS SSO token cache",
                format!(
                    r#"{{"startUrl": "https://example.awsapps.com/start", "region": "us-west-2", "accessToken": "{}", "expiresAt": "2026-12-03T20:00:00Z", "clientId": "fixture-client", "clientSecret": "{}", "refreshToken": "{}"}}"#,
                    t("access"),
                    t("client"),
                    t("refresh")
                ),
                vec![t("access"), t("client"), t("refresh")],
                "\"region\": \"us-west-2\"",
            ),
            (
                "Azure accessTokens.json",
                format!(
                    r#"[{{"tokenType": "Bearer", "expiresIn": 3599, "accessToken": "{}", "refreshToken": "{}", "_authority": "https://login.microsoftonline.com/common"}}]"#,
                    t("access"),
                    t("refresh")
                ),
                vec![t("access"), t("refresh")],
                "\"tokenType\": \"Bearer\"",
            ),
            (
                "Box token cache",
                format!(
                    r#"{{"accessToken":"{}","refreshToken":"{}","acquiredAtMS":1764800000000,"accessTokenTTLMS":3600000}}"#,
                    t("access"),
                    t("refresh")
                ),
                vec![t("access"), t("refresh")],
                "\"accessTokenTTLMS\":3600000",
            ),
            (
                "ps eww on one line",
                format!(
                    "  4242 ??  S  0:00.01 /usr/local/bin/biorouterd agent HOME=/Users/demo OPENAI_API_KEY={} PATH=/usr/bin:/bin\n",
                    t("provider")
                ),
                vec![t("provider")],
                "PATH=/usr/bin:/bin",
            ),
        ];
        for (name, text, secrets, kept) in files {
            let (out, _) = redact_text(&text).unwrap_or_else(|| panic!("{name}: nothing withheld"));
            for secret in &secrets {
                assert!(!out.contains(secret.as_str()), "{name}: {out}");
            }
            assert!(out.contains(kept), "{name}: {out}");
            assert_eq!(redact_text(&out), None, "{name}: a second pass found more");
        }
    }

    /// An OAuth parameter after a space or a tab (a `curl -d` body, an `export`, a `ps eww`
    /// line, a log field) or a NUL (a process's `environ`) goes too, quoted or not, in either
    /// spelling; a keyword argument, a reference and a placeholder stay.
    #[test]
    fn op_p0_03_oauth_parameters_after_a_space_are_withheld() {
        let token = "SyntheticFixture0123456789abc";
        for (text, kept) in [
            (
                format!("curl -d refresh_token={token} https://oauth2.example.org/token\n"),
                "https://oauth2.example.org/token",
            ),
            (format!("export access_token={token}\n"), "export"),
            (format!("export access_token=\"{token}\"\n"), "export"),
            (
                format!(
                    "  4242 ??  S  0:00.01 /usr/bin/python3 sync.py client_secret={token} PATH=/usr/bin\n"
                ),
                "PATH=/usr/bin",
            ),
            (format!("body: client_secret={token}\n"), "body:"),
            (format!("export accessToken={token}\n"), "export"),
            (format!("2026-12-03 INFO\tid_token={token}\n"), "INFO"),
            (
                format!("PATH=/usr/bin\0refresh_token={token}\0HOME=/home/demo\0"),
                "HOME=/home/demo",
            ),
        ] {
            let out = redacted(&text);
            assert!(!out.contains(token), "{out:?}");
            assert!(out.contains("[REDACTED:secret-value]"), "{out:?}");
            assert!(out.contains(kept), "{out:?}");
            assert_eq!(redact_text(&out), None, "{out:?}");
        }
        for text in [
            "x = foo(refresh_token=value)\n",
            "f(client_secret=client_secret_from_settings)\n",
            "    client_secret=settings.CLIENT_SECRET,\n",
            "    client_secret=settings.CLIENT_SECRET\n",
            "def refresh(self, refresh_token=None):\n",
            "foo(a, refresh_token=value2)\n",
            "foo(a, refresh_token=stored_value_0123)\n",
            "curl -d refresh_token=$REFRESH_TOKEN https://oauth2.example.org/token\n",
            "export access_token=YOUR_ACCESS_TOKEN\n",
            "export access_token=\"${ACCESS_TOKEN}\"\n",
            "Set access_token=<your token> before running.\n",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
    }

    /// Third review round: an OAuth parameter written as a command line option (a `ps eww`
    /// listing's `--refresh_token=…`), after a label's colon, a path's slash or an outer
    /// pair's `=` goes too, for a token with no prefix the redaction knows; an attribute, a
    /// keyword argument, a reference and a placeholder stay.
    #[test]
    fn op_p0_03_oauth_parameters_after_an_option_are_withheld() {
        let token = "SyntheticFixture0123456789abc";
        for (text, kept) in [
            (
                format!(
                    "  4242 ??  S  0:00.01 /usr/bin/node sync.js --refresh_token={token} --verbose\n"
                ),
                "--verbose",
            ),
            (
                format!("box-sync --client_secret={token} --once\n"),
                "--once",
            ),
            (
                format!("sso-helper --access_token=\"{token}\"\n"),
                "sso-helper",
            ),
            (format!("tool -accessToken={token}\n"), "tool"),
            (format!("env:refresh_token={token}\n"), "env:"),
            (format!("/run/secrets/id_token={token}\n"), "/run/secrets/"),
            (
                format!("docker run --env=access_token={token} image\n"),
                "image",
            ),
        ] {
            let out = redacted(&text);
            assert!(!out.contains(token), "{out:?}");
            assert!(out.contains("[REDACTED:secret-value]"), "{out:?}");
            assert!(out.contains(kept), "{out:?}");
            assert_eq!(redact_text(&out), None, "{out:?}");
        }
        for text in [
            "node sync.js --refresh_token=$REFRESH_TOKEN\n",
            "node sync.js --access_token=YOUR_ACCESS_TOKEN\n",
            "node sync.js --client_secret=<your secret>\n",
            "self.refresh_token=stored_value_0123\n",
            "x = foo(refresh_token=stored_value_0123)\n",
            "f(refresh_token=value2)\n",
        ] {
            assert_eq!(redact_text(text), None, "{text}");
        }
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
}
