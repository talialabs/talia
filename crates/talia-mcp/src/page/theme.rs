//! The colours a page is drawn with (`htmlRenderTheme`,
//! `htmlRenderThemeFragment`, `HtmlRender.preview`), handed to its bootstrap
//! behind the page's address. Upstream's own values are in
//! `data/render_themes.json`.

use std::sync::LazyLock;

use serde_json::Value;

static DATA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/render_themes.json")).unwrap_or_default()
});

fn number(value: &Value) -> Option<u32> {
    value.as_u64().and_then(|number| u32::try_from(number).ok())
}

/// The widths a shown page is measured at.
pub(crate) fn measure_widths() -> Vec<u32> {
    let widths = DATA["widths"].as_array();
    widths.into_iter().flatten().filter_map(number).collect()
}

/// The width of a reply, which a picture has unless it is asked otherwise.
pub(crate) fn column_width() -> u32 {
    number(&DATA["columnWidth"]).unwrap_or_default()
}

/// Behind the page's address: the colours of a light or dark page, with the
/// viewer's own (a `HtmlPreviewTheme`) where their mode is the one drawn.
pub(crate) fn fragment(light: bool, viewer: Option<&Value>) -> String {
    let appearance = if light { "light" } else { "dark" };
    let mut theme = DATA[appearance].clone();
    if let Some(viewer) = viewer.filter(|viewer| viewer["appearance"] == appearance)
        && let Some(variables) = theme["variables"].as_object_mut()
    {
        for (name, value) in variables {
            if name != "--radius"
                && !name.starts_with("--font-")
                && let Some(color) = viewer["colors"][name.as_str()].as_str()
            {
                *value = color.into();
            }
        }
    }
    let theme = talia_json::stringify(&theme);
    let theme = talia_prims::js::encode_uri_component(&theme).unwrap_or_default();
    format!("#t3-theme={theme}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fragment_is_upstreams_to_the_byte() {
        let recorded: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/fixtures/render_fragments.json"))
                .unwrap();
        assert_eq!(recorded.len(), 5);
        for case in recorded {
            let light = case["appearance"] == "light";
            let viewer = Some(&case["viewer"]).filter(|viewer| !viewer.is_null());
            assert_eq!(fragment(light, viewer), case["fragment"], "{case}");
        }
        assert_eq!(measure_widths().len(), 9);
        assert_eq!(column_width(), 728);
    }
}
