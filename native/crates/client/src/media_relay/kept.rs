//! The parts of videos and sounds that have come, on this computer's disk.
//!
//! Each file of a server's has one here that has no name: it is taken out of its folder as soon as it
//! is made. So no one else can open it, and the system frees it when the app ends, however it ends.
//! All together have [`Room::shared`]'s limit, for all servers; what was not used for longest goes
//! first, a file at a time, and of a file that is alone its oldest parts.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::{FileExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::lock;

/// Parts are kept in blocks of this many bytes, and only whole ones: at 20 Mbit/s one takes 7 ms.
pub(super) const BLOCK: u64 = 16 * 1024;
/// For all servers together.
const MOST: u64 = 1024 * 1024 * 1024;
/// And no more than this part of what the disk has left.
const SHARE: u64 = 10;
/// Files that are open for it. A Mac allows an app 256.
const FILES: usize = 48;

/// What all that is kept has to share.
pub(crate) struct Room {
    most: u64,
    /// The first in which a file can be made is taken.
    folders: Vec<PathBuf>,
    all: Mutex<Vec<Weak<Kept>>>,
    /// Counts what is used, so that the oldest is known.
    turn: AtomicU64,
    /// The turn of the last start. Only of that file the rest is got.
    started: AtomicU64,
}

impl Room {
    pub(crate) fn new(most: u64, folders: Vec<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            most,
            folders,
            all: Mutex::default(),
            turn: AtomicU64::new(1),
            started: AtomicU64::new(0),
        })
    }

    /// The one of this app.
    pub(crate) fn shared() -> Arc<Self> {
        static ROOM: OnceLock<Arc<Room>> = OnceLock::new();
        let make = || {
            let mut folders = vec![std::env::temp_dir()];
            if cfg!(target_os = "linux") {
                // The other one is often in memory there.
                folders.insert(0, PathBuf::from("/var/tmp"));
            }
            Self::new(MOST, folders)
        };
        Arc::clone(ROOM.get_or_init(make))
    }

    fn turn(&self) -> u64 {
        self.turn.fetch_add(1, Ordering::Relaxed)
    }

    /// The person has started a file, of whatever server. Its number, until the next is started.
    pub(super) fn start(&self) -> u64 {
        let turn = self.turn();
        self.started.store(turn, Ordering::Relaxed);
        turn
    }

    pub(super) fn is_last(&self, start: u64) -> bool {
        self.started.load(Ordering::Relaxed) == start
    }

    /// How much may be kept now, where `used` is.
    fn limit(&self, used: u64) -> u64 {
        let left = { self.folders.iter() }.find_map(|folder| rustix::fs::statvfs(folder).ok());
        let left = left.map_or(0, |disk| disk.f_bavail.saturating_mul(disk.f_frsize));
        self.most.min(left.saturating_add(used) / SHARE)
    }

    fn live(all: &mut Vec<Weak<Kept>>) -> Vec<Arc<Kept>> {
        all.retain(|one| one.strong_count() > 0);
        all.iter().filter_map(Weak::upgrade).collect()
    }

    /// The bytes on the disk.
    pub(crate) fn used(&self) -> u64 {
        let all = Self::live(&mut lock(&self.all));
        all.iter().map(|one| one.used()).sum()
    }

    /// Whether so many bytes of one file can be kept.
    pub(super) fn holds(&self, size: u64) -> bool {
        size <= self.limit(self.used())
    }

    /// In blocks.
    pub(super) fn quarter(&self) -> u64 {
        self.limit(self.used()) / 4 / BLOCK
    }

    fn file(&self) -> io::Result<File> {
        let mut last = io::Error::from(io::ErrorKind::NotFound);
        for folder in &self.folders {
            match unnamed(folder) {
                Ok(file) => return Ok(file),
                Err(error) => last = error,
            }
        }
        Err(last)
    }
}

/// A file that only this process has.
fn unnamed(folder: &Path) -> io::Result<File> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let path = folder.join(format!("talia-media-{name}"));
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true).mode(0o600);
    let file = options.open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

/// Where a block lies in the file.
#[derive(Clone, Copy)]
struct Slot {
    place: u64,
    /// Another one for whatever is written there next.
    id: u64,
    turn: u64,
}

#[derive(Default)]
struct Blocks {
    file: Option<Arc<File>>,
    at: HashMap<u64, Slot>,
    free: Vec<u64>,
    /// The places the file has, taken and free.
    places: u64,
}

/// The parts of one file of a server's.
pub(super) struct Kept {
    room: Arc<Room>,
    size: u64,
    turn: AtomicU64,
    blocks: Mutex<Blocks>,
}

impl Kept {
    pub(super) fn new(room: &Arc<Room>, size: u64) -> Arc<Self> {
        let kept = Arc::new(Self {
            room: Arc::clone(room),
            size,
            turn: AtomicU64::new(room.turn()),
            blocks: Mutex::default(),
        });
        lock(&room.all).push(Arc::downgrade(&kept));
        kept
    }

    pub(super) fn room(&self) -> &Room {
        &self.room
    }

    /// How many blocks the whole file has.
    pub(super) fn count(&self) -> u64 {
        self.size.div_ceil(BLOCK)
    }

    fn length(&self, block: u64) -> usize {
        let left = self.size.saturating_sub(block * BLOCK).min(BLOCK);
        usize::try_from(left).unwrap_or(0)
    }

    pub(super) fn has(&self, block: u64) -> bool {
        lock(&self.blocks).at.contains_key(&block)
    }

    pub(super) fn is_whole(&self) -> bool {
        lock(&self.blocks).at.len() as u64 == self.count()
    }

    /// The first block from `from` on that is not here, and where those end that are missing with it.
    pub(super) fn hole(&self, from: u64) -> Option<(u64, u64)> {
        let blocks = lock(&self.blocks);
        let count = self.count();
        let first = (from..count).find(|block| !blocks.at.contains_key(block))?;
        let end = (first..count).find(|block| blocks.at.contains_key(block));
        Some((first, end.unwrap_or(count)))
    }

    fn used(&self) -> u64 {
        lock(&self.blocks).places * BLOCK
    }

    fn empty(&self) -> Blocks {
        std::mem::take(&mut *lock(&self.blocks))
    }

    /// Lets a sixteenth go, the parts that were not used for longest.
    fn shrink(&self) -> bool {
        let mut blocks = lock(&self.blocks);
        let mut old: Vec<(u64, u64)> = { blocks.at.iter() }
            .map(|(block, slot)| (slot.turn, *block))
            .collect();
        old.sort_unstable();
        old.truncate(old.len().div_ceil(16));
        for (_, block) in &old {
            if let Some(slot) = blocks.at.remove(block) {
                blocks.free.push(slot.place);
            }
        }
        !old.is_empty()
    }

    /// A place to write a block to.
    fn place(&self) -> io::Result<(Arc<File>, u64)> {
        // Closed after the lock is open again: the system may need a while to free a large file.
        let mut gone = Vec::new();
        // One after the other, over all servers.
        let mut all = lock(&self.room.all);
        loop {
            let live = Room::live(&mut all);
            let used = live.iter().map(|one| one.used()).sum();
            let mut others: Vec<&Arc<Kept>> = { live.iter() }
                .filter(|one| !std::ptr::eq(Arc::as_ptr(one), self) && one.used() > 0)
                .collect();
            others.sort_unstable_by_key(|one| one.turn.load(Ordering::Relaxed));
            let fits = used + BLOCK <= self.room.limit(used) && others.len() < FILES;
            {
                let mut blocks = lock(&self.blocks);
                if let Some(file) = blocks.file.clone()
                    && let Some(place) = blocks.free.pop()
                {
                    return Ok((file, place));
                }
                if fits {
                    let file = match &blocks.file {
                        Some(file) => Arc::clone(file),
                        None => Arc::new(self.room.file()?),
                    };
                    blocks.file = Some(Arc::clone(&file));
                    blocks.places += 1;
                    return Ok((file, blocks.places - 1));
                }
            }
            match others.first() {
                Some(oldest) => gone.push(oldest.empty()),
                None if self.shrink() => {}
                None => return Err(io::ErrorKind::StorageFull.into()),
            }
        }
    }

    /// Writes whole blocks from `first` on; the file's last one is shorter. Waits for the disk.
    pub(super) fn write(&self, first: u64, bytes: &[u8]) -> io::Result<()> {
        self.turn.store(self.room.turn(), Ordering::Relaxed);
        let mut rest = bytes;
        for block in first.. {
            let length = self.length(block);
            if length == 0 || rest.len() < length {
                break;
            }
            let (one, more) = rest.split_at(length);
            rest = more;
            if self.has(block) {
                continue;
            }
            let (file, place) = self.place()?;
            let written = file.write_all_at(one, place * BLOCK);
            let mut blocks = lock(&self.blocks);
            // It may have been emptied meanwhile.
            if !{ blocks.file.as_ref() }.is_some_and(|now| Arc::ptr_eq(now, &file)) {
                continue;
            }
            let turn = self.room.turn();
            let slot = Slot {
                place,
                id: turn,
                turn,
            };
            let spare = match written {
                Ok(()) => { blocks.at.insert(block, slot) }.map(|slot| slot.place),
                Err(_) => Some(place),
            };
            blocks.free.extend(spare);
            written?;
        }
        Ok(())
    }

    /// The bytes from block `first` on, as far as they are here and at most `most` blocks. None when
    /// the first is not here. Waits for the disk.
    pub(super) fn read(&self, first: u64, most: usize) -> Option<Vec<u8>> {
        let (file, slots) = {
            let mut blocks = lock(&self.blocks);
            let file = blocks.file.clone()?;
            let turn = self.room.turn();
            self.turn.store(turn, Ordering::Relaxed);
            let mut slots = Vec::new();
            for block in (first..).take(most) {
                let Some(slot) = blocks.at.get_mut(&block) else {
                    break;
                };
                slot.turn = turn;
                slots.push(*slot);
            }
            (file, slots)
        };
        let mut bytes = Vec::with_capacity(slots.len() * self.length(first));
        for (block, slot) in (first..).zip(&slots) {
            let from = bytes.len();
            bytes.resize(from + self.length(block), 0);
            if file
                .read_exact_at(&mut bytes[from..], slot.place * BLOCK)
                .is_err()
            {
                bytes.truncate(from);
                break;
            }
        }
        // A place that was given to another block meanwhile may have been written over.
        let blocks = lock(&self.blocks);
        let same = { blocks.file.as_ref() }.is_some_and(|now| Arc::ptr_eq(now, &file));
        let still = { (first..).zip(&slots) }.take_while(|(block, slot)| {
            same && { blocks.at.get(block) }.is_some_and(|now| now.id == slot.id)
        });
        let good: usize = still.map(|(block, _)| self.length(block)).sum();
        bytes.truncate(good);
        (!bytes.is_empty()).then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(blocks: u64) -> (tempfile::TempDir, Arc<Room>) {
        let folder = tempfile::tempdir().unwrap();
        let room = Room::new(blocks * BLOCK, vec![folder.path().to_owned()]);
        (folder, room)
    }

    fn block(of: u8) -> Vec<u8> {
        vec![of; usize::try_from(BLOCK).unwrap()]
    }

    #[test]
    fn what_was_written_is_read_and_what_is_missing_is_known() {
        let (folder, room) = room(100);
        let kept = Kept::new(&room, 5 * BLOCK + 3);
        assert_eq!(kept.count(), 6);
        kept.write(1, &[block(1), block(2)].concat()).unwrap();
        // The last is short, and half a block is none.
        kept.write(5, &[7; 3]).unwrap();
        kept.write(3, &[9; 10]).unwrap();
        assert_eq!(kept.read(1, 9), Some([block(1), block(2)].concat()));
        assert_eq!(kept.read(5, 9), Some(vec![7; 3]));
        assert_eq!(kept.read(0, 9), None);
        assert_eq!(kept.hole(0), Some((0, 1)));
        assert_eq!(kept.hole(1), Some((3, 5)));
        assert_eq!(kept.hole(5), None);
        // Nobody else finds it.
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
        assert_eq!(room.used(), 3 * BLOCK);
        drop(kept);
        assert_eq!(room.used(), 0);
    }

    #[test]
    fn the_file_that_was_not_used_for_longest_goes_first() {
        let (_folder, room) = room(4);
        let [first, second, third] = [1, 2, 3].map(|_| Kept::new(&room, 9 * BLOCK));
        first.write(0, &[block(1), block(1)].concat()).unwrap();
        second.write(0, &[block(2), block(2)].concat()).unwrap();
        assert!(first.read(0, 1).is_some());
        third.write(0, &block(3)).unwrap();
        assert!(first.has(0) && first.has(1) && third.has(0));
        assert!(!second.has(0) && !second.has(1));
        assert_eq!(room.used(), 3 * BLOCK);
    }

    #[test]
    fn one_that_is_larger_than_the_room_keeps_its_newest_parts() {
        let (_folder, room) = room(4);
        let kept = Kept::new(&room, 20 * BLOCK);
        assert!(!room.holds(20 * BLOCK) && room.holds(4 * BLOCK));
        for at in 0..10 {
            kept.write(at, &block(u8::try_from(at).unwrap())).unwrap();
            assert!(room.used() <= 4 * BLOCK);
        }
        assert_eq!(kept.read(6, 9).map(|bytes| bytes.len()), Some(4 * 16384));
        assert_eq!(kept.read(9, 1), Some(block(9)));
        assert!(!kept.has(5));
    }

    #[test]
    fn where_nothing_can_be_kept_it_says_so() {
        let (_folder, none) = room(0);
        assert!(Kept::new(&none, BLOCK).write(0, &block(1)).is_err());
        let nowhere = Room::new(BLOCK, vec![PathBuf::from("/nowhere/at/all")]);
        assert!(Kept::new(&nowhere, BLOCK).write(0, &block(1)).is_err());
    }
}
