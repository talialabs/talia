//! The files that pass between this computer and a tab of the server's browser, and those that a tab
//! in this computer's web engine downloaded. All of it is here:
//! the only place where the preview reads a file a person chose, and the only one where it writes
//! what a page handed out.
//!
//! - Only files that the person chose are read, from the file dialog or dropped on the card that
//!   asks for them, and they go to the session's own server.
//! - A download is written into the folder it is given, under the name the server says made harmless,
//!   and never over a file that is there. It bears that name only when all of it has come: until
//!   then it is `<name>.part`, which is taken away when the download breaks off or is dropped.
//! - What is sent and not answered may have been taken: that refusal is [`NOT_REACHED`].
//! - On macOS a saved file is marked as downloaded (`com.apple.quarantine`), with `xattr`.
//! - Both carry the session's token, to the server that gave it and nowhere else: the path is one
//!   of the preview's two, and no answer is followed elsewhere.
//!
//! The files of a message are written here too, but got by [`media_files`], without the token.

use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use http_body_util::BodyExt as _;
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode, header};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::client::NOT_REACHED;
use crate::keys::{Keys, Unanswered};
use crate::media_files;
use crate::places::files::mime_of;
use crate::rpc::Refusal;

/// The server's limits for one upload: so many files, and fewer bytes than this together (more is
/// refused by the browser engine, `talia-preview`'s `chooser.rs`).
pub const MOST_FILES: usize = 20;
pub const MOST_UPLOADED: u64 = 50 * 1024 * 1024;
/// As long as a full upload may take over a slow link.
const SENDING: Duration = Duration::from_secs(10 * 60);
/// A download that brings nothing for this long has broken off.
const SILENT: Duration = Duration::from_secs(60);
/// A name a file system takes, with room for a number after it.
const MOST_NAME: usize = 200;
/// The ending of a download that is still coming.
const PART: &str = ".part";

/// What is to be done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    /// Saves what `path` gives into `folder`. Answered with `{"path": …}`, where it lies.
    Download {
        path: String,
        folder: PathBuf,
        name: String,
    },
    /// Saves a file of a message by the path the server gave for it ([`media_files`]). Answered as
    /// [`Job::Download`] is.
    Served {
        path: String,
        folder: PathBuf,
        name: String,
    },
    /// The same for a video or a sound of the web, by its address.
    Web {
        address: String,
        folder: PathBuf,
        name: String,
    },
    /// Gives the files to the page's picker, at `path`. No files cancels it.
    Upload { path: String, files: Vec<PathBuf> },
    /// Saves what a page of this computer's web engine downloaded, which lies at `file`. Answered as
    /// [`Job::Download`] is.
    Keep {
        file: PathBuf,
        folder: PathBuf,
        name: String,
    },
}

pub(crate) fn refused(text: impl Into<String>) -> Refusal {
    Refusal {
        tag: String::new(),
        text: text.into(),
    }
}

/// Does the job. It waits for the server and for the disk: not for the thread that draws.
///
/// # Errors
/// With what to tell the person.
pub(crate) async fn run(keys: Keys, job: Job) -> Result<Value, Refusal> {
    match job {
        Job::Download { path, folder, name } => {
            let saved = download(&keys, &path, folder, &name).await?;
            Ok(json!({ "path": saved.to_string_lossy() }))
        }
        Job::Served { path, folder, name } => {
            let saved = media_files::of_server(&keys, &path, folder, &name).await?;
            Ok(json!({ "path": saved.to_string_lossy() }))
        }
        Job::Web {
            address,
            folder,
            name,
        } => {
            let saved = media_files::of_web(&address, keys.trust(), folder, &name).await?;
            Ok(json!({ "path": saved.to_string_lossy() }))
        }
        Job::Upload { path, files } => {
            upload(&keys, &path, files).await?;
            Ok(Value::Null)
        }
        Job::Keep { file, folder, name } => {
            let saved = tokio::task::spawn_blocking(move || keep(&file, &folder, &name))
                .await
                .map_err(|error| refused(error.to_string()))?
                .map_err(|error| refused(format!("The download cannot be saved: {error}")))?;
            Ok(json!({ "path": saved.to_string_lossy() }))
        }
    }
}

async fn send(
    keys: &Keys,
    method: Method,
    path: &str,
    content_type: Option<&str>,
    body: Bytes,
) -> Result<Response<Incoming>, Refusal> {
    // Nothing but the preview's own routes get the token from here.
    if !path.starts_with("/api/preview-stream/") {
        return Err(refused("This is no file of the preview."));
    }
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_LENGTH, body.len());
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    // From the sending on the server may have it, whatever becomes of the answer.
    let lost = |text: String| Refusal {
        tag: NOT_REACHED.to_owned(),
        text,
    };
    tokio::time::timeout(SENDING, keys.request(request, body, true))
        .await
        .map_err(|_| lost("The server did not answer.".to_owned()))?
        .map_err(|error| match error {
            Unanswered::NotSent(why) => lost(why),
            Unanswered::Lost(why) => lost(format!("{} cannot be reached: {why}", keys.origin())),
        })
}

pub(crate) fn answered(status: StatusCode) -> Refusal {
    refused(match status {
        StatusCode::UNAUTHORIZED => "The server does not accept this sign-in any more.".to_owned(),
        StatusCode::FORBIDDEN => "This session may not do that.".to_owned(),
        StatusCode::CONFLICT => {
            "The page did not take the files, or its file picker is no longer open.".to_owned()
        }
        StatusCode::PAYLOAD_TOO_LARGE => too_much(),
        StatusCode::NOT_FOUND => "The server does not keep that file any more.".to_owned(),
        status => format!("The server answered with {status}."),
    })
}

fn too_much() -> String {
    format!(
        "A page takes at most {MOST_FILES} files, under {} MB together.",
        MOST_UPLOADED / (1024 * 1024)
    )
}

/// A file of the person's, as a part of a form.
struct Part {
    name: String,
    bytes: Vec<u8>,
}

fn read(files: &[PathBuf]) -> Result<Vec<Part>, Refusal> {
    if files.len() > MOST_FILES {
        return Err(refused(too_much()));
    }
    let mut left = MOST_UPLOADED - 1;
    let mut parts = Vec::new();
    for path in files {
        let name = path
            .file_name()
            .map_or_else(|| "file".into(), |name| name.to_string_lossy().into_owned());
        let unreadable = |error: io::Error| refused(format!("{name} cannot be read: {error}"));
        let file = opened(path).map_err(unreadable)?;
        // The opened file is asked, not its name: what is put there meanwhile does not count.
        if !file.metadata().map_err(unreadable)?.is_file() {
            return Err(refused(format!("{name} is no file.")));
        }
        let mut bytes = Vec::new();
        file.take(left + 1)
            .read_to_end(&mut bytes)
            .map_err(unreadable)?;
        left = left
            .checked_sub(bytes.len() as u64)
            .ok_or_else(|| refused(too_much()))?;
        parts.push(Part { name, bytes });
    }
    Ok(parts)
}

/// Opens to read, without waiting: a pipe would hold the thread until somebody writes to it.
fn opened(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits().cast_signed());
    }
    options.open(path)
}

/// `multipart/form-data`, as a browser writes it.
fn form(parts: &[Part], boundary: &str) -> Vec<u8> {
    let mut body = Vec::new();
    for part in parts {
        let name = part
            .name
            .replace('"', "%22")
            .replace('\r', "%0D")
            .replace('\n', "%0A");
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n\
             Content-Type: {}\r\n\r\n",
            mime_of(&part.name)
        );
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(&part.bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

async fn upload(keys: &Keys, path: &str, files: Vec<PathBuf>) -> Result<(), Refusal> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|error| refused(error.to_string()))?;
    let boundary = crate::commands::id("talia", random).replace(':', "-");
    let written = boundary.clone();
    let body = tokio::task::spawn_blocking(move || Ok(form(&read(&files)?, &written)))
        .await
        .map_err(|error| refused(error.to_string()))??;
    let kind = format!("multipart/form-data; boundary={boundary}");
    let answer = send(keys, Method::POST, path, Some(&kind), body.into()).await?;
    let status = answer.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(answered(status))
    }
}

/// The name a download is saved under: the server's, without what would put it elsewhere, hide it,
/// or make it read as another name.
#[must_use]
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .filter(|&c| {
            !c.is_control()
                // Turns the direction of writing: `gpj.exe` would read as `exe.jpg`.
                && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let clean = clean.trim().trim_start_matches('.').trim();
    if clean.is_empty() {
        return "download".to_owned();
    }
    if clean.len() <= MOST_NAME {
        return clean.to_owned();
    }
    // The ending says what it is: it stays.
    let ending = clean.rfind('.').map_or("", |at| &clean[at..]).to_owned();
    let ending = if ending.len() < 20 {
        ending
    } else {
        String::new()
    };
    let mut end = MOST_NAME - ending.len();
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{ending}", &clean[..end])
}

/// The name, then with numbers, as a browser downloads: `name (1).csv` when `name.csv` is taken.
fn names(name: &str) -> impl Iterator<Item = String> {
    let (stem, ending) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    };
    (0..1000).map(move |number| match number {
        0 => name.to_owned(),
        number => format!("{stem} ({number}){ending}"),
    })
}

/// Does `make` at the first of the names that is free; a link in the way is taken, too.
fn at_a_free_name<T>(
    folder: &Path,
    name: &str,
    mut make: impl FnMut(&Path) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    for name in names(name) {
        let path = folder.join(name);
        match make(&path) {
            Ok(made) => return Ok((path, made)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

fn create_new(path: &Path) -> io::Result<std::fs::File> {
    std::fs::File::options()
        .write(true)
        .create_new(true)
        .open(path)
}

/// The file a download comes into. Taken away when it is dropped, unless it was published.
struct Coming {
    path: PathBuf,
}

impl Drop for Coming {
    fn drop(&mut self) {
        // Gone already when it was renamed.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Gives what has all come its name, never over a file that is there.
fn publish(part: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    match at_a_free_name(folder, name, |path| std::fs::hard_link(part, path)) {
        Ok((path, ())) => Ok(path),
        // A file system without links: the name is taken first, then given to what has come.
        Err(_) => {
            let (path, _) = at_a_free_name(folder, name, create_new)?;
            std::fs::rename(part, &path).inspect_err(|_| {
                let _ = std::fs::remove_file(&path);
            })?;
            Ok(path)
        }
    }
}

/// Has macOS ask before what a page handed out is run.
fn quarantine(path: &Path) {
    if cfg!(target_os = "macos") {
        // A file system that keeps no such mark has the file without it.
        let _ = std::process::Command::new("/usr/bin/xattr")
            .args(["-w", "com.apple.quarantine", "0081;00000000;talia;"])
            .arg(path)
            .status();
    }
}

/// What the disk is told of a download.
enum Piece {
    Bytes(Bytes),
    /// All of it has come. Without this it was cut off, however the sending ended.
    All,
}

fn write(
    folder: &Path,
    name: &str,
    mut taken: mpsc::Receiver<Piece>,
) -> io::Result<Option<PathBuf>> {
    std::fs::create_dir_all(folder)?;
    let (path, mut file) = at_a_free_name(folder, &format!("{name}{PART}"), create_new)?;
    let coming = Coming { path };
    while let Some(piece) = taken.blocking_recv() {
        match piece {
            Piece::Bytes(bytes) => file.write_all(&bytes)?,
            Piece::All => {
                drop(file);
                quarantine(&coming.path);
                return publish(&coming.path, folder, name).map(Some);
            }
        }
    }
    Ok(None)
}

fn keep(file: &Path, folder: &Path, name: &str) -> io::Result<PathBuf> {
    let name = safe_name(name);
    std::fs::create_dir_all(folder)?;
    let mut from = opened(file)?;
    let (path, mut into) = at_a_free_name(folder, &format!("{name}{PART}"), create_new)?;
    let coming = Coming { path };
    io::copy(&mut from, &mut into)?;
    drop(into);
    quarantine(&coming.path);
    publish(&coming.path, folder, &name)
}

/// The folder in `folder` that this run of the app has for what pages download. Those of runs that
/// are over go.
///
/// # Errors
/// When it cannot be made.
pub fn downloads_of_this_run(folder: &Path) -> io::Result<PathBuf> {
    let is_there = |name: &str| {
        let number = name.parse().ok().and_then(rustix::process::Pid::from_raw);
        number.is_some_and(|run| rustix::process::test_kill_process(run).is_ok())
    };
    for one in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = one.file_name();
        if !name.to_str().is_some_and(is_there) {
            // What cannot be removed now is tried again by the next run.
            let _ = std::fs::remove_dir_all(one.path());
        }
    }
    let own = folder.join(std::process::id().to_string());
    std::fs::create_dir_all(&own)?;
    Ok(own)
}

async fn download(
    keys: &Keys,
    path: &str,
    folder: PathBuf,
    name: &str,
) -> Result<PathBuf, Refusal> {
    let answer = send(keys, Method::GET, path, None, Bytes::new()).await?;
    let status = answer.status();
    if status != StatusCode::OK {
        return Err(answered(status));
    }
    keep_coming(answer.into_body(), folder, name).await
}

/// Writes what comes into `folder` as it comes, under `name` made harmless and never over a file
/// that is there. What breaks off leaves nothing.
pub(crate) async fn keep_coming(
    mut body: Incoming,
    folder: PathBuf,
    name: &str,
) -> Result<PathBuf, Refusal> {
    let name = safe_name(name);
    let (pieces, taken) = mpsc::channel::<Piece>(8);
    // The disk is not waited for where the sockets are served.
    let writer = tokio::task::spawn_blocking(move || write(&folder, &name, taken));
    let broken = loop {
        let frame = match tokio::time::timeout(SILENT, body.frame()).await {
            Err(_) => break Some("The download stopped coming.".to_owned()),
            Ok(None) => {
                // A writer that is gone says why below.
                let _ = pieces.send(Piece::All).await;
                break None;
            }
            Ok(Some(Err(error))) => break Some(format!("The download broke off: {error}")),
            Ok(Some(Ok(frame))) => frame,
        };
        if let Ok(bytes) = frame.into_data()
            && pieces.send(Piece::Bytes(bytes)).await.is_err()
        {
            break None;
        }
    };
    drop(pieces);
    let written = writer
        .await
        .map_err(|error| refused(error.to_string()))?
        .map_err(|error| refused(format!("The download cannot be saved: {error}")))?;
    match (broken, written) {
        (None, Some(path)) => Ok(path),
        (why, _) => Err(refused(
            why.unwrap_or_else(|| "The download broke off.".to_owned()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Session;

    #[test]
    fn a_name_from_the_server_stays_in_its_folder() {
        assert_eq!(safe_name("report.csv"), "report.csv");
        assert_eq!(safe_name("../../.bashrc"), "bashrc");
        assert_eq!(safe_name("..\\..\\a.exe"), "a.exe");
        assert_eq!(safe_name("/etc/passwd"), "passwd");
        assert_eq!(safe_name(".."), "download");
        assert_eq!(safe_name(" \n "), "download");
        assert_eq!(safe_name("invoice\u{202e}gpj.exe"), "invoicegpj.exe");
        let long = format!("{}é.tar.gz", "a".repeat(196));
        let cut = safe_name(&long);
        assert!(cut.len() <= MOST_NAME && cut.ends_with(".gz"), "{cut}");
    }

    #[test]
    fn a_download_never_takes_the_place_of_a_file() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.txt"), "mine").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            folder.path().join("elsewhere"),
            folder.path().join("a (1).txt"),
        )
        .unwrap();
        let (pieces, taken) = mpsc::channel(2);
        pieces.try_send(Piece::Bytes("theirs".into())).unwrap();
        pieces.try_send(Piece::All).unwrap();
        let path = write(folder.path(), "a.txt", taken).unwrap().unwrap();
        #[cfg(unix)]
        assert_eq!(path, folder.path().join("a (2).txt"));
        assert_eq!(std::fs::read_to_string(path).unwrap(), "theirs");
        assert_eq!(
            std::fs::read_to_string(folder.path().join("a.txt")).unwrap(),
            "mine"
        );
        assert!(!folder.path().join("elsewhere").exists());
        assert!(!folder.path().join("a.txt.part").exists());
    }

    #[test]
    fn a_download_of_this_computers_engine_is_kept_as_any_other() {
        let folder = tempfile::tempdir().unwrap();
        let (engine, saved) = (folder.path().join("engine"), folder.path().join("saved"));
        std::fs::create_dir_all(engine.join("999999999")).unwrap();
        let own = downloads_of_this_run(&engine).unwrap();
        assert!(own.is_dir() && !engine.join("999999999").exists());
        assert_eq!(downloads_of_this_run(&engine).unwrap(), own);
        std::fs::write(own.join("7"), "theirs").unwrap();
        for name in ["a.txt", "a (1).txt"] {
            let path = keep(&own.join("7"), &saved, "../a.txt").unwrap();
            assert_eq!(path, saved.join(name));
            assert_eq!(std::fs::read_to_string(path).unwrap(), "theirs");
        }
        assert!(own.join("7").exists() && keep(&own.join("8"), &saved, "b").is_err());
        assert_eq!(std::fs::read_dir(&saved).unwrap().count(), 2);
    }

    /// A server that sends half a file and then says nothing more.
    async fn half_a_file() -> (Session, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let session = Session {
            origin: format!("http://{}", listener.local_addr().unwrap()),
            environment_id: "one".into(),
            label: "Lamp room".into(),
            token: "secret".into(),
        };
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut asked = [0; 4096];
            let _ = socket.read(&mut asked).await.unwrap();
            let body = r#"{"environmentId":"one","label":"Lamp room"}"#;
            let is = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(is.as_bytes()).await.unwrap();
            let _ = socket.read(&mut asked).await.unwrap();
            let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nhalf ";
            socket.write_all(answer).await.unwrap();
            std::future::pending::<()>().await;
        });
        (session, server)
    }

    #[tokio::test]
    async fn a_download_that_is_dropped_leaves_nothing_under_its_name() {
        let folder = tempfile::tempdir().unwrap();
        let (session, server) = half_a_file().await;
        let job = Job::Download {
            path: "/api/preview-stream/download?id=1".into(),
            folder: folder.path().to_owned(),
            name: "a.txt".into(),
        };
        let downloading = tokio::spawn(run(Keys::of(session), job));
        let holds = |name: &str| std::fs::read(folder.path().join(name)).unwrap_or_default();
        while holds("a.txt.part") != b"half " && holds("a.txt") != b"half " {
            tokio::task::yield_now().await;
        }
        assert!(!folder.path().join("a.txt").exists());
        // As when the machine is removed or the app pairs again.
        downloading.abort();
        while std::fs::read_dir(folder.path()).unwrap().next().is_some() {
            tokio::task::yield_now().await;
        }
        server.abort();
    }

    #[test]
    fn the_files_go_as_a_form() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a\"b.csv");
        std::fs::write(&file, "1,2").unwrap();
        let parts = read(&[file]).unwrap();
        let body = String::from_utf8(form(&parts, "B")).unwrap();
        assert_eq!(
            body,
            "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a%22b.csv\"\r\n\
             Content-Type: text/csv\r\n\r\n1,2\r\n--B--\r\n"
        );
        // No file: the picker is cancelled.
        assert_eq!(form(&[], "B"), b"--B--\r\n");
    }

    #[test]
    fn what_is_no_file_or_too_much_is_not_read() {
        let folder = tempfile::tempdir().unwrap();
        assert!(read(&[folder.path().to_owned()]).is_err());
        assert!(read(&[folder.path().join("gone")]).is_err());
        // A pipe that nobody writes to is said to be no file, and holds nobody.
        #[cfg(unix)]
        {
            let pipe = folder.path().join("pipe");
            let made = std::process::Command::new("mkfifo").arg(&pipe).status();
            assert!(made.unwrap().success());
            let said = read(&[pipe]).err().map(|error| error.text);
            assert_eq!(said, Some("pipe is no file.".to_owned()));
        }
        let many = vec![folder.path().join("x"); MOST_FILES + 1];
        assert_eq!(read(&many).err().map(|error| error.text), Some(too_much()));
        // The server's browser takes fewer than 50 MB, not 50.
        let full = folder.path().join("full");
        let file = std::fs::File::create(&full).unwrap();
        file.set_len(50 * 1024 * 1024).unwrap();
        assert_eq!(
            read(&[full]).err().map(|error| error.text),
            Some("A page takes at most 20 files, under 50 MB together.".to_owned())
        );
        let large = folder.path().join("large");
        let file = std::fs::File::create(&large).unwrap();
        file.set_len(MOST_UPLOADED + 1).unwrap();
        assert_eq!(
            read(&[large]).err().map(|error| error.text),
            Some(too_much())
        );
    }
}
