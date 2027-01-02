//! The app without a window: made-up threads, and one path through the real server.

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;

mod about;
mod access;
mod access_copies;
mod access_extras;
mod acp_registry;
mod action_copies;
mod action_terminals;
mod actions;
mod activity;
mod add_project;
mod alerts;
mod annotation_card;
mod answer_covered;
mod answer_files;
mod answer_keys;
mod answer_twice;
mod app_sign_in;
mod appearance;
mod approval_text;
mod archive;
mod arrow_choices;
mod at_once;
mod at_rest;
mod attached_words;
mod background;
mod bare_keys;
mod beside;
mod book;
mod branch_remote;
mod broadcast;
mod browse;
mod browser;
mod browser_draw;
mod browser_extras;
mod browser_float;
mod browser_here;
mod browser_import;
mod browser_pick;
mod browser_record;
mod browser_settings;
mod browser_style;
mod calls;
mod card_keys;
mod cards_above;
mod cards_beside;
mod changes;
mod code_blocks;
mod codex_setup;
mod comment_help;
mod commits;
mod companions;
mod composer_menus;
mod connect;
mod connect_devices;
mod connect_requests;
mod connect_setup;
mod connect_switch;
mod conversation;
mod corner_presses;
mod counted_lines;
mod covered;
mod day;
mod details_card;
mod device_settings;
mod devices;
mod devices_tools;
mod dialog_errors;
mod dialogs;
mod dictation;
mod dictation_two_servers;
mod diff_comments;
#[cfg(unix)]
mod dock_icon;
mod documents;
mod double_press;
mod drag;
mod drag_motion;
mod drawn_page;
mod earlier;
mod empty_lists;
mod environments_page;
mod escape;
mod escape_open;
mod escape_table;
mod escape_words;
mod even_scroll;
mod events;
#[cfg(target_os = "linux")]
mod everything;
mod everywhere;
mod far_pictures;
mod fault_reports;
mod favicons;
mod feedback;
mod field;
mod field_chips;
mod file_page;
mod file_tools;
mod find;
mod find_approval;
mod first_run;
mod float_approval;
mod float_gaps;
mod float_ground;
mod focus;
mod folders;
mod follow_end;
mod forges;
mod forks;
mod frame_rhythm;
mod from_the_key;
mod glance;
mod gone;
mod guest_share;
mod handoff;
mod handoff_link;
mod handoff_request;
mod held_keys;
mod html;
mod idle_compaction;
mod issue_links;
mod issue_watch;
mod issues;
mod kept_words;
mod keyboard;
mod keychain;
mod keys;
mod late;
mod late_others;
mod late_places;
mod layout_page;
mod likely_next;
mod limits_clock;
mod line_cut;
mod lined_pictures;
mod link;
mod link_asked;
mod link_one;
mod link_several;
mod linked;
mod links;
mod list_in_sight;
mod list_keys;
mod list_motion;
mod list_pages;
mod lists_watch;
mod live_words;
mod load_ahead;
mod local_env;
mod logo;
mod long_list;
mod machine_rows;
mod machines;
mod machines_map;
mod many;
mod math;
mod mcp_frame;
mod mcp_frame_real;
mod mcp_sign_in;
mod menu_clicks;
mod menu_keys;
mod meters;
mod microphone_closed;
mod missing_folder;
mod modal_keys;
mod models;
mod mouseless;
mod moved_button;
mod moving;
mod names;
mod narrow;
mod native_work;
mod navigate;
mod navigation_entries;
mod nested_answer;
mod new_in_list;
mod new_thread_changes;
mod no_second_approve;
mod no_skip;
mod notes_kept;
mod notices;
mod offline;
mod on_its_way;
mod one_list;
mod open_remote;
mod opened_fields;
mod outside;
mod over_words;
mod own_place;
mod page_files;
mod page_jump;
mod page_panel;
mod page_turns;
mod pages;
mod palette;
mod palette_rest;
mod pane_fields;
mod panes;
mod pasted;
mod pasted_files;
mod pdf;
mod phone;
mod places;
mod players;
mod preferences;
mod pressure;
mod proactive;
mod project_account;
mod project_copies;
mod project_icons;
mod project_setup;
mod prose;
mod provider_models;
mod providers;
mod publish;
mod pull_artifacts;
mod pull_ask;
mod pull_branch;
mod pull_checks;
mod pull_code;
mod pull_code_rows;
mod pull_comment;
mod pull_diff;
mod pull_fields;
mod pull_guide;
mod pull_guide_real;
mod pull_head;
mod pull_lines;
mod pull_list_rest;
mod pull_loaded;
mod pull_media;
mod pull_real;
mod pull_review;
mod pull_sharing;
mod pull_sharing_two;
mod pull_stack;
mod pull_standing;
mod pull_talk_list;
mod pull_timeline;
mod pull_watch;
mod pulls;
mod pulls_empty;
mod pulls_reconnect;
mod pullwork;
mod put_away;
mod quote_bar;
mod quotes;
mod raw_audio;
mod read_aloud;
mod reader;
mod real_rows;
mod real_rows_b;
mod real_rows_c;
mod real_rows_e;
mod recall;
mod recent_searches;
mod refused;
mod releases;
mod reply;
mod report_box;
mod report_box_kept;
mod report_settings;
mod requests;
mod restored;
mod restoring;
mod resume_thread;
mod rewind;
mod rows_that_fit;
mod scheduled;
mod secrets;
mod secrets_page;
mod seen_again;
mod selected_place;
mod send_flow;
mod served;
mod server;
mod server_themes;
mod setting_models;
mod settings;
mod settings_chat;
mod settings_groups;
mod shared_dialogs;
mod sheets;
mod shelves;
mod short_drag;
mod short_list;
mod shortcuts;
mod side_asks;
mod side_navigate;
mod side_queue;
mod sign_in;
mod sign_in_terminal;
mod signs;
mod slides;
mod small_copies;
mod small_menus;
mod snapshot;
mod snapshot_desktops;
mod split;
mod spread;
mod ssh;
mod ssh_again;
mod ssh_update;
mod started_workspace;
mod starts;
mod steps;
mod still;
mod subagent;
mod sweep;
mod switched_off;
mod sync_line;
mod tab_out;
mod tab_player;
mod tab_strip;
mod tabs;
mod task_line;
mod terminal;
mod text;
mod text_generators;
mod thread_drop;
mod thread_groups;
mod thread_menu;
mod thread_place;
mod thread_pulls;
mod threads;
mod through_press;
mod tidy;
mod title_light;
mod tool_calls;
mod tools;
mod trackers;
mod turn_fold;
mod turns;
mod two_servers;
mod under_pointer;
mod updater;
#[cfg(target_os = "linux")]
mod updater_folder;
mod updates;
mod upkeep;
mod usage;
mod usage_credit;
mod usage_last;
mod usage_older;
mod usage_rest;
mod user_action;
mod viewer;
mod visits;
mod voice_destination;
mod voice_engines;
mod waiting;
mod waits;
mod walk;
mod walk_changed;
mod ways;
mod ways_on;
mod window;
mod window_closed;
mod window_frame;
mod workflows;
mod writing;

const FRAME: f64 = 1.0 / 60.0;

/// Where the app of this home folder keeps what is its own, as `Store::in_home` has it: not the
/// same folder on macOS.
pub(crate) fn kept_folder(home: &std::path::Path) -> std::path::PathBuf {
    home.join(if cfg!(target_os = "macos") {
        "Library/Application Support/talia desktop"
    } else {
        ".local/share/talia-desktop"
    })
}

/// The threads that are only there to be long: a walk over every scene takes too much time in them.
fn is_long(scene: &str) -> bool {
    scene == "very-long" || scene.split('-').next() == Some("scroll")
}

fn scene(name: &str) -> Runtime<App> {
    scene_timed(name, || scenes::NOW)
}

/// A scene whose clock the test moves.
fn scene_timed(name: &str, clock: fn() -> i64) -> Runtime<App> {
    scene_in(name, SIZE, clock)
}

thread_local! {
    /// How long after the scene's noon it is, in milliseconds.
    static LATER: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// The clock of a scene in which the time goes on with [`double_press::wait`] and [`later`].
fn goes_on() -> i64 {
    scenes::NOW + LATER.get() as i64
}

/// Whether a poll says that there is nothing new to draw.
///
/// It also says so of each formula that is finished anywhere in this process, where another test
/// may draw one: Rune counts them in one number. `formulas` hears of the same ones, and is
/// asked just before the poll that comes before this. Where one was finished since, the next poll
/// tells.
fn rests(runtime: &mut Runtime<App>, formulas: &rune_kit::math::Client) -> bool {
    loop {
        let mut news = false;
        runtime.update(|app, tx| news = talia_native::app::poll(app, 0.0, tx));
        if !news {
            return true;
        }
        if !formulas.changed() {
            return false;
        }
    }
}

fn later(seconds: f64) {
    LATER.set(LATER.get() + seconds * 1_000.0);
}

/// The thread is a subagent's: its tab has no message field and no pill, and what it asks stands
/// on cards in the conversation.
fn runs_under(runtime: &mut Runtime<App>, thread: &str, above: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut view = main.view.clone();
    let shell = std::sync::Arc::make_mut(&mut view.shell);
    let row = { shell.threads.iter_mut() }.find(|row| row.id == thread);
    let row = std::sync::Arc::make_mut(row.expect("its line"));
    row.runs_under = Some(above.to_owned());
    main.show_at_once(view);
    settle(runtime);
}

/// The open thread is one, so that what it asks can be scrolled under something.
fn asks_on_cards(runtime: &mut Runtime<App>) {
    let main = runtime.state.main().expect("the main screen");
    let open = main.thread_id().expect("a thread").to_owned();
    let mut rows = main.view.shell.threads.iter();
    let above = rows.find(|row| row.id != open).expect("another thread");
    let above = above.id.clone();
    runs_under(runtime, &open, &above);
}

/// What asks over the message field has stood there for a moment, and hears the pointer
/// (`pill_view::once_still`).
fn stands(runtime: &mut Runtime<App>) {
    runtime.frame(1.0);
    settle(runtime);
}

/// A folder of its own for each scene: what one keeps (a theme, a width) no other finds. It is
/// made only when something is kept, inside the build's own folder.
fn scene_folder() -> std::path::PathBuf {
    static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    static RUN: std::sync::LazyLock<std::path::PathBuf> = std::sync::LazyLock::new(|| {
        let run = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join("scenes")
            .join(std::process::id().to_string());
        // An earlier run may have had the same number.
        let _ = std::fs::remove_dir_all(&run);
        run
    });
    let number = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    RUN.join(number.to_string())
}

/// A scene in a window of a given size.
fn scene_in(name: &str, size: (f32, f32), clock: fn() -> i64) -> Runtime<App> {
    let folder = scene_folder();
    scene_with(folder, name, size, clock)
}

/// A scene that keeps its files in `folder`.
fn scene_with(
    folder: std::path::PathBuf,
    name: &str,
    size: (f32, f32),
    clock: fn() -> i64,
) -> Runtime<App> {
    let host = host_with(Store::new(folder), clock);
    let mut runtime = host.headless_runtime(size, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == name)
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

/// A row that comes waits for its turn to be seen, and Rune sleeps until then.
fn comes(runtime: &Runtime<App>) -> bool {
    // The place of a row on the pointer is empty until it is let go.
    if runtime.state.is_dragging_row() {
        return false;
    }
    let rows = runtime.elements();
    let mut rows = { rows.iter() }.filter(|one| one.role == "listitem");
    rows.any(|one| one.opacity == 0.0 && !one.exiting)
}

/// What is off is dimmed, and not a second time by what is around or in it: 0.5 of 0.5 is hard to
/// read.
fn dimmed_once(runtime: &Runtime<App>, key: &str) {
    let all = runtime.elements();
    let one = { all.iter() }.find(|one| one.key.as_deref() == Some(key));
    let path = &one.expect("the control").path;
    let inside = all.iter().filter(|one| one.path.starts_with(path));
    let faintest = { inside.map(|one| one.opacity * one.layer_opacity) }.fold(1.0, f32::min);
    assert!((0.45..0.7).contains(&faintest), "{key}: {faintest}");
}

/// Draws until nothing moves any more.
fn settle(runtime: &mut Runtime<App>) {
    // The first frame after a change always draws.
    runtime.update(|_, _| ());
    let mut rests = 0;
    for _ in 0..600 {
        // Twice: what a frame sets going while it is laid out, as the rows of a list, wakes the window
        // for the next one, and this one does not tell. Not in a row: a sign that turns in steps
        // rests between them.
        if !runtime.frame(FRAME) && !comes(runtime) {
            rests += 1;
        }
        if rests == 2 {
            still::watch(runtime);
            return;
        }
    }
    panic!("the window never comes to rest");
}

/// After "New thread": with several projects a list of them comes up, the one in use first, which
/// Return takes.
fn take_the_current(runtime: &mut Runtime<App>) {
    settle(runtime);
    if runtime.find("palette").is_some() {
        runtime.key(KeyEvent::from(Key::Enter));
        settle(runtime);
    }
}

/// Types `text`.
fn enter_text(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn enter(runtime: &mut Runtime<App>, text: &str) {
    for letter in text.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    runtime.key(KeyEvent::from(Key::Enter));
}
