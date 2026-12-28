//! "Restore device defaults" (`useSettingsRestore` in `SettingsPanels.tsx`): what is not as it
//! starts, by the names and in the order of the web app, and what puts each back. Only what this
//! app has is listed.

use serde_json::{Value, json};

use crate::appearance::{self, Face, Style, Width};
use crate::details_card::items;
use crate::layout_prefs;
use crate::navigation_entries;
use crate::preferences::{self, Device};
use crate::row_layout::{self, Layout};
use crate::shell::groups;
use crate::upkeep::background;
use crate::window_frame::Confirm;
use crate::{alerts, browser_settings, proactive, settings, snooze_options, themes};

/// Choices of this device that are put back with whatever is listed, and are not named there.
pub const UNNAMED: [&str; 10] = [
    browser_settings::VIEWPORT,
    browser_settings::ZOOM,
    browser_settings::APPEARANCE,
    browser_settings::FRAME_RATE,
    browser_settings::KEY_PRESSES,
    browser_settings::MOUSE_PRESSES,
    browser_settings::ENGINE,
    browser_settings::CUSTOM_URL,
    browser_settings::AUTO_SHOW,
    browser_settings::ON_THIS_COMPUTER,
];

/// What puts one line of the list back.
#[derive(Clone, Debug, PartialEq)]
pub enum Put {
    /// Choices of this device that are forgotten, by their keys.
    Forget(Vec<&'static str>),
    /// A setting of the server, and what it starts as.
    Server(&'static str, Value),
    FollowSystem,
    WordWrap,
    Alerts,
    QuitShortcut,
    SidebarRows,
}

/// What holds now.
pub struct Now<'a> {
    pub device: &'a Device,
    /// The settings of every server that is put back.
    pub servers: &'a [Value],
    pub follows_system: bool,
    pub word_wrap: bool,
    pub alerts: alerts::Preferences,
    pub confirm_quit: Confirm,
}

struct List<'a> {
    now: &'a Now<'a>,
    lines: Vec<(&'static str, Put)>,
}

impl List<'_> {
    fn add(&mut self, changed: bool, label: &'static str, put: Put) {
        if changed {
            self.lines.push((label, put));
        }
    }

    /// A choice of this device that the table of settings knows.
    fn device(&mut self, label: &'static str, key: &'static str) {
        let changed = preferences::setting(key)
            .is_some_and(|one| self.now.device.value(key) != one.default.json());
        self.add(changed, label, Put::Forget(vec![key]));
    }

    /// A setting of the server that starts as `default`.
    fn server(&mut self, label: &'static str, key: &'static str, default: Value) {
        let changed = |server| preferences::read(server, key).is_some_and(|held| *held != default);
        let changed = self.now.servers.iter().any(changed);
        self.add(changed, label, Put::Server(key, default));
    }

    /// The same, of the table of settings.
    fn table(&mut self, label: &'static str, key: &'static str) {
        if let Some(one) = preferences::setting(key) {
            self.server(label, key, one.default.json());
        }
    }

    fn font(&mut self, label: &'static str, face: Face) {
        let device = self.now.device;
        let changed = !appearance::family(device, face).is_empty()
            || appearance::size(device, face) != face.sizes().2;
        let keys = vec![face.family_key(), face.size_key()];
        self.add(changed, label, Put::Forget(keys));
    }
}

/// The lines of "This will reset: …"; none where everything is as it starts.
#[must_use]
pub fn changed(now: &Now) -> Vec<(&'static str, Put)> {
    let mut list = List {
        now,
        lines: Vec::new(),
    };
    let device = now.device;
    list.add(
        navigation_entries::hides_any(&device.value(navigation_entries::HIDDEN)),
        "Navigation entries",
        Put::Forget(vec![navigation_entries::HIDDEN]),
    );
    // Both looks of one theme are the web app's "Theme", two of them its mix.
    let halves = vec![themes::LIGHT, themes::DARK];
    let (light, dark) = (device.value(themes::LIGHT), device.value(themes::DARK));
    list.add(
        light == dark && !light.is_null(),
        "Theme",
        Put::Forget(halves.clone()),
    );
    list.add(!now.follows_system, "Follow system", Put::FollowSystem);
    list.add(light != dark, "Theme mix", Put::Forget(halves));
    list.add(
        appearance::black_chrome(device),
        "Black chrome",
        Put::Forget(vec![appearance::BLACK_CHROME]),
    );
    list.add(
        appearance::contrast(device) != appearance::CONTRAST_RANGE.2,
        "Contrast",
        Put::Forget(vec![appearance::CONTRAST]),
    );
    list.device("Diff colors", "diffColorScheme");
    list.add(
        appearance::chat_width(device) != Width::default(),
        "Chat width",
        Put::Forget(vec![appearance::CHAT_WIDTH]),
    );
    list.add(
        appearance::html_preview_width(device).is_some(),
        "HTML preview width",
        Put::Forget(vec![appearance::HTML_PREVIEW_WIDTH]),
    );
    list.device("Effort display", "effortDisplay");
    list.device("Render math", "mathRenderingEnabled");
    list.add(
        appearance::style(device) != Style::default(),
        "Style",
        Put::Forget(vec![appearance::SURFACE_STYLE]),
    );
    list.device("Panel animations", appearance::PANEL_ANIMATION);
    list.device("Show usage consumed", "usageLimitsShowUsed");
    list.device("Time format", "timestampFormat");
    let start = alerts::Preferences::default();
    list.add(
        now.alerts.mode != start.mode,
        "Thread notifications",
        Put::Alerts,
    );
    list.add(
        now.alerts.only_when_needed != start.only_when_needed,
        "Only when a thread needs you",
        Put::Alerts,
    );
    list.add(
        now.alerts.join_requests != start.join_requests,
        "Talia Connect join requests",
        Put::Alerts,
    );
    list.add(
        now.alerts.in_app != start.in_app,
        "In-app notifications",
        Put::Alerts,
    );
    list.device("Project Grouping", groups::MODE);
    list.device("Project order", "sidebarProjectSortOrder");
    list.device("Working section", "sidebarWorkingShelfEnabled");
    list.device("Thread list", crate::short_list::CHOICE);
    list.table("Auto-settle inactive threads", "sidebarAutoSettleAfterDays");
    list.table(
        "Keep threads with a PR",
        "sidebarAutoSettleKeepPullRequests",
    );
    list.table("Auto-settle merged threads", "sidebarAutoSettleOnMerge");
    list.table("Resume after usage limits", "autoResumeLimitedThreads");
    list.table("Snooze until limits reset", "snoozeLimitedThreads");
    let offered = snooze_options::defaults();
    let servers = now.servers;
    list.add(
        { servers.iter() }.any(|one| !snooze_options::same(&snooze_options::read(one), &offered)),
        "Snooze options",
        Put::Server(snooze_options::KEY, snooze_options::written(&offered)),
    );
    list.add(
        device.on(preferences::HIDE_WINDOW_CONTROLS),
        "Hide window controls",
        Put::Forget(vec![preferences::HIDE_WINDOW_CONTROLS]),
    );
    list.add(!now.word_wrap, "Word wrap", Put::WordWrap);
    list.device("Composer context", preferences::COMPOSER_CONTEXT);
    list.add(
        device.on(layout_prefs::SHARED_WIDTH),
        "Shared panel width",
        Put::Forget(vec![layout_prefs::SHARED_WIDTH]),
    );
    list.font("Interface font", Face::Interface);
    list.font("Prompt font", Face::Prompt);
    list.font("Code font", Face::Code);
    list.font("Terminal font", Face::Terminal);
    list.add(
        !appearance::font_smoothing(device),
        "Font smoothing",
        Put::Forget(vec![appearance::FONT_SMOOTHING]),
    );
    list.add(
        !Layout::resolve(&device.value(row_layout::KEPT)).is_default(),
        "Sidebar thread rows",
        Put::SidebarRows,
    );
    let (shown, order) = (device.value(items::SHOWN), device.value(items::ORDER));
    list.add(
        !items::is_default(&shown) || items::order(&order) != items::order(&Value::Null),
        "Thread details",
        Put::Forget(vec![items::SHOWN, items::ORDER]),
    );
    list.device("Open thread details by default", preferences::DETAILS_OPEN);
    list.device("Default diff file state", "diffFilesCollapsed");
    list.device("Diff whitespace changes", "diffIgnoreWhitespace");
    list.device("Diff layout", "diffLayout");
    list.device(
        "Open subagents, pull requests, and changes panels proactively",
        proactive::KEY,
    );
    list.device("Show skills in slash menu", "showSkillsInSlashMenu");
    list.device("Send shortcut", "sendShortcut");
    list.device("Resize image attachments", "resizeImageAttachments");
    list.device("Follow-up behavior", "followUpBehavior");
    list.device("Open subagents and side chats in", "sideThreadOpenTarget");
    list.device("Tool calls in chat", "toolCallVisibility");
    list.device("One line per finished turn", "oneFoldPerTurn");
    list.device(
        "Open threads at your last message",
        "openThreadsAtLastUserMessage",
    );
    list.device("Screen reader announcements", "screenReaderAnnouncements");
    list.device("Screen reader window title", "screenReaderWindowTitle");
    list.table("Response streaming", "responseStreamingMode");
    list.server(
        "Provider update checks",
        "enableProviderUpdateChecks",
        json!(true),
    );
    list.server(
        "Continue threads after restarts",
        "continueThreadsAfterServerUpdate",
        json!(true),
    );
    let balanced = background::choose(background::Profile::Balanced);
    list.add(
        servers.iter().any(background::changed),
        "Background activity",
        Put::Server(
            "backgroundActivity",
            balanced["patch"]["backgroundActivity"].clone(),
        ),
    );
    list.server(
        "Keep awake while agents work",
        "keepAwakeWhileAgentsWork",
        json!(true),
    );
    list.add(
        servers.iter().any(|one| {
            preferences::read(one, "defaultThreadEnvMode").is_some_and(|mode| !mode.is_null())
        }),
        "New thread mode",
        Put::Server("defaultThreadEnvMode", Value::Null),
    );
    list.server(
        "New worktrees start from remote",
        "newWorktreesStartFromOrigin",
        json!(true),
    );
    list.table("Add project base directory", "addProjectBaseDirectory");
    list.table("Clone into host folders", "ghqCloneLayout");
    list.device("Unpin confirmation", "confirmThreadUnpin");
    list.device("Archive confirmation", "confirmThreadArchive");
    list.device("Terminal close confirmation", "confirmTerminalClose");
    list.device("Delete confirmation", "confirmThreadDelete");
    list.add(
        now.confirm_quit != Confirm::default(),
        "Quit shortcut",
        Put::QuitShortcut,
    );
    list.server(
        "Text generation model",
        "textGenerationModelSelection",
        settings::text_generation_default(),
    );
    list.server(
        "Thread title instructions",
        "threadTitleInstructions",
        json!(""),
    );
    list.device("Open links in", "browserLinkTarget");
    list.device("Open pull requests in talia", "pullRequestLinksOpenInApp");
    list.table("Agent browser access", "enableAgentBrowserAccess");
    list.lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now<'a>(device: &'a Device, server: &'a Value) -> Now<'a> {
        Now {
            device,
            servers: std::slice::from_ref(server),
            follows_system: true,
            word_wrap: true,
            alerts: alerts::Preferences::default(),
            confirm_quit: Confirm::default(),
        }
    }

    fn names(now: &Now) -> Vec<&'static str> {
        changed(now).into_iter().map(|(label, _)| label).collect()
    }

    #[test]
    fn nothing_is_listed_where_all_is_as_it_starts() {
        let device = Device::default();
        for server in [
            Value::Null,
            json!({"enableProviderUpdateChecks": true, "responseStreamingMode": "paragraph",
                "textGenerationModelSelection": settings::text_generation_default(),
                "sidebarAutoSettleAfterDays": 7, "backgroundActivity": {"schemaVersion": 1,
                    "profile": "balanced", "overrides": {}}}),
        ] {
            assert_eq!(
                names(&now(&device, &server)),
                Vec::<&str>::new(),
                "{server}"
            );
        }
    }

    #[test]
    fn what_was_changed_is_listed_in_the_web_apps_order() {
        let mut device = Device::default();
        device.set("diffLayout", json!("split"));
        device.set(navigation_entries::HIDDEN, json!(["usage"]));
        device.set(appearance::CONTRAST, json!(120));
        device.set(themes::DARK, json!("t3:ember"));
        device.set(appearance::BLACK_CHROME, json!(true));
        device.set(Face::Code.size_key(), json!(15));
        device.set(appearance::FONT_SMOOTHING, json!(false));
        let server =
            json!({"enableProviderUpdateChecks": false, "defaultThreadEnvMode": "worktree"});
        let mut held = now(&device, &server);
        held.follows_system = false;
        held.alerts.in_app = true;
        held.alerts.join_requests = false;
        assert_eq!(
            names(&held),
            [
                "Navigation entries",
                "Follow system",
                "Theme mix",
                "Black chrome",
                "Contrast",
                "Talia Connect join requests",
                "In-app notifications",
                "Code font",
                "Font smoothing",
                "Diff layout",
                "Provider update checks",
                "New thread mode",
            ]
        );
    }
}
