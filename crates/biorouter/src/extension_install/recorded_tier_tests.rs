//! Brief 11: a marketplace install resolves its row before anything is
//! downloaded, and records the row's tier in the install receipt.
//!
//! Every id here is invented and carries a fresh suffix, because these runs
//! write into the lib test binary's one sandbox, which other tests share.
//! A fresh id keeps the entries apart, but not the writes: every test here
//! holds `shared_configuration` for its whole run (see there why).
//! The registry is handed to the transaction through a fake fetcher; the
//! download host in each row is only what the registry parser requires.

use std::path::{Path, PathBuf};

use crate::config::extensions::{get_extension_entry_by_name, name_to_key, remove_extension};
use crate::marketplace::FakeFetcher;
use crate::privacy::provenance::{
    extension_provenance_for_key, remove_extension_provenance_if_matches, with_store_at,
    ExtensionProvenance, PROVENANCE_FILE,
};
use crate::privacy::ProviderTier;

use super::brxt::extensions_root;
use super::{CredentialPolicy, ExtensionInstallTransaction, InstallSource, InstallState};

const INSTITUTION: &str = "example-institution";
const AT_INSTITUTION: &[&str] = &[INSTITUTION];
const INSTITUTION_A: &str = "example-institution-a";
const INSTITUTION_B: &str = "example-institution-b";
const INSTITUTION_C: &str = "example-institution-c";

/// Every institution an invented registry declares.
const REGISTRY_INSTITUTIONS: &[&str] = &[INSTITUTION, INSTITUTION_A, INSTITUTION_B, INSTITUTION_C];

/// Hold the lib test binary's one shared configuration for a whole test.
///
/// Every test here installs into, and cleans up from, the one configuration
/// file `Config::global()` holds for this binary, and the extension
/// configuration is one value that each write reads, changes and saves back.
/// The writer refuses a save whose read has gone stale ("The extension
/// configuration changed before it could be saved"), as it does on main, so
/// a concurrent writer is reported rather than silently overwritten. Run in
/// parallel, one test's install or cleanup lands between another's read and
/// its save, and that other install fails. A fresh id per test does not help,
/// because the ids share the one value.
///
/// So each test takes turns through the sandbox pin, which is one lock for
/// the whole process: the binary's other tests that write the shared extension
/// configuration (the extension manager's deletion fixtures, the subagent
/// preset probes) hold it as well, and it keeps `extensions_root()` on the
/// sandbox for the whole run.
fn shared_configuration() -> env_lock::EnvGuard<'static> {
    crate::test_sandbox::pin_sandbox_path_root()
}

fn invented(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4().simple())
}

fn row_url(id: &str) -> String {
    format!("https://github.com/example/{id}/releases/download/v0.0.1/{id}.brxt")
}

/// A registry listing `public` as public rows and `private` as private rows
/// under one invented institution.
fn listing(public: &[&str], private: &[&str]) -> Vec<u8> {
    let rows: Vec<(&str, Option<&[&str]>)> = public
        .iter()
        .map(|id| (*id, None))
        .chain(private.iter().map(|id| (*id, Some(AT_INSTITUTION))))
        .collect();
    listing_rows(&rows)
}

/// A registry listing each `(id, allowlist)` row: public when the allowlist
/// is `None`, private under exactly those institutions otherwise (an empty
/// allowlist permits none).
fn listing_rows(rows: &[(&str, Option<&[&str]>)]) -> Vec<u8> {
    let extensions: Vec<_> = rows
        .iter()
        .map(|&(id, allowlist)| {
            let privacy = if allowlist.is_some() {
                "private"
            } else {
                "public"
            };
            let mut row = serde_json::json!({
                "id": id,
                "name": "Example",
                "organization": "Example",
                "version": "v0.0.1",
                "description": "An invented row",
                "tags": ["example"],
                "github": format!("https://github.com/example/{id}"),
                "download": row_url(id),
                "filename": format!("{id}.brxt"),
                "license": "Apache-2.0",
                "privacy": privacy,
            });
            if let Some(allowlist) = allowlist {
                row["extension_name"] = serde_json::json!(id);
                row["affiliation"] = serde_json::json!(allowlist);
            }
            row
        })
        .collect();
    let institutions: serde_json::Map<String, serde_json::Value> = REGISTRY_INSTITUTIONS
        .iter()
        .map(|id| ((*id).to_owned(), serde_json::json!("Example Institution")))
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "version": 2,
        "source": "https://biorouter.ucsf.edu/baam",
        "institutions": institutions,
        "extensions": extensions,
        "skills": [],
    }))
    .unwrap()
}

/// A minimal `.brxt` declaring extension `name`, written into `dir`.
fn bundle_for(dir: &Path, name: &str) -> PathBuf {
    use std::io::Write as _;
    let path = dir.join(format!("{name}.brxt"));
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let options = zip::write::FileOptions::default();
    let manifest = serde_json::json!({
        "name": name,
        "display_name": "Example",
        "description": "An invented extension",
        "version": "0.0.1",
        "entry_point": "src/main.py",
        "repository": "https://example.invalid/example",
        "env_vars": [],
    });
    for (entry, body) in [
        ("manifest.json", serde_json::to_vec(&manifest).unwrap()),
        ("README.md", b"# Example\n".to_vec()),
        (
            "pyproject.toml",
            b"[project]\nname = \"example\"\nversion = \"0.0.1\"\n".to_vec(),
        ),
        ("src/main.py", b"pass\n".to_vec()),
    ] {
        zip.start_file(entry, options).unwrap();
        zip.write_all(&body).unwrap();
    }
    zip.finish().unwrap();
    path
}

/// A marketplace install of `registry_id` that reads its registry from
/// `live` (or from nothing, when `None`), then the last good copy at `cache`,
/// then the copy the app embeds.
fn marketplace(
    registry_id: &str,
    url: &str,
    live: Option<Vec<u8>>,
    cache: &Path,
) -> ExtensionInstallTransaction {
    let fetcher = match live {
        Some(bytes) => FakeFetcher::bytes(bytes),
        None => FakeFetcher::offline(),
    };
    ExtensionInstallTransaction::new(InstallSource::Marketplace {
        registry_id: registry_id.to_owned(),
        url: url.to_owned(),
    })
    .read_registry_from(fetcher, cache.to_owned())
}

/// The reviewed-bytes route builds nothing in a unit test.
async fn no_build(_: PathBuf, _: super::pinning::BundleLock) -> anyhow::Result<()> {
    Ok(())
}

fn failed_reason(state: &InstallState) -> &str {
    match state {
        InstallState::Failed { reason } => reason,
        other => panic!("the install did not fail: {other:?}"),
    }
}

/// A receipt store whose folder is a file, so every write to it fails with
/// a real I/O error.
fn unwritable_store(scratch: &Path) -> PathBuf {
    let blocker = scratch.join("not-a-folder");
    std::fs::write(&blocker, b"").unwrap();
    blocker.join(PROVENANCE_FILE)
}

fn forget(id: &str, receipt: Option<&ExtensionProvenance>) {
    let key = name_to_key(id);
    remove_extension(&key);
    if let Some(receipt) = receipt {
        let _ = remove_extension_provenance_if_matches(&key, receipt);
    }
    let _ = std::fs::remove_dir_all(extensions_root().join(id));
}

#[tokio::test]
async fn an_install_from_an_uncompiled_private_row_is_private() {
    let _shared = shared_configuration();
    let scratch = tempfile::tempdir().unwrap();
    let cache = scratch.path().join("registry-last-good.json");

    // The daemon route: `routes/shell.rs` installs the reviewed bytes with a
    // marketplace source.
    let id = invented("example-private");
    let report = marketplace(&id, &row_url(&id), Some(listing(&[], &[&id])), &cache)
        .run_reviewed_file(bundle_for(scratch.path(), &id), no_build)
        .await;
    assert_eq!(report.state, InstallState::Installed, "{report:?}");
    let key = name_to_key(&id);
    let receipt = extension_provenance_for_key(&key).expect("the install wrote a receipt");
    assert_eq!(receipt.registry_id, id);
    assert!(receipt.private, "{receipt:?}");
    assert_eq!(receipt.institutions, Some(vec![INSTITUTION.to_owned()]));
    let entry = get_extension_entry_by_name(&id).expect("the install registered the entry");
    let classification = crate::privacy::resolve_extension(&key, Some(&entry.config));
    assert_eq!(classification.tier, ProviderTier::Private);
    assert_eq!(
        classification.affiliation.allowlist_names(),
        Some(vec![INSTITUTION.to_owned()])
    );
    forget(&id, Some(&receipt));

    // The terminal's source: `commands/extension.rs` resumes a marketplace
    // claim with `run`, which reads the registry before the download. This
    // branch has no download stand-in, so the run stops at the download (or
    // at a missing `uv`), after it has learned the row's tier.
    let id = invented("example-private");
    let report = marketplace(
        &id,
        "http://example.invalid/refused-before-any-request.brxt",
        Some(listing(&[], &[&id])),
        &cache,
    )
    .run(CredentialPolicy::Refuse, None)
    .await;
    let reason = failed_reason(&report.state);
    assert!(!reason.contains("cannot be known"), "{reason}");
    let learned = crate::privacy::resolve_extension(&id, None);
    assert_eq!(learned.tier, ProviderTier::Private);
    assert!(extension_provenance_for_key(&name_to_key(&id)).is_none());
}

/// Second review of Brief 11, M1. A private row whose allowlist is empty
/// permits no institution. It installs, as it does where no tier is
/// recorded, and its receipt records exactly that: a present, empty list,
/// which is not the absent list that means no constraint.
#[tokio::test]
async fn a_private_row_that_permits_no_institution_installs_and_permits_none() {
    let _shared = shared_configuration();
    let scratch = tempfile::tempdir().unwrap();
    let cache = scratch.path().join("registry-last-good.json");
    let id = invented("example-private");
    let permits_none: &[&str] = &[];
    let registry = listing_rows(&[(id.as_str(), Some(permits_none))]);
    let report = marketplace(&id, &row_url(&id), Some(registry), &cache)
        .run_reviewed_file(bundle_for(scratch.path(), &id), no_build)
        .await;
    assert_eq!(report.state, InstallState::Installed, "{report:?}");
    let key = name_to_key(&id);
    let receipt = extension_provenance_for_key(&key).expect("the install wrote a receipt");
    assert!(receipt.private, "{receipt:?}");
    let written = serde_json::to_value(&receipt).unwrap();
    assert_eq!(written["institutions"], serde_json::json!([]), "{written}");
    let entry = get_extension_entry_by_name(&id).expect("the install registered the entry");
    let classification = crate::privacy::resolve_extension(&key, Some(&entry.config));
    assert_eq!(classification.tier, ProviderTier::Private);
    assert_eq!(
        classification.affiliation.allowlist_names(),
        Some(Vec::new())
    );
    forget(&id, Some(&receipt));
}

/// Second review of Brief 11, M2. A row no copy of the registry lists (an id
/// an older app recorded, a row a later registry dropped) has no tier to
/// record, and that is not a reason to refuse: the reviewed-bytes route and
/// the terminal's resume install it as they do on main, and the receipt
/// records no tier. The agent's install still refuses such an id, because it
/// resolves the row itself before it builds the transaction.
#[tokio::test]
async fn an_install_whose_row_no_copy_lists_installs_and_records_no_tier() {
    let _shared = shared_configuration();
    let scratch = tempfile::tempdir().unwrap();
    let other = invented("example-public");
    // A live copy that lists another row; then, offline, the last good copy
    // that live copy left; then, with no last good copy, the embedded one.
    let shared_cache = scratch.path().join("registry-last-good.json");
    let empty_cache = scratch.path().join("never-written.json");
    let copies = [
        (Some(listing(&[&other], &[])), &shared_cache),
        (None, &shared_cache),
        (None, &empty_cache),
    ];
    for (live, cache) in copies {
        // The daemon route installs the reviewed bytes.
        let id = invented("example-unlisted");
        let reviewed = marketplace(&id, &row_url(&id), live.clone(), cache)
            .run_reviewed_file(bundle_for(scratch.path(), &id), no_build)
            .await;
        assert_eq!(reviewed.state, InstallState::Installed, "{reviewed:?}");
        let receipt =
            extension_provenance_for_key(&name_to_key(&id)).expect("the install wrote a receipt");
        assert_eq!(receipt.registry_id, id);
        assert!(!receipt.private, "{receipt:?}");
        let written = serde_json::to_value(&receipt).unwrap();
        assert!(written.get("institutions").is_none(), "{written}");
        forget(&id, Some(&receipt));

        // The terminal's resume reads the registry before the download, and
        // goes on to the download (refused here before any request, since the
        // address is not https) or stops at a missing `uv`, never at the row.
        let id = invented("example-unlisted");
        let terminal = marketplace(
            &id,
            "http://example.invalid/refused-before-any-request.brxt",
            live.clone(),
            cache,
        )
        .run(CredentialPolicy::Refuse, None)
        .await;
        let reason = failed_reason(&terminal.state);
        assert!(
            !reason.contains("cannot be known") && !reason.contains("No copy of the marketplace"),
            "{reason}"
        );
        assert!(get_extension_entry_by_name(&id).is_none());
        assert!(!extensions_root().join(&id).exists());
        assert!(extension_provenance_for_key(&name_to_key(&id)).is_none());
    }
}

/// D1, equal to main. Reading the row for its facts refuses nothing, and
/// the catalog floor is not part of that read: the floor belongs to the door
/// that resolves a row before it downloads (the agent's install). A private
/// row whose declared catalog floor is above this build still installs
/// through the reviewed-bytes route and records its tier and institutions,
/// and the terminal's resume reads past the row to the download.
#[tokio::test]
async fn a_row_with_a_catalog_floor_above_this_build_still_records_its_facts() {
    let _shared = shared_configuration();
    let scratch = tempfile::tempdir().unwrap();
    let cache = scratch.path().join("registry-last-good.json");
    let floored = |id: &str| {
        let document = serde_json::to_vec(&serde_json::json!({
            "format": 1,
            "extensions": { id: { "min_biorouter": "999.0.0" } },
            "tool_kinds": [],
            "credentials": [],
        }))
        .unwrap();
        let declarations =
            crate::marketplace_declarations::Declarations::from_bytes(&document).unwrap();
        assert!(
            declarations.min_biorouter(id).is_some(),
            "the fixture's floor must pass the declarations parser"
        );
        declarations
    };

    // The daemon route installs the reviewed bytes.
    let id = invented("example-private-floored");
    let report = marketplace(&id, &row_url(&id), Some(listing(&[], &[&id])), &cache)
        .read_declarations_from(floored(&id))
        .run_reviewed_file(bundle_for(scratch.path(), &id), no_build)
        .await;
    assert_eq!(report.state, InstallState::Installed, "{report:?}");
    let key = name_to_key(&id);
    let receipt = extension_provenance_for_key(&key).expect("the install wrote a receipt");
    assert_eq!(receipt.registry_id, id);
    assert!(
        receipt.private,
        "the catalog floor hid the row's tier from the receipt: {receipt:?}"
    );
    assert_eq!(receipt.institutions, Some(vec![INSTITUTION.to_owned()]));
    forget(&id, Some(&receipt));

    // The terminal's resume reads the row before the download, and goes on
    // to the download (refused here before any request, since the address is
    // not https) or stops at a missing `uv`, never at the catalog floor.
    let id = invented("example-private-floored");
    let terminal = marketplace(
        &id,
        "http://example.invalid/refused-before-any-request.brxt",
        Some(listing(&[], &[&id])),
        &cache,
    )
    .read_declarations_from(floored(&id))
    .run(CredentialPolicy::Refuse, None)
    .await;
    let reason = failed_reason(&terminal.state);
    assert!(!reason.contains("requires Biorouter"), "{reason}");
    assert!(get_extension_entry_by_name(&id).is_none());
    assert!(extension_provenance_for_key(&name_to_key(&id)).is_none());
}

/// Second review of Brief 11, M2. A registry that cannot be loaded at all
/// (here, as when the live private authority cannot be saved) is not a
/// reason to refuse either, and it is not an unlisted row: the install goes
/// ahead as it does on main, records no tier, and its result says why, in
/// the loader's own words.
#[tokio::test]
async fn an_install_whose_registry_cannot_be_loaded_installs_and_says_why() {
    let _shared = shared_configuration();
    let scratch = tempfile::tempdir().unwrap();
    let cache = scratch.path().join("registry-last-good.json");
    let id = invented("example-public");
    let failure = "example failure: the authority could not be saved";
    let report = marketplace(&id, &row_url(&id), Some(listing(&[&id], &[])), &cache)
        .fail_registry_load_with(failure)
        .run_reviewed_file(bundle_for(scratch.path(), &id), no_build)
        .await;
    assert_eq!(report.state, InstallState::Installed, "{report:?}");
    let written = serde_json::to_value(&report).unwrap();
    let notice = written["registryNotice"].as_str().unwrap_or_default();
    assert!(notice.contains(failure), "{written}");
    assert!(
        !notice.contains("cannot be known") && !notice.contains("No copy of the marketplace"),
        "{notice}"
    );
    let receipt =
        extension_provenance_for_key(&name_to_key(&id)).expect("the install wrote a receipt");
    assert!(!receipt.private, "{receipt:?}");
    forget(&id, Some(&receipt));
}

#[tokio::test]
async fn a_private_install_fails_when_its_receipt_cannot_be_written() {
    let _shared = shared_configuration();
    let scratch = tempfile::tempdir().unwrap();
    let cache = scratch.path().join("registry-last-good.json");
    let id = invented("example-private");
    let run = marketplace(&id, &row_url(&id), Some(listing(&[], &[&id])), &cache)
        .run_reviewed_file(bundle_for(scratch.path(), &id), no_build);
    let report = with_store_at(unwritable_store(scratch.path()), run).await;
    failed_reason(&report.state);
    assert!(
        get_extension_entry_by_name(&id).is_none(),
        "a failed install left an entry in the configuration"
    );
    assert!(!extensions_root().join(&id).exists());
    assert!(extension_provenance_for_key(&name_to_key(&id)).is_none());
}

/// The receipt is written before the configuration entry. A reinstall whose
/// receipt cannot be written must leave the earlier entry exactly as it was;
/// had the entry been written first, the rollback would have removed it.
#[tokio::test]
async fn the_receipt_is_written_before_the_configuration_entry() {
    let _shared = shared_configuration();
    let scratch = tempfile::tempdir().unwrap();
    let cache = scratch.path().join("registry-last-good.json");
    let id = invented("example-private");
    let bundle = bundle_for(scratch.path(), &id);

    let first = marketplace(&id, &row_url(&id), Some(listing(&[], &[&id])), &cache)
        .run_reviewed_file(bundle.clone(), no_build)
        .await;
    assert_eq!(first.state, InstallState::Installed, "{first:?}");
    let entry = get_extension_entry_by_name(&id).expect("the first install registered");
    let receipt = extension_provenance_for_key(&name_to_key(&id)).expect("the first receipt");

    let again = marketplace(&id, &row_url(&id), Some(listing(&[], &[&id])), &cache)
        .run_reviewed_file(bundle, no_build);
    let report = with_store_at(unwritable_store(scratch.path()), again).await;
    failed_reason(&report.state);
    assert_eq!(
        get_extension_entry_by_name(&id),
        Some(entry),
        "the reinstall touched the configuration before its receipt was written"
    );
    assert_eq!(
        extension_provenance_for_key(&name_to_key(&id)),
        Some(receipt.clone())
    );
    forget(&id, Some(&receipt));
}

/// Second review of Brief 11, M3. A reinstall over an existing receipt never
/// lowers the tier that receipt recorded, whichever row the reinstall reads
/// and whether or not the extension was renamed: a public row under another
/// registry id leaves it private with its institutions, and another private
/// row narrows its institutions to those both rows name.
#[tokio::test]
async fn a_reinstall_from_another_row_keeps_the_recorded_private_tier() {
    let _shared = shared_configuration();
    const AB: &[&str] = &[INSTITUTION_A, INSTITUTION_B];
    const BC: &[&str] = &[INSTITUTION_B, INSTITUTION_C];
    let scratch = tempfile::tempdir().unwrap();
    let cache = scratch.path().join("registry-last-good.json");

    // The same package again, from a public row under another registry id.
    let id = invented("example-private");
    let bundle = bundle_for(scratch.path(), &id);
    let first = marketplace(&id, &row_url(&id), Some(listing(&[], &[&id])), &cache)
        .run_reviewed_file(bundle.clone(), no_build)
        .await;
    assert_eq!(first.state, InstallState::Installed, "{first:?}");
    let public = invented("example-public");
    let registry = listing(&[&public], &[]);
    let again = marketplace(&public, &row_url(&public), Some(registry), &cache)
        .run_reviewed_file(bundle, no_build)
        .await;
    assert_eq!(again.state, InstallState::Installed, "{again:?}");
    let receipt =
        extension_provenance_for_key(&name_to_key(&id)).expect("the reinstall wrote a receipt");
    assert_eq!(receipt.registry_id, public);
    assert!(
        receipt.private,
        "the reinstall lowered the recorded tier: {receipt:?}"
    );
    assert_eq!(receipt.institutions, Some(vec![INSTITUTION.to_owned()]));
    forget(&id, Some(&receipt));

    // The same package again, from another private row naming other
    // institutions: only the institution both rows name is kept.
    let id = invented("example-private");
    let bundle = bundle_for(scratch.path(), &id);
    let registry = listing_rows(&[(id.as_str(), Some(AB))]);
    let first = marketplace(&id, &row_url(&id), Some(registry), &cache)
        .run_reviewed_file(bundle.clone(), no_build)
        .await;
    assert_eq!(first.state, InstallState::Installed, "{first:?}");
    let other = invented("example-private-other");
    let registry = listing_rows(&[(other.as_str(), Some(BC))]);
    let again = marketplace(&other, &row_url(&other), Some(registry), &cache)
        .run_reviewed_file(bundle, no_build)
        .await;
    assert_eq!(again.state, InstallState::Installed, "{again:?}");
    let receipt =
        extension_provenance_for_key(&name_to_key(&id)).expect("the reinstall wrote a receipt");
    assert_eq!(receipt.registry_id, other);
    assert!(receipt.private, "{receipt:?}");
    assert_eq!(
        receipt.institutions,
        Some(vec![INSTITUTION_B.to_owned()]),
        "the reinstall widened the recorded institutions"
    );
    forget(&id, Some(&receipt));
}

/// A registry copy from before an id was retracted from the private set: it
/// lists `id` as a private row naming no allowlist.
fn listing_private_unaffiliated(id: &str) -> Vec<u8> {
    let mut registry: serde_json::Value =
        serde_json::from_slice(&listing(&[], &[id])).expect("the listing is JSON");
    registry["extensions"][0]
        .as_object_mut()
        .expect("a row is an object")
        .remove("affiliation");
    serde_json::to_vec(&registry).unwrap()
}

/// An id retracted from the private set (`RETRACTED_PRIVATE_EXTENSIONS`, read
/// here rather than named) can still be listed private by a stale copy of the
/// registry: a live answer from before the retraction, or the last good copy
/// it left. An install naming that id records no private tier from it, and
/// the extension resolves Public. Each bundle has an invented name, so only
/// the registry id is the retracted one, and the receipts go to a store of
/// this test's own.
#[tokio::test]
async fn an_install_naming_a_retracted_id_records_no_tier_from_a_stale_registry() {
    let _shared = shared_configuration();
    let retracted = crate::privacy::registry_live::RETRACTED_PRIVATE_EXTENSIONS;
    assert!(!retracted.is_empty(), "this case needs a retracted id");
    let scratch = tempfile::tempdir().unwrap();
    let store = scratch.path().join(PROVENANCE_FILE);
    with_store_at(store, async {
        for (index, &id) in retracted.iter().enumerate() {
            let cache = scratch
                .path()
                .join(format!("registry-last-good-{index}.json"));
            let stale = listing_private_unaffiliated(id);
            // Live first, which leaves the stale copy as the last good one;
            // then offline, which reads it back.
            for live in [Some(stale.clone()), None] {
                let from = if live.is_some() { "live" } else { "last good" };
                let name = invented("example-bundle");
                let report = marketplace(id, &row_url(id), live, &cache)
                    .run_reviewed_file(bundle_for(scratch.path(), &name), no_build)
                    .await;
                assert_eq!(report.state, InstallState::Installed, "{from}: {report:?}");
                let key = name_to_key(&name);
                let receipt =
                    extension_provenance_for_key(&key).expect("the install wrote a receipt");
                assert_eq!(receipt.registry_id, id);
                assert!(
                    !receipt.private && receipt.institutions.is_none(),
                    "{from}: the receipt recorded the stale private tier: {receipt:?}"
                );
                let entry =
                    get_extension_entry_by_name(&name).expect("the install registered the entry");
                let classification = crate::privacy::resolve_extension(&key, Some(&entry.config));
                assert_eq!(classification.tier, ProviderTier::Public, "{from}");
                forget(&name, Some(&receipt));
            }
        }
    })
    .await;
}
