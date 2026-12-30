//! What each frame costs, and what on: a line for every frame in the file that `TALIA_FRAMES` names. Without that variable
//! nothing of this runs. `scripts/scroll-frames` plays a scene with it, without a window.
//!
//! The time of a stage is without the stages inside it, in microseconds of the wall clock on the window's thread.
//! `views` is how often the view was made for that frame.
//! `TALIA_WRITES=1`: the agent of the scene writes on meanwhile, a few words every sixth frame.
//! `TALIA_PAGE=100`: the page before what the scene has loaded comes after frame 100.

use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::time::Instant;

use rune::{App as Host, FrameStage, StageBoundary};

use crate::app::App;
use crate::scroll_scenes::{page_comes, write_on};

#[derive(Default)]
struct Frame {
    spent: Vec<(FrameStage, f64)>,
    /// Of work between two frames, which counts for the one that follows.
    ahead: Vec<(FrameStage, f64)>,
    /// What runs now is such work.
    between: bool,
    /// The stages that are open, the innermost last.
    open: Vec<FrameStage>,
    since: Option<Instant>,
    views: u32,
}

impl Frame {
    /// What went by since the last boundary was the innermost open stage's.
    fn passed(&mut self, at: Instant) {
        let since = self.since.replace(at);
        let (Some(stage), Some(since)) = (self.open.last().copied(), since) else {
            return;
        };
        let spent = at.saturating_duration_since(since).as_secs_f64() * 1e6;
        let all = if self.between {
            &mut self.ahead
        } else {
            &mut self.spent
        };
        match all.iter_mut().find(|(one, _)| *one == stage) {
            Some((_, sum)) => *sum += spent,
            None => all.push((stage, spent)),
        }
    }

    fn line(&mut self, number: u64) -> String {
        let spent = std::mem::replace(&mut self.spent, std::mem::take(&mut self.ahead));
        let stages: Vec<_> = { spent.iter() }
            .map(|(stage, us)| format!("\"{stage:?}\":{us:.1}"))
            .collect();
        let views = std::mem::take(&mut self.views);
        format!(
            "{{\"frame\":{number},\"views\":{views},{}}}",
            stages.join(",")
        )
    }
}

/// The host with a look at its frames, when somebody asks for that.
pub(crate) fn recorded(host: Host<App>) -> Host<App> {
    let Some(path) = std::env::var_os("TALIA_FRAMES") else {
        return host;
    };
    let Ok(file) = File::create(&path) else {
        eprintln!("talia: no file at {}", path.display());
        return host;
    };
    let mut out = BufWriter::new(file);
    let writes = std::env::var_os("TALIA_WRITES").is_some();
    let page = std::env::var("TALIA_PAGE").ok();
    let page: Option<u64> = page.and_then(|frame| frame.parse().ok());
    let handle = host.handle();
    let (mut frame, mut number, mut current) = (Frame::default(), 0, None);
    host.on_frame_stage(move |event| {
        if event.seq().is_some() && event.seq() != current {
            if current.is_some() {
                let written = writeln!(out, "{}", frame.line(number));
                if let Err(error) = written.and_then(|()| out.flush()) {
                    eprintln!("talia: {error}");
                }
                number += 1;
                if writes && number % 6 == 0 {
                    let count = usize::try_from(number).unwrap_or(0);
                    handle.update(move |app, _| write_on(app, count));
                }
                if page == Some(number) {
                    handle.update(|app, _| page_comes(app));
                }
            }
            current = event.seq();
        }
        if frame.open.is_empty() {
            frame.between = event.seq().is_none();
        }
        frame.passed(event.at());
        match event.boundary() {
            StageBoundary::Begin => {
                frame.views += u32::from(event.stage() == FrameStage::View);
                frame.open.push(event.stage());
            }
            StageBoundary::End => {
                frame.open.pop();
            }
        }
    })
}
