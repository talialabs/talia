//! Linking several machines at once (`linkBatch.ts` of the web app): which can be linked by codes
//! this app makes itself, and what is said of the others and of a link that failed.
//!
//! A code is made on the machine that is linked, goes into one [`crate::handoff_link::link`] and is
//! kept nowhere. Nothing here holds one.

use crate::handoff::Link;
use crate::handoff_link::Machine;
use crate::{NOT_REACHED, Refusal};

/// The links a machine holds, asked for by the dialog itself: linking one that is linked already
/// would replace its working token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Links {
    Loading,
    Failed(String),
    Loaded(Vec<Link>),
}

impl Links {
    /// Whether there is a link to `environment_id` that works. None: not known.
    #[must_use]
    pub fn has(&self, environment_id: &str) -> Option<bool> {
        let Self::Loaded(links) = self else {
            return None;
        };
        let live = |one: &Link| one.environment_id == environment_id && one.status != "expired";
        Some(links.iter().any(live))
    }
}

/// A machine as this app knows it now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub machine: Machine,
    pub connected: bool,
    /// Whether the session there may make codes and links. None: not known.
    pub may: Option<bool>,
    /// It makes codes that only make a link.
    pub codes: bool,
    /// It can hold links itself, and that is switched on.
    pub links: bool,
}

/// Why a machine cannot be linked with a code made by this app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    LinksUnknown,
    Linked,
    NotConnected,
    MayUnknown,
    NoAccess,
    NoCodes,
    NoAddress,
}

impl Blocked {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::LinksUnknown => "Not known yet whether it is linked",
            Self::Linked => "Already linked",
            Self::NotConnected => "This app is not connected to it",
            Self::MayUnknown => "Not known whether your session there can create pairing codes",
            Self::NoAccess => "Your session there cannot create pairing codes",
            Self::NoCodes => "It cannot create codes for links",
            Self::NoAddress => "No address another machine can reach",
        }
    }
}

/// Whether the machine that holds `links` can be linked to `one`. None: it can.
#[must_use]
pub fn blocked(links: &Links, one: &Known) -> Option<Blocked> {
    match links.has(&one.machine.environment_id) {
        None => Some(Blocked::LinksUnknown),
        Some(true) => Some(Blocked::Linked),
        Some(false) => no_code(one),
    }
}

/// Why this app cannot make a code there that another machine can use.
fn no_code(one: &Known) -> Option<Blocked> {
    if !one.connected {
        Some(Blocked::NotConnected)
    } else if one.may == Some(false) {
        Some(Blocked::NoAccess)
    } else if one.may.is_none() {
        Some(Blocked::MayUnknown)
    } else if !one.codes {
        Some(Blocked::NoCodes)
    } else if one.machine.urls.is_empty() {
        Some(Blocked::NoAddress)
    } else {
        None
    }
}

/// Whether `target`, which holds `links`, can be linked back to `source` in the same go.
#[must_use]
pub fn back_offered(target: &Known, links: &Links, source: &Known) -> bool {
    target.connected
        && target.links
        && target.may == Some(true)
        && no_code(source).is_none()
        && links.has(&source.machine.environment_id) == Some(false)
}

/// What a link that failed says beside "Could not link". Only the words of the machine that links:
/// anything else could repeat what was sent, and with it the code.
#[must_use]
pub fn failure(refusal: &Refusal) -> Option<String> {
    if refusal.never_sent() {
        return Some("It was not sent: there is no connection.".to_owned());
    }
    if refusal.tag == NOT_REACHED {
        return Some("No answer came. It may have been done.".to_owned());
    }
    let own = matches!(
        refusal.tag.as_str(),
        "PeerLinkError" | "EnvironmentAuthorizationError"
    );
    let words = own.then(|| crate::commits::refusal_words(refusal))?;
    (!words.trim().is_empty()).then_some(words)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn known(one: &Value) -> Known {
        let words = |name: &str| one[name].as_str().unwrap_or_default().to_owned();
        let urls = one["urls"].as_array().expect("urls").iter();
        Known {
            machine: Machine {
                environment_id: words("environmentId"),
                label: words("label"),
                urls: urls
                    .filter_map(|url| url.as_str().map(Into::into))
                    .collect(),
            },
            connected: one["connected"] == true,
            may: one["writable"].as_bool(),
            codes: true,
            links: one["offersLinks"] == true,
        }
    }

    fn links(list: &Value) -> Links {
        match list.as_array() {
            Some(_) => {
                let answer = json!({ "links": list });
                Links::Loaded(crate::handoff::links(&answer).expect("links"))
            }
            None if *list == "failed" => Links::Failed(String::new()),
            None => Links::Loading,
        }
    }

    #[test]
    fn what_can_be_linked_at_once_is_the_web_apps() {
        let all: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/link_batch.json"))
                .expect("the recording");
        let there = all["there"].as_array().expect("cases");
        for one in there {
            let told = blocked(&links(&one["links"]), &known(&one["machine"]));
            assert_eq!(json!(told.map(Blocked::words)), one["blocked"], "{one}");
        }
        let back = all["back"].as_array().expect("cases");
        for one in back {
            let (target, source) = (known(&one["target"]), known(&one["source"]));
            let told = back_offered(&target, &links(&one["links"]), &source);
            assert_eq!(json!(told), one["offered"], "{one}");
        }
        assert!(there.len() > 50 && back.len() > 200);
    }

    #[test]
    fn a_failure_never_repeats_what_was_sent() {
        let of = |tag: &str, text: &str| Refusal {
            tag: tag.to_owned(),
            text: text.to_owned(),
        };
        let own = of("PeerLinkError", "The pairing code was refused.");
        assert_eq!(
            failure(&own).as_deref(),
            Some("The pairing code was refused.")
        );
        for tag in ["", "ParseError"] {
            assert_eq!(failure(&of(tag, r#"{"pairingCode":"MADE-UP"}"#)), None);
        }
        let lost = failure(&of(NOT_REACHED, "MADE-UP")).expect("words");
        assert!(!lost.contains("MADE-UP"));
    }
}
