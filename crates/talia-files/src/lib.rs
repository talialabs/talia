//! The files and folders of a project: the `projects.*` file requests, the
//! folder picker and what goes with them, as upstream's `apps/server/src/
//! workspace/` answers them.

mod browse;
mod errno;
mod file_errors;
mod host;
mod internal_paths;
mod metadata;
mod mime;
mod node_path;
mod read;
mod workspace_paths;

use std::sync::Arc;

use serde_json::Value;
use talia_app::{Feature, Need, Registry, RpcError, RpcRequest, ServerOptions};
use talia_kernel::Env;
use tokio::sync::Semaphore;

use crate::errno::lossy;
use crate::internal_paths::Internal;

/// What the requests are answered from.
pub struct Files {
    env: Need<Env>,
    options: Need<ServerOptions>,
    home: String,
    /// What a relative path is resolved against: the server's own directory.
    process_cwd: String,
    reads: Arc<Semaphore>,
    links: Arc<Semaphore>,
}

impl Files {
    #[must_use]
    pub fn new(
        env: Need<Env>,
        options: Need<ServerOptions>,
        home: String,
        process_cwd: String,
    ) -> Arc<Self> {
        Arc::new(Self {
            env,
            options,
            home,
            process_cwd,
            reads: Arc::new(Semaphore::new(read::LANES)),
            links: Arc::new(Semaphore::new(browse::PENDING_LINKS)),
        })
    }

    fn reader(&self) -> read::Reader {
        read::Reader {
            clock: Arc::clone(&self.env.get().clock),
            home: self.home.clone(),
            internal: Internal {
                state_dir: lossy(&self.options.get().state_dir),
                process_cwd: self.process_cwd.clone(),
            },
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
            std::env::home_dir()
                .map(|home| lossy(&home))
                .unwrap_or_default(),
            std::env::current_dir()
                .map(|dir| lossy(&dir))
                .unwrap_or_else(|_| "/".to_owned()),
        );
        let service = Arc::clone(&files);
        app.unary("projects.readFile", move |request: RpcRequest| {
            let files = Arc::clone(&service);
            async move { files.read_file(&request.payload).await }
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
