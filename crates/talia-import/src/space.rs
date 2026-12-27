//! Whether the disks have room, before anything is copied: a disk that fills
//! half way leaves a person with nothing but the wait.

use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result, file};
use crate::source::{Before, How, Source};
use crate::{antigravity, files, size};

// Measured (`tests/space/measure`) for made-up databases of many shapes on ext4,
// XFS, btrfs and APFS: the worst of each, before the margin. In hundredths of
// what the source's database holds, or in parts of its messages.

/// What the upgrade makes a database larger by that lacks an index for the search.
const UPGRADE: u64 = 15;
/// What a small upgrade, ending the work, and leaving out what is newer change.
const CHANGES: u64 = 3;
/// The indexes for the search, of the messages.
const SEARCH: u64 = 4;
/// What sorting for them takes in the temporary folder, of the messages.
const SORT: u64 = 6;
/// The same for the other indexes, of what the database holds.
const SORT_OTHERS: u64 = 6;
/// The records of threads in the old format, of their messages, and the same
/// while they are made.
const CONVERTED: u64 = 8;
const CONVERTING: u64 = 16;
/// The first migration of the second generation: threads from before it are in
/// the old format.
const SECOND_GENERATION: u32 = 55;

/// In hundredths, and at least [`LEAST`].
const MARGIN: u64 = 10;
/// For what does not depend on the size, as the log of the database, and for
/// what other programs write meanwhile.
const LEAST: u64 = 256 * 1024 * 1024;
/// The same in the temporary folder, where small indexes are sorted in memory.
const SORT_LEAST: u64 = 32 * 1024 * 1024;

fn part(of: u64, hundredths: u64) -> u64 {
    of.saturating_mul(hundredths) / 100
}

/// What the room for an import depends on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Needs {
    source: Before,
    /// The database as it is, with its log.
    database: u64,
    log: u64,
    files: Files,
    /// The database of the talia in use that it goes into.
    own: Option<u64>,
    /// Whether a copy on the target's disk can share the blocks of the source,
    /// and of what is on it already.
    shares: Shares,
}

/// The bytes of what is copied beside the database.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Files {
    attachments: u64,
    /// Antigravity's, which are databases too, and written page by page.
    conversations: u64,
}

impl Files {
    pub fn of(source: &Source) -> Result<Self> {
        Ok(Self {
            attachments: files::bytes_in(&source.state().join("attachments")),
            conversations: antigravity::bytes(source.state())?,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Shares {
    with_source: bool,
    with_own: bool,
}

/// What an import takes of the disks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Room {
    /// Of the target's disk, at the worst moment.
    pub target: u64,
    /// Of the temporary folder's.
    pub temporary: u64,
    /// Of the target's disk when it is done.
    pub stays: u64,
    /// The new database shares its other blocks with the source.
    pub shares: bool,
}

impl Needs {
    /// `own`: the size of the database of the talia in use, of which `target` is
    /// the home.
    pub fn of(
        source: &Source,
        before: Before,
        files: Files,
        own: Option<u64>,
        target: &Path,
    ) -> Self {
        let with_own = talia_store::can_share_blocks(target);
        let device = |path: &Path| fs::metadata(path).map(|found| found.dev()).ok();
        let is_same = device(target).is_some() && device(target) == device(source.database());
        Self {
            source: before,
            database: source.database_bytes(),
            log: source.log_bytes(),
            files,
            own,
            shares: Shares {
                with_source: with_own && is_same,
                with_own,
            },
        }
    }

    /// Attachments and conversations.
    pub fn file_bytes(&self) -> u64 {
        self.files.attachments + self.files.conversations
    }

    /// The way to copy the database that needs the least room and leaves the
    /// copy as it should be: one that never gives free pages back is written
    /// anew, unless it is thrown away.
    pub fn how(&self) -> How {
        match self.shares.with_source && (self.own.is_some() || !self.source.keeps_free_pages) {
            true => How::Shared,
            false => How::Anew,
        }
    }

    pub fn room(&self, how: How) -> Room {
        let Before {
            live_bytes: live,
            logs,
            dropped,
            messages,
            ..
        } = self.source;
        let is_first = self.source.migration < SECOND_GENERATION;
        let (grows, sorts) = match is_first || self.source.is_searchable {
            true => (part(live, CHANGES), 0),
            false => (
                part(live, UPGRADE) + messages * SEARCH,
                part(live, SORT_OTHERS) + messages * SORT,
            ),
        };
        // By the server that starts on a new talia, or in the copy for one in use.
        let (converted, converting) = match is_first {
            true => (messages * CONVERTED, messages * CONVERTING),
            false => (0, 0),
        };
        // What is changed is in the log and in the file.
        let changed = self.log + 2 * grows;
        let whole = live.saturating_sub(dropped) + grows + converted;
        let upgraded = self.database + 2 * grows;
        let (while_made, copy) = match how {
            How::Shared => (changed, changed),
            How::Anew => (live + 2 * grows, whole),
            How::Pages => match self.source.keeps_free_pages && self.own.is_none() {
                true => (upgraded + whole, whole),
                false => (upgraded, whole),
            },
        };
        // Attachments share their blocks too, by themselves.
        let files = match self.shares.with_source {
            true => self.files.conversations,
            false => self.file_bytes(),
        };
        let (most, stays) = match self.own {
            None => (while_made.max(copy) + files, copy + files),
            Some(own) => {
                // Shared with the copy from before, until it is written.
                let (own, indexes) = match self.shares.with_own {
                    true => (own / 2, messages * SEARCH),
                    false => (own, 0),
                };
                let rows = match is_first {
                    true => converted + part(live, CHANGES),
                    false => live.saturating_sub(logs) + grows,
                };
                // Of those that the rows change, btrfs keeps the old parts.
                let rows = rows + indexes;
                // Its event logs are gone before the rows come, if that gives room.
                let stage = match how {
                    How::Shared => changed + converting,
                    How::Pages if self.source.keeps_free_pages => upgraded + converting,
                    How::Anew | How::Pages => copy.saturating_sub(logs),
                };
                // While the rows come, the largest thread is in the log too.
                let coming = own + stage + rows + self.source.largest_thread;
                let most = (while_made + converting).max(coming);
                (most + files, own + rows + files)
            }
        };
        let with_margin = |bytes: u64| bytes + part(bytes, MARGIN).max(LEAST);
        Room {
            target: with_margin(most),
            temporary: sorts + part(sorts, MARGIN) + SORT_LEAST,
            stays,
            shares: how == How::Shared && self.own.is_none(),
        }
    }
}

impl fmt::Display for Room {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { target, stays, .. } = self;
        write!(
            f,
            "The import needs about {} of free disk space while it runs. About {} of that stay in \
             use, the rest is free again afterwards.",
            size(*target),
            size(*stays),
        )?;
        match self.shares {
            true => write!(f, " {SHARES}"),
            false => Ok(()),
        }
    }
}

/// A new talia is small at first where files can share their blocks.
const SHARES: &str =
    "All else talia shares with T3 Code's files, and takes more as either changes.";

/// Why an import is refused before it begins, and what a person can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoSpace {
    pub short: Vec<Shortage>,
    /// What stays in use of the target's disk.
    pub stays: u64,
    /// The size of the source's database.
    pub database: u64,
    /// Into a new talia, which can be on any disk.
    pub is_new: bool,
}

/// T3 Code deletes old tool calls only where the database is larger.
const WORTH_CLEANING: u64 = 1 << 30;

impl fmt::Display for NoSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "There is not enough free disk space, and nothing was copied."
        )?;
        for shortage in &self.short {
            write!(f, " {shortage}")?;
        }
        let of_target = self.short.iter().any(|short| !short.is_temporary);
        if of_target {
            let stays = size(self.stays);
            write!(
                f,
                " About {stays} stay in use afterwards, the rest is free again."
            )?;
            if self.is_new {
                write!(f, " Or import to a folder on another disk with --to.")?;
            }
            if self.database > WORTH_CLEANING {
                write!(
                    f,
                    " T3 Code's database has {}. If you do not need old tool calls and reasoning, \
                     T3 Code 0.1.18 and newer can delete it for good: Settings, Labs, \"Delete old \
                     tool calls\".",
                    size(self.database)
                )?;
            }
        }
        Ok(())
    }
}

/// A disk that lacks room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortage {
    /// A folder on it.
    pub at: PathBuf,
    /// Whether that is the temporary folder.
    pub is_temporary: bool,
    pub needed: u64,
    pub free: u64,
}

impl fmt::Display for Shortage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let folder = match self.is_temporary {
            true => "the temporary folder ",
            false => "",
        };
        write!(
            f,
            "The disk of {folder}{} needs about {} free while the import runs and has {}: free {} \
             more.",
            self.at.display(),
            size(self.needed),
            size(self.free),
            size(self.needed.saturating_sub(self.free)),
        )?;
        if self.is_temporary {
            write!(f, " Or set TMPDIR to a folder on a disk with more room.")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Disk {
    device: u64,
    free: u64,
}

fn disk(folder: &Path) -> Result<Disk> {
    let device = fs::metadata(folder).map_err(file("look at", folder))?.dev();
    let space = rustix::fs::statvfs(folder)
        .map_err(|error| file("read the free space at", folder)(io::Error::from(error)))?;
    Ok(Disk {
        device,
        free: space.f_bavail.saturating_mul(space.f_frsize),
    })
}

fn shortages(target: (&Path, Disk), temporary: (&Path, Disk), room: Room) -> Vec<Shortage> {
    let (of_target, of_temporary) = match target.1.device == temporary.1.device {
        true => (room.target + room.temporary, 0),
        false => (room.target, room.temporary),
    };
    let needs = [(target, of_target, false), (temporary, of_temporary, true)];
    { needs.into_iter() }
        .filter(|((_, disk), needed, _)| disk.free < *needed)
        .map(|((at, disk), needed, is_temporary)| Shortage {
            at: at.to_owned(),
            is_temporary,
            needed,
            free: disk.free,
        })
        .collect()
}

/// Refuses when a disk lacks the room for an import that copies the database in
/// this way.
pub(crate) fn check(target: &Path, needs: Needs, how: How) -> Result<()> {
    let temporary = talia_store::temporary_directory();
    let room = needs.room(how);
    let short = shortages(
        (target, disk(target)?),
        (&temporary, disk(&temporary)?),
        room,
    );
    match short.is_empty() {
        true => Ok(()),
        false => Err(Error::NoSpace(NoSpace {
            short,
            stays: room.stays,
            database: needs.database,
            is_new: needs.own.is_none(),
        })),
    }
}

#[cfg(test)]
mod tests {
    use talia_store::HEAD;

    use super::*;

    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;

    /// A database of the stable T3 Code: half of it event logs, which say what
    /// the tool calls say.
    fn needs(gigabytes: u64, own: Option<u64>, can_share: bool) -> Needs {
        let live = gigabytes * GB;
        Needs {
            source: Before {
                migration: HEAD + 1,
                live_bytes: live,
                keeps_free_pages: false,
                logs: part(live, 45),
                dropped: 0,
                messages: part(live, 2),
                is_searchable: true,
                largest_thread: GB,
            },
            database: live,
            log: 0,
            files: Files {
                attachments: GB,
                conversations: 0,
            },
            own,
            shares: Shares {
                with_source: can_share,
                with_own: can_share,
            },
        }
    }

    /// In whole GB, as a person is told them.
    fn told(needs: Needs) -> (u64, u64) {
        let room = needs.room(needs.how());
        (room.target.div_ceil(GB), room.stays.div_ceil(GB))
    }

    /// The table in docs/design/as-built/talia-import.md.
    #[test]
    fn what_is_asked_for() {
        let own = Some(2 * GB);
        assert_eq!(told(needs(12, None, true)), (1, 1));
        assert_eq!(told(needs(25, None, true)), (2, 2));
        assert_eq!(told(needs(12, own, true)), (12, 9));
        assert_eq!(told(needs(25, own, true)), (22, 18));
        assert_eq!(told(needs(12, None, false)), (16, 14));
        assert_eq!(told(needs(25, None, false)), (31, 27));
        assert_eq!(told(needs(12, own, false)), (20, 10));
        assert_eq!(told(needs(25, own, false)), (37, 18));
    }

    #[test]
    fn free_pages_need_no_room_unless_they_are_copied() {
        let full = needs(12, None, false);
        let mut half_free = full;
        half_free.database *= 2;
        assert_eq!(full.room(How::Anew), half_free.room(How::Anew));
        let pages = half_free.room(How::Pages).target;
        assert!(pages > full.room(How::Pages).target + 12 * GB);
    }

    #[test]
    fn conversations_are_written_where_attachments_are_shared() {
        let none = needs(12, None, true);
        let mut some = none;
        some.files.conversations = 5 * GB;
        let (none, some) = (none.room(How::Shared), some.room(How::Shared));
        assert_eq!(some.stays, none.stays + 5 * GB);
        assert!(some.target >= none.target + 5 * GB);
    }

    /// A copy that shares its blocks would never give its free pages back.
    #[test]
    fn an_old_file_is_written_anew_unless_the_copy_goes_again() {
        let mut old = needs(12, None, true);
        old.source.keeps_free_pages = true;
        assert_eq!(old.how(), How::Anew);
        old.own = Some(GB);
        assert_eq!(old.how(), How::Shared);
    }

    #[test]
    fn a_disk_with_both_folders_needs_room_for_both() {
        let room = Room {
            target: 100,
            temporary: 30,
            stays: 50,
            shares: false,
        };
        let disk = |device, free| Disk { device, free };
        let (home, tmp) = (Path::new("/home"), Path::new("/tmp"));
        let short = |target, temporary| -> Vec<(bool, u64, u64)> {
            { shortages((home, target), (tmp, temporary), room).into_iter() }
                .map(|one| (one.is_temporary, one.needed, one.free))
                .collect()
        };
        assert_eq!(short(disk(1, 130), disk(1, 130)), []);
        assert_eq!(short(disk(1, 129), disk(1, 129)), [(false, 130, 129)]);
        assert_eq!(short(disk(1, 100), disk(2, 30)), []);
        assert_eq!(
            short(disk(1, 99), disk(2, 29)),
            [(false, 100, 99), (true, 30, 29)]
        );
    }

    #[test]
    fn a_refusal_says_what_a_person_can_do() {
        let refusal = |is_new, is_temporary, database| {
            let error = NoSpace {
                short: vec![Shortage {
                    at: PathBuf::from("/made/up"),
                    is_temporary,
                    needed: 10 * GB,
                    free: 4 * GB,
                }],
                stays: 6 * GB,
                database,
                is_new,
            };
            error.to_string()
        };
        assert_eq!(
            refusal(true, false, 12 * GB),
            "There is not enough free disk space, and nothing was copied. The disk of /made/up \
             needs about 10.0 GB free while the import runs and has 4.0 GB: free 6.0 GB more. \
             About 6.0 GB stay in use afterwards, the rest is free again. Or import to a folder on \
             another disk with --to. T3 Code's database has 12.0 GB. If you do not need old tool \
             calls and reasoning, T3 Code 0.1.18 and newer can delete it for good: Settings, Labs, \
             \"Delete old tool calls\"."
        );
        assert_eq!(
            refusal(false, true, GB),
            "There is not enough free disk space, and nothing was copied. The disk of the \
             temporary folder /made/up needs about 10.0 GB free while the import runs and has \
             4.0 GB: free 6.0 GB more. Or set TMPDIR to a folder on a disk with more room."
        );
    }
}
