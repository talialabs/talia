//! What pages of the server browser download, for the person watching to fetch
//! and the agent to read (`saveDownload` of `preview/ServerBrowser.ts`).
//!
//! Chromium writes into a directory of ours under a name it gives the
//! download; a finished file moves into its tab's directory. Both are for the
//! server's user alone, and no name a page chose reaches the disk but an
//! extension of letters and digits. What is kept is known only in memory, so
//! an earlier run's files are deleted before the first browser may write.

use std::collections::HashMap;
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::OnceCell;

use super::text;
use crate::cdp::{BROWSER, CdpError};
use crate::chrome::launch::Running;

/// Upstream's `DOWNLOAD_LIMIT`: an older one of a tab is deleted.
const MOST_KEPT: usize = 20;
/// Upstream's `DOWNLOAD_MAX_BYTES`: a larger file is not kept.
const MOST_BYTES: u64 = 1024 * 1024 * 1024;
const INCOMING: &str = "incoming";

/// One file a tab holds.
#[derive(Clone, Debug)]
pub struct Saved {
    pub id: String,
    /// What the page called it.
    pub file_name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    /// Where it came from, in full.
    pub url: String,
    pub completed_at: String,
}

/// A download the browser has finished writing.
pub(crate) struct Finished {
    pub browser: Arc<Running>,
    /// The frame that asked for it.
    pub frame: String,
    pub url: String,
    pub name: String,
    /// Where the browser wrote it.
    pub file: PathBuf,
}

/// What the end of a download leaves to do.
pub(crate) struct Ended {
    /// None for one that failed.
    pub finished: Option<Finished>,
    /// The window opened for this download alone, to be closed.
    pub window: Option<(Arc<Running>, String)>,
}

struct Begun {
    browser: Weak<Running>,
    frame: String,
    window: Option<String>,
    url: String,
    name: String,
}

/// The files of one tab. Closed with the tab, after which none is kept.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    state: Mutex<(bool, Vec<Saved>)>,
}

impl Kept {
    fn lock(&self) -> MutexGuard<'_, (bool, Vec<Saved>)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The oldest first.
    pub(crate) fn list(&self) -> Vec<Saved> {
        self.lock().1.clone()
    }

    pub(crate) fn find(&self, id: &str) -> Option<Saved> {
        self.lock().1.iter().find(|saved| saved.id == id).cloned()
    }

    /// The newest that came from `url`.
    pub(crate) fn from(&self, url: &str) -> Option<Saved> {
        let state = self.lock();
        state.1.iter().rev().find(|saved| saved.url == url).cloned()
    }
}

/// Where all downloads are, and those under way.
pub(crate) struct Downloads {
    root: PathBuf,
    swept: OnceCell<()>,
    begun: Mutex<HashMap<String, Begun>>,
}

/// A directory only the server's user enters.
async fn private_directory(path: &Path) -> io::Result<()> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&path)?;
        // One that was there keeps its mode otherwise.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
    })
    .await
    .map_err(io::Error::other)?
}

/// What Chromium calls a download, which becomes a file name of ours.
fn guid(value: &Value) -> Option<&str> {
    value.as_str().filter(|guid| {
        !guid.is_empty() && guid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

/// The extension a saved file takes, which is how a client picks a viewer.
fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_lowercase)
        .filter(|extension| {
            (1..=10).contains(&extension.len())
                && extension.chars().all(|c| c.is_ascii_alphanumeric())
        })
        .map(|extension| format!(".{extension}"))
        .unwrap_or_default()
}

impl Downloads {
    pub(crate) fn new(state_dir: &Path) -> Self {
        Self {
            root: state_dir.join("server-browser").join("downloads"),
            swept: OnceCell::new(),
            begun: Mutex::default(),
        }
    }

    fn begun_map(&self) -> MutexGuard<'_, HashMap<String, Begun>> {
        self.begun.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn incoming(&self) -> PathBuf {
        self.root.join(INCOMING)
    }

    /// Tab ids are strings of clients; hashing keeps them out of the path.
    fn directory_of(&self, thread_id: &str, tab_id: &str) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(thread_id);
        hash.update([0]);
        hash.update(tab_id);
        let name: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.root.join(name)
    }

    /// Has a context of the browser, or its own, save what it downloads and
    /// say so.
    pub(crate) async fn accept(
        &self,
        browser: &Running,
        context: Option<&str>,
    ) -> Result<(), CdpError> {
        self.swept
            .get_or_init(|| async {
                if let Err(error) = tokio::fs::remove_dir_all(&self.root).await
                    && error.kind() != io::ErrorKind::NotFound
                {
                    tracing::warn!(%error, "earlier downloads were not deleted");
                }
            })
            .await;
        let incoming = self.incoming();
        // Without it the browser fails each download, which the log explains.
        if let Err(error) = private_directory(&incoming).await {
            tracing::warn!(%error, "there is no directory for downloads");
        }
        let mut wanted = json!({
            "behavior": "allowAndName",
            "downloadPath": incoming.to_string_lossy(),
            "eventsEnabled": true,
        });
        if let Some(context) = context {
            wanted["browserContextId"] = context.into();
        }
        browser
            .connection
            .send(BROWSER, "Browser.setDownloadBehavior", wanted)
            .await
            .map(drop)
    }

    /// `Browser.downloadWillBegin`. `opener` is the page that opened the
    /// window that downloads, when that window is for this file alone.
    pub(crate) fn begin(&self, browser: &Arc<Running>, event: &Value, opener: Option<String>) {
        let Some(guid) = guid(&event["guid"]) else {
            return;
        };
        let text = |name: &str| event[name].as_str().unwrap_or_default().to_owned();
        let (frame, window) = match opener {
            Some(opener) => (opener, Some(text("frameId"))),
            None => (text("frameId"), None),
        };
        let begun = Begun {
            browser: Arc::downgrade(browser),
            frame,
            window,
            url: text("url"),
            name: text("suggestedFilename"),
        };
        self.begun_map().insert(guid.to_owned(), begun);
    }

    /// `Browser.downloadProgress`: the download it ended, if it did.
    pub(crate) fn progress(&self, event: &Value) -> Option<Ended> {
        let guid = guid(&event["guid"])?;
        let state = event["state"].as_str()?;
        if state == "inProgress" {
            return None;
        }
        let begun = self.begun_map().remove(guid)?;
        let file = self.incoming().join(guid);
        let Some(browser) = begun.browser.upgrade() else {
            discard(file);
            return None;
        };
        let window = begun.window.map(|window| (Arc::clone(&browser), window));
        let finished = if state == "completed" {
            Some(Finished {
                browser,
                frame: begun.frame,
                url: begun.url,
                name: begun.name,
                file,
            })
        } else {
            discard(file);
            None
        };
        Some(Ended { finished, window })
    }

    /// Moves a finished download to its tab; none for one that is not kept.
    pub(crate) async fn keep(
        &self,
        finished: &Finished,
        (thread_id, tab_id): (&str, &str),
        kept: &Kept,
        (id, completed_at): (String, String),
    ) -> io::Result<Option<Saved>> {
        let file = &finished.file;
        let size_bytes = tokio::fs::metadata(file).await?.len();
        if size_bytes > MOST_BYTES || kept.lock().0 {
            discard(file.clone());
            return Ok(None);
        }
        let directory = self.directory_of(thread_id, tab_id);
        private_directory(&directory).await?;
        let path = directory.join(format!("{id}{}", extension(&finished.name)));
        tokio::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).await?;
        tokio::fs::rename(file, &path).await?;
        let file_name = text::cut(&finished.name, 255);
        let saved = Saved {
            id,
            file_name: if file_name.is_empty() {
                "download".to_owned()
            } else {
                file_name.to_owned()
            },
            path: path.clone(),
            size_bytes,
            url: finished.url.clone(),
            completed_at,
        };
        let evicted: Vec<Saved> = {
            let mut state = kept.lock();
            if state.0 {
                // The tab closed while the file moved.
                drop(state);
                discard(path);
                return Ok(None);
            }
            state.1.push(saved.clone());
            let over = state.1.len().saturating_sub(MOST_KEPT);
            state.1.drain(..over).collect()
        };
        for old in evicted {
            discard(old.path);
        }
        Ok(Some(saved))
    }

    /// Deletes what a closing tab holds.
    pub(crate) async fn forget(&self, (thread_id, tab_id): (&str, &str), kept: &Kept) {
        {
            let mut state = kept.lock();
            state.0 = true;
            state.1.clear();
        }
        let directory = self.directory_of(thread_id, tab_id);
        if let Err(error) = tokio::fs::remove_dir_all(directory).await
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "a tab's downloads were not deleted");
        }
    }
}

/// Deletes a file nothing refers to, in its own time.
pub(crate) fn discard(file: PathBuf) {
    tokio::spawn(async move {
        let _ = tokio::fs::remove_file(file).await;
    });
}

#[cfg(test)]
mod tests {
    use super::{extension, guid};
    use serde_json::json;

    #[test]
    fn only_a_plain_extension_of_a_pages_name_is_taken() {
        for (name, taken) in [
            ("report.PDF", ".pdf"),
            ("a.tar.gz", ".gz"),
            ("../../etc/passwd", ""),
            ("x./../../y", ""),
            (".bashrc", ""),
            ("trailing.", ""),
            ("odd.p d", ""),
            ("long.abcdefghijk", ""),
            ("", ""),
        ] {
            assert_eq!(extension(name), taken, "{name}");
        }
        assert_eq!(guid(&json!("6f1a-9B")), Some("6f1a-9B"));
        for bad in [json!(""), json!("../x"), json!("a/b"), json!(1)] {
            assert_eq!(guid(&bad), None);
        }
    }
}
