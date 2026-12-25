//! The process one page is drawn in (`__draw-page`): what a page does to it ends it and not the
//! server. It takes an [`Ask`] on its standard input and writes an [`Answer`], or why there is
//! none, on its standard output.

use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use serde::{Deserialize, Serialize};
use talia_native_page::{Engine, Fonts, Look, Page, Painter, Size};

/// The first argument with which the program draws one page.
pub const COMMAND: &str = "__draw-page";

/// The exit status of a page that cannot be drawn; why is on the standard output.
pub(crate) const REFUSED: u8 = 2;
const FAILED: u8 = 1;
/// The address space it may have. The script engine sets aside more than it uses.
const MEMORY: u64 = 4 * 1024 * 1024 * 1024;
/// Processor time in seconds, for a child whose server is gone.
const PROCESSOR_SECONDS: u64 = 30;
/// A page's elements are gone through by functions that call themselves, as deep as they nest.
const STACK: usize = 64 * 1024 * 1024;
/// The tallest part of a page a picture shows, upstream's too.
const MOST_HEIGHT: u32 = 4000;
/// How long a page may still move before its picture is taken, in its own time, so that what
/// fades in or counts up is there; and in which steps.
const SETTLING: Duration = Duration::from_secs(1);
const STEP: Duration = Duration::from_millis(50);

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Ask {
    pub html: String,
    pub variables: String,
    pub dark: bool,
    pub widths: Vec<u32>,
    /// Of the first width.
    pub picture: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Answer {
    /// Width and height, for each width in turn.
    pub heights: Vec<(u32, u32)>,
    /// PNG, in base64.
    pub png: String,
    /// What the picture shows of the page's height.
    pub captured: u32,
    /// The level, and the text.
    pub console: Vec<(String, String)>,
}

/// Draws the page on standard input. What `talia` runs for [`COMMAND`].
pub fn run() -> ExitCode {
    ExitCode::from(serve(io::stdin(), io::stdout().lock()))
}

/// What [`run`] does, on other streams, with its exit status. It limits the whole process for
/// good, so only a process of its own may call it.
pub fn serve(mut input: impl Read + Send + 'static, mut output: impl Write) -> u8 {
    // Nothing of the page is read without the limits.
    if confine().is_err() {
        return FAILED;
    }
    // What a panic says could hold some of the page.
    std::panic::set_hook(Box::new(|_| {}));
    let drawn = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let mut asked = Vec::new();
            input.read_to_end(&mut asked).ok()?;
            let ask = serde_json::from_slice(&asked).ok()?;
            drop(asked);
            Some(draw(&ask, &crate::fonts::fonts()))
        });
    let (status, said) = match drawn.map(std::thread::JoinHandle::join) {
        Ok(Ok(Some(Ok(answer)))) => match serde_json::to_vec(&answer) {
            Ok(said) => (0, said),
            Err(_) => return FAILED,
        },
        Ok(Ok(Some(Err(why)))) => (REFUSED, why.into_bytes()),
        Ok(Err(_)) => (REFUSED, b"it could not be read".to_vec()),
        _ => return FAILED,
    };
    match output.write_all(&said).and_then(|()| output.flush()) {
        Ok(()) => status,
        Err(_) => FAILED,
    }
}

fn draw(ask: &Ask, fonts: &Fonts) -> Result<Answer, String> {
    let look = Look {
        dark: ask.dark,
        variables: ask.variables.clone(),
    };
    let mut engine = Engine::default();
    let mut answer = Answer::default();
    for &width in &ask.widths {
        #[expect(clippy::cast_precision_loss, reason = "a page is not that wide")]
        let size = Size {
            width: width as f32,
            scale: 1.0,
        };
        // Opened anew for each width: a page may lay itself out only then.
        let opened = Page::open(&ask.html, &look, fonts, &mut engine, size, Duration::ZERO);
        let mut page = opened.map_err(|why| why.to_string())?;
        if ask.picture {
            settle(&mut page);
            picture(&mut page, &mut answer)?;
        }
        let height = if page.height() > 0.0 {
            page.pixels().1
        } else {
            0
        };
        answer.heights.push((width, height));
        if ask.picture {
            break;
        }
    }
    Ok(answer)
}

fn settle(page: &mut Page) {
    let mut now = Duration::ZERO;
    while let Some(due) = page.wakes_at() {
        now = due.max(now + STEP);
        if now > SETTLING {
            break;
        }
        page.tick(now);
    }
}

fn picture(page: &mut Page, answer: &mut Answer) -> Result<(), String> {
    let (width, height) = page.pixels();
    answer.captured = height.min(MOST_HEIGHT);
    let mut pixels = Vec::new();
    page.paint(&mut Painter::default(), 0..answer.captured, &mut pixels);
    answer.png = png(&pixels, width, answer.captured).map_err(|_| "it has no picture")?;
    let said = page.said();
    let messages = said.messages.into_iter();
    answer.console = messages.map(|(level, text)| (level.into(), text)).collect();
    let mut add = |text: String| answer.console.push(("warning".into(), text));
    if said.omitted > 0 {
        add(format!(
            "{} more console messages were omitted.",
            said.omitted
        ));
    }
    if let Some(why) = page.lacks() {
        // A script says what failed, and may say much.
        let why: String = why.to_string();
        let why = why.lines().next().unwrap_or_default();
        let why: String = why.chars().take(200).collect();
        add(format!(
            "Not all of this page can be shown: {why}. Nothing is fetched for a page: inline what it needs."
        ));
    }
    Ok(())
}

fn png(rgba: &[u8], width: u32, height: u32) -> Result<String, png::EncodingError> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(STANDARD.encode(file))
}

/// Limits this process: what it may allocate, its processor time, and no core dump, which would
/// hold the page.
fn confine() -> io::Result<()> {
    lower(Resource::Core, 0)?;
    lower(Resource::Cpu, PROCESSOR_SECONDS)?;
    // macOS takes a limit on the address space and does not hold to it.
    #[cfg(target_os = "linux")]
    {
        lower(Resource::As, MEMORY)?;
        // When the machine is short of memory all the same, this is the process to end.
        let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
        // A core handler behind a pipe does not ask for the limit. Last: after it nothing in /proc/self
        // can be written.
        rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable)?;
    }
    Ok(())
}

/// Sets a limit to `most`, or leaves it lower, so that it cannot be raised.
fn lower(resource: Resource, most: u64) -> io::Result<()> {
    let before = getrlimit(resource);
    let most = [before.current, before.maximum]
        .into_iter()
        .flatten()
        .fold(most, u64::min);
    let limit = Rlimit {
        current: Some(most),
        maximum: Some(most),
    };
    Ok(setrlimit(resource, limit)?)
}
