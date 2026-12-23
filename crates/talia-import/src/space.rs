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
}

impl Written {
    /// On the disk of the target. Upgrading and stopping work rewrite part of
    /// the copy and keep the old pages in its log: half as much again. Written
    /// anew it is there twice for a moment, the second time without free pages.
    fn target(self) -> u64 {
        let anew = match self.is_written_anew {
            true => self.live + self.live / 2,
            false => 0,
        };
        self.database + self.database / 2 + anew + self.files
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
    let of_temporary = match apart {
        true => written.temporary(),
        false => 0,
    };
    let of_target = written.target() + written.temporary() - of_temporary;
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
        }
    }

    #[test]
    fn what_is_written_anew_needs_room_for_a_second_copy() {
        assert!(told(written(false, false), (1, 160), (1, 160)).is_empty());
        assert_eq!(
            told(written(false, true), (1, 160), (1, 160)),
            ["The disk of /to needs about 250 MB free and has 160 MB: free 90 MB more."]
        );
        assert!(told(written(false, true), (1, 250), (1, 250)).is_empty());
    }

    #[test]
    fn each_disk_says_what_it_lacks() {
        // On one disk both add up.
        assert_eq!(
            told(written(true, true), (1, 299), (1, 299)),
            ["The disk of /to needs about 300 MB free and has 299 MB: free 1 MB more."]
        );
        assert!(told(written(true, true), (1, 250), (2, 50)).is_empty());
        assert_eq!(
            told(written(true, true), (1, 249), (2, 20)),
            [
                "The disk of /to needs about 250 MB free and has 249 MB: free 1 MB more.",
                "The disk of the temporary folder /tmp needs about 50 MB free and has 20 MB: \
                 free 30 MB more. Or set TMPDIR to a folder on a disk with more room.",
            ]
        );
    }
}
