//! The `tailscale` program (upstream's `packages/tailscale/src/tailscale.ts`):
//! what it says of this machine, publishing a server with Tailscale Serve, and
//! asking whether the address it gives answers as this server.
//!
//! **What gives access**: [`Tailscale::ensure_serve`] makes a server reachable
//! from the tailnet over https. [`serve::manage`] calls it only for a port that
//! is empty, dead or already this server's, and takes down only a route that
//! still leads here.

mod command;
mod left;
mod look;
pub mod parse;
pub mod policy;
mod probe;
pub mod serve;
mod serving;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use talia_prims::Clock;

pub use command::{Diagnostic, Error};
pub use left::{clear, clear_until};
pub use look::{Look, look};
pub use probe::{Answerer, answers_as, who_answers};
pub use serving::Serving;

/// `DEFAULT_TAILSCALE_SERVE_PORT`.
pub const DEFAULT_SERVE_PORT: u16 = 443;

/// `TAILSCALE_STATUS_TIMEOUT`.
const STATUS_TIMEOUT: Duration = Duration::from_millis(3_500);
/// `TAILSCALE_SERVE_TIMEOUT`.
const SERVE_TIMEOUT: Duration = Duration::from_secs(10);

/// The program, and the time it is given.
#[derive(Clone)]
pub struct Tailscale {
    program: PathBuf,
    pub(crate) clock: Arc<dyn Clock>,
    /// The former names of the machine that the log has named.
    told: Arc<Mutex<HashSet<String>>>,
}

impl Tailscale {
    /// `tailscale` as `PATH` has it.
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::with_program(PathBuf::from("tailscale"), clock)
    }

    /// Another program in its place.
    #[must_use]
    pub fn with_program(program: PathBuf, clock: Arc<dyn Clock>) -> Self {
        let told = Arc::default();
        Self {
            program,
            clock,
            told,
        }
    }

    async fn output(
        &self,
        subcommand: &'static str,
        arguments: &[String],
        limit: Duration,
    ) -> Result<String, Error> {
        command::run(&*self.clock, &self.program, subcommand, arguments, limit).await
    }

    /// `tailscale status --json`, without the other machines: on a large
    /// tailnet that list alone can outlast the limit.
    pub async fn status(&self) -> Result<parse::Status, Error> {
        let arguments = ["status", "--json", "--peers=false"].map(str::to_owned);
        let text = match self.output("status", &arguments, STATUS_TIMEOUT).await {
            // A program from before the option says so and ends; no pattern of
            // ours knows the words.
            Err(Error::Exit {
                diagnostic: None | Some(Diagnostic::Unknown),
                ..
            }) => {
                let plain = &arguments[..2];
                self.output("status", plain, STATUS_TIMEOUT).await?
            }
            said => said?,
        };
        parse::status(&text).ok_or(Error::Status)
    }

    /// `ensureTailscaleServe`: publishes `http://<url_host>:<local_port>` on
    /// the https port `serve_port`.
    pub async fn ensure_serve(
        &self,
        url_host: &str,
        local_port: u16,
        serve_port: u16,
    ) -> Result<(), Error> {
        let status = self.status().await.ok();
        self.serve(status.as_ref(), url_host, local_port, serve_port)
            .await
    }

    /// [`Self::ensure_serve`] for one that has asked for the status already.
    async fn serve(
        &self,
        status: Option<&parse::Status>,
        url_host: &str,
        local_port: u16,
        serve_port: u16,
    ) -> Result<(), Error> {
        // Without the capability `tailscale serve` prints a notice and exits
        // 0, or blocks on it, having configured nothing either way.
        if status.is_some_and(|status| status.https_serve_enabled == Some(false)) {
            return Err(Error::HttpsDisabled);
        }
        let arguments = [
            "serve".to_owned(),
            "--bg".to_owned(),
            format!("--https={serve_port}"),
            format!("http://{url_host}:{local_port}"),
        ];
        self.output("serve", &arguments, SERVE_TIMEOUT).await?;
        Ok(())
    }

    /// `disableTailscaleServe`: removes the handler at the root of
    /// `serve_port`, and no other one of that port.
    pub async fn disable_serve(&self, serve_port: u16) -> Result<(), Error> {
        let arguments = [
            "serve".to_owned(),
            format!("--https={serve_port}"),
            "--set-path=/".to_owned(),
            "off".to_owned(),
        ];
        self.output("serve", &arguments, SERVE_TIMEOUT).await?;
        Ok(())
    }

    async fn serve_status(&self) -> Result<String, Error> {
        let arguments = ["serve", "status", "--json"].map(str::to_owned);
        self.output("serve", &arguments, SERVE_TIMEOUT).await
    }

    /// Whether Funnel puts `name`'s https port `serve_port` on the public
    /// internet. talia never switches Funnel on; a person may have.
    pub async fn funnel_on(&self, name: &str, serve_port: u16) -> Result<bool, Error> {
        let text = self.serve_status().await?;
        parse::funnel_on(&text, &format!("{name}:{serve_port}")).ok_or(Error::Status)
    }

    /// `readTailscaleServeRootHolder`: a route of ours counts only under the name
    /// the machine has now. One under a former name serves nobody, so where it is
    /// alone the port is [`RootHolder::Nobody`]'s. Upstream still takes it for
    /// ours where another, live or dead, holds the port, and overwrites a live
    /// one. Where the name cannot be had, a route of ours alone counts;
    /// [`Error::Unnamed`] if there is another and `tailscale status` fails.
    pub async fn root_holder(
        &self,
        serve_port: u16,
        target: &parse::Target,
    ) -> Result<RootHolder, Error> {
        let text = self.serve_status().await?;
        Ok(self.holder_in(&text, serve_port, target).await?.0)
    }

    /// The same, whether Funnel is on for the port (None if that cannot be
    /// read), and the status if it was asked for.
    async fn port(
        &self,
        serve_port: u16,
        target: &parse::Target,
    ) -> Result<(RootHolder, Option<bool>, Option<parse::Status>), Error> {
        let text = self.serve_status().await?;
        let funnel = parse::funnel_on_port(&text, serve_port);
        let (holder, status) = self.holder_in(&text, serve_port, target).await?;
        Ok((holder, funnel, status))
    }

    async fn holder_in(
        &self,
        text: &str,
        serve_port: u16,
        target: &parse::Target,
    ) -> Result<(RootHolder, Option<parse::Status>), Error> {
        let holders = parse::root_holders(text, serve_port, target).ok_or(Error::Status)?;
        if holders.is_empty() {
            return Ok((RootHolder::Nobody, None));
        }
        let mut dead = Vec::new();
        let (mut ours, mut taken) = (false, false);
        for holder in &holders {
            match holder {
                parse::Holder::Ours => ours = true,
                parse::Holder::Other => taken = true,
                parse::Holder::Loopback { host, port } => {
                    if self.listens(host, *port).await {
                        taken = true;
                        continue;
                    }
                    let host = if host.contains(':') {
                        format!("[{host}]")
                    } else {
                        host.clone()
                    };
                    dead.push(format!("{host}:{port}"));
                }
            }
        }
        let mut status = None;
        if ours {
            status = self.status().await.ok();
            let name = status.as_ref().and_then(|it| it.magic_dns_name.as_deref());
            match name {
                Some(name) => {
                    let (current, former): (Vec<_>, Vec<_>) = our_names(text, serve_port, target)
                        .into_iter()
                        .partition(|host| host.eq_ignore_ascii_case(name));
                    self.tell_former(serve_port, former);
                    if !current.is_empty() {
                        return Ok((RootHolder::Ours, status));
                    }
                }
                None if !taken && dead.is_empty() => return Ok((RootHolder::Ours, status)),
                None if status.is_none() => return Err(Error::Unnamed),
                None => {}
            }
        }
        let holder = if taken {
            RootHolder::Other
        } else if dead.is_empty() {
            RootHolder::Nobody
        } else {
            RootHolder::Dead(dead.join(", "))
        };
        Ok((holder, status))
    }

    /// Says once of each route of ours that a former name of the machine left.
    fn tell_former(&self, serve_port: u16, names: Vec<String>) {
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        for name in names {
            if told.insert(name.clone()) {
                tracing::warn!(
                    serve_port,
                    "A Tailscale Serve route of talia's is still there under {name}, not the name \
                     this machine has now; it is left as it is"
                );
            }
        }
    }

    /// `NetService.hasListenerOnHost`.
    async fn listens(&self, host: &str, port: u16) -> bool {
        let connect = tokio::net::TcpStream::connect((host, port));
        let limit = Duration::from_millis(250);
        matches!(
            talia_prims::timeout(&*self.clock, limit, connect).await,
            Some(Ok(_))
        )
    }

    /// The https address under which this server answers, if Tailscale Serve
    /// publishes it: `DirectEndpoints.resolve`'s tailnet entry, as an origin.
    pub async fn served_origin(&self, serve_port: u16, environment_id: &str) -> Option<String> {
        // `TAILSCALE_ENDPOINT_TIMEOUT`.
        let asked = async {
            let name = self.status().await.ok()?.magic_dns_name?;
            let url = parse::https_base_url(&name, serve_port)?;
            answers_as(&*self.clock, &url, environment_id)
                .await
                .then(|| url.trim_end_matches('/').to_owned())
        };
        talia_prims::timeout(&*self.clock, Duration::from_secs(3), asked).await?
    }
}

/// The names under which a route of ours sits at the root of `serve_port`. A
/// visitor uses only the one the machine has now.
fn our_names(routes: &str, serve_port: u16, target: &parse::Target) -> Vec<String> {
    let routes = parse::routes_to(routes, target).unwrap_or_default();
    let at_root = routes.into_iter().filter(|route| {
        route.serve_port == i64::from(serve_port)
            && route.mount.as_deref() == Some("/")
            && route.owner.is_none()
    });
    at_root.filter_map(|route| route.host).collect()
}

/// Who answers at the root of a Serve port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RootHolder {
    Nobody,
    Ours,
    /// Only loopback ports where nothing listens: an unclean end leaves one.
    /// Holds what they are.
    Dead(String),
    /// Another live server or app, whose route is left alone.
    Other,
}
