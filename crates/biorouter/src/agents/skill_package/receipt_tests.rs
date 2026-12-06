//! The receipt's reading rules: one exact name, written new, and a folder
//! scan that tells a person's edit from files tools make on their own.

use std::collections::BTreeMap;

use tempfile::TempDir;

use super::*;

fn receipt(install_id: &str, registry_id: &str, shape: ReceiptShape) -> Receipt {
    Receipt {
        format: RECEIPT_FORMAT,
        source: RECEIPT_SOURCE.to_owned(),
        install_id: install_id.to_owned(),
        registry_id: registry_id.to_owned(),
        shape,
        component: None,
        selection: None,
        download: skill_release_address(registry_id),
        archive_sha256: Some("a".repeat(64)),
        declared_version: Some("1.2.0".to_owned()),
        skill_versions: BTreeMap::new(),
        files: BTreeMap::new(),
        installed_at: now_rfc3339(),
        door: Door::Settings,
        updates: UpdatesMode::Auto,
    }
}

#[test]
fn a_written_receipt_reads_back_valid_and_a_second_write_fails() {
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("demo");
    std::fs::create_dir_all(&folder).unwrap();
    let written = receipt("demo", "demo", ReceiptShape::Single);
    write_new(&folder, &written).unwrap();
    assert_eq!(read(&folder), ReceiptRead::Valid(written.clone()));
    assert!(
        write_new(&folder, &written).is_err(),
        "create_new must refuse an existing receipt"
    );
}

#[test]
fn a_variant_spelling_is_never_a_valid_receipt() {
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("demo");
    std::fs::create_dir_all(&folder).unwrap();
    let text = serde_json::to_string(&receipt("demo", "demo", ReceiptShape::Single)).unwrap();
    std::fs::write(folder.join(".Biorouter-Receipt.json"), text).unwrap();
    // On a case-folding file system the variant IS the exact name's file, but
    // the listing names it by its own spelling, which is not the receipt's.
    match read(&folder) {
        ReceiptRead::Invalid(_) => {}
        other => panic!("a variant spelling read as {other:?}"),
    }
    assert!(is_receipt_name(".BIOROUTER-RECEIPT.JSON"));
    assert!(is_receipt_name(".biorouter-receipt.json"));
    assert!(path_is_receipt("pack/alpha/.Biorouter-receipt.json"));
    assert!(!path_is_receipt("pack/alpha/biorouter-receipt.json"));
}

#[test]
fn a_receipt_that_does_not_describe_its_folder_is_refused() {
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("demo");
    std::fs::create_dir_all(&folder).unwrap();

    let mut wrong_folder = receipt("other", "other", ReceiptShape::Single);
    wrong_folder.files.insert("SKILL.md".into(), "b".repeat(64));
    write_new(&folder, &wrong_folder).unwrap();
    assert_eq!(read(&folder), ReceiptRead::Invalid("installId"));

    let mut poisoned = receipt("demo", "demo", ReceiptShape::Single);
    poisoned.download = "https://example.com/demo.zip".to_owned();
    replace(&folder, &poisoned).unwrap();
    assert_eq!(read(&folder), ReceiptRead::Invalid("download"));

    let mut component = receipt("demo", "pack", ReceiptShape::Component);
    replace(&folder, &component).unwrap();
    assert_eq!(read(&folder), ReceiptRead::Invalid("shape"));
    component.component = Some("demo".into());
    component.selection = Some(Selection {
        mode: SelectionMode::Chosen,
        release_components: vec!["demo".into(), "other".into()],
    });
    replace(&folder, &component).unwrap();
    assert!(matches!(read(&folder), ReceiptRead::Valid(_)));
}

#[test]
fn a_folder_scan_ignores_tool_made_files_and_reports_edits_and_links() {
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("demo");
    std::fs::create_dir_all(folder.join("scripts/__pycache__")).unwrap();
    std::fs::write(
        folder.join("SKILL.md"),
        "---\nname: demo\ndescription: d\n---\n",
    )
    .unwrap();
    std::fs::write(folder.join("scripts/run.py"), "print(1)\n").unwrap();
    std::fs::write(folder.join("scripts/__pycache__/run.cpython-312.pyc"), "x").unwrap();
    std::fs::write(folder.join(".DS_Store"), "x").unwrap();
    let expected = FolderScan::of(&folder).unwrap().files;
    assert_eq!(
        expected.keys().cloned().collect::<Vec<_>>(),
        vec!["SKILL.md".to_owned(), "scripts/run.py".to_owned()]
    );
    write_new(&folder, &receipt("demo", "demo", ReceiptShape::Single)).unwrap();
    assert!(FolderScan::of(&folder).unwrap().edits(&expected).is_empty());

    std::fs::write(folder.join("scripts/run.py"), "print(2)\n").unwrap();
    std::fs::write(folder.join("notes.md"), "mine\n").unwrap();
    assert_eq!(
        FolderScan::of(&folder).unwrap().edits(&expected),
        vec!["notes.md".to_owned(), "scripts/run.py".to_owned()]
    );

    #[cfg(unix)]
    {
        std::fs::write(folder.join("scripts/run.py"), "print(1)\n").unwrap();
        std::fs::remove_file(folder.join("notes.md")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", folder.join("link")).unwrap();
        assert_eq!(
            FolderScan::of(&folder).unwrap().edits(&expected),
            vec!["link".to_owned()]
        );
    }
}

/// A release may ship files tools make on their own (a stale
/// `__pycache__/*.pyc`, a `.DS_Store`). The receipt never lists them, because
/// the walk never sees them: listed, a tool removing one read as the person's
/// edit and held every later update. An older receipt that does list one is
/// not compared on it either.
#[test]
fn tool_made_files_a_release_ships_are_never_listed_or_compared() {
    let files: Vec<(String, Vec<u8>)> = [
        ("SKILL.md", "---\nname: demo\ndescription: d\n---\n"),
        ("scripts/run.py", "print(1)\n"),
        ("scripts/__pycache__/run.cpython-312.pyc", "compiled"),
        (".DS_Store", "finder"),
        ("._SKILL.md", "fork"),
        ("Thumbs.db", "thumbs"),
        ("notebooks/.ipynb_checkpoints/a-checkpoint.ipynb", "{}"),
        (RECEIPT_FILE, "{}"),
    ]
    .into_iter()
    .map(|(path, data)| (path.to_owned(), data.as_bytes().to_vec()))
    .collect();
    let listed = plan_digests(&files);
    assert_eq!(
        listed.keys().cloned().collect::<Vec<_>>(),
        vec!["SKILL.md".to_owned(), "scripts/run.py".to_owned()]
    );

    // The folder as the importer writes it, then with every tool-made file
    // gone: no edit either way, and the walk agrees with the listing.
    let temp = TempDir::new().unwrap();
    let folder = temp.path().join("demo");
    for (path, data) in &files {
        if path == RECEIPT_FILE {
            continue;
        }
        let target = folder.join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, data).unwrap();
    }
    let scan = FolderScan::of(&folder).unwrap();
    assert_eq!(scan.files, listed);
    assert!(scan.edits(&listed).is_empty());
    for (path, _) in &files {
        if is_tool_made(path) {
            std::fs::remove_file(folder.join(path)).unwrap();
        }
    }
    assert!(FolderScan::of(&folder).unwrap().edits(&listed).is_empty());

    // A listing that names a tool-made file is not compared on it.
    let mut older = listed.clone();
    older.insert(
        "scripts/__pycache__/run.cpython-312.pyc".to_owned(),
        sha256_hex(b"compiled"),
    );
    assert!(FolderScan::of(&folder).unwrap().edits(&older).is_empty());
}

#[test]
fn the_installed_version_prefers_the_declared_one_then_the_highest_stated() {
    let mut r = receipt("demo", "demo", ReceiptShape::Single);
    assert_eq!(r.installed_version(), Some(semver::Version::new(1, 2, 0)));
    r.declared_version = None;
    r.skill_versions.insert("a".into(), Some("1.0.0".into()));
    r.skill_versions.insert("b".into(), Some("1.4.1".into()));
    r.skill_versions.insert("c".into(), None);
    assert_eq!(r.installed_version(), Some(semver::Version::new(1, 4, 1)));
    r.skill_versions.clear();
    assert_eq!(r.installed_version(), None);
}

/// A file is hashed in pieces, and the digest is the one of its whole bytes,
/// across the piece size.
#[test]
fn a_large_file_hashes_the_same_in_pieces() {
    let temp = TempDir::new().unwrap();
    let path = temp.path().join("big.bin");
    let bytes: Vec<u8> = (0..(200 * 1024 + 7)).map(|i| (i % 251) as u8).collect();
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(sha256_of_file(&path).unwrap(), sha256_hex(&bytes));
    let empty = temp.path().join("empty");
    std::fs::write(&empty, b"").unwrap();
    assert_eq!(sha256_of_file(&empty).unwrap(), sha256_hex(b""));
}

/// The tree digest is the one `scripts/write-skill-legacy-trees.py` writes:
/// `<path>\t<sha256>\n` per file, paths in order. The expected value was
/// computed by that script's `tree_digest`.
#[test]
fn the_tree_digest_matches_the_legacy_table_writer() {
    let files: BTreeMap<String, String> = [
        ("references/notes.md".to_owned(), sha256_hex(b"b")),
        ("SKILL.md".to_owned(), sha256_hex(b"a")),
    ]
    .into_iter()
    .collect();
    assert_eq!(
        tree_digest(&files),
        "c3b8560620a8c7ef30f2775ece76de855bbcdfab4f42a596e4594b0681b6447f"
    );
}
