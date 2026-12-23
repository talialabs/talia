//! `GET /api/talia/page-picture`: talia's own, upstream has no such route. A client that cannot
//! draw HTML itself (the native app) asks for the picture of a page an agent showed with
//! `html_render`, and gets a PNG from the same throwaway browser that draws `html_preview`.
//!
//! The caller names a page the server already holds, by its thread and its id, and never gives
//! HTML, a path or an address. It needs `orchestration:read`, as reading the thread does.
//!
//! `?thread=..&page=..&width=..&scale=1|2&appearance=light|dark[&background=rrggbb]`
//!
//! `background` is the colour the viewer shows the page on, as the web app hands its own to
//! the frame.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse as _, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_kernel::PageToDraw;
use talia_prims::ids::attachment_thread_segment;
use tokio::sync::Semaphore;

use super::Renderer;
use crate::feature::Shared;

pub(crate) const PATH: &str = "/api/talia/page-picture";

/// The widths a shown page is measured at begin and end here.
const WIDTHS: (u32, u32) = (240, 1144);
const MOST_SCALE: u32 = 2;
/// What `html_render` stores at most, and room for what it puts into the page.
const MOST_PAGE: u64 = 26 * 1024 * 1024;
/// Waiting for a browser counts.
const LIMIT: Duration = Duration::from_secs(45);
/// How many calls may draw or wait to; [`super::BROWSERS`] of them draw.
const WAITING: usize = 8;

/// What the caller asked for, with the sizes brought into the limits.
#[derive(Debug, PartialEq, Eq)]
struct Wanted {
    file: String,
    width: u32,
    scale: u32,
    light: bool,
    background: Option<String>,
}

/// `None` for anything that does not name a page of that thread.
fn wanted(query: &str) -> Option<Wanted> {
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
    Some(Wanted {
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

enum Unread {
    Gone,
    Large,
}

/// Blocks. The page as it is stored, if it is a plain file within the limit.
fn read(path: &Path) -> Result<String, Unread> {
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
}

impl Pictures {
    pub fn new(services: Shared, renderer: Arc<Renderer>) -> Self {
        Self {
            services,
            renderer,
            admitted: Arc::new(Semaphore::new(WAITING)),
        }
    }

    /// 200 with the PNG; 410 when the thread has no such page; 413 when it is too large; 503
    /// when it was not drawn. A client that leaves drops this, and with it the browser.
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
        let Ok(_place) = self.admitted.try_acquire() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        let path = services.state_dir.join("attachments").join(&wanted.file);
        let html = match tokio::task::spawn_blocking(move || read(&path)).await {
            Ok(Ok(html)) => html,
            Ok(Err(Unread::Large)) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
            _ => return StatusCode::GONE.into_response(),
        };
        let page = PageToDraw {
            html: match &wanted.background {
                Some(hex) => {
                    format!("{html}<style>:root{{--background:#{hex}!important}}</style>")
                }
                None => html,
            },
            fragment: String::new(),
        };
        let drawn = self
            .renderer
            .picture_at(page, wanted.width, wanted.scale, wanted.light);
        let picture = match tokio::time::timeout(LIMIT, drawn).await {
            Ok(Ok(picture)) => picture,
            Ok(Err(why)) => {
                tracing::warn!(%why, "a page's picture was not drawn");
                return (StatusCode::SERVICE_UNAVAILABLE, why.to_string()).into_response();
            }
            Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        };
        let Ok(png) = STANDARD.decode(picture.png) else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        (
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "private, max-age=3600"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            png,
        )
            .into_response()
    }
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
