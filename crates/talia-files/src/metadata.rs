//! `filesystem.getMetadata`: what each of up to 64 host paths is, for the file
//! chips of a message. `null` for one that is missing, relative, on a network,
//! or the server's own.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::host::{expand_home, is_network_path, to_host_path};
use crate::mime;
use crate::node_path;
use crate::read::{Reader, TIMEOUT, joined, open_without_blocking};

/// Paths looked at at once.
const CONCURRENCY: usize = 8;
const HEADER: u64 = 512;

enum Found {
    Directory,
    Other,
    /// A file, and whether only its first bytes can say what it holds.
    File {
        length: u64,
        unnamed: bool,
    },
}

/// Blocks.
fn look(reader: &Reader, path: &str) -> Option<Found> {
    let found = std::fs::metadata(path).ok()?;
    // The server's state files answer like missing ones, as `readFile` refuses
    // them.
    if reader.internal.holds(path) {
        return None;
    }
    if found.is_dir() {
        return Some(Found::Directory);
    }
    if !found.is_file() {
        return Some(Found::Other);
    }
    Some(Found::File {
        length: found.len(),
        unnamed: node_path::extname(path).is_empty() && found.len() > 0,
    })
}

/// Blocks. A pipe that took the file's place does not hang the open.
fn header(path: &str) -> Option<&'static str> {
    let file = open_without_blocking(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(HEADER).read_to_end(&mut bytes).ok()?;
    mime::of_header(&bytes)
}

async fn mime_type(reader: &Reader, path: String) -> Option<&'static str> {
    let lanes = Arc::clone(&reader.lanes);
    let read = async move {
        let permit = lanes.acquire_owned().await;
        let work = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            header(&path)
        });
        joined(work.await)
    };
    talia_prims::clock::timeout(reader.clock.as_ref(), TIMEOUT, read)
        .await
        .flatten()
}

async fn one(reader: Reader, requested: String) -> Value {
    let host = to_host_path(reader.clock.as_ref(), &requested).await;
    let path = expand_home(&host, &reader.home);
    // Chips ask as soon as a message renders, and touching a network path makes
    // Windows sign in to its host.
    if !path.starts_with('/') || is_network_path(&path) {
        return Value::Null;
    }
    let (asked, at) = (reader.clone(), path.clone());
    let found = tokio::task::spawn_blocking(move || look(&asked, &at));
    match joined(found.await) {
        None => Value::Null,
        Some(Found::Directory) => json!({ "kind": "directory" }),
        Some(Found::Other) => json!({ "kind": "other" }),
        Some(Found::File { length, unnamed }) => {
            let mut fields = Map::new();
            fields.insert("kind".to_owned(), "file".into());
            fields.insert("byteLength".to_owned(), length.into());
            if unnamed && let Some(mime) = mime_type(&reader, path).await {
                fields.insert("mimeType".to_owned(), mime.into());
            }
            Value::Object(fields)
        }
    }
}

/// One entry for each of `paths`, in their order.
pub(crate) async fn get_metadata(reader: Reader, paths: Vec<String>) -> Value {
    let turns = Arc::new(Semaphore::new(CONCURRENCY));
    let mut looking = JoinSet::new();
    let mut asked: HashMap<&str, usize> = HashMap::new();
    for path in &paths {
        let next = asked.len();
        if asked.contains_key(path.as_str()) {
            continue;
        }
        asked.insert(path, next);
        let (turns, reader, path) = (Arc::clone(&turns), reader.clone(), path.clone());
        looking.spawn(async move {
            let _turn = turns.acquire_owned().await;
            (next, one(reader, path).await)
        });
    }
    let mut found = vec![Value::Null; asked.len()];
    while let Some(done) = looking.join_next().await {
        let (index, entry) = joined(done);
        found[index] = entry;
    }
    let entries: Vec<Value> = paths
        .iter()
        .map(|path| found[asked[path.as_str()]].clone())
        .collect();
    json!({ "entries": entries })
}
