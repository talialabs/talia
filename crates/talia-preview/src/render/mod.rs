//! Drawing an agent's page for `html_preview` and `html_render`
//! (`htmlRender/headlessChrome.ts`). Security-relevant: how the browser is
//! started decides what a page the agent wrote can reach.
//!
//! Every render has a browser of its own, apart from the preview's tabs:
//!
//! - its profile is an empty directory made for it and removed with it, so no
//!   cookie or storage of a signed-in profile is there;
//! - the page is handed to it from memory under an origin that is nowhere, so
//!   it gets no file of this machine;
//! - all it asks of the network goes to [`proxy`], which refuses this machine
//!   and its networks;
//! - it ends by itself: [`CAPTURE_LIMIT`] or [`MEASURE_LIMIT`], after which
//!   the browser's process group is killed.

mod page;
mod proxy;

use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use talia_kernel::{PageNotDrawn, PagePicture, PageRenderer, PageToDraw};
use talia_prims::UuidSource;
use tokio::sync::Semaphore;

use self::page::{Page, PageError};
use self::proxy::Proxy;
use crate::chrome::install::WAIT;
use crate::chrome::launch::{Launch, LaunchError, Running, launch_with, sandbox_wanted};
use crate::chrome::{self, BrowserError};
use crate::feature::Shared;

const CAPTURE_LIMIT: Duration = Duration::from_secs(20);
const MEASURE_LIMIT: Duration = Duration::from_secs(6);
/// How many browsers may draw at once, and pages within one measuring.
const BROWSERS: usize = 2;
const PAGES: usize = 3;
const MAX_CAPTURE_HEIGHT: u32 = 4000;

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
    _scratch: Scratch,
}

pub(crate) struct Renderer {
    shared: Shared,
    browsers: Semaphore,
}

impl Renderer {
    pub fn new(shared: Shared) -> Self {
        Self {
            shared,
            browsers: Semaphore::new(BROWSERS),
        }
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
        };
        let browser = match launch_with(&asked, arguments(proxy.port)).await {
            Ok(browser) => browser,
            Err(LaunchError::Died { output }) => {
                return Err(match chrome::diagnose(executable, &output).await {
                    BrowserError::Failed(_) => because("the browser exited unexpectedly"),
                    host => Failure::Host(host),
                });
            }
            Err(LaunchError::Spawn(_)) => return Err(because("the browser could not be started")),
        };
        Ok(Drawing {
            browser,
            proxy,
            _scratch: scratch,
        })
    }

    async fn draw(
        &self,
        executable: &Path,
        page: &PageToDraw,
        width: u32,
        light: bool,
    ) -> Result<PagePicture, Failure> {
        let drawing = self.start(executable).await?;
        let connection = &drawing.browser.connection;
        let context = page::context(connection).await?;
        let body: Arc<str> = STANDARD.encode(&page.html).into();
        let appearance = if light { "light" } else { "dark" };
        let mut shown = Page::open(connection, &context, body, width, appearance).await?;
        let content_height = shown.load(&page.fragment).await?;
        let captured_height = content_height.clamp(1, MAX_CAPTURE_HEIGHT);
        let png = shown.screenshot(width, captured_height).await?;
        let mut console = shown.console();
        for (host, address) in drawing.proxy.fake_ip_hosts() {
            console.push(page::warning(format!(
                "DNS returned blocked 198.18.0.0/15 addresses, which may come from Clash or Mihomo fake-IP DNS. Inline the resource, add its host to fake-ip-filter, or switch DNS to redir-host. Affected host: {host} ({address})"
            )));
        }
        drawing.browser.close().await;
        Ok(PagePicture {
            png,
            content_height,
            captured_height,
            console,
        })
    }

    /// A fresh load for each width, since a page may lay itself out only then.
    async fn measure(
        &self,
        executable: &Path,
        page: &PageToDraw,
        widths: &[u32],
    ) -> Result<Vec<(u32, u32)>, Failure> {
        let drawing = self.start(executable).await?;
        let connection = &drawing.browser.connection;
        let context = page::context(connection).await?;
        let body: Arc<str> = STANDARD.encode(&page.html).into();
        let mut pages = Vec::with_capacity(widths.len());
        for &width in widths {
            let (body, context) = (Arc::clone(&body), context.as_str());
            pages.push(async move {
                let mut shown = Page::open(connection, context, body, width, "dark").await?;
                let height = shown.load(&page.fragment).await;
                shown.close().await;
                Ok::<_, PageError>((width, height?))
            });
        }
        let mut heights: Vec<(u32, u32)> = stream::iter(pages)
            .buffer_unordered(PAGES)
            .try_collect()
            .await?;
        heights.sort_unstable();
        drawing.browser.close().await;
        Ok(heights)
    }
}

#[async_trait]
impl PageRenderer for Renderer {
    async fn picture(
        &self,
        page: PageToDraw,
        width: u32,
        light: bool,
    ) -> Result<PagePicture, PageNotDrawn> {
        let not_drawn = |failure: Failure| PageNotDrawn(failure.to_string());
        let installer = self.shared.get().browser.installer();
        let executable = installer
            .executable(WAIT)
            .await
            .map_err(|error| not_drawn(Failure::Host(error)))?;
        let _turn = self.browsers.acquire().await;
        let drawn = self.draw(&executable, &page, width, light);
        let drawn = tokio::time::timeout(CAPTURE_LIMIT, drawn).await;
        let late = || because("the page did not finish loading within 20 seconds");
        drawn.unwrap_or_else(|_| Err(late())).map_err(not_drawn)
    }

    async fn heights(&self, page: PageToDraw, widths: &[u32]) -> Option<Vec<(u32, u32)>> {
        // Nothing is downloaded to publish a page.
        let executable = self.shared.get().browser.installer().installed()?;
        let measured = tokio::time::timeout(MEASURE_LIMIT, async {
            let _turn = self.browsers.acquire().await;
            self.measure(&executable, &page, widths).await
        });
        let late = |_| Err(because("measuring took longer than 6 seconds"));
        match measured.await.unwrap_or_else(late) {
            Ok(heights) => Some(heights),
            Err(error) => {
                tracing::warn!(%error, "could not measure an HTML render; publishing it without heights");
                None
            }
        }
    }
}
