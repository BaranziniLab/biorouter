//! The folders with an application's files, by the level of a call.
//!
//! [`WORKSPACE`] holds them, and serves every conversation until the first call of a private one
//! that can write a file. Then the application gets [`PUBLIC`], a copy for the public ones, and
//! [`WORKSPACE`] is for the private ones from there on. The level comes with every call, because a
//! conversation becomes private while its tools stay.
//!
//! [`PUBLIC`] tells how far an application is. It is missing: nobody has asked yet whether a
//! private chat wrote a file before this rule. It is a file: all conversations share
//! [`WORKSPACE`]. It is a folder: the public ones have it for themselves.

use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use futures::future::BoxFuture;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ErrorCode, ErrorData, ListToolsResult, Meta,
    PaginatedRequestParams, ServerInfo,
};
use rmcp::service::RequestContext;
use rmcp::{RoleServer, ServerHandler};
use tokio::sync::{OwnedRwLockReadGuard, RwLock};

use super::store::{ArtifactStore, Manifest};

pub const WORKSPACE: &str = "workspace";
pub const PUBLIC: &str = ".workspace-public";
const COPYING: &str = ".workspace-public.new";

const NO_LEVEL: &str =
    "Biorouter could not tell whether this call is private, so the files were not opened.";
const NOT_STORED: &str =
    "Biorouter could not keep private files apart from public ones, so the files were not opened. \
     Check that the disk has room and that Biorouter can read every file of the application, then \
     try again.";

/// Whether a private chat may have written one of the application's files.
pub type PrivateFilesHook = fn(Manifest) -> BoxFuture<'static, anyhow::Result<bool>>;

static HOOK: OnceLock<PrivateFilesHook> = OnceLock::new();

/// Who answers for the applications from before this rule. The chats are in the session store,
/// which this crate does not reach.
pub fn ask_with(hook: PrivateFilesHook) {
    let _ = HOOK.set(hook);
}

/// The rest of `path`, a path in an application's folder, when it leads into its files. Both
/// folders have one name here: which of them serves a call is its level's to say.
fn in_the_files(path: &str) -> Option<PathBuf> {
    let mut parts = Path::new(path)
        .components()
        .filter(|part| !matches!(part, Component::CurDir));
    let Component::Normal(first) = parts.next()? else {
        return None;
    };
    // As the file systems read a name: a Mac takes every way to write a letter, the long s too,
    // and Windows leaves out dots and spaces at the end.
    let first = first.to_string_lossy().to_uppercase().to_lowercase();
    let first = first.trim_end_matches(['.', ' ']);
    (first == WORKSPACE || first.starts_with(PUBLIC)).then(|| parts.collect())
}

/// Whether `path`, a path in an application's folder, leads into its files.
pub fn is_one_of_the_files(path: &str) -> bool {
    in_the_files(path).is_some()
}

/// Whether `name`, at the top of an application's folder, holds files of its conversations.
pub(crate) fn is_of_the_conversations(name: &str) -> bool {
    name == WORKSPACE || name.starts_with(PUBLIC)
}

/// With the privacy switch off every call works in [`WORKSPACE`].
fn levels_count() -> bool {
    crate::privacy_toggle::privacy_tiers_enabled()
}

/// The folders of one application.
#[derive(Debug, Clone)]
pub struct Folders {
    app: PathBuf,
}

/// The folder one call works in. A public call keeps its hold until it ends, so the copy is never
/// made while one writes.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    private: bool,
    _held: Option<OwnedRwLockReadGuard<()>>,
}

impl Folder {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

enum Kept {
    NotAsked,
    Together,
    Apart,
}

impl Folders {
    /// `app` is the folder of the application in the store.
    pub fn of(app: PathBuf) -> Self {
        Self { app }
    }

    fn lock(&self) -> Arc<RwLock<()>> {
        static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<RwLock<()>>>>> = OnceLock::new();
        let mut locks = LOCKS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        locks.entry(self.app.clone()).or_default().clone()
    }

    fn kept(&self) -> io::Result<Kept> {
        match std::fs::symlink_metadata(self.app.join(PUBLIC)) {
            Ok(found) if found.is_dir() => Ok(Kept::Apart),
            Ok(found) if found.is_file() => Ok(Kept::Together),
            Ok(_) => Err(io::Error::other("neither a file nor a folder")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Kept::NotAsked),
            Err(e) => Err(e),
        }
    }

    /// Whether public conversations have files of their own.
    pub fn are_apart(&self) -> bool {
        levels_count() && matches!(self.kept(), Ok(Kept::Apart))
    }

    /// The same for a page that opens on a public model, before its first call. An application from
    /// before this rule is asked about now, so that the page can say it. When that fails, the
    /// first call asks again and says so.
    pub async fn are_apart_by_now(&self) -> bool {
        if levels_count() && matches!(self.kept(), Ok(Kept::NotAsked)) {
            let _alone = self.lock().write_owned().await;
            if let Err(e) = self.ask().await {
                tracing::warn!("the files of an application were not asked about: {e}");
            }
        }
        self.are_apart()
    }

    /// The folders an application's files can be in, for what is declared and not yet called.
    pub fn all(&self) -> Vec<PathBuf> {
        let mut all = vec![self.app.join(WORKSPACE)];
        if self.are_apart() {
            all.push(self.app.join(PUBLIC));
        }
        all
    }

    /// An application that was just made, by a private chat when `private`.
    pub(crate) fn begin(&self, private: bool) -> io::Result<()> {
        if private {
            std::fs::create_dir(self.app.join(PUBLIC))
        } else {
            std::fs::write(self.app.join(PUBLIC), "")
        }
    }

    /// The folder for a call with `meta`, which can write a file or not.
    pub async fn for_call(&self, meta: &Meta, writes: bool) -> Result<Folder, String> {
        let opened = |name: &str, private, held| Folder {
            path: self.app.join(name),
            private,
            _held: held,
        };
        if !levels_count() {
            return Ok(opened(WORKSPACE, false, None));
        }
        let not_stored = |e: anyhow::Error| {
            tracing::warn!("the files of an application were not kept apart: {e}");
            NOT_STORED.to_string()
        };
        match crate::knowledge::tier::stated_capability(meta) {
            None => Err(NO_LEVEL.to_string()),
            Some(true) => {
                if writes {
                    let _alone = self.lock().write_owned().await;
                    self.keep_apart().await.map_err(not_stored)?;
                }
                Ok(opened(WORKSPACE, true, None))
            }
            Some(false) => {
                let mut held = self.lock().read_owned().await;
                if matches!(
                    self.kept().map_err(|e| not_stored(e.into()))?,
                    Kept::NotAsked
                ) {
                    drop(held);
                    let alone = self.lock().write_owned().await;
                    self.ask().await.map_err(not_stored)?;
                    held = alone.downgrade();
                }
                let name = match self.kept().map_err(|e| not_stored(e.into()))? {
                    Kept::Apart => PUBLIC,
                    _ => WORKSPACE,
                };
                Ok(opened(name, false, Some(held)))
            }
        }
    }

    /// Ask once for an application from before this rule. Its files cannot be told apart, so with
    /// a private writer among its chats the public ones begin without any.
    async fn ask(&self) -> anyhow::Result<()> {
        if !matches!(self.kept()?, Kept::NotAsked) {
            return Ok(());
        }
        let hook = HOOK
            .get()
            .ok_or_else(|| anyhow::anyhow!("nobody answers for the chats"))?;
        let manifest: Manifest =
            serde_json::from_slice(&std::fs::read(self.app.join("manifest.json"))?)?;
        let private = hook(manifest).await?;
        Ok(self.begin(private)?)
    }

    /// Before the first private call that can write. After an error everything is as it was, and
    /// the next call tries again.
    async fn keep_apart(&self) -> anyhow::Result<()> {
        self.ask().await?;
        if matches!(self.kept()?, Kept::Apart) {
            return Ok(());
        }
        let app = self.app.clone();
        tokio::task::spawn_blocking(move || {
            let (new, public) = (app.join(COPYING), app.join(PUBLIC));
            clear(&new)?;
            let copied = copy_files(&app.join(WORKSPACE), &new).and_then(|()| {
                std::fs::remove_file(&public)?;
                std::fs::rename(&new, &public)
                    // All conversations still share the files, and `public` says so.
                    .or_else(|e| std::fs::write(&public, "").and(Err(e)))
            });
            copied.or_else(|e| clear(&new).and(Err(e)))
        })
        .await??;
        Ok(())
    }
}

fn clear(folder: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

/// Everything in `from` but links and the vault, whose values never reach a model.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir(to)?;
    let entries = match std::fs::read_dir(from) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let (name, kind) = (entry.file_name(), entry.file_type()?);
        if name.eq_ignore_ascii_case(".vault") {
            continue;
        }
        if kind.is_dir() {
            copy_files(&entry.path(), &to.join(name))?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(name))?;
        }
    }
    Ok(())
}

/// Makes the server for one folder.
type Open<S> = Box<dyn Fn(&Path) -> Option<S> + Send + Sync>;

/// A server of an application's files. Each call runs in the folder of its level.
pub struct ByLevel<S> {
    folders: Folders,
    /// What the model is shown. No call reaches it.
    shown: S,
    open: Open<S>,
    writes: fn(&str) -> bool,
}

impl<S: ServerHandler> ByLevel<S> {
    /// `open` makes the server for one folder, and `writes` tells which tools can change a file
    /// there. `None` when the server cannot be made.
    pub fn new(
        folders: Folders,
        writes: fn(&str) -> bool,
        open: impl Fn(&Path) -> Option<S> + Send + Sync + 'static,
    ) -> Option<Self> {
        let shown = open(&folders.app.join(WORKSPACE))?;
        Some(Self {
            folders,
            shown,
            open: Box::new(open),
            writes,
        })
    }
}

impl<S: ServerHandler> ServerHandler for ByLevel<S> {
    fn get_info(&self) -> ServerInfo {
        self.shown.get_info()
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        self.shown.list_tools(request, context).await
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let folder = self
            .folders
            .for_call(&context.meta, (self.writes)(&request.name))
            .await
            .map_err(refused)?;
        let server = (self.open)(folder.path()).ok_or_else(|| refused(NOT_STORED))?;
        server.call_tool(request, context).await
    }
}

fn refused(why: impl Into<String>) -> ErrorData {
    ErrorData::new(ErrorCode::INVALID_PARAMS, why.into(), None)
}

/// The files `read_app` and `update_app` were asked for are in the folder of the caller's level.
/// `request` names that one afterwards. `None` for every other tool and file.
pub(crate) async fn of_a_chat(
    store: &ArtifactStore,
    request: &mut CallToolRequestParams,
    meta: &Meta,
) -> Result<Option<Folder>, ErrorData> {
    let writes = match request.name.as_ref() {
        "read_app" => false,
        "update_app" => true,
        _ => return Ok(None),
    };
    let Some(arguments) = request.arguments.as_mut() else {
        return Ok(None);
    };
    let text = |name: &str| arguments.get(name).and_then(|value| value.as_str());
    let (Some(id), Some(file)) = (text("id"), text("path").and_then(in_the_files)) else {
        return Ok(None);
    };
    if !store.exists(id) {
        return Ok(None);
    }
    let app = store.artifact_dir(id).map_err(|e| refused(e.to_string()))?;
    let folder = Folders::of(app)
        .for_call(meta, writes)
        .await
        .map_err(refused)?;
    let name = if folder.path().ends_with(PUBLIC) {
        PUBLIC
    } else {
        WORKSPACE
    };
    let path = Path::new(name).join(file);
    arguments.insert("path".to_string(), path.to_string_lossy().into());
    Ok(Some(folder))
}

/// What the chat that built an application is told of a file it wrote there.
pub(crate) const FROM_A_PRIVATE_CHAT: &str =
    "This chat is private, so only private conversations of the application can read this file.";

impl Folder {
    pub(crate) fn is_private(&self) -> bool {
        self.private
    }
}

/// Whether one of `paths` leads into the application's files.
pub(crate) fn any_in_the_files<'a>(mut paths: impl Iterator<Item = &'a str>) -> bool {
    paths.any(is_one_of_the_files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_drafter::store::ArtifactKind;
    use crate::agent_drafter::AgentDrafterServer;
    use crate::files_server;
    use crate::knowledge::tier::{capability_meta_value, CAPABILITY_TIER_META_KEY};
    use rmcp::model::NumberOrString;
    use serde_json::{json, Value};

    const PRIVATE_WRITER: &str = "a private chat that wrote a file";

    /// A store with one application, `demo`, from before this rule.
    struct Old {
        store: ArtifactStore,
        root: tempfile::TempDir,
    }

    impl Old {
        fn built_by(chat: Option<&str>) -> Self {
            ask_with(|app| {
                Box::pin(async move { Ok(app.session_id.as_deref() == Some(PRIVATE_WRITER)) })
            });
            let root = tempfile::tempdir().unwrap();
            let store = ArtifactStore::new(root.path().join("store"));
            let files = [("index.html".to_string(), "<main></main>".to_string())];
            let mut app = store
                .create_with_id(
                    "demo",
                    "Demo",
                    "",
                    ArtifactKind::Agentic,
                    "index.html",
                    &files,
                )
                .unwrap();
            app.session_id = chat.map(str::to_string);
            store.save_manifest(&app).unwrap();
            let old = Self { store, root };
            old.write("workspace/old.txt", "an older row");
            old.write("workspace/runs/one.txt", "a deeper row");
            old.write("workspace/.vault/KEY.enc", "sealed");
            old
        }

        fn app(&self) -> PathBuf {
            self.root.path().join("store/demo")
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.app().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }

        fn folders(&self) -> Folders {
            Folders::of(self.app())
        }

        /// The files server the application's agents get.
        fn files(&self) -> ByLevel<files_server::FilesServer> {
            let open =
                |folder: &Path| Some(files_server::for_workspace(folder.to_path_buf(), true));
            ByLevel::new(self.folders(), |tool| tool == "files_write", open).unwrap()
        }

        fn drafter(&self) -> AgentDrafterServer {
            AgentDrafterServer::with_root(self.root.path().join("store"))
        }
    }

    fn says(private: bool) -> Meta {
        let mut meta = Meta::new();
        let level = capability_meta_value(private).to_string();
        meta.0
            .insert(CAPABILITY_TIER_META_KEY.to_string(), Value::String(level));
        meta
    }

    /// What a tool answers, or why it refuses.
    async fn call(
        server: &impl ServerHandler,
        meta: Meta,
        name: &'static str,
        arguments: Value,
    ) -> String {
        let (_client, side) = tokio::io::duplex(64);
        // Only a served server has the peer a context needs.
        let any = files_server::for_workspace(PathBuf::from("."), false);
        let served = rmcp::service::serve_directly(any, side, None);
        let context = RequestContext {
            ct: Default::default(),
            id: NumberOrString::Number(1),
            meta,
            extensions: Default::default(),
            peer: served.peer().clone(),
        };
        let request = CallToolRequestParams {
            name: name.into(),
            arguments: arguments.as_object().cloned(),
            task: None,
            meta: None,
        };
        match server.call_tool(request, context).await {
            Ok(result) => {
                let texts = result.content.iter().filter_map(|part| part.as_text());
                texts
                    .map(|part| part.text.clone())
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Err(e) => e.message.to_string(),
        }
    }

    #[tokio::test]
    async fn public_conversations_keep_what_was_there_and_get_nothing_private() {
        let old = Old::built_by(None);
        let files = old.files();
        let read = |path: &str| json!({ "path": path });
        // Reading changes nothing. All conversations share the folder.
        assert_eq!(
            call(&files, says(true), "files_read", read("old.txt")).await,
            "an older row"
        );
        assert_eq!(
            call(&files, says(false), "files_read", read("old.txt")).await,
            "an older row"
        );
        let row = json!({ "path": "shared.txt", "content": "a public row" });
        call(&files, says(false), "files_write", row).await;
        assert_eq!(
            call(&files, says(true), "files_read", read("shared.txt")).await,
            "a public row"
        );
        assert!(!old.folders().are_apart());

        let row = json!({ "path": "bed.txt", "content": "bed nine" });
        assert_eq!(
            call(&files, says(true), "files_write", row).await,
            "wrote bed.txt"
        );
        assert!(old.folders().are_apart());
        assert_eq!(
            call(&files, says(true), "files_read", read("bed.txt")).await,
            "bed nine"
        );
        for (path, content) in [
            ("old.txt", "an older row"),
            ("runs/one.txt", "a deeper row"),
            ("shared.txt", "a public row"),
        ] {
            assert_eq!(
                call(&files, says(false), "files_read", read(path)).await,
                content
            );
        }
        let seen = call(&files, says(false), "files_read", read("bed.txt")).await;
        assert!(!seen.contains("bed nine"), "{seen}");
        let listed = call(&files, says(false), "files_list", json!({})).await;
        assert!(
            listed.contains("old.txt") && !listed.contains("bed.txt"),
            "{listed}"
        );
        assert!(!old.app().join(PUBLIC).join(".vault").exists());
        assert!(old.app().join("workspace/.vault/KEY.enc").exists());

        // From here on each has its own.
        let row = json!({ "path": "later.txt", "content": "a later public row" });
        call(&files, says(false), "files_write", row).await;
        assert!(!old.app().join("workspace/later.txt").exists());
    }

    #[tokio::test]
    async fn a_call_without_a_level_is_refused() {
        let old = Old::built_by(None);
        for (tool, path) in [("files_read", "old.txt"), ("files_write", "new.txt")] {
            let arguments = json!({ "path": path, "content": "x" });
            let said = call(&old.files(), Meta::new(), tool, arguments).await;
            assert_eq!(said, NO_LEVEL, "{tool}");
        }
        let arguments = json!({ "id": "demo", "path": "workspace/old.txt" });
        let said = call(&old.drafter(), Meta::new(), "read_app", arguments).await;
        assert_eq!(said, NO_LEVEL);
    }

    #[tokio::test]
    async fn an_older_application_is_asked_about_once() {
        let old = Old::built_by(Some(PRIVATE_WRITER));
        let read = json!({ "path": "old.txt" });
        let said = call(&old.files(), says(false), "files_read", read.clone()).await;
        assert!(!said.contains("an older row"), "{said}");
        let said = call(&old.files(), says(true), "files_read", read.clone()).await;
        assert_eq!(said, "an older row");

        // The chat became private after the question. What it wrote was public.
        let old = Old::built_by(None);
        old.folders().for_call(&says(false), false).await.unwrap();
        let mut app = old.store.load_manifest("demo").unwrap();
        app.session_id = Some(PRIVATE_WRITER.to_string());
        old.store.save_manifest(&app).unwrap();
        old.folders().for_call(&says(true), true).await.unwrap();
        let said = call(&old.files(), says(false), "files_read", read).await;
        assert_eq!(said, "an older row");
    }

    /// A page that opens on a public model says before its first call that there are other files.
    #[tokio::test]
    async fn an_older_application_is_asked_about_when_a_page_opens() {
        for (chat, apart) in [(Some(PRIVATE_WRITER), true), (None, false)] {
            let old = Old::built_by(chat);
            assert!(!old.folders().are_apart());
            for _ in 0..2 {
                assert_eq!(old.folders().are_apart_by_now().await, apart);
            }
            assert!(old.app().join(PUBLIC).exists(), "the answer is kept");
        }
    }

    #[tokio::test]
    async fn the_copy_waits_for_a_public_call() {
        let old = Old::built_by(None);
        let running = old.folders().for_call(&says(false), true).await.unwrap();
        let folders = old.folders();
        let first = tokio::spawn(async move { folders.for_call(&says(true), true).await });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert!(!first.is_finished());
        std::fs::write(running.path().join("half.txt"), "written meanwhile").unwrap();
        drop(running);
        first.await.unwrap().unwrap();
        let public = old.folders().for_call(&says(false), false).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(public.path().join("half.txt")).unwrap(),
            "written meanwhile"
        );
    }

    /// A private call writes nothing while the public ones cannot get their copy. They go on with
    /// the files they have, and the next private call tries again.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_copy_that_fails_is_tried_again() {
        use std::os::unix::fs::PermissionsExt as _;
        let old = Old::built_by(None);
        let locked = old.app().join("workspace/runs");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&locked).is_ok() {
            return; // root reads everything
        }
        for _ in 0..2 {
            let refused = old.folders().for_call(&says(true), true).await;
            assert_eq!(refused.unwrap_err(), NOT_STORED);
            assert!(!old.folders().are_apart());
            assert!(!old.app().join(COPYING).exists());
            let public = old.folders().for_call(&says(false), true).await.unwrap();
            assert!(public.path().ends_with(WORKSPACE));
        }
        old.folders().for_call(&says(true), false).await.unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        old.folders().for_call(&says(true), true).await.unwrap();
        let public = old.folders().for_call(&says(false), false).await.unwrap();
        assert!(public.path().ends_with(PUBLIC));
        assert!(public.path().join("runs/one.txt").is_file());
    }

    #[tokio::test]
    async fn the_chat_that_builds_an_application_has_the_files_of_its_level() {
        let old = Old::built_by(None);
        let drafter = old.drafter();
        let update =
            |path: &str, content: &str| json!({ "id": "demo", "path": path, "content": content });
        let read = |path: &str| json!({ "id": "demo", "path": path });
        let said = call(
            &drafter,
            says(false),
            "update_app",
            update("workspace/a.csv", "1"),
        )
        .await;
        assert!(!said.contains(FROM_A_PRIVATE_CHAT), "{said}");
        let said = call(
            &drafter,
            says(true),
            "update_app",
            update("./workspace/b.csv", "bed 9"),
        )
        .await;
        assert!(said.contains(FROM_A_PRIVATE_CHAT), "{said}");
        assert_eq!(
            call(&drafter, says(true), "read_app", read("workspace/b.csv")).await,
            "bed 9"
        );
        assert_eq!(
            call(&drafter, says(false), "read_app", read("workspace/a.csv")).await,
            "1"
        );
        for path in [
            "workspace/b.csv",
            "./workspace/./b.csv",
            "WORKSPACE/b.csv",
            // A Mac reads the long s as an s, and Windows leaves out a dot at the end.
            "work\u{17f}pace/b.csv",
            "workspace./b.csv",
            "src/../workspace/b.csv",
            ".workspace-public/b.csv",
            ".workspace-public/../workspace/b.csv",
        ] {
            let said = call(&drafter, says(false), "read_app", read(path)).await;
            assert!(!said.contains("bed 9"), "{path}: {said}");
        }
        let edit =
            json!({ "id": "demo", "path": "workspace/b.csv", "old_str": "bed", "new_str": "x" });
        let said = call(&drafter, says(false), "update_app", edit).await;
        assert!(said.starts_with("read "), "{said}");

        // A public chat adds a file for the public conversations.
        call(
            &drafter,
            says(false),
            "update_app",
            update("workspace/c.csv", "3"),
        )
        .await;
        let public = old.files();
        let said = call(
            &public,
            says(false),
            "files_read",
            json!({ "path": "c.csv" }),
        )
        .await;
        assert_eq!(said, "3");
        assert!(!old.app().join("workspace/c.csv").exists());
        // The other files of the application are everybody's.
        let page = call(&drafter, says(false), "read_app", read("index.html")).await;
        assert_eq!(page, "<main></main>");
    }

    #[tokio::test]
    async fn a_new_application_with_private_files_begins_apart() {
        let old = Old::built_by(None);
        let drafter = old.drafter();
        for (id, private, path, apart) in [
            ("one", true, "workspace/bed.csv", true),
            ("two", true, "src/more.ts", false),
            ("three", false, "workspace/bed.csv", false),
        ] {
            let made = json!({
                "id": id, "title": id, "kind": "static",
                "files": [{ "path": path, "content": "bed nine" }],
            });
            let said = call(&drafter, says(private), "create_app", made).await;
            assert!(said.contains("Created"), "{said}");
            let folders = Folders::of(old.root.path().join("store").join(id));
            assert_eq!(folders.are_apart(), apart, "{id}");
            let read = json!({ "id": id, "path": "workspace/bed.csv" });
            let said = call(&drafter, says(false), "read_app", read).await;
            assert_eq!(said == "bed nine", id == "three", "{id}: {said}");
        }
    }
}
