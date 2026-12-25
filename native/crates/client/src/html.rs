//! A page an agent showed with `html_render`: what the thread says about it and how tall it stands.

use serde_json::Value;

const MIN_HEIGHT: f64 = 80.0;
const MAX_HEIGHT: f64 = 2000.0;
const MAX_TITLE: usize = 200;
/// The widths the server draws.
pub const WIDTHS: (u32, u32) = (240, 1144);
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
fn is_tool(name: &str, tool: &str) -> bool {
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
