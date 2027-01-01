//! What the list of pull requests says when it has no rows, with the ways on from there
//! (`PullRequestListEmptyState`).

use rune::{El, Icon};
use talia_native_client::pull_empty;
use talia_native_client::pull_list::{Involvement, ListState};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::empty::{Empty, Tile};

use crate::app::{App, Main, settings};
use crate::icons;
use crate::look::Look;
use crate::pull_list_rest_view::idle;

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

fn button(
    look: &Look,
    key: &str,
    words: &str,
    run: fn(&mut Main),
    how: fn(Button) -> Button,
) -> El {
    how(Button::new(words))
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, run))
        .key(key.to_owned())
}

fn press(look: &Look, key: &str, words: &str, run: fn(&mut Main)) -> El {
    button(look, key, words, run, |button| {
        button.variant(Variant::Secondary)
    })
}

/// "Retry": a read that goes on keeps the button, and the keyboard on it.
pub(crate) fn retry(look: &Look, main: &Main) -> El {
    let checks = main.pulls.checks_again();
    let button = Button::new("Retry")
        .variant(Variant::Secondary)
        .loading(checks)
        .build(look.paint())
        .key("pulls-retry");
    if checks {
        button
    } else {
        button.on_press(|app: &mut App| act(app, Main::refresh_pulls))
    }
}

/// In a tile.
fn small(look: &Look, key: &str, words: &str, run: fn(&mut Main)) -> El {
    button(look, key, words, run, |button| {
        button.variant(Variant::Secondary).size(Size::Compact)
    })
}

/// A title, what it means and what can be done.
pub(crate) fn notice(
    look: &Look,
    sign: &'static Icon,
    title: &str,
    words: &str,
    actions: Vec<El>,
) -> El {
    Empty::notice(sign, title)
        .words(words)
        .actions("pull-notice-actions", actions)
        .build(look.paint())
        .key("pull-notice")
}

/// A list with nothing to narrow, and how something gets there.
fn page(look: &Look, title: &str, words: &str, actions: Vec<El>, tiles: [El; 2]) -> El {
    Empty::page(idle(look), title)
        .words(words)
        .actions("pull-notice-actions", actions)
        .tiles("pull-tiles", tiles)
        .build(look.paint())
        .key("pull-notice")
}

fn tile(
    look: &Look,
    key: &str,
    sign: &'static Icon,
    title: &str,
    words: &str,
    action: Option<El>,
) -> El {
    let tile = Tile::new(sign, title, words);
    let tile = match action {
        Some(action) => tile.action(action),
        None => tile,
    };
    tile.build(look.paint()).key(key.to_owned())
}

/// Whether anything but the words of the search narrows the list.
fn filtered(main: &Main) -> bool {
    let filter = main.pulls.filter();
    filter.state != ListState::Open
        || filter.involvement != Involvement::All
        || filter.project_id.is_some()
        || filter.host.is_some()
        || !filter.menu().is_empty()
}

fn project_title(main: &Main) -> Option<String> {
    let id = main.pulls.filter().project_id.as_ref()?;
    let found = { main.view.shell.projects.iter() }.find(|one| &one.id == id);
    found.map(|one| one.title.clone())
}

/// Whether the notice says what the lines over an empty list would: which hosts are signed out,
/// or which repositories could not be read.
pub(crate) fn says_the_hosts(main: &Main) -> bool {
    let Some(listing) = main.pulls.listing() else {
        return false;
    };
    pull_empty::sign_in(&listing.providers).is_some()
        || (main.pulls.search.text.trim().is_empty()
            && !filtered(main)
            && !listing.errors.is_empty())
}

/// Whether the notice has a button for more rows: where the filters were only applied to what was
/// read so far, or nothing is open there.
pub(crate) fn offers_more(main: &Main) -> bool {
    let state = &main.pulls;
    let Some(listing) = state.listing() else {
        return false;
    };
    (state.has_more() || state.loads_more())
        && !main.view.shell.projects.is_empty()
        && pull_empty::sign_in(&listing.providers).is_none()
        && state.search.text.trim().is_empty()
        && (filtered(main) || pull_empty::unread(&listing.errors).is_none())
}

/// What stands in place of the rows.
pub(crate) fn empty(look: &Look, main: &Main) -> Option<El> {
    let state = &main.pulls;
    let listing = state.listing()?;
    let query = state.search.text.trim();
    let again = || {
        let checks = state.checks_again();
        let button = Button::new(if checks { "Checking…" } else { "Check again" })
            .variant(Variant::Ghost)
            .icon(&icons::RESET)
            .loading(checks)
            .build(look.paint())
            .key("pull-check-again");
        if checks {
            button
        } else {
            button.on_press(|app: &mut App| act(app, Main::refresh_pulls))
        }
    };
    let more = offers_more(main).then(|| {
        let loads = state.loads_more();
        let words = if loads {
            "Loading…"
        } else {
            "Load more pull requests"
        };
        let button = Button::new(words)
            .variant(Variant::Secondary)
            .unavailable(loads)
            .build(look.paint())
            .key("pull-empty-more");
        if loads {
            button
        } else {
            button.on_press(|app: &mut App| act(app, Main::more_pulls))
        }
    });
    if main.view.shell.projects.is_empty() {
        let add = press(
            look,
            "pull-add-project",
            "Add project",
            Main::ask_add_project,
        );
        return Some(page(
            look,
            "No projects in this workspace",
            "Add a project, and the pull requests from its repository appear here.",
            vec![add],
            [
                tile(
                    look,
                    "pull-tile-remote",
                    &icons::BRANCH,
                    "From its remote",
                    "Read from each project's GitHub or GitLab repository.",
                    None,
                ),
                tile(
                    look,
                    "pull-tile-server",
                    &icons::SERVER,
                    "On this server",
                    "Uses the host's sign-in where talia runs.",
                    None,
                ),
            ],
        ));
    }
    if let Some(sign_in) = pull_empty::sign_in(&listing.providers) {
        let settings = small(look, "pull-sign-in-settings", "Open settings", |main| {
            main.open_settings(settings::Page::SourceControl);
        });
        return Some(page(
            look,
            &format!("Sign in to {}", sign_in.hosts),
            &sign_in.words,
            vec![again()],
            [
                tile(
                    look,
                    "pull-tile-server",
                    &icons::SERVER,
                    "On this server",
                    "Sign in where talia runs, not in this window.",
                    None,
                ),
                tile(
                    look,
                    "pull-tile-source",
                    &icons::SETTINGS,
                    "Source control",
                    "Each host's sign-in, in settings.",
                    Some(settings),
                ),
            ],
        ));
    }
    let filtered = filtered(main);
    if query.is_empty()
        && !filtered
        && let Some(words) = pull_empty::unread(&listing.errors)
    {
        let retry = retry(look, main);
        return Some(notice(
            look,
            &icons::WARNING,
            "Could not load pull requests",
            &words,
            vec![retry],
        ));
    }
    if !query.is_empty() {
        let shown = pull_empty::short_query(query);
        let clear = press(
            look,
            "pull-clear-search",
            "Clear search",
            Main::clear_pull_search,
        );
        return Some(notice(
            look,
            &icons::SEARCH,
            &format!("Nothing matches “{shown}”"),
            "The hosts were searched for it. Try fewer words, or search by number, author or \
             branch.",
            vec![clear, again()],
        ));
    }
    if filtered {
        let filter = state.filter();
        let host = filter.host.as_ref().map(|host| {
            let found = { listing.providers.iter() }.find(|one| &one.host == host);
            found.map_or_else(
                || host.clone(),
                |one| {
                    talia_native_client::pull_review::host_label(
                        &listing.providers,
                        &one.host,
                        &one.kind,
                    )
                },
            )
        });
        let words = pull_empty::summary(
            filter.state,
            filter.involvement,
            &filter.menu(),
            host.as_deref(),
            project_title(main).as_deref(),
        );
        let clear = press(
            look,
            "pull-clear-filters",
            "Clear filters",
            Main::clear_pull_filters,
        );
        return Some(notice(
            look,
            &icons::PULL_REQUEST_CLOSED,
            "No pull requests match",
            words.as_deref().unwrap_or("Widen the filters to see more."),
            [Some(clear), more].into_iter().flatten().collect(),
        ));
    }
    let all = small(look, "pull-show-all", "Show all", |main| {
        main.set_pull_state(ListState::All);
    });
    Some(page(
        look,
        "No open pull requests",
        "Open pull requests from every project in this workspace appear here.",
        more.into_iter().chain([again()]).collect(),
        [
            tile(
                look,
                "pull-tile-thread",
                &icons::PULL_REQUEST,
                "From a thread",
                "Create PR in a thread's git menu, and it lands here.",
                None,
            ),
            tile(
                look,
                "pull-tile-closed",
                &icons::MERGE,
                "Closed and merged",
                "Every pull request, not only open ones.",
                Some(all),
            ),
        ],
    ))
}
