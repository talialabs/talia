//! What compressing files may cost. Anybody may ask for the web app's files, so
//! many at once must not mean as many copies in memory: only [`SLOTS`] bodies
//! are read and compressed at a time, and a file of the web app once for each
//! algorithm, after which its compressed bytes are kept. What else is held whole
//! in memory while it is sent counts against [`HELD`], for as long as that takes.

use std::collections::HashMap;
use std::io::{Read as _, Seek as _};
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Bytes;
use futures_util::FutureExt as _;
use futures_util::future::{BoxFuture, Shared};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::compress::Algorithm;
use crate::reply::Body;

/// Bodies in memory to be compressed, of up to 16 MiB each.
const SLOTS: usize = 2;

/// Files of the web app that wait for a slot or have one. More than a page asks
/// for at once.
const WAITING: usize = 64;

/// Bytes that are in memory anyway and take no time worth a slot.
const SMALL: usize = 64 * 1024;

/// All bodies that are held whole for one answer each, together. A reader may
/// take hours over one.
const HELD: usize = 128 * 1024 * 1024;

/// Bytes with their part of [`HELD`], which they give back when they are sent.
struct Held(Bytes, #[allow(dead_code)] OwnedSemaphorePermit);

impl AsRef<[u8]> for Held {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// Which file, by device and inode, whatever name it was asked for by, and what
/// tells one version of it from the next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Version {
    pub file: (u64, u64),
    pub stamp: String,
}

/// Shared by everybody who waits for the same compression.
type Outcome = Result<Bytes, Arc<std::io::Error>>;
type Packing = Shared<BoxFuture<'static, Outcome>>;

type Kept = HashMap<((u64, u64), Algorithm), (String, Packing)>;

#[derive(Clone)]
pub(crate) struct Packer {
    slots: Arc<Semaphore>,
    waiting: Arc<Semaphore>,
    held: Arc<Semaphore>,
    kept: Arc<Mutex<Kept>>,
}

impl Default for Packer {
    fn default() -> Self {
        Self {
            slots: Arc::new(Semaphore::new(SLOTS)),
            waiting: Arc::new(Semaphore::new(WAITING)),
            held: Arc::new(Semaphore::new(HELD)),
            kept: Arc::default(),
        }
    }
}

impl Packer {
    /// Room for a body of `size` bytes, if there is any left. Small ones are free.
    fn room(&self, size: u64) -> Option<OwnedSemaphorePermit> {
        let size = usize::try_from(size).unwrap_or(HELD).min(HELD);
        let counted = if size > SMALL { size } else { 0 };
        let counted = u32::try_from(counted).ok()?;
        Arc::clone(&self.held).try_acquire_many_owned(counted).ok()
    }

    /// `bytes`, counted until they are sent, or `None` when too many are held.
    pub(crate) fn hold(&self, bytes: Bytes) -> Option<Bytes> {
        let room = self.room(bytes.len() as u64)?;
        Some(Bytes::from_owner(Held(bytes, room)))
    }

    /// `body` compressed, or `None` when too much is being compressed already:
    /// it is then left as it is, to be sent like that.
    pub(crate) async fn pack(
        &self,
        body: &mut Body,
        version: Option<&Version>,
        algorithm: Algorithm,
    ) -> Result<Option<Bytes>, Arc<std::io::Error>> {
        if let (Some(version), Body::File { .. }) = (version, &*body) {
            let Some(packing) = self.shared(body, version, algorithm) else {
                return Ok(None);
            };
            return packing.await.map(Some);
        }
        let slot = match body {
            Body::Bytes(bytes) if bytes.len() <= SMALL => None,
            _ => match Arc::clone(&self.slots).try_acquire_owned() {
                Ok(slot) => Some(slot),
                Err(_) => return Ok(None),
            },
        };
        let Some(room) = self.room(body.len()) else {
            return Ok(None);
        };
        let body = std::mem::replace(body, Body::Empty);
        // It outlives a client that leaves, and so has to hold the slot itself.
        let job = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            compress(body, algorithm)
        });
        let bytes = outcome(job.await)?.into();
        Ok(Some(Bytes::from_owner(Held(bytes, room))))
    }

    /// The one compression of a file: what it gave, what is under way, or a new
    /// one if there is room.
    fn shared(&self, body: &Body, version: &Version, algorithm: Algorithm) -> Option<Packing> {
        let Body::File { path, offset, len } = body else {
            return None;
        };
        let key = (version.file, algorithm);
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((stamp, packing)) = kept.get(&key)
            && *stamp == version.stamp
        {
            return Some(packing.clone());
        }
        let waiting = Arc::clone(&self.waiting).try_acquire_owned().ok()?;
        let body = Body::File {
            path: path.clone(),
            offset: *offset,
            len: *len,
        };
        let (packer, stamp) = (self.clone(), version.stamp.clone());
        // A task of its own: whoever asked first may leave.
        let task = tokio::spawn(async move {
            let _waiting = waiting;
            let slot = packer.slots.acquire_owned().await;
            let slot = slot.map_err(|closed| Arc::new(std::io::Error::other(closed)))?;
            let job = tokio::task::spawn_blocking(move || {
                let _slot = slot;
                compress(body, algorithm)
            });
            let packed = outcome(job.await);
            if packed.is_err() {
                let mut kept = packer.kept.lock().unwrap_or_else(PoisonError::into_inner);
                // The next request tries again.
                if kept.get(&key).is_some_and(|(of, _)| *of == stamp) {
                    kept.remove(&key);
                }
            }
            packed.map(|mut bytes| {
                bytes.shrink_to_fit();
                Bytes::from(bytes)
            })
        });
        let packing = async move {
            task.await
                .unwrap_or_else(|failed| Err(Arc::new(std::io::Error::other(failed))))
        };
        let packing = packing.boxed().shared();
        kept.insert(key, (version.stamp.clone(), packing.clone()));
        Some(packing)
    }
}

fn outcome(
    job: Result<std::io::Result<Vec<u8>>, tokio::task::JoinError>,
) -> Result<Vec<u8>, Arc<std::io::Error>> {
    job.map_err(std::io::Error::other)
        .flatten()
        .map_err(Arc::new)
}

fn compress(body: Body, algorithm: Algorithm) -> std::io::Result<Vec<u8>> {
    match body {
        // A stream is never negotiated for compression.
        Body::Empty | Body::Stream(_) => Ok(Vec::new()),
        Body::Bytes(bytes) => algorithm.compress(&bytes),
        Body::File { path, offset, len } => {
            algorithm.compress(&read(std::fs::File::open(path)?, offset, len)?)
        }
        Body::Open { file, offset, len } => algorithm.compress(&read(file, offset, len)?),
    }
}

/// Fails when the file is shorter than it was: it is being written, and must not
/// be kept like that.
fn read(mut file: std::fs::File, offset: u64, len: u64) -> std::io::Result<Vec<u8>> {
    file.seek(std::io::SeekFrom::Start(offset))?;
    let mut data = Vec::new();
    file.take(len).read_to_end(&mut data)?;
    if (data.len() as u64) < len {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    /// The answers of all routes share what compressing may cost.
    #[tokio::test]
    async fn an_answer_goes_out_as_it_is_while_others_are_compressed() {
        use axum::http::{HeaderMap, Method, header};

        let ask = async || {
            let answer = (
                [(header::CONTENT_TYPE, "text/plain")],
                "x".repeat(SMALL * 2),
            );
            let answer = axum::response::IntoResponse::into_response(answer);
            let accept = [(header::ACCEPT_ENCODING, "gzip".parse().unwrap())];
            let accept = HeaderMap::from_iter(accept);
            let answer = crate::reply::around(answer, &Method::GET, &accept).await;
            answer.headers().contains_key(header::CONTENT_ENCODING)
        };
        assert!(ask().await);
        let slots = Arc::clone(&crate::reply::ROUTES.slots);
        let all = slots.acquire_many_owned(SLOTS as u32).await.unwrap();
        assert!(!ask().await);
        drop(all);
        assert!(ask().await);
    }

    const TEXT: &str = "Something that is worth compressing. ";

    fn written(folder: &Path, name: &str) -> PathBuf {
        let path = folder.join(name);
        std::fs::write(&path, TEXT.repeat(5_000)).unwrap();
        path
    }

    fn file(path: &Path) -> Body {
        Body::File {
            path: path.to_owned(),
            offset: 0,
            len: std::fs::metadata(path).map_or(0, |file| file.len()),
        }
    }

    fn version(number: u64, stamp: &str) -> Version {
        Version {
            file: (1, number),
            stamp: stamp.to_owned(),
        }
    }

    async fn pack(packer: &Packer, path: &Path, version: &Version) -> Option<Bytes> {
        let mut body = file(path);
        let packed = packer.pack(&mut body, Some(version), Algorithm::Gzip);
        packed.await.unwrap()
    }

    #[tokio::test]
    async fn a_file_is_compressed_once_for_everybody() {
        let folder = tempfile::tempdir().unwrap();
        let path = written(folder.path(), "a.js");
        let packer = Packer::default();
        let first = version(1, "a");
        let all = (0..400).map(|_| pack(&packer, &path, &first));
        let all = futures_util::future::join_all(all).await;
        let one = all[0].clone().unwrap();
        assert_eq!(
            one,
            Algorithm::Gzip
                .compress(&std::fs::read(&path).unwrap())
                .unwrap()
        );
        // The same bytes, not the like.
        assert!(all.iter().flatten().all(|got| got.as_ptr() == one.as_ptr()));
        assert_eq!(all.iter().flatten().count(), 400);

        // A new version of it takes the old one's place.
        std::fs::write(&path, "new ".repeat(500)).unwrap();
        let new = pack(&packer, &path, &version(1, "b")).await.unwrap();
        assert_ne!(new, one);
        assert_eq!(packer.kept.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn what_finds_no_slot_goes_out_as_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let path = written(folder.path(), "a.json");
        let packer = Packer::default();
        let slots = Arc::clone(&packer.slots);
        let taken = slots
            .try_acquire_many(u32::try_from(SLOTS).unwrap())
            .unwrap();

        // Not a file of the web app: it is not waited for.
        let mut body = file(&path);
        let packed = packer.pack(&mut body, None, Algorithm::Zstd).await.unwrap();
        assert!(packed.is_none());
        assert!(matches!(&body, Body::File { path: still, .. } if *still == path));
        let mut large = Body::Bytes(vec![1; SMALL + 1].into());
        let packed = packer
            .pack(&mut large, None, Algorithm::Zstd)
            .await
            .unwrap();
        assert!(packed.is_none());
        let mut small = Body::Bytes(vec![1; SMALL].into());
        let packed = packer
            .pack(&mut small, None, Algorithm::Zstd)
            .await
            .unwrap();
        assert!(packed.is_some());

        // Files of the web app wait, though only so many.
        let first = version(0, "a");
        for number in 0..WAITING as u64 {
            let waits = pack(&packer, &path, &version(number, "a")).now_or_never();
            assert!(waits.is_none());
        }
        assert!(pack(&packer, &path, &version(1_000, "a")).await.is_none());
        // Whoever asked for the first has left; the next still gets it.
        drop(taken);
        assert!(pack(&packer, &path, &first).await.is_some());
    }

    #[tokio::test]
    async fn what_is_held_has_a_limit_until_it_is_sent() {
        let folder = tempfile::tempdir().unwrap();
        let path = written(folder.path(), "a.json");
        let packer = Packer::default();
        let mut body = file(&path);
        let packed = packer.pack(&mut body, None, Algorithm::Gzip).await.unwrap();
        // Part of it on its way is all of it held.
        let part = packed.unwrap().slice(..1);
        assert!(packer.room(HELD as u64).is_none());
        drop(part);
        let all = packer.room(HELD as u64 * 2).unwrap();
        assert!(packer.room(SMALL as u64).is_some());
        let mut body = file(&path);
        let packed = packer.pack(&mut body, None, Algorithm::Gzip).await.unwrap();
        assert!(packed.is_none());
        assert!(matches!(body, Body::File { .. }));
        let page = Bytes::from(vec![1; SMALL + 1]);
        assert!(packer.hold(page.clone()).is_none());
        drop(all);
        assert_eq!(packer.hold(page.clone()).unwrap(), page);
    }

    #[tokio::test]
    async fn a_failure_is_not_kept() {
        let folder = tempfile::tempdir().unwrap();
        let packer = Packer::default();
        let path = folder.path().join("late.js");
        let late = version(1, "a");
        let mut body = file(&path);
        let packed = packer.pack(&mut body, Some(&late), Algorithm::Brotli);
        packed.await.unwrap_err();
        written(folder.path(), "late.js");
        // Shorter than it was when it was looked at.
        let mut body_of_more = Body::File {
            path: path.clone(),
            offset: 0,
            len: 1024 * 1024,
        };
        let packed = packer.pack(&mut body_of_more, Some(&late), Algorithm::Brotli);
        packed.await.unwrap_err();
        let mut body = file(&path);
        let packed = packer.pack(&mut body, Some(&late), Algorithm::Brotli);
        assert!(packed.await.unwrap().is_some());
    }
}
