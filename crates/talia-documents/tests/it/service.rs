//! The file beside a document: made once, by two parses at most.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_documents::{DocumentText, extracted, extracted_text_path};
use talia_prims::ManualClock;

use crate::child;

/// A stored (uncompressed) archive of one part.
pub fn archive(name: &str, content: &str) -> Vec<u8> {
    let mut crc = flate2::Crc::new();
    crc.update(content.as_bytes());
    let mut out = Vec::new();
    let sizes = |out: &mut Vec<u8>| {
        out.extend(crc.sum().to_le_bytes());
        out.extend((content.len() as u32).to_le_bytes());
        out.extend((content.len() as u32).to_le_bytes());
        out.extend((name.len() as u16).to_le_bytes());
    };
    out.extend(b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0");
    sizes(&mut out);
    out.extend([0, 0]);
    out.write_all(name.as_bytes()).unwrap();
    out.write_all(content.as_bytes()).unwrap();
    let directory = out.len();
    out.extend(b"PK\x01\x02\x14\0\x14\0\0\0\0\0\0\0\0\0");
    sizes(&mut out);
    out.extend([0; 12]);
    out.extend(0_u32.to_le_bytes());
    out.write_all(name.as_bytes()).unwrap();
    let length = out.len() - directory;
    out.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    out.extend((length as u32).to_le_bytes());
    out.extend((directory as u32).to_le_bytes());
    out.extend([0, 0]);
    out
}

pub const BODY: &str =
    "<w:document><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>";

pub fn file(directory: &Path, name: &str, content: &[u8]) -> PathBuf {
    let path = directory.join(name);
    std::fs::write(&path, content).unwrap();
    path
}

pub fn files(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn documents() -> DocumentText {
    child::documents(Arc::new(ManualClock::default()))
}

#[tokio::test]
async fn the_text_is_written_once_beside_the_file() {
    let home = tempfile::tempdir().unwrap();
    let path = file(home.path(), "a.docx", &archive("word/document.xml", BODY));
    let documents = documents();
    assert_eq!(extracted(&path), None);
    let (first, second) = tokio::join!(documents.ensure(&path), documents.ensure(&path));
    let sidecar = extracted_text_path(&path);
    assert_eq!(first.as_ref(), Some(&sidecar));
    assert_eq!(second, first);
    assert_eq!(std::fs::read_to_string(&sidecar).unwrap(), "Hello");
    assert_eq!(extracted(&path), Some(sidecar));
    assert_eq!(files(home.path()), ["a.docx", "a.docx-v33.txt"]);
}

#[tokio::test]
async fn what_cannot_be_read_leaves_nothing_behind() {
    let home = tempfile::tempdir().unwrap();
    let broken = file(home.path(), "broken.docx", b"not an archive");
    let other = file(home.path(), "notes.txt", b"text");
    let large = file(home.path(), "large.docx", &vec![0; 16 * 1024 * 1024 + 1]);
    let documents = documents();
    for path in [&broken, &other, &large, &home.path().join("missing.docx")] {
        assert_eq!(documents.ensure(path).await, None);
    }
    assert_eq!(
        files(home.path()),
        ["broken.docx", "large.docx", "notes.txt"]
    );
    // A refused document is not read again, even once it is repaired.
    file(
        home.path(),
        "broken.docx",
        &archive("word/document.xml", BODY),
    );
    assert_eq!(documents.ensure(&broken).await, None);
}
