//! Browsers paint a part of a `multipart/x-mixed-replace` picture only once the
//! next one begins, and the hub writes a part only when the screen changes, so
//! a still screen would never show. The last part is sent once more after a
//! short quiet (`mjpegStillFrame.ts`).

use std::sync::LazyLock;
use std::time::Duration;

use futures_util::stream::{self, Stream, StreamExt as _};
use hyper::body::Bytes;
use regex::Regex;

const STILL_FRAME_DELAY: Duration = Duration::from_millis(100);
const HEADER_END: &[u8] = b"\r\n\r\n";
const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Frames are far smaller; a larger claim is framing this does not know.
const MAX_PART_BYTES: usize = 16 * 1024 * 1024;

static CONTENT_LENGTH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?im)^content-length:\s*([0-9]+)\s*$").ok());

fn part_length(headers: &[u8]) -> Option<usize> {
    if !headers.starts_with(b"--") {
        return None;
    }
    let text = String::from_utf8_lossy(headers);
    let digits = CONTENT_LENGTH.as_ref()?.captures(&text)?.get(1)?.as_str();
    digits
        .parse()
        .ok()
        .filter(|length| *length <= MAX_PART_BYTES)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Follows the hub's framing (`--frame`, `Content-Length`, CRLF CRLF, body,
/// CRLF) and keeps the last complete part as views into the chunks. Any other
/// framing turns it off.
struct Tracker {
    pieces: Vec<Bytes>,
    size: usize,
    part_end: Option<usize>,
    tracking: bool,
    /// The last complete part, while the stream stands between two parts.
    still: Option<Vec<Bytes>>,
}

fn ends_with_crlf(part: &[Bytes]) -> bool {
    let mut tail = part.iter().rev().flat_map(|piece| piece.iter().rev());
    tail.next() == Some(&b'\n') && tail.next() == Some(&b'\r')
}

impl Tracker {
    fn new() -> Self {
        Self {
            pieces: Vec::new(),
            size: 0,
            part_end: None,
            tracking: true,
            still: None,
        }
    }

    fn feed(&mut self, chunk: &Bytes) {
        if !self.tracking {
            return;
        }
        let mut rest = chunk.clone();
        let mut completed = None;
        while !rest.is_empty() {
            let end = match self.part_end {
                Some(end) => end,
                None => {
                    // A header split over chunks is looked at again; only a
                    // header's worth of the new chunk joins the scan.
                    let head = if self.size == 0 {
                        rest.clone()
                    } else {
                        let take = rest.len().min(MAX_HEADER_BYTES + HEADER_END.len());
                        let mut head = self.pieces.concat();
                        head.extend_from_slice(&rest[..take]);
                        Bytes::from(head)
                    };
                    let header_end = find(&head, HEADER_END);
                    if header_end.is_none() && head.len() <= MAX_HEADER_BYTES {
                        self.size += rest.len();
                        self.pieces.push(rest);
                        break;
                    }
                    let found = header_end
                        .filter(|at| *at <= MAX_HEADER_BYTES)
                        .and_then(|at| {
                            part_length(&head[..at])
                                .map(|length| at + HEADER_END.len() + length + 2)
                        });
                    let Some(end) = found else {
                        self.tracking = false;
                        break;
                    };
                    self.part_end = Some(end);
                    end
                }
            };
            let taken = rest.split_to(rest.len().min(end - self.size));
            self.size += taken.len();
            self.pieces.push(taken);
            if self.size < end {
                break;
            }
            if !ends_with_crlf(&self.pieces) {
                self.tracking = false;
                break;
            }
            completed = Some(std::mem::take(&mut self.pieces));
            self.size = 0;
            self.part_end = None;
        }
        if !self.tracking {
            self.pieces = Vec::new();
        }
        self.still = if self.tracking && self.size == 0 {
            completed.or_else(|| self.still.take())
        } else {
            None
        };
    }
}

/// `body`, with its last part once more whenever it goes quiet between parts.
pub fn repeat<S, E>(body: S) -> impl Stream<Item = Result<Bytes, E>> + Send
where
    S: Stream<Item = Result<Bytes, E>> + Send + 'static,
    E: Send + 'static,
{
    let start = (Box::pin(body), Tracker::new());
    stream::unfold(start, |(mut body, mut tracker)| async move {
        let next = if tracker.still.is_some() {
            tokio::select! {
                // Waiting on a stream can be given up without losing an item.
                biased;
                next = body.next() => next,
                () = tokio::time::sleep(STILL_FRAME_DELAY) => {
                    let part = tracker.still.take().unwrap_or_default();
                    return Some((Ok(Bytes::from(part.concat())), (body, tracker)));
                }
            }
        } else {
            body.next().await
        };
        let chunk = next?;
        if let Ok(bytes) = &chunk {
            tracker.feed(bytes);
        }
        Some((chunk, (body, tracker)))
    })
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use futures_util::StreamExt as _;
    use hyper::body::Bytes;
    use tokio::sync::mpsc;
    use tokio::time::{Duration, timeout};

    use super::repeat;

    const PART: &str = "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: 4\r\n\r\njpeg\r\n";

    fn fed(chunks: Vec<String>) -> impl futures_util::Stream<Item = Result<Bytes, Infallible>> {
        let (sender, receiver) = mpsc::unbounded_channel();
        for chunk in chunks {
            let _ = sender.send(chunk);
        }
        // Stays open after the chunks, as a still screen does.
        futures_util::stream::unfold(
            (receiver, Some(sender)),
            |(mut receiver, sender)| async move {
                let chunk: String = receiver.recv().await?;
                Some((Ok(Bytes::from(chunk)), (receiver, sender)))
            },
        )
    }

    async fn read(chunks: Vec<String>) -> Vec<String> {
        let mut stream = Box::pin(repeat(fed(chunks)));
        let mut read = Vec::new();
        while let Ok(Some(Ok(chunk))) = timeout(Duration::from_secs(5), stream.next()).await {
            read.push(String::from_utf8_lossy(&chunk).into_owned());
        }
        read
    }

    #[tokio::test(start_paused = true)]
    async fn a_still_part_is_sent_once_more() {
        assert_eq!(read(vec![PART.to_owned()]).await, [PART, PART]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_part_split_over_chunks_is_repeated_whole() {
        let (head, tail) = PART.split_at(20);
        let got = read(vec![head.to_owned(), tail.to_owned()]).await;
        assert_eq!(got, [head, tail, PART]);
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_last_complete_part_is_repeated() {
        let other = PART.replace("jpeg\r\n", "mpeg\r\n");
        let got = read(vec![format!("{PART}{other}")]).await;
        assert_eq!(got, [format!("{PART}{other}"), other]);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_repeated_inside_a_part_or_in_other_framing() {
        let started = format!("{PART}--frame\r\n");
        assert_eq!(read(vec![started.clone()]).await, [started]);
        let other = "no parts here\r\n\r\n".to_owned();
        assert_eq!(read(vec![other.clone()]).await, [other]);
        let unterminated = PART.replace("jpeg\r\n", "jpeg..");
        assert_eq!(read(vec![unterminated.clone()]).await, [unterminated]);
    }
}
