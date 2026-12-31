//! Whether the devices of the account reach this machine on its local network without the tunnel: a
//! switch that is off until a person turns it on, for the account the machine is in then. The door
//! itself is the server's ([`HomeDoor`]); this says when it is to be open.
//!
//! It is shut with the link: when that is ended, when the machine is taken out of the account, and
//! when another account takes its place. It does not come back by itself after any of these. It stays
//! while the account service is out: who gets in then is `talia-auth`'s to say.

use std::sync::Arc;
use std::time::Duration;

use talia_app::{HomeDoor, HomeWish, Want};
use talia_prims::Clock;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::files::{FileError, Files};

/// The commands change the files without a word to the server.
const LOOK: Duration = Duration::from_secs(2);

pub(crate) struct AtHome {
    wanted: watch::Sender<bool>,
    door: Want<dyn HomeDoor>,
}

impl HomeWish for AtHome {
    fn wanted(&self) -> watch::Receiver<bool> {
        self.wanted.subscribe()
    }
}

impl AtHome {
    pub(crate) fn new(door: Want<dyn HomeDoor>) -> Self {
        Self {
            wanted: watch::Sender::new(false),
            door,
        }
    }

    /// None where the server cannot open it.
    pub(crate) fn door(&self) -> Option<&Arc<dyn HomeDoor>> {
        self.door.get().filter(|door| door.possible())
    }

    /// Where it is open now.
    pub(crate) fn addresses(&self) -> Vec<String> {
        let Some(door) = self.door() else {
            return Vec::new();
        };
        let open = door.endpoints();
        let open = open.borrow();
        { open.iter() }
            .filter_map(|one| one["httpBaseUrl"].as_str())
            .map(|url| url.trim_end_matches('/').to_owned())
            .collect()
    }

    /// Follows the files until the server stops.
    pub(crate) async fn watch(&self, files: &Files, clock: &dyn Clock, stop: CancellationToken) {
        if self.door().is_none() {
            return;
        }
        let mut changes = files.link_changes();
        // What was said last of a file that cannot be read: once is enough.
        let mut said = None;
        loop {
            // First, so that a change while it is read is seen.
            changes.borrow_and_update();
            let wanted = files.aside(Files::settle_at_home).await;
            // What cannot be read is no yes.
            let wanted = match wanted {
                Ok(wanted) => {
                    said = None;
                    wanted
                }
                Err(error) => {
                    let error = FileError::to_string(&error);
                    if said.as_ref() != Some(&error) {
                        tracing::warn!(%error, "the devices of the account are not let in at home");
                        said = Some(error);
                    }
                    false
                }
            };
            self.say(wanted);
            tokio::select! {
                changed = changes.changed() => if changed.is_err() { break },
                () = clock.sleep(LOOK) => {}
                () = stop.cancelled() => break,
            }
        }
        self.say(false);
    }

    fn say(&self, wanted: bool) {
        self.wanted.send_if_modified(|now| {
            let is_new = *now != wanted;
            *now = wanted;
            is_new
        });
    }
}
