use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use biorouter_sandbox::bounded_fs::authorized_path;
use biorouter_sandbox::{AccessMode, BoundedFs, DispatchAuthority, RootGrant};

fn root() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn write(fs: &BoundedFs, path: impl AsRef<Path>, content: &[u8]) {
    fs.bind(path, AccessMode::Write)
        .unwrap()
        .atomic_write(content)
        .unwrap();
}

fn read(fs: &BoundedFs, path: impl AsRef<Path>) -> Vec<u8> {
    fs.bind(path, AccessMode::Read).unwrap().read().unwrap()
}

fn denied<T: std::fmt::Debug>(result: io::Result<T>) {
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn normal_create_read_list_rename_remove_and_limits() {
    let fixture = root();
    let fs = BoundedFs::open(fixture.path()).unwrap();
    write(&fs, "nested/file.txt", b"normal-content");
    assert_eq!(read(&fs, "nested/file.txt"), b"normal-content");
    assert_eq!(
        read(&fs, fixture.path().join("nested/file.txt")),
        b"normal-content"
    );
    let entries = fs.bind("nested", AccessMode::Read).unwrap().list().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "file.txt");
    assert!(!entries[0].is_dir);
    let read_only = fs.bind("nested/file.txt", AccessMode::Read).unwrap();
    denied(read_only.atomic_write(b"denied"));
    denied(read_only.remove_file());
    assert_eq!(read_only.read_limited(14).unwrap(), b"normal-content");
    assert_eq!(
        read_only.read_limited(13).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    let source = fs.bind("nested/file.txt", AccessMode::Write).unwrap();
    let readonly_target = fs.bind("destination.txt", AccessMode::Read).unwrap();
    denied(source.rename_to(&readonly_target));
    let destination = fs.bind("moved/file.txt", AccessMode::Write).unwrap();
    source.rename_to(&destination).unwrap();
    assert_eq!(destination.read().unwrap(), b"normal-content");
    destination.remove_file().unwrap();
    assert!(!destination.exists().unwrap());
}

#[test]
fn absolute_outside_and_parent_traversal_are_rejected() {
    let fixture = root();
    let outside = root();
    let fs = BoundedFs::open(fixture.path()).unwrap();
    denied(fs.bind(outside.path().join("private.txt"), AccessMode::Write));
    denied(fs.bind("../private.txt", AccessMode::Write));
    denied(fs.bind("nested/../../private.txt", AccessMode::Read));
}

#[test]
fn bounded_listing_stops_at_the_entry_limit() {
    let fixture = root();
    let filesystem = BoundedFs::open(fixture.path()).unwrap();
    for name in ["one", "two", "three"] {
        write(&filesystem, name, b"synthetic");
    }
    let directory = filesystem.bind(".", AccessMode::Read).unwrap();
    assert_eq!(directory.list_limited(3).unwrap().len(), 3);
    assert_eq!(
        directory.list_limited(2).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

#[cfg(unix)]
#[test]
fn link_discovery_inspects_only_a_retained_direct_child() {
    let fixture = root();
    let selected = fixture.path().join("selected");
    let retained = fixture.path().join("retained");
    std::fs::create_dir(&selected).unwrap();
    std::os::unix::fs::symlink("../outside", selected.join("link")).unwrap();
    let filesystem = BoundedFs::open(&selected).unwrap();
    std::fs::rename(&selected, retained).unwrap();
    std::fs::create_dir(&selected).unwrap();
    std::os::unix::fs::symlink("../substitute", selected.join("link")).unwrap();
    assert_eq!(
        filesystem.read_link_contents("link").unwrap(),
        Path::new("../outside")
    );
    for name in ["../link", "nested/link", "/link", "."] {
        denied(filesystem.read_link_contents(name));
    }
}

#[test]
fn recursive_aliases_keep_descendants_inside_their_granted_target_scope() {
    let fixture = root();
    let actual = fixture.path().join("actual-library");
    std::fs::create_dir(&actual).unwrap();
    let filesystem = Arc::new(BoundedFs::open(&actual).unwrap());
    write(&filesystem, "nested/source.rs", b"approved source");
    let alias = fixture.path().join("requested-library");
    let authority = DispatchAuthority::register_aliases(
        "session",
        "recursive",
        vec![RootGrant::new(filesystem.clone(), AccessMode::Read)],
        vec![(alias.clone(), actual.clone())],
    )
    .unwrap();
    assert_eq!(
        authorized_path(
            authority.token(),
            "session",
            "recursive",
            alias.join("nested/source.rs"),
            AccessMode::Read
        )
        .unwrap()
        .read()
        .unwrap(),
        b"approved source"
    );
    denied(authorized_path(
        authority.token(),
        "session",
        "recursive",
        fixture.path().join("requested-library-sibling/source.rs"),
        AccessMode::Read,
    ));
    denied(authorized_path(
        authority.token(),
        "session",
        "recursive",
        alias.join("nested/source.rs"),
        AccessMode::Write,
    ));
    let exact = DispatchAuthority::register_aliases(
        "session",
        "exact",
        vec![RootGrant::new(filesystem, AccessMode::Read)
            .with_targets(vec![actual.clone()])
            .unwrap()],
        vec![(alias.clone(), actual)],
    )
    .unwrap();
    assert!(authorized_path(exact.token(), "session", "exact", &alias, AccessMode::Read).is_ok());
    denied(authorized_path(
        exact.token(),
        "session",
        "exact",
        alias.join("nested/source.rs"),
        AccessMode::Read,
    ));
}

#[test]
fn exact_file_alias_cannot_gain_descendants_after_directory_substitution() {
    let fixture = root();
    let actual = fixture.path().join("allowed.rs");
    let alias = fixture.path().join("requested.rs");
    std::fs::write(&actual, b"approved source").unwrap();
    let filesystem = Arc::new(BoundedFs::open(fixture.path()).unwrap());
    let grant = RootGrant::new(filesystem, AccessMode::Read)
        .with_targets(vec![actual.clone()])
        .unwrap();
    let authority = DispatchAuthority::register_aliases(
        "session",
        "exact-file",
        vec![grant],
        vec![(alias.clone(), actual.clone())],
    )
    .unwrap();
    std::fs::remove_file(&actual).unwrap();
    std::fs::create_dir(&actual).unwrap();
    std::fs::write(actual.join("private.rs"), b"unapproved child").unwrap();
    let substituted = authorized_path(
        authority.token(),
        "session",
        "exact-file",
        &alias,
        AccessMode::Read,
    )
    .unwrap();
    denied(substituted.open_dir());
    denied(authorized_path(
        authority.token(),
        "session",
        "exact-file",
        alias.join("private.rs"),
        AccessMode::Read,
    ));
}

#[test]
fn registry_scopes_tokens_to_session_action_mode_and_exact_targets() {
    let fixture = root();
    let fs = Arc::new(BoundedFs::open(fixture.path()).unwrap());
    write(&fs, "allowed.txt", b"allowed");
    write(&fs, "other.txt", b"other");
    let read_grant = RootGrant::new(fs.clone(), AccessMode::Read);
    let write_grant = RootGrant::new(fs, AccessMode::Write)
        .with_targets(vec![PathBuf::from("allowed.txt")])
        .unwrap();
    let authority =
        DispatchAuthority::register("session-a", "action-a", vec![read_grant, write_grant])
            .unwrap();
    let bind = |token: &str, session: &str, action: &str, path: &str, mode| {
        authorized_path(token, session, action, path, mode)
    };
    denied(bind(
        "model-token",
        "session-a",
        "action-a",
        "allowed.txt",
        AccessMode::Read,
    ));
    denied(bind(
        authority.token(),
        "session-b",
        "action-a",
        "allowed.txt",
        AccessMode::Read,
    ));
    denied(bind(
        authority.token(),
        "session-a",
        "action-b",
        "allowed.txt",
        AccessMode::Read,
    ));
    denied(bind(
        authority.token(),
        "session-a",
        "action-a",
        "other.txt",
        AccessMode::Write,
    ));
    let writable = bind(
        authority.token(),
        "session-a",
        "action-a",
        "allowed.txt",
        AccessMode::Write,
    )
    .unwrap();
    writable.atomic_write(b"updated").unwrap();
    assert_eq!(writable.read().unwrap(), b"updated");
    drop(authority);
    denied(writable.read());
}

#[test]
fn revocation_reaches_retained_paths_derived_directories_and_policy_reads() {
    let fixture = root();
    fs::create_dir(fixture.path().join("sub")).unwrap();
    fs::write(fixture.path().join("sub/file"), "before").unwrap();
    fs::write(fixture.path().join(".biorouterignore"), "*.secret").unwrap();
    let fs = Arc::new(BoundedFs::open(fixture.path()).unwrap());
    let grant = RootGrant::new(fs, AccessMode::Read);
    let authority = DispatchAuthority::register("session", "action", vec![grant.clone()]).unwrap();
    let bound = authorized_path(
        authority.token(),
        "session",
        "action",
        "sub",
        AccessMode::Read,
    )
    .unwrap();
    assert_eq!(bound.read_root_policy().unwrap(), b"*.secret");
    let sub = bound.open_dir().unwrap();
    denied(sub.bind("new", AccessMode::Write));
    let file = sub.bind("file", AccessMode::Read).unwrap();
    assert_eq!(file.read().unwrap(), b"before");
    grant.revoke();
    denied(bound.list());
    denied(bound.read_root_policy());
    denied(file.read());
    denied(sub.bind("file", AccessMode::Read));
}

#[test]
fn empty_exact_target_list_does_not_grant_the_folder() {
    let fixture = root();
    let fs = Arc::new(BoundedFs::open(fixture.path()).unwrap());
    let grant = RootGrant::new(fs, AccessMode::Write)
        .with_targets(vec![])
        .unwrap();
    let authority = DispatchAuthority::register("session", "action", vec![grant]).unwrap();
    denied(authorized_path(
        authority.token(),
        "session",
        "action",
        "new",
        AccessMode::Write,
    ));
}

#[test]
fn exact_directory_target_cannot_become_a_descendant_grant() {
    let fixture = root();
    fs::create_dir(fixture.path().join("context")).unwrap();
    fs::write(fixture.path().join("context/child"), "child").unwrap();
    let fs = Arc::new(BoundedFs::open(fixture.path()).unwrap());
    let grant = RootGrant::new(fs, AccessMode::Read)
        .with_targets(vec![PathBuf::from("context")])
        .unwrap();
    let authority = DispatchAuthority::register("session", "action", vec![grant]).unwrap();
    let bound = authorized_path(
        authority.token(),
        "session",
        "action",
        "context",
        AccessMode::Read,
    )
    .unwrap();
    assert!(bound.is_dir().unwrap());
    assert_eq!(bound.list().unwrap().len(), 1);
    denied(bound.open_dir());
    denied(authorized_path(
        authority.token(),
        "session",
        "action",
        "context/child",
        AccessMode::Read,
    ));
}

#[test]
fn dispatch_aliases_preserve_approved_actual_target_scope_and_lifetime() {
    let workspace = root();
    let external = root();
    fs::write(external.path().join("approved"), "approved").unwrap();
    fs::write(external.path().join("other"), "other").unwrap();
    let actual = external.path().join("approved");
    let alias = workspace.path().join("external-link/approved");
    let grant = RootGrant::new(
        Arc::new(BoundedFs::open(external.path()).unwrap()),
        AccessMode::Read,
    )
    .with_targets(vec![actual.clone()])
    .unwrap();
    let authority = DispatchAuthority::register_aliases(
        "session",
        "action",
        vec![grant],
        vec![(alias.clone(), actual.clone())],
    )
    .unwrap();
    let bound = authorized_path(
        authority.token(),
        "session",
        "action",
        &alias,
        AccessMode::Read,
    )
    .unwrap();
    assert_eq!(bound.read().unwrap(), b"approved");
    assert_eq!(bound.absolute_path(), actual.canonicalize().unwrap());
    denied(authorized_path(
        authority.token(),
        "session",
        "action",
        &alias,
        AccessMode::Write,
    ));
    denied(authorized_path(
        authority.token(),
        "session",
        "action",
        workspace.path().join("external-link/other"),
        AccessMode::Read,
    ));
    let token = authority.token().to_owned();
    drop(authority);
    denied(bound.read());
    denied(authorized_path(
        &token,
        "session",
        "action",
        &alias,
        AccessMode::Read,
    ));
}

#[test]
fn actual_parent_history_keys_unify_different_approved_root_scopes() {
    let fixture = root();
    fs::create_dir(fixture.path().join("child")).unwrap();
    fs::write(fixture.path().join("child/file"), "existing").unwrap();
    let ancestor = BoundedFs::open(fixture.path()).unwrap();
    let child = ancestor.subdirectory("child").unwrap();
    assert_eq!(
        ancestor
            .bind("child/file", AccessMode::Read)
            .unwrap()
            .try_history_key()
            .unwrap(),
        child
            .bind("file", AccessMode::Read)
            .unwrap()
            .try_history_key()
            .unwrap()
    );
    let new = ancestor.bind("new-parent/file", AccessMode::Write).unwrap();
    assert_eq!(
        new.try_history_key().unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    new.atomic_write(b"new").unwrap();
    let new_parent = ancestor.subdirectory("new-parent").unwrap();
    assert_eq!(
        new.try_history_key().unwrap(),
        new_parent
            .bind("file", AccessMode::Read)
            .unwrap()
            .try_history_key()
            .unwrap()
    );
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;

    fn assert_owner_private(path: &Path) {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_FILE_OBJECT};
        use windows_sys::Win32::Security::{
            EqualSid, GetAce, GetTokenInformation, TokenUser, ACCESS_ALLOWED_ACE, ACL,
            DACL_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token = std::ptr::null_mut();
        assert_ne!(
            unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) },
            0
        );
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        let mut size = 0;
        unsafe {
            GetTokenInformation(
                token.as_raw_handle(),
                TokenUser,
                std::ptr::null_mut(),
                0,
                &mut size,
            );
        }
        assert!(size as usize >= std::mem::size_of::<TOKEN_USER>());
        let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
        assert_ne!(
            unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    TokenUser,
                    buffer.as_mut_ptr().cast(),
                    size,
                    &mut size,
                )
            },
            0
        );
        let user = unsafe { (*(buffer.as_ptr().cast::<TOKEN_USER>())).User.Sid };
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(0x0200_0000)
            .open(path)
            .unwrap();
        let mut acl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = std::ptr::null_mut();
        assert_eq!(
            unsafe {
                GetSecurityInfo(
                    file.as_raw_handle(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut acl,
                    std::ptr::null_mut(),
                    &mut descriptor,
                )
            },
            0
        );
        assert!(!acl.is_null());
        assert_eq!(unsafe { (*acl).AceCount }, 1);
        let mut entry = std::ptr::null_mut();
        assert_ne!(unsafe { GetAce(acl, 0, &mut entry) }, 0);
        let entry = unsafe { &*entry.cast::<ACCESS_ALLOWED_ACE>() };
        assert_ne!(
            unsafe { EqualSid((&entry.SidStart as *const u32).cast_mut().cast(), user) },
            0
        );
        unsafe {
            LocalFree(descriptor);
        }
    }

    #[test]
    fn private_windows_history_can_create_read_list_and_repair_owned_storage() {
        let fixture = root();
        fs::create_dir(fixture.path().join("history")).unwrap();
        fs::write(fixture.path().join("history/old.json"), "synthetic-old").unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        let history = fs.create_private_subdirectory("history").unwrap();
        history.protect_owner_private().unwrap();
        history
            .bind("old.json", AccessMode::Write)
            .unwrap()
            .protect_owner_private()
            .unwrap();
        history
            .bind("new.json", AccessMode::Write)
            .unwrap()
            .atomic_write_private(b"synthetic-new")
            .unwrap();
        assert_eq!(read(&history, "old.json"), b"synthetic-old");
        assert_eq!(read(&history, "new.json"), b"synthetic-new");
        assert_eq!(
            history
                .bind(".", AccessMode::Read)
                .unwrap()
                .list()
                .unwrap()
                .len(),
            2
        );
        assert_owner_private(&fixture.path().join("history"));
        assert_owner_private(&fixture.path().join("history/old.json"));
        assert_owner_private(&fixture.path().join("history/new.json"));
    }

    #[test]
    fn ambiguous_windows_names_are_rejected() {
        let fixture = root();
        fs::write(fixture.path().join("credentials.secret"), "private").unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        for alias in [
            "credentials.secret::$DATA",
            "credentials.secret.",
            "credentials.secret ",
        ] {
            denied(fs.bind(alias, AccessMode::Read));
            denied(fs.bind(alias, AccessMode::Write));
        }
    }

    #[test]
    fn short_and_case_aliases_return_the_actual_long_policy_name() {
        let fixture = root();
        let original = fixture.path().join("CredentialsLongName.secret");
        fs::write(&original, "private").unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        let folded = fs
            .bind("credentialslongname.secret", AccessMode::Read)
            .unwrap();
        assert_eq!(
            folded.relative_path(),
            Path::new("CredentialsLongName.secret")
        );
        let wide: Vec<u16> = original.as_os_str().encode_wide().chain(Some(0)).collect();
        let required = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
        assert_ne!(
            required,
            0,
            "GetShortPathNameW failed: {}",
            io::Error::last_os_error()
        );
        let mut buffer = vec![0_u16; required as usize];
        let written = unsafe { GetShortPathNameW(wide.as_ptr(), buffer.as_mut_ptr(), required) };
        assert_ne!(
            written,
            0,
            "GetShortPathNameW failed: {}",
            io::Error::last_os_error()
        );
        let short = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..written as usize]));
        let bound = fs
            .bind(short.file_name().unwrap(), AccessMode::Read)
            .unwrap();
        assert_eq!(
            bound.relative_path(),
            Path::new("CredentialsLongName.secret")
        );
        assert_eq!(bound.read().unwrap(), b"private");
        if short == original {
            eprintln!(
                "8.3 aliases disabled on this filesystem; long-name and case-alias checks passed"
            );
        }
    }

    #[test]
    fn idle_windows_root_moves_preserve_authority_without_granting_the_replacement() {
        let fixture = root();
        let selected = fixture.path().join("workspace");
        let moved = fixture.path().join("moved");
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("file"), "approved").unwrap();
        let fs = BoundedFs::open(&selected).unwrap();
        fs::rename(&selected, &moved).unwrap();
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("file"), "outside-substitute").unwrap();
        fs::write(selected.join("replacement-only"), "outside-marker").unwrap();
        assert_eq!(read(&fs, "file"), b"approved");
        let listing = fs.bind(".", AccessMode::Read).unwrap().list().unwrap();
        assert_eq!(listing.len(), 1);
        assert_eq!(listing[0].name, "file");
        write(&fs, "file", b"edited");
        assert_eq!(read(&fs, "file"), b"edited");
        assert_eq!(std::fs::read(moved.join("file")).unwrap(), b"edited");
        assert_eq!(
            std::fs::read(selected.join("file")).unwrap(),
            b"outside-substitute"
        );
    }

    #[test]
    fn captured_windows_parents_and_created_parent_cache_survive_direct_idle_moves() {
        let fixture = root();
        fs::create_dir(fixture.path().join("parent")).unwrap();
        fs::write(fixture.path().join("parent/existing.txt"), "approved").unwrap();
        let filesystem = BoundedFs::open(fixture.path()).unwrap();
        let existing = filesystem
            .bind("parent/existing.txt", AccessMode::Write)
            .unwrap();
        let created = filesystem
            .bind("parent/new/nested/file.txt", AccessMode::Write)
            .unwrap();
        let destination = filesystem
            .bind("parent/renamed.txt", AccessMode::Write)
            .unwrap();
        fs::rename(
            fixture.path().join("parent"),
            fixture.path().join("original-parent"),
        )
        .unwrap();
        fs::create_dir_all(fixture.path().join("parent/new/nested")).unwrap();
        fs::write(
            fixture.path().join("parent/existing.txt"),
            "outside-original-label",
        )
        .unwrap();
        fs::write(
            fixture.path().join("parent/new/nested/file.txt"),
            "outside-cache-label",
        )
        .unwrap();
        created.atomic_write(b"first").unwrap();
        let history_key = created.try_history_key().unwrap();
        let cached_parent = fixture.path().join("original-parent/new/nested");
        let moved_cached_parent = fixture.path().join("original-parent/new/original-nested");
        fs::rename(&cached_parent, &moved_cached_parent).unwrap();
        fs::create_dir(&cached_parent).unwrap();
        fs::write(
            cached_parent.join("file.txt"),
            "outside-cached-parent-label",
        )
        .unwrap();
        existing.atomic_write(b"approved-edit").unwrap();
        created.atomic_write(b"second").unwrap();
        existing.rename_to(&destination).unwrap();
        assert_eq!(destination.read().unwrap(), b"approved-edit");
        assert_eq!(created.read().unwrap(), b"second");
        assert_eq!(created.try_history_key().unwrap(), history_key);
        assert_eq!(
            fs::read(moved_cached_parent.join("file.txt")).unwrap(),
            b"second"
        );
        assert_eq!(
            fs::read(cached_parent.join("file.txt")).unwrap(),
            b"outside-cached-parent-label"
        );
        destination.remove_file().unwrap();
        assert_eq!(
            fs::read(fixture.path().join("parent/existing.txt")).unwrap(),
            b"outside-original-label"
        );
        assert_eq!(
            fs::read(fixture.path().join("parent/new/nested/file.txt")).unwrap(),
            b"outside-cache-label"
        );
        assert!(!fixture.path().join("parent/renamed.txt").exists());
    }

    #[test]
    fn exact_windows_dispatch_alias_keeps_its_original_folder_after_idle_move() {
        let fixture = root();
        let selected = fixture.path().join("workspace");
        let moved = fixture.path().join("original");
        let alias = fixture.path().join("requested-file.txt");
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("file.txt"), "approved").unwrap();
        let filesystem = Arc::new(BoundedFs::open(&selected).unwrap());
        let grant = RootGrant::new(filesystem.clone(), AccessMode::Write)
            .with_targets(vec![selected.join("file.txt")])
            .unwrap();
        let authority = DispatchAuthority::register_aliases(
            "chat",
            "edit",
            vec![grant],
            vec![(alias.clone(), selected.join("file.txt"))],
        )
        .unwrap();
        fs::rename(&selected, &moved).unwrap();
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("file.txt"), "outside-substitute").unwrap();
        let file =
            authorized_path(authority.token(), "chat", "edit", &alias, AccessMode::Write).unwrap();
        file.atomic_write(b"approved-edit").unwrap();
        assert_eq!(fs::read(moved.join("file.txt")).unwrap(), b"approved-edit");
        assert_eq!(
            fs::read(selected.join("file.txt")).unwrap(),
            b"outside-substitute"
        );
        denied(authorized_path(
            authority.token(),
            "chat",
            "edit",
            selected.join("other.txt"),
            AccessMode::Write,
        ));
        drop(authority);
        denied(file.read());
    }

    #[test]
    fn deleted_windows_root_does_not_reopen_a_reused_pathname() {
        let fixture = root();
        let selected = fixture.path().join("workspace");
        fs::create_dir(&selected).unwrap();
        let filesystem = BoundedFs::open(&selected).unwrap();
        let listing = filesystem.bind(".", AccessMode::Read).unwrap();
        let file = filesystem.bind("result.txt", AccessMode::Write).unwrap();
        fs::remove_dir(&selected).unwrap();
        let reused = match fs::create_dir(&selected) {
            Ok(()) => {
                fs::write(selected.join("result.txt"), "outside-substitute").unwrap();
                true
            }
            Err(error) => {
                eprintln!(
                    "Windows retained the deleted directory name until handle release: {error}"
                );
                false
            }
        };
        assert!(listing.list().is_err());
        assert!(file.read().is_err());
        assert!(file.atomic_write(b"must-not-publish").is_err());
        if reused {
            assert_eq!(
                fs::read(selected.join("result.txt")).unwrap(),
                b"outside-substitute"
            );
        }
    }

    /// Make `link` a directory junction to `target`, which needs no
    /// administrator rights, unlike a symbolic link.
    fn junction(link: &Path, target: &Path) {
        let output = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// J-P02, the Windows half of the Unix test below: a junction planted at
    /// an anchored cache's own name, or at a private subdirectory inside it,
    /// is refused rather than followed, so no write lands where it points.
    #[test]
    fn an_anchored_root_refuses_a_junction_at_its_last_component() {
        let fixture = root();
        let base = fixture.path();
        let outside = base.join("outside");
        let real = base.join("real").join("cache");
        fs::create_dir(&outside).unwrap();
        fs::create_dir_all(&real).unwrap();
        junction(&base.join("linked-cache"), &outside);

        assert!(BoundedFs::open_anchored(base.join("linked-cache")).is_err());

        let cache = BoundedFs::open_anchored(&real).unwrap();
        write(&cache, "kept.bin", b"synthetic");
        assert_eq!(fs::read(real.join("kept.bin")).unwrap(), b"synthetic");

        junction(&real.join("pdf_images"), &outside);
        assert!(cache.create_private_subdirectory("pdf_images").is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use biorouter_sandbox::{DockerSandbox, LocalProcessSandbox, SandboxClient, SandboxSpec};
    use std::os::unix::fs::{symlink, PermissionsExt};

    #[test]
    fn private_history_repairs_owned_storage_and_new_publication_is_owner_only() {
        let fixture = root();
        fs::set_permissions(fixture.path(), fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir(fixture.path().join("history")).unwrap();
        fs::set_permissions(
            fixture.path().join("history"),
            fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        fs::write(fixture.path().join("history/old.json"), "synthetic-old").unwrap();
        fs::set_permissions(
            fixture.path().join("history/old.json"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        let history = fs.create_private_subdirectory("history").unwrap();
        history
            .bind("old.json", AccessMode::Write)
            .unwrap()
            .protect_owner_private()
            .unwrap();
        history
            .bind("nested/new.json", AccessMode::Write)
            .unwrap()
            .atomic_write_private(b"synthetic-new")
            .unwrap();
        for (path, mode) in [
            ("history", 0o700),
            ("history/old.json", 0o600),
            ("history/nested", 0o700),
            ("history/nested/new.json", 0o600),
        ] {
            assert_eq!(
                fs::metadata(fixture.path().join(path))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                mode,
                "{path}"
            );
        }
        assert_eq!(
            fs::metadata(fixture.path()).unwrap().permissions().mode() & 0o777,
            0o755,
            "unrelated ancestor permissions must stay intact"
        );
        assert_eq!(read(&history, "old.json"), b"synthetic-old");
        assert_eq!(read(&history, "nested/new.json"), b"synthetic-new");
    }

    #[test]
    fn private_storage_never_chmods_a_substituted_link_target() {
        let fixture = root();
        let outside = root();
        fs::write(fixture.path().join("file"), "approved").unwrap();
        fs::write(outside.path().join("canary"), "outside").unwrap();
        fs::set_permissions(
            outside.path().join("canary"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        let bound = fs.bind("file", AccessMode::Write).unwrap();
        fs::remove_file(fixture.path().join("file")).unwrap();
        symlink(outside.path().join("canary"), fixture.path().join("file")).unwrap();
        symlink(outside.path(), fixture.path().join("history")).unwrap();
        assert!(bound.protect_owner_private().is_err());
        assert!(bound.atomic_write_private(b"denied").is_err());
        assert!(fs.create_private_subdirectory("history").is_err());
        assert_eq!(
            fs::metadata(outside.path().join("canary"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );
        assert_eq!(fs::read(outside.path().join("canary")).unwrap(), b"outside");
    }

    #[test]
    fn private_storage_refuses_metadata_changes_to_hardlinked_outside_alias() {
        let fixture = root();
        let outside = root();
        let canary = outside.path().join("canary");
        fs::write(&canary, "outside").unwrap();
        fs::set_permissions(&canary, fs::Permissions::from_mode(0o644)).unwrap();
        fs::hard_link(&canary, fixture.path().join("history.json")).unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        let bound = fs.bind("history.json", AccessMode::Write).unwrap();
        denied(bound.protect_owner_private());
        denied(bound.atomic_write_private(b"denied"));
        assert_eq!(
            fs::metadata(&canary).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(fs::read(canary).unwrap(), b"outside");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn normal_replacement_preserves_acl_and_private_replacement_removes_it() {
        use std::process::Command;
        let fixture = root();
        let path = fixture.path().join("history.json");
        fs::write(&path, "synthetic-old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(Command::new("/bin/chmod")
            .args(["+a", "everyone allow read"])
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let acl = || {
            String::from_utf8(
                Command::new("/bin/ls")
                    .arg("-le")
                    .arg(&path)
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
        };
        assert!(acl().contains("everyone allow read"));
        let fs = BoundedFs::open(fixture.path()).unwrap();
        let bound = fs.bind("history.json", AccessMode::Write).unwrap();
        bound.atomic_write(b"normal-update").unwrap();
        assert!(acl().contains("everyone allow read"));
        bound.atomic_write_private(b"private-update").unwrap();
        assert!(!acl().contains("everyone"));
        assert_eq!(read(&fs, "history.json"), b"private-update");
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(Command::new("/bin/chmod")
            .args(["+a", "everyone allow read,file_inherit,directory_inherit"])
            .arg(fixture.path())
            .status()
            .unwrap()
            .success());
        write(&fs, "normal-new", b"normal-inherited");
        fs.bind("private-new", AccessMode::Write)
            .unwrap()
            .atomic_write_private(b"private-new")
            .unwrap();
        let inherited = Command::new("/bin/ls")
            .arg("-le")
            .arg(fixture.path().join("normal-new"))
            .output()
            .unwrap();
        assert!(String::from_utf8(inherited.stdout)
            .unwrap()
            .contains("everyone"));
        let private = Command::new("/bin/ls")
            .arg("-le")
            .arg(fixture.path().join("private-new"))
            .output()
            .unwrap();
        assert!(!String::from_utf8(private.stdout)
            .unwrap()
            .contains("everyone"));
        assert!(fs
            .bind(".", AccessMode::Read)
            .unwrap()
            .list()
            .unwrap()
            .iter()
            .all(|entry| !entry
                .name
                .to_string_lossy()
                .starts_with(".biorouter-write-")));
    }

    #[test]
    fn contained_links_work_without_authorizing_external_or_dangling_links() {
        let fixture = root();
        let outside = root();
        fs::create_dir(fixture.path().join("real")).unwrap();
        fs::write(fixture.path().join("real/file"), "inside").unwrap();
        fs::write(outside.path().join("canary"), "outside").unwrap();
        symlink("real", fixture.path().join("relative")).unwrap();
        symlink(
            fixture.path().join("real/file"),
            fixture.path().join("absolute"),
        )
        .unwrap();
        symlink(outside.path(), fixture.path().join("escape")).unwrap();
        symlink("missing", fixture.path().join("dangling")).unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        assert_eq!(read(&fs, "relative/file"), b"inside");
        assert_eq!(read(&fs, "absolute"), b"inside");
        write(&fs, "relative/new", b"new");
        assert_eq!(read(&fs, "real/new"), b"new");
        assert_eq!(
            fs.bind("relative/file", AccessMode::Read)
                .unwrap()
                .relative_path(),
            Path::new("real/file")
        );
        denied(fs.bind("escape/canary", AccessMode::Read));
        denied(fs.bind("escape/new", AccessMode::Write));
        denied(fs.bind("dangling", AccessMode::Write));
        assert!(!fixture.path().join("missing").exists());
        assert_eq!(fs::read(outside.path().join("canary")).unwrap(), b"outside");
    }

    #[test]
    fn bound_parent_survives_substitution_without_touching_outside_canary() {
        let fixture = root();
        let outside = root();
        fs::create_dir(fixture.path().join("parent")).unwrap();
        fs::write(fixture.path().join("parent/file"), "approved").unwrap();
        fs::write(outside.path().join("file"), "outside-canary").unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        let bound = fs.bind("parent/file", AccessMode::Write).unwrap();
        fs::rename(
            fixture.path().join("parent"),
            fixture.path().join("original-parent"),
        )
        .unwrap();
        symlink(outside.path(), fixture.path().join("parent")).unwrap();
        assert_eq!(bound.read().unwrap(), b"approved");
        bound.atomic_write(b"edited").unwrap();
        assert_eq!(
            fs::read(fixture.path().join("original-parent/file")).unwrap(),
            b"edited"
        );
        assert_eq!(
            fs::read(outside.path().join("file")).unwrap(),
            b"outside-canary"
        );
        denied(fs.bind("parent/file", AccessMode::Write));
    }

    #[test]
    fn newly_created_parent_stays_bound_for_history_and_later_io_after_replacement() {
        for private in [false, true] {
            let fixture = root();
            let fs = BoundedFs::open(fixture.path()).unwrap();
            let bound = fs.bind("new-parent/file", AccessMode::Write).unwrap();
            if private {
                bound.atomic_write_private(b"approved").unwrap();
            } else {
                bound.atomic_write(b"approved").unwrap();
            }
            fs::rename(
                fixture.path().join("new-parent"),
                fixture.path().join("original-parent"),
            )
            .unwrap();
            fs::create_dir(fixture.path().join("new-parent")).unwrap();
            fs::write(fixture.path().join("new-parent/file"), "replacement-canary").unwrap();
            let original = fs.bind("original-parent/file", AccessMode::Read).unwrap();
            let replacement = fs.bind("new-parent/file", AccessMode::Read).unwrap();
            assert_eq!(
                bound.try_history_key().unwrap(),
                original.try_history_key().unwrap()
            );
            assert_ne!(
                bound.try_history_key().unwrap(),
                replacement.try_history_key().unwrap()
            );
            assert_eq!(bound.read().unwrap(), b"approved");
            bound.atomic_write(b"approved-update").unwrap();
            assert_eq!(replacement.read().unwrap(), b"replacement-canary");
            assert_eq!(original.read().unwrap(), b"approved-update");
        }
    }

    #[test]
    fn root_identity_and_policy_remain_bound_after_root_name_replacement() {
        let container = root();
        let selected = container.path().join("workspace");
        let moved = container.path().join("original");
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("file"), "approved").unwrap();
        fs::write(selected.join(".biorouterignore"), "*.private").unwrap();
        let original = BoundedFs::open(&selected).unwrap();
        let bound = original.bind("file", AccessMode::Write).unwrap();
        let original_key = bound.history_key();
        fs::rename(&selected, &moved).unwrap();
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("file"), "replacement").unwrap();
        fs::write(selected.join(".biorouterignore"), "").unwrap();
        assert_eq!(read(&original, selected.join("file")), b"approved");
        assert_eq!(bound.read_root_policy().unwrap(), b"*.private");
        write(&original, "file", b"edited-original");
        let replacement = BoundedFs::open(&selected).unwrap();
        assert_eq!(read(&replacement, "file"), b"replacement");
        assert_ne!(
            bound.history_key(),
            replacement
                .bind("file", AccessMode::Read)
                .unwrap()
                .history_key()
        );
        let reopened_original = BoundedFs::open(&moved).unwrap();
        assert_eq!(
            original_key,
            reopened_original
                .bind("file", AccessMode::Read)
                .unwrap()
                .history_key()
        );
    }

    #[test]
    fn substitutions_at_final_leaf_and_missing_parent_cannot_follow_links() {
        let fixture = root();
        let outside = root();
        fs::write(fixture.path().join("file"), "approved").unwrap();
        fs::write(outside.path().join("file"), "outside-canary").unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        let bound = fs.bind("file", AccessMode::Write).unwrap();
        fs::remove_file(fixture.path().join("file")).unwrap();
        symlink(outside.path().join("file"), fixture.path().join("file")).unwrap();
        assert!(bound.read().is_err());
        assert!(bound.atomic_write(b"denied").is_err());
        let missing = fs.bind("new-parent/file", AccessMode::Write).unwrap();
        symlink(outside.path(), fixture.path().join("new-parent")).unwrap();
        assert!(missing.atomic_write(b"denied").is_err());
        assert_eq!(
            fs::read(outside.path().join("file")).unwrap(),
            b"outside-canary"
        );
    }

    #[test]
    fn exact_target_grant_does_not_follow_a_retargeted_internal_alias() {
        let fixture = root();
        fs::write(fixture.path().join("allowed"), "allowed").unwrap();
        fs::write(fixture.path().join("other"), "other").unwrap();
        symlink("allowed", fixture.path().join("alias")).unwrap();
        let fs = Arc::new(BoundedFs::open(fixture.path()).unwrap());
        let grant = RootGrant::new(fs, AccessMode::Write)
            .with_targets(vec![PathBuf::from("alias")])
            .unwrap();
        let authority = DispatchAuthority::register("session", "action", vec![grant]).unwrap();
        fs::remove_file(fixture.path().join("alias")).unwrap();
        symlink("other", fixture.path().join("alias")).unwrap();
        denied(authorized_path(
            authority.token(),
            "session",
            "action",
            "alias",
            AccessMode::Write,
        ));
        assert_eq!(fs::read(fixture.path().join("other")).unwrap(), b"other");
    }

    #[test]
    fn atomic_replace_detaches_hardlinks_and_preserves_access_mode() {
        let fixture = root();
        let outside = root();
        fs::write(outside.path().join("canary"), "original").unwrap();
        fs::hard_link(outside.path().join("canary"), fixture.path().join("alias")).unwrap();
        fs::set_permissions(
            fixture.path().join("alias"),
            fs::Permissions::from_mode(0o640),
        )
        .unwrap();
        let fs = BoundedFs::open(fixture.path()).unwrap();
        write(&fs, "alias", b"changed");
        assert_eq!(read(&fs, "alias"), b"changed");
        assert_eq!(
            fs::read(outside.path().join("canary")).unwrap(),
            b"original"
        );
        assert_eq!(
            fs::metadata(fixture.path().join("alias"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o640
        );
    }

    #[test]
    fn fifo_read_is_refused_without_waiting_for_a_writer() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let fixture = root();
        let fifo = CString::new(fixture.path().join("fifo").as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let fs = BoundedFs::open(fixture.path()).unwrap();
        denied(fs.bind("fifo", AccessMode::Read).unwrap().read());
    }

    #[tokio::test]
    async fn local_and_docker_host_file_apis_hold_the_original_workspace() {
        let container = root();
        let selected = container.path().join("workspace");
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("file"), "approved").unwrap();
        let local = LocalProcessSandbox::new(SandboxSpec::new(&selected));
        let docker = DockerSandbox::new(SandboxSpec::new(&selected));
        fs::rename(&selected, container.path().join("original")).unwrap();
        fs::create_dir(&selected).unwrap();
        fs::write(selected.join("file"), "replacement-canary").unwrap();
        for sandbox in [&local as &dyn SandboxClient, &docker as &dyn SandboxClient] {
            assert_eq!(sandbox.read("file").await.unwrap(), b"approved");
            sandbox.write("new", b"created").await.unwrap();
            assert!(sandbox.list(".").await.unwrap().contains(&"new".to_owned()));
        }
        assert_eq!(
            fs::read(selected.join("file")).unwrap(),
            b"replacement-canary"
        );
        assert!(!selected.join("new").exists());
    }

    /// J-P02: a cache Biorouter owns is opened as an anchored root. Links
    /// above its last component resolve, as `open` resolves them, but a link
    /// planted at the cache's own name, or at a private subdirectory inside
    /// it, is refused rather than followed, so no write lands outside.
    #[test]
    fn an_anchored_root_refuses_a_link_at_its_last_component_and_follows_links_above_it() {
        let fixture = root();
        let base = fixture.path().canonicalize().unwrap();
        let outside = base.join("outside");
        fs::create_dir_all(base.join("real/cache")).unwrap();
        fs::create_dir(&outside).unwrap();
        symlink(&outside, base.join("linked-cache")).unwrap();
        symlink(base.join("real"), base.join("alias")).unwrap();

        assert!(BoundedFs::open_anchored(base.join("linked-cache")).is_err());
        assert_eq!(
            BoundedFs::open(base.join("linked-cache")).unwrap().root(),
            outside,
            "open still follows the link, which is why the cache needs its own anchor"
        );

        let cache = BoundedFs::open_anchored(base.join("alias/cache")).unwrap();
        assert_eq!(cache.root(), base.join("real/cache"));
        write(&cache, "kept.bin", b"synthetic");
        assert_eq!(
            fs::read(base.join("real/cache/kept.bin")).unwrap(),
            b"synthetic"
        );

        symlink(&outside, base.join("real/cache/pdf_images")).unwrap();
        assert!(cache.create_private_subdirectory("pdf_images").is_err());
        assert!(BoundedFs::open_anchored(base.join("real/..")).is_err());
        assert!(BoundedFs::open_anchored(base.join("missing")).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }
}
