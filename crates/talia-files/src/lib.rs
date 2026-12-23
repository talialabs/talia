//! The files and folders of a project: the `projects.*` file requests, the
//! folder picker and what goes with them, as upstream's `apps/server/src/
//! workspace/` answers them.

mod assets;
mod browse;
mod directory;
mod entries;
mod entries_errors;
mod errno;
mod favicon;
mod file_errors;
mod git;
mod host;
mod internal_paths;
mod known;
mod media_sizes;
mod metadata;
mod mime;
mod nested;
mod node_path;
mod read;
mod search;
mod workspace_paths;
mod write;

use std::sync::{Arc, Mutex, OnceLock};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{
    EnvironmentCapabilities, Feature, Need, Registry, RpcError, RpcRequest, ServerOptions, Want,
};
use talia_kernel::{
    Env, FileAssets, FileIndex, MediaSizes, ProjectFavicons, SettingsReader, WorktreeRestore,
};
use talia_store::Store;
use tokio::sync::Semaphore;

use crate::errno::lossy;
use crate::file_errors::FileError;
use crate::git::Git;
use crate::internal_paths::Internal;
use crate::known::Known;
use crate::search::{ContentQuery, ContentResult, Indexes, Kind};

/// What the requests are answered from.
pub struct Files {
    env: Need<Env>,
    options: Need<ServerOptions>,
    home: String,
    /// What a relative path is resolved against: the server's own directory.
    process_cwd: String,
    reads: Arc<Semaphore>,
    links: Arc<Semaphore>,
    git: Git,
    indexes: Indexes,
    store: Need<Store>,
    settings: Want<dyn SettingsReader>,
    /// The HTML pages opened in the app, to tell an edited one.
    previews: Arc<Mutex<assets::Previews>>,
    preview_process: OnceLock<String>,
    /// Where each project's icon was found.
    icons: favicon::Kept,
    /// Says where nothing may be written ([`Self::heed`]).
    worktrees: OnceLock<Want<dyn WorktreeRestore>>,
}

impl Files {
    #[must_use]
    pub fn new(
        env: Need<Env>,
        options: Need<ServerOptions>,
        store: Need<Store>,
        settings: Want<dyn SettingsReader>,
        home: String,
        process_cwd: String,
    ) -> Arc<Self> {
        Arc::new(Self {
            git: Git::new(env.clone(), options.clone()),
            indexes: Indexes::default(),
            icons: favicon::Kept::default(),
            worktrees: OnceLock::new(),
            store,
            settings,
            previews: Arc::default(),
            preview_process: OnceLock::new(),
            env,
            options,
            home,
            process_cwd,
            reads: Arc::new(Semaphore::new(read::LANES)),
            links: Arc::new(Semaphore::new(browse::PENDING_LINKS)),
        })
    }

    /// Has `writeFile` refuse what `worktrees` calls unfinished. Without it
    /// nothing is refused.
    pub fn heed(&self, worktrees: Want<dyn WorktreeRestore>) {
        let _ = self.worktrees.set(worktrees);
    }

    /// Files of the machine for signed URLs, which `talia-web` signs and
    /// serves.
    #[must_use]
    pub fn assets(self: &Arc<Self>) -> Arc<dyn FileAssets> {
        Arc::new(assets::Assets(Arc::clone(self)))
    }

    /// The server's own state, which is not served.
    fn internal(&self) -> Internal {
        Internal {
            state_dir: lossy(&self.options.get().state_dir),
            process_cwd: self.process_cwd.clone(),
        }
    }

    /// The projects' icons, which `talia-web` signs and serves.
    #[must_use]
    pub fn favicons(self: &Arc<Self>) -> Arc<dyn ProjectFavicons> {
        Arc::new(favicon::Favicons(Arc::clone(self)))
    }

    fn reader(&self) -> read::Reader {
        read::Reader {
            clock: Arc::clone(&self.env.get().clock),
            home: self.home.clone(),
            internal: self.internal(),
            lanes: Arc::clone(&self.reads),
        }
    }

    /// `projects.readFile`, with the payload as the server decoded it.
    pub async fn read_file(&self, payload: &Value) -> Result<Value, RpcError> {
        let request = read::Request {
            cwd: text(payload, "cwd")?,
            path: text(payload, "relativePath")?,
            allow_missing: payload["allowMissing"] == Value::Bool(true),
        };
        let (cwd, path) = (request.cwd.clone(), request.path.clone());
        read::read_file(self.reader(), request)
            .await
            .map_err(|error| {
                RpcError::Fail(error.wire("ProjectReadFileError", "read", &cwd, &path))
            })
    }

    /// Why the file may not be written: git did not finish the worktree that it
    /// is in. What else is wrong with the request is `write`'s to say.
    async fn unfinished(&self, request: &Arc<write::Request>) -> Option<String> {
        let worktrees = self.worktrees.get()?.get()?;
        let (request, process_cwd) = (Arc::clone(request), self.process_cwd.clone());
        let folder = search::blocking(move || write::folder(&request, &process_cwd));
        worktrees.unfinished(&folder.await.ok()?).await
    }

    /// `projects.writeFile`. talia takes one more field, `expected`: the SHA-256,
    /// in hex, of the contents as the client last read them. If the file has others
    /// by now nothing is written, and the error is a `ProjectFileChangedError`.
    pub async fn write_file(&self, payload: &Value) -> Result<Value, RpcError> {
        let request = write::Request {
            cwd: text(payload, "cwd")?,
            path: text(payload, "relativePath")?,
            contents: text(payload, "contents")?,
            // Never overlooked: whoever sends it counts on it.
            expected: match payload.get("expected") {
                None => None,
                Some(_) => Some(text(payload, "expected")?),
            },
        };
        let (cwd, path) = (request.cwd.clone(), request.path.clone());
        let refused = |error: FileError| {
            RpcError::Fail(error.wire("ProjectWriteFileError", "write", &cwd, &path))
        };
        let known = Arc::new(Known {
            store: self.store.clone(),
            settings: self.settings.clone(),
            git: self.git.clone(),
            home: self.home.clone(),
            process_cwd: self.process_cwd.clone(),
            worktrees: lossy(&self.options.get().base_dir.join("worktrees")),
        });
        if let Some(refusal) = known.refusal(&cwd).await {
            return Err(refused(FileError::UnknownWorkspace(refusal)));
        }
        let request = Arc::new(request);
        if let Some(why) = self.unfinished(&request).await {
            return Err(refused(FileError::Unfinished(why)));
        }
        let process_cwd = self.process_cwd.clone();
        let written = search::blocking(move || write::write(&request, &process_cwd))
            .await
            .map_err(refused)?;
        // A new file changes what there is to find; the watcher sees new
        // contents by itself.
        if written.created {
            self.refresh(&cwd, false).await;
        }
        Ok(json!({ "relativePath": written.relative }))
    }

    /// `projects.searchEntries`.
    pub async fn search_entries(&self, payload: &Value) -> Result<Value, RpcError> {
        let cwd = text(payload, "cwd")?;
        let query = text(payload, "query")?;
        let limit = payload["limit"]
            .as_u64()
            .ok_or_else(|| RpcError::Die("Missing integer field 'limit'".to_owned()))?;
        let search = entries::Search {
            cwd: cwd.clone(),
            query: query.clone(),
            limit: usize::try_from(limit).unwrap_or(usize::MAX),
            kind: match payload["kind"].as_str() {
                Some("file") => Some(Kind::File),
                Some("directory") => Some(Kind::Directory),
                _ => None,
            },
            image_only: payload["imageOnly"] == Value::Bool(true),
        };
        self.search(search)
            .await
            .map(|found| found.wire())
            .map_err(|error| {
                RpcError::Fail(error.search_wire(
                    "ProjectSearchEntriesError",
                    "entries",
                    &cwd,
                    &query,
                    limit,
                ))
            })
    }

    /// `projects.searchContents`.
    pub async fn search_contents(&self, payload: &Value) -> Result<Value, RpcError> {
        self.contents(payload, true).await
    }

    /// The same, answered as while the content index is still being built.
    #[doc(hidden)]
    pub async fn search_contents_before_index(&self, payload: &Value) -> Result<Value, RpcError> {
        self.contents(payload, false).await
    }

    /// Whether content searches of `cwd` are answered from the index yet.
    #[doc(hidden)]
    pub async fn content_index_ready(&self, cwd: &str) -> bool {
        self.content_ready(cwd).await
    }

    async fn contents(&self, payload: &Value, use_index: bool) -> Result<Value, RpcError> {
        let cwd = text(payload, "cwd")?;
        let limit = payload["limit"]
            .as_u64()
            .ok_or_else(|| RpcError::Die("Missing integer field 'limit'".to_owned()))?;
        let query = ContentQuery {
            query: text(payload, "query")?,
            limit: usize::try_from(limit).unwrap_or(usize::MAX),
            case_sensitive: payload["caseSensitive"] == Value::Bool(true),
            whole_word: payload["wholeWord"] == Value::Bool(true),
            use_regex: payload["useRegex"] == Value::Bool(true),
        };
        self.search_in_files(&cwd, &query, use_index)
            .await
            .map(ContentResult::wire)
            .map_err(|error| {
                RpcError::Fail(error.search_wire(
                    "ProjectSearchContentsError",
                    "contents",
                    &cwd,
                    &query.query,
                    limit,
                ))
            })
    }

    /// `projects.listEntries`.
    pub async fn list_entries(&self, payload: &Value) -> Result<Value, RpcError> {
        let cwd = text(payload, "cwd")?;
        let directory = payload["directoryPath"].as_str().map(str::to_owned);
        self.list(&cwd, directory)
            .await
            .map_err(|error| RpcError::Fail(error.list_wire(&cwd)))
    }

    /// `projects.listIgnoredFiles`.
    pub async fn list_ignored_files(&self, payload: &Value) -> Result<Value, RpcError> {
        let cwd = text(payload, "cwd")?;
        let query = payload["query"].as_str().unwrap_or_default();
        self.list_ignored(&cwd, query)
            .await
            .map_err(|error| RpcError::Fail(error.list_wire(&cwd)))
    }

    /// `filesystem.getMetadata`.
    pub async fn get_metadata(&self, payload: &Value) -> Result<Value, RpcError> {
        let paths = payload["paths"]
            .as_array()
            .ok_or_else(|| RpcError::Die("Missing array field 'paths'".to_owned()))?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        Ok(metadata::get_metadata(self.reader(), paths).await)
    }

    /// `filesystem.browse`.
    pub async fn browse(&self, payload: &Value) -> Result<Value, RpcError> {
        let request = browse::Request {
            partial: text(payload, "partialPath")?,
            cwd: payload["cwd"].as_str().map(str::to_owned),
        };
        let browser = browse::Browser {
            clock: Arc::clone(&self.env.get().clock),
            home: self.home.clone(),
            process_cwd: self.process_cwd.clone(),
            links: Arc::clone(&self.links),
        };
        let asked = request.clone();
        browse::browse(browser, request)
            .await
            .map_err(|error| RpcError::Fail(error.wire(&asked)))
    }
}

/// A string the payload's schema requires.
fn text(payload: &Value, name: &str) -> Result<String, RpcError> {
    payload[name]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| RpcError::Die(format!("Missing string field '{name}'")))
}

#[async_trait]
impl FileIndex for Files {
    async fn refresh_after_run(&self, cwd: &str) {
        self.refresh(cwd, true).await;
    }
}

/// The files and folders of projects.
pub struct FilesFeature;

impl Feature for FilesFeature {
    fn name(&self) -> &'static str {
        "files"
    }

    fn register(&self, app: &mut Registry) {
        let files = Files::new(
            app.needs(),
            app.needs(),
            app.needs(),
            app.wants(),
            std::env::home_dir()
                .map(|home| lossy(&home))
                .unwrap_or_default(),
            std::env::current_dir()
                .map(|dir| lossy(&dir))
                .unwrap_or_else(|_| "/".to_owned()),
        );
        files.heed(app.wants());
        app.provides::<dyn ProjectFavicons>(files.favicons());
        app.provides::<dyn FileIndex>(Arc::clone(&files) as _);
        app.provides::<dyn FileAssets>(files.assets());
        let sizes = media_sizes::Sizes(app.needs());
        app.provides::<dyn MediaSizes>(Arc::new(sizes));
        // The app offers to copy ignored files to another machine only with these.
        app.slot::<EnvironmentCapabilities>()
            .announce(&["ignoredFileListing", "ignoredFileSearch"]);
        // Said either way: where it says no, `C:\\x` in prose stays text.
        let drives = host::opens_drive_paths("wslpath".as_ref());
        app.slot::<EnvironmentCapabilities>()
            .0
            .insert("windowsDrivePaths".to_owned(), drives.into());
        let service = Arc::clone(&files);
        app.unary("projects.readFile", move |request: RpcRequest| {
            let files = Arc::clone(&service);
            async move { files.read_file(&request.payload).await }
        });
        let service = Arc::clone(&files);
        app.unary("projects.writeFile", move |request: RpcRequest| {
            let files = Arc::clone(&service);
            async move { files.write_file(&request.payload).await }
        });
        let service = Arc::clone(&files);
        app.unary("projects.searchEntries", move |request: RpcRequest| {
            let files = Arc::clone(&service);
            async move { files.search_entries(&request.payload).await }
        });
        let service = Arc::clone(&files);
        app.unary("projects.searchContents", move |request: RpcRequest| {
            let files = Arc::clone(&service);
            async move { files.search_contents(&request.payload).await }
        });
        let service = Arc::clone(&files);
        app.unary("projects.listEntries", move |request: RpcRequest| {
            let files = Arc::clone(&service);
            async move { files.list_entries(&request.payload).await }
        });
        let service = Arc::clone(&files);
        app.unary("projects.listIgnoredFiles", move |request: RpcRequest| {
            let files = Arc::clone(&service);
            async move { files.list_ignored_files(&request.payload).await }
        });
        let service = Arc::clone(&files);
        app.unary("filesystem.getMetadata", move |request: RpcRequest| {
            let files = Arc::clone(&service);
            async move { files.get_metadata(&request.payload).await }
        });
        app.unary("filesystem.browse", move |request: RpcRequest| {
            let files = Arc::clone(&files);
            async move { files.browse(&request.payload).await }
        });
    }
}
