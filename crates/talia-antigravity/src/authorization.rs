//! Google's sign-in link and what may come back from it (`antigravityAuthSupport.ts`,
//! `antigravityCallback.ts`).

use talia_acp::regex;
use talia_prims::js;
use url::Url;

const MAX_URL: usize = 16_384;
/// Where `agy acp --login` sends Google. The page there shows a code to paste.
const CODE_PAGE: &str = "https://antigravity.google/oauth-callback";

/// Where Google sends the browser at the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Redirect {
    /// To the agent, which listens on the server's machine.
    Loopback,
    /// To a page that shows a code.
    Code,
}

/// A sign-in that waits for the person.
#[derive(Clone, PartialEq, Eq)]
pub struct Authorization {
    pub url: String,
    pub redirect_uri: String,
    pub state: String,
}

fn is_too_long(text: &str) -> bool {
    text.encode_utf16().count() > MAX_URL
}

fn has_space(text: &str) -> bool {
    text.chars().any(js::is_js_whitespace)
}

fn all(url: &Url, name: &str) -> Vec<String> {
    let named = url.query_pairs().filter(|(key, _)| key == name);
    named.map(|(_, value)| value.into_owned()).collect()
}

fn is_plain(url: &Url) -> bool {
    url.username().is_empty() && url.password().is_none_or(str::is_empty)
}

fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

fn one(list: Vec<String>) -> Option<String> {
    <[String; 1]>::try_from(list).ok().map(|[one]| one)
}

impl Authorization {
    /// `None` for everything but a link to Google's own sign-in that comes back
    /// where `redirect` says.
    pub fn parse(text: &str, redirect: Redirect) -> Option<Self> {
        regex!(LOOPBACK, r"^http://127\.0\.0\.1:[1-9][0-9]{0,4}/$");
        if is_too_long(text) || has_space(text) {
            return None;
        }
        let url = Url::parse(text).ok()?;
        let path = match redirect {
            Redirect::Loopback => "/o/oauth2/v2/auth",
            Redirect::Code => "/o/oauth2/auth",
        };
        let ours = origin(&url) == "https://accounts.google.com"
            && url.path() == path
            && is_plain(&url)
            && url.fragment().is_none_or(str::is_empty);
        if !ours || one(all(&url, "response_type"))? != "code" {
            return None;
        }
        let state = one(all(&url, "state"))?;
        let redirect_uri = one(all(&url, "redirect_uri"))?;
        if state.is_empty() || state.encode_utf16().count() > 512 || has_space(&state) {
            return None;
        }
        let expected = match redirect {
            Redirect::Code => redirect_uri == CODE_PAGE,
            Redirect::Loopback => {
                LOOPBACK.is_match(&redirect_uri)
                    && Url::parse(&redirect_uri).is_ok_and(|back| back.port() >= Some(1024))
            }
        };
        expected.then(|| Self {
            url: text.to_owned(),
            redirect_uri,
            state,
        })
    }

    /// What `agy acp --login` may read as the answer: the code its page shows,
    /// or that page's address if it belongs to this sign-in. Never a second line.
    pub fn code(&self, response: &str) -> Option<String> {
        regex!(CODE, r"^[0-9A-Za-z_./~-]{1,2048}$");
        let response = js::trim(response);
        if CODE.is_match(response) {
            return Some(response.to_owned());
        }
        if is_too_long(response) || has_space(response) {
            return None;
        }
        let url = Url::parse(response).ok()?;
        let ours = format!("{}{}", origin(&url), url.path()) == self.redirect_uri
            && is_plain(&url)
            && one(all(&url, "state"))? == self.state
            && !one(all(&url, "code"))?.is_empty();
        ours.then(|| response.to_owned())
    }

    /// The address Google sent the browser to, if it answers this sign-in.
    pub fn callback(&self, text: &str) -> Result<Url, &'static str> {
        const OTHER: &str = "This redirect URL does not belong to the current sign-in.";
        if is_too_long(text) {
            return Err("The sign-in response URL is too long.");
        }
        let url = Url::parse(text)
            .map_err(|_| "Paste the complete redirect URL from the Google sign-in page.")?;
        let expected = Url::parse(&self.redirect_uri).map_err(|_| OTHER)?;
        let ours = url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && origin(&url) == origin(&expected)
            && url.path() == expected.path()
            && is_plain(&url)
            && url.fragment().is_none_or(str::is_empty);
        if !ours || one(all(&url, "state")).as_ref() != Some(&self.state) {
            return Err(OTHER);
        }
        let given = |name: &str| {
            let list = all(&url, name);
            (list.len(), list.first().is_some_and(|it| !it.is_empty()))
        };
        if !matches!(
            (given("code"), given("error")),
            ((1, true), (0, _)) | ((0, _), (1, true))
        ) {
            return Err("The redirect URL must contain one Google sign-in response.");
        }
        let issuers = all(&url, "iss");
        if !issuers.is_empty() && issuers != ["https://accounts.google.com"] {
            return Err("The redirect URL is not a Google sign-in response.");
        }
        Ok(url)
    }
}
