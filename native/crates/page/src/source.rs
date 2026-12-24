//! The page's text as the server wrapped it, made to fit the app.

use peniko::Color;

/// The colours, sizes and fonts pages are drawn with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub dark: bool,
    /// Declarations for `:root`, as `--background:#0a0a0a;--foreground:#f5f5f5`.
    pub variables: String,
}

/// In front of every shown page: `crates/talia-mcp`.
const THEME: &str = "<style id=\"t3-theme\">";

/// The page's text with the app's look in the place of the web app's, and without the script the
/// server puts in front: that one talks to a browser's frame.
///
/// The look stands behind the server's defaults and before the page's own styles, so a page may
/// still decide otherwise.
pub(crate) fn fitted(html: &str, look: &Look) -> String {
    let Some(theme) = html.find(THEME) else {
        return html.to_owned();
    };
    let scheme = if look.dark { "dark" } else { "light" };
    let style = format!(
        "<style>:root{{color-scheme:{scheme};{}}}noscript{{display:none}}</style>",
        look.variables
    );
    let Some(theme_end) = html[theme..].find("</style>").map(|at| theme + at + 8) else {
        return html.to_owned();
    };
    let script = html[theme_end..].find("<script").map(|at| theme_end + at);
    let bootstrap = script.and_then(|start| {
        let end = start + html[start..].find("</script>")?;
        html[start..end]
            .contains("t3-theme")
            .then_some((start, end + 9))
    });
    let (before, after) = bootstrap.unwrap_or((theme_end, theme_end));
    format!("{}{style}{}", &html[..before], &html[after..])
}

/// What a browser has behind a page that did not come from the server's tools, such as a file
/// somebody saved. The app's own colour is behind the others.
pub(crate) fn backdrop(html: &str, look: &Look) -> Option<Color> {
    let may_be_dark = look.dark && html.contains("color-scheme");
    let color = if may_be_dark {
        Color::from_rgb8(18, 18, 18)
    } else {
        Color::WHITE
    };
    (!html.contains(THEME)).then_some(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_takes_the_place_of_the_servers_script() {
        let page = "<html><head><style id=\"t3-theme\">:root{--a:1}</style><style>html{}</style>\
                    <script>x=\"t3-theme\"</script><script>own()</script></head>";
        let look = Look {
            dark: true,
            variables: "--a:2".to_owned(),
        };
        assert_eq!(
            fitted(page, &look),
            "<html><head><style id=\"t3-theme\">:root{--a:1}</style><style>html{}</style>\
             <style>:root{color-scheme:dark;--a:2}noscript{display:none}</style>\
             <script>own()</script></head>"
        );
    }

    #[test]
    fn a_page_without_the_servers_script_keeps_its_own() {
        let page = "<style id=\"t3-theme\"></style><script>own()</script>";
        let shown = fitted(page, &Look::default());
        assert!(shown.ends_with("</style><script>own()</script>"), "{shown}");
        assert_eq!(fitted("<p>plain</p>", &Look::default()), "<p>plain</p>");
    }
}
