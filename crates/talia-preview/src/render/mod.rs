//! The browser an MCP app runs in for the native app ([`live`]), started as upstream starts the
//! one it draws agents' pages with (`htmlRender/headlessChrome.ts`; talia draws those without a
//! browser: talia-pages). Security-relevant: how the browser is started decides what an app can
//! reach.
//!
//! Every app has a browser of its own, apart from the preview's tabs:
//!
//! - its profile is an empty directory made for it and removed with it, so no
//!   cookie or storage of a signed-in profile is there;
//! - the page is handed to it from memory under an origin that is nowhere, so
//!   it gets no file of this machine;
//! - all it asks of the network goes to [`proxy`], which refuses this machine
//!   and its networks;
//! - it ends by itself, and with the server, after which the browser's process group is killed;
//! - what it can make this process hold is bounded: one message of the browser
//!   ([`LONGEST_MESSAGE`]) and the answers with the page ([`page`]).

mod live;
mod page;
mod proxy;
#[cfg(all(test, target_os = "linux"))]
mod tests;

use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_agent_scope::AgentScopes;
use talia_prims::UuidSource;

pub(crate) use self::live::{LivePages, PATH as LIVE_PATH};
use self::page::PageError;
use self::proxy::Proxy;
use crate::chrome::launch::{Launch, LaunchError, Running, launch_with, sandbox_wanted};
use crate::chrome::{self, BrowserError};
use crate::feature::Shared;

const CAPTURE_LIMIT: Duration = Duration::from_secs(20);
/// The most one message of the browser may hold.
const LONGEST_MESSAGE: u64 = 64 * 1024 * 1024;
/// How long the browser may take to close, after the limit of the render.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);

/// What upstream starts its drawing browser with.
fn arguments(proxy_port: u16) -> [String; 12] {
    [
        "--headless=new",
        "--remote-debugging-pipe",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-gpu",
        "--hide-scrollbars",
        "--mute-audio",
        "--block-new-web-contents",
        &format!("--proxy-server=socks5://127.0.0.1:{proxy_port}"),
        // Loopback would otherwise pass the proxy by.
        "--proxy-bypass-list=<-loopback>",
        // WebRTC would otherwise send UDP, which no proxy carries.
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "about:blank",
    ]
    .map(str::to_owned)
}

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("Headless Chrome could not render the page: {0}.")]
    Render(String),
    #[error(transparent)]
    Host(BrowserError),
}

fn because(reason: impl ToString) -> Failure {
    Failure::Render(reason.to_string())
}

impl From<PageError> for Failure {
    fn from(error: PageError) -> Self {
        because(error)
    }
}

/// The drawing browser's folder, gone when the render is.
struct Scratch(PathBuf);

impl Scratch {
    fn new(uuids: &dyn UuidSource) -> io::Result<Self> {
        let temp = std::env::temp_dir();
        let mut taken = io::Error::from(io::ErrorKind::AlreadyExists);
        for _ in 0..8 {
            let name = format!("talia-html-preview-{}-{}", std::process::id(), uuids.v4());
            let path = temp.join(name);
            // Made here or not at all, and for this user only.
            match std::fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => taken = error,
                Err(error) => return Err(error),
            }
        }
        Err(taken)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A process just killed may still be writing its last file.
        for _ in 0..5 {
            match std::fs::remove_dir_all(&self.0) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => return,
            }
        }
        tracing::warn!("a page's browser folder was left behind");
    }
}

/// A started browser. The fields are dropped in this order: the browser is
/// killed before its proxy and its folder go.
struct Drawing {
    browser: Running,
    proxy: Proxy,
    scratch: Scratch,
}

impl Drawing {
    /// Ends the browser, then removes its folder away from the async threads.
    /// A render that is dropped instead does both in [`Drop`].
    async fn finish(self) {
        self.browser.close_within(CLOSE_LIMIT).await;
        let Self {
            browser,
            proxy,
            scratch,
        } = self;
        drop(browser);
        drop(proxy);
        // A thread that could not do it has dropped the folder all the same.
        let _ = tokio::task::spawn_blocking(move || drop(scratch)).await;
    }
}

pub(crate) struct Renderer {
    shared: Shared,
}

impl Renderer {
    pub fn new(shared: Shared) -> Self {
        Self { shared }
    }

    async fn start(&self, executable: &Path) -> Result<Drawing, Failure> {
        let services = self.shared.get();
        let environment = services.browser.environment();
        let scratch = Scratch::new(services.uuids.as_ref())
            .map_err(|_| because("a temporary directory could not be created"))?;
        let proxy = Proxy::start()
            .await
            .map_err(|_| because("the preview proxy could not start"))?;
        let asked = Launch {
            executable: executable.to_owned(),
            user_data_dir: scratch.path().join("profile"),
            sandbox: sandbox_wanted(environment),
            environment: environment.to_vec(),
            user_agent: None,
            // As upstream: it is there for one picture.
            scopes: AgentScopes::default(),
        };
        let browser = launch_with(&asked, arguments(proxy.port), LONGEST_MESSAGE).await;
        let browser = match browser {
            Ok(browser) => browser,
            Err(LaunchError::Died { output }) => {
                let setup = services.browser.setup_command();
                return Err(match chrome::diagnose(executable, &output, setup).await {
                    BrowserError::Failed(_) => because("the browser exited unexpectedly"),
                    host => Failure::Host(host),
                });
            }
            Err(LaunchError::Spawn(_)) => return Err(because("the browser could not be started")),
        };
        Ok(Drawing {
            browser,
            proxy,
            scratch,
        })
    }
}
