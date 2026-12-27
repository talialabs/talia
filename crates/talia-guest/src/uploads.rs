//! What a guest sends: the text and the files of a message
//! (`guestAttachments.ts`, `readSubmission`).

use axum::body::{Body, Bytes};
use axum::http::HeaderMap;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use http_body_util::{BodyExt as _, Limited};
use multer::{Constraints, Multipart, SizeLimit};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use talia_prims::js::{is_js_whitespace, trim, utf16_len};

use crate::images::matches_signature;
use crate::refusal::Refusal;

const MAX_FILES: usize = 4;
const MAX_BYTES: u64 = 10 * 1024 * 1024;
/// The page's fields and room to name the files.
const MAX_PARTS: usize = MAX_FILES + 4;
const MAX_FIELD_BYTES: u64 = 1024 * 1024;
/// What a form has besides the files.
const FORM_BYTES: u64 = 64 * 1024;
const MAX_TEXT: usize = 4_000;
const MAX_NAME: usize = 40;
/// The longest name of a file, and the longest ending with its dot, in characters.
/// Upstream takes 255.
const MAX_FILE_NAME: usize = 80;
const MAX_ENDING: usize = 16;
/// A name or one message. Anybody on the internet can send one.
const MAX_JSON_BYTES: usize = 64 * 1024;

/// How much of files a message has at least, as its length says before it is
/// read: what is left when the other parts are as long as they may be. `None`
/// for one so short that it is read first, so that what is wrong with it is
/// said in upstream's order.
///
/// # Errors
///
/// It is longer than any message.
pub(crate) fn declared_files(headers: &HeaderMap) -> Result<Option<u64>, Refusal> {
    let declared = headers.get(CONTENT_LENGTH);
    let declared = declared.and_then(|length| length.to_str().ok()?.parse::<u64>().ok());
    match declared {
        // Nobody knows how long it is.
        None => Ok(Some(0)),
        Some(length) if length <= FORM_BYTES => Ok(None),
        Some(length) if length > MAX_BYTES + FORM_BYTES => Err(Refusal::TooLarge),
        Some(length) => Ok(Some(length - FORM_BYTES)),
    }
}

/// A file as it came.
pub(crate) struct Upload {
    pub(crate) name: String,
    pub(crate) content_type: String,
    pub(crate) bytes: Bytes,
}

/// What a file becomes, before it is stored and gets its id.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) is_image: bool,
    pub(crate) name: String,
    pub(crate) mime_type: String,
}

/// `GuestRedeemRequest`
pub(crate) struct Redeem {
    pub(crate) credential: String,
    pub(crate) name: String,
}

/// `GuestSubmitRequest`, with the files.
pub(crate) struct Submission {
    pub(crate) share_id: String,
    pub(crate) text: String,
    pub(crate) uploads: Vec<Upload>,
}

/// Turns text around, so a name could look like another one.
fn is_direction_mark(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The name reaches the agent in one line, and the owner reads it.
fn breaks_a_name(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') || is_direction_mark(c)
}

async fn read_json<T: DeserializeOwned>(headers: &HeaderMap, body: Body) -> Option<T> {
    let declared = headers
        .get(CONTENT_LENGTH)
        .and_then(|length| length.to_str().ok());
    let declared = declared.and_then(|length| length.parse::<usize>().ok());
    if declared.is_some_and(|length| length > MAX_JSON_BYTES) {
        return None;
    }
    let read = Limited::new(body, MAX_JSON_BYTES).collect().await.ok()?;
    talia_json::from_slice(&read.to_bytes()).ok()
}

/// # Errors
///
/// The request is not one of the page's.
pub(crate) async fn read_redeem(headers: &HeaderMap, body: Body) -> Result<Redeem, Refusal> {
    #[derive(Deserialize)]
    struct Wire {
        credential: String,
        name: String,
    }
    let wire: Option<Wire> = read_json(headers, body).await;
    let wire = wire.ok_or(Refusal::BadRequest)?;
    let (credential, name) = (trim(&wire.credential), trim(&wire.name));
    let fits = !credential.is_empty()
        && !name.is_empty()
        && utf16_len(name) <= MAX_NAME
        && !name.contains(breaks_a_name);
    if !fits {
        return Err(Refusal::BadRequest);
    }
    Ok(Redeem {
        credential: credential.to_owned(),
        name: name.to_owned(),
    })
}

/// A message as JSON, or as a form with `file` parts.
///
/// # Errors
///
/// It is no message, or too much.
pub(crate) async fn read_submission(
    headers: &HeaderMap,
    body: Body,
) -> Result<Submission, Refusal> {
    let kind = headers
        .get(CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok());
    let Some(form) = kind.filter(|kind| kind.starts_with("multipart/form-data")) else {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Wire {
            share_id: String,
            text: String,
        }
        let wire: Option<Wire> = read_json(headers, body).await;
        let wire = wire.ok_or(Refusal::BadRequest)?;
        return submission(wire.share_id, &wire.text, Vec::new());
    };
    let boundary = multer::parse_boundary(form).map_err(|_| Refusal::Rejected)?;
    let limits = SizeLimit::new()
        .whole_stream(MAX_BYTES + FORM_BYTES)
        .per_field(MAX_BYTES);
    let limits = Constraints::new().size_limit(limits);
    let mut parts = Multipart::with_constraints(body.into_data_stream(), boundary, limits);
    let (mut fields, mut uploads) = (Vec::new(), Vec::new());
    let mut read = 0;
    while let Some(part) = parts.next_field().await.map_err(form_failed)? {
        read += 1;
        if read > MAX_PARTS {
            return Err(Refusal::TooManyFiles);
        }
        let name = part.name().unwrap_or_default().to_owned();
        let file_name = part.file_name().map(str::to_owned);
        let content_type = part
            .content_type()
            .map(|kind| kind.essence_str().to_owned());
        let is_bytes = content_type.as_deref() == Some("application/octet-stream");
        let bytes = part.bytes().await.map_err(form_failed)?;
        if file_name.is_some() || is_bytes {
            // A file of another name is no part of the message.
            if name == "file" {
                uploads.push(Upload {
                    name: file_name.unwrap_or_default(),
                    content_type: content_type.unwrap_or_default(),
                    bytes,
                });
            }
        } else if bytes.len() as u64 > MAX_FIELD_BYTES {
            return Err(Refusal::TooLarge);
        } else {
            fields.push((name, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
    let one = |wanted: &str| {
        let mut found = fields.iter().filter(|(name, _)| name == wanted);
        let first = found.next().map(|(_, value)| value.as_str());
        // Given twice, it is no text.
        found.next().is_none().then_some(first)
    };
    let share_id = one("shareId").flatten().ok_or(Refusal::BadRequest)?;
    let text = one("text").ok_or(Refusal::BadRequest)?.unwrap_or_default();
    // A form sends every line break as two characters.
    submission(share_id.to_owned(), &text.replace("\r\n", "\n"), uploads)
}

fn submission(share_id: String, text: &str, uploads: Vec<Upload>) -> Result<Submission, Refusal> {
    let (share_id, text) = (trim(&share_id), trim(text));
    if share_id.is_empty() || utf16_len(text) > MAX_TEXT {
        return Err(Refusal::BadRequest);
    }
    Ok(Submission {
        share_id: share_id.to_owned(),
        text: text.to_owned(),
        uploads,
    })
}

#[expect(clippy::needless_pass_by_value, reason = "for `map_err`")]
fn form_failed(error: multer::Error) -> Refusal {
    match error {
        multer::Error::StreamSizeExceeded { .. }
        | multer::Error::FieldSizeExceeded { .. }
        | multer::Error::StreamReadFailed(_) => Refusal::TooLarge,
        _ => Refusal::Rejected,
    }
}

/// Control characters and separators would break the name in headers and on
/// disk, and a direction mark would let `invoice<mark>fdp.exe` show as a PDF.
fn safe_name(name: &str, otherwise: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' => '_',
            c if c.is_control() || is_direction_mark(c) => '_',
            c => c,
        })
        .collect();
    match cut(cleaned.trim_matches(is_js_whitespace)) {
        name if name.is_empty() => otherwise.to_owned(),
        name => name,
    }
}

/// A long name loses its middle: what is left can be read at a glance, and its
/// ending still says what the file is. Counted in characters, so none is halved.
fn cut(name: &str) -> String {
    let length = name.chars().count();
    if length <= MAX_FILE_NAME {
        return name.to_owned();
    }
    let ending = { name.rfind('.') }.map_or("", |dot| &name[dot..]);
    let ending = match ending.chars().count() {
        2..=MAX_ENDING if !ending.contains(is_js_whitespace) => ending,
        _ => "",
    };
    let room = MAX_FILE_NAME - 1 - ending.chars().count();
    let start: String = name.chars().take(room).collect();
    format!("{}…{ending}", start.trim_end_matches(is_js_whitespace))
}

/// What the files become (`classifyGuestUploads`). A picture must be what its
/// type says, so a renamed page never travels as one.
///
/// # Errors
///
/// Too many, too much, or a file no message takes.
pub(crate) fn classify(uploads: &[Upload]) -> Result<Vec<Draft>, Refusal> {
    if uploads.len() > MAX_FILES {
        return Err(Refusal::TooManyFiles);
    }
    let total: u64 = uploads.iter().map(|upload| upload.bytes.len() as u64).sum();
    if total > MAX_BYTES {
        return Err(Refusal::TooLarge);
    }
    let drafts = uploads.iter().map(|upload| {
        if upload.bytes.is_empty() {
            return Err(Refusal::UnsupportedFile);
        }
        let mime = upload.content_type.split(';').next().unwrap_or_default();
        let mime = match trim(mime).to_lowercase() {
            mime if mime.is_empty() => "application/octet-stream".to_owned(),
            mime => mime,
        };
        if mime.starts_with("image/") {
            let mime = if mime == "image/jpg" {
                "image/jpeg"
            } else {
                &mime
            };
            // Also refuses every type but the four.
            if !matches_signature(mime, &upload.bytes) {
                return Err(Refusal::UnsupportedFile);
            }
            return Ok(Draft {
                is_image: true,
                name: safe_name(&upload.name, "image"),
                mime_type: mime.to_owned(),
            });
        }
        Ok(Draft {
            is_image: false,
            name: safe_name(&upload.name, "file"),
            mime_type: match utf16_len(&mime) <= 100 {
                true => mime,
                false => "application/octet-stream".to_owned(),
            },
        })
    });
    drafts.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n....";

    fn upload(name: &str, content_type: &str, bytes: &'static [u8]) -> Upload {
        Upload {
            name: name.to_owned(),
            content_type: content_type.to_owned(),
            bytes: Bytes::from_static(bytes),
        }
    }

    #[test]
    fn files_become_what_their_bytes_are() {
        let drafts = classify(&[
            upload("a.png", "image/png; x=y", PNG),
            upload("b.jpg", "IMAGE/JPG", b"\xff\xd8\xff\xe0"),
            upload("../c\u{202e}fdp.html", "text/html", b"<html>"),
            upload("", "", b"x"),
        ])
        .expect("they fit");
        let told: Vec<_> = drafts
            .iter()
            .map(|draft| (draft.is_image, &*draft.name, &*draft.mime_type))
            .collect();
        assert_eq!(
            told,
            [
                (true, "a.png", "image/png"),
                (true, "b.jpg", "image/jpeg"),
                (false, ".._c_fdp.html", "text/html"),
                (false, "file", "application/octet-stream"),
            ]
        );
    }

    #[test]
    fn a_long_name_is_cut_and_keeps_its_ending() {
        let named = |name: &str| safe_name(name, "file");
        let fits = format!("{}.pdf", "a".repeat(MAX_FILE_NAME - 4));
        assert_eq!(named(&fits), fits);
        assert_eq!(
            named(&format!("a{fits}")),
            format!("{}….pdf", "a".repeat(MAX_FILE_NAME - 5))
        );
        // Characters are counted, and stay whole.
        let wide = named(&format!("{}.pdf", "\u{1f600}".repeat(200)));
        assert_eq!(wide.chars().count(), MAX_FILE_NAME);
        assert!(wide.ends_with("\u{1f600}….pdf"));
        // What is no ending goes with the rest.
        for name in [
            "a".repeat(300),
            format!("a.{}", "b".repeat(300)),
            format!("{}.", "a".repeat(300)),
            format!("{}. and more", "a".repeat(300)),
        ] {
            let cut = named(&name);
            assert_eq!(cut.chars().count(), MAX_FILE_NAME, "{name}");
            assert!(cut.ends_with('…'), "{cut}");
        }
        // No space is left before the mark.
        let spaced = format!("{}{}b.txt", "a".repeat(60), " ".repeat(100));
        assert_eq!(named(&spaced), format!("{}….txt", "a".repeat(60)));
    }

    #[test]
    fn what_no_message_takes_is_refused() {
        let refused = |uploads: &[Upload]| classify(uploads).expect_err("refused");
        for bad in [
            upload("page.png", "image/png", b"<html>"),
            upload("a.svg", "image/svg+xml", b"<svg/>"),
            upload("a.txt", "text/plain", b""),
        ] {
            assert_eq!(refused(&[bad]), Refusal::UnsupportedFile);
        }
        let many: Vec<_> = (0..5).map(|_| upload("a.png", "image/png", PNG)).collect();
        assert_eq!(refused(&many), Refusal::TooManyFiles);
        let large = Upload {
            bytes: vec![0; 6 * 1024 * 1024].into(),
            ..upload("a", "", b"")
        };
        let again = Upload {
            bytes: large.bytes.clone(),
            ..upload("b", "", b"")
        };
        assert_eq!(refused(&[large, again]), Refusal::TooLarge);
    }

    fn form(parts: &[(&str, &str, &str)]) -> (HeaderMap, Body) {
        let mut body = String::new();
        for (name, more, value) in parts {
            body += &format!(
                "--b\r\ncontent-disposition: form-data; name=\"{name}\"{more}\r\n\r\n{value}\r\n"
            );
        }
        body += "--b--\r\n";
        let mut headers = HeaderMap::new();
        let kind = "multipart/form-data; boundary=b";
        headers.insert(CONTENT_TYPE, kind.parse().expect("a header"));
        (headers, Body::from(body))
    }

    #[tokio::test]
    async fn a_form_is_read_as_the_page_sends_it() {
        let typed = "; filename=\"a.json\"\r\ncontent-type: application/json";
        let (headers, body) = form(&[
            ("shareId", "", "s"),
            ("text", "", " one\r\ntwo "),
            ("file", typed, "{}"),
            ("other", typed, "{}"),
        ]);
        let read = read_submission(&headers, body).await.map_err(|_| "refused");
        let read = read.expect("a message");
        assert_eq!((&*read.share_id, &*read.text), ("s", "one\ntwo"));
        let files: Vec<_> = read
            .uploads
            .iter()
            .map(|file| (&*file.name, &*file.content_type))
            .collect();
        assert_eq!(files, [("a.json", "application/json")]);
    }

    #[tokio::test]
    async fn a_form_with_a_field_twice_or_too_many_parts_is_refused() {
        for (parts, says) in [
            (vec![("text", "", "a")], Refusal::BadRequest),
            (vec![("shareId", "", "s"); 2], Refusal::BadRequest),
            (
                vec![("shareId", "", "s"), ("text", "", "a"), ("text", "", "b")],
                Refusal::BadRequest,
            ),
            (vec![("x", "", "a"); 9], Refusal::TooManyFiles),
        ] {
            let (headers, body) = form(&parts);
            let read = read_submission(&headers, body).await;
            assert_eq!(read.err(), Some(says), "{parts:?}");
        }
    }

    #[tokio::test]
    async fn a_name_is_one_plain_line() {
        for (name, fits) in [
            (" Ann ", true),
            ("", false),
            ("a\nb", false),
            ("a\u{202e}b", false),
            (&"x".repeat(41), false),
        ] {
            let body = serde_json::json!({ "credential": "c", "name": name }).to_string();
            let read = read_redeem(&HeaderMap::new(), Body::from(body)).await;
            assert_eq!(read.is_ok(), fits, "{name:?}");
        }
        let body = Body::from(vec![b' '; MAX_JSON_BYTES + 1]);
        assert!(read_redeem(&HeaderMap::new(), body).await.is_err());
    }
}
