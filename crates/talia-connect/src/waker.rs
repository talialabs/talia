//! After each connection of the tunnel the account service is asked for the
//! webhooks that it kept while this machine was away. Otherwise it tries by
//! itself, up to ten minutes later. Upstream: `relay/HeldHooksWaker.ts`.

use std::sync::Arc;
use std::time::Duration;

use talia_tunnel::{Held, Lent, State};
use tokio::sync::Notify;

use crate::files::FileError;
use crate::link::Linker;
use crate::service::{Service, ServiceError};

/// `cloudflared` connects several times in a row: one question for all.
const SETTLES: Duration = Duration::from_secs(3);
/// Before the second, the third and the last try.
const PAUSES: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
];

#[derive(Debug, thiserror::Error)]
enum NotAsked {
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Service(#[from] ServiceError),
}

/// The process and how many connections it has, once the tunnel leads here.
/// Upstream asks also before that. Without rules `cloudflared` answers with 503,
/// and the service keeps the webhook. But when the rules in force are only the
/// one for every name, `http_status:404`, and none for this machine, it answers
/// with 404, which counts as delivered.
fn open(held: Option<&Held>) -> Option<(u32, u32)> {
    let held = held.filter(|held| held.state == State::Connected)?;
    let program = held.program.as_ref();
    Some(program.map_or((0, 0), |program| (program.pid, program.connections)))
}

fn is_news(before: Option<(u32, u32)>, now: Option<(u32, u32)>) -> bool {
    match (before, now) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(before), Some(now)) => before.0 != now.0 || before.1 < now.1,
    }
}

pub(crate) struct Waker {
    pub linker: Arc<Linker>,
    pub lent: Arc<Lent>,
}

impl Waker {
    /// Until it is dropped.
    pub(crate) async fn watch(&self) {
        // Holds one: what connects during a question makes one more after it.
        let due = Notify::new();
        tokio::join!(self.follow(&due), async {
            loop {
                due.notified().await;
                self.wake().await;
            }
        });
    }

    async fn follow(&self, due: &Notify) {
        let mut held = self.lent.held();
        let mut before = None;
        let mut is_due = false;
        loop {
            let now = open(held.borrow_and_update().as_ref());
            is_due = now.is_some() && (is_due || is_news(before, now));
            before = now;
            tokio::select! {
                biased;
                changed = held.changed() => if changed.is_err() {
                    return;
                },
                () = self.linker.server.env.clock.sleep(SETTLES), if is_due => {
                    is_due = false;
                    due.notify_one();
                }
            }
        }
    }

    async fn wake(&self) {
        let mut pauses = PAUSES.into_iter();
        loop {
            match (self.ask().await, pauses.next()) {
                (Ok(true), _) => {
                    tracing::info!("Talia Connect is delivering held webhook requests");
                    return;
                }
                (Ok(false), _) => return,
                (Err(_), Some(pause)) => self.linker.server.env.clock.sleep(pause).await,
                (Err(error), None) => {
                    let why = "Could not ask Talia Connect to deliver held webhook requests";
                    tracing::warn!(%error, "{why}");
                    return;
                }
            }
        }
    }

    /// Whether the service has any. The tunnel, the link and the switch are looked
    /// at each time: each can go between two tries. When the tunnel is back,
    /// [`Self::follow`] has another question asked.
    async fn ask(&self) -> Result<bool, NotAsked> {
        if open(self.lent.held().borrow().as_ref()).is_none() {
            return Ok(false);
        }
        let files = &self.linker.server.files;
        let read = files.aside(|files| Ok::<_, FileError>((files.preferences()?, files.link()?)));
        let (preferences, link) = read.await?;
        let holds = preferences.hold_webhooks_while_offline;
        let Some(link) = link.filter(|link| holds && !link.revoked) else {
            return Ok(false);
        };
        let service = Service {
            web: &self.linker.web,
            address: &link.service,
        };
        Ok(service.wake_held_hooks(&self.linker.machine(&link)).await?)
    }
}
