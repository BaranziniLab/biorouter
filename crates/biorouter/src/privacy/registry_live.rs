use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::sync::{LazyLock, PoisonError, RwLock};

use serde::{Deserialize, Serialize};

use super::affiliation::InstitutionId;
use super::ExtensionAffiliation;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct PrivateAuthority {
    extensions: BTreeMap<String, Option<BTreeSet<String>>>,
}

/// Extension ids a published catalog once marked private and the owner has
/// since made public. Today that is gptr, under its current id and under
/// `gptragent`, the id it had before the 2026-11-28 rename: owner decision 63
/// (2026-12-05) made it public, superseding the November 2026 BAAM refresh
/// that had made it private.
///
/// ⚠ **The one exception to "this authority never lowers", and it is compiled
/// in.** The authority below only ever raises, so a daemon that loaded any
/// registry from before that decision, the embedded one included, holds both
/// ids in `<state dir>/marketplace/private-authority.json`, and every gate
/// would keep refusing gptr to a public chat after the compiled set dropped
/// it. An id named here is skipped by [`resolve`], is never learned again by
/// [`raise_private_extensions`] (a stale last-good document still says
/// private), and is dropped when the file is read, so the next write leaves it
/// out. The merging write ([`persist_at`]) keeps it from neither the file nor
/// memory, and an install receipt naming it carries no tier ([`is_retracted`]
/// is what each of those asks). A fetched document cannot add to this list or
/// use it; changing it is a reviewed code change, like the closed private
/// list in `landing/scripts/build-registry.mjs`.
///
/// Nothing here declassifies a chat. A session that already used gptr keeps
/// its stored classification, which never drops.
///
/// An id named here must not be in the compiled private set
/// (`a_retracted_id_is_not_in_the_compiled_private_set`). Making gptr private
/// again means removing it here and adding it back to the closed list. The
/// renderer keeps the same list (`RETRACTED_PRIVATE_EXTENSION_KEYS` in
/// `ui/desktop/src/components/baam/privateSet.ts`), and a test there reads this
/// constant so the two cannot differ.
pub(crate) const RETRACTED_PRIVATE_EXTENSIONS: &[&str] = &["gptr", "gptragent"];

/// Whether `identity` is a retracted id, under the key the compiled set uses.
/// The one test every reader and writer of a learned private tier asks: this
/// authority and its merging write, the receipt fold in
/// `privacy::extensions::resolve_extension`, and the receipt an install
/// writes (`extension_install::transaction`).
pub(crate) fn is_retracted(identity: &str) -> bool {
    let key = crate::config::extensions::name_to_key(identity);
    RETRACTED_PRIVATE_EXTENSIONS.contains(&key.as_str())
}

static AUTHORITY: LazyLock<RwLock<PrivateAuthority>> =
    LazyLock::new(|| RwLock::new(initial_authority()));

fn initial_authority() -> PrivateAuthority {
    #[cfg(test)]
    {
        PrivateAuthority::default()
    }
    #[cfg(not(test))]
    {
        load_from_disk().unwrap_or_default()
    }
}

pub(crate) fn raise_private_extensions(
    entries: impl IntoIterator<Item = (String, String, Option<BTreeSet<String>>)>,
) -> Result<(), String> {
    let mut authority = AUTHORITY.write().unwrap_or_else(PoisonError::into_inner);
    if raise_entries(&mut authority.extensions, entries) {
        persist(&mut authority)?;
    }
    Ok(())
}

/// The learning step of [`raise_private_extensions`], without the file: every
/// identity is raised except a retracted one. Returns whether anything changed.
fn raise_entries(
    authority: &mut BTreeMap<String, Option<BTreeSet<String>>>,
    entries: impl IntoIterator<Item = (String, String, Option<BTreeSet<String>>)>,
) -> bool {
    let mut changed = false;
    for (registry_id, extension_name, affiliation) in entries {
        for identity in [registry_id, extension_name] {
            if !is_retracted(&identity) {
                changed |= raise_one(authority, identity, affiliation.clone());
            }
        }
    }
    changed
}

pub(crate) fn resolve(identities: &[String]) -> Option<ExtensionAffiliation> {
    let authority = AUTHORITY.read().unwrap_or_else(PoisonError::into_inner);
    resolve_in(&authority, identities)
}

fn resolve_in(authority: &PrivateAuthority, identities: &[String]) -> Option<ExtensionAffiliation> {
    let mut matched = false;
    let mut restriction: Option<BTreeSet<String>> = None;
    for identity in identities {
        if is_retracted(identity) {
            continue;
        }
        let Some(affiliation) = authority.extensions.get(identity) else {
            continue;
        };
        matched = true;
        if let Some(incoming) = affiliation {
            restriction = Some(match restriction {
                Some(current) => current.intersection(incoming).cloned().collect(),
                None => incoming.clone(),
            });
        }
    }
    if !matched {
        return None;
    }
    Some(match restriction {
        None => ExtensionAffiliation::Any,
        Some(ids) => {
            ExtensionAffiliation::institutions(ids.into_iter().map(|id| InstitutionId::new(&id)))
        }
    })
}

#[cfg(test)]
pub(crate) fn insert_test_authority(identity: &str, affiliation: Option<BTreeSet<String>>) {
    let mut authority = AUTHORITY.write().unwrap_or_else(PoisonError::into_inner);
    raise_one(&mut authority.extensions, identity.to_owned(), affiliation);
}

fn raise_one(
    authority: &mut BTreeMap<String, Option<BTreeSet<String>>>,
    identity: String,
    incoming: Option<BTreeSet<String>>,
) -> bool {
    match authority.get_mut(&identity) {
        None => {
            authority.insert(identity, incoming);
            true
        }
        Some(current) => {
            let raised = match (&*current, incoming) {
                (None, Some(incoming)) => Some(incoming),
                (Some(current), Some(incoming)) => {
                    Some(current.intersection(&incoming).cloned().collect())
                }
                (Some(current), None) => Some(current.clone()),
                (None, None) => None,
            };
            if *current == raised {
                false
            } else {
                *current = raised;
                true
            }
        }
    }
}

fn authority_path() -> std::path::PathBuf {
    crate::config::paths::Paths::in_state_dir("marketplace/private-authority.json")
}

#[cfg(not(test))]
fn load_from_disk() -> Result<PrivateAuthority, String> {
    let bytes = match std::fs::read(authority_path()) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.to_string()),
    };
    parse_authority(&bytes)
}

/// The stored authority, minus every retracted id. Dropped in memory only: the
/// file loses them on its next write, and until then [`resolve`] skips them.
fn parse_authority(bytes: &[u8]) -> Result<PrivateAuthority, String> {
    let mut authority: PrivateAuthority =
        serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
    authority
        .extensions
        .retain(|identity, _| !is_retracted(identity));
    Ok(authority)
}

fn persist(authority: &mut PrivateAuthority) -> Result<(), String> {
    persist_at(&authority_path(), authority)
}

/// Write the authority to `path`, merged over what the file holds now.
///
/// A daemon loads the file once, and another process (a second daemon, the
/// terminal) may raise an entry after that. Replacing the file with this
/// process's memory dropped that raise. The merge is [`raise_one`], so it only
/// raises, and this process adopts the merged answer, which can only be
/// stricter than what it held. A file that does not parse holds nothing to
/// keep.
///
/// Two processes merging at the same moment can each still miss the other's
/// raise until a later write. The write stays atomic, and a marketplace load
/// makes every raise of the rows it read again.
///
/// A retracted id ([`RETRACTED_PRIVATE_EXTENSIONS`]) comes back from neither
/// side: the file is read through [`parse_authority`], which drops it, and an
/// entry in memory that names one is not merged.
fn persist_at(path: &Path, authority: &mut PrivateAuthority) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "private authority path has no parent".to_owned())?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut merged = std::fs::read(path)
        .ok()
        .and_then(|bytes| parse_authority(&bytes).ok())
        .unwrap_or_default();
    for (identity, affiliation) in &authority.extensions {
        if !is_retracted(identity) {
            raise_one(
                &mut merged.extensions,
                identity.clone(),
                affiliation.clone(),
            );
        }
    }
    let bytes = serde_json::to_vec(&merged).map_err(|error| error.to_string())?;
    atomic_write(path, &bytes)?;
    *authority = merged;
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "private authority path has no parent".to_owned())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
    file.write_all(bytes)
        .and_then(|()| file.as_file_mut().sync_all())
        .map_err(|error| error.to_string())?;
    file.persist(path)
        .map_err(|error| error.error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authority_only_raises_and_affiliation_becomes_more_restrictive() {
        let mut authority = BTreeMap::new();
        assert!(raise_one(&mut authority, "fixture".into(), None));
        assert!(raise_one(
            &mut authority,
            "fixture".into(),
            Some(BTreeSet::from(["ucsf".into(), "stanford".into()])),
        ));
        assert!(raise_one(
            &mut authority,
            "fixture".into(),
            Some(BTreeSet::from(["ucsf".into()])),
        ));
        assert!(!raise_one(&mut authority, "fixture".into(), None));
        assert_eq!(
            authority["fixture"],
            Some(BTreeSet::from(["ucsf".to_owned()]))
        );
    }

    /// Brief 11. A daemon loads the authority once, and another process (a
    /// second daemon, the terminal) may raise an entry after that. A write
    /// that replaced the file with this process's memory dropped that raise;
    /// the write now merges over the file as it stands, by the same
    /// raise-only rule, and this process adopts the merged answer.
    #[test]
    fn a_daemon_persist_keeps_a_raise_another_process_wrote() {
        let set =
            |ids: &[&str]| -> BTreeSet<String> { ids.iter().map(|id| (*id).to_owned()).collect() };
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("marketplace")
            .join("private-authority.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let theirs = PrivateAuthority {
            extensions: BTreeMap::from([
                ("example-private".to_owned(), None),
                (
                    "example-private-shared".to_owned(),
                    Some(set(&["example-institution-a", "example-institution-b"])),
                ),
            ]),
        };
        std::fs::write(&path, serde_json::to_vec(&theirs).unwrap()).unwrap();

        let mut ours = PrivateAuthority {
            extensions: BTreeMap::from([
                ("example-private-ours".to_owned(), None),
                (
                    "example-private-shared".to_owned(),
                    Some(set(&["example-institution-b", "example-institution-c"])),
                ),
            ]),
        };
        persist_at(&path, &mut ours).unwrap();

        let written: PrivateAuthority =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let expected = BTreeMap::from([
            ("example-private".to_owned(), None),
            ("example-private-ours".to_owned(), None),
            (
                "example-private-shared".to_owned(),
                Some(set(&["example-institution-b"])),
            ),
        ]);
        assert_eq!(
            written.extensions, expected,
            "the other process's raise was dropped"
        );
        assert_eq!(
            ours.extensions, expected,
            "this process did not adopt the merge"
        );

        // A corrupt file holds nothing to keep; the write still lands.
        std::fs::write(&path, b"not json").unwrap();
        let mut only_ours = PrivateAuthority {
            extensions: BTreeMap::from([("example-private-ours".to_owned(), None)]),
        };
        persist_at(&path, &mut only_ours).unwrap();
        let written: PrivateAuthority =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written.extensions, only_ours.extensions);
    }

    /// The retraction reaches the merging write. A file an earlier build
    /// wrote still names every retracted id, a stale document still lists
    /// each as private, and this process's memory may hold one too (as
    /// [`insert_test_authority`] can put it there). None of them comes back:
    /// the file written, and the answer this process adopts, hold every other
    /// raise and no retracted id. The ids are read from the list, never named.
    #[test]
    fn the_merging_write_never_brings_back_a_retracted_id() {
        assert!(
            !RETRACTED_PRIVATE_EXTENSIONS.is_empty(),
            "this case needs a retracted id"
        );
        let institution = || Some(BTreeSet::from(["example-institution".to_owned()]));
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("marketplace")
            .join("private-authority.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let mut stored = BTreeMap::from([("example-private-kept".to_owned(), institution())]);
        for id in RETRACTED_PRIVATE_EXTENSIONS {
            stored.insert((*id).to_owned(), None);
        }
        let file = PrivateAuthority { extensions: stored };
        std::fs::write(&path, serde_json::to_vec(&file).unwrap()).unwrap();

        let mut ours = PrivateAuthority::default();
        let fetched = RETRACTED_PRIVATE_EXTENSIONS
            .iter()
            .map(|id| ((*id).to_owned(), (*id).to_owned(), institution()))
            .chain([(
                "example-private-ours".to_owned(),
                "example-private-ours".to_owned(),
                None,
            )]);
        assert!(raise_entries(&mut ours.extensions, fetched));
        let held = RETRACTED_PRIVATE_EXTENSIONS[0].to_owned();
        ours.extensions.insert(held, None);

        persist_at(&path, &mut ours).unwrap();

        let expected = BTreeMap::from([
            ("example-private-kept".to_owned(), institution()),
            ("example-private-ours".to_owned(), None),
        ]);
        let written: PrivateAuthority =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            written.extensions, expected,
            "the write kept a retracted id in the file"
        );
        assert_eq!(
            ours.extensions, expected,
            "this process adopted a retracted id from the write"
        );
    }

    /// Owner decision 63 retracted gptr and nothing else. A second id here
    /// would lower an extension's tier on every machine that learned it, so
    /// the list is stated once where a reviewer reads it.
    #[test]
    fn only_gptr_under_both_ids_is_retracted() {
        assert_eq!(
            RETRACTED_PRIVATE_EXTENSIONS,
            &["gptr", "gptragent"],
            "the retraction list changed. Each id here is lowered from private to \
             public on every machine that learned it, so a change needs the owner's \
             decision, recorded in docs/security/privacy-tiers.md"
        );
    }

    #[test]
    fn a_retracted_id_is_not_in_the_compiled_private_set() {
        for id in RETRACTED_PRIVATE_EXTENSIONS {
            assert!(
                !super::super::registry_private::PRIVATE_EXTENSIONS.contains(id),
                "{id} is both retracted and compiled private; the two lists contradict \
                 each other"
            );
        }
    }

    /// A file written by a build from before the decision: gptr under both
    /// ids, beside a private extension that keeps its tier.
    fn stale_file() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "extensions": {
                "gptr": null,
                "gptragent": null,
                "cdw": ["ucsf"],
                "live-fixture": null,
            }
        }))
        .unwrap()
    }

    #[test]
    fn reading_a_stale_file_drops_the_retracted_ids_and_keeps_the_rest() {
        let authority = parse_authority(&stale_file()).unwrap();
        assert_eq!(
            authority.extensions.keys().collect::<Vec<_>>(),
            ["cdw", "live-fixture"]
        );
        assert_eq!(
            authority.extensions["cdw"],
            Some(BTreeSet::from(["ucsf".to_owned()]))
        );
    }

    #[test]
    fn a_retracted_id_never_resolves_even_while_the_file_still_holds_it() {
        let authority: PrivateAuthority = serde_json::from_slice(&stale_file()).unwrap();
        for id in ["gptr", "gptragent", "GptrAgent", " gptr "] {
            assert_eq!(resolve_in(&authority, &[id.to_owned()]), None, "{id}");
        }
        assert_eq!(
            resolve_in(&authority, &["gptr".to_owned(), "live-fixture".to_owned()]),
            Some(ExtensionAffiliation::Any),
            "an identity that is not retracted still raises the answer"
        );
        assert!(resolve_in(&authority, &["cdw".to_owned()]).is_some());
    }

    #[test]
    fn a_stale_document_cannot_teach_a_retracted_id_again() {
        let mut authority = BTreeMap::new();
        let changed = raise_entries(
            &mut authority,
            [
                ("gptragent".to_owned(), "gptr".to_owned(), None),
                (
                    "cdw".to_owned(),
                    "cdw".to_owned(),
                    Some(BTreeSet::from(["ucsf".to_owned()])),
                ),
            ],
        );
        assert!(changed);
        assert_eq!(authority.keys().collect::<Vec<_>>(), ["cdw"]);

        // Only gptr under either name: nothing to learn, nothing to write.
        assert!(!raise_entries(
            &mut authority,
            [("gptr".to_owned(), "gptr".to_owned(), None)],
        ));
    }
}
