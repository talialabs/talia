//! The process a document is read in. This test program stands in for `talia`:
//! a shell starts it on [`the_reading_process`], which reads as `talia` does,
//! or does to itself what a hostile file could make a parser do.

use std::ffi::OsString;
use std::hint::black_box;
use std::io::{Read as _, Write as _};
use std::os::fd::AsRawFd as _;
use std::path::Path;
use std::sync::Arc;

use talia_documents::{DocumentText, Reader, child};
use talia_prims::ManualClock;

use crate::service::file;

/// What a made-up hostile "document" begins with; the rest says what it does.
const HOSTILE: &[u8] = b"hostile: ";

fn reader() -> Reader {
    // `7<` is a descriptor the reader is not to keep.
    let script = r#"TALIA_TEST_CHILD="$1" exec "$0" --exact child::the_reading_process \
        --nocapture 3>&1 >/dev/null 7</dev/null"#;
    let tests = std::env::current_exe().unwrap();
    let args: [OsString; 3] = ["-c".into(), script.into(), tests.into()];
    Reader {
        program: "/bin/sh".into(),
        args: args.into(),
    }
}

pub fn documents(clock: Arc<ManualClock>) -> DocumentText {
    DocumentText::with_reader(clock, reader())
}

/// Not a test: what [`reader`] starts.
#[test]
fn the_reading_process() {
    let Ok(extension) = std::env::var("TALIA_TEST_CHILD") else {
        return;
    };
    let mut output = std::fs::File::options()
        .write(true)
        .open("/dev/fd/3")
        .unwrap();
    let mut data = Vec::new();
    std::io::stdin().read_to_end(&mut data).unwrap();
    let status = match data.strip_prefix(HOSTILE) {
        Some(what) => misbehave(std::str::from_utf8(what).unwrap(), &mut output),
        None => {
            let keep = Some(output.as_raw_fd());
            let status = child::read(&extension, data.as_slice(), &output, keep);
            if extension == "ipynb" {
                report(&mut output);
            }
            status
        }
    };
    std::process::exit(status.into());
}

/// What the process has been left with, added to the text of a notebook.
fn report(output: &mut std::fs::File) {
    use rustix::process::{Resource, getpgrp, getpid, getrlimit};

    let inherited = ["HOME", "CARGO_MANIFEST_DIR"].map(std::env::var_os);
    write!(
        output,
        "\nenvironment={} descriptor7={} core={:?} memory={} cpu={:?} own_group={}",
        inherited.iter().any(Option::is_some),
        Path::new("/dev/fd/7").exists(),
        getrlimit(Resource::Core).current,
        getrlimit(Resource::As).current.is_some(),
        getrlimit(Resource::Cpu).current,
        getpgrp() == getpid(),
    )
    .unwrap();
}

/// Every one of these limits the process first, so that none can hurt the
/// machine.
fn misbehave(what: &str, output: &mut std::fs::File) -> u8 {
    child::confine().unwrap();
    let (what, mark) = what.split_once(' ').unwrap_or((what, ""));
    if !mark.is_empty() {
        let whole = format!("{mark}.part");
        std::fs::write(&whole, std::process::id().to_string()).unwrap();
        std::fs::rename(whole, mark).unwrap();
    }
    match what {
        "allocate" => {
            // Reserved and never written, so it costs address space only; the
            // end is for a system that does not limit that.
            let mut held = Vec::new();
            while held.len() < 256 {
                held.push(black_box(Vec::<u8>::with_capacity(16 << 20)));
            }
            0
        }
        "loop" => loop {
            std::hint::spin_loop();
        },
        "recurse" => u8::from(recurse(0) > 0),
        "flood" => {
            let megabyte = vec![b'a'; 1 << 20];
            (0..5).for_each(|_| drop(output.write_all(&megabyte)));
            0
        }
        "panic" => panic!("a parser's mistake"),
        _ => 1,
    }
}

#[allow(unconditional_recursion, reason = "until the stack ends")]
fn recurse(depth: u64) -> u64 {
    let page = black_box([depth; 512]);
    recurse(depth + 1) + page[7]
}

#[tokio::test]
async fn the_reader_has_nothing_of_the_servers() {
    let home = tempfile::tempdir().unwrap();
    let notebook = br#"{"cells":[{"cell_type":"raw","source":"Hello"}]}"#;
    let path = file(home.path(), "a.ipynb", notebook);
    let documents = documents(Arc::new(ManualClock::default()));
    let text = documents.ensure(&path).await.unwrap();
    let text = std::fs::read_to_string(text).unwrap();
    let left = text.lines().last().unwrap();
    let memory = cfg!(target_os = "linux");
    assert_eq!(
        left,
        format!(
            "environment=false descriptor7=false core=Some(0) memory={memory} cpu=Some(30) own_group=true"
        ),
        "{text}"
    );
}

/// The system's own limit on memory, and its `/proc`, are what these need.
#[cfg(target_os = "linux")]
mod hostile {
    use std::path::PathBuf;
    use std::pin::pin;
    use std::time::Duration;

    use super::*;
    use crate::service::{BODY, archive, files};

    async fn the_next_is_read(documents: &DocumentText, directory: &Path) {
        let next = file(directory, "next.docx", &archive("word/document.xml", BODY));
        let text = documents.ensure(&next).await.unwrap();
        assert_eq!(std::fs::read_to_string(&text).unwrap(), "Hello");
        std::fs::remove_file(text).unwrap();
    }

    async fn refused(
        documents: &DocumentText,
        directory: &Path,
        name: &str,
        what: &str,
    ) -> PathBuf {
        let hostile = [HOSTILE, what.as_bytes()].concat();
        let path = file(directory, name, &hostile);
        assert_eq!(documents.ensure(&path).await, None, "{what}");
        path
    }

    /// The file at `path`, repaired, and whether it is read again a second later.
    async fn read_again(documents: &DocumentText, clock: &ManualClock, path: &Path) -> bool {
        std::fs::write(path, archive("word/document.xml", BODY)).unwrap();
        assert_eq!(documents.ensure(path).await, None, "not at once");
        clock.advance(Duration::from_secs(2)).await;
        documents.ensure(path).await.is_some()
    }

    #[tokio::test]
    async fn what_a_hostile_file_does_ends_its_reader_and_no_more() {
        let home = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::default());
        let documents = documents(clock.clone());
        // What the machine may be the cause of is tried again, later.
        for (name, what) in [
            ("memory.docx", "allocate"),
            ("stack.docx", "recurse"),
            ("flood.docx", "flood"),
        ] {
            let path = refused(&documents, home.path(), name, what).await;
            the_next_is_read(&documents, home.path()).await;
            assert!(read_again(&documents, &clock, &path).await, "{what}");
        }
        // A parser's own mistake is the document's.
        let path = refused(&documents, home.path(), "mistake.docx", "panic").await;
        the_next_is_read(&documents, home.path()).await;
        assert!(!read_again(&documents, &clock, &path).await);
        let left = files(home.path());
        assert!(!left.iter().any(|name| name.ends_with(".part")), "{left:?}");
    }

    /// Waits, without sleeping, until `done` says so.
    async fn until(mut done: impl FnMut() -> bool) {
        while !done() {
            tokio::task::yield_now().await;
        }
    }

    /// Gone, or dead and not yet collected.
    fn has_ended(process: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{process}/stat"))
            .map_or(true, |stat| stat.contains(") Z ") || stat.contains(") X "))
    }

    #[tokio::test]
    async fn a_reader_that_does_not_end_is_killed_at_the_limit_and_with_its_request() {
        let home = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::default());
        let documents = documents(clock.clone());
        for (name, give_up) in [("slow.docx", false), ("left.docx", true)] {
            let mark = home.path().join(format!("{name}.pid"));
            let hostile = format!("hostile: loop {}", mark.display());
            let path = file(home.path(), name, hostile.as_bytes());
            let reader = {
                let mut waiting = pin!(documents.ensure(&path));
                tokio::select! {
                    biased;
                    _ = &mut waiting => panic!("it ended"),
                    () = until(|| mark.exists()) => {}
                }
                let reader = std::fs::read_to_string(&mark).unwrap();
                assert!(!has_ended(&reader));
                if !give_up {
                    let (text, ()) = tokio::join!(waiting, clock.advance(Duration::from_secs(16)));
                    assert_eq!(text, None);
                }
                reader
            };
            until(|| has_ended(&reader)).await;
            the_next_is_read(&documents, home.path()).await;
        }
    }
}
