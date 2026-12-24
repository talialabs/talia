//! A page an agent showed with `html_render`: what the thread says about it, how tall it stands,
//! and where its picture is asked for.
//!
//! The app has no web view and runs nothing of such a page. talia's server draws it in a browser
//! of its own (`GET /api/talia/page-picture`, talia's own route) and the app shows the picture.

use serde_json::Value;

const MIN_HEIGHT: f64 = 80.0;
const MAX_HEIGHT: f64 = 2000.0;
const MAX_TITLE: usize = 200;
/// The widths the server draws.
pub const WIDTHS: (u32, u32) = (240, 1144);
/// How tall one picture of a page is at most, in CSS pixels; a longer page comes in several. The
/// server's `STRIP`.
pub const STRIP: u32 = 1600;
/// Strips are asked for up to here, as the web app follows a page's height
/// (`HTML_RENDER_MAX_FIT_HEIGHT`).
pub const MOST: u32 = 20_000;

/// What the thread holds of a shown page (`HtmlRenderReference`), and the thread it is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub attachment: String,
    pub title: String,
    pub height: u32,
    /// Measured by the server, by width, narrowest first.
    pub heights: Vec<(u32, u32)>,
    /// The thread the item is of; a fork shows its source's.
    pub thread: String,
}

/// Whether a tool's name is this server's `tool`, in any provider's spelling.
pub(crate) fn is_tool(name: &str, tool: &str) -> bool {
    let name = name.trim();
    let name = name
        .strip_suffix(" completed")
        .or_else(|| name.strip_suffix(" complete"))
        .unwrap_or(name)
        .trim();
    let Some(before) = name.strip_suffix(tool) else {
        // Code mode names the call by what ran it.
        return name == "execute";
    };
    let before: String = before
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_lowercase();
    ["", "t3code", "mcpt3code", "t3codedirect", "mcpt3codedirect"].contains(&before.as_str())
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped first"
)]
fn pixels(height: f64, most: f64) -> u32 {
    height.round().clamp(MIN_HEIGHT, most) as u32
}

/// Whether a finished tool call saved a widget for a phone's home screen
/// (`homeWidgetIdFromToolItem`), which only a phone can place.
#[must_use]
pub fn saved_home_widget(name: &str, output: &Value, status: &str) -> bool {
    let id = (output["widget"].as_object()).map_or(&output["homeWidgetId"], |widget| &widget["id"]);
    status == "completed"
        && is_tool(name, "t3_widget_set")
        && output["isError"] != true
        && (id.as_str()).is_some_and(|id| !id.trim().is_empty() && id.len() <= 256)
}

/// The page a finished tool call shows, if it shows one (`htmlRenderFromToolItem`).
#[must_use]
pub fn of(name: &str, output: &Value, status: &str, thread: &str) -> Option<Page> {
    if status != "completed" || !is_tool(name, "html_render") || output["isError"] == true {
        return None;
    }
    let said = &output["htmlRender"];
    let attachment = said["attachmentId"].as_str()?;
    if attachment.is_empty() || attachment.len() > 256 {
        return None;
    }
    let title: String = said["title"]
        .as_str()?
        .trim()
        .chars()
        .take(MAX_TITLE)
        .collect();
    let height = said["height"].as_f64()?;
    let measured = said["heights"].as_array();
    let mut heights: Vec<(u32, u32)> = measured
        .into_iter()
        .flatten()
        .filter_map(|one| {
            let width = u32::try_from(one[0].as_u64()?).ok()?;
            Some((width, pixels(one[1].as_f64()?, MAX_HEIGHT)))
        })
        .collect();
    heights.sort_unstable();
    Some(Page {
        attachment: attachment.to_owned(),
        title: if title.is_empty() {
            "HTML".to_owned()
        } else {
            title
        },
        height: pixels(height, MAX_HEIGHT),
        heights,
        thread: thread.to_owned(),
    })
}

/// The room kept for a page before its picture is there (`htmlRenderFrameHeight`).
#[must_use]
pub fn frame_height(page: &Page, width: u32) -> u32 {
    let measured = |width: u32| {
        // The taller of the two measurements around it: a breakpoint can give either.
        let above = page.heights.iter().position(|(at, _)| *at >= width);
        let Some(above) = above else {
            return page.heights.last().map(|(_, height)| *height);
        };
        let low = if page.heights[above].0 == width {
            above
        } else {
            above.saturating_sub(1)
        };
        Some(page.heights[low].1.max(page.heights[above].1))
    };
    let (Some(column), Some(here)) = (measured(728), measured(width)) else {
        return page.height;
    };
    // An agent that asked for less than the page takes keeps it that low.
    let cap = if column > page.height {
        page.height
    } else {
        pixels(MAX_HEIGHT, MAX_HEIGHT)
    };
    here.min(cap)
}

/// How many pictures a page of `height` is drawn in.
#[must_use]
pub fn strips(height: u32) -> u32 {
    height.min(MOST).div_ceil(STRIP).max(1)
}

/// The whole page's height in CSS pixels, which the server writes into each picture of it (a
/// `taHt` chunk right after the PNG's header).
#[must_use]
pub fn page_height(picture: &[u8]) -> Option<u32> {
    if !picture.starts_with(b"\x89PNG") || picture.get(37..41)? != b"taHt" {
        return None;
    }
    let height = picture.get(41..45)?.try_into().ok()?;
    Some(u32::from_be_bytes(height))
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Where the picture of `page` is, `width` points wide on a window of `scale`: its `strip`th one,
/// counted from nought.
#[must_use]
pub fn picture_path(
    page: &Page,
    width: u32,
    scale: u32,
    dark: bool,
    background: u32,
    strip: u32,
) -> String {
    format!(
        "/api/talia/page-picture?thread={}&page={}&width={}&scale={}&appearance={}&background={:06x}&from={}",
        encode(&page.thread),
        encode(&page.attachment),
        width.clamp(WIDTHS.0, WIDTHS.1),
        scale.clamp(1, 2),
        if dark { "dark" } else { "light" },
        background & 0x00ff_ffff,
        strip.saturating_mul(STRIP),
    )
}

/// Whether the server saw the page move when it drew the picture (a `taMv` chunk after `taHt`),
/// so that it is run without being pointed at.
#[must_use]
pub fn moves(picture: &[u8]) -> bool {
    page_height(picture).is_some() && picture.get(53..57) == Some(b"taMv")
}

/// The tallest page the server runs, in CSS pixels. A taller one stays a picture.
pub const LIVE_HEIGHT: u32 = 4000;

/// The path of the socket that runs `page`, `width` by `height` points on a window of `scale`.
#[must_use]
pub fn live_path(
    page: &Page,
    (width, height): (u32, u32),
    scale: u32,
    dark: bool,
    background: u32,
) -> String {
    format!(
        "/api/talia/page-live?thread={}&page={}&width={}&height={}&scale={}&appearance={}&background={:06x}",
        encode(&page.thread),
        encode(&page.attachment),
        width.clamp(WIDTHS.0, WIDTHS.1),
        height.clamp(1, LIVE_HEIGHT),
        scale.clamp(1, 2),
        if dark { "dark" } else { "light" },
        background & 0x00ff_ffff,
    )
}

/// What a run page's socket says besides what a tab of the preview browser says.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    /// A person pressed a link to the web, with one of the keys held or not.
    Link { url: String, held: bool },
    /// Nothing in the page took a scroll of this much, down for positive numbers.
    Chain(f64),
    /// The CSS cursor under the pointer.
    Cursor(String),
}

#[must_use]
pub fn told(message: &Value) -> Option<Told> {
    Some(match message["type"].as_str()? {
        "link" => {
            let url = message["url"].as_str()?;
            // The web app's own check (`readHtmlRenderLinkRequest`).
            let web = |scheme: &str| {
                url.get(..scheme.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
            };
            if !web("http://") && !web("https://") {
                return None;
            }
            Told::Link {
                url: url.to_owned(),
                held: message["held"] == true,
            }
        }
        "chain" => Told::Chain(message["dy"].as_f64().filter(|by| by.is_finite())?),
        "cursor" => Told::Cursor(message["cursor"].as_str()?.to_owned()),
        _ => return None,
    })
}

/// Why there is no picture, told from what the fetch said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The server has no route for pictures: it is older, or not talia's.
    NoSuchRoute,
    /// The server has the route and not the page.
    Gone,
    /// The page ends above the strip asked for: it came back shorter than it was.
    Ended,
    /// The server says why it did not draw it. It can be asked again.
    Said(String),
    /// Not drawn, or not reached: it can be asked again.
    Failed,
}

#[must_use]
pub fn why(refusal: &str) -> Why {
    // Only the status counts: an address or a port can hold the same digits.
    let Some(answer) = refusal.strip_prefix("The server answered with ") else {
        return Why::Failed;
    };
    match answer.get(..3) {
        Some("404") => Why::NoSuchRoute,
        Some("410") => Why::Gone,
        Some("416") => Why::Ended,
        Some("503") => match answer.split_once(": ") {
            Some((_, words)) => Why::Said(words.trim().to_owned()),
            None => Why::Failed,
        },
        _ => Why::Failed,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn output(heights: Value) -> Value {
        json!({"htmlRender": {"attachmentId": "a-html", "title": " Sales ", "height": 400,
            "heights": heights}})
    }

    #[test]
    fn a_finished_render_of_any_providers_spelling_is_a_page() {
        let said = output(Value::Null);
        for name in [
            "html_render",
            "mcp__t3-code__html_render",
            "t3-code.html_render",
            "t3code_html_render",
            "mcp__t3_code__html_render completed",
            "execute",
        ] {
            let page = of(name, &said, "completed", "t").expect(name);
            assert_eq!((page.title.as_str(), page.height), ("Sales", 400));
        }
        assert_eq!(of("mcp__other__html_render", &said, "completed", "t"), None);
        assert_eq!(of("html_preview", &said, "completed", "t"), None);
        assert_eq!(of("html_render", &said, "running", "t"), None);
        let mut failed = said.clone();
        failed["isError"] = true.into();
        assert_eq!(of("html_render", &failed, "completed", "t"), None);
        assert_eq!(of("html_render", &json!({}), "completed", "t"), None);
    }

    #[test]
    fn the_room_follows_the_measured_heights_as_the_web_app_does() {
        let page = |height: u64, heights: Value| {
            let mut said = output(heights);
            said["htmlRender"]["height"] = height.into();
            of("html_render", &said, "completed", "t").unwrap()
        };
        assert_eq!(frame_height(&page(400, Value::Null), 500), 400);
        let measured = page(900, json!([[320, 700], [728, 500], [1144, 450]]));
        assert_eq!(frame_height(&measured, 320), 700);
        assert_eq!(frame_height(&measured, 500), 700);
        assert_eq!(frame_height(&measured, 900), 500);
        assert_eq!(frame_height(&measured, 2000), 450);
        // Lower than the page was asked for: it stays that low.
        assert_eq!(frame_height(&page(300, json!([[728, 500]])), 728), 300);
    }

    #[test]
    fn the_picture_is_asked_for_by_name_within_the_limits() {
        let page = of(
            "html_render",
            &output(Value::Null),
            "completed",
            "thread:a/b",
        )
        .unwrap();
        assert_eq!(
            picture_path(&page, 4000, 3, true, 0x15_1515, 2),
            "/api/talia/page-picture?thread=thread%3Aa%2Fb&page=a-html&width=1144&scale=2&appearance=dark&background=151515&from=3200"
        );
        assert_eq!(
            why("The server answered with 404 Not Found."),
            Why::NoSuchRoute
        );
        assert_eq!(why("The server answered with 410 Gone."), Why::Gone);
        assert_eq!(
            why("The server answered with 416 Range Not Satisfiable."),
            Why::Ended
        );
        assert_eq!(why("The server did not answer in time."), Why::Failed);
        assert_eq!(
            why("http://127.0.0.1:4104 cannot be reached: refused"),
            Why::Failed
        );
        assert_eq!(
            why("The server answered with 503 Service Unavailable: It is busy."),
            Why::Said("It is busy.".to_owned())
        );
        assert_eq!(
            why("The server answered with 503 Service Unavailable."),
            Why::Failed
        );
    }

    #[test]
    fn a_run_page_is_named_and_tells_only_what_it_may() {
        let page = of("html_render", &output(Value::Null), "completed", "t").unwrap();
        assert_eq!(
            live_path(&page, (9000, 9000), 3, false, 0xff_ffff),
            "/api/talia/page-live?thread=t&page=a-html&width=1144&height=4000&scale=2&appearance=light&background=ffffff"
        );
        let link = |url: &str| told(&json!({"type": "link", "url": url}));
        assert!(link("HTTPS://example.org").is_some());
        for url in [
            "javascript:alert(1)",
            "file:///etc/passwd",
            "//example.org",
            "",
        ] {
            assert_eq!(link(url), None, "{url}");
        }
        assert_eq!(
            told(&json!({"type": "chain", "dy": -3})),
            Some(Told::Chain(-3.0))
        );
        assert_eq!(told(&json!({"type": "viewport"})), None);
    }

    #[test]
    fn a_long_page_is_drawn_in_strips_up_to_a_limit() {
        assert_eq!([strips(0), strips(1600), strips(1601)], [1, 1, 2]);
        assert_eq!(strips(1_000_000), 13);
        let mut picture = b"\x89PNG\r\n\x1a\n".to_vec();
        picture.resize(37, 0);
        picture.extend_from_slice(b"taHt");
        picture.extend_from_slice(&5000u32.to_be_bytes());
        assert_eq!(page_height(&picture), Some(5000));
        assert_eq!(page_height(&picture[..44]), None);
    }

    #[test]
    fn a_saved_widget_is_known_as_the_web_app_knows_it() {
        let said: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/home_widget.json"))
                .unwrap();
        for one in said.as_array().unwrap() {
            let name = one["toolName"].as_str().unwrap();
            assert_eq!(
                saved_home_widget(name, &one["output"], "completed"),
                one["widget"] == true,
                "{one}"
            );
        }
    }
}
