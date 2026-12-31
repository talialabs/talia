//! What the list of pull requests says when it has no rows, with the ways on from there
//! (`PullRequestListEmptyState`).

use rune::{El, col, icon, row, text};
use talia_native_client::pull_empty;
use talia_native_client::pull_list::{Involvement, ListState};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::{App, Main, settings};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};

fn act(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

fn press(look: &Look, key: &str, words: &str, off: bool, run: fn(&mut Main)) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .disabled(off)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, run))
        .key(key.to_owned())
}

/// A title, what it means and what can be done.
pub(crate) fn notice(look: &Look, title: &str, words: Option<&str>, actions: Vec<El>) -> El {
    col()
        .key("pull-notice")
        .py(48.0)
        .px(20.0)
        .gap(8.0)
        .items_center()
        .child(text(title.to_owned()).font(TITLE).color(look.text).wrap())
        .children(words.map(|words| {
            text(words.to_owned())
                .font(SMALL)
                .color(look.muted)
                .wrap()
                .max_w(460.0)
        }))
        .children((!actions.is_empty()).then(|| {
            row()
                .key("pull-notice-actions")
                .flex_wrap()
                .gap(8.0)
                .children(actions)
        }))
}

fn tile(
    look: &Look,
    key: &str,
    sign: &'static rune::Icon,
    title: &str,
    words: &str,
    action: Option<El>,
) -> El {
    col()
        .key(key.to_owned())
        .w(230.0)
        .padding(12.0)
        .gap(6.0)
        .items_start()
        .radius(values::ROW_CARD)
        .border(1.0, look.line)
        .child(icon(sign, 16.0).color(look.muted))
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(
            text(words.to_owned())
                .font(TINY)
                .color(look.muted)
                .wrap()
                .w_full(),
        )
        .children(action)
}

fn tiles(both: [El; 2]) -> El {
    row()
        .key("pull-tiles")
        .flex_wrap()
        .gap(10.0)
        .justify_center()
        .children(both)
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

/// What stands in place of the rows.
pub(crate) fn empty(look: &Look, main: &Main) -> Vec<El> {
    let state = &main.pulls;
    let Some(listing) = state.listing() else {
        return Vec::new();
    };
    let query = state.search.text.trim();
    let checking = state.loading();
    let again = || {
        let words = if checking {
            "Checking..."
        } else {
            "Check again"
        };
        press(
            look,
            "pull-check-again",
            words,
            checking,
            Main::refresh_pulls,
        )
    };
    let more = state.has_more().then(|| {
        press(
            look,
            "pull-empty-more",
            "Load more pull requests",
            checking,
            Main::more_pulls,
        )
    });
    if main.view.shell.projects.is_empty() {
        let add = press(
            look,
            "pull-add-project",
            "Add project",
            false,
            Main::ask_add_project,
        );
        return vec![
            notice(
                look,
                "No projects in this workspace",
                Some("Add a project, and the pull requests from its repository appear here."),
                vec![add],
            ),
            tiles([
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
            ]),
        ];
    }
    if let Some(sign_in) = pull_empty::sign_in(&listing.providers) {
        let settings = press(
            look,
            "pull-sign-in-settings",
            "Open settings",
            false,
            |main| {
                main.open_settings(settings::Page::SourceControl);
            },
        );
        return vec![
            notice(
                look,
                &format!("Sign in to {}", sign_in.hosts),
                Some(&sign_in.words),
                vec![again()],
            ),
            tiles([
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
            ]),
        ];
    }
    let filtered = filtered(main);
    if query.is_empty()
        && !filtered
        && let Some(words) = pull_empty::unread(&listing.errors)
    {
        let retry = press(look, "pulls-retry", "Retry", checking, Main::refresh_pulls);
        return vec![notice(
            look,
            "Could not load pull requests",
            Some(&words),
            vec![retry],
        )];
    }
    if !query.is_empty() {
        let shown = pull_empty::short_query(query);
        let clear = press(
            look,
            "pull-clear-search",
            "Clear search",
            false,
            Main::clear_pull_search,
        );
        return vec![notice(
            look,
            &format!("Nothing matches “{shown}”"),
            Some(
                "The hosts were searched for it. Try fewer words, or search by number, author or \
                 branch.",
            ),
            vec![clear, again()],
        )];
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
            false,
            Main::clear_pull_filters,
        );
        return vec![notice(
            look,
            "No pull requests match",
            Some(words.as_deref().unwrap_or("Widen the filters to see more.")),
            [Some(clear), more].into_iter().flatten().collect(),
        )];
    }
    let all = press(look, "pull-show-all", "Show all", false, |main| {
        main.set_pull_state(ListState::All);
    });
    vec![
        notice(
            look,
            "No open pull requests",
            Some("Open pull requests from every project in this workspace appear here."),
            more.into_iter().chain([again()]).collect(),
        ),
        tiles([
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
        ]),
    ]
}
