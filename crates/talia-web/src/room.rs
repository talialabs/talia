//! Disk room held for the large uploads in progress
//! (`reserveLargeUploadSpace`, `assets/AttachmentUpload.ts`). A send copies the
//! upload into its thread, so a file needs its size twice, plus a reserve.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Left free whatever is uploaded.
const RESERVE: u64 = 1024 * 1024 * 1024;

/// The bytes a user may still write under a folder.
pub(crate) type FreeBytes = fn(&Path) -> u64;

pub(crate) struct Room {
    free: FreeBytes,
    claims: Mutex<Claims>,
}

#[derive(Default)]
struct Claims {
    /// By the uploads in progress.
    now: u64,
    /// By all there ever were.
    ever: u64,
}

/// The room of one upload, given back when dropped.
pub(crate) struct Held<'a> {
    room: &'a Room,
    bytes: u64,
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.room.claims().now -= self.bytes;
    }
}

/// `statfs`; a file system that does not say must not block uploads.
pub(crate) fn free_bytes(directory: &Path) -> u64 {
    rustix::fs::statvfs(directory)
        .map_or(u64::MAX, |disk| disk.f_bavail.saturating_mul(disk.f_bsize))
}

impl Room {
    pub(crate) fn new(free: FreeBytes) -> Self {
        Self {
            free,
            claims: Mutex::default(),
        }
    }

    fn claims(&self) -> MutexGuard<'_, Claims> {
        self.claims.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Room for an upload of `size` bytes under `directory`, when there is any.
    pub(crate) async fn reserve(&self, directory: &Path, size: u64) -> Option<Held<'_>> {
        let bytes = size.saturating_mul(2);
        let (held, ever) = {
            let claims = self.claims();
            (claims.now, claims.ever)
        };
        let free = self.free;
        let directory = directory.to_owned();
        let free = tokio::task::spawn_blocking(move || free(&directory)).await;
        let free = free.unwrap_or(u64::MAX);
        let mut claims = self.claims();
        // An upload that was running or began while the disk was asked may not
        // show in the answer, so its claim counts.
        let claimed = held + (claims.ever - ever);
        if free < RESERVE.saturating_add(claimed).saturating_add(bytes) {
            return None;
        }
        claims.now += bytes;
        claims.ever += bytes;
        Some(Held { room: self, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    #[tokio::test]
    async fn uploads_in_progress_leave_less_room() {
        // The reserve, and twice 2 GiB.
        let room = Room::new(|_| 5 * GIB);
        let folder = Path::new("/nowhere");
        let first = room.reserve(folder, GIB).await;
        assert!(first.is_some());
        let second = room.reserve(folder, GIB).await;
        assert!(second.is_some());
        assert!(room.reserve(folder, 1).await.is_none());
        drop(first);
        assert!(room.reserve(folder, GIB).await.is_some());
    }

    #[test]
    fn a_folder_that_is_there_says_what_is_free() {
        assert!(free_bytes(Path::new(".")) > 0);
    }
}
