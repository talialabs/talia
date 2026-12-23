//! The settings page: a sheet over the window, as the web app's, with the sections this app has, and
//! the row at the sidebar's bottom that opens it.

use rune::{Color, El, Icon, ScrollSpec, col, el, icon, row, text};
use rune_kit::{Select, SelectOption};
use serde_json::json;
use talia_native_client::catalog::{self, Catalog, MODES, chosen};
use talia_native_client::settings::{self, Appearance, Provider, Tone};
use talia_native_client::wire::ModelSelection;

use crate::access_view;
use crate::alerts_view;
use crate::app::settings::{Choice, Page};
use crate::app::{App, Main};
use crate::archive_view;
use crate::choose::access_sign;
use crate::dictation_view;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::preferences_view;
use crate::project_setup_view;
use crate::providers_view;
use crate::release_view;
use crate::schedule_form_view;
use crate::scheduled_view;
use crate::secrets_page_view;
use crate::shortcuts_view;
use crate::sign_in_view;
use crate::tools_view;
use crate::trackers_view;
use crate::updates_view;
use crate::upkeep_view;

const NAV: f32 = 230.0;
/// The widest the sections are.
const CONTENT: f32 = 640.0;

/// The pages in the web app's order, under its headings (`settingsSearch.ts`). Where the web app
/// hides the heading it is empty here.
const GROUPS: &[(&str, &[(Page, &Icon)])] = &[
    (
        "",
        &[
            (Page::General, &icons::SETTINGS),
            (Page::Appearance, &icons::PALETTE),
            (Page::Voice, &icons::MIC),
            (Page::Chat, &icons::THREADS),
            (Page::Diffs, &icons::FILE_CHANGED),
            (Page::Keybindings, &icons::KEYBOARD),
        ],
    ),
    (
        "Agents",
        &[
            (Page::Providers, &icons::AGENT),
            (Page::Tools, &icons::PLUG),
            (Page::Threads, &icons::THREADS),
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
            (Page::Access, &icons::SHIELD),
            (Page::Links, &icons::SERVER),
            (Page::Secrets, &icons::KEY),
        ],
    ),
    (
        "",
        &[
            (Page::Maintenance, &icons::HAMMER),
            (Page::Diagnostics, &icons::CHART),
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
                    main.open_settings(Page::Appearance);
                }
            }),
    )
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
    // The lists of the selects, which lie over the sheet.
    let mut layer = Vec::new();
    let body = match page {
        Page::General => alerts_view::settings(look, app, main, &mut layer),
        Page::Appearance => appearance(look, app, main, &mut layer),
        Page::Voice => col()
            .gap(24.0)
            .children(
                main.has_microphone()
                    .then(|| dictation_view::page(look, main, &mut layer)),
            )
            .children(
                main.has_speaker()
                    .then(|| crate::read_aloud_view::settings(look, main, &mut layer)),
            ),
        Page::Providers => providers(look, main, &mut layer),
        Page::Threads => threads(look, main, &mut layer),
        Page::Scheduled => scheduled_view::page(look, main, &mut layer, app.now),
        Page::Chat => preferences_view::chat(look, app, main, &mut layer),
        Page::Diffs => preferences_view::diffs(look, app, main, &mut layer),
        Page::Keybindings => shortcuts_view::page(look, app, main, &mut layer),
        Page::Tools => tools_view::tools(look, app, main, &mut layer),
        Page::Projects => project_setup_view::page(look, app, main, &mut layer),
        Page::SourceControl => trackers_view::page(look, main),
        Page::Worktrees => upkeep_view::worktrees(look, app, main, &mut layer),
        Page::Access => access_view::page(look, app, main, &mut layer),
        Page::Secrets => secrets_page_view::page(look, main),
        Page::Maintenance => upkeep_view::maintenance(look, app, main, &mut layer),
        Page::Diagnostics => upkeep_view::diagnostics(look, app, main, &mut layer),
        Page::About => {
            let rest = updates_view::page(look, app, main, &mut layer);
            release_view::about(look, app, rest)
        }
        Page::Archived => archive_view::page(look, app, main, &mut layer),
        Page::Links => crate::linking_view::page(look, main, app.now),
    };
    let problem = main.settings_problem().map(|words| {
        text(words.to_owned())
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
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
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_settings();
            }
        })
        .child(nav(look, main, page))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .child(header(look, page))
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
                                .max_w(CONTENT + 48.0)
                                .px(24.0)
                                .pt(24.0)
                                .pb(32.0)
                                .gap(12.0)
                                .children(problem)
                                // By key: a problem appears above it.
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
            .children(providers_view::dialogs(look, main, window))
            .children(sign_in_view::dialogs(look, main, window))
            .children(trackers_view::question(look, main, window))
            .children(access_view::dialogs(look, main, window))
            .children(tools_view::dialogs(look, main, window))
            .children(secrets_page_view::dialogs(look, main, window))
            .children(scheduled_view::dialogs(look, main, window))
            .children(schedule_form_view::dialog(look, main, window, app.now))
            .children(crate::linking_view::dialog(app, main, dark)),
    )
}

fn header(look: &Look, page: Page) -> El {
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
        .child(el().grow(1.0))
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

fn nav(look: &Look, main: &Main, page: Page) -> El {
    let item = |one: Page, sign: &'static Icon| {
        let on = one == page;
        let entry = row()
            .key(format!("nav-{}", one.key()))
            .role("button")
            .focusable(true)
            .label(one.name())
            .checked(on)
            .h(32.0)
            .px(10.0)
            .gap(9.0)
            .radius(8.0)
            .items_center()
            .child(icon(sign, 15.0).color(if on { look.text } else { look.muted }))
            .child(
                text(one.name())
                    .font(TITLE)
                    .color(if on { look.text } else { look.muted }),
            )
            .on_press(move |app: &mut App| {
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
                _ => true,
            };
            let mut shown = pages
                .iter()
                .filter(|(one, _)| one.built() && offered(*one))
                .peekable();
            shown.peek()?;
            let above = (!heading.is_empty()).then(|| {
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
        .w(NAV)
        .h_full()
        .padding(12.0)
        .gap(2.0)
        .fill(look.panel)
        .border_sides([0.0, 1.0, 0.0, 0.0], look.line)
        .child(preferences_view::search_field(look, main))
        .children(match preferences_view::results(look, main) {
            Some(found) => vec![found],
            None => failing(look, main).into_iter().chain(groups).collect(),
        })
}

/// Above the pages, when agents could not start an MCP server: to where that is seen to.
fn failing(look: &Look, main: &Main) -> Option<El> {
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
        .px(10.0)
        .py(7.0)
        .gap(9.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(el().size(8.0, 8.0).radius(4.0).fill(look.waiting))
        .child(text(said).font(TINY).color(look.text).wrap().grow(1.0))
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
    col()
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .children(rows)
}

/// A setting: its name and what it means, and its control at the right.
pub(crate) fn setting(
    look: &Look,
    title: &str,
    about: &str,
    reset: Option<El>,
    control: Vec<El>,
) -> El {
    row()
        .px(16.0)
        .py(14.0)
        .gap(16.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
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
                        .wrap(),
                ),
        )
        .children(control)
}

/// The arrow that takes a setting back to what it is when never set.
fn reset(look: &Look, key: &str, name: &str, press: fn(&mut Main)) -> El {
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

/// The mock of the window on a card of the appearance's choice.
fn sketch(dark: bool, width: f32) -> El {
    let look = Look::new(dark);
    let bar = |width: f32| el().w(width).h(4.0).radius(2.0).fill(look.line);
    row()
        .w(width)
        .h(104.0)
        .fill(look.window)
        .child(
            col()
                .w(width * 0.3)
                .padding(7.0)
                .gap(6.0)
                .child(bar(width * 0.18))
                .child(bar(width * 0.14))
                .child(bar(width * 0.16)),
        )
        .child(
            col()
                .grow(1.0)
                .mt(10.0)
                .padding(9.0)
                .gap(7.0)
                .corners([8.0, 0.0, 0.0, 0.0])
                .fill(look.panel)
                .child(bar(width * 0.42))
                .child(bar(width * 0.34))
                .child(bar(width * 0.38))
                .child(el().grow(1.0))
                .child(
                    el().h(16.0)
                        .radius(5.0)
                        .fill(look.raised)
                        .border(1.0, look.line),
                ),
        )
}

fn appearance(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let current = app.appearance();
    let width = (CONTENT - 2.0 * 16.0) / 3.0;
    let choice = |one: Appearance, name: &'static str| {
        let on = current == one;
        let inner = width - 16.0;
        let preview = match one {
            Appearance::Light => sketch(false, inner),
            Appearance::Dark => sketch(true, inner),
            // Half of each, as the system may be either.
            Appearance::System => row()
                .w(inner)
                .h(104.0)
                .child(
                    col()
                        .w(inner / 2.0)
                        .h(104.0)
                        .clip_x()
                        .child(sketch(false, inner)),
                )
                .child(
                    col()
                        .w(inner / 2.0)
                        .h(104.0)
                        .clip_x()
                        .items_end()
                        .child(sketch(true, inner)),
                ),
        };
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
            .child(
                col()
                    .clip_rounded(6.0)
                    .border(1.0, look.line)
                    .child(preview),
            )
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
                .child(choice(Appearance::Light, "Light"))
                .child(choice(Appearance::Dark, "Dark")),
        );
    let modes = preferences_view::marked(look, main, "color-scheme", modes);
    col()
        .gap(10.0)
        .child(modes)
        .child(word_wrap(look, app.word_wrap()))
        .child(preferences_view::appearance(look, main, layer))
}

fn word_wrap(look: &Look, on: bool) -> El {
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text("Word wrap").font(SMALL_MEDIUM).color(look.text))
        .child(
            text("Wrap long lines in code blocks and diffs by default.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        );
    let switch = switch(look, on)
        .key("word-wrap")
        .focusable(true)
        .label("Wrap code and diffs by default")
        .on_press(move |app: &mut App| app.set_word_wrap(!on));
    row()
        .mt(14.0)
        .gap(16.0)
        .items_center()
        .justify_between()
        .child(words)
        .child(switch)
}

fn sign(driver: &str) -> &'static Icon {
    if driver == "claudeAgent" {
        &icons::CLAUDE
    } else {
        &icons::AGENT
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

fn status(look: &Look, one: &Provider) -> El {
    row()
        .gap(6.0)
        .items_center()
        .children(dot(look, one))
        .child(text(one.headline.clone()).font(TINY).color(look.muted))
}

/// The list of providers, each with its switch, and the chosen one's state.
fn providers(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let all = settings::providers(main.server_config());
    let picked = main.picked_provider();
    let picked = picked.and_then(|id| all.iter().find(|one| one.instance == id));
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
            .child(
                icon(sign(&one.driver), 16.0).color(if one.driver == "claudeAgent" {
                    look.claude
                } else {
                    look.muted
                }),
            )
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
        let switch = if main.removing_provider(&one.instance) {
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
    let list = col()
        .key("providers")
        .w(240.0)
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
        .items_center()
        .child(heading(look, "Providers").grow(1.0))
        .children(
            main.server_config()
                .loaded()
                .then(|| providers_view::add_button(look)),
        );
    col()
        .gap(10.0)
        .child(title)
        .children(empty)
        .children(picked.map(|picked| {
            row().gap(20.0).items_start().child(list).child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(12.0)
                    .children(sign_in_view::account(look, main, &picked.instance))
                    .child(detail(look, main, picked))
                    .children(providers_view::sections(look, main, layer, picked)),
            )
        }))
}

/// The web app's switch: a dark track and a light knob when on.
pub(crate) fn switch(look: &Look, on: bool) -> El {
    let track = row()
        .w(34.0)
        .h(20.0)
        .padding(2.0)
        .radius(10.0)
        .role("switch")
        .focusable(true)
        .checked(on)
        .child(el().size(16.0, 16.0).radius(8.0).fill(look.raised));
    if on {
        track.justify_end().fill(look.text)
    } else {
        track.fill(look.muted.alpha(0.3))
    }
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
    rows.extend(providers_view::name_row(look, main, one));
    let access =
        crate::usage_view::access_setting(look, main, &one.instance, &one.driver, &one.name);
    rows.extend(access.map(|row| row.key("provider-row-access")));
    col()
        .key("provider-detail")
        .gap(10.0)
        .child(
            row()
                .h(24.0)
                .gap(8.0)
                .items_center()
                .child(icon(sign(&one.driver), 16.0).color(look.muted))
                .child(
                    text(one.name.clone())
                        .font(TITLE)
                        .color(look.text)
                        .grow(1.0),
                )
                .children(providers_view::actions(look, main, one)),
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

/// The model's effort, if it has one, as a select beside the model's.
fn effort(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    catalog: &Catalog,
    (choice, key, setting): (Choice, &'static str, &'static str),
    selection: &ModelSelection,
) -> Option<El> {
    let model = catalog.model(selection)?;
    let one = model
        .traits
        .iter()
        .find(|one| one.id.to_lowercase().contains("effort"))?;
    let options = one
        .choices
        .iter()
        .enumerate()
        .map(|(index, choice)| SelectOption::new(index.to_string(), choice.label.clone()))
        .collect();
    let current = chosen(selection, one)
        .and_then(|set| one.choices.iter().position(|one| one == set))
        .map(|index| index.to_string());
    let (id, choices, selection) = (one.id.clone(), one.choices.clone(), selection.clone());
    Some(pick(
        look,
        main,
        layer,
        Pick {
            choice,
            key,
            name: "Effort",
            options,
            current,
            words: None,
            sign: None,
        },
        move |main, index| {
            let Some(value) = index.parse::<usize>().ok().and_then(|at| choices.get(at)) else {
                return;
            };
            let mut changed = selection.clone();
            catalog::set(&mut changed, &id, value.value.clone());
            main.change_settings(settings::patch_model(setting, Some(&changed)));
        },
    ))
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

fn mode_about(mode: &str) -> &'static str {
    match mode {
        "approval-required" => "Ask before commands and file changes.",
        "auto-accept-edits" => "Auto-approve edits, ask before other actions.",
        "auto" => "Supported providers approve routine actions; others still ask.",
        _ => "Allow commands and edits without prompts.",
    }
}

/// The sign of the provider a model is of.
pub(crate) fn model_sign(look: &Look, main: &Main, instance: &str) -> El {
    let all = settings::providers(main.server_config());
    let driver = all
        .iter()
        .find(|one| one.instance == instance)
        .map_or("", |one| one.driver.as_str());
    let color = if driver == "claudeAgent" {
        look.claude
    } else {
        look.muted
    };
    icon(sign(driver), 14.0).color(color)
}

fn model_row(look: &Look, main: &Main, layer: &mut Vec<El>, catalog: &Catalog) -> El {
    let defaults = settings::defaults(main.server_config());
    let about = if defaults.model.is_none() {
        "Default model for new threads, selected automatically. Projects can override it."
    } else {
        "Default model for new threads. Projects can override it."
    };
    let back = defaults.model.is_some().then(|| {
        reset(
            look,
            "reset-model",
            "Reset default model to default",
            |main| {
                main.change_settings(settings::patch_model("defaultModelSelection", None));
            },
        )
    });
    let mut controls = Vec::new();
    if let Some(selection) = &defaults.effective {
        let current = selection.clone();
        controls.push(pick(
            look,
            main,
            layer,
            Pick {
                choice: Choice::Model,
                key: "default-model",
                name: "Default model",
                options: models(main, catalog),
                current: Some(model_id(&selection.instance_id, &selection.model)),
                words: catalog.model(selection).map(|model| model.short.clone()),
                sign: Some(model_sign(look, main, &selection.instance_id)),
            },
            move |main, id| {
                if let Some(model) = picked(id, Some(&current)) {
                    main.change_settings(settings::patch_model(
                        "defaultModelSelection",
                        Some(&model),
                    ));
                }
            },
        ));
        controls.extend(effort(
            look,
            main,
            layer,
            catalog,
            (Choice::Effort, "default-effort", "defaultModelSelection"),
            selection,
        ));
    } else {
        controls.push(text("No providers available").font(SMALL).color(look.muted));
    }
    preferences_view::marked(
        look,
        main,
        "default-model",
        setting(look, "Model", about, back, controls),
    )
}

fn fallback_row(look: &Look, main: &Main, layer: &mut Vec<El>, catalog: &Catalog) -> El {
    let defaults = settings::defaults(main.server_config());
    let back = defaults.fallback.is_some().then(|| {
        reset(
            look,
            "reset-fallback",
            "Reset fallback model to default",
            |main| {
                main.change_settings(settings::patch_model("fallbackModelSelection", None));
            },
        )
    });
    let current = defaults.fallback.clone();
    let words = current.as_ref().map_or_else(
        || Some("None".to_owned()),
        |one| catalog.model(one).map(|model| model.short.clone()),
    );
    let mut controls = vec![pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Fallback,
            key: "fallback-model",
            name: "Fallback model",
            options: models(main, catalog),
            current: current
                .as_ref()
                .map(|one| model_id(&one.instance_id, &one.model)),
            words,
            sign: current
                .as_ref()
                .map(|one| model_sign(look, main, &one.instance_id)),
        },
        move |main, id| {
            if let Some(model) = picked(id, current.as_ref()) {
                main.change_settings(settings::patch_model(
                    "fallbackModelSelection",
                    Some(&model),
                ));
            }
        },
    )];
    if let Some(selection) = &defaults.fallback {
        controls.extend(effort(
            look,
            main,
            layer,
            catalog,
            (
                Choice::FallbackEffort,
                "fallback-effort",
                "fallbackModelSelection",
            ),
            selection,
        ));
    }
    let row = setting(
        look,
        "Fallback model",
        "Used for new threads when the default model's provider is out of usage.",
        back,
        controls,
    );
    preferences_view::marked(look, main, "fallback-model", row)
}

/// What new threads start with.
fn threads(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    if !main.server_config().loaded() {
        return text("Loading…").font(SMALL).color(look.muted);
    }
    let catalog = main.server_config().catalog();
    let defaults = settings::defaults(main.server_config());
    let model = model_row(look, main, layer, &catalog);
    let fallback = fallback_row(look, main, layer, &catalog);

    let access = defaults.access.clone();
    let access_back = (access != settings::DEFAULT_ACCESS).then(|| {
        reset(
            look,
            "reset-access",
            "Reset default permissions to default",
            |main| {
                main.change_settings(settings::patch(
                    "defaultRuntimeMode",
                    json!(settings::DEFAULT_ACCESS),
                ));
            },
        )
    });
    let modes = MODES
        .iter()
        .map(|(mode, words)| SelectOption::new(*mode, *words).detail(mode_about(mode)))
        .collect();
    let permissions = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Access,
            key: "default-access",
            name: "Default permissions",
            options: modes,
            sign: Some(icon(access_sign(&access), 14.0).color(look.muted)),
            current: Some(access),
            words: None,
        },
        |main, mode| {
            main.change_settings(settings::patch("defaultRuntimeMode", json!(mode)));
        },
    );

    let workspace_back = defaults.workspace.is_some().then(|| {
        reset(
            look,
            "reset-workspace",
            "Reset default workspace to default",
            |main| {
                main.change_settings(settings::patch("defaultThreadEnvMode", json!(null)));
            },
        )
    });
    let place = defaults.workspace.unwrap_or_else(|| "local".to_owned());
    let workspace = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Workspace,
            key: "default-workspace",
            name: "Default workspace",
            options: vec![
                SelectOption::new("local", "Current checkout"),
                SelectOption::new("worktree", "New worktree"),
            ],
            sign: Some(
                icon(
                    if place == "worktree" {
                        &icons::BRANCH
                    } else {
                        &icons::FOLDER
                    },
                    14.0,
                )
                .color(look.muted),
            ),
            current: Some(place),
            words: None,
        },
        |main, mode| {
            main.change_settings(settings::patch("defaultThreadEnvMode", json!(mode)));
        },
    );

    col()
        .gap(10.0)
        .child(heading(look, "New threads"))
        .child(card(
            look,
            vec![
                model,
                fallback,
                preferences_view::marked(
                    look,
                    main,
                    "default-permissions",
                    setting(
                        look,
                        "Permissions",
                        "Default permissions for new threads. Projects can override them.",
                        access_back,
                        vec![permissions],
                    ),
                ),
                preferences_view::marked(
                    look,
                    main,
                    // The web app's id of the workspace row.
                    "new-threads",
                    setting(
                        look,
                        "Workspace",
                        "Where new threads start, unless overridden by the project or t3.json.",
                        workspace_back,
                        vec![workspace],
                    ),
                ),
                start_from_remote_row(look, main),
            ],
        ))
}

/// Whether a new worktree starts from the remote. The web app has it on Worktrees, under
/// "Creation" (`WorktreesSettings.tsx`); it can move there with that page.
pub(crate) fn start_from_remote_row(look: &Look, main: &Main) -> El {
    const KEY: &str = "newWorktreesStartFromOrigin";
    let on = settings::defaults(main.server_config()).from_origin;
    let back = (!on).then(|| {
        reset(
            look,
            "reset-start-from-origin",
            "Reset new worktrees start from remote to default",
            |main| main.change_settings(settings::patch(KEY, json!(true))),
        )
    });
    let control = switch(look, on)
        .key("start-from-origin")
        .label("Start new worktrees from remote by default")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.change_settings(settings::patch(KEY, json!(!on)));
            }
        });
    preferences_view::marked(
        look,
        main,
        "start-from-origin",
        setting(
            look,
            "Start from remote",
            "Uses the latest commit of the base branch’s tracked remote branch, even if its name \
             differs. Otherwise uses the same-named branch on origin. Uses your local branch if \
             that remote branch is missing.",
            back,
            vec![control],
        ),
    )
}
