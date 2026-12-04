//! Linux backend: Landlock write-confinement + a seccomp `socket(2)` network
//! filter, with a bubblewrap fallback and a **loud** `tier: None` when neither
//! is usable (BR-69 Slice 2).
//!
//! ## Why a helper binary, not `pre_exec`
//!
//! Seatbelt (macOS) is an external wrapper program. Landlock and seccomp are
//! **in-process syscalls that must run in the child, after `fork`, before
//! `exec`**. Doing that in a `CommandExt::pre_exec` closure is `unsafe` and must
//! be async-signal-safe: in a child forked from a multi-threaded process (which
//! `biorouterd` is — it is a Tokio runtime) any `malloc` can deadlock on an
//! allocator lock another thread held at fork time, and `rust-landlock`'s
//! ruleset construction allocates. That is a real, intermittent, un-debuggable
//! hang.
//!
//! So we do what OpenAI's `codex-linux-sandbox` does: **re-exec ourselves** as a
//! hidden helper. [`wrap`](LinuxSandbox::wrap) returns
//! `(current_exe(), ["__br-sandbox", "--writable-root", "/w", "--deny-net", "--", "/bin/bash"])`.
//! The helper process is a fresh, single-threaded `main` (before Tokio starts):
//! it applies `PR_SET_NO_NEW_PRIVS` → Landlock ruleset → seccomp filter to
//! *itself*, then `execve`s the real program. No fork-safety hazard, and it
//! collapses to the same `(program, prefix_args)` shape as Seatbelt, so the
//! trait needs no `pre_exec` escape hatch.
//!
//! [`run_helper_if_invoked`] is the helper entry point; it MUST be called as the
//! first line of `main()` in both `biorouter` and `biorouterd`. It keys off a
//! hidden argv marker (`__br-sandbox`), not a clap subcommand, so it never shows
//! in `--help` and cannot collide with a user command.
//!
//! ## Detection: probe the ABI/self-test, never `uname`
//!
//! Landlock being *compiled into* the kernel is not enough — it must also be
//! enabled in the boot-time `lsm=` list, which several enterprise distros
//! (SELinux-first) and older WSL2 kernels do not do. A `kernel >= 5.13` check
//! would confidently report `Full` on a host enforcing nothing. So [`probe`]
//! (a) does a side-effect-free `landlock_create_ruleset` probe in-process, and
//! (b) re-execs `current_exe() __br-sandbox --selftest`, which applies the real
//! restrictions to a throwaway child and reports, via its exit code, exactly
//! which capabilities took effect — this also proves the helper marker is wired
//! into the running binary (a binary without it makes `probe` fall through to
//! the bubblewrap fallback or `None`, never a wrapper that would exec a normal
//! CLI startup).

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::{SandboxPolicy, SandboxReport, SandboxTier, ShellSandbox, ShellSandboxError, Wrapped};

/// Hidden argv marker that turns a normal binary invocation into the sandbox
/// helper. Not a clap subcommand — see the module docs.
const HELPER_MARKER: &str = "__br-sandbox";

/// Test/override hook: `BIOROUTER_SHELL_SANDBOX_BACKEND=landlock|bubblewrap`
/// forces a specific backend so the degradation ladder can be exercised on a
/// host that would otherwise pick a different one (used by the CI matrix).
const BACKEND_OVERRIDE_ENV: &str = "BIOROUTER_SHELL_SANDBOX_BACKEND";

// `--selftest` exit codes. probe() maps these back to a tier. Anything *else*
// (e.g. a clap "unknown subcommand" error from a binary that never wired the
// marker in) means "helper not wired" — never a false `Full`.
const SELFTEST_FULL: i32 = 0; // landlock + seccomp both enforced
const SELFTEST_WRITE_ONLY: i32 = 10; // landlock enforced, seccomp refused
const SELFTEST_NO_LANDLOCK: i32 = 20; // landlock not enforced (kernel/lsm=)

/// The Linux backend.
pub struct LinuxSandbox {
    _priv: (),
}

impl LinuxSandbox {
    pub fn new() -> Self {
        Self { _priv: () }
    }
}

impl Default for LinuxSandbox {
    fn default() -> Self {
        Self::new()
    }
}

/// Which mechanism the probe settled on. Kept internal; surfaced via
/// [`SandboxReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Backend {
    LandlockSeccomp,
    LandlockOnly,
    Bubblewrap,
    None,
}

fn backend_override() -> Option<String> {
    std::env::var(BACKEND_OVERRIDE_ENV)
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty())
}

fn bwrap_on_path() -> bool {
    which_on_path("bwrap")
}

/// Minimal PATH lookup (avoids a `which` dependency in this leaf crate).
fn which_on_path(bin: &str) -> bool {
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                // Best-effort executable check.
                use std::os::unix::fs::PermissionsExt;
                if let Ok(md) = std::fs::metadata(&candidate) {
                    if md.permissions().mode() & 0o111 != 0 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Run `current_exe() __br-sandbox --selftest` and return its exit code, or
/// `None` if it could not be spawned / did not exit with a signal-free code.
fn run_selftest() -> Option<i32> {
    let exe = std::env::current_exe().ok()?;
    let mut command = std::process::Command::new(exe);
    command
        .arg(HELPER_MARKER)
        .arg("--selftest")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::environment::strip_daemon_private_env_std(&mut command);
    let status = command.status().ok()?;
    status.code()
}

/// Determine the effective backend for this host. Cached — it may spawn a
/// subprocess, and capability does not change within a process's lifetime.
fn effective_backend() -> Backend {
    static CACHE: OnceLock<Backend> = OnceLock::new();
    *CACHE.get_or_init(|| {
        match backend_override().as_deref() {
            Some("bubblewrap") | Some("bwrap") => {
                return if bwrap_on_path() {
                    Backend::Bubblewrap
                } else {
                    Backend::None
                };
            }
            Some("landlock") => {
                // Force the helper path; report what the self-test actually got.
                return match run_selftest() {
                    Some(SELFTEST_FULL) => Backend::LandlockSeccomp,
                    Some(SELFTEST_WRITE_ONLY) => Backend::LandlockOnly,
                    _ => Backend::None,
                };
            }
            _ => {}
        }

        // Auto: Landlock first (no dependency), bubblewrap as fallback.
        match run_selftest() {
            Some(SELFTEST_FULL) => Backend::LandlockSeccomp,
            Some(SELFTEST_WRITE_ONLY) => Backend::LandlockOnly,
            // SELFTEST_NO_LANDLOCK, or the helper marker is not wired into this
            // binary (any other exit code): fall back to bubblewrap, an external
            // wrapper that needs no helper.
            _ => {
                if bwrap_on_path() {
                    Backend::Bubblewrap
                } else {
                    Backend::None
                }
            }
        }
    })
}

impl ShellSandbox for LinuxSandbox {
    fn probe(&self) -> SandboxReport {
        match effective_backend() {
            Backend::LandlockSeccomp => SandboxReport {
                tier: SandboxTier::Full,
                mechanism: "landlock+seccomp",
                degradations: vec![],
            },
            Backend::LandlockOnly => SandboxReport {
                tier: SandboxTier::WriteOnly,
                mechanism: "landlock",
                degradations: vec![
                    "outbound network is NOT blocked (seccomp filter could not be installed)"
                        .to_string(),
                ],
            },
            Backend::Bubblewrap => SandboxReport {
                tier: SandboxTier::Full,
                mechanism: "bubblewrap",
                degradations: vec![],
            },
            Backend::None => SandboxReport::none(
                "none",
                "Landlock is not enabled in this kernel's `lsm=` list (or the sandbox helper is \
                 not wired into this binary), and `bubblewrap` is not installed. Install \
                 `bubblewrap` for a namespace sandbox, or boot with Landlock enabled",
            ),
        }
    }

    fn wrap(&self, policy: &SandboxPolicy, program: &str) -> Result<Wrapped, ShellSandboxError> {
        match effective_backend() {
            // Full tier: honour the policy's network setting (deny unless the
            // user opted into `BIOROUTER_SHELL_SANDBOX_NETWORK`).
            Backend::LandlockSeccomp => wrap_helper(policy, program, !policy.allow_network),
            // WriteOnly tier: seccomp is not installable on this host, so we must
            // NOT ask the helper to deny the network — it would try seccomp,
            // fail, and abort the command. Writes are still confined; the report
            // already tells the user the network is not denied.
            Backend::LandlockOnly => wrap_helper(policy, program, false),
            Backend::Bubblewrap => Ok(wrap_bubblewrap(policy, program)),
            Backend::None => Err(ShellSandboxError::Unavailable(
                "no Linux sandbox backend available on this host".to_string(),
            )),
        }
    }
}

/// `(current_exe, ["__br-sandbox", "--writable-root", R, …, "--read-only-root", P, …,
/// "--deny-net", "--", program])`.
/// `deny_net` is decided by the caller from the effective tier, not just the
/// policy — a WriteOnly host cannot install seccomp, so it must never be asked.
fn wrap_helper(
    policy: &SandboxPolicy,
    program: &str,
    deny_net: bool,
) -> Result<Wrapped, ShellSandboxError> {
    let exe = std::env::current_exe()
        .map_err(|e| ShellSandboxError::Unavailable(format!("current_exe() unreadable: {e}")))?;
    let mut args = vec![HELPER_MARKER.to_string()];
    for root in &policy.writable_roots {
        args.push("--writable-root".to_string());
        args.push(root.display().to_string());
    }
    for root in policy.effective_read_only_roots() {
        args.push("--read-only-root".to_string());
        args.push(root.display().to_string());
    }
    if deny_net {
        args.push("--deny-net".to_string());
    }
    args.push("--".to_string());
    args.push(program.to_string());
    Ok(Wrapped {
        program: exe.display().to_string(),
        prefix_args: args,
    })
}

/// `bwrap --ro-bind / / --proc /proc --dev /dev [--bind R R]* [read-only mounts]
/// [--unshare-net] -- program`.
/// Bubblewrap is a pure argv wrapper (no helper), so it drops straight into
/// [`Wrapped`]. Full-filesystem read via `--ro-bind / /`; writable roots punch
/// read-write holes; the read-only roots are put back on top of them (see
/// [`read_only_mounts`]); `--unshare-net` denies network when the policy asks.
fn wrap_bubblewrap(policy: &SandboxPolicy, program: &str) -> Wrapped {
    let mut args: Vec<String> = vec![
        "--unshare-user".to_string(),
        "--unshare-pid".to_string(),
        "--die-with-parent".to_string(),
        "--ro-bind".to_string(),
        "/".to_string(),
        "/".to_string(),
        "--proc".to_string(),
        "/proc".to_string(),
        "--dev".to_string(),
        "/dev".to_string(),
    ];
    for root in &policy.writable_roots {
        let p = root.display().to_string();
        args.push("--bind".to_string());
        args.push(p.clone());
        args.push(p);
    }
    args.extend(read_only_mounts(
        &policy.writable_roots,
        &policy.effective_read_only_roots(),
    ));
    if !policy.allow_network {
        args.push("--unshare-net".to_string());
    }
    args.push("--".to_string());
    args.push(program.to_string());
    Wrapped {
        program: "bwrap".to_string(),
        prefix_args: args,
    }
}

/// The bubblewrap arguments, placed after the writable binds, that keep every
/// read-only root read-only where a writable root overlaps it (J-P01).
///
/// A later mount wins, so the read-only root is mounted again, read-only, on
/// top of the writable binds. That alone is not enough (J-P01 review): Linux
/// lets a folder be renamed when a mount sits beneath it, so renaming a folder
/// on the way (`mv ~/.config/biorouter b2`) and creating a new
/// `~/.config/biorouter/skills` would put a folder of the shell's own where
/// Biorouter looks. A mountpoint itself cannot be renamed or removed (`EBUSY`),
/// so the arguments, in this order, are:
///
/// 1. `--dir R` for a read-only root inside a writable root that does not
///    exist yet, so that it, and every folder on the way to it, exists before
///    anything is mounted (`--ro-bind-try` used to skip it, which left it
///    creatable);
/// 2. `--bind A A` for every folder strictly between a writable root and the
///    read-only root, shallowest first, so each becomes a mountpoint;
/// 3. `--ro-bind R R` for every read-only root a writable root contains or is
///    contained in;
/// 4. `--ro-bind P P` for the folder holding each link on the way that lies
///    inside a writable root. A link cannot be made a mountpoint, so its whole
///    folder turns read-only: this fails closed, at the price of that folder's
///    other entries (for a working folder of `$HOME` and a linked `~/.config`,
///    all of `$HOME`).
///
/// Paths are resolved through their longest existing prefix, the way the
/// kernel will meet them. A read-only root no writable root overlaps is left
/// alone: `--ro-bind / /` already keeps it read-only.
fn read_only_mounts(writable_roots: &[PathBuf], read_only_roots: &[PathBuf]) -> Vec<String> {
    let writable: Vec<PathBuf> = writable_roots
        .iter()
        .map(|root| super::resolve_existing_prefix(root.as_path()))
        .collect();
    let resolved: Vec<PathBuf> = read_only_roots
        .iter()
        .map(|root| super::resolve_existing_prefix(root.as_path()))
        .collect();

    let mut created: Vec<PathBuf> = Vec::new();
    let mut ancestors: Vec<PathBuf> = Vec::new();
    let mut read_only: Vec<PathBuf> = Vec::new();
    let mut link_folders: Vec<PathBuf> = Vec::new();
    for (spelled, root) in read_only_roots.iter().zip(&resolved) {
        for link in super::links_on_the_way(spelled) {
            if let Some(folder) = link.parent() {
                if writable.iter().any(|w| folder.starts_with(w)) {
                    push_once(&mut link_folders, folder.to_path_buf());
                }
            }
        }
        let containing: Vec<&PathBuf> = writable.iter().filter(|w| root.starts_with(w)).collect();
        let contained = writable.iter().any(|w| w.starts_with(root));
        if containing.is_empty() && !contained {
            continue;
        }
        if !containing.is_empty() && !root.exists() {
            push_once(&mut created, root.clone());
        }
        for w in containing {
            for ancestor in root.ancestors().skip(1) {
                if ancestor == w.as_path() || !ancestor.starts_with(w) {
                    break;
                }
                // Already read-only under another read-only root.
                if resolved.iter().any(|r| ancestor.starts_with(r)) {
                    continue;
                }
                push_once(&mut ancestors, ancestor.to_path_buf());
            }
        }
        push_once(&mut read_only, root.clone());
    }
    ancestors.sort_by_key(|path| path.components().count());

    let mut args: Vec<String> = Vec::new();
    for root in &created {
        push_mount(&mut args, "--dir", root, false);
    }
    for ancestor in &ancestors {
        push_mount(&mut args, "--bind", ancestor, true);
    }
    for root in &read_only {
        push_mount(&mut args, "--ro-bind", root, true);
    }
    for folder in &link_folders {
        push_mount(&mut args, "--ro-bind", folder, true);
    }
    args
}

/// `flag path`, or `flag path path` for a bind of a folder onto itself.
fn push_mount(args: &mut Vec<String>, flag: &str, path: &Path, twice: bool) {
    let p = path.display().to_string();
    args.push(flag.to_string());
    if twice {
        args.push(p.clone());
    }
    args.push(p);
}

// ---------------------------------------------------------------------------
// Helper process (runs in the re-exec'd child, single-threaded, before Tokio).
// ---------------------------------------------------------------------------

/// Call this as the **first line of `main()`** in every binary that may wrap a
/// shell command (`biorouter`, `biorouterd`). If argv[1] is the `__br-sandbox`
/// marker it applies the sandbox to the current process and `execve`s the target
/// program — **it never returns** in that case. Otherwise it returns immediately
/// and normal startup proceeds.
pub fn run_helper_if_invoked() {
    let mut args = std::env::args();
    let _exe = args.next();
    if args.next().as_deref() != Some(HELPER_MARKER) {
        return; // normal startup
    }

    let HelperArgs {
        writable_roots,
        read_only_roots,
        deny_net,
        selftest,
        program,
    } = match parse_helper_args(args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("br-sandbox: {error}");
            std::process::exit(64);
        }
    };

    if selftest {
        // The self-test always probes both Landlock AND seccomp so probe() can
        // tell Full from WriteOnly, regardless of the `--deny-net` flag on this
        // particular invocation.
        std::process::exit(selftest_exit_code());
    }

    // Real enforcement path. Set no-new-privs, then Landlock, then seccomp.
    if let Err(e) = set_no_new_privs() {
        eprintln!("br-sandbox: PR_SET_NO_NEW_PRIVS failed: {e}");
        std::process::exit(65);
    }
    if let Err(e) = apply_landlock(&writable_roots, &read_only_roots) {
        eprintln!("br-sandbox: landlock enforcement failed: {e}");
        std::process::exit(66);
    }
    if deny_net {
        if let Err(e) = apply_seccomp_net_deny() {
            eprintln!("br-sandbox: seccomp network filter failed: {e}");
            std::process::exit(67);
        }
    }
    if program.is_empty() {
        eprintln!("br-sandbox: no program to execute after `--`");
        std::process::exit(68);
    }
    exec_program(&program);
}

/// Apply the real restrictions to *this* process and report, via the exit code,
/// which took effect. Used by [`run_selftest`] to build the honest degradation
/// ladder without a version guess. Runs in a throwaway child, so restricting
/// self here is harmless.
fn selftest_exit_code() -> i32 {
    if set_no_new_privs().is_err() {
        return SELFTEST_NO_LANDLOCK; // cannot enforce anything unprivileged
    }
    if apply_landlock(&[], &[]).is_err() {
        return SELFTEST_NO_LANDLOCK;
    }
    // Landlock enforced. Probe seccomp too so probe() can distinguish Full
    // (both) from WriteOnly (landlock only).
    if apply_seccomp_net_deny().is_err() {
        return SELFTEST_WRITE_ONLY;
    }
    SELFTEST_FULL
}

fn set_no_new_privs() -> Result<(), String> {
    // prctl(PR_SET_NO_NEW_PRIVS, 1) — required for unprivileged seccomp and for
    // Landlock's restrict_self on some kernels; harmless otherwise.
    let rc = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

/// Confine writes to `writable_roots` (read/exec stay allowed everywhere),
/// minus every `read_only_roots` folder inside them (J-P01, see
/// [`write_grants`]).
/// Zero roots ⇒ writes denied everywhere — the generalized BR-64 zero-roots
/// invariant. Returns `Err` when Landlock is not actually enforced by the
/// kernel, so the helper exits non-zero rather than `execve`ing unconfined.
fn apply_landlock(writable_roots: &[PathBuf], read_only_roots: &[PathBuf]) -> Result<(), String> {
    use landlock::{
        Access, AccessFs, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr,
        RulesetCreatedAttr, RulesetStatus, ABI,
    };

    let abi = ABI::V1;
    // Handle only WRITE-side accesses: reads/exec are left unhandled and thus
    // allowed everywhere. Best-effort compat so an ABI-1 kernel still confines
    // writes (later ABIs add refinements we take opportunistically).
    let mut ruleset = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::from_write(abi))
        .map_err(|e| format!("handle_access: {e}"))?
        .create()
        .map_err(|e| format!("create: {e}"))?;

    let protected = landlock_protected(read_only_roots);
    for root in writable_roots {
        let root = super::resolve_existing_prefix(root.as_path());
        for grant in write_grants(&root, &protected) {
            // A carved-out grant may be a single file, which takes only the
            // rights a file can hold.
            let access = if grant.is_dir() {
                AccessFs::from_all(abi)
            } else {
                AccessFs::from_file(abi)
            };
            match PathFd::new(&grant) {
                Ok(fd) => {
                    ruleset = ruleset
                        .add_rule(PathBeneath::new(fd, access))
                        .map_err(|e| format!("add_rule({}): {e}", grant.display()))?;
                }
                // A writable root that does not exist yet cannot be opened;
                // skip it rather than fail the whole sandbox (matches
                // Seatbelt's tolerant canonicalize() fallback).
                Err(_) => continue,
            }
        }
    }

    let status = ruleset
        .restrict_self()
        .map_err(|e| format!("restrict_self: {e}"))?;

    match status.ruleset {
        RulesetStatus::NotEnforced => {
            Err("Landlock is not enforced by this kernel (not in `lsm=`?)".to_string())
        }
        // Fully or partially enforced both give real write confinement.
        RulesetStatus::FullyEnforced | RulesetStatus::PartiallyEnforced => Ok(()),
    }
}

/// Deny outbound network by filtering `socket(2)` on its scalar `domain`
/// argument. seccomp cannot dereference the `sockaddr` a later `connect(2)`
/// passes, so the domain filter on `socket` is the robust primitive. We deny the
/// internet/raw families (`AF_INET`, `AF_INET6`, `AF_PACKET`) with a clean
/// `EPERM` (not `SIGSYS`, so programs print a sane error) and **allow
/// `AF_UNIX`** — without it D-Bus/X11/nscd break and the sandbox looks like a
/// Biorouter bug (the exact failure Codex hit). `AF_NETLINK` is also left
/// allowed: it carries no outbound internet traffic and NSS/`getaddrinfo` use it
/// to enumerate interfaces. Note we deliberately do NOT unconditionally deny
/// `connect`/`bind` — those take a pointer we cannot inspect, so a blanket deny
/// would also kill legitimate `AF_UNIX` connects.
fn apply_seccomp_net_deny() -> Result<(), String> {
    use seccompiler::{
        apply_filter, SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition,
        SeccompFilter, SeccompRule, TargetArch,
    };
    use std::collections::BTreeMap;

    let denied_domains: [i32; 3] = [libc::AF_INET, libc::AF_INET6, libc::AF_PACKET];
    let mut socket_rules: Vec<SeccompRule> = Vec::new();
    for domain in denied_domains {
        let cond = SeccompCondition::new(
            0, // socket(2) arg0 = domain
            SeccompCmpArgLen::Dword,
            SeccompCmpOp::Eq,
            domain as u64,
        )
        .map_err(|e| format!("seccomp condition: {e}"))?;
        socket_rules.push(SeccompRule::new(vec![cond]).map_err(|e| format!("seccomp rule: {e}"))?);
    }

    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = BTreeMap::new();
    rules.insert(libc::SYS_socket, socket_rules);

    let target: TargetArch = TargetArch::try_from(std::env::consts::ARCH)
        .map_err(|e| format!("unsupported seccomp arch {}: {e}", std::env::consts::ARCH))?;

    let filter = SeccompFilter::new(
        rules,
        // Default (no rule matched, or syscall not listed): allow.
        SeccompAction::Allow,
        // A listed rule matched (a denied socket domain): EPERM.
        SeccompAction::Errno(libc::EPERM as u32),
        target,
    )
    .map_err(|e| format!("seccomp filter: {e}"))?;

    let program: seccompiler::BpfProgram = filter
        .try_into()
        .map_err(|e| format!("seccomp compile: {e}"))?;
    apply_filter(&program).map_err(|e| format!("seccomp apply: {e}"))?;
    Ok(())
}

/// What the helper was asked to do.
#[derive(Debug, Default)]
struct HelperArgs {
    writable_roots: Vec<PathBuf>,
    read_only_roots: Vec<PathBuf>,
    deny_net: bool,
    selftest: bool,
    program: Vec<String>,
}

/// Parse `[--writable-root PATH]* [--read-only-root PATH]* [--deny-net]
/// [--selftest] -- program args…`. A tiny hand-rolled state machine (no
/// external arg parser in this leaf crate): `expect` remembers which flag the
/// next token is the value of.
fn parse_helper_args(args: impl Iterator<Item = String>) -> Result<HelperArgs, String> {
    let mut parsed = HelperArgs::default();
    let mut after_sep = false;
    let mut expect: Option<&'static str> = None;
    for a in args {
        if after_sep {
            parsed.program.push(a);
            continue;
        }
        if let Some(flag) = expect.take() {
            if flag == "--writable-root" {
                parsed.writable_roots.push(PathBuf::from(a));
            } else {
                parsed.read_only_roots.push(PathBuf::from(a));
            }
            continue;
        }
        match a.as_str() {
            "--writable-root" => expect = Some("--writable-root"),
            "--read-only-root" => expect = Some("--read-only-root"),
            "--deny-net" => parsed.deny_net = true,
            "--selftest" => parsed.selftest = true,
            "--" => after_sep = true,
            other => return Err(format!("unexpected argument {other:?}")),
        }
    }
    if let Some(flag) = expect {
        return Err(format!("{flag} without a value"));
    }
    Ok(parsed)
}

/// What [`write_grants`] carves out of each writable root: every read-only
/// root, resolved, plus every link on the way to one, named as the link
/// (J-P01 review).
///
/// The links matter when a configured path such as `~/.config` is a link to a
/// folder outside the writable root. The resolved read-only root then lies
/// outside it too, and without the link here the whole writable root would be
/// granted, so the link could be renamed and a folder of the shell's own put
/// where the configured path points. A link is never a prefix of a resolved
/// path, so naming it only takes its folder's right to change entries away.
fn landlock_protected(read_only_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut protected: Vec<PathBuf> = Vec::new();
    for root in read_only_roots {
        let resolved = super::resolve_existing_prefix(root.as_path());
        for path in std::iter::once(resolved).chain(super::links_on_the_way(root)) {
            push_once(&mut protected, path);
        }
    }
    protected
}

fn push_once(paths: &mut Vec<PathBuf>, path: PathBuf) {
    if !paths.contains(&path) {
        paths.push(path);
    }
}

/// Upper bound on the entries one folder contributes while a protected folder
/// is carved out of it. Entries past it get no write access: fail closed.
const MAX_EXPANDED_CHILDREN: usize = 4096;

/// The paths to grant write access beneath so that `root` stays writable
/// except for every `protected` folder inside it (J-P01).
///
/// Landlock rules only ever add access, so a read-only folder inside a
/// writable one cannot be subtracted. It is carved out instead: the writable
/// folder's other children are granted one by one, recursing along the way to
/// the protected folder. The cost, stated plainly: the folders on that way
/// (for a working folder of `$HOME` and a skills folder under
/// `~/.config/biorouter`, that is `$HOME`, `~/.config` and
/// `~/.config/biorouter`) lose the right to create or remove entries directly
/// in them, while everything already inside them keeps its access. A link is
/// never granted, because a rule on a link would grant its target.
///
/// Both arguments are expected resolved (see
/// [`super::resolve_existing_prefix`]); the helper resolves them first.
fn write_grants(root: &Path, protected: &[PathBuf]) -> Vec<PathBuf> {
    // The root is the protected folder or inside one: nothing to grant.
    if protected.iter().any(|p| root.starts_with(p)) {
        return Vec::new();
    }
    let inside: Vec<&PathBuf> = protected.iter().filter(|p| p.starts_with(root)).collect();
    if inside.is_empty() {
        return vec![root.to_path_buf()];
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut grants = Vec::new();
    for entry in entries.flatten().take(MAX_EXPANDED_CHILDREN) {
        let child = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if inside.iter().any(|p| p.starts_with(&child)) {
            if kind.is_dir() {
                grants.extend(write_grants(&child, protected));
            }
        } else {
            grants.push(child);
        }
    }
    grants
}

/// `execvp` the target program in place. Only returns on failure.
fn exec_program(program: &[String]) -> ! {
    use std::os::unix::process::CommandExt;
    let err = std::process::Command::new(&program[0])
        .args(&program[1..])
        .exec();
    eprintln!("br-sandbox: exec {:?} failed: {err}", program[0]);
    std::process::exit(69);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_argv_has_marker_roots_and_deny_net() {
        let policy = SandboxPolicy::new(vec![PathBuf::from("/work"), PathBuf::from("/tmp")])
            .with_network(false);
        // wrap_helper resolves current_exe(); the test binary always has one.
        let w = wrap_helper(&policy, "/bin/bash", true).expect("wrap");
        assert_eq!(w.prefix_args[0], HELPER_MARKER);
        assert!(w.prefix_args.iter().any(|a| a == "--deny-net"));
        assert!(w
            .prefix_args
            .windows(2)
            .any(|p| p[0] == "--writable-root" && p[1] == "/work"));
        // Program is the last arg, after the `--` separator.
        assert_eq!(w.prefix_args.last().unwrap(), "/bin/bash");
        let sep = w.prefix_args.iter().position(|a| a == "--").unwrap();
        assert!(sep < w.prefix_args.len() - 1);
    }

    #[test]
    fn helper_argv_omits_deny_net_when_caller_says_so() {
        // The caller (LandlockOnly tier, or a network-allowed policy) passes
        // deny_net = false; the helper then skips the seccomp step entirely.
        let policy = SandboxPolicy::new(vec![PathBuf::from("/work")]).with_network(true);
        let w = wrap_helper(&policy, "/bin/sh", false).expect("wrap");
        assert!(!w.prefix_args.iter().any(|a| a == "--deny-net"));
    }

    #[test]
    fn bubblewrap_argv_binds_roots_and_unshares_net() {
        let policy = SandboxPolicy::new(vec![PathBuf::from("/work")]).with_network(false);
        let w = wrap_bubblewrap(&policy, "/bin/bash");
        assert_eq!(w.program, "bwrap");
        assert!(w
            .prefix_args
            .windows(3)
            .any(|s| s[0] == "--bind" && s[1] == "/work" && s[2] == "/work"));
        assert!(w.prefix_args.iter().any(|a| a == "--unshare-net"));
        assert!(w
            .prefix_args
            .windows(3)
            .any(|s| s[0] == "--ro-bind" && s[1] == "/" && s[2] == "/"));
        assert_eq!(w.prefix_args.last().unwrap(), "/bin/bash");
    }

    #[test]
    fn bubblewrap_argv_keeps_net_when_allowed() {
        let policy = SandboxPolicy::new(vec![]).with_network(true);
        let w = wrap_bubblewrap(&policy, "/bin/sh");
        assert!(!w.prefix_args.iter().any(|a| a == "--unshare-net"));
    }

    /// J-P01: read-only roots travel to the helper before the `--` separator.
    #[test]
    fn helper_argv_carries_read_only_roots() {
        let policy = SandboxPolicy::new(vec![PathBuf::from("/work")])
            .with_read_only_roots(vec![PathBuf::from("/work/skills")]);
        let w = wrap_helper(&policy, "/bin/sh", false).expect("wrap");
        let ro = w
            .prefix_args
            .windows(2)
            .position(|p| p[0] == "--read-only-root" && p[1] == "/work/skills")
            .expect("the read-only root is passed");
        let sep = w.prefix_args.iter().position(|a| a == "--").unwrap();
        assert!(ro < sep);
    }

    /// The helper reads back exactly what [`wrap_helper`] wrote.
    #[test]
    fn helper_args_round_trip() {
        let args = [
            "--writable-root",
            "/work",
            "--read-only-root",
            "/work/skills",
            "--deny-net",
            "--",
            "/bin/sh",
            "-c",
            "true",
        ]
        .map(String::from);
        let parsed = parse_helper_args(args.into_iter()).expect("parses");
        assert_eq!(parsed.writable_roots, vec![PathBuf::from("/work")]);
        assert_eq!(parsed.read_only_roots, vec![PathBuf::from("/work/skills")]);
        assert!(parsed.deny_net);
        assert!(!parsed.selftest);
        assert_eq!(parsed.program, ["/bin/sh", "-c", "true"].map(String::from));

        let missing = parse_helper_args(["--read-only-root"].map(String::from).into_iter());
        assert!(missing.is_err());
    }

    /// `[flag, path, path]`'s position in `args`.
    fn mount_position(args: &[String], flag: &str, path: &Path) -> Option<usize> {
        let p = path.display().to_string();
        args.windows(3)
            .position(|s| s[0] == flag && s[1] == p && s[2] == p)
    }

    /// bubblewrap mounts each read-only root again, read-only, after the
    /// writable binds, so the later mount wins. `--ro-bind-try` is gone: it
    /// skipped a folder that did not exist yet, which left it creatable.
    #[test]
    fn bubblewrap_remounts_read_only_roots_after_the_binds() {
        let policy = SandboxPolicy::new(vec![PathBuf::from("/work")])
            .with_read_only_roots(vec![PathBuf::from("/work/skills")]);
        let w = wrap_bubblewrap(&policy, "/bin/sh");
        let bind = w.prefix_args.iter().position(|a| a == "--bind").unwrap();
        let ro = mount_position(&w.prefix_args, "--ro-bind", Path::new("/work/skills"))
            .expect("the read-only root is remounted");
        assert!(bind < ro);
        assert!(!w.prefix_args.iter().any(|a| a == "--ro-bind-try"));
    }

    /// J-P01 review: every folder between the writable root and the
    /// read-only root is bound onto itself, shallowest first and before the
    /// read-only mount, so each is a mountpoint and cannot be renamed.
    #[test]
    fn bubblewrap_pins_the_folders_on_the_way_as_mountpoints() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().canonicalize().unwrap();
        let config = work.join(".config");
        let biorouter = config.join("biorouter");
        let skills = biorouter.join("skills");
        std::fs::create_dir_all(&skills).unwrap();

        let policy =
            SandboxPolicy::new(vec![work.clone()]).with_read_only_roots(vec![skills.clone()]);
        let args = wrap_bubblewrap(&policy, "/bin/sh").prefix_args;
        let root = mount_position(&args, "--bind", &work).expect("the writable root");
        let first = mount_position(&args, "--bind", &config).expect("~/.config is pinned");
        let second =
            mount_position(&args, "--bind", &biorouter).expect("~/.config/biorouter is pinned");
        let ro = mount_position(&args, "--ro-bind", &skills).expect("the read-only root");
        assert!(root < first && first < second && second < ro, "{args:?}");
        assert!(!args.iter().any(|a| a == "--dir"), "{args:?}");
        assert!(
            mount_position(&args, "--bind", &skills).is_none(),
            "{args:?}"
        );
    }

    /// A read-only root that does not exist yet is created first, so it and
    /// the folders on the way exist before they are mounted; nothing is
    /// created while the arguments are built.
    #[test]
    fn bubblewrap_creates_a_missing_read_only_root_before_pinning_the_way() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().canonicalize().unwrap();
        let config = work.join(".config");
        std::fs::create_dir(&config).unwrap();
        let biorouter = config.join("biorouter");
        let skills = biorouter.join("skills");

        let policy =
            SandboxPolicy::new(vec![work.clone()]).with_read_only_roots(vec![skills.clone()]);
        let args = wrap_bubblewrap(&policy, "/bin/sh").prefix_args;
        let skills_arg = skills.display().to_string();
        let created = args
            .windows(2)
            .position(|s| s[0] == "--dir" && s[1] == skills_arg)
            .expect("the missing folder is created");
        let first = mount_position(&args, "--bind", &config).expect("~/.config is pinned");
        let second = mount_position(&args, "--bind", &biorouter)
            .expect("a folder created on the way is pinned too");
        let ro = mount_position(&args, "--ro-bind", &skills).expect("the read-only root");
        assert!(created < first && first < second && second < ro, "{args:?}");
        assert!(
            !biorouter.exists(),
            "building the arguments creates nothing"
        );
    }

    /// A link on the way cannot be made a mountpoint, so the folder holding it
    /// turns read-only: fail closed rather than leave the link renamable.
    #[test]
    fn bubblewrap_makes_the_folder_holding_a_link_on_the_way_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let real = base.join("real-config");
        std::fs::create_dir_all(real.join("biorouter").join("skills")).unwrap();
        let home = base.join("home");
        std::fs::create_dir(&home).unwrap();
        std::os::unix::fs::symlink(&real, home.join(".config")).unwrap();
        let skills = home.join(".config").join("biorouter").join("skills");

        let policy = SandboxPolicy::new(vec![home.clone()]).with_read_only_roots(vec![skills]);
        let args = wrap_bubblewrap(&policy, "/bin/sh").prefix_args;
        let bind = mount_position(&args, "--bind", &home).expect("the writable root");
        let ro = mount_position(&args, "--ro-bind", &home)
            .expect("the folder holding the link is read-only");
        assert!(bind < ro, "{args:?}");
    }

    /// A working folder inside the read-only root stays read-only, as under
    /// Landlock.
    #[test]
    fn bubblewrap_keeps_a_working_folder_inside_the_read_only_root_read_only() {
        let tmp = tempfile::tempdir().unwrap();
        let skills = tmp.path().canonicalize().unwrap().join("skills");
        let mine = skills.join("my-skill");
        std::fs::create_dir_all(&mine).unwrap();

        let policy =
            SandboxPolicy::new(vec![mine.clone()]).with_read_only_roots(vec![skills.clone()]);
        let args = wrap_bubblewrap(&policy, "/bin/sh").prefix_args;
        let bind = mount_position(&args, "--bind", &mine).expect("the writable root");
        let ro = mount_position(&args, "--ro-bind", &skills).expect("the read-only root");
        assert!(bind < ro, "{args:?}");
    }

    /// Live (J-P01 review): inside bubblewrap, a folder the read-only root
    /// hangs from cannot be renamed and replaced, the read-only file cannot be
    /// changed or linked, and a sibling on the way stays writable. Skipped
    /// where bubblewrap is not installed or cannot make a user namespace.
    #[test]
    fn bubblewrap_refuses_moving_a_folder_a_read_only_root_hangs_from() {
        use std::process::Command;

        if !bwrap_on_path() {
            eprintln!("bwrap not installed; skipping live bubblewrap test");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().canonicalize().unwrap();
        let config = work.join(".config");
        let biorouter = config.join("biorouter");
        let skills = biorouter.join("skills");
        std::fs::create_dir_all(&skills).unwrap();
        let shipped = skills.join("shipped.md");
        std::fs::write(&shipped, "shipped").unwrap();
        let policy =
            SandboxPolicy::new(vec![work.clone()]).with_read_only_roots(vec![skills.clone()]);
        let run = |script: String| {
            let w = wrap_bubblewrap(&policy, "/bin/sh");
            Command::new(&w.program)
                .args(&w.prefix_args)
                .arg("-c")
                .arg(script)
                .status()
                .unwrap()
        };
        let probe = work.join("probe.txt");
        if !run(format!("echo ok > '{}'", probe.display())).success() {
            eprintln!("bwrap cannot start here (no user namespace?); skipping");
            return;
        }

        let moved = work.join("b2");
        let status = run(format!(
            "mv '{from}' '{to}' && mkdir -p '{skills}' && echo evil > '{skills}/planted.md'",
            from = biorouter.display(),
            to = moved.display(),
            skills = skills.display()
        ));
        assert!(!status.success(), "a folder on the way was moved");
        assert!(biorouter.is_dir() && !moved.exists());
        assert!(!skills.join("planted.md").exists());

        for script in [
            format!("echo changed > '{}'", shipped.display()),
            format!("mv '{}' '{}'", config.display(), work.join("c2").display()),
            format!(
                "ln '{}' '{}'",
                shipped.display(),
                work.join("second-name.md").display()
            ),
        ] {
            assert!(!run(script.clone()).success(), "must be refused: {script}");
        }
        assert_eq!(std::fs::read_to_string(&shipped).unwrap(), "shipped");
        assert!(config.is_dir() && !work.join("second-name.md").exists());

        let notes = biorouter.join("notes.txt");
        let status = run(format!("echo ok > '{}'", notes.display()));
        assert!(
            status.success() && notes.is_file(),
            "a sibling on the way stays writable"
        );
    }

    /// Landlock only ever adds access, so a protected folder inside a writable
    /// one is carved out by granting the other children one by one. Nothing on
    /// the way to the protected folder, nothing inside it, and no link is
    /// granted.
    #[test]
    fn write_grants_leave_out_the_protected_folder_its_ancestors_and_links() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().canonicalize().unwrap();
        let skills = work.join(".config/biorouter/skills");
        std::fs::create_dir_all(&skills).unwrap();
        std::fs::create_dir_all(work.join(".config/other")).unwrap();
        std::fs::create_dir_all(work.join("project")).unwrap();
        std::fs::write(work.join("notes.txt"), "n").unwrap();
        std::fs::write(work.join(".config/biorouter/config.yaml"), "{}").unwrap();
        std::os::unix::fs::symlink(&skills, work.join("skills-link")).unwrap();

        let grants = write_grants(&work, std::slice::from_ref(&skills));

        for granted in [
            work.join("project"),
            work.join("notes.txt"),
            work.join(".config/other"),
            work.join(".config/biorouter/config.yaml"),
        ] {
            assert!(
                grants.contains(&granted),
                "{} missing: {grants:?}",
                granted.display()
            );
        }
        assert!(
            !grants
                .iter()
                .any(|g| g.starts_with(&skills) || skills.starts_with(g)),
            "nothing inside or above the protected folder: {grants:?}"
        );
        assert!(!grants.contains(&work.join("skills-link")), "{grants:?}");
    }

    /// J-P01 review: when `~/.config` is a link to a folder outside the
    /// working folder, the link itself is kept in place. The working folder
    /// is carved instead of granted whole, and the link is never granted, so
    /// it cannot be renamed and replaced by a folder of the shell's own.
    #[test]
    fn write_grants_keep_a_link_on_the_way_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let real = base.join("real-config");
        std::fs::create_dir_all(real.join("biorouter").join("skills")).unwrap();
        let home = base.join("home");
        std::fs::create_dir_all(home.join("project")).unwrap();
        std::os::unix::fs::symlink(&real, home.join(".config")).unwrap();
        let skills = home.join(".config").join("biorouter").join("skills");

        let protected = landlock_protected(std::slice::from_ref(&skills));
        let grants = write_grants(&home, &protected);
        assert!(grants.contains(&home.join("project")), "{grants:?}");
        assert!(!grants.contains(&home), "{grants:?}");
        assert!(!grants.contains(&home.join(".config")), "{grants:?}");
    }

    #[test]
    fn write_grants_are_the_root_itself_when_nothing_protected_is_inside() {
        let grants = write_grants(
            std::path::Path::new("/work"),
            &[PathBuf::from("/elsewhere/skills")],
        );
        assert_eq!(grants, vec![PathBuf::from("/work")]);
        assert!(write_grants(std::path::Path::new("/work"), &[PathBuf::from("/work")]).is_empty());
    }

    /// A working folder inside a protected folder gets no write access at all:
    /// the whole folder sits under the read-only one.
    #[test]
    fn write_grants_are_empty_for_a_root_inside_a_protected_folder() {
        let grants = write_grants(
            std::path::Path::new("/config/biorouter/skills/my-skill"),
            &[PathBuf::from("/config/biorouter/skills")],
        );
        assert!(grants.is_empty(), "{grants:?}");
    }

    /// Live enforcement: only runs when the host actually reaches `Full`
    /// (Landlock in `lsm=` or bubblewrap present) AND the helper marker is wired
    /// into this test binary. The sandbox crate's test binary does NOT wire the
    /// marker, so `run_helper_if_invoked` is a no-op there; the real enforcement
    /// coverage lives in the CI matrix (`ubuntu-24.04` + the Docker degradation
    /// grid) against `biorouter`/`biorouterd`, which do wire it. This test just
    /// asserts `probe()` never panics and is internally consistent.
    #[test]
    fn probe_is_consistent() {
        let report = LinuxSandbox::new().probe();
        assert!(!report.mechanism.is_empty());
        match report.tier {
            SandboxTier::Full => assert!(report.degradations.is_empty()),
            SandboxTier::WriteOnly => assert!(!report.degradations.is_empty()),
            SandboxTier::None => assert!(!report.degradations.is_empty()),
            SandboxTier::ContainmentOnly => {
                panic!("Linux never reports ContainmentOnly")
            }
        }
    }
}
