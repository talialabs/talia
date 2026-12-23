//! macOS: the front window is looked up with `osascript` and taken with `screencapture -l`
//! (`MacSnapShot.ts`, `ActiveWindow.ts`).

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use super::app_text::{Captured, Context, Rect};
use super::{Ask, Desktop, Failure, Taken, mac_text, png_size, run};

/// The largest a picture is kept (`MAX_CAPTURE_WIDTH`, `MAX_CAPTURE_HEIGHT`).
const MAX: (f64, f64) = (2_560.0, 1_600.0);
const LOOKUP_LIMIT: Duration = Duration::from_secs(5);
const CAPTURE_LIMIT: Duration = Duration::from_secs(15);
const HELPER_STRIP: f64 = 0.25;

/// A white sheet over the window for a moment, at the opacity and for the time of upstream's
/// (`createSnapShotFlashWindow`): run with the window's left, top, width and height.
const FLASH: &str = r#"ObjC.import("Cocoa");
function run(argv) {
  const [x, y, w, h] = argv.map(Number);
  $.NSApplication.sharedApplication.setActivationPolicy($.NSApplicationActivationPolicyAccessory);
  const top = $.NSScreen.screens.objectAtIndex(0).frame.size.height;
  const sheet = $.NSWindow.alloc.initWithContentRectStyleMaskBackingDefer(
    $.NSMakeRect(x, top - y - h, w, h),
    $.NSWindowStyleMaskBorderless,
    $.NSBackingStoreBuffered,
    false,
  );
  sheet.setBackgroundColor($.NSColor.whiteColor);
  sheet.setOpaque(false);
  sheet.setAlphaValue(0.08);
  sheet.setIgnoresMouseEvents(true);
  sheet.setLevel($.NSScreenSaverWindowLevel);
  sheet.orderFrontRegardless;
  $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.18));
  sheet.close;
}
"#;

/// The windows of the app in front, front to back (`activeWindow.jxa.js`). Its one argument is a
/// process to pass over: with it in front, or with nothing but a sharing mark in the app in front,
/// the windows are those of the app behind. No other app's windows are printed, nor their titles
/// read. A title with half a character in it is mended, or the whole answer could not be read.
const LOOKUP: &str = r#"ObjC.import("CoreGraphics");
ObjC.import("AppKit");
function run(argv) {
  const passed = Number(argv[0] || 0);
  const front = $.NSWorkspace.sharedWorkspace.frontmostApplication;
  if (front.isNil()) return "";
  const list = $.CGWindowListCopyWindowInfo(
    $.kCGWindowListOptionOnScreenOnly | $.kCGWindowListExcludeDesktopElements,
    $.kCGNullWindowID,
  );
  $.CFMakeCollectable(list);
  const count = $.CFArrayGetCount(list);
  const all = [];
  for (let i = 0; i < count; i++) {
    const w = ObjC.castRefToObject($.CFArrayGetValueAtIndex(list, i));
    if (w.objectForKey("kCGWindowLayer").js !== 0) continue;
    all.push({
      w,
      pid: w.objectForKey("kCGWindowOwnerPID").js,
      b: ObjC.deepUnwrap(w.objectForKey("kCGWindowBounds")),
      alpha: w.objectForKey("kCGWindowAlpha").js,
    });
  }
  const text = (value) => String(value || "").replace(/\p{Surrogate}/gu, "\uFFFD");
  const title = (one) => text(ObjC.unwrap(one.w.objectForKey("kCGWindowName")));
  const seen = (one) => one.alpha > 0 && one.b.Width > 0 && one.b.Height > 0;
  const mark = (one) => one.b.Width < 100 && one.b.Height < 28 && title(one) === "Window";
  let pid = front.processIdentifier;
  const own = all.filter((one) => one.pid === pid && seen(one));
  if (pid === passed || (own.length > 0 && own.every(mark))) {
    const behind = all.find((one) => one.pid !== passed && one.pid !== pid && seen(one) && !mark(one));
    if (!behind) return "";
    pid = behind.pid;
  }
  const app = $.NSRunningApplication.runningApplicationWithProcessIdentifier(pid);
  const windows = all.filter((one) => one.pid === pid).map((one) => ({
    id: one.w.objectForKey("kCGWindowNumber").js,
    pid,
    app: text((app.isNil() ? "" : app.localizedName.js) || ObjC.unwrap(one.w.objectForKey("kCGWindowOwnerName"))),
    bundle: text(app.isNil() ? "" : app.bundleIdentifier.js),
    title: title(one),
    x: one.b.X, y: one.b.Y, width: one.b.Width, height: one.b.Height,
    alpha: one.alpha,
  }));
  // The app's icon, 64 pixels square; without it the picture has a letter.
  let icon = "";
  try {
    const size = 64;
    const rep = $.NSBitmapImageRep.alloc.initWithBitmapDataPlanesPixelsWidePixelsHighBitsPerSampleSamplesPerPixelHasAlphaIsPlanarColorSpaceNameBytesPerRowBitsPerPixel(
      null, size, size, 8, 4, true, false, $.NSCalibratedRGBColorSpace, 0, 0);
    $.NSGraphicsContext.saveGraphicsState;
    $.NSGraphicsContext.setCurrentContext($.NSGraphicsContext.graphicsContextWithBitmapImageRep(rep));
    app.icon.drawInRectFromRectOperationFraction(
      $.NSMakeRect(0, 0, size, size), $.NSZeroRect, $.NSCompositingOperationSourceOver, 1);
    $.NSGraphicsContext.restoreGraphicsState;
    const png = rep.representationUsingTypeProperties($.NSBitmapImageFileTypePNG, $({}));
    icon = "data:image/png;base64," + ObjC.unwrap(png.base64EncodedStringWithOptions(0));
  } catch (error) {}
  return JSON.stringify({ front: pid, windows, icon });
}
"#;

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub id: u64,
    pub pid: u64,
    pub app: String,
    pub bundle: String,
    pub title: String,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// The app's icon from what the lookup printed, as the contract takes one.
fn app_icon(printed: &str) -> Option<String> {
    let seen: Value = serde_json::from_str(printed.trim()).ok()?;
    let url = seen["icon"].as_str()?;
    let png = url.starts_with("data:image/png;base64,") && url.len() <= 100_000;
    png.then(|| url.to_owned())
}

/// The window to take from what the lookup printed: of the app in front, or, when that is `not`,
/// of the app behind it. Strips and the sharing mark that lie over a window are passed over, as
/// `ActiveWindow.ts` does.
#[must_use]
pub fn active_window(printed: &str, not: Option<u32>) -> Option<Window> {
    let seen: Value = serde_json::from_str(printed.trim()).ok()?;
    let visible: Vec<Window> = seen["windows"]
        .as_array()?
        .iter()
        .filter(|w| w["alpha"].as_f64().unwrap_or(0.0) > 0.0)
        .filter_map(window)
        .filter(|w| w.width > 0.0 && w.height > 0.0)
        .collect();
    let mine = |pid: u64| not.is_some_and(|not| u64::from(not) == pid);
    let mark = |w: &Window| w.title == "Window" && w.width < 100.0 && w.height < 28.0;
    let mut front = seen["front"].as_u64()?;
    let mut own = visible.iter().filter(|w| w.pid == front).peekable();
    let marks_only = own.peek().is_some() && own.all(mark);
    if mine(front) || marks_only {
        let behind = visible.iter();
        front = behind
            .filter(|w| w.pid != front)
            .find(|w| !mine(w.pid) && !mark(w))?
            .pid;
    }
    let of_app: Vec<&Window> = visible.iter().filter(|w| w.pid == front).collect();
    of_app
        .iter()
        .enumerate()
        .find(|(index, w)| {
            !mark(w)
                && (!w.title.trim().is_empty()
                    || !of_app[index + 1..].iter().any(|under| strip_of(w, under)))
        })
        .map(|(_, w)| (*w).clone())
}

fn window(value: &Value) -> Option<Window> {
    let text = |name: &str| value[name].as_str().unwrap_or_default().to_owned();
    Some(Window {
        id: value["id"].as_u64()?,
        pid: value["pid"].as_u64()?,
        app: text("app"),
        bundle: text("bundle"),
        title: text("title"),
        x: value["x"].as_f64()?,
        y: value["y"].as_f64()?,
        width: value["width"].as_f64()?,
        height: value["height"].as_f64()?,
    })
}

/// A thin bar along the top or the left of the window under it: a helper of that window's.
#[expect(
    clippy::float_cmp,
    reason = "the system's own whole numbers, as upstream compares"
)]
fn strip_of(w: &Window, under: &Window) -> bool {
    (w.x == under.x
        && w.width == under.width
        && w.y <= under.y
        && under.y - w.y <= under.height * HELPER_STRIP
        && w.height <= w.width * HELPER_STRIP
        && w.height <= under.height * HELPER_STRIP)
        || (w.y == under.y
            && w.height == under.height
            && w.x <= under.x
            && under.x - w.x <= under.width * HELPER_STRIP
            && w.width <= w.height * HELPER_STRIP
            && w.width <= under.width * HELPER_STRIP)
}

/// The size a picture of `size` is brought to for a window of `window` points, if it is larger.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "sizes of pictures"
)]
pub fn smaller(size: (u32, u32), window: (f64, f64)) -> Option<(u32, u32)> {
    let most = (window.0.clamp(1.0, MAX.0), window.1.clamp(1.0, MAX.1));
    let (width, height) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
    let scale = (most.0 / width).min(most.1 / height);
    let to = |side: f64| (side * scale).round().max(1.0) as u32;
    (scale < 1.0).then(|| (to(width), to(height)))
}

/// The programs a capture runs; a test puts scripts in their place.
#[derive(Debug, Clone)]
pub struct Mac {
    pub osascript: PathBuf,
    pub screencapture: PathBuf,
    pub sips: PathBuf,
}

impl Mac {
    #[must_use]
    pub fn system() -> Self {
        Self {
            osascript: "/usr/bin/osascript".into(),
            screencapture: "/usr/sbin/screencapture".into(),
            sips: "/usr/bin/sips".into(),
        }
    }
}

impl Desktop for Mac {
    fn needs_screen_recording(&self) -> bool {
        true
    }

    fn can_flash(&self) -> bool {
        true
    }

    fn can_read_text(&self) -> bool {
        true
    }

    fn take(&self, ask: &Ask) -> Result<Taken, Failure> {
        self.capture(ask).map(|(_, taken, _)| taken)
    }

    fn take_with_text(&self, ask: &Ask) -> Result<(Taken, Option<Context>), Failure> {
        let (window, taken, icon) = self.capture(ask)?;
        let read = png_size(&taken.png).filter(|_| ask.text).and_then(|size| {
            let title = window.title.trim();
            let target = mac_text::Target {
                pid: window.pid,
                captured: Captured {
                    title,
                    source_title: &taken.window_title,
                    bounds: Rect {
                        x: window.x,
                        y: window.y,
                        width: window.width,
                        height: window.height,
                    },
                    bundle: &window.bundle,
                },
            };
            mac_text::read(&self.osascript, &target, size)
        });
        let mut context = read.unwrap_or_default();
        context.icon = icon;
        Ok((taken, Some(context)))
    }
}

impl Mac {
    fn capture(&self, ask: &Ask) -> Result<(Window, Taken, Option<String>), Failure> {
        let passed = ask.not_process.map(|pid| pid.to_string());
        let mut args = vec!["-l", "JavaScript", "-"];
        args.extend(passed.as_deref());
        let printed = run(&self.osascript, &args, LOOKUP, LOOKUP_LIMIT).map_err(Failure::Failed)?;
        let window = active_window(&printed, ask.not_process).ok_or(Failure::NoWindow)?;
        let name = format!("{}{}.png", super::FILE, ask.id);
        let file = ask.folder.join(name);
        let path = file
            .to_str()
            .ok_or_else(|| Failure::Failed("a path that is not text".to_owned()))?;
        std::fs::remove_file(&file).ok();
        let taken = (|| {
            let id = window.id.to_string();
            let args = ["-l", &id, "-o", "-x", "-t", "png", path];
            run(&self.screencapture, &args, "", CAPTURE_LIMIT).map_err(Failure::Failed)?;
            let read = || std::fs::read(&file).map_err(|error| Failure::Failed(error.to_string()));
            let png = read()?;
            let size = png_size(&png).ok_or_else(|| Failure::Failed("not a picture".to_owned()))?;
            let Some((width, height)) = smaller(size, (window.width, window.height)) else {
                return Ok(png);
            };
            let args = ["-z", &height.to_string(), &width.to_string(), path];
            run(&self.sips, &args, "", CAPTURE_LIMIT).map_err(Failure::Failed)?;
            read()
        })();
        // After the picture is read: it is not in it, and one that does not show loses nothing.
        if ask.flash && taken.is_ok() {
            let bounds = [window.x, window.y, window.width, window.height];
            let [x, y, w, h] = bounds.map(|side| side.to_string());
            let args = ["-l", "JavaScript", "-", &x, &y, &w, &h];
            let osascript = self.osascript.clone();
            let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
            // The picture does not wait for it.
            std::thread::spawn(move || {
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                run(&osascript, &args, FLASH, LOOKUP_LIMIT).ok();
            });
        }
        // The picture of somebody's window stays in no file.
        std::fs::remove_file(&file).ok();
        let title = window.title.trim();
        let taken = Taken {
            png: taken?,
            window_title: if title.is_empty() {
                window.app.clone()
            } else {
                title.to_owned()
            },
            app_name: window.app.clone(),
            app_identifier: (!window.bundle.is_empty()).then(|| window.bundle.clone()),
        };
        Ok((window, taken, app_icon(&printed)))
    }
}
