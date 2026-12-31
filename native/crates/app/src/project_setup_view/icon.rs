//! A project's icon, as every list draws it (`ProjectFavicon`): the one that was chosen, else the
//! picture the server found, else the letters of its name; the same for every copy of the project
//! (`app::project_icons`). A project is always given by its server and its id, never by its name: a
//! list may call it otherwise, and two servers may each have one of that name.

use std::collections::HashMap;
use std::sync::LazyLock;

use rune::{Color, El, Icon, Pixels, TextStyle, col, el, icon, text};
use talia_native_client::project_setup::icon::{self, Chosen};
use talia_native_client::project_setup::offered::COLORS;
use talia_native_client::wire;

use super::lucide::{ALIASES, ICONS};
use crate::app::project_icons::Shown;
use crate::app::{App, Main};
use crate::look::Look;
use crate::project_mark;

/// What stands for a name of `lucide` nobody drew.
const UNKNOWN: &str = "folder-code";

static BY_NAME: LazyLock<HashMap<&str, &Icon>> = LazyLock::new(|| {
    let mut all: HashMap<&str, &Icon> = ICONS.iter().map(|(name, one)| (*name, one)).collect();
    for (old, now) in ALIASES {
        if let Some(one) = all.get(now).copied() {
            all.insert(old, one);
        }
    }
    all
});

pub(crate) fn drawing(name: &str) -> Option<&'static Icon> {
    BY_NAME.get(name).copied()
}

/// Every drawing's name, in the web app's order.
pub(crate) fn names() -> impl Iterator<Item = &'static str> {
    ICONS.iter().map(|(name, _)| *name)
}

/// The colour of this name as it is drawn on the page.
pub(crate) fn shade(look: &Look, color: &str) -> Color {
    let found = COLORS.iter().find(|one| one.0 == color);
    let (light, dark) = found.map_or((0x6B_7280, 0x9C_A3AF), |one| (one.2, one.4));
    Color::srgb(if look.kit.dark { dark } else { light })
}

/// The letters that stand for a project of this name, and their colour.
fn letters(look: &Look, title: &str) -> (String, Color) {
    (icon::monogram(title), shade(look, icon::color(title)))
}

/// The letters on a tile of their colour (`ProjectMonogram`).
fn tile(look: &Look, letters: &str, color: &str, size: f32) -> El {
    let color = shade(look, color);
    let style = TextStyle::new(size * 0.5, 700.0).mono();
    col()
        .w(size)
        .h(size)
        .radius(size * 0.25)
        .fill(color.alpha(0.14))
        .center()
        .child(text(letters.to_owned()).font(style).color(color))
}

/// A chosen icon.
pub(crate) fn chosen(look: &Look, one: &Chosen, size: f32) -> El {
    match one {
        Chosen::Lucide { name, color } => {
            let drawn = drawing(name).or_else(|| drawing(UNKNOWN));
            match drawn {
                Some(drawn) => icon(drawn, size).color(shade(look, color)),
                None => el().w(size).h(size),
            }
        }
        Chosen::Emoji(emoji) => {
            let style = TextStyle::new(size * 0.8, 400.0);
            col()
                .w(size)
                .h(size)
                .center()
                .child(text(emoji.clone()).font(style).color(look.text))
        }
        Chosen::Monogram { text, color } => tile(look, text, color, size),
    }
}

/// The icon of a project of this server; nothing for one that is not there.
pub(crate) fn on(app: &App, look: &Look, server: &str, project: &str, size: f32) -> El {
    match app.server_screen(server) {
        Some(screen) => of(look, screen, project, size),
        None => el().w(size).h(size),
    }
}

/// The icon of a project of the server `main` is the screen of; nothing for one its list does not
/// have.
pub(crate) fn of(look: &Look, main: &Main, project: &str, size: f32) -> El {
    let mut projects = main.view.shell.projects.iter();
    let Some(project) = projects.find(|one| one.id == project) else {
        return el().w(size).h(size);
    };
    match main.shown_icon(project) {
        Some(Shown::Chosen(one)) => chosen(look, &one, size),
        Some(Shown::Picture(pixels)) => el().w(size).h(size).radius(size * 0.25).pixels(pixels),
        None => {
            let letters = icon::monogram(&project.title);
            tile(look, &letters, icon::color(&project.title), size)
        }
    }
}

/// A project's icon as a picture, for where only a picture can stand (the pill of a thread
/// link). An emoji cannot be drawn into one, and stands as the project's letters.
pub(crate) fn mark(look: &Look, main: &Main, project: &wire::Project) -> Option<Pixels> {
    match main.shown_icon(project) {
        Some(Shown::Picture(pixels)) => return Some(pixels.clone()),
        Some(Shown::Chosen(Chosen::Lucide { name, color })) => {
            let drawn = drawing(&name).or_else(|| drawing(UNKNOWN))?;
            return project_mark::drawing(drawn, shade(look, &color));
        }
        Some(Shown::Chosen(Chosen::Monogram { text, color })) => {
            return project_mark::mark(&text.to_uppercase(), shade(look, &color));
        }
        Some(Shown::Chosen(Chosen::Emoji(_))) | None => {}
    }
    let (letters, ink) = letters(look, &project.title);
    project_mark::mark(&letters, ink)
}

/// [`of`], and for a project that the list no longer has the letters of the `title` that is still
/// known: the archive's, whose answer is another than the list's.
pub(crate) fn of_archived(look: &Look, main: &Main, project: &str, title: &str, size: f32) -> El {
    if main.view.shell.projects.iter().any(|one| one.id == project) {
        return of(look, main, project, size);
    }
    tile(look, &icon::monogram(title), icon::color(title), size)
}

/// The icon of the project a thread of the list belongs to.
pub(crate) fn of_thread(look: &Look, main: &Main, thread: &str, size: f32) -> El {
    let row = main.view.shell.thread(thread);
    of(
        look,
        main,
        row.map_or("", |row| row.project_id.as_str()),
        size,
    )
}

/// What changes when the icon of a project does: for a row that is kept.
pub(crate) fn version(main: &Main, project: &str) -> (Option<String>, String, Option<(u64, u64)>) {
    let mut projects = main.view.shell.projects.iter();
    projects.find(|one| one.id == project).map_or_else(
        || (None, String::new(), None),
        |project| {
            let (chosen, pictured) = match main.shown_icon(project) {
                Some(Shown::Chosen(one)) => (Some(one.value().to_string()), None),
                Some(Shown::Picture(pixels)) => (None, Some(pixels.signature())),
                None => (None, None),
            };
            (chosen, project.title.clone(), pictured)
        },
    )
}
