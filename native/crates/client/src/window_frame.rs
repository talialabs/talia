//! The window itself, as far as it needs no window: what is kept of it from one start to the next
//! (`DesktopWindow.ts`), how large everything is drawn, and holding Command-Q to quit
//! (`QuitHold.ts`).

use std::io;

use serde_json::{Value, json};

use crate::store::Store;
use crate::time::Millis;

const FILE: &str = "window.json";

/// The window's place while it is neither maximized nor full screen, and whether it is now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// The frame's top left corner, in physical pixels.
    pub position: (i32, i32),
    /// The content's size, in physical pixels.
    pub size: (u32, u32),
    /// Physical pixels per point on the screen it was on.
    pub scale: f64,
    pub maximized: bool,
    pub full_screen: bool,
}

impl Frame {
    /// The frame after the window says where it is now: a maximized or full screen one keeps the
    /// place that it goes back to.
    #[must_use]
    pub fn moved(before: Option<Self>, now: Self) -> Self {
        match before {
            Some(before) if now.maximized || now.full_screen => Self {
                maximized: now.maximized,
                full_screen: now.full_screen,
                ..before
            },
            _ => now,
        }
    }

    fn read(kept: &Value) -> Option<Self> {
        let number = |key: &str| kept[key].as_i64();
        let position = |key: &str| number(key).and_then(|one| i32::try_from(one).ok());
        let size = |key: &str| {
            let one = number(key).and_then(|one| u32::try_from(one).ok());
            one.filter(|one| *one > 0)
        };
        Some(Self {
            position: (position("x")?, position("y")?),
            size: (size("width")?, size("height")?),
            scale: kept["scale"].as_f64().filter(|scale| *scale > 0.0)?,
            maximized: kept["maximized"] == true,
            full_screen: kept["fullScreen"] == true,
        })
    }

    fn written(&self) -> Value {
        json!({
            "x": self.position.0,
            "y": self.position.1,
            "width": self.size.0,
            "height": self.size.1,
            "scale": self.scale,
            "maximized": self.maximized,
            "fullScreen": self.full_screen,
        })
    }
}

/// How large everything is drawn, in half steps of Chromium's zoom level: each level is a fifth
/// larger than the one before.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Zoom(i8);

/// A quarter of the size, and a little under five times.
const SMALLEST: i8 = -15;
const LARGEST: i8 = 17;

impl Zoom {
    #[must_use]
    pub fn new(half_steps: i8) -> Self {
        Self(half_steps.clamp(SMALLEST, LARGEST))
    }

    #[must_use]
    pub fn larger(self) -> Self {
        Self::new(self.0.saturating_add(1))
    }

    #[must_use]
    pub fn smaller(self) -> Self {
        Self::new(self.0.saturating_sub(1))
    }

    /// What one point of the app is drawn as.
    #[must_use]
    pub fn factor(self) -> f32 {
        1.2_f32.powf(f32::from(self.0) / 2.0)
    }
}

/// What the window was like when it was last used.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Kept {
    pub frame: Option<Frame>,
    pub zoom: Zoom,
    /// How ⌘Q is confirmed.
    pub confirm: Confirm,
}

impl Store {
    #[must_use]
    pub fn window(&self) -> Kept {
        let kept = std::fs::read_to_string(self.folder().join(FILE));
        let kept: Value = kept
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default();
        let zoom = kept["zoom"].as_i64().and_then(|one| i8::try_from(one).ok());
        Kept {
            frame: Frame::read(&kept["frame"]),
            zoom: Zoom::new(zoom.unwrap_or_default()),
            confirm: Confirm::read(kept["confirmQuit"].as_str()),
        }
    }

    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn keep_window(&self, kept: Kept) -> io::Result<()> {
        let _held = self.hold_choices()?;
        let value = json!({
            "frame": kept.frame.map(|frame| frame.written()),
            "zoom": kept.zoom.0,
            "confirmQuit": kept.confirm.word(),
        });
        self.put_private(FILE, talia_json::stringify(&value).as_bytes())
    }
}

/// How long Command-Q is held to quit.
pub const HOLD: Millis = 1_200;
/// How soon the second press must follow the first.
pub const AGAIN: Millis = 500;
/// A release that is never heard of is taken to have happened this long after [`HOLD`].
const UNHEARD: Millis = 2_000;

/// How a quit is confirmed (`confirmQuit`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Confirm {
    Direct,
    #[default]
    Hold,
    Twice,
}

impl Confirm {
    pub const ALL: [Self; 3] = [Self::Direct, Self::Hold, Self::Twice];

    /// As the web app writes it.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Hold => "hold",
            Self::Twice => "double-click",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => "Direct",
            Self::Hold => "Hold",
            Self::Twice => "Double press",
        }
    }

    fn read(word: Option<&str>) -> Self {
        (Self::ALL.into_iter())
            .find(|one| word == Some(one.word()))
            .unwrap_or_default()
    }
}

/// What a key or the clock comes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Did {
    /// The press goes on to what quits at once.
    Pass,
    /// The app stays.
    Stay,
    Quit,
}

/// What the window says while a quit is not confirmed yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    Hold,
    /// Held long enough: the app quits once the keys are let go, so that they do not reach the
    /// app that comes next.
    Release,
    Again,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Quit {
    held_since: Option<Millis>,
    pressed_last: Option<Millis>,
    hint: Option<Hint>,
}

impl Quit {
    pub fn pressed(&mut self, confirm: Confirm, now: Millis) -> Did {
        match confirm {
            Confirm::Direct => Did::Pass,
            Confirm::Hold => {
                self.held_since = Some(now);
                self.hint = Some(Hint::Hold);
                Did::Stay
            }
            Confirm::Twice => {
                if self.pressed_last.is_some_and(|last| now - last <= AGAIN) {
                    *self = Self::default();
                    return Did::Quit;
                }
                self.pressed_last = Some(now);
                self.hint = Some(Hint::Again);
                Did::Stay
            }
        }
    }

    /// The keys were let go, or the press came to nothing.
    pub fn released(&mut self, now: Millis) -> Did {
        let Some(since) = self.held_since.take() else {
            return Did::Stay;
        };
        self.hint = None;
        if now - since >= HOLD {
            Did::Quit
        } else {
            Did::Stay
        }
    }

    pub fn tick(&mut self, now: Millis) -> Did {
        if let Some(since) = self.held_since {
            if now >= since + HOLD + UNHEARD {
                *self = Self::default();
                return Did::Quit;
            }
            if now >= since + HOLD {
                self.hint = Some(Hint::Release);
            }
        } else if self.pressed_last.is_some_and(|last| now > last + AGAIN) {
            self.pressed_last = None;
            self.hint = None;
        }
        Did::Stay
    }

    /// When [`Quit::tick`] has something to do next.
    #[must_use]
    pub fn due(&self) -> Option<Millis> {
        match (self.held_since, self.hint) {
            (Some(since), Some(Hint::Release)) => Some(since + HOLD + UNHEARD),
            (Some(since), _) => Some(since + HOLD),
            (None, _) => self.pressed_last.map(|last| last + AGAIN + 1),
        }
    }

    #[must_use]
    pub fn hint(&self) -> Option<Hint> {
        self.hint
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holding_quits_on_release_and_a_tap_does_not() {
        let mut quit = Quit::default();
        assert_eq!(quit.pressed(Confirm::Hold, 1_000), Did::Stay);
        assert_eq!(quit.hint(), Some(Hint::Hold));
        assert_eq!(quit.released(1_000 + HOLD - 1), Did::Stay);
        assert_eq!((quit.hint(), quit.due()), (None, None));

        assert_eq!(quit.pressed(Confirm::Hold, 5_000), Did::Stay);
        assert_eq!(quit.due(), Some(5_000 + HOLD));
        assert_eq!(quit.tick(5_000 + HOLD), Did::Stay);
        assert_eq!(quit.hint(), Some(Hint::Release));
        assert_eq!(quit.released(5_000 + HOLD + 10), Did::Quit);
    }

    #[test]
    fn a_release_that_is_never_heard_of_quits_after_a_while() {
        let mut quit = Quit::default();
        quit.pressed(Confirm::Hold, 0);
        assert_eq!(quit.tick(HOLD), Did::Stay);
        assert_eq!(quit.tick(HOLD + UNHEARD), Did::Quit);
    }

    #[test]
    fn the_second_press_quits_only_soon_after_the_first() {
        let mut quit = Quit::default();
        assert_eq!(quit.pressed(Confirm::Twice, 0), Did::Stay);
        assert_eq!(quit.released(50), Did::Stay);
        assert_eq!(quit.hint(), Some(Hint::Again));
        assert_eq!(quit.pressed(Confirm::Twice, AGAIN), Did::Quit);

        quit.pressed(Confirm::Twice, 0);
        assert_eq!(quit.due(), Some(AGAIN + 1));
        quit.tick(AGAIN + 1);
        assert_eq!(quit.hint(), None);
        assert_eq!(quit.pressed(Confirm::Twice, AGAIN + 2), Did::Stay);
        assert_eq!(Quit::default().pressed(Confirm::Direct, 0), Did::Pass);
    }

    #[test]
    fn a_maximized_window_keeps_the_place_it_goes_back_to() {
        let small = Frame {
            position: (10, 20),
            size: (800, 600),
            scale: 2.0,
            ..Frame::default()
        };
        let large = Frame {
            position: (0, 0),
            size: (3000, 2000),
            scale: 2.0,
            maximized: true,
            full_screen: false,
        };
        let kept = Frame::moved(Some(small), large);
        assert_eq!(
            kept,
            Frame {
                maximized: true,
                ..small
            }
        );
        assert_eq!(Frame::moved(Some(kept), small), small);
        assert_eq!(Frame::moved(None, large), large);
    }

    #[test]
    fn zoom_goes_by_half_levels_and_stops() {
        assert_eq!(Zoom::default().factor(), 1.0);
        assert_eq!(Zoom::default().larger().larger().factor(), 1.2);
        assert_eq!(Zoom::new(100), Zoom::new(LARGEST));
        assert_eq!(Zoom::new(SMALLEST).smaller(), Zoom::new(SMALLEST));
    }

    #[test]
    fn the_window_is_not_written_in_place_nor_over_half_a_file() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_path_buf());
        let file = folder.path().join(FILE);
        let half = r#"{"zoom":3,"confirmQ"#;
        std::fs::write(&file, half).expect("written");
        store.keep_window(Kept::default()).expect("kept");
        let aside = folder.path().join("window.json.bad");
        assert_eq!(std::fs::read_to_string(aside).expect("set aside"), half);
        // A second name of the same file sees only what is written into it.
        let held = folder.path().join("held");
        std::fs::hard_link(&file, &held).expect("a link");
        let before = std::fs::read(&held).expect("read");
        let zoomed = Kept {
            zoom: Zoom::new(2),
            ..Kept::default()
        };
        store.keep_window(zoomed).expect("kept");
        assert_eq!(std::fs::read(held).expect("read"), before);
        assert_eq!(store.window(), zoomed);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(file).expect("there").permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn what_is_kept_comes_back_and_a_broken_file_is_nothing() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("app"));
        assert_eq!(store.window(), Kept::default());
        let kept = Kept {
            frame: Some(Frame {
                position: (-1200, 40),
                size: (1400, 900),
                scale: 1.0,
                maximized: false,
                full_screen: true,
            }),
            zoom: Zoom::new(3),
            confirm: Confirm::Twice,
        };
        store.keep_window(kept).expect("kept");
        assert_eq!(store.window(), kept);
        std::fs::write(folder.path().join("app").join(FILE), "{\"frame\":{}").expect("written");
        assert_eq!(store.window(), Kept::default());
    }
}
