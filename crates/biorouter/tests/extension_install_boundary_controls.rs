#![cfg(unix)]

biorouter::keep_this_test_binary_off_the_os_credential_store!();

use std::fs;
use std::io::Write;
use std::path::Path;

use biorouter::extension_install::brxt::{BrxtBundle, BrxtFile};

fn bundle(root: &Path) -> BrxtBundle {
    BrxtBundle::open(&write_bundle(root, None)).unwrap()
}

fn write_bundle(root: &Path, floor: Option<serde_json::Value>) -> std::path::PathBuf {
    let path = root.join("boundary.brxt");
    let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let options = zip::write::FileOptions::default();
    let mut manifest = serde_json::json!({
        "name": "boundary-controls",
        "display_name": "Boundary controls",
        "description": "Owned archive extraction controls",
        "version": "1.0.0",
        "entry_point": "src/main.py",
        "repository": "https://example.invalid/boundary-controls",
        "env_vars": [],
    });
    if let Some(floor) = floor {
        manifest["minimum_biorouter_version"] = floor;
    }
    for (name, body) in [
        ("manifest.json", serde_json::to_vec(&manifest).unwrap()),
        ("README.md", b"# Synthetic boundary controls\n".to_vec()),
        (
            "pyproject.toml",
            b"[project]\nname = 'boundary-controls'\n".to_vec(),
        ),
        ("src/main.py", b"# synthetic archive payload\n".to_vec()),
    ] {
        archive.start_file(name, options).unwrap();
        archive.write_all(&body).unwrap();
    }
    archive.finish().unwrap();
    path
}

#[test]
fn a_bundle_respects_the_running_host_version_floor() {
    let running = env!("CARGO_PKG_VERSION");
    let release = running.split('+').next().unwrap();
    let root = tempfile::tempdir().unwrap();

    for floor in [
        None,
        Some(serde_json::json!("0.0.0")),
        Some(serde_json::json!(format!("{release}+different.build"))),
    ] {
        let path = write_bundle(root.path(), floor);
        assert!(BrxtBundle::open(&path).is_ok());
    }

    let floor = "9999.0.0";
    let path = write_bundle(root.path(), Some(serde_json::json!(floor)));
    let error = BrxtBundle::open(&path)
        .err()
        .expect("future floor is refused")
        .to_string();
    assert!(error.contains(running), "{error}");
    assert!(error.contains(floor), "{error}");

    // D8, equal to main: main ignores the field, so a value that is not a
    // complete version (a partial one, null, a number, a list) is treated as
    // absent, with one log line, and never refuses an install main makes.
    for floor in malformed_floors() {
        let path = write_bundle(root.path(), Some(floor.clone()));
        if let Err(error) = BrxtBundle::open(&path) {
            panic!("a malformed floor {floor} refused the bundle: {error}");
        }
    }
}

fn malformed_floors() -> [serde_json::Value; 6] {
    [
        serde_json::json!("1.2"),
        serde_json::json!("9999"),
        serde_json::json!(null),
        serde_json::json!(1),
        serde_json::json!(9999),
        serde_json::json!(["9999.0.0"]),
    ]
}

/// The desktop install and update routes call the same check on the manifest
/// bytes they read: a malformed floor is ignored there too, and a well-formed
/// floor above the running version is still refused (answer 59).
#[test]
fn the_shared_manifest_check_ignores_a_malformed_floor_and_keeps_a_real_one() {
    use biorouter::extension_install::brxt::check_host_version;

    let manifest = |floor: Option<serde_json::Value>| {
        let mut manifest = serde_json::json!({"name": "boundary-controls"});
        if let Some(floor) = floor {
            manifest["minimum_biorouter_version"] = floor;
        }
        serde_json::to_vec(&manifest).unwrap()
    };
    assert!(check_host_version(&manifest(None)).is_ok());
    assert!(check_host_version(&manifest(Some(serde_json::json!("0.0.0")))).is_ok());
    for floor in malformed_floors() {
        if let Err(error) = check_host_version(&manifest(Some(floor.clone()))) {
            panic!("a malformed floor {floor} was refused: {error}");
        }
    }
    let error = check_host_version(&manifest(Some(serde_json::json!("9999.0.0"))))
        .expect_err("a released floor above the running version is refused")
        .to_string();
    assert!(error.contains("9999.0.0"), "{error}");
}

/// The install path reads the archive once, hashes it and opens those bytes
/// (`BrxtFile::read`, then `BrxtFile::open`, as the install transaction does).
/// Both that and opening by path run `BrxtBundle::from_archive`, so the install
/// refuses a floor above the running host with the same words.
#[test]
fn the_install_path_refuses_a_floor_above_the_running_host() {
    let running = env!("CARGO_PKG_VERSION");
    let root = tempfile::tempdir().unwrap();

    let floor = "9999.0.0";
    let path = write_bundle(root.path(), Some(serde_json::json!(floor)));
    let error = BrxtFile::read(&path)
        .unwrap()
        .open()
        .err()
        .expect("the install path refuses a future floor")
        .to_string();
    assert!(error.contains(running), "{error}");
    assert!(error.contains(floor), "{error}");
    let by_path = BrxtBundle::open(&path)
        .err()
        .expect("opening by path refuses it too")
        .to_string();
    assert_eq!(error, by_path);

    let path = write_bundle(root.path(), Some(serde_json::json!("0.0.0")));
    assert!(BrxtFile::read(&path).unwrap().open().is_ok());
}

#[test]
fn regular_nested_output_still_extracts() {
    let root = tempfile::tempdir().unwrap();
    let install = root.path().join("install");
    bundle(root.path()).extract_to(&install).unwrap();
    assert_eq!(
        fs::read(install.join("src/main.py")).unwrap(),
        b"# synthetic archive payload\n"
    );
}

#[test]
fn existing_internal_file_link_still_extracts() {
    let root = tempfile::tempdir().unwrap();
    let install = root.path().join("install");
    fs::create_dir_all(install.join("src")).unwrap();
    let target = install.join("internal.py");
    fs::write(&target, b"# original internal file\n").unwrap();
    let link = install.join("src/main.py");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    bundle(root.path()).extract_to(&install).unwrap();

    assert_eq!(fs::read(&target).unwrap(), b"# synthetic archive payload\n");
    assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
}

#[test]
fn existing_internal_ancestor_link_still_extracts_new_children() {
    let root = tempfile::tempdir().unwrap();
    let install = root.path().join("install");
    let target = install.join("internal-source");
    fs::create_dir_all(&target).unwrap();
    let link = install.join("src");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    bundle(root.path()).extract_to(&install).unwrap();

    assert_eq!(
        fs::read(target.join("main.py")).unwrap(),
        b"# synthetic archive payload\n"
    );
    assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
}

#[test]
fn dangling_existing_links_do_not_create_targets_outside_the_package() {
    for ancestor in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("install");
        fs::create_dir_all(install.join("src")).unwrap();
        let target = root.path().join("outside-must-stay-missing");
        let link = if ancestor {
            fs::remove_dir(install.join("src")).unwrap();
            install.join("src")
        } else {
            install.join("src/main.py")
        };
        std::os::unix::fs::symlink(&target, &link).unwrap();

        assert!(bundle(root.path()).extract_to(&install).is_err());
        assert!(!target.exists());
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
    }
}
