//! Which links the map offers to make (`fleetLinkOffer`, `fleetLinkBackOffered`). It only says what
//! a dialog is opened with: nothing is linked without its answers.

use super::{Edge, Graph, Kind, Known, Phase};

/// What linking one machine to another takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// They are linked already: linking again renews it.
    pub renews: bool,
    pub to: To,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum To {
    /// Saved in this app, which knows its addresses.
    Saved,
    /// Known only through links to it.
    Address {
        /// The source's own where it links there already, else another machine's.
        address: Option<String>,
        /// It must answer there as this machine. Not where the links of the source are not known,
        /// or its own has no address: a link that is there would be moved elsewhere.
        named: bool,
    },
}

impl Graph {
    /// A link from `source` to `target`, both ids of nodes. None where there can be none. Whether
    /// the source may link at all is not known here.
    #[must_use]
    pub fn link_offer(&self, source: &str, target: &str) -> Option<Offer> {
        let Kind::Saved { outgoing, .. } = &self.node(source)?.kind else {
            return None;
        };
        let to = self.node(target)?;
        if source == target {
            return None;
        }
        let own = (self.links.iter()).find(|one| one.from == source && one.to == target);
        let renews = own.is_some_and(|one| one.health != crate::handoff::Health::Expired);
        let to = match &to.kind {
            Kind::Client => return None,
            Kind::Saved { .. } => To::Saved,
            Kind::Target { address } => {
                let address = match own {
                    Some(own) => own.link.urls.iter().find(|url| !url.trim().is_empty()),
                    None => address.as_ref(),
                };
                To::Address {
                    named: *outgoing == Known::Loaded && (own.is_none() || address.is_some()),
                    address: address.cloned(),
                }
            }
        };
        Some(Offer { renews, to })
    }

    /// Whether the machine a link leads to can be linked back: both are connected, and it is known
    /// to have no such link. Whether it may link at all is not known here.
    #[must_use]
    pub fn link_back_offered(&self, edge: &Edge) -> bool {
        let connected = |id: &str| match self.node(id).map(|one| &one.kind) {
            Some(Kind::Saved {
                phase: Phase::Connected,
                outgoing,
            }) => Some(outgoing),
            _ => None,
        };
        connected(&edge.from).is_some()
            && connected(&edge.to) == Some(&Known::Loaded)
            && !(self.links.iter()).any(|one| {
                one.from == edge.to && one.to == edge.from && one.link.status != "expired"
            })
    }
}
