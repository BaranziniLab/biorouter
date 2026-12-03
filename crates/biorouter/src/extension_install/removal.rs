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
    let _lease = super::transaction::acquire_package_lease(name)?;
    let Some(entry) = entry_for_removal(name)? else {
        let key = crate::config::extensions::name_to_key(name);
        if cleanup_pending(&key)? {
            complete_cleanup(sessions, name, &key).await?;
            return Ok(true);
        }
        return Ok(false);
    };
    remove_selected(name, sessions, Some(entry), purge_files).await
}

/// A bundle can exist on disk even when its configuration has already gone.
pub async fn uninstall_package(name: &str, sessions: &SessionManager) -> Result<()> {
    let _lease = super::transaction::acquire_package_lease(name)?;
    remove_selected(name, sessions, entry_for_removal(name)?, true).await?;
    Ok(())
}

async fn remove_selected(
    name: &str,
    sessions: &SessionManager,
    entry: Option<crate::config::ExtensionEntry>,
    purge_files: bool,
) -> Result<bool> {
    let key = entry
        .as_ref()
        .map(|entry| entry.config.key())
        .unwrap_or_else(|| crate::config::extensions::name_to_key(name));
    let recorded_here = entry.is_some() && !cleanup_pending(&key)?;
    if recorded_here {
        mark_cleanup(&key)?;
    }
    let staged = if purge_files {
        match stage_bundle(name, entry.as_ref()) {
            Ok(staged) => staged,
            Err(error) => {
                if recorded_here {
                    clear_cleanup(&key)?;
                }
                return Err(error);
            }
        }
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
                let marker = recorded_here.then(|| clear_cleanup(&key)).transpose();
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
                marker?;
                return Err(error);
            }
        }
    } else {
        false
    };
    let display = entry
        .map(|entry| entry.config.name())
        .unwrap_or_else(|| name.to_owned());
    let mut problems = Vec::new();
    if removed || cleanup_pending(&key)? {
        if let Err(error) = complete_cleanup(sessions, &display, &key).await {
            problems.push(error.to_string());
        }
    }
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

// A retry may clean only an installation whose removal was actually begun.
// The marker has no endpoint, environment, permission or credential contents.
fn cleanup_marker(key: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    crate::config::paths::Paths::in_config_dir("extension-removal-cleanup")
        .join(format!("{:x}", Sha256::digest(key.as_bytes())))
}

fn cleanup_pending(key: &str) -> std::io::Result<bool> {
    cleanup_marker(key).try_exists()
}

fn mark_cleanup(key: &str) -> std::io::Result<()> {
    let path = cleanup_marker(key);
    std::fs::create_dir_all(path.parent().expect("marker has a parent"))?;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?
        .sync_all()
}

fn clear_cleanup(key: &str) -> std::io::Result<()> {
    match std::fs::remove_file(cleanup_marker(key)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

async fn complete_cleanup(sessions: &SessionManager, name: &str, key: &str) -> Result<()> {
    let (_, problems) = finish_extension_removal(sessions, name, key).await;
    if !problems.is_empty() {
        bail!("{}", problems.join(", "));
    }
    clear_cleanup(key)?;
    Ok(())
}

fn stage_bundle(
    name: &str,
    entry: Option<&crate::config::ExtensionEntry>,
) -> Result<Option<(std::path::PathBuf, tempfile::TempDir)>> {
    super::brxt::validate_extension_name(name)?;
    let root = super::brxt::extensions_root();
    let root = match root.canonicalize() {
        Ok(root) => root,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let configured: Vec<_> =
        crate::config::extensions::stored_extension_entries(crate::config::Config::global())?
            .into_values()
            .collect();
    let target = if let Some(entry) = entry {
        let Some(target) = crate::agents::extension_manager_extension::removal_install_dir(
            &entry.config.key(),
            &entry.config,
            Some(&root),
            &configured,
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))?
        else {
            return Ok(None);
        };
        target
    } else {
        root.join(name)
    };
    anyhow::ensure!(
        target.parent() == Some(root.as_path()),
        "Invalid extension name"
    );
    match std::fs::symlink_metadata(&target) {
        Ok(_) => {
            if entry.is_none() {
                let canonical_target = target.canonicalize().unwrap_or_else(|_| target.clone());
                if let Some(owner) = configured
                    .iter()
                    .find(|row| references_package(&row.config, &canonical_target))
                {
                    bail!(
                        "The package is used by configuration '{}'. Remove it using that id.",
                        owner.config.key()
                    );
                }
            }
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

pub(crate) fn references_package(config: &ExtensionConfig, package: &std::path::Path) -> bool {
    matches!(config, ExtensionConfig::Stdio { args, .. } if args.iter().any(|arg| {
        std::fs::canonicalize(arg).ok().as_deref() == Some(package)
    }))
}

pub(crate) async fn finish_extension_removal(
    sessions: &SessionManager,
    name: &str,
    key: &str,
) -> (usize, Vec<String>) {
    if let Err(error) = mark_cleanup(key) {
        return (
            0,
            vec![format!(
                "Could not record unfinished extension cleanup: {error}"
            )],
        );
    }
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
        return (
            0,
            clear_cleanup(key)
                .err()
                .map(|error| error.to_string())
                .into_iter()
                .collect(),
        );
    }
    let choices = PermissionManager::instance().remove_extension_choices(key, &configured);
    let (updated, mut problems) =
        prune_extension_from_sessions(sessions, name, key, &configured).await;
    if let Err(error) = choices {
        problems.push(format!("could not update tool permissions: {error}"));
    }
    if problems.is_empty() {
        if let Err(error) = clear_cleanup(key) {
            problems.push(format!("Could not finish extension cleanup: {error}"));
        }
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
    let family = crate::config::extension_renames::family_keys(config_key);
    let siblings: Vec<_> = family
        .into_iter()
        .filter(|id| *id != config_key && still_configured.iter().any(|key| key == id))
        .collect();
    let survivor = match siblings.as_slice() {
        [id] => match entry_for_removal(id) {
            Ok(Some(entry)) => Some(entry),
            Ok(None) => {
                return (
                    0,
                    vec![
                        "The surviving extension changed before its saved rosters could be checked"
                            .to_owned(),
                    ],
                )
            }
            Err(error) => {
                return (
                    0,
                    vec![format!("Could not read the surviving extension: {error}")],
                )
            }
        },
        _ => None,
    };
    prune_extension_from_sessions_with_survivor(
        session_manager,
        extension_name,
        config_key,
        still_configured,
        survivor.as_ref().map(|entry| &entry.config),
    )
    .await
}

async fn sessions_mentioning_any_extension(
    session_manager: &SessionManager,
    extension_name: &str,
    ids: &[&str],
) -> Result<Vec<String>> {
    // For a renamed extension the prefilter looks for each id it has had,
    // since a roster may spell any of them. Any other extension has one id and
    // is looked for by its name, exactly as before.
    let mut needles = vec![extension_name.to_owned()];
    if ids.len() > 1 {
        for id in ids {
            if !needles.iter().any(|needle| needle == id) {
                needles.push((*id).to_owned());
            }
        }
    }
    let mut candidates = Vec::new();
    for needle in &needles {
        for session_id in session_manager
            .sessions_mentioning_extension(needle)
            .await?
        {
            if !candidates.contains(&session_id) {
                candidates.push(session_id);
            }
        }
    }
    Ok(candidates)
}

pub(crate) async fn prune_extension_from_sessions_with_survivor(
    session_manager: &SessionManager,
    extension_name: &str,
    config_key: &str,
    still_configured: &[String],
    survivor: Option<&ExtensionConfig>,
) -> (usize, Vec<String>) {
    use crate::config::extension_renames::current_key;
    use crate::session::extension_data::{EnabledExtensionsState, ExtensionState};

    let removed_key = config_key;
    let config_key = current_key(config_key);
    let ids = crate::config::extension_renames::family_keys(config_key);
    let other_id_configured = ids
        .iter()
        .any(|id| *id != removed_key && still_configured.iter().any(|key| key == id));
    let roster_names_it = |roster: &[ExtensionConfig], config: &ExtensionConfig| {
        if !other_id_configured {
            return current_key(&config.key()) == config_key;
        }
        if config.key() != removed_key {
            return false;
        }
        let paired = roster
            .iter()
            .any(|other| other.key() != removed_key && ids.contains(&other.key().as_str()));
        paired
            || !survivor.is_some_and(|survivor| {
                crate::config::extension_renames::same_installation(config, survivor)
            })
    };
    let candidates =
        match sessions_mentioning_any_extension(session_manager, extension_name, &ids).await {
            Ok(candidates) => candidates,
            Err(error) => return (0, vec![format!("could not scan sessions: {error}")]),
        };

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
