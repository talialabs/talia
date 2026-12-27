//! The settings in the main part of the window, as in the redesigned web app
//! (`_chat.settings.tsx`), with the sections this app has, and the row at the sidebar's bottom that
//! opens them.

use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem, Select, SelectOption};
use talia_native_client::catalog::Catalog;
use talia_native_client::providers::is_saved;
use talia_native_client::settings::{self, Appearance, Provider, Tone};
use talia_native_client::updates as update;
use talia_native_client::wire::ModelSelection;
use talia_native_parts::button::{IconButton, Square};

use crate::access_view;
use crate::agent_sign;
use crate::app::appearance::Open;
use crate::app::settings::{Choice, Page};
use crate::app::settings_scope::has_picker;
use crate::app::{App, Main};
use crate::appearance_view;
use crate::archive_view;
use crate::browser_settings_view;
use crate::device_settings_view;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::pane_view::own_machine;
use crate::preferences_view;
use crate::project_setup_view;
use crate::providers_view;
use crate::restore_view;
use crate::schedule_form_view;
use crate::scheduled_view;
use crate::secrets_page_view;
use crate::settings_list_view;
use crate::settings_scope_view;
use crate::shortcuts_view;
use crate::sidebar;
use crate::sign_in_view;
use crate::tabs_view;
use crate::text_generators_view;
use crate::theme_previews::{self, Frame};
use crate::threads_page;
use crate::tools_view;
use crate::trackers_view;
use crate::updates_view;
use crate::upkeep_view;
use crate::usage_sources_view;

/// The web app's `max-md`: in a window narrower than this the settings take all of it.
pub(crate) const STRIPPED: f32 = 768.0;
/// From this width of the part beside the threads on the list stands next to the page; with the
/// threads hidden a narrower one has room for both (`splitMinWidth` in `_chat.settings.tsx`).
const SPLIT: f32 = 1280.0;
const SPLIT_ALONE: f32 = 1024.0;
/// How wide the list is there.
const LIST: f32 = 240.0;
/// The widest the sections are, and beside the list.
pub(crate) const CONTENT: f32 = 640.0;
const WIDE: f32 = 992.0;
const WIDEST: f32 = 1120.0;
/// The room at both sides of the column.
const SIDE: f32 = 16.0;

/// The part of the window that the settings and the usage take: where it starts and how wide it is.
pub(crate) fn room(main: &Main, window: f32) -> (f32, f32) {
    if window < STRIPPED {
        return (0.0, window);
    }
    let threads = sidebar::width(main, window);
    (threads, (window - threads).max(0.0))
}

/// Whether the list of pages stands beside the page.
fn is_wide(main: &Main, window: f32) -> bool {
    let least = if main.sidebar_hidden {
        SPLIT_ALONE
    } else {
        SPLIT
    };
    window >= STRIPPED && room(main, window).1 >= least
}

/// Whether the settings or the usage lie over the list of the threads too.
pub(crate) fn covers_threads(main: &Main, window: f32) -> bool {
    main.panes_covered() && window < STRIPPED
}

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
                    main.open_settings(Page::Home);
                }
            }),
    )
}

/// `mod+f` and "/" go to the search (`_chat.settings.tsx`), from a page by way of the list. Nothing
/// happens over a list or a dialog that lies over the page, and a "/" in a field is a "/".
pub(crate) fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let held = event.mods;
    let command = held.cmd || held.ctrl;
    let find = command && !held.alt && !held.shift && crate::keys::letter(event) == Some('f');
    let slash = !command && !held.alt && !held.logo && event.key == Key::Text("/".into());
    if !find && !slash {
        return false;
    }
    let wide = app.settings_wide();
    let records = app.recording(tx).is_some();
    let Some(main) = app.main_mut() else {
        return false;
    };
    let elsewhere = tx.focused().is_some() && !tx.focus_within("settings");
    if main.settings_page().is_none()
        || main.shows_shortcut_sheet()
        || records
        || slash && tx.text_focused()
        || elsewhere
        || main.writing_in_settings()
    {
        return false;
    }
    let all = main.preferences.search.text.len();
    main.preferences.search.set_selection(0, all);
    if wide || main.settings_page() == Some(Page::Home) {
        tx.focus("settings-search", false);
    } else {
        main.open_settings(Page::Home);
        main.settings.to_search = true;
    }
    true
}

impl App {
    /// Whether the settings have their list beside the page now.
    fn settings_wide(&self) -> bool {
        let window = self.laid_out_width();
        let main = self.main().zip(window);
        main.is_some_and(|(main, window)| is_wide(main, window))
    }

    /// One step back in the settings: out of what a page shows in its own place, then to where the
    /// page was opened from, and from the list out of them (`goBack`). Beside the list a page is
    /// left with the settings.
    pub(crate) fn back_in_settings(&mut self, tx: &mut Tx) {
        self.step_back_in_settings();
        self.let_settings_go(tx);
    }

    /// The settings may have closed under the keyboard. Rune would hand it to the button nearest
    /// to them; with nothing holding it, [`away`] gives it to what wants it.
    fn let_settings_go(&self, tx: &mut Tx) {
        let closed = { self.main() }.is_some_and(|main| main.settings_page().is_none());
        if closed && tx.focus_within("settings") {
            tx.blur();
        }
    }

    fn step_back_in_settings(&mut self) {
        let wide = self.settings_wide();
        let about = self.main().and_then(Main::settings_about);
        let about = about.map(str::to_owned);
        let subject = match &about {
            Some(about) => self.screen_of_mut(about),
            None => self.main_mut(),
        };
        // Escape leaves an action's form before it leaves the page.
        if let Some(subject) = subject.filter(|page| page.page_form().is_some()) {
            subject.action_form = None;
            return;
        }
        if self.about.licenses {
            self.close_licenses();
            return;
        }
        if self.leave_provider_on() {
            return;
        }
        let in_project = |main: &Main| {
            main.settings_page() == Some(Page::Projects) && main.project_page().is_some()
        };
        let shown = match &about {
            Some(about) => self.screen_of(about),
            None => self.main(),
        };
        if shown.is_some_and(in_project) {
            self.leave_project_page_on();
            return;
        }
        let Some(main) = self.main_mut() else {
            return;
        };
        let first = |page: Page| page.parent() == Some(Page::Home);
        if wide && main.settings_page().is_some_and(first) {
            main.close_settings();
        } else {
            main.back_in_settings();
        }
    }

    /// From a provider back to the list, also on the page about another machine. Whether one was
    /// open.
    pub(crate) fn leave_provider_on(&mut self) -> bool {
        let Some(page) = self.main() else {
            return false;
        };
        if page.settings_page() != Some(Page::Providers) {
            return false;
        }
        let about = page.settings_about().map(str::to_owned);
        let subject = match &about {
            Some(about) => self.screen_of_mut(about),
            None => self.main_mut(),
        };
        let Some(subject) = subject else {
            return false;
        };
        let Some(left) = subject.shown_provider().map(str::to_owned) else {
            return false;
        };
        subject.leave_provider();
        if let Some(main) = self.main_mut() {
            main.settings.to_row = Some(format!("provider-{left}"));
        }
        true
    }
}

/// Escape clears a search, then goes a step back.
fn escape(app: &mut App, tx: &mut Tx) {
    // The list of the threads has the keyboard.
    if tx.focus_within("sidebar") {
        return;
    }
    if let Some(main) = app.main_mut()
        && !main.preferences.search.text.is_empty()
        && main.settings_page() == Some(Page::Home)
    {
        main.leave_search();
        return;
    }
    app.back_in_settings(tx);
}

/// Where the keyboard goes when a page has come: to the pane, as when it opened, or on the way
/// back to the row the page was opened with. None of its controls gets it unasked.
fn arrived(app: &mut App, page: Page, tx: &mut Tx) {
    let wide = app.settings_wide();
    let Some(main) = app.main_mut() else {
        return;
    };
    let before = main.settings.step.replace(page);
    let to_row = main.settings.to_row.take();
    if std::mem::take(&mut main.settings.to_search) {
        tx.focus("settings-search", false);
        return;
    }
    // The search's own editor has it, which has another key.
    let of_list = tx.focus_within("settings-search") || tx.focus_within("settings-list");
    if wide && of_list {
        return;
    }
    let row = before.filter(|before| page == Page::Home && before.parent() == Some(Page::Home));
    let row = row.map(|row| {
        let list = if main.preferences.searching() {
            "found-page"
        } else {
            "nav"
        };
        format!("{list}-{}", row.key())
    });
    match to_row.or(row) {
        Some(row) => tx.focus_when_shown(row, false),
        None => tx.focus("settings", false),
    }
}

/// Stands in the window while the settings do not, and gives the keyboard back to what has it
/// without them.
pub(crate) fn away() -> El {
    el().key("settings-away")
        .on_mount(|app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            if main.settings.step.take().is_some()
                // It took their place, and has the keyboard.
                && !main.covers_panes()
                && (tx.focused().is_none() || tx.focus_within("settings"))
            {
                tabs_view::focus(main, tx);
            }
        })
}

/// The settings in the main part of the window, beside the list of the threads, and what they open
/// over the whole of it.
pub fn view(app: &App, main: &Main, dark: bool, window: (f32, f32)) -> Option<[El; 2]> {
    let page = main.settings_page()?;
    let look = app.look(dark);
    let (left, across) = room(main, window.0);
    let wide = is_wide(main, window.0);
    let searching = page == Page::Home && main.preferences.searching();
    // Beside the list its place shows the first page.
    let shown = if wide && page == Page::Home && !searching {
        Page::General
    } else {
        page
    };
    let most = match shown {
        Page::Diagnostics if wide => WIDEST,
        _ if wide => WIDE,
        _ => CONTENT,
    };
    let beside = if wide { LIST } else { 0.0 };
    let column = (across - beside - 2.0 * SIDE).clamp(0.0, most);
    // The lists of the selects, which lie over the pane.
    let mut layer = Vec::new();
    // A page draws the machine it is about, which `main` is unless it says otherwise: what it
    // draws is owned by that machine below, and the pane round it stays this one's.
    let about = main.settings_about();
    let subject = about
        .and_then(|machine| app.server_screen(machine))
        .unwrap_or(main);
    // One provider stands in place of the list of them.
    let opened = (shown == Page::Providers).then(|| subject.shown_provider());
    let opened = opened.flatten();
    // Among what was found stand rows of several pages, some of them of this device.
    let of_page = |page: Page| about.filter(|_| has_picker(page) || page == shown);
    let draw = |page: Page, main: &Main, layer: &mut Vec<El>| match page {
        // The list and what was found are drawn below.
        Page::Home => col(),
        Page::General => preferences_view::general(look, app, main, layer),
        Page::Appearance => appearance(look, app, main, column, layer),
        Page::Layout => crate::layout_page_view::page(look, main, layer),
        Page::Voice => col()
            .gap(24.0)
            .children(
                main.has_microphone()
                    .then(|| crate::voice_page_view::page(look, app, main, layer)),
            )
            .children(main.has_speaker().then(|| {
                let part = crate::read_aloud_view::settings(look, app, main, layer);
                preferences_view::around(look, main, "read-aloud", part)
            })),
        Page::Providers => providers(look, main, layer),
        Page::Threads => threads_page::threads(look, app, main, column, layer),
        Page::Scheduled => scheduled_view::page(look, app, main, layer, app.now),
        Page::Chat => preferences_view::chat(look, app, main, layer),
        Page::Diffs => preferences_view::diffs(look, app, main, layer),
        Page::Keybindings => shortcuts_view::page(look, main, layer),
        Page::SnapShots => crate::snapshot_settings_view::page(look, app, main),
        Page::Browser => browser_settings_view::page(look, main, layer),
        Page::Tools => tools_view::tools(look, app, main, layer),
        Page::Projects => project_setup_view::page(look, app, main, layer),
        Page::SourceControl => trackers_view::page(look, main, layer),
        Page::Worktrees => upkeep_view::worktrees(look, app, main, layer),
        Page::Environments => crate::environments_page::page(look, app, main, column),
        Page::Connect => crate::connect_view::page(look, app, main),
        Page::Phone => crate::phone_view::page(look, app, main, column),
        Page::Access => access_view::page(look, app, main, layer),
        Page::Secrets => secrets_page_view::page(look, main),
        Page::Devices => device_settings_view::page(look, main),
        Page::Maintenance => upkeep_view::maintenance(look, app, main, layer),
        Page::Diagnostics => upkeep_view::diagnostics(look, app, main, layer),
        Page::Reports => crate::fault_reports_view::page(look, app, main, layer),
        Page::Labs => crate::labs_view::page(look, app, main, layer),
        Page::About => updates_view::page(look, app, main),
        Page::Archived => archive_view::page(look, app, main, layer),
        Page::Links => col()
            .gap(12.0)
            .child(preferences_view::around(
                look,
                main,
                "linked-environments",
                crate::linking_view::page(look, app, main),
            ))
            .children(
                crate::spread_view::settings(app, look, layer)
                    .map(|part| preferences_view::around(look, main, "load-balancing", part)),
            )
            .children(
                crate::pull_sharing_view::settings(app, look, main, layer)
                    .map(|part| preferences_view::around(look, main, "pull-request-routing", part)),
            ),
    };
    let stand = |page: Page, layer: &mut Vec<El>| {
        let about = of_page(page);
        let from = if about.is_some() { subject } else { main };
        let mut lists = Vec::new();
        let drawn = app.of_machine(about, || draw(page, from, &mut lists));
        layer.extend(lists.into_iter().map(|list| owned_by(about, list)));
        owned_by(about, drawn)
    };
    let body = if searching {
        settings_list_view::results(look, app, main, subject, |page| {
            // Of a machine that is away nothing is changed: what was found leads to its page.
            let away = settings_scope_view::away(look, app, main, page);
            away.is_none().then(|| stand(page, &mut layer))
        })
    } else if shown == Page::Home {
        settings_list_view::pages(look, app, main, None, dark)
    } else {
        let away = settings_scope_view::away(look, app, main, shown);
        away.unwrap_or_else(|| stand(shown, &mut layer))
    };
    let dialogs: Vec<El> = app.of_machine(about, || {
        let main = subject;
        (providers_view::dialogs(look, main, window).into_iter())
            .chain(usage_sources_view::dialogs(look, main))
            .chain(crate::codex_setup_view::dialog(look, main, window))
            .chain(text_generators_view::dialogs(look, main, window))
            .chain(sign_in_view::dialogs(look, main, window))
            .chain(trackers_view::question(look, main, window))
            .chain(access_view::dialogs(look, main, window))
            .chain(crate::network_view::question(look, app, window))
            .chain(tools_view::dialogs(look, main, window))
            .chain(secrets_page_view::dialogs(look, main, window))
            .chain(device_settings_view::dialogs(look, main, window))
            .chain(crate::device_settings_clouds_view::dialogs(
                look, main, window,
            ))
            .chain(
                // Its page, and the results of a search, have the switch that opens it.
                (shown == Page::SnapShots || searching)
                    .then(|| crate::snapshot_settings_view::dialog(look, app, window))
                    .flatten(),
            )
            .chain(scheduled_view::dialogs(look, app, main, window))
            .chain(task_dialogs(look, app, main, window))
            .chain(project_setup_view::dialogs(look, app, main, window))
            .collect()
    });
    let linking = app.of_machine(about, || crate::linking_view::dialog(app, subject, dark));
    // The map links any of the machines to another: the dialog is of the one that links.
    let on_map = app
        .asks_on_map(main)
        .into_iter()
        .flat_map(|(server, there)| {
            let drawn = app.drawn_in(server, || crate::linking_view::on_map(app, there, dark));
            drawn.into_iter().map(move |one| own_machine(server, one))
        });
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
    let covers = window.0 < STRIPPED;
    let search = || settings_list_view::search_field(look, main);
    let slot = |inside: El| {
        row()
            .key("settings-slot")
            .w_full()
            .max_w(most + 2.0 * SIDE)
            .px(SIDE)
            .pt(8.0)
            .h(44.0)
            .child(inside.h(36.0).w_full().items_center())
    };
    let at_top = if page == Page::Home && !wide {
        row().child(search())
    } else {
        // The search field's place on the list: what the page does as a whole.
        let name = if searching { "Settings" } else { shown.name() };
        // A provider's own name stands over it.
        let name = (wide && opened.is_none())
            .then(|| text(name).role("heading").font(TITLE).color(look.text));
        let restores = (shown == Page::General).then(|| {
            let sign = column < CONTENT;
            restore_view::button(look, app, main, sign)
        });
        row()
            .gap(8.0)
            .children(name)
            .child(el().grow(1.0))
            .children(restores)
    };
    // Over a page, and over the results, which are changed for whom the pages were about.
    let for_whom = settings_scope_view::sentence(look, app, main, shown, searching, &mut layer);
    let step = match opened {
        Some(instance) => format!("{}-{instance}", shown.key()),
        None => shown.key().to_owned(),
    };
    let content = col()
        .key("settings-content")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .items_center()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                // A page starts at its top.
                .key(format!("settings-step-{step}"))
                .w_full()
                .max_w(most + 2.0 * SIDE)
                .px(SIDE)
                .pt(8.0)
                .pb(48.0)
                .gap(16.0)
                .children(for_whom)
                .child(col().key("page-body").child(body)),
        );
    // Where the list is the page, it stands below that, and not beside what was found.
    let foot = (shown == Page::Home && !searching)
        .then(|| crate::connect_view::foot(look, app, None, window.1))
        .flatten()
        .map(|foot| {
            col()
                .key("settings-foot")
                .w_full()
                .max_w(most + 2.0 * SIDE)
                .px(SIDE)
                .child(foot)
        });
    let list = wide.then(|| {
        let current = match page {
            Page::Home if searching => None,
            Page::Home => Some(Page::General),
            page => page.parent().filter(|up| *up != Page::Home).or(Some(page)),
        };
        let current = current.unwrap_or(Page::Home);
        col()
            .key("settings-list")
            .w(LIST)
            .h_full()
            .border_sides([0.0, 1.0, 0.0, 0.0], look.line)
            .child(row().h(44.0).px(8.0).pt(8.0).child(search()))
            .child(
                col()
                    .key("settings-list-pages")
                    .grow(1.0)
                    .min_h(0.0)
                    .px(8.0)
                    .pt(8.0)
                    .pb(24.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(settings_list_view::pages(
                        look,
                        app,
                        main,
                        Some(current),
                        dark,
                    )),
            )
            .children(
                crate::connect_view::foot(look, app, Some(current), window.1)
                    .map(|foot| foot.px(8.0)),
            )
    });
    let opened_name = opened.map(|instance| {
        let mut all = settings::providers(subject.server_config()).into_iter();
        let one = all.find(|one| one.instance == instance);
        one.map_or_else(|| "Provider".to_owned(), |one| one.name)
    });
    let pane = col()
        .key("settings")
        .role("region")
        .label("Settings")
        .absolute(left, 0.0)
        .w(across)
        .h_full()
        .fill(look.panel)
        .hit()
        .focusable(true)
        .tab_index(-1)
        .on_escape(escape)
        .escape_band(crate::keys::SETTINGS)
        .child(
            el().key(match opened {
                Some(instance) => format!("settings-at-{}-{instance}", page.key()),
                None => format!("settings-at-{}", page.key()),
            })
            .on_mount(move |app: &mut App, tx: &mut Tx| arrived(app, page, tx)),
        )
        .child(header(
            look,
            app,
            main,
            page,
            opened_name.as_deref(),
            wide,
            covers,
        ))
        .child(
            row()
                .key("settings-body")
                .grow(1.0)
                .min_h(0.0)
                .w_full()
                .children(list)
                .child(
                    col()
                        .key("settings-main")
                        .grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .items_center()
                        .child(slot(at_top))
                        .children(problem)
                        .child(content)
                        .children(foot),
                ),
        );
    // By key: what appears beside the thread behind the page would else remake the page, and a
    // press made at that moment would be lost.
    let over = col()
        .key("settings-overlay")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .children(unsaved(main, left))
        .children(layer)
        .children(dialogs.into_iter().map(|dialog| owned_by(about, dialog)))
        .children(linking.into_iter().map(|one| owned_by(about, one)))
        .children(on_map)
        .children(crate::link_several_view::dialog(look, app, window));
    Some([pane, over])
}

/// Over the list of the threads while something on the page is written and not saved: a press
/// there asks before it is lost.
fn unsaved(main: &Main, wide: f32) -> Option<El> {
    main.writing_in_settings().then(|| {
        el().key("settings-unsaved")
            .label("Go to the threads")
            .absolute(0.0, 0.0)
            .w(wide)
            .h_full()
            .hit()
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.ask_to_leave_settings();
                }
            })
    })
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

/// The row over the page: its name, which leads back, and the way out.
fn header(
    look: &Look,
    app: &App,
    main: &Main,
    page: Page,
    opened: Option<&str>,
    wide: bool,
    covers: bool,
) -> El {
    // A list of its own on the page, or one that was opened from another, leads back also where
    // the list of pages stands beside it.
    let part = opened.is_some() || page.parent() != Some(Page::Home);
    let back = page != Page::Home && (!wide || part);
    let up = match opened {
        Some(_) => page,
        None => page.parent().unwrap_or(Page::Home),
    };
    let title = if back {
        let name = if wide {
            up.name()
        } else {
            opened.unwrap_or(page.name())
        };
        row()
            .key("settings-back")
            .role("button")
            .focusable(true)
            .press_on_return()
            .label(format!("Back to {}", up.name()))
            .h(28.0)
            .ml(-6.0)
            .pl(4.0)
            .pr(8.0)
            .gap(4.0)
            .radius(7.0)
            .items_center()
            .hover_fill(look.hover)
            .child(icon(&icons::CHEVRON_LEFT, 16.0).color(look.muted))
            .child(text(name).role("heading").font(TITLE).color(look.text))
            .on_press(|app: &mut App, tx: &mut Tx| app.back_in_settings(tx))
    } else {
        row().child(
            text("Settings")
                .role("heading")
                .font(TITLE)
                .color(look.text),
        )
    };
    row()
        .key("settings-head")
        .h(52.0)
        .w_full()
        .pl(if covers {
            sidebar::WINDOW_BUTTONS
        } else {
            24.0
        })
        .pr(12.0)
        .gap(8.0)
        .items_center()
        .window_drag()
        .child(title)
        .children(machine_named(look, app, main, page))
        .child(el().grow(1.0))
        .child(
            IconButton::new(&icons::CLOSE, "Close settings")
                .size(Square::Sm)
                .icon_size(14.0)
                .help("Close (Esc)")
                .build(look.paint())
                .key("close-settings")
                .press_on_return()
                .on_press(|app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.close_settings();
                    }
                    app.let_settings_go(tx);
                }),
        )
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
    IconButton::new(&icons::RESET, name)
        .size(Square::Micro)
        .icon_size(12.0)
        .help(name)
        .build(look.paint())
        .key(key)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

fn appearance(look: &Look, app: &App, main: &Main, column: f32, layer: &mut Vec<El>) -> El {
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
        .child(heading(look, "Appearance mode"))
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
    let trigger = IconButton::new(&icons::DOTS, "Light mode options")
        .size(Square::Xs)
        .icon_size(12.0)
        .build(look.paint())
        .key("light-options");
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

/// How wide the switch of a line is.
const SWITCH: f32 = 30.0;

/// A provider's line in the list (`ProviderInstanceCard` in its mode `list`): its name and
/// version, a sign when the version wants something, and its state with the reason when it wants
/// something itself. A press opens it.
fn provider_line(look: &Look, main: &Main, one: &Provider, locked: bool) -> El {
    let mut all = main.providers_said().as_array().into_iter().flatten();
    let said = all.find(|said| said["instanceId"] == one.instance.as_str());
    let progress = said.and_then(|said| {
        (main.updates.asked(&one.instance) || update::active(said))
            .then(|| update::progress(said).unwrap_or_else(|| "Starting update".to_owned()))
    });
    let advisory = said.and_then(update::advisory);
    let version = one.version.clone().map(|version| {
        text(version)
            .font(TINY.mono())
            .color(look.muted)
            .max_w(120.0)
            .truncate()
    });
    let warns = advisory.as_ref().is_some_and(|shown| shown.warns);
    let sign = advisory.as_ref().map(|shown| {
        let sign = if warns {
            icon(&icons::WARNING, 14.0).color(look.waiting)
        } else {
            icon(&icons::UPDATE, 14.0).color(look.muted)
        };
        el().key("provider-advisory")
            .size(16.0, 16.0)
            .center()
            .role("img")
            .label(shown.title.clone())
            .help(shown.title.clone())
            .child(sign)
    });
    let state = match (&progress, one.tone) {
        (Some(progress), _) => format!("Updating · {progress}"),
        (None, Tone::Plain) => one.headline.clone(),
        (None, _) => {
            [Some(&one.headline), one.detail.as_ref()]
                .into_iter()
                .flatten()
        }
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" · "),
    };
    // The way to all of the words that two lines have no room for.
    let whole = state.clone();
    let mark = dot(look, one)
        .filter(|_| progress.is_none())
        .map(|dot| row().h(16.0).items_center().child(dot));
    let mut spoken = vec![format!("Open {}", one.name)];
    spoken.extend(one.version.clone());
    spoken.extend(advisory.map(|shown| shown.title));
    spoken.push(state.clone());
    let words = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .items_start()
        .opacity(if one.enabled { 1.0 } else { 0.6 })
        .child(marked(
            look,
            main,
            one,
            agent_sign::of_agent(look, main, Some(&one.instance), &one.driver, 16.0),
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(
                            text(one.name.clone())
                                .font(TITLE)
                                .color(look.text)
                                .shrink()
                                .min_w(0.0)
                                .truncate(),
                        )
                        .children(version)
                        .children(sign),
                )
                .child(
                    row().gap(6.0).items_start().children(mark).child(
                        text(state)
                            .key("provider-state")
                            .font(TINY.lh(16.0))
                            .color(look.muted)
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap()
                            .max_lines(2),
                    ),
                ),
        );
    let (instance, driver, enabled) = (one.instance.clone(), one.driver.clone(), one.enabled);
    let switch = switch(look, one.enabled)
        .key(format!("enable-{}", one.instance))
        .label(format!("Enable {}", one.name));
    // Not `disabled`: that lets a press through, to what opens the provider.
    let switch = if locked || main.removing_provider(&one.instance) {
        switch.aria_disabled(true).opacity(0.5)
    } else {
        switch.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.enable_provider(&instance, &driver, !enabled);
            }
        })
    };
    let shown = one.instance.clone();
    let open = row()
        .key(format!("provider-{}", one.instance))
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(spoken.join(", "))
        .help(whole)
        .grow(1.0)
        .min_w(0.0)
        .min_h(72.0)
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .hover_fill(look.hover)
        .child(words)
        .child(el().w(SWITCH))
        .child(icon(&icons::CHEVRON, 14.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_provider(&shown);
            }
        });
    // Over the room that is left for it, and no part of the button: it has a press of its own.
    let switch = row()
        .pin(None, Some(0.0), Some(16.0 + 14.0 + 12.0), Some(0.0))
        .items_center()
        .child(switch);
    // Instances come and go; each line keeps its own switch.
    row()
        .key(format!("provider-line-{}", one.instance))
        .child(open)
        .child(switch)
}

/// The list of providers, or the one that is open in its place, as a step with a way back
/// (`ProviderSettingsPanel`).
fn providers(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let all = settings::providers(main.server_config());
    let locked = main.providers_read_only();
    let loaded = main.server_config().loaded();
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
    let quiet = |words: &'static str| text(words).font(SMALL).color(look.muted).wrap();
    if let Some(instance) = main.shown_provider() {
        let body = match all.iter().find(|one| one.instance == instance) {
            Some(one) => provider(look, main, one, locked, layer),
            None if !loaded => quiet("Loading…"),
            // Just added: the server lists it once it has looked at it.
            None if is_saved(main.server_config(), instance) => {
                quiet("Checking provider status").key("provider-checking")
            }
            None => quiet("This provider instance is no longer available on this device.")
                .key("provider-gone"),
        };
        return col().gap(10.0).children(limited).child(body);
    }
    let adds = loaded && !locked;
    let title = row()
        .key("providers-title")
        .items_center()
        .child(heading(look, "Providers").grow(1.0))
        .children(updates_view::update_all(look, main))
        .children(adds.then(|| providers_view::add_button(look)));
    let mut lines: Vec<El> = { all.iter() }
        .map(|one| provider_line(look, main, one, locked))
        .collect();
    if lines.is_empty() {
        let words = if loaded { "No providers" } else { "Loading…" };
        lines.push(
            row()
                .key("providers-none")
                .padding(16.0)
                .child(quiet(words)),
        );
    }
    lines.extend(adds.then(|| {
        row()
            .key("add-provider-line")
            .role("button")
            .focusable(true)
            .press_on_return()
            .label("Add provider at the end of the list")
            .px(16.0)
            .py(12.0)
            .gap(12.0)
            .items_center()
            .hover_fill(look.hover)
            .child(icon(&icons::PLUS, 16.0).color(look.muted))
            .child(text("Add provider").font(SMALL).color(look.muted))
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_add_provider();
                }
            })
    }));
    col()
        .gap(10.0)
        .child(title)
        .children(limited)
        .child(card(look, lines).key("providers"))
        .children(loaded.then(|| {
            let part = usage_sources_view::section(look, main);
            preferences_view::around(look, main, "usage-providers", part)
        }))
        .children(text_generators_view::section(look, main, layer))
        .children(loaded.then(|| upkeep_view::providers_advanced(look, main, layer)))
}

/// Everything of one provider.
fn provider(look: &Look, main: &Main, one: &Provider, locked: bool, layer: &mut Vec<El>) -> El {
    col()
        .key("provider-body")
        .min_w(0.0)
        .gap(12.0)
        .child(detail(look, main, one))
        // Not even asked for where it is not shown: its open list would be drawn without it.
        .children(
            (!locked)
                .then(|| sign_in_view::account(look, main, &one.instance, layer))
                .flatten(),
        )
        .children(updates_view::provider(look, main, &one.instance))
        .children(held(
            providers_view::sections(look, main, layer, one),
            locked,
        ))
        // Not held: favourites, order and what the picker shows are settings.
        .children(crate::provider_models_view::section(look, main, layer, one))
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
