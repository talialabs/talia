//! Talks to a talia server the way its web app does, and folds what the server says into views that a
//! window can draw. There is no UI type in here, and nothing here blocks the caller.
//!
//! - [`pairing`] reads the link the server prints; [`store`] keeps the session it was exchanged for.
//! - [`rpc`] is one socket: requests, streams, acknowledgements and pings.
//! - [`connection`] decides when to connect and how long to wait after a failure.
//! - [`shell`] and [`thread`] fold the two streams; [`timeline`] turns a thread into rows.
//! - [`requests`] are approvals and questions; [`output`] is what a command or a tool printed.
//! - [`client`] runs all of that on a thread of its own and publishes the newest [`View`]s.

pub mod about_licenses;
pub mod access;
pub mod account;
pub mod acp_registry;
pub mod activity;
pub mod alerts;
pub mod answering;
pub mod app_sign_in;
pub mod appearance;
pub mod approval_text;
pub mod archive;
pub mod attached;
pub mod background;
pub mod beside;
pub mod broadcast;
pub mod browse;
pub mod browser;
pub mod browser_draw;
pub mod browser_extras;
pub mod browser_files;
pub mod browser_float;
#[cfg(unix)]
pub mod browser_import;
pub mod browser_record;
pub mod browser_settings;
pub mod catalog;
pub mod changes;
pub mod client;
pub mod code_blocks;
pub mod code_colours;
pub mod code_path;
pub mod codex_setup;
pub mod command_link;
pub mod commands;
pub mod comment_help;
pub mod commits;
pub mod composer_tokens;
pub mod connect;
pub mod connect_devices;
pub mod connection;
pub mod context_handoff;
#[cfg(test)]
mod contract_tests;
pub mod deliveries;
pub mod details;
pub mod details_card;
mod device;
pub mod device_settings;
pub mod device_settings_clouds;
pub mod devices;
pub mod dictation;
pub mod directives;
pub mod dock_icon;
pub mod doing;
pub mod earlier;
pub mod effort_button;
pub mod emoji;
pub mod events;
pub mod everywhere;
pub mod failure;
pub mod fault_reports;
pub mod favicons;
pub mod feedback;
pub mod file_by_name;
pub mod file_icons;
pub mod file_link;
pub mod file_look;
pub mod file_read;
pub mod file_tools;
pub mod find;
pub mod first_run;
pub mod folders;
pub mod footnotes;
pub mod forges;
pub mod forks;
pub mod freeze;
pub mod glance;
pub mod group_icon;
pub mod guest_share;
pub mod handoff;
pub mod handoff_link;
pub mod handoff_request;
pub mod hidden_limits;
pub mod html;
pub mod http;
pub mod inline_scripts;
pub mod internet;
pub mod issues;
/// What the ranking of [`palette`] needs of JavaScript's strings: the server's file.
#[path = "../../../../crates/talia-search/src/js.rs"]
#[allow(
    dead_code,
    reason = "the server uses parts of it that a client does not"
)]
mod js;
pub mod keyboard;
pub mod layout_prefs;
pub mod layout_template;
mod lenient;
pub mod limits;
pub mod link_batch;
pub mod link_request;
pub mod link_subject;
pub mod linked;
pub mod linking;
pub mod links;
pub mod local_env;
pub mod machines;
pub mod machines_map;
pub mod many;
pub mod mcp_apps;
pub mod mcp_frame;
pub mod mcp_sign_in;
mod media_files;
pub mod media_reference;
pub mod media_relay;
pub mod middle;
pub mod missing_folder;
pub mod model_editor;
pub mod model_list;
pub mod model_names;
mod model_search;
pub mod model_switch;
pub mod native_work;
pub mod navigate;
pub mod navigation_entries;
pub mod network;
pub mod notices;
pub mod offline;
pub mod other_tools;
pub mod output;
pub mod outside;
pub mod own_words;
mod packed;
pub mod page_heights;
pub mod pages;
pub mod pairing;
pub mod palette;
pub mod palette_rest;
pub mod pasted;
pub mod pasted_links;
pub mod pdf;
pub mod pictures;
pub mod places;
pub mod preferences;
pub mod pressure;
pub mod proactive;
pub mod project_accounts;
pub mod project_setup;
pub mod prompt_history;
pub mod provider_models;
pub mod providers;
mod proxy;
pub mod publish;
pub mod pull_artifacts;
pub mod pull_ask;
pub mod pull_branch;
pub mod pull_breakdown;
pub mod pull_checks;
pub mod pull_code;
pub mod pull_comment;
pub mod pull_description;
pub mod pull_edit;
pub mod pull_empty;
pub mod pull_guide;
pub mod pull_head;
pub mod pull_html;
pub mod pull_list;
pub mod pull_list_rest;
pub mod pull_list_stack;
pub mod pull_media;
pub mod pull_need;
pub mod pull_query;
pub mod pull_refresh;
pub mod pull_review;
pub mod pull_reviews;
pub mod pull_sharing;
pub mod pull_shelf;
pub mod pull_stack;
pub mod pull_talk;
pub mod pull_talk_order;
pub mod pull_timeline;
pub mod pullwork;
pub mod question_words;
pub mod quotes;
pub mod raw_audio;
pub mod reactions;
pub mod read_aloud;
pub mod readable_error;
pub mod recent_threads;
pub(crate) mod refusals;
pub mod releases;
pub mod remote_open;
pub mod reply;
pub mod report_box;
pub mod requests;
pub mod restore;
pub mod restoring;
pub mod retry;
pub mod review;
pub mod rewind;
pub mod routes;
pub mod row_layout;
pub mod rpc;
pub mod saved_views;
pub mod schedule_form;
pub mod scheduled;
pub mod search_history;
pub mod second_machine;
pub mod secret;
pub mod secrets_page;
pub mod send;
pub mod sent;
pub mod sent_message;
pub mod settings;
pub mod shell;
pub mod short_list;
pub mod shortcuts;
pub mod side;
pub mod sign_in;
pub mod snapshot;
pub mod snooze_options;
pub mod spread;
pub mod ssh;
pub mod starts;
pub mod store;
pub(crate) use store::keys;
pub mod tabs;
mod term;
pub mod terminal;
pub mod text_generators;
pub mod theme_preview;
pub mod themes;
pub mod thread;
pub mod thread_file;
pub mod thread_groups;
pub mod thread_menu;
pub mod thread_pulls;
mod thread_title;
pub mod threads;
pub mod tidy;
pub mod time;
pub mod timeline;
pub mod titles;
pub mod tool_sentences;
pub mod tools;
pub mod trackers;
pub mod trackers_rules;
pub mod transport;
pub mod turns;
pub mod unloaded;
pub mod unsent;
pub mod updater;
pub mod updates;
pub mod upkeep;
pub mod usage;
pub mod usage_sources;
pub mod vcs;
pub mod video_writer;
pub mod ways;
pub mod webhook;
pub mod window_frame;
pub mod wire;
pub mod work;
pub mod workflows;
pub mod writers;
pub mod writing;

#[cfg(feature = "testing")]
pub use client::tailscale_has;
pub use client::{
    Action, Beside, Call, Client, Event, Follow, InUse, NOT_CONNECTED, NOT_REACHED, News, RunView,
    STALLED, Script, Signs, Unencrypted, View, Wake, new_id,
};
pub use keys::{Route, Shut};
pub use pairing::Pairing;
pub use rpc::Refusal;
pub use store::{
    Added, Adopted, Dropped, Left, Locked, Machine, Opened, Session, Store, Unopened, Vault,
};
pub use transport::Trust;

/// `text` with each run of white space as one space, as a web page draws it.
pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
