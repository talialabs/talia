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

use super::tab::Tab;
use super::text;
use crate::cdp::{BROWSER, CdpError};
use crate::chrome::launch::Running;

/// Upstream's `DOWNLOAD_LIMIT`: an older one of a tab is deleted.
const MOST_KEPT: usize = 20;
/// Upstream's `DOWNLOAD_MAX_BYTES`: a larger file is stopped, and not kept.
const MOST_BYTES: u64 = 1024 * 1024 * 1024;
/// How many a tab may have under way at once; upstream has no limit.
const MOST_UNDER_WAY: usize = 20;
/// Downloads stop when the disk of the state directory has less than this
/// left: a full one stops the server. Upstream's reserve for large uploads.
const LEAST_FREE: u64 = 1024 * 1024 * 1024;
const INCOMING: &str = "incoming";

/// SHA-256 of an address in full, which may be a `data:` one of any size.
pub(crate) type Address = [u8; 32];

pub(crate) fn address(url: &str) -> Address {
    Sha256::digest(url).into()
}

/// One file a tab holds.
#[derive(Clone, Debug)]
pub struct Saved {
    pub id: String,
    /// What the page called it.
    pub file_name: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    /// Where it came from, as a status says it.
    pub url: String,
    pub(crate) address: Address,
    pub completed_at: String,
    /// Which of the tab's downloads it is, counted from 1.
    number: u64,
}

/// A download the browser has finished writing.
pub(crate) struct Finished {
    url: String,
    address: Address,
    name: String,
    /// Where the browser wrote it.
    pub file: PathBuf,
}

/// What the end of a download leaves to do.
pub(crate) struct Ended {
    /// The tab it was begun for.
    pub tab: Weak<Tab>,
    pub address: Address,
    /// None for one that failed or was stopped.
    pub finished: Option<Finished>,
    /// The window opened for this download alone, to be closed.
    pub window: Option<(Arc<Running>, String)>,
}

struct Begun {
    browser: Weak<Running>,
    tab: Weak<Tab>,
    /// The tab's own context, which stopping the download has to name.
    context: Option<String>,
    window: Option<String>,
    url: String,
    address: Address,
    name: String,
}

#[derive(Debug, Default)]
struct Held {
    closed: bool,
    /// How many files the tab has been given.
    count: u64,
    saved: Vec<Saved>,
}

/// The files of one tab. Closed with the tab, after which none is kept.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    state: Mutex<Held>,
}

impl Kept {
    fn lock(&self) -> MutexGuard<'_, Held> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The oldest first.
    pub(crate) fn list(&self) -> Vec<Saved> {
        self.lock().saved.clone()
    }

    pub(crate) fn find(&self, id: &str) -> Option<Saved> {
        self.lock()
            .saved
            .iter()
            .find(|saved| saved.id == id)
            .cloned()
    }

    pub(crate) fn count(&self) -> u64 {
        self.lock().count
    }

    /// The newest from `address` of those that came after the first `since`.
    pub(crate) fn newest_since(&self, address: Address, since: u64) -> Option<Saved> {
        let state = self.lock();
        let newer = |saved: &&Saved| saved.number > since && saved.address == address;
        state.saved.iter().rev().find(newer).cloned()
    }
}

/// Where all downloads are, and those under way.
pub(crate) struct Downloads {
    root: PathBuf,
    swept: OnceCell<()>,
    begun: Mutex<HashMap<String, Begun>>,
}

/// Whether a download under way is to be stopped.
fn too_much(received: u64, total: u64, free: Option<u64>) -> bool {
    received > MOST_BYTES || total > MOST_BYTES || free.is_some_and(|free| free < LEAST_FREE)
}

/// Has the browser stop a download; it then says it was canceled.
fn cancel(browser: &Running, guid: &str, context: Option<&str>) {
    let mut params = json!({ "guid": guid });
    if let Some(context) = context {
        params["browserContextId"] = context.into();
    }
    // Sent at once; the answer says nothing.
    drop(
        browser
            .connection
            .send(BROWSER, "Browser.cancelDownload", params),
    );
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

    /// Tab ids are strings of clients; hashing keeps them out of the path. A
    /// tab that takes another's place, with its ids, has a directory of its
    /// own.
    fn directory_of(&self, tab: &Tab) -> PathBuf {
        let mut hash = Sha256::new();
        hash.update(&tab.thread_id);
        hash.update([0]);
        hash.update(&tab.tab_id);
        hash.update([0]);
        hash.update(tab.created.to_le_bytes());
        let name: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.root.join(name)
    }

    fn free(&self) -> Option<u64> {
        let disk = rustix::fs::statvfs(&self.root).ok()?;
        Some(disk.f_bavail.saturating_mul(disk.f_frsize))
    }

    /// Deletes what an earlier run left, once: whoever asks next waits for it.
    pub(crate) async fn swept(&self) {
        self.swept
            .get_or_init(|| async {
                if let Err(error) = tokio::fs::remove_dir_all(&self.root).await
                    && error.kind() != io::ErrorKind::NotFound
                {
                    tracing::warn!(%error, "earlier downloads were not deleted");
                }
            })
            .await;
    }

    /// Has a context of the browser, or its own, save what it downloads and
    /// say so.
    pub(crate) async fn accept(
        &self,
        browser: &Running,
        context: Option<&str>,
    ) -> Result<(), CdpError> {
        self.swept().await;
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

    /// `Browser.downloadWillBegin`, for the tab that asked: whose it is is
    /// decided now, while its frame is there. `window` is the one opened for
    /// this file alone. A download of no tab, or one more than a tab may
    /// have, is stopped.
    pub(crate) fn begin(
        &self,
        browser: &Arc<Running>,
        event: &Value,
        tab: Option<&Arc<Tab>>,
        window: Option<String>,
    ) {
        let Some(guid) = guid(&event["guid"]) else {
            return;
        };
        let text = |name: &str| event[name].as_str().unwrap_or_default();
        let url = text("url");
        let begun = Begun {
            browser: Arc::downgrade(browser),
            tab: tab.map_or_else(Weak::new, Arc::downgrade),
            context: tab.and_then(|tab| tab.own_context()),
            window,
            url: text::cut(&text::without_data_payload(url), 2048).to_owned(),
            address: address(url),
            name: text::cut(text("suggestedFilename"), 255).to_owned(),
        };
        let free = self.free();
        let mut map = self.begun_map();
        let under_way = map.values().filter(|other| other.tab.ptr_eq(&begun.tab));
        if tab.is_none() || under_way.count() >= MOST_UNDER_WAY || too_much(0, 0, free) {
            cancel(browser, guid, begun.context.as_deref());
        }
        map.insert(guid.to_owned(), begun);
    }

    /// `Browser.downloadProgress`: the download it ended, if it did. One that
    /// has grown too large, or fills the disk, is stopped here.
    pub(crate) fn progress(&self, event: &Value) -> Option<Ended> {
        let guid = guid(&event["guid"])?;
        let state = event["state"].as_str()?;
        if state == "inProgress" {
            let size = |name: &str| event[name].as_f64().map_or(0, |size| size as u64);
            let (received, total) = (size("receivedBytes"), size("totalBytes"));
            if too_much(received, total, self.free())
                && let Some(begun) = self.begun_map().get(guid)
                && let Some(browser) = begun.browser.upgrade()
            {
                cancel(&browser, guid, begun.context.as_deref());
            }
            return None;
        }
        let begun = self.begun_map().remove(guid)?;
        let Some(browser) = begun.browser.upgrade() else {
            self.discard_incoming(guid);
            return None;
        };
        let window = begun.window.map(|window| (browser, window));
        let finished = if state == "completed" {
            Some(Finished {
                url: begun.url,
                address: begun.address,
                name: begun.name,
                file: self.incoming().join(guid),
            })
        } else {
            self.discard_incoming(guid);
            None
        };
        Some(Ended {
            tab: begun.tab,
            address: begun.address,
            finished,
            window,
        })
    }

    /// Deletes what the browser wrote of a download, whole or in part.
    fn discard_incoming(&self, guid: &str) {
        let file = self.incoming().join(guid);
        discard(file.with_extension("crdownload"));
        discard(file);
    }

    /// The browser is gone, and says nothing more of what it was downloading.
    pub(crate) fn lose(&self, browser: &Arc<Running>) {
        let mut lost = Vec::new();
        self.begun_map().retain(|guid, begun| {
            let of_it = begun.browser.as_ptr() == Arc::as_ptr(browser);
            if of_it {
                lost.push(guid.clone());
            }
            !of_it
        });
        for guid in lost {
            self.discard_incoming(&guid);
        }
    }

    /// Stops what a closing tab has under way: closing its page does not.
    pub(crate) fn cancel_of(&self, tab: &Arc<Tab>) {
        let closing = Arc::downgrade(tab);
        for (guid, begun) in self.begun_map().iter() {
            if begun.tab.ptr_eq(&closing)
                && let Some(browser) = begun.browser.upgrade()
            {
                cancel(&browser, guid, begun.context.as_deref());
            }
        }
    }

    /// Moves a finished download to its tab; none for one that is not kept.
    pub(crate) async fn keep(
        &self,
        finished: &Finished,
        tab: &Tab,
        (id, completed_at): (String, String),
    ) -> io::Result<Option<Saved>> {
        let (file, kept) = (&finished.file, &tab.kept);
        let size_bytes = tokio::fs::metadata(file).await?.len();
        if size_bytes > MOST_BYTES || kept.lock().closed {
            discard(file.clone());
            return Ok(None);
        }
        let directory = self.directory_of(tab);
        private_directory(&directory).await?;
        let path = directory.join(format!("{id}{}", extension(&finished.name)));
        tokio::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600)).await?;
        tokio::fs::rename(file, &path).await?;
        let (saved, evicted) = {
            let mut state = kept.lock();
            if state.closed {
                // The tab closed while the file moved.
                drop(state);
                discard(path);
                return Ok(None);
            }
            state.count += 1;
            let saved = Saved {
                id,
                file_name: if finished.name.is_empty() {
                    "download".to_owned()
                } else {
                    finished.name.clone()
                },
                path,
                size_bytes,
                url: finished.url.clone(),
                address: finished.address,
                completed_at,
                number: state.count,
            };
            state.saved.push(saved.clone());
            let over = state.saved.len().saturating_sub(MOST_KEPT);
            let evicted: Vec<Saved> = state.saved.drain(..over).collect();
            (saved, evicted)
        };
        for old in evicted {
            discard(old.path);
        }
        Ok(Some(saved))
    }

    /// Deletes what a closing tab holds.
    pub(crate) async fn forget(&self, tab: &Tab) {
        {
            let mut state = tab.kept.lock();
            state.closed = true;
            state.saved.clear();
        }
        let directory = self.directory_of(tab);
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
    use super::{LEAST_FREE, MOST_BYTES, extension, guid, too_much};
    use serde_json::json;

    #[test]
    fn a_download_that_grows_too_large_or_fills_the_disk_is_stopped() {
        let (most, room) = (MOST_BYTES, Some(LEAST_FREE));
        assert!(!too_much(0, 0, None));
        assert!(!too_much(most, most, room));
        assert!(too_much(most + 1, 0, room));
        // Said before it has come that far.
        assert!(too_much(0, most + 1, room));
        assert!(too_much(0, 0, Some(LEAST_FREE - 1)));
    }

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
