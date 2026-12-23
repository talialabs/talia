//! `GET /api/talia/page-picture`: talia's own, upstream has no such route. A client that cannot
//! draw HTML itself (the native app) asks for the picture of a page an agent showed with
//! `html_render`, and gets a PNG from the same throwaway browser that draws `html_preview`.
//!
//! The caller names a page the server already holds, by its thread and its id, and never gives
//! HTML, a path or an address. It needs `orchestration:read`, as reading the thread does.
//!
//! `?thread=..&page=..&width=..&scale=1|2&appearance=light|dark[&background=rrggbb][&from=..]`
//!
//! `background` is the colour the viewer shows the page on, as the web app hands its own to
//! the frame.
//!
//! One picture shows [`STRIP`] pixels of the page at most, from `from` down, so that a long page
//! comes in strips as the viewer scrolls. How tall the whole page is at that width stands in the
//! header `x-talia-content-height` and, for a viewer that keeps only the picture, in a chunk
//! `taHt` of the PNG.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::http::{HeaderName, StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_kernel::PageToDraw;
use talia_prims::ids::attachment_thread_segment;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::Renderer;
use crate::feature::Shared;

pub(crate) const PATH: &str = "/api/talia/page-picture";

/// The widths a shown page is measured at begin and end here.
pub(super) const WIDTHS: (u32, u32) = (240, 1144);
pub(super) const MOST_SCALE: u32 = 2;
/// The tallest part of a page one picture shows. The native app's `html::STRIP` is the same.
pub(crate) const STRIP: u32 = 1600;
/// A page is followed up to here, as the web app follows one.
const MOST_FROM: u32 = 20_000;
/// How many of the server's browsers these pictures may hold: the other stays for agents.
const DRAWING: usize = 1;
/// The body is given out in pieces, so that its place is held until the last is taken.
const PIECE: usize = 64 * 1024;
/// What `html_render` stores at most, and room for what it puts into the page.
const MOST_PAGE: u64 = 26 * 1024 * 1024;
/// Waiting for a browser counts.
const LIMIT: Duration = Duration::from_secs(45);
/// How many calls may draw or wait to; [`super::BROWSERS`] of them draw.
const WAITING: usize = 8;

/// What the caller asked for, with the sizes brought into the limits.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Wanted {
    pub(super) file: String,
    pub(super) width: u32,
    pub(super) scale: u32,
    pub(super) light: bool,
    pub(super) background: Option<String>,
    pub(super) from: u32,
}

/// `None` for anything that does not name a page of that thread.
pub(super) fn wanted(query: &str) -> Option<Wanted> {
    let query: HashMap<_, _> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let value = |name: &str| query.get(name).map(|value| value.as_ref());
    let page = value("page")?;
    let segment = attachment_thread_segment(value("thread")?)?;
    let uuid = page
        .strip_prefix(&segment)?
        .strip_prefix('-')?
        .strip_suffix("-html")?;
    // A thread whose segment begins another's does not reach into it.
    let is_uuid = uuid.len() == 36 && uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-');
    if !is_uuid {
        return None;
    }
    let number = |name: &str| value(name)?.parse::<u32>().ok();
    let background = match value("background") {
        None => None,
        Some(hex) if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Some(hex.to_owned())
        }
        Some(_) => return None,
    };
    let from = match value("from") {
        None => 0,
        Some(_) => number("from")?.min(MOST_FROM),
    };
    Some(Wanted {
        from,
        background,
        file: format!("{page}.html"),
        width: number("width")?.clamp(WIDTHS.0, WIDTHS.1),
        scale: number("scale")?.clamp(1, MOST_SCALE),
        light: match value("appearance")? {
            "light" => true,
            "dark" => false,
            _ => return None,
        },
    })
}

pub(super) enum Unread {
    Gone,
    Large,
}

/// Blocks. The page as it is stored, if it is a plain file within the limit.
pub(super) fn read(path: &Path) -> Result<String, Unread> {
    let about = std::fs::symlink_metadata(path).map_err(|_| Unread::Gone)?;
    if !about.is_file() {
        return Err(Unread::Gone);
    }
    if about.len() > MOST_PAGE {
        return Err(Unread::Large);
    }
    std::fs::read_to_string(path).map_err(|_| Unread::Gone)
}

/// The route's state.
#[derive(Clone)]
pub(crate) struct Pictures {
    services: Shared,
    renderer: Arc<Renderer>,
    admitted: Arc<Semaphore>,
    drawing: Arc<Semaphore>,
}

impl Pictures {
    pub fn new(services: Shared, renderer: Arc<Renderer>) -> Self {
        Self {
            services,
            renderer,
            admitted: Arc::new(Semaphore::new(WAITING)),
            drawing: Arc::new(Semaphore::new(DRAWING)),
        }
    }

    /// 200 with the PNG; 410 when the thread has no such page; 413 when it is too large; 416 when
    /// the page ends above `from`; 503, with the reason in words, when it was not drawn. A client
    /// that leaves drops this, and with it the browser.
    pub async fn serve(self, request: Request) -> Response {
        let services = self.services.get();
        let (parts, _) = request.into_parts();
        let authorized = services
            .auth
            .authenticate_for(&parts, Scope::OrchestrationRead);
        if let Err(refusal) = authorized.await {
            return refusal;
        }
        let Some(wanted) = wanted(parts.uri.query().unwrap_or_default()) else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        let Ok(place) = self.admitted.try_acquire_owned() else {
            return not_drawn("The server is busy drawing other pages.");
        };
        let path = services.state_dir.join("attachments").join(&wanted.file);
        let html = match tokio::task::spawn_blocking(move || read(&path)).await {
            Ok(Ok(html)) => html,
            Ok(Err(Unread::Large)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
            _ => return StatusCode::GONE.into_response(),
        };
        // Looking at a page never starts a download of 130 MB.
        let Some(executable) = services.browser.installer().installed() else {
            return not_drawn(
                "This server has no browser to draw pages with yet. Open a page in the browser panel once, and the server fetches it.",
            );
        };
        let mut html = html;
        if let Some(hex) = &wanted.background {
            // In place: no second copy of a large page.
            html.push_str("<style>:root{--background:#");
            html.push_str(hex);
            html.push_str("!important}</style>");
        }
        let page = PageToDraw {
            html,
            fragment: String::new(),
        };
        let drawn = async {
            let _turn = self.drawing.acquire().await;
            let part = super::Part {
                from: wanted.from,
                most: STRIP,
                whole: true,
            };
            self.renderer
                .picture_at(
                    &executable,
                    page,
                    wanted.width,
                    wanted.scale,
                    wanted.light,
                    part,
                )
                .await
        };
        let (picture, moves) = match tokio::time::timeout(LIMIT, drawn).await {
            Ok(Ok(drawn)) => drawn,
            Ok(Err(why)) => {
                tracing::warn!(%why, "a page's picture was not drawn");
                return not_drawn(&why.to_string());
            }
            Err(_) => return not_drawn("Drawing the page took too long."),
        };
        let height = picture.content_height;
        if wanted.from > 0 && wanted.from >= height {
            return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
        }
        let Some(png) = STANDARD
            .decode(picture.png)
            .ok()
            .and_then(|png| with_height(png, height, moves))
        else {
            return not_drawn("The browser gave no picture of the page.");
        };
        (
            [
                (header::CONTENT_TYPE, "image/png".to_owned()),
                (header::CONTENT_LENGTH, png.len().to_string()),
                (header::CACHE_CONTROL, "private, max-age=3600".to_owned()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
                (
                    HeaderName::from_static("x-talia-content-height"),
                    height.to_string(),
                ),
            ],
            held(png, place),
        )
            .into_response()
    }
}

fn not_drawn(why: &str) -> Response {
    (StatusCode::SERVICE_UNAVAILABLE, why.to_owned()).into_response()
}

/// `png` with the page's height in a chunk of its own, after the header chunk, and, for a page
/// that moves, an empty chunk `taMv` after that one.
fn with_height(mut png: Vec<u8>, height: u32, moves: bool) -> Option<Vec<u8>> {
    // The signature, then `IHDR`: its length, name, 13 bytes and checksum.
    const AFTER_HEADER: usize = 8 + 4 + 4 + 13 + 4;
    if png.get(12..16)? != b"IHDR" || png.len() < AFTER_HEADER {
        return None;
    }
    let chunk = |name: &[u8; 4], data: &[u8]| {
        let mut chunk = u32::try_from(data.len()).ok()?.to_be_bytes().to_vec();
        chunk.extend(name);
        chunk.extend(data);
        let mut crc = flate2::Crc::new();
        crc.update(&chunk[4..]);
        chunk.extend(crc.sum().to_be_bytes());
        Some(chunk)
    };
    let mut added = chunk(b"taHt", &height.to_be_bytes())?;
    if moves {
        added.extend(chunk(b"taMv", &[])?);
    }
    png.splice(AFTER_HEADER..AFTER_HEADER, added);
    Some(png)
}

/// The picture as a body that holds `place` until all of it has been taken, or nobody takes it.
fn held(png: Vec<u8>, place: OwnedSemaphorePermit) -> Body {
    let rest = Bytes::from(png);
    Body::from_stream(futures_util::stream::unfold(
        (rest, place),
        |(mut rest, place)| async move {
            if rest.is_empty() {
                return None;
            }
            let piece = rest.split_to(rest.len().min(PIECE));
            Some((Ok::<_, std::convert::Infallible>(piece), (rest, place)))
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const UUID: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";

    fn query(thread: &str, page: &str, more: &str) -> Option<Wanted> {
        wanted(&format!("thread={thread}&page={page}&{more}"))
    }

    #[test]
    fn a_page_is_named_by_its_thread_and_id_and_nothing_else() {
        let size = "width=728&scale=2&appearance=dark";
        let page = format!("thread-a-{UUID}-html");
        let found = query("thread%3Aa", &page, size).unwrap();
        assert_eq!(found.file, format!("{page}.html"));
        assert_eq!((found.width, found.scale, found.light), (728, 2, false));
        // Of another thread, also one whose name begins the same.
        assert_eq!(query("thread%3Ab", &page, size), None);
        assert_eq!(query("thread", &page, size), None);
        // No path, no other kind of file.
        for page in [
            "../../secrets/x".to_owned(),
            format!("thread-a-../{UUID}-html"),
            format!("thread-a-{UUID}"),
            format!("thread-a-{UUID}-png"),
            format!("thread-a-{}-html", "x".repeat(36)),
        ] {
            assert_eq!(query("thread%3Aa", &page, size), None, "{page}");
        }
    }

    #[test]
    fn sizes_are_brought_into_the_limits() {
        let page = format!("t-{UUID}-html");
        let sized = |more: &str| query("t", &page, more).map(|w| (w.width, w.scale));
        assert_eq!(
            sized("width=99999&scale=9&appearance=light"),
            Some((1144, 2))
        );
        assert_eq!(sized("width=1&scale=0&appearance=light"), Some((240, 1)));
        assert_eq!(sized("width=x&scale=1&appearance=light"), None);
        assert_eq!(sized("width=500&scale=1&appearance=sepia"), None);
        // Nothing but a colour gets into the page.
        let coloured = "width=500&scale=1&appearance=dark&background=";
        assert!(sized(&format!("{coloured}151515")).is_some());
        for other in ["red", "15151", "151515%7D", "%3Cs%3E12"] {
            assert_eq!(sized(&format!("{coloured}{other}")), None, "{other}");
        }
    }

    #[test]
    fn a_strip_is_named_by_where_it_begins() {
        let page = format!("t-{UUID}-html");
        let from = |more: &str| {
            let size = "width=500&scale=1&appearance=dark";
            query("t", &page, &format!("{size}{more}")).map(|w| w.from)
        };
        assert_eq!(from(""), Some(0));
        assert_eq!(from("&from=1600"), Some(1600));
        assert_eq!(from("&from=999999"), Some(MOST_FROM));
        assert_eq!(from("&from=-1"), None);
    }

    #[test]
    fn the_height_stands_in_the_picture() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([0; 13 + 4]);
        png.extend(b"rest");
        let marked = with_height(png.clone(), 6000, false).unwrap();
        assert_eq!(&marked[..33], &png[..33]);
        assert_eq!(&marked[37..45], b"taHt\0\0\x17\x70");
        assert!(marked.ends_with(b"rest"));
        let moving = with_height(png.clone(), 6000, true).unwrap();
        assert_eq!(&moving[53..57], b"taMv");
        assert_eq!(with_height(b"not a picture".to_vec(), 1, false), None);
    }

    #[test]
    fn a_page_over_the_limit_or_no_plain_file_is_not_read() {
        let folder = tempfile::tempdir().unwrap();
        let large = folder.path().join("large.html");
        let file = std::fs::File::create(&large).unwrap();
        file.set_len(MOST_PAGE + 1).unwrap();
        assert!(matches!(read(&large), Err(Unread::Large)));
        let link = folder.path().join("link.html");
        std::os::unix::fs::symlink(&large, &link).unwrap();
        assert!(matches!(read(&link), Err(Unread::Gone)));
        assert!(matches!(read(folder.path()), Err(Unread::Gone)));
    }
}
