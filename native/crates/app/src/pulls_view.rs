//! The page of all pull requests (`PullRequestsPage`): search, sort, filters, saved views and the
//! list under its headings.

use rune::{
    Color, El, Icon, Key, KeyEvent, PointerPress, Side, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::popover::beside_or_below;
use rune_kit::{Placement, TextInput};
use talia_native_client::issues::ago;
use talia_native_client::pull_list::{Entry, Group, GroupKey, Involvement, Label, ListState, Sort};
use talia_native_client::pull_list_stack::Item;
use talia_native_client::pull_query::Filters;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::pages::Page;
use crate::app::pulls::{Dropdown, PullViews, Sub, WAKE};
use crate::app::{App, Main, Screen};
use crate::floats::Floats as _;
use crate::icons;
use crate::issues_view::{button, chevron, entry, page_notice, project_entry, scrolls, tool};
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::opened::opened_in_pane;
use crate::pages_view::{self, Beside};
use crate::pane_view;
use crate::pulls_stack_view;
use crate::saved_views_view;
use crate::small_menu_view::pull_number;

/// The key of the search field.
pub const SEARCH: &str = "pull-search";
const LIST: f32 = 1000.0;
/// Rows narrower than this have a line of their own for where it stands (`@max-2xl/pr-list`).
const THREE_LINES: f32 = 632.0;
/// Under this width of the list the search has a line of its own, and beside the buttons it is
/// never narrower than the second (`@lg/pr-list` and `min-w-56` of the web app).
const ONE_LINE: f32 = 512.0;
/// In a narrower row the age gives way to the quick actions.
const AGED: f32 = 340.0;
const SEARCH_MIN: f32 = 224.0;

/// How tall each row is in a list whose rows are `across` points: a drag from one row's "Close"
/// counts the rows it passes by this.
pub(crate) fn tall(across: f32) -> f32 {
    if across < THREE_LINES { 74.0 } else { 56.0 }
}

pub(crate) fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn search_field(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.pulls.search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn pick_field(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.pulls.pick_search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// The page in its pane, which is `wide` points across.
pub fn view(app: &App, main: &Main, dark: bool, window: f32, wide: f32) -> El {
    let look = app.look(dark);
    // What an open pull request takes beside the list is not the list's.
    let taken = pages_view::beside_width(window, wide);
    let column = match main.pulls.chosen() {
        Some(_) if taken < wide => wide - taken,
        _ => wide,
    };
    let list = [Some(controls(look, main, column)), page_notice(look, main)];
    let list = list.into_iter().flatten().chain([col()
        .key("pull-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .scroll(scrolls())
        .child(
            col()
                .w_full()
                .max_w(LIST)
                .px(20.0)
                .pb(24.0)
                .children(listed(look, main, app.now, window, wide)),
        )]);
    let beside = main.pulls.chosen().map(|one| Beside {
        key: "pulls-beside",
        title: format!("#{}", one.number),
        close: ("pulls-close", "Back to pull requests", "Close pull request"),
        on_close: Main::close_chosen_pull,
        // Another pull request is another page: nothing of the last one stays.
        shown: col()
            .key(format!("pulls-page:{}", one.key()))
            .grow(1.0)
            .min_h(0.0)
            .child(crate::pull_code_view::page(app, main, dark, taken)),
    });
    let mut page = pages_view::with_beside(
        app,
        main,
        dark,
        (window, wide),
        ("pulls-page", "pulls-column", Page::Pulls),
        list,
        beside,
    );
    match main.pulls.menu() {
        Some(Dropdown::Host) => page = page.children(crate::pull_review_view::hosts(look, main)),
        Some(Dropdown::Sort) => page = page.children(sorts(look, main)),
        Some(Dropdown::Filters) => page = page.children(filters(look, main)),
        Some(Dropdown::Views) => {
            // It closes itself, and gives the keyboard back to its button: `closes` below would
            // take Escape before it.
            let menu = saved_views_view::menu::<PullViews>(look, main);
            return page.children(menu.into_iter().flatten());
        }
        Some(Dropdown::Stack) => {
            let menu = pulls_stack_view::layers(look, main, app.now);
            page = page.children(menu.into_iter().flatten());
        }
        Some(Dropdown::Checks) => {
            let menu = pulls_stack_view::checks(look, main);
            page = page.children(menu.into_iter().flatten());
        }
        None => return page,
    }
    // The button under which the list opened keeps the keyboard.
    page.on_key(|app: &mut App, event: &KeyEvent, _: &mut Tx| closes(app, event))
}

/// Escape closes the list that is open.
fn closes(app: &mut App, event: &KeyEvent) -> bool {
    let escape = event.key == Key::Escape;
    if escape {
        act(app, Main::close_pull_menu);
    }
    escape
}

fn controls(look: &Look, main: &Main, column: f32) -> El {
    let state = &main.pulls;
    let search = TextInput::new(&state.search)
        .label("Search pull requests")
        .placeholder("Search pull requests, or label:bug")
        .width(None)
        .height(32.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(search_field)
        .on_input_selection(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut()
                && let Some(due) = main.pull_search_typed(now)
            {
                tx.wake_at_unix_key(WAKE, due);
            }
        })
        .on_submit(|app: &mut App, _: &mut Tx| act(app, Main::submit_pull_search))
        .build(&look.kit)
        .key(SEARCH)
        .fill(look.raised)
        .radius(8.0);
    let filter = state.filter();
    let shown = state.shown_filters();
    let count = [
        filter.state != ListState::Open,
        filter.involvement != Involvement::All,
        shown.author.is_some(),
        shown.draft.is_some(),
        shown.review.is_some(),
        shown.checks.is_some(),
        filter.project_id.is_some(),
    ]
    .into_iter()
    .filter(|on| *on)
    .count()
        + shown.labels.len();
    let filters = button(look, "pull-filters", &icons::FILTER, "Filters")
        .children((count > 0).then(|| text(count.to_string()).font(TINY).color(look.muted)));
    let refresh = tool(
        look,
        "pulls-refresh",
        &icons::RESET,
        "Refresh pull requests",
    )
    .on_press(|app: &mut App| act(app, Main::refresh_pulls));
    let search = col().key("pull-find").child(search);
    let search = if column < ONE_LINE {
        search.w_full()
    } else {
        search.grow(1.0).min_w(SEARCH_MIN)
    };
    // In the web app's order. They go to a line of their own when the search has no room beside
    // them, and break among themselves when they have none either.
    let tools = row()
        .key("pull-tools")
        .min_w(0.0)
        .max_w_full()
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(dropper(
            button(look, "pull-sort", &icons::SORT, "Sort").child(chevron(look)),
            Dropdown::Sort,
            "pull-sort",
            main,
        ))
        .child(dropper(filters, Dropdown::Filters, "pull-filters", main))
        .child(saved_views_view::button::<PullViews>(look, main))
        .child(crate::pull_review_view::host_button(look, main))
        .child(refresh);
    row()
        .w_full()
        .max_w(LIST)
        .px(20.0)
        .pt(16.0)
        .pb(12.0)
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(search)
        .child(tools)
}

/// The button of this key, under which the list opens.
pub(crate) fn dropper(element: El, menu: Dropdown, key: &str, main: &Main) -> El {
    let open = main.pulls.menu();
    pane_view::opens(main, key, element)
        .opens_list(open == Some(menu), "pull-menu", |app: &mut App| {
            act(app, Main::close_pull_menu)
        })
        .on_press(move |app: &mut App| act(app, |main| main.toggle_pull_menu(menu)))
}

/// How wide a list under a button and what opens from it are.
const LIST_WIDTH: f32 = 250.0;

fn list(look: &Look, key: &str, label: &str, rows: Vec<El>) -> El {
    col()
        .key(key.to_owned())
        .surface("menu")
        .focus_group()
        .label(label.to_owned())
        .w(LIST_WIDTH)
        .max_h(420.0)
        .scroll(scrolls())
        .padding(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .closes(|app: &mut App| act(app, Main::close_pull_menu))
        .children(rows)
}

/// A list under the button of this key, and what closes it on a press beside it.
pub(crate) fn dropdown(look: &Look, main: &Main, key: &str, label: &str, rows: Vec<El>) -> [El; 2] {
    floating(look, main, key, label, rows, (LIST_WIDTH, rune::Align::End))
}

/// [`dropdown`], of this width and at this end of the button.
pub(crate) fn floating(
    look: &Look,
    main: &Main,
    key: &str,
    label: &str,
    rows: Vec<El>,
    (wide, align): (f32, rune::Align),
) -> [El; 2] {
    let scrim = crate::floats::scrim(
        "pull-scrim",
        pane_view::way_back(main, key),
        |app: &mut App| act(app, Main::close_pull_menu),
    );
    let list = list(look, "pull-menu", label, rows).w(wide).anchored(
        pane_view::way_back(main, key),
        Side::Bottom,
        align,
        4.0,
    );
    [scrim, list]
}

const SORTS: [(Sort, &str); 7] = [
    (Sort::Ready, "Merge readiness"),
    (Sort::Blocked, "Blocked on me"),
    (Sort::Updated, "Recently updated"),
    (Sort::Newest, "Newest shown"),
    (Sort::Oldest, "Oldest shown"),
    (Sort::Largest, "Largest shown"),
    (Sort::Smallest, "Smallest shown"),
];

const STATES: [(ListState, &str); 4] = [
    (ListState::All, "All"),
    (ListState::Open, "Open"),
    (ListState::Closed, "Closed"),
    (ListState::Merged, "Merged"),
];

const INVOLVEMENTS: [(Involvement, &str); 3] = [
    (Involvement::All, "All"),
    (Involvement::Reviewing, "Reviewing"),
    (Involvement::Authored, "Authored"),
];

const DRAFTS: [(Option<&str>, &str); 3] = [
    (None, "All"),
    (Some("only"), "Drafts only"),
    (Some("hide"), "Hide drafts"),
];

const REVIEWS: [(Option<&str>, &str); 5] = [
    (None, "All"),
    (Some("approved"), "Approved"),
    (Some("changes-requested"), "Changes requested"),
    (Some("review-required"), "Review required"),
    (Some("none"), "No reviews"),
];

const CHECKS: [(Option<&str>, &str); 3] = [
    (None, "All"),
    (Some("passing"), "Passing"),
    (Some("failing"), "Failing"),
];

fn sorts(look: &Look, main: &Main) -> [El; 2] {
    let rows = SORTS.into_iter().map(|(sort, words)| {
        let on = main.pulls.filter().sort == sort;
        entry(look, format!("pull-sort:{words}"), words, Some(on))
            .on_press(move |app: &mut App| act(app, |main| main.set_pull_sort(sort)))
    });
    dropdown(
        look,
        main,
        "pull-sort",
        "Sort pull requests",
        rows.collect(),
    )
}

fn sub_of(sub: Sub) -> (&'static str, &'static str, &'static Icon) {
    match sub {
        Sub::State => ("pulls-state", "State", &icons::PULL_REQUEST),
        Sub::Involvement => ("pulls-involvement", "Involvement", &icons::USERS),
        Sub::Author => ("pulls-author", "Author", &icons::USER),
        Sub::Labels => ("pulls-labels", "Labels", &icons::TAG),
        Sub::Draft => ("pulls-draft", "Draft", &icons::PULL_REQUEST),
        Sub::Review => ("pulls-review", "Review", &icons::CIRCLE_CHECK),
        Sub::Checks => ("pulls-checks", "Checks", &icons::CIRCLE_DOT),
        Sub::Project => ("pulls-project", "Project", &icons::FOLDER),
    }
}

fn said(options: &[(Option<&str>, &'static str)], value: Option<&str>) -> String {
    let mut options = options.iter();
    let found = options.find(|(option, _)| *option == value);
    found.map_or("All", |(_, words)| words).to_owned()
}

fn chosen(main: &Main, sub: Sub) -> String {
    let filter = main.pulls.filter();
    let shown = main.pulls.shown_filters();
    match sub {
        Sub::State => { STATES.iter() }
            .find(|(state, _)| *state == filter.state)
            .map_or_else(String::new, |(_, words)| (*words).to_owned()),
        Sub::Involvement => { INVOLVEMENTS.iter() }
            .find(|(one, _)| *one == filter.involvement)
            .map_or_else(String::new, |(_, words)| (*words).to_owned()),
        Sub::Author => shown.author.unwrap_or_else(|| "Anyone".to_owned()),
        Sub::Labels => match shown.labels.as_slice() {
            [] => "Any".to_owned(),
            [one] => one.join(", "),
            several => format!("{} labels", several.len()),
        },
        Sub::Draft => said(&DRAFTS, shown.draft.as_deref()),
        Sub::Review => said(&REVIEWS, shown.review.as_deref()),
        Sub::Checks => said(&CHECKS, shown.checks.as_deref()),
        Sub::Project => { main.view.shell.projects.iter() }
            .find(|project| Some(&project.id) == filter.project_id.as_ref())
            .map_or_else(
                || "All projects".to_owned(),
                |project| project.title.clone(),
            ),
    }
}

/// A line that opens a list beside it, with what is chosen there.
fn opener(look: &Look, main: &Main, sub: Sub) -> El {
    let (key, words, sign) = sub_of(sub);
    let open = main.pulls.sub() == Some(sub);
    let value = chosen(main, sub);
    let line = row()
        .key(key)
        .role("menuitem")
        .focusable(true)
        .label(format!("{words}: {value}"))
        .expanded(open)
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
        .child(text(words).font(SMALL).color(look.text).grow(1.0))
        .child(
            text(value)
                .font(TINY)
                .color(look.muted)
                .truncate()
                .max_w(120.0),
        )
        .child(icon(&icons::CHEVRON, 12.0).color(look.faint))
        .on_press(move |app: &mut App| act(app, |main| main.open_pull_sub(sub)));
    let line = pane_view::opens(main, key, line);
    if open { line.fill(look.hover) } else { line }
}

fn filters(look: &Look, main: &Main) -> Vec<El> {
    let rule = |key: &str| el().key(key.to_owned()).h(1.0).w_full().fill(look.line);
    let mut rows = vec![
        opener(look, main, Sub::State),
        opener(look, main, Sub::Involvement),
        rule("pulls-rule"),
        opener(look, main, Sub::Author),
        opener(look, main, Sub::Labels),
        opener(look, main, Sub::Draft),
        opener(look, main, Sub::Review),
        opener(look, main, Sub::Checks),
    ];
    if !main.view.shell.projects.is_empty() || main.pulls.filter().project_id.is_some() {
        rows.push(rule("pulls-project-rule"));
        rows.push(opener(look, main, Sub::Project));
    }
    let mut shown: Vec<El> = dropdown(look, main, "pull-filters", "Filters", rows).into();
    if let Some(sub) = main.pulls.sub() {
        let (key, label, _) = sub_of(sub);
        let rows = sublist(look, main, sub);
        let row = pane_view::way_back(main, key);
        // On a side with too little room it would lie over the rows it belongs to.
        let (side, align) = beside_or_below(&row, LIST_WIDTH, Placement::LeftStart, 6.0).split();
        shown.push(list(look, "pull-submenu", label, rows).anchored_fit(
            pane_view::way_back(main, key),
            side,
            align,
            6.0,
        ));
    }
    shown
}

/// The lines of one value that a qualifier of the search can also name.
fn values(
    look: &Look,
    main: &Main,
    name: &'static str,
    options: &[(Option<&'static str>, &'static str)],
    held: fn(&Filters) -> Option<&str>,
    set: fn(&mut Filters, Option<String>),
) -> Vec<El> {
    let shown = main.pulls.shown_filters();
    let lines = options.iter().map(|&(value, words)| {
        let on = held(&shown) == value;
        entry(look, format!("pull-{name}:{words}"), words, Some(on)).on_press(
            move |app: &mut App| {
                act(app, |main| {
                    main.change_pull_filters(|filters| set(filters, value.map(str::to_owned)));
                });
            },
        )
    });
    lines.collect()
}

/// `first`: the key of the line below it.
fn pick_search(look: &Look, main: &Main, words: &str, first: Option<String>) -> El {
    let input = TextInput::new(&main.pulls.pick_search)
        .label(words)
        .placeholder(words)
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(pick_field)
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            closes(app, event) || pane_view::down_to(app, event, tx, first.as_deref())
        })
        .build(&look.kit)
        .key("pull-pick-search")
        .radius(7.0);
    opened_in_pane(input, "pull-pick-search")
}

fn needle(main: &Main) -> String {
    main.pulls.pick_search.text.trim().to_lowercase()
}

fn authors(look: &Look, main: &Main) -> Vec<El> {
    let (offered, _) = main.pulls.offered();
    let held = main.pulls.shown_filters().author;
    let needle = needle(main);
    let mut rows = vec![pick_search(
        look,
        main,
        "Search authors",
        Some("pull-author-anyone".to_owned()),
    )];
    rows.push(
        entry(
            look,
            "pull-author-anyone".to_owned(),
            "Anyone",
            Some(held.is_none()),
        )
        .on_press(|app: &mut App| act(app, |main| main.change_pull_filters(|f| f.author = None))),
    );
    let matching = offered
        .iter()
        .filter(|login| login.to_lowercase().contains(&needle));
    for login in matching {
        let on = held
            .as_ref()
            .is_some_and(|held| held.eq_ignore_ascii_case(login));
        let picked = login.clone();
        rows.push(
            entry(look, format!("pull-author:{login}"), login, Some(on)).on_press(
                move |app: &mut App| {
                    act(app, |main| {
                        main.change_pull_filters(|f| f.author = Some(picked.clone()));
                    });
                },
            ),
        );
    }
    rows
}

fn labels(look: &Look, main: &Main) -> Vec<El> {
    let (_, mut offered) = main.pulls.offered();
    let held: Vec<String> = { main.pulls.filter().labels.iter() }.cloned().collect();
    for label in &held {
        if !offered.iter().any(|one| one.eq_ignore_ascii_case(label)) {
            offered.push(label.clone());
        }
    }
    let needle = needle(main);
    let mut matching = { offered.iter() }
        .filter(|name| name.to_lowercase().contains(&needle))
        .peekable();
    let first = matching.peek().map(|name| format!("pull-label:{name}"));
    let mut rows = vec![pick_search(look, main, "Search labels", first)];
    for name in matching {
        let on = held.iter().any(|one| one.eq_ignore_ascii_case(name));
        let picked = name.clone();
        rows.push(
            entry(look, format!("pull-label:{name}"), name, Some(on)).on_press(
                move |app: &mut App| {
                    act(app, |main| main.toggle_pull_label(&picked));
                },
            ),
        );
    }
    if rows.len() == 1 {
        rows.push(
            row()
                .key("pull-no-labels")
                .h(28.0)
                .px(8.0)
                .items_center()
                .child(text("No labels found").font(SMALL).color(look.muted)),
        );
    }
    rows
}

fn sublist(look: &Look, main: &Main, sub: Sub) -> Vec<El> {
    let filter = main.pulls.filter();
    match sub {
        Sub::State => { STATES.into_iter() }
            .map(|(state, words)| {
                let on = filter.state == state;
                entry(look, format!("pull-state:{words}"), words, Some(on))
                    .on_press(move |app: &mut App| act(app, |main| main.set_pull_state(state)))
            })
            .collect(),
        Sub::Involvement => { INVOLVEMENTS.into_iter() }
            .map(|(involvement, words)| {
                let on = filter.involvement == involvement;
                entry(look, format!("pull-involvement:{words}"), words, Some(on)).on_press(
                    move |app: &mut App| {
                        act(app, |main| main.set_pull_involvement(involvement));
                    },
                )
            })
            .collect(),
        Sub::Author => authors(look, main),
        Sub::Labels => labels(look, main),
        Sub::Draft => values(
            look,
            main,
            "draft",
            &DRAFTS,
            |filters| filters.draft.as_deref(),
            |filters, value| filters.draft = value,
        ),
        Sub::Review => values(
            look,
            main,
            "review",
            &REVIEWS,
            |filters| filters.review.as_deref(),
            |filters, value| filters.review = value,
        ),
        Sub::Checks => values(
            look,
            main,
            "checks",
            &CHECKS,
            |filters| filters.checks.as_deref(),
            |filters, value| filters.checks = value,
        ),
        Sub::Project => {
            let all = filter.project_id.is_none();
            let mut rows = vec![
                entry(
                    look,
                    "pull-project-all".to_owned(),
                    "All projects",
                    Some(all),
                )
                .on_press(|app: &mut App| act(app, |main| main.set_pull_project(None))),
            ];
            for project in main.projects_in_order(&main.view.shell.projects) {
                let on = filter.project_id.as_ref() == Some(&project.id);
                let id = project.id.clone();
                let line = project_entry(look, main, format!("pull-project:{id}"), project, on);
                rows.push(line.on_press(move |app: &mut App| {
                    act(app, |main| main.set_pull_project(Some(id.clone())));
                }));
            }
            rows
        }
    }
}

fn notice(look: &Look, title: &str, words: Option<&str>, action: Option<El>) -> El {
    crate::pulls_empty_view::notice(look, title, words, action.into_iter().collect())
}

fn secondary(look: &Look, key: &str, words: &str, press: fn(&mut Main)) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, press))
        .key(key.to_owned())
}

fn listed(look: &Look, main: &Main, now: i64, window: f32, wide: f32) -> Vec<El> {
    let state = &main.pulls;
    let groups = state.groups();
    // How wide the list's rows are, with what may stand beside the list.
    let beside = (main.pulls.chosen()).map(|_| pages_view::beside_width(window, wide));
    let across = (wide - beside.unwrap_or_default()).min(LIST) - 40.0;
    let mut rows = Vec::new();
    if let Some(error) = state.error()
        && groups.is_empty()
    {
        return vec![crate::pull_list_rest_view::failed(look, main, error)];
    }
    let Some(listing) = state.listing() else {
        return vec![crate::pull_list_rest_view::loading(look)];
    };
    // Signed out everywhere, or nothing could be read: the notice says it all.
    let replaced = groups.is_empty() && crate::pulls_empty_view::says_the_hosts(main);
    for provider in listing
        .providers
        .iter()
        .filter(|one| !one.configured && !replaced)
    {
        let words = provider.detail.as_deref();
        let words = words.unwrap_or("This host could not be read.");
        rows.push(
            text(format!("{}: {words}", provider.host))
                .key(format!("pull-provider:{}", provider.host))
                .font(SMALL)
                .color(look.muted)
                .wrap()
                .py(4.0),
        );
    }
    for failure in listing.errors.iter().filter(|_| !replaced) {
        rows.push(
            text(format!("{}: {}", failure.project_title, failure.message))
                .key(format!("pull-failure:{}", failure.project_id))
                .font(SMALL)
                .color(look.muted)
                .wrap()
                .py(4.0),
        );
    }
    if groups.is_empty() {
        if state.loading() {
            rows.push(notice(look, "Loading pull requests…", None, None));
        } else {
            rows.extend(crate::pulls_empty_view::empty(look, main));
        }
    }
    for group in &groups {
        rows.extend(head(look, group));
        for item in group.items() {
            match item {
                Item::Row(one) => rows.push(whole(look, main, one, now, None, across)),
                Item::Stack { key, layers } => {
                    let last = layers.len() - 1;
                    rows.extend(pulls_stack_view::stack(
                        look,
                        main,
                        &key,
                        &layers,
                        now,
                        across,
                        || {
                            { layers.iter().enumerate() }
                                .map(|(index, one)| {
                                    let rail = pulls_stack_view::rail(look, one, index == last);
                                    whole(look, main, one, now, Some(rail), across)
                                })
                                .collect()
                        },
                    ));
                }
            }
        }
    }
    if state.has_more() {
        rows.push(
            col()
                .key("pull-more-row")
                .items_center()
                .py(12.0)
                .child(secondary(
                    look,
                    "pull-more",
                    "Load more pull requests",
                    Main::more_pulls,
                )),
        );
    } else if state.at_the_most() && !groups.is_empty() {
        rows.push(crate::pull_list_rest_view::narrow_the_search(look));
    }
    if let Some(error) = state.error() {
        rows.push(crate::pull_list_rest_view::stale(look, main, error));
    }
    rows
}

fn head(look: &Look, group: &Group) -> Option<El> {
    (!group.label.is_empty()).then(|| {
        row()
            .key(format!("pull-group:{}", group.label))
            .role("heading")
            .label(format!("{} {}", group.label, group.entries.len()))
            .h(32.0)
            .px(10.0)
            .gap(6.0)
            .items_center()
            // In the column of the rows' own signs.
            .child(
                row()
                    .w(16.0)
                    .mr(4.0)
                    .justify_center()
                    .child(icon(head_sign(group.key), 14.0).color(look.muted)),
            )
            .child(text(group.label).font(TINY).color(look.muted))
            .child(
                text(group.entries.len().to_string())
                    .font(TINY)
                    .color(look.faint),
            )
    })
}

fn head_sign(key: GroupKey) -> &'static Icon {
    match key {
        GroupKey::Needs => &icons::INBOX,
        GroupKey::Authored => &icons::PEN_LINE,
        GroupKey::ReviewRequested => &icons::EYE,
        GroupKey::Others => &icons::USERS,
    }
}

/// The sign of its state (`PullRequestStateGlyph`).
fn sign(look: &Look, one: &Entry) -> (&'static Icon, Color, &'static str) {
    match one.state.as_str() {
        "merged" => (&icons::MERGE, look.project(13), "Merged"),
        "closed" => (&icons::PULL_REQUEST, look.failed, "Closed"),
        _ if one.is_draft => (&icons::PULL_REQUEST, look.muted, "Draft"),
        _ => (&icons::PULL_REQUEST, look.done, "Open"),
    }
}

/// How much it changes, where that is known.
pub(crate) fn sized(look: &Look, additions: u64, deletions: u64) -> Option<El> {
    let count = |words: String, color: Color| text(words).font(TINY).color(color);
    (additions + deletions > 0).then(|| {
        row()
            .gap(4.0)
            .child(count(format!("+{additions}"), look.done))
            .child(count(format!("−{deletions}"), look.failed))
    })
}

/// A row's number.
fn number(look: &Look, one: &Entry) -> El {
    let words = text(format!("#{}", one.number))
        .key(format!("pull-number:{}", one.key()))
        .font(TINY)
        .color(look.muted);
    pull_number(words, one.number, &one.url, &one.provider)
}

/// What the lines of a row say.
pub(crate) struct Lines<'a> {
    /// Whose title and author.
    pub of: &'a Entry,
    pub number: El,
    /// At the end of the first line.
    pub marks: Vec<El>,
    pub labels: Vec<&'a Label>,
    /// Which row it is.
    pub key: String,
    /// How wide the row is.
    pub across: f32,
    /// Where it stands, before the time.
    pub state: Option<El>,
    /// When it was changed, or what is there instead.
    pub time: El,
}

/// The words for a row's time.
pub(crate) fn when(look: &Look, words: String) -> El {
    text(words).font(TINY).color(look.muted).nowrap()
}

pub(crate) fn lines(look: &Look, said: Lines<'_>) -> El {
    let one = said.of;
    let author = one.author.as_ref().map_or("ghost", |author| &author.login);
    let whole = |words: String| text(words).font(TINY).color(look.muted).nowrap();
    let small = |words: String| whole(words).truncate();
    // Where there is little room the repository gives way first.
    let author = if author.chars().count() > 16 {
        small(author.to_owned())
    } else {
        whole(author.to_owned())
    };
    let labels = crate::pull_list_rest_view::labels(look, &said.key, &said.labels, said.across);
    let first = row()
        .key("pull-line-title")
        .gap(8.0)
        .items_center()
        .child(
            text(one.title.clone())
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate()
                .min_w(0.0),
        )
        .child(said.number)
        .child(col().grow(1.0))
        .children(said.marks);
    let second = row()
        .key("pull-line-who")
        .gap(8.0)
        .items_center()
        .child(author)
        .child(small(one.repository.clone()).min_w(0.0))
        .children(labels)
        .child(col().grow(1.0));
    let drawn = col().grow(1.0).min_w(0.0).gap(3.0).child(first);
    if said.across < THREE_LINES {
        let third = row()
            .key("pull-line-state")
            .h(16.0)
            .gap(8.0)
            .items_center()
            .children(said.state.map(El::shrink))
            .child(col().grow(1.0))
            .child(said.time);
        drawn.child(second).child(third)
    } else {
        drawn.child(second.children(said.state).child(said.time))
    }
}

/// A row `across` points wide with its menu and its quick actions, marked while its page is beside
/// the list. `rail`: it is a layer of an unfolded stack.
fn whole(look: &Look, main: &Main, one: &Entry, now: i64, rail: Option<El>, across: f32) -> El {
    let entry = one.clone();
    let quick = crate::pull_review_view::quick(look, main, one, across);
    let line = line(look, main, one, now, rail, across, quick.is_some())
        .children(quick)
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            act(app, |main| main.open_pull_row_menu(&entry, at));
        });
    if main.pulls.chosen().is_some_and(|chosen| chosen.is(one)) {
        line.a11y_selected(true).fill(look.hover)
    } else {
        line
    }
}

/// `quick`: its quick actions stand beside the words.
fn line(
    look: &Look,
    main: &Main,
    one: &Entry,
    now: i64,
    rail: Option<El>,
    across: f32,
    quick: bool,
) -> El {
    let (glyph, color, words) = sign(look, one);
    let pressed = one.clone();
    let mut marks = Vec::new();
    if rail.is_none() {
        marks.extend(pulls_stack_view::chip(look, main, one));
    }
    // Beside the quick actions the title of a narrow row needs the room of what else is there.
    if !(quick && across < crate::pull_review_view::NAMED) {
        marks.extend(pulls_stack_view::size(look, main, &[one], None));
    }
    let need = main.pulls.need_of(one);
    let time = if quick && across < AGED {
        el()
    } else {
        when(look, ago(&one.updated_at, now))
    };
    let time = match need {
        Some(need) => crate::pull_need_view::instead_of(look, main, one, need, time),
        None => time,
    };
    let shown = lines(
        look,
        Lines {
            of: one,
            number: number(look, one),
            marks,
            labels: one.labels.iter().collect(),
            key: one.key(),
            across,
            state: pulls_stack_view::standing(look, main, one, need, "", ""),
            time,
        },
    );
    let conflicts = one.state == "open" && !one.is_draft && one.mergeability == "conflicting";
    // In a stack the node of the rail stands there, and the line goes on past the row's edges.
    let sign = if rail.is_some() {
        el().w(16.0)
    } else {
        el().pt(2.0)
            .child(icon(glyph, 16.0).color(color))
            .children(conflicts.then(|| {
                icon(&icons::WARNING, 11.0)
                    .color(look.failed)
                    .absolute(8.0, 9.0)
            }))
    };
    row()
        .key(format!("pull:{}", one.key()))
        .role("link")
        .focusable(true)
        .label(format!(
            "Pull request #{}: {}, {words}",
            one.number, one.title
        ))
        .h(tall(across))
        .px(10.0)
        .py(8.0)
        .gap(10.0)
        .radius(8.0)
        .hover_fill(look.hover)
        .hover_group()
        .on_press(move |app: &mut App| act(app, |main| main.select_pull(&pressed)))
        .children(rail)
        .child(sign)
        .child(shown)
}
