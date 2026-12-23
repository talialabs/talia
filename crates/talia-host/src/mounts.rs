//! The local volumes of a Linux machine from `/proc/self/mountinfo` and of a
//! Mac from `/sbin/mount` (`parseLinuxMounts` and `parseDarwinMounts` of
//! upstream's `HostResources.ts`), one for each device, whatever bind mounts,
//! btrfs subvolumes and APFS volumes there are.

const STORAGE_TYPES: [&str; 19] = [
    "ext2", "ext3", "ext4", "xfs", "btrfs", "f2fs", "jfs", "reiserfs", "vfat", "exfat", "ntfs",
    "ntfs3", "fuseblk", "bcachefs", "apfs", "hfs", "hfsplus", "ufs", "nilfs2",
];

/// Mounts below these belong to the system, unless talia keeps its files there.
const IGNORED: [&str; 14] = [
    "/boot",
    "/efi",
    "/recovery",
    "/snap",
    "/dev",
    "/proc",
    "/sys",
    "/run",
    "/etc",
    "/usr",
    "/var/lib/docker",
    "/var/lib/containers",
    "/var/lib/kubelet",
    "/var/lib/snapd",
];
const IGNORED_SNAP: &str = "/var/snap";

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Mount {
    pub mount: String,
    /// The name of a Mac's volume.
    pub label: Option<String>,
    /// The server's own files are on it.
    pub holds_server: bool,
    pub wsl_drive: bool,
}

struct Entry<'a> {
    mount: String,
    root: String,
    fs_type: &'a str,
    source: String,
    read_only: bool,
    wsl_drive: bool,
    key: String,
}

/// `\040` and the like, as the kernel writes spaces.
fn unescaped(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let octal = bytes.get(at + 1..at + 4).filter(|digits| {
            bytes[at] == b'\\' && digits.iter().all(|digit| (b'0'..=b'7').contains(digit))
        });
        match octal {
            Some(digits) => {
                let code = digits
                    .iter()
                    .fold(0u32, |code, digit| code * 8 + u32::from(digit - b'0'));
                let mut utf8 = [0; 4];
                let code = char::from_u32(code).unwrap_or('\u{fffd}');
                out.extend_from_slice(code.encode_utf8(&mut utf8).as_bytes());
                at += 4;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn trimmed(path: String) -> String {
    match path.len() > 1 && path.ends_with('/') {
        true => path.trim_end_matches('/').to_owned(),
        false => path,
    }
}

fn contains(parent: &str, target: &str) -> bool {
    let parent = trimmed(parent.to_owned());
    let target = trimmed(target.to_owned());
    parent == "/"
        || target
            .strip_prefix(&parent)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn entry(line: &str) -> Option<Entry<'_>> {
    let fields: Vec<&str> = line.split(' ').collect();
    let separator = 6 + fields.get(6..)?.iter().position(|field| *field == "-")?;
    let field = |at: usize| fields.get(at).copied().unwrap_or_default();
    let device = field(2);
    let mount = trimmed(unescaped(field(4)));
    if !mount.starts_with('/') {
        return None;
    }
    let fs_type = field(separator + 1);
    let source = unescaped(field(separator + 2));
    let mut super_options = field(separator + 3).split([',', ';']);
    let drive_path = |option: &str| {
        let path = option.strip_prefix("path=").map(str::as_bytes);
        matches!(path, Some([letter, b':'] | [letter, b':', b'\\']) if letter.is_ascii_alphabetic())
    };
    let wsl_drive = fs_type == "drvfs"
        || fs_type == "9p"
            && super_options.clone().any(|option| option == "aname=drvfs")
            && super_options.any(drive_path);
    // A device number of major 0 is of no disk, so it does not tell two apart.
    let key = if !device.is_empty() && (!device.starts_with("0:") || fs_type == "9p") {
        format!("dev:{device}")
    } else if source.starts_with("/dev/") {
        format!("src:{source}")
    } else {
        format!("mount:{mount}")
    };
    Some(Entry {
        root: unescaped(field(3)),
        read_only: field(5).split(',').any(|option| option == "ro"),
        mount,
        fs_type,
        source,
        wsl_drive,
        key,
    })
}

/// The root of a disk before a bind of part of it, then the shorter path.
fn preferred(candidate: &Entry<'_>, current: &Entry<'_>) -> bool {
    let rank = |entry: &Entry<'_>| {
        (
            entry.mount != "/",
            entry.root != "/",
            entry.mount.len(),
            entry.mount.clone(),
        )
    };
    rank(candidate) < rank(current)
}

/// A disk that a loop or memory device stands for.
fn is_virtual(source: &str) -> bool {
    source.strip_prefix("/dev/").is_some_and(|name| {
        ["loop", "zram", "ram", "sr"]
            .iter()
            .any(|kind| name.starts_with(kind))
    })
}

/// `server` are the directories with the server's own files, links resolved.
pub(crate) fn linux(mount_info: &str, server: &[String]) -> Vec<Mount> {
    // A later mount at the same path hides the earlier one.
    let mut visible: Vec<Entry<'_>> = Vec::new();
    for entry in mount_info.lines().filter_map(entry) {
        match visible.iter_mut().find(|other| other.mount == entry.mount) {
            Some(hidden) => *hidden = entry,
            None => visible.push(entry),
        }
    }
    let holding: Vec<String> = server
        .iter()
        .filter_map(|directory| {
            visible
                .iter()
                .filter(|entry| contains(&entry.mount, directory))
                .max_by_key(|entry| entry.mount.len())
                .map(|entry| entry.key.clone())
        })
        .collect();
    let mut kept: Vec<&Entry<'_>> = Vec::new();
    for entry in &visible {
        if !STORAGE_TYPES.contains(&entry.fs_type) && !entry.wsl_drive {
            continue;
        }
        if is_virtual(&entry.source) || entry.read_only && entry.mount != "/" {
            continue;
        }
        let ignored = IGNORED
            .iter()
            .chain([&IGNORED_SNAP])
            .any(|prefix| contains(prefix, &entry.mount));
        if ignored && !holding.contains(&entry.key) && !contains("/run/media", &entry.mount) {
            continue;
        }
        match kept.iter_mut().find(|other| other.key == entry.key) {
            Some(other) if preferred(entry, other) => *other = entry,
            Some(_) => {}
            None => kept.push(entry),
        }
    }
    kept.into_iter()
        .map(|entry| Mount {
            mount: entry.mount.clone(),
            label: None,
            holds_server: holding.contains(&entry.key),
            wsl_drive: entry.wsl_drive,
        })
        .collect()
}

struct Volume<'a> {
    device: &'a str,
    mount: String,
    flags: Vec<&'a str>,
    /// Volumes of one APFS container share their room.
    key: String,
}

/// A line of `/sbin/mount`: `<device> on <path> (<type>, <flag>, …)`.
fn volume(line: &str) -> Option<Volume<'_>> {
    let (head, parts) = line.trim().strip_suffix(')')?.rsplit_once(" (")?;
    if parts.is_empty() || parts.contains(['(', ')']) {
        return None;
    }
    let (device, path) = head.split_once(" on /")?;
    if device.is_empty() {
        return None;
    }
    let mut parts = parts.split(',').map(str::trim);
    let fs_type = parts.next().unwrap_or_default();
    let container = (fs_type == "apfs")
        .then(|| {
            let slice = device.strip_prefix("/dev/disk")?;
            let (disk, volume) = slice.split_once('s')?;
            let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            (digits(disk) && volume.starts_with(|c: char| c.is_ascii_digit()))
                .then(|| format!("apfs:disk{disk}"))
        })
        .flatten();
    Some(Volume {
        device,
        mount: trimmed(format!("/{path}")),
        flags: parts.collect(),
        key: container.unwrap_or_else(|| device.to_owned()),
    })
}

/// As [`linux`], from what `/sbin/mount` of a Mac says. Without the system's
/// own volumes, disk images and the network.
pub(crate) fn darwin(output: &str, server: &[String]) -> Vec<Mount> {
    let volumes: Vec<Volume<'_>> = output.split('\n').filter_map(volume).collect();
    let holding: Vec<&str> = server
        .iter()
        .filter_map(|directory| {
            // The first of the deepest, as upstream takes it.
            volumes
                .iter()
                .rev()
                .filter(|volume| contains(&volume.mount, directory))
                .max_by_key(|volume| volume.mount.len())
                .map(|volume| volume.key.as_str())
        })
        .collect();
    let rank = |volume: &Volume<'_>| {
        (
            volume.mount != "/",
            volume.mount.len(),
            volume.mount.clone(),
        )
    };
    let mut kept: Vec<&Volume<'_>> = Vec::new();
    for volume in &volumes {
        let flag = |name: &str| volume.flags.contains(&name);
        if !volume.device.starts_with("/dev/")
            || !flag("local")
            || flag("nobrowse")
            || flag("read-only") && volume.mount != "/"
        {
            continue;
        }
        let listed = volume.mount == "/" || volume.mount.starts_with("/Volumes/");
        if !listed && !holding.contains(&volume.key.as_str()) {
            continue;
        }
        match kept.iter_mut().find(|other| other.key == volume.key) {
            Some(other) if rank(volume) < rank(other) => *other = volume,
            Some(_) => {}
            None => kept.push(volume),
        }
    }
    kept.into_iter()
        .map(|volume| {
            let name = volume.mount.strip_prefix("/Volumes/").map(str::trim);
            Mount {
                mount: volume.mount.clone(),
                label: name.filter(|name| !name.is_empty()).map(str::to_owned),
                holds_server: holding.contains(&volume.key.as_str()),
                wsl_drive: false,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    /// Against upstream's parser (`tests/upstream/make-mounts.mjs`).
    #[test]
    fn lists_the_volumes_upstream_lists() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/upstream/expected/mounts.json"))
                .expect("the recording");
        assert!(cases.len() >= 8);
        for case in cases {
            let directories: Vec<String> =
                serde_json::from_value(case["dirs"].clone()).expect("directories");
            let found = super::linux(case["mountInfo"].as_str().unwrap_or_default(), &directories);
            let found: Vec<Value> = found
                .into_iter()
                .map(|found| {
                    let mut mount = json!({
                        "mount": found.mount,
                        "isT3Storage": found.holds_server,
                    });
                    if found.wsl_drive {
                        mount["isWslDrive"] = true.into();
                    }
                    mount
                })
                .collect();
            assert_eq!(json!(found), case["mounts"], "{}", case["name"]);
        }
    }

    /// Against upstream's parser (`tests/upstream/make-mounts.mjs`).
    #[test]
    fn lists_the_volumes_of_a_mac_upstream_lists() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../tests/upstream/expected/mounts-darwin.json"
        ))
        .expect("the recording");
        assert!(cases.len() >= 4);
        for case in cases {
            let directories: Vec<String> =
                serde_json::from_value(case["dirs"].clone()).expect("directories");
            let found = super::darwin(case["output"].as_str().unwrap_or_default(), &directories);
            let found: Vec<Value> = found
                .into_iter()
                .map(|found| {
                    let mut mount = json!({"mount": found.mount});
                    if let Some(label) = found.label {
                        mount["label"] = label.into();
                    }
                    mount["isT3Storage"] = found.holds_server.into();
                    mount
                })
                .collect();
            assert_eq!(json!(found), case["mounts"], "{}", case["name"]);
        }
    }
}
