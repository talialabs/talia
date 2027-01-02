//! The app's state and everything that changes it. The views only read it; their handlers call the
//! methods here. Nothing here waits: the server is on a thread of its own ([`talia_native_client`])
//! and [`poll`] takes what it has published.

pub mod about;
pub mod access;
pub(crate) mod access_copies;
mod access_extras;
pub mod acp_registry;
pub(crate) mod action_copies;
pub mod activity;
pub(crate) mod add_way;
pub(crate) mod adding;
pub mod alerts;
mod answer_files;
pub mod app_import;
pub mod appearance;
pub mod archive;
mod asked;
mod asks;
pub mod attached_file;
pub(crate) mod attached_words;
pub mod background;
pub mod banners;
pub mod beside;
pub mod browse;
pub mod browser;
pub mod browser_draw;
pub mod browser_extras;
pub mod browser_float;
pub mod browser_import;
pub mod browser_mark;
pub mod browser_record;
pub mod browser_settings;
pub mod browser_settings_profiles;
pub mod browser_style;
mod calls;
mod came_back;
pub(crate) mod card_drag;
pub mod carry;
pub mod changes;
mod children;
mod chimes;
pub mod closing;
pub mod code_blocks;
pub mod codex_setup;
pub mod comment_help;
pub mod commits;
pub mod companions;
pub mod connect;
mod connect_devices;
pub(crate) mod connect_requests;
pub(crate) mod connect_setup;
pub(crate) mod connect_switch;
pub mod continuation;
pub mod conversation;
pub mod deliveries;
pub mod details_card;
mod device;
pub mod device_settings;
pub mod device_settings_clouds;
pub mod device_settings_machines;
pub mod devices;
pub mod devices_fold;
pub mod devices_rename;
pub mod devices_tools;
pub mod dictation;
pub mod dock_icon;
pub(crate) mod drag;
pub mod drawing;
pub mod everything;
pub mod everywhere;
mod families;
pub mod fault_reports;
pub mod favicons;
/// `/feedback` in a Codex thread.
pub mod feedback;
pub mod file_tools;
pub mod find;
pub mod first_run;
pub(crate) mod fold;
pub(crate) mod fold_closes;
pub(crate) mod folders;
pub mod forges;
pub mod forks;
pub mod forwards;
mod fresh;
pub mod glance;
mod going;
pub mod handoff;
pub mod handoff_link;
pub mod handoff_request;
pub mod html;
pub mod in_use;
pub mod internet;
pub mod issue_links;
mod issue_watch;
pub mod issues;
mod keeping;
mod kept_list;
pub mod keyboard;
mod label_times;
pub(crate) mod last_work;
pub mod layout_page;
mod limits_clock;
pub mod limits_panel;
pub mod link;
pub(crate) mod link_ask;
pub mod link_menu;
pub(crate) mod link_one;
mod link_seek;
pub mod link_several;
mod link_watch;
pub mod linked;
pub mod linking;
pub mod links;
mod lists_watch;
pub mod live_html;
pub mod local_env;
pub(crate) mod low_limits;
pub mod machine_menu;
pub mod machines;
pub mod machines_map;
pub mod many;
pub(crate) mod map_links;
pub mod mcp_frame;
pub mod mcp_sign_in;
mod media_download;
mod message;
pub mod missing_folder;
pub mod model_editor;
pub mod model_picker;
mod moving;
pub mod native_work;
pub mod navigate;
pub(crate) mod news;
pub mod notices;
pub mod offline;
pub(crate) mod on_its_way;
pub(crate) mod one_list;
pub(crate) mod one_row;
pub mod open_in;
pub mod outbox;
pub mod outside;
pub mod own_page;
mod own_sign_in;
mod page_room;
pub(crate) mod page_turns;
pub mod pages;
pub mod palette;
pub(crate) mod palette_rest;
mod pane;
pub mod pasted;
pub mod pdf;
mod picture_shelf;
pub mod pill;
pub mod pill_asks;
pub mod pill_notices;
pub mod pins;
pub mod places;
pub mod players;
pub(crate) mod pointer;
pub mod preferences;
pub mod presence;
mod pressure;
mod proactive;
pub mod project;
pub(crate) mod project_copies;
pub(crate) mod project_icons;
pub mod project_setup;
pub mod provider_models;
pub mod providers;
pub mod publish;
pub mod pull_artifacts;
pub mod pull_ask;
pub mod pull_branch;
pub mod pull_checks;
pub mod pull_code;
pub mod pull_comment;
pub mod pull_description;
pub mod pull_edit;
pub mod pull_guide;
pub mod pull_guide_lines;
pub mod pull_head;
pub mod pull_lines;
pub(crate) mod pull_machines;
pub mod pull_media;
pub mod pull_more;
pub mod pull_review;
pub(crate) mod pull_sharing;
pub mod pull_stack;
pub mod pull_stacks;
pub mod pull_talk;
pub mod pull_talk_list;
pub mod pull_timeline;
pub mod pulls;
pub mod pullwork;
pub mod quotes;
pub mod read_aloud;
pub(crate) mod reading_place;
pub(crate) mod recall;
pub mod recent;
pub mod releases;
pub mod rename;
mod reply;
pub mod report_box;
mod rest;
pub mod restore;
pub mod restoring;
pub mod resume;
pub mod review;
pub mod rewind;
pub mod right;
pub mod row_layout;
pub mod saved_views;
pub mod schedule_form;
pub mod scheduled;
mod scratch;
mod search_history;
pub mod second_machine;
pub mod secrets;
pub mod secrets_page;
pub(crate) mod selected_place;
pub(crate) mod server_ways;
pub mod sessions;
pub mod settings;
pub mod settings_chat;
pub mod settings_machine;
pub(crate) mod settings_scope;
mod shapes;
pub mod shortcuts;
pub use shortcuts::MenuBar;
pub mod group_icon;
pub mod guest_share;
mod likely_next;
pub(crate) mod list_motion;
mod load_ahead;
pub(crate) mod shift_guard;
pub(crate) mod short_drag;
pub(crate) mod short_list;
pub mod sign_in;
pub mod small_menu;
pub mod snapshot;
pub(crate) mod snapshot_keys;
pub mod snapshot_linux;
pub mod snapshot_settings;
pub mod snooze_options;
pub mod spread;
pub mod ssh;
pub mod ssh_many;
pub(crate) mod started_workspace;
pub mod starts;
pub mod strip;
pub(crate) mod sweep;
pub mod switched_off;
pub(crate) mod sync_line;
pub(crate) mod tab_player;
pub mod tabs;
pub mod tailnet;
pub mod terminal;
pub mod text_generators;
pub(crate) mod theme_previews;
mod thread_drop;
pub(crate) mod thread_group_actions;
pub mod thread_groups;
pub mod thread_menu;
pub mod thread_pulls;
pub mod threads;
pub mod tidy;
pub mod to_do;
pub mod tools;
pub mod trackers;
mod trial;
mod turn_ends;
pub mod turns;
mod unencrypted;
pub mod unsent;
mod unwritten;
pub mod updater;
pub mod updates;
pub mod upkeep;
pub mod usage;
pub mod usage_credit;
pub mod usage_many;
pub mod usage_rest;
pub mod usage_segment;
pub mod usage_sources;
pub mod viewer;
mod waking;
pub mod ways;
pub(crate) mod ways_list;
pub mod webhook;
pub(crate) mod welcome_pages;
pub mod window_frame;
pub mod workflows;
pub mod writing;

pub use children::ChildAsk;
use notices::Notice;
use pane::Panes;
pub use pane::{Pane, PaneId};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rune::text::FontSmoothing;
use rune::{CloseResponse, Latest, QuitResponse, TextEdit, Tx, WakeKey, Waker};
use talia_native_client::appearance as look_settings;
use talia_native_client::connect::pair_by_address_blocking;
use talia_native_client::connection::State as Connection;
use talia_native_client::hidden_limits::Hidden;
use talia_native_client::model_switch;
use talia_native_client::offline::sweep_later as sweep_copies;
use talia_native_client::output::Detail;
use talia_native_client::preferences::Device;
use talia_native_client::requests::{self, Answer, Approval, Asked, Decision, Reply};
use talia_native_client::send::{Outgoing, Picture};
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::thread::{Kind, Older, ThreadView};
use talia_native_client::time::{Millis, age_changes_in, millis};
use talia_native_client::timeline::Row;
use talia_native_client::{
    Action, Beside, Client, Event, NOT_REACHED, News, Opened, Route, Session, Signs, Store, View,
    Wake,
};

use crate::events_view;
use crate::field::Field;
use crate::front::Front;
use crate::look::Look;
use crate::printed::WHOLE;
use crate::speaker::Speaker;
use crate::subagent;

/// The one timer of the window.
const TIME: WakeKey = WakeKey::new(1);
/// When the server is next to hear that the open thread is looked at.
const VISIT: WakeKey = WakeKey::new(2);
/// When an answer about a row's pull request is old.
const MARKS: WakeKey = WakeKey::new(90);
/// When a rewind has taken too long.
const REWIND: WakeKey = WakeKey::new(91);
/// The load of the server's machine is asked again.
const LOAD: WakeKey = WakeKey::new(94);
/// While several servers are on the window.
const BESIDE: WakeKey = WakeKey::new(159);
/// A command of the iPhone Duo's hinge that is not answered.
const HINGE: WakeKey = WakeKey::new(180);
/// A timed hide of a machine's warning ends.
const PRESSURE: WakeKey = WakeKey::new(251);
/// The form is shown while the system takes its time with the token: [`App::starting_tick`].
const STARTING: WakeKey = WakeKey::new(306);
/// How long the window stays empty for that.
const FORM_AFTER: Millis = 600;
/// How long a chosen answer is shown before the next question, as in the web app.
const ADVANCE_AFTER: Millis = 200;

pub struct App {
    /// The credits that wait, of all machines.
    pub(crate) credit_book: usage_credit::Book,
    /// The icons of projects, which the looks draw.
    pub(crate) icons: favicons::Icons,
    /// What the projects' icons were last put together from.
    icons_from: project_icons::Source,
    pub screen: Screen,
    pub looks: [Look; 2],
    pub(crate) sight: crate::sight::Sight,
    /// The dark look while "Black chrome" has its place in [`Self::looks`].
    black: bool,
    /// How often the looks were made anew.
    restyles: u64,
    /// How glyphs are to be drawn, until the next poll tells the window: only a Mac has the choice.
    smoothing: Option<FontSmoothing>,
    /// The theme that is being made or changed; the app wears it meanwhile.
    pub theme_editor: Option<appearance::Editor>,
    /// Light or dark; none follows the system.
    pub dark: Option<bool>,
    /// Takes what is typed into a field that has just gone.
    pub nowhere: TextEdit,
    /// And what a calendar or a time field writes once it has gone.
    pub(crate) spare: (rune_kit::DatePickerState, rune_kit::TimeFieldState),
    /// And what a list with a search writes once it has gone.
    pub(crate) no_list: talia_native_parts::searched::Search,
    /// The dialogs that are open over the window, as the messages know them.
    dialogs: talia_native_parts::dialog::Open,
    pub(crate) caret_left: Option<crate::pane_view::Left>,
    pub(crate) presses: crate::steady::Presses,
    /// The open thread whose row was pressed again, with its server: F2 as the next thing that
    /// is pressed renames it, though the keyboard has gone on to the message field.
    pub(crate) rename_next: Option<(Arc<str>, String)>,
    /// The control that the last press of the pointer was on ([`crate::keys::notes_control`]).
    pub(crate) pressed_control: Option<String>,
    /// A message field has the keyboard, a pane's or a side chat's: digits are typed there.
    pub(crate) in_field: bool,
    /// Whether an approval or a question waited when the window was last drawn.
    pub(crate) asked: std::cell::Cell<bool>,
    /// The pane that had the keyboard when it was last looked at.
    pub(crate) had_keyboard: Option<pane::PaneId>,
    /// The machine that was opened for a settings page about it, and the page
    /// (`app/settings_machine.rs`).
    pub(super) page_machine: Option<(String, settings::Page)>,
    /// The open settings page, for the machines that get its default permissions.
    access_opened: Option<access_copies::Opened>,
    /// The server whose provider was picked on the page Voice, while that is asked about.
    pub(super) voice_asks: Option<String>,
    /// What was asked for there before that server had said what it takes.
    voice_wish: Option<dictation::Wish>,
    pub(crate) split: crate::pane_view::Split,
    /// Stands for the diff of a screen that has none.
    pub(crate) no_diff: rune_kit::diff::DiffState,
    /// Read once per change, so that a picture of a scene is always the same.
    pub now: Millis,
    clock: fn() -> Millis,
    /// A time that nobody can set back, for how long something took. A scene has only its clock.
    pub steady: fn() -> Millis,
    /// The app or its window is asked to go while a draft is unsaved.
    parting: Option<Parting>,
    /// Movies ended with their server's screen, to be said.
    recorded: Vec<browser_record::Movie>,
    parting_drafts: Vec<String>,
    /// The clipboard's picture, for a paste. Tests give their own.
    pub clipboard: fn() -> Option<Picture>,
    /// Where SnapShots' global shortcut goes; none where there is no app window.
    pub hotkeys: Option<std::sync::Arc<dyn snapshot_settings::Hotkeys>>,
    pub snap: snapshot_settings::State,
    /// How this system takes a SnapShot; none where it cannot.
    pub snapshots: Option<std::sync::Arc<dyn talia_native_client::snapshot::Desktop>>,
    /// A capture is under way.
    pub(crate) capturing: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Whether the clocks that read from outside may run.
    pub in_use: in_use::InUse,
    /// The About page's own state.
    pub about: about::State,
    /// The switch that publishes this computer's server on the tailnet.
    pub tailnet: tailnet::State,
    /// A row the list has just moved takes no press ([`shift_guard`]).
    pub shift_guard: bool,
    /// What will probably be opened next is brought up to date ([`likely_next`]).
    pub brings_likely: bool,
    pub local_env: local_env::State,
    /// Where a file that is downloaded goes. Without one there is nothing to download with.
    pub downloads: Option<PathBuf>,
    /// Told whether there is a server whenever the screen changes: the menu bar of a Mac.
    pub menu_bar: Option<MenuBar>,
    /// This computer's bindings as every screen holds them ([`App::follow_bindings`]).
    bindings_here: Option<Rc<serde_json::Value>>,
    /// Of which configuration of this computer's server they are.
    bindings_from: Option<Rc<()>>,
    /// The recent searches under the sidebar's search field.
    pub(crate) searches: search_history::Searches,
    pub(crate) pointer: pointer::Pointer,
    /// The threads that were on screen, and their switcher.
    pub(crate) recent: recent::Recent,
    /// What dictation records with. Tests give their own, or none.
    pub microphone: Option<dictation::Microphone>,
    pub microphones: Option<dictation::Microphones>,
    /// What reading aloud is heard with. Tests give their own, or none.
    pub speaker: Option<Rc<dyn Speaker>>,
    /// What plays videos and sounds; without it they are opened in the system's program.
    pub clips: Option<Rc<dyn crate::clips::Clips>>,
    /// What opens a folder of another computer here; a picture or a test has nothing.
    editors_here: Option<Rc<open_in::EditorsHere>>,
    /// When a task listed from another machine's screen reads differently next.
    tasks_due: Option<Millis>,
    store: Store,
    /// [`Store::choices_kept`] when the screens last took up the choices.
    choices_seen: u64,
    /// Where the store is called when it may wait for the user. None until it first is.
    keeper: Option<keeping::Keeper>,
    pub window_frame: window_frame::State,
    waker: Option<Waker>,
    /// Whether pages agents show are drawn on this computer (`own_page`).
    pub(crate) pages_here: bool,
    /// Runs an HTML file of the project as a web page (`file_tools`).
    pub(crate) web_engine: Option<Rc<dyn crate::web_engine::Engine>>,
    /// The paired servers. Here and not in [`Main`]: it stays when another one is shown.
    pub machines: machines::State,
    pub link_several: link_several::State,
    renaming: Option<rename::Renaming>,
    /// The folder of threads without a project that another server makes.
    scratch: Vec<scratch::Asked>,
    /// The servers side by side on the window.
    pub(crate) window: beside::Window,
    profile_deletions: Vec<browser_settings_profiles::Deletion>,
    /// Cookies of another browser, for one of the profiles.
    pub browser_import: browser_import::State,
    /// What this device does about notifications.
    pub notices: alerts::Device,
    /// The keys that open the rows, while their modifiers are held.
    pub jump_keys: shortcuts::JumpKeys,
    /// The server on this computer.
    pub here: first_run::Here,
    /// What a start from outside asked for.
    pub(crate) outside: outside::Waiting,
    /// The selection of the thread list, which every server's screen shares.
    tidy: tidy::Shared,
    /// A quit that waits for files to be written.
    quitting: Option<file_tools::Quitting>,
    /// Whether the app goes on without its window.
    closing: closing::State,
    /// The window about a group of threads.
    pub(crate) groups: thread_groups::Groups,
    /// What the short thread list keeps.
    pub(crate) short: short_list::State,
    /// The window does not have the user's eyes.
    pub(crate) away: bool,
    /// The system asks for less motion, as the last frame was told.
    pub(crate) still: std::cell::Cell<bool>,
    /// The details card was last drawn with the time of a reset in it (`limits_clock.rs`).
    pub(crate) card_times: std::cell::Cell<bool>,
    pub(crate) kept_list: kept_list::Kept,
    ahead: load_ahead::Ahead,
    likely: likely_next::LikelyNext,
    /// The window is covered or put away.
    pub(crate) unseen: bool,
    /// Pictures that move stand still.
    pictures_held: bool,
    /// Whether the last key pressed was Tab.
    pub(crate) tabbed: bool,
    /// How many lists say themselves that they are on the screen: those with a search field, and those
    /// that hang in a row of a conversation. Rows are drawn after the window around them, so
    /// [`crate::front::seen`] does not find these.
    pub(crate) open_lists: usize,
    /// Whether Return and Escape answer an approval with the keyboard on none of its buttons, as in
    /// the web app. Off until the user has said that they want it.
    pub bare_keys_approve: bool,
    /// When the last key was pressed and the one before it, by the window's clock.
    pub(crate) pressed_at: [Option<f64>; 2],
    /// The question or the approval the keyboard is in (`keys::hands_on_nothing`).
    pub(crate) answering: Option<String>,
    /// What the next drawing moves although nobody pressed anything.
    pub(crate) news: news::News,
    pub(crate) page_turns: page_turns::PageTurns,
    pub(crate) rows: talia_native_parts::list::Rows,
    /// What the system last said of the network.
    network: Option<rune::NetworkStatus>,
    /// Whether the internet answers over it.
    pub internet: internet::State,
    /// Whether there is a newer release of this program.
    pub releases: releases::State,
    /// The update of this app itself.
    pub updater: updater::State,
    /// Whether somebody is at this computer.
    pub presence: presence::Presence,
    /// The window that updates every machine at once.
    pub everything: everything::State,
    /// The devices that came in through Talia Connect, on every server.
    connect_devices: connect_devices::Devices,
    /// The machines that ask to join the person's account.
    pub(crate) connect_requests: connect_requests::State,
    pub(crate) dock_icon: dock_icon::State,
    /// What comes after a sign-in to Talia Connect.
    pub(crate) connect_setup: connect_setup::State,
    /// Math is typeset aside; this window hears when an equation is ready.
    math: rune_kit::math::Client,
    /// A row of the list on its way to another place.
    pub(crate) dragging: drag::State,
    /// The button of a row pulled over other rows.
    sweep: Option<sweep::Sweep>,
    /// Projects being added to another machine, which spans two servers.
    pub second: second_machine::State,
    /// Pull request calls held back for the router, and what it has learned.
    pub(crate) sharing: pull_sharing::State,
    /// New threads spread by load.
    pub(crate) spread: spread::State,
    /// The low limits the thread list no longer warns of.
    hidden_limits: Vec<Hidden>,
    pub(crate) low_limit_room: Rc<low_limits::Room>,
    /// The warning of a strained machine.
    pub(crate) pressure: pressure::State,
    pub ssh: ssh::State,
    pub(crate) connect: connect::State,
    /// What a quit waits for once the window is gone.
    last_work: last_work::LastWork,
}

pub enum Screen {
    Pairing(Box<Pairing>),
    Main(Box<Main>),
}

/// The first screen, until there is a session.
#[derive(Default)]
pub struct Pairing {
    pub link: TextEdit,
    /// The code, where `link` holds only the server's address.
    pub code: TextEdit,
    pub phase: Phase,
    /// The link that was opened from outside into the field, and when.
    pub filled: Option<(String, Millis)>,
    /// The only machine this page pairs with, and its name: a code asked for one thread's machine.
    pub expected: Option<(String, String)>,
    /// "Pair again" was pressed at this way to this machine: another address takes its place.
    pub(crate) again: Option<(String, String)>,
    /// Where a route over SSH takes the place of another: where the new one and the old one lead.
    pub(crate) hosts: Option<[String; 2]>,
    /// "Add route" of the machine that is `expected`: what is paired is one more way to it, and takes
    /// the place of none.
    pub(crate) adds_route: bool,
    /// The request this page waits for, by its number in `machines.asking`.
    asked: Option<u64>,
}

#[derive(Default, Debug, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Editing,
    /// The server is asked.
    Asking,
    /// The token of a saved server is being fetched.
    Opening,
    /// The app has just started and looks for the server of the last time: the window is empty, as
    /// the form would flash. From then on it is [`Self::Opening`]: the system may ask the person.
    Starting(Option<Millis>),
    /// A paired server that cannot be opened now, and why.
    Unopened {
        environment_id: String,
        label: String,
        words: String,
    },
    Refused(String),
    /// The server says it is one that is saved with the address `was`.
    Replace {
        was: String,
        session: Box<Session>,
        /// When the question was put.
        asked: Millis,
    },
}

/// Where the actions go: to a server, or in scenes and tests into a list.
pub enum Server {
    Live(Client),
    Scripted(Vec<Action>),
}

pub struct Main {
    /// What there is once for each thread on the screen, read and written as if it were here.
    panes: Panes,
    pub field: Field,
    pub(crate) spread: spread::Machine,
    pub(crate) sharing: pull_sharing::Held,
    /// The ways to the server that its client was told of.
    told: server_ways::Told,
    pub server: Server,
    /// What a scripted server was asked.
    #[cfg(debug_assertions)]
    asked: crate::wire_guard::Asked,
    pub view: View,
    /// What the sidebar looks for.
    pub search: TextEdit,
    pub sidebar_hidden: bool,
    /// In a window too narrow for the list: whether that hid it.
    pub(crate) list_gave_way: Option<bool>,
    /// Its server is not the one shown: only its rows are on the screen.
    pub(crate) aside: bool,
    /// The threads it was told to load ahead.
    ahead: Vec<String>,
    /// The folders it was told to follow for the pages of new threads.
    new_folders: Vec<String>,
    /// How many messages were sent there.
    sent: u64,
    /// Whether other servers are on the window beside it.
    pub(crate) beside: beside::Beside,
    /// A link gave another thread the keyboard: [`crate::pane_view::note_link`] has not looked yet.
    pub(crate) left_by_link: bool,
    /// The key that asks for the other place is down (`sideThreadOpenIntentOf`).
    pub(crate) alternate_held: bool,
    /// ⌘ (Ctrl off macOS) is down, which turns queue and steer round for a click on Send.
    pub(crate) command_held: bool,
    /// The sidebar's shelves, as the user left them.
    pub working_open: Option<bool>,
    pub snoozed_open: Option<bool>,
    pub settled_open: Option<bool>,
    /// The threads that were left, of every server: the window's.
    trail: going::Trail,
    /// Where the reader left each thread.
    pub(crate) readings: reading_place::Readings,
    /// The words at the top of each conversation, for when it gets another width.
    pub(crate) lines: crate::line_stays::Lines,
    /// The environment of this screen's server, which its places carry.
    pub(crate) machine: String,
    /// Of the threads that are not open.
    drafts: HashMap<String, String>,
    /// What to say again at a thread whose words are in its field although the server may have
    /// them.
    doubts: HashMap<String, String>,
    /// What came back into a field although the server may have it, by thread.
    came_back: HashMap<String, came_back::CameBack>,
    /// The threads whose next message starts a fresh session.
    fresh: std::collections::HashSet<String>,
    /// "Save again" was pressed in a message over this screen.
    pub save_again: bool,
    /// So was "Restart to update".
    pub update_asked: bool,
    /// So was "Show", for the routes to this server.
    pub(crate) shows_routes: Option<String>,
    /// And "Later" of the one that this app restarts by itself.
    pub restart_later: bool,
    /// "Restart now" of the same message.
    pub restart_now: bool,
    /// Where the server is, for one that is connected to.
    pub origin: String,
    /// The connection this screen took the place of, which may still give back what it had not
    /// had confirmed.
    closing: Option<Client>,
    /// What came back from it and waits for a thread to be open.
    returned: Vec<Event>,
    /// What the server calls its machine.
    pub environment: String,
    /// The threads whose details card the user has put away, or brought back (false).
    details_put: HashMap<String, bool>,
    /// The thread whose card was opened over the window, where it has no place beside.
    pub(crate) card_floating: Option<String>,
    /// As last drawn: the card has a place beside the conversation.
    pub(crate) card_inline: std::cell::Cell<bool>,
    /// As last drawn: this server's last column ends under the button of the window's card.
    pub(crate) corner_room: std::cell::Cell<f32>,
    /// As last drawn: this server's first column begins under the button that shows the list.
    pub(crate) rail_room: std::cell::Cell<f32>,
    /// As last drawn: the dialog in front of the window.
    pub(crate) front: std::cell::Cell<Front>,
    /// As last drawn: a menu or a list lies over the window.
    pub(crate) listed_over: std::cell::Cell<bool>,
    /// The list of the project's other actions is open.
    pub actions_open: bool,
    /// A new action is being written.
    pub action_form: Option<crate::actions::Form>,
    /// The questions that wait, by request.
    asks: HashMap<String, Ask>,
    /// The approvals that were decided over this connection, by request, whichever pane or side
    /// panel that was in and whether it is still there. Only word that the decision did not
    /// arrive takes one out again.
    decided: HashMap<String, Decision>,
    /// The Stops of a turn that are under way, by thread.
    turn_stops: HashMap<String, message::TurnStop>,
    /// Who waits for the answers of [`Main::call`] and [`Main::follow`].
    waiting: calls::Waiting,
    /// One part of the app each, so that several people can work on them.
    pub activity: activity::State,
    pub alerts: alerts::State,
    pub keyboard: keyboard::State,
    pub rewind: rewind::State,
    pub forks: forks::State,
    /// The threads of linked machines that are read through this server.
    pub linked_threads: linked::State,
    children: children::State,
    request_words: asks::State,
    pub find: find::State,
    pub background: background::State,
    missing: missing_folder::State,
    pub code_blocks: code_blocks::State,
    pub read_aloud: read_aloud::State,
    pub pages: pages::State,
    /// The pictures of the pages an agent showed.
    pub html: html::State,
    pub mcp_frame: mcp_frame::State,
    pub palette: palette::State,
    pub pasted: pasted::State,
    pub usage: usage::State,
    pub(crate) credit: usage_credit::State,
    viewer: viewer::State,
    shelf: picture_shelf::Shelf,
    shapes: shapes::Shapes,
    players: players::Machine,
    pub workflows: workflows::State,
    pub issues: issues::State,
    pub pulls: pulls::State,
    pub pull_code: pull_code::State,
    pub pull_timeline: pull_timeline::State,
    pub pull_media: pull_media::State,
    pub pull_review: pull_review::State,
    pub pull_talk: pull_talk::State,
    pub pull_branch: pull_branch::State,
    pub pull_head: pull_head::State,
    link_watch: link_watch::State,
    pub pull_checks: pull_checks::State,
    pub pull_stack: pull_stack::State,
    pub pull_guide: pull_guide::State,
    pub pull_artifacts: pull_artifacts::State,
    pub pull_more: pull_more::State,
    /// The place whose "Retry" had the keyboard last (`late::to_place`).
    pub(crate) late_tried: Option<String>,
    /// That one was reached or pressed with the keys: what has the keyboard after it shows the ring.
    pub(crate) late_by_keys: bool,
    pub pull_edit: pull_edit::State,
    pub comment_help: comment_help::State,
    pub issue_links: issue_links::State,
    /// The questions where to save a plan, by thread.
    plan_saves: HashMap<String, turns::PlanSave>,
    limits_panel: limits_panel::State,
    pub links: links::State,
    pub(crate) small_menu: Option<small_menu::Open>,
    pub thread_pulls: thread_pulls::State,
    pub handoff: handoff::State,
    families: families::State,
    /// Moves that link a machine first.
    pub handoff_link: handoff_link::State,
    /// What the dialog that links several machines asked of this server.
    link_errands: link_several::Errands,
    pub(crate) thread_drop: thread_drop::State,
    pub browser: browser::State,
    pub browser_mark: browser_mark::State,
    pub browser_style: browser_style::State,
    pub browser_extras: browser_extras::Kept,
    /// Each thread's floating browser.
    pub floats: HashMap<String, browser_float::Float>,
    pub devices: devices::State,
    pub devices_tools: devices_tools::State,
    pub dictation: dictation::State,
    pub changes: changes::State,
    /// What the server last told of each folder ([`Main::shown_changes`]).
    counted: HashMap<String, talia_native_client::vcs::Changes>,
    pub(crate) review: review::State,
    pub commits: commits::State,
    pub(crate) open_in: open_in::State,
    pub places: places::State,
    pub right: right::State,
    scheduled: scheduled::State,
    pub settings: settings::State,
    sign_in: sign_in::State,
    codex_setup: codex_setup::State,
    pub terminal: terminal::State,
    pub threads: threads::State,
    pub many: many::State,
    pub unsent: unsent::State,
    on_its_way: on_its_way::State,
    ends: turn_ends::State,
    pub ways: ways::State,
    pub(crate) feedback: feedback::State,
    recall: recall::State,
    pub glance: glance::State,
    issue_watch: issue_watch::State,
    lists_watch: lists_watch::State,
    pub tidy: tidy::State,
    pub(crate) outbox: outbox::Outbox,
    pub thread_menu: thread_menu::State,
    guest_share: guest_share::State,
    pub archive: archive::State,
    pub tabs: tabs::State,
    pub layout_editor: layout_page::Editor,
    /// The panels that have opened by themselves, over all threads.
    panels_offered: talia_native_client::proactive::Offers,
    drag: carry::State,
    pub appearance: appearance::State,
    pub shortcuts: shortcuts::State,
    pub notices: notices::State,
    pub offline: offline::State,
    pub first_run: first_run::State,
    pub outside: outside::State,
    pub updates: updates::State,
    pub starts: starts::State,
    pub(crate) started: started_workspace::State,
    pub browse: browse::State,
    pub file_tools: file_tools::State,
    pub pdf: pdf::State,
    pub details_card: details_card::State,
    pub publish: publish::State,
    native_work: native_work::State,
    pub pullwork: pullwork::State,
    pub preferences: preferences::State,
    pub browser_settings: browser_settings::State,
    pub snooze_options: snooze_options::State,
    pub everywhere: everywhere::State,
    pub providers: providers::State,
    pub generators: text_generators::State,
    pub usage_sources: usage_sources::State,
    pub project_setup: project_setup::State,
    pub(crate) access_copies: access_copies::State,
    pub(crate) action_copies: action_copies::State,
    pub forges: forges::State,
    pub access: access::State,
    pub tools: tools::State,
    pub trackers: trackers::State,
    pub secrets_page: secrets_page::State,
    pub fault_reports: fault_reports::State,
    report_box: report_box::State,
    pub device_settings: device_settings::State,
    pub upkeep: upkeep::State,
    pub resume: resume::State,
    access_extras: access_extras::State,
    connect_devices: connect_devices::State,
    joins: connect_requests::Message,
    dock_says: dock_icon::Message,
    connect_switch: connect_switch::State,
    own_sign_in: own_sign_in::State,
    restoring: restoring::State,
}

/// What was done on an approval card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    /// The menu of the other answers is open.
    pub more: bool,
    /// The diffs are shown.
    pub diff: bool,
    pub error: Option<String>,
    /// When the card came up, by the window's clock.
    pub(crate) shown: Option<f64>,
}

/// How far the questions of one request are.
#[derive(Debug, Default)]
pub struct Ask {
    thread: String,
    /// The ids of its questions, which are known also when the request is gone from the thread.
    questions: Vec<String>,
    pub index: usize,
    /// By question.
    pub answers: HashMap<String, Answer>,
    /// The answer or the dismissal is under way.
    pub responding: bool,
    /// It was the dismissal.
    dismissed: bool,
    /// The answer was sent, and the server did not say that it was refused: it may have arrived.
    sent: bool,
    pub error: Option<String>,
    /// Since when the question at [`Self::index`] has been on the screen.
    pub(crate) shown: Option<f64>,
    /// Read from the disk, and not shown since.
    restored: bool,
    /// The tasks that waited for it, where it is something the user has to do.
    waited: Vec<String>,
}

/// A row and a number that changes with it, for `memo`.
pub struct Entry {
    pub row: Row,
    pub version: u64,
    pub aside: Aside,
}

impl Entry {
    /// The row of a subagent at work, which says how long it has been.
    #[must_use]
    pub fn counts_seconds(&self) -> bool {
        let Row::Item(item) = &self.row else {
            return false;
        };
        match &item.kind {
            Kind::Agent(agent) => agent.state.is_live(),
            Kind::Wake(wake) => (wake.report.as_ref())
                .is_some_and(|report| report.outcome.is_none() && report.agent.state.is_live()),
            _ => false,
        }
    }
}

/// What a row draws besides what is in it.
#[derive(Clone, Default)]
pub struct Aside {
    /// What an open tool call has asked the server for; for an approval, one for each file whose
    /// diff is shown.
    pub details: Vec<Option<Arc<Detail>>>,
    /// Of an open step: there is no connection to ask over.
    pub away: bool,
    /// This approval was decided, and the server has not said more of it.
    pub decided: bool,
    pub card: Card,
    /// All of a long command is shown.
    pub whole: bool,
    /// What the last action on a proposed plan did, and whether it failed.
    pub said: Option<(String, bool)>,
    /// The button that edits a sent message: none, or whether it is off for the moment.
    pub rewind: Option<bool>,
    /// Of a subagent's row.
    pub agent: Option<subagent::Told>,
    /// Under an answer that can be forked from: whether its fork is under way.
    pub fork: Option<bool>,
    /// Under an answer that can be replied to.
    pub reply: bool,
    /// Of a secret card: changes with what is typed into it.
    pub secret: Option<u64>,
    /// Of an MCP sign-in card.
    pub mcp: Option<mcp_sign_in::Card>,
    /// Of a hand-off card: changes with what is picked and said on it.
    pub handoff: Option<u64>,
    /// Of a link card: changes with what is said on it.
    pub link: Option<u64>,
    /// Under an answer that can be read aloud: how far its reading is.
    pub reading: Option<Option<read_aloud::Status>>,
    /// Of an open tool's row: the thread the call is one of, which its diff is asked of.
    pub call: Option<String>,
    /// Of a call that read a thread this server has: the line that names it as it is called now.
    pub reads: Option<String>,
    /// Of a message, a made thread or what woke the agent.
    pub events: events_view::Told,
    /// Of an approval that another thread asks, under this one.
    pub child: Option<ChildAsk>,
    /// In place of the script of a workflow's own thread.
    pub opening: Option<workflows::Opening>,
    /// Under a message that went to another model or effort than the one before it.
    pub switch: Option<model_switch::Note>,
    /// Of a sent message: it takes so long to arrive that its row says so.
    pub slow: bool,
}

impl PartialEq for Aside {
    /// Without comparing texts: a detail that did not change is the same `Arc`.
    fn eq(&self, other: &Self) -> bool {
        let same = |one: &Option<Arc<Detail>>, other: &Option<Arc<Detail>>| match (one, other) {
            (Some(one), Some(other)) => Arc::ptr_eq(one, other),
            (one, other) => one.is_none() && other.is_none(),
        };
        self.card == other.card
            && self.away == other.away
            && self.decided == other.decided
            && self.whole == other.whole
            && self.said == other.said
            && self.rewind == other.rewind
            && self.agent == other.agent
            && self.fork == other.fork
            && self.reply == other.reply
            && self.secret == other.secret
            && self.mcp == other.mcp
            && self.handoff == other.handoff
            && self.link == other.link
            && self.reading == other.reading
            && self.call == other.call
            && self.reads == other.reads
            && self.events == other.events
            && self.child == other.child
            && self.opening == other.opening
            && self.switch == other.switch
            && self.slow == other.slow
            && self.details.len() == other.details.len()
            && { self.details.iter().zip(&other.details) }.all(|(one, other)| same(one, other))
    }
}

impl Pairing {
    /// The form as it looks after a link was refused.
    #[must_use]
    pub fn refused(link: &str, reason: &str) -> Self {
        Self {
            link: TextEdit::new(link),
            phase: Phase::Refused(reason.to_owned()),
            ..Self::default()
        }
    }
}

impl App {
    #[must_use]
    pub fn new(store: Store, clock: fn() -> Millis) -> Self {
        let icons = favicons::Icons::kept_in(store.icons_file());
        let mut app = Self {
            quitting: None,
            groups: thread_groups::Groups::default(),
            short: short_list::State::default(),
            spread: spread::State::default(),
            hidden_limits: store.hidden_limits(),
            low_limit_room: Rc::default(),
            pressure: pressure::State::load(&store),
            ssh: ssh::State::default(),
            connect: connect::State::default(),
            screen: Screen::Pairing(Box::default()),
            clipboard: crate::clipboard::picture,
            snapshots: None,
            capturing: std::sync::Arc::default(),
            hotkeys: None,
            snap: snapshot_settings::State::default(),
            downloads: None,
            menu_bar: None,
            bindings_here: None,
            bindings_from: None,
            pointer: pointer::Pointer::default(),
            searches: search_history::Searches::default(),
            recent: recent::Recent::default(),
            microphone: None,
            microphones: None,
            shift_guard: false,
            brings_likely: false,
            speaker: None,
            clips: None,
            editors_here: None,
            tasks_due: None,
            sight: Default::default(),
            looks: Look::both(&store.device()).map(|look| look.with_icons(&icons)),
            black: false,
            restyles: 0,
            smoothing: None,
            icons,
            icons_from: project_icons::Source::default(),
            theme_editor: None,
            dark: store.appearance().dark(),
            nowhere: TextEdit::new(""),
            spare: Default::default(),
            caret_left: None,
            presses: crate::steady::Presses::default(),
            rename_next: None,
            pressed_control: None,
            in_field: false,
            asked: std::cell::Cell::new(false),
            had_keyboard: None,
            page_machine: None,
            access_opened: None,
            voice_asks: None,
            voice_wish: None,
            split: crate::pane_view::Split::default(),
            no_diff: rune_kit::diff::DiffState::default(),
            no_list: talia_native_parts::searched::Search::default(),
            dialogs: talia_native_parts::dialog::Open::default(),
            now: clock(),
            clock,
            steady: clock,
            window_frame: window_frame::State::new(&store),
            parting: None,
            recorded: Vec::new(),
            parting_drafts: Vec::new(),
            releases: releases::State::new(store.dismissed_release()),
            updater: updater::State::default(),
            last_work: last_work::LastWork::default(),
            presence: presence::Presence::default(),
            everything: everything::State::default(),
            in_use: in_use::InUse::default(),
            about: about::State::default(),
            tailnet: tailnet::State::default(),
            local_env: local_env::State::default(),
            math: rune_kit::math::Client::default(),
            sharing: pull_sharing::State::new(store.clone(), clock),
            credit_book: usage_credit::Ledger::read(store.clone(), clock),
            store,
            choices_seen: 0,
            keeper: None,
            waker: None,
            pages_here: false,
            web_engine: None,
            machines: machines::State::default(),
            link_several: link_several::State::default(),
            renaming: None,
            scratch: Vec::new(),
            window: beside::Window::default(),
            profile_deletions: Vec::new(),
            browser_import: Default::default(),
            notices: alerts::Device::default(),
            jump_keys: shortcuts::JumpKeys::default(),
            here: first_run::Here::default(),
            outside: outside::Waiting::default(),
            tidy: tidy::Shared::default(),
            closing: closing::State::default(),
            away: false,
            still: std::cell::Cell::new(false),
            card_times: std::cell::Cell::new(false),
            kept_list: kept_list::Kept::default(),
            ahead: load_ahead::Ahead::default(),
            likely: likely_next::LikelyNext::default(),
            unseen: false,
            pictures_held: false,
            tabbed: false,
            open_lists: 0,
            bare_keys_approve: false,
            pressed_at: [None, None],
            answering: None,
            news: news::News::default(),
            page_turns: page_turns::PageTurns::default(),
            rows: talia_native_parts::list::Rows::default(),
            network: None,
            internet: internet::State::default(),
            dragging: drag::State::default(),
            sweep: None,
            second: second_machine::State::default(),
            connect_devices: connect_devices::Devices::default(),
            connect_requests: connect_requests::State::default(),
            dock_icon: dock_icon::State::default(),
            connect_setup: connect_setup::State::default(),
        };
        let device = app.store.device();
        app.smoothing = smoothing(&device);
        if look_settings::black_chrome(&device) {
            app.restyle(&device);
        }
        app
    }

    /// Now, for a handler: [`App::now`] is of the last change.
    #[must_use]
    pub fn time(&self) -> Millis {
        (self.clock)()
    }

    /// The colours anew, after a choice of this device.
    pub(crate) fn restyle(&mut self, device: &Device) {
        let looks = match &self.theme_editor {
            Some(editor) => {
                let (colors, only) = editor.preview();
                Look::preview(device, colors, only, editor.syntax())
            }
            None => Look::both(device),
        };
        let mut looks = looks.map(|look| look.with_icons(&self.icons));
        // Black chrome is part of the light appearance, where the dark look has no other use.
        self.black = self.dark == Some(false) && look_settings::black_chrome(device);
        if self.black {
            looks[1] = Look::chrome(device).with_icons(&self.icons);
            // The light one hardly dims a black window (`:root.black-chrome` of the web app's sheet).
            looks[0].kit.c.scrim = looks[1].kit.c.scrim;
        }
        self.restyles += 1;
        for look in &mut looks {
            look.stamp = self.restyles;
        }
        self.looks = looks;
        self.smoothing = smoothing(device);
    }

    /// The window and the sidebar are black under the light appearance.
    #[must_use]
    pub fn black_chrome(&self) -> bool {
        self.black
    }

    /// Which of the looks the window and the sidebar take, of a screen that is `dark` or not.
    #[must_use]
    pub fn chrome_dark(&self, dark: bool) -> bool {
        dark || self.black_chrome()
    }

    #[must_use]
    pub fn look(&self, dark: bool) -> &Look {
        &self.looks[usize::from(dark)]
    }

    #[must_use]
    /// A switch of this device, also while no server is connected.
    pub(crate) fn device_on(&self, key: &str) -> bool {
        self.main()
            .map_or_else(|| self.store.device().on(key), |main| main.device().on(key))
    }

    pub fn main(&self) -> Option<&Main> {
        let drawn = { self.window.drawing() }.and_then(|at| self.machines.at(at));
        drawn.map_or_else(|| self.front_main(), |(_, main)| Some(main))
    }

    /// The server with the keyboard, also while one beside it is drawn.
    pub(crate) fn front_main(&self) -> Option<&Main> {
        match &self.screen {
            Screen::Main(main) => Some(main),
            Screen::Pairing(_) => None,
        }
    }

    pub fn main_mut(&mut self) -> Option<&mut Main> {
        match &mut self.screen {
            Screen::Main(main) => Some(main),
            Screen::Pairing(_) => None,
        }
    }

    /// Reads the time from `clock`, for scenes that show something under way.
    pub(crate) fn hold_clock(&mut self, clock: fn() -> Millis) {
        self.clock = clock;
        self.steady = clock;
        self.now = clock();
    }

    /// Stops the clock at `now`, for pictures of a real server.
    #[cfg(feature = "tooling")]
    pub(crate) fn stop_time(&mut self, now: Millis) {
        static STOPPED: std::sync::OnceLock<Millis> = std::sync::OnceLock::new();
        let _ = STOPPED.set(now);
        self.clock = || STOPPED.get().copied().unwrap_or_default();
        self.now = (self.clock)();
    }

    /// Has the clock go on from `now`, for what changes by the time alone.
    #[cfg(feature = "tooling")]
    pub(crate) fn time_from(&mut self, now: Millis) {
        static FROM: std::sync::OnceLock<(Millis, std::time::Instant)> = std::sync::OnceLock::new();
        let _ = FROM.set((now, std::time::Instant::now()));
        self.clock = || {
            let Some((from, began)) = FROM.get() else {
                return 0;
            };
            from + Millis::try_from(began.elapsed().as_millis()).unwrap_or(0)
        };
        self.now = (self.clock)();
    }

    /// The window is empty until it is known which server is opened.
    pub fn starts_empty(&mut self) {
        let phase = Phase::Starting(None);
        self.screen = Screen::Pairing(Box::new(Pairing {
            phase,
            ..Pairing::default()
        }));
    }

    /// The system takes its time with the token, or another app with the files: the form is shown,
    /// and says that a server is opened where one is known.
    fn starting_tick(&mut self, tx: &mut Tx) -> bool {
        let now = self.time();
        let none = self.machines.known.is_empty();
        let Screen::Pairing(pairing) = &mut self.screen else {
            return false;
        };
        let Phase::Starting(Some(at)) = pairing.phase else {
            return false;
        };
        if now < at {
            tx.wake_at_unix_key(STARTING, at);
            return false;
        }
        pairing.phase = if none {
            Phase::default()
        } else {
            Phase::Opening
        };
        true
    }

    /// After the first frame: goes on with the session of the last time.
    pub fn resume(&mut self) {
        sweep_copies(&self.store);
        // Before anything is written over it.
        self.machines.damaged = self.store.machines_damaged().then_some(
            "The saved pairing could not be read: its file is kept in the app's data folder, and \
             a server that is not listed has to be paired again.",
        );
        self.read_machines();
        self.take_up_run();
        self.start_here();
        if let Screen::Pairing(pairing) = &mut self.screen {
            if let Phase::Starting(until) = &mut pairing.phase {
                // Another running app may hold the files for a while too.
                *until = Some((self.clock)() + FORM_AFTER);
            } else if self.store.asks() && !self.machines.known.is_empty() {
                pairing.phase = Phase::Opening;
            }
        }
        let turn = self.machines.turn;
        self.keep(None, Store::current, move |app, opened, tx| {
            // A vault that said no is not asked again for the other servers.
            let refused = match &opened {
                Some(Err(unopened)) => unopened.why.refusal(),
                _ => None,
            };
            if app.machines.turn == turn {
                if let Some(opened) = opened {
                    app.show_opened(opened, tx);
                } else if let Screen::Pairing(pairing) = &mut app.screen
                    && matches!(pairing.phase, Phase::Opening | Phase::Starting(_))
                {
                    pairing.phase = Phase::default();
                }
            }
            app.connect_others(refused);
            app.outside_resumed();
        });
        // One that cannot be moved now is tried again at the next start.
        self.keep(None, Store::settle, |app, left, _| {
            if matches!(left, Ok(true)) {
                app.say_token_stayed();
            }
            app.read_machines();
        });
    }

    fn say_token_stayed(&mut self) {
        let title = "The Keychain did not take a token";
        let words =
            "It stays in a file that only you can read, and is tried again at the next start.";
        if let Some(main) = self.main_mut() {
            main.notify(notices::Notice::warning(title).text(words).stays());
        } else {
            self.say(format!("{title}. {words}"));
        }
    }

    /// Shows a paired server, or why it cannot be opened.
    fn show_opened(&mut self, opened: Opened, tx: Option<&mut Tx>) {
        match opened {
            Ok(session) => self.show_machine(session, tx),
            Err(unopened) if self.has_other_way(&unopened) => {
                let session = self.without_token(unopened);
                self.show_machine(session, tx);
            }
            Err(unopened) => {
                self.leave_recordings();
                self.machines.current = None;
                self.screen = Screen::Pairing(Box::new(Pairing {
                    phase: Phase::Unopened {
                        environment_id: unopened.environment_id,
                        label: unopened.label,
                        words: unopened.why.to_string(),
                    },
                    ..Pairing::default()
                }));
                self.tell_menu_bar();
            }
        }
    }

    /// `restore` is false where a screen of this server goes over to the new one: what it holds
    /// is all that the files say.
    fn enter(&mut self, session: Session, restore: bool) {
        self.leave_recordings();
        self.machines.current = Some(session.environment_id.clone());
        self.screen = match self.connected(session, restore) {
            Ok(main) => Screen::Main(main),
            Err(error) => Screen::Pairing(Box::new(Pairing::refused("", &error.to_string()))),
        };
        // The window need not be laid out anew for it.
        if let (Screen::Main(main), Some(width)) = (&mut self.screen, self.window.width) {
            main.list_gives_way(width);
        }
        if let Screen::Main(main) = &mut self.screen
            && let Some(words) = self.machines.damaged.take()
        {
            main.notify(notices::Notice::error(words).stays());
        }
        self.tell_menu_bar();
    }

    /// A screen for this session, connecting. One without its token connects over the account, where
    /// it can.
    fn connected(&mut self, session: Session, restore: bool) -> std::io::Result<Box<Main>> {
        if self.is_switched_off(&session.environment_id) {
            return Err(std::io::Error::other(switched_off::OFF));
        }
        let waker = self.waker.clone();
        let environment = session.label.clone();
        // One saved over SSH is reached through its door here, and is no server of this computer.
        let saved = session.clone();
        let environment_id = session.environment_id.clone();
        let wake = move || {
            if let Some(waker) = &waker {
                waker();
            }
        };
        let (origin, way, others, told) =
            if talia_native_client::connect::over_connect(&saved.origin) {
                self.ssh_unlink(&environment_id);
                let machine = self.machine_of_account(&environment_id)?;
                // Empty until the account has said where it is: then nothing makes a link to it.
                let origin = machine.origin();
                let way = Route::over_connect(&saved.origin, machine);
                (origin, way, Vec::new(), server_ways::Told::default())
            } else {
                self.first_ways(session)
            };
        let kept = Some((&saved, self.store.clone()));
        let client = Client::start_over(way, others, kept, wake)?;
        let mut main = Main::new(Server::Live(client));
        main.told = told;
        if self.is_hidden() {
            main.act(Action::Hidden(true));
        }
        main.sharing.on = self.sharing_on();
        main.sharing.saved = Some(saved.origin.clone());
        main.environment = environment;
        main.origin.clone_from(&origin);
        main.sign_in = sign_in::State::at(&saved.origin);
        main.quotes.environment.clone_from(&environment_id);
        main.trail = self.window.trail.clone();
        main.machine.clone_from(&environment_id);
        main.load_scope(self.store.clone(), environment_id.clone());
        main.load_tidy(self.store.clone(), Arc::clone(&self.tidy));
        // Nor has one that is switched off a tab.
        let known: Vec<String> = { self.machines.known.iter() }
            .map(|one| one.environment_id.clone())
            .filter(|id| !self.is_switched_off(id))
            .collect();
        // The file may have been written anew since it was found damaged.
        let damaged = self.machines.damaged.is_some() || self.store.machines_damaged();
        let known = (!damaged).then_some(&*known);
        self.window.row.read(&self.store, &environment_id, known);
        main.load_tabs(
            self.store.clone(),
            environment_id.clone(),
            self.window.row.clone(),
        );
        main.load_file_views(self.store.clone());
        main.set_file_waker(self.waker.clone());
        main.set_pdf_waker(self.waker.clone());
        main.set_picture_waker(self.waker.clone());
        main.set_pull_media_waker(self.waker.clone());
        main.set_page_waker(self.waker.clone());
        main.set_issue_waker(self.waker.clone());
        main.load_page_heights(self.store.clone());
        if self.pages_here {
            main.draw_pages_here();
        }
        main.load_preferences(self.store.clone());
        main.apply_word_wrap(self.store.word_wrap());
        main.load_issue_views(self.store.clone());
        main.load_pull_views(self.store.clone());
        main.load_pull_drafts(self.store.clone(), environment_id.clone());
        main.load_stacks_sent(self.store.clone(), environment_id.clone());
        let microphone = self.microphone.clone();
        main.dictation = dictation::State::of(
            &saved,
            microphone,
            self.waker.clone(),
            &self.store,
            self.microphones.clone(),
        );
        let reading = self.store.read_aloud();
        main.dictation.set_speaker(self.speaker.clone());
        main.set_clips(self.clips.clone(), self.waker.clone());
        main.set_web_engine(self.web_engine.clone(), self.waker.clone());
        if self.is_state_here(&environment_id, &saved.origin) {
            main.awaits_server_here();
        }
        main.open_in.here = self.editors_here.clone();
        if self.is_over_ssh(&environment_id, &saved.origin) {
            main.open_in.ssh = self.ssh.target(&environment_id);
        }
        main.read_aloud = read_aloud::State::of(self.speaker.clone(), self.waker.clone(), reading);
        main.keep_unsent_of(&self.store, &environment_id, restore);
        main.load_outbox(&self.store, &environment_id, self.clock);
        main.watch_config();
        main.watch_clones();
        main.watch_restoring();
        main.window_is(!self.away, self.time());
        main.threads.closed = self.is_window_closed();
        Ok(Box::new(main))
    }

    /// The window got the user's eyes, or lost them.
    pub(crate) fn window_focus(&mut self, focused: bool) {
        // Ctrl may be let go where the window does not hear it.
        if !focused {
            self.recent.drop_list();
        }
        self.away = !focused;
        if focused {
            self.woke(Wake::Seen);
            // Screen Recording may have been allowed meanwhile.
            self.sync_snapshot_shortcut();
        } else {
            self.drop_hints();
        }
        let now = self.time();
        self.each_on_window(|app| {
            let Some(main) = app.main_mut() else {
                return false;
            };
            // The question of a merge ends where the window is left.
            if !focused {
                main.disarm_pulls();
                // A key let go elsewhere is not heard of here.
                main.set_pull_speed(false);
                main.command_held = false;
            }
            main.window_is(focused, now);
            main.visit(now);
            false
        });
    }

    pub fn pair(&mut self) {
        if self.just_filled() {
            return;
        }
        // One thing at a time, as in the web app's dialog.
        if self.ssh.adding() {
            return;
        }
        let waker = self.waker.clone();
        // Another running app may have changed the server that gets a way.
        let route = self.adds_route_to().map(str::to_owned);
        if route.is_some() {
            self.read_machines();
        }
        let gone = route.is_some_and(|id| self.name_of(&id).is_none());
        let device = self.device_key();
        let Screen::Pairing(pairing) = &mut self.screen else {
            return;
        };
        // A server that was being opened does not take the screen from this.
        self.machines.turn += 1;
        self.machines.said = None;
        // While the question stands the code is used up: asking again would throw it away.
        if matches!(pairing.phase, Phase::Asking | Phase::Replace { .. }) {
            return;
        }
        let read =
            talia_native_client::Pairing::from_fields(&pairing.link.text, &pairing.code.text);
        // Said before the code is used up: a way that works is not paired anew by this.
        let known = |link: &talia_native_client::Pairing| {
            let of = { pairing.expected.as_ref() }.filter(|_| pairing.adds_route);
            of.is_some_and(|(id, _)| self.machines.has_way_at(id, &link.origin))
        };
        pairing.phase = match read {
            Ok(_) if gone => Phase::Refused(add_way::GONE.to_owned()),
            Ok(link) if known(&link) => Phase::Refused(add_way::KNOWN.to_owned()),
            Ok(link) => {
                let answer = Latest::default();
                if let Some(waker) = waker {
                    answer.set_waker(waker);
                }
                let expected = { pairing.expected.as_ref() }.map(|(machine, _)| machine.clone());
                answer.request(link, move |link| {
                    let paired =
                        pair_by_address_blocking(&link, expected.as_deref(), device.as_ref());
                    paired.map_err(|error| error.to_string())
                });
                pairing.asked = Some(self.machines.ask(answer, pairing.adds_route));
                Phase::Asking
            }
            Err(error) => Phase::Refused(error.to_string()),
        };
    }

    /// When something drawn changes by itself: the age of a thread, or the length of a running turn.
    fn next_change(&self) -> Option<Millis> {
        let front = self.main()?;
        let beside = self.machines.parked_screens().filter(|main| !main.aside);
        { std::iter::once(front).chain(beside) }
            .filter_map(|main| self.next_change_of(main))
            .chain(self.labels_change_at(front))
            .chain(front.config_wait_ends_at())
            // Also of those that are not on the window: their rows are in its list.
            .chain({ self.machines.parked_screens() }.filter_map(Main::config_wait_ends_at))
            .chain(self.left_recordings_due())
            .chain(self.providers_checked_changes(front))
            .min()
    }

    /// For tests: Rune's next timer may be another one, which is due earlier.
    #[doc(hidden)]
    pub fn wakes_next_at(&self) -> Option<Millis> {
        self.next_change()
    }

    /// When "Checked 5m ago" on the open providers page reads differently.
    fn providers_checked_changes(&self, front: &Main) -> Option<Millis> {
        let open = front.settings_page() == Some(settings::Page::Providers);
        if !open || matches!(front.server, Server::Scripted(_)) {
            return None;
        }
        let about = front.settings_about();
        let subject = about.and_then(|machine| self.server_screen(machine));
        subject
            .unwrap_or(front)
            .providers_checked_changes_at(self.now)
    }

    fn next_change_of(&self, main: &Main) -> Option<Millis> {
        if matches!(main.server, Server::Scripted(_)) {
            return None;
        }
        let panes = main.of_panes(|main| {
            let counts = main.works_since().is_some() || main.setup_since().is_some();
            let second = (counts || main.rows.iter().any(Entry::counts_seconds))
                .then(|| self.now - self.now % 1_000 + 1_000);
            let background = main.background_due(self.now);
            let next = self.now - self.now % 1_000 + 1_000;
            let due = { second.into_iter().chain(main.advance_at) }
                .chain(main.turn_stop_due(self.now))
                .chain(main.resume_due(self.now))
                .chain(background)
                .chain(main.put_away_ages_at(self.now))
                .chain(main.pill_due(self.now))
                .chain(main.workflows_changes_at(self.now))
                .chain(main.subagents_change_at(self.now))
                .min();
            // Asked last: it is much to put together, and never due before the next second.
            match due {
                Some(at) if at <= next => due,
                _ => due
                    .into_iter()
                    .chain(main.lineage_changes_at(self.now))
                    .min(),
            }
        });
        let pages = main.of_all_panes(|main| main.browser_due());
        let recordings = main.recordings_due();
        let git = main.git_changes_at(self.now);
        let tasks = main.scheduled_changes_at(self.now);
        let banners = main.of_panes(|main| main.banners_due(self.now));
        let note = main.dictation_changes_at();
        let beside = { main.counts_beside() }.then(|| self.now - self.now % 1_000 + 1_000);
        { git.into_iter().chain(tasks) }
            .chain(panes.into_iter().chain(pages).flatten())
            .chain(recordings)
            .chain(main.side_advance_at())
            .chain(beside)
            .chain(main.linked_retry_at())
            .chain(banners.into_iter().flatten())
            .chain(main.offline_changes_at(self.now))
            .chain(main.icons_due())
            .chain(note)
            .chain(main.access_changes_at(self.now))
            .min()
    }

    fn take_pairing(&mut self) -> bool {
        let mut any = false;
        while let Some(answered) = self.machines.answered_pairing() {
            any = true;
            let pairing = match &mut self.screen {
                Screen::Pairing(pairing) if pairing.asked == Some(answered.number) => pairing,
                _ => {
                    self.keep_left_pairing(answered);
                    continue;
                }
            };
            pairing.asked = None;
            match answered.answer {
                Err(reason) => pairing.phase = Phase::Refused(reason),
                Ok(session) if answered.adds_route => {
                    self.take_way(session, None, (false, answered.number));
                }
                // Whoever answers can claim to be a saved server: it gets no place unasked.
                Ok(session) => match self.gives_way_asked(&session) {
                    Some(was) => {
                        let session = Box::new(session);
                        let asked = (self.clock)();
                        if let Screen::Pairing(pairing) = &mut self.screen {
                            pairing.phase = Phase::Replace {
                                was,
                                session,
                                asked,
                            };
                        }
                    }
                    None => self.take_session(session),
                },
            }
        }
        any
    }
}

/// What is about to go while something is unsaved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parting {
    /// The app.
    Quit,
    /// Its window.
    Close,
}

/// A quit waits for the person's word while a definition file is not saved, and for the files of
/// the panel, which are written by themselves.
pub fn quit_requested(app: &mut App, tx: &mut Tx) -> QuitResponse {
    // While the files are waited for or asked about, the drafts have been answered.
    if app.leaving().is_none() && app.ask_before(Parting::Quit) {
        // The question is in the window, which may be closed, hidden or minimised.
        app.come_forward(tx);
        QuitResponse::Defer
    } else {
        app.quit_asked(tx)
    }
}

/// So does closing the window, where the app ends with it.
pub fn close_requested(app: &mut App, tx: &mut Tx) -> CloseResponse {
    if let Some(answer) = app.put_away(tx) {
        answer
    } else if app.leaving().is_none() && app.ask_before(Parting::Close) {
        CloseResponse::Defer
    } else if app.files_allow(Parting::Close, tx) {
        CloseResponse::Close
    } else {
        CloseResponse::Defer
    }
}

impl App {
    /// True when the person is asked: some server's screen, shown or not, holds a draft, a
    /// typed secret that cannot be sent, or a comment box that was not added.
    fn ask_before(&mut self, parting: Parting) -> bool {
        self.read_machines();
        let current = self.machines.current.as_deref().unwrap_or_default();
        let shown = self.main().map(|main| (current, main));
        let drafts: Vec<String> = (shown.into_iter())
            .chain(self.machines.every_parked_by_id())
            .flat_map(|(id, main)| {
                let server = (self.machines.known.iter())
                    .find(|one| one.environment_id == id)
                    .map_or("this server", |one| one.label.as_str());
                let unsaved = main.unsaved_work(true).into_iter();
                unsaved.map(move |what| format!("{what} on {server}"))
            })
            .collect();
        let unsaved = !drafts.is_empty();
        if unsaved {
            self.parting = Some(parting);
            self.parting_drafts = drafts;
        }
        unsaved
    }

    /// What would be lost, each as "file on server".
    #[must_use]
    pub fn parting_drafts(&self) -> &[String] {
        &self.parting_drafts
    }

    #[must_use]
    pub fn parting(&self) -> Option<Parting> {
        self.parting
    }

    pub fn answer_parting(&mut self, yes: bool, tx: &mut Tx) {
        match self.parting.take() {
            // The definitions are given up; the files of the panel have a question of their own.
            Some(Parting::Quit) if yes => {
                if self.quit_asked(tx) == QuitResponse::Quit && !self.stays_for_agents(tx) {
                    tx.quit();
                }
            }
            Some(Parting::Close) if yes => {
                if self.files_allow(Parting::Close, tx) {
                    tx.close_window();
                }
            }
            Some(Parting::Quit) => {
                self.updater.stays();
                tx.cancel_quit();
            }
            Some(Parting::Close) | None => {}
        }
    }
}

/// Before the app is gone: what was typed last is written, and each server's copy. What takes time
/// is left to [`last_work`], which ends the server the app started.
pub fn quit(app: &mut App, tx: &mut Tx) {
    window_frame::quitting(app, tx);
    app.outside.leaving();
    app.commit_page_machine();
    app.each_on_window(|app| {
        app.end_recordings();
        if let Some(main) = app.main_mut() {
            // A recording under way is not lost: it goes into its draft, which is written below.
            main.keep_recording();
            main.commit_typed();
            main.save_project_title();
            main.flush_unsent();
            main.keep_pull_talk();
            // Else the page of a file runs on at the server. Sent before the copy below is written.
            main.leave_file_pages();
        }
        false
    });
    if let Some(main) = app.main_mut() {
        main.drop_films();
    }
    app.machines.every_parked().for_each(Main::drop_films);
    // What was typed on a page about all servers goes to the others too.
    app.hand_out_settings();
    app.tend_project_copies();
    app.flush_parked();
    // Before the copies, which are written only for a server that is saved.
    app.finish_keeping();
    app.keep_before_quit();
    app.keep_icons();
    app.ssh.leave(&mut app.last_work);
    app.leave_connect();
    app.leave_here();
    app.keep_run();
    // Last: from here on this thread writes nothing. An update waits for the end of the process.
    app.updater.leaves();
    // Nobody asks for the rest then, and the process is ended right after this.
    if rune::session_ending() {
        app.last_work.finish();
    }
}

/// The web app's "Font smoothing", which is `-webkit-font-smoothing: antialiased` while it is on.
/// Elsewhere than on a Mac Rune draws its own way, and the web app offers no switch.
fn smoothing(device: &Device) -> Option<FontSmoothing> {
    let thin = look_settings::font_smoothing(device);
    cfg!(target_os = "macos").then_some(if thin {
        FontSmoothing::Off
    } else {
        FontSmoothing::On
    })
}

pub fn setup(app: &mut App, waker: Waker) {
    app.releases.set_waker(waker.clone());
    app.updater.versions.set_waker(waker.clone());
    app.math.set_waker(waker.clone());
    app.icons.set_waker(waker.clone());
    app.internet.heard.on_change(waker.clone());
    app.waker = Some(waker);
}

impl App {
    /// "Save again" and "Restart to update" of a message. It may stand on any server, one that
    /// is out of sight too, and what it asks for is the app's: done at once, and once.
    fn hear_asked(&mut self) -> bool {
        let shown = match &mut self.screen {
            Screen::Main(main) => Some(&mut **main),
            Screen::Pairing(_) => None,
        };
        let (mut save, mut update, mut later, mut now) = (false, false, false, false);
        for main in shown.into_iter().chain(self.machines.every_parked()) {
            save |= std::mem::take(&mut main.save_again);
            update |= std::mem::take(&mut main.update_asked);
            later |= std::mem::take(&mut main.restart_later);
            now |= std::mem::take(&mut main.restart_now);
        }
        if save {
            self.save_again();
        }
        if update {
            self.press_update();
        }
        if later {
            self.restart_later();
        } else if now {
            self.restart_now();
        }
        save | update | later | now
    }
}

/// Runs when something woke the window. True when there is something new to draw.
pub fn poll(app: &mut App, _clock: f64, tx: &mut Tx) -> bool {
    // The window is gone and everything is written: nothing is started or told any more.
    if app.last_work.begun() {
        return false;
    }
    app.news.places.over();
    app.news.heard += 1;
    if let Some(mode) = app.smoothing.take() {
        tx.set_font_smoothing(mode);
    }
    let mut changed = app.hear_keeper(tx);
    changed |= app.starting_tick(tx);
    changed |= app.hear_asked();
    changed |= app.take_pairing();
    changed |= app.tend_linked(tx);
    changed |= app.connect_tick(tx);
    changed |= app.follow_switches(tx);
    let (again, told) = app.releases_tick(app.time());
    changed |= told;
    changed |= app.updater_tick(tx);
    changed |= app.theme_search_tick();
    if let Some(due) = again {
        tx.wake_at_unix_key(releases::WAKE, due);
    }
    app.look_past_parting();
    changed |= app.hear_parked();
    changed |= app.follow_page_machine(tx);
    changed |= app.tend_page_machine();
    changed |= app.follow_local_question();
    changed |= app.drop_unseen_tailnet();
    changed |= one_row::pass_keyboard(app, tx);
    app.sync_forwards();
    changed |= app.math.changed();
    changed |= app.hear_here();
    let heard = app.time();
    let mut wakes = Wakes::default();
    changed |= app.each_on_window(|app| app.main_mut().is_some_and(|main| main.hear(heard, tx)));
    // After every list was heard: one that was just read from the disk is drawn with its icons.
    changed |= app.icons_tick(heard);
    if let Some(due) = app.icons.write_due(heard) {
        tx.wake_at_unix_key(favicons::WAKE, due);
    }
    changed |= app.share_project_icons();
    // After what a restart waits for was heard.
    let (due, told) = app.versions_tick(app.time());
    changed |= told;
    let versions = due;
    let (due, told) = app.everything_tick(app.time());
    changed |= told;
    if let Some(due) = due {
        tx.wake_at_unix_key(everything::WAKE, due);
    }
    // A run that is through with the others has just come to this app.
    let due = versions.into_iter().chain(app.updater.versions.again());
    if let Some(due) = due.min() {
        tx.wake_at_unix_key(updater::versions::WAKE, due);
    }
    if app.updater.versions.takes_a_look() {
        tx.read_elements(|app: &mut App, shown, tx| {
            if !app.window_looked(crate::keys::in_use(shown)) {
                tx.live_only();
            }
        });
    }
    // After the servers, shown or not, were heard.
    // Before the settings: what a server did not take is said there.
    changed |= app.tend_action_copies();
    changed |= app.tend_everywhere();
    changed |= app.tend_connect_devices(tx);
    changed |= app.tend_unencrypted();
    changed |= app.tell_of_an_hour();
    changed |= app.tend_host_requests(tx);
    changed |= app.tend_dock_icon();
    app.tend_own_sign_in();
    changed |= app.tend_connect_switch(tx);
    changed |= app.tend_connect_setup(tx);
    changed |= app.tend_project_copies();
    changed |= app.tend_server_themes();
    changed |= app.use_saved_key() | app.tend_voice() | app.relay_voice();
    changed |= app.pass_mark_on(tx);
    changed |= app.relay_handoff_links();
    changed |= app.tend_link_several();
    changed |= app.settle_link_pick();
    changed |= app.tend_link_choices();
    changed |= app.relay_adoptions();
    changed |= app.relay_added(tx);
    changed |= app.relay_sought(tx);
    changed |= app.go_on_from_parted(tx);
    changed |= app.settle_profile_deletions();
    changed |= app.tend_import(app.time());
    if let Some(due) = app.import_due() {
        tx.wake_at_unix_key(browser_import::WAKE, due);
    }
    changed |= app.relay_thread_files();
    changed |= app.tend_welcome();
    app.follow_bindings();
    app.follow_menu_keys();
    app.note_visit();
    changed |= app.recent_tick(app.time(), tx);
    if let Some(due) = app.report_tick(heard) {
        tx.wake_at_unix_key(report_box::WAKE, due);
    }
    changed |= app.hints_due(heard);
    changed |= app.each_on_window(|app| {
        crate::sign_in_view::open_waiting(app, tx) | crate::media::open_checked(app, tx)
    });
    changed |= app.scratch_tick(tx);
    changed |= app.spread_tick(tx);
    changed |= app.pull_machines_tick();
    changed |= app.tasks_tick(app.time(), tx);
    let now = app.time();
    changed |= app.usage_tick(now);
    changed |= app.limits_tick(now, tx);
    changed |= app.ssh_tick(tx);
    // After every connection was heard, and before their notices look at the time.
    changed |= app.tend_internet();
    if let Some(due) = app.internet_due() {
        tx.wake_at_unix_key(internet::WAKE, due);
    }
    let now = (app.clock)();
    changed |= app.each_on_window(|app| {
        app.follow_pull_media();
        app.follow_pull_timeline(now)
    });
    changed |= app.machines.wake_parked(now);
    app.follow_agent_rows();
    let (over, due) = app.pressure_tick(now);
    changed |= over;
    if let Some(due) = due {
        tx.wake_at_unix_key(PRESSURE, due);
    }
    app.follow_ahead(now, tx);
    app.follow_new_folders();
    let focused = app.main().is_some_and(Main::viewing);
    let look = (app.in_use).look(rune::last_input(), tx.window_visible(), focused, now);
    let mut due = app.glance_tick(now, look.used);
    // The settings and the usage lie over the panes of every server on the window.
    let covered = app.main().is_some_and(Main::panes_covered);
    let front = app.fronted().to_owned();
    app.each_on_window(|app| {
        let place = if covered {
            in_use::Place::Covered
        } else if app.fronted() == front {
            in_use::Place::Front
        } else {
            in_use::Place::Beside
        };
        if let Some(main) = app.main_mut() {
            let pull = main.pull_watch_tick(now, look, place);
            let lists = main.lists_watch_tick(now, look, place);
            due = [due, pull, lists].into_iter().flatten().min();
        }
        false
    });
    if let Some(due) = due {
        tx.wake_at_unix_key(MARKS, due);
    }
    changed |= app.each_on_window(|app| {
        { app.main_mut() }.is_some_and(|main| main.tick_first(now, &mut wakes))
    });
    changed |= app.follow_drops();
    app.note_servers_here();
    changed |= app.tend_short_list(tx.window_visible(), now);
    changed |= app.say_recordings();
    app.reveal_across();
    changed |= list_motion::tick(app, changed, tx);
    app.reveal_row(tx);
    if let Some(due) = app.follow_list(now) {
        tx.wake_at_unix_key(find::WAKE, due);
    }
    app.hold_pictures(tx);
    let still = app.still.get() || app.away;
    changed |= app.each_on_window(|app| {
        app.lends_films();
        { app.main_mut() }.is_some_and(|main| main.tick(now, still, &mut wakes, tx))
    });
    changed |= app.about_tick();
    changed |= app.tailnet_tick(now, tx.clock());
    if let Some(due) = app.tailnet_due() {
        tx.wake_at_unix_key(tailnet::WAKE, due);
    }
    changed |= app.files_tick_all(now, tx);
    changed |= alerts::tick(app, now, tx);
    // Once, with the server that has the keyboard in front: never from one on the window to the next.
    app.bring_notices();
    changed |= app.each_on_window(|app| notices::poll(app, now, &mut wakes, tx));
    changed |= app.step_adding();
    changed |= app.step_sharing();
    wakes.at(second_machine::WAKE, app.adding_due());
    changed |= app.each_on_window(|app| updates::tick(app, now, tx));
    changed |= outside::tick(app, now, tx);
    changed |= window_frame::tick(app, now, tx);
    closing::tick(app, now, tx);
    changed |= snapshot_settings::tick(app, now, tx);
    app.each_on_window(|app| {
        activity::tick(app, now, tx);
        false
    });
    changed |= app.each_on_window(|app| {
        app.main_mut().is_some_and(|main| {
            let changed = main.tick_dictation(now, tx) | main.tick_read_aloud(now, tx);
            main.send_marked(now, tx);
            changed
        })
    });
    changed |= app.tick_page_machine(now, tx);
    // What was heard by the microphones just now.
    changed |= app.relay_voice();
    changed |= app.tell_keys();
    changed |= app.window_asks();
    changed |= one_row::pass_keyboard(app, tx);
    crate::pane_view::note_front(app, tx);
    crate::pane_view::note_link(app, tx);
    changed |= crate::pane_view::settle_caret(app, tx);
    changed |= crate::pane_view::note_side(app, tx);
    crate::pane_view::note_split(app, tx);
    changed |= app.share_choices();
    changed |= app.drop_unseen_removal();
    changed |= app.drop_unseen_switch();
    changed |= app.drop_unseen_way();
    changed |=
        app.each_on_window(|app| { app.main_mut() }.is_some_and(Main::drop_unseen_questions));
    changed |= app.next_change().is_some_and(|due| due <= now);
    news::tick(app, tx);
    changed |= low_limits::tick(app, now, tx);
    // After whatever changed: it looks for itself whether there is something to write.
    changed |= app.each_on_window(|app| {
        { app.main_mut() }.is_some_and(|main| main.keep_unsent() | main.keep_pull_talk())
    });
    for (key, due) in wakes.0 {
        tx.wake_at_unix_key(key, due);
    }
    // What two servers wait for under one key is waited for by the last one only.
    if app.side_by_side() {
        tx.wake_at_unix_key(BESIDE, now + 1_000);
    }
    if changed {
        app.now = now;
    }
    if let Some(due) = app.next_change() {
        tx.wake_at_unix_key(TIME, due);
    }
    changed
}

/// When a server on the window is to be looked at again, the soonest of them for each key.
#[derive(Default)]
struct Wakes(HashMap<WakeKey, Millis>);

impl Wakes {
    fn at(&mut self, key: WakeKey, due: Option<Millis>) {
        if let Some(due) = due {
            let soonest = self.0.entry(key).or_insert(due);
            *soonest = due.min(*soonest);
        }
    }
}

impl Main {
    /// What the server has said. True when there is something new to draw.
    fn hear(&mut self, now: Millis, tx: &mut Tx) -> bool {
        self.note_time(now);
        self.note_ways_time(now);
        self.note_access_time(now);
        self.page_time(now);
        // What a replaced connection said last is not said again by the new one for a while.
        self.leave_gone_thread(tx);
        let mut changed = self.hear_pages(now);
        changed |= self.take_news(tx);
        changed |= self.stamp_sent(now);
        changed |= self.hear_pictures();
        changed |= self.send_held(tx);
        changed |= self.send_approved(tx);
        self.each_pane(|main| changed |= main.follow_suggestion());
        self.every_pane(|main| changed |= main.answer_pull_reveal(tx));
        changed
    }

    /// What is due by now, before the list of all servers is looked at.
    fn tick_first(&mut self, now: Millis, wakes: &mut Wakes) -> bool {
        let mut changed = false;
        // Nothing of the server says that a snooze is over.
        if self.wake_due(now) {
            if self.lists_short() {
                self.list_news(true);
            }
            changed = true;
        }
        self.settle_limits();
        self.offline_tick(now);
        changed |= self.config_wait_tick(now);
        changed |= self.side_advance_due(now);
        changed |= self.linked_retry_due(now);
        self.each_pane(|main| {
            if main.advance_at.is_some_and(|due| due <= now) {
                main.advance();
                changed = true;
            }
            changed |= main.release_pill(now);
            changed |= main.age_pill(now);
            changed |= main.name_step(now);
            let list = Arc::clone(&main.view.shell);
            wakes.at(VISIT, main.visit(now));
            changed |= !Arc::ptr_eq(&list, &main.view.shell);
        });
        self.every_pane(|main| {
            main.forget_failed_visit();
            main.send_due_size(now);
            // A file's page follows what was written, read or closed since.
            main.sync_file_page();
        });
        changed | self.tick_recordings(now)
    }

    /// And after it.
    fn tick(&mut self, now: Millis, still: bool, wakes: &mut Wakes, tx: &mut Tx) -> bool {
        let (mut synced, due) = self.tick_whole(now);
        wakes.at(file_tools::whole::WAKE, due);
        self.each_pane(|main| {
            let (turned, due) = main.sync_line_tick(now);
            synced |= turned;
            wakes.at(sync_line::WAKE, due);
        });
        self.each_pane(|main| {
            wakes.at(navigate::WAKE, main.find_tick(now));
            crate::navigate_view::show(main, tx);
        });
        self.every_pane(|main| {
            let due = crate::navigate_view::tick_side(main, now, tx);
            wakes.at(navigate::WAKE, due);
        });
        let mut quotes = false;
        self.each_pane(|main| {
            let (rests, due) = main.quote_tick(now);
            quotes |= rests;
            wakes.at(quotes::WAKE, due);
        });
        wakes.at(palette::WAKE, self.palette_tick(now));
        wakes.at(pullwork::WAKE, self.preview_tick(now));
        self.each_pane(|main| wakes.at(HINGE, main.duo_tick(now)));
        wakes.at(REWIND, self.rewind_clock(now));
        wakes.at(on_its_way::WAKE, self.sent_due());
        wakes.at(turn_ends::WAKE, self.ends_due());
        let (mut changed, due) = self.issue_card_tick(now);
        wakes.at(issue_links::WAKE, due);
        let (turned, due) = self.found_light_tick(now);
        changed |= turned;
        wakes.at(find::LIT, due);
        let (turned, due) = self.segment_tick(now);
        changed |= turned;
        wakes.at(usage_segment::WAKE, due);
        let (turned, due) = self.thread_card_tick(now);
        changed |= turned | quotes;
        wakes.at(glance::card::WAKE, due);
        let (turned, due) = self.link_card_tick(now);
        changed |= turned;
        wakes.at(links::WAKE, due);
        self.every_pane(|main| {
            let (turned, due) = main.pull_size_tick(now);
            changed |= turned;
            wakes.at(pull_stacks::WAKE, due);
        });
        let (turned, due) = self.checkout_tick(now);
        changed |= turned;
        wakes.at(starts::pull::WAKE, due);
        wakes.at(LOAD, self.load_tick(now));
        wakes.at(upkeep::diagnostics::WAKE, self.diagnostics_tick(now));
        changed |= self.code_blocks.expire(now);
        changed |= self.expire_app_code_copied(now);
        changed |= self.browse.file.expire(now);
        changed |= self.file_pictures_arrived();
        changed |= self.hear_pdf();
        changed |= self.hear_sheets(tx);
        self.every_pane(|main| {
            let (searched, due) = main.pdf_tick(now);
            changed |= searched;
            wakes.at(pdf::WAKE, due);
            // A search that found its first page goes there, whenever the page's text came.
            if let Some(top) = main.pdf_jump() {
                tx.scroll_to_y(crate::pdf_view::pages_key(main), top);
                changed = true;
            }
        });
        // A file's page and a pull request's have pictures too.
        self.every_pane(|main| changed |= main.answer_pictures_arrived());
        let scale = tx.scale();
        self.every_pane(|main| {
            main.see_scale(scale);
            if let Some(image) = main.take_copied(now) {
                viewer::sized::copy(&image, tx);
            }
        });
        self.get_pictures_ahead(now);
        if !tx.window_visible() {
            self.pause_players(true);
        }
        changed |= self.tick_full_player();
        changed |= self.tick_viewer();
        self.every_pane(|main| {
            let (turned, due) = main.tick_players(now);
            changed |= turned;
            wakes.at(players::WAKE, due);
        });
        if tx.window_visible() {
            let (turned, due) = self.tick_next_player(now);
            changed |= turned;
            wakes.at(players::WAKE, due);
        }
        self.every_pane(|main| {
            let (turned, due) = main.tick_file_web(now);
            changed |= turned;
            wakes.at(crate::web_engine::WAKE, due);
        });
        let (turned, due) = self.tick_live(now);
        changed |= turned;
        wakes.at(crate::web_engine::WAKE, due);
        let (turned, due) = self.tick_here(now);
        changed |= turned;
        wakes.at(crate::web_engine::WAKE, due);
        if self.keyboard_here(tx) {
            wakes.at(crate::web_engine::WAKE, Some(now));
            changed = true;
        }
        self.trial_of_media();
        self.trial_of_page();
        self.trial_of_app();
        self.trial_of_tab();
        self.still_sent_tiles();
        self.every_pane(|main| changed |= main.pull_media_arrived());
        changed |= self.issues_tick(now);
        changed |= self.registry_tick(now);
        changed |= self.pulls_tick(now);
        wakes.at(pull_edit::WAKE, self.pull_edit_tick(now));
        wakes.at(comment_help::WAKE, self.help_tick(now));
        changed |= self.tick_git(now);
        self.each_pane(|main| main.resume_tick(now));
        changed |= self.access_tick(now);
        let (turned, due) = self.guest_share_tick(now);
        changed |= turned;
        wakes.at(guest_share::WAKE, due);
        wakes.at(browse::WAKE, self.browse_tick(now));
        wakes.at(device_settings::WAKE, self.ask_rights_again(now));
        self.every_pane(|main| {
            let (drawn, due) = main.terminal_tick(now, still);
            changed |= drawn;
            wakes.at(crate::terminal_view::WAKE, due);
        });
        // After all that decides what the pill says.
        self.each_pane(|main| main.lend_pill_room(now, tx));
        let (turned, due) = self.own_page_tick(now);
        wakes.at(own_page::WAKE, due);
        let (unveiled, due) = self.page_room_tick(now);
        changed |= unveiled;
        wakes.at(own_page::WAKE, due);
        changed | synced | turned
    }
}

impl Main {
    #[must_use]
    pub fn new(server: Server) -> Self {
        Self {
            panes: Panes::default(),
            field: Field::default(),
            spread: spread::Machine::default(),
            sharing: pull_sharing::Held::default(),
            told: server_ways::Told::default(),
            server,
            #[cfg(debug_assertions)]
            asked: crate::wire_guard::Asked::default(),
            origin: String::new(),
            closing: None,
            returned: Vec::new(),
            view: View {
                retry_in: std::time::Duration::ZERO,
                way: None,
                found: Arc::default(),
                pairing: None,
                unencrypted: Default::default(),
                connection: Connection::START,
                shell: Arc::default(),
                thread: None,
                beside: Arc::default(),
                run: None,
                changes: None,
                no_repository: false,
                folders: Arc::default(),
                details: Arc::default(),
                catalog: Arc::default(),
                branches: Arc::default(),
                brought: Default::default(),
            },
            search: TextEdit::new(""),
            sidebar_hidden: false,
            list_gave_way: None,
            aside: false,
            ahead: Vec::new(),
            new_folders: Vec::new(),
            sent: 0,
            beside: beside::Beside::default(),
            left_by_link: false,
            alternate_held: false,
            command_held: false,
            working_open: None,
            snoozed_open: None,
            settled_open: None,
            trail: going::Trail::default(),
            readings: reading_place::Readings::default(),
            lines: crate::line_stays::Lines::default(),
            machine: String::new(),
            drafts: HashMap::new(),
            doubts: HashMap::new(),
            came_back: HashMap::new(),
            fresh: std::collections::HashSet::new(),
            save_again: false,
            update_asked: false,
            shows_routes: None,
            restart_later: false,
            restart_now: false,
            environment: String::new(),
            details_put: HashMap::new(),
            card_floating: None,
            card_inline: std::cell::Cell::new(true),
            corner_room: std::cell::Cell::new(0.0),
            rail_room: std::cell::Cell::new(0.0),
            front: std::cell::Cell::default(),
            listed_over: std::cell::Cell::default(),
            actions_open: false,
            action_form: None,
            asks: HashMap::new(),
            decided: HashMap::new(),
            turn_stops: HashMap::new(),
            waiting: calls::Waiting::default(),
            activity: activity::State::default(),
            alerts: alerts::State::default(),
            keyboard: keyboard::State::default(),
            rewind: rewind::State::default(),
            forks: forks::State::default(),
            linked_threads: linked::State::default(),
            children: children::State::default(),
            request_words: asks::State::default(),
            find: find::State::default(),
            background: background::State::default(),
            missing: missing_folder::State::default(),
            code_blocks: code_blocks::State::default(),
            read_aloud: read_aloud::State::default(),
            pages: pages::State::default(),
            html: html::State::default(),
            mcp_frame: mcp_frame::State::default(),
            palette: palette::State::default(),
            pasted: pasted::State::default(),
            usage: usage::State::default(),
            credit: usage_credit::State::default(),
            viewer: viewer::State::default(),
            shelf: picture_shelf::Shelf::default(),
            shapes: shapes::Shapes::default(),
            players: players::Machine::default(),
            restoring: restoring::State::default(),
            workflows: workflows::State::default(),
            issues: issues::State::default(),
            pulls: pulls::State::default(),
            pull_code: pull_code::State::default(),
            pull_timeline: pull_timeline::State::default(),
            pull_media: pull_media::State::default(),
            pull_review: pull_review::State::default(),
            pull_talk: pull_talk::State::default(),
            pull_branch: pull_branch::State::default(),
            pull_head: pull_head::State::default(),
            link_watch: link_watch::State::default(),
            pull_checks: pull_checks::State::default(),
            pull_stack: pull_stack::State::default(),
            pull_guide: pull_guide::State::default(),
            pull_artifacts: pull_artifacts::State::default(),
            pull_more: pull_more::State::default(),
            late_tried: None,
            late_by_keys: false,
            pull_edit: pull_edit::State::default(),
            comment_help: comment_help::State::default(),
            issue_links: issue_links::State::default(),
            plan_saves: HashMap::new(),
            limits_panel: limits_panel::State::default(),
            links: links::State::default(),
            small_menu: None,
            thread_pulls: thread_pulls::State::default(),
            handoff: handoff::State::default(),
            families: families::State::default(),
            handoff_link: handoff_link::State::default(),
            link_errands: link_several::Errands::default(),
            thread_drop: thread_drop::State::default(),
            browser: browser::State::default(),
            browser_mark: browser_mark::State::default(),
            browser_style: browser_style::State::default(),
            browser_extras: browser_extras::Kept::default(),
            floats: HashMap::new(),
            devices: devices::State::default(),
            devices_tools: devices_tools::State::default(),
            dictation: dictation::State::default(),
            changes: changes::State::default(),
            counted: HashMap::new(),
            review: review::State::default(),
            commits: commits::State::default(),
            open_in: open_in::State::default(),
            places: places::State::default(),
            right: right::State::default(),
            scheduled: scheduled::State::default(),
            settings: settings::State::default(),
            sign_in: sign_in::State::default(),
            codex_setup: codex_setup::State::default(),
            terminal: terminal::State::default(),
            threads: threads::State::default(),
            many: many::State::default(),
            unsent: unsent::State::default(),
            on_its_way: on_its_way::State::default(),
            ends: turn_ends::State::default(),
            ways: ways::State::default(),
            feedback: feedback::State::default(),
            recall: recall::State::default(),
            glance: glance::State::default(),
            issue_watch: issue_watch::State::default(),
            lists_watch: lists_watch::State::default(),
            tidy: tidy::State::default(),
            outbox: outbox::Outbox::default(),
            thread_menu: thread_menu::State::default(),
            guest_share: guest_share::State::default(),
            archive: archive::State::default(),
            tabs: tabs::State::default(),
            layout_editor: layout_page::Editor::default(),
            panels_offered: Default::default(),
            drag: carry::State::default(),
            appearance: appearance::State::default(),
            shortcuts: shortcuts::State::default(),
            notices: notices::State::default(),
            offline: offline::State::default(),
            first_run: first_run::State::default(),
            outside: outside::State::default(),
            updates: updates::State::default(),
            starts: starts::State::default(),
            started: started_workspace::State::default(),
            browse: browse::State::default(),
            file_tools: file_tools::State::default(),
            pdf: pdf::State::default(),
            details_card: details_card::State::default(),
            publish: publish::State::default(),
            native_work: native_work::State::default(),
            pullwork: pullwork::State::default(),
            preferences: preferences::State::default(),
            browser_settings: browser_settings::State::default(),
            snooze_options: snooze_options::State::default(),
            everywhere: everywhere::State::default(),
            providers: providers::State::default(),
            generators: text_generators::State::default(),
            usage_sources: usage_sources::State::default(),
            project_setup: project_setup::State::default(),
            access_copies: access_copies::State::default(),
            action_copies: action_copies::State::default(),
            forges: forges::State::default(),
            access: access::State::default(),
            tools: tools::State::default(),
            trackers: trackers::State::default(),
            secrets_page: secrets_page::State::default(),
            fault_reports: fault_reports::State::default(),
            report_box: report_box::State::default(),
            device_settings: device_settings::State::default(),
            upkeep: upkeep::State::default(),
            resume: resume::State::default(),
            access_extras: access_extras::State::default(),
            connect_devices: connect_devices::State::default(),
            joins: connect_requests::Message::default(),
            dock_says: dock_icon::Message::default(),
            connect_switch: connect_switch::State::default(),
            own_sign_in: own_sign_in::State::default(),
        }
    }

    fn window_is(&mut self, focused: bool, now: Millis) {
        self.set_viewing(focused);
        self.notices_focus(focused, now);
        if !focused {
            self.dictation_unheld(now);
        }
    }

    pub fn act(&mut self, action: Action) {
        self.sent += u64::from(matches!(action, Action::Send { .. }));
        if matches!(action, Action::Open(_) | Action::OnScreen(_)) {
            self.add_new_folders();
        }
        match &mut self.server {
            Server::Live(client) => client.act(action),
            Server::Scripted(actions) => {
                #[cfg(debug_assertions)]
                self.asked.sent(&action);
                actions.push(action);
            }
        }
    }

    /// The signs of life of the server. A scripted one gives none.
    pub(crate) fn signs(&self) -> Signs {
        match &self.server {
            Server::Live(client) => client.signs(),
            Server::Scripted(_) => Signs::default(),
        }
    }

    /// What the pages that run ask of the window.
    fn apply_pages(&mut self, tx: &mut Tx) {
        if let Some(copied) = self.take_page_copy() {
            tx.copy(copied);
        }
        if let Some(key) = self.take_page_paste() {
            let pane = key.0.pane;
            tx.read_clipboard(move |app: &mut App, content, _| {
                crate::pane_view::act_in(app, pane, |app| {
                    if let Some(main) = app.main_mut() {
                        main.own_page_paste(&key, content.text().to_owned());
                    }
                });
            });
        }
        for (key, by) in self.take_page_scrolls() {
            tx.scroll_by_f64(key, None, Some(by));
        }
        self.every_pane(|main| {
            if let Some(text) = main.file_web().and_then(|web| web.copied()) {
                tx.copy(text);
            }
            for url in main.file_web().map(|web| web.links()).unwrap_or_default() {
                if tx.open_url(&url).is_err() {
                    main.notify(notices::Notice::error("Unable to open link").text(url));
                }
            }
        });
        for url in crate::composer::follow(self, tx, Self::open_page_links) {
            if tx.open_url(&url).is_err() {
                self.notify(notices::Notice::error("Unable to open link").text(url));
            }
        }
    }

    fn take_news(&mut self, tx: &mut Tx) -> bool {
        let Server::Live(client) = &mut self.server else {
            return false;
        };
        let news = client.news();
        let mut events: Vec<Event> = std::iter::from_fn(|| client.event()).collect();
        // What was answered was said after the news that are kept, and is not to come before them.
        let told = { events.iter() }.any(|event| !matches!(event, Event::Streamed { .. }));
        let news = self.whole_ends(news, self.time_noted(), told);
        let mut changed = false;
        if let Some(mut view) = news {
            events = self.hear_refused(&view, events);
            let before = self.view.clone();
            let waits = self.has_queued();
            self.wake_in(&mut view);
            self.show(view, tx);
            changed = waits || !self.draws_as(&before);
        }
        self.gather();
        for event in events {
            self.heard(event);
            changed |= !std::mem::take(&mut self.activity.answered);
        }
        self.part_together();
        self.send_marked_now(tx);
        if self.take_rewind_focus() {
            crate::composer::focus(self, tx);
        }
        if let Some(copied) = self.take_browser_copy() {
            tx.copy(copied);
        }
        if let Some(copied) = self.take_link_copy() {
            tx.copy(copied);
        }
        self.apply_pages(tx);
        for url in self.take_forwarded_urls() {
            if tx.open_url(&url).is_err() {
                self.notify(Notice::error("Unable to open in browser").text(url));
            }
        }
        // Once a thread is open: opening the first one clears what was said.
        let back = self.thread_id().is_some() && self.hear_closing() | self.hear_behind();
        if let Some(line) = self.take_jump() {
            tx.scroll_center(crate::file_view::line_key(line));
        }
        if let Some(row) = self.take_found() {
            tx.scroll_center(row);
        }
        self.every_pane(|main| main.take_diff_jump(tx));
        self.each_pane(|main| crate::navigate_view::show(main, tx));
        changed || back
    }

    /// The server goes on telling of a snooze that is over, and what is drawn has it ended already:
    /// else the two would differ at every message.
    pub(super) fn wake_in(&self, view: &mut View) {
        let now = self.time_noted();
        if view.shell.wakes_due(now) {
            Arc::make_mut(&mut view.shell).wake(now);
        }
    }

    /// Whether the window looks as it did with the view `before`: the server said something that
    /// nothing drawn says.
    pub fn draws_as(&self, before: &View) -> bool {
        // Named one by one, so that a new field has to be thought of here.
        let View {
            connection,
            retry_in,
            way,
            found,
            pairing,
            unencrypted,
            shell,
            thread,
            beside,
            changes,
            no_repository,
            folders,
            run,
            details,
            catalog,
            branches,
            // Only counted.
            brought: _,
        } = &self.view;
        let still = |now: &Option<Arc<ThreadView>>, was: &Option<Arc<ThreadView>>| match (now, was)
        {
            (Some(now), Some(was)) => Arc::ptr_eq(now, was),
            (None, None) => true,
            _ => false,
        };
        *connection == before.connection
            && *retry_in == before.retry_in
            && *way == before.way
            && *found == before.found
            && *pairing == before.pairing
            && *unencrypted == before.unencrypted
            && still(thread, &before.thread)
            && (Arc::ptr_eq(beside, &before.beside) || self.beside_draws_as(&before.beside))
            && *changes == before.changes
            && *no_repository == before.no_repository
            && *folders == before.folders
            && *run == before.run
            && Arc::ptr_eq(details, &before.details)
            && Arc::ptr_eq(catalog, &before.catalog)
            && Arc::ptr_eq(branches, &before.branches)
            && (Arc::ptr_eq(shell, &before.shell) || self.shell_draws_as(&before.shell))
    }

    /// Of the threads that are not on the screen, as those loaded ahead, nothing is drawn.
    fn beside_draws_as(&self, before: &HashMap<String, Beside>) -> bool {
        let same = self.of_all_panes(|main| {
            let of = |all: &HashMap<String, Beside>| all.get(main.thread_id()?).cloned();
            match (of(&main.view.beside), of(before)) {
                (Some(now), Some(was)) => now.draws_as(&was),
                (now, was) => now.is_none() && was.is_none(),
            }
        });
        same.into_iter().all(|same| same)
    }

    fn shell_draws_as(&self, before: &talia_native_client::shell::ShellView) -> bool {
        let open = self.of_all_panes(|main| main.thread_id().map(str::to_owned));
        let open: Vec<String> = open.into_iter().flatten().collect();
        self.view.shell.draws_as(before, &open)
    }

    /// What was refused for want of a connection was refused before the connection `view` tells
    /// of: it is heard first, or it would count as lost on that one and never be asked again.
    /// Gives back what is still to be heard after the view.
    pub fn hear_refused(&mut self, view: &View, events: Vec<Event>) -> Vec<Event> {
        let connects = matches!(view.connection, Connection::Connected { .. })
            && !matches!(self.view.connection, Connection::Connected { .. });
        if !connects {
            return events;
        }
        let (refused, rest): (Vec<_>, Vec<_>) = events.into_iter().partition(|event| {
            let refusal = match event {
                Event::Answered { answer, .. } => answer.as_ref().err(),
                Event::Access { answer, .. } => answer.as_ref().err(),
                Event::Fetched { file, .. } => file.as_ref().err(),
                Event::Streamed {
                    news: News::Ended(refusal),
                    ..
                } => refusal.as_ref(),
                _ => None,
            };
            refusal.is_some_and(|refusal| refusal.tag == NOT_REACHED)
        });
        for event in refused {
            self.heard(event);
        }
        rest
    }

    /// Something lies over the thread, or in its place: the settings, a page or a dialog. A
    /// dialog that has the keyboard need not be named here.
    pub(crate) fn covered(&self) -> bool {
        self.settings_page().is_some()
            || self.page().is_some()
            || self.palette().is_some()
            || self.places.adding.is_some()
    }

    /// Draws another view from now on.
    pub fn show(&mut self, view: View, tx: &mut Tx) {
        let was_loaded = self.view.shell.loaded;
        let was_there = self.thread().is_some();
        self.show_at_once(view);
        let chosen = self.selected.is_some();
        let resumed = self.view.shell.loaded && self.resume_tabs();
        self.leave_gone_thread(tx);
        if resumed && !chosen && !self.meant_for_gone() {
            crate::composer::focus(self, tx);
        }
        self.open_run_preview(tx);
        self.compose_after_approval(tx);
        // A message that was asked for in a thread that was not there yet.
        let found = self.take_found();
        if !was_there && self.thread().is_some() {
            // A thread that opens is there at once, at its end, or at what was asked for in it.
            // What is read in the pane beside it stays where it is.
            tx.settle_keep_scroll();
            if found.is_none() && !self.goes_somewhere() {
                tx.scroll_to_bottom_instant(self.scroll_key());
            }
        }
        if let Some(row) = found {
            tx.scroll_center(row);
        }
        if let Some(first) = self.thread_to_open() {
            // Nobody left a thread: what was just said stays.
            let said = self.notice.take();
            let gone = self.meant_for_gone();
            self.switch(&first);
            self.notice = said.or(self.notice.take());
            // Not out of the hands of somebody who types elsewhere by now.
            if gone {
                self.stay_with_gone();
            } else if !self.covered() && tx.focused().is_none() {
                crate::composer::focus(self, tx);
            }
        }
        self.tell_trial(was_loaded, was_there);
    }

    /// The thread a screen without one opens: the first that is listed and that the project
    /// filter shows.
    fn first_to_open(&self) -> Option<String> {
        let mut listed = self.view.shell.threads.iter();
        let first =
            listed.find(|row| row.section != Section::Unlisted && self.in_scope(&row.project_id));
        first.map(|row| row.id.clone())
    }

    /// [`Main::show`] before there is a window.
    pub fn show_at_once(&mut self, mut view: View) {
        let was_away = self.is_away();
        self.connection_changes(&view);
        // The catalog is the configuration's, not the client's.
        if view.catalog.providers.is_empty() {
            view.catalog = Arc::clone(&self.view.catalog);
        }
        let was = matches!(self.view.connection, Connection::Connected { .. });
        let before = std::mem::replace(&mut self.view, view).shell;
        if self.is_away() != was_away {
            self.redraw_linked();
        }
        self.keep_counts();
        self.follow_way();
        let gone = self.follow_unlisted(&before);
        let shell = &self.view.shell;
        if !Arc::ptr_eq(&before, shell) {
            // A list that is there and that a server goes on telling of.
            let told = before.loaded && shell.loaded && !before.copied && !shell.copied;
            let told = told && before.lists == shell.lists;
            // An agent that works says so many times a minute: nothing of the list is new then.
            if !told || !self.shell_draws_as(&before) {
                self.list_news(told);
            }
        }
        self.settle_stops();
        self.outbox_heard();
        self.settle_unanswered();
        self.field.settle(&self.view.shell);
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.access_extras_lost();
            self.connect_devices_lost();
            self.connect_switch_lost();
            self.own_sign_in_lost();
            self.forget_runs();
        } else if !was {
            self.row_session_reconnected();
            self.limits_reconnected();
            self.ask_refused_again();
            self.steps_reconnected();
            self.trackers_reconnected();
            self.forget_credit_question();
            self.pages_reconnected();
            self.device_settings_reconnected();
            self.generators_opened();
            self.every_pane(Self::players_reconnected);
            self.whole_reconnected();
            self.scan_unanswered();
            self.handoff.connections += 1;
            // What was asked before there was a connection failed, and is asked again.
            self.each_pane(|main| {
                main.forget_linked_issues();
                main.forget_unread_names();
            });
        }
        self.report_browser_settings();
        self.forget_started();
        self.bring_back_waiting();
        self.sync_reports();
        self.follow_drafts();
        self.each_pane(|main| {
            main.watch_setup();
            main.watch_queued_edit(None);
            main.settle_requests();
            main.follow_rewind();
            main.tend_pictures(!was);
            main.tend_own_pages();
            if !was {
                main.own_pages_reconnected();
                main.voice_reconnected();
                main.project_page_reconnected();
                main.load_shown_pull();
                main.guide_reconnected();
            }
            main.refold();
            main.follow_background();
            main.follow_missing_folder(!was);
            main.follow_guest_share();
        });
        self.find_target();
        self.reveal_thread();
        self.take_in_terminals();
        self.every_pane(|main| {
            if main.held().is_some() {
                main.tend_pictures(!was);
            }
            if !was {
                main.file_page_reconnected();
                main.viewers_reconnected();
                main.file_pictures_reconnected();
                main.pull_page_reconnected();
                main.issue_comments_reconnected();
            }
            main.load_shown_file();
            main.start_drawn_terminals();
            main.follow_diff();
            main.follow_pull_code();
        });
        self.sync_scheduled();
        self.open_added_project();
        self.open_scratch();
        self.sync_project_setup();
        self.every_pane(Self::load_linked_issues);
        self.open_fork();
        self.each_pane(|main| {
            main.name_relatives();
            main.load_card_pull();
            main.see_workflow_rows();
            main.open_panels_unasked();
        });
        self.every_pane(Self::follow_checkout);
        self.read_families();
        self.close_gone_tabs(&before, &gone);
        self.sync_archive();
        self.watch_workspace();
        self.sync_browser();
        self.sync_details_card();
        self.follow_repositories();
        self.sync_devices();
        self.sync_device_settings();
        self.each_pane(Self::follow_links);
        self.follow_action_form();
        self.settle_moves();
        // An approval or a question of the thread comes with the view.
        self.sync_full();
    }

    /// The chosen thread, once it is loaded or known to be unreadable.
    #[must_use]
    pub fn thread(&self) -> Option<&ThreadView> {
        let thread = &**self.own_thread()?;
        (thread.loaded || thread.problem.is_some()).then_some(thread)
    }

    /// What happened once on the server.
    pub fn heard(&mut self, event: Event) {
        #[cfg(debug_assertions)]
        self.asked.heard(&event);
        match event {
            Event::Sent {
                thread,
                message,
                sequence,
            } => {
                self.about_taken(&message, sequence);
                if !self.app_message_ended(&thread, &message, Ok(sequence)) {
                    self.sending_ended(&thread, &message);
                    self.sent_answered(&thread, &message.id, Some(sequence));
                    self.message_answered(&thread, Some(sequence));
                }
            }
            Event::NotSent {
                thread,
                message,
                reason,
                maybe_arrived,
            } => {
                let failed = Err((reason.as_str(), maybe_arrived));
                if self.about_not_sent(&thread, &message, &reason, maybe_arrived)
                    || self.app_message_ended(&thread, &message, failed)
                {
                    self.sync_full();
                    return;
                }
                self.message_answered(&thread, None);
                self.sending_ended(&thread, &message);
                self.sent_gone(&thread, &message.id);
                // The message that was to start over comes back: so does its arm.
                let fresh = message.fresh && self.fresh.insert(thread.clone());
                // Where the server may have it, what comes back is kept in mind.
                let part = maybe_arrived.then(|| {
                    (
                        came_back::Part::of(&message, fresh),
                        self.field_words(&thread),
                        self.may_have_arrived(&thread),
                    )
                });
                self.field.give_back(&thread, message.pictures);
                self.give_files_back(&thread, message.files);
                self.mark_gone_files(&thread, &reason);
                self.put_back(&thread, message.text);
                self.say_not_sent(&thread, &reason, maybe_arrived);
                if let Some((part, before, doubted)) = part {
                    self.came_back(&thread, part, before, doubted);
                    // The thread may show it already.
                    self.refold_sent(&thread);
                }
            }
            Event::Failed { reason } => {
                self.notify(Notice::error(reason));
            }
            Event::FailedAt { title, reason } => {
                self.notify(Notice::error(title).text(reason));
            }
            Event::Voice { number, heard } => self.voice_heard(number, heard),
            Event::ReadAloud { number, heard } => self.read_aloud_heard(number, heard),
            Event::KeptConfig(config) => self.keep_drawn_config(config),
            Event::NoKeptConfig => self.no_kept_config(),
            Event::OfferWithheld => self.linked_threads.withheld = true,
            Event::Answered { number, answer } => self.answered(number, answer),
            Event::Access { number, answer } => self.access_answered(number, answer),
            Event::PairedAnew => self.paired_anew(),
            Event::Connect { number, heard } => self.connect_heard(number, heard),
            Event::Streamed { number, news } => self.streamed(number, news),
            Event::Fetched { number, file } => self.fetched(number, file),
            // What watches is found by its number, so that every pane can look for its own.
            Event::Seen { number, seen } if number >= devices_tools::HUB => {
                self.every_pane(|main| main.device_hub_seen(number, &seen));
            }
            Event::Seen { number, seen } if number >= browser::driven::HOSTS => {
                self.host_seen(number, &seen);
            }
            Event::Seen { number, seen } if number >= browser::here::DOORS => {
                self.door_seen(number, &seen);
            }
            Event::Seen { number, seen } if number >= details_card::WATCHES => {
                self.forward_seen(number, &seen);
            }
            Event::Seen { number, seen } if number >= devices::WATCHES => {
                self.every_pane(|main| main.device_seen(number, &seen));
            }
            Event::Seen { number, seen } => {
                self.record_seen(number, &seen);
                self.every_pane(|main| main.browser_seen(number, &seen));
            }
            Event::Taken { request } => self.answer_taken(&request),
            Event::NotAnswered {
                thread,
                request,
                feedback,
                reason,
                maybe_arrived,
            } => {
                // A pane that has not shown it yet says why too, once it does.
                let decided = self.decided.remove(&request).is_some();
                self.every_pane(|main| {
                    if decided {
                        main.cards.entry(request.clone()).or_default();
                    }
                    if let Some(card) = main.cards.get_mut(&request) {
                        card.error = Some(reason.clone());
                    }
                });
                self.answer_files_back(&request, &reason, maybe_arrived);
                if let Some(ask) = self.asks.get_mut(&request) {
                    ask.responding = false;
                    ask.sent &= maybe_arrived;
                    ask.error = Some(reason.clone());
                }
                self.side_not_answered(&request, &reason, maybe_arrived);
                if let Some(text) = feedback {
                    self.put_back(&thread, text);
                    self.say_not_sent(&thread, &reason, maybe_arrived);
                }
                self.each_pane(Self::refold);
            }
        }
        // What it said may wait for the person, under a full screen.
        self.sync_full();
    }

    #[must_use]
    pub fn thread_id(&self) -> Option<&str> {
        // The pane of a surface is on its thread too.
        { self.selected.as_deref() }.or_else(|| Some(&self.held()?.thread))
    }

    /// The open thread as the sidebar lists it.
    #[must_use]
    pub fn thread_row(&self) -> Option<&ThreadRow> {
        let id = self.thread_id()?;
        match self.view.shell.thread(id) {
            Some(row) => Some(row),
            None => self.threads.row(id),
        }
    }

    /// When the line under a settled thread reads differently. A snoozed one is woken for by its
    /// row, also in a closed shelf (`label_times`).
    fn put_away_ages_at(&self, now: Millis) -> Option<Millis> {
        let row = self.thread_row().filter(|row| row.settled)?;
        let at = millis(row.settled_at.as_deref()?)?;
        Some(now + age_changes_in(at, now))
    }

    /// When the open thread's running turn began, unless it waits for the user.
    #[must_use]
    pub fn works_since(&self) -> Option<Millis> {
        match self.rows.get(self.whole().working?)?.row {
            // Without a connection its time is not told, and nothing wakes for it.
            Row::Working { since, paused, .. } => since.filter(|_| {
                let tells = self.is_connected() || self.was_just_connected(self.time_noted());
                paused.is_none() && tells
            }),
            _ => None,
        }
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        let whole = self.whole();
        self.thread_row().is_some_and(|row| row.is_running())
            || whole.working.is_some()
            || whole.compacting.is_some()
    }
}

/// Without comparing texts: an item that did not change is the same `Arc`.
fn same(old: &Row, new: &Row) -> bool {
    match (old, new) {
        (Row::Item(old), Row::Item(new))
        | (Row::Answer(old), Row::Answer(new))
        | (Row::Member(old), Row::Member(new))
        | (Row::Meta { item: old, .. }, Row::Meta { item: new, .. })
        | (Row::Card { item: old, .. }, Row::Card { item: new, .. }) => Arc::ptr_eq(old, new),
        (old, new) => old == new,
    }
}
