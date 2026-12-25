//! Asks a process of its own ([`crate::child`]) for a page's picture or its heights.

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use talia_app::{Feature, Registry};
use talia_kernel::{Env, PageMessage, PageNotDrawn, PagePicture, PageRenderer, PageToDraw};
use talia_prims::{Clock, timeout};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::child::{self, Answer, Ask};
use crate::look;

/// Upstream's limits. Waiting for a place counts for the heights: showing a page does not wait
/// long.
const PICTURE_LIMIT: Duration = Duration::from_secs(20);
const HEIGHTS_LIMIT: Duration = Duration::from_secs(6);
/// How many pages are drawn at once.
const DRAWING: usize = 2;
/// A picture of 1600 by 4000 is at most about 34 MB in base64.
const LONGEST_ANSWER: u64 = 64 * 1024 * 1024;
/// Where the system's fonts are looked for. The child gets nothing else of the environment.
const FONT_PLACES: [&str; 5] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "FONTCONFIG_FILE",
    "FONTCONFIG_PATH",
];

/// The program that draws one page.
#[derive(Debug, Clone)]
pub struct Program {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl Default for Program {
    /// This program, which has to answer [`child::COMMAND`] with [`child::run`].
    fn default() -> Self {
        // On Linux the name of the running program itself, which holds when an update has
        // replaced its file.
        let program = if cfg!(target_os = "linux") {
            PathBuf::from("/proc/self/exe")
        } else {
            std::env::current_exe().unwrap_or_default()
        };
        Self {
            program,
            args: vec![child::COMMAND.into()],
        }
    }
}

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error("the server is stopping")]
    Stopping,
    #[error("it did not finish within {} seconds", .0.as_secs())]
    Late(Duration),
    #[error("the process that draws it could not be started")]
    Start,
    /// A limit on its memory or time, or a fault.
    #[error("it took more memory or time than a page may, or drawing it failed")]
    Ended,
    #[error("{0}")]
    Refused(String),
}

pub struct Drawer {
    /// Asked when a page is drawn: a feature has none before all have registered.
    clock: Box<dyn Fn() -> Arc<dyn Clock> + Send + Sync>,
    program: Program,
    places: Semaphore,
    stopping: CancellationToken,
}

impl Drawer {
    #[must_use]
    pub fn new(
        clock: impl Fn() -> Arc<dyn Clock> + Send + Sync + 'static,
        program: Program,
    ) -> Self {
        Self {
            clock: Box::new(clock),
            program,
            places: Semaphore::new(DRAWING),
            stopping: CancellationToken::new(),
        }
    }

    /// Ends what is being drawn, and draws no more.
    pub fn stop(&self) {
        self.stopping.cancel();
    }

    /// Dropping the call kills the process.
    async fn draw(&self, ask: &Ask) -> Result<Answer, Failure> {
        let asked = serde_json::to_vec(ask).map_err(|_| Failure::Ended)?;
        let mut command = Command::new(&self.program.program);
        command
            .args(&self.program.args)
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        for name in FONT_PLACES {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command.spawn().map_err(|_| Failure::Start)?;
        let (Some(mut to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(Failure::Start);
        };
        let ask = async move {
            // One that ended before it read everything says so with its status.
            let _ = to.write_all(&asked).await;
        };
        let answer = async {
            let mut answer = Vec::new();
            let read = from.take(LONGEST_ANSWER + 1).read_to_end(&mut answer).await;
            read.map(|_| answer)
        };
        let ((), answer) = tokio::join!(ask, answer);
        let answer = answer.map_err(|_| Failure::Ended)?;
        if answer.len() as u64 > LONGEST_ANSWER {
            return Err(Failure::Ended);
        }
        let status = child.wait().await.map_err(|_| Failure::Ended)?;
        match status.code() {
            Some(0) => serde_json::from_slice(&answer).map_err(|_| Failure::Ended),
            Some(code) if code == i32::from(child::REFUSED) => Err(Failure::Refused(
                String::from_utf8_lossy(&answer).into_owned(),
            )),
            _ => Err(Failure::Ended),
        }
    }

    async fn within<T>(
        &self,
        limit: Duration,
        work: impl Future<Output = Result<T, Failure>>,
    ) -> Result<T, Failure> {
        let clock = (self.clock)();
        let work = timeout(clock.as_ref(), limit, work);
        let done = self.stopping.run_until_cancelled(work).await;
        done.ok_or(Failure::Stopping)?.ok_or(Failure::Late(limit))?
    }

    async fn place(&self) -> Result<tokio::sync::SemaphorePermit<'_>, Failure> {
        let place = self.stopping.run_until_cancelled(self.places.acquire());
        let place = place.await.ok_or(Failure::Stopping)?;
        place.map_err(|_| Failure::Stopping)
    }

    async fn drawn(&self, ask: &Ask) -> Result<PagePicture, Failure> {
        let _place = self.place().await?;
        let answer = self.within(PICTURE_LIMIT, self.draw(ask)).await?;
        let console = answer.console.into_iter().map(|(level, text)| PageMessage {
            level: match level.as_str() {
                "error" => "error",
                "warning" => "warning",
                "info" => "info",
                _ => "log",
            },
            text,
        });
        Ok(PagePicture {
            png: answer.png,
            content_height: answer.heights.first().map_or(0, |(_, height)| *height),
            captured_height: answer.captured,
            console: console.collect(),
        })
    }
}

#[async_trait]
impl PageRenderer for Drawer {
    async fn picture(
        &self,
        page: PageToDraw,
        width: u32,
        light: bool,
    ) -> Result<PagePicture, PageNotDrawn> {
        let ask = Ask {
            html: page.html,
            variables: look::variables(&page.fragment),
            dark: !light,
            widths: vec![width],
            picture: true,
        };
        let drawn = self.drawn(&ask).await;
        drawn.map_err(|why| PageNotDrawn(format!("The page could not be drawn: {why}.")))
    }

    async fn heights(&self, page: PageToDraw, widths: &[u32]) -> Option<Vec<(u32, u32)>> {
        let ask = Ask {
            html: page.html,
            variables: look::variables(&page.fragment),
            dark: true,
            widths: widths.to_vec(),
            picture: false,
        };
        let measured = self.within(HEIGHTS_LIMIT, async {
            let _place = self.place().await?;
            self.draw(&ask).await
        });
        match measured.await {
            Ok(answer) => Some(answer.heights),
            // Why may hold words of the page's.
            Err(Failure::Refused(_)) => None,
            Err(error) => {
                tracing::warn!(%error, "could not measure a page; it is shown without heights");
                None
            }
        }
    }
}

/// `html_preview`'s picture and `html_render`'s heights.
#[derive(Debug, Default)]
pub struct PagesFeature {
    pub program: Program,
}

impl Feature for PagesFeature {
    fn name(&self) -> &'static str {
        "pages"
    }

    fn register(&self, app: &mut Registry) {
        let env = app.needs::<Env>();
        let clock = move || Arc::clone(&env.get().clock);
        let drawer = Arc::new(Drawer::new(clock, self.program.clone()));
        app.provides::<dyn PageRenderer>(drawer.clone());
        app.on_stop(move || {
            let drawer = Arc::clone(&drawer);
            async move {
                drawer.stop();
                Ok(())
            }
        });
    }
}
