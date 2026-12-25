//! The settings page: a sheet over the window, as the web app's, with the sections this app has, and
//! the row at the sidebar's bottom that opens it.

use rune::{Color, El, Icon, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem, Select, SelectOption};
use talia_native_client::catalog::Catalog;
use talia_native_client::settings::{self, Appearance, Provider, Tone};
use talia_native_client::wire::ModelSelection;

use crate::access_view;
use crate::agent_sign;
use crate::app::appearance::Open;
use crate::app::settings::{Choice, Page};
use crate::app::{App, Main};
use crate::appearance_view;
use crate::archive_view;
use crate::browser_settings_view;
use crate::device_settings_view;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::pane_view::own_machine;
use crate::preferences_view;
use crate::project_setup_view;
use crate::providers_view;
use crate::restore_view;
use crate::schedule_form_view;
use crate::scheduled_view;
use crate::secrets_page_view;
use crate::shortcuts_view;
use crate::sign_in_view;
use crate::text_generators_view;
use crate::theme_previews::{self, Frame};
use crate::threads_page;
use crate::tools_view;
use crate::trackers_view;
use crate::updates_view;
use crate::upkeep_view;
use crate::upkeep_view::picker::machine_picker;
use crate::usage_sources_view;

const NAV: f32 = 230.0;
/// The web app's `max-md`: in a window narrower than this the settings' sidebar is a strip of signs.
pub(crate) const STRIPPED: f32 = 768.0;
const STRIP: f32 = 56.0;
/// The web app's widest page of providers (`max-w-[808px]`), and the narrowest on which the list
/// and the detail of one stand side by side (`@min-[44rem]`).
const PROVIDERS: f32 = 808.0;
const BESIDE: f32 = 704.0;
/// The widest the sections are.
pub(crate) const CONTENT: f32 = 640.0;

/// The pages in the web app's order, under its headings (`settingsSearch.ts`). Where the web app
/// hides the heading it is empty here.
const GROUPS: &[(&str, &[(Page, &Icon)])] = &[
    (
        "",
        &[
            (Page::General, &icons::SETTINGS),
            (Page::Appearance, &icons::PALETTE),
            (Page::Layout, &icons::LAYOUT),
            (Page::Voice, &icons::MIC),
            (Page::Chat, &icons::THREADS),
            (Page::Diffs, &icons::FILE_CHANGED),
            (Page::Keybindings, &icons::KEYBOARD),
            (Page::SnapShots, &icons::SCAN),
        ],
    ),
    (
        "Agents",
        &[
            (Page::Providers, &icons::AGENT),
            (Page::Tools, &icons::PLUG),
            (Page::Threads, &icons::THREADS),
            (Page::Browser, &icons::GLOBE),
            (Page::Devices, &icons::PHONE),
            (Page::Scheduled, &icons::TIMER),
        ],
    ),
    (
        "Code",
        &[
            (Page::Projects, &icons::FOLDER),
            (Page::SourceControl, &icons::BRANCH),
            (Page::Worktrees, &icons::FOLDER),
        ],
    ),
    (
        "Connections",
        &[
            (Page::Environments, &icons::SERVER),
            (Page::Access, &icons::SHIELD),
            (Page::Links, &icons::LINK),
            (Page::Secrets, &icons::KEY),
        ],
    ),
    (
        "",
        &[
            (Page::Maintenance, &icons::HAMMER),
            (Page::Diagnostics, &icons::CHART),
            (Page::Reports, &icons::BUG),
            (Page::Labs, &icons::FLASK),
            (Page::About, &icons::INFO),
            (Page::Archived, &icons::ARCHIVE),
        ],
    ),
];

/// The row of pages at the sidebar's bottom; `attention` when an MCP server needs some.
pub fn footer(look: &Look, attention: bool) -> El {
    let dot = attention.then(|| {
        el().key("settings-attention")
            .label("An MCP server needs attention")
            .size(6.0, 6.0)
            .radius(3.0)
            .fill(look.waiting)
    });
    row().h(44.0).px(8.0).pb(4.0).gap(4.0).items_center().child(
        el().key("open-settings")
            .size(32.0, 32.0)
            .radius(8.0)
            .center()
            .role("button")
            .focusable(true)
            .label("Settings")
            .help("Settings")
            .hover_fill(look.hover)
            .child(
                row()
                    .gap(1.0)
                    .items_start()
                    .child(icon(&icons::SETTINGS, 16.0).color(look.muted))
                    .children(dot),
            )
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_settings(Page::General);
                }
            }),
    )
}

/// `mod+f` and "/" go to the search (`SettingsSidebarNav.tsx`). Nothing happens over a list or a
/// dialog that lies over the page, and a "/" in a field is a "/".
pub(crate) fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let held = event.mods;
    let command = held.cmd || held.ctrl;
    let find = command && !held.alt && !held.shift && crate::keys::letter(event) == Some('f');
    let slash = !command && !held.alt && !held.logo && event.key == Key::Text("/".into());
    if !find && !slash {
        return false;
    }
    let narrow = app.laid_out_width().is_some_and(|width| width < STRIPPED);
    let Some(main) = app.main_mut() else {
        return false;
    };
    let elsewhere = tx.focused().is_some() && !tx.focus_within("settings");
    if main.settings_page().is_none()
        || main.shows_shortcut_sheet()
        || main.records(tx)
        || slash && tx.text_focused()
        || elsewhere
    {
        return false;
    }
    // The strip of signs opens to the sidebar, which has the field.
    main.preferences.search_wide |= narrow;
    let all = main.preferences.search.text.len();
    main.preferences.search.set_selection(0, all);
    tx.focus("settings-search", false);
    true
}

/// The page, if it is open, over everything.
pub fn overlay(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> Option<El> {
    let page = main.settings_page()?;
    let look = app.look(dark);
    let (x, y) = if window.0 < 900.0 {
        (16.0, 16.0)
    } else {
        (80.0, 40.0)
    };
    let narrow = window.0 < STRIPPED;
    // The search opens the strip to the whole sidebar.
    let strip = narrow && !main.preferences.searching();
    let most = if page == Page::Providers {
        PROVIDERS
    } else {
        CONTENT
    };
    // The sheet's border and the column's own room are beside the page.
    let nav_width = if strip { STRIP } else { NAV };
    let column = (window.0 - 2.0 * x - nav_width - 2.0 - 48.0).clamp(0.0, most);
    // The lists of the selects, which lie over the sheet.
    let mut layer = Vec::new();
    // A page draws the machine it is about, which `main` is unless it says otherwise: what it
    // draws is owned by that machine below, and the sheet round it stays this one's.
    let about = main.settings_about();
    let subject = about
        .and_then(|machine| app.server_screen(machine))
        .unwrap_or(main);
    let mut draw = |main: &Main| match page {
        Page::General => preferences_view::general(look, app, main, &mut layer),
        Page::Appearance => appearance(look, app, main, column, narrow, &mut layer),
        Page::Layout => crate::layout_page_view::page(look, main, &mut layer),
        Page::Voice => col()
            .gap(24.0)
            .children(
                main.has_microphone()
                    .then(|| crate::voice_page_view::page(look, app, main, &mut layer)),
            )
            .children(main.has_speaker().then(|| {
                let part = crate::read_aloud_view::settings(look, app, main, &mut layer);
                preferences_view::around(look, main, "read-aloud", part)
            })),
        Page::Providers => providers(look, main, column >= BESIDE, &mut layer),
        Page::Threads => threads_page::threads(look, app, main, column, &mut layer),
        Page::Scheduled => scheduled_view::page(look, app, main, &mut layer, app.now),
        Page::Chat => preferences_view::chat(look, app, main, &mut layer),
        Page::Diffs => preferences_view::diffs(look, app, main, &mut layer),
        Page::Keybindings => shortcuts_view::page(look, main, column, &mut layer),
        Page::SnapShots => crate::snapshot_settings_view::page(look, app, main),
        Page::Browser => browser_settings_view::page(look, main, &mut layer),
        Page::Tools => tools_view::tools(look, app, main, &mut layer),
        Page::Projects => project_setup_view::page(look, app, main, &mut layer),
        Page::SourceControl => trackers_view::page(look, main, &mut layer),
        Page::Worktrees => upkeep_view::worktrees(look, app, main, &mut layer),
        Page::Environments => crate::environments_page::page(look, app, main),
        Page::Access => access_view::page(look, app, main, &mut layer),
        Page::Secrets => secrets_page_view::page(look, main),
        Page::Devices => device_settings_view::page(look, main),
        Page::Maintenance => upkeep_view::maintenance(look, app, main, &mut layer),
        Page::Diagnostics => upkeep_view::diagnostics(look, app, main, &mut layer),
        Page::Reports => crate::fault_reports_view::page(look, main, app.now),
        Page::Labs => crate::labs_view::page(look, main, &mut layer),
        Page::About => updates_view::page(look, app, main),
        Page::Archived => archive_view::page(look, app, main, &mut layer),
        Page::Links => col()
            .gap(12.0)
            .child(preferences_view::around(
                look,
                main,
                "linked-environments",
                crate::linking_view::page(look, main, app.now),
            ))
            .children(
                crate::spread_view::settings(app, look, &mut layer)
                    .map(|part| preferences_view::around(look, main, "load-balancing", part)),
            )
            .children(
                crate::pull_sharing_view::settings(app, look, main, &mut layer)
                    .map(|part| preferences_view::around(look, main, "pull-request-routing", part)),
            ),
    };
    let body = owned_by(about, app.of_machine(about, || draw(subject)));
    let mut layer: Vec<El> = layer
        .into_iter()
        .map(|list| owned_by(about, list))
        .collect();
    let dialogs: Vec<El> = app.of_machine(about, || {
        let main = subject;
        (providers_view::dialogs(look, main, window).into_iter())
            .chain(usage_sources_view::dialogs(look, main))
            .chain(crate::codex_setup_view::dialog(look, main, window))
            .chain(text_generators_view::dialogs(look, main, window))
            .chain(sign_in_view::dialogs(look, main, window))
            .chain(trackers_view::question(look, main, window))
            .chain(access_view::dialogs(look, main, window))
            .chain(tools_view::dialogs(look, main, window))
            .chain(secrets_page_view::dialogs(look, main, window))
            .chain(device_settings_view::dialogs(look, main, window))
            .chain(crate::device_settings_clouds_view::dialogs(
                look, main, window,
            ))
            .chain(scheduled_view::dialogs(look, app, main, window))
            .chain(task_dialogs(look, app, main, window))
            .chain(project_setup_view::dialogs(
                look,
                main,
                app.shown_server(),
                window,
            ))
            .collect()
    });
    let linking = app.of_machine(about, || crate::linking_view::dialog(app, subject, dark));
    // The page lists the tasks of every machine, and stays as it is while one of theirs is open.
    let there = app
        .task_dialog_there()
        .filter(|there| page == Page::Scheduled && Some(*there) != about);
    let there = there.and_then(|there| Some((there, app.screen_of(there)?)));
    let tasks = there.into_iter().flat_map(|(there, main)| {
        let drawn = app.drawn_in(there, || task_dialogs(look, app, main, window));
        drawn.into_iter().map(move |one| own_machine(there, one))
    });
    let dialogs: Vec<El> = dialogs.into_iter().chain(tasks).collect();
    let problem = subject.settings_problem().map(|words| {
        col().key("settings-problem").px(24.0).pb(8.0).child(
            text(words.to_owned())
                .role("alert")
                .font(TINY)
                .color(look.failed)
                .wrap(),
        )
    });
    let sheet = row()
        .key("settings")
        .role("dialog")
        .label("Settings")
        .w_full()
        .h_full()
        .clip_rounded(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        // A press beside the window does not close it, as in the web app: what is written in it and
        // not saved would go with it.
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                // Escape leaves an action's form before it leaves the page.
                let about = main.settings_about().map(str::to_owned);
                let page = match about {
                    Some(about) => app.screen_of_mut(&about),
                    None => Some(main),
                };
                if let Some(page) = page.filter(|page| page.page_form().is_some()) {
                    page.action_form = None;
                } else if let Some(main) = app.main_mut() {
                    main.close_settings();
                }
            }
        })
        .child(if app.black_chrome() {
            let chrome = app.look(true);
            nav(chrome, app, main, page, chrome.window, strip)
        } else {
            nav(look, app, main, page, look.panel, strip)
        })
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .child(header(look, app, main, page, narrow, &mut layer))
                .children(problem)
                .child(
                    col()
                        .key("settings-content")
                        .grow(1.0)
                        .min_h(0.0)
                        .items_center()
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(
                            col()
                                .w_full()
                                .max_w(most + 48.0)
                                .px(24.0)
                                .pt(24.0)
                                .pb(32.0)
                                .gap(12.0)
                                .child(col().key("page-body").child(body)),
                        ),
                ),
        );
    Some(
        col()
            // By key: what appears beside the thread behind the page would else remake the page,
            // and a press made at that moment would be lost.
            .key("settings-overlay")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .px(x)
            .py(y)
            .fill(Color::BLACK.alpha(if dark { 0.55 } else { 0.3 }))
            .hit()
            .child(sheet)
            .children(layer)
            .children(dialogs.into_iter().map(|dialog| owned_by(about, dialog)))
            .children(linking.map(|dialog| owned_by(about, dialog))),
    )
}

/// A page that deletes for one machine, and has no picker to say which. (The pages of
/// `ONE_MACHINE` have the picker, Scheduled tasks its heading.)
fn machine_named(look: &Look, app: &App, main: &Main, page: Page) -> Option<El> {
    let named = page == Page::Archived && app.machines.known.len() > 1;
    named.then(|| {
        text(format!("on {}", main.environment))
            .key("settings-machine-named")
            .font(TITLE)
            .color(look.muted)
            .min_w(0.0)
            .truncate()
    })
}

/// The dialogs of a machine's scheduled tasks.
fn task_dialogs(look: &Look, app: &App, main: &Main, window: (f32, f32)) -> Vec<El> {
    let mut dialogs = schedule_form_view::dialog(look, app, main, window);
    dialogs.extend(crate::deliveries_view::dialog(look, main, window, app.now));
    dialogs
}

fn owned_by(machine: Option<&str>, drawn: El) -> El {
    match machine {
        Some(machine) => own_machine(machine, drawn),
        None => drawn,
    }
}

/// The project picker, which is of the machine the page is about.
fn project_picker(
    look: &Look,
    app: &App,
    main: &Main,
    page: Page,
    layer: &mut Vec<El>,
) -> Option<El> {
    let about = main.settings_about();
    let subject = about
        .and_then(|machine| app.server_screen(machine))
        .unwrap_or(main);
    let mut lists = Vec::new();
    let picker = app.of_machine(about, || {
        preferences_view::scope_picker(look, subject, page, &mut lists)
    });
    layer.extend(lists.into_iter().map(|list| owned_by(about, list)));
    picker.map(|picker| owned_by(about, picker))
}

fn header(
    look: &Look,
    app: &App,
    main: &Main,
    page: Page,
    narrow: bool,
    layer: &mut Vec<El>,
) -> El {
    row()
        .h(52.0)
        .pl(20.0)
        .pr(12.0)
        .gap(8.0)
        .items_center()
        .child(icon(&icons::SETTINGS, 14.0).color(look.muted))
        .child(text("Settings").font(TITLE).color(look.muted))
        .child(icon(&icons::CHEVRON, 12.0).color(look.faint))
        .child(
            text(page.name())
                .role("heading")
                .font(TITLE)
                .color(look.text),
        )
        .children(machine_named(look, app, main, page))
        .child(el().grow(1.0))
        .children(machine_picker(look, app, main, page, layer))
        .children(project_picker(look, app, main, page, layer))
        // Appearance has it beside its first heading.
        .children((page == Page::General).then(|| restore_view::button(look, app, main, narrow)))
        .child(
            el().key("close-settings")
                .size(28.0, 28.0)
                .radius(7.0)
                .center()
                .role("button")
                .focusable(true)
                .autofocus()
                .label("Close settings")
                .hover_fill(look.hover)
                .child(icon(&icons::CLOSE, 14.0).color(look.muted))
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.close_settings();
                    }
                }),
        )
}

fn nav(look: &Look, app: &App, main: &Main, page: Page, ground: Color, strip: bool) -> El {
    let item = |one: Page, sign: &'static Icon| {
        let on = one == page;
        let entry = row()
            .key(format!("nav-{}", one.key()))
            .role("button")
            .focusable(true)
            .label(one.name())
            .checked(on)
            .h(32.0)
            .gap(9.0)
            .radius(8.0)
            .items_center()
            .child(icon(sign, 15.0).color(if on { look.text } else { look.muted }));
        let entry = if strip {
            entry.justify_center().help(one.name())
        } else {
            entry
                .px(10.0)
                .child(
                    text(one.name())
                        .font(TITLE)
                        .color(if on { look.text } else { look.muted }),
                )
        };
        let entry = entry.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_settings(one);
            }
        });
        if on {
            entry.fill(look.raised).border(1.0, look.line)
        } else {
            entry.hover_fill(look.hover)
        }
    };
    // An own key for each, so that a page that comes later moves nobody.
    let groups = GROUPS
        .iter()
        .enumerate()
        .filter_map(|(at, (heading, pages))| {
            // Without a microphone there is nothing to set, and secrets are listed only for a server
            // that has secret providers turned on.
            let offered = |one: Page| match one {
                Page::Links => main.links_offered(),
                Page::Voice => main.has_microphone() || main.has_speaker(),
                Page::Secrets => one == page || main.offers_secrets(),
                // A system that cannot take a picture has no row that leads nowhere.
                Page::SnapShots => app.snapshots.is_some(),
                _ => true,
            };
            let mut shown = pages
                .iter()
                .filter(|(one, _)| one.built() && offered(*one))
                .peekable();
            shown.peek()?;
            let above = (!heading.is_empty() && !strip).then(|| {
                row()
                    .h(32.0)
                    .pt(8.0)
                    .px(10.0)
                    .items_center()
                    .child(text(*heading).font(TINY_MEDIUM).color(look.faint))
            });
            let group = col().key(format!("nav-group-{at}")).gap(2.0);
            let group = if above.is_none() && at > 0 {
                group.pt(8.0)
            } else {
                group
            };
            Some(
                group
                    .children(above)
                    .children(shown.map(|(one, sign)| item(*one, sign))),
            )
        });
    col()
        .key("settings-nav")
        .role("navigation")
        .label("Settings sections")
        .w(if strip { STRIP } else { NAV })
        .h_full()
        .padding(if strip { 8.0 } else { 12.0 })
        .gap(2.0)
        .fill(ground)
        .border_sides([0.0, 1.0, 0.0, 0.0], look.line)
        .child(if strip {
            preferences_view::search_sign(look)
        } else {
            preferences_view::search_field(look, main)
        })
        .children(match preferences_view::results(look, main) {
            Some(found) => vec![found],
            // More than a low window has room for.
            None => vec![
                col()
                    .key("settings-pages")
                    .grow(1.0)
                    .min_h(0.0)
                    .gap(2.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .children(failing(look, main, page, strip))
                    .children(groups),
            ],
        })
}

/// Above the pages, when agents could not start an MCP server: to where that is seen to.
fn failing(look: &Look, main: &Main, page: Page, strip: bool) -> Option<El> {
    let said = match main.mcp_failing() {
        0 => return None,
        1 => "1 MCP server needs attention".to_owned(),
        count => format!("{count} MCP servers need attention"),
    };
    let entry = row()
        .key("nav-mcp-failing")
        .role("button")
        .focusable(true)
        .label(said.clone())
        .help(said.clone())
        // At Tools a press leads nowhere else.
        .checked(page == Page::Tools)
        .px(10.0)
        .py(7.0)
        .gap(9.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(el().size(8.0, 8.0).radius(4.0).fill(look.waiting))
        .children((!strip).then(|| text(said).font(TINY).color(look.text).wrap().grow(1.0)))
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_settings(Page::Tools);
            }
        });
    Some(entry)
}

pub(crate) fn heading(look: &Look, words: &str) -> El {
    row().h(24.0).items_center().child(
        text(words.to_owned())
            .role("heading")
            .font(TITLE)
            .color(look.muted),
    )
}

/// A framed list of rows, with a line between two.
pub(crate) fn card(look: &Look, rows: Vec<El>) -> El {
    let rows = rows.into_iter().enumerate().map(|(index, one)| {
        if index == 0 {
            one
        } else {
            one.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        }
    });
    let card = col().radius(12.0).border(1.0, look.line);
    look.card_face(card).children(rows)
}

/// A setting: its name and what it means, and its control at the right.
pub(crate) fn setting(
    look: &Look,
    title: &str,
    about: &str,
    reset: Option<El>,
    control: Vec<El>,
) -> El {
    setting_noted(look, title, about, None, reset, control)
}

/// The same with a line under the words, which says where the value comes from.
pub(crate) fn setting_noted(
    look: &Look,
    title: &str,
    about: &str,
    note: Option<El>,
    reset: Option<El>,
    control: Vec<El>,
) -> El {
    // Where the control leaves the words less than this it goes under them, as the web app's rows
    // stack on a narrow page.
    row()
        .px(16.0)
        .py(14.0)
        .gap(16.0)
        .items_center()
        .flex_wrap()
        .child(
            col()
                .grow(1.0)
                .min_w(160.0)
                .gap(3.0)
                .child(
                    row()
                        .h(20.0)
                        .gap(4.0)
                        .items_center()
                        .child(text(title.to_owned()).font(TITLE).color(look.text))
                        .children(reset),
                )
                .child(
                    text(about.to_owned())
                        .font(SMALL.lh(18.0))
                        .color(look.muted)
                        // A file's path is one long word.
                        .wrap_anywhere(),
                )
                .children(note),
        )
        .children(control)
}

/// The arrow that takes a setting back to what it is when never set.
pub(crate) fn reset(look: &Look, key: &str, name: &str, press: impl Fn(&mut Main) + 'static) -> El {
    el().key(key)
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .role("button")
        .focusable(true)
        .label(name)
        .help(name)
        .hover_fill(look.hover)
        .child(icon(&icons::RESET, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

fn appearance(
    look: &Look,
    app: &App,
    main: &Main,
    column: f32,
    narrow: bool,
    layer: &mut Vec<El>,
) -> El {
    let current = app.appearance();
    let black = app.black_chrome();
    let width = (column - 2.0 * 16.0) / 3.0;
    let choice = |one: Appearance, name: &'static str| {
        let on = current == one;
        let inner = width - 16.0;
        let frame = match one {
            Appearance::Light if black => Frame::BlackChrome,
            Appearance::Light => Frame::Light,
            Appearance::Dark => Frame::Dark,
            Appearance::System => Frame::System,
        };
        let preview = theme_previews::wireframe(frame, inner);
        col()
            .key(format!("theme-{}", name.to_lowercase()))
            .role("radio")
            .focusable(true)
            .label(name)
            .checked(on)
            .w(width)
            .padding(7.0)
            .gap(8.0)
            .items_center()
            .radius(12.0)
            .border(1.0, if on { look.muted } else { look.line })
            .fill(look.raised)
            .child(preview)
            .child(text(name).font(SMALL_MEDIUM).color(look.text))
            .on_press(move |app: &mut App| app.set_appearance(one))
    };
    let modes = col()
        .gap(10.0)
        .child(
            row()
                .items_center()
                .child(heading(look, "Appearance mode"))
                .child(el().grow(1.0))
                .child(restore_view::button(look, app, main, narrow)),
        )
        .child(
            row()
                .role("radiogroup")
                .label("Appearance mode")
                .gap(16.0)
                .child(choice(Appearance::System, "System"))
                .child(
                    // The choice of its chrome lies on the card "Light", as in the web app.
                    col()
                        .key("theme-light-slot")
                        .w(width)
                        .child(choice(Appearance::Light, "Light"))
                        .child(
                            light_options(look, main, layer)
                                .absolute(width - 30.0, (width - 16.0) * 120.0 / 188.0 + 14.0),
                        ),
                )
                .child(choice(Appearance::Dark, "Dark")),
        );
    let modes = preferences_view::marked(look, main, "color-scheme", modes);
    col()
        .gap(16.0)
        .child(modes)
        .child(appearance_view::page(look, app, main, column, layer))
}

/// "Light mode options": what is around the conversation in the light.
fn light_options(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let trigger = el()
        .key("light-options")
        .size(22.0, 22.0)
        .radius(5.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Light mode options")
        .hover_fill(look.hover)
        .child(icon(&icons::DOTS, 12.0).color(look.muted));
    Menu::new("light-options-menu")
        .label("Light mode options")
        .trigger(trigger)
        .open(main.appearance_open() == Some(Open::LightChrome))
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_appearance_list(Open::LightChrome);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_appearance_list();
            }
        })
        .item(
            MenuItem::new("Light chrome")
                .key("light-chrome")
                .on_select(|app: &mut App| {
                    app.set_appearance(Appearance::Light);
                    close_list(app);
                }),
        )
        .item(
            MenuItem::new("Black chrome")
                .key("black-chrome")
                .on_select(|app: &mut App| {
                    app.set_black_chrome();
                    close_list(app);
                }),
        )
        .build(&look.kit, layer)
}

fn close_list(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.close_appearance_list();
    }
}

fn dot(look: &Look, one: &Provider) -> Option<El> {
    let color = match one.tone {
        Tone::Plain => return None,
        Tone::Warning => look.waiting,
        Tone::Error => look.failed,
    };
    Some(el().size(6.0, 6.0).radius(3.0).fill(color))
}

/// The sign of a provider on its page, with its account's tab only where a colour was given to it
/// (`ProviderInstanceCard`).
fn marked(look: &Look, main: &Main, one: &Provider, sign: El) -> El {
    let account = agent_sign::plain(&main.catalog().list, &one.instance);
    let account = account.filter(|account| account.accent.is_some());
    agent_sign::cornered(look, sign, 16.0, account, look.window)
}

fn status(look: &Look, one: &Provider) -> El {
    row()
        .gap(6.0)
        .items_center()
        .children(dot(look, one))
        .child(text(one.headline.clone()).font(TINY).color(look.muted))
}

/// The list of providers, each with its switch, and the chosen one's state.
fn providers(look: &Look, main: &Main, beside: bool, layer: &mut Vec<El>) -> El {
    let all = settings::providers(main.server_config());
    let picked = main.picked_provider();
    let picked = picked.and_then(|id| all.iter().find(|one| one.instance == id));
    let locked = main.providers_read_only();
    let entries = all.iter().map(|one| {
        let on = picked.is_some_and(|picked| picked.instance == one.instance);
        let (instance, driver, enabled) = (one.instance.clone(), one.driver.clone(), one.enabled);
        let shown = instance.clone();
        let entry = row()
            .key(format!("provider-{}", one.instance))
            .role("button")
            .focusable(true)
            .label(format!("{}, {}", one.name, one.headline))
            .checked(on)
            .h(52.0)
            .grow(1.0)
            .min_w(0.0)
            .gap(10.0)
            .items_center()
            .child(marked(
                look,
                main,
                one,
                agent_sign::of_agent(look, main, Some(&one.instance), &one.driver, 16.0),
            ))
            .child(
                col()
                    .gap(2.0)
                    .min_w(0.0)
                    .child(text(one.name.clone()).font(TITLE).color(look.text))
                    .child(status(look, one)),
            )
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.show_provider(&shown);
                }
            });
        let switch = switch(look, one.enabled)
            .key(format!("enable-{}", one.instance))
            .label(format!("Enable {}", one.name));
        let switch = if locked {
            switch.disabled(true).opacity(0.5)
        } else if main.removing_provider(&one.instance) {
            switch.aria_disabled(true).opacity(0.5)
        } else {
            switch.on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.enable_provider(&instance, &driver, !enabled);
                }
            })
        };
        // Instances come and go; each row keeps its own switch.
        let line = row()
            .key(format!("provider-line-{}", one.instance))
            .px(10.0)
            .gap(8.0)
            .radius(8.0)
            .items_center();
        let line = if on { line.fill(look.hover) } else { line };
        line.child(entry).child(switch)
    });
    let list = col().key("providers");
    let list = if beside { list.w(240.0) } else { list.w_full() };
    let list = list
        .padding(6.0)
        .gap(2.0)
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .children(entries);
    let empty = all.is_empty().then(|| {
        text(if main.server_config().loaded() {
            "No providers"
        } else {
            "Loading…"
        })
        .font(SMALL)
        .color(look.muted)
    });
    let title = row()
        .key("providers-title")
        .items_center()
        .child(heading(look, "Providers").grow(1.0))
        .children(updates_view::update_all(look, main))
        .children(
            (main.server_config().loaded() && !locked).then(|| providers_view::add_button(look)),
        );
    let limited = locked.then(|| {
        let words = format!(
            "This session can view {}'s providers but can't change their settings.",
            main.environment
        );
        card(
            look,
            vec![providers_view::line(
                look,
                "Limited permissions",
                &words,
                el(),
            )],
        )
        .key("providers-read-only")
    });
    col()
        .gap(10.0)
        .child(title)
        .children(limited)
        .children(empty)
        .children(picked.map(|picked| {
            // By key: what a session is told appears above it.
            let body = if beside { row().items_start() } else { col() };
            let chosen = col().min_w(0.0).gap(12.0);
            let chosen = if beside { chosen.grow(1.0) } else { chosen };
            body.key("providers-body").gap(20.0).child(list).child(
                chosen
                    .children(
                        sign_in_view::account(look, main, &picked.instance).filter(|_| !locked),
                    )
                    .child(detail(look, main, picked))
                    .children(updates_view::provider(look, main, &picked.instance))
                    .children(held(
                        providers_view::sections(look, main, layer, picked),
                        locked,
                    ))
                    // Not held: favourites, order and what the picker shows are settings.
                    .children(crate::provider_models_view::section(
                        look, main, layer, picked,
                    )),
            )
        }))
        .children(main.server_config().loaded().then(|| {
            let part = usage_sources_view::section(look, main);
            preferences_view::around(look, main, "usage-providers", part)
        }))
        .children(text_generators_view::section(look, main, layer))
        .children(
            main.server_config()
                .loaded()
                .then(|| upkeep_view::providers_advanced(look, main, layer)),
        )
}

/// What a session may only look at: shown as it is, and nothing of it can be pressed.
fn held(parts: Vec<El>, locked: bool) -> Option<El> {
    let parts = (!parts.is_empty()).then(|| col().gap(12.0).children(parts))?;
    Some(if locked {
        parts.key("held").disabled(true).opacity(0.5)
    } else {
        parts.key("held")
    })
}

/// The shared switch in this window's colours.
pub(crate) fn switch(look: &Look, on: bool) -> El {
    talia_native_parts::switch::switch(look.paint(), on)
}

/// What the server says of one provider.
fn detail(look: &Look, main: &Main, one: &Provider) -> El {
    let about = |title: &str, words: El| {
        col()
            .key(format!("provider-row-{title}"))
            .px(16.0)
            .py(14.0)
            .gap(6.0)
            .child(text(title.to_owned()).font(TITLE).color(look.text))
            .child(words)
    };
    let said = col().gap(4.0).child(status(look, one)).children(
        one.detail
            .clone()
            .map(|words| text(words).font(SMALL.lh(18.0)).color(look.muted).wrap()),
    );
    let mut rows = vec![about("Status", said)];
    if let Some(version) = one.version.clone() {
        rows.push(about(
            "Version",
            text(version).font(SMALL).color(look.muted),
        ));
    }
    let locked = main.providers_read_only();
    let name = providers_view::name_row(look, main, one);
    rows.extend(name.map(|row| {
        if locked {
            row.disabled(true).opacity(0.5)
        } else {
            row
        }
    }));
    let access =
        crate::usage_view::access_setting(look, main, &one.instance, &one.driver, &one.name);
    rows.extend(access.map(|row| {
        let row = row.key("provider-row-access");
        if locked {
            row.disabled(true).opacity(0.5)
        } else {
            row
        }
    }));
    col()
        .key("provider-detail")
        .gap(10.0)
        .child(
            row()
                .h(24.0)
                .gap(8.0)
                .items_center()
                .child(marked(
                    look,
                    main,
                    one,
                    agent_sign::of_agent(look, main, Some(&one.instance), &one.driver, 16.0)
                        .color(look.muted),
                ))
                .child(
                    text(one.name.clone())
                        .font(TITLE)
                        .color(look.text)
                        .grow(1.0),
                )
                .children(providers_view::actions(look, main, one).map(|action| {
                    if locked {
                        action.disabled(true).opacity(0.5)
                    } else {
                        action
                    }
                })),
        )
        .child(card(look, rows))
}

/// What a model is called in a list's id.
pub(crate) fn model_id(instance: &str, model: &str) -> String {
    format!("{instance}\n{model}")
}

/// The models of every provider that is on, under its name.
pub(crate) fn models(main: &Main, catalog: &Catalog) -> Vec<SelectOption> {
    let names = settings::providers(main.server_config());
    catalog
        .providers
        .iter()
        .flat_map(|provider| {
            let name = names
                .iter()
                .find(|one| one.instance == provider.instance)
                .map_or_else(|| provider.name.clone(), |one| one.name.clone());
            provider.models.iter().map(move |model| {
                SelectOption::new(
                    model_id(&provider.instance, &model.slug),
                    model.name.clone(),
                )
                .group(name.clone())
            })
        })
        .collect()
}

/// A select that is one of the page's choices.
pub(crate) struct Pick {
    pub(crate) choice: Choice,
    pub(crate) key: &'static str,
    pub(crate) name: &'static str,
    pub(crate) options: Vec<SelectOption>,
    pub(crate) current: Option<String>,
    /// Said instead of the chosen option's label.
    pub(crate) words: Option<String>,
    /// Before the label.
    pub(crate) sign: Option<El>,
}

pub(crate) fn pick(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    pick: Pick,
    then: impl Fn(&mut Main, &str) + Clone + 'static,
) -> El {
    let choice = pick.choice;
    let mut select = Select::options(pick.key, pick.options)
        .label(pick.name)
        .current(pick.current.as_deref())
        .open(main.choosing() == Some(choice))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_choice(choice);
            }
        })
        .on_close(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
        })
        .on_choose(move |app: &mut App, id, _| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
                then(main, id);
            }
        });
    if let Some(words) = pick.words {
        select = select.current_label(Some(words));
    }
    if let Some(sign) = pick.sign {
        select = select.leading(sign);
    }
    select.build(&look.kit, layer)
}

/// A select of a setting that is the app's, not one server's. `key` also names it while it is open.
pub(crate) fn app_select(
    main: &Main,
    (key, name): (&'static str, &'static str),
    options: Vec<SelectOption>,
    now: Option<&str>,
    then: impl Fn(&mut App, &str, &mut Tx) + Clone + 'static,
) -> Select {
    let choice = Choice::Setting(key);
    Select::options(key, options)
        .label(name)
        .current(now)
        .open(main.choosing() == Some(choice))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_choice(choice);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
        })
        .on_choose(move |app: &mut App, id, tx| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
            then(app, id, tx);
        })
}

/// The chosen option of a model's select, `current` kept with its options when it is chosen again.
pub(crate) fn picked(id: &str, current: Option<&ModelSelection>) -> Option<ModelSelection> {
    let (instance, model) = id.split_once('\n')?;
    let same = current.filter(|one| one.instance_id == instance && one.model == model);
    Some(same.cloned().unwrap_or_else(|| ModelSelection {
        instance_id: instance.to_owned(),
        model: model.to_owned(),
        options: Vec::new(),
    }))
}

/// The sign of the provider a model is of.
pub(crate) fn model_sign(look: &Look, main: &Main, instance: &str) -> El {
    let driver = agent_sign::driver(main, instance);
    let logo = agent_sign::of_agent(look, main, Some(instance), driver, 14.0);
    let account = agent_sign::account(main, instance);
    agent_sign::beside(look, logo, account, look.window)
}

/// `control`, a select of a model, with the account said where its sign has a tab of letters: the
/// select hides its sign from a screen reader.
pub(crate) fn of_account(main: &Main, control: El, selection: &ModelSelection) -> El {
    match agent_sign::account(main, &selection.instance_id) {
        Some(account) => {
            let said = format!("{}, {}", main.model_name(selection), account.name);
            control.help(account.name).a11y_value(said)
        }
        None => control,
    }
}
