//! Whether the disks have room, before anything is copied: a disk that fills
//! half way leaves a person with nothing but the wait.

use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result, file};
use crate::megabytes;

/// What the import writes.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Written {
    /// The database as it is, with its log.
    pub database: u64,
    /// What its pages hold.
    pub live: u64,
    pub is_upgraded: bool,
    pub is_written_anew: bool,
    /// Attachments and conversations.
    pub files: u64,
    /// What a talia in use needs besides: a copy of its own database from
    /// before, and room for the rows that come.
    pub beside: u64,
}

impl Written {
    /// On the disk of the target, at the worst moment; `sorting` is what the
    /// temporary folder takes of the same disk. The steps follow each other:
    ///
    /// 1. Upgrading and stopping work rewrite part of the copy and keep the old
    ///    pages in its log: half as much again, and the upgrade's sort files.
    /// 2. Written anew, the copy (its log emptied into it) and the new file
    ///    are there together. The sort files are gone.
    /// 3. Then one of them goes, and the files are copied.
    fn target(self, sorting: u64) -> u64 {
        let upgraded = self.database + self.database / 2 + sorting;
        let twice = match self.is_written_anew {
            true => self.database + self.live + self.live / 10,
            false => 0,
        };
        upgraded.max(twice) + self.files + self.beside
    }

    /// In the temporary folder, where an upgrade sorts for its new indexes.
    fn temporary(self) -> u64 {
        match self.is_upgraded {
            true => self.database / 2,
            false => 0,
        }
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
            "The disk of {folder}{} needs about {} free and has {}: free {} more.",
            self.at.display(),
            megabytes(self.needed),
            megabytes(self.free),
            megabytes(self.needed.saturating_sub(self.free)),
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

fn shortages(target: (&Path, Disk), temporary: (&Path, Disk), written: Written) -> Vec<Shortage> {
    let apart = target.1.device != temporary.1.device;
    let (sorting, of_temporary) = match apart {
        true => (0, written.temporary()),
        false => (written.temporary(), 0),
    };
    let of_target = written.target(sorting);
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

pub(crate) fn check(target: &Path, written: Written) -> Result<()> {
    let temporary = talia_store::temporary_directory();
    let short = shortages(
        (target, disk(target)?),
        (&temporary, disk(&temporary)?),
        written,
    );
    match short.is_empty() {
        true => Ok(()),
        false => Err(Error::NoSpace(short)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    fn told(written: Written, target: (u64, u64), temporary: (u64, u64)) -> Vec<String> {
        let disk = |(device, free): (u64, u64)| Disk {
            device,
            free: free * MB,
        };
        let short = shortages(
            (Path::new("/to"), disk(target)),
            (Path::new("/tmp"), disk(temporary)),
            written,
        );
        short.iter().map(ToString::to_string).collect()
    }

    fn written(is_upgraded: bool, is_written_anew: bool) -> Written {
        Written {
            database: 100 * MB,
            live: 60 * MB,
            is_upgraded,
            is_written_anew,
            files: 10 * MB,
            beside: 0,
        }
    }

    #[test]
    fn what_is_written_anew_is_there_twice_for_a_while() {
        assert!(told(written(false, false), (1, 160), (1, 160)).is_empty());
        assert_eq!(
            told(written(false, true), (1, 160), (1, 160)),
            ["The disk of /to needs about 176 MB free and has 160 MB: free 16 MB more."]
        );
        assert!(told(written(false, true), (1, 176), (1, 176)).is_empty());
    }

    /// The upgrade's sort files are gone before the copy is written anew.
    #[test]
    fn steps_that_follow_each_other_do_not_add_up() {
        assert_eq!(
            told(written(true, true), (1, 209), (1, 209)),
            ["The disk of /to needs about 210 MB free and has 209 MB: free 1 MB more."]
        );
        assert!(told(written(true, true), (1, 210), (1, 210)).is_empty());
    }

    #[test]
    fn each_disk_says_what_it_lacks() {
        assert!(told(written(true, true), (1, 176), (2, 50)).is_empty());
        assert_eq!(
            told(written(true, true), (1, 175), (2, 20)),
            [
                "The disk of /to needs about 176 MB free and has 175 MB: free 1 MB more.",
                "The disk of the temporary folder /tmp needs about 50 MB free and has 20 MB: \
                 free 30 MB more. Or set TMPDIR to a folder on a disk with more room.",
            ]
        );
    }
}
