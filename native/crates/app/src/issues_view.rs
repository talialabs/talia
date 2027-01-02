//! The issues page, one issue beside it or beside a thread, and the linked issues of the details
//! card: the web app's `IssuesPage.tsx`, `IssueDetailPanel.tsx` and `ThreadDetailsIssueRows.tsx`.
use talia_native_parts::badge::{self, Badge};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::choices::{Choice, Segmented};
use talia_native_parts::empty::Empty;

use crate::app::notices::Notice;
use crate::floats::Floats as _;
use crate::left::Left as _;
use crate::list_page_view::{self, Again, Find, LIST, Lists, Names, Piece, SIDE};
use crate::list_row_view;
use crate::opened::opened_in_pane;
use crate::prose::Prose as _;
use crate::tables;
use rune::{
    Color, El, Icon, Key, KeyEvent, ScrollSpec, Side, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::{TextArea, TextInput};
use talia_native_client::issues::{
    self, Actor, Detail, Entry, IssueState, Order, Part, Reference, Status, Tone, Tracker, Who,
};
use talia_native_client::reactions::{self, Reaction};
use talia_native_client::readable_error;
use talia_native_client::unloaded::{self, Unloaded};
use talia_native_client::wire::Project;
use talia_native_client::workflows::Pull;

use crate::app::issues::{self as state, Dropdown, IssueViews, Opened, Rewriting, Sub, Wording};
use crate::app::pages::Page;
use crate::app::{App, Main, Screen};
use crate::diff_comments::SUBMIT_KEYS;
use crate::icons;
use crate::issue_links_view;
use crate::keys;
use crate::late::{self, Stand, Told, What};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::pages_view::{self, Beside};
use crate::pane_view;
use crate::project_setup_view::icon as project_icon;
use crate::saved_views_view;

/// The key of the search field.
pub const SEARCH: &str = "issue-search";
/// The key of the comment's field.
pub const COMMENT: &str = "issue-comment-field";
/// Wakes the window when a search is to be sent.
const TYPING: rune::WakeKey = rune::WakeKey::new(60);
/// Wakes it when trackers are to be asked for people.
const PICKING: rune::WakeKey = rune::WakeKey::new(61);
/// The key of the line with an issue's labels and assignees.
const FACTS: &str = "issue-facts";
/// The keys of the fields an issue's title and text are rewritten in.
const TITLE_FIELD: &str = "issue-title-field";
const BODY_FIELD: &str = "issue-body-field";
/// The key of the search field of a list of labels or people.
pub const PICK: &str = "issue-pick-search";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// The same, and what is there from now on has the keyboard. Two panes can each show an issue.
fn focus_after(app: &mut App, tx: &mut Tx, key: &str, change: impl FnOnce(&mut Main)) {
    act(app, |main| {
        change(main);
        pane_view::focus(main, tx, key);
    });
}

fn search_field(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.issues.search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn comment_field(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.issues.comment,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn pick_field(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.issues.pick_search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

pub(crate) fn scrolls() -> ScrollSpec {
    ScrollSpec {
        stick_bottom: false,
    }
}

pub(crate) fn state_sign(look: &Look, state: &IssueState) -> (&'static Icon, Color) {
    match state.tone() {
        Tone::Open => (&icons::CIRCLE_DOT, look.done),
        // Violet, as a merged pull request.
        Tone::Done => (&icons::CIRCLE_CHECK, look.project(13)),
        Tone::Dropped => (&icons::CIRCLE_SLASH, look.muted),
    }
}

fn glyph(look: &Look, state: &IssueState) -> El {
    let (sign, color) = state_sign(look, state);
    el().role("img")
        .label(state.name.clone())
        .w(16.0)
        .center()
        .child(icon(sign, 16.0).color(color))
}

/// The first letter of the login, for the picture that is not read.
pub(crate) fn avatar(look: &Look, actor: &Actor) -> El {
    let letter = actor.login.chars().next().unwrap_or('?').to_uppercase();
    el().label(actor.login.clone())
        .size(16.0, 16.0)
        .radius(8.0)
        .center()
        .fill(look.text.alpha(0.08))
        .child(text(letter.to_string()).font(TINY).color(look.muted))
}

pub(crate) fn person(look: &Look, actor: Option<&Actor>) -> El {
    let ghost = Actor {
        login: "ghost".to_owned(),
        name: None,
    };
    let actor = actor.unwrap_or(&ghost);
    row()
        .gap(5.0)
        .items_center()
        .child(avatar(look, actor))
        .child(
            text(actor.login.clone())
                .font(TINY_MEDIUM)
                .color(look.text)
                .truncate(),
        )
}

/// A button with a sign and words, such as "Sort" and "Filters".
pub(crate) fn button(look: &Look, key: &str, sign: &'static Icon, words: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(words.to_owned())
        .h(32.0)
        .px(10.0)
        .gap(7.0)
        .radius(8.0)
        .items_center()
        .fill(look.raised)
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
        .child(text(words.to_owned()).font(SMALL_MEDIUM).color(look.text))
}

pub(crate) fn chevron(look: &Look) -> El {
    icon(&icons::CHEVRON_DOWN, 12.0).color(look.faint)
}

/// A square button with only a sign.
pub(crate) fn tool(look: &Look, key: &str, sign: &'static Icon, words: &str) -> El {
    el().key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(words.to_owned())
        .help(words.to_owned())
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
}

/// `element`, which has this key, opens and closes the list `menu`.
fn dropper(main: &Main, key: &str, element: El, menu: Dropdown) -> El {
    let open = main.issues.menu();
    pane_view::opens(main, key, element)
        .opens_list(open == Some(menu), "issue-menu", |app: &mut App| {
            act(app, Main::close_issue_menu)
        })
        .on_press(move |app: &mut App| act(app, |main| main.toggle_issue_menu(menu)))
}

/// The lists under the buttons of the page.
const LISTS: Lists = Lists {
    key: "issue-menu",
    scrim: "issue-scrim",
    close: Main::close_issue_menu,
};

/// A line of a list; `on`: it has a tick.
pub(crate) fn entry(look: &Look, key: String, words: &str, on: Option<bool>) -> El {
    led_entry(look, key, words, on, on.map(|on| tick(look, on)))
}

fn tick(look: &Look, on: bool) -> El {
    el().w(14.0)
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
}

/// A project of this server as such a line, its icon before its name.
pub(crate) fn project_entry(
    look: &Look,
    main: &Main,
    key: String,
    project: &Project,
    on: bool,
) -> El {
    let lead = row()
        .gap(8.0)
        .items_center()
        .child(tick(look, on))
        .child(project_icon::of(look, main, &project.id, 14.0));
    led_entry(look, key, &project.title, Some(on), Some(lead))
}

/// A line of a list with `lead`, a tick's place or a sign, before its words.
fn led_entry(look: &Look, key: String, words: &str, on: Option<bool>, lead: Option<El>) -> El {
    let line = row()
        .key(key)
        .role(match on {
            Some(_) => "menuitemcheckbox",
            None => "menuitem",
        })
        .focusable(true)
        .label(words.to_owned())
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .children(lead)
        .child(
            text(words.to_owned())
                .font(SMALL)
                .color(look.text)
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        );
    match on {
        Some(on) => line.checked(on),
        None => line,
    }
}

fn head(look: &Look, words: &str) -> El {
    row()
        .key(format!("head:{words}"))
        // A reason takes as many lines as it needs.
        .min_h(24.0)
        .px(8.0)
        .items_center()
        .child(
            text(words.to_owned())
                .font(TINY)
                .color(look.muted)
                .wrap()
                .min_w(0.0),
        )
}

pub(crate) const NAMES: Names = Names {
    scrolls: "issue-list",
    rows: "issue-rows",
    label: "Issues",
};

/// The page in its pane, which is `wide` points across.
pub fn view(app: &App, main: &Main, dark: bool, window: f32, wide: f32) -> El {
    let look = app.look(dark);
    // What an open issue takes beside the list is not the list's.
    let taken = pages_view::beside_width(window, wide);
    let has_beside = main.panel_pull().is_some() || main.issues.selected().is_some();
    let column = if has_beside && taken < wide {
        wide - taken
    } else {
        wide
    };
    let across = column.min(LIST) - 2.0 * SIDE;
    let list = [Some(controls(look, main, column)), page_notice(look, main)];
    let list = list.into_iter().flatten().chain([list_page_view::scrolling(
        main,
        &NAMES,
        listed(app, main, dark, across),
    )]);
    let pull = main.panel_pull().map(|one| Beside {
        key: "issues-beside",
        title: format!("#{}", one.number),
        close: ("issue-close", "Back to issues", "Close pull request"),
        on_close: |main| main.hide_panel(Page::Issues),
        shown: col()
            .key(format!("pulls-page:{}", one.key()))
            .grow(1.0)
            .min_h(0.0)
            .child(crate::pull_code_view::page(
                app,
                main,
                dark,
                pages_view::beside_width(window, wide),
            )),
    });
    let beside = pull.or_else(|| {
        main.issues.selected().and_then(|id| {
            let opened = main.issues.opened(id)?;
            let detail = opened.detail.as_ref().map(|detail| &detail.entry);
            let entry = detail.or(opened.seed.as_ref());
            Some(Beside {
                key: "issues-beside",
                title: entry.map_or_else(String::new, |entry| entry.display_key.clone()),
                close: ("issue-close", "Back to issues", "Close issue"),
                on_close: Main::close_issue,
                shown: issue(app, main, dark, id, false),
            })
        })
    });
    let mut page = pages_view::with_beside(
        app,
        main,
        dark,
        (window, wide),
        ("issues-page", "issues-column", Page::Issues),
        list,
        beside,
    );
    match main.issues.menu() {
        Some(Dropdown::Sort) => page = page.children(sorts(look, main)),
        Some(Dropdown::Filters) => page = page.children(filters(look, main)),
        Some(Dropdown::Views) => {
            page = page.children(
                saved_views_view::menu::<IssueViews>(look, main)
                    .into_iter()
                    .flatten(),
            );
        }
        Some(Dropdown::Tracker) => page = page.children(trackers(look, main)),
        _ => {}
    }
    page
}

/// The hosts of the trackers, each once.
fn hosts(main: &Main) -> Vec<(String, String)> {
    let mut hosts: Vec<(String, String)> = Vec::new();
    let listing = main.issues.listing();
    for tracker in listing.into_iter().flat_map(|listing| &listing.trackers) {
        if !hosts.iter().any(|(host, _)| *host == tracker.host) {
            let words = format!(
                "{} ({})",
                issues::provider_name(&tracker.tracker),
                tracker.host
            );
            hosts.push((tracker.host.clone(), words));
        }
    }
    hosts
}

fn controls(look: &Look, main: &Main, column: f32) -> El {
    let state = &main.issues;
    let filter = state.filter();
    let narrowed = [
        filter.status != Status::Open,
        filter.who != Who::Everyone,
        !filter.hidden.is_empty(),
        filter.assignee.is_some(),
    ];
    let count = narrowed.into_iter().filter(|on| *on).count() + filter.labels.len();
    let filters = button(look, "issue-filters", &icons::FILTER, "Filters")
        .children((count > 0).then(|| text(count.to_string()).font(TINY).color(look.muted)));
    let arrows = list_page_view::arrows(column);
    let arrow = || arrows.then(|| chevron(look));
    // "All" is a choice beside each host, so one host is enough for the menu. With a host chosen
    // the button is only its sign.
    let tracker = (!hosts(main).is_empty() || filter.host.is_some()).then(|| {
        let words = filter.host.clone().unwrap_or_else(|| "All".to_owned());
        let element = match filter.host {
            Some(_) => tool(look, "issue-tracker", &icons::PLUG, "Filter by tracker"),
            None => button(look, "issue-tracker", &icons::PLUG, &words).children(arrow()),
        };
        dropper(main, "issue-tracker", element, Dropdown::Tracker)
            .label(format!("Filter by tracker: {words}"))
    });
    let find = Find {
        key: SEARCH,
        label: "Search issues",
        placeholder: "Search issues",
        field: search_field,
        typed: Main::issue_search_typed,
        wake: TYPING,
        send: Main::send_issue_search,
    };
    let sort = button(look, "issue-sort", &icons::SORT, "Sort").children(arrow());
    let tools = [
        dropper(main, "issue-sort", sort, Dropdown::Sort),
        dropper(main, "issue-filters", filters, Dropdown::Filters),
        saved_views_view::button::<IssueViews>(look, main, arrows),
    ];
    let again: Again = ("issue-refresh", "Refresh issues", |main| {
        main.load_issues(true);
    });
    let tools = tools.into_iter().chain(tracker);
    list_page_view::bar(look, column, (find, &state.search), tools, again)
}

fn sorts(look: &Look, main: &Main) -> [El; 2] {
    let rows = Order::EVERY.into_iter().map(|order| {
        let on = main.issues.filter().order == order;
        entry(look, format!("sort:{order:?}"), order.words(), Some(on))
            .on_press(move |app: &mut App| act(app, |main| main.set_issue_order(order)))
    });
    LISTS.under(look, main, "issue-sort", "Sort issues", rows.collect())
}

/// A line that opens a list beside it, with what is chosen there.
fn opener(look: &Look, main: &Main, sub: Sub, words: &str, chosen: String) -> El {
    let open = main.issues.sub() == Some(sub);
    let said = (sub_sign(sub), words, chosen.as_str());
    list_page_view::opener(look, main, sub_key(sub), said, open).on_press(
        move |app: &mut App, tx: &mut Tx| {
            act(app, |main| {
                main.open_issue_sub(sub);
                if main.issues.sub() != Some(sub) {
                    // The search field that had the keyboard goes with the list.
                    pane_view::focus(main, tx, sub_key(sub));
                } else if matches!(sub, Sub::Labels | Sub::Assignee) {
                    pane_view::focus(main, tx, PICK);
                }
            });
        },
    )
}

fn sub_key(sub: Sub) -> &'static str {
    match sub {
        Sub::State => "filter-state",
        Sub::Involvement => "filter-involvement",
        Sub::Projects => "filter-projects",
        Sub::Labels => "filter-labels",
        Sub::Assignee => "filter-assignee",
    }
}

fn sub_sign(sub: Sub) -> &'static Icon {
    match sub {
        Sub::State => &icons::CIRCLE_DOT,
        Sub::Involvement => &icons::USERS,
        Sub::Projects => &icons::FOLDER,
        Sub::Labels => &icons::TAG,
        Sub::Assignee => &icons::USER,
    }
}

fn filters(look: &Look, main: &Main) -> Vec<El> {
    let filter = main.issues.filter();
    let labels = match filter.labels.as_slice() {
        [] => "Any".to_owned(),
        [one] => one.clone(),
        several => format!("{} labels", several.len()),
    };
    let projects = match filter.hidden.len() {
        0 => "All projects".to_owned(),
        hidden => format!("{hidden} hidden"),
    };
    let mut rows = vec![
        opener(
            look,
            main,
            Sub::State,
            "State",
            filter.status.words().to_owned(),
        ),
        opener(
            look,
            main,
            Sub::Involvement,
            "Involvement",
            filter.who.words().to_owned(),
        ),
    ];
    if !main.view.shell.projects.is_empty() || !filter.hidden.is_empty() {
        rows.push(opener(look, main, Sub::Projects, "Projects", projects));
    }
    rows.push(el().key("filter-rule").h(1.0).w_full().fill(look.line));
    rows.push(opener(look, main, Sub::Labels, "Labels", labels));
    let assignee = filter.assignee.clone();
    rows.push(opener(
        look,
        main,
        Sub::Assignee,
        "Assignee",
        assignee.unwrap_or_else(|| "Anyone".to_owned()),
    ));
    let mut shown: Vec<El> = LISTS
        .under(look, main, "issue-filters", "Filters", rows)
        .into();
    if let Some(sub) = main.issues.sub() {
        let (label, rows) = sublist(look, main, sub);
        let of = (sub_key(sub), label);
        shown.push(LISTS.beside(look, main, "issue-submenu", of, rows));
    }
    shown
}

fn sublist(look: &Look, main: &Main, sub: Sub) -> (&'static str, Vec<El>) {
    let filter = main.issues.filter();
    match sub {
        Sub::State => {
            let rows = Status::EVERY.into_iter().map(|status| {
                let on = filter.status == status;
                let key = format!("state:{}", status.words());
                entry(look, key, status.words(), Some(on)).on_press(move |app: &mut App| {
                    act(app, |main| main.set_issue_status(status));
                })
            });
            ("State", rows.collect())
        }
        Sub::Involvement => {
            let rows = Who::EVERY.into_iter().map(|who| {
                let on = filter.who == who;
                let key = format!("who:{}", who.words());
                entry(look, key, who.words(), Some(on)).on_press(move |app: &mut App| {
                    act(app, |main| main.set_issue_involvement(who));
                })
            });
            ("Involvement", rows.collect())
        }
        Sub::Projects => ("Projects", project_rows(look, main)),
        Sub::Labels => ("Labels", label_rows(look, main)),
        Sub::Assignee => ("Assignee", assignee_rows(look, main)),
    }
}

/// How many projects a list has before it gets a search field.
const MANY_PROJECTS: usize = 8;

fn project_rows(look: &Look, main: &Main) -> Vec<El> {
    let projects = &main.view.shell.projects;
    let hidden = &main.issues.filter().hidden;
    let searched = projects.len() > MANY_PROJECTS;
    let needle = if searched {
        main.issues.pick_search.text.trim().to_lowercase()
    } else {
        String::new()
    };
    let mut rows = Vec::new();
    if searched {
        rows.push(pick_search(
            look,
            main,
            "Search projects",
            Some("project-all".to_owned()),
        ));
    }
    let all = hidden.is_empty();
    rows.push(
        entry(look, "project-all".to_owned(), "Show all", Some(all))
            .on_press(move |app: &mut App| act(app, |main| main.show_issue_projects(all))),
    );
    rows.push(el().key("project-rule").h(1.0).w_full().fill(look.line));
    let shown: Vec<_> = { projects.iter() }
        .filter(|project| project.title.to_lowercase().contains(&needle))
        .collect();
    if shown.is_empty() {
        rows.push(head(look, "No matching projects."));
    }
    rows.extend(shown.into_iter().map(|project| {
        let on = !hidden.contains(&project.id);
        let id = project.id.clone();
        project_entry(look, main, format!("project:{id}"), project, on)
            .on_press(move |app: &mut App| act(app, |main| main.toggle_issue_project(&id)))
    }));
    rows
}

/// `first`: the key of the line below it.
fn pick_search(look: &Look, main: &Main, words: &str, first: Option<String>) -> El {
    let input = TextInput::new(&main.issues.pick_search)
        .label(words)
        .placeholder(words)
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(pick_field)
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            if event.key != Key::Escape {
                return pane_view::down_to(app, event, tx, first.as_deref());
            }
            act(app, Main::close_issue_menu);
            true
        })
        .on_input_selection(|app: &mut App, tx: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut()
                && let Some(due) = main.issue_pick_typed(now)
            {
                tx.wake_at_unix_key(PICKING, due);
            }
        })
        .build(&look.kit)
        .key(PICK)
        .radius(7.0);
    opened_in_pane(input, PICK)
}

/// The dot of a label's colour.
pub(crate) fn dot(look: &Look, color: Option<&str>) -> El {
    let color = color.and_then(|color| rune::hex(&format!("#{}", color.trim_start_matches('#'))));
    el().size(8.0, 8.0)
        .radius(4.0)
        .fill(color.unwrap_or(look.muted))
}

/// A line of a list of labels or people: a sign, a name with more words, and a tick.
pub(crate) fn choice(
    look: &Look,
    key: String,
    sign: El,
    name: &str,
    more: Option<&str>,
    on: bool,
) -> El {
    let words = more.map_or_else(|| name.to_owned(), |more| format!("{name} {more}"));
    row()
        .key(key)
        .role("menuitemcheckbox")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(words)
        .checked(on)
        .min_h(28.0)
        .px(8.0)
        .py(3.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(sign)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(name.to_owned())
                        .font(SMALL)
                        .color(look.text)
                        .truncate(),
                )
                .children(more.map(|more| {
                    text(more.to_owned())
                        .font(TINY)
                        .color(look.muted)
                        .truncate()
                })),
        )
        .child(
            el().w(14.0)
                .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text))),
        )
}

fn label_rows(look: &Look, main: &Main) -> Vec<El> {
    let choices = main.issues.choices(&main.issue_pick_scopes());
    let picked = &main.issues.filter().labels;
    let query = main.issues.pick_search.text.to_string();
    let visible = issues::label_choices(&choices.all.labels, picked, &query);
    let mut rows = vec![pick_search(
        look,
        main,
        "Search labels",
        visible.first().map(|label| format!("label:{}", label.name)),
    )];
    if choices.loading {
        rows.push(head(look, "Loading…"));
    } else if visible.is_empty() {
        rows.push(match &choices.error {
            None => head(look, "No labels found"),
            Some(why) => head(look, &not_given("labels", why)),
        });
    }
    rows.extend(visible.iter().map(|label| {
        let on = picked.contains(&label.name);
        let name = label.name.clone();
        let sign = dot(look, label.color.as_deref());
        choice(look, format!("label:{name}"), sign, &label.name, None, on)
            .on_press(move |app: &mut App| act(app, |main| main.toggle_issue_label(&name)))
    }));
    if choices.all.truncated {
        rows.push(head(look, "More labels exist than are listed here."));
    }
    rows
}

fn assignee_rows(look: &Look, main: &Main) -> Vec<El> {
    let choices = main.issues.choices(&main.issue_pick_scopes());
    let picked = main.issues.filter().assignee.as_deref();
    let query = main.issues.pick_search.text.to_string();
    let visible = issues::person_choices(&choices.all.assignees, picked, &query, &choices.searched);
    let mut rows = vec![pick_search(
        look,
        main,
        "Search people",
        Some("person:".to_owned()),
    )];
    rows.push(
        entry(look, "person:".to_owned(), "Anyone", Some(picked.is_none()))
            .on_press(|app: &mut App| act(app, |main| main.set_issue_assignee(None))),
    );
    rows.extend(visible.iter().map(|person| {
        let on = picked == Some(person.login.as_str());
        let login = person.login.clone();
        let sign = avatar(
            look,
            &Actor {
                login: person.login.clone(),
                name: None,
            },
        );
        let key = format!("person:{login}");
        choice(look, key, sign, &person.login, person.name.as_deref(), on).on_press(
            move |app: &mut App| {
                let login = login.clone();
                act(app, |main| main.set_issue_assignee(Some(login)));
            },
        )
    }));
    if choices.loading || choices.searching {
        rows.push(head(look, "Loading…"));
    } else if visible.is_empty()
        && let Some(why) = &choices.error
    {
        rows.push(head(look, &not_given("people", why)));
    }
    if choices.all.truncated {
        rows.push(head(look, "More people exist than are listed here."));
    }
    rows
}

/// In the place of what the tracker did not give. It is asked for again as the list is opened.
fn not_given(what: &str, why: &str) -> String {
    let why = readable_error::line(&unloaded::host_words(why, "The tracker"));
    format!("Couldn't load the {what}: {why}")
}

/// The button that opens the picker of an issue's labels or assignees; with words where there is
/// none yet.
fn change(look: &Look, main: &Main, id: &str, part: Part, empty: bool) -> El {
    let key = picker_button(part);
    let (sign, label, words) = match part {
        Part::Labels => (&icons::TAG, "Change labels", "Add labels"),
        Part::Assignees => (&icons::USER_PLUS, "Change assignees", "Add assignees"),
    };
    let element = if empty {
        row()
            .key(key)
            .role("button")
            .focusable(true)
            .label(words)
            .h(22.0)
            .px(4.0)
            .gap(5.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .child(icon(sign, 13.0).color(look.muted))
            .child(text(words).font(TINY_MEDIUM).color(look.muted))
    } else {
        tool(look, key, sign, label).size(22.0, 22.0)
    };
    let id = id.to_owned();
    let element = element
        .expanded(main.issues.menu() == Some(Dropdown::Picker(part)))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            focus_after(app, tx, PICK, |main| main.toggle_issue_picker(&id, part));
        });
    pane_view::opens(main, key, element)
}

/// The key of that button.
const fn picker_button(part: Part) -> &'static str {
    match part {
        Part::Labels => "issue-labels",
        Part::Assignees => "issue-assignees",
    }
}

/// The list of an issue's picker: what is ticked is written when it closes.
fn issue_picker(look: &Look, main: &Main, opened: &Opened, part: Part) -> [El; 2] {
    let choices = main.issues.choices(&main.issue_pick_scopes());
    let query = main.issues.pick_search.text.to_string();
    let held = opened.held(part);
    let picks = opened.picks(part);
    let (label, search) = match part {
        Part::Labels => ("Change labels", "Search labels"),
        Part::Assignees => ("Change assignees", "Search people"),
    };
    let mut rows = Vec::new();
    let none = query.trim().is_empty();
    let (empty, truncated) = match part {
        Part::Labels => {
            let found = issues::matching_labels(&choices.all.labels, &query);
            let first = found.first().map(|one| format!("label:{}", one.name));
            rows.push(pick_search(look, main, search, first));
            rows.extend(found.iter().map(|candidate| {
                let on = picks.selected(&candidate.name, &candidate.name, &held);
                let name = candidate.name.clone();
                let sign = dot(look, candidate.color.as_deref());
                let more = candidate.description.as_deref().filter(|d| !d.is_empty());
                choice(
                    look,
                    format!("label:{name}"),
                    sign,
                    &candidate.name,
                    more,
                    on,
                )
                .on_press(move |app: &mut App| {
                    act(app, |main| main.pick_issue_choice(&name, &name));
                })
            }));
            let words = match &choices.error {
                Some(why) => not_given("labels", why),
                None if none => "This tracker has no labels.".to_owned(),
                None => "No label matches that.".to_owned(),
            };
            (
                found.is_empty().then_some(words),
                "More labels exist than are listed here.",
            )
        }
        Part::Assignees => {
            let found = issues::assignable(&choices.all.assignees, &query, &choices.searched);
            let first = found.first().map(|one| format!("person:{}", one.login));
            rows.push(pick_search(look, main, search, first));
            rows.extend(found.iter().map(|person| {
                let on = picks.selected(&person.id, &person.login, &held);
                let (write, login) = (person.id.clone(), person.login.clone());
                let actor = Actor {
                    login: person.login.clone(),
                    name: None,
                };
                let key = format!("person:{}", person.login);
                let sign = avatar(look, &actor);
                choice(look, key, sign, &person.login, person.name.as_deref(), on).on_press(
                    move |app: &mut App| {
                        act(app, |main| main.pick_issue_choice(&write, &login));
                    },
                )
            }));
            let words = match &choices.error {
                Some(why) => not_given("people", why),
                None if none => "Nobody can be assigned here.".to_owned(),
                None => "Nobody matches that.".to_owned(),
            };
            (
                found.is_empty().then_some(words),
                "More people exist than are listed here.",
            )
        }
    };
    if choices.loading || (choices.searching && empty.is_some()) {
        rows.push(head(look, "Loading…"));
    } else if let Some(words) = empty {
        rows.push(head(look, &words));
    }
    if choices.all.truncated {
        rows.push(head(look, truncated));
    }
    // Under the whole line of facts: under its button the panel would cut the list. A press beside
    // it gives the keyboard back to the button all the same.
    let [scrim, _] = LISTS.under(look, main, picker_button(part), label, Vec::new());
    let shown = LISTS.list(look, LISTS.key, label, rows);
    [
        scrim,
        shown.anchored(
            pane_view::way_back(main, FACTS),
            Side::Bottom,
            rune::Align::Start,
            4.0,
        ),
    ]
}

fn trackers(look: &Look, main: &Main) -> [El; 2] {
    let chosen = main.issues.filter().host.as_deref();
    let all = std::iter::once((None, "All".to_owned()));
    let each = hosts(main)
        .into_iter()
        .map(|(host, words)| (Some(host), words));
    let rows = all.chain(each).map(|(host, words)| {
        let on = chosen == host.as_deref();
        let key = format!("host:{}", host.as_deref().unwrap_or_default());
        entry(look, key, &words, Some(on)).on_press(move |app: &mut App| {
            let host = host.clone();
            act(app, |main| main.set_issue_tracker(host));
        })
    });
    LISTS.under(
        look,
        main,
        "issue-tracker",
        "Filter by tracker",
        rows.collect(),
    )
}

/// What stands where there are no rows, or no issue.
fn notice(
    look: &Look,
    sign: &'static Icon,
    title: &str,
    words: Option<&str>,
    action: Option<El>,
) -> El {
    let notice = Empty::notice(sign, title).actions("issue-notice-actions", action);
    let notice = match words {
        Some(words) => notice.words(words),
        None => notice,
    };
    notice.build(look.paint()).key("issue-notice")
}

fn secondary(look: &Look, key: &str, words: &str, press: impl Fn(&mut Main) + 'static) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, &press))
        .key(key.to_owned())
}

/// What is thought of their heights until they are laid out: a line about a tracker, that there is
/// nothing, and "Load more".
const NOTE: f32 = 32.0;
const EMPTY: f32 = 240.0;
const MORE: f32 = 52.0;

/// `across`: how wide the rows are.
fn listed(app: &App, main: &Main, dark: bool, across: f32) -> Vec<El> {
    let look = app.look(dark);
    let state = &main.issues;
    let filter = state.filter();
    let retry = || {
        let reads = state.loading();
        let button = Button::new("Retry")
            .variant(Variant::Secondary)
            .loading(reads)
            .build(look.paint())
            .key("issue-retry");
        if reads {
            button
        } else {
            button.on_press(|app: &mut App| act(app, |main| main.load_issues(true)))
        }
    };
    let Some(listing) = state.listing() else {
        return vec![match state.error() {
            Some(error) if !state.loading() => notice(
                look,
                &icons::WARNING,
                "Could not load issues",
                Some(error),
                Some(retry()),
            ),
            _ => crate::pull_list_rest_view::loading(look, "issues-loading", "Loading issues…", 7),
        }];
    };
    let mut rows = Vec::new();
    if let Some(error) = state.error() {
        rows.push(
            row()
                .key("issue-stale")
                .role("alert")
                .mb(8.0)
                .px(12.0)
                .py(8.0)
                .gap(12.0)
                .items_center()
                .radius(8.0)
                .border(1.0, look.waiting.alpha(0.4))
                .child(
                    text(format!("{error} Showing the issues that loaded."))
                        .font(TINY)
                        .color(look.text)
                        .wrap()
                        .grow(1.0),
                )
                .child(retry()),
        );
    }
    let groups = issues::groups(listing, filter);
    if groups.is_empty() {
        let shown = &main.view.shell.projects;
        rows.push(
            if !shown.is_empty() && shown.iter().all(|p| filter.hidden.contains(&p.id)) {
                let show = secondary(look, "issue-show-all", "Show all projects", |main| {
                    main.show_issue_projects(false);
                });
                notice(
                    look,
                    &icons::CIRCLE_DOT,
                    "Every project is hidden",
                    None,
                    Some(show),
                )
            } else {
                notice(
                    look,
                    &icons::CIRCLE_DOT,
                    "No trackers to read",
                    Some("Add a project whose remote is on a supported tracker."),
                    None,
                )
            },
        );
        return rows;
    }
    let several = groups.len() > 1;
    let mut pieces = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        let (tracker, first) = (group.tracker.clone(), index == 0);
        pieces.push(Piece::heading(
            group_key(&tracker),
            first,
            move |_, _, look| group_head(look, &tracker, first),
        ));
        let note = |key: String, words: String, failed: bool| {
            Piece::new(key, NOTE, move |_, _, look| {
                let color = if failed { look.failed } else { look.muted };
                col()
                    .pl(36.0)
                    .pr(12.0)
                    .py(6.0)
                    .child(text(words.clone()).font(SMALL).color(color).wrap())
            })
        };
        let host = &group.tracker.host;
        if let Some(problem) = group.tracker.problem() {
            pieces.push(note(
                format!("unconfigured:{host}"),
                problem.to_owned(),
                false,
            ));
        }
        for error in &group.errors {
            let words = format!("{}: {}", error.project_title, error.message);
            let key = format!("project-error:{}", error.project_id);
            pieces.push(note(key, words, true));
        }
        if group.tracker.configured && group.rows.is_empty() && group.errors.is_empty() {
            pieces.push(Piece::new(
                format!("empty:{host}"),
                EMPTY,
                |_, main, look| col().w_full().child(empty(look, main.issues.filter())),
            ));
        }
        let scopes = group
            .rows
            .windows(2)
            .any(|pair| pair[0].scope != pair[1].scope);
        for (at, one) in group.rows.iter().enumerate() {
            let key = row_key(one);
            if at > 0 {
                pieces.push(Piece::between(&key, true));
            }
            // By its place in the answer, which is the one that is drawn: another answer makes the
            // column anew.
            let place = list_page_view::place_in(&listing.entries, one);
            let says = (scopes, several);
            pieces.push(Piece::row(
                &key,
                list_row_view::LOW,
                move |app, main, look| {
                    let listing = main.issues.listing();
                    let one = listing.zip(place).and_then(|(all, at)| all.entries.get(at));
                    let Some(one) = one else { return el() };
                    let id = state::id(&Reference::of(one));
                    let selected = main.issues.selected() == Some(id.as_str());
                    line(look, one, selected, says, across, app.now)
                },
            ));
        }
        if group.more {
            let host = host.clone();
            pieces.push(Piece::new(
                format!("issue-more-row:{host}"),
                MORE,
                move |_, main, look| more(look, main, &host),
            ));
        }
    }
    rows.push(list_page_view::column(main, &NAMES, dark, pieces));
    rows
}

fn empty(look: &Look, filter: &issues::Filter) -> El {
    if !filter.query.is_empty() {
        let clear = secondary(look, "issue-clear-search", "Clear search", |main| {
            main.clear_issue_search();
        });
        return notice(
            look,
            &icons::SEARCH,
            "Nothing matches that.",
            None,
            Some(clear),
        );
    }
    let narrowed = filter.status != Status::Open
        || filter.who != Who::Everyone
        || !filter.hidden.is_empty()
        || !filter.labels.is_empty()
        || filter.assignee.is_some()
        || filter.host.is_some();
    let clear = narrowed.then(|| {
        secondary(look, "issue-clear-filters", "Clear filters", |main| {
            main.clear_issue_filters();
        })
    });
    notice(
        look,
        &icons::CIRCLE_DOT,
        "No issues under these filters.",
        None,
        clear,
    )
}

fn group_key(tracker: &Tracker) -> String {
    format!("group:{} {}", tracker.tracker, tracker.host)
}

fn row_key(one: &Entry) -> String {
    format!("issue:{}", state::id(&Reference::of(one)))
}

fn group_head(look: &Look, tracker: &Tracker, first: bool) -> El {
    let name = issues::provider_name(&tracker.tracker);
    let projects = match tracker.project_count {
        1 => "1 project".to_owned(),
        count => format!("{count} projects"),
    };
    let host = (name.to_lowercase() != tracker.host).then(|| tracker.host.clone());
    let about = host.into_iter().chain([projects]);
    list_page_view::heading(look, &icons::PLUG, name, about, first).key(group_key(tracker))
}

fn line(
    look: &Look,
    one: &Entry,
    selected: bool,
    (scope, tracker): (bool, bool),
    across: f32,
    now: i64,
) -> El {
    let comments = (one.comment_count > 0).then(|| {
        row()
            .gap(3.0)
            .items_center()
            .label(format!("{} comments", one.comment_count))
            .child(icon(&icons::COMMENT, 12.0).color(look.muted))
            .child(list_row_view::quiet(look, one.comment_count.to_string()))
    });
    let assignees = (!one.assignees.is_empty()).then(|| {
        let shown = one.assignees.iter().take(3);
        row().gap(2.0).children(shown.map(|one| avatar(look, one)))
    });
    let labels = one.labels.iter();
    let lines = list_row_view::lines(
        look,
        list_row_view::Lines {
            title: &one.title,
            number: list_row_view::quiet(look, one.display_key.clone()),
            marks: assignees.into_iter().chain(comments).collect(),
            author: one.author.as_ref().map(|author| author.login.as_str()),
            place: scope.then_some(one.scope.as_str()),
            before: tracker
                .then(|| list_row_view::quiet(look, issues::provider_name(&one.tracker)))
                .map(|name| name.truncate().min_w(0.0).shrink_by(1.0)),
            labels: labels
                .map(|label| (label.name.as_str(), label.color.as_deref()))
                .collect(),
            key: state::id(&Reference::of(one)),
            across,
            beside: 0.0,
            state: None,
            time: list_row_view::quiet(look, issues::ago(&one.updated_at, now)),
            folds: false,
        },
    );
    let entry = one.clone();
    let element = list_row_view::frame(list_row_view::LOW, glyph(look, &one.state), lines)
        .key(row_key(one))
        .role("link")
        .label(format!("Issue {}: {}", one.display_key, one.title))
        .a11y_selected(selected)
        .on_press(move |app: &mut App| act(app, |main| main.select_issue(&entry)));
    if selected {
        element.fill(look.hover)
    } else {
        element.hover_fill(look.hover)
    }
}

fn more(look: &Look, main: &Main, host: &str) -> El {
    let reading = main.issues.continuing();
    let failed = main.issues.more_failed(host);
    let words = if reading == Some(host) {
        "Loading…"
    } else if failed.is_some() {
        "Retry"
    } else {
        "Load more"
    };
    let host = host.to_owned();
    let key = format!("issue-more:{host}");
    // The rows before it come and go.
    let place = format!("issue-more-row:{host}");
    let button = Button::new(words)
        .variant(Variant::Secondary)
        .unavailable(reading.is_some())
        .busy(reading == Some(host.as_str()))
        .build(look.paint())
        .key(key);
    // It keeps the keyboard while it reads.
    let button = if reading.is_some() {
        button
    } else {
        button.on_press(move |app: &mut App| act(app, |main| main.more_issues(&host)))
    };
    col()
        .key(place)
        .py(12.0)
        .gap(8.0)
        .items_center()
        .children(failed.map(|error| text(error.to_owned()).font(TINY).color(look.failed).wrap()))
        .child(button)
}

fn linked(look: &Look, main: &Main, opened: &Opened) -> [El; 2] {
    let threads = opened.threads.iter().flatten().map(|thread| {
        let id = thread.id.clone();
        entry(look, format!("linked:{id}"), &thread.title, None).on_press(move |app: &mut App| {
            act(app, |main| {
                main.close_issue_menu();
                main.open_thread(&id);
            });
        })
    });
    LISTS.under(
        look,
        main,
        "issue-linked",
        "Linked threads",
        threads.collect(),
    )
}

/// The states the issue can go to: one press moves it there.
fn moves(look: &Look, main: &Main, id: &str, detail: &Detail) -> [El; 2] {
    let rows = detail.moves().into_iter().map(|next| {
        let (of, name) = (id.to_owned(), next.name.clone());
        let (sign, color) = state_sign(look, next);
        let sign = icon(sign, 14.0).color(color);
        led_entry(look, format!("move:{name}"), &next.name, None, Some(sign))
            .on_press(move |app: &mut App| act(app, |main| main.move_issue(&of, &name)))
    });
    LISTS.under(look, main, "issue-state", "Issue state", rows.collect())
}

fn actions(look: &Look, main: &Main, id: &str, opened: &Opened) -> [El; 2] {
    let of = id.to_owned();
    let signed = |key: String, words: &str, sign: &'static Icon, color: Color| {
        let sign = icon(sign, 14.0).color(color);
        led_entry(look, key, words, None, Some(sign))
    };
    let rule = |key: &str| {
        el().key(key.to_owned())
            .h(1.0)
            .mx(4.0)
            .my(4.0)
            .fill(look.line)
    };
    let refresh = signed(
        "issue-reload".to_owned(),
        "Refresh",
        &icons::RESET,
        look.muted,
    );
    let mut rows = vec![refresh.on_press(move |app: &mut App| {
        act(app, |main| {
            main.close_issue_menu();
            main.load_issue(&of, true);
        });
    })];
    if let Some(detail) = &opened.detail {
        rows.push(rule("issue-rule-host"));
        let entry_words = format!(
            "Open {} on {}",
            detail.entry.display_key,
            issues::provider_name(&detail.entry.tracker)
        );
        let url = detail.entry.url.clone();
        rows.push(
            signed(
                "issue-open-host".to_owned(),
                &entry_words,
                &icons::EXTERNAL,
                look.muted,
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let refused = tx.open_url(&url).is_err();
                act(app, |main| {
                    main.close_issue_menu();
                    if refused {
                        main.notify(Notice::error("Unable to open link").text(url.to_string()));
                    }
                });
            }),
        );
    }
    LISTS.under(look, main, "issue-actions", "Actions", rows)
}

/// One issue: beside the list, or beside a thread (`beside`).
pub fn issue(app: &App, main: &Main, dark: bool, id: &str, beside: bool) -> El {
    let look = app.look(dark);
    let Some(opened) = main.issues.opened(id) else {
        return el();
    };
    main.sees_issue(&opened.reference, true);
    let Some(detail) = &opened.detail else {
        return unread(look, id, opened);
    };
    // Every pane that shows an issue reads this, and it was opened in the one worked in.
    let menu = main.issues.menu().filter(|_| main.is_front());
    let mut column = col()
        .key("issue-detail")
        .role("article")
        .label(format!("Issue {}", detail.entry.display_key))
        .grow(1.0)
        .min_h(0.0)
        .child(header(app, look, main, id, opened, detail, beside))
        // Outside what scrolls, so a refusal is seen from wherever the text is read.
        .children(problems(look, opened))
        .child(
            col()
                .key("issue-body")
                .grow(1.0)
                .min_h(0.0)
                .px(16.0)
                .pb(16.0)
                .gap(14.0)
                .scroll(scrolls())
                // By key: a linked pull request appears above the activity.
                .child(description(look, main, id, opened, detail).key("issue-description"))
                .children(pulls(look, main, opened, detail).map(|pulls| pulls.key("issue-pulls")))
                .child(activity(look, main, id, opened, detail, app.now).key("issue-activity")),
        )
        .children(
            detail
                .capabilities
                .comment
                .then(|| composer(look, main, id, opened, detail)),
        );
    match menu {
        // The right to change it can go while the list is open.
        Some(Dropdown::State) if !detail.moves().is_empty() => {
            column = column.children(moves(look, main, id, detail))
        }
        Some(Dropdown::Actions) => column = column.children(actions(look, main, id, opened)),
        Some(Dropdown::Linked) => column = column.children(linked(look, main, opened)),
        Some(Dropdown::Picker(part)) if main.picking_issue() == Some(id) => {
            column = column.children(issue_picker(look, main, opened, part));
        }
        _ => {}
    }
    column
}

/// Before the issue is here, or when it could not be read.
fn unread(look: &Look, id: &str, opened: &Opened) -> El {
    let seed = opened.seed.as_ref().map(|seed| {
        col()
            .px(16.0)
            .pt(16.0)
            .gap(6.0)
            .child(
                text(seed.display_key.clone())
                    .font(SMALL_MEDIUM)
                    .color(look.muted),
            )
            .child(
                text(seed.title.clone())
                    .font(TITLE)
                    .color(look.title)
                    .wrap(),
            )
    });
    let rest = match &opened.error {
        Some(error) if !opened.loading => {
            let of = id.to_owned();
            let retry = secondary(look, "issue-reread", "Retry", move |main| {
                main.load_issue(&of, true);
            });
            let url = opened.url.clone();
            let open = (!url.is_empty()).then(|| {
                let words = format!(
                    "Open on {}",
                    issues::provider_name(&opened.reference.tracker)
                );
                Button::new(words)
                    .variant(Variant::Ghost)
                    .build(look.paint())
                    .on_press(move |_: &mut App, tx: &mut Tx| {
                        // A refusal has nowhere to be said before the issue is here.
                        let _ = tx.open_url(&url);
                    })
                    .key("issue-open-host")
            });
            let buttons = row().gap(8.0).child(retry).children(open);
            notice(
                look,
                &icons::WARNING,
                "Could not load this issue",
                Some(error),
                Some(buttons),
            )
        }
        _ => Empty::plain("Loading…")
            .build(look.paint())
            .key("issue-notice"),
    };
    col()
        .key("issue-unread")
        .grow(1.0)
        .min_h(0.0)
        // In a low panel the buttons of a long refusal stand under its end.
        .scroll(scrolls())
        .children(seed)
        .child(rest)
}

fn header(
    app: &App,
    look: &Look,
    main: &Main,
    id: &str,
    opened: &Opened,
    detail: &Detail,
    beside: bool,
) -> El {
    let now = app.now;
    let entry = &detail.entry;
    let (sign, color) = state_sign(look, &entry.state);
    let url = entry.url.clone();
    let crumbs = row()
        .gap(6.0)
        .items_center()
        .min_w(0.0)
        .child(
            text(entry.scope.clone())
                .font(SMALL_MEDIUM)
                .color(look.muted)
                .truncate(),
        )
        .child(
            row()
                .key("issue-host")
                .role("link")
                .focusable(true)
                .label(format!(
                    "Open {} on {}",
                    entry.display_key,
                    issues::provider_name(&entry.tracker)
                ))
                .gap(4.0)
                .items_center()
                .radius(5.0)
                .hover_fill(look.hover)
                .on_press(move |_: &mut App, tx: &mut Tx| {
                    // The menu "Actions" says it when this cannot be done.
                    let _ = tx.open_url(&url);
                })
                .child(
                    text(entry.display_key.clone())
                        .font(SMALL_MEDIUM)
                        .color(color),
                )
                .child(icon(&icons::EXTERNAL, 12.0).color(color)),
        );
    // One press on the state offers the ones it can go to.
    let badge = row()
        .key("issue-state")
        .h(26.0)
        .px(8.0)
        .gap(5.0)
        .radius(7.0)
        .items_center()
        .child(icon(sign, 13.0).color(color))
        .child(
            text(entry.state.name.clone())
                .font(TINY_MEDIUM)
                .color(look.text),
        );
    let named = format!("Issue state, {}", entry.state.name);
    let badge = if detail.moves().is_empty() {
        badge.role("img").label(named)
    } else {
        let button = badge
            .role("button")
            .focusable(true)
            .label(named)
            .border(1.0, look.line)
            .hover_fill(look.hover)
            // Off, and it keeps the keyboard: else the next key presses what comes after it.
            .aria_disabled(opened.moving)
            .child(chevron(look));
        dropper(main, "issue-state", button, Dropdown::State)
    };
    let count = opened.threads.as_ref().map_or(0, Vec::len);
    let threads = (count > 0).then(|| {
        let words = if count == 1 {
            "Linked from 1 thread".to_owned()
        } else {
            format!("Linked from {count} threads")
        };
        let element = row()
            .key("issue-linked")
            .role("button")
            .focusable(true)
            .label(words)
            .h(28.0)
            .px(8.0)
            .gap(5.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .child(icon(&icons::COMMENT, 14.0).color(look.muted))
            .child(text(count.to_string()).font(TINY_MEDIUM).color(look.muted));
        dropper(main, "issue-linked", element, Dropdown::Linked)
    });
    let link = issue_links_view::link_button(look, main, id, opened, beside);
    let more = tool(look, "issue-actions", &icons::DOTS, "Actions");
    let dates = row()
        .gap(8.0)
        .items_center()
        .child(person(look, entry.author.as_ref()))
        .child(
            text(format!("opened {}", issues::ago(&entry.created_at, now)))
                .font(TINY)
                .color(look.muted),
        )
        .children(entry.closed_at.as_ref().map(|closed| {
            text(format!("closed {}", issues::ago(closed, now)))
                .font(TINY)
                .color(look.muted)
        }))
        .children((!detail.writable).then(|| text("Read-only").font(TINY).color(look.muted)));
    col()
        .key("issue-head")
        .px(16.0)
        .pt(10.0)
        .pb(10.0)
        .gap(6.0)
        .child(
            row()
                .gap(4.0)
                .items_center()
                .child(crumbs.grow(1.0))
                .child(badge)
                .children(threads)
                .children(link)
                .child(dropper(main, "issue-actions", more, Dropdown::Actions)),
        )
        .child(heading(look, id, opened, detail, &entry.title))
        .child(
            col()
                .child(dates)
                .child(crate::workflows_view::about::section(
                    app,
                    main,
                    look,
                    talia_native_client::workflows::about::issue(
                        &opened.reference,
                        &entry.url,
                        &entry.host,
                    ),
                    (8.0, 0.0),
                )),
        )
}

fn problems(look: &Look, opened: &Opened) -> Option<El> {
    let alerts = alerts(look, opened);
    (!alerts.is_empty()).then(|| {
        col()
            .key("issue-problems")
            .px(16.0)
            .pb(8.0)
            .gap(8.0)
            .children(alerts)
    })
}

/// What could not be done and has nowhere else to be said on this page: elsewhere it stands in
/// the message field.
pub(crate) fn page_notice(look: &Look, main: &Main) -> Option<El> {
    let words = main.notice.clone()?;
    let close = tool(look, "issues-notice-close", &icons::CLOSE, "Dismiss")
        .on_press(|app: &mut App| act(app, |main| main.notice = None));
    Some(
        row()
            .key("issues-notice")
            .role("alert")
            .label(words.clone())
            .w_full()
            .max_w(LIST)
            .px(20.0)
            .pb(8.0)
            .gap(8.0)
            .items_center()
            .child(
                text(words)
                    .font(TINY)
                    .color(look.failed)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .child(close),
    )
}

fn alerts(look: &Look, opened: &Opened) -> Vec<El> {
    let stale = opened
        .error
        .as_ref()
        .filter(|_| !opened.loading)
        .map(|error| format!("Could not refresh this issue. {error}"));
    { stale.into_iter() }
        .chain(opened.problem.clone())
        .enumerate()
        .map(|(index, words)| {
            col()
                .key(format!("issue-alert:{index}"))
                .role("alert")
                .px(10.0)
                .py(8.0)
                .radius(8.0)
                .border(1.0, look.failed.alpha(0.4))
                .child(text(words).font(TINY).color(look.failed).wrap())
        })
        .collect()
}

fn markdown(look: &Look, key: String, words: &str) -> El {
    let words = &*talia_native_client::pull_html::readable(words);
    look.typeset(tables::markdown(words, false), words)
        .key(key)
        .style(look.markdown.clone())
        .selectable(true)
        .on_link_tx(|app: &mut App, url: &str, tx: &mut Tx| {
            let web = url.starts_with("http://") || url.starts_with("https://");
            if !web || !crate::links_view::open_web(app, url, tx) {
                act(app, |main| {
                    main.notify(Notice::error("Unable to open link").text(url.to_string()));
                });
            }
        })
        .on_link_hover(crate::links_view::hover)
        .on_link_secondary(crate::links_view::secondary)
        .wrap_code(true)
        .build(&look.kit)
}

fn section(look: &Look, words: &str, count: Option<u64>) -> El {
    row()
        .h(24.0)
        .gap(8.0)
        .items_center()
        .role("heading")
        .label(words.to_owned())
        .child(text(words.to_owned()).font(TITLE).color(look.title))
        .children(count.map(|count| text(count.to_string()).font(SMALL).color(look.muted)))
}

fn description(look: &Look, main: &Main, id: &str, opened: &Opened, detail: &Detail) -> El {
    let body = if detail.body.trim().is_empty() {
        "_No description provided._"
    } else {
        &detail.body
    };
    let entry = &detail.entry;
    let may = |capability, permission| detail.blocked().is_none() && capability && permission;
    let can = can_react(detail);
    let body_reactions = { detail.reactions.as_deref() }.map(|read| opened.reactions("", read));
    let none_yet = body_reactions.as_ref().is_some_and(Vec::is_empty);
    let heading_add =
        (none_yet && can).then(|| react_button(look, &issue_reactions(main, id), "", &[]));
    let under_body = body_reactions
        .filter(|shown| !shown.is_empty())
        .map(|shown| reaction_bar(look, &issue_reactions(main, id), "", &shown, can));
    let fact = |words: &str| {
        row()
            .key(words.to_owned())
            .gap(6.0)
            .items_center()
            .flex_wrap()
            .child(text(words.to_owned()).font(TINY).color(look.muted))
    };
    let labels = (!entry.labels.is_empty() || detail.capabilities.labels).then(|| {
        let empty = entry.labels.is_empty();
        let control = may(detail.capabilities.labels, detail.viewer_permissions.labels)
            .then(|| change(look, main, id, Part::Labels, empty));
        let none =
            (empty && control.is_none()).then(|| text("No labels").font(TINY).color(look.muted));
        fact("Labels")
            .children(entry.labels.iter().map(|label| {
                let label = (label.name.as_str(), label.color.as_deref());
                list_row_view::chip(look, label, badge::Size::Default)
            }))
            .children(none)
            .children(control)
    });
    let people = (!entry.assignees.is_empty() || detail.capabilities.assignees).then(|| {
        let empty = entry.assignees.is_empty();
        let control = may(
            detail.capabilities.assignees,
            detail.viewer_permissions.assignees,
        )
        .then(|| change(look, main, id, Part::Assignees, empty));
        let none = (empty && control.is_none())
            .then(|| text("No one assigned").font(TINY).color(look.muted));
        fact("Assignees")
            .children(
                entry
                    .assignees
                    .iter()
                    .map(|actor| person(look, Some(actor))),
            )
            .children(none)
            .children(control)
    });
    col()
        .gap(6.0)
        // With none yet, the button to react waits in the heading.
        .child(section(look, "Description", None).children(heading_add))
        .child(words(look, id, opened, detail, body))
        .children(under_body)
        .child(pane_view::opens(
            main,
            FACTS,
            row()
                .key(FACTS)
                .gap(16.0)
                .flex_wrap()
                .children(labels)
                .children(people),
        ))
}

/// The title, or its editor.
fn heading(look: &Look, id: &str, opened: &Opened, detail: &Detail, title: &str) -> El {
    let Some(editor) = &opened.title else {
        let pencil = detail.may_edit().then(|| {
            let id = id.to_owned();
            tool(look, "issue-edit-title", &icons::PENCIL, "Edit title").on_press(
                move |app: &mut App, tx: &mut Tx| {
                    focus_after(app, tx, TITLE_FIELD, |main| {
                        main.edit_issue_text(&id, Wording::Title)
                    });
                },
            )
        });
        return row()
            .key("issue-title")
            .gap(6.0)
            .child(
                text(title.to_owned())
                    .role("heading")
                    .font(TITLE)
                    .color(look.title)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
            )
            .children(pencil);
    };
    let (of, keyed) = (id.to_owned(), id.to_owned());
    let field = TextInput::new(&editor.field)
        .label("Issue title")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .disabled(editor.saving)
        .on_edit_opt(move |app: &mut App| {
            let editor = app.main_mut()?.issue_editor(&of, Wording::Title)?;
            Some(&mut editor.field)
        })
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let id = &keyed;
            match event.key {
                Key::Enter => act(app, |main| main.save_issue_text(id, Wording::Title)),
                Key::Escape => act(app, |main| main.cancel_issue_text(id, Wording::Title)),
                _ => return false,
            }
            true
        })
        .build(&look.kit)
        .prose()
        .key(TITLE_FIELD);
    let empty = editor.field.text.trim().is_empty();
    col()
        .key("issue-title-editor")
        .gap(6.0)
        .child(field)
        .child(editor_buttons(look, id, Wording::Title, editor, empty))
}

/// The text, or its editor.
fn words(look: &Look, id: &str, opened: &Opened, detail: &Detail, body: &str) -> El {
    let Some(editor) = &opened.body else {
        let pencil = detail.may_edit().then(|| {
            let id = id.to_owned();
            tool(look, "issue-edit-body", &icons::PENCIL, "Edit description").on_press(
                move |app: &mut App, tx: &mut Tx| {
                    focus_after(app, tx, BODY_FIELD, |main| {
                        main.edit_issue_text(&id, Wording::Body)
                    });
                },
            )
        });
        let shown = markdown(look, format!("body:{}", detail.entry.url), body);
        return row()
            .key("issue-text")
            .gap(6.0)
            .items_start()
            .child(col().grow(1.0).min_w(0.0).child(shown))
            .children(pencil);
    };
    let modes = [
        ("body-mode-write", "Write", false),
        ("body-mode-preview", "Preview", true),
    ];
    let mode = Segmented::new("body-mode", "Markdown editor mode")
        .disabled(editor.saving)
        .choices(modes.map(|(key, words, preview)| {
            let of = id.to_owned();
            Choice::new(key, words, editor.preview == preview).on_press(move |app: &mut App| {
                let editor = app
                    .main_mut()
                    .and_then(|main| main.issue_editor(&of, Wording::Body));
                if let Some(editor) = editor {
                    editor.preview = preview;
                }
            })
        }))
        .build(look.paint());
    let written = editor.field.text.to_string();
    let shown = if editor.preview {
        if written.trim().is_empty() {
            text("Nothing to preview.")
                .font(SMALL)
                .color(look.muted)
                .key("body-preview")
        } else {
            col()
                .key("body-preview")
                .child(markdown(look, format!("preview:{id}"), &written))
        }
    } else {
        let (of, keyed) = (id.to_owned(), id.to_owned());
        TextArea::new(&editor.field)
            .label("Description")
            .width(None)
            .auto_grow(6, 20)
            .return_inserts_newline(true)
            .disabled(editor.saving)
            .on_edit_opt(move |app: &mut App| {
                let editor = app.main_mut()?.issue_editor(&of, Wording::Body)?;
                Some(&mut editor.field)
            })
            .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
                let id = &keyed;
                let mods = event.mods;
                let saves = (mods.cmd || mods.ctrl) && !mods.shift && !mods.alt;
                match event.key {
                    Key::Enter if saves => {
                        act(app, |main| main.save_issue_text(id, Wording::Body));
                    }
                    Key::Escape => act(app, |main| main.cancel_issue_text(id, Wording::Body)),
                    _ => return false,
                }
                true
            })
            .build(&look.kit)
            .prose()
            .key(BODY_FIELD)
    };
    col()
        .key("issue-text-editor")
        .gap(8.0)
        .child(row().child(mode))
        .child(shown)
        .child(editor_buttons(look, id, Wording::Body, editor, false))
}

fn editor_buttons(look: &Look, id: &str, what: Wording, editor: &Rewriting, disabled: bool) -> El {
    let prefix = match what {
        Wording::Title => "title",
        Wording::Body => "body",
    };
    let of = id.to_owned();
    let cancel = Button::new("Cancel")
        .variant(Variant::Ghost)
        .size(Size::Compact)
        .disabled(editor.saving)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, |main| main.cancel_issue_text(&of, what)))
        .key(format!("{prefix}-cancel"));
    let of = id.to_owned();
    let words = if editor.saving { "Saving…" } else { "Save" };
    let save = Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
        .disabled(disabled)
        .busy(editor.saving)
        .build(look.paint())
        .on_press(move |app: &mut App| act(app, |main| main.save_issue_text(&of, what)))
        .key(format!("{prefix}-save"));
    row()
        .key(format!("{prefix}-buttons"))
        .gap(8.0)
        .justify_end()
        .child(cancel)
        .child(save)
}

fn can_react(detail: &Detail) -> bool {
    detail.blocked().is_none() && detail.capabilities.reactions
}

/// The key of the button that offers the reactions for `subject` of an issue.
fn react_key(id: &str, subject: &str) -> String {
    if subject.is_empty() {
        format!("react-add:{id}")
    } else {
        format!("react-add:{subject}")
    }
}

fn issue_reactions<'a>(main: &'a Main, id: &'a str) -> Reacting<'a> {
    Reacting {
        main,
        id,
        open: main.issue_reacting(),
        react: |main, id, subject, content, wanted| {
            main.react_to_issue(id, subject, content, wanted);
        },
        toggle: Main::toggle_issue_reactions,
        close: Main::close_issue_menu,
    }
}

/// What a text's reactions do when pressed, on the page that shows them.
pub(crate) struct Reacting<'a> {
    pub(crate) main: &'a Main,
    /// Of what is shown: an issue, say.
    pub(crate) id: &'a str,
    /// The button whose menu is open.
    pub(crate) open: Option<&'a str>,
    /// `(main, id, subject, content, wanted)`.
    pub(crate) react: fn(&mut Main, &str, &str, &'static str, bool),
    pub(crate) toggle: fn(&mut Main, &str),
    pub(crate) close: fn(&mut Main),
}

/// The reactions on a text, each with its count, and the button for another.
pub(crate) fn reaction_bar(
    look: &Look,
    how: &Reacting,
    subject: &str,
    shown: &[Reaction],
    can: bool,
) -> El {
    let chips = shown.iter().map(|reaction| {
        let mine = reaction.viewer_has_reacted;
        let name = reactions::name(&reaction.content);
        let chip = row()
            .key(format!("reaction:{subject}:{}", reaction.content))
            .role("button")
            .label(format!("{name}, {}", reaction.count))
            .help(reactions::tooltip(reaction))
            .checked(mine)
            .h(22.0)
            .px(7.0)
            .gap(5.0)
            .radius(11.0)
            .items_center()
            .border(1.0, if mine { look.muted } else { look.control })
            .child(text(reactions::emoji(&reaction.content)).font(TINY))
            .child(text(reaction.count.to_string()).font(TINY).color(look.text));
        let content = reactions::ORDER
            .into_iter()
            .find(|one| *one == reaction.content);
        match content.filter(|_| can) {
            Some(content) => {
                let (id, subject) = (how.id.to_owned(), subject.to_owned());
                let react = how.react;
                chip.focusable(true)
                    .hover_fill(look.hover)
                    .on_press(move |app: &mut App| {
                        act(app, |main| react(main, &id, &subject, content, !mine));
                    })
            }
            None => chip.disabled(true),
        }
    });
    row()
        .key(format!("reactions:{subject}"))
        .gap(4.0)
        .items_center()
        .flex_wrap()
        .children(chips)
        .children(can.then(|| react_button(look, how, subject, shown)))
}

/// The button "Add a reaction", with the eight under it while they are open.
fn react_button(look: &Look, how: &Reacting, subject: &str, shown: &[Reaction]) -> El {
    let key = react_key(how.id, subject);
    let open = how.open == Some(key.as_str()) && how.main.is_front();
    let (react, toggle, close) = (how.react, how.toggle, how.close);
    let toggled = key.clone();
    let button = tool(look, &key, &icons::SMILE_PLUS, "Add a reaction")
        .size(24.0, 22.0)
        .opens_list(open, "issue-menu", move |app: &mut App| act(app, close))
        .on_press(move |app: &mut App| act(app, |main| toggle(main, &toggled)));
    let menu = open.then(|| {
        let scrim = crate::floats::scrim(
            "issue-scrim",
            pane_view::way_back(how.main, &key),
            move |app: &mut App| act(app, close),
        );
        let choices = reactions::ORDER.into_iter().map(|content| {
            let mine = { shown.iter() }.any(|one| one.content == content && one.viewer_has_reacted);
            let (id, subject) = (how.id.to_owned(), subject.to_owned());
            el().key(format!("react:{content}"))
                .role("menuitemcheckbox")
                .focusable(true)
                .label(reactions::name(content))
                .checked(mine)
                .size(28.0, 28.0)
                .radius(7.0)
                .center()
                .fill(if mine { look.hover } else { Color::TRANSPARENT })
                .hover_fill(look.hover)
                .child(text(reactions::emoji(content)).font(SMALL))
                .on_press(move |app: &mut App| {
                    act(app, |main| react(main, &id, &subject, content, !mine));
                })
        });
        let list = row()
            .key("issue-menu")
            .surface("menu")
            .label("Add a reaction")
            .padding(3.0)
            .gap(2.0)
            .radius(10.0)
            .fill(look.raised)
            .border(1.0, look.edge)
            .box_shadow(look.raised_shadow)
            .closes(move |app: &mut App| act(app, close))
            .children(choices)
            .anchored(
                pane_view::way_back(how.main, &key),
                Side::Top,
                rune::Align::Start,
                4.0,
            );
        [scrim, list]
    });
    // The button keeps its own box; what it opens stands over the window.
    el().key(format!("reacting:{key}"))
        .child(pane_view::opens(how.main, &key, button))
        .children(menu.into_iter().flatten())
}

fn pulls(look: &Look, main: &Main, opened: &Opened, detail: &Detail) -> Option<El> {
    if detail.linked_pull_requests.is_empty() {
        return None;
    }
    let scope = &detail.entry.scope;
    // Beside a thread it opens on its host, as in the web app.
    let on_page = main.page().is_some();
    let rows = detail.linked_pull_requests.iter().map(|pull| {
        let number = if pull.repository.eq_ignore_ascii_case(scope) {
            format!("#{}", pull.number)
        } else {
            format!("{}#{}", pull.repository, pull.number)
        };
        let color = match pull.state.as_str() {
            "merged" => look.project(13),
            "open" if !pull.is_draft => look.done,
            _ => look.muted,
        };
        let url = pull.url.clone();
        let here = on_page.then(|| Pull {
            project: opened.reference.project_id.clone(),
            host: Some(opened.reference.host.clone()).filter(|host| !host.is_empty()),
            repository: pull.repository.clone(),
            number: pull.number,
        });
        row()
            .key(format!("pull:{number}"))
            .role("link")
            .focusable(true)
            .label(format!("Pull request {number}: {}", pull.title))
            .h(32.0)
            .px(4.0)
            .gap(10.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| match &here {
                Some(pull) => act(app, |main| main.show_pull_of_page(pull.clone())),
                None if tx.open_url(&url).is_ok() => {}
                None => act(app, |main| {
                    main.notify(Notice::error("Unable to open link").text(url.clone()));
                }),
            })
            .child(icon(&icons::PULL_REQUEST, 14.0).color(color))
            .child(
                text(pull.title.clone())
                    .font(SMALL)
                    .color(look.text)
                    .truncate()
                    .min_w(0.0)
                    .grow(1.0),
            )
            .children(
                pull.closes_issue
                    .then(|| text("Closes this issue").font(TINY).color(look.muted)),
            )
            .child(text(number).font(TINY).color(look.muted))
    });
    let count = detail.linked_pull_requests.len() as u64;
    Some(
        col()
            .child(section(look, "Linked pull requests", Some(count)))
            .children(rows),
    )
}

/// What has the keyboard once a "Retry" of its comments goes.
const ACTIVITY: &str = "issue-activity";

/// Loads the comments before those that are here, or says why they did not come.
fn older(look: &Look, main: &Main, id: &str, opened: &Opened) -> El {
    let what = What::OlderComments;
    let lost = opened.older_lost();
    let told = lost.and_then(|lost| late::told(what, &main.stand_of(Some(lost))));
    let (of, still) = (id.to_owned(), id.to_owned());
    let load = move |main: &mut Main| main.older_issue_comments(&of);
    let button = match &told {
        Some(told) => { told.retry }.map(|asked| late::retry(look.paint(), what, asked, load)),
        None => {
            let busy = opened.loading_older || lost.is_some();
            let words = if busy {
                "Loading…"
            } else {
                "Load older comments"
            };
            let button = Button::new(words)
                .variant(Variant::Ghost)
                .size(Size::Compact)
                .busy(busy)
                .build(look.paint())
                .on_press(move |app: &mut App| act(app, |main| load(main)));
            Some(button)
        }
    };
    // The same button whatever it says, so that it keeps the keyboard.
    let button = button.map(|button| {
        late::to_place(button.key("issue-older"), ACTIVITY, move |main| {
            main.issues.opened(&still).is_some_and(|opened| {
                opened.older_cursor().is_some() && { opened.older_lost() }
                    .is_none_or(|lost| main.offers_again(Some(lost)))
            })
        })
    });
    let said = told.map(|told| {
        late::words(look, &told)
            .key("issue-older-why")
            .role("status")
    });
    row()
        .key("issue-older-row")
        .min_h(28.0)
        .gap(8.0)
        .items_center()
        .children(said)
        .children(button)
}

/// The tracker gave the issue without its comments. The server does not say why.
fn unread_comments(look: &Look, main: &Main, id: &str, opened: &Opened) -> El {
    let tracker = issues::provider_name(&opened.reference.tracker);
    let stand = Stand {
        why: Some(Unloaded::again(&format!("{tracker} did not give them."))),
        asked: opened.loading,
        away: main.is_away(),
    };
    let what = What::Comments;
    let told = late::told(what, &stand).unwrap_or_else(|| Told::plain("Loading…"));
    let (of, still) = (id.to_owned(), id.to_owned());
    let retry = told.retry.map(|asked| {
        let button = late::retry(look.paint(), what, asked, move |main| {
            main.load_issue(&of, true);
        });
        late::to_place(button, ACTIVITY, move |main| {
            let opened = main.issues.opened(&still);
            let detail = opened.and_then(|opened| opened.detail.as_ref());
            detail.is_some_and(|detail| detail.comments_unavailable) && !main.is_away()
        })
    });
    late::line(look, "issue-comments-late", &told, retry)
}

/// The comments and what happened between them, oldest first.
fn activity(look: &Look, main: &Main, id: &str, opened: &Opened, detail: &Detail, now: i64) -> El {
    let mut items: Vec<(&str, El)> = opened
        .comments()
        .map(|comment| {
            let internal = comment.internal.then(|| {
                Badge::new("Internal note")
                    .tone(badge::Tone::Of(look.waiting))
                    .size(badge::Size::Small)
                    .build(look.paint())
            });
            let card = col()
                .key(format!("comment:{}", comment.id))
                .padding(12.0)
                .gap(6.0)
                .radius(10.0)
                .fill(look.raised)
                .box_shadow(look.raised_shadow)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(person(look, comment.author.as_ref()))
                        .child(
                            text(issues::ago(&comment.created_at, now))
                                .font(TINY)
                                .color(look.muted),
                        )
                        .child(el().grow(1.0))
                        .children(internal),
                )
                .child(markdown(
                    look,
                    format!("said:{}", comment.id),
                    &comment.body,
                ))
                .children(comment.reactions.as_deref().and_then(|read| {
                    let shown = opened.reactions(&comment.id, read);
                    let can = can_react(detail);
                    (can || !shown.is_empty()).then(|| {
                        reaction_bar(look, &issue_reactions(main, id), &comment.id, &shown, can)
                    })
                }));
            (comment.created_at.as_str(), card)
        })
        .collect();
    items.extend(detail.events.iter().map(|event| {
        let line = row()
            .key(format!("event:{}", event.id))
            .px(12.0)
            .gap(6.0)
            .items_center()
            .child(person(look, event.actor.as_ref()))
            .child(icon(&icons::CIRCLE_DOT, 12.0).color(look.faint))
            .child(
                text(event.sentence())
                    .font(TINY)
                    .color(look.muted)
                    .truncate()
                    .min_w(0.0)
                    .grow(1.0),
            )
            .child(
                text(issues::ago(&event.created_at, now))
                    .font(TINY)
                    .color(look.faint),
            );
        (event.created_at.as_str(), line)
    }));
    // The server writes every time the same way, so their texts sort as they do.
    items.sort_by(|a, b| a.0.cmp(b.0));
    let older = { opened.older_cursor().is_some() }.then(|| older(look, main, id, opened));
    let unread = { detail.comments_unavailable }.then(|| unread_comments(look, main, id, opened));
    let nothing =
        (unread.is_none() && items.is_empty()).then_some("Nothing has happened here yet.");
    late::holds(main, col(), ACTIVITY)
        .key(ACTIVITY)
        .gap(8.0)
        .child(section(
            look,
            "Activity",
            (detail.entry.comment_count > 0).then_some(detail.entry.comment_count),
        ))
        .children(older)
        .children(unread)
        .children(nothing.map(|words| text(words).font(TINY).color(look.muted)))
        .children(items.into_iter().map(|(_, element)| element))
}

fn composer(look: &Look, main: &Main, id: &str, opened: &Opened, detail: &Detail) -> El {
    // Its room is always there; what stands in it is the field once it is written in.
    let card = |inside: El| {
        col()
            .key("issue-compose")
            .px(12.0)
            .pt(6.0)
            .pb(12.0)
            .child(inside)
    };
    if !main.issues.writing(id) {
        let of = id.to_owned();
        let written = main.issues.draft(id).trim();
        let words = if written.is_empty() {
            let why = detail.comment_blocked().unwrap_or("Leave a comment");
            text(why).color(look.muted)
        } else {
            text(written.lines().next().unwrap_or_default().to_owned())
                .color(look.text)
                .truncate()
        };
        return card(
            col()
                .key("issue-comment")
                .role("button")
                .focusable(true)
                .label("Add a comment")
                .cursor(rune::Cursor::Text)
                .min_h(64.0)
                .px(12.0)
                .py(10.0)
                .radius(12.0)
                .fill(look.raised)
                .border(1.0, look.control)
                .child(words.font(SMALL))
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    focus_after(app, tx, COMMENT, |main| main.write_comment(&of));
                }),
        );
    }
    let blocked = detail.comment_blocked();
    let locked = blocked.is_some() || opened.posting;
    let empty = main.issues.comment.text.trim().is_empty();
    let field = TextArea::new(&main.issues.comment)
        .label("Add a comment")
        .placeholder(blocked.unwrap_or("Leave a comment"))
        .width(None)
        .auto_grow(2, 10)
        // Return is a new line; with the command key it posts, as in the web app.
        .return_inserts_newline(true)
        .disabled(locked)
        .on_edit(comment_field)
        .on_submit(|app: &mut App, _: &mut Tx| act(app, Main::post_comment))
        .build(&look.kit)
        .prose()
        .key(COMMENT);
    let audience = detail.comment_audiences.then(|| {
        let public = main.issues.goes_public(id);
        let of = id.to_owned();
        let words = if public {
            "Reply to customer"
        } else {
            "Internal note"
        };
        row()
            .key("issue-audience")
            .role("switch")
            .focusable(true)
            .label(words)
            .checked(public)
            .h(28.0)
            .px(8.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            // Off, and it keeps the keyboard: else the next key presses what comes after it.
            .aria_disabled(locked)
            // It stands where the box was pressed that the field came for.
            .on_press(keys::meant_for(move |main| {
                main.set_comment_public(&of, !public);
            }))
            .child(text(words).font(TINY_MEDIUM).color(look.muted))
    });
    let send = Button::new("Comment")
        .variant(Variant::Default)
        .size(Size::Compact)
        .shortcut(SUBMIT_KEYS)
        .show_shortcut()
        .disabled(locked || empty)
        .busy(opened.posting)
        .build(look.paint())
        // It stands where the box was pressed that the field came for.
        .on_press(keys::meant(|app: &mut App, _: &mut Tx| {
            act(app, Main::post_comment)
        }))
        .key("issue-send");
    let form = col()
        .key("issue-composer")
        .role("form")
        .label("Add a comment")
        .px(12.0)
        .py(10.0)
        .gap(8.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .on_key(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            if event.key != Key::Escape {
                return false;
            }
            focus_after(app, tx, "issue-comment", Main::stop_writing);
            true
        })
        .child(field)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .children(audience)
                .child(el().grow(1.0))
                .child(send),
        );
    card(form)
}
