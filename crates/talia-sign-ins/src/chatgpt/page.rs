//! What the browser shows after a ChatGPT sign-in, and where it goes from there.

use url::Url;

use super::callback::Page;

const TEMPLATE: &str = include_str!("callback.html");
/// Where the app is served for all servers: upstream's (`DEFAULT_HOSTED_APP_URL`),
/// and the page of Talia Connect.
const HOSTED: [&str; 2] = ["https://app.t3.codes", "https://app.talialabs.dev"];

/// `providerAuthReturnUrl`: `value` if it is a page of the app from which a
/// person can have started, without what does not belong there.
pub fn return_url(value: &str) -> Option<String> {
    let mut url = Url::parse(value).ok()?;
    let host = url.host_str().unwrap_or_default();
    let is_desktop = matches!(url.scheme(), "t3code" | "t3code-dev") && host == "app";
    let is_web = matches!(url.scheme(), "http" | "https")
        && (matches!(host, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]")
            || HOSTED.contains(&url.origin().ascii_serialization().as_str()));
    let path = url.path();
    let is_welcome = path == "/welcome";
    let is_settings = path == "/settings" || path.starts_with("/settings/");
    if !url.username().is_empty()
        || url.password().is_some()
        || !(is_desktop || is_web)
        || !(is_welcome || is_settings)
    {
        return None;
    }
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| {
            is_settings
                && [
                    "machine",
                    "project",
                    "checkout",
                    "environmentId",
                    "instanceId",
                ]
                .contains(&key.as_ref())
        })
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    if kept.len() < url.query_pairs().count() {
        url.set_query(None);
        if !kept.is_empty() {
            url.query_pairs_mut().extend_pairs(kept);
        }
    }
    let is_agents = |hash: &str| {
        let name = hash.strip_prefix("agents:").unwrap_or_default();
        let is_word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
        !name.is_empty() && name.chars().all(is_word)
    };
    if !(is_welcome && url.fragment().is_some_and(is_agents)) {
        url.set_fragment(None);
    }
    Some(url.into())
}

fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The page after a sign-in. `back` comes from [`return_url`].
pub fn page(is_done: bool, back: Option<&str>, nonce: String) -> Page {
    let (title, description) = match (is_done, back) {
        (true, Some(_)) => ("You're signed in", "Going back to where you started."),
        (true, None) => ("You're signed in", "You can close this tab."),
        (false, _) => (
            "Sign-in couldn't finish",
            "Go back and try signing in again.",
        ),
    };
    let link = back.map(escaped);
    let refresh = link.as_ref().filter(|_| is_done);
    let refresh =
        refresh.map(|link| format!(r#"<meta http-equiv="refresh" content="1;url={link}">"#));
    let link = link.map(|link| format!(r#"<a href="{link}">Go back</a>"#));
    // In the order of the template: what is put in is not looked at again.
    let mut html = String::new();
    let mut rest = TEMPLATE;
    for (place, value) in [
        ("__title__", escaped(title)),
        ("__refresh__", refresh.unwrap_or_default()),
        ("__heading__", escaped(title)),
        ("__description__", escaped(description)),
        ("__link__", link.unwrap_or_default()),
        ("__nonce__", escaped(&nonce)),
    ] {
        if let Some((before, after)) = rest.split_once(place) {
            html.push_str(before);
            html.push_str(&value);
            rest = after;
        }
    }
    html.push_str(rest);
    Page { html, nonce }
}
