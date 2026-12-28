//! The first thing the settings show: the list of the pages, each with its state, and in its place
//! what the search has found, ready to be changed there (`SettingsColumn.tsx` and
//! `settingsPageSummaries.tsx` of the redesigned web app).

use rune::{El, Icon, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::alerts;
use talia_native_client::preferences::{COMMAND_ROW, FAST_CHECKOUT, Item, TABLE};
use talia_native_client::settings::{self, Appearance};
use talia_native_parts::button::{IconButton, Square};

use crate::app::preferences::page_with;
use crate::app::settings::Page;
use crate::app::settings_scope::has_picker;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{BODY, Look, SMALL, TINY};
use crate::settings_page::card;

/// The pages in the order of the redesigned web app (`settingsSearch.ts`), in its groups. Layout
/// and Reports are this app's own.
const GROUPS: &[&[(Page, &Icon)]] = &[
    &[
        (Page::General, &icons::SETTINGS),
        (Page::Appearance, &icons::PALETTE),
        (Page::Layout, &icons::LAYOUT),
        (Page::Chat, &icons::THREADS),
        (Page::Diffs, &icons::FILE_CHANGED),
        (Page::Keybindings, &icons::KEYBOARD),
        (Page::Voice, &icons::MIC),
        (Page::SnapShots, &icons::SCAN),
    ],
    &[
        (Page::Providers, &icons::AGENT),
        (Page::Tools, &icons::PLUG),
        (Page::Threads, &icons::THREADS),
        (Page::Browser, &icons::GLOBE),
        (Page::Devices, &icons::PHONE),
        (Page::Scheduled, &icons::TIMER),
    ],
    &[
        (Page::Projects, &icons::FOLDER),
        (Page::SourceControl, &icons::BRANCH),
        (Page::Worktrees, &icons::FOLDER_TREE),
    ],
    &[
        (Page::Environments, &icons::SERVER),
        (Page::Phone, &icons::QR_CODE),
        (Page::Links, &icons::LINK),
        (Page::Access, &icons::SHIELD),
        (Page::Secrets, &icons::KEY),
    ],
    &[
        (Page::Maintenance, &icons::HAMMER),
        (Page::Reports, &icons::BUG),
        (Page::Labs, &icons::FLASK),
        (Page::About, &icons::INFO),
        (Page::Archived, &icons::ARCHIVE),
    ],
];

/// Whether this machine has the page. Without a microphone there is nothing to set, and secrets
/// are listed only for a server that has secret providers turned on.
fn offered(app: &App, main: &Main, page: Page) -> bool {
    match page {
        Page::Links => main.links_offered(),
        Page::Voice => main.has_microphone() || main.has_speaker(),
        Page::Secrets => main.offers_secrets(),
        // A system that cannot take a picture has no row that leads nowhere.
        Page::SnapShots => app.snapshots.is_some(),
        Page::Connect | Page::Phone => app.connect_sign_in().is_some(),
        _ => true,
    }
}

/// What a page is set to now, or else what is on it (`settingsPageSummaries.tsx`).
fn summary(app: &App, main: &Main, page: Page, dark: bool) -> String {
    match page {
        Page::Home => String::new(),
        Page::General => match app.alerts_shown().mode {
            alerts::Mode::Off => "Notifications off".to_owned(),
            mode => mode.label().to_owned(),
        },
        Page::Appearance => {
            let mode = match app.appearance() {
                Appearance::System => "System",
                Appearance::Light => "Light",
                Appearance::Dark => "Dark",
            };
            format!("{mode} · {}", crate::themes_view::worn_name(main, dark))
        }
        Page::Layout => "Panes, terminal placement".to_owned(),
        Page::Chat => "Send shortcut, follow-ups".to_owned(),
        Page::Diffs => "Diff layout, colors".to_owned(),
        Page::Keybindings => {
            let rows = main.binding_rows();
            let count = rows
                .iter()
                .filter(|row| !row.unassigned && !row.key.is_empty())
                .count();
            match count {
                1 => "1 shortcut".to_owned(),
                _ => format!("{count} shortcuts"),
            }
        }
        Page::Voice => "Transcribe, read aloud".to_owned(),
        Page::SnapShots => "Capture shortcut".to_owned(),
        Page::Providers => {
            let all = settings::providers(main.server_config());
            if all.is_empty() {
                "Agents, accounts, models".to_owned()
            } else {
                let on = all.iter().filter(|one| one.enabled).count();
                format!("{on} of {} on", all.len())
            }
        }
        Page::Tools => "MCP servers".to_owned(),
        Page::Threads => "Model, permissions, snooze".to_owned(),
        Page::Browser => "Profiles, zoom".to_owned(),
        Page::Devices => "Device sources, agent access".to_owned(),
        Page::Scheduled => "Prompts on a schedule".to_owned(),
        Page::Projects => "Actions, repositories".to_owned(),
        Page::SourceControl => "Pull requests, issue trackers".to_owned(),
        Page::Worktrees => "Branch naming, location".to_owned(),
        Page::Environments => main.environment.clone(),
        Page::Links => "Links between machines".to_owned(),
        Page::Connect => "Your account".to_owned(),
        Page::Phone => "Talia on your other devices".to_owned(),
        Page::Access => "Pairing, network access".to_owned(),
        Page::Secrets => "Secret providers".to_owned(),
        Page::Maintenance => "Background activity, storage".to_owned(),
        Page::Diagnostics => "Logs, telemetry".to_owned(),
        Page::Reports => "Crashes, slow moments".to_owned(),
        Page::Labs => "Experiments".to_owned(),
        Page::About => format!("Version {}", talia_native_client::updates::APP_VERSION),
        Page::Archived => "Archived threads".to_owned(),
    }
}

/// The list. Beside a page (`current`) it has the names alone, and that page's is filled.
pub(crate) fn pages(look: &Look, app: &App, main: &Main, current: Option<Page>, dark: bool) -> El {
    let item = |page: Page, sign: &'static Icon| {
        let on = current == Some(page);
        let state = (current.is_none()).then(|| summary(app, main, page, dark));
        let said = match &state {
            Some(state) if !state.is_empty() => format!("{}, {state}", page.name()),
            _ => page.name().to_owned(),
        };
        let entry = row()
            .key(format!("nav-{}", page.key()))
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(said)
            .min_h(32.0)
            .px(10.0)
            .py(4.0)
            .gap(10.0)
            .radius(8.0)
            .items_center()
            .child(icon(sign, 16.0).color(look.muted))
            .child(text(page.name()).font(SMALL).color(look.text).truncate())
            .child(el().grow(1.0))
            .children(state.map(|state| {
                text(state)
                    .font(TINY)
                    .color(look.muted)
                    .min_w(0.0)
                    .truncate()
            }))
            .children(
                (current.is_none())
                    .then(|| icon(&icons::CHEVRON, 14.0).color(look.muted.alpha(0.6))),
            )
            .on_press(move |app: &mut App| {
                app.leave_provider_on();
                if let Some(main) = app.main_mut() {
                    main.open_settings(page);
                }
            });
        if current.is_none() {
            entry.hover_fill(look.hover)
        } else if on {
            entry.checked(true).fill(look.hover)
        } else {
            entry.checked(false).hover_fill(look.hover)
        }
    };
    // An own key for each, so that a page that comes later moves nobody.
    let groups = GROUPS.iter().enumerate().map(|(at, pages)| {
        let shown = pages.iter().filter(|(page, _)| offered(app, main, *page));
        col()
            .key(format!("nav-group-{at}"))
            .children(shown.map(|(page, sign)| item(*page, sign)))
    });
    col()
        .key("settings-pages")
        .role("navigation")
        .label("Settings sections")
        .gap(10.0)
        .children(failing(look, app))
        .children(groups)
}

/// Above the pages, for each machine whose agents could not start an MCP server: to where that is
/// seen to. With several machines it says which.
fn failing(look: &Look, app: &App) -> Vec<El> {
    let several = app.machines.known.len() > 1;
    let warned = |id: String| {
        let main = app.server_screen(&id)?;
        let said = match main.mcp_failing() {
            0 => return None,
            1 => "1 MCP server needs attention".to_owned(),
            count => format!("{count} MCP servers need attention"),
        };
        let name = several.then(|| main.environment.clone());
        let label = match &name {
            Some(name) => format!("{said}, {name}"),
            None => said.clone(),
        };
        // The shown server's keeps the name it has where there is only one.
        let key = if app.is_front_machine(&id) {
            "nav-mcp-failing".to_owned()
        } else {
            format!("nav-mcp-failing-{id}")
        };
        Some(
            row()
                .key(key)
                .role("button")
                .focusable(true)
                .press_on_return()
                .label(label)
                .min_h(32.0)
                .px(10.0)
                .py(6.0)
                .gap(10.0)
                .radius(8.0)
                .items_center()
                .hover_fill(look.hover)
                .child(icon(&icons::WARNING, 16.0).color(look.waiting))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(text(said).font(SMALL).color(look.text).wrap())
                        .children(
                            name.map(|name| text(name).font(TINY).color(look.muted).truncate()),
                        ),
                )
                .child(icon(&icons::CHEVRON, 14.0).color(look.muted.alpha(0.6)))
                .on_press(move |app: &mut App| app.open_settings_of(&id, Page::Tools)),
        )
    };
    app.all_servers().into_iter().filter_map(warned).collect()
}

fn search_text(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.preferences.search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// Down and Return go into what was found. Escape empties the field before it goes back.
fn search_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    match event.key {
        Key::Down | Key::Enter if main.preferences.searching() => {
            tx.focus_next_in("settings-results", true);
        }
        Key::Down => tx.focus_next_in("settings-pages", true),
        Key::Escape if !main.preferences.search.text.is_empty() => main.leave_search(),
        _ => return false,
    }
    true
}

/// The field over the list, with the key that leads to it or the button that empties it.
pub(crate) fn search_field(look: &Look, main: &Main) -> El {
    let end = if main.preferences.search.text.is_empty() {
        el().size(20.0, 20.0)
            .radius(5.0)
            .center()
            .border(1.0, look.line)
            .child(text("/").font(TINY).color(look.muted))
    } else {
        IconButton::new(&icons::CLOSE, "Clear settings search")
            .size(Square::Xs)
            .icon_size(12.0)
            .build(look.paint())
            .key("settings-search-clear")
            .press_on_return()
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.leave_search();
                }
                tx.focus("settings-search", false);
            })
    };
    TextInput::new(&main.preferences.search)
        .label("Search settings")
        .placeholder("Search")
        .width(None)
        .height(36.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .trailing(end)
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.search_typed();
            }
        })
        .on_edit(search_text)
        .build(&look.kit)
        .key("settings-search")
        .on_key_preview(search_key)
}

/// The pages whose rows are drawn among what was found, each as on its page (`ROW_PAGES`).
pub(crate) const ROWS: &[Page] = &[
    Page::General,
    Page::Appearance,
    Page::Chat,
    Page::Diffs,
    Page::SnapShots,
    Page::Threads,
    Page::Labs,
    Page::Browser,
    Page::SourceControl,
    Page::Worktrees,
    Page::Maintenance,
    Page::Voice,
];

/// Rows outside the table that show what the settings alone say. The others of their pages wait
/// for something that is asked for only on the page, so what was found leads there.
const PLAIN: &[&str] = &[
    "provider-update-checks",
    "continue-threads-after-server-update",
    "keep-awake-while-agents-work",
    "worktree-submodules",
    "browser-default-viewport",
    "source-control-writer-model",
    "review-guide-model",
    "voice-live-preview",
];

fn stands_alone(page: Page, id: &str) -> bool {
    match page {
        Page::Browser | Page::SourceControl | Page::Worktrees | Page::Maintenance | Page::Voice => {
            PLAIN.contains(&id) || TABLE.iter().any(|one| one.id == id)
        }
        page => ROWS.contains(&page),
    }
}

/// Takes the row with `key` out of what is drawn.
fn taken(drawn: &mut El, key: &str) -> Option<El> {
    let at = drawn
        .children
        .iter()
        .position(|one| one.key_ref() == Some(key));
    if let Some(at) = at {
        return Some(drawn.children.remove(at));
    }
    drawn.children.iter_mut().find_map(|one| taken(one, key))
}

/// What was found of one page.
struct Found {
    page: Page,
    items: Vec<&'static Item>,
}

/// What the search has found, the pages in the order of their best.
fn grouped(app: &App, main: &Main, subject: &Main) -> Vec<Found> {
    let mut all: Vec<Found> = Vec::new();
    let words = &main.preferences.search.text;
    // The other pages are the shown server's.
    let of = |page: Page| if has_picker(page) { subject } else { main };
    let found = |server: &Main| server.settings_for(words);
    let both = [found(subject), found(main)];
    let mut items: Vec<&'static Item> = Vec::new();
    for item in both.into_iter().flatten() {
        if !items.iter().any(|one| one.id == item.id) {
            items.push(item);
        }
    }
    // Not by the other server's word: Labs is drawn from the subject.
    items.retain(|item| item.id != FAST_CHECKOUT || subject.offers_fast_checkout());
    // Its row is not on About without a program.
    items.retain(|item| item.id != COMMAND_ROW || app.offers_command());
    for item in items {
        let Some(page) = page_with(item).filter(|page| offered(app, of(*page), *page)) else {
            continue;
        };
        match all.iter_mut().find(|one| one.page == page) {
            Some(one) => one.items.push(item),
            None => all.push(Found {
                page,
                items: vec![item],
            }),
        }
    }
    all
}

/// What was found, under the names of its pages. The words are typed in `main`, and the pages are
/// those of `subject`, which may be another machine. `draw` draws a page as it stands on its own,
/// if it can be changed now.
pub(crate) fn results(
    look: &Look,
    app: &App,
    main: &Main,
    subject: &Main,
    mut draw: impl FnMut(Page) -> Option<El>,
) -> El {
    let groups = grouped(app, main, subject);
    let count: usize = groups.iter().map(|one| one.items.len()).sum();
    let said = match count {
        0 => "No settings found".to_owned(),
        1 => "1 setting".to_owned(),
        _ => format!("{count} settings"),
    };
    let key = if count == 0 {
        "no-settings"
    } else {
        "settings-found"
    };
    let status = row()
        .key(key)
        .role("status")
        .px(10.0)
        .child(text(said).font(TINY).color(look.muted));
    let drawn = groups.into_iter().map(|Found { page, items }| {
        let mut whole = (items.iter())
            .any(|item| stands_alone(page, &item.id))
            .then(|| draw(page))
            .flatten();
        let rows = items.iter().map(|item| {
            let own = whole
                .as_mut()
                .filter(|_| stands_alone(page, &item.id))
                .and_then(|whole| taken(whole, &format!("setting-{}", item.id)));
            own.map_or_else(
                || link(look, item),
                // The line between two rows of its page.
                |row| row.border_sides([0.0; 4], look.line),
            )
        });
        let rows = rows.collect();
        col()
            .key(format!("found-in-{}", page.key()))
            .gap(4.0)
            .child(head(look, page, items.len()))
            .child(card(look, rows))
    });
    col()
        .key("settings-results")
        .gap(16.0)
        .child(status)
        .children(drawn)
}

/// The name of a page over what was found of it, which opens it.
fn head(look: &Look, page: Page, count: usize) -> El {
    row()
        .key(format!("found-page-{}", page.key()))
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(format!("Open {}", page.name()))
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(text(page.name()).font(BODY).color(look.muted))
        .child(
            text(count.to_string())
                .font(TINY)
                .color(look.muted.alpha(0.6)),
        )
        .child(el().grow(1.0))
        .child(icon(&icons::CHEVRON, 14.0).color(look.muted.alpha(0.6)))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_settings(page);
            }
        })
}

/// A setting that is changed on its page only: leads there.
fn link(look: &Look, item: &'static Item) -> El {
    row()
        .key(format!("found-{}", item.id))
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(item.title.clone())
        .min_h(40.0)
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(
            text(item.title.clone())
                .font(BODY)
                .color(look.text)
                .grow(1.0)
                .wrap(),
        )
        .child(icon(&icons::CHEVRON, 14.0).color(look.muted.alpha(0.6)))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_setting(&item.id, tx);
            }
        })
}
