//! Where a notice may go: the push services of the browsers, a closed list.
//! `connect/service` signs for the same ones (`pushServices.ts` of patch 0011,
//! which names the sources).
//!
//! SECURITY: a client says the address, and this machine sends to it. Without
//! the list, a client could have it send into the network it stands in.

use url::Url;

const HOSTS: [&str; 2] = ["fcm.googleapis.com", "updates.push.services.mozilla.com"];
/// Names below these.
const DOMAINS: [&str; 2] = [".push.apple.com", ".notify.windows.com"];
/// The longest real ones have some 500 characters.
const LONGEST: usize = 2048;
/// The account service signs for no longer one.
const LONGEST_ORIGIN: usize = 200;

/// The addresses a notice may go to.
#[derive(Clone, Debug, Default)]
pub struct PushServices {
    /// A stand-in, in place of the list: `http://127.0.0.1:<port>`.
    here: Option<String>,
}

/// An address on the list. No `Debug`: whoever has it can call the phone.
#[derive(Clone)]
pub struct PushAddress {
    url: Url,
    origin: String,
}

impl PushAddress {
    /// The push service, as a signature names it.
    #[must_use]
    pub fn origin(&self) -> &str {
        &self.origin
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.url.as_str()
    }
}

fn is_label(label: &str) -> bool {
    let inner = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let bytes = label.as_bytes();
    (1..=63).contains(&bytes.len())
        && bytes.iter().all(|&byte| inner(byte) || byte == b'-')
        && bytes.first().is_some_and(|&byte| inner(byte))
        && bytes.last().is_some_and(|&byte| inner(byte))
}

fn is_listed(host: &str) -> bool {
    host.split('.').all(is_label)
        && (HOSTS.contains(&host) || DOMAINS.iter().any(|domain| host.ends_with(domain)))
}

impl PushServices {
    /// For tests: `origin`, a stand-in on this machine, and nothing else.
    #[must_use]
    pub fn on_this_machine(origin: &str) -> Self {
        Self {
            here: Some(origin.to_owned()),
        }
    }

    /// Reads an address and checks what was read, not the text: `https`, port
    /// 443, no user, and a name on the list. Asked when one is stored and again
    /// each time something is sent to it.
    #[must_use]
    pub fn address(&self, text: &str) -> Option<PushAddress> {
        if text.len() > LONGEST {
            return None;
        }
        let url = Url::parse(text).ok()?;
        let has_user = !url.username().is_empty() || url.password().is_some();
        if has_user || url.fragment().is_some() {
            return None;
        }
        // Of an `https` address, without the port when it is 443.
        let origin = url.origin().ascii_serialization();
        let is_one = match &self.here {
            Some(here) => origin == *here,
            None => {
                let host = url.host_str().unwrap_or_default();
                url.scheme() == "https"
                    && url.port().is_none()
                    && is_listed(host)
                    && origin.len() <= LONGEST_ORIGIN
            }
        };
        // What sends it reads it once more, and has to find the same host.
        let sent = hyper::Uri::try_from(url.as_str()).ok()?;
        let is_one = is_one && sent.host() == url.host_str();
        is_one.then_some(PushAddress { url, origin })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_goes_to_the_push_service_of_a_browser() {
        let list = PushServices::default();
        for (address, origin) in [
            (
                "https://web.push.apple.com/QGuQ",
                "https://web.push.apple.com",
            ),
            (
                "https://fcm.googleapis.com/fcm/send/a:b-c_d",
                "https://fcm.googleapis.com",
            ),
            (
                "https://updates.push.services.mozilla.com/wpush/v2/gAAA",
                "https://updates.push.services.mozilla.com",
            ),
            (
                "https://db5p.notify.windows.com/w/?token=a%2fb",
                "https://db5p.notify.windows.com",
            ),
            // What a browser reads as the same address.
            (
                "https://FCM.googleapis.com:443/x",
                "https://fcm.googleapis.com",
            ),
        ] {
            let read = list.address(address).unwrap_or_else(|| panic!("{address}"));
            assert_eq!(read.origin(), origin);
        }
    }

    #[test]
    fn and_nowhere_else() {
        let list = PushServices::default();
        let long = format!("https://fcm.googleapis.com/{}", "x".repeat(LONGEST));
        let long_name = format!("https://{}push.apple.com/x", "a.".repeat(100));
        for address in [
            "",
            "fcm.googleapis.com/x",
            "http://fcm.googleapis.com/x",
            "http://fcm.googleapis.com:443/x",
            "https://fcm.googleapis.com:8443/x",
            "https://user@fcm.googleapis.com/x",
            "https://:secret@fcm.googleapis.com/x",
            "https://fcm.googleapis.com@127.0.0.1/x",
            "https://fcm.googleapis.com/x#y",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "https://2130706433/x",
            "https://localhost/x",
            "https://metadata.google.internal/x",
            "https://googleapis.com/x",
            "https://x.fcm.googleapis.com/x",
            "https://fcm.googleapis.com./x",
            "https://fcm.googleapis.com.example.com/x",
            "https://push.apple.com/x",
            "https://webpush.apple.com/x",
            "https://notify.windows.com/x",
            "https://evilnotify.windows.com/x",
            "https://a..push.apple.com/x",
            "https://a_b.push.apple.com/x",
            "https://-a.push.apple.com/x",
            "ftp://fcm.googleapis.com/x",
            "file:///etc/passwd",
            &long,
            &long_name,
        ] {
            assert!(list.address(address).is_none(), "{address}");
        }
    }

    #[test]
    fn a_stand_in_takes_the_place_of_the_list() {
        let here = PushServices::on_this_machine("http://127.0.0.1:4000");
        assert!(here.address("http://127.0.0.1:4000/one").is_some());
        for other in [
            "http://127.0.0.1:4001/one",
            "https://fcm.googleapis.com/x",
            "https://127.0.0.1:4000/one",
        ] {
            assert!(here.address(other).is_none(), "{other}");
        }
    }
}
