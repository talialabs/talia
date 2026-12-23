//! What `talia update` shows while it works (upstream's `cli/updateProgress.ts`,
//! which `tests/upstream/update.mjs` records).

use std::sync::Arc;
use std::time::Duration;

use talia_prims::Clock;

use crate::Around;

/// The terminal that the progress goes to.
#[derive(Clone, Copy, Debug)]
pub struct Terminal {
    pub columns: usize,
    pub color: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Download,
    Verify,
    Extract,
    Validate,
}

pub(crate) struct Progress {
    write: fn(&str),
    /// None: a file or a pipe, which gets whole lines.
    terminal: Option<Terminal>,
    clock: Arc<dyn Clock>,
    stage: Option<Stage>,
    last_draw: Option<Duration>,
    line_open: bool,
    download_line: bool,
}

/// How often the bar moves at most.
const DRAWN: Duration = Duration::from_millis(100);

/// `(bytes / 1024 / 1024).toFixed(1)`.
fn megabytes(bytes: u64) -> String {
    let tenths = (u128::from(bytes) * 10 + (1 << 19)) >> 20;
    format!("{}.{}", tenths / 10, tenths % 10)
}

impl Progress {
    pub(crate) fn new(around: &Around) -> Self {
        Self {
            write: around.write,
            terminal: around.terminal,
            clock: Arc::clone(&around.clock),
            stage: None,
            last_draw: None,
            line_open: false,
            download_line: false,
        }
    }

    fn style(&self, code: u8, text: &str) -> String {
        match self.terminal {
            Some(Terminal { color: true, .. }) => format!("\x1b[{code}m{text}\x1b[0m"),
            _ => text.to_owned(),
        }
    }

    /// Ends the line that is being drawn.
    pub(crate) fn finish(&mut self) {
        if self.line_open {
            (self.write)(if self.download_line {
                "\n"
            } else {
                "\r\x1b[2K"
            });
        }
        self.line_open = false;
    }

    pub(crate) fn status(&mut self, message: &str) {
        self.finish();
        let line = format!("  {message}");
        match self.terminal {
            Some(terminal) => {
                let line: String = line.chars().take(columns(terminal) - 1).collect();
                (self.write)(&format!("\r\x1b[2K{}", self.style(2, &line)));
                self.line_open = true;
            }
            None => (self.write)(&format!("{line}\n")),
        }
        self.download_line = false;
    }

    pub(crate) fn heading(&mut self, message: &str, detail: &str) {
        self.finish();
        let mut line = format!("  {}", self.style(2, message));
        if !detail.is_empty() {
            line.push_str(&format!(" {}", self.style(1, detail)));
        }
        (self.write)(&format!("{line}\n\n"));
    }

    pub(crate) fn success(&mut self, message: &str) {
        self.finish();
        (self.write)(&format!("  {}\n\n", self.style(32, message)));
    }

    pub(crate) fn stage(&mut self, stage: Stage) {
        if self.stage == Some(stage) {
            return;
        }
        self.stage = Some(stage);
        self.status(match stage {
            Stage::Download => "Downloading...",
            Stage::Verify => "Verifying the download...",
            Stage::Extract => "Extracting talia...",
            Stage::Validate => "Checking the new version...",
        });
    }

    pub(crate) fn download(&mut self, received: u64, total: u64) {
        self.stage(Stage::Download);
        let Some(terminal) = self.terminal else {
            return;
        };
        let now = self.clock.monotonic();
        let is_early = self
            .last_draw
            .is_some_and(|last| now.saturating_sub(last) < DRAWN);
        if is_early && received != total {
            return;
        }
        self.last_draw = Some(now);
        let columns = columns(terminal);
        let mut line = if columns >= 32 {
            format!(
                "  {}  {} MB",
                self.style(2, "Downloading"),
                megabytes(received)
            )
        } else {
            let line = format!("  {} MB", megabytes(received));
            line.chars().take(columns - 1).collect()
        };
        if total > 0 && columns >= 9 {
            let part = u128::from(received) * 100 / u128::from(total);
            let percent = usize::try_from(part).unwrap_or(100).min(100);
            let width = (columns.max(11) - 10).min(32);
            let filled = percent * width / 100;
            line = format!(
                "  {}{} {percent:>3}%",
                self.style(94, &"■".repeat(filled)),
                self.style(2, &"·".repeat(width - filled)),
            );
            if columns >= 68 {
                let size = format!("{} / {} MB", megabytes(received), megabytes(total));
                line.push_str(&format!("  {}", self.style(2, &size)));
            }
        }
        (self.write)(&format!("\r\x1b[2K{line}"));
        self.line_open = true;
        self.download_line = true;
    }
}

/// A terminal that says 0 has not said it.
fn columns(terminal: Terminal) -> usize {
    match terminal.columns {
        0 => 80,
        columns => columns,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::sync::Mutex;

    use serde_json::Value;
    use talia_prims::clock::Sleep;

    use super::*;

    thread_local! {
        static WRITTEN: RefCell<String> = const { RefCell::new(String::new()) };
    }

    struct Set(Mutex<Duration>);

    impl Clock for Set {
        fn now_millis(&self) -> i64 {
            0
        }

        fn monotonic(&self) -> Duration {
            *self.0.lock().unwrap()
        }

        fn sleep(&self, _: Duration) -> Sleep {
            Box::pin(std::future::pending())
        }
    }

    #[test]
    fn it_is_drawn_as_upstreams() {
        let recorded: Value =
            serde_json::from_str(include_str!("../tests/upstream/update.json")).unwrap();
        for case in recorded["progress"].as_array().unwrap() {
            let clock = Arc::new(Set(Mutex::default()));
            let number = |value: &Value| value.as_u64().unwrap();
            let mut progress = Progress {
                write: |text| WRITTEN.with_borrow_mut(|written| written.push_str(text)),
                terminal: case["columns"].as_u64().map(|columns| Terminal {
                    columns: usize::try_from(columns).unwrap(),
                    color: case["color"] == true,
                }),
                clock: Arc::clone(&clock) as Arc<dyn Clock>,
                stage: None,
                last_draw: None,
                line_open: false,
                download_line: false,
            };
            for step in case["steps"].as_array().unwrap() {
                let text = |index: usize| step[index].as_str().unwrap_or_default();
                match text(0) {
                    "at" => *clock.0.lock().unwrap() = Duration::from_millis(number(&step[1])),
                    "status" => progress.status(text(1)),
                    "heading" => progress.heading(text(1), text(2)),
                    "success" => progress.success(text(1)),
                    "finish" => progress.finish(),
                    "download" => progress.download(number(&step[1]), number(&step[2])),
                    "verify" => progress.stage(Stage::Verify),
                    other => panic!("{other}"),
                }
            }
            assert_eq!(WRITTEN.take(), case["written"], "{case}");
        }
    }
}
