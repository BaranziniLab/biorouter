//! `/skills/*` — the canonical skill catalog, and per-conversation skill state.
//!
//! # Why these routes exist (#113)
//!
//! The composer's skill menu used to answer both questions itself. It walked
//! the filesystem over its own list of three roots, and on a per-chat toggle it
//! wrote a `Map` in React state and raised a toast saying the skill was
//! "enabled for this chat". Nothing left the renderer: no request, no
//! `extension_data` write, no catalog refresh, no live agent. The switch moved,
//! the toast was green, and the next turn saw exactly the skills it saw before.
//!
//! A success toast that reports intent rather than confirmed state is worse
//! than no control at all, so the composer now goes through here, and the
//! handler's answer — not the click — is what moves the switch.
//!
//! # The three properties these handlers are built around
//!
//! **One catalog, served, not re-derived.** [`biorouter::agents::skill_catalog`]
//! enumerates the roots (all seven kinds, including
//! `~/.config/biorouter/extensions/<name>/skills`, which the renderer's own
//! scanner omitted), discovers the skills, and composes machine-wide with
//! per-session state. This route hands that over verbatim. There is no second
//! interpretation on the interface side; that separation was root cause 2.
//!
//! **A mutation is persisted before it is reported.**
//! [`biorouter::agents::session_skills::apply`] writes
//! `workspace_skills/v1` inside one transaction, and only then is a catalog
//! read back and returned. A failed write is a non-2xx with a message, and the
//! interface restores the switch from it — see `useSkillCatalog.ts`.
//!
//! **The write is never `skills-config.json`.** That file is the machine-wide
//! preference shared with `biorouter skill enable/disable` and every other
//! window; a per-chat toggle that touched it would change every other
//! conversation. The scoping rule is stated once, in `session_skills.rs`, and
//! this route is bound by it.
//!
//! # Why there is no `X-User-Action` gate
//!
//! Proof-of-user exists for raises the *model* must not perform on its own
//! (privacy Gate C's cross-affiliation grant). Enabling a skill in your own
//! chat is not one: it grants nothing the machine-wide catalog did not already
//! contain, it is scoped to a single conversation, and the model already has a
//! sanctioned route to the same state through `workspace_set_tools`. Requiring
//! the proof would also break browser access outright — `biorouter serve`
//! spawns the daemon with `Stdio::null()`, so no digest is ever installed
//! (`docs/deployment/serve-decisions.md`, SD-1). The secret-key middleware
//! guards these routes exactly as it guards `/config` and `/sessions`.
//!
//! # The skill update routes are the exception
//!
//! `/skills/updates/*` (`docs/extensions/skill-updates.md`) reads state and
//! runs global checks under the secret alone, because a check without a person does
//! nothing the daemon's own schedule would not, under the same deferral for a
//! running turn. A selected check waits for leases and acts immediately, so
//! it requires proof of a person even though it holds edits. Applying over a
//! person's edited copy, switching it, stopping
//! or resuming updates, restoring a backup and marking a notice shown overwrite
//! or pin a person's content, so they ask what package removal asks
//! (`shell::package_removal_allowed`): the user-action proof on a daemon that
//! holds a key, or the person in the served page on a keyless `biorouter
//! serve` daemon (SD-21).

use std::sync::Arc;

use axum::{
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use biorouter::agents::session_skills::{self, SessionSkillOverride};
use biorouter::agents::skill_catalog::{self, CatalogView, PackageSummary};
use biorouter::agents::skill_package::receipt::{Door, UpdatesMode};
use biorouter::agents::skill_package::update::{
    self as skill_update, HistoryLine, NoticeSurface, RunMode, RunReport, SkillNotice,
    SkillUpdatesOverview, UpdateEnv,
};
use biorouter::agents::skill_package::{
    self, pending, ImportPlan, ImportPreview, ImportSource, InstalledPackage,
};
use biorouter::catalog::CatalogEvents;
use biorouter::session::SessionManager;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::routes::shell::TokenlessServedPackageRemoval;
use crate::state::AppState;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SkillCatalogQuery {
    /// Compose the machine-wide catalog with this conversation's override.
    /// Omit for the machine-wide view — what a new chat would start with.
    pub session_id: Option<String>,
    /// Rescan the filesystem before answering, instead of reusing the cached
    /// snapshot. The interface sets this after an install it did not perform
    /// itself (a marketplace click, a `.brxt` drop) and after a `CatalogChanged`
    /// notice, since a change made by another process may land inside the
    /// snapshot's one-second mtime window.
    #[serde(default)]
    pub refresh: bool,
}

/// Add and remove are applied to **this** conversation only.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSkillsRequest {
    pub session_id: String,
    /// The `choice` of each skill or bundle to enable for this conversation,
    /// even where the machine-wide preference has it off. A bundle's switch
    /// also clears its members' own entries.
    #[serde(default)]
    pub add: Vec<String>,
    /// The `choice` of each skill or bundle to disable for this conversation,
    /// even where the machine-wide preference has it on. A links bundle also
    /// saves each member's own choice, so they stay off if the group goes.
    #[serde(default)]
    pub remove: Vec<String>,
}

/// The catalog after the write, plus the override that produced it.
///
/// Returning the whole catalog rather than an acknowledgement is deliberate: it
/// is what lets the interface render confirmed state instead of the optimistic
/// state it just guessed, and it collapses the toggle-then-refetch race that
/// two concurrent toggles would otherwise lose.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SessionSkillsResponse {
    pub catalog: CatalogView,
    /// The persisted `workspace_skills/v1` value, echoed so a caller can tell a
    /// per-chat deviation from a machine-wide default without re-deriving it.
    pub session_add: Vec<String>,
    pub session_remove: Vec<String>,
    /// One sentence per old name the request used: it was saved under what
    /// replaced it, or its replacement is not installed (J-P06,
    /// `skill_redirects::Redirect::notice`). Absent when there is none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
}

async fn override_for(
    session_manager: &SessionManager,
    session_id: Option<&str>,
) -> Result<SessionSkillOverride, (StatusCode, String)> {
    let Some(session_id) = session_id else {
        return Ok(SessionSkillOverride::default());
    };
    session_skills::for_session(session_manager, session_id)
        .await
        .map_err(|e| {
            // Fail CLOSED, exactly as the extension's dispatch does: answering
            // from the machine-wide view would show every skill this
            // conversation had revoked as enabled.
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("could not read this conversation's skill state: {e:#}"),
            )
        })
}

/// The canonical catalog: every root, every skill, every bundle, and the
/// composed enablement for one conversation.
#[utoipa::path(
    get,
    path = "/skills/catalog",
    params(SkillCatalogQuery),
    responses(
        (status = 200, description = "The catalog", body = CatalogView),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 500, description = "This conversation's skill state is unreadable"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn skill_catalog_handler(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SkillCatalogQuery>,
) -> Result<Json<CatalogView>, (StatusCode, String)> {
    let over = override_for(state.session_manager(), query.session_id.as_deref()).await?;
    let catalog = if query.refresh {
        skill_catalog::refresh()
    } else {
        skill_catalog::current()
    };
    Ok(Json(catalog.view(&over)))
}

/// Enable or disable skills for one conversation, and hand back what the model
/// will see on its next turn.
#[utoipa::path(
    post,
    path = "/skills/session",
    request_body = SessionSkillsRequest,
    responses(
        (status = 200, description = "Applied", body = SessionSkillsResponse),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 403, description = "Refused by a privacy boundary: `sessionId` names a chat \
                                      this caller may not reach, answered with the same refusal, \
                                      word for word, that `GET /sessions/{session_id}` gives \
                                      (body = plain text)"),
        (status = 404, description = "No such conversation"),
        (status = 500, description = "The override could not be persisted"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn set_session_skills(
    State(state): State<Arc<AppState>>,
    // Before `Json`, which consumes the body and must be last.
    headers: axum::http::HeaderMap,
    Json(request): Json<SessionSkillsRequest>,
) -> Result<Json<SessionSkillsResponse>, (StatusCode, String)> {
    // Issue #56, QA 2026-09-10 (F0's sweep). Enabling a skill in a chat puts its
    // instructions into that chat's next turn — a write into the chat — so a
    // caller the read refuses may not do it. Asked first, before the request is
    // validated against anything the chat holds.
    crate::routes::session_reach::session_reach(
        state.session_manager(),
        &request.session_id,
        &headers,
    )
    .await
    .map_err(|refusal| (refusal.status, refusal.message.to_string()))?;
    if request.add.is_empty() && request.remove.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            "name at least one skill to add or remove".to_string(),
        ));
    }

    // J-P06: a switch named by a superseded name is saved under its installed
    // replacement, so the old row and the new one move together. Each entry is
    // a catalog `choice`; a bundle's switch clears its members' own entries,
    // which would otherwise beat it.
    let (write, notices) = skill_catalog::current().session_switches(&request.add, &request.remove);
    let over = session_skills::apply_clearing(
        state.session_manager(),
        &request.session_id,
        &write.clear,
        &write.add,
        &write.remove,
    )
    .await
    .map_err(|e| {
        // `apply` reports a missing session as an error rather than a silent
        // grant, and that case is the caller's mistake, not the daemon's.
        let missing = format!("{e:#}").contains("not found");
        let status = if missing {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        (status, format!("{e:#}"))
    })?;

    // Read the catalog only after the write committed, so what comes back is
    // confirmed state rather than the optimistic answer the caller already has.
    let catalog = skill_catalog::current();
    Ok(Json(SessionSkillsResponse {
        catalog: catalog.view(&over),
        session_add: over.add,
        session_remove: over.remove,
        notices,
    }))
}

/// Rescan the filesystem and publish a new catalog to every live conversation.
///
/// The endpoint an install calls — a marketplace skill, a dropped `.zip`, a
/// `.brxt` extension whose `skills/` subdirectory becomes a new root, or
/// worktree 4's `CatalogChanged` notice. It rescans unconditionally rather than
/// consulting mtimes, because the caller already knows something changed.
#[utoipa::path(
    post,
    path = "/skills/refresh",
    params(SkillCatalogQuery),
    responses(
        (status = 200, description = "The freshly scanned catalog", body = CatalogView),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 500, description = "This conversation's skill state is unreadable"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn refresh_skill_catalog(
    State(state): State<Arc<AppState>>,
    Query(query): Query<SkillCatalogQuery>,
) -> Result<Json<CatalogView>, (StatusCode, String)> {
    let over = override_for(state.session_manager(), query.session_id.as_deref()).await?;
    Ok(Json(skill_catalog::refresh().view(&over)))
}

pub fn routes(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/skills/catalog", get(skill_catalog_handler))
        .route("/skills/session", post(set_session_skills))
        .route("/skills/refresh", post(refresh_skill_catalog))
        .route("/skills/packages/preview", post(preview_skill_package))
        .route("/skills/packages/install", post(install_skill_package))
        .route("/skills/packages/remove", post(remove_skill_package))
        .route("/skills/updates", get(skill_updates_status))
        .route("/skills/updates/history", get(skill_update_history))
        .route("/skills/updates/check", post(check_skill_updates))
        .route(
            "/skills/updates/check-selected",
            post(check_selected_skill_updates),
        )
        .route("/skills/updates/notices", get(skill_update_notices))
        .route(
            "/skills/updates/notices/claim",
            post(claim_skill_update_notices),
        )
        .route("/skills/updates/apply", post(apply_skill_updates))
        .route("/skills/updates/settings", post(set_skill_update_settings))
        .route("/skills/updates/restore", post(restore_skill_backup))
        .route("/skills/updates/backups/delete", post(delete_skill_backups))
        .with_state(state)
}

#[cfg(test)]
mod tests {

    /// The per-chat write must never reach the machine-wide preference file.
    /// Stated as a source assertion because the handler's own body is where the
    /// mistake would be made, and a behavioural test would need the developer's
    /// real `~/.config/biorouter` to prove a negative about it.
    #[test]
    fn the_session_handler_writes_only_the_session_row() {
        let src = include_str!("skills.rs");
        let body = crate::routes::body_of(
            src,
            "async fn set_session_skills(\n    State(state): State<Arc<AppState>>,",
        );
        assert!(
            body.contains("session_skills::apply_clearing("),
            "the persisted write is `session_skills::apply_clearing`"
        );
        assert!(
            !body.contains("skills-config.json"),
            "a per-chat toggle must not touch the machine-wide preference file"
        );
        // Negative control: the extractor stopped inside this handler and did
        // not run on to the refresh handler next door.
        assert!(!body.contains("fn refresh_skill_catalog"));
    }

    /// What the catalog shows as `removal: none` (one link of a links bundle,
    /// a plugin folder outside Biorouter's own root) is refused at this door
    /// before anything is removed, with 409, and a refusal the removal itself
    /// raises is a 409 too, never "not found". The behaviour is pinned by
    /// `a_folder_biorouter_does_not_delete_is_refused_by_the_route`.
    #[test]
    fn a_folder_biorouter_does_not_delete_is_refused_before_the_removal() {
        let src = include_str!("skills.rs");
        let body = crate::routes::body_of(
            src,
            "pub async fn remove_skill_package(\n    State(state): State<Arc<AppState>>,",
        );
        let refusal = body
            .find("skill_package::removal_refusal(")
            .expect("the shared refusal is in the handler");
        let removal = body
            .find("remove_keeping_choices(")
            .expect("the removal is in the handler");
        assert!(refusal < removal, "refused before anything is removed");
        assert!(body
            .get(refusal..removal)
            .is_some_and(|between| between.contains("StatusCode::CONFLICT")));
        let mapped = body
            .find("RemovalRefusal")
            .expect("the removal's own refusal is mapped");
        assert!(body
            .get(mapped..)
            .is_some_and(|after| after.contains("StatusCode::CONFLICT")));
    }

    /// Reading the catalog back *after* the write is what makes the response
    /// confirmed state rather than the caller's optimistic guess.
    #[test]
    fn the_catalog_is_read_after_the_write_not_before() {
        let src = include_str!("skills.rs");
        let body = crate::routes::body_of(
            src,
            "async fn set_session_skills(\n    State(state): State<Arc<AppState>>,",
        );
        let write = body
            .find("session_skills::apply_clearing(")
            .expect("write present");
        let read = body
            .find("let catalog = skill_catalog::current();")
            .expect("read present");
        assert!(write < read, "the write must precede the read");
    }

    /// A delete handler must not take its directory from the caller. The root
    /// comes from the daemon's own enumeration, and a path outside it is
    /// refused rather than resolved.
    #[test]
    fn the_remove_handler_chooses_its_root_from_the_catalogs_own_list() {
        let src = include_str!("skills.rs");
        let body = crate::routes::body_of(
            src,
            "pub async fn remove_skill_package(\n    State(state): State<Arc<AppState>>,",
        );
        assert!(
            body.contains("skill_catalog::roots()"),
            "the root set comes from the catalog"
        );
        assert!(
            body.contains("is not one of this machine's skill directories"),
            "an unknown root is refused, not resolved"
        );
        assert!(
            !body.contains("PathBuf::from(requested)"),
            "a caller-supplied path must never become the delete target"
        );
    }

    /// An install or a removal through these routes moves the catalog revision,
    /// which is how every OTHER window learns of it. The agent's own tool
    /// published and these routes did not, so a package installed from Settings
    /// in one window stayed installable in a Browse skills dialog open in
    /// another — which then installed it again, over the first, and announced a
    /// replacement as a new install.
    #[tokio::test]
    async fn an_http_install_and_removal_are_published_to_every_window() {
        use biorouter::catalog::{CatalogChangeReason, CatalogEntryChange, CatalogEvents};
        use std::io::Write;

        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let sandbox = tempfile::tempdir().unwrap();
        // Pins the install root to this directory for the whole test: the
        // routes resolve it from `BIOROUTER_PATH_ROOT` on every call.
        let _env = crate::test_sandbox::relocate_path_root(sandbox.path());

        let name = "http-install-publish-probe";
        let archive = sandbox.path().join(format!("{name}.zip"));
        {
            let mut writer = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
            writer
                .start_file(
                    format!("{name}/SKILL.md"),
                    zip::write::SimpleFileOptions::default(),
                )
                .unwrap();
            writer
                .write_all(
                    format!("---\nname: {name}\ndescription: probe\n---\n\nBody.\n").as_bytes(),
                )
                .unwrap();
            writer.finish().unwrap();
        }
        let request = || super::ImportRequest {
            registry_id: None,
            url: None,
            file_path: Some(archive.to_string_lossy().into_owned()),
            reference: None,
            plan_id: None,
            choice: None,
            components: Vec::new(),
        };

        let events = CatalogEvents::global();
        // Other tests in this binary publish too; keep only this package's rows.
        let published_since = |since: u64| {
            events
                .since(since)
                .changes
                .into_iter()
                .filter_map(|change| {
                    let row = change.skills.iter().find(|skill| skill.id == name)?;
                    Some((change.reason, row.change))
                })
                .collect::<Vec<_>>()
        };

        let before = events.revision();
        let axum::Json(first) = super::install_skill_package(axum::Json(request()))
            .await
            .expect("the first install lands");
        assert!(matches!(
            first,
            super::ImportResult::Installed { ref installed, .. } if !installed[0].replaced
        ));
        assert_eq!(
            published_since(before),
            vec![(CatalogChangeReason::Install, CatalogEntryChange::Added)]
        );

        let before = events.revision();
        let axum::Json(again) = super::install_skill_package(axum::Json(request()))
            .await
            .expect("the reinstall lands");
        assert!(matches!(
            again,
            super::ImportResult::Installed { ref installed, .. } if installed[0].replaced
        ));
        assert_eq!(
            published_since(before),
            vec![(CatalogChangeReason::Update, CatalogEntryChange::Updated)]
        );

        let before = events.revision();
        let axum::Json(removed) = super::remove_skill_package(
            axum::extract::State(crate::state::AppState::new().await.unwrap()),
            axum::Json(super::RemovePackageRequest {
                id: name.to_string(),
                source_root: None,
            }),
        )
        .await
        .expect("the removal lands");
        assert_eq!(removed.package.id, name);
        // The reinstall kept the copy it replaced, which has no receipt to say
        // it was not edited.
        assert_eq!(removed.kept_saved_copies, 1);
        assert_eq!(
            published_since(before),
            vec![(CatalogChangeReason::Uninstall, CatalogEntryChange::Removed)]
        );
    }

    /// The removal reply says which saved copies of the person's edits it kept,
    /// in the words the desktop, the terminal and the agent's card use.
    #[tokio::test]
    async fn the_removal_reply_says_which_saved_copies_are_kept() {
        use biorouter::agents::skill_package::backup::{
            self, BackupMeta, BackupReason, VersionDigest,
        };

        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let sandbox = tempfile::tempdir().unwrap();
        let _env = crate::test_sandbox::relocate_path_root(sandbox.path());
        let root = biorouter::agents::skill_package::install::install_root();
        std::fs::create_dir_all(root.join("edited")).unwrap();
        std::fs::write(
            root.join("edited/SKILL.md"),
            "---\nname: edited\ndescription: a skill\n---\n\nbody\n",
        )
        .unwrap();
        for (name, routine) in [
            ("20261101T000000Z-changed", false),
            ("20261102T000000Z-update", true),
        ] {
            let folder = backup::backup_root(&root).join("edited").join(name);
            std::fs::create_dir_all(folder.join(backup::TREE)).unwrap();
            std::fs::write(folder.join(backup::TREE).join("SKILL.md"), "a copy\n").unwrap();
            let reason = if routine {
                BackupReason::Update
            } else {
                BackupReason::Changed
            };
            backup::write_meta(
                &folder,
                &BackupMeta {
                    reason,
                    from: VersionDigest::default(),
                    to: VersionDigest::default(),
                    registry_id: Some("edited".to_string()),
                    routine,
                    time: "2026-11-01T00:00:00Z".to_string(),
                },
            )
            .unwrap();
        }
        biorouter::agents::skill_catalog::invalidate();

        let axum::Json(removed) = super::remove_skill_package(
            axum::extract::State(crate::state::AppState::new().await.unwrap()),
            axum::Json(super::RemovePackageRequest {
                id: "edited".to_string(),
                source_root: None,
            }),
        )
        .await
        .expect("the removal lands");
        let reply = serde_json::to_value(&removed).unwrap();
        assert_eq!(reply["id"], "edited", "{reply}");
        assert_eq!(reply["keptSavedCopies"], 1, "{reply}");
        assert_eq!(
            reply["notice"], "1 earlier copy of your edits is kept; delete it on the Skills page.",
            "{reply}"
        );
        assert_eq!(
            backup::list(&backup::backup_root(&root), "edited").len(),
            1,
            "the reply counted a copy that was not kept"
        );
        biorouter::agents::skill_catalog::invalidate();
    }

    /// Every file under `dir`, relative, links not followed: what a refused
    /// removal must leave exactly as it was.
    fn tree_of(dir: &std::path::Path) -> Vec<String> {
        fn walk(base: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                out.push(
                    path.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    walk(base, &path, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    /// The finding this pins: a plugin folder in `~/.claude/skills` (a
    /// `.claude-plugin/plugin.json`, its skills in `skills/`, beside a
    /// `.mcp.json` and a `.env`) showed `removal: none` on the screens while
    /// `POST /skills/packages/remove` deleted the whole folder. The route now
    /// answers 409 and leaves every file, under any spelling of the id that
    /// the removal would read as that folder; one link of a links bundle, and
    /// a skill that came with an installed extension, the same. The rule
    /// stays scoped: a plain skill beside the plugin, and a
    /// plugin folder in Biorouter's own root, are still removed.
    #[tokio::test]
    async fn a_folder_biorouter_does_not_delete_is_refused_by_the_route() {
        use biorouter::agents::skill_catalog::{self, Removal};
        use std::path::Path;

        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let sandbox = tempfile::tempdir().unwrap();
        let home = sandbox.path().join("home");
        let _env = crate::test_sandbox::relocate_path_root_and_home(
            sandbox.path(),
            &home,
            Vec::<(&'static str, Option<String>)>::new(),
        );
        let claude = home.join(".claude/skills");
        let own = biorouter::agents::skill_package::install::install_root();

        let write_skill = |dir: &Path, name: &str| {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(
                dir.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: About {name}.\n---\n\nBody.\n"),
            )
            .unwrap();
        };
        let write_plugin = |dir: &Path, skill: &str| {
            std::fs::create_dir_all(dir.join(".claude-plugin")).unwrap();
            std::fs::write(
                dir.join(".claude-plugin/plugin.json"),
                r#"{"name":"plug","description":"A plugin."}"#,
            )
            .unwrap();
            write_skill(&dir.join("skills").join(skill), skill);
            std::fs::write(dir.join(".mcp.json"), "{}").unwrap();
            std::fs::write(dir.join(".env"), "TOKEN=not-a-real-value\n").unwrap();
        };
        write_plugin(&claude.join("plug"), "plug-notes");
        write_skill(&claude.join("solo"), "solo");
        write_plugin(&own.join("own-plug"), "own-plug-notes");
        let extension = biorouter::config::paths::Paths::config_dir()
            .join("extensions")
            .join("biorouter-office")
            .join("skills");
        write_skill(&extension.join("word"), "word");
        #[cfg(unix)]
        let pen = {
            let pen = sandbox.path().join("pen");
            for member in ["pen", "pen-mail"] {
                write_skill(&pen.join(member), member);
                std::os::unix::fs::symlink(pen.join(member), claude.join(member)).unwrap();
            }
            pen
        };
        skill_catalog::invalidate();

        // What the screens show, so the door below is held to the same answer.
        let view = skill_catalog::current().view(&Default::default());
        let removal_of = |name: &str, root: &Path| {
            view.bundles
                .iter()
                .find(|bundle| bundle.name == name && bundle.source_root == root)
                .map(|bundle| bundle.removal)
        };
        assert_eq!(removal_of("plug", &claude), Some(Removal::None));
        assert_eq!(removal_of("own-plug", &own), Some(Removal::Folder));

        let state = crate::state::AppState::new().await.unwrap();
        let remove = |id: &str, root: Option<&Path>| {
            super::remove_skill_package(
                axum::extract::State(state.clone()),
                axum::Json(super::RemovePackageRequest {
                    id: id.to_string(),
                    source_root: root.map(|root| root.to_string_lossy().into_owned()),
                }),
            )
        };

        let plugin_before = tree_of(&claude.join("plug"));
        assert!(plugin_before.contains(&".mcp.json".to_string()));
        for id in ["plug", "PLUG", "plug/"] {
            let Err((status, text)) = remove(id, Some(&claude)).await else {
                panic!("removing the plugin folder as `{id}` was not refused");
            };
            assert_eq!(status, axum::http::StatusCode::CONFLICT, "{id}: {text}");
            assert!(text.contains("plugin folder"), "{id}: {text}");
        }
        assert_eq!(
            tree_of(&claude.join("plug")),
            plugin_before,
            "a refused removal leaves every file of the plugin folder"
        );
        assert!(
            tree_of(&claude)
                .iter()
                .all(|path| !path.starts_with(".br-")),
            "a refused removal writes nothing in the root: {:?}",
            tree_of(&claude)
        );

        #[cfg(unix)]
        {
            let pen_before = tree_of(&pen);
            for id in ["pen-mail", "Pen-Mail"] {
                let Err((status, text)) = remove(id, Some(&claude)).await else {
                    panic!("one link of the links bundle was removed as `{id}`");
                };
                assert_eq!(status, axum::http::StatusCode::CONFLICT, "{id}: {text}");
                assert!(
                    text.contains("links of the skill bundle `pen`"),
                    "{id}: {text}"
                );
            }
            assert!(std::fs::symlink_metadata(claude.join("pen-mail")).is_ok());
            assert_eq!(tree_of(&pen), pen_before);
        }

        // A skill that came with an installed extension: no Remove on the
        // screens, and the route refuses it the same way.
        let word = view
            .skills
            .iter()
            .find(|skill| skill.name == "word" && skill.source_root == extension)
            .expect("the extension's skill is in the catalog");
        assert_eq!(word.removal, Removal::None);
        let extension_before = tree_of(&extension);
        for id in ["word", "Word"] {
            let Err((status, text)) = remove(id, Some(&extension)).await else {
                panic!("the extension's skill was removed as `{id}`");
            };
            assert_eq!(status, axum::http::StatusCode::CONFLICT, "{id}: {text}");
            assert!(
                text.contains("remove the extension instead"),
                "{id}: {text}"
            );
        }
        assert_eq!(tree_of(&extension), extension_before);

        // Scoped: a plain skill beside the plugin, and a plugin folder in
        // Biorouter's own root, are still removed.
        let axum::Json(solo) = remove("solo", Some(&claude))
            .await
            .expect("a plain skill in ~/.claude/skills is still removed");
        assert_eq!(solo.package.id, "solo");
        assert!(!claude.join("solo").exists());
        let axum::Json(own_plug) = remove("own-plug", None)
            .await
            .expect("a plugin folder in Biorouter's own root is still removed");
        assert_eq!(own_plug.package.id, "own-plug");
        assert!(!own.join("own-plug").exists());
        assert_eq!(tree_of(&claude.join("plug")), plugin_before);
        skill_catalog::invalidate();
    }

    /// J-P06 at the HTTP doors: a per-chat switch naming an old skill name is
    /// saved under its installed replacement and the response says so; and
    /// removing the stub keeps the choice it was carrying.
    #[tokio::test]
    async fn the_routes_save_and_keep_a_superseded_names_choices_under_its_replacement() {
        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let sandbox = tempfile::tempdir().unwrap();
        let _env = crate::test_sandbox::relocate_path_root(sandbox.path());
        let root = biorouter::agents::skill_package::install::install_root();
        for (dir, text) in [
            (
                "frontend-design",
                "---\nname: frontend-design\ndescription: design\n---\n\nbody\n",
            ),
            (
                "taste-skill",
                "---\nname: taste-skill\ndescription: \"Moved\"\nmetadata:\n  status: \
                 \"superseded_by:frontend-design\"\n---\n\npointer\n",
            ),
            (
                "design-lint",
                "---\nname: design-lint\ndescription: \"Moved\"\nmetadata:\n  status: \
                 \"superseded_by:frontend-design\"\n---\n\npointer\n",
            ),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("SKILL.md"), text).unwrap();
        }
        biorouter::agents::skill_catalog::invalidate();

        let state = crate::state::AppState::new().await.unwrap();
        let session = state
            .session_manager()
            .create_session(
                sandbox.path().to_path_buf(),
                "moved".into(),
                biorouter::session::SessionType::User,
            )
            .await
            .unwrap();
        let axum::Json(answer) = super::set_session_skills(
            axum::extract::State(state.clone()),
            axum::http::HeaderMap::new(),
            axum::Json(super::SessionSkillsRequest {
                session_id: session.id.clone(),
                add: Vec::new(),
                remove: vec!["taste-skill".to_string()],
            }),
        )
        .await
        .expect("the switch lands");
        assert_eq!(answer.session_remove, ["frontend-design"]);
        assert_eq!(
            answer.notices,
            [
                "'taste-skill' has moved into 'frontend-design', so 'frontend-design' is used in \
              its place."
            ]
        );

        // Both directions in one request, through two old names of one
        // replacement: saved as a read settles it, so the removal wins. Mapped
        // one list at a time, the replacement landed in both and was saved on.
        let both = state
            .session_manager()
            .create_session(
                sandbox.path().to_path_buf(),
                "both".into(),
                biorouter::session::SessionType::User,
            )
            .await
            .unwrap();
        let axum::Json(answer) = super::set_session_skills(
            axum::extract::State(state.clone()),
            axum::http::HeaderMap::new(),
            axum::Json(super::SessionSkillsRequest {
                session_id: both.id.clone(),
                add: vec!["taste-skill".to_string()],
                remove: vec!["design-lint".to_string()],
            }),
        )
        .await
        .expect("the switch lands");
        assert!(answer.session_add.is_empty(), "{:?}", answer.session_add);
        assert_eq!(answer.session_remove, ["frontend-design"]);
        assert_eq!(answer.notices.len(), 2, "{:?}", answer.notices);

        // A choice saved under the old name before the move, then the stub
        // removed through the route: the replacement stays off.
        biorouter::agents::session_skills::apply(
            state.session_manager(),
            &session.id,
            &[],
            &["taste-skill".to_string()],
        )
        .await
        .unwrap();
        biorouter::agents::session_skills::forget(
            state.session_manager(),
            &session.id,
            &["frontend-design".to_string()],
        )
        .await
        .unwrap();
        let axum::Json(removed) = super::remove_skill_package(
            axum::extract::State(state.clone()),
            axum::Json(super::RemovePackageRequest {
                id: "taste-skill".to_string(),
                source_root: None,
            }),
        )
        .await
        .expect("the removal lands");
        assert_eq!(removed.package.id, "taste-skill");
        // Nothing was kept, so nothing is said about it.
        assert_eq!(removed.kept_saved_copies, 0);
        assert_eq!(removed.notice, None);
        let over =
            biorouter::agents::session_skills::for_session(state.session_manager(), &session.id)
                .await
                .unwrap();
        assert!(
            over.remove.contains(&"frontend-design".to_string()),
            "removing the stub switched its replacement back on: {over:?}"
        );
        biorouter::agents::skill_catalog::invalidate();
    }

    /// `refresh` rescans; `catalog` may reuse the cached snapshot. Swapping
    /// them would make the post-install refresh a no-op that looks like one.
    #[test]
    fn refresh_rescans_and_the_plain_read_does_not_have_to() {
        let src = include_str!("skills.rs");
        let refresh = crate::routes::body_of(
            src,
            "async fn refresh_skill_catalog(\n    State(state): State<Arc<AppState>>,",
        );
        assert!(refresh.contains("skill_catalog::refresh()"));
        assert!(!refresh.contains("skill_catalog::current()"));
    }

    /// A registry id names what to install on its own: combined with a URL, a
    /// file or a preview's id it is refused before anything is fetched, so the
    /// receipt can never describe an archive other than the one installed.
    #[tokio::test]
    async fn a_registry_id_is_named_on_its_own() {
        for (url, file_path, plan_id) in [
            (
                Some("https://github.com/BaranziniLab/biorouter-skills"),
                None,
                None,
            ),
            (None, Some("/tmp/not-read.zip"), None),
            (None, None, Some("plan-not-read")),
        ] {
            let error = super::install_skill_package(axum::Json(super::ImportRequest {
                registry_id: Some("example-skill".to_string()),
                url: url.map(str::to_string),
                file_path: file_path.map(str::to_string),
                reference: None,
                plan_id: plan_id.map(str::to_string),
                choice: None,
                components: Vec::new(),
            }))
            .await
            .expect_err("a registry id with another source is refused");
            assert_eq!(error.0, axum::http::StatusCode::BAD_REQUEST);
            assert!(
                error.1.contains("name a registryId on its own"),
                "{}",
                error.1
            );
        }
    }

    /// An install waits up to ten seconds for an update of the same folder to
    /// release its lease, so it runs on a blocking thread and never holds an
    /// async worker while it waits.
    #[test]
    fn an_install_waits_for_a_lease_off_the_async_workers() {
        let src = include_str!("skills.rs");
        let body = crate::routes::body_of(
            src,
            "pub async fn install_skill_package(\n    Json(request): Json<ImportRequest>,",
        );
        let blocking = body
            .find("tokio::task::spawn_blocking(")
            .expect("the install runs on a blocking thread");
        let install = body
            .find("skill_package::install(&unit, &root)")
            .expect("the one install function is called");
        assert!(
            blocking < install,
            "the install is inside the blocking task"
        );
        // Negative control: the extractor stopped inside this handler.
        assert!(!body.contains("fn remove_skill_package"));
    }

    /// A check without a person never applies while a turn is running in this
    /// daemon (it computes states and leaves applying to the schedule's
    /// deferral, as the schedule would); a person's check applies at once.
    #[test]
    fn a_check_without_a_person_waits_for_running_turns_and_a_persons_does_not() {
        let src = include_str!("skills.rs");
        let handler = crate::routes::body_of(
            src,
            "pub async fn check_skill_updates(\n    State(state): State<Arc<AppState>>,",
        );
        assert!(
            handler.contains("run_check(state.clone(), person, skill_update::fresh_load())"),
            "the handler runs its check through `run_check`: {handler}"
        );
        // Negative control: the extractor stopped inside the handler.
        assert!(!handler.contains("fn run_check"));
        let body = crate::routes::body_of(src, "async fn run_check(\n    state: Arc<AppState>,");
        let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            flat.contains(
                "let deferred = !person && load.is_live_within(skill_update::LIVE_WITHIN) \
                 && state.has_active_turns();"
            ),
            "only a check without a person is deferred, and only while a turn runs: {flat}"
        );
        let arm = |from: &str, to: &str| {
            let after = flat.split_once(from).unwrap_or_else(|| panic!("{from}")).1;
            after
                .split_once(to)
                .unwrap_or_else(|| panic!("{to}"))
                .0
                .to_owned()
        };
        assert!(arm("(true, _) =>", "(false, true) =>").contains("RunMode::DISPLAY"));
        assert!(arm("(false, true) =>", "(false, false) =>").contains("RunMode::PERSON"));
        let scheduled = arm("(false, false) =>", ".map_err(");
        assert!(
            scheduled.contains("skill_update::check_between_turns(")
                && scheduled.contains("crate::skill_updates::turns(&state)"),
            "a check without a person looks at the turns before each folder too: {scheduled}"
        );
        assert!(flat.contains("let deferred = deferred || report.deferred;"));
        assert!(flat.contains("crate::skill_updates::defer_apply(state.clone(), load);"));
        assert!(flat.contains("to_the_end(async move {"));
        assert!(!body.contains("fn run_apply"));
    }

    /// A check or an approval is a task of its own that the request waits for,
    /// so a window that closes while a run waits for the run lock leaves the
    /// run to finish: its rows are written. Before, the run was the request's
    /// own future and was dropped with it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_run_finishes_after_the_request_that_asked_for_it_is_gone() {
        use super::{skill_update, UpdateEnv};
        use biorouter::marketplace::MarketplaceCatalogSource;
        use biorouter::marketplace_declarations::{Declarations, DeclarationsLoad};
        use std::sync::Arc;

        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        let state = crate::state::AppState::new().await.unwrap();
        let env = UpdateEnv::biorouter();
        let state_file = env.state_dir.join("state.json");
        let live = || async {
            DeclarationsLoad {
                declarations: Arc::new(Declarations::default()),
                source: MarketplaceCatalogSource::Live,
                fetched_at: Some(std::time::SystemTime::now()),
            }
        };
        async fn until(done: impl Fn() -> bool) -> bool {
            for _ in 0..400 {
                if done() {
                    return true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            done()
        }
        let gone = |request: tokio::task::JoinHandle<()>| async move {
            // The run waits for the lock; then the window closes.
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            request.abort();
            let _ = request.await;
        };

        // An approval.
        let held = skill_update::acquire_run_lock(&env, None).unwrap();
        let request = tokio::spawn({
            let state = state.clone();
            async move {
                let _ = super::run_apply(state, Vec::new(), live()).await;
            }
        });
        gone(request).await;
        assert!(!state_file.exists(), "nothing ran while the lock was held");
        drop(held);
        assert!(
            until(|| state_file.exists()).await,
            "the approval finished after its request was gone"
        );

        // A check.
        let held = skill_update::acquire_run_lock(&env, None).unwrap();
        let request = tokio::spawn({
            let state = state.clone();
            async move {
                let _ = super::run_check(state, true, live()).await;
            }
        });
        gone(request).await;
        assert!(skill_update::overview(&env).last_run.is_none());
        drop(held);
        assert!(
            until(|| skill_update::overview(&env).last_run.is_some()).await,
            "the check finished after its request was gone"
        );
    }

    /// SD-21's tokenless arm: on `biorouter serve --no-token` (the daemon
    /// carries `TokenlessServedPackageRemoval`), a request with a same-origin
    /// page script's Fetch Metadata is the person; the same request naming a
    /// provider, or a cross-site one, is not. The keyed and cookie arms are in
    /// `tests/skill_updates_no_user_key.rs`.
    #[tokio::test]
    async fn a_tokenless_serve_page_is_admitted_and_an_agent_naming_its_provider_is_not() {
        use axum::http::{HeaderMap, HeaderValue, StatusCode};

        if !crate::test_sandbox::in_a_process_of_its_own() {
            return;
        }
        assert_eq!(
            crate::auth::user_action_proof(&HeaderMap::new()),
            crate::auth::UserActionProof::NoKeyInstalled,
            "this process holds no user-action key, as `biorouter serve` does not"
        );
        let state = crate::state::AppState::new().await.unwrap();
        let tokenless = || Some(axum::Extension(super::TokenlessServedPackageRemoval));
        let mut page = HeaderMap::new();
        page.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        page.insert("sec-fetch-mode", HeaderValue::from_static("cors"));
        page.insert("sec-fetch-dest", HeaderValue::from_static("empty"));
        let mut cross_site = page.clone();
        cross_site.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        let mut naming_a_provider = page.clone();
        naming_a_provider.insert("x-caller-provider", HeaderValue::from_static("versa_azure"));

        let apply = |headers: HeaderMap, tokenless| {
            super::apply_skill_updates(
                axum::extract::State(state.clone()),
                tokenless,
                headers,
                axum::Json(super::ApplySkillUpdatesRequest {
                    ids: vec!["not-a-tracked-skill".to_string()],
                }),
            )
        };
        let selected = |headers: HeaderMap, tokenless| {
            super::check_selected_skill_updates(
                axum::extract::State(state.clone()),
                tokenless,
                headers,
                axum::Json(super::CheckSelectedSkillUpdatesRequest {
                    ids: vec!["not-a-tracked-skill".to_string()],
                }),
            )
        };
        // Admitted: the route's own answer for an id it does not track.
        let error = selected(page.clone(), tokenless()).await.unwrap_err();
        assert_eq!(error.0, StatusCode::NOT_FOUND, "{}", error.1);
        let error = apply(page.clone(), tokenless()).await.unwrap_err();
        assert_eq!(error.0, StatusCode::NOT_FOUND, "{}", error.1);
        let claimed = super::claim_skill_update_notices(
            tokenless(),
            page.clone(),
            axum::Json(super::ClaimSkillNoticesRequest {
                surface: biorouter::agents::skill_package::update::NoticeSurface::Served,
            }),
        )
        .await
        .expect("the page claims its notices");
        assert!(claimed.0.is_empty());

        for (named, headers, tokenless) in [
            ("a cross-site request", cross_site, tokenless()),
            (
                "a request naming a provider",
                naming_a_provider,
                tokenless(),
            ),
            ("the page on a daemon that serves with a token", page, None),
        ] {
            let error = selected(headers.clone(), tokenless).await.unwrap_err();
            assert_eq!(error.0, StatusCode::FORBIDDEN, "{named}: {}", error.1);
            assert_eq!(error.1, super::SKILL_UPDATE_PERSON_REFUSAL, "{named}");
            let error = apply(headers, tokenless).await.unwrap_err();
            assert_eq!(error.0, StatusCode::FORBIDDEN, "{named}: {}", error.1);
            assert_eq!(error.1, super::SKILL_UPDATE_PERSON_REFUSAL, "{named}");
        }
    }
}

// ---------------------------------------------------------------------------
// Package import (#115).
// ---------------------------------------------------------------------------

/// What to import, in the two forms a caller has.
///
/// One request type for a pasted repository URL, an agent's tool call, a local
/// `.zip` and a marketplace asset, because giving each of those its own
/// resolution is how the four came to disagree in the first place.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    /// A BAAM skill's registry id: its release is fetched from the pinned
    /// address, checked against the digest BAAM publishes, and installed with
    /// a receipt so it is kept up to date. Not combined with `url`,
    /// `filePath` or `planId`.
    #[serde(default)]
    pub registry_id: Option<String>,
    /// `https://github.com/owner/repo`, a `/tree/<ref>` URL, or a direct
    /// archive URL on an allowed host.
    pub url: Option<String>,
    /// A `.zip` on the machine the daemon runs on.
    pub file_path: Option<String>,
    /// Branch, tag or commit. Overrides a ref in the URL.
    pub reference: Option<String>,
    /// Answer to a previous preview's question, by its `planId`.
    pub plan_id: Option<String>,
    /// How to resolve an ambiguity: `bundle`, or `individual` with `components`.
    pub choice: Option<ImportChoice>,
    /// Which components to keep when `choice` is `individual`.
    #[serde(default)]
    pub components: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub enum ImportChoice {
    Bundle,
    Individual,
}

/// The answer to an import request: either it happened, or somebody has to
/// choose first.
///
/// ⚠ **`NeedsChoice` is a 200, not an error.** It is a legitimate outcome the
/// caller is expected to act on — the issue's "real pending user-input state" —
/// and an agent that saw a 4xx would reasonably retry the same call rather than
/// asking the person the question it was handed.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ImportResult {
    #[serde(rename_all = "camelCase")]
    Installed {
        /// One entry per installed unit: a bundle is one, "install these
        /// separately" is one each.
        installed: Vec<InstalledPackage>,
        preview: ImportPreview,
    },
    #[serde(rename_all = "camelCase")]
    NeedsChoice {
        /// Pass this back with a `choice` to answer.
        plan_id: String,
        preview: ImportPreview,
    },
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemovePackageRequest {
    /// The install directory name — a `CatalogBundle.name`, or the last
    /// component of a `CatalogSkill.slug`.
    pub id: String,
    /// Which skills root it lives under. Omit for the Biorouter one.
    ///
    /// ⚠ **Validated against [`skill_catalog::roots`], not merely resolved.**
    /// This handler deletes a directory tree, so the root is chosen from the
    /// set the daemon itself enumerated rather than taken from the caller. A
    /// path the caller invents matches nothing and is refused — which is why
    /// this can safely cover `~/.claude/skills` and a project directory, the
    /// two the Skills pane has always offered a Delete for.
    pub source_root: Option<String>,
}

fn bad_request(message: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, message.to_string())
}

/// Resolve a request into a plan, either by fetching or by taking the parked
/// one it answers.
async fn resolve_plan(request: &ImportRequest) -> Result<ImportPlan, (StatusCode, String)> {
    if let Some(registry_id) = request.registry_id.as_deref() {
        if request.url.is_some() || request.file_path.is_some() || request.plan_id.is_some() {
            return Err(bad_request(
                "name a registryId on its own, without a url, a filePath or a planId",
            ));
        }
        return skill_package::baam::plan_for_registry_id(registry_id, Door::Settings)
            .await
            .map_err(|e| bad_request(format!("{e:#}")));
    }
    if let Some(plan_id) = request.plan_id.as_deref() {
        return pending::take(plan_id).ok_or_else(|| {
            // Expired or already answered. Never fall through to a fresh fetch:
            // the answer was given about a specific archive, and a branch moves.
            (
                StatusCode::GONE,
                format!(
                    "that import preview ({plan_id}) has expired or was already answered. \
                     Preview the source again."
                ),
            )
        });
    }

    let source = match (request.url.as_deref(), request.file_path.as_deref()) {
        (Some(url), None) => ImportSource::Url {
            url: url.to_string(),
            reference: request.reference.clone(),
        },
        (None, Some(path)) => ImportSource::Archive {
            path: std::path::PathBuf::from(path),
        },
        (Some(_), Some(_)) => return Err(bad_request("name either a url or a filePath, not both")),
        (None, None) => {
            return Err(bad_request(
                "name a url, a filePath, or the planId of a preview to answer",
            ))
        }
    };

    let fetched = skill_package::fetch(&source)
        .await
        .map_err(|e| bad_request(format!("{e:#}")))?;
    let digest = fetched.archive_sha256.clone();
    let mut plan =
        skill_package::plan_from_entries(fetched.entries, &fetched.id_hints, fetched.source)
            .map_err(|e| bad_request(format!("{e:#}")))?;
    // A copy of a BAAM release, however it arrived, is installed with a
    // receipt and kept up to date like one installed from Browse.
    skill_package::baam::recognise_by_digest(
        &mut plan,
        &digest,
        &biorouter::marketplace_declarations::current_load().declarations,
        Door::Settings,
    );
    Ok(plan)
}

/// Look at a source without installing anything.
#[utoipa::path(
    post,
    path = "/skills/packages/preview",
    request_body = ImportRequest,
    responses(
        (status = 200, description = "What an install would do", body = ImportResult),
        (status = 400, description = "The source could not be read"),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 410, description = "That preview has expired"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn preview_skill_package(
    Json(request): Json<ImportRequest>,
) -> Result<Json<ImportResult>, (StatusCode, String)> {
    let plan = resolve_plan(&request).await?;
    let preview = plan.preview();
    Ok(Json(ImportResult::NeedsChoice {
        plan_id: pending::park(plan),
        preview,
    }))
}

/// Import a skill package, atomically, and refresh the catalog.
#[utoipa::path(
    post,
    path = "/skills/packages/install",
    request_body = ImportRequest,
    responses(
        (status = 200, description = "Installed, or a question to answer", body = ImportResult),
        (status = 400, description = "The source could not be read or installed"),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 410, description = "That preview has expired"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn install_skill_package(
    Json(request): Json<ImportRequest>,
) -> Result<Json<ImportResult>, (StatusCode, String)> {
    let plan = resolve_plan(&request).await?;

    let plans = match (request.choice, plan.ambiguity.is_some()) {
        (Some(ImportChoice::Individual), _) => {
            let keep = if request.components.is_empty() {
                plan.components.iter().map(|c| c.name.clone()).collect()
            } else {
                request.components.clone()
            };
            let picked = plan.clone().into_individual(&keep);
            if picked.is_empty() {
                return Err(bad_request(
                    "none of the named components are in this package",
                ));
            }
            picked
        }
        (Some(ImportChoice::Bundle), _) => vec![plan.clone().as_bundle()],
        // Unambiguous and no choice given: install it as detected. This is what
        // makes an explicit manifest a one-call install rather than a dialog
        // per child.
        (None, false) => vec![plan.clone()],
        // Ambiguous and no choice given: ask. Deliberately a 200 — see
        // `ImportResult`.
        (None, true) => {
            let preview = plan.preview();
            return Ok(Json(ImportResult::NeedsChoice {
                plan_id: pending::park(plan),
                preview,
            }));
        }
    };

    let root = skill_package::install::install_root();
    let mut installed = Vec::new();
    for plan in &plans {
        // On a blocking thread: an install waits up to 10 seconds for an update
        // of the same folder in flight, which must not hold an async worker.
        let (unit, root) = (plan.clone(), root.clone());
        let package = tokio::task::spawn_blocking(move || skill_package::install(&unit, &root))
            .await
            .map_err(|e| {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("the install stopped: {e}"),
                )
            })?
            .map_err(|e| bad_request(format!("{e:#}")))?;
        // Every window's catalog, not just this caller's: without the event a
        // Browse skills dialog open in another window kept offering the package
        // and installed it again over this one. See
        // `CatalogEvents::publish_skill_package_installed`.
        CatalogEvents::global().publish_skill_package_installed(
            &package.skills,
            package.replaced,
            None,
        );
        installed.push(package);
    }
    Ok(Json(ImportResult::Installed {
        preview: plan.preview(),
        installed,
    }))
}

/// A package that was removed, and what its removal kept.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemovedPackage {
    #[serde(flatten)]
    pub package: PackageSummary,
    /// The saved copies of the person's own edits, which outlive the skill.
    /// The Skills page restores or deletes them.
    pub kept_saved_copies: usize,
    /// The same in one line for a person, when there are any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// Remove an installed package or single skill, and every component with it.
/// The saved copies of the person's own edits are kept.
#[utoipa::path(
    post,
    path = "/skills/packages/remove",
    request_body = RemovePackageRequest,
    responses(
        (status = 200, description = "Removed", body = RemovedPackage),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 404, description = "No such package"),
        (status = 409, description = "A folder Biorouter does not delete: one link of a links \
                                      bundle, or a plugin folder outside Biorouter's own skills \
                                      root (body = plain text)"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn remove_skill_package(
    State(state): State<Arc<AppState>>,
    Json(request): Json<RemovePackageRequest>,
) -> Result<Json<RemovedPackage>, (StatusCode, String)> {
    let root = match request.source_root.as_deref() {
        None => skill_package::install::install_root(),
        Some(requested) => skill_catalog::roots()
            .into_iter()
            .map(|root| root.path)
            .find(|path| path.as_os_str() == requested)
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    format!("`{requested}` is not one of this machine's skill directories"),
                )
            })?,
    };
    // What the catalog shows as `removal: none` for a folder Biorouter does not
    // delete (a skill that came with an installed extension, one link of a
    // links bundle, a plugin folder outside Biorouter's own root) is refused at
    // this door too, not only on the screens: this route takes any skills root
    // by name.
    if let Some(refusal) = skill_package::removal_refusal(&root, &request.id) {
        return Err((StatusCode::CONFLICT, refusal));
    }
    // J-P06: a redirect stub in the package carries choices saved for its old
    // name; they are pinned onto the replacement before it goes.
    let before = skill_catalog::current().skills();
    let (removed, _kept) =
        skill_package::remove_keeping_choices(&request.id, &root, &before, state.session_manager())
            .await
            .map_err(
                |e| match e.downcast_ref::<skill_package::RemovalRefusal>() {
                    // The removal asks the same question; a folder that changed
                    // since the check above is still a conflict, not "not found".
                    Some(refusal) => (StatusCode::CONFLICT, refusal.0.clone()),
                    None => (StatusCode::NOT_FOUND, format!("{e:#}")),
                },
            )?;
    // The package id stands in for its components: consumers refetch on the
    // revision and read nothing else from the event.
    CatalogEvents::global().publish_skill_package_removed(std::slice::from_ref(&removed.id), None);
    let kept = skill_package::install::edited_copies(&request.id, &root);
    Ok(Json(RemovedPackage {
        package: removed,
        kept_saved_copies: kept,
        notice: skill_package::install::kept_copies_notice(kept),
    }))
}

// ---------------------------------------------------------------------------
// Skill updates (docs/extensions/skill-updates.md).
// ---------------------------------------------------------------------------

/// What a person-only route answers to a caller who is not one.
pub const SKILL_UPDATE_PERSON_REFUSAL: &str =
    "This changes a person's skills, so it needs the person at Biorouter: use the Skills page, \
     or run `biorouter skill update` in a terminal.";

/// The same admission package removal makes: the user-action proof on a daemon
/// that holds a key, or the person in the served page on a keyless `biorouter
/// serve` daemon (SD-21). A caller with only the secret is not a person.
fn a_person_asked(headers: &axum::http::HeaderMap, tokenless_serve: bool) -> bool {
    crate::routes::shell::package_removal_allowed(
        crate::auth::user_action_proof(headers),
        crate::launch::expected_a_user_action_key(),
        crate::auth::served_person_present(headers),
        tokenless_serve,
        headers,
    )
}

fn refuse_without_a_person(
    headers: &axum::http::HeaderMap,
    tokenless_serve: bool,
) -> Result<(), (StatusCode, String)> {
    if a_person_asked(headers, tokenless_serve) {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            SKILL_UPDATE_PERSON_REFUSAL.to_string(),
        ))
    }
}

async fn on_a_blocking_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, (StatusCode, String)> {
    tokio::task::spawn_blocking(work).await.map_err(|e| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("the skill update task stopped: {e}"),
        )
    })
}

fn update_error(error: anyhow::Error) -> (StatusCode, String) {
    let busy = error.downcast_ref::<skill_update::RunBusy>().is_some()
        || error
            .downcast_ref::<skill_package::install::InstallRefusal>()
            .is_some()
        || error
            .downcast_ref::<skill_package::lease::LeaseBusy>()
            .is_some();
    let status = if busy {
        StatusCode::CONFLICT
    } else {
        StatusCode::BAD_REQUEST
    };
    (status, format!("{error:#}"))
}

async fn overview_now() -> Result<SkillUpdatesOverview, (StatusCode, String)> {
    let env = UpdateEnv::biorouter();
    on_a_blocking_thread(move || skill_update::overview(&env)).await
}

/// Refuse ids the update state does not know, before anything changes.
fn refuse_unknown(
    overview: &SkillUpdatesOverview,
    ids: &[String],
) -> Result<(), (StatusCode, String)> {
    let unknown: Vec<&str> = ids
        .iter()
        .filter(|id| !overview.items.iter().any(|s| &s.item.install_id == *id))
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err((
            StatusCode::NOT_FOUND,
            format!(
                "Biorouter does not track these as BAAM skills: {}",
                unknown.join(", ")
            ),
        ))
    }
}

/// Every BAAM skill Biorouter tracks, as the last run left it. No network.
#[utoipa::path(
    get,
    path = "/skills/updates",
    responses(
        (status = 200, description = "Where each BAAM skill's updates stand", body = SkillUpdatesOverview),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn skill_updates_status() -> Result<Json<SkillUpdatesOverview>, (StatusCode, String)> {
    Ok(Json(overview_now().await?))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SkillUpdateHistoryQuery {
    /// One skill's install folder name; omit for every skill.
    pub skill: Option<String>,
}

/// The update history, newest first.
#[utoipa::path(
    get,
    path = "/skills/updates/history",
    params(SkillUpdateHistoryQuery),
    responses(
        (status = 200, description = "The history, newest first", body = [HistoryLine]),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn skill_update_history(
    Query(query): Query<SkillUpdateHistoryQuery>,
) -> Result<Json<Vec<HistoryLine>>, (StatusCode, String)> {
    let env = UpdateEnv::biorouter();
    Ok(Json(
        on_a_blocking_thread(move || skill_update::history(&env, query.skill.as_deref())).await?,
    ))
}

/// The answer to a check.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdateCheckResponse {
    pub overview: SkillUpdatesOverview,
    pub report: RunReport,
    /// A turn is running in this daemon and no person asked, so clean updates
    /// apply once it finishes, as the schedule would.
    pub deferred: bool,
    /// A result under a minute old answered this check.
    pub reused: bool,
}

/// Check BAAM now and apply clean updates and switches. Without a person,
/// applying waits for the turns running in this daemon; with one, it applies
/// at once. Joins a run in progress for up to 30 seconds, and reuses a result
/// under a minute old.
#[utoipa::path(
    post,
    path = "/skills/updates/check",
    responses(
        (status = 200, description = "Checked", body = SkillUpdateCheckResponse),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 409, description = "Another Biorouter is updating skills"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn check_skill_updates(
    State(state): State<Arc<AppState>>,
    tokenless_serve: Option<axum::Extension<TokenlessServedPackageRemoval>>,
    headers: axum::http::HeaderMap,
) -> Result<Json<SkillUpdateCheckResponse>, (StatusCode, String)> {
    let person = a_person_asked(&headers, tokenless_serve.is_some());
    let (report, deferred, reused) = match crate::skill_updates::recent_report(person) {
        Some(report) => (report, false, true),
        None => {
            let (report, deferred) =
                run_check(state.clone(), person, skill_update::fresh_load()).await?;
            (report, deferred, false)
        }
    };
    Ok(Json(SkillUpdateCheckResponse {
        overview: overview_now().await?,
        report,
        deferred,
        reused,
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckSelectedSkillUpdatesRequest {
    /// Nonempty list of install folder names, never registry ids.
    #[schema(min_items = 1)]
    pub ids: Vec<String>,
}

/// Check only the selected automatic updates. A check never approves replacing edits.
/// A separate route keeps older daemons from ignoring the selection on a global check.
#[utoipa::path(
    post,
    path = "/skills/updates/check-selected",
    request_body = CheckSelectedSkillUpdatesRequest,
    responses(
        (status = 200, description = "Checked the selection", body = SkillUpdateCheckResponse),
        (status = 400, description = "Empty selection or invalid update"),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 403, description = "Needs the person at Biorouter (body = plain text)"),
        (status = 404, description = "Not a skill Biorouter tracks from BAAM"),
        (status = 409, description = "Another Biorouter is updating skills"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn check_selected_skill_updates(
    State(state): State<Arc<AppState>>,
    tokenless_serve: Option<axum::Extension<TokenlessServedPackageRemoval>>,
    headers: axum::http::HeaderMap,
    Json(request): Json<CheckSelectedSkillUpdatesRequest>,
) -> Result<Json<SkillUpdateCheckResponse>, (StatusCode, String)> {
    refuse_without_a_person(&headers, tokenless_serve.is_some())?;
    if request.ids.is_empty() {
        return Err(bad_request("Select at least one skill to update."));
    }
    refuse_unknown(&overview_now().await?, &request.ids)?;
    // A partial run neither consumes nor supplies the daemon's whole-run cache.
    let report = to_the_end(async move {
        let load = skill_update::fresh_load().await;
        skill_update::check_selected_now(
            &UpdateEnv::biorouter(),
            &load,
            &request.ids,
            Some(state.session_manager()),
        )
        .await
        .map_err(update_error)
    })
    .await?;
    Ok(Json(SkillUpdateCheckResponse {
        overview: overview_now().await?,
        deferred: report.deferred,
        report,
        reused: false,
    }))
}

/// Run `work` as a task of its own and wait for it. A request is dropped where
/// it waits when its window closes, and a run inside it would stop there with
/// the rest of its folders, its history and its rows unwritten; the task
/// finishes either way.
async fn to_the_end<T: Send + 'static>(
    work: impl std::future::Future<Output = Result<T, (StatusCode, String)>> + Send + 'static,
) -> Result<T, (StatusCode, String)> {
    tokio::spawn(work).await.map_err(|error| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("The skill update stopped: {error}"),
        )
    })?
}

/// A check, from reading BAAM's listing to remembering the result, to the end
/// ([`to_the_end`]). Without a person, applying waits for the turns running in
/// this daemon. Answers the report and whether applying was left for later.
async fn run_check(
    state: Arc<AppState>,
    person: bool,
    load: impl std::future::Future<Output = biorouter::marketplace_declarations::DeclarationsLoad>
        + Send
        + 'static,
) -> Result<(RunReport, bool), (StatusCode, String)> {
    to_the_end(async move {
        let load = load.await;
        let deferred =
            !person && load.is_live_within(skill_update::LIVE_WITHIN) && state.has_active_turns();
        let env = UpdateEnv::biorouter();
        let wait = Some(std::time::Duration::from_secs(30));
        let sessions = Some(state.session_manager());
        let report = match (deferred, person) {
            (true, _) => {
                skill_update::check_now(&env, &load, RunMode::DISPLAY, wait, sessions).await
            }
            (false, true) => {
                skill_update::check_now(&env, &load, RunMode::PERSON, wait, sessions).await
            }
            (false, false) => {
                let turns = crate::skill_updates::turns(&state);
                skill_update::check_between_turns(&env, &load, wait, sessions, &turns).await
            }
        }
        .map_err(update_error)?;
        // A turn that started during the run leaves the rest for later.
        let deferred = deferred || report.deferred;
        crate::skill_updates::remember(&report);
        if deferred {
            crate::skill_updates::defer_apply(state.clone(), load);
        }
        Ok((report, deferred))
    })
    .await
}

/// A person's approval of waiting items, to the end ([`to_the_end`]).
async fn run_apply(
    state: Arc<AppState>,
    ids: Vec<String>,
    load: impl std::future::Future<Output = biorouter::marketplace_declarations::DeclarationsLoad>
        + Send
        + 'static,
) -> Result<RunReport, (StatusCode, String)> {
    to_the_end(async move {
        let load = load.await;
        skill_update::apply_now(
            &UpdateEnv::biorouter(),
            &load,
            &ids,
            Some(state.session_manager()),
        )
        .await
        .map_err(update_error)
    })
    .await
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SkillNoticesQuery {
    /// `desktop`, `served` or `terminal`.
    pub surface: NoticeSurface,
}

/// The notices not yet shown on a surface, without marking them shown.
#[utoipa::path(
    get,
    path = "/skills/updates/notices",
    params(SkillNoticesQuery),
    responses(
        (status = 200, description = "Notices not yet shown there", body = [SkillNotice]),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn skill_update_notices(
    Query(query): Query<SkillNoticesQuery>,
) -> Result<Json<Vec<SkillNotice>>, (StatusCode, String)> {
    let env = UpdateEnv::biorouter();
    Ok(Json(
        on_a_blocking_thread(move || skill_update::pending_notices(&env, query.surface)).await?,
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClaimSkillNoticesRequest {
    /// `desktop` or `served`. The terminal claims its own notices.
    pub surface: NoticeSurface,
}

/// The notices not yet shown on the caller's surface, marked shown there, so
/// each is shown once per surface across windows and launches.
#[utoipa::path(
    post,
    path = "/skills/updates/notices/claim",
    request_body = ClaimSkillNoticesRequest,
    responses(
        (status = 200, description = "The notices to show now", body = [SkillNotice]),
        (status = 400, description = "Not a surface this route claims for"),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 403, description = "Needs the person at Biorouter (body = plain text)"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn claim_skill_update_notices(
    tokenless_serve: Option<axum::Extension<TokenlessServedPackageRemoval>>,
    headers: axum::http::HeaderMap,
    Json(request): Json<ClaimSkillNoticesRequest>,
) -> Result<Json<Vec<SkillNotice>>, (StatusCode, String)> {
    refuse_without_a_person(&headers, tokenless_serve.is_some())?;
    if request.surface == NoticeSurface::Terminal {
        return Err(bad_request(
            "the terminal claims its own notices; claim for `desktop` or `served`",
        ));
    }
    let env = UpdateEnv::biorouter();
    let claimed = on_a_blocking_thread(move || skill_update::claim_notices(&env, request.surface))
        .await?
        .map_err(update_error)?;
    Ok(Json(claimed))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApplySkillUpdatesRequest {
    /// Install folder names; empty applies every waiting item.
    #[serde(default)]
    pub ids: Vec<String>,
}

/// What a person's change answers.
#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdateChangeResponse {
    pub overview: SkillUpdatesOverview,
    /// The run, for `apply`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<RunReport>,
    /// The backup put back, for `restore`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored: Option<String>,
    /// The saved copies deleted, for `backups/delete`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted: Option<Vec<String>>,
}

/// Apply waiting items: an update over a changed copy or a switch over an
/// edited one (the copy is kept as a backup), a failed update again, or one
/// listed while offline.
#[utoipa::path(
    post,
    path = "/skills/updates/apply",
    request_body = ApplySkillUpdatesRequest,
    responses(
        (status = 200, description = "Applied", body = SkillUpdateChangeResponse),
        (status = 400, description = "BAAM's listing could not be reached, or the update failed"),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 403, description = "Needs the person at Biorouter (body = plain text)"),
        (status = 404, description = "Not a skill Biorouter tracks from BAAM"),
        (status = 409, description = "Another Biorouter is updating skills"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn apply_skill_updates(
    State(state): State<Arc<AppState>>,
    tokenless_serve: Option<axum::Extension<TokenlessServedPackageRemoval>>,
    headers: axum::http::HeaderMap,
    Json(request): Json<ApplySkillUpdatesRequest>,
) -> Result<Json<SkillUpdateChangeResponse>, (StatusCode, String)> {
    refuse_without_a_person(&headers, tokenless_serve.is_some())?;
    refuse_unknown(&overview_now().await?, &request.ids)?;
    let report = run_apply(state, request.ids, skill_update::fresh_load()).await?;
    Ok(Json(SkillUpdateChangeResponse {
        overview: overview_now().await?,
        report: Some(report),
        restored: None,
        deleted: None,
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SkillUpdateSettingsRequest {
    /// The install folder name.
    pub id: String,
    /// `auto` resumes automatic updates; `off` stops them.
    pub updates: UpdatesMode,
    /// The person chose to keep their own version of an edited skill. With
    /// `off`, the history records it as kept rather than stopped.
    #[serde(default)]
    pub keep: bool,
}

/// Stop or resume one skill's automatic updates, or keep a person's edited
/// copy (for a folder without a receipt, `off` writes one that says so).
#[utoipa::path(
    post,
    path = "/skills/updates/settings",
    request_body = SkillUpdateSettingsRequest,
    responses(
        (status = 200, description = "Saved", body = SkillUpdateChangeResponse),
        (status = 400, description = "Nothing to stop or resume"),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 403, description = "Needs the person at Biorouter (body = plain text)"),
        (status = 404, description = "Not a skill Biorouter tracks from BAAM"),
        (status = 409, description = "The skill is being updated right now"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn set_skill_update_settings(
    State(state): State<Arc<AppState>>,
    tokenless_serve: Option<axum::Extension<TokenlessServedPackageRemoval>>,
    headers: axum::http::HeaderMap,
    Json(request): Json<SkillUpdateSettingsRequest>,
) -> Result<Json<SkillUpdateChangeResponse>, (StatusCode, String)> {
    refuse_without_a_person(&headers, tokenless_serve.is_some())?;
    refuse_unknown(&overview_now().await?, std::slice::from_ref(&request.id))?;
    let (id, updates) = (request.id.clone(), request.updates);
    let kept = request.keep && request.updates == UpdatesMode::Off;
    let session_state = state.clone();
    to_the_end(async move {
        let fetcher = skill_package::baam::HttpAssetFetcher;
        let engine = skill_update::Engine {
            env: UpdateEnv::biorouter(),
            fetcher: &fetcher,
            sessions: Some(session_state.session_manager()),
            turns: None,
        };
        engine
            .set_updates(&id, updates, kept)
            .await
            .map_err(update_error)
    })
    .await?;
    if request.updates == UpdatesMode::Auto {
        // A person resumed: bring the skill current now rather than at the
        // next scheduled run, in the background so the answer is immediate.
        let state = state.clone();
        tokio::spawn(async move {
            let load = skill_update::fresh_load().await;
            if let Err(error) = skill_update::check_now(
                &UpdateEnv::biorouter(),
                &load,
                RunMode::PERSON,
                Some(std::time::Duration::from_secs(30)),
                Some(state.session_manager()),
            )
            .await
            {
                tracing::warn!(error = %format!("{error:#}"), "the check after resuming skill updates failed");
            }
        });
    }
    Ok(Json(SkillUpdateChangeResponse {
        overview: overview_now().await?,
        report: None,
        restored: None,
        deleted: None,
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RestoreSkillBackupRequest {
    /// The install folder name.
    pub id: String,
    /// A backup's name as `GET /skills/updates` lists it; omit for the newest.
    #[serde(default)]
    pub backup: Option<String>,
}

/// Put a backup back (the newest by default). The current folder is kept as
/// a backup itself, and the restored copy's automatic updates are off.
#[utoipa::path(
    post,
    path = "/skills/updates/restore",
    request_body = RestoreSkillBackupRequest,
    responses(
        (status = 200, description = "Restored", body = SkillUpdateChangeResponse),
        (status = 400, description = "No such backup"),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 403, description = "Needs the person at Biorouter (body = plain text)"),
        (status = 404, description = "Not a skill Biorouter tracks from BAAM"),
        (status = 409, description = "The skill is being updated right now"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn restore_skill_backup(
    State(state): State<Arc<AppState>>,
    tokenless_serve: Option<axum::Extension<TokenlessServedPackageRemoval>>,
    headers: axum::http::HeaderMap,
    Json(request): Json<RestoreSkillBackupRequest>,
) -> Result<Json<SkillUpdateChangeResponse>, (StatusCode, String)> {
    refuse_without_a_person(&headers, tokenless_serve.is_some())?;
    refuse_unknown(&overview_now().await?, std::slice::from_ref(&request.id))?;
    let (id, backup) = (request.id, request.backup);
    let restored = to_the_end(async move {
        let fetcher = skill_package::baam::HttpAssetFetcher;
        let engine = skill_update::Engine {
            env: UpdateEnv::biorouter(),
            fetcher: &fetcher,
            sessions: Some(state.session_manager()),
            turns: None,
        };
        engine
            .restore(&id, backup.as_deref())
            .await
            .map_err(update_error)
    })
    .await?;
    Ok(Json(SkillUpdateChangeResponse {
        overview: overview_now().await?,
        report: None,
        restored: Some(restored),
        deleted: None,
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSkillBackupsRequest {
    /// The install folder name, installed or removed.
    pub id: String,
    /// One backup's name as `GET /skills/updates` lists it; omit to delete
    /// every saved copy of the skill.
    #[serde(default)]
    pub backup: Option<String>,
}

/// Delete saved copies of a skill: one backup, or all of them. The skill
/// itself is not touched. Copies a removed skill left behind are listed by
/// `GET /skills/updates` and deleted the same way.
#[utoipa::path(
    post,
    path = "/skills/updates/backups/delete",
    request_body = DeleteSkillBackupsRequest,
    responses(
        (status = 200, description = "Deleted", body = SkillUpdateChangeResponse),
        (status = 400, description = "No such saved copy"),
        (status = 401, description = "Unauthorized - invalid or missing secret key"),
        (status = 403, description = "Needs the person at Biorouter (body = plain text)"),
        (status = 404, description = "Not a skill Biorouter tracks from BAAM"),
        (status = 409, description = "The skill is being updated right now"),
    ),
    security(("api_key" = [])),
    tag = "skills",
)]
pub async fn delete_skill_backups(
    State(state): State<Arc<AppState>>,
    tokenless_serve: Option<axum::Extension<TokenlessServedPackageRemoval>>,
    headers: axum::http::HeaderMap,
    Json(request): Json<DeleteSkillBackupsRequest>,
) -> Result<Json<SkillUpdateChangeResponse>, (StatusCode, String)> {
    refuse_without_a_person(&headers, tokenless_serve.is_some())?;
    refuse_unknown(&overview_now().await?, std::slice::from_ref(&request.id))?;
    let (id, backup) = (request.id, request.backup);
    let deleted = to_the_end(async move {
        let fetcher = skill_package::baam::HttpAssetFetcher;
        let engine = skill_update::Engine {
            env: UpdateEnv::biorouter(),
            fetcher: &fetcher,
            sessions: Some(state.session_manager()),
            turns: None,
        };
        engine
            .delete_backups(&id, backup.as_deref())
            .await
            .map_err(update_error)
    })
    .await?;
    Ok(Json(SkillUpdateChangeResponse {
        overview: overview_now().await?,
        report: None,
        restored: None,
        deleted: Some(deleted),
    }))
}
