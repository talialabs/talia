//! `/proc` of Linux, as far as this crate reads it. Every call here reads
//! files: not for an async worker.

use std::io;
use std::path::{Path, PathBuf};

/// One line of `/proc/<pid>/stat`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat {
    pub pid: u32,
    /// The command's name, at most 15 bytes.
    pub name: String,
    pub state: char,
    pub parent: u32,
    pub group: u32,
    /// CPU time used so far, in clock ticks.
    pub cpu_ticks: u64,
    /// When it started, in clock ticks since boot.
    pub start_ticks: u64,
    pub virtual_bytes: u64,
    pub rss_pages: u64,
}

/// The name is in brackets and may hold brackets and spaces itself: the last `)`
/// ends it.
pub fn parse_stat(line: &str) -> Option<Stat> {
    let (pid, rest) = line.split_once(" (")?;
    let (name, rest) = rest.rsplit_once(") ")?;
    let fields: Vec<&str> = rest.split_ascii_whitespace().collect();
    let number = |index: usize| fields.get(index)?.parse::<u64>().ok();
    Some(Stat {
        pid: pid.trim().parse().ok()?,
        name: name.to_owned(),
        state: fields.first()?.chars().next()?,
        parent: fields.get(1)?.parse().ok()?,
        group: fields.get(2)?.parse().ok()?,
        cpu_ticks: number(11)? + number(12)?,
        start_ticks: number(19)?,
        virtual_bytes: number(20)?,
        rss_pages: number(21)?,
    })
}

#[derive(Clone, Debug)]
pub struct Procfs {
    root: PathBuf,
}

impl Default for Procfs {
    fn default() -> Self {
        Self::new("/proc")
    }
}

impl Procfs {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.root.join(relative)
    }

    /// Every process there is, in the order of their names as text, which is how
    /// upstream's Node lists a folder.
    pub fn pids(&self) -> io::Result<Vec<u32>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&self.root)? {
            let name = entry?.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if name.bytes().all(|byte| byte.is_ascii_digit()) {
                names.push(name.to_owned());
            }
        }
        names.sort_unstable();
        Ok(names.iter().filter_map(|name| name.parse().ok()).collect())
    }

    /// A whole file of one process, or `None` once it is gone or closed to us.
    pub fn read(&self, pid: u32, file: &str) -> Option<Vec<u8>> {
        std::fs::read(self.root.join(pid.to_string()).join(file)).ok()
    }

    pub fn text(&self, pid: u32, file: &str) -> Option<String> {
        let bytes = self.read(pid, file)?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub fn stat(&self, pid: u32) -> Option<Stat> {
        parse_stat(&self.text(pid, "stat")?)
    }

    /// The `stat` of every process. One that ended since the listing is left out.
    pub fn table(&self) -> io::Result<Vec<Stat>> {
        Ok(self
            .pids()?
            .into_iter()
            .filter_map(|pid| self.stat(pid))
            .collect())
    }

    /// When the machine started, in seconds since the epoch.
    pub fn boot_time(&self) -> Option<u64> {
        let text = std::fs::read_to_string(self.root.join("stat")).ok()?;
        text.lines()
            .find_map(|line| line.strip_prefix("btime "))?
            .trim()
            .parse()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_brackets_is_read() {
        let line = "42 (a) (b) S 7 9 1 0 -1 0 0 0 0 0 3 4 0 0 20 0 1 0 500 1000 25 0";
        let stat = parse_stat(line).expect("a process");
        assert_eq!((stat.pid, stat.parent, stat.group), (42, 7, 9));
        assert_eq!((stat.name.as_str(), stat.state), ("a) (b", 'S'));
        assert_eq!((stat.cpu_ticks, stat.start_ticks), (7, 500));
        assert_eq!((stat.virtual_bytes, stat.rss_pages), (1000, 25));
    }
}
