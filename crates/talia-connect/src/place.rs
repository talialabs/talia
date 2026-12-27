//! Which account service this talia belongs to. Upstream: `cloud/publicConfig.ts`.
//! None of it is secret.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use url::{Host, Url};

pub(crate) const SERVICE: &str = "TALIA_CONNECT_URL";
pub(crate) const PAGE: &str = "TALIA_CONNECT_PAGE_URL";
pub(crate) const SIGN_IN: &str = "TALIA_CONNECT_CLERK_KEY";
pub(crate) const CLIENT: &str = "TALIA_CONNECT_CLI_CLIENT_ID";

/// Talia's own service, used when none of the variables is set. The page
/// (`connect/page/README.md`) is built with the same values.
const BUILT_IN: [(&str, &str); 4] = [
    (SERVICE, "https://relay.talialabs.dev"),
    (PAGE, "https://app.talialabs.dev"),
    (
        SIGN_IN,
        "pk_test_Y29oZXJlbnQtaW5zZWN0LTMxNDQuY2xlcmsuYWNjb3VudHMuZGV2JA",
    ),
    (CLIENT, "aSdimmnruTIIkiJ6"),
];

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum NoPlace {
    #[error("{0} is not set. Another account service needs all four TALIA_CONNECT_ variables.")]
    Missing(&'static str),
    #[error("{0} has to be an address such as https://example.org, without a path.")]
    Address(&'static str),
    #[error("{SIGN_IN} is not a publishable key of Clerk.")]
    Key,
}

/// The account service, the page for signing in, and the sign-in behind it.
/// All addresses are origins without a slash at their end.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub service: String,
    pub page: String,
    /// Clerk's address for this service.
    pub sign_in: String,
    /// What `talia` is called there.
    pub client: String,
}

impl Place {
    /// Talia's own, or all of it from the environment: a sign-in at one service
    /// is never used at another.
    ///
    /// # Errors
    /// When only some of the variables are set, or an address is not one.
    pub fn read(variable: impl Fn(&str) -> Option<String>) -> Result<Self, NoPlace> {
        let given = |name: &str| {
            variable(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let is_own = BUILT_IN.iter().all(|(name, _)| given(name).is_none());
        let value = |name: &'static str| {
            let built_in = BUILT_IN.iter().find(|(known, _)| is_own && *known == name);
            built_in
                .map(|(_, value)| (*value).to_owned())
                .or_else(|| given(name))
                .ok_or(NoPlace::Missing(name))
        };
        let at = |name| origin(&value(name)?).ok_or(NoPlace::Address(name));
        Ok(Self {
            service: at(SERVICE)?,
            page: at(PAGE)?,
            sign_in: sign_in(&value(SIGN_IN)?).ok_or(NoPlace::Key)?,
            client: value(CLIENT)?,
        })
    }
}

/// `normalizeSecureRelayUrl`: `text` as an origin, from somebody else than the
/// person at this machine. So plain HTTP does not even go to this machine, but
/// for the tests that say so with `here`.
pub(crate) fn secure(text: &str, here: bool) -> Option<String> {
    let mut url = Url::parse(talia_prims::js::trim(text)).ok()?;
    if url.path().bytes().all(|byte| byte == b'/') {
        url.set_path("/");
    }
    let given = text.contains(['?', '#']);
    let is_secure = url.scheme() == "https" || here;
    origin(url.as_str()).filter(|_| is_secure && !given)
}

fn leads_here(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

/// Whether an address is one of this machine.
pub(crate) fn is_here(address: &str) -> bool {
    Url::parse(address).is_ok_and(|url| leads_here(&url))
}

/// `text` as an origin. Plain HTTP only goes to this machine, for tests.
pub(crate) fn origin(text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    url.host()?;
    let is_secure = url.scheme() == "https" || (url.scheme() == "http" && leads_here(&url));
    let is_bare = url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    (is_secure && is_bare).then(|| url.origin().ascii_serialization())
}

/// `clerkFrontendApiUrlFromPublishableKey`: the key names Clerk's address. The
/// tests' own Clerk has a port on this machine.
fn sign_in(key: &str) -> Option<String> {
    let encoded = key
        .strip_prefix("pk_test_")
        .or_else(|| key.strip_prefix("pk_live_"))?;
    let encoded = encoded.trim_end_matches('=');
    let padded = format!("{encoded}{}", "=".repeat((4 - encoded.len() % 4) % 4));
    let host = String::from_utf8(STANDARD.decode(padded).ok()?).ok()?;
    let host = host.strip_suffix('$')?;
    origin(&format!("https://{host}"))
        .filter(|address| address.strip_prefix("https://") == Some(host))
        .map(|address| match host.strip_prefix("127.0.0.1:") {
            Some(port) => format!("http://127.0.0.1:{port}"),
            None => address,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(values: &[(&str, &str)]) -> Result<Place, NoPlace> {
        Place::read(|name| {
            let found = values.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn talias_own_place_is_used_whole_or_not_at_all() {
        let own = read(&[(SERVICE, " ")]).unwrap();
        assert_eq!(own.service, "https://relay.talialabs.dev");
        assert_eq!(own.page, "https://app.talialabs.dev");
        assert_eq!(
            own.sign_in,
            "https://coherent-insect-3144.clerk.accounts.dev"
        );
        let other = (SERVICE, "https://relay.example.org");
        assert_eq!(read(&[other]), Err(NoPlace::Missing(PAGE)));
        assert_eq!(read(&[(CLIENT, "x")]), Err(NoPlace::Missing(SERVICE)));
    }

    #[test]
    fn a_place_is_secure_origins_and_a_key_that_names_clerk() {
        let key = format!("pk_test_{}", STANDARD.encode("clerk.example.org$"));
        let good = [
            (SERVICE, " https://relay.example.org/ "),
            (PAGE, "https://app.example.org"),
            (SIGN_IN, key.as_str()),
            (CLIENT, "client"),
        ];
        let place = read(&good).unwrap();
        assert_eq!(place.service, "https://relay.example.org");
        assert_eq!(place.page, "https://app.example.org");
        assert_eq!(place.sign_in, "https://clerk.example.org");
        assert_eq!(place.client, "client");

        let with = |name: &'static str, value: &str| {
            let changed: Vec<_> = good
                .iter()
                .map(|(known, was)| (*known, if *known == name { value } else { *was }))
                .collect();
            read(&changed)
        };
        for address in [
            "http://relay.example.org",
            "https://relay.example.org/v1",
            "https://me@relay.example.org",
            "https://relay.example.org/?x",
            "relay.example.org",
            "file:///etc",
        ] {
            assert_eq!(with(SERVICE, address), Err(NoPlace::Address(SERVICE)));
        }
        let here = with(PAGE, "http://127.0.0.1:4000").unwrap();
        assert_eq!(here.page, "http://127.0.0.1:4000");
        let own = format!("pk_test_{}", STANDARD.encode("127.0.0.1:4001$"));
        let own = with(SIGN_IN, own.trim_end_matches('=')).unwrap();
        assert_eq!(own.sign_in, "http://127.0.0.1:4001");
        let paths = STANDARD.encode("clerk.example.org/x$");
        for key in [
            "",
            "sk_test_x",
            "pk_test_",
            "pk_live_!",
            &format!("pk_test_{paths}"),
        ] {
            let found = with(SIGN_IN, key);
            assert!(
                matches!(found, Err(NoPlace::Key | NoPlace::Missing(_))),
                "{key}"
            );
        }
    }
}
