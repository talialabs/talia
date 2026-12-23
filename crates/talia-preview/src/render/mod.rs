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
//! - it ends by itself: [`CAPTURE_LIMIT`] or [`MEASURE_LIMIT`], and with the
//!   server, after which the browser's process group is killed;
//! - what it can make this process hold is bounded: one message of the browser
//!   ([`LONGEST_MESSAGE`]) and the answers with the page ([`page`]).

mod live;
mod page;
mod picture_route;
mod proxy;
#[cfg(all(test, target_os = "linux"))]
mod tests;

use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use talia_agent_scope::AgentScopes;
use talia_kernel::{PageNotDrawn, PagePicture, PageRenderer, PageToDraw};
use talia_prims::UuidSource;
use tokio::sync::Semaphore;
use tokio::time::Instant;

pub(crate) use self::live::{LivePages, PATH as LIVE_PATH};
use self::page::{Page, PageError};
pub(crate) use self::picture_route::{PATH as PICTURE_PATH, Pictures};
use self::proxy::Proxy;
use crate::cdp::Encoded;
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
/// A picture of 1600 by 4000 is at most about 34 MB in base64.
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

/// The part of a page a picture shows: from `from` down, `most` pixels of it at most. With
/// `whole`, what the page puts off until it is scrolled to is fetched first, and whether it moves
/// is looked at.
#[derive(Clone, Copy)]
struct Part {
    from: u32,
    most: u32,
    whole: bool,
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

    /// Waits, but not for long, until the renders under way have ended, which
    /// they do once the server is stopping.
    pub async fn ended(&self) {
        let places = u32::try_from(BROWSERS).unwrap_or(u32::MAX);
        let all = self.browsers.acquire_many(places);
        let _ = tokio::time::timeout(CLOSE_LIMIT, all).await;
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

    /// The picture of a part of the page, and whether the page moves.
    async fn draw(
        drawing: &Drawing,
        page: &PageToDraw,
        width: u32,
        scale: u32,
        light: bool,
        Part { from, most, whole }: Part,
    ) -> Result<(PagePicture, bool), Failure> {
        let connection = &drawing.browser.connection;
        let context = page::context(connection).await?;
        let body = Encoded::of(page.html.as_bytes());
        let appearance = if light { "light" } else { "dark" };
        let mut shown = Page::open(connection, &context, body, width, scale, appearance).await?;
        let mut content_height = shown.load(&page.fragment).await?;
        if whole {
            content_height = shown.wake_lazy().await?;
        }
        let captured_height = content_height.saturating_sub(from).clamp(1, most);
        let png = shown.screenshot(width, from, captured_height).await?;
        // A picture that is not the same a moment later is of a page that moves, which a
        // viewer may want to run without being pointed at.
        let moves = whole && from == 0 && {
            shown.later().await?;
            shown.screenshot(width, from, captured_height).await? != png
        };
        let mut console = shown.console();
        for (host, address) in drawing.proxy.fake_ip_hosts() {
            console.push(page::warning(format!(
                "DNS returned blocked 198.18.0.0/15 addresses, which may come from Clash or Mihomo fake-IP DNS. Inline the resource, add its host to fake-ip-filter, or switch DNS to redir-host. Affected host: {host} ({address})"
            )));
        }
        let picture = PagePicture {
            png,
            content_height,
            captured_height,
            console,
        };
        Ok((picture, moves))
    }

    /// A fresh load for each width, since a page may lay itself out only then.
    async fn measure(
        drawing: &Drawing,
        page: &PageToDraw,
        widths: &[u32],
    ) -> Result<Vec<(u32, u32)>, Failure> {
        let connection = &drawing.browser.connection;
        let context = page::context(connection).await?;
        let body = Encoded::of(page.html.as_bytes());
        let mut pages = Vec::with_capacity(widths.len());
        for &width in widths {
            let (body, context) = (body.clone(), context.as_str());
            pages.push(async move {
                let mut shown = Page::open(connection, context, body, width, 1, "dark").await?;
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
        Ok(heights)
    }

    async fn pictured(
        &self,
        executable: &Path,
        page: PageToDraw,
        width: u32,
        scale: u32,
        light: bool,
        part: Part,
    ) -> Result<(PagePicture, bool), Failure> {
        let _turn = self.browsers.acquire().await;
        // Kept outside the limit, so that a picture that is there is not lost
        // to a browser that is slow to close.
        let mut started = None;
        let drawn = tokio::time::timeout(CAPTURE_LIMIT, async {
            let drawing = started.insert(self.start(executable).await?);
            Self::draw(drawing, &page, width, scale, light, part).await
        });
        let drawn = drawn.await;
        if let Some(drawing) = started {
            drawing.finish().await;
        }
        drawn.unwrap_or_else(|_| Err(because("the page did not finish loading within 20 seconds")))
    }

    async fn measured(
        &self,
        executable: &Path,
        page: PageToDraw,
        widths: &[u32],
    ) -> Result<Vec<(u32, u32)>, Failure> {
        // Waiting for a place counts here: publishing does not wait long.
        let late = || because("measuring took longer than 6 seconds");
        let deadline = Instant::now() + MEASURE_LIMIT;
        let turn = tokio::time::timeout_at(deadline, self.browsers.acquire());
        let _turn = turn.await.map_err(|_| late())?;
        let mut started = None;
        let measured = tokio::time::timeout_at(deadline, async {
            let drawing = started.insert(self.start(executable).await?);
            Self::measure(drawing, &page, widths).await
        });
        let measured = measured.await;
        if let Some(drawing) = started {
            drawing.finish().await;
        }
        measured.unwrap_or_else(|_| Err(late()))
    }
}

impl Renderer {
    /// [`PageRenderer::picture`] with `scale` pixels to each CSS pixel, of the `part` of the
    /// page that begins so far down and is so tall at most, by a browser that is there already.
    /// Dropping the call kills its browser.
    async fn picture_at(
        &self,
        executable: &Path,
        page: PageToDraw,
        width: u32,
        scale: u32,
        light: bool,
        part: Part,
    ) -> Result<(PagePicture, bool), PageNotDrawn> {
        let stopping = self.shared.get().stopping.clone();
        let drawn = self.pictured(executable, page, width, scale, light, part);
        let drawn = stopping.run_until_cancelled(drawn);
        let drawn = drawn.await;
        drawn
            .unwrap_or_else(|| Err(because("the server is stopping")))
            .map_err(|failure| PageNotDrawn(failure.to_string()))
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
        let services = self.shared.get();
        let installer = services.browser.installer();
        let found = services
            .stopping
            .run_until_cancelled(installer.executable(WAIT));
        let executable = found
            .await
            .unwrap_or_else(|| Err(BrowserError::Failed("the server is stopping".to_owned())))
            .map_err(|error| PageNotDrawn(Failure::Host(error).to_string()))?;
        let part = Part {
            from: 0,
            most: MAX_CAPTURE_HEIGHT,
            whole: false,
        };
        let drawn = self.picture_at(&executable, page, width, 1, light, part);
        drawn.await.map(|(picture, _)| picture)
    }

    async fn heights(&self, page: PageToDraw, widths: &[u32]) -> Option<Vec<(u32, u32)>> {
        let services = self.shared.get();
        // Nothing is downloaded to publish a page.
        let executable = services.browser.installer().installed()?;
        let measured =
            services
                .stopping
                .run_until_cancelled(self.measured(&executable, page, widths));
        match measured.await? {
            Ok(heights) => Some(heights),
            Err(error) => {
                tracing::warn!(%error, "could not measure an HTML render; publishing it without heights");
                None
            }
        }
    }
}
