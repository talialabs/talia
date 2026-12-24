//! The sessions that the agents had on this computer before talia, folder by folder, with boxes to
//! tick, and what an import of them came to. talia's own: the web app has whole folders only.

use rune::{El, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, TextInput};
use talia_native_client::first_run::sessions::{Came, Folder, List, Session, Which, import_words};
use talia_native_client::first_run::welcome::{self, Git};
use talia_native_client::time::{self, Millis};
use talia_native_parts::checkbox::Checkbox;

use crate::app::first_run::Welcome;
use crate::app::sessions::{Listing, ROWS};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};

/// What was not imported is listed up to here; the rest is counted.
const REASONS: usize = 100;

fn search_field(app: &mut App) -> &mut TextEdit {
    app.field(Main::sessions_search_mut)
}

fn tiny(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted)
}

/// The search, the ticked ones, and the folders.
pub(crate) fn listed(app: &App, look: &Look, welcome: &Welcome, list: &List) -> Vec<El> {
    let listing = &welcome.listing;
    let busy = welcome.importing;
    let found = list.found(&listing.search.text);
    let field = TextInput::new(&listing.search)
        .label("Search your history")
        .placeholder("Search titles, first messages and folders")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(search_field)
        .build(&look.kit)
        .key("sessions-search")
        .radius(8.0);
    let pick = |words: &'static str, which: Which| {
        Button::new(words)
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(busy || found.is_empty())
            .on_press(move |app: &mut App, _: &mut Tx| app.pick_sessions(which))
            .build(&look.kit)
            .key(format!("sessions-{which:?}"))
    };
    let count = format!("{} of {} selected", listing.picked.len(), list.count());
    let bar = row()
        .items_center()
        .gap(4.0)
        .child(tiny(look, count).key("sessions-count"))
        .child(el().grow(1.0))
        .child(pick("Last 30 days", Which::Recent))
        .child(pick("All", Which::All))
        .child(pick("None", Which::None));
    let nothing = found
        .is_empty()
        .then(|| tiny(look, "Nothing here has these words.").role("status"));
    let folders = found.iter().map(|(at, places)| {
        let folder = &list.folders[*at];
        shown_folder(look, folder, places, listing, busy, app.now)
    });
    let rest = list
        .left_out()
        .map(|words| tiny(look, words).wrap().key("sessions-left-out"));
    let part = col()
        .key("sessions")
        .padding(12.0)
        .gap(10.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .child(field)
        .child(bar)
        .children(nothing)
        .children(folders)
        .children(rest);
    vec![part]
}

fn agents(folder: &Folder) -> String {
    let names = { folder.project.sources.iter() }.map(|one| welcome::source_name(one));
    names.collect::<Vec<_>>().join(", ")
}

fn shown_folder(
    look: &Look,
    folder: &Folder,
    places: &[usize],
    listing: &Listing,
    busy: bool,
    now: Millis,
) -> El {
    let project = &folder.project;
    let path = project.path.as_str();
    let open = listing.shows(path);
    let sessions = || places.iter().map(|at| &folder.sessions[*at]);
    let can = sessions().filter(|one| one.pickable()).count();
    let ticked = sessions()
        .filter(|one| listing.picked.contains(&one.id))
        .count();
    let arrow = {
        let path = path.to_owned();
        let label = if open { "Hide" } else { "Show" };
        el().size(20.0, 20.0)
            .center()
            .radius(4.0)
            .hover_fill(look.hover)
            .role("button")
            .label(format!("{label} the sessions of {}", project.title))
            .focusable(true)
            .press_on_return()
            .expanded(open)
            .key(format!("open-folder:{path}"))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_sessions_of(&path);
                }
            })
            .child(
                icon(
                    if open {
                        &icons::CHEVRON_DOWN
                    } else {
                        &icons::CHEVRON
                    },
                    12.0,
                )
                .color(look.muted),
            )
    };
    let pick = {
        let path = path.to_owned();
        Checkbox::new(can > 0 && ticked == can)
            .mixed(ticked > 0 && ticked < can)
            .label(project.title.as_str())
            .disabled(busy || can == 0)
            .on_toggle(move |app: &mut App| app.pick_folder_of_sessions(&path))
            .build(look.paint())
            .key(format!("pick-folder:{}", project.path))
    };
    let count = match sessions().count() {
        1 => "1 session".to_owned(),
        many => format!("{many} sessions"),
    };
    let mut about = vec![agents(folder), count];
    about.extend(project.last_active.map(|then| time::age(then, now)));
    let wherever = match &project.git {
        Git::Yes {
            repository: Some(repository),
            ..
        } => format!("{repository} · {path}"),
        _ => path.to_owned(),
    };
    let head = row()
        .items_center()
        .gap(6.0)
        .child(arrow)
        .child(pick)
        .child(
            tiny(look, wherever)
                .truncate()
                .min_w(0.0)
                .grow(1.0)
                .key("where"),
        )
        .child(tiny(look, about.join(" · ")));
    let rows = listing.rows.get(path).copied().unwrap_or(ROWS);
    let shown: Vec<El> = if open {
        sessions()
            .take(rows)
            .map(|one| session(look, one, listing, busy, now))
            .collect()
    } else {
        Vec::new()
    };
    let left = places.len().saturating_sub(rows);
    let more = (open && left > 0).then(|| {
        let path = path.to_owned();
        row().pl(26.0).child(
            Button::new(format!("Show {} more", left.min(ROWS)))
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .on_press(move |app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.more_sessions_of(&path);
                    }
                })
                .build(&look.kit)
                .key(format!("more-sessions-of:{}", project.path)),
        )
    });
    col()
        .key(format!("sessions-of:{path}"))
        .role("group")
        .label(project.title.clone())
        .gap(4.0)
        .child(head)
        .children(shown)
        .children(more)
}

fn session(look: &Look, one: &Session, listing: &Listing, busy: bool, now: Millis) -> El {
    let id = one.id.clone();
    let mut about: Vec<String> = one.state.words().map(str::to_owned).into_iter().collect();
    about.push(welcome::source_name(&one.source).to_owned());
    about.extend(one.last_active.map(|then| time::age(then, now)));
    let first = one.first.as_ref().map(|words| {
        tiny(look, words.as_str())
            .truncate()
            .pl(28.0)
            .key("first-words")
    });
    row()
        .key(format!("session:{}", one.id))
        .pl(26.0)
        .gap(8.0)
        .items_start()
        .child(
            col()
                .grow(1.0)
                .flex_basis(0.0)
                .min_w(0.0)
                .child(
                    Checkbox::new(listing.picked.contains(&one.id))
                        .label(one.title.as_str())
                        .disabled(busy || !one.pickable())
                        .on_toggle(move |app: &mut App| app.pick_session(&id))
                        .build(look.paint())
                        .key(format!("pick-session:{}", one.id)),
                )
                .children(first),
        )
        .child(
            row()
                .h(24.0)
                .items_center()
                .child(tiny(look, about.join(" · "))),
        )
}

/// What the import came to: in one line, and what did not come with why.
pub(crate) fn result(look: &Look, came: &Came) -> El {
    let reasons = came
        .skipped
        .iter()
        .take(REASONS)
        .enumerate()
        .map(|(at, one)| {
            col()
                .key(format!("skipped:{at}"))
                .min_w(0.0)
                .child(
                    text(one.title.clone())
                        .font(SMALL)
                        .color(look.text)
                        .truncate(),
                )
                .child(tiny(look, one.why.as_str()).wrap())
        });
    let more = came.skipped.len().saturating_sub(REASONS);
    col()
        .key("sessions-result")
        .role("status")
        .padding(12.0)
        .gap(10.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .child(
            text(came.words())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .children(
            came.lost()
                .map(|words| text(words).font(SMALL.lh(19.0)).color(look.failed).wrap()),
        )
        .children(reasons)
        .children((more > 0).then(|| tiny(look, format!("And {more} more."))))
}

/// The buttons under it.
pub(crate) fn after_result(look: &Look, came: &Came) -> Vec<El> {
    let again = (came.unanswered > 0).then(|| {
        Button::new("Back to the list")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .on_press(|app: &mut App, _: &mut Tx| app.list_sessions_again())
            .build(&look.kit)
            .key("sessions-again")
    });
    let done = Button::new("Done")
        .variant(ButtonVariant::Contrast)
        .on_press(|app: &mut App, _: &mut Tx| app.leave_result())
        .build(&look.kit)
        .key("sessions-done");
    again.into_iter().chain([done]).collect()
}

/// The words of the button that imports, and whether it can be pressed.
pub(crate) fn import_button(welcome: &Welcome, open: bool) -> (String, bool) {
    if let Some((so_far, of)) = welcome.listing.progress {
        return (format!("Importing {so_far} of {of}…"), false);
    }
    let count = if open {
        welcome.listing.picked.len()
    } else {
        0
    };
    let can = !welcome.importing && (count > 0 || !welcome.review);
    (import_words(count, !welcome.review), can)
}
