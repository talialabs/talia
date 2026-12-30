//! `manageTailscaleServe`: publishing this server for as long as it runs.

use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::parse::{Status, Target};
use crate::{Diagnostic, Error, RootHolder, Tailscale, left};

/// `TAILSCALE_SERVE_REPAIR_INTERVAL`.
const REPAIR: Duration = Duration::from_secs(30);

/// The failed look in a row at which a route goes: whether Funnel is on for it is
/// not known any more. Fewer are a Tailscale that starts anew.
const UNREAD: u32 = 3;

/// What is published where.
#[derive(Clone, Debug)]
pub struct Publication {
    /// The server's address as a URL names it: `127.0.0.1`, `[::1]`.
    pub url_host: String,
    pub local_port: u16,
    pub serve_port: u16,
    /// Where the server writes down that the route is its own, for the start
    /// after a crash ([`crate::clear`]).
    pub note: PathBuf,
}

impl Publication {
    pub(crate) fn target(&self) -> Target {
        let bare = self.url_host.trim_start_matches('[').trim_end_matches(']');
        Target {
            host: bare.to_owned(),
            port: self.local_port,
        }
    }
}

struct Route<'a> {
    tailscale: &'a Tailscale,
    publication: Publication,
    target: Target,
    /// A route of ours may be there: the port was ever seen not to be
    /// somebody else's.
    may_own: bool,
    /// What an earlier run left somewhere else is dealt with.
    cleared: bool,
    /// How many looks in a row could not read the routes, or Funnel.
    unread: u32,
    /// What the last look was told of this machine, if it asked.
    status: Option<Status>,
}

/// Why nothing is published on the port.
enum Closed {
    Unread(Error),
    /// Everybody on the internet would reach the server.
    Funnel,
    /// Whether that is so could not be read.
    FunnelUnread,
    /// The route of an earlier run at another port is not down yet. The note has
    /// room for one: with another route set, nobody would know of it.
    Left,
}

/// Why a route was not set.
enum Unset {
    Failed(Error),
    /// The note names one in another network, or it is not known which network
    /// this is.
    Held,
}

const ON_FUNNEL: &str = "Tailscale Funnel is on for its port, which opens talia to the internet";
const FUNNEL_UNREAD: &str = "whether Tailscale Funnel is on for its port, which would open talia to the internet, cannot \
     be read";

impl Route<'_> {
    async fn holder(&mut self) -> Result<RootHolder, Closed> {
        if !self.cleared {
            let next = &self.publication;
            self.cleared =
                left::clear(self.tailscale, &next.note, next.local_port, Some(next)).await;
        }
        let looked = self
            .tailscale
            .port(self.publication.serve_port, &self.target)
            .await
            .map(|(holder, funnel, status)| {
                self.status = status;
                (holder, funnel)
            });
        // Before Funnel is judged: a route of ours that is on it has to go. Where it
        // cannot be told which route is under this machine's name, one of them is
        // ours all the same, and the release looks again.
        if matches!(looked, Ok((RootHolder::Ours, _)) | Err(Error::Unnamed)) {
            self.may_own = true;
        }
        self.unread = match looked {
            Ok((_, Some(_)) | (RootHolder::Other, _)) => 0,
            Ok((_, None)) | Err(_) => self.unread.saturating_add(1),
        };
        match looked {
            // Another's port is left alone, on Funnel or not.
            Ok((RootHolder::Other, _)) => Ok(RootHolder::Other),
            Ok((_, Some(true))) => Err(Closed::Funnel),
            Ok((_, None)) => Err(Closed::FunnelUnread),
            Ok(_) if !self.cleared => Err(Closed::Left),
            Ok((holder, Some(false))) => {
                self.may_own = true;
                Ok(holder)
            }
            Err(error) => Err(Closed::Unread(error)),
        }
    }

    /// Notes the route before it is there: a crash in between leaves no route
    /// that nobody knows for talia's. `false` when it may not be set.
    fn note(&self, status: Option<&Status>) -> bool {
        let tailnet = status.and_then(left::tailnet_of);
        left::write(&self.publication, tailnet.as_deref()).unwrap_or_else(|error| {
            tracing::warn!(%error, "could not note the Tailscale Serve route");
            true
        })
    }

    /// What this machine is, asked once for a look and what follows it.
    async fn status(&mut self) -> Option<Status> {
        match self.status.take() {
            Some(status) => Some(status),
            None => self.tailscale.status().await.ok(),
        }
    }

    async fn ensure(&mut self) -> Result<(), Unset> {
        let status = self.status().await;
        let publication = &self.publication;
        if !self.note(status.as_ref()) {
            return Err(Unset::Held);
        }
        self.tailscale
            .serve(
                status.as_ref(),
                &publication.url_host,
                publication.local_port,
                publication.serve_port,
            )
            .await
            .map_err(Unset::Failed)
    }

    /// Takes a route of ours down that may be open to the internet, because of
    /// `why`.
    async fn give_up(&mut self, why: &str) {
        let serve_port = self.publication.serve_port;
        self.may_own = !self.release().await;
        if self.may_own {
            tracing::error!(
                serve_port,
                "talia may still be open to the internet: {why}, and its Tailscale Serve route \
                 could not be taken down. It is tried again; `tailscale serve \
                 --https={serve_port} --set-path=/ off` does it by hand"
            );
        } else {
            tracing::warn!(serve_port, "Tailscale Serve is taken down: {why}");
        }
    }

    /// Whether the route is up; None for an install that fails the same way
    /// every time.
    async fn publish(&mut self) -> Option<bool> {
        let (local_port, serve_port) = (self.publication.local_port, self.publication.serve_port);
        let holder = self.holder().await;
        let holder = match holder {
            Ok(RootHolder::Other) => {
                tracing::warn!(
                    local_port,
                    serve_port,
                    "Tailscale Serve left off; its port already serves another server or app"
                );
                return Some(false);
            }
            Err(Closed::Unread(error)) => {
                tracing::warn!(
                    local_port,
                    serve_port,
                    %error,
                    "Tailscale Serve left off; its current routes could not be read"
                );
                return Some(false);
            }
            Err(closed) => {
                let why = match closed {
                    Closed::Funnel => ON_FUNNEL,
                    Closed::Left => {
                        "the route that an earlier run left at another port is not down yet"
                    }
                    _ => FUNNEL_UNREAD,
                };
                tracing::warn!(local_port, serve_port, "Tailscale Serve left off; {why}");
                // One that a crash left is on Funnel with the port.
                if self.may_own && !matches!(closed, Closed::Left) {
                    self.give_up(why).await;
                }
                return Some(false);
            }
            Ok(holder) => holder,
        };
        let error = match self.ensure().await {
            Ok(()) => {
                tracing::info!(local_port, serve_port, "Tailscale Serve configured");
                replaced(serve_port, &holder);
                return Some(true);
            }
            Err(Unset::Held) => {
                tracing::warn!(
                    local_port,
                    serve_port,
                    "Tailscale Serve left off; the route of an earlier run may be in another \
                     network than the one Tailscale is on"
                );
                return Some(holder == RootHolder::Ours);
            }
            Err(Unset::Failed(error)) => error,
        };
        // A route an earlier run left already reaches this server. Setting it
        // again can fail, as without a Tailscale operator, while it serves.
        if holder == RootHolder::Ours {
            return Some(true);
        }
        let diagnostic = error.diagnostic().map(Diagnostic::name);
        if error.diagnostic() == Some(Diagnostic::UnsupportedTarget) {
            tracing::warn!(
                local_port,
                serve_port,
                %error,
                diagnostic,
                "Tailscale Serve left off; this Tailscale install can only proxy to localhost, \
                 not {}. Bind --host 127.0.0.1 or 0.0.0.0 instead",
                self.publication.url_host
            );
            return None;
        }
        tracing::warn!(
            local_port,
            serve_port,
            %error,
            diagnostic,
            "Failed to configure Tailscale Serve"
        );
        Some(false)
    }

    /// Takes the port when it is found empty or on a dead port, and gives it up when somebody
    /// opened it to the internet since. It is taken again once that is over.
    async fn repair(&mut self) {
        let holder = match self.holder().await {
            Ok(holder) => holder,
            Err(Closed::Funnel) if self.may_own => return self.give_up(ON_FUNNEL).await,
            Err(Closed::Unread(_) | Closed::FunnelUnread)
                if self.may_own && self.unread >= UNREAD =>
            {
                return self.give_up(FUNNEL_UNREAD).await;
            }
            Err(_) => return,
        };
        if holder == RootHolder::Ours && !left::is_settled(&self.publication) {
            // It was set before the network was known, or is back with it.
            let status = self.status().await;
            self.note(status.as_ref());
        }
        if matches!(holder, RootHolder::Nobody | RootHolder::Dead(_)) && self.ensure().await.is_ok()
        {
            replaced(self.publication.serve_port, &holder);
            tracing::info!(
                local_port = self.publication.local_port,
                serve_port = self.publication.serve_port,
                "Tailscale Serve repaired"
            );
        }
    }

    /// Turns off the root route, only while it is still this server's: another
    /// may hold it by now, or it may sit under a former name of the machine.
    /// `false` when it may still be there.
    async fn release(&self) -> bool {
        let serve_port = self.publication.serve_port;
        let left::Found { ours, tailnet } =
            left::find(self.tailscale, serve_port, &self.target).await;
        let tailnet = tailnet.as_deref();
        if ours != Some(true) {
            tracing::info!(
                serve_port,
                "Tailscale Serve left on; its root route is not known to be ours"
            );
            // Unread, the next start looks once more.
            if ours == Some(false) {
                left::forget_own(&self.publication, tailnet);
            }
            return ours.is_some();
        }
        match self.tailscale.disable_serve(serve_port).await {
            Ok(()) => {
                left::forget_own(&self.publication, tailnet);
                tracing::info!(serve_port, "Tailscale Serve disabled");
                true
            }
            Err(error) => {
                tracing::warn!(serve_port, %error, "Failed to disable Tailscale Serve");
                false
            }
        }
    }
}

/// A route that led to a port where nothing listened just then may be one the
/// person made for an app that was restarting: they are told what it was.
fn replaced(serve_port: u16, holder: &RootHolder) {
    if let RootHolder::Dead(old) = holder {
        tracing::warn!(
            serve_port,
            "Tailscale Serve replaced the route to http://{old}, where nothing answered"
        );
    }
}

/// Publishes the server until `stop`, leaving another live server's route
/// alone, taking the port once it is empty or left on a dead port, and turning
/// off on the way out only the route that is still ours. `published` is told
/// whether the start published it.
pub async fn manage(
    tailscale: &Tailscale,
    publication: Publication,
    published: oneshot::Sender<bool>,
    stop: CancellationToken,
) {
    let target = publication.target();
    let mut route = Route {
        tailscale,
        publication,
        target,
        may_own: false,
        cleared: false,
        unread: 0,
        status: None,
    };
    // Not interrupted: a publish that was cut may still have taken effect.
    let Some(up) = route.publish().await else {
        let _ = published.send(false);
        return;
    };
    let _ = published.send(up);
    // Only the wait is cut: a repair that is under way ends first, or the
    // release could look before the route it sets is there.
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            () = tailscale.clock.sleep(REPAIR) => {}
        }
        route.repair().await;
    }
    if route.may_own {
        let release = route.release();
        // macOS ends a program that takes longer to quit.
        if cfg!(target_os = "macos") {
            talia_prims::timeout(&*tailscale.clock, Duration::from_millis(750), release).await;
        } else {
            release.await;
        }
    }
}
