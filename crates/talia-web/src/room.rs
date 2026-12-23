//! Disk room held for the large uploads under way, so that several at once do
//! not fill the disk (`reserveLargeUploadSpace`, `assets/AttachmentUpload.ts`).
//!
//! A send copies an upload into its thread, so a file needs its size twice,
//! and a reserve stays free. An upload keeps its whole claim until it ends,
//! however much of it is on the disk already: that errs on the safe side.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// What stays free.
const RESERVE: u64 = 1024 * 1024 * 1024;

/// The bytes free below a folder, `u64::MAX` when the system does not say.
pub type FreeDisk = Arc<dyn Fn(&Path) -> u64 + Send + Sync>;

pub(crate) fn of_this_machine() -> FreeDisk {
    Arc::new(|directory| {
        // A file system that does not report free space must not block uploads.
        rustix::fs::statfs(directory).map_or(u64::MAX, |disk| {
            let block = u64::try_from(disk.f_bsize).unwrap_or(0);
            disk.f_bavail.saturating_mul(block)
        })
    })
}

#[derive(Default)]
struct Claimed {
    now: u64,
    /// Every claim there has been, to see those made while the disk was asked.
    ever: u64,
}

pub(crate) struct Room {
    free: FreeDisk,
    claimed: Mutex<Claimed>,
}

/// Held until dropped.
pub(crate) struct Claim<'a> {
    room: &'a Room,
    bytes: u64,
}

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.room.claimed().now -= self.bytes;
    }
}

impl Room {
    pub(crate) fn new(free: FreeDisk) -> Self {
        Self {
            free,
            claimed: Mutex::default(),
        }
    }

    fn claimed(&self) -> MutexGuard<'_, Claimed> {
        self.claimed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Room for a file of `size` bytes below `directory`, or `None`.
    pub(crate) async fn take(&self, directory: &Path, size: u64) -> Option<Claim<'_>> {
        let bytes = size.saturating_mul(2);
        let (at_sample, ever_at_sample) = {
            let claimed = self.claimed();
            (claimed.now, claimed.ever)
        };
        let (free, directory) = (self.free.clone(), directory.to_owned());
        let free = tokio::task::spawn_blocking(move || free(&directory))
            .await
            .unwrap_or(u64::MAX);
        // The check and the claim are one step, so two uploads cannot take the
        // same room. One under way at or since the sample may not show in it.
        let mut claimed = self.claimed();
        let others = at_sample + (claimed.ever - ever_at_sample);
        if free < RESERVE.saturating_add(others).saturating_add(bytes) {
            return None;
        }
        claimed.now += bytes;
        claimed.ever += bytes;
        Some(Claim { room: self, bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1024 * 1024 * 1024;

    #[tokio::test]
    async fn uploads_in_progress_leave_less_room() {
        // The reserve, and twice 2 GiB.
        let room = Room::new(Arc::new(|_| 5 * GIB));
        let folder = Path::new("/nowhere");
        let first = room.take(folder, GIB).await;
        assert!(first.is_some());
        let second = room.take(folder, GIB).await;
        assert!(second.is_some());
        assert!(room.take(folder, 1).await.is_none());
        drop(first);
        assert!(room.take(folder, GIB).await.is_some());
    }

    #[test]
    fn a_folder_that_is_there_says_what_is_free() {
        assert!(of_this_machine()(Path::new(".")) > 0);
    }
}
