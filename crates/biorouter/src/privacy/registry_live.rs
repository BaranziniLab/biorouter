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
    let mut changed = false;
    for (registry_id, extension_name, affiliation) in entries {
        changed |= raise_one(&mut authority.extensions, registry_id, affiliation.clone());
        changed |= raise_one(&mut authority.extensions, extension_name, affiliation);
    }
    if changed {
        persist(&mut authority)?;
    }
    Ok(())
}

pub(crate) fn resolve(identities: &[String]) -> Option<ExtensionAffiliation> {
    let authority = AUTHORITY.read().unwrap_or_else(PoisonError::into_inner);
    let mut matched = false;
    let mut restriction: Option<BTreeSet<String>> = None;
    for identity in identities {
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
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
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
fn persist_at(path: &Path, authority: &mut PrivateAuthority) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "private authority path has no parent".to_owned())?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let mut merged = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<PrivateAuthority>(&bytes).ok())
        .unwrap_or_default();
    for (identity, affiliation) in &authority.extensions {
        raise_one(
            &mut merged.extensions,
            identity.clone(),
            affiliation.clone(),
        );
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
}
