//! The files that pass between this computer and a tab of the server's browser. All of it is here:
//! the only place where the preview reads a file a person chose, and the only one where it writes
//! what a page handed out.
//!
//! - Only files that the file dialog gave are read, and they go to the session's own server.
//! - A download is written into the folder it is given, under the name the server says made harmless,
//!   and never over a file that is there. One that breaks off is taken away again.
//! - Both carry the session's token, to the server that gave it and nowhere else: the path is one
//!   of the preview's two, and no answer is followed elsewhere.

use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use http_body_util::{BodyExt as _, Full};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use url::Url;

use crate::places::files::mime_of;
use crate::rpc::Refusal;
use crate::store::Session;
use crate::transport::{self, Trust};

/// The server's limits for one upload.
pub const MOST_FILES: usize = 20;
pub const MOST_UPLOADED: u64 = 100 * 1024 * 1024;
const CONNECT: Duration = Duration::from_secs(15);
/// As long as a full upload may take over a slow link.
const SENDING: Duration = Duration::from_secs(10 * 60);
/// A download that brings nothing for this long has broken off.
const SILENT: Duration = Duration::from_secs(60);
/// A name a file system takes, with room for a number after it.
const MOST_NAME: usize = 200;

/// What is to be done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    /// Saves what `path` gives into `folder`. Answered with `{"path": …}`, where it lies.
    Download {
        path: String,
        folder: PathBuf,
        name: String,
    },
    /// Gives the files to the page's picker, at `path`. No files cancels it.
    Upload { path: String, files: Vec<PathBuf> },
}

fn refused(text: impl Into<String>) -> Refusal {
    Refusal {
        tag: String::new(),
        text: text.into(),
    }
}

/// Does the job. It waits for the server and for the disk: not for the thread that draws.
///
/// # Errors
/// With what to tell the person.
pub async fn run(session: Session, trust: Trust, job: Job) -> Result<Value, Refusal> {
    match job {
        Job::Download { path, folder, name } => {
            let saved = download(&session, &trust, &path, folder, &name).await?;
            Ok(json!({ "path": saved.to_string_lossy() }))
        }
        Job::Upload { path, files } => {
            upload(&session, &trust, &path, files).await?;
            Ok(Value::Null)
        }
    }
}

async fn send(
    session: &Session,
    trust: &Trust,
    method: Method,
    path: &str,
    content_type: Option<&str>,
    body: Bytes,
) -> Result<Response<Incoming>, Refusal> {
    let failed = |error: &dyn std::fmt::Display| {
        refused(format!("{} cannot be reached: {error}", session.origin))
    };
    // Nothing but the preview's own routes get the token from here.
    if !path.starts_with("/api/preview-stream/") {
        return Err(refused("This is no file of the preview."));
    }
    let url = Url::parse(&session.origin).map_err(|error| failed(&error))?;
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, url.authority())
        .header(header::USER_AGENT, crate::rpc::AGENT)
        .header("x-t3-orchestration-protocol", crate::http::PROTOCOL)
        .header(header::AUTHORIZATION, format!("Bearer {}", session.token))
        .header(header::CONTENT_LENGTH, body.len());
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    let request = request
        .body(Full::new(body))
        .map_err(|error| failed(&error))?;
    let opening = async {
        let socket = transport::open(&url, trust).await?;
        hyper::client::conn::http1::handshake(TokioIo::new(socket))
            .await
            .map_err(io::Error::other)
    };
    let (mut sender, connection) = tokio::time::timeout(CONNECT, opening)
        .await
        .map_err(|_| refused("The server did not answer."))?
        .map_err(|error| failed(&error))?;
    // Ends with the exchange.
    tokio::spawn(connection);
    tokio::time::timeout(SENDING, sender.send_request(request))
        .await
        .map_err(|_| refused("The server did not answer."))?
        .map_err(|error| failed(&error))
}

fn answered(status: StatusCode) -> Refusal {
    refused(match status {
        StatusCode::UNAUTHORIZED => "The server does not accept this sign-in any more.".to_owned(),
        StatusCode::FORBIDDEN => "This session may not do that.".to_owned(),
        StatusCode::CONFLICT => "The page's file picker is no longer open.".to_owned(),
        StatusCode::PAYLOAD_TOO_LARGE => too_much(),
        StatusCode::NOT_FOUND => "The server does not keep that file any more.".to_owned(),
        status => format!("The server answered with {status}."),
    })
}

fn too_much() -> String {
    format!(
        "A page takes at most {MOST_FILES} files, {} MB together.",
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
    let mut left = MOST_UPLOADED;
    let mut parts = Vec::new();
    for path in files {
        let name = path
            .file_name()
            .map_or_else(|| "file".into(), |name| name.to_string_lossy().into_owned());
        let unreadable = |error: io::Error| refused(format!("{name} cannot be read: {error}"));
        // Looked at before it is opened: a pipe would keep the opening waiting.
        if !std::fs::metadata(path).map_err(unreadable)?.is_file() {
            return Err(refused(format!("{name} is no file.")));
        }
        let mut bytes = Vec::new();
        let file = std::fs::File::open(path).map_err(unreadable)?;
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

async fn upload(
    session: &Session,
    trust: &Trust,
    path: &str,
    files: Vec<PathBuf>,
) -> Result<(), Refusal> {
    let mut random = [0; 16];
    getrandom::fill(&mut random).map_err(|error| refused(error.to_string()))?;
    let boundary = crate::commands::id("talia", random).replace(':', "-");
    let written = boundary.clone();
    let body = tokio::task::spawn_blocking(move || Ok(form(&read(&files)?, &written)))
        .await
        .map_err(|error| refused(error.to_string()))??;
    let kind = format!("multipart/form-data; boundary={boundary}");
    let answer = send(session, trust, Method::POST, path, Some(&kind), body.into()).await?;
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

/// A new file in `folder`, as a browser downloads: `name (1).csv` when `name.csv` is taken. A link
/// in the way is taken, too.
fn create(folder: &Path, name: &str) -> io::Result<(PathBuf, std::fs::File)> {
    std::fs::create_dir_all(folder)?;
    let (stem, ending) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    };
    for number in 0..1000 {
        let name = match number {
            0 => name.to_owned(),
            number => format!("{stem} ({number}){ending}"),
        };
        let path = folder.join(name);
        match std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

async fn download(
    session: &Session,
    trust: &Trust,
    path: &str,
    folder: PathBuf,
    name: &str,
) -> Result<PathBuf, Refusal> {
    let answer = send(session, trust, Method::GET, path, None, Bytes::new()).await?;
    let status = answer.status();
    if status != StatusCode::OK {
        return Err(answered(status));
    }
    let name = safe_name(name);
    let (pieces, mut taken) = mpsc::channel::<Bytes>(8);
    // The disk is not waited for where the sockets are served.
    let writer = tokio::task::spawn_blocking(move || {
        let (path, mut file) = create(&folder, &name)?;
        while let Some(piece) = taken.blocking_recv() {
            if let Err(error) = file.write_all(&piece) {
                let _ = std::fs::remove_file(&path);
                return Err(error);
            }
        }
        Ok::<_, io::Error>(path)
    });
    let mut body = answer.into_body();
    let broken = loop {
        let frame = match tokio::time::timeout(SILENT, body.frame()).await {
            Err(_) => break Some("The download stopped coming.".to_owned()),
            Ok(None) => break None,
            Ok(Some(Err(error))) => break Some(format!("The download broke off: {error}")),
            Ok(Some(Ok(frame))) => frame,
        };
        // A writer that is gone says why below.
        if let Ok(piece) = frame.into_data()
            && pieces.send(piece).await.is_err()
        {
            break None;
        }
    };
    drop(pieces);
    let written = writer
        .await
        .map_err(|error| refused(error.to_string()))?
        .map_err(|error| refused(format!("The download cannot be saved: {error}")))?;
    match broken {
        None => Ok(written),
        Some(why) => {
            let _ = std::fs::remove_file(&written);
            Err(refused(why))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let (path, _) = create(folder.path(), "a.txt").unwrap();
        #[cfg(unix)]
        assert_eq!(path, folder.path().join("a (2).txt"));
        assert_eq!(
            std::fs::read_to_string(folder.path().join("a.txt")).unwrap(),
            "mine"
        );
        assert!(!folder.path().join("elsewhere").exists());
        let (path, _) = create(folder.path(), "README").unwrap();
        assert_eq!(path, folder.path().join("README"));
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
        let many = vec![folder.path().join("x"); MOST_FILES + 1];
        assert_eq!(read(&many).err().map(|error| error.text), Some(too_much()));
        let large = folder.path().join("large");
        let file = std::fs::File::create(&large).unwrap();
        file.set_len(MOST_UPLOADED + 1).unwrap();
        assert_eq!(
            read(&[large]).err().map(|error| error.text),
            Some(too_much())
        );
    }
}
