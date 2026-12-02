//! Pinned Python packages for installed `.brxt` bundles (OP-P0-11).
//!
//! A bundle's `uv.lock` names every Python package it installs, each at one
//! version and with its hashes. Biorouter holds an installed extension to that
//! lock at both ends of its life:
//!
//! - **Install and update** build the environment with `uv sync --locked` when
//!   the bundle ships a `uv.lock`. uv installs what the lock names and refuses,
//!   rather than resolves again, a lock that no longer matches the bundle's
//!   `pyproject.toml`. A plain `uv sync` would quietly write a new lock instead.
//! - **Every start** is `uv run --frozen --directory <dir> <entry_point>`. The
//!   environment is synced to the lock in the install folder and nothing is
//!   resolved. A plain `uv run` locks again whenever it judges the lock stale,
//!   which is a resolution against the package index each time an extension
//!   starts.
//!
//! The config entry keeps the shape every install has always written,
//! `uv run --directory <dir> <entry_point>`, and the flag is added only to the
//! process that is started ([`launch_args`]). The privacy classifier, removal,
//! renames and the settings page all read that shape, and every extension
//! installed before this change is covered without rewriting its entry.
//!
//! The start rule fails closed for the extensions folder: a `uv` or `uvx` start
//! whose project folder is inside it, however that folder is spelled, is either
//! held to the install folder's lock or refused ([`unrecognised_start_message`]).
//! Only a start whose project folder is elsewhere is passed through as written.
//!
//! # A bundle that ships no `uv.lock`
//!
//! Some published bundles carry none (BiorOffice's `extension/` is one, as of
//! 2026-11-30), so refusing them outright would make an extension in the
//! marketplace impossible to install or update. Such a bundle is still
//! installed, with a plain `uv sync`, and the install says so
//! ([`UNPINNED_NOTICE`]): its packages were resolved at install time from the
//! version ranges in its `pyproject.toml`. That sync writes a `uv.lock` into the
//! install folder, so every start after it runs `--frozen` against that lock
//! like any other install, and a start never resolves.
//!
//! An install folder with no `uv.lock` at all (deleted by hand, or made without
//! the installer) is refused at start with [`missing_lock_message`]: starting it
//! would mean resolving packages while starting, which is the one thing a start
//! must not do, and the message says how to pin them again.
//!
//! # An update that would unpin a pinned install
//!
//! Every install and update records whether the bundle it built shipped its
//! lock ([`record_installed_lock`]): a bundle without one leaves
//! [`UNPINNED_RECORD`] in the install folder, beside the `uv.lock` Biorouter's
//! own sync wrote, and a bundle with one removes it. An install folder that
//! holds a `uv.lock` and no record is pinned by its author
//! ([`installed_packages_pinned`]); one made before the record existed counts
//! as pinned too, so the first update that would unpin it asks.
//!
//! The desktop's background updater runs with nobody present, so it holds a
//! release whose bundle ships no lock over a pinned install until a person
//! accepts it, and the daemon's update route refuses one without that
//! acceptance ([`UNPINNED_UPDATE_REFUSAL`]). An install a person starts is not
//! held: they are present, and the result says the packages were resolved.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::archive::CheckedArchive;

/// The file that pins a bundle's Python packages.
pub const LOCK_FILE: &str = "uv.lock";

/// Whether a bundle carries its own [`LOCK_FILE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum BundleLock {
    /// The bundle ships `uv.lock` at its root: the environment is built from
    /// it with `uv sync --locked`.
    Shipped,
    /// The bundle ships none: `uv sync` resolves its packages at install time,
    /// and the install reports [`UNPINNED_NOTICE`].
    Missing,
}

impl BundleLock {
    /// Read off the checked archive the install writes, never off the install
    /// folder: extraction overlays the folder, so a `uv.lock` an earlier
    /// version left there is not this bundle's.
    pub fn of(archive: &CheckedArchive) -> Self {
        if archive.file(LOCK_FILE).is_some() {
            Self::Shipped
        } else {
            Self::Missing
        }
    }

    /// The arguments to `uv` that build the environment of a bundle with this
    /// lock state.
    pub fn sync_args(self) -> &'static [&'static str] {
        match self {
            Self::Shipped => &["sync", "--locked"],
            Self::Missing => &["sync"],
        }
    }

    pub fn is_missing(self) -> bool {
        self == Self::Missing
    }
}

/// What an install of a bundle without a `uv.lock` tells the person, the model
/// and the log.
pub const UNPINNED_NOTICE: &str =
    "This bundle ships no uv.lock, so its Python packages were resolved during \
     install from the version ranges in its pyproject.toml, not pinned by its \
     author. The lock written during install now pins them for every start.";

/// The record an install leaves in the install folder when the bundle it built
/// shipped no [`LOCK_FILE`]: the `uv.lock` beside it was written by Biorouter's
/// own `uv sync`, so it pins what was resolved, not what the author chose.
pub const UNPINNED_RECORD: &str = ".biorouter-unpinned";

/// Record in `install_dir` whether the bundle just built there shipped its
/// [`LOCK_FILE`]: [`UNPINNED_RECORD`] when it did not, none when it did. Every
/// install and update calls it after the environment is built and before the
/// install is kept, so a failure puts the folder back with the rest of it.
///
/// Whatever is already at that path (left by the bundle or by hand) is removed
/// first and never written through, so the record is always this install's.
pub fn record_installed_lock(install_dir: &Path, lock: BundleLock) -> std::io::Result<()> {
    use std::io::Write;
    let record = install_dir.join(UNPINNED_RECORD);
    match std::fs::symlink_metadata(&record) {
        Ok(found) if found.is_dir() => std::fs::remove_dir_all(&record)?,
        // A file, or a link (to a folder, on Windows, takes `remove_dir`).
        Ok(_) => std::fs::remove_file(&record).or_else(|_| std::fs::remove_dir(&record))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if lock.is_missing() {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&record)?
            .write_all(format!("{UNPINNED_NOTICE}\n").as_bytes())?;
    }
    Ok(())
}

/// Whether the extension installed in `install_dir` has its Python packages
/// pinned by the `uv.lock` its bundle shipped: the folder holds a
/// [`LOCK_FILE`] and no [`UNPINNED_RECORD`]. An install made before the record
/// existed has none and counts as pinned, as does a record that cannot be
/// read, so the first update that would unpin it waits for a person rather
/// than assuming. A folder with no `uv.lock` is not pinned: it cannot start
/// until an update or a reinstall writes one.
pub fn installed_packages_pinned(install_dir: &Path) -> bool {
    install_dir.join(LOCK_FILE).is_file()
        && std::fs::symlink_metadata(install_dir.join(UNPINNED_RECORD)).is_err()
}

/// Why an update whose bundle ships no `uv.lock` was not applied over an
/// install pinned by the lock its author shipped, when nobody accepted it.
pub const UNPINNED_UPDATE_REFUSAL: &str =
    "The update was not applied and nothing was changed. The new version ships no \
     uv.lock, while the installed version's Python packages are pinned by the uv.lock \
     its author shipped, so applying it would resolve them during the update. Choose \
     Update anyway in Biorouter's update notice to accept that.";

/// Why an installed extension whose folder holds no `uv.lock` is not started.
pub fn missing_lock_message(install_dir: &str) -> String {
    format!(
        "This extension was not started because its install folder has no uv.lock, \
         so its Python packages are not pinned, and Biorouter does not resolve \
         packages while starting an extension. Update or reinstall the extension \
         to pin them again. Install folder: {install_dir}"
    )
}

/// Why a start that names an install folder in a shape Biorouter cannot hold
/// to its lock is not started.
pub fn unrecognised_start_message(install_dir: &str) -> String {
    format!(
        "This extension was not started because its start command names a folder in \
         Biorouter's extensions folder but is not the command Biorouter writes \
         (uv run --directory <folder> <entry point>), so Biorouter cannot hold it to \
         that folder's uv.lock. Reinstall the extension, or move a project you set up \
         yourself out of the extensions folder. Install folder: {install_dir}"
    )
}

/// The arguments a stdio extension is started with.
///
/// A `uv` or `uvx` start whose project folder (`--directory` or `--project`,
/// as `--flag <dir>` or `--flag=<dir>`) is inside the extensions root, by any
/// spelling, is held to the `uv.lock` of the install folder that holds it, the
/// folder directly under the root. Any spelling means a relative path, `.` and
/// `..` segments, a trailing separator, a link named under the root, or the root
/// reached through a link: the folder counts when either its written path,
/// made absolute and normalised without the disk, or its resolved path is
/// inside the root.
///
/// - `uv run` followed by nothing but one `--directory` or `--project` and an
///   optional `--frozen`, in either order, then the entry point (after an
///   optional `--`) and its own arguments, starts with `--frozen` added right
///   after `run` when it is not there already. The rest is passed as written.
/// - Any other shape is refused with [`unrecognised_start_message`]: a uv option
///   this rule does not know may resolve packages at start (`--with`,
///   `--upgrade`) or be refused beside `--frozen` (`--locked`), options before
///   `run` are not read, and `uvx` installs what it runs from the package index.
/// - An install folder with no `uv.lock` is refused with [`missing_lock_message`].
///
/// A named folder that does not exist starts as written, and uv reports it. A
/// start that names no folder in the extensions root starts exactly as written:
/// a `uv` project someone configured by hand elsewhere is theirs, and adding
/// `--frozen` would refuse one that has no lock.
pub fn launch_args(cmd: &str, args: &[String]) -> Result<Vec<String>, String> {
    launch_args_under(cmd, args, &super::brxt::extensions_root())
}

/// [`launch_args`] against a given extensions root.
pub fn launch_args_under(
    cmd: &str,
    args: &[String],
    extensions_root: &Path,
) -> Result<Vec<String>, String> {
    let Some(command) = uv_command(cmd) else {
        return Ok(args.to_vec());
    };
    let run = match command {
        UvCommand::Uv => uv_run(args),
        UvCommand::Uvx => None,
    };
    let Some(run) = run else {
        // Not a shape this rule can hold: refused when a folder option
        // anywhere in it names an install folder, started as written otherwise.
        return match folder_options(args).find_map(|dir| install_folder(dir, extensions_root)) {
            Some(install_dir) => Err(unrecognised_start_message(
                &install_dir.display().to_string(),
            )),
            None => Ok(args.to_vec()),
        };
    };
    // A `uv run` whose own project is elsewhere, or that names none, is the
    // person's: what its entry point is handed is the entry point's business.
    let Some(install_dir) = run
        .folder
        .and_then(|dir| install_folder(dir, extensions_root))
    else {
        return Ok(args.to_vec());
    };
    if !install_dir.join(LOCK_FILE).is_file() {
        return Err(missing_lock_message(&install_dir.display().to_string()));
    }
    if run.frozen {
        return Ok(args.to_vec());
    }
    let mut frozen = Vec::with_capacity(args.len() + 1);
    frozen.push(args[0].clone());
    frozen.push("--frozen".to_owned());
    frozen.extend(args[1..].iter().cloned());
    Ok(frozen)
}

/// The options that name a uv project folder.
const FOLDER_OPTIONS: [&str; 2] = ["--directory", "--project"];

/// The value of a `--directory`/`--project` written as one argument
/// (`--directory=<dir>`).
fn joined_folder_value(arg: &str) -> Option<&str> {
    FOLDER_OPTIONS
        .iter()
        .find_map(|option| arg.strip_prefix(option)?.strip_prefix('='))
}

/// Every value given to a folder option, in either spelling, anywhere in
/// `args`.
fn folder_options(args: &[String]) -> impl Iterator<Item = &str> {
    args.iter().enumerate().filter_map(|(index, arg)| {
        if FOLDER_OPTIONS.contains(&arg.as_str()) {
            args.get(index + 1).map(String::as_str)
        } else {
            joined_folder_value(arg)
        }
    })
}

/// A `uv run` in the one shape [`launch_args`] can hold to a lock.
struct UvRun<'a> {
    /// The project folder it names, if any.
    folder: Option<&'a str>,
    /// `--frozen` is already there (uv refuses it twice).
    frozen: bool,
}

/// `run`, then only `--frozen` and one project folder option, then the entry
/// point (after an optional `--`). `None` for anything else.
fn uv_run(args: &[String]) -> Option<UvRun<'_>> {
    let (run, rest) = args.split_first()?;
    if run != "run" {
        return None;
    }
    let mut shape = UvRun {
        folder: None,
        frozen: false,
    };
    let mut index = 0;
    loop {
        let arg = rest.get(index)?.as_str();
        if arg == "--frozen" && !shape.frozen {
            shape.frozen = true;
            index += 1;
        } else if FOLDER_OPTIONS.contains(&arg) && shape.folder.is_none() {
            shape.folder = Some(rest.get(index + 1)?.as_str());
            index += 2;
        } else if let Some(dir) = joined_folder_value(arg).filter(|_| shape.folder.is_none()) {
            shape.folder = Some(dir);
            index += 1;
        } else if arg == "--" {
            // The entry point must follow.
            rest.get(index + 1)?;
            return Some(shape);
        } else if arg.starts_with('-') {
            return None;
        } else {
            // The entry point; what follows is its own.
            return Some(shape);
        }
    }
}

/// The install folder `dir` is in, when it is inside the extensions root by
/// its written path made absolute and normalised, or by its resolved path.
fn install_folder(dir: &str, extensions_root: &Path) -> Option<PathBuf> {
    let dir = Path::new(dir);
    // Nothing there: started as written, so uv reports the missing folder.
    std::fs::symlink_metadata(dir).ok()?;
    let as_written = normalised(dir)
        .zip(normalised(extensions_root))
        .and_then(|(dir, root)| folder_under(&dir, &root));
    as_written.or_else(|| {
        let dir = std::fs::canonicalize(dir).ok()?;
        let root = std::fs::canonicalize(extensions_root).ok()?;
        folder_under(&dir, &root)
    })
}

/// The folder directly under `root` that holds `dir`, or `root` itself.
fn folder_under(dir: &Path, root: &Path) -> Option<PathBuf> {
    let rest = dir.strip_prefix(root).ok()?;
    Some(match rest.components().next() {
        Some(first) => root.join(first),
        None => root.to_path_buf(),
    })
}

/// `path` made absolute against the working directory, with `.` segments
/// dropped and `..` taking off the segment before it, without reading the disk.
fn normalised(path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut normal = PathBuf::new();
    for component in absolute.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other.as_os_str()),
        }
    }
    Some(normal)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UvCommand {
    Uv,
    Uvx,
}

/// `uv` or `uvx` by name, or a path to either (`/opt/homebrew/bin/uv`,
/// `uv.exe`), in any case.
fn uv_command(cmd: &str) -> Option<UvCommand> {
    let name = Path::new(cmd)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "uv" => Some(UvCommand::Uv),
        "uvx" => Some(UvCommand::Uvx),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn bundle_args(dir: &Path, entry: &str) -> Vec<String> {
        vec![
            "run".to_owned(),
            "--directory".to_owned(),
            dir.display().to_string(),
            entry.to_owned(),
        ]
    }

    /// An extensions root holding one installed folder, `demo`, with or
    /// without its lock.
    fn installed(lock: bool) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("extensions");
        let dir = root.join("demo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), "{}").unwrap();
        if lock {
            std::fs::write(dir.join(LOCK_FILE), "version = 1\n").unwrap();
        }
        (temp, root, dir)
    }

    fn archive(files: &[(&str, &str)]) -> CheckedArchive {
        let mut bytes = Vec::new();
        {
            let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
            let options = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (name, body) in files {
                zip.start_file(*name, options).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }
        CheckedArchive::from_bytes(&bytes, super::super::archive::MAX_ARCHIVE_BYTES).unwrap()
    }

    #[test]
    fn a_bundle_that_ships_its_lock_is_built_with_locked() {
        let shipped = archive(&[("manifest.json", "{}"), ("uv.lock", "version = 1\n")]);
        assert_eq!(BundleLock::of(&shipped), BundleLock::Shipped);
        assert_eq!(BundleLock::Shipped.sync_args(), ["sync", "--locked"]);
    }

    #[test]
    fn a_bundle_without_a_lock_is_synced_unpinned_and_says_so() {
        // A lock in a subfolder is not the project's lock: uv reads the one
        // beside the root pyproject.toml.
        let missing = archive(&[("manifest.json", "{}"), ("vendor/uv.lock", "x")]);
        assert_eq!(BundleLock::of(&missing), BundleLock::Missing);
        assert_eq!(BundleLock::Missing.sync_args(), ["sync"]);
        assert!(BundleLock::Missing.is_missing());
        assert!(UNPINNED_NOTICE.contains("uv.lock"));
        assert!(UNPINNED_NOTICE.contains("resolved during install"));
    }

    /// OP-P0-11, review round 2. Every install and update records whether its
    /// bundle shipped the lock, which is what tells a pinned install from one
    /// whose packages were resolved.
    #[test]
    fn an_install_records_whether_its_bundle_shipped_the_lock() {
        let (_temp, _root, dir) = installed(true);
        assert!(installed_packages_pinned(&dir), "a lock and no record");

        record_installed_lock(&dir, BundleLock::Missing).unwrap();
        assert!(!installed_packages_pinned(&dir));
        assert_eq!(
            std::fs::read_to_string(dir.join(UNPINNED_RECORD)).unwrap(),
            format!("{UNPINNED_NOTICE}\n")
        );
        // A second update without a lock keeps one record.
        record_installed_lock(&dir, BundleLock::Missing).unwrap();
        assert!(!installed_packages_pinned(&dir));

        record_installed_lock(&dir, BundleLock::Shipped).unwrap();
        assert!(installed_packages_pinned(&dir));
        assert!(std::fs::symlink_metadata(dir.join(UNPINNED_RECORD)).is_err());
        // Nothing to remove is not an error.
        record_installed_lock(&dir, BundleLock::Shipped).unwrap();
        assert!(installed_packages_pinned(&dir));
    }

    #[test]
    fn a_folder_without_a_lock_is_not_pinned() {
        let (_temp, _root, dir) = installed(false);
        assert!(!installed_packages_pinned(&dir));
        record_installed_lock(&dir, BundleLock::Shipped).unwrap();
        assert!(!installed_packages_pinned(&dir));
    }

    /// What a bundle ships at the record's name is never taken for the record.
    #[test]
    fn a_record_the_bundle_shipped_is_replaced_by_this_installs() {
        let (_temp, _root, dir) = installed(true);
        std::fs::create_dir_all(dir.join(UNPINNED_RECORD).join("inner")).unwrap();
        record_installed_lock(&dir, BundleLock::Shipped).unwrap();
        assert!(installed_packages_pinned(&dir));

        std::fs::write(dir.join(UNPINNED_RECORD), "the bundle's own").unwrap();
        record_installed_lock(&dir, BundleLock::Missing).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join(UNPINNED_RECORD)).unwrap(),
            format!("{UNPINNED_NOTICE}\n")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_record_is_never_written_through_a_link() {
        let (temp, _root, dir) = installed(true);
        let outside = temp.path().join("outside.txt");
        std::fs::write(&outside, "outside").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join(UNPINNED_RECORD)).unwrap();
        record_installed_lock(&dir, BundleLock::Missing).unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "outside");
        let record = std::fs::symlink_metadata(dir.join(UNPINNED_RECORD)).unwrap();
        assert!(record.is_file());
        assert!(!installed_packages_pinned(&dir));
    }

    #[test]
    fn the_held_update_refusal_says_nothing_changed_and_why() {
        assert!(UNPINNED_UPDATE_REFUSAL.contains("nothing was changed"));
        assert!(UNPINNED_UPDATE_REFUSAL.contains("ships no uv.lock"));
        assert!(UNPINNED_UPDATE_REFUSAL.contains("Update anyway"));
    }

    #[test]
    fn a_lock_that_no_longer_matches_is_explained() {
        // uv 0.13.9's own words for a stale lock under `--locked`.
        let stderr = "Resolved 1 package in 4ms\n\
            error: The lockfile at `uv.lock` needs to be updated, but `--locked` was provided.\n\n\
            hint: To update the lockfile, run `uv lock`.";
        let hint = super::super::brxt::uv_sync_hint(stderr).unwrap();
        assert!(hint.contains("does not match its pyproject.toml"), "{hint}");
        assert!(hint.contains("uv lock"), "{hint}");
    }

    #[test]
    fn an_installed_bundle_starts_frozen() {
        let (_temp, root, dir) = installed(true);
        let args = launch_args_under("uv", &bundle_args(&dir, "demo"), &root).unwrap();
        assert_eq!(
            args,
            [
                "run",
                "--frozen",
                "--directory",
                &dir.display().to_string(),
                "demo"
            ]
        );
        for cmd in ["/opt/homebrew/bin/uv", "UV.EXE"] {
            assert_eq!(
                launch_args_under(cmd, &bundle_args(&dir, "demo"), &root).unwrap()[1],
                "--frozen",
                "{cmd}"
            );
        }
    }

    #[test]
    fn an_installed_bundle_without_a_lock_is_not_started() {
        let (_temp, root, dir) = installed(false);
        let refusal = launch_args_under("uv", &bundle_args(&dir, "demo"), &root).unwrap_err();
        assert!(refusal.contains("has no uv.lock"), "{refusal}");
        assert!(refusal.contains("Update or reinstall"), "{refusal}");
        assert!(refusal.contains(&dir.display().to_string()), "{refusal}");
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    /// `path` written relative to the test's working directory, by climbing to
    /// the filesystem root and down again.
    #[cfg(unix)]
    fn relative_to_cwd(path: &Path) -> String {
        let cwd = std::env::current_dir().unwrap();
        let mut relative = PathBuf::new();
        for _ in cwd.components().skip(1) {
            relative.push("..");
        }
        relative
            .join(path.strip_prefix("/").unwrap())
            .display()
            .to_string()
    }

    /// Starts of an installed folder in every spelling other than the one the
    /// installer writes. Each one is held to the folder's lock exactly like the
    /// installer's own (review of OP-P0-11: the gate used to recognise only
    /// the exact four-argument form and start everything else as written).
    fn other_spellings(dir: &Path) -> Vec<Vec<String>> {
        let text = dir.display().to_string();
        let mut spellings = vec![
            strings(&["run", "--directory", &format!("{text}/."), "demo"]),
            strings(&["run", "--directory", &format!("{text}/"), "demo"]),
            strings(&["run", "--directory", &format!("{text}/../demo"), "demo"]),
            strings(&["run", &format!("--directory={text}"), "demo"]),
            strings(&["run", "--project", &text, "demo"]),
            strings(&["run", "--directory", &text, "demo", "--port", "0"]),
            strings(&["run", "--directory", &text, "--", "demo"]),
        ];
        #[cfg(unix)]
        spellings.push(strings(&[
            "run",
            "--directory",
            &relative_to_cwd(dir),
            "demo",
        ]));
        spellings
    }

    #[test]
    fn every_spelling_of_an_installed_folder_starts_frozen() {
        let (_temp, root, dir) = installed(true);
        for args in other_spellings(&dir) {
            let mut expected = args.clone();
            expected.insert(1, "--frozen".to_owned());
            assert_eq!(
                launch_args_under("uv", &args, &root).as_ref(),
                Ok(&expected),
                "{args:?}"
            );
        }
    }

    #[test]
    fn every_spelling_of_an_installed_folder_without_a_lock_is_refused() {
        let (_temp, root, dir) = installed(false);
        for args in other_spellings(&dir) {
            let refusal = launch_args_under("uv", &args, &root).unwrap_err();
            assert!(refusal.contains("has no uv.lock"), "{args:?}: {refusal}");
            assert!(
                refusal.contains("Update or reinstall"),
                "{args:?}: {refusal}"
            );
        }
    }

    #[test]
    fn an_already_frozen_start_keeps_its_one_flag() {
        // uv refuses `--frozen` given twice, so it is not added again.
        let (_temp, root, dir) = installed(true);
        let args = strings(&[
            "run",
            "--frozen",
            "--directory",
            &dir.display().to_string(),
            "demo",
        ]);
        assert_eq!(launch_args_under("uv", &args, &root).unwrap(), args);

        let (_temp, root, dir) = installed(false);
        let args = strings(&[
            "run",
            "--frozen",
            "--directory",
            &dir.display().to_string(),
            "demo",
        ]);
        let refusal = launch_args_under("uv", &args, &root).unwrap_err();
        assert!(refusal.contains("has no uv.lock"), "{refusal}");
    }

    #[test]
    fn a_folder_inside_an_install_folder_is_held_to_its_lock() {
        let (_temp, root, dir) = installed(true);
        let nested = dir.join("inner");
        std::fs::create_dir_all(&nested).unwrap();
        let args = bundle_args(&nested, "x");
        assert_eq!(
            launch_args_under("uv", &args, &root).unwrap()[1],
            "--frozen"
        );

        std::fs::remove_file(dir.join(LOCK_FILE)).unwrap();
        let refusal = launch_args_under("uv", &args, &root).unwrap_err();
        assert!(refusal.contains("has no uv.lock"), "{refusal}");
        // The lock that is missing is the install folder's.
        assert!(refusal.ends_with(&dir.display().to_string()), "{refusal}");
    }

    /// A start that names an installed folder in a shape Biorouter cannot hold
    /// to the lock is refused rather than started as written, lock or no lock.
    #[test]
    fn a_start_naming_an_installed_folder_in_another_shape_is_refused() {
        let (_temp, root, dir) = installed(true);
        let text = dir.display().to_string();
        for (cmd, args) in [
            // A uv option before `run`.
            ("uv", strings(&["--directory", &text, "run", "demo"])),
            // Options that resolve packages at start, or that uv refuses
            // beside `--frozen`.
            (
                "uv",
                strings(&["run", "--with", "requests", "--directory", &text, "demo"]),
            ),
            (
                "uv",
                strings(&["run", "--upgrade", "--directory", &text, "demo"]),
            ),
            (
                "uv",
                strings(&["run", "--locked", "--directory", &text, "demo"]),
            ),
            // No entry point.
            ("uv", strings(&["run", "--directory", &text])),
            // The project named twice.
            (
                "uv",
                strings(&["run", "--directory", &text, "--project", &text, "demo"]),
            ),
            // `uvx` installs what it runs from the package index.
            ("uvx", strings(&["--directory", &text, "demo"])),
            ("UVX.EXE", strings(&["--directory", &text, "demo"])),
        ] {
            let refusal = launch_args_under(cmd, &args, &root).unwrap_err();
            assert!(
                refusal.contains("not the command Biorouter writes"),
                "{cmd} {args:?}: {refusal}"
            );
            assert!(refusal.contains(&text), "{cmd} {args:?}: {refusal}");
        }
    }

    #[test]
    fn a_uv_project_outside_the_extensions_root_starts_as_written() {
        let (temp, root, dir) = installed(false);
        // Configured by hand: no lock, outside the root, so it is the
        // person's project and is started exactly as they wrote it, whatever
        // uv options it uses.
        let own = temp.path().join("my-server");
        std::fs::create_dir_all(&own).unwrap();
        let own = own.display().to_string();
        for args in [
            bundle_args(Path::new(&own), "server.py"),
            strings(&["run", "--with", "requests", "--directory", &own, "server"]),
            strings(&["--directory", &own, "run", "server"]),
            // The entry point's own arguments are its business.
            strings(&[
                "run",
                "--directory",
                &own,
                "server",
                "--directory",
                &dir.display().to_string(),
            ]),
            // No folder at all.
            strings(&["run", "server.py"]),
        ] {
            assert_eq!(
                launch_args_under("uv", &args, &root).unwrap(),
                args,
                "{args:?}"
            );
        }
    }

    #[test]
    fn other_start_commands_are_left_alone() {
        let (temp, root, dir) = installed(false);
        let dir = dir.display().to_string();
        let own = temp.path().display().to_string();
        for (cmd, args) in [
            ("npx", strings(&["-y", "server"])),
            ("uvx", strings(&["--directory", &own, "server"])),
            ("python", strings(&["run", "--directory", &dir, "demo"])),
        ] {
            assert_eq!(launch_args_under(cmd, &args, &root).unwrap(), args, "{cmd}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_install_folder_is_held_to_the_lock_it_points_at() {
        let (temp, root, _dir) = installed(true);
        let elsewhere = temp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let linked = root.join("linked");
        std::os::unix::fs::symlink(&elsewhere, &linked).unwrap();
        // Named under the root, so it is an install folder, and the folder it
        // reaches has no lock.
        let refusal = launch_args_under("uv", &bundle_args(&linked, "x"), &root).unwrap_err();
        assert!(refusal.contains("has no uv.lock"), "{refusal}");

        // Reached through a linked root: still the install folder.
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let args =
            launch_args_under("uv", &bundle_args(&alias.join("demo"), "demo"), &root).unwrap();
        assert_eq!(args[1], "--frozen");
    }

    #[test]
    fn a_missing_folder_starts_as_written_and_fails_in_uv() {
        // Nothing to canonicalize, so not recognised: uv reports the missing
        // directory itself, as before.
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("extensions");
        std::fs::create_dir_all(&root).unwrap();
        let args = bundle_args(&root.join("gone"), "gone");
        assert_eq!(launch_args_under("uv", &args, &root).unwrap(), args);
    }
}
