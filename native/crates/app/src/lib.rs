//! The app as a library, so that the tests can drive it without a window.
//!
//! - [`app`] is the state and all that changes it. The other modules only draw.
//! - [`sidebar`], [`thread`] with [`rows`] and [`composer`], and [`pairing`] are the parts of the
//!   window; [`printed`], [`approval`] and [`ask`] draw what a row or the field opens into.
//! - [`look`] has the colours and the type; [`keys`] what a key does outside a control.
//! - [`scenes`] fills the state with made-up data, for pictures.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rune::{
    App as Host, AppSpec, ClockChangeKind, Cx, El, PointerEvent, PowerEvent, Titlebar, Tx, col, el,
    row,
};
use talia_native_client::first_run::{self, Local};
use talia_native_client::time::Millis;
use talia_native_client::{Store, Wake};

mod about_view;
mod access_extras_view;
mod access_scenes;
mod access_view;
mod acp_registry_view;
pub mod action_scenes;
mod action_view;
pub mod actions;
pub mod actions_scenes;
pub mod add_project;
mod agent_sign;
mod alerts_scenes;
mod alerts_view;
mod annotation_card;
mod answer;
pub mod app;
mod appearance_scenes;
mod appearance_view;
pub mod approval;
pub mod archive_scenes;
mod archive_view;
pub mod ask;
pub mod attached_view;
pub mod attachments;
pub mod background_scenes;
pub mod background_view;
mod banners_view;
mod beside_scenes;
mod beside_view;
mod branch_menu_view;
mod broadcast_scenes;
mod broadcast_view;
mod browse_scenes;
mod browse_view;
mod browser_extras;
mod browser_extras_more;
pub mod browser_extras_scenes;
mod browser_float_scenes;
mod browser_float_view;
mod browser_here_view;
mod browser_import_scenes;
mod browser_import_view;
pub mod browser_mark_scenes;
mod browser_mark_view;
mod browser_record_paint;
mod browser_record_scenes;
pub mod browser_scenes;
mod browser_settings_scenes;
mod browser_settings_view;
mod browser_style_scenes;
mod browser_style_view;
mod browser_view;
mod callouts;
pub mod choose;
pub mod clipboard;
pub mod clips;
mod clone_banner;
mod code_blocks_scenes;
mod code_blocks_view;
mod code_colours;
pub mod codex_setup_scenes;
mod codex_setup_view;
pub mod comment_help_scenes;
mod comment_help_view;
pub mod compaction;
pub mod composer;
pub mod connect_devices_scenes;
mod connect_requests_scenes;
mod connect_requests_view;
mod connect_scenes;
mod connect_setup_scenes;
mod connect_setup_view;
pub mod connect_switch_scenes;
mod connect_view;
mod connection_details_view;
mod context_handoff_view;
mod corner_view;
mod delete_dialog;
mod deliveries_view;
mod details_card_scenes;
mod details_card_view;
mod device_settings_clouds_view;
mod device_settings_scenes;
mod device_settings_view;
mod devices_fold_view;
pub mod devices_scenes;
pub mod devices_tools_scenes;
mod devices_tools_view;
mod devices_view;
mod dialogs;
pub mod dictation_scenes;
mod dictation_view;
mod diff_base;
mod diff_comments;
mod diff_panel;
pub mod diff_scenes;
mod diff_stat;
mod diff_tree;
pub mod documents;
pub mod documents_scenes;
mod draft_heading_view;
mod drafts_view;
mod drag_scenes;
mod drag_view;
pub mod draw;
mod draw_view;
pub mod environments;
mod environments_page;
mod events_scenes;
mod events_view;
mod everything_view;
mod everywhere_scenes;
pub mod failed;
pub mod fault_reports_scenes;
mod fault_reports_view;
mod favicons_scenes;
pub mod field;
mod file_icons;
mod file_tools_scenes;
mod file_tools_view;
mod file_view;
mod find_scenes;
pub mod find_view;
mod first_run_scenes;
mod first_run_view;
mod floats;
mod folders_scenes;
mod folders_view;
mod forge_signs;
mod forges_scenes;
mod forks_scenes;
mod forks_view;
#[cfg(feature = "tooling")]
mod frame_costs;
pub mod front;
pub mod git_actions;
mod glance_card_view;
mod glance_scenes;
mod glance_view;
mod group_box;
mod group_icon_view;
pub mod guest_share_scenes;
mod guest_share_view;
mod handoff_card;
mod handoff_link_view;
mod handoff_request_scenes;
mod handoff_scenes;
mod handoff_view;
pub mod html_scenes;
pub mod html_view;
pub mod icons;
mod issue_links_scenes;
pub mod issue_links_view;
pub mod issues_scenes;
pub mod issues_view;
pub mod keyboard_view;
pub mod keys;
pub mod kit;
mod labs_view;
mod late;
pub mod late_others_scenes;
pub mod late_places_scenes;
mod late_scenes;
mod layout_editor_view;
mod layout_page_view;
mod left;
pub mod limits;
mod limits_panel_view;
mod line_stays;
mod link_card;
mod link_level_view;
mod link_menu_view;
mod link_scenes;
mod link_several_view;
mod linked_scenes;
mod linked_view;
mod linking_view;
mod links_scenes;
mod links_view;
mod list_page_view;
mod list_row_view;
pub mod live_html_view;
mod logo;
pub mod look;
mod low_limits_view;
mod machine_menu_view;
mod machines_map_scenes;
mod machines_map_view;
mod many_scenes;
mod many_view;
mod mcp_apps_view;
pub mod mcp_frame_scenes;
mod mcp_frame_view;
mod mcp_sign_in_card;
mod mcp_sign_in_scenes;
mod media;
pub mod mentions;
pub mod menu;
mod meter_scenes;
pub mod microphone;
mod missing_folder_view;
mod model_editor_view;
mod model_options_view;
mod model_picker_scenes;
pub mod model_picker_view;
mod model_place_scenes;
mod model_place_view;
mod motion_preview;
mod native_work_view;
pub mod navigate_scenes;
pub mod navigate_view;
mod navigation_entries_view;
mod network_view;
pub mod new_thread;
mod no_preview_view;
mod notices_over_view;
mod notices_scenes;
mod notices_view;
mod offline_scenes;
mod offline_view;
mod opened;
mod outside_scenes;
mod outside_view;
mod own_page_view;
pub mod page;
mod page_look;
pub mod pages_view;
pub mod pairing;
mod palette_scenes;
pub mod palette_view;
mod pane_view;
pub mod panel;
mod panes_scenes;
mod pasted_scenes;
mod pasted_view;
pub mod pdf;
pub mod pdf_scenes;
mod pdf_view;
mod phone_scenes;
mod phone_view;
mod pill_scenes;
mod pill_view;
mod pin_view;
pub mod plan;
pub mod player_scenes;
mod player_view;
mod preferences_scenes;
mod preferences_view;
mod pressed_words;
mod pressure_view;
pub mod printed;
mod project_icons_scenes;
mod project_mark;
pub mod project_menu;
mod project_setup_scenes;
mod project_setup_view;
mod prose;
mod provider_models_view;
mod providers_scenes;
mod providers_view;
mod publish_scenes;
mod publish_view;
pub mod pull_artifacts_scenes;
mod pull_artifacts_view;
mod pull_ask_view;
pub mod pull_branch_scenes;
mod pull_branch_view;
pub mod pull_checks_scenes;
mod pull_checks_view;
pub mod pull_code_rows_scenes;
pub mod pull_code_scenes;
mod pull_code_view;
pub mod pull_comment_scenes;
mod pull_comment_view;
mod pull_description_view;
mod pull_edit_view;
mod pull_guide_lines_view;
pub mod pull_guide_scenes;
mod pull_guide_view;
pub mod pull_head_scenes;
mod pull_head_view;
mod pull_lines_view;
pub mod pull_list_rest_scenes;
mod pull_list_rest_view;
pub mod pull_media_scenes;
mod pull_media_view;
mod pull_need_view;
pub mod pull_review_scenes;
pub mod pull_review_view;
mod pull_sharing_view;
pub mod pull_stack_scenes;
mod pull_stack_view;
pub mod pull_talk_list_scenes;
mod pull_talk_list_view;
mod pull_talk_view;
pub mod pull_timeline_scenes;
mod pull_timeline_view;
pub mod pulls_empty_scenes;
mod pulls_empty_view;
pub mod pulls_scenes;
mod pulls_stack_view;
pub mod pulls_view;
mod pullwork_scenes;
mod pullwork_view;
mod queue_view;
mod quotes_scenes;
pub mod quotes_view;
mod raw_audio_scenes;
mod raw_audio_view;
pub mod read_aloud_scenes;
mod read_aloud_view;
mod readable_error_view;
mod recent_scenes;
mod recent_view;
mod recording_view;
mod release_scenes;
mod release_view;
mod rename_view;
mod reply_view;
pub mod report_box_scenes;
mod report_box_view;
pub mod rest_scenes;
mod restore_view;
pub mod rewind_scenes;
mod rewind_view;
mod routes_view;
mod row_layout_view;
mod row_menu;
mod row_samples_view;
pub mod rows;
mod saved_views_view;
pub mod scenes;
mod schedule_form_view;
pub mod scheduled_scenes;
mod scheduled_view;
pub mod scroll_scenes;
mod second_machine_view;
mod secret_card;
pub mod secret_scenes;
mod secret_source_view;
mod secrets_page_scenes;
mod secrets_page_view;
mod select_all;
mod server_themes_scenes;
mod sessions_view;
mod settings_list_view;
pub mod settings_page;
pub mod settings_scenes;
mod settings_scope_view;
mod setup_card;
pub mod sheets;
pub mod sheets_scenes;
mod shop_list;
mod short_list;
mod short_list_scenes;
mod shortcut_sheet_view;
mod shortcuts_scenes;
mod shortcuts_view;
mod shortcuts_when_view;
pub mod sidebar;
mod sight;
pub mod sign_in_scenes;
mod sign_in_terminal_view;
mod sign_in_view;
pub mod slides;
pub mod slides_scenes;
mod small_menu_view;
mod snapshot_linux_view;
mod snapshot_settings_scenes;
mod snapshot_settings_view;
mod snooze_dialog;
mod snooze_options_view;
pub mod speaker;
mod speech_models_view;
mod spread_scenes;
mod spread_view;
mod ssh_many_view;
mod ssh_scenes;
mod ssh_view;
mod starts_scenes;
mod starts_view;
mod steady;
mod strip_view;
mod style_view;
pub mod subagent;
mod subagent_scenes;
mod surface_style;
pub mod surfaces;
mod tab_player_view;
mod tables;
mod tabs_scenes;
mod tabs_view;
pub mod task_line_scenes;
mod task_line_view;
pub mod terminal_scenes;
pub mod terminal_view;
mod text_generators_view;
mod theme_collections;
mod theme_previews;
mod theme_search_view;
mod themes_view;
pub mod thread;
mod thread_groups_scenes;
mod thread_groups_view;
mod thread_menu_scenes;
mod thread_menu_view;
mod thread_pulls_scenes;
pub mod thread_pulls_view;
mod threads_page;
mod threads_scenes;
mod tidy_scenes;
mod tidy_view;
mod title_light;
mod tool_call_scenes;
mod tools_scenes;
mod tools_view;
pub mod trackers_scenes;
pub mod trackers_view;
mod trackers_writing_view;
mod tree_keys;
mod turn_fold_scenes;
mod turn_fold_view;
pub mod turns_scenes;
mod updater_view;
pub mod updates_scenes;
mod updates_view;
mod upkeep_scenes;
mod upkeep_view;
mod usage_chart;
mod usage_credit_view;
mod usage_limits_view;
pub mod usage_many_scenes;
mod usage_many_view;
mod usage_model_view;
pub mod usage_rest_scenes;
mod usage_rest_view;
pub mod usage_scenes;
mod usage_segment_view;
mod usage_sources_view;
pub mod usage_view;
pub mod viewer_scenes;
mod viewer_view;
mod voice_device_view;
mod voice_engines_view;
mod voice_keys_view;
mod voice_mic_view;
mod voice_models_view;
mod voice_page_view;
mod voice_words_view;
mod waits_scenes;
mod warnings_view;
mod ways_on_scenes;
mod ways_scenes;
mod ways_view;
pub mod web_engine;
mod webhook_view;
mod window_frame_scenes;
mod window_frame_view;
#[cfg(debug_assertions)]
mod wire_contract;
#[cfg(debug_assertions)]
mod wire_guard;
pub mod workflows_scenes;
mod workflows_view;
mod writing_scenes;
mod writing_view;

use app::beside::Shown;
use app::welcome_pages::Place;
use app::{App, Main, Screen};

pub const SIZE: (f32, f32) = (1360.0, 860.0);
/// The smallest window (`MIN_MAIN_WINDOW_SIZE`). The list of threads gives way before that.
pub const LEAST_SIZE: (f32, f32) = (400.0, 360.0);

/// Sans and mono, as the web app's `--font-sans` and `--font-mono` resolve: on a Mac the system's
/// fonts, elsewhere Inter (the one built into Rune has the widths of the web app's files) and what
/// Linux has for code. Words of other widths move everything beside them (`native/looks`).
pub(crate) const FAMILIES: (&str, &str) = if cfg!(target_os = "macos") {
    ("system-ui", "ui-monospace")
} else {
    ("Inter", "Liberation Mono, ui-monospace")
};

/// The app as it starts for the user.
#[must_use]
pub fn host() -> Host<App> {
    #[cfg(target_os = "linux")]
    logo::window_icon();
    let home = home();
    let downloads = Some(home.join("Downloads"));
    let here = local_server(&home);
    host_in(Store::of_user(&home), clock, downloads, true, here)
}

/// The server on this computer, when there is a program of one.
fn local_server(home: &Path) -> Option<Local> {
    let app = std::env::current_exe().ok();
    let program = first_run::program(app.as_deref(), home)?;
    Some(Local {
        program: Some(program),
        base_dir: home.join(".talia"),
        home: home.to_owned(),
        config_home: std::env::var_os("XDG_CONFIG_HOME")
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from),
        env: None,
        first_port: None,
        first_delay: first_run::FIRST_DELAY,
    })
}

/// The app with another home and another clock.
#[must_use]
pub fn host_with(store: Store, clock: fn() -> Millis) -> Host<App> {
    host_in(store, clock, None, false, None)
}

/// `downloads`: where a file that is downloaded goes. `notify`: the system is told of threads.
fn host_in(
    store: Store,
    clock: fn() -> Millis,
    downloads: Option<PathBuf>,
    notify: bool,
    here: Option<Local>,
) -> Host<App> {
    let spec = AppSpec {
        min_size: Some(LEAST_SIZE),
        scenes: scenes::ALL,
        families: FAMILIES,
        setup: Some(app::setup),
        poll: Some(app::poll),
        on_key: Some(keys::key),
        ..AppSpec::new("talia", SIZE, || unreachable!("the state is given"), view)
    };
    let frame = store.window().frame;
    let host = Host::new_with(spec, move || {
        let mut app = App::new(store, clock);
        app.downloads = downloads;
        // As with the microphone: a picture or a test asks nothing of the internet.
        if notify {
            app.ask_site_icons_of(talia_native_client::favicons::SERVICE);
        }
        // Only the app itself, the one that also notifies, records: a picture or a test is
        // given no microphone.
        app.microphone = notify.then(|| Rc::new(microphone::open) as app::dictation::Microphone);
        app.microphones = notify.then(|| Rc::new(microphone::list) as app::dictation::Microphones);
        app.speaker = notify.then(speaker::machine);
        app.clips = notify.then(clips::machine);
        // Only the app itself, and before it has an engine that could run a page.
        if notify {
            app.settle_browser();
        }
        // Only the app itself: a test says what its connections show.
        if notify {
            app.internet.heard = talia_native_client::internet::Internet::of_this_program();
            app.internet.in_a_network = talia_native_client::transport::is_in_a_network;
        }
        app.web_engine = notify.then(web_engine::machine).flatten();
        app.sweep_pages();
        app.pages_here = notify;
        // Only the app itself: a test presses a row as soon as it is there.
        app.shift_guard = notify;
        // A test or a picture asks for nothing by itself.
        app.brings_likely = notify;
        if notify {
            app.steady = uptime;
            app.presence.idle = rune::system_idle_time;
        }
        // Only the app itself installs the command; a test says its own computer.
        app.about.computer = here.as_ref().filter(|_| notify).and_then(|here| {
            Some(app::about::Computer {
                home: here.home.clone(),
                program: here.program.clone()?,
                path: std::env::var("PATH").ok(),
                shell: std::env::var("SHELL").ok(),
            })
        });
        app.here.config = here;
        app
    })
    .on_key_capture(keyboard_view::capture)
    .on_ime(keyboard_view::composed)
    .on_key_up_capture(app::shortcuts::release)
    .on_modifiers(|app: &mut App, mods, tx| {
        app.recent_modifiers(mods, tx);
        app.hold_modifiers(mods, tx);
        let now = app.time();
        // A press may be in the pane of any server on the window.
        app.each_on_window(|app| {
            if let Some(main) = app.main_mut() {
                main.dictation_modifiers(mods, now);
                main.set_pull_speed(mods.shift && !(mods.cmd || mods.ctrl || mods.alt));
                main.alternate_held = mods.cmd || mods.ctrl;
                main.command_held = mods.cmd;
            }
            false
        });
    })
    // What may have cost a connection, or brought a server back.
    .on_visibility(App::window_seen)
    .on_power(|app: &mut App, event, tx| {
        app.presence.heard(event);
        match event {
            PowerEvent::DidWake { .. } => {
                app.woke(Wake::Slept);
                app.look_if_due(app::releases::FIRST, tx);
            }
            PowerEvent::ScreenUnlocked | PowerEvent::SessionActive => app.woke(Wake::Seen),
            PowerEvent::ScreenLocked | PowerEvent::SessionInactive | PowerEvent::WillSleep => {
                app.close_microphones();
            }
            _ => {}
        }
    })
    // A wake is told this way where the above is not (Linux): the client's clocks know it.
    .on_clock_change(|app: &mut App, kind, _| {
        if kind != ClockChangeKind::TimeZoneChanged {
            app.woke(Wake::Seen);
        }
    })
    .on_network_change(|app: &mut App, status, tx| {
        app.network_changed(status);
        app.follow_ahead(app.time(), tx);
    })
    .on_quit_request(app::quit_requested)
    .on_close_request(app::close_requested)
    .on_close(app::closing::closed)
    .on_quit(app::quit)
    .on_quit_cleanup(app::last_work::PATIENCE, app::last_work::clean_up)
    .titlebar(Titlebar::new(44.0))
    .on_placement(app::window_frame::placed)
    .on_quit_key(app::window_frame::quit_key);
    // The window comes back where and as it was left.
    let host = match frame {
        Some(frame) => host.window_placement(app::window_frame::placement(frame)),
        None => host,
    };
    // Only a Mac has a menu bar of its own here.
    let host = if cfg!(target_os = "macos") {
        let standard = host.standard_menus();
        menu::items(
            false,
            app::releases::built_as().is_some(),
            talia_native_client::shortcuts::defaults(),
        )
        .into_iter()
        .fold(standard, Host::menu_item)
    } else {
        host
    };
    // A picture of a real server waits until the server has said what there is.
    #[cfg(feature = "tooling")]
    let host = host.settle_ready(std::time::Duration::from_secs(20), loaded);
    let handle = host.handle();
    if notify {
        app::alerts::listen(handle.clone());
    }
    let menus = handle.clone();
    // Reading the session and connecting wait until there is something to look at.
    host.on_ready(move |window| {
        let system = notify.then(|| app::alerts::System::new(window.clone(), handle.clone()));
        let menus = menus.clone();
        let keys = handle.clone();
        let failed = notify.then(|| handle.clone());
        handle.update(|app, tx| {
            tx.instant();
            app.notices.system = system;
            app.snapshots = talia_native_client::snapshot::desktop().map(Into::into);
            if app.snapshots.is_some() {
                let now = std::time::SystemTime::now();
                talia_native_client::snapshot::sweep(&std::env::temp_dir(), now);
            }
            app.hotkeys = Some(app::snapshot_linux::hotkeys(app, keys));
            if cfg!(target_os = "macos") {
                app.menu_bar = Some(Box::new(move |paired, rules| {
                    // Where the menu bar cannot be changed it stays as it is.
                    let released = app::releases::built_as().is_some();
                    let _ = menus.set_menu(menu::items(paired, released, rules));
                }));
            }
            // Only the app itself starts another program and asks a service of the internet: a test
            // gives its own.
            if let Some(failed) = failed {
                app.open_connect();
                app.give_editors_here(app::open_in::system(move || {
                    failed.update(|app, _| app.link_not_opened());
                }));
            }
            app.resume();
            app.sync_snapshot_shortcut();
            app.resume_snapshot_setup();
        });
    })
}

#[cfg(feature = "tooling")]
fn loaded(app: &App) -> bool {
    app.main().is_none_or(|main| {
        let is_shown = !matches!(main.server, app::Server::Live(_))
            || main.view.shell.loaded && main.thread().is_some();
        is_shown && !main.own_pages_wait()
    })
}

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

/// Now.
#[must_use]
pub fn clock() -> Millis {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| {
        Millis::try_from(now.as_millis()).unwrap_or(Millis::MAX)
    })
}

/// Since the app began.
fn uptime() -> Millis {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    let since = BEGAN.get_or_init(Instant::now).elapsed().as_millis();
    Millis::try_from(since).unwrap_or(Millis::MAX)
}

/// The panes side by side, each with its tabs, in `room` points across, whichever server each is
/// of. `beside`: the pane whose thread has the card right of it.
fn panes(
    app: &App,
    cx: &pill_view::Frame,
    front: &Main,
    dark: bool,
    beside: Option<app::PaneId>,
    (window, room): (f32, f32),
    in_pane: &Cell<bool>,
) -> El {
    let columns = app.window_columns(front);
    let shares: f32 = columns.iter().map(|column| column.width).sum();
    let all = Columns {
        window,
        last: columns.len() - 1,
        room: room - MARGIN,
        split: front.splits(),
        // The columns grow by this, so that each share is one of them.
        grows: share(columns.len()) / shares.max(f32::EPSILON),
        in_pane,
    };
    let drawn = columns.iter().enumerate();
    let row = app.page_turns.panes(row());
    let drawn =
        drawn.flat_map(|(at, column)| all.column(app, cx, front, dark, beside, (at, column)));
    row.key("main-column")
        .on_key(left::into_card)
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .pr(MARGIN)
        .pb(MARGIN)
        .children(drawn.collect::<Vec<_>>())
}

fn share(columns: usize) -> f32 {
    f32::from(u8::try_from(columns).unwrap_or(u8::MAX))
}

/// How the columns stand on the window.
struct Columns<'a> {
    /// How wide the window is.
    window: f32,
    last: usize,
    room: f32,
    /// There is more than one pane on the window.
    split: bool,
    grows: f32,
    /// The pane in the corner has the button of the report box.
    in_pane: &'a Cell<bool>,
}

impl Columns<'_> {
    /// A column with what is between it and those beside it.
    fn beside(&self, index: usize, column: El) -> El {
        column
            .flex_basis(0.0)
            .min_w(0.0)
            .h_full()
            .pl(if index > 0 { HALF_GAP } else { 0.0 })
            .pr(if index < self.last { HALF_GAP } else { 0.0 })
    }

    fn column(
        &self,
        app: &App,
        cx: &pill_view::Frame,
        front: &Main,
        dark: bool,
        beside: Option<app::PaneId>,
        (index, column): (usize, &app::tabs::PaneColumn<Shown<'_>>),
    ) -> impl Iterator<Item = El> {
        let (last, split, grows) = (self.last, self.split, self.grows);
        let look = app.look(dark);
        let below = column.panes.len() - 1;
        let wide = self.room * column.width * grows / share(last + 1)
            - HALF_GAP * (f32::from(u8::from(index > 0)) + f32::from(u8::from(index < last)));
        let narrow = wide < NARROW;
        let panes = column
            .panes
            .iter()
            .enumerate()
            .flat_map(|(at, (pane, height))| {
                let height = *height;
                // The button of the report box is in the window's corner, beside the message field
                // of a conversation. What fills its pane ends above it.
                let corner = index == last && at == below;
                let gaps = |pane: El| {
                    pane.grow(height)
                        .flex_basis(0.0)
                        .min_h(0.0)
                        .w_full()
                        .pt(if at > 0 { HALF_GAP } else { 0.0 })
                        .pb(if at < below { HALF_GAP } else { 0.0 })
                };
                // What is between panes is the window's, whichever server they are of.
                let edge = |place: &str| (at < below).then(|| drag_view::below(look, front, place));
                let (server, main, id) = match pane {
                    Shown::Open(server, main, id) => (*server, *main, *id),
                    Shown::Closed(server, place, tab) => {
                        let closed = beside_view::closed(app, server, tab, dark);
                        let closed = gaps(col().key(format!("pane:{place}")))
                            .pb(if corner {
                                report_box_view::BELOW
                            } else if at < below {
                                HALF_GAP
                            } else {
                                0.0
                            })
                            .child(closed);
                        return [Some(closed), edge(place)];
                    }
                };
                let draw = |main: &Main| {
                    let mut fills = false;
                    let shown = if let Some(held) = main.held() {
                        fills = true;
                        tabs_view::held(app, main, dark, held, wide)
                    } else if let Some(page) = pages_view::view(app, main, dark, self.window, wide)
                    {
                        fills = true;
                        page
                    } else if main.on_new_tab() {
                        tabs_view::new_tab(app, main, dark, wide)
                    } else if let Some(draft) = main.draft_page() {
                        let beside = beside == Some(id);
                        let taken = if beside && split { panel::WIDTH } else { 0.0 };
                        let narrow = narrow || beside && split && wide - taken < NARROW;
                        // All of it stands as near to the sides as in a narrow pane.
                        main.conversation_is(0.0);
                        new_thread::view(app, cx, main, draft, dark, narrow, wide - taken)
                    } else {
                        let beside = beside == Some(id);
                        let details = if beside && split { panel::WIDTH } else { 0.0 };
                        let narrow = wide - details < NARROW;
                        main.conversation_is(wide - details);
                        thread::view(app, cx, main, dark, beside, narrow)
                    };
                    let shown = pane_view::own(id, shown.pr(0.0).pb(0.0));
                    // Alone, the card is right of the whole column; above a terminal, here. The
                    // row is there either way, so that nothing in the pane changes its place.
                    let card = (beside == Some(id) && split)
                        .then(|| panel::column(app, main, dark).pr(0.0).pb(0.0));
                    // Without a key: the scrolled place of what is in it is found by the keys from
                    // the pane on (`Main::scroll_key`).
                    let shown = row()
                        .grow(1.0)
                        .min_h(0.0)
                        .w_full()
                        .child(shown.grow(1.0).min_w(0.0))
                        .children(card.map(|card| pane_view::own(id, card).key("details-column")));
                    let shown = app.page_turns.pane(main.place(), shown);
                    let pane = gaps(col().key(main.pane_key()));
                    let (pane, button) = match corner && fills {
                        // Under what the page floats over the pane, such as an open list.
                        true => {
                            self.in_pane.set(true);
                            let button = report_box_view::button(app, look, None);
                            (pane.pb(report_box_view::BELOW), button)
                        }
                        false => (pane, None),
                    };
                    // Its place is there without it too: the row stays the second child.
                    let button = button.unwrap_or_else(|| el().absolute(0.0, 0.0));
                    let pane = pane.child(button).child(shown);
                    let pane = drag_view::pane(main, pane);
                    let pane = if split {
                        claims(pane, id)
                    } else {
                        hears_presses(pane, id)
                    };
                    [Some(pane), edge(main.place())]
                };
                let drawn = app.drawn_in(server, || main.with_pane(id, draw));
                drawn.unwrap_or_default()
            })
            .flatten();
        let drawn = self.beside(
            index,
            col()
                .key(column.key.clone())
                .grow(column.width * grows)
                .children(panes.collect::<Vec<_>>()),
        );
        let edge = (index < last).then(|| drag_view::beside(look, front, &column.id));
        [Some(drawn), edge].into_iter().flatten()
    }
}

/// In a narrower pane the choices under the message field are signs only.
const NARROW: f32 = 500.0;

/// What is between the panes and the window's edge.
const MARGIN: f32 = 8.0;

/// Half of what is between two panes.
const HALF_GAP: f32 = 4.0;

/// A press in the pane gives it the keyboard, and its server, whatever the press does. So does the
/// keyboard that comes to something in it another way.
fn claims(pane: El, id: app::PaneId) -> El {
    hears_presses(pane, id).on_focus_within_change(
        move |app: &mut App, within: bool, tx: &mut Tx| {
            // A menu gives the caret back to the pane that a press left: it goes from there. The
            // palette gives it back to the thread beside which it just opened more of it.
            if within && !pane_view::comes_back(app, id, tx) && !pane_view::is_looked_at(app, id) {
                app.keyboard_in(id, tx);
            }
        },
    )
}

/// Also the only pane hears a press in it: the keys are then for the thread that is there now,
/// not for one that went elsewhere (`App::pressed_in`).
fn hears_presses(pane: El, id: app::PaneId) -> El {
    pane.on_hover_change(move |app: &mut App, over: bool, _: &mut Tx| {
        if let Some(main) = app.main_with_mut(id) {
            main.hover_pane(id, over);
        }
    })
    .on_any_press(move |app: &mut App, _, _, tx: &mut Tx| app.pressed_in(id, tx))
}

/// The dialogs of a thread or a page. While the settings or the usage stand in the place of the
/// panes these are not drawn, whichever way was taken there: a dialog lies over everything. What
/// was typed in one waits and comes back with the panes.
fn over_the_panes(
    app: &App,
    look: &look::Look,
    main: &Main,
    dark: bool,
    cx: &mut Cx<App>,
) -> Vec<El> {
    use app::issues::IssueViews;
    use app::pulls::PullViews;

    let window = cx.window_size();
    let mut over = plan::overlays(app, main, dark);
    over.extend(quotes_view::toolbar(look, main, cx));
    over.extend(quotes_view::popover(look, main));
    over.extend(player_view::full(main));
    over.extend(diff_comments::peek(look, main));
    over.extend(annotation_card::peek(look, main));
    over.extend(html_view::dialog(app, main, dark, window));
    over.extend(mcp_frame_view::full(app, main, dark, window));
    over.extend(rewind_view::overlay(look, main));
    over.extend(saved_views_view::dialog::<IssueViews>(look, main));
    over.extend(saved_views_view::dialog::<PullViews>(look, main));
    over.extend(saved_views_view::question::<IssueViews>(look, main));
    over.extend(saved_views_view::question::<PullViews>(look, main));
    over.extend(ways_view::question(look, main, app.now));
    over.extend(issue_links_view::picker(app, main, dark));
    over.extend(workflows_view::dialogs(look, main));
    over.extend(thread_pulls_view::dialog(app, main, dark));
    over.extend(pull_edit_view::overlay(look, main).into_iter().flatten());
    over.extend(pull_checks_view::overlay(look, main).into_iter().flatten());
    over.extend(pull_head_view::review(look, main));
    over.extend(comment_help_view::overlay(look, main));
    over.extend(publish_view::dialog(app, main, dark));
    over.extend(starts_view::checkout(app, main, dark));
    over.extend(pasted_view::dialog(app, main, dark));
    over.extend(background_view::dialog(app, main, dark, window));
    over.extend(native_work_view::dialog(app, main, dark, window));
    over
}

/// Behind an open dialog the window's outermost element hears no press; this one does, so that a
/// press that closes a dialog counts as the first of a double press too ([`steady`]).
fn hears_every_press() -> El {
    el().key(front::PALETTE_PLACE)
        .absolute(0.0, 0.0)
        .modal_exempt(true)
        .on_any_press(|app: &mut App, button, at, tx: &mut Tx| {
            let place = [at.window_x, at.window_y];
            app.button_down(button, &at);
            app.hand_line_over(tx);
            app.presses
                .down(place, tx.clock(), tx.double_click_interval());
            app.rename_next = None;
            app.ssh_is_left_behind();
            keys::notes_control(place, tx);
        })
}

pub fn view(app: &App, cx: &mut Cx<App>) -> El {
    broadcast_view::frame(app);
    app.look_at_issues_anew();
    let drawn = drawn(app, cx);
    front::seen(app, &drawn);
    broadcast_view::shown(app, drawn)
}

fn drawn(app: &App, cx: &mut Cx<App>) -> El {
    // Before anything reads the window's size, which is in the app's points.
    // The interface's font size makes everything larger, as the web app's root size does.
    let zoom = app.window_frame.zoom() * app.look(false).scale;
    cx.zoom(zoom);
    cx.titlebar_height(44.0 * zoom.max(1.0));
    // Return presses the button that has the keyboard, as Space does and as in a web page.
    cx.press_on_return();
    // Nor after a question of `ssh` has gone: the rest of a password would press it.
    if app.ssh.keeps_strays() {
        cx.no_focus_rescue();
    }
    clips::can_show(cx.renderer_kind().is_gpu());
    clips::scale(cx.env().scale);
    let system_dark = cx.system_dark();
    let dark = app.dark.unwrap_or(system_dark);
    app.note_system_dark(system_dark);
    app.still.set(cx.is_reduced_motion());
    app.soft
        .set(cx.render_tier().is_some_and(rune::RenderTier::is_software));
    app.card_times.set(false);
    let look = app.look(dark);
    // The sidebar may take the other one.
    for look in &app.looks {
        look.away.set(app.away);
        look.still.set(app.still.get());
    }
    // Every `help` of this window.
    cx.help_look(talia_native_parts::tooltip::look(look.paint()));
    let main = match &app.screen {
        Screen::Pairing(form) => {
            // Nor from a machine that asks to join the account and is gone: the nearest button would
            // be another one's "Add machine".
            if app.requests_stood() && !app.can_go_back() {
                cx.no_focus_rescue();
            }
            let page = pairing::view(app, form, dark, cx.window_size().1).grow(1.0);
            let quit = window_frame_view::quit_hint(app, dark);
            // Only the outermost element is told when the window loses the keyboard.
            return col()
                // Those requests scroll with the page, under a pointer that rests.
                .on_pointer_move_local(|app: &mut App, at: PointerEvent, tx: &mut Tx| {
                    app.pointer_at(&at, tx);
                    tx.live_only();
                })
                .on_window_focus(|app: &mut App, focused, tx: &mut Tx| {
                    app.window_focus(focused);
                    tx.wake_at_unix_key(terminal_view::WAKE, app.time());
                })
                .w_full()
                .h_full()
                .child(page)
                // Else the last press on a server's screen would go on to count here.
                .child(hears_every_press())
                .children(environments::removing(app, look))
                .children(updater_view::question(app, dark))
                .children(file_tools_view::quit_dialog(app, dark))
                .children(workflows_view::parting(app, look))
                .children(ssh_view::question(app, look, cx.window_size()))
                .children(ssh_view::strays(app))
                .children(quit);
        }
        Screen::Main(main) => main,
    };
    app::news::drawing(app);
    // The Mac's alone, and in full screen they are the system's.
    if cfg!(target_os = "macos") {
        let shown = !main.window_controls_hidden() || cx.is_full_screen();
        cx.set_titlebar(Titlebar::new(44.0).controls(shown));
    }
    // Nor from a button of a question or an approval that is switched off: Rune would go to Skip or
    // to the next card's Approve, and a second press would throw away the answers given so far or
    // approve what nobody chose.
    // Nor when the last of them has just gone, answered here or on another device.
    // Nor from a card that is answered, in whichever pane it is.
    // Nor after a secret card has gone: the rest of the secret would follow into the message.
    let asked = main.is_asked() || main.secrets.takes_stray_keys() || main.link_cards.any();
    let just_asked = app.asked.replace(asked);
    // Nor within the settings or the usage: a control of the next page would have it unasked.
    // Nor when the usage has just gone: the message field has it next.
    if main.panes_covered()
        || main.usage.stood
        || pane_view::loses_focus(app)
        || app.answering.is_some()
        || app.connect_setup.open.is_some()
        || asked
        || just_asked
    {
        cx.no_focus_rescue();
    }
    // The settings, when the welcome sent the user there, lie over the app as ever.
    if let Some(welcome) = &main.first_run.welcome
        && main.settings_page().is_none()
    {
        // The button that has the keyboard goes as it is pressed: the one beside it, or on the next
        // page, would have it unasked.
        if welcome.place != Place::Agents {
            cx.no_focus_rescue();
        }
        let page = first_run_view::welcome(app, main, welcome, dark, cx.window_size()).grow(1.0);
        return (col().w_full().h_full().child(page))
            .on_pointer_move_local(|app: &mut App, at: PointerEvent, tx: &mut Tx| {
                app.pointer_at(&at, tx);
                tx.live_only();
            })
            .child(hears_every_press())
            .children(connect_setup_view::dialog(app, dark))
            .on_window_focus(|app: &mut App, focused, tx: &mut Tx| {
                app.window_focus(focused);
                tx.wake_at_unix_key(terminal_view::WAKE, app.time());
            })
            // The microphone is as open here as anywhere.
            .children(dictation_view::away(app.look(dark), main))
            .children(updater_view::question(app, dark))
            .children(file_tools_view::quit_dialog(app, dark))
            .children(workflows_view::parting(app, look))
            .children(window_frame_view::quit_hint(app, dark));
    }
    let width = cx.window_size().0;
    for (_, each) in app.on_screen(main) {
        each.drawn_in(width);
    }
    let columns = app.window_columns(main);
    app.page_turns.drawing(app, main, &columns);
    // The pane in the window's corner.
    let corner = columns.last().and_then(|column| column.panes.first());
    let corner = corner.map(|(pane, _)| pane.clone());
    let start = columns.first().and_then(|column| column.panes.first());
    let start = start.map(|(pane, _)| pane.clone());
    let low = sidebar::is_low(main, width);
    // The card stands beside its conversation, above a terminal that is under it. Side by side,
    // or in a narrow window, it opens over them and the message field has the branch. It is that
    // of the server with the keyboard, and its button is in the window's corner.
    let talk = main.card_pane();
    let inline = columns.len() == 1 && width >= panel::FITS;
    let hidden = talk.and_then(|pane| main.with_pane(pane, Main::details_hidden));
    let hidden = hidden.unwrap_or_else(|| main.details_hidden());
    for (server, each) in app.on_screen(main) {
        each.drawn_still(cx.is_reduced_motion());
        each.card_inline.set(inline);
        // Where the card has no column of its own, the buttons lie over the last strip's end.
        let column = inline && !hidden && talk.is_some();
        let has_corner = matches!(&corner, Some(Shown::Open(of, ..)) if *of == server);
        let room = if has_corner && !column {
            corner_view::room(main)
        } else {
            0.0
        };
        each.corner_room.set(room);
        let has_start = matches!(&start, Some(Shown::Open(of, ..)) if *of == server);
        each.rail_room.set(if low && has_start {
            sidebar::low_end(main) - sidebar::LOW_EDGE
        } else {
            0.0
        });
    }
    let beside = talk.filter(|_| inline && !hidden);
    let details = beside.is_some();
    let alone = main.is_alone();
    let taken = if details && alone { panel::WIDTH } else { 0.0 };
    let room = width - sidebar::width(main, width) - taken;
    let shared = std::cell::RefCell::new(&mut *cx);
    let in_pane = Cell::new(false);
    let thread = panes(app, &shared, main, dark, beside, (width, room), &in_pane);
    let card = |talk| {
        let drawn = main.with_pane(talk, |main| panel::column(app, main, dark));
        drawn.map(|drawn| pane_view::own(talk, drawn).key("details-column"))
    };
    let card = beside.filter(|_| alone).and_then(card);
    let card = app.page_turns.details("details-column", card);
    let floating = talk.filter(|_| !inline).and_then(|talk| {
        let drawn = main.with_pane(talk, |main| {
            (main.card_floats()).then(|| panel::floating(app, main, dark, cx.window_size()))
        });
        let [behind, shown] = drawn.flatten()?;
        Some([behind, claims(pane_view::own(talk, shown), talk)])
    });
    let expanded = if inline { details } else { floating.is_some() };
    let mut menus = Vec::new();
    row_menu::view(app, main, dark, &mut menus);
    thread_groups_view::menus(app, main, dark, &mut menus);
    folders_view::menus(app, main, dark, &mut menus);
    // The menus of the pages, whose presses are of the pane each belongs to.
    for pane in main.panes() {
        let mut browser = Vec::new();
        main.with_pane(pane, |main| {
            browser_extras_more::menus(app, main, dark, &mut browser);
            pages_view::panel_menu(app, main, dark, &mut browser);
            pulls_stack_view::overlays(app, main, dark, &mut browser);
            pull_list_rest_view::row_menu(app, main, dark, &mut browser);
            pull_head_view::menus(app, main, dark, &mut browser);
            browser_style_view::menus(app, main, dark, &mut browser);
            approval::menus(app, main, dark, &mut browser);
        });
        menus.extend(browser.into_iter().map(|menu| pane_view::own(pane, menu)));
    }
    drafts_view::menu(app, main, dark, &mut menus);
    details_card_view::menu(app, main, dark, cx.window_size(), &mut menus);
    tabs_view::menu(app, main, dark, &mut menus);
    thread_pulls_view::menus(app, main, dark, &mut menus);
    code_blocks_view::layers(app, main, dark, &mut menus);
    links_view::card(app, main, dark, &mut menus);
    glance_card_view::view(app, main, dark, &mut menus);
    link_menu_view::view(app, main, dark, &mut menus);
    short_list::top::menu(app, main, dark, &mut menus);
    small_menu_view::view(app, main, dark, &mut menus);
    browse_view::menu(app, main, dark, &mut menus);
    browse_view::head_menu(app, main, dark, &mut menus);
    handoff_card::menu(app, main, dark, &mut menus);
    pasted_view::layers(app, main, dark, &mut menus);
    machine_menu_view::layers(app, main, dark, &mut menus);
    // The card's own menu, whose press is of the pane the card is of.
    if let Some(talk) = talk.filter(|_| expanded) {
        let mut card = Vec::new();
        main.with_pane(talk, |main| {
            forks_view::lineage_menu(app, main, dark, &mut card);
        });
        menus.extend(card.into_iter().map(|menu| pane_view::own(talk, menu)));
    }
    if expanded {
        issue_links_view::hover_card(app, main, dark, &mut menus);
    }
    let mut questions = Vec::new();
    delete_dialog::view(app, main, dark, &mut questions);
    rename_view::dialog(app, dark, &mut questions);
    pull_stack_view::dialog(app, main, dark, &mut questions);
    restore_view::question(app, main, dark, &mut questions);
    // The page of a project may be about another server.
    let about = main.settings_about();
    let subject = about.map_or(Some(&**main), |about| app.screen_of(about));
    let of_page = |drawn: El| match about {
        Some(about) => pane_view::own_machine(about, drawn),
        None => drawn,
    };
    if let Some(subject) = subject {
        let mut asked = Vec::new();
        app.of_machine(about, || actions::question(app, subject, dark, &mut asked));
        questions.extend(asked.into_iter().map(of_page));
    }
    snooze_dialog::view(app, main, dark, &mut questions);
    guest_share_view::dialog(app, main, dark, &mut questions);
    updates_view::dialog(app, main, dark, &mut questions);
    mcp_sign_in_card::dialog(app, main, dark, &mut questions);
    link_card::dialog(app, main, dark, &mut questions);
    many_view::question(app, main, dark, &mut questions);
    starts_view::dialog(app, main, dark, &mut questions);
    thread_groups_view::dialog(app, main, dark, cx.window_size(), &mut questions);
    questions.extend(everything_view::window(app, dark));
    questions.extend(connect_setup_view::dialog(app, dark));
    questions.extend(connect_requests_view::question(app, dark));
    questions.extend(environments::removing(app, look));
    questions.extend(environments::switching_off(app, look));
    questions.extend(routes_view::removing(app, look));
    questions.extend(updater_view::question(app, dark));
    questions.extend(file_tools_view::quit_dialog(app, dark));
    let removing = subject
        .and_then(|main| app.of_machine(about, || project_menu::dialog(look, app, main)))
        .map(of_page);
    // The settings, and the usage, stand in the place of the thread: what they cover is drawn and
    // does nothing.
    let settings = settings_page::view(app, main, dark, cx.window_size());
    let usage = pages_view::in_their_place(app, main, dark, cx.window_size());
    let covered = settings.is_some() || usage.is_some();
    // It goes by itself with what it was opened over, which may be the settings.
    let mut viewer = viewer_view::view(look, main, cx.window_size());
    let over_all = main.viewer_covers_all();
    let under = |drawn: El| if covered { drawn.inert() } else { drawn };
    let threads = sidebar::view(app, main, app.chrome_dark(dark), width);
    let threads =
        if covered && main.writing_in_settings() || settings_page::covers_threads(main, width) {
            threads.inert()
        } else {
            threads
        };
    let window = drag_view::takes_rows(row());
    // News of the threads move their list, and nothing the pointer may be over.
    let window = app.news.places.window(window);
    window
        // A press anywhere is the person's own: what it moves in the list takes a press at once.
        .on_any_press(|app: &mut App, _, at: PointerEvent, tx: &mut Tx| {
            let (clock, interval) = (tx.clock(), tx.double_click_interval());
            let point = [at.window_x, at.window_y];
            app.pointer.pressed(point, clock, interval, at.touch());
            // What glides stops under it.
            tx.request_poll();
            app.low_limit_room.pressed(point[0], app.time());
            app.let_files_go();
            if let Some(main) = app.main() {
                main.own_input();
            }
        })
        .on_pointer_move_local(|app: &mut App, at: PointerEvent, tx: &mut Tx| {
            app.pointer.moved([at.window_x, at.window_y]);
            if !at.pressing && app.pointer.up() {
                // What it held up goes on.
                tx.request_poll();
            }
            app.pointer_at(&at, tx);
            let list = app
                .low_limit_room
                .pointed(at.window_x, at.pressing, app.time());
            if !(app.let_files_go() | list) {
                tx.live_only();
            }
        })
        .on_window_focus(|app: &mut App, focused, tx: &mut Tx| {
            app.window_focus(focused);
            if !focused {
                app.pointer.up();
                app.button_up(tx);
                if let Some(main) = app.main_mut() {
                    main.leave_selection();
                }
            }
            tx.wake_at_unix_key(terminal_view::WAKE, app.time());
        })
        .w_full()
        .h_full()
        .fill(app.look(app.chrome_dark(dark)).window)
        .child(threads)
        // The details' column is the right part of the thread's panel, and its margin.
        .child(under(if details { thread.pr(0.0) } else { thread }))
        .children(card.map(under))
        // Under the card that floats, and gone under the settings, whose controls reach the corner.
        .children(
            (!covered && !in_pane.get())
                .then(|| report_box_view::button(app, look, Some(cx.window_size())))
                .flatten(),
        )
        .children(floating.into_iter().flatten().map(under))
        .children(
            corner_view::buttons(look, main, width, expanded)
                .map(|buttons| app.page_turns.panes(under(buttons))),
        )
        // There without it too: it renames nothing when it comes and goes. With a key, or its own
        // name went by what stands before it, and it counted as new when the card closes.
        .child(if low {
            let rail = sidebar::low(main, app.look(app.chrome_dark(dark)));
            if covered { rail.inert() } else { rail }
        } else {
            el().key("sidebar-shown").absolute(0.0, 0.0).size(0.0, 0.0)
        })
        // What the parts float over the window, such as the lists of the message field: over the
        // panes and the card, under every dialog.
        .child(talia_native_parts::popover::layer())
        .children(
            (!covered)
                .then(|| over_the_panes(app, look, main, dark, cx))
                .into_iter()
                .flatten(),
        )
        .children(viewer.take_if(|_| !over_all))
        .children(settings.is_none().then(settings_page::away))
        .children(usage.is_none().then(usage_view::away))
        .child(app.page_turns.covers(settings.or(usage)))
        .children(viewer)
        // It is no thread's: it stays where the settings come, over them.
        .children(add_project::overlay(app, look, main))
        // Its key works on the usage page too.
        .children(shortcut_sheet_view::dialog(look, main))
        // Wider than the list it belongs to, which stays in use beside these two.
        .children(
            pressure_view::overlays(app, main, dark)
                .into_iter()
                .filter(|_| !settings_page::covers_threads(main, width)),
        )
        .children(report_box_view::overlay(app, dark, cx.window_size()))
        .child(hears_every_press())
        // Wider than the list it belongs to, which stays in use beside the settings.
        .children(
            find_view::scope_menu(app, main, dark)
                .into_iter()
                .filter(|_| !settings_page::covers_threads(main, width)),
        )
        // Over the settings: a project is added to another machine from its page there.
        .children(handoff_view::dialog(app, main, dark))
        .children(removing)
        .children(browse_view::overlay(app, main, dark).filter(|_| !covered))
        .children(palette_view::overlay(app, main, dark))
        .children(workflows_view::parting(app, look))
        .children(menus)
        .children(terminal_view::layers(app, main, dark))
        .children(git_actions::layers(app, main, dark))
        .children(questions)
        .children(
            app.on_screen(main)
                .find_map(|(_, main)| drag_view::overlay(app, main, dark)),
        )
        .children(themes_view::editor(app, dark, cx.window_size().1))
        .children(
            app.main()
                .and_then(|main| themes_view::adding(app, main, dark)),
        )
        .children(
            app.main()
                .and_then(|main| theme_collections::removing(app, main, dark)),
        )
        .children(
            app.main()
                .and_then(|main| themes_view::removing(app, main, dark)),
        )
        .children(notices_view::all(app, main, dark, width))
        .child(notices_view::hears_dialogs())
        .children(recent_view::overlay(app, main, dark))
        .children(ssh_view::question(app, look, cx.window_size()))
        .children(ssh_view::strays(app))
        // Over every page: the microphone is never open without a way to see and stop it.
        .children(
            app.main()
                .and_then(|main| dictation_view::away(app.look(dark), main)),
        )
        // Last, so that it renames nothing when it comes and goes.
        .children(code_blocks_view::picture(look, main))
        .children(window_frame_view::quit_hint(app, dark))
        .children(release_view::notice_layer(app, main, look))
        // A narrower window draws one pane alone: what that hides is let go.
        .on_layout_tx(|app: &mut App, [_, _, width, _]: [f32; 4], _: &mut Tx| {
            app.window_laid_out(width);
        })
}
