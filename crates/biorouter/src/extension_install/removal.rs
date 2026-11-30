//! Cleanup shared by configuration, package removal and the command line.

use crate::agents::ExtensionConfig;
use crate::config::extension_renames::raw_configured_keys;
use crate::config::extensions::{entry_for_removal, remove_stored_extension_if_matches};
use crate::config::PermissionManager;
use crate::session::SessionManager;
use anyhow::{bail, Result};

/// Explicit removal keeps permission and roster cleanup separate from an
/// install transaction's rollback, which must preserve the previous install.
pub async fn remove_configured_extension(
    name: &str,
    sessions: &SessionManager,
    purge_files: bool,
) -> Result<bool> {
    let entry = entry_for_removal(name)?;
    let purge_files = purge_files && entry.is_some();
    remove_selected(name, sessions, entry, purge_files).await
}

/// A bundle can exist on disk even when its configuration has already gone.
pub async fn uninstall_package(name: &str, sessions: &SessionManager) -> Result<()> {
    remove_selected(name, sessions, entry_for_removal(name)?, true).await?;
    Ok(())
}

async fn remove_selected(
    name: &str,
    sessions: &SessionManager,
    entry: Option<crate::config::ExtensionEntry>,
    purge_files: bool,
) -> Result<bool> {
    let staged = if purge_files {
        stage_bundle(name)?
    } else {
        None
    };
    let removed = if let Some(entry) = &entry {
        let key = entry.config.key();
        match remove_stored_extension_if_matches(&key, entry) {
            Ok(Some(_)) => true,
            result => {
                let error = result.err().map(anyhow::Error::from).unwrap_or_else(|| {
                    anyhow::anyhow!("The extension configuration changed before removal")
                });
                if let Some((target, staging)) = staged {
                    let retained = staging.keep();
                    let package = retained.join("package");
                    if matches!(std::fs::symlink_metadata(&target), Err(ref e) if e.kind() == std::io::ErrorKind::NotFound)
                        && std::fs::rename(&package, &target).is_ok()
                    {
                        std::fs::remove_dir(&retained)?;
                    } else {
                        bail!(
                            "{error}. Package files were preserved at {}",
                            package.display()
                        );
                    }
                }
                return Err(error);
            }
        }
    } else {
        false
    };
    let key = entry
        .as_ref()
        .map(|entry| entry.config.key())
        .unwrap_or_else(|| crate::config::extensions::name_to_key(name));
    let display = entry
        .map(|entry| entry.config.name())
        .unwrap_or_else(|| name.to_owned());
    let (_, mut problems) = finish_extension_removal(sessions, &display, &key).await;
    if let Some((_, staged)) = staged {
        let path = staged.path().to_path_buf();
        if let Err(error) = staged.close() {
            problems.push(format!(
                "could not discard staged package at {}: {error}",
                path.display()
            ));
        }
    }
    if !problems.is_empty() {
        bail!("Extension removal cleanup failed: {}", problems.join(", "));
    }
    Ok(removed)
}

fn stage_bundle(name: &str) -> Result<Option<(std::path::PathBuf, tempfile::TempDir)>> {
    super::brxt::validate_extension_name(name)?;
    let root = super::brxt::extensions_root();
    let target = root.join(name);
    anyhow::ensure!(
        target.parent() == Some(root.as_path()),
        "Invalid extension name"
    );
    match std::fs::symlink_metadata(&target) {
        Ok(_) => {
            let staged = tempfile::Builder::new()
                .prefix(".uninstall-")
                .tempdir_in(root)?;
            std::fs::rename(&target, staged.path().join("package"))?;
            Ok(Some((target, staged)))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(crate) async fn finish_extension_removal(
    sessions: &SessionManager,
    name: &str,
    key: &str,
) -> (usize, Vec<String>) {
    let configured = match raw_configured_keys() {
        Ok(keys) => keys,
        Err(error) => {
            return (
                0,
                vec![format!("could not read remaining extension ids: {error}")],
            )
        }
    };
    if configured.iter().any(|id| id == key) {
        return (0, Vec::new());
    }
    let choices = PermissionManager::instance().remove_extension_choices(key, &configured);
    let (updated, mut problems) =
        prune_extension_from_sessions(sessions, name, key, &configured).await;
    if let Err(error) = choices {
        problems.push(format!("could not update tool permissions: {error}"));
    }
    (updated, problems)
}

/// Drop `config_key` from every stored session roster that still names it.
///
/// ⚠ **Without this the uninstall is not finished, and the symptom appears
/// somewhere else entirely.** A session's `enabled_extensions.v0` holds whole
/// `ExtensionConfig`s, and `Agent::load_extensions_from_session` spawns each one
/// on resume — so an old chat reopened after the package directory is gone tries
/// to launch a deleted server and logs a load failure that looks like a broken
/// extension rather than a removed one.
///
/// Best-effort by design, and it runs AFTER the package is definitively gone:
/// pruning is cleanup of dangling references, so a partial sweep leaves exactly
/// the state that existed before the tool was written, not a half-removed
/// extension. What could not be pruned is reported rather than swallowed.
///
/// No chat moves under "Last activity" for it (R-30, coordinator ruling 16):
/// the uninstall is something the person did to the machine, not to any of the
/// chats it sweeps, so every write runs inside
/// [`crate::session::activity::housekeeping`] and leaves `updated_at` alone.
pub(crate) async fn prune_extension_from_sessions(
    session_manager: &SessionManager,
    extension_name: &str,
    config_key: &str,
    still_configured: &[String],
) -> (usize, Vec<String>) {
    use crate::config::extension_renames::current_key;
    use crate::session::extension_data::{EnabledExtensionsState, ExtensionState};

    // A roster saved before the extension was renamed names it by its old id,
    // and is read raw here (the rewrite below keeps every other entry exactly
    // as stored), so each side is compared by its current id. Unless another
    // id of the extension is still configured: both ids installed is a
    // conflict the rename move leaves alone, and removing one of them must
    // leave the other in every saved chat, so each side is compared exactly.
    //
    // ⚠ And while another id stays configured, only a roster that holds BOTH
    // ids loses the removed one. A chat saved before the rename names the
    // original install by its old id; when an older build reinstalled that id
    // beside the moved install and the person removes the second install, the
    // old chat's entry is not the removed install's, and once one id is left
    // it loads as the current id, the install it was saved with.
    let removed_key = config_key;
    let config_key = current_key(config_key);
    let ids = crate::config::extension_renames::all_keys(config_key);
    let other_id_configured = ids
        .iter()
        .any(|id| *id != removed_key && still_configured.iter().any(|key| key == id));
    let roster_names_it = |roster: &[ExtensionConfig], config: &ExtensionConfig| {
        if other_id_configured {
            config.key() == removed_key
                && roster.iter().any(|other| {
                    let key = other.key();
                    key != removed_key && ids.iter().any(|id| *id == key)
                })
        } else {
            current_key(&config.key()) == config_key
        }
    };
    // For a renamed extension the prefilter looks for each id it has had,
    // since a roster may spell any of them. Any other extension has one id and
    // is looked for by its name, exactly as before.
    let mut needles = vec![extension_name.to_owned()];
    if ids.len() > 1 {
        for id in &ids {
            if !needles.iter().any(|needle| needle == id) {
                needles.push((*id).to_owned());
            }
        }
    }
    let mut candidates: Vec<String> = Vec::new();
    for needle in &needles {
        match session_manager.sessions_mentioning_extension(needle).await {
            Ok(found) => {
                for session_id in found {
                    if !candidates.contains(&session_id) {
                        candidates.push(session_id);
                    }
                }
            }
            Err(error) => return (0, vec![format!("could not scan sessions: {error}")]),
        }
    }

    let mut updated = 0_usize;
    let mut problems = Vec::new();
    for session_id in candidates {
        let value = match session_manager
            .get_extension_state(
                &session_id,
                EnabledExtensionsState::EXTENSION_NAME,
                EnabledExtensionsState::VERSION,
            )
            .await
        {
            Ok(Some(value)) => value,
            Ok(None) => continue,
            Err(error) => {
                problems.push(format!("{session_id}: {error}"));
                continue;
            }
        };
        let state = match serde_json::from_value::<EnabledExtensionsState>(value) {
            Ok(state) => state,
            Err(error) => {
                problems.push(format!("{session_id}: {error}"));
                continue;
            }
        };
        let holds_it = state
            .extensions
            .iter()
            .any(|config| roster_names_it(&state.extensions, config));
        // The `LIKE` is a prefilter over one JSON column shared by every
        // per-session extension, so most candidates hold no roster entry at
        // all. Skipping them keeps the sweep from rewriting rows it has no
        // reason to touch: `update_extension_state` always writes, even inside
        // the housekeeping scope below, which only spares `updated_at`.
        if !holds_it {
            continue;
        }
        let result =
            crate::session::activity::housekeeping(session_manager.update_extension_state(
                &session_id,
                EnabledExtensionsState::EXTENSION_NAME,
                EnabledExtensionsState::VERSION,
                |current| {
                    let mut state = current
                        .map(|value| {
                            serde_json::from_value::<EnabledExtensionsState>(value.clone())
                        })
                        .transpose()?
                        .unwrap_or_else(|| EnabledExtensionsState::new(Vec::new()));
                    let roster = state.extensions.clone();
                    state
                        .extensions
                        .retain(|config| !roster_names_it(&roster, config));
                    state.to_value()
                },
            ))
            .await;
        match result {
            Ok(Some(_)) => updated += 1,
            // The session was deleted between the scan and the write. Nothing
            // to prune and nothing to report.
            Ok(None) => {}
            Err(error) => problems.push(format!("{session_id}: {error}")),
        }
    }
    (updated, problems)
}
