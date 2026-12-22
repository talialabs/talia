//! Google's sign-in link and what comes back from it: `antigravityAuthSupport.ts`
//! and `antigravityCallback.ts`.

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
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
        static LOOPBACK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^http://127\.0\.0\.1:[1-9][0-9]{0,4}/$").expect("the pattern is valid")
        });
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
        static CODE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^[0-9A-Za-z_./~-]{1,2048}$").expect("the pattern is valid")
        });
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

/// Visits `callback` in the browser's place: whether the agent took it. Speaks
/// to this machine only, through no proxy, and writes nothing down.
pub async fn forward(callback: &Url) -> bool {
    let Some(port) = callback.port_or_known_default() else {
        return false;
    };
    let answer = async {
        let mut agent = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let query = callback.query().map(|query| format!("?{query}"));
        let request = format!(
            "GET {}{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n",
            callback.path(),
            query.unwrap_or_default()
        );
        agent.write_all(request.as_bytes()).await?;
        let mut head = [0; 12];
        agent.read_exact(&mut head).await?;
        // To its end, so that the agent is not cut off while it answers.
        tokio::io::copy(&mut agent, &mut tokio::io::sink()).await?;
        Ok::<_, std::io::Error>(head)
    };
    // "HTTP/1.1 200"
    answer
        .await
        .is_ok_and(|head| head.starts_with(b"HTTP/1.") && head[8] == b' ' && head[9] == b'2')
}
