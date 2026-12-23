//! What the models of a session's folders take (`runModelRefresh` of
//! `v2/adapter.ts`): read once a folder lists any, and again when OpenCode says
//! a list changed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use talia_prims::{Clock, timeout};

use super::INVENTORY;
use crate::v2::api::Api;

/// What a model takes, by `provider/model`.
#[derive(Clone, Default)]
pub(super) struct Model {
    pub window: Option<i64>,
    pub variants: Vec<String>,
}

#[derive(Default)]
struct Folder {
    listed: Mutex<HashMap<String, Model>>,
    /// How often the list was said to have changed.
    changes: AtomicU64,
    /// That number as the last read began; held while one runs.
    read: tokio::sync::Mutex<Option<u64>>,
}

impl Folder {
    fn get(&self, slug: &str) -> Option<Model> {
        let listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
        listed.get(slug).cloned()
    }

    fn is_empty(&self) -> bool {
        let listed = self.listed.lock().unwrap_or_else(PoisonError::into_inner);
        listed.is_empty()
    }
}

/// By folder.
#[derive(Default)]
pub(super) struct Models(Mutex<HashMap<String, Arc<Folder>>>);

/// `directoryKey`: without the slashes at the end.
fn key(directory: &str) -> &str {
    match directory.trim_end_matches('/') {
        "" => "/",
        trimmed => trimmed,
    }
}

pub(super) fn same_folder(one: &str, other: &str) -> bool {
    key(one) == key(other)
}

impl Models {
    fn folder(&self, directory: &str) -> Arc<Folder> {
        let mut folders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(folders.entry(key(directory).to_owned()).or_default())
    }

    pub fn listed(&self, directory: &str, slug: &str) -> Option<Model> {
        self.folder(directory).get(slug)
    }

    /// The model, after a read where the folder has listed none. A list that is
    /// being read again is not waited for.
    pub async fn model(
        &self,
        api: &Api,
        clock: &dyn Clock,
        directory: &str,
        slug: &str,
    ) -> Option<Model> {
        let folder = self.folder(directory);
        if folder.is_empty() {
            read(&folder, api, clock, directory, true).await;
        }
        folder.get(slug)
    }

    /// The list of `directory`, or of every folder, changed. Returns the
    /// folders to [`Self::refresh`].
    pub fn changed(&self, directory: Option<&str>) -> Vec<String> {
        let folders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = folders.iter().filter(|(of, _)| {
            let wanted = directory.map(key);
            wanted.is_none_or(|wanted| wanted == of.as_str())
        });
        changed
            .map(|(of, folder)| {
                folder.changes.fetch_add(1, Ordering::Relaxed);
                of.clone()
            })
            .collect()
    }

    pub async fn refresh(&self, api: &Api, clock: &dyn Clock, directory: &str) {
        read(&self.folder(directory), api, clock, directory, false).await;
    }
}

/// Reads the list until no change was announced while it did: a change during a
/// read means the answer may be the older one. So a burst is read once or
/// twice. Who needs a model and finds a read running asks for itself, so as not
/// to wait for a request that may hang.
async fn read(folder: &Folder, api: &Api, clock: &dyn Clock, directory: &str, mut missing: bool) {
    let mut read = match folder.read.try_lock() {
        Ok(read) => read,
        Err(_) if missing => return fetch(folder, api, clock, directory).await,
        Err(_) => folder.read.lock().await,
    };
    loop {
        let changes = folder.changes.load(Ordering::Relaxed);
        if *read == Some(changes) && !(missing && folder.is_empty()) {
            return;
        }
        missing = false;
        fetch(folder, api, clock, directory).await;
        *read = Some(changes);
    }
}

/// One read. A cold server's empty list is not kept.
async fn fetch(folder: &Folder, api: &Api, clock: &dyn Clock, directory: &str) {
    let answer = timeout(clock, INVENTORY, api.list("/api/model", Some(directory))).await;
    let listed: HashMap<String, Model> = answer
        .and_then(Result::ok)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let provider = model["providerID"].as_str()?;
            let id = model["id"].as_str()?;
            let limit = &model["limit"];
            let variants = model["variants"].as_array().into_iter().flatten();
            Some((
                format!("{provider}/{id}"),
                Model {
                    window: limit["input"]
                        .as_i64()
                        .or_else(|| limit["context"].as_i64()),
                    variants: variants
                        .filter_map(|it| it["id"].as_str().map(str::to_owned))
                        .collect(),
                },
            ))
        })
        .collect();
    if !listed.is_empty() {
        *folder.listed.lock().unwrap_or_else(PoisonError::into_inner) = listed;
    }
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::http::header;
    use axum::routing::get;
    use serde_json::json;
    use talia_prims::SystemClock;
    use tokio::sync::Notify;

    use super::*;
    use crate::client::Http;

    /// A list asked for while a `model.updated` comes may be the older one.
    #[tokio::test]
    async fn a_list_that_changes_while_it_is_read_is_asked_again() {
        let reads = Arc::new(AtomicU64::new(0));
        let asked = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let app = {
            let (reads, asked) = (Arc::clone(&reads), Arc::clone(&asked));
            let release = Arc::clone(&release);
            Router::new().route(
                "/api/model",
                get(move || async move {
                    let read = reads.fetch_add(1, Ordering::Relaxed);
                    // The first answer is what was listed when it was asked.
                    let window = if read == 0 { 1000 } else { 2000 };
                    if read == 0 {
                        asked.notify_one();
                        release.notified().await;
                    }
                    let model = json!({
                        "providerID": "p", "id": "m", "variants": [],
                        "limit": { "context": window },
                    });
                    let kind = [(header::CONTENT_TYPE, "application/json")];
                    (kind, json!({ "data": [model] }).to_string())
                }),
            )
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let clock = Arc::new(SystemClock::default());
        let api = Api::new(Http::default(), &url, "", clock.clone());
        let models = Models::default();

        let first = models.model(&api, &*clock, "/work/", "p/m");
        let change = async {
            asked.notified().await;
            let changed = models.changed(Some("/work"));
            assert_eq!(changed, ["/work"]);
            assert_eq!(models.changed(Some("/elsewhere")), Vec::<String>::new());
            release.notify_one();
        };
        let (first, ()) = tokio::join!(first, change);
        assert_eq!(first.and_then(|it| it.window), Some(2000));
        assert_eq!(reads.load(Ordering::Relaxed), 2);
        // The refresh the change asked for finds it read.
        models.refresh(&api, &*clock, "/work").await;
        assert_eq!(reads.load(Ordering::Relaxed), 2);
    }
}
