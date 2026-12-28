use std::io::Write;

use flate2::Compression;
use flate2::write::{DeflateEncoder, GzEncoder};
use talia_native_client::file_tools::archive::{
    Archive, ENTRY_MAX_BYTES, Entry, MAX_NAME, Refused, is_archive, rows,
};

/// A zip of the files given, each stored or deflated; a name that ends in `/` is a folder.
pub(crate) fn zip(files: &[(&str, &[u8], bool)], locked: bool) -> Vec<u8> {
    let (mut all, mut central) = (Vec::new(), Vec::new());
    for &(name, content, deflate) in files {
        let packed = if deflate {
            let mut packer = DeflateEncoder::new(Vec::new(), Compression::default());
            packer.write_all(content).expect("packed");
            packer.finish().expect("packed")
        } else {
            content.to_vec()
        };
        let at = all.len() as u32;
        let method: u16 = if deflate { 8 } else { 0 };
        let flags: u16 = u16::from(locked);
        // 2026-03-04.
        let date: u16 = (46 << 9) | (3 << 5) | 4;
        let mut shared = Vec::new();
        for two in [20, flags, method, 0, date] {
            shared.extend_from_slice(&two.to_le_bytes());
        }
        for four in [0, packed.len() as u32, content.len() as u32] {
            shared.extend_from_slice(&four.to_le_bytes());
        }
        for two in [name.len() as u16, 0] {
            shared.extend_from_slice(&two.to_le_bytes());
        }
        all.extend_from_slice(b"PK\x03\x04");
        all.extend_from_slice(&shared);
        all.extend_from_slice(name.as_bytes());
        all.extend_from_slice(&packed);
        central.extend_from_slice(b"PK\x01\x02\x14\x00");
        central.extend_from_slice(&shared);
        // Comment, disk, both attributes.
        central.extend_from_slice(&[0; 10]);
        central.extend_from_slice(&at.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let start = all.len() as u32;
    let count = files.len() as u16;
    let length = central.len() as u32;
    all.extend_from_slice(&central);
    all.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    all.extend_from_slice(&count.to_le_bytes());
    all.extend_from_slice(&count.to_le_bytes());
    all.extend_from_slice(&length.to_le_bytes());
    all.extend_from_slice(&start.to_le_bytes());
    all.extend_from_slice(&[0, 0]);
    all
}

fn tar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for &(name, content) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        // 2026-03-04 12:00 UTC.
        header.set_mtime(1_772_625_600);
        builder
            .append_data(&mut header, name, content)
            .expect("appended");
    }
    builder.into_inner().expect("a tar")
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut packer = GzEncoder::new(Vec::new(), Compression::default());
    packer.write_all(bytes).expect("packed");
    packer.finish().expect("packed")
}

fn paths(archive: &Archive) -> Vec<&str> {
    archive.entries.iter().map(|e| e.path.as_str()).collect()
}

#[test]
fn a_folder_has_the_rows_the_web_app_gives_it() {
    let expected: serde_json::Value =
        serde_json::from_str(include_str!("../upstream/expected/archive.json")).expect("json");
    let day = |value: &serde_json::Value| {
        value.as_str().map(|day| {
            let mut parts = day.split('-');
            let mut next = || {
                parts
                    .next()
                    .expect("a part")
                    .parse::<u16>()
                    .expect("a number")
            };
            (next(), next() as u8, next() as u8)
        })
    };
    let entries: Vec<Entry> = expected["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|entry| Entry {
            path: entry["path"].as_str().expect("a path").to_owned(),
            size: entry["size"].as_u64().expect("a size"),
            modified: day(&entry["modified"]),
            directory: entry["directory"].as_bool().expect("a kind"),
            link: None,
        })
        .collect();
    for folder in expected["folders"].as_array().expect("folders") {
        let at = folder["at"].as_str().expect("a folder");
        let made: Vec<_> = rows(&entries, at)
            .into_iter()
            .map(|row| (row.path, row.directory, row.size, row.modified))
            .collect();
        let wanted: Vec<_> = folder["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| {
                (
                    row["path"].as_str().expect("a path").to_owned(),
                    row["directory"].as_bool().expect("a kind"),
                    row["size"].as_u64().expect("a size"),
                    day(&row["modified"]),
                )
            })
            .collect();
        assert_eq!(made, wanted, "{at:?}");
    }
}

#[test]
fn a_zip_lists_what_it_holds_and_gives_a_file_back() {
    let text = "the tide is high\n".repeat(100);
    let bytes = zip(
        &[
            ("notes/", b"", false),
            ("notes/tide.log", text.as_bytes(), true),
            ("lamp.md", b"# Lamp", false),
        ],
        false,
    );
    let archive = Archive::read("harbour.zip", bytes).expect("read");
    assert_eq!(paths(&archive), ["notes", "notes/tide.log", "lamp.md"]);
    assert!(archive.entries[0].directory);
    assert_eq!(archive.entries[1].modified, Some((2026, 3, 4)));
    assert_eq!(archive.member(1).expect("a file"), text.as_bytes());
    assert_eq!(archive.member(2).expect("a file"), b"# Lamp");
}

#[test]
fn a_tar_is_read_plain_and_gzipped_and_a_later_member_wins() {
    let tar = tar_of(&[("a.txt", b"old"), ("b/c.txt", b"deep"), ("a.txt", b"new!")]);
    for (name, bytes) in [
        ("harbour.tar", tar.clone()),
        ("harbour.tar.gz", gzip(&tar)),
        ("harbour.tgz", gzip(&tar)),
        ("harbour.gz", gzip(&tar)),
    ] {
        let archive = Archive::read(name, bytes).expect("read");
        assert_eq!(paths(&archive), ["a.txt", "b/c.txt"], "{name}");
        assert_eq!(archive.member(0).expect("a file"), b"new!", "{name}");
        assert_eq!(archive.entries[0].modified, Some((2026, 3, 4)), "{name}");
    }
}

#[test]
fn a_gzipped_file_is_one_file_without_the_ending() {
    let mut bytes = gzip(b"first ");
    bytes.extend(gzip(b"second"));
    let archive = Archive::read("logs/tide.log.gz", bytes).expect("read");
    assert_eq!(paths(&archive), ["tide.log"]);
    assert_eq!(archive.member(0).expect("a file"), b"first second");
}

#[test]
fn what_cannot_be_shown_is_refused_with_its_reason() {
    let read = |name: &str, bytes: Vec<u8>| Archive::read(name, bytes).map(|_| ()).unwrap_err();
    assert_eq!(read("a.zip", b"not one".to_vec()), Refused::Damaged);
    assert_eq!(
        read("a.zip", zip(&[("a", b"x", false)], true)),
        Refused::Locked
    );
    // A thousand times as much as the file is.
    assert_eq!(read("a.gz", gzip(&vec![0; 4 << 20])), Refused::Expands);
    let many: Vec<(String, &[u8], bool)> = (0..=2048)
        .map(|at| (format!("f{at}"), &b""[..], false))
        .collect();
    let many: Vec<(&str, &[u8], bool)> = many
        .iter()
        .map(|(name, content, deflate)| (name.as_str(), *content, *deflate))
        .collect();
    assert_eq!(read("a.zip", zip(&many, false)), Refused::TooMany);
    let large = vec![0; ENTRY_MAX_BYTES + 1];
    let archive = Archive::read("a.zip", zip(&[("large", &large, true)], false)).expect("read");
    assert_eq!(archive.member(0), Err(Refused::EntryTooLarge));
}

#[test]
fn a_file_is_an_archive_by_its_ending() {
    for name in ["a.zip", "a.JAR", "a.tar", "a.tar.gz", "a.tgz", "a.log.gz"] {
        assert!(is_archive(name), "{name}");
    }
    for name in ["a.txt", "zip", "a.dmg"] {
        assert!(!is_archive(name), "{name}");
    }
}

#[test]
fn a_link_is_listed_and_a_name_that_leads_out_stays_inside() {
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(3);
    builder
        .append_data(&mut header, "a.txt", &b"one"[..])
        .expect("a file");
    let link = |kind| {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_size(0);
        header
    };
    builder
        .append_link(&mut link(tar::EntryType::Symlink), "out", "/etc/passwd")
        .expect("a link");
    builder
        .append_link(&mut link(tar::EntryType::Link), "same", "a.txt")
        .expect("a hard link");
    builder
        .append_link(&mut link(tar::EntryType::Link), "lost", "nowhere")
        .expect("a hard link");
    let archive = Archive::read("a.tar", builder.into_inner().expect("a tar")).expect("read");
    assert_eq!(paths(&archive), ["a.txt", "out", "same"]);
    assert_eq!(archive.entries[1].link.as_deref(), Some("/etc/passwd"));
    assert!(archive.member(1).is_err());
    assert_eq!(archive.member(2).expect("a file"), b"one");

    let bytes = zip(&[("../../up.txt", b"x", false)], false);
    let archive = Archive::read("a.zip", bytes).expect("read");
    let top = rows(&archive.entries, "");
    assert_eq!(top.len(), 1);
    assert_eq!((top[0].path.as_str(), top[0].directory), ("..", true));
}

#[test]
fn a_name_too_long_to_show_is_refused_in_a_tar_and_in_a_zip() {
    let long = "n".repeat(MAX_NAME + 1);
    let read = |name: &str, bytes: Vec<u8>| Archive::read(name, bytes).map(|_| ());
    // A tar writes a longer name than its header holds as a member of its own.
    let tar = tar_of(&[(&long, b"x")]);
    assert_eq!(read("a.tar", tar), Err(Refused::LongName));
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    builder
        .append_link(&mut header, "out", &long)
        .expect("a link");
    let tar = builder.into_inner().expect("a tar");
    assert_eq!(read("a.tar", tar), Err(Refused::LongName));
    let bytes = zip(&[(&long, b"x", false)], false);
    assert_eq!(read("a.zip", bytes), Err(Refused::LongName));
    let fits = "n".repeat(MAX_NAME);
    assert_eq!(read("a.tar", tar_of(&[(&fits, b"x")])), Ok(()));
}
