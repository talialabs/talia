//! What the app asks while the first connection is still being made. A page that a start of the
//! app restored asks for what it shows before there is anything to ask it of. Refused at once, it
//! stood at "Not connected." unless the page knew to ask again. So what only asks is kept, the
//! page stays at loading, and it is done once, when the connection opens. When that first attempt
//! fails or is refused, it is all answered as without a connection, so that the page says what is
//! wrong. What changes something is refused at once, as ever.

use super::*;
use crate::access::Ask;
use crate::attached::Source;

/// Whether it can wait: it only asks, and asks the server.
pub(super) fn waits(action: &Action) -> bool {
    match action {
        Action::Call { call, .. } => call.only_asks(),
        Action::Fetch { source, .. } => matches!(
            source,
            Source::Path(_)
                | Source::Sized { .. }
                | Source::Played { .. }
                | Source::Shown { .. }
                | Source::Own(_)
                | Source::Media { served: true, .. }
        ),
        Action::Access { ask, .. } => matches!(ask, Ask::Session),
        Action::Connect { ask, .. } => matches!(ask, crate::connect::Ask::State),
        Action::Branches { .. } => true,
        _ => false,
    }
}

impl Worker {
    pub(super) fn keep_early(&mut self, action: Action) {
        if let Some(early) = &mut self.early {
            early.push(action);
        }
    }

    /// The connection is open: what was kept is asked, in the order it came.
    pub(super) async fn ask_early(&mut self, link: &mut Link) -> Result<(), Ended> {
        // One by one: what a broken link leaves is still there to be answered.
        while let Some(early) = self.early.as_mut().filter(|early| !early.is_empty()) {
            let action = early.remove(0);
            self.act(link, action).await?;
        }
        self.early = None;
        Ok(())
    }

    /// The first attempt is over and there is no connection: nothing waits any longer.
    pub(super) fn give_up_early(&mut self) {
        if matches!(
            self.state,
            State::Connecting { .. } | State::Connected { .. }
        ) {
            return;
        }
        for action in self.early.take().unwrap_or_default() {
            match action {
                Action::Call { number, .. } => self.call_offline(number),
                // These find out by themselves that there is no connection.
                Action::Fetch {
                    number,
                    source,
                    decode,
                } => self.get(number, source, decode),
                Action::Access { number, ask } => self.access(number, ask),
                Action::Connect { number, ask } => self.connect_link(number, ask),
                // As while there is no connection: the folder is asked about later.
                _ => {}
            }
        }
    }
}
