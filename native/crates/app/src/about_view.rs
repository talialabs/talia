//! What the About page holds beside the versions: the row of the `talia` command, the legal row
//! and the list of licences. The web app's `AboutSettingsPanel`, `CliCommandSettingsRow` and
//! `OpenSourceLicenses`. talia has no text of a privacy policy, so there is no row for one.

use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::about_licenses::{self as licenses, Entry};
use talia_native_client::command_link::{PathLine, State as Command, Status};
use talia_native_client::preferences;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::group::Group;
use talia_native_parts::values;

use crate::app::notices::Notice;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::preferences_view;
use crate::settings_page::{card, group, setting, setting_noted};

const SEARCH: &str = "licenses-search";
const REPOSITORY: &str = "https://github.com/talialabs/talia";

fn small(look: &Look, key: &str, words: &str, on: bool, press: fn(&mut App)) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(!on)
        .build(look.paint())
        .on_press(press)
        .key(key.to_owned())
        .press_on_return()
}

/// What the row says, by how the command stands.
fn said(status: &Status) -> String {
    let at = status.link.display();
    if status.temporary {
        return "talia runs from a disk image or a temporary copy that macOS made. Move talia to \
            Applications and open it again to install its command."
            .to_owned();
    }
    if let Some(other) = &status.shadowed_by {
        return format!(
            "Another talia at {} runs first in a new terminal. Remove it to use this one.",
            other.display()
        );
    }
    match status.state {
        Command::Missing => format!(
            "Run talia's CLI as `talia` from any terminal. Install makes a link at {at} to the one \
             this app uses."
        ),
        Command::Installed | Command::Itself => {
            format!("Installed at {at}. Open a new terminal to use it.")
        }
        Command::Stale => {
            format!("{at} leads to a talia that is gone. Install puts this one there.")
        }
        Command::Other => format!("{at} leads to another talia. Replace puts this one there."),
        Command::Launcher => {
            format!("`talia install` made the command at {at}. It stays as it is.")
        }
        Command::Taken => {
            format!("{at} is something else's. Remove it yourself to install talia's command.")
        }
    }
}

/// The line for a terminal that does not find the command, with a button that copies it. The app's
/// own `PATH` may lack what a terminal's has, so it is said as a condition.
fn path_help(look: &Look, app: &App) -> Option<El> {
    let status = app.about.command.as_ref()?;
    let there = matches!(status.state, Command::Installed | Command::Itself);
    if !there || status.on_path || status.shadowed_by.is_some() || status.temporary {
        return None;
    }
    let said = |words: &str| {
        text(words.to_owned())
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap()
    };
    let (words, line) = match app.path_line()? {
        PathLine::Unknown => {
            let words = "If a new terminal does not find `talia`, add ~/.local/bin to your PATH.";
            return Some(said(words).key("command-path-unknown"));
        }
        PathLine::Run(line) => (
            "If a new terminal does not find `talia`, run this in it once:",
            line,
        ),
        PathLine::Write(line) => (
            "If a new terminal does not find `talia`, add this line to your shell's startup file:",
            line,
        ),
    };
    let label = if app.about.path_copied {
        "Copied"
    } else {
        "Copy"
    };
    let copied = line.clone();
    let copy = Button::new(label)
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |_: &mut App, tx: &mut Tx| {
            tx.copy_then(copied.clone(), |app: &mut App, said, _| {
                app.about.path_copied = said.is_ok();
            });
        })
        .key("command-path-copy")
        .press_on_return();
    let line = row()
        .gap(8.0)
        .px(10.0)
        .py(6.0)
        .radius(values::CONTROL)
        .fill(look.code)
        .items_center()
        .child(
            col().grow(1.0).min_w(0.0).child(
                text(line)
                    .font(TINY.mono())
                    .color(look.text)
                    .wrap_anywhere()
                    .key("command-path-line"),
            ),
        )
        .child(copy);
    Some(col().mt(4.0).gap(6.0).child(said(words)).child(line))
}

/// The row of the command, for an app that knows a program of talia.
pub(crate) fn command_row(look: &Look, main: &Main, app: &App) -> Option<El> {
    let status = app.about.command.as_ref()?;
    let installed = status.state == Command::Installed;
    let control = (!matches!(status.state, Command::Itself | Command::Launcher)).then(|| {
        let words = match status.state {
            Command::Installed => "Remove",
            Command::Other => "Replace",
            _ => "Install",
        };
        let barred = status.shadowed_by.is_some() || status.temporary;
        let on = installed || (status.state != Command::Taken && !barred);
        small(look, "command-press", words, on, App::press_command)
    });
    let row = setting_noted(
        look,
        "talia command",
        &said(status),
        path_help(look, app),
        None,
        control.into_iter().collect(),
    );
    // A found row is marked and scrolled to by the key outside.
    let row = col().child(row.key("command-row"));
    Some(preferences_view::marked(
        look,
        main,
        preferences::COMMAND_ROW,
        row,
    ))
}

/// "Welcome page": the way back to the first start.
pub(crate) fn welcome_row(look: &Look, main: &Main) -> El {
    let open = small(look, "about-welcome", "Open", true, |app| {
        app.open_welcome()
    });
    let row = setting(
        look,
        "Welcome page",
        "See your agents and import projects.",
        None,
        vec![open],
    );
    preferences_view::marked(look, main, "welcome-page", row)
}

/// The "Legal" section.
pub(crate) fn legal(look: &Look) -> El {
    let view = small(look, "view-licenses", "View licenses", true, |app| {
        app.open_licenses();
    });
    let row = setting(
        look,
        "Open source licenses",
        "Notices for dependencies, assets, and libraries used by talia and its server.",
        None,
        vec![view],
    );
    group(look, "Legal", vec![row])
        .build(look.paint())
        .key("legal")
}

pub(crate) fn open_link(app: &mut App, address: &str, tx: &mut Tx) {
    if tx.open_url(address).is_err()
        && let Some(main) = app.main_mut()
    {
        main.notify(Notice::error("Unable to open link").text(address.to_owned()));
    }
}

fn query(app: &mut App) -> &mut TextEdit {
    &mut app.about.query
}

pub(crate) fn link_button(look: &Look, key: &str, words: &str, address: String) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| open_link(app, &address, tx))
        .key(key.to_owned())
        .press_on_return()
}

/// One entry: name over version and where it is, its licence, and the notice when it is open.
fn entry(look: &Look, app: &App, one: &'static Entry) -> El {
    let id = one.id();
    let open = app.about.open.as_deref() == Some(id.as_str());
    let under = [one.version.clone(), one.bundles()];
    let under: Vec<&str> = under
        .iter()
        .map(String::as_str)
        .filter(|one| !one.is_empty())
        .collect();
    let pressed = id.clone();
    let head = row()
        .key(format!("license-{id}"))
        .role("button")
        .focusable(true)
        .label(format!("{}, {}", id.trim_end(), one.license))
        .checked(open)
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .items_center()
        .hover_fill(look.hover)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(text(one.name.clone()).font(SMALL_MEDIUM).color(look.text))
                .child(text(under.join(" · ")).font(TINY).color(look.muted)),
        )
        .child(text(one.license.clone()).font(TINY).color(look.muted))
        .child(icon(&icons::CHEVRON, 12.0).color(look.faint))
        .on_press(move |app: &mut App| app.toggle_license(&pressed))
        .press_on_return();
    let body = open.then(|| {
        let notice = one.notice();
        let notice = if notice.is_empty() {
            "Its sources carry no licence file.".to_owned()
        } else {
            notice
        };
        let source = (one.source.starts_with("https://") || one.source.starts_with("http://"))
            .then(|| {
                row().child(link_button(
                    look,
                    "license-source",
                    "Project source",
                    one.source.clone(),
                ))
            });
        col()
            .key(format!("notice-{id}"))
            .px(16.0)
            .pb(14.0)
            .gap(8.0)
            .children(source)
            .child(
                text(notice.clone())
                    .font(TINY.mono())
                    .color(look.text)
                    .wrap()
                    .label(notice),
            )
    });
    col().key(format!("entry-{id}")).child(head).children(body)
}

/// The page of the licences, in the About page's place.
pub(crate) fn licenses_page(look: &Look, app: &App, main: &Main) -> El {
    let server = licenses::server_system(
        main.server_config().value()["environment"]["platform"]["os"].as_str(),
    );
    let asked = app.about.query.text.trim().to_owned();
    let found = licenses::entries(server, &asked);
    let back = small(look, "licenses-back", "Back to About", true, |app| {
        app.close_licenses();
    });
    let search = TextInput::new(&app.about.query)
        .label("Search licenses")
        .placeholder("Search licenses")
        .width(None)
        .height(32.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(query)
        // Escape clears the words, and only from an empty field leaves the settings.
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let clear = event.key == Key::Escape && !app.about.query.text.is_empty();
            if clear {
                app.about.query = TextEdit::default();
            }
            clear
        })
        .build(&look.kit)
        .key(SEARCH)
        .fill(look.raised)
        .radius(values::CONTROL);
    let own = setting(
        look,
        "talia",
        "talialabs/talia · MIT",
        None,
        vec![link_button(
            look,
            "own-source",
            "Open",
            REPOSITORY.to_owned(),
        )],
    );
    let list = if found.is_empty() {
        let none = col()
            .key("licenses-none")
            .role("status")
            .padding(24.0)
            .gap(8.0)
            .items_center()
            .child(
                text(format!("No licenses match “{asked}”."))
                    .font(SMALL)
                    .color(look.muted)
                    .wrap(),
            )
            .child(small(look, "licenses-clear", "Clear search", true, |app| {
                app.about.query = TextEdit::default();
            }));
        card(look, vec![none])
    } else {
        card(
            look,
            found.into_iter().map(|one| entry(look, app, one)).collect(),
        )
    };
    col()
        .key("licenses-page")
        .gap(values::GROUP_APART)
        .child(row().child(back))
        .child(search)
        .child(group(look, "Project source", vec![own]).build(look.paint()))
        .child(Group::new("Third-party notices", list.key("licenses-list")).build(look.paint()))
        .child(el().h(TITLE.size))
}
