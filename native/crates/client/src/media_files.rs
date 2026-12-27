//! Saves a file of a message into the folder for downloads: one that was sent with it, or a video or
//! a sound that an answer names. It is written as it comes and is never whole in memory, under its
//! own name and never over a file that is there ([`browser_files::keep_coming`]).
//!
//! - One of the server's is got by the path the server gave for it, from the checked server, without
//!   the session's token. No answer is followed elsewhere.
//! - One of the web is got as the pictures of an answer are ([`http::foreign_file`]): nothing of the
//!   session goes along.

use std::path::PathBuf;
use std::time::Duration;

use hyper::body::Bytes;
use hyper::{Request, StatusCode, header};

use crate::browser_files::{self, refused};
use crate::client::NOT_REACHED;
use crate::http::{self, HttpError};
use crate::keys::{Keys, Unanswered};
use crate::rpc::Refusal;
use crate::transport::Trust;

/// How long the server may take until it begins to send.
const PATIENCE: Duration = Duration::from_secs(30);
/// The web app's words (`readMediaBlob`).
const A_PAGE: &str = "This link returned a web page instead of media. Open the original URL.";

pub(crate) async fn of_server(
    keys: &Keys,
    path: &str,
    folder: PathBuf,
    name: &str,
) -> Result<PathBuf, Refusal> {
    let not_reached = |text: String| Refusal {
        tag: NOT_REACHED.to_owned(),
        text,
    };
    let asked = keys.request(Request::builder().uri(path), Bytes::new(), false);
    let answer = tokio::time::timeout(PATIENCE, asked)
        .await
        .map_err(|_| not_reached("The server did not answer.".to_owned()))?
        .map_err(|error| match error {
            Unanswered::NotSent(why) => not_reached(why),
            Unanswered::Lost(why) => {
                not_reached(format!("{} cannot be reached: {why}", keys.origin()))
            }
        })?;
    if answer.status() != StatusCode::OK {
        return Err(browser_files::answered(answer.status()));
    }
    browser_files::keep_coming(answer.into_body(), folder, name).await
}

pub(crate) async fn of_web(
    address: &str,
    trust: &Trust,
    folder: PathBuf,
    name: &str,
) -> Result<PathBuf, Refusal> {
    let answer = http::foreign_file(address, trust)
        .await
        .map_err(|error| refused(error.to_string()))?;
    // Another yes brings no file.
    if answer.status() != StatusCode::OK {
        return Err(refused(HttpError::Status(answer.status()).to_string()));
    }
    let kind = answer.headers().get(header::CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    if kind.eq_ignore_ascii_case("text/html") {
        return Err(refused(A_PAGE));
    }
    browser_files::keep_coming(answer.into_body(), folder, name).await
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;
    use std::sync::mpsc::{Receiver, channel};

    use super::*;

    /// A host that gives one answer after the other, and the heads of what it was asked.
    fn host(answers: Vec<Vec<u8>>) -> (String, Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let (tell, told) = channel();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut socket, _) = listener.accept().unwrap();
                let lines = BufReader::new(&socket).lines().map(Result::unwrap);
                let head: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
                let _ = tell.send(head.join("\n").to_ascii_lowercase());
                // Whoever reads may stop early.
                let _ = socket.write_all(&answer);
            }
        });
        (at, told)
    }

    fn says(kind: &str, length: usize, body: &[u8]) -> Vec<u8> {
        let head =
            format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {length}\r\n\r\n");
        [head.as_bytes(), body].concat()
    }

    fn names(folder: &std::path::Path) -> Vec<String> {
        let all = std::fs::read_dir(folder).unwrap();
        let mut all: Vec<String> = all
            .map(|one| one.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    #[tokio::test]
    async fn a_video_of_the_web_is_saved_beside_what_is_there() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("run.mp4"), "mine").unwrap();
        // More than one piece, and every byte another than its neighbours.
        let film: Vec<u8> = (0..300_000_u32)
            .map(|at| u8::try_from(at % 251).unwrap())
            .collect();
        let moved = b"HTTP/1.1 302 Found\r\nlocation: /there/run.mp4\r\ncontent-length: 0\r\n\r\n";
        let (at, told) = host(vec![moved.to_vec(), says("video/mp4", film.len(), &film)]);
        let address = format!("{at}/run.mp4?of=today");
        let into = folder.path().to_owned();
        let saved = of_web(&address, &Trust::default(), into, "run.mp4").await;
        let saved = saved.unwrap();
        assert_eq!(saved, folder.path().join("run (1).mp4"));
        assert_eq!(std::fs::read(saved).unwrap(), film);
        let old = std::fs::read(folder.path().join("run.mp4")).unwrap();
        assert_eq!(old, b"mine");
        assert_eq!(names(folder.path()), ["run (1).mp4", "run.mp4"]);
        for asked in told.try_iter() {
            assert!(!asked.contains("\nauthorization:"), "{asked}");
            assert!(!asked.contains("\ncookie:"), "{asked}");
        }
    }

    #[tokio::test]
    async fn what_is_cut_off_a_page_or_a_refusal_leaves_nothing() {
        let gone = b"HTTP/1.1 404 Not Found\r\ncontent-length: 4\r\n\r\ngone".to_vec();
        for (answer, why) in [
            (says("video/mp4", 100, b"half"), "broke off"),
            (says("Text/HTML; charset=utf-8", 4, b"page"), "a web page"),
            (gone, "404"),
            (b"HTTP/1.1 204 No Content\r\n\r\n".to_vec(), "204"),
        ] {
            let folder = tempfile::tempdir().unwrap();
            let (at, _told) = host(vec![answer]);
            let into = folder.path().to_owned();
            let saved = of_web(&format!("{at}/a.mp4"), &Trust::default(), into, "a.mp4").await;
            let said = saved.unwrap_err().text;
            assert!(said.contains(why), "{said}");
            assert_eq!(names(folder.path()), [""; 0]);
        }
    }
}
