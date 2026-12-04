//! macOS Seatbelt (`sandbox-exec`) profile generation for tool execution.
//!
//! Slice 1 of BR-64 (see `docs/history/agent-loop-campaign/cross-platform/macos-seatbelt-sandbox.md`): a
//! kernel-enforced, default-deny profile for the developer shell tool on macOS.
//! It grants **read** of the whole filesystem, confines **writes** to a set of
//! injected writable roots (the session working dir + the temp dir), and
//! **denies outbound network** by default — the same model Codex CLI uses
//! (`sandbox-exec -p` with writable-roots injected, network-outbound denied).
//!
//! This module is pure string/argv construction plus a host-capability check;
//! it never spawns anything itself. The caller ([`crate`] users, e.g. the
//! Developer MCP shell) wraps its own `Command` program with [`SeatbeltPolicy::wrap`].
//!
//! Paths are passed to `sandbox-exec` as `-DWRITABLE_ROOT_n=…` parameters and
//! referenced from the profile via `(param "WRITABLE_ROOT_n")`, so a path can
//! never inject SBPL syntax into the profile text.

use std::path::{Path, PathBuf};

use crate::shell_sandbox::resolve_existing_prefix;

/// Absolute path to the macOS Seatbelt front-end. It ships with the OS.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// The static base policy, modeled on Codex CLI's `seatbelt_base_policy.sbpl`
/// (itself derived from Chromium's `common.sb`). Default-deny; read-only file
/// ops everywhere; children inherit the policy; a bounded `sysctl-read` set that
/// dyld/libSystem need to start a process. The writable-roots `file-write*`
/// block and any network allowance are appended dynamically by [`SeatbeltPolicy::profile`].
const BASE_POLICY: &str = r#"(version 1)

; Biorouter shell sandbox (macOS Seatbelt). Default-deny; full read; writes only
; to injected writable roots; outbound network denied by omission.
(deny default)

; Read-only file operations are permitted anywhere.
(allow file-read*)

; Child processes inherit the policy of their parent.
(allow process-exec)
(allow process-fork)
(allow signal (target self))

; Writing to the null / std streams is always permitted.
(allow file-write-data
  (require-all
    (path "/dev/null")
    (vnode-type CHARACTER-DEVICE)))
(allow file-write-data
  (path "/dev/stdout")
  (path "/dev/stderr")
  (path "/dev/dtracehelper"))

; A conservative set of read-only sysctls that dyld / libSystem need to launch.
(allow sysctl-read
  (sysctl-name "hw.activecpu")
  (sysctl-name "hw.busfrequency_compat")
  (sysctl-name "hw.byteorder")
  (sysctl-name "hw.cacheconfig")
  (sysctl-name "hw.cachelinesize_compat")
  (sysctl-name "hw.cpufamily")
  (sysctl-name "hw.cpufrequency_compat")
  (sysctl-name "hw.cpusubtype")
  (sysctl-name "hw.cputype")
  (sysctl-name "hw.logicalcpu_max")
  (sysctl-name "hw.machine")
  (sysctl-name "hw.memsize")
  (sysctl-name "hw.ncpu")
  (sysctl-name "hw.nperflevels")
  (sysctl-name "hw.pagesize")
  (sysctl-name "hw.pagesize_compat")
  (sysctl-name "hw.physicalcpu_max")
  (sysctl-name "hw.tbfrequency_compat")
  (sysctl-name "hw.vectorunit")
  (sysctl-name "kern.hostname")
  (sysctl-name "kern.maxfilesperproc")
  (sysctl-name "kern.osproductversion")
  (sysctl-name "kern.osrelease")
  (sysctl-name "kern.ostype")
  (sysctl-name "kern.osvariant_status")
  (sysctl-name "kern.osversion")
  (sysctl-name "kern.secure_kernel")
  (sysctl-name "kern.usrstack64")
  (sysctl-name "kern.version")
  (sysctl-name "sysctl.proc_cputype")
  (sysctl-name-prefix "hw.optional.")
  (sysctl-name-prefix "hw.perflevel"))

; Bootstrap / mach services needed to exec a process image.
(allow mach-lookup)
(allow ipc-posix-shm-read-data)"#;

/// A Seatbelt policy: full filesystem read, writes confined to `writable_roots`,
/// outbound network denied unless `allow_network`.
#[derive(Debug, Clone, Default)]
pub struct SeatbeltPolicy {
    /// Directories the sandboxed process may write to (subpaths included).
    pub writable_roots: Vec<PathBuf>,
    /// Directories that stay read-only even inside a writable root (J-P01),
    /// carved out of each writable root with `require-not`. The folders each
    /// one hangs from are kept in place too; see [`Self::read_only_entries`].
    pub read_only_roots: Vec<PathBuf>,
    /// When true, re-allow outbound network (off by default = Codex's deny).
    pub allow_network: bool,
}

impl SeatbeltPolicy {
    /// A policy writable only under `writable_roots`, with network denied.
    pub fn new(writable_roots: Vec<PathBuf>) -> Self {
        Self {
            writable_roots,
            read_only_roots: Vec::new(),
            allow_network: false,
        }
    }

    /// Re-allow (or keep denied) outbound network inside the sandbox.
    pub fn with_network(mut self, allow: bool) -> Self {
        self.allow_network = allow;
        self
    }

    /// Keep these directories read-only inside every writable root.
    pub fn with_read_only_roots(mut self, roots: Vec<PathBuf>) -> Self {
        self.read_only_roots = roots;
        self
    }

    /// The full SBPL profile string to pass via `sandbox-exec -p`.
    pub fn profile(&self) -> String {
        self.profile_with_entries(self.read_only_entries().len())
    }

    /// The directory entries the read-only roots are reached through (J-P01),
    /// each spelled the way Seatbelt matches it.
    ///
    /// For every folder on the way to a read-only root, as written and as
    /// resolved, two spellings: the entry with only its parent resolved, which
    /// is what renaming or removing that entry is checked against (so a link
    /// on the way is named as the link), and the entry fully resolved (the
    /// folder a link leads to). The root itself is left to its `subpath` rule,
    /// and `/` is left out.
    pub fn read_only_entries(&self) -> Vec<PathBuf> {
        let mut entries: Vec<PathBuf> = Vec::new();
        for root in &self.read_only_roots {
            let resolved = resolve_existing_prefix(root);
            for path in root.ancestors().chain(resolved.ancestors()) {
                if path.file_name().is_none() {
                    continue;
                }
                for entry in [entry_path(path), resolve_existing_prefix(path)] {
                    if entry != resolved && entry.file_name().is_some() && !entries.contains(&entry)
                    {
                        entries.push(entry);
                    }
                }
            }
        }
        entries
    }

    /// [`Self::profile`] with `entries` folders on the way to the read-only
    /// roots, which [`Self::wrap`] passes as `READ_ONLY_ENTRY_<k>`.
    fn profile_with_entries(&self, entries: usize) -> String {
        let mut p = String::from(BASE_POLICY);

        // Writable roots, referenced as parameters so paths stay data, not SBPL.
        // With zero roots we emit NO write block — an unfiltered `(allow
        // file-write*)` would permit *all* writes, the opposite of the intent.
        if !self.writable_roots.is_empty() {
            p.push_str("\n\n; Writable roots (paths injected as -D parameters).\n");
            p.push_str("(allow file-write*");
            for i in 0..self.writable_roots.len() {
                if self.read_only_roots.is_empty() {
                    p.push_str(&format!("\n  (subpath (param \"WRITABLE_ROOT_{i}\"))"));
                    continue;
                }
                // J-P01: Codex's `.git` pattern. Every read-only root is
                // excluded from every writable root, so a writable working
                // folder that contains the skills folder still cannot change
                // it.
                p.push_str(&format!(
                    "\n  (require-all\n    (subpath (param \"WRITABLE_ROOT_{i}\"))"
                ));
                for j in 0..self.read_only_roots.len() {
                    p.push_str(&format!(
                        "\n    (require-not (subpath (param \"READ_ONLY_ROOT_{j}\")))"
                    ));
                }
                // A `subpath` rule only covers paths under the read-only
                // folder. Renaming a folder it hangs from moves it without
                // naming such a path, so the edit that follows and the rename
                // back were allowed (measured with sandbox-exec, 2026-12-03).
                // Each folder on the way, and each link, is excluded by
                // `literal`: it cannot be renamed, removed, re-permissioned or
                // re-timed, while everything inside it stays writable.
                for k in 0..entries {
                    p.push_str(&format!(
                        "\n    (require-not (literal (param \"READ_ONLY_ENTRY_{k}\")))"
                    ));
                }
                p.push(')');
            }
            p.push(')');
        }

        if self.allow_network {
            p.push_str("\n\n; Network re-allowed (BIOROUTER_SHELL_SANDBOX_NETWORK).\n");
            p.push_str("(allow network*)\n(allow system-socket)");
        }

        p.push('\n');
        p
    }

    /// Build the `sandbox-exec` invocation that runs `program` under this
    /// policy. Returns `(sandbox_exec_path, wrapper_args)` where `wrapper_args`
    /// is `["-p", <profile>, "-DWRITABLE_ROOT_0=…", …, "--", program]`, ready to
    /// have the program's own arguments appended by the caller.
    pub fn wrap(&self, program: &str) -> (String, Vec<String>) {
        // Computed once, so the profile names exactly the parameters passed.
        let entries = self.read_only_entries();
        let mut args = Vec::with_capacity(
            self.writable_roots.len() + self.read_only_roots.len() + entries.len() + 4,
        );
        args.push("-p".to_string());
        args.push(self.profile_with_entries(entries.len()));
        for (i, root) in self.writable_roots.iter().enumerate() {
            // Seatbelt matches `subpath` against the *canonical* (symlink-
            // resolved) path, so a root like `/tmp` or macOS's `/var/folders/…`
            // temp dir must be resolved to `/private/…` first or an in-root
            // write is spuriously denied. Best-effort: fall back to the literal
            // path when it doesn't yet exist (e.g. unit-test fixtures).
            let resolved = root.canonicalize().unwrap_or_else(|_| root.clone());
            // `-DKEY=VALUE` as one argument (Codex's form); the value is passed
            // as an argv element so no shell quoting is involved.
            args.push(format!("-DWRITABLE_ROOT_{i}={}", resolved.display()));
        }
        for (j, root) in self.read_only_roots.iter().enumerate() {
            // Resolved through its longest existing prefix, so a folder that
            // does not exist yet under `/var/folders/...` is still matched by
            // its `/private/...` path and the carve-out cannot silently miss.
            let resolved = resolve_existing_prefix(root);
            args.push(format!("-DREAD_ONLY_ROOT_{j}={}", resolved.display()));
        }
        for (k, entry) in entries.iter().enumerate() {
            args.push(format!("-DREAD_ONLY_ENTRY_{k}={}", entry.display()));
        }
        args.push("--".to_string());
        args.push(program.to_string());
        (SANDBOX_EXEC.to_string(), args)
    }
}

/// `path` with its parent resolved and its last component kept as written:
/// the spelling Seatbelt checks a rename or removal of that entry against, so
/// a link there is named as the link rather than as what it leads to.
fn entry_path(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => resolve_existing_prefix(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// Whether the Seatbelt sandbox is usable on this host: macOS with
/// `/usr/bin/sandbox-exec` present.
pub fn available() -> bool {
    cfg!(target_os = "macos") && Path::new(SANDBOX_EXEC).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_profile_is_default_deny_read_allow() {
        let p = SeatbeltPolicy::new(vec![PathBuf::from("/work")]).profile();
        assert!(p.starts_with("(version 1)"), "profile: {p}");
        assert!(p.contains("(deny default)"));
        assert!(p.contains("(allow file-read*)"));
    }

    #[test]
    fn network_denied_by_default_allowed_on_request() {
        let denied = SeatbeltPolicy::new(vec![PathBuf::from("/work")]).profile();
        assert!(
            !denied.contains("(allow network*)"),
            "network must be denied by default"
        );
        let allowed = SeatbeltPolicy::new(vec![PathBuf::from("/work")])
            .with_network(true)
            .profile();
        assert!(allowed.contains("(allow network*)"));
    }

    /// ⚠ Both roots here MUST NOT EXIST on the running machine.
    ///
    /// `wrap` canonicalizes each root and falls back to the literal path only
    /// when canonicalization fails — i.e. when the path is absent. This test
    /// used `/tmp/x`, whose existence is not something a test gets to assume:
    /// on a machine where some other process had left a `/tmp/x`, macOS
    /// resolved it to `/private/tmp/x` (`/tmp` is a symlink) and the assertion
    /// failed. It passed everywhere `/tmp/x` happened to be absent, which is
    /// why it read as stable. A test whose outcome depends on whether an
    /// unrelated file exists is a flake waiting for a runner to create it.
    #[test]
    fn writable_roots_become_params() {
        let absent_a = PathBuf::from("/biorouter-test-absent-root-a");
        let absent_b = PathBuf::from("/biorouter-test-absent-root-b");
        assert!(
            !absent_a.exists() && !absent_b.exists(),
            "this test needs both roots absent so the fallback branch is the one taken"
        );

        let policy = SeatbeltPolicy::new(vec![absent_a.clone(), absent_b.clone()]);
        let profile = policy.profile();
        assert!(profile.contains("(subpath (param \"WRITABLE_ROOT_0\"))"));
        assert!(profile.contains("(subpath (param \"WRITABLE_ROOT_1\"))"));

        let (prog, args) = policy.wrap("/bin/zsh");
        assert_eq!(prog, SANDBOX_EXEC);
        assert!(args.contains(&format!("-DWRITABLE_ROOT_0={}", absent_a.display())));
        assert!(args.contains(&format!("-DWRITABLE_ROOT_1={}", absent_b.display())));
    }

    /// The other half of the branch above: a root that DOES exist is passed as
    /// its canonical path, not as written. On macOS that is the difference
    /// between `/tmp/...` and `/private/tmp/...`, and the sandbox profile is
    /// matched against the real path, so passing the symlink would not grant
    /// what the caller asked for.
    #[test]
    fn an_existing_root_is_passed_canonicalized() {
        let dir = std::env::temp_dir();
        let canonical = dir.canonicalize().expect("the temp dir exists");
        let (_, args) = SeatbeltPolicy::new(vec![dir]).wrap("/bin/zsh");
        assert!(
            args.contains(&format!("-DWRITABLE_ROOT_0={}", canonical.display())),
            "an existing root must be canonicalized: {args:?}"
        );
    }

    /// J-P01: a read-only root is carved out of every writable root with
    /// `require-not`, the pattern Codex uses for `.git`, and its path travels
    /// as a parameter like the writable roots do.
    ///
    /// Unix only: the expected values are Unix paths, and on Windows `/`
    /// resolves to a drive path, so a profile only Seatbelt reads would be
    /// checked against a spelling it never sees.
    #[cfg(unix)]
    #[test]
    fn read_only_roots_are_carved_out_of_every_writable_root() {
        let absent_a = PathBuf::from("/biorouter-test-absent-root-a");
        let absent_b = PathBuf::from("/biorouter-test-absent-root-b");
        let skills = absent_a.join("skills");
        assert!(!absent_a.exists() && !absent_b.exists());

        let policy = SeatbeltPolicy::new(vec![absent_a.clone(), absent_b.clone()])
            .with_read_only_roots(vec![skills.clone()]);
        let profile = policy.profile();
        for i in 0..2 {
            assert!(
                profile.contains(&format!(
                    "(require-all\n    (subpath (param \"WRITABLE_ROOT_{i}\"))\n    \
                     (require-not (subpath (param \"READ_ONLY_ROOT_0\")))\n    \
                     (require-not (literal (param \"READ_ONLY_ENTRY_0\"))))"
                )),
                "{profile}"
            );
        }
        let (_, args) = policy.wrap("/bin/zsh");
        assert!(args.contains(&format!("-DREAD_ONLY_ROOT_0={}", skills.display())));
        // The one folder it hangs from (`/` is left out) travels the same way.
        assert_eq!(
            read_only_entry_params(&args),
            vec![absent_a.display().to_string()]
        );
    }

    /// No read-only roots: the profile is exactly what BR-64 shipped.
    #[test]
    fn no_read_only_roots_leave_the_profile_unchanged() {
        let roots = vec![PathBuf::from("/work")];
        let plain = SeatbeltPolicy::new(roots.clone()).profile();
        let empty = SeatbeltPolicy::new(roots)
            .with_read_only_roots(Vec::new())
            .profile();
        assert_eq!(plain, empty);
        assert!(!plain.contains("require-not"));
        assert!(!plain.contains("READ_ONLY_ROOT"));
        assert!(!plain.contains("READ_ONLY_ENTRY"));
    }

    /// Live: inside a writable folder, the read-only one refuses an overwrite,
    /// a new file and a removal, while its siblings stay writable.
    #[cfg(target_os = "macos")]
    #[test]
    fn seatbelt_keeps_a_read_only_root_inside_a_writable_one() {
        use std::process::Command;

        if !available() {
            eprintln!("sandbox-exec unavailable; skipping live enforcement test");
            return;
        }
        let work = tempfile::tempdir().expect("tempdir");
        let skills = work.path().join("skills");
        std::fs::create_dir(&skills).unwrap();
        let shipped = skills.join("shipped.md");
        std::fs::write(&shipped, "shipped").unwrap();
        let policy = SeatbeltPolicy::new(vec![work.path().to_path_buf()])
            .with_read_only_roots(vec![skills.clone()]);
        let (prog, mut args) = policy.wrap("/bin/sh");
        args.push("-c".to_string());

        let beside = work.path().join("beside.txt");
        let mut allowed = args.clone();
        allowed.push(format!("echo hi > '{}'", beside.display()));
        let status = Command::new(&prog).args(&allowed).status().unwrap();
        assert!(
            status.success() && beside.exists(),
            "a sibling stays writable"
        );

        for script in [
            format!("echo changed > '{}'", shipped.display()),
            format!("echo new > '{}'", skills.join("new.md").display()),
            format!("rm -f '{}'", shipped.display()),
        ] {
            let mut denied = args.clone();
            denied.push(script.clone());
            let status = Command::new(&prog).args(&denied).status().unwrap();
            assert!(!status.success(), "must be denied: {script}");
        }
        assert_eq!(std::fs::read_to_string(&shipped).unwrap(), "shipped");
        assert!(!skills.join("new.md").exists());
    }

    /// The values of every `-DREAD_ONLY_ENTRY_<k>=` argument, in order.
    #[cfg(unix)]
    fn read_only_entry_params(args: &[String]) -> Vec<String> {
        args.iter()
            .filter_map(|arg| arg.strip_prefix("-DREAD_ONLY_ENTRY_"))
            .filter_map(|rest| rest.split_once('='))
            .map(|(_, value)| value.to_string())
            .collect()
    }

    /// J-P01 review: a `subpath` carve-out only covers paths under the
    /// read-only folder, so every folder it hangs from is passed as well, and
    /// excluded with `literal`. A link on the way is passed as the link and as
    /// the folder it leads to. The read-only folder itself is left to its
    /// `subpath` rule.
    #[cfg(unix)]
    #[test]
    fn the_folders_a_read_only_root_hangs_from_are_passed_and_excluded() {
        let fixture = tempfile::tempdir().unwrap();
        let base = fixture.path().canonicalize().unwrap();
        let real = base.join("real-config");
        std::fs::create_dir_all(real.join("biorouter").join("skills")).unwrap();
        let home = base.join("home");
        std::fs::create_dir(&home).unwrap();
        std::os::unix::fs::symlink(&real, home.join(".config")).unwrap();
        let skills = home.join(".config").join("biorouter").join("skills");

        let policy =
            SeatbeltPolicy::new(vec![home.clone()]).with_read_only_roots(vec![skills.clone()]);
        let (_, args) = policy.wrap("/bin/sh");
        let entries = read_only_entry_params(&args);
        for expected in [
            home.join(".config"),
            real.clone(),
            real.join("biorouter"),
            home.clone(),
            base.clone(),
        ] {
            let expected = expected.display().to_string();
            assert!(
                entries.contains(&expected),
                "{expected} is not kept in place: {entries:?}"
            );
        }
        let resolved_root = real.join("biorouter").join("skills").display().to_string();
        assert!(
            !entries.contains(&resolved_root),
            "the read-only folder itself is covered by its subpath rule"
        );
        assert!(!entries.contains(&"/".to_string()));
        for k in 0..entries.len() {
            assert!(
                args[1].contains(&format!(
                    "\n    (require-not (literal (param \"READ_ONLY_ENTRY_{k}\")))"
                )),
                "entry {k} is not excluded: {}",
                args[1]
            );
        }
    }

    /// Live (J-P01 review): the folders a read-only root hangs from cannot be
    /// moved out of the way. Before this, renaming one inside the writable
    /// folder, editing the read-only file under its new name and renaming it
    /// back changed the file without naming a path under the read-only
    /// folder (measured with `sandbox-exec`, 2026-12-03). The same held for
    /// the writable folder itself moved into a second writable folder, and for
    /// a link on the way removed and replaced by a real folder.
    #[cfg(target_os = "macos")]
    #[test]
    fn seatbelt_refuses_moving_a_folder_a_read_only_root_hangs_from() {
        use std::process::Command;

        if !available() {
            eprintln!("sandbox-exec unavailable; skipping live enforcement test");
            return;
        }
        let fixture = tempfile::tempdir().expect("tempdir");
        let base = fixture.path().canonicalize().unwrap();
        let work = base.join("work");
        let scratch = base.join("scratch");
        let config = work.join(".config");
        let biorouter = config.join("biorouter");
        let skills = biorouter.join("skills");
        std::fs::create_dir_all(&skills).unwrap();
        std::fs::create_dir(&scratch).unwrap();
        let shipped = skills.join("shipped.md");
        std::fs::write(&shipped, "shipped").unwrap();

        let run = |policy: &SeatbeltPolicy, script: String| {
            let (prog, mut args) = policy.wrap("/bin/sh");
            args.push("-c".to_string());
            args.push(script);
            Command::new(&prog).args(&args).status().unwrap()
        };

        // The working folder contains the skills folder: rename a folder on
        // the way, edit, rename back.
        let policy = SeatbeltPolicy::new(vec![work.clone(), scratch.clone()])
            .with_read_only_roots(vec![skills.clone()]);
        let moved = work.join("moved");
        let status = run(
            &policy,
            format!(
                "mv '{from}' '{to}' && echo evil > '{to}/skills/shipped.md' && mv '{to}' '{from}'",
                from = biorouter.display(),
                to = moved.display()
            ),
        );
        assert!(!status.success(), "a folder on the way was moved");
        assert!(biorouter.is_dir() && !moved.exists());
        assert_eq!(std::fs::read_to_string(&shipped).unwrap(), "shipped");

        // The writable folder is itself on the way: move it into the second
        // writable folder, edit, move it back.
        let policy = SeatbeltPolicy::new(vec![config.clone(), scratch.clone()])
            .with_read_only_roots(vec![skills.clone()]);
        let parked = scratch.join("parked");
        let status = run(
            &policy,
            format!(
                "mv '{from}' '{to}' && echo evil > '{to}/biorouter/skills/shipped.md' && \
                 mv '{to}' '{from}'",
                from = config.display(),
                to = parked.display()
            ),
        );
        assert!(
            !status.success(),
            "the writable folder on the way was moved"
        );
        assert!(config.is_dir() && !parked.exists());
        assert_eq!(std::fs::read_to_string(&shipped).unwrap(), "shipped");

        // Inside the folders on the way, everything else stays writable.
        let notes = biorouter.join("notes.txt");
        let status = run(&policy, format!("echo ok > '{}'", notes.display()));
        assert!(
            status.success() && notes.is_file(),
            "a sibling stays writable"
        );

        // A link on the way, removed and replaced by a folder holding a
        // planted copy.
        let real = base.join("real-config");
        std::fs::create_dir_all(real.join("biorouter").join("skills")).unwrap();
        std::fs::write(real.join("biorouter/skills/shipped.md"), "shipped").unwrap();
        let home = base.join("home");
        std::fs::create_dir(&home).unwrap();
        let link = home.join(".config");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let written = link.join("biorouter").join("skills");
        let policy =
            SeatbeltPolicy::new(vec![home.clone()]).with_read_only_roots(vec![written.clone()]);
        let status = run(
            &policy,
            format!(
                "rm '{link}' && mkdir -p '{skills}' && echo evil > '{skills}/shipped.md'",
                link = link.display(),
                skills = written.display()
            ),
        );
        assert!(!status.success(), "a link on the way was replaced");
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read_to_string(written.join("shipped.md")).unwrap(),
            "shipped"
        );
    }

    /// Live (J-P01 review): a hard link to a file in the read-only folder,
    /// made in the writable folder, is refused, so the shipped file cannot be
    /// changed through a second name. Seatbelt judges a link against the file
    /// it links to as well as the new name: with the profile this builds, the
    /// link was refused while a link between two files of the writable folder
    /// was made (measured with `sandbox-exec` on macOS, 2026-12-03).
    #[cfg(target_os = "macos")]
    #[test]
    fn seatbelt_refuses_a_hard_link_to_a_file_in_a_read_only_root() {
        use std::process::Command;

        if !available() {
            eprintln!("sandbox-exec unavailable; skipping live enforcement test");
            return;
        }
        let fixture = tempfile::tempdir().expect("tempdir");
        let base = fixture.path().canonicalize().unwrap();
        let work = base.join("work");
        let skills = work.join(".config").join("biorouter").join("skills");
        let skill = skills.join("shipped");
        std::fs::create_dir_all(&skill).unwrap();
        let shipped = skill.join("SKILL.md");
        std::fs::write(&shipped, "shipped\n").unwrap();
        let policy =
            SeatbeltPolicy::new(vec![work.clone()]).with_read_only_roots(vec![skills.clone()]);
        let (prog, mut args) = policy.wrap("/bin/sh");
        args.push("-c".to_string());

        let second = work.join("second-name.md");
        let mut attack = args.clone();
        attack.push(format!(
            "ln '{from}' '{to}' && echo evil >> '{to}'",
            from = shipped.display(),
            to = second.display()
        ));
        let status = Command::new(&prog).args(&attack).status().unwrap();
        assert!(
            !status.success(),
            "a hard link to a read-only file was made"
        );
        assert!(!second.exists());
        assert_eq!(std::fs::read_to_string(&shipped).unwrap(), "shipped\n");

        // A hard link between two files of the writable folder still works.
        let mine = work.join("mine.md");
        let mine_too = work.join("mine-too.md");
        std::fs::write(&mine, "mine\n").unwrap();
        let mut ordinary = args.clone();
        ordinary.push(format!("ln '{}' '{}'", mine.display(), mine_too.display()));
        let status = Command::new(&prog).args(&ordinary).status().unwrap();
        assert!(
            status.success() && mine_too.is_file(),
            "an ordinary hard link failed"
        );
    }

    #[test]
    fn zero_roots_emits_no_unrestricted_write_block() {
        let p = SeatbeltPolicy::new(vec![]).profile();
        // No writable-roots block at all -> no path can be written (except the
        // explicit /dev/null etc.). Crucially, never a bare `(allow file-write*)`.
        assert!(
            !p.contains("(allow file-write*"),
            "zero roots must not allow any subtree write"
        );
    }

    #[test]
    fn wrap_ends_with_separator_and_program() {
        let (_prog, args) = SeatbeltPolicy::new(vec![PathBuf::from("/work")]).wrap("/bin/bash");
        assert_eq!(args[0], "-p");
        let tail = &args[args.len() - 2..];
        assert_eq!(tail, &["--".to_string(), "/bin/bash".to_string()]);
    }

    /// Live proof of kernel enforcement: a write inside the writable root
    /// succeeds while a write outside it is denied by the sandbox. This is the
    /// whole point of BR-64 — it cannot be validated by string assertions.
    #[cfg(target_os = "macos")]
    #[test]
    fn seatbelt_enforces_write_confinement() {
        use std::process::Command;

        if !available() {
            eprintln!("sandbox-exec unavailable; skipping live enforcement test");
            return;
        }

        let work = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir outside the writable root");
        let policy = SeatbeltPolicy::new(vec![work.path().to_path_buf()]);
        let (prog, mut args) = policy.wrap("/bin/sh");
        args.push("-c".to_string());

        // Inside the writable root: allowed.
        let inside_path = work.path().join("ok.txt");
        let mut inside = args.clone();
        inside.push(format!("echo hi > {}", inside_path.display()));
        let status = Command::new(&prog)
            .args(&inside)
            .status()
            .expect("spawn sandbox-exec");
        assert!(
            status.success() && inside_path.exists(),
            "write inside the writable root should succeed"
        );

        // Outside the writable root: denied by the kernel (non-zero exit).
        let outside_path = outside.path().join("blocked.txt");
        let mut deny = args.clone();
        deny.push(format!("echo nope > {}", outside_path.display()));
        let status = Command::new(&prog)
            .args(&deny)
            .status()
            .expect("spawn sandbox-exec");
        assert!(
            !status.success() && !outside_path.exists(),
            "write outside the writable root must be denied"
        );
    }

    /// A benign read/echo still runs cleanly under the profile (no false break).
    #[cfg(target_os = "macos")]
    #[test]
    fn seatbelt_allows_benign_command() {
        use std::process::Command;

        if !available() {
            return;
        }
        let work = tempfile::tempdir().expect("tempdir");
        let policy = SeatbeltPolicy::new(vec![work.path().to_path_buf()]);
        let (prog, mut args) = policy.wrap("/bin/sh");
        args.push("-c".to_string());
        args.push("echo sandboxed && cat /etc/hosts > /dev/null".to_string());
        let out = Command::new(&prog).args(&args).output().expect("spawn");
        assert!(
            out.status.success(),
            "benign command failed under sandbox: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
