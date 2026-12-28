//! A tab that runs in this computer's web engine. The server keeps its session as it keeps those of
//! upstream's desktop app: it is opened, sized and closed over the same calls, and it is this app
//! that says where its page is. Which tabs are this device's own is written down beside its other
//! files, by the server and its run: another run counts its tabs anew.

use std::collections::HashSet;
use std::io;
use std::net::IpAddr;

use serde_json::{Value, json};
use url::{Host, Url};

use super::{Failure, Tab};
use crate::Store;
use crate::browser_settings::normalized;
use crate::client::Call;

/// Upstream's word for a tab that its own app draws.
pub(super) const RUNTIME: &str = "desktop";
const FILE: &str = "browser-tabs.json";
const MOST_TABS: usize = 200;
/// The server's limits, in UTF-16 units.
const LONGEST_URL: usize = 2048;
const LONGEST_TITLE: usize = 512;

/// Where a page is, as the web engine says it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub failure: Option<Failure>,
    pub back: bool,
    pub forward: bool,
}

impl Place {
    pub(super) fn put(self, tab: &mut Tab) {
        tab.url = self.url;
        tab.title = self.title;
        tab.loading = self.loading;
        tab.failure = self.failure;
        tab.back = self.back;
        tab.forward = self.forward;
    }
}

/// `text` in at most `most` UTF-16 units.
fn cut(text: &str, most: usize) -> &str {
    let mut units = 0;
    let end = text.char_indices().find(|(_, sign)| {
        units += sign.len_utf16();
        units > most
    });
    end.map_or(text, |(at, _)| &text[..at])
}

/// Makes a call that opens a tab open one of this computer's.
pub fn runs(call: &mut Call) {
    call.payload["runtime"] = RUNTIME.into();
}

/// Tells the server where the page is. `None` for an address it does not take.
#[must_use]
pub fn report(thread: &str, tab: &str, place: &Place) -> Option<Call> {
    if place.url.encode_utf16().count() > LONGEST_URL {
        return None;
    }
    let title = cut(&place.title, LONGEST_TITLE);
    let status = if place.url.is_empty() {
        json!({"_tag": "Idle"})
    } else if let Some(failure) = &place.failure {
        json!({"_tag": "LoadFailed", "url": place.url, "title": title,
            "code": failure.code, "description": failure.description})
    } else {
        let tag = if place.loading { "Loading" } else { "Success" };
        json!({"_tag": tag, "url": place.url, "title": title})
    };
    let payload = json!({"threadId": thread, "tabId": tab, "navStatus": status,
        "canGoBack": place.back, "canGoForward": place.forward});
    Some(Call::change("preview.reportStatus", payload))
}

/// The whole address of what was typed or said, as the server makes it of the same words for its own
/// browser; none for what is no page of the web.
#[must_use]
pub fn whole(address: &str) -> Option<String> {
    let whole = normalized(address)?;
    let mut url = Url::parse(&whole).ok()?;
    // Read again, so that a port 443 that was typed stays.
    if whole.len() > address.trim().len() && is_own_machine(&url) {
        url = Url::parse(&format!("http://{}", address.trim())).ok()?;
    }
    Some(url.into())
}

/// The port of an address of the web.
#[must_use]
pub fn port(address: &str) -> Option<u16> {
    Url::parse(address).ok()?.port_or_known_default()
}

/// Ports of other protocols, to which no browser goes (`fetch.spec.whatwg.org`, "port blocking").
#[rustfmt::skip]
const BLOCKED: [u16; 82] = [
    0, 1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
    103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465, 512,
    513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993, 995, 1719,
    1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6679, 6697,
];

/// The port of the address where no browser goes there.
#[must_use]
pub fn blocked_port(address: &str) -> Option<u16> {
    port(address).filter(|port| *port == 10080 || BLOCKED.binary_search(port).is_ok())
}

/// Whether the address is one of the machine that asks for it, which on another computer than the
/// server's is another machine.
#[must_use]
pub fn is_loopback(address: &str) -> bool {
    let whole = whole(address).and_then(|whole| Url::parse(&whole).ok());
    whole.is_some_and(|url| is_own_machine(&url))
}

pub(super) fn is_own_machine(url: &Url) -> bool {
    url.host().is_some_and(|host| is_own(&host))
}

/// The same of a host alone.
pub(super) fn is_own(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            let name = name.as_str();
            // As `/etc/hosts` of many systems has them too.
            [
                "localhost",
                "localhost.localdomain",
                "ip6-localhost",
                "ip6-loopback",
            ]
            .contains(&name)
                || name.ends_with(".localhost")
        }
        Host::Ipv4(ip) => is_own_address((*ip).into()),
        Host::Ipv6(ip) => is_own_address((*ip).into()),
    }
}

pub(super) fn is_own_address(ip: IpAddr) -> bool {
    let ip = match ip {
        IpAddr::V6(six) => six.to_ipv4_mapped().map_or(ip, IpAddr::from),
        IpAddr::V4(_) => ip,
    };
    ip.is_loopback() || ip.is_unspecified()
}

/// A tab of this device, as it is written down.
#[derive(Clone, Copy, Debug)]
pub struct Own<'a> {
    pub environment: &'a str,
    pub epoch: &'a str,
    pub tab: &'a str,
}

impl Own<'_> {
    fn value(&self) -> Value {
        json!({"environment": self.environment, "epoch": self.epoch, "tab": self.tab})
    }
}

impl Store {
    /// Where the web engine keeps the profiles and what pages download.
    #[must_use]
    pub fn browser_folder(&self) -> std::path::PathBuf {
        self.folder().join("browser")
    }

    fn all_own_tabs(&self) -> Vec<Value> {
        let text = std::fs::read_to_string(self.folder().join(FILE)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// The tabs that this device had in the run `epoch` of a server.
    #[must_use]
    pub fn own_tabs(&self, environment: &str, epoch: &str) -> HashSet<String> {
        let of = |one: &&Value| one["environment"] == environment && one["epoch"] == epoch;
        let all = self.all_own_tabs();
        let tabs = all.iter().filter(of);
        tabs.filter_map(|one| Some(one["tab"].as_str()?.to_owned()))
            .collect()
    }

    /// Writes down that the tab is this device's, or that it is gone.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn keep_own_tab(&self, own: Own<'_>, is_there: bool) -> io::Result<()> {
        let mut all = self.all_own_tabs();
        let (value, before) = (own.value(), all.len());
        all.retain(|one| *one != value);
        if !is_there && all.len() == before {
            return Ok(());
        }
        if is_there {
            // A server has one run at a time: the tabs of those before are gone.
            all.retain(|one| one["environment"] != own.environment || one["epoch"] == own.epoch);
            all.push(value);
        }
        self.write_own_tabs(all)
    }

    /// The server was removed from this device.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn forget_own_tabs(&self, environment: &str) -> io::Result<()> {
        let mut all = self.all_own_tabs();
        let before = all.len();
        all.retain(|one| one["environment"] != environment);
        if all.len() == before {
            return Ok(());
        }
        self.write_own_tabs(all)
    }

    fn write_own_tabs(&self, mut all: Vec<Value>) -> io::Result<()> {
        let over = all.len().saturating_sub(MOST_TABS);
        all.drain(..over);
        self.make_folder()?;
        let new = self.folder().join("browser-tabs.json.new");
        std::fs::write(&new, talia_json::stringify(&Value::Array(all)))?;
        std::fs::rename(new, self.folder().join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_ports_are_never_gone_to() {
        assert!(BLOCKED.is_sorted());
        for port in [0, 1, 22, 6000, 6697, 10080] {
            let address = format!("http://localhost:{port}/");
            assert_eq!(blocked_port(&address), Some(port));
        }
        for address in ["http://localhost/", "http://localhost:3000/", "about:blank"] {
            assert_eq!(blocked_port(address), None, "{address}");
        }
    }
    use crate::browser::Tabs;

    fn at(url: &str) -> Place {
        Place {
            url: url.to_owned(),
            title: "A page".to_owned(),
            ..Place::default()
        }
    }

    #[test]
    fn a_tab_of_this_computer_is_where_its_page_is() {
        let snapshot = json!({"tabId": "tab_1", "runtime": "desktop",
            "navStatus": {"_tag": "Loading", "url": "https://a.example/", "title": ""}});
        let mut tabs = Tabs::default();
        let event = |revision: u64, kind: &str| {
            json!({"type": kind, "serverEpoch": "e", "revision": revision, "tabId": "tab_1",
                "snapshot": snapshot})
        };
        // The event of a tab that is not known to be ours, as of another computer's.
        tabs.apply(&event(1, "opened"));
        assert!(tabs.all().is_empty());
        tabs.opened(&snapshot);
        assert!(tabs.all()[0].here);
        tabs.runs_at("tab_1", Some(at("https://b.example/")));
        // What the server says back is older.
        tabs.apply(&event(2, "navigated"));
        assert_eq!(tabs.all()[0].url, "https://b.example/");
        let answer = json!({"serverEpoch": "e", "revision": 3, "sessions": [snapshot]});
        tabs.list(&answer, []);
        assert_eq!(tabs.all()[0].url, "https://b.example/");
        tabs.apply(&event(4, "closed"));
        assert!(tabs.all().is_empty());
        // After the app was closed and opened again.
        let mut tabs = Tabs::default();
        tabs.list(&answer, ["tab_1".to_owned()]);
        assert_eq!(tabs.all()[0].url, "https://a.example/");
        // Another run of the server has another tab of this name.
        tabs.list(
            &json!({"serverEpoch": "f", "revision": 1, "sessions": [snapshot]}),
            [],
        );
        assert!(tabs.all().is_empty());
        assert!(tabs.take_lost("tab_1").is_none(), "the next has that name");
        assert!(tabs.take_lost("tab_1@e").is_some_and(|tab| tab.here));
    }

    #[test]
    fn after_a_new_sign_in_a_tab_is_lost_only_if_the_server_started_again() {
        let snapshot = json!({"tabId": "tab_1", "runtime": "desktop",
            "navStatus": {"_tag": "Loading", "url": "https://a.example/", "title": ""}});
        let list = |epoch: &str| json!({"serverEpoch": epoch, "revision": 1, "sessions": []});
        let signed_in_anew = || {
            let mut tabs = Tabs::default();
            tabs.run_of("e");
            tabs.opened(&snapshot);
            // Twice, before the server said anything.
            let tabs = Tabs::signed_in_anew(Tabs::signed_in_anew(tabs));
            assert!(tabs.all().is_empty() && tabs.epoch().is_empty() && !tabs.listed);
            tabs
        };
        // It was closed meanwhile.
        let mut tabs = signed_in_anew();
        tabs.list(&list("e"), []);
        assert!(tabs.take_lost("tab_1").is_none() && tabs.take_lost("tab_1@e").is_none());

        let mut tabs = signed_in_anew();
        let names = tabs.run_of("f");
        assert_eq!(names, [("tab_1".to_owned(), "tab_1@e".to_owned())]);
        tabs.list(&list("f"), []);
        assert!(tabs.all().is_empty());
        assert!(tabs.take_lost("tab_1@e").is_some_and(|tab| tab.here));

        // A new one has the name.
        let mut tabs = signed_in_anew();
        tabs.opened(&snapshot);
        assert!(tabs.run_of("f").is_empty());
        assert!(tabs.get("tab_1").is_some());
        assert!(tabs.has_lost("tab_1@e") && !tabs.has_lost("tab_1"));
    }

    #[test]
    fn the_server_is_told_no_more_than_it_takes() {
        let told = |place: &Place| report("t", "tab_1", place).map(|call| call.payload);
        let status = |place: &Place| told(place).map(|told| told["navStatus"].clone());
        assert_eq!(
            status(&at("https://a.example/")),
            Some(json!({"_tag": "Success", "url": "https://a.example/", "title": "A page"}))
        );
        assert_eq!(status(&Place::default()), Some(json!({"_tag": "Idle"})));
        let failure = Some(Failure {
            code: -102,
            description: "ERR_CONNECTION_REFUSED".to_owned(),
        });
        let failed = Place {
            failure,
            ..at("https://a.example/")
        };
        assert_eq!(
            status(&failed),
            Some(
                json!({"_tag": "LoadFailed", "url": "https://a.example/", "title": "A page",
                "code": -102, "description": "ERR_CONNECTION_REFUSED"})
            )
        );
        assert!(told(&at(&format!("https://a.example/{}", "a".repeat(2048)))).is_none());
        assert_eq!(cut("a\u{1f600}b", 2), "a");
        assert_eq!(cut("a\u{1f600}b", 3), "a\u{1f600}");
    }

    #[test]
    fn this_machine_has_many_names() {
        for address in [
            "http://localhost:3000/",
            "http://app.localhost/",
            "http://127.0.0.1/",
            "http://127.1/",
            "http://0.0.0.0:80/",
            "http://[::1]:5173/",
            "http://[::ffff:127.0.0.1]/",
            "localhost:3000",
            "LOCALHOST",
            "app.localhost:443/a",
            "http://localhost.localdomain/",
            "ip6-localhost:3000",
        ] {
            assert!(is_loopback(address), "{address}");
        }
        for address in [
            "http://192.0.2.1/",
            "https://localhost.example/",
            "nonsense",
        ] {
            assert!(!is_loopback(address), "{address}");
        }
        for (typed, address) in [
            ("a.example", Some("https://a.example/")),
            (" http://a.example:80/b c", Some("http://a.example/b%20c")),
            ("localhost:3000", Some("http://localhost:3000/")),
            ("app.localhost:443", Some("http://app.localhost:443/")),
            ("https://localhost", Some("https://localhost/")),
            ("file:///etc/passwd", None),
            ("javascript:alert(1)", None),
        ] {
            assert_eq!(whole(typed).as_deref(), address, "{typed}");
        }
    }

    #[test]
    fn this_devices_tabs_are_written_down_by_the_run_of_their_server() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("talia"));
        let own = |environment, epoch, tab| Own {
            environment,
            epoch,
            tab,
        };
        for (one, epoch, tab) in [
            ("a", "1", "tab_1"),
            ("b", "1", "tab_1"),
            ("a", "1", "tab_2"),
        ] {
            store
                .keep_own_tab(own(one, epoch, tab), true)
                .expect("kept");
        }
        assert_eq!(store.own_tabs("a", "1").len(), 2);
        assert!(store.own_tabs("a", "2").is_empty());
        store
            .keep_own_tab(own("a", "1", "tab_1"), false)
            .expect("gone");
        assert_eq!(
            store.own_tabs("a", "1"),
            HashSet::from(["tab_2".to_owned()])
        );
        // Of a run that is over nothing stays.
        store
            .keep_own_tab(own("a", "2", "tab_1"), true)
            .expect("kept");
        assert!(store.own_tabs("a", "1").is_empty());
        assert_eq!(store.own_tabs("b", "1").len(), 1);
    }
}
