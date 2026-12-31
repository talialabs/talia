//! Which account service this talia belongs to: the same one the server uses
//! (`crates/talia-connect/src/place.rs`, which a test here compares with), under a name of the app's
//! own there: a sign-in of the command `talia connect` lies on a server, and does not open the
//! account's other machines. None of it is secret.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use url::{Host, Url};

const SERVICE: &str = "TALIA_CONNECT_URL";
const PAGE: &str = "TALIA_CONNECT_PAGE_URL";
const SIGN_IN: &str = "TALIA_CONNECT_CLERK_KEY";
const CLIENT: &str = "TALIA_CONNECT_APP_CLIENT_ID";
/// The command's. The app only looks whether it is set.
const COMMAND: &str = "TALIA_CONNECT_CLI_CLIENT_ID";

/// Talia's own service, used when none of the variables is set.
const BUILT_IN: [(&str, &str); 4] = [
    (SERVICE, "https://relay.talialabs.dev"),
    (PAGE, "https://app.talialabs.dev"),
    (SIGN_IN, "pk_live_Y2xlcmsudGFsaWFsYWJzLmRldiQ"),
    (CLIENT, "tv8TzWSrhqkxRBYH"),
];

/// The account service, the page for signing in, and the sign-in behind it. All addresses are
/// origins without a slash at their end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub(super) service: String,
    pub(super) page: String,
    /// Clerk's address for this service.
    pub(super) sign_in: String,
    /// What this app is called there.
    pub(super) client: String,
}

impl Place {
    /// Talia's own, or all of it from the environment: a sign-in at one service is never used at
    /// another. None when only some of the variables are set, or one is not of its kind.
    pub fn read(variable: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let given = |name: &str| {
            let value = variable(name)?.trim().to_owned();
            (!value.is_empty()).then_some(value)
        };
        let mut names = BUILT_IN.iter().map(|(name, _)| *name).chain([COMMAND]);
        let own = names.all(|name| given(name).is_none());
        let value = |name: &str| {
            let built_in = BUILT_IN.iter().find(|(known, _)| own && *known == name);
            built_in
                .map(|(_, value)| (*value).to_owned())
                .or_else(|| given(name))
        };
        Some(Self {
            service: origin(&value(SERVICE)?)?,
            page: origin(&value(PAGE)?)?,
            sign_in: sign_in(&value(SIGN_IN)?)?,
            client: value(CLIENT)?,
        })
    }

    /// Not a service that somebody runs themselves, which may be off as any machine.
    pub(super) fn is_talias(&self) -> bool {
        self.service == BUILT_IN[0].1
    }

    /// What is kept for one place is never read for another.
    pub(super) fn name(&self) -> String {
        format!("{} {} {}", self.service, self.sign_in, self.client)
    }

    /// Where a person's machines are in any browser, for a picture without an account.
    #[must_use]
    pub const fn usual_page() -> &'static str {
        BUILT_IN[1].1
    }

    /// The settings of the page, which have the menu of the account at their foot: the name, the
    /// addresses, where somebody is signed in, and signing out of the browser.
    pub(super) fn manage(&self) -> String {
        format!("{}/settings", self.page)
    }

    /// The address of a machine as the service names it: encrypted, unless all of this is a test's
    /// on this computer.
    pub(super) fn machine(&self, address: &str) -> Option<String> {
        let address = origin(address)?;
        let here = self.service.starts_with("http://");
        (here || address.starts_with("https://")).then_some(address)
    }
}

/// `text` as an origin. Plain HTTP only goes to this computer, for tests.
pub(super) fn origin(text: &str) -> Option<String> {
    let url = Url::parse(text).ok()?;
    let here = match url.host()? {
        Host::Domain(name) => name == "localhost",
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
    };
    let secure = url.scheme() == "https" || (url.scheme() == "http" && here);
    let bare = url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none();
    (secure && bare).then(|| url.origin().ascii_serialization())
}

/// `clerkFrontendApiUrlFromPublishableKey`: the key names Clerk's address. The tests' own Clerk has
/// a port on this computer.
fn sign_in(key: &str) -> Option<String> {
    let encoded = { key.strip_prefix("pk_test_") }.or_else(|| key.strip_prefix("pk_live_"))?;
    let encoded = encoded.trim_end_matches('=');
    let padded = format!("{encoded}{}", "=".repeat((4 - encoded.len() % 4) % 4));
    let host = String::from_utf8(STANDARD.decode(padded).ok()?).ok()?;
    let host = host.strip_suffix('$')?;
    if let Some(port) = host.strip_prefix("127.0.0.1:") {
        return origin(&format!("http://127.0.0.1:{port}"));
    }
    origin(&format!("https://{host}"))
        .filter(|address| address.strip_prefix("https://") == Some(host))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(values: &[(&str, &str)]) -> Option<Place> {
        Place::read(|name| {
            let found = values.iter().find(|(known, _)| *known == name);
            found.map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn it_is_the_one_the_server_uses() {
        let server = include_str!("../../../../../crates/talia-connect/src/place.rs");
        let built_in = server.split_once("const BUILT_IN").expect("the values").1;
        let built_in = built_in.split_once("];").expect("their end").0;
        for (name, value) in BUILT_IN {
            if name == CLIENT {
                assert!(!built_in.contains(value), "a sign-in of its own kind");
                continue;
            }
            assert!(server.contains(&format!("\"{name}\"")), "{name}");
            assert!(built_in.contains(&format!("\"{value}\"")), "{value}");
        }
        assert!(server.contains(&format!("\"{COMMAND}\"")));
        let own = read(&[(SERVICE, " ")]).expect("talia's own");
        assert_eq!(own.service, "https://relay.talialabs.dev");
        assert_eq!(own.manage(), "https://app.talialabs.dev/settings");
        assert_eq!(own.page, Place::usual_page());
        assert_eq!(own.sign_in, "https://clerk.talialabs.dev");
    }

    #[test]
    fn it_is_given_whole_and_encrypted_or_not_at_all() {
        let key = format!("pk_test_{}", STANDARD.encode("clerk.example.org$"));
        let good = [
            (SERVICE, " https://relay.example.org/ "),
            (PAGE, "https://app.example.org"),
            (SIGN_IN, key.as_str()),
            (CLIENT, "client"),
        ];
        let place = read(&good).expect("a place");
        assert_eq!(place.service, "https://relay.example.org");
        assert_eq!(place.sign_in, "https://clerk.example.org");
        assert_eq!(read(&good[..3]), None);
        // Set up for the command alone: not the built-in service then.
        assert_eq!(read(&[(COMMAND, "command")]), None);
        let with = |name: &str, value: &str| {
            let changed = good.map(|(known, was)| (known, if known == name { value } else { was }));
            read(&changed)
        };
        for address in [
            "http://relay.example.org",
            "https://relay.example.org/v1",
            "https://me@relay.example.org",
            "https://relay.example.org/?x",
            "relay.example.org",
        ] {
            assert_eq!(with(SERVICE, address), None, "{address}");
        }
        for key in ["sk_test_x", "pk_test_", "pk_live_!"] {
            assert_eq!(with(SIGN_IN, key), None, "{key}");
        }
    }

    #[test]
    fn a_machine_is_reached_encrypted() {
        let mut place = read(&[]).expect("talia's own");
        let at = "https://machine.example.org";
        assert_eq!(place.machine(&format!("{at}/")).as_deref(), Some(at));
        assert_eq!(place.machine("http://machine.example.org"), None);
        assert_eq!(place.machine("http://127.0.0.1:3773"), None);
        assert_eq!(place.machine(&format!("{at}/elsewhere")), None);
        "http://127.0.0.1:1".clone_into(&mut place.service);
        assert!(place.machine("http://127.0.0.1:3773").is_some());
    }
}
