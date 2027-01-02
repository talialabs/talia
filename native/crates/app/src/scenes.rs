//! Made-up data for pictures: `talia-native --snap out.png --scene tools`. Every screen gets one
//! here before it gets a server.

use std::sync::Arc;

use rune::{Key, KeyEvent, TextEdit};
use talia_native_client::Refusal;
use talia_native_client::attached::{self, Source};
use talia_native_client::catalog::Catalog;
use talia_native_client::commits::pulls::{self, PullRef};
use talia_native_client::connection::State as Connection;
use talia_native_client::events::Failure;
use talia_native_client::http::HttpError;
use talia_native_client::link_request;
use talia_native_client::output::{Color as Ink, Detail, Fetch, Style, Styled};
use talia_native_client::requests::{Approval, Asked, Decision, File, Reply, Waiting};
use talia_native_client::send::Picture;
use talia_native_client::shell::{ProjectAction, ShellView, ThreadRow, ThreadState};
use talia_native_client::thread::Queued;
use talia_native_client::thread::{
    Item, Kind, Older, RunStatus, RunTimes, Status, ThreadView, Tool, ToolKind,
};
use talia_native_client::threads::Ref;
use talia_native_client::time::Millis;
use talia_native_client::vcs::Changes;
use talia_native_client::wire::ContextUsage;
use talia_native_client::{Action, Event, RunView, View, wire};

use crate::actions_scenes;
use crate::alerts_scenes;
use crate::app::palette::Page as Listed;
use crate::app::places::Step;
use crate::app::right::Surface;
use crate::app::settings::Page;
use crate::app::usage::{Breakdown, Metric};
use crate::app::{App, Main, Pairing, Screen, Server};
use crate::background_scenes;
use crate::browser_extras_scenes;
use crate::browser_float_scenes;
use crate::browser_mark_scenes;
use crate::browser_record_scenes;
use crate::browser_scenes;
use crate::browser_style_scenes;
use crate::code_blocks_scenes;
use crate::devices_scenes;
use crate::devices_tools_scenes;
use crate::dictation_scenes;
use crate::diff_scenes;
use crate::environments;
use crate::events_scenes;
use crate::favicons_scenes;
use crate::field::Menu;
use crate::find_scenes;
use crate::forks_scenes;
use crate::handoff_request_scenes;
use crate::handoff_scenes;
use crate::html_scenes;
use crate::issue_links_scenes;
use crate::issues_scenes;
use crate::link_scenes;
use crate::linked_scenes;
use crate::links_scenes;
use crate::mcp_frame_scenes;
use crate::mcp_sign_in_scenes;
use crate::palette_scenes;
use crate::pasted_scenes;
use crate::pulls_scenes;
use crate::pullwork_scenes;
use crate::quotes_scenes;
use crate::raw_audio_scenes;
use crate::read_aloud_scenes;
use crate::release_scenes;
use crate::rest_scenes;
use crate::rewind_scenes;
use crate::scheduled_scenes;
use crate::secret_scenes;
use crate::settings_scenes;
use crate::sign_in_scenes;
use crate::subagent_scenes;
use crate::terminal_scenes;
use crate::thread_pulls_scenes;
use crate::threads_scenes;
use crate::tool_call_scenes;
use crate::trackers_scenes;
use crate::turns_scenes;
use crate::usage_many_scenes;
use crate::usage_rest_scenes;
use crate::usage_scenes;
use crate::waits_scenes;
use crate::ways_on_scenes;
use crate::ways_scenes;
use crate::workflows_scenes;
use crate::writing_scenes;

/// 2026-12-21 12:00 UTC.
pub const NOW: Millis = 1_797_854_400_000;
const MINUTE: Millis = 60_000;

/// Fills the state of an app that has just started.
pub type Scene = fn(&mut App);

const PARTS: &[&[(&str, Scene)]] = &[
    FIRST,
    crate::glance_scenes::ALL,
    crate::action_scenes::ALL,
    dictation_scenes::SCENES,
    crate::tidy_scenes::ALL,
    crate::thread_menu_scenes::ALL,
    crate::guest_share_scenes::ALL,
    crate::thread_groups_scenes::ALL,
    crate::folders_scenes::ALL,
    crate::short_list_scenes::ALL,
    crate::turn_fold_scenes::ALL,
    crate::archive_scenes::ALL,
    crate::tabs_scenes::ALL,
    crate::drag_scenes::ALL,
    crate::appearance_scenes::ALL,
    crate::server_themes_scenes::ALL,
    crate::window_frame_scenes::ALL,
    crate::shortcuts_scenes::ALL,
    crate::snapshot_settings_scenes::ALL,
    crate::notices_scenes::ALL,
    crate::recent_scenes::ALL,
    crate::offline_scenes::ALL,
    crate::first_run_scenes::ALL,
    crate::outside_scenes::ALL,
    crate::updates_scenes::ALL,
    crate::starts_scenes::ALL,
    crate::spread_scenes::ALL,
    crate::machines_map_scenes::ALL,
    crate::everywhere_scenes::ALL,
    crate::beside_scenes::ALL,
    crate::panes_scenes::ALL,
    crate::ssh_scenes::ALL,
    crate::browse_scenes::ALL,
    crate::pdf_scenes::ALL,
    crate::file_tools_scenes::ALL,
    crate::sheets_scenes::ALL,
    crate::slides_scenes::ALL,
    crate::documents_scenes::ALL,
    crate::viewer_scenes::ALL,
    crate::player_scenes::ALL,
    crate::late_scenes::ALL,
    crate::late_others_scenes::ALL,
    crate::late_places_scenes::ALL,
    crate::details_card_scenes::ALL,
    crate::task_line_scenes::ALL,
    crate::pill_scenes::ALL,
    crate::preferences_scenes::ALL,
    crate::browser_import_scenes::ALL,
    crate::browser_settings_scenes::ALL,
    crate::providers_scenes::ALL,
    crate::codex_setup_scenes::ALL,
    crate::model_picker_scenes::ALL,
    crate::model_place_scenes::ALL,
    crate::many_scenes::ALL,
    crate::project_setup_scenes::ALL,
    crate::project_icons_scenes::ALL,
    crate::forges_scenes::ALL,
    crate::access_scenes::ALL,
    crate::connect_devices_scenes::ALL,
    crate::connect_requests_scenes::ALL,
    crate::connect_scenes::ALL,
    crate::connect_setup_scenes::ALL,
    crate::connect_switch_scenes::ALL,
    crate::phone_scenes::ALL,
    crate::tools_scenes::ALL,
    crate::secrets_page_scenes::ALL,
    crate::fault_reports_scenes::ALL,
    crate::report_box_scenes::ALL,
    crate::device_settings_scenes::ALL,
    crate::upkeep_scenes::ALL,
    crate::pull_code_scenes::ALL,
    crate::pull_code_rows_scenes::ALL,
    crate::pull_timeline_scenes::ALL,
    crate::pull_artifacts_scenes::ALL,
    crate::pull_review_scenes::ALL,
    crate::pull_talk_list_scenes::ALL,
    crate::comment_help_scenes::ALL,
    crate::pull_comment_scenes::ALL,
    crate::pull_branch_scenes::ALL,
    crate::pull_checks_scenes::ALL,
    crate::pull_stack_scenes::ALL,
    crate::pull_guide_scenes::ALL,
    crate::pull_head_scenes::ALL,
    crate::pull_media_scenes::ALL,
    crate::pulls_empty_scenes::ALL,
    crate::pull_list_rest_scenes::ALL,
    crate::navigate_scenes::ALL,
    crate::broadcast_scenes::ALL,
    crate::meter_scenes::ALL,
    crate::scroll_scenes::ALL,
];

pub const ALL: &[(&str, Scene)] = &joined::<{ count() }>();

const fn count() -> usize {
    let (mut part, mut sum) = (0, 0);
    while part < PARTS.len() {
        sum += PARTS[part].len();
        part += 1;
    }
    sum
}

const fn joined<const COUNT: usize>() -> [(&'static str, Scene); COUNT] {
    let mut all = [FIRST[0]; COUNT];
    let (mut part, mut at) = (0, 0);
    while part < PARTS.len() {
        let mut one = 0;
        while one < PARTS[part].len() {
            all[at] = PARTS[part][one];
            one += 1;
            at += 1;
        }
        part += 1;
    }
    all
}

/// The scenes of this file and of the parts that came first. New parts have theirs in a file of
/// their own, named in `PARTS`.
const FIRST: &[(&str, Scene)] = &[
    ("environments", |app| environments::scene(app, false)),
    ("environments-dark", |app| environments::scene(app, true)),
    ("rename-environment", |app| {
        environments::renaming(app, false)
    }),
    ("rename-environment-dark", |app| {
        environments::renaming(app, true);
    }),
    ("light", |app| tools(app, false)),
    ("dark", |app| tools(app, true)),
    ("git", |app| git(app, false)),
    ("git-dark", |app| git(app, true)),
    ("unstarted", |app| unstarted(app, false)),
    ("unstarted-dark", |app| unstarted(app, true)),
    ("unstarted-strip", |app| unstarted_strip(app, false)),
    ("unstarted-strip-dark", |app| unstarted_strip(app, true)),
    ("git-menu", |app| {
        git(app, false);
        if let Some(main) = app.main_mut() {
            main.toggle_git_menu();
        }
    }),
    ("git-menu-dark", |app| {
        git(app, true);
        if let Some(main) = app.main_mut() {
            main.toggle_git_menu();
        }
    }),
    ("pull", |app| pull(app, false)),
    ("pull-dark", |app| pull(app, true)),
    ("commit", |app| {
        git(app, false);
        if let Some(main) = app.main_mut() {
            main.open_commit_dialog();
        }
    }),
    ("commit-dark", |app| {
        git(app, true);
        if let Some(main) = app.main_mut() {
            main.open_commit_dialog();
        }
    }),
    ("commit-branches", |app| {
        commit_branches(app, false, "feat/fog-signal");
    }),
    ("commit-branches-dark", |app| {
        commit_branches(app, true, "feat/fog-signal");
    }),
    ("commit-branches-long", |app| {
        let branch = "keeper/the-fog-signal-starts-at-once-and-keeps-sounding-through-short-gaps";
        commit_branches(app, false, branch);
    }),
    ("limits", |app| settings_scenes::limits(app, false, 46)),
    ("signed-out", |app| sign_in_scenes::signed_out(app, false)),
    ("account", |app| sign_in_scenes::account(app, false, true)),
    ("account-chatgpt", |app| {
        sign_in_scenes::chatgpt(app, false, true)
    }),
    ("account-chatgpt-out", |app| {
        sign_in_scenes::chatgpt(app, true, false)
    }),
    ("accounts", |app| sign_in_scenes::accounts(app, false)),
    ("accounts-dark", |app| sign_in_scenes::accounts(app, true)),
    ("sign-in", |app| sign_in_scenes::dialog(app, false)),
    ("sign-in-dark", |app| sign_in_scenes::dialog(app, true)),
    ("issue-runs", |app| workflows_scenes::issue_runs(app, false)),
    ("pull-runs", |app| workflows_scenes::pull_runs(app, false)),
    ("workflows", |app| {
        workflows_scenes::page(app, false, Some(("r-ship", workflows_scenes::ship())));
    }),
    ("workflows-dark", |app| {
        workflows_scenes::page(app, true, Some(("r-ship", workflows_scenes::ship())));
    }),
    ("workflows-servers", |app| {
        workflows_scenes::servers(app, false)
    }),
    ("workflows-paused", |app| {
        workflows_scenes::page(app, false, Some(("r-nightly", workflows_scenes::nightly())));
    }),
    ("workflows-run", |app| {
        workflows_scenes::read(app, false, "r-nightly", workflows_scenes::nightly());
    }),
    ("workflows-run-dark", |app| {
        workflows_scenes::read(app, true, "r-nightly", workflows_scenes::nightly());
    }),
    ("workflows-run-asks", |app| {
        workflows_scenes::asks_below(app, false);
    }),
    ("workflows-run-asks-dark", |app| {
        workflows_scenes::asks_below(app, true);
    }),
    ("workflows-question", |app| {
        workflows_scenes::question(app, false)
    }),
    ("workflows-question-dark", |app| {
        workflows_scenes::question(app, true)
    }),
    ("workflows-linked", |app| {
        workflows_scenes::linked(app, false)
    }),
    ("workflows-linked-dark", |app| {
        workflows_scenes::linked(app, true)
    }),
    ("workflows-problem", |app| {
        workflows_scenes::problem(app, false)
    }),
    ("workflows-problem-dark", |app| {
        workflows_scenes::problem(app, true)
    }),
    ("workflows-opening", |app| {
        workflows_scenes::opening(app, false)
    }),
    ("workflows-opening-dark", |app| {
        workflows_scenes::opening(app, true)
    }),
    ("workflows-thread", |app| {
        workflows_scenes::in_thread(app, false)
    }),
    ("workflows-definitions", |app| {
        workflows_scenes::definitions(app, false, None);
    }),
    ("workflows-definition", |app| {
        workflows_scenes::definitions(app, false, Some("ship.ts"));
    }),
    ("workflows-definition-dark", |app| {
        workflows_scenes::definitions(app, true, Some("tides.ts"));
    }),
    ("scheduled", |app| {
        scheduled_scenes::page(app, false, &scheduled_scenes::list())
    }),
    ("scheduled-dark", |app| {
        scheduled_scenes::page(app, true, &scheduled_scenes::list())
    }),
    ("scheduled-delete", |app| {
        scheduled_scenes::delete(app, false)
    }),
    ("scheduled-new", |app| {
        scheduled_scenes::new_task(app, false)
    }),
    ("scheduled-edit", |app| scheduled_scenes::edit(app, true)),
    ("scheduled-webhook", |app| {
        scheduled_scenes::webhook(app, false)
    }),
    ("scheduled-webhook-out", |app| {
        scheduled_scenes::webhook_out(app, false)
    }),
    ("scheduled-webhook-out-dark", |app| {
        scheduled_scenes::webhook_out(app, true)
    }),
    ("scheduled-webhook-at-home", |app| {
        scheduled_scenes::webhook_at_home(app, false)
    }),
    ("scheduled-webhook-at-home-dark", |app| {
        scheduled_scenes::webhook_at_home(app, true)
    }),
    ("scheduled-webhook-live", |app| {
        scheduled_scenes::webhook_public(app, false, false)
    }),
    ("scheduled-webhook-held", |app| {
        scheduled_scenes::webhook_public(app, true, true)
    }),
    ("scheduled-read-only", |app| {
        let allowed = ["orchestration:read"];
        scheduled_scenes::page_for(app, false, &scheduled_scenes::list(), &allowed)
    }),
    ("scheduled-deliveries", |app| {
        scheduled_scenes::deliveries(app, false, false)
    }),
    ("scheduled-delivery", |app| {
        scheduled_scenes::deliveries(app, true, true)
    }),
    ("settings-general", |app| {
        alerts_scenes::settings(app, false)
    }),
    ("dictation", |app| dictation_scenes::recording(app, false)),
    ("dictation-dark", |app| {
        dictation_scenes::recording(app, true)
    }),
    ("dictation-failed", |app| {
        dictation_scenes::failed(app, false)
    }),
    ("voice-settings", |app| {
        dictation_scenes::settings(app, false)
    }),
    ("voice-settings-dark", |app| {
        dictation_scenes::settings(app, true)
    }),
    ("voice-consent", |app| dictation_scenes::consent(app, false)),
    ("voice-consent-dark", |app| {
        dictation_scenes::consent(app, true)
    }),
    ("voice-cleanup", |app| dictation_scenes::cleanup(app, false)),
    ("speech-models", |app| dictation_scenes::models(app, false)),
    ("speech-model-test", |app| {
        dictation_scenes::model_test(app, false)
    }),
    ("dictate-comment", |app| {
        dictation_scenes::comment(app, false)
    }),
    ("voice-device", |app| dictation_scenes::devices(app, false)),
    ("voice-key", |app| dictation_scenes::key(app, false)),
    ("voice-key-dark", |app| dictation_scenes::key(app, true)),
    ("voice-key-remove", |app| {
        dictation_scenes::key_goes(app, false)
    }),
    ("voice-key-remove-dark", |app| {
        dictation_scenes::key_goes(app, true)
    }),
    ("speech-model-delete", |app| {
        dictation_scenes::model_goes(app, false)
    }),
    ("speech-model-delete-dark", |app| {
        dictation_scenes::model_goes(app, true)
    }),
    ("voice-mic-test", |app| {
        dictation_scenes::mic_test(app, false)
    }),
    ("raw-audio", |app| raw_audio_scenes::chips(app, false)),
    ("raw-audio-dark", |app| raw_audio_scenes::chips(app, true)),
    ("read-aloud", |app| read_aloud_scenes::reading(app, false)),
    ("read-aloud-dark", |app| {
        read_aloud_scenes::reading(app, true)
    }),
    ("read-aloud-settings", |app| {
        read_aloud_scenes::settings(app, false)
    }),
    ("reader-consent", |app| {
        read_aloud_scenes::consent(app, false)
    }),
    ("reader-consent-dark", |app| {
        read_aloud_scenes::consent(app, true)
    }),
    ("reader-timing-delete", |app| {
        read_aloud_scenes::timing_goes(app, false)
    }),
    ("reader-timing-delete-dark", |app| {
        read_aloud_scenes::timing_goes(app, true)
    }),
    ("read-aloud-settings-dark", |app| {
        read_aloud_scenes::settings(app, true)
    }),
    ("settings", |app| {
        settings_scenes::page(app, false, Page::Appearance)
    }),
    ("settings-providers", |app| {
        settings_scenes::page(app, false, Page::Providers)
    }),
    ("settings-providers-dark", |app| {
        settings_scenes::page(app, true, Page::Providers)
    }),
    ("settings-provider", |app| {
        settings_scenes::providers(app, false, true)
    }),
    ("settings-provider-dark", |app| {
        settings_scenes::providers(app, true, true)
    }),
    ("settings-providers-states", |app| {
        settings_scenes::providers(app, false, false)
    }),
    ("settings-providers-states-dark", |app| {
        settings_scenes::providers(app, true, false)
    }),
    ("settings-local-environment", |app| {
        settings_scenes::local_environment(app, false)
    }),
    ("settings-local-environment-dark", |app| {
        settings_scenes::local_environment(app, true)
    }),
    ("settings-threads", |app| {
        settings_scenes::page(app, false, Page::Threads)
    }),
    ("settings-threads-dark", |app| {
        settings_scenes::page(app, true, Page::Threads)
    }),
    ("settings-projects-list", |app| {
        settings_scenes::projects_list(app, false)
    }),
    ("settings-projects-list-dark", |app| {
        settings_scenes::projects_list(app, true)
    }),
    ("usage", |app| {
        usage_scenes::page(app, false, Metric::Cost, Breakdown::Model)
    }),
    ("usage-dark", |app| {
        usage_scenes::page(app, true, Metric::Cost, Breakdown::Model)
    }),
    ("usage-older", |app| usage_scenes::older(app, false, false)),
    ("usage-older-dark", |app| {
        usage_scenes::older(app, true, false)
    }),
    ("usage-older-failed", |app| {
        usage_scenes::older(app, false, true)
    }),
    ("usage-tokens", |app| {
        usage_scenes::page(app, false, Metric::Tokens, Breakdown::Time)
    }),
    ("usage-pointed", usage_scenes::pointed),
    ("usage-access", |app| usage_scenes::access(app, false)),
    ("usage-model", |app| usage_scenes::model(app, false)),
    ("usage-model-dark", |app| usage_scenes::model(app, true)),
    ("usage-many-prices", |app| {
        usage_many_scenes::prices(app, false)
    }),
    ("usage-many", |app| usage_many_scenes::answered(app, false)),
    ("usage-many-dark", |app| {
        usage_many_scenes::answered(app, true)
    }),
    ("usage-many-scanning", |app| {
        usage_many_scenes::three(app, false, Metric::Cost)
    }),
    ("usage-prices", |app| usage_rest_scenes::prices(app, false)),
    ("usage-prices-dark", |app| {
        usage_rest_scenes::prices(app, true)
    }),
    ("usage-limits", |app| usage_scenes::limits(app, false)),
    ("usage-limits-one", |app| usage_scenes::one(app, false)),
    ("usage-limits-one-dark", |app| usage_scenes::one(app, true)),
    ("usage-limits-three", |app| usage_scenes::three(app, false)),
    ("usage-limits-three-dark", |app| {
        usage_scenes::three(app, true)
    }),
    ("usage-limits-eight", |app| usage_scenes::eight(app, false)),
    ("usage-limits-eight-dark", |app| {
        usage_scenes::eight(app, true)
    }),
    ("usage-limits-part", |app| usage_scenes::part(app, false)),
    ("usage-limits-part-dark", |app| {
        usage_scenes::part(app, true)
    }),
    ("usage-limits-reset", |app| usage_scenes::reset(app, false)),
    ("usage-limits-reset-dark", |app| {
        usage_scenes::reset(app, true)
    }),
    ("usage-limits-unread", |app| {
        usage_scenes::unread(app, false)
    }),
    ("usage-limits-unread-dark", |app| {
        usage_scenes::unread(app, true)
    }),
    ("limits-reset", |app| usage_scenes::card_reset(app, false)),
    ("limits-reset-dark", |app| {
        usage_scenes::card_reset(app, true)
    }),
    ("usage-credit", usage_scenes::credit),
    ("usage-limits-dark", |app| usage_scenes::limits(app, true)),
    ("issues", |app| issues_scenes::page(app, false)),
    ("issues-dark", |app| issues_scenes::page(app, true)),
    ("issue", |app| issues_scenes::open(app, false)),
    ("issue-dark", |app| issues_scenes::open(app, true)),
    ("issues-no-tool", |app| issues_scenes::no_tool(app, false)),
    ("issue-unread", |app| issues_scenes::one_unread(app, false)),
    ("issue-unread-dark", |app| {
        issues_scenes::one_unread(app, true);
    }),
    ("issues-loading", |app| issues_scenes::loading(app, false)),
    ("issues-loading-dark", |app| {
        issues_scenes::loading(app, true)
    }),
    ("issues-unread", |app| issues_scenes::unread(app, false)),
    ("issues-unread-dark", |app| issues_scenes::unread(app, true)),
    ("issues-unmatched", |app| {
        issues_scenes::unmatched(app, false)
    }),
    ("issues-unmatched-dark", |app| {
        issues_scenes::unmatched(app, true)
    }),
    ("issues-filter-labels", |app| {
        issues_scenes::filter_labels(app, false)
    }),
    ("issues-long", issues_scenes::long),
    ("issues-trackers", issues_scenes::trackers),
    ("issues-narrowed", |app| {
        issues_scenes::narrowed(app, false);
    }),
    ("issues-narrowed-dark", |app| {
        issues_scenes::narrowed(app, true);
    }),
    ("issues-views", |app| issues_scenes::views(app, false)),
    ("issues-view-delete", |app| {
        issues_scenes::view_asked(app, false)
    }),
    ("issues-view-delete-dark", |app| {
        issues_scenes::view_asked(app, true)
    }),
    ("issues-view-name", |app| {
        issues_scenes::view_name(app, false)
    }),
    ("issue-reactions", |app| issues_scenes::react(app, false)),
    ("issue-rewrite", |app| issues_scenes::rewrite(app, false)),
    ("issue-comment", |app| issues_scenes::comment(app, false)),
    ("issue-comment-dark", |app| {
        issues_scenes::comment(app, true)
    }),
    ("issue-labels", |app| issues_scenes::pick_labels(app, false)),
    ("issue-labels-dark", |app| {
        issues_scenes::pick_labels(app, true)
    }),
    ("issue-linked", |app| issues_scenes::linked(app, false)),
    ("issue-beside", |app| issues_scenes::beside(app, false)),
    ("issue-beside-dark", |app| issues_scenes::beside(app, true)),
    ("site-icons", |app| favicons_scenes::sites(app, false)),
    ("agent-icons", |app| favicons_scenes::listed(app, false)),
    ("agent-icons-dark", |app| favicons_scenes::listed(app, true)),
    ("agent-icons-card", |app| favicons_scenes::card(app, false)),
    ("agent-icons-models", |app| {
        favicons_scenes::models(app, false)
    }),
    ("agent-icons-models-dark", |app| {
        favicons_scenes::models(app, true)
    }),
    ("links", |app| links_scenes::answered(app, false)),
    ("links-dark", |app| links_scenes::answered(app, true)),
    ("links-icons", |app| links_scenes::icons(app, false)),
    ("links-icons-dark", |app| links_scenes::icons(app, true)),
    ("links-brackets", |app| links_scenes::brackets(app, false)),
    ("links-pull", |app| links_scenes::pull(app, false)),
    ("links-comment", |app| links_scenes::comment(app, false)),
    ("links-commit", |app| links_scenes::commit(app, true)),
    ("links-issue", |app| links_scenes::issue(app, false)),
    ("links-linear", |app| links_scenes::linear(app, false)),
    ("links-thread", |app| links_scenes::thread(app, true)),
    ("links-details", |app| links_scenes::folded(app, false)),
    ("links-math", |app| links_scenes::math(app, false)),
    ("links-paths", |app| links_scenes::paths(app, false)),
    ("links-paths-dark", |app| links_scenes::paths(app, true)),
    ("links-aside", |app| links_scenes::aside(app, false)),
    ("links-aside-picture", |app| {
        links_scenes::aside_picture(app, false)
    }),
    ("links-forges", |app| links_scenes::forges(app, false)),
    ("links-forges-dark", |app| links_scenes::forges(app, true)),
    ("links-menu", |app| {
        let at = rune::PointerPress { x: 560.0, y: 330.0 };
        links_scenes::menu(app, false, links_scenes::PAGE, at);
    }),
    ("links-file-menu", |app| {
        let at = rune::PointerPress { x: 440.0, y: 130.0 };
        links_scenes::menu(app, true, links_scenes::CODE, at);
    }),
    ("issue-cards", |app| issue_links_scenes::cards(app, false)),
    ("issue-cards-dark", |app| {
        issue_links_scenes::cards(app, true)
    }),
    ("issue-tabs", |app| issue_links_scenes::tabs(app, false)),
    ("issue-tabs-dark", |app| issue_links_scenes::tabs(app, true)),
    ("issue-hover", |app| issue_links_scenes::hover(app, false)),
    ("issue-hover-dark", |app| {
        issue_links_scenes::hover(app, true)
    }),
    ("issue-picker", |app| issue_links_scenes::picker(app, false)),
    ("issue-picker-dark", |app| {
        issue_links_scenes::picker(app, true)
    }),
    ("html-page", |app| html_scenes::page(app, false)),
    ("html-page-dark", |app| html_scenes::page(app, true)),
    ("html-page-here", |app| html_scenes::drawn_here(app, false)),
    ("html-page-here-dark", |app| {
        html_scenes::drawn_here(app, true)
    }),
    ("html-page-against", |app| {
        html_scenes::drawn_against(app, false);
    }),
    ("html-page-against-dark", |app| {
        html_scenes::drawn_against(app, true);
    }),
    ("html-page-here-large", |app| {
        html_scenes::drawn_large(app, false);
    }),
    ("html-page-large", |app| html_scenes::large(app, true)),
    ("home-widget", |app| html_scenes::home_widget(app, false)),
    ("mcp-app", |app| mcp_frame_scenes::app(app, false)),
    ("mcp-app-copier", mcp_frame_scenes::copier),
    ("mcp-app-dark", |app| mcp_frame_scenes::app(app, true)),
    ("mcp-app-asks", mcp_frame_scenes::asks),
    ("mcp-app-may", |app| mcp_frame_scenes::may_send(app, false)),
    ("mcp-app-may-dark", |app| {
        mcp_frame_scenes::may_send(app, true)
    }),
    ("mcp-app-no-sandbox", |app| {
        mcp_frame_scenes::no_sandbox(app, false)
    }),
    ("mcp-app-no-sandbox-dark", |app| {
        mcp_frame_scenes::no_sandbox(app, true)
    }),
    ("mcp-app-full", mcp_frame_scenes::full),
    ("mcp-app-side", mcp_frame_scenes::side),
    ("pulls", |app| pulls_scenes::page(app, false)),
    ("pulls-dark", |app| pulls_scenes::page(app, true)),
    ("pulls-chosen", |app| pulls_scenes::chosen(app, false)),
    ("pulls-chosen-dark", |app| pulls_scenes::chosen(app, true)),
    ("pulls-long", pulls_scenes::long),
    ("pulls-ready", |app| pulls_scenes::ready(app, false)),
    ("pulls-ready-dark", |app| pulls_scenes::ready(app, true)),
    ("pulls-stack", |app| pulls_scenes::stack(app, false, false)),
    ("pulls-stack-open", |app| {
        pulls_scenes::stack(app, true, false)
    }),
    ("pulls-stack-open-dark", |app| {
        pulls_scenes::stack(app, true, true)
    }),
    ("pulls-stack-layers", pulls_scenes::stack_layers),
    ("pulls-size", |app| pulls_scenes::sizes(app, false, false)),
    ("pulls-size-stack", |app| {
        pulls_scenes::sizes(app, true, false)
    }),
    ("pulls-size-stack-dark", |app| {
        pulls_scenes::sizes(app, true, true)
    }),
    ("pulls-filter-labels", |app| {
        pulls_scenes::filter_labels(app, false)
    }),
    ("handoff", |app| handoff_scenes::question(app, false)),
    ("handoff-dark", |app| handoff_scenes::question(app, true)),
    ("handoff-adopt", |app| handoff_scenes::adoptable(app, false)),
    ("handoff-waits", |app| {
        handoff_scenes::moved(app, false, "pending")
    }),
    ("handoff-moved", |app| {
        handoff_scenes::moved(app, false, "departed")
    }),
    ("handoff-failed", |app| {
        handoff_scenes::moved(app, true, "failed")
    }),
    ("linked-machines", |app| handoff_scenes::linked(app, false)),
    ("link-machine", |app| handoff_scenes::linking(app, false)),
    ("forget-machine-dark", |app| {
        handoff_scenes::forgetting(app, true)
    }),
    ("linked-machines-dark", |app| {
        handoff_scenes::linked(app, true)
    }),
    ("linked-pulls", |app| thread_pulls_scenes::panel(app, false)),
    ("linked-pulls-dark", |app| {
        thread_pulls_scenes::panel(app, true)
    }),
    ("linked-pulls-card", |app| {
        thread_pulls_scenes::card(app, false)
    }),
    ("pull-fix", |app| pullwork_scenes::fix(app, false)),
    ("pull-fix-two-servers", |app| {
        crate::beside_scenes::both(app, |app| pullwork_scenes::fix(app, false), |_| {});
    }),
    ("pull-ready", |app| pullwork_scenes::ready(app, false)),
    ("pull-resolve", |app| pullwork_scenes::resolve(app, false)),
    ("pull-watch", |app| pullwork_scenes::watch(app, false)),
    ("pull-preview", |app| pullwork_scenes::preview(app, false)),
    ("publish-menu", |app| {
        crate::publish_scenes::menu(app, false)
    }),
    ("publish", |app| crate::publish_scenes::form(app, false)),
    ("publish-dark", |app| crate::publish_scenes::form(app, true)),
    ("publish-done", |app| {
        crate::publish_scenes::done(app, false)
    }),
    ("pull-issues", |app| pullwork_scenes::issues(app, false)),
    ("link-pull", |app| thread_pulls_scenes::dialog(app, false)),
    ("link-pull-dark", |app| {
        thread_pulls_scenes::dialog(app, true)
    }),
    ("source-control", |app| trackers_scenes::page(app, false)),
    ("source-control-dark", |app| {
        trackers_scenes::page(app, true)
    }),
    ("source-control-accounts", |app| {
        trackers_scenes::rules(app, false)
    }),
    ("source-control-teams", |app| {
        trackers_scenes::bindings(app, false)
    }),
    ("source-control-token", |app| {
        trackers_scenes::host(app, false)
    }),
    ("source-control-fields", |app| {
        trackers_scenes::fields(app, false)
    }),
    ("source-control-remove", |app| {
        trackers_scenes::removal(app, false)
    }),
    ("source-control-sign-in", |app| {
        trackers_scenes::sign_in(app, false)
    }),
    ("source-control-sign-in-waiting", |app| {
        trackers_scenes::sign_in_waiting(app, false)
    }),
    ("source-control-signed-in", |app| {
        trackers_scenes::signed_in(app, false)
    }),
    ("source-control-sign-in-failed", |app| {
        trackers_scenes::sign_in_failed(app, true)
    }),
    ("limits-low", |app| settings_scenes::limits(app, false, 86)),
    ("limits-panel", |app| {
        settings_scenes::limits_panel(app, false)
    }),
    ("limits-panel-dark", |app| {
        settings_scenes::limits_panel(app, true)
    }),
    ("limits-low-dark", |app| {
        settings_scenes::limits(app, true, 86)
    }),
    ("background", |app| background_scenes::one(app, false)),
    ("background-two", |app| background_scenes::two(app, false)),
    ("background-open", |app| background_scenes::open(app, false)),
    ("background-open-dark", |app| {
        background_scenes::open(app, true)
    }),
    ("background-stopping", background_scenes::stopping),
    ("code", |app| code_blocks_scenes::code(app, false)),
    ("code-dark", |app| code_blocks_scenes::code(app, true)),
    ("long-words", |app| {
        code_blocks_scenes::long_words(app, true)
    }),
    ("code-unwrapped", |app| {
        code_blocks_scenes::unwrapped(app, true)
    }),
    ("links", |app| code_blocks_scenes::links(app, false)),
    ("wide-table", |app| {
        code_blocks_scenes::wide_table(app, false)
    }),
    ("long-table", |app| {
        code_blocks_scenes::long_table(app, false)
    }),
    ("nested-tables", |app| {
        code_blocks_scenes::nested_tables(app, false)
    }),
    ("footnotes", |app| code_blocks_scenes::footnotes(app, false)),
    ("footnotes-dark", |app| {
        code_blocks_scenes::footnotes(app, true)
    }),
    ("callouts", |app| code_blocks_scenes::callouts(app, false)),
    ("callouts-dark", |app| {
        code_blocks_scenes::callouts(app, true)
    }),
    ("diagram", |app| {
        code_blocks_scenes::diagram(app, false, false)
    }),
    ("diagram-dark", |app| {
        code_blocks_scenes::diagram(app, true, false)
    }),
    ("diagram-source", |app| {
        code_blocks_scenes::diagram(app, false, true)
    }),
    ("diagram-wrong", code_blocks_scenes::wrong_diagram),
    ("diagram-arriving", code_blocks_scenes::arriving_diagram),
    ("diagram-large", |app| {
        code_blocks_scenes::large_diagram(app, false)
    }),
    ("diff-block", |app| code_blocks_scenes::diff(app, false)),
    ("diff-block-dark", |app| code_blocks_scenes::diff(app, true)),
    ("table", |app| code_blocks_scenes::table(app, false, false)),
    ("table-menu", |app| {
        code_blocks_scenes::table(app, false, true)
    }),
    ("table-menu-dark", |app| {
        code_blocks_scenes::table(app, true, true)
    }),
    ("plan", |app| turns_scenes::plan(app, false)),
    ("plan-dark", |app| turns_scenes::plan(app, true)),
    ("plan-menu", turns_scenes::plan_menu),
    ("plan-save", turns_scenes::plan_save),
    ("rewind", |app| rewind_scenes::shown(app, false, true)),
    ("rewind-confirm", |app| rewind_scenes::confirm(app, false)),
    ("rewind-confirm-dark", |app| {
        rewind_scenes::confirm(app, true)
    }),
    ("queue", |app| turns_scenes::queue(app, false)),
    ("queue-dark", |app| turns_scenes::queue(app, true)),
    ("queue-edit", turns_scenes::queue_edit),
    ("queue-edit-files", turns_scenes::queue_edit_files),
    ("queue-side", |app| {
        turns_scenes::queue_aside(app, false, false)
    }),
    ("queue-side-dark", |app| {
        turns_scenes::queue_aside(app, true, false)
    }),
    ("queue-side-edit", |app| {
        turns_scenes::queue_aside(app, false, true)
    }),
    ("queue-side-edit-dark", |app| {
        turns_scenes::queue_aside(app, true, true)
    }),
    ("banners", |app| turns_scenes::banners(app, false)),
    ("banners-dark", |app| turns_scenes::banners(app, true)),
    ("feedback", |app| turns_scenes::codex(app, false)),
    ("feedback-said", |app| {
        turns_scenes::codex_says(app, false, "/feedback");
    }),
    ("feedback-sent", |app| {
        turns_scenes::feedback_sent(app, false)
    }),
    ("feedback-sent-dark", |app| {
        turns_scenes::feedback_sent(app, true)
    }),
    ("resume", |app| turns_scenes::resumable(app, false, false)),
    ("resume-dark", |app| {
        turns_scenes::resumable(app, true, false)
    }),
    ("resume-held", |app| {
        turns_scenes::resumable(app, false, true)
    }),
    ("resume-held-dark", |app| {
        turns_scenes::resumable(app, true, true)
    }),
    ("limited", |app| turns_scenes::limited(app, false)),
    ("limited-dark", |app| turns_scenes::limited(app, true)),
    ("compact", |app| turns_scenes::compact(app, false)),
    ("compact-dark", |app| turns_scenes::compact(app, true)),
    ("forked", |app| forks_scenes::forked(app, false)),
    ("forked-dark", |app| forks_scenes::forked(app, true)),
    ("context-handoff", |app| forks_scenes::handed(app, false)),
    ("secret", |app| secret_scenes::asked(app, false)),
    ("secret-dark", |app| secret_scenes::asked(app, true)),
    ("secret-fields", |app| secret_scenes::fields(app, false)),
    ("handoff-card", |app| {
        handoff_request_scenes::asked(app, false)
    }),
    ("handoff-card-dark", |app| {
        handoff_request_scenes::asked(app, true)
    }),
    ("handoff-card-projects", |app| {
        handoff_request_scenes::projects(app, false)
    }),
    ("handoff-card-links", |app| {
        handoff_request_scenes::links(app, false)
    }),
    ("handoff-card-links-dark", |app| {
        handoff_request_scenes::links(app, true)
    }),
    ("handoff-card-links-open", |app| {
        handoff_request_scenes::levels(app, false)
    }),
    ("handoff-card-links-open-dark", |app| {
        handoff_request_scenes::levels(app, true)
    }),
    ("handoff-card-named", |app| {
        handoff_request_scenes::named(app, false)
    }),
    ("link", |app| link_scenes::asked(app, false)),
    ("link-dark", |app| link_scenes::asked(app, true)),
    ("link-dialog", |app| link_scenes::dialog(app, false)),
    ("link-dialog-dark", |app| link_scenes::dialog(app, true)),
    ("mcp-sign-in", |app| mcp_sign_in_scenes::asked(app, false)),
    ("mcp-sign-in-dialog", |app| {
        mcp_sign_in_scenes::dialog(app, false)
    }),
    ("mcp-sign-in-dialog-dark", |app| {
        mcp_sign_in_scenes::dialog(app, true)
    }),
    ("unshown", |app| waits_scenes::unshown(app, false)),
    ("unshown-dark", |app| waits_scenes::unshown(app, true)),
    ("lineage-remote", |app| {
        forks_scenes::lineage_remote(app, false, "env-reef", "Reef")
    }),
    ("lineage-remote-dark", |app| {
        forks_scenes::lineage_remote(app, true, "env-reef", "Reef")
    }),
    ("lineage-remote-away", |app| {
        forks_scenes::lineage_remote(app, false, "env-cove", "Cove")
    }),
    ("lineage-remote-away-dark", |app| {
        forks_scenes::lineage_remote(app, true, "env-cove", "Cove")
    }),
    ("lineage", |app| forks_scenes::lineage(app, false)),
    ("lineage-dark", |app| forks_scenes::lineage(app, true)),
    ("lineage-menu", |app| forks_scenes::lineage_menu(app, false)),
    ("lineage-menu-dark", |app| {
        forks_scenes::lineage_menu(app, true)
    }),
    ("lineage-unlisted", |app| {
        forks_scenes::lineage_unlisted(app, false)
    }),
    ("ways-on", |app| ways_on_scenes::wrong(app, false)),
    ("ways-on-dark", |app| ways_on_scenes::wrong(app, true)),
    ("events-answer", |app| events_scenes::answered(app, false)),
    ("events-answer-dark", |app| {
        events_scenes::answered(app, true)
    }),
    ("events-markdown", |app| events_scenes::markdown(app, false)),
    ("events-markdown-dark", |app| {
        events_scenes::markdown(app, true)
    }),
    ("events", |app| events_scenes::happened(app, false)),
    ("events-dark", |app| events_scenes::happened(app, true)),
    ("events-files", |app| events_scenes::files(app, false)),
    ("events-files-dark", |app| events_scenes::files(app, true)),
    ("events-file-open", |app| {
        events_scenes::file_open(app, false)
    }),
    ("events-file-open-dark", |app| {
        events_scenes::file_open(app, true)
    }),
    ("events-running", |app| events_scenes::running(app, false)),
    ("events-running-dark", |app| {
        events_scenes::running(app, true)
    }),
    ("events-steer", |app| events_scenes::steer(app, false)),
    ("events-steer-dark", |app| events_scenes::steer(app, true)),
    ("events-endings", |app| events_scenes::endings(app, false)),
    ("events-senders", |app| events_scenes::senders(app, false)),
    ("events-tall", |app| events_scenes::tall(app, false)),
    ("pressure", |app| {
        crate::spread_scenes::pressure(app, false, false)
    }),
    ("pressure-machines", |app| {
        crate::spread_scenes::pressure(app, false, true)
    }),
    ("pressure-machines-dark", |app| {
        crate::spread_scenes::pressure(app, true, true)
    }),
    ("events-senders-dark", |app| {
        events_scenes::senders(app, true)
    }),
    ("jump-keys", |app| rest_scenes::jump_keys(app, false)),
    ("jump-keys-dark", |app| rest_scenes::jump_keys(app, true)),
    ("sent-comment", |app| rest_scenes::sent(app, false)),
    ("sent-comment-dark", |app| rest_scenes::sent(app, true)),
    ("comment-peek", |app| diff(app, false, rest_scenes::peek)),
    ("comment-peek-dark", |app| {
        diff(app, true, rest_scenes::peek)
    }),
    ("cite", |app| quotes_scenes::cite(app, false)),
    ("cite-dark", |app| quotes_scenes::cite(app, true)),
    ("quoted", |app| quotes_scenes::quoted(app, false)),
    ("quoted-dark", |app| quotes_scenes::quoted(app, true)),
    ("cite-comment", |app| quotes_scenes::comment(app, false)),
    ("cite-comment-dark", |app| quotes_scenes::comment(app, true)),
    ("code-language", |app| writing_scenes::language(app, false)),
    ("code-language-dark", |app| {
        writing_scenes::language(app, true)
    }),
    ("panel", |app| panel(app, false)),
    ("panel-dark", |app| panel(app, true)),
    ("terminal", |app| terminal_scenes::terminal(app, false)),
    ("terminal-dark", |app| terminal_scenes::terminal(app, true)),
    ("terminal-link", |app| terminal_scenes::link(app, false)),
    ("terminal-link-dark", |app| terminal_scenes::link(app, true)),
    ("terminal-find", |app| terminal_scenes::find(app, false)),
    ("terminal-find-dark", |app| terminal_scenes::find(app, true)),
    ("terminal-menu", |app| terminal_scenes::menu(app, false)),
    ("terminal-menu-dark", |app| terminal_scenes::menu(app, true)),
    ("terminal-close", |app| terminal_scenes::closing(app, false)),
    ("terminal-close-dark", |app| {
        terminal_scenes::closing(app, true)
    }),
    ("terminal-chat", |app| terminal_scenes::chat(app, false)),
    ("terminal-split", |app| {
        terminal_scenes::split(app, false, false)
    }),
    ("terminal-split-dark", |app| {
        terminal_scenes::split(app, true, false)
    }),
    ("terminal-stacked", |app| {
        terminal_scenes::split(app, false, true)
    }),
    ("browser", |app| browser_scenes::page(app, false)),
    ("browser-dark", |app| browser_scenes::page(app, true)),
    ("browser-empty", |app| browser_scenes::empty(app, false)),
    ("browser-style", |app| {
        browser_style_scenes::styling(app, false)
    }),
    ("browser-style-dark", |app| {
        browser_style_scenes::styling(app, true)
    }),
    ("browser-mark", |app| {
        browser_mark_scenes::marking(app, false)
    }),
    ("browser-mark-dark", |app| {
        browser_mark_scenes::marking(app, true)
    }),
    ("browser-float", |app| {
        browser_float_scenes::floating(app, false)
    }),
    ("browser-float-dark", |app| {
        browser_float_scenes::floating(app, true)
    }),
    ("browser-record", |app| {
        browser_record_scenes::running(app, false)
    }),
    ("browser-record-dark", |app| {
        browser_record_scenes::running(app, true)
    }),
    ("browser-files", |app| {
        browser_extras_scenes::files(app, false)
    }),
    ("browser-files-dark", |app| {
        browser_extras_scenes::files(app, true)
    }),
    ("browser-sign-in", |app| {
        browser_extras_scenes::sign_in(app, false)
    }),
    ("browser-sign-in-dark", |app| {
        browser_extras_scenes::sign_in(app, true)
    }),
    ("browser-devices", |app| {
        browser_extras_scenes::devices(app, false)
    }),
    ("browser-devices-dark", |app| {
        browser_extras_scenes::devices(app, true)
    }),
    ("browser-more", |app| {
        browser_extras_scenes::more(app, false)
    }),
    ("browser-more-dark", |app| {
        browser_extras_scenes::more(app, true)
    }),
    ("browser-profile", |app| {
        browser_extras_scenes::profile(app, false)
    }),
    ("browser-profile-dark", |app| {
        browser_extras_scenes::profile(app, true)
    }),
    ("browser-no-sandbox", |app| {
        browser_extras_scenes::no_sandbox(app, false);
    }),
    ("browser-no-sandbox-dark", |app| {
        browser_extras_scenes::no_sandbox(app, true);
    }),
    ("browser-file", |app| {
        browser_extras_scenes::file(app, false)
    }),
    ("browser-file-dark", |app| {
        browser_extras_scenes::file(app, true)
    }),
    ("devices", |app| devices_scenes::list(app, false)),
    ("devices-dark", |app| devices_scenes::list(app, true)),
    ("devices-setup", |app| devices_scenes::setup(app, false)),
    ("devices-none", |app| devices_scenes::none(app, false)),
    ("device", |app| devices_scenes::screen(app, false)),
    ("device-dark", |app| devices_scenes::screen(app, true)),
    ("device-fold", |app| devices_scenes::fold(app, false)),
    ("device-duo", |app| devices_scenes::duo(app, false)),
    ("device-record", |app| {
        browser_record_scenes::device(app, false)
    }),
    ("device-floating", |app| {
        devices_scenes::floating(app, false)
    }),
    ("device-floating-dark", |app| {
        devices_scenes::floating(app, true)
    }),
    ("device-tools", |app| {
        devices_tools_scenes::tools(app, false)
    }),
    ("device-tools-dark", |app| {
        devices_tools_scenes::tools(app, true)
    }),
    ("device-tools-phone", |app| {
        devices_tools_scenes::phone(app, false)
    }),
    ("device-slow", |app| devices_scenes::slow(app, false)),
    ("diff", |app| diff(app, false, diff_scenes::opened)),
    ("diff-dark", |app| diff(app, true, diff_scenes::opened)),
    ("diff-split", |app| diff(app, false, diff_scenes::split)),
    ("diff-word", |app| diff(app, false, diff_scenes::word)),
    ("diff-word-dark", |app| diff(app, true, diff_scenes::word)),
    ("diff-long", |app| diff(app, false, diff_scenes::long)),
    ("diff-long-dark", |app| diff(app, true, diff_scenes::long)),
    ("diff-long-split", |app| {
        diff(app, false, diff_scenes::long_split)
    }),
    ("diff-long-split-dark", |app| {
        diff(app, true, diff_scenes::long_split)
    }),
    ("diff-comment", |app| {
        diff(app, false, diff_scenes::commented)
    }),
    ("diff-comment-dark", |app| {
        diff(app, true, diff_scenes::commented)
    }),
    ("diff-tree", |app| diff(app, false, diff_scenes::tree)),
    ("diff-base", |app| diff(app, false, diff_scenes::base)),
    ("diff-base-dark", |app| diff(app, true, diff_scenes::base)),
    ("diff-base-many", |app| {
        diff(app, false, diff_scenes::many_bases)
    }),
    ("diff-base-many-dark", |app| {
        diff(app, true, diff_scenes::many_bases)
    }),
    ("diff-tree-dark", |app| diff(app, true, diff_scenes::tree)),
    ("diff-base-long", |app| {
        diff(app, false, diff_scenes::long_base)
    }),
    ("diff-base-long-dark", |app| {
        diff(app, true, diff_scenes::long_base)
    }),
    ("diff-scopes", |app| diff(app, false, diff_scenes::scopes)),
    ("diff-scopes-dark", |app| {
        diff(app, true, diff_scenes::scopes)
    }),
    ("diff-commits", |app| diff(app, false, diff_scenes::commits)),
    ("diff-commits-dark", |app| {
        diff(app, true, diff_scenes::commits)
    }),
    ("diff-call", |app| diff(app, false, diff_scenes::call)),
    ("diff-call-dark", |app| diff(app, true, diff_scenes::call)),
    ("diff-repositories", |app| {
        diff(app, false, diff_scenes::several_of_a_turn)
    }),
    ("diff-repositories-dark", |app| {
        diff(app, true, diff_scenes::several_of_a_turn)
    }),
    ("diff-repository", |app| {
        diff(app, false, diff_scenes::several_to_read)
    }),
    ("diff-repository-dark", |app| {
        diff(app, true, diff_scenes::several_to_read)
    }),
    ("diff-tests", |app| {
        diff(app, false, diff_scenes::tests_hidden)
    }),
    ("diff-tests-dark", |app| {
        diff(app, true, diff_scenes::tests_hidden)
    }),
    ("subagents", |app| subagent_scenes::rows(app, false)),
    ("subagents-dark", |app| subagent_scenes::rows(app, true)),
    ("subagent-panel", |app| subagent_scenes::panel(app, false)),
    ("subagent-card", |app| subagent_scenes::card(app, false)),
    ("subagent-card-dark", |app| subagent_scenes::card(app, true)),
    ("subagent-panel-dark", |app| {
        subagent_scenes::panel(app, true)
    }),
    ("subagent-panel-workflow", |app| {
        subagent_scenes::panel_workflow(app, false)
    }),
    ("subagent-panel-workflow-dark", |app| {
        subagent_scenes::panel_workflow(app, true)
    }),
    ("subagent-panel-linked", |app| {
        subagent_scenes::linked(app, false)
    }),
    ("subagent-panel-linked-dark", |app| {
        subagent_scenes::linked(app, true)
    }),
    ("linked-thread", |app| linked_scenes::running(app, false)),
    ("linked-thread-dark", |app| {
        linked_scenes::running(app, true)
    }),
    ("linked-thread-reading", |app| {
        linked_scenes::reading(app, false)
    }),
    ("linked-thread-away", |app| linked_scenes::away(app, false)),
    ("linked-thread-away-dark", |app| {
        linked_scenes::away(app, true)
    }),
    ("linked-thread-unlinked", |app| {
        linked_scenes::unlinked(app, false)
    }),
    ("subagent-asks", |app| subagent_scenes::asking(app, false)),
    ("subagent-approvals", |app| {
        subagent_scenes::approvals(app, false)
    }),
    ("subagent-approvals-dark", |app| {
        subagent_scenes::approvals(app, true)
    }),
    ("subagent-beside", |app| subagent_scenes::beside(app, false)),
    ("subagent-beside-dark", |app| {
        subagent_scenes::beside(app, true)
    }),
    ("subagent-thread", |app| subagent_scenes::child(app, false)),
    ("subagent-bar-long", |app| {
        subagent_scenes::bar_long(app, false)
    }),
    ("subagent-bar-long-beside", |app| {
        subagent_scenes::bar_long_beside(app, false)
    }),
    ("subagent-work", |app| subagent_scenes::work(app, false)),
    ("subagent-work-dark", |app| subagent_scenes::work(app, true)),
    ("tool-calls", |app| tool_call_scenes::calls(app, false)),
    ("tool-calls-dark", |app| tool_call_scenes::calls(app, true)),
    ("put-away", |app| put_away(app, false)),
    ("put-away-dark", |app| put_away(app, true)),
    ("tools", |app| {
        let mut items = work("r1");
        items.push(answer(
            "answer",
            "r1",
            "The signal now starts at once. All 14 tests pass.",
        ));
        show(
            app,
            false,
            thread_of(items, &[("r1", RunStatus::Completed)]),
        );
        open(app, &["turn-fold:r1", "group:thought", "run-tests", "edit"]);
        // A new thread is not sent before the server has told them.
        if let Some(main) = app.main_mut() {
            main.set_config(&serde_json::json!({"settings": {}}));
        }
    }),
    ("ways-stash", |app| ways_scenes::stash(app, false)),
    ("ways-stash-dark", |app| ways_scenes::stash(app, true)),
    ("ways-stash-delete", |app| {
        ways_scenes::stash_asked(app, false)
    }),
    ("ways-stash-delete-dark", |app| {
        ways_scenes::stash_asked(app, true)
    }),
    ("ways-held", |app| ways_scenes::held(app, false)),
    ("ways-held-dark", |app| ways_scenes::held(app, true)),
    ("ways-suggest", |app| ways_scenes::suggestion(app, false)),
    ("ways-suggest-dark", |app| {
        ways_scenes::suggestion(app, true)
    }),
    ("palette", |app| palette_scenes::open(app, false, "")),
    ("palette-dark", |app| palette_scenes::open(app, true, "")),
    ("pasted-keys", |app| pasted_scenes::keys(app, false)),
    ("pasted-keys-dark", |app| pasted_scenes::keys(app, true)),
    ("pasted-keys-side", |app| pasted_scenes::side(app, false)),
    ("pasted-keys-side-dark", |app| {
        pasted_scenes::side(app, true)
    }),
    ("add-secret", |app| pasted_scenes::add(app, false)),
    ("add-secret-dark", |app| pasted_scenes::add(app, true)),
    ("palette-actions", |app| {
        palette_scenes::open(app, false, ">")
    }),
    ("palette-beside", |app| {
        palette_scenes::list(app, Listed::OpenBeside)
    }),
    ("palette-layout", |app| {
        palette_scenes::list(app, Listed::Layout)
    }),
    ("palette-search", |app| {
        palette_scenes::open(app, false, "lamp")
    }),
    ("palette-search-dark", |app| {
        palette_scenes::open(app, true, "lamp")
    }),
    ("search", |app| find_scenes::search(app, false)),
    ("search-dark", |app| find_scenes::search(app, true)),
    ("project-filter", |app| find_scenes::projects(app, false)),
    ("project-filter-dark", |app| {
        find_scenes::projects(app, true)
    }),
    ("new-thread", |app| new_thread(app, false)),
    ("release", |app| release_scenes::notice(app, false)),
    ("release-dark", |app| release_scenes::notice(app, true)),
    ("release-about", |app| {
        release_scenes::about(app, false, false)
    }),
    ("release-about-dark", |app| {
        release_scenes::about(app, true, false)
    }),
    ("release-about-newer", |app| {
        release_scenes::about(app, false, true)
    }),
    ("release-about-newer-dark", |app| {
        release_scenes::about(app, true, true)
    }),
    ("release-fetched", |app| {
        release_scenes::fetched(app, false, false)
    }),
    ("release-question", |app| {
        release_scenes::fetched(app, false, true)
    }),
    ("release-question-dark", |app| {
        release_scenes::fetched(app, true, true)
    }),
    ("clone", |app| cloning(app, false, "running")),
    ("clone-dark", |app| cloning(app, true, "running")),
    ("clone-failed", |app| cloning(app, false, "failed")),
    ("new-thread-dark", |app| new_thread(app, true)),
    ("row-menu", |app| threads_scenes::row_menu(app, false)),
    ("row-menu-dark", |app| threads_scenes::row_menu(app, true)),
    ("row-buttons", |app| threads_scenes::row_buttons(app, false)),
    ("row-buttons-dark", |app| {
        threads_scenes::row_buttons(app, true)
    }),
    ("snooze", |app| threads_scenes::snooze(app, false)),
    ("snooze-dark", |app| threads_scenes::snooze(app, true)),
    ("snoozed-shelf", |app| {
        threads_scenes::snoozed_shelf(app, false);
    }),
    ("snoozed-shelf-dark", |app| {
        threads_scenes::snoozed_shelf(app, true);
    }),
    ("custom-snooze", |app| {
        threads_scenes::custom_snooze(app, false)
    }),
    ("custom-snooze-dark", |app| {
        threads_scenes::custom_snooze(app, true);
    }),
    ("delete-thread", |app| threads_scenes::delete(app, false)),
    ("delete-thread-dark", |app| {
        threads_scenes::delete(app, true)
    }),
    ("setup", |app| threads_scenes::setup(app, false, false)),
    ("setup-dark", |app| threads_scenes::setup(app, true, false)),
    ("setup-failed", |app| {
        threads_scenes::setup(app, false, true)
    }),
    ("field", |app| field(app, false)),
    ("field-dark", |app| field(app, true)),
    ("files", |app| mentions(app, false, "Look at @sig")),
    ("files-dark", |app| mentions(app, true, "Look at @sig")),
    ("at", |app| mentions(app, false, "Look at @la")),
    ("at-dark", |app| mentions(app, true, "Look at @la")),
    ("references", |app| references(app, false)),
    ("references-dark", |app| references(app, true)),
    ("commands", |app| mentions(app, false, "/")),
    ("skills", |app| mentions(app, false, "$")),
    ("side-commands", |app| {
        mentions(app, false, "/");
        forks_scenes::offers_side_chats(app);
        if let Some(main) = app.main_mut() {
            main.typed(NOW);
        }
    }),
    ("attached", |app| attached(app, false)),
    ("attached-dark", |app| attached(app, true)),
    ("add-project", |app| adding_project(app, false, None)),
    ("add-folder", |app| {
        adding_project(app, false, Some(Step::Folder));
    }),
    ("add-folder-dark", |app| {
        adding_project(app, true, Some(Step::Folder));
    }),
    ("projects-menu", |app| {
        tools(app, false);
        if let Some(main) = app.main_mut() {
            main.toggle_projects();
        }
    }),
    ("remove-project", |app| a_removal(app, false)),
    ("remove-project-dark", |app| a_removal(app, true)),
    ("models", two_accounts),
    ("actions", |app| actions(app, false)),
    ("actions-menu", |app| actions_scenes::menu(app, false)),
    ("actions-menu-dark", |app| actions_scenes::menu(app, true)),
    ("actions-edit", |app| actions_scenes::edit(app, false)),
    ("actions-edit-dark", |app| actions_scenes::edit(app, true)),
    ("actions-delete", |app| actions_scenes::delete(app, false)),
    ("actions-delete-dark", |app| {
        actions_scenes::delete(app, true)
    }),
    ("actions-running", |app| actions_scenes::running(app, false)),
    ("actions-running-dark", |app| {
        actions_scenes::running(app, true)
    }),
    ("actions-icons", |app| actions_scenes::icons(app, false)),
    ("actions-icons-dark", |app| actions_scenes::icons(app, true)),
    ("streaming", |app| streaming(app, false)),
    ("streaming-dark", |app| streaming(app, true)),
    ("stopped", stopped),
    ("run-failed", |app| run_failed(app, false)),
    ("run-failed-dark", |app| run_failed(app, true)),
    ("run-failed-stream", |app| run_failed_stream(app, false)),
    ("run-failed-stream-dark", |app| run_failed_stream(app, true)),
    ("run-failed-long", |app| run_failed_long(app, false)),
    ("run-failed-long-dark", |app| run_failed_long(app, true)),
    ("run-failed-elsewhere", |app| {
        run_failed_elsewhere(app, false)
    }),
    ("run-failed-elsewhere-dark", |app| {
        run_failed_elsewhere(app, true)
    }),
    ("folder-missing", |app| folder_missing(app, false)),
    ("folder-missing-dark", |app| folder_missing(app, true)),
    ("run-failed-folded", |app| run_failed_folded(app, false)),
    ("run-failed-folded-dark", |app| run_failed_folded(app, true)),
    ("sent-pictures", |app| sent_pictures(app, false)),
    ("sent-pictures-dark", |app| sent_pictures(app, true)),
    ("file-open", |app| file_open(app, false)),
    ("file-open-dark", |app| file_open(app, true)),
    ("file-comments", |app| file_comments(app, false)),
    ("file-comments-dark", |app| file_comments(app, true)),
    ("output", |app| output(app, false)),
    ("output-dark", |app| output(app, true)),
    ("approval", |app| approval(app, false)),
    ("approval-dark", |app| approval(app, true)),
    ("approval-long", approval_of_a_long_command),
    ("approval-change", approval_of_a_change),
    ("question", |app| question(app, false)),
    ("question-dark", |app| question(app, true)),
    ("question-files", |app| question_with_files(app, false)),
    ("question-files-dark", |app| question_with_files(app, true)),
    ("question-files-choice", |app| {
        question_with_a_choice(app, false)
    }),
    ("question-files-choice-dark", |app| {
        question_with_a_choice(app, true);
    }),
    ("question-files-side", |app| {
        question_with_files_aside(app, false);
    }),
    ("question-files-side-dark", |app| {
        question_with_files_aside(app, true);
    }),
    ("long", |app| long(app, 402)),
    ("very-long", |app| long(app, 5_000)),
    ("offline", |app| {
        tools(app, false);
        if let Some(main) = app.main_mut() {
            main.view.connection = Connection::Waiting {
                failures: 3,
                reason: "http://127.0.0.1:4773 cannot be reached: Connection refused".into(),
            };
            main.draft = TextEdit::new("Then also check the lamp");
            main.notice = Some("Not sent. Not connected.".into());
        }
    }),
    #[cfg(feature = "tooling")]
    ("live", live),
    ("empty", |app| {
        let thread = thread_of(Vec::new(), &[]);
        show(app, false, thread);
    }),
    ("pairing", |app| pairing(app, false)),
    ("pairing-dark", |app| pairing(app, true)),
    ("pairing-over-ssh", |app| pairing_over_ssh(app, false)),
    ("pairing-over-ssh-dark", |app| pairing_over_ssh(app, true)),
    ("pairing-code-kept", |app| {
        for_the_account(app, false, &HttpError::CodeKept);
    }),
    ("pairing-code-kept-dark", |app| {
        for_the_account(app, true, &HttpError::CodeKept);
    }),
    ("pairing-code-spent", |app| {
        for_the_account(app, false, &HttpError::CodeSpent);
    }),
    ("pairing-code-spent-dark", |app| {
        for_the_account(app, true, &HttpError::CodeSpent);
    }),
];

/// The screen that asks for a server, with a link that was refused.
fn pairing(app: &mut App, dark: bool) {
    app.dark = Some(dark);
    app.screen = Screen::Pairing(Box::new(Pairing::refused(
        "http://127.0.0.1:4773/pair",
        "There is no code in this link. Paste the whole line after “Pairing URL:”.",
    )));
}

/// "Pair again" at an address was answered over SSH, where the server has a route over SSH already.
fn pairing_over_ssh(app: &mut App, dark: bool) {
    app.dark = Some(dark);
    let mut pairing = Pairing::default();
    pairing.again = Some(("lighthouse".into(), "https://lighthouse.example".into()));
    pairing.hosts = Some(["keeper@workshop".into(), "keeper@harbor".into()]);
    pairing.phase = crate::app::Phase::Replace {
        was: "http://harbor.ssh.invalid".into(),
        session: Box::new(talia_native_client::Session {
            origin: "http://workshop.ssh.invalid".into(),
            environment_id: "lighthouse".into(),
            label: "Lighthouse".into(),
            token: "made up".into(),
        }),
        asked: -60_000,
    };
    app.screen = Screen::Pairing(Box::new(pairing));
}

/// The same with a link to the port that a machine opens at home for the devices of its account.
fn for_the_account(app: &mut App, dark: bool, why: &HttpError) {
    app.dark = Some(dark);
    let link = "http://192.168.1.20:3773/pair";
    app.screen = Screen::Pairing(Box::new(Pairing::refused(link, &why.to_string())));
}

/// A real server, for the comparison with the web app (`native/looks`): the session of this home
/// folder, the thread `TALIA_LOOKS_THREAD` open, and the time stopped at `TALIA_LOOKS_NOW`
/// (milliseconds), from where it goes on with `TALIA_LOOKS_GOES_ON`. Without that time it does
/// nothing, so that drawing every scene never connects to anyone's server.
#[cfg(feature = "tooling")]
fn live(app: &mut App) {
    let set = |name| std::env::var(name).ok();
    let Some(now) = set("TALIA_LOOKS_NOW").and_then(|now| now.parse().ok()) else {
        return;
    };
    match set("TALIA_LOOKS_GOES_ON") {
        Some(_) => app.time_from(now),
        None => app.stop_time(now),
    }
    // A picture starts no server.
    app.here.config = None;
    app.resume();
    if let (Some(main), Some(thread)) = (app.main_mut(), set("TALIA_LOOKS_THREAD")) {
        main.open_thread(&thread);
    }
}

pub(crate) fn show(app: &mut App, dark: bool, thread: ThreadView) {
    app.dark = Some(dark);
    app.now = NOW;
    let running = { thread.runs.last() }.is_some_and(|run| run.status == RunStatus::Running);
    // The row of a thread that asks says so, and stays out of the shelf of those that only work.
    let asks = { thread.items.iter() }.find_map(|item| match &item.kind {
        Kind::Approval(approval) if approval.waiting.pending => Some(ThreadState::NeedsApproval),
        Kind::Question(asked) if asked.waiting.pending => Some(ThreadState::NeedsInput),
        // The server lists a waiting card as a question.
        Kind::Unshown if item.status == Status::Running => Some(ThreadState::NeedsInput),
        Kind::Secret(asked) if asked.open() => Some(ThreadState::NeedsInput),
        Kind::Link(asked) if asked.state == link_request::State::Pending => {
            Some(ThreadState::NeedsInput)
        }
        _ => None,
    });
    let first = asks.unwrap_or(if running {
        ThreadState::Working
    } else {
        ThreadState::Idle
    });
    let mut main = Main::new(Server::Scripted(Vec::new()));
    main.environment = "This machine".into();
    main.open_thread(&thread.id);
    main.show_at_once(View {
        retry_in: std::time::Duration::ZERO,
        way: None,
        found: Arc::default(),
        pairing: None,
        unencrypted: Default::default(),
        connection: Connection::Connected { failures: 0 },
        shell: Arc::new(shell(first)),
        thread: Some(Arc::new(thread)),
        beside: Arc::default(),
        catalog: Arc::new(catalog()),
        branches: Arc::new(("/work/lighthouse".into(), branches())),
        run: None,
        changes: Some(Changes {
            cwd: "/work/lighthouse".into(),
            branch: Some("feat/fog-signal".into()),
            base: Some("main".into()),
            insertions: 42,
            deletions: 7,
            dirty: true,
            revision: String::new(),
        }),
        no_repository: false,
        folders: Default::default(),
        details: Arc::default(),
        brought: Default::default(),
    });
    app.screen = Screen::Main(Box::new(main));
}

/// A thread whose checkout has two changed files.
pub(crate) fn git(app: &mut App, dark: bool) {
    git_on(app, dark, "feat/fog-signal");
}

fn git_on(app: &mut App, dark: bool, branch: &str) {
    let items = vec![answer("answer", "r1", "The signal now starts at once.")];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    changed_checkout(app, branch);
}

/// The dialog of a commit with the list of its branches open.
fn commit_branches(app: &mut App, dark: bool, branch: &str) {
    git_on(app, dark, branch);
    if let Some(main) = app.main_mut() {
        main.open_commit_dialog();
        if let Some(dialog) = main.commits.dialog.as_mut() {
            dialog.choosing = true;
        }
    }
}

/// A started thread that has no message yet: it can still be moved to a new worktree.
fn unstarted(app: &mut App, dark: bool) {
    show(app, dark, thread_of(Vec::new(), &[]));
    changed_checkout(app, "feat/fog-signal");
}

/// The same with the line that stays under the field.
fn unstarted_strip(app: &mut App, dark: bool) {
    unstarted(app, dark);
    let key = talia_native_client::preferences::COMPOSER_CONTEXT;
    if let Some(setting) = talia_native_client::preferences::setting(key) {
        app.set_setting(setting, serde_json::json!(true));
    }
}

/// The open thread's folder is a repository with two changed files.
fn changed_checkout(app: &mut App, branch: &str) {
    let file = |path: &str, insertions: u64, deletions: u64| serde_json::json!({"path": path, "insertions": insertions, "deletions": deletions});
    let local = serde_json::json!({
        "isRepo": true, "refName": branch, "isDefaultRef": false,
        "hasPrimaryRemote": true, "hasWorkingTreeChanges": true,
        "sourceControlProvider": {"kind": "github"},
        "workingTree": {"rootPath": "/work/lighthouse", "files": [
            file("src/signal/horn.rs", 9, 4), file("docs/signal.md", 3, 0),
        ]},
    });
    let remote = serde_json::json!({
        "hasUpstream": true, "aheadCount": 0, "behindCount": 0, "pr": null,
    });
    if let Some(main) = app.main_mut() {
        // The card starts without them.
        main.show_on_card("gitActions", true);
        main.heard_git(&serde_json::json!({
            "_tag": "snapshot", "local": local, "remote": remote,
        }));
    }
}

/// A thread with a pull request, its page open and answered.
fn pull(app: &mut App, dark: bool) {
    git(app, dark);
    let Some(main) = app.main_mut() else { return };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        Arc::make_mut(row).pull = Some(PullRef {
            repository: "keeper/lighthouse".to_owned(),
            number: 12,
            url: "https://github.com/keeper/lighthouse/pull/12".to_owned(),
            title: Some("Start the fog signal at once".to_owned()),
            state: Some("open".to_owned()),
            ..PullRef::default()
        });
    }
    main.open_pull();
    let check = |name: &str, status: &str, description: &str| serde_json::json!({"name": name, "status": status, "description": description, "url": null});
    let detail = serde_json::json!({
        "provider": "github",
        "title": "Start the fog signal at once",
        "body": "The signal waited for **two** readings. It now starts with the first one.",
        "url": "https://github.com/keeper/lighthouse/pull/12",
        "author": {"login": "keeper"}, "state": "open", "isDraft": false,
        "mergeability": "mergeable", "additions": 12, "deletions": 4, "changedFiles": 2,
        "headBranch": "feat/fog-signal", "headSha": "abc123", "baseBranch": "main",
        "checks": [check("build", "success", "Passed in 2m"), check("test", "pending", "Running")],
        "capabilities": {"actions": ["merge"], "mergeMethods": ["merge", "squash", "rebase"]},
        "viewerPermissions": {"actions": ["merge"]},
        "mergeCapabilities": {"merge": true, "squash": true, "rebase": false},
    });
    let activity = serde_json::json!({"comments": [{
        "author": {"login": "bea"}, "body": "Does it still stop after two clear readings?",
        "createdAt": "2026-03-01T10:00:00Z",
    }], "reviewThreads": []});
    answer_pull(main, &detail, &activity);
}

/// Answers the page's two reads, which a scene's server never does.
pub fn answer_pull(main: &mut Main, detail: &serde_json::Value, activity: &serde_json::Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked: Vec<(u64, serde_json::Value)> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == pulls::DETAIL => {
                Some((*number, detail.clone()))
            }
            Action::Call { number, call } if call.method == pulls::ACTIVITY => {
                Some((*number, activity.clone()))
            }
            _ => None,
        })
        .collect();
    for (number, answer) in asked {
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
    }
}

pub(crate) fn open(app: &mut App, keys: &[&str]) {
    if let Some(main) = app.main_mut() {
        for key in keys {
            main.toggle(key);
        }
    }
}

fn shell(first: ThreadState) -> ShellView {
    let row = |id: &str, title: &str, project: &str, state, minutes: Millis| {
        let mut row = ThreadRow::sample(id, title, project, state, NOW - minutes * MINUTE);
        row.branch = Some("feat/fog-signal".into());
        row.cwd = "/work/lighthouse".into();
        row.root = "/work/lighthouse".into();
        let id = match project {
            "Lighthouse" => "p1",
            "Harbour map" => "p2",
            _ => "p3",
        };
        row.project_id = id.into();
        Arc::new(row)
    };
    let settled = |id: &str, title: &str, project: &str, minutes| {
        let row = row(id, title, project, ThreadState::Idle, minutes);
        Arc::new((*row).clone().settled())
    };
    let project = |id: &str, title: &str| {
        Arc::new(wire::Project {
            id: id.into(),
            title: title.into(),
            has_custom_title: false,
            updated_at: String::new(),
            scripts: Vec::new(),
            repository_identity: None,
            favicon_path: None,
            project_icon: None,
            tracks_folders: false,
            pinned: false,
            archived: false,
            created_at: String::new(),
            workspace_root: format!("/work/{}", title.to_lowercase().replace(' ', "-")),
        })
    };
    ShellView {
        lists: 1,
        settled: std::sync::Arc::default(),
        tasks: std::sync::Arc::default(),
        projects: vec![project("p1", "Lighthouse"), project("p2", "Harbour map")],
        threads: vec![
            row("t1", "Fog signal starts too late", "Lighthouse", first, 0),
            row(
                "t2",
                "Draw the buoys from the new chart",
                "Harbour map",
                ThreadState::Working,
                4,
            ),
            row(
                "t3",
                "May I delete the old tide tables?",
                "Harbour map",
                ThreadState::NeedsApproval,
                12,
            ),
            row(
                "t4",
                "Lamp schedule for the winter",
                "Lighthouse",
                ThreadState::Completed,
                55,
            ),
            row(
                "t5",
                "Update the weather client",
                "Lighthouse",
                ThreadState::Failed,
                60 * 5,
            ),
            settled("t6", "Name the harbour lights", "Harbour map", 60 * 26),
            settled(
                "t7",
                "First sketch of the keeper's log",
                "Keeper log",
                60 * 80,
            ),
        ],
        loaded: true,
        copied: false,
        removals: 0,
        approving: Default::default(),
        questioning: Default::default(),
        sequence: Some(40),
    }
}

pub(crate) fn thread_of(items: Vec<Arc<Item>>, runs: &[(&str, RunStatus)]) -> ThreadView {
    let stopped: std::collections::HashSet<String> = { items.iter() }
        .filter(|item| matches!(item.kind, Kind::Stopped(_)))
        .filter_map(|item| item.run.clone())
        .collect();
    ThreadView {
        workflows: Arc::default(),
        subagents: Arc::default(),
        context: Some(ContextUsage {
            used_tokens: 61_000,
            max_tokens: Some(200_000),
            ..ContextUsage::default()
        }),
        id: "t1".into(),
        items: items.into(),
        runs: runs
            .iter()
            .map(|(id, status)| RunTimes {
                id: (*id).into(),
                status: *status,
                started: Some(NOW - 83_000),
                completed: (*status != RunStatus::Running).then_some(NOW - 2_000),
                stop_asked: stopped.contains(*id),
                limited: false,
                retry_preparation: false,
                ended: false,
            })
            .collect(),
        older: Older::None,
        older_why: None,
        loaded: true,
        behind: false,
        copied: false,
        problem: None,
        put_away: false,
        queued: Arc::default(),
        turns: Arc::default(),
        rewind: Default::default(),
        work: Arc::default(),
        origins: Arc::default(),
        stop: None,
        continuation: None,
        tasks: None,
        task_line: None,
        resume: Default::default(),
        stamps: Default::default(),
        sizes: Arc::default(),
        alone: None,
        shared: None,
    }
}

pub(crate) fn item(id: &str, run: &str, status: Status, kind: Kind) -> Arc<Item> {
    Arc::new(Item {
        id: id.into(),
        run: Some(run.into()),
        status,
        ending: None,
        started: Some(NOW - 80_000),
        completed: Some(NOW - 10_000),
        kind,
        message: None,
    })
}

pub(crate) fn user(id: &str, run: &str, text: &str) -> Arc<Item> {
    let kind = Kind::User {
        steer: None,
        text: text.into(),
        attachments: Vec::new(),
        context: serde_json::Value::Null,
        retried: false,
        author: Default::default(),
        fresh: false,
        script: None,
        switch: None,
    };
    item(id, run, Status::Done, kind)
}

pub(crate) fn answer(id: &str, run: &str, text: &str) -> Arc<Item> {
    let kind = Kind::Assistant {
        text: text.into(),
        streaming: false,
    };
    item(id, run, Status::Done, kind)
}

pub(crate) fn tool(kind: ToolKind, title: &str, subject: &str) -> Tool {
    Tool {
        kind,
        title: title.into(),
        subject: subject.into(),
        output: String::new(),
        description: String::new(),
        declined: false,
        lines: None,
        exit_code: None,
        args: Vec::new(),
        omitted: false,
        pictures: 0,
        viewed: None,
        changes: Vec::new(),
        found: Vec::new(),
        own: None,
        other: None,
    }
}

pub(crate) const FIXED: &str =
    "The signal waited for **two** readings below the limit, one minute apart, so it \
started a minute late. It now starts with the first reading and stops only after two clear ones:

```rust
fn next(self, metres: u32) -> Signal {
    match (self, metres < LIMIT) {
        (_, true) => Signal::Sounding { clear: 0 },
        (Signal::Sounding { clear: 0 }, false) => Signal::Sounding { clear: 1 },
        _ => Signal::Silent,
    }
}
```

What changed:

- `signal.rs` starts at once and keeps sounding through a short gap in the fog.
- The test `fog_that_flickers` now covers a gap of one reading.

| Reading | Before | Now |
| --- | --- | --- |
| 180 m | silent | sounding |
| 175 m | sounding | sounding |
| 900 m | silent | sounding |
| 950 m | silent | silent |

All 14 tests pass. The [manual](https://example.com/fog) asks for a start within 30 seconds, which \
this now meets.";

pub(crate) fn work(run: &str) -> Vec<Arc<Item>> {
    let done = Status::Done;
    let search = tool(ToolKind::Search, "Searched", "LIMIT|Sounding");
    let read = tool(ToolKind::Other, "Read", "src/signal.rs");
    let edit = Tool {
        lines: Some((9, 4)),
        output: "- if self.low_readings >= 2 {\n+ if metres < LIMIT {".into(),
        ..tool(ToolKind::Edit, "Edited", "src/signal.rs")
    };
    let failed = Tool {
        output: "thread 'fog_that_flickers' panicked at tests/signal.rs:41:\nassertion `left == right` failed\n  left: Silent\n right: Sounding { clear: 1 }".into(),
        exit_code: Some(101),
        ..tool(ToolKind::Command, "Ran command", "cargo test signal")
    };
    let passed = Tool {
        output: "running 14 tests\ntest result: ok. 14 passed; 0 failed; finished in 0.21s".into(),
        exit_code: Some(0),
        ..tool(ToolKind::Command, "Ran command", "cargo test")
    };
    vec![
        user(
            "ask",
            run,
            "The fog signal starts a minute too late when the fog comes in quickly. Can you find out why, and fix it?",
        ),
        answer(
            "first-words",
            run,
            "I'll look at how the signal decides when to start.",
        ),
        item(
            "thought",
            run,
            done,
            Kind::Reasoning {
                text: "Two readings are needed before it starts. They come once a minute.".into(),
                streaming: false,
                cut: false,
            },
        ),
        item("search", run, done, Kind::Tool(search)),
        item("read", run, done, Kind::Tool(read)),
        item("edit", run, done, Kind::Tool(edit)),
        item("run-tests", run, Status::Failed, Kind::Tool(failed)),
        answer(
            "between",
            run,
            "One test expects a gap in the fog to keep the signal on. I'll keep that.",
        ),
        item("run-again", run, done, Kind::Tool(passed)),
    ]
}

/// For a test: a question of `ssh` that stands aside, over what is on the screen.
pub fn ssh_aside(app: &mut App) {
    crate::ssh_scenes::aside(app);
}

pub fn float_connecting(app: &mut App, device: bool) {
    crate::browser_float_scenes::connecting(app, device);
}

pub(crate) fn tools(app: &mut App, dark: bool) {
    let mut items = work("r1");
    items.push(answer("answer", "r1", FIXED));
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// A thread that was settled five minutes ago, with the line under its last message that says so.
fn put_away(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let open = main.thread_id().unwrap_or_default().to_owned();
    let mut shell = (*main.view.shell).clone();
    for row in shell.threads.iter_mut().filter(|row| row.id == open) {
        let mut settled = (**row).clone().settled();
        settled.settled_at = Some(talia_native_client::usage::iso(NOW - 5 * 60_000));
        *row = Arc::new(settled);
    }
    main.view.shell = Arc::new(shell);
}

/// The panel beside the thread, at the changes.
pub(crate) fn diff(app: &mut App, dark: bool, then: fn(&mut App)) {
    tools(app, dark);
    then(app);
}

fn panel(app: &mut App, dark: bool) {
    tools(app, dark);
    diff_scenes::branch(app);
    if let Some(main) = app.main_mut() {
        main.open_surface(Surface::Diff);
    }
}

/// A new thread of the newest project, to start in a worktree.
pub(crate) fn new_thread(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        let project = Arc::make_mut(project);
        let folder = project.title.to_lowercase().replace(' ', "-");
        project.workspace_root = format!("/home/keeper/code/{folder}");
    }
    main.view.shell = Arc::new(shell);
    main.new_thread();
    let config = serde_json::json!({"settings": {"defaultThreadEnvMode": "worktree"}});
    main.set_config(&config);
    let refs = serde_json::json!({"isRepo": true, "refs": [
        {"name": "feat/fog-signal", "current": true},
        {"name": "main", "isDefault": true},
    ]});
    answer_call(main, "vcs.listRefs", refs);
}

/// A new thread of a project whose repository is being cloned, or could not be.
fn cloning(app: &mut App, dark: bool, phase: &str) {
    new_thread(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(project) = main.thread_row().map(|row| row.project_id.clone()) else {
        return;
    };
    let failed = (phase == "failed")
        .then_some("fatal: unable to access the repository: the network is unreachable");
    main.cloned(&[serde_json::json!([{
        "projectId": project, "destinationPath": "/home/keeper/code/lighthouse",
        "repository": {"nameWithOwner": "keeper/lighthouse"}, "phase": phase,
        "stage": "receiving", "percent": 42, "detail": "1.20 MiB | 3.00 MiB/s", "error": failed,
    }])]);
}

/// Answers the last request of this kind, as the server would.
pub(crate) fn answer_call(main: &mut Main, method: &str, value: serde_json::Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        main.heard(Event::Answered {
            number,
            answer: Ok(value),
        });
    }
}

/// The list over the message field, open on what `written` ends with.
fn mentions(app: &mut App, dark: bool, written: &str) {
    tools(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    // A server that links machines, and one paired with this device for `@` to offer.
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["peerLinks"] = serde_json::json!(true);
    main.set_config(&config);
    main.places.mentions.paired = vec![("laptop".into(), "Harbour laptop".into())];
    main.draft = TextEdit::new(written);
    main.draft.focused = true;
    main.typed(NOW);
    if let Server::Scripted(actions) = &main.server
        && let Some(number) = actions.iter().rev().find_map(|action| match action {
            Action::Call { number, call } if call.method == "projects.searchEntries" => {
                Some(*number)
            }
            _ => None,
        })
    {
        let entry = |path: &str, kind: &str| serde_json::json!({"path": path, "kind": kind});
        let answer = Ok(serde_json::json!({"entries": [
            entry("src/signal.rs", "file"),
            entry("src/signal", "directory"),
            entry("src/signal/timing.rs", "file"),
            entry("tests/signal_starts_on_time.rs", "file"),
        ]}));
        main.heard(Event::Answered { number, answer });
    }
}

/// `#` in the message field: the project's pull requests.
fn references(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        if project.id == "p1" {
            let identity = crate::app::links::identity("github", "github.com/harbour/lighthouse");
            Arc::make_mut(project).repository_identity = Some(identity);
        }
    }
    main.view.shell = Arc::new(shell);
    main.draft = TextEdit::new("Follow on from #");
    main.draft.focused = true;
    main.typed(NOW);
    let pull = |number: u32, title: &str, state: &str, draft: bool| {
        serde_json::json!({
            "projectId": "p1", "host": "github.com", "repository": "harbour/lighthouse",
            "number": number, "title": title, "state": state, "isDraft": draft,
            "url": format!("https://github.com/harbour/lighthouse/pull/{number}"),
            "headBranch": "feat/lamp", "baseBranch": "main",
            "updatedAt": format!("2026-03-{:02}T10:00:00.000Z", number % 28),
        })
    };
    let entries = [
        pull(44, "Keep the lamp's state on disk", "open", false),
        pull(41, "Count the fog signal in seconds", "open", true),
        pull(38, "Start the signal on time", "merged", false),
        pull(35, "A second lamp", "closed", false),
    ];
    let listing = serde_json::json!({"entries": entries, "providers": []});
    answer_call(main, "pullRequests.list", listing);
}

/// The dialog that adds a project: where from, or a folder being browsed.
fn adding_project(app: &mut App, dark: bool, source: Option<Step>) {
    tools(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.open_add_project();
    let Some(source) = source else {
        return;
    };
    main.choose_source(source);
    let entry = |name: &str| serde_json::json!({"name": name, "fullPath": format!("/home/keeper/code/{name}")});
    let names = ["lighthouse", "lantern", "notes", "tide-tables", "work"];
    let entries: Vec<_> = names.into_iter().map(entry).collect();
    answer_call(
        main,
        "filesystem.browse",
        serde_json::json!({"parentPath": "/home/keeper/code", "entries": entries}),
    );
    main.add_project_key(&KeyEvent::from(Key::Down), NOW);
}

/// The question before a project goes.
fn a_removal(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    // It has stood long enough to be answered.
    main.ask_removal("p1", NOW - 1000);
}

/// Makes the pixels that were asked for, as the thread beside the window would.
fn answer_pictures(main: &mut Main) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let wanted = actions.iter().filter_map(|action| match action {
        Action::Fetch {
            number,
            source: Source::File(bytes),
            decode,
        } => Some((*number, Arc::clone(bytes), *decode)),
        _ => None,
    });
    for (number, bytes, decode) in wanted.collect::<Vec<_>>() {
        let decoded = decode(&bytes);
        let file = Ok(attached::File { bytes, decoded });
        main.heard(Event::Fetched { number, file });
    }
}

/// A picture for the message, or the report, that is kept under this name.
pub(crate) fn attach_picture_to(app: &mut App, thread: &str) {
    let picture = Picture::new("lamp-room.png", gradient(0));
    if let (Some(main), Some(picture)) = (app.main_mut(), picture) {
        main.attach_to(thread, picture);
        answer_pictures(main);
    }
}

/// Two pictures and three files: one stored, one under way, one the server refused.
fn attached(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    for (name, hue) in [("lamp-room.png", 0), ("harbour.png", 120)] {
        if let Some(picture) = Picture::new(name, gradient(hue)) {
            main.attach(picture);
        }
    }
    answer_pictures(main);
    main.attach_file("signal-log.csv", vec![b'x'; 18_432]);
    answer_call(
        main,
        "attachments.createUploadUrl",
        serde_json::json!({"attachmentId": "a1", "relativeUrl": "/api/attachments/upload/a.b"}),
    );
    let sent = match &main.server {
        Server::Scripted(actions) => match actions.last() {
            Some(Action::Upload { number, .. }) => Some(*number),
            _ => None,
        },
        Server::Live(_) => None,
    };
    if let Some(number) = sent {
        let answer = Ok(serde_json::Value::Null);
        main.heard(Event::Answered { number, answer });
    }
    main.attach_file("tide-tables.pdf", vec![b'x'; 240_000]);
    answer_call(
        main,
        "attachments.createUploadUrl",
        serde_json::json!({"attachmentId": "a2", "relativeUrl": "/api/attachments/upload/c.d"}),
    );
    main.attach_file("notes.md", b"# Notes".to_vec());
    if let Server::Scripted(actions) = &main.server
        && let Some(Action::Call { number, .. }) = actions.last()
    {
        let number = *number;
        let answer = Err(Refusal {
            tag: String::new(),
            text: "This server does not support file attachments.".into(),
        });
        main.heard(Event::Answered { number, answer });
    }
}

/// A picture of 96 by 64 points in shades of one colour.
fn gradient(hue: u8) -> Vec<u8> {
    let (width, height) = (96_u8, 64_u8);
    let pixels = (0..height).flat_map(|y| {
        (0..width).flat_map(move |x| [x.wrapping_mul(2), y.wrapping_add(hue), 200 - y, 255])
    });
    let pixels: Vec<u8> = pixels.collect();
    let mut file = Vec::new();
    let mut png = png::Encoder::new(&mut file, width.into(), height.into());
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    let written = png
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&pixels));
    if written.is_err() {
        file.clear();
    }
    file
}

/// The card with the project's actions, one of them run.
pub(crate) fn actions(app: &mut App, dark: bool) {
    tools(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let test = ProjectAction::new("Test", "cargo test", &[]);
    let lint = ProjectAction::new("Lint", "cargo clippy", std::slice::from_ref(&test.raw));
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.first_mut() {
        Arc::make_mut(row).actions = Arc::new(vec![test.raw, lint.raw]);
    }
    main.view.run = Some(Arc::new(RunView {
        thread: "t1".into(),
        name: "Test".into(),
        detail: Arc::new(Detail {
            fetch: Fetch::Ready,
            output: Styled {
                text: "running 14 tests\ntest result: ok. 14 passed\n".into(),
                runs: Vec::new(),
            },
            ..Detail::default()
        }),
        typed: None,
    }));
}

pub(crate) fn streaming(app: &mut App, dark: bool) {
    let mut items = work("r1");
    items.truncate(9);
    let half = FIXED.find("        _ => Signal").unwrap_or(FIXED.len());
    items.push(item(
        "answer",
        "r1",
        Status::Running,
        Kind::Assistant {
            text: FIXED[..half].into(),
            streaming: true,
        },
    ));
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
}

fn stopped(app: &mut App) {
    let mut items = work("r1");
    items.truncate(6);
    let kind = Kind::Stopped("Stopped by user".into());
    items.push(item("stopped", "r1", Status::Done, kind));
    show(
        app,
        false,
        thread_of(items, &[("r1", RunStatus::Interrupted)]),
    );
}

/// Sets what open rows have of their items, as the client would.
pub(crate) fn give(app: &mut App, details: &[(&str, Detail)]) {
    if let Some(main) = app.main_mut() {
        let details = details
            .iter()
            .map(|(item, detail)| ((*item).to_owned(), Arc::new(detail.clone())));
        main.view.details = Arc::new(details.collect());
    }
}

fn printed(text: &str, runs: Vec<(std::ops::Range<usize>, Style)>) -> Detail {
    Detail {
        fetch: Fetch::Ready,
        output: Styled {
            text: text.into(),
            runs,
        },
        ..Detail::default()
    }
}

/// Commands that are open: one that failed, with colours, and a long one whose start is gone.
fn output(app: &mut App, dark: bool) {
    let script = "set -e\nfor station in fog tides buoys lamp; do\n  ./read \"$station\" \\\n    --since yesterday\n  ./check \"$station\"\ndone";
    let failed = Tool {
        exit_code: Some(101),
        ..tool(ToolKind::Command, "Ran command", "cargo test signal")
    };
    let long = Tool {
        exit_code: Some(0),
        ..tool(ToolKind::Command, "Ran command", script)
    };
    let looked = Tool {
        args: vec![
            ("query".to_owned(), "tides of the harbour".to_owned()),
            ("limit".to_owned(), "3".to_owned()),
        ],
        omitted: true,
        ..tool(ToolKind::Other, "search_charts", "tides of the harbour")
    };
    let items = vec![
        user(
            "ask",
            "r1",
            "Run the tests of the signal, then read the stations.",
        ),
        item("failed", "r1", Status::Failed, Kind::Tool(failed)),
        item("long", "r1", Status::Done, Kind::Tool(long)),
        item("call", "r1", Status::Done, Kind::Tool(looked)),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
    let text = "running 2 tests\ntest fog_that_flickers ... FAILED\ntest clear_night ... ok\n\nerror: 1 test failed";
    let style = |palette, bold| Style {
        color: Some(Ink::Palette(palette)),
        bold,
        ..Style::default()
    };
    let at = |part: &str, style| {
        let start = text.find(part).unwrap_or_default();
        (start..start + part.len(), style)
    };
    let runs = vec![
        at("FAILED", style(1, false)),
        at("ok", style(2, false)),
        at("error", style(1, true)),
    ];
    let mut stations = printed(
        "fog: 180 m\ntides: 4.2 m, rising\nbuoys: 12 of 12\nlamp: on\n",
        Vec::new(),
    );
    stations.truncated = true;
    let found = Detail {
        args: vec![("query".to_owned(), "tides of the harbour".to_owned())],
        ..printed("{\n  \"found\": 3\n}", Vec::new())
    };
    give(
        app,
        &[
            ("failed", printed(text, runs)),
            ("long", stations),
            ("call", found),
        ],
    );
    open(app, &["group:failed", "failed", "long", "call"]);
}

/// Messages that carried pictures and a file: one picture keeps its shape, several share one.
fn sent_pictures(app: &mut App, dark: bool) {
    let picture = |id: &str, name: &str| {
        serde_json::json!({"type": "image", "id": id, "name": name, "mimeType": "image/png",
            "sizeBytes": 20_000})
    };
    let sent = |id: &str, run: &str, words: &str, attachments: Vec<serde_json::Value>| {
        let kind = Kind::User {
            steer: None,
            text: words.into(),
            attachments,
            context: serde_json::Value::Null,
            retried: false,
            author: Default::default(),
            fresh: false,
            script: None,
            switch: None,
        };
        item(id, run, Status::Done, kind)
    };
    let log = serde_json::json!({"type": "file", "id": "log", "name": "tide-log.csv",
        "mimeType": "text/csv", "sizeBytes": 48_200});
    let items = vec![
        sent(
            "ask",
            "r1",
            "The lamp's shadow falls on the chart. Can you see why?",
            vec![picture("chart", "chart.png")],
        ),
        answer(
            "first-words",
            "r1",
            "The lamp is drawn after the chart, so it covers it.",
        ),
        sent(
            "more",
            "r2",
            "",
            vec![
                picture("north", "north.png"),
                picture("south", "south.png"),
                picture("quay", "quay.png"),
            ],
        ),
        answer("second-words", "r2", "All three show the same shadow."),
        sent("file", "r3", "And this is last year's log.", vec![log]),
        answer("third-words", "r3", "I'll read it."),
    ];
    let runs = [
        ("r1", RunStatus::Completed),
        ("r2", RunStatus::Completed),
        ("r3", RunStatus::Completed),
    ];
    show(app, dark, thread_of(items, &runs));
    if let Some(main) = app.main_mut() {
        for (id, width, height, hue) in [
            ("chart", 720, 440, 200),
            ("north", 320, 320, 20),
            ("south", 320, 240, 120),
            ("quay", 240, 320, 270),
        ] {
            if let Some(file) = invented(width, height, hue) {
                main.keep_picture_file(id, file);
            }
        }
    }
}

/// A picture nobody took: stripes of one hue.
pub(crate) fn invented(width: u32, height: u32, hue: u16) -> Option<Vec<u8>> {
    let (red, green, blue) = match hue {
        0..90 => (200, 140, 90),
        90..180 => (90, 160, 120),
        180..240 => (90, 130, 180),
        _ => (140, 110, 170),
    };
    let rgba: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x + y) / 40 % 2 == 0))
        .flat_map(|light| {
            let add = if light { 40 } else { 0 };
            [red + add, green + add, blue + add, 255]
        })
        .collect();
    rune::image::encode_png_rgba8(width, height, &rgba).ok()
}

/// A link of an answer opened in the panel, at the line it names.
fn file_open(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r1", "Where does the signal decide to start?"),
        answer(
            "said",
            "r1",
            "In [signal.rs](src/signal.rs:3), at the first low reading.",
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else { return };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        Arc::make_mut(row).cwd = "/home/keeper/lighthouse".into();
    }
    main.open_link("src/signal.rs:3");
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == "projects.readFile" => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        let code = "const LIMIT: u32 = 1000;\n\nfn next(self, metres: u32) -> Signal {\n    \
                    if metres < LIMIT {\n        return Signal::Sounding;\n    }\n    \
                    Signal::Silent\n}\n";
        let answer = Ok(serde_json::json!({"contents": code, "truncated": false}));
        main.heard(Event::Answered { number, answer });
    }
}

/// The same file with a comment under its first line, and one being written under its fifth.
fn file_comments(app: &mut App, dark: bool) {
    file_open(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.start_file_comment("src/signal.rs", 1, 1);
    let place = main.writing_key().unwrap_or_default();
    if let Some(field) = main.line_comment_field(&place) {
        field.insert("Why 1000 metres? Make it a setting.");
    }
    main.add_line_comment(false);
    main.start_file_comment("src/signal.rs", 4, 5);
}

/// A run that could not go on, with what says so over the message field.
fn run_failed(app: &mut App, dark: bool) {
    failed_run(
        app,
        dark,
        "Import last year's tide log.",
        "I'll read the log first.",
        "Provider error",
        "API Error: 529 Overloaded. The service is busy; try again in a moment.",
    );
}

/// A failed run as the redesigned web app's picture of one has it.
fn run_failed_stream(app: &mut App, dark: bool) {
    failed_run(
        app,
        dark,
        "Add storm alerts.",
        "I'll add the alerts to the forecast page first.",
        "Provider error",
        "stream disconnected before completion: Connection reset by peer",
    );
}

/// A failed run with a long title and long words, at the end of a long conversation.
fn run_failed_long(app: &mut App, dark: bool) {
    let error = "The provider closed the connection while the answer was being written, three \
                 times in a row. Nothing of the last answer was kept, and the files that were \
                 being changed are as they were before the turn. Request \
                 req_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.";
    failed_run(
        app,
        dark,
        "Import last year's tide log and every log before it that the harbour office has.",
        &"I'll read the logs one after the other, oldest first.\n\n".repeat(30),
        "Provider error after several attempts to reach the model of the harbour office",
        error,
    );
}

fn failed_run(app: &mut App, dark: bool, ask: &str, said: &str, label: &str, error: &str) {
    let items = vec![
        user("ask", "r1", ask),
        answer("first-words", "r1", said),
        item(
            "error",
            "r1",
            Status::Failed,
            Kind::Error(Failure {
                label: label.into(),
                detail: error.into(),
                failed: true,
                ..Failure::default()
            }),
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Failed)]));
    said_by_the_list(app, error);
}

/// The list's line of the thread says `error`.
fn said_by_the_list(app: &mut App, error: &str) {
    if let Some(main) = app.main_mut() {
        let shell = Arc::make_mut(&mut main.view.shell);
        if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
            Arc::make_mut(row).error = Some(error.into());
        }
    }
}

/// A run that did not begin: the thread's folder is gone, and the server has looked for it.
fn folder_missing(app: &mut App, dark: bool) {
    let error = "This thread's workspace folder no longer exists or is not a directory: \
                 /home/keeper/code/lighthouse";
    failed_run(
        app,
        dark,
        "Trim the lamp's log.",
        "I'll start with the oldest lines.",
        "Provider error",
        error,
    );
    let Some(main) = app.main_mut() else { return };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        let row = Arc::make_mut(row);
        row.cwd = "/home/keeper/code/lighthouse".to_owned();
        row.menu.movable = true;
        row.menu.refolds = true;
    }
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["threadWorkspaceMoves"] = serde_json::json!(true);
    main.set_config(&config);
    let view = main.view.clone();
    main.show_at_once(view);
    let gone = serde_json::json!({"entries": [null]});
    answer_call(main, "filesystem.getMetadata", gone);
}

/// A failed run whose turn's work is folded into one line.
fn run_failed_folded(app: &mut App, dark: bool) {
    run_failed(app, dark);
    if let Some(main) = app.main_mut() {
        main.keep_preference("turnWorkFoldEnabled", serde_json::json!(true));
    }
}

/// The list says other words than the row of the failed run: they stand over the field.
fn run_failed_elsewhere(app: &mut App, dark: bool) {
    run_failed(app, dark);
    said_by_the_list(
        app,
        "The sandbox of this thread could not be started again.",
    );
}

pub(crate) fn waiting(reply: Reply) -> Waiting {
    Waiting {
        pending: true,
        reply,
        since: Some(NOW - 41_000),
        decision: None,
    }
}

pub(crate) fn asks_to(request: &str, what: &str, prompt: &str, waiting: Waiting) -> Kind {
    Kind::Approval(Approval {
        request: request.into(),
        what: what.into(),
        prompt: prompt.into(),
        reason: String::new(),
        app: String::new(),
        options: None,
        still_asks: None,
        files: Vec::new(),
        waiting,
    })
}

/// A command that waits to be let through, after two that were answered.
pub(crate) fn approval(app: &mut App, dark: bool) {
    let answered = |request: &str, prompt: &str, decision| {
        let waiting = Waiting {
            decision: Some(decision),
            ..Waiting::default()
        };
        item(
            request,
            "r1",
            Status::Done,
            asks_to(request, "command", prompt, waiting),
        )
    };
    let items = vec![
        user(
            "ask",
            "r1",
            "Delete the old tide tables, the ones before 2020.",
        ),
        answer(
            "first-words",
            "r1",
            "I'll list them first, then delete them.",
        ),
        answered("listed", "ls data/tides-*", Decision::Accept),
        answered("copied", "cp -r data /tmp/backup", Decision::Decline),
        item(
            "delete",
            "r1",
            Status::Running,
            asks_to(
                "delete",
                "command",
                "rm -r data/tides-2019",
                waiting(Reply::LiveFeedback),
            ),
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
}

/// A long script that waits, with characters in it that a screen would not draw.
fn approval_of_a_long_command(app: &mut App) {
    let lines = "echo \"a line of the script\" >> run.log\n".repeat(3_000);
    let command = format!(
        "cat > run.sh <<'EOF'\n# tides \u{202e}only\u{2066}\u{200b}\n{lines}EOF\nrm -rf data/tides-2019"
    );
    let mut kind = asks_to("delete", "command", &command, waiting(Reply::LiveFeedback));
    if let Kind::Approval(approval) = &mut kind {
        approval.reason = "Removes the tables of 2019.".into();
    }
    let items = vec![
        user("ask", "r1", "Write the script and run it."),
        item("delete", "r1", Status::Running, kind),
    ];
    show(app, false, thread_of(items, &[("r1", RunStatus::Running)]));
}

/// A change to two files that waits, with its diff shown.
pub(crate) fn approval_of_a_change(app: &mut App) {
    let files = vec![
        File {
            item: "change".into(),
            path: "src/signal.rs".into(),
            operation: "update".into(),
            added: Some(9),
            removed: Some(4),
        },
        File {
            item: "added".into(),
            path: "tests/flicker.rs".into(),
            operation: "add".into(),
            added: Some(21),
            removed: Some(0),
        },
    ];
    let mut kind = asks_to(
        "edit",
        "file-change",
        "Edit src/signal.rs and add a test",
        waiting(Reply::Live),
    );
    if let Kind::Approval(approval) = &mut kind {
        approval.files = files;
        approval.reason = "Writes outside the folder that is allowed.".into();
    }
    let items = vec![
        user("ask", "r1", "Make the signal start at once."),
        item("asks", "r1", Status::Running, kind),
    ];
    show(app, false, thread_of(items, &[("r1", RunStatus::Running)]));
    let diff = "@@ -1,4 +1,4 @@\n fn next(self, metres: u32) -> Signal {\n-    if self.low_readings >= 2 {\n+    if metres < LIMIT {\n         Signal::Sounding\n";
    give(app, &[("change", printed(diff, Vec::new()))]);
    if let Some(main) = app.main_mut() {
        main.review("edit");
    }
}

/// A question whose answer has a picture and a file that is on its way.
fn question_with_files(app: &mut App, dark: bool) {
    question(app, dark);
    if let Some(files) = app.main().and_then(Main::answer_files) {
        attach_both(app, &files);
    }
}

/// A choice is picked, and the picture beside it goes along.
fn question_with_a_choice(app: &mut App, dark: bool) {
    question(app, dark);
    if let Some(files) = app.main().and_then(Main::answer_files) {
        attach_picture_to(app, &files);
    }
    if let Some(main) = app.main_mut() {
        main.pick("500 m", NOW);
        // It does not go on by itself here.
        main.write_own();
    }
}

/// The same as [`question_with_files`] in a side chat.
fn question_with_files_aside(app: &mut App, dark: bool) {
    let side = with_aside(app, dark, question_thread());
    if let Some(files) = app.main().map(|main| main.side_files(side)) {
        attach_both(app, &files);
    }
}

/// A thread with a side chat in its panel that holds `side`. The side chat's id.
pub(crate) fn with_aside(app: &mut App, dark: bool, mut side: ThreadView) -> &'static str {
    const ASIDE: &str = "aside";
    tools(app, dark);
    let Some(main) = app.main_mut() else {
        return ASIDE;
    };
    let mut view = main.view.clone();
    let shell = Arc::make_mut(&mut view.shell);
    let Some(mut row) = main
        .thread_id()
        .and_then(|id| shell.thread(id))
        .map(|row| (**row).clone())
    else {
        return ASIDE;
    };
    row.kin.parent = Some(std::mem::replace(&mut row.id, ASIDE.to_owned()));
    row.kin.side_chat = true;
    "When the signal starts".clone_into(&mut row.title);
    shell.threads.push(Arc::new(row));
    main.show_at_once(view);
    main.open_side_chat(ASIDE);
    side.id = ASIDE.into();
    main.hold_side_view(ASIDE, side);
    ASIDE
}

pub(crate) fn attach_both(app: &mut App, files: &str) {
    attach_picture_to(app, files);
    if let Some(main) = app.main_mut() {
        main.attach_file_to(files, "signal-log.csv", vec![b'x'; 18_432]);
    }
}

pub(crate) fn question(app: &mut App, dark: bool) {
    show(app, dark, question_thread());
}

fn question_thread() -> ThreadView {
    let choice = |label: &str, description: &str| wire::Choice {
        label: label.into(),
        description: description.into(),
        value: None,
    };
    let questions = vec![
        wire::Question {
            id: "limit".into(),
            header: "Limit".into(),
            question: "Below which visibility should the signal **start**?".into(),
            options: vec![
                choice("200 m", "What the manual asks for"),
                choice("500 m", "Starts earlier, and more often in autumn"),
            ],
            ..wire::Question::default()
        },
        wire::Question {
            id: "stations".into(),
            header: "Stations".into(),
            question: "Which stations?".into(),
            options: vec![choice("Fog", ""), choice("Tides", "")],
            multi_select: Some(true),
            ..wire::Question::default()
        },
    ];
    let asked = Kind::Question(Asked {
        request: "which".into(),
        questions,
        message: false,
        given: Vec::new(),
        files: Vec::new(),
        waiting: waiting(Reply::Live),
    });
    let before = Kind::Question(Asked {
        request: "before".into(),
        questions: Vec::new(),
        message: false,
        given: vec![("Keep the old reading?".to_owned(), "No".to_owned())],
        files: Vec::new(),
        waiting: Waiting::default(),
    });
    let items = vec![
        user(
            "ask",
            "r1",
            "The fog signal starts too late. Can you fix it?",
        ),
        item("before", "r1", Status::Done, before),
        item("limit", "r1", Status::Running, asked),
    ];
    thread_of(items, &[("r1", RunStatus::Running)])
}

/// `turns` turns, each a question, some work and one of three answers.
pub(crate) fn long(app: &mut App, turns: usize) {
    let answers = [
        FIXED,
        "Yes. The lamp turns once in ten seconds, and the lens has two panels, so a ship sees a flash every five.",
        "I found three places that read the tide table:\n\n1. `chart.rs` for the depth\n2. `log.rs` for the entry of the day\n3. `quay.rs` for the water at the steps\n\nOnly the last one rounds up.",
    ];
    let ids: Vec<String> = (0..turns).map(|turn| format!("r{turn}")).collect();
    let mut items = Vec::new();
    for (turn, run) in ids.iter().enumerate() {
        let question = format!("Question {} about the lighthouse", turn + 1);
        items.push(user(&format!("ask-{turn}"), run, &question));
        let work = tool(ToolKind::Command, "Ran command", "cargo test");
        items.push(item(
            &format!("work-{turn}"),
            run,
            Status::Done,
            Kind::Tool(work),
        ));
        items.push(answer(
            &format!("answer-{turn}"),
            run,
            answers[turn % answers.len()],
        ));
    }
    let runs: Vec<(&str, RunStatus)> = { ids.iter() }
        .map(|id| (id.as_str(), RunStatus::Completed))
        .collect();
    show(app, false, thread_of(items, &runs));
}

/// The field while a turn runs: a message of several lines with a picture, and one that waits.
fn field(app: &mut App, dark: bool) {
    let items = vec![
        user(
            "ask",
            "r1",
            "The fog signal starts a minute late. Find why.",
        ),
        answer(
            "first",
            "r1",
            "I'll look at how the signal decides when to start.",
        ),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Running)]);
    thread.queued = vec![Queued {
        run: "r2".into(),
        message: String::new(),
        text: "Then update the notes for the keeper.".into(),
        attachments: Vec::new(),
        editable: true,
        held: false,
        joins: None,
    }]
    .into();
    show(app, dark, thread);
    if let Some(main) = app.main_mut() {
        main.draft
            .replace_text("Keep the two clear readings before it stops.\nThis is the screen:");
        if let Some(picture) = Picture::new("lamp-room.png", b"\x89PNG\r\n\x1a\n".to_vec()) {
            main.attach(picture);
        }
    }
}

/// The list of models with a second provider to take one of.
fn two_accounts(app: &mut App) {
    tools(app, false);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut config = providers();
    let mut other = config["providers"][0].clone();
    other["instanceId"] = "codex".into();
    other["driver"] = "codex".into();
    other["displayName"] = "Codex".into();
    for (at, name) in ["GPT-6", "GPT-6 Mini"].into_iter().enumerate() {
        other["models"][at]["name"] = name.into();
    }
    if let Some(all) = config["providers"].as_array_mut() {
        all.push(other);
    }
    main.view.catalog = Arc::new(Catalog::read(&config));
    main.open_menu(Menu::Model);
}

fn catalog() -> Catalog {
    Catalog::read(&providers())
}

fn providers() -> serde_json::Value {
    let model = |slug: &str, name: &str| {
        serde_json::json!({"slug": slug, "name": name, "capabilities": {"optionDescriptors": [
            {"id": "effort", "label": "Effort", "type": "select", "options": [
                {"id": "low", "label": "Low"},
                {"id": "medium", "label": "Medium", "isDefault": true},
                {"id": "high", "label": "High"}]}]}})
    };
    let models = [
        model("claude-opus-5-5", "Claude Opus 5.5"),
        model("claude-sonnet-5-5", "Claude Sonnet 5.5"),
    ];
    let skill = |name: &str, scope: &str, description: &str| {
        serde_json::json!({"name": name, "scope": scope, "shortDescription": description,
            "path": format!("/work/skills/{name}/SKILL.md"), "enabled": true})
    };
    serde_json::json!({"providers": [
        {"instanceId": "claudeAgent", "driver": "claudeAgent", "displayName": "Claude",
         "enabled": true, "models": models,
         "slashCommands": [
            {"name": "compact", "description": "Summarise the conversation so far"},
            {"name": "review", "description": "Look over the changes",
             "input": {"hint": "[pull request]"}}],
         "skills": [
            skill("release-notes", "project", "Write what changed since the last version"),
            skill("tide-tables", "user", "Read the harbour's tide tables")]}
    ]})
}

fn branches() -> Vec<Ref> {
    let branch = |name: &str, current, worktree: Option<&str>| Ref {
        name: name.into(),
        current,
        worktree: worktree.map(str::to_owned),
        ..Ref::default()
    };
    vec![
        branch("feat/fog-signal", true, None),
        branch("main", false, None),
        branch("feat/tide-tables", false, Some("/work/tide-tables")),
    ]
}
