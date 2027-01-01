//! The general, chat, thread and diff settings, for whom they hold, and finding one: what there is,
//! what a change sends, and what this app keeps for itself.
//!
//! # For every builder of a settings page: being found
//!
//! The search of the settings page knows every setting of the web app (`preferences/items.json`,
//! recorded from its `settingsSearch.ts`: id, title, page, words). It finds those whose id stands
//! in [`BUILT`]. So, for each row you build:
//!
//! 1. one line in [`BUILT`], under the comment of your page: the web app's id of the setting
//!    (`setting("diff-layout")` in its panels);
//! 2. the row you draw goes through `preferences_view::marked(look, main, "diff-layout", row)`,
//!    which gives it the key a search result jumps to and marks it.
//!
//! A row that is a switch, a select, a number or a text over one key of the settings needs no code
//! of its own: it is one entry in [`TABLE`] (and its line in [`BUILT`]).
//!
//! # For whom a setting holds
//!
//! A page in `app::preferences::SCOPED_PAGES` has the picker in its head: all projects, or one. A project
//! can have its own value of the keys in [`SCOPED`]; its page shows what it takes over and leads
//! back to it. The table does this by itself. A row of your own reads [`effective`], and writes with
//! `Main::change_scoped` and `Main::inherit`. Which servers that is for is `app/everywhere.rs`.

use std::io;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::browser_settings;
use crate::navigation_entries;
use crate::settings;
use crate::shell::groups;
use crate::short_list;
use crate::store::Store;

/// The ids of the settings this app can find. Each page has its own block.
pub const BUILT: &[&str] = &[
    // Layout
    "layout-template",
    "layout-terminal-placement",
    "layout-side-pane-placement",
    "layout-side-pane-opens-on",
    "layout-new-tab-position",
    // SnapShots
    "snap-shot-enabled",
    "snap-shot-shortcut",
    "snap-shot-accessibility",
    "snap-shot-sound",
    "snap-shot-flash",
    "snap-shot-animations",
    // Appearance
    "color-scheme",
    "theme",
    "setting-appearance-contrast",
    #[cfg(target_os = "macos")]
    "hide-window-controls",
    "shared-panel-width",
    "chat-width",
    "html-preview-width",
    "thread-details-items",
    DETAILS_OPEN_ID,
    "composer-context",
    "interface-font",
    "prompt-font",
    "code-font",
    "terminal-font",
    "separate-fonts",
    #[cfg(target_os = "macos")]
    "font-smoothing",
    "effort-display",
    "math-rendering",
    "surface-style",
    "panel-animations",
    "word-wrap",
    // General
    "thread-notifications",
    "notifications-only-when-needed",
    navigation_entries::ID,
    "project-grouping",
    "project-order",
    "working-shelf",
    THREAD_LIST,
    "unpin-confirmation",
    "delete-confirmation",
    "terminal-close-confirmation",
    "quit-confirmation",
    "in-app-notifications",
    JOIN_REQUESTS,
    "archive-confirmation",
    "usage-limits-show-used",
    "time-format",
    // Chat
    "send-shortcut",
    "skills-in-slash-menu",
    "follow-up-behavior",
    "side-thread-open-target",
    "resize-image-attachments",
    "open-threads-at-last-user-message",
    "tool-call-visibility",
    ONE_FOLD_PER_TURN,
    "screen-reader-announcements",
    "screen-reader-window-title",
    // Threads
    "add-project-starts-in",
    "ghq-clone-layout",
    "snooze-options",
    "prompt-suggestions",
    "new-threads",
    "default-model",
    "fallback-model",
    "default-permissions",
    "start-from-origin",
    "auto-resume-limited-threads",
    "snooze-limited-threads",
    "auto-settle-merged-threads",
    "auto-settle-inactive-threads",
    "days-before-auto-settle",
    "keep-threads-with-pull-requests",
    "text-generation-model",
    "thread-title-instructions",
    "response-streaming",
    // Diffs
    "diff-layout",
    "hide-whitespace-changes",
    "default-diff-file-state",
    "diff-color-scheme",
    "pull-request-links-open-in-app",
    "proactive-panels",
    // Browser
    "browser-profiles",
    "browser-default-profile",
    "browser-default-viewport",
    "browser-default-zoom",
    "browser-default-appearance",
    "browser-recording-frame-rate",
    "browser-recording-key-presses",
    "browser-recording-mouse-presses",
    "browser-link-target",
    "browser-auto-show-floating-preview",
    "browser-on-this-computer",
    "browser-search-engine",
    // Worktrees and Maintenance
    "storage-worktrees-location",
    "worktree-branch-naming",
    "storage-worktrees",
    "storage-worktree-keep-when",
    "storage-delete-now",
    // Source control
    "source-control-writing-style",
    "follow-change-request-templates",
    "source-control-writer-model",
    "review-guides",
    "review-guide-model",
    "review-guide-instructions",
    "remove-agent-credits-on-merge",
    "pull-request-merge-method",
    "worktree-submodules",
    "provider-update-checks",
    "continue-threads-after-server-update",
    "background-activity",
    "keep-awake-while-agents-work",
    "diagnostics",
    // Secrets
    "secret-providers",
    "secret-providers-add",
    "storage-artifacts",
    // Switches of the server, on pages of their own.
    "agent-browser-access",
    "boring-sidebar",
    "boring-sidebar-multiline",
    "thread-groups",
    "thread-group-tint",
    "broadcast-mode",
    "workflows-beta",
    "workflow-skipped-runs",
    "background-compaction-beta",
    "mcp-gateway-beta",
    "worktree-fast-checkout",
    "guest-links",
    "turn-work-fold",
    // Pages others built, found by their name: the page opens, no row is marked.
    "keybindings",
    "providers",
    "text-generators",
    "provider-auto-update",
    "provider-health-check-interval",
    "compact-idle-threads",
    "mcp-servers",
    "scheduled-tasks",
    "source-control",
    "issue-trackers",
    "app-version",
    "welcome-page",
    COMMAND_ROW,
    "archive",
    // Appearance
    "sidebar-row-layout",
    // Voice
    "voice-transcription-destination",
    LIVE_WORDS,
    "voice-raw-audio",
    "speech-models",
    "speech-hardware",
    "speech-streaming",
    "transcription-test",
    "read-aloud",
    "voice-microphone",
    "microphone-test",
    "dictation-shortcut-mode",
    "speech-language",
    "speech-dictionary",
    "speech-project-dictionary",
    "speech-silence-filtering",
    "remove-filler-words",
    "speech-post-processing",
    "speech-post-processing-model",
    "speech-correction-word",
    // Providers and devices
    "usage-providers",
    "device-sources",
    "device-hub",
    "agent-device-access",
    "device-platform-support",
    // Sharing & access
    "local-environment",
    "connections-environment",
    "environment-icon",
    "network-access",
    "tailscale-https",
    "mcp-url",
    "preview-tunnel",
    TALIA_CONNECT,
    CONNECT_ACCOUNT,
    PHONE,
    "hold-webhooks-while-offline",
    AT_HOME,
    "connect-device-approval",
    // Environments
    "remote-environments",
    "linked-environments",
    "load-balancing",
    "pull-request-routing",
    // Projects
    "automatic-pull",
    "project-actions",
    "project-repositories",
    // Source control's hosts
    "source-control-host-github",
    "source-control-host-gitcafe",
    "source-control-host-tanstack-source",
    "source-control-host-bitbucket",
    // Maintenance, diagnostics, about
    "git-fetch-interval",
    "telemetry-export",
    "open-source-licenses",
];

/// The row of the About page that installs the command.
pub const COMMAND_ROW: &str = "talia-command";

/// "One line per finished turn", which the web app does not have.
const ONE_FOLD_PER_TURN: &str = "one-fold-per-turn";

/// A setting as the search knows it.
#[derive(Debug, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    /// The web app's page: `general`, `chat`, …
    pub page: String,
    pub terms: Vec<String>,
    /// Found after all others.
    #[serde(default)]
    pub secondary: bool,
    /// Only the desktop app of a Mac, or of Windows, has it.
    #[serde(default)]
    pub mac: bool,
    #[serde(default)]
    pub windows: bool,
}

#[derive(Debug, Deserialize)]
struct Labels {
    section: String,
    nav: String,
}

#[derive(Debug, Default, Deserialize)]
struct Items {
    pages: std::collections::HashMap<String, Labels>,
    items: Vec<Item>,
}

fn items() -> &'static Items {
    static ITEMS: OnceLock<Items> = OnceLock::new();
    // The file is made from the web app's own code, and a test reads it.
    ITEMS.get_or_init(|| {
        serde_json::from_str(include_str!("preferences/items.json")).unwrap_or_default()
    })
}

/// Which list of threads the sidebar shows, a setting of this app alone.
pub const THREAD_LIST: &str = "thread-list";

/// "Open thread details by default" and "Show words while dictating": settings of refurnish.
const DETAILS_OPEN_ID: &str = "thread-details-start-open";
pub const LIVE_WORDS: &str = "voice-live-preview";
/// Whether a machine is in the person's account.
pub const TALIA_CONNECT: &str = "talia-connect";
/// Whether the devices of the account get to a machine at home without the tunnel.
pub const AT_HOME: &str = "account-devices-at-home";
/// The person's account itself: signing in to it, and its page.
pub const CONNECT_ACCOUNT: &str = "talia-connect-account";
/// Its page, which the web app does not have: there the account opens over the settings.
pub const ACCOUNT_PAGE: &str = "talia-connect";
/// How a phone or any browser gets to the person's machines, and its page.
pub const PHONE: &str = "phone-and-browser";
pub const PHONE_PAGE: &str = "phone";
/// Whether it is told that a machine asks to join the person's account. Upstream's
/// `host-request-notifications`, which has its name in the title.
pub const JOIN_REQUESTS: &str = "talia-connect-join-requests";

/// The settings the web app does not have.
fn own() -> &'static [Item] {
    static OWN: OnceLock<[Item; 12]> = OnceLock::new();
    OWN.get_or_init(|| {
        [
            Item {
                id: ONE_FOLD_PER_TURN.to_owned(),
                title: "One line per finished turn".to_owned(),
                page: "chat".to_owned(),
                terms: vec![
                    "worked for continued for steer collapse group activity work log".to_owned(),
                ],
                secondary: false,
                mac: false,
                windows: false,
            },
            Item {
                id: THREAD_LIST.to_owned(),
                title: "Thread list".to_owned(),
                page: "general".to_owned(),
                terms: vec!["sidebar cards short compact rows sections needs you idle".to_owned()],
                secondary: false,
                mac: false,
                windows: false,
            },
            Item {
                id: DETAILS_OPEN_ID.to_owned(),
                title: "Open thread details by default".to_owned(),
                page: "appearance".to_owned(),
                terms: vec!["hide hidden closed collapsed panel card start".to_owned()],
                secondary: false,
                mac: false,
                windows: false,
            },
            // The web app's "t3 command", by this app's name.
            Item {
                id: COMMAND_ROW.to_owned(),
                title: "talia command".to_owned(),
                page: "about".to_owned(),
                terms: vec!["cli terminal shell path install command line".to_owned()],
                secondary: false,
                mac: false,
                windows: false,
            },
            // The web app has it; the recording of its search is older.
            Item {
                id: "composer-context".to_owned(),
                title: "Composer context".to_owned(),
                page: "appearance".to_owned(),
                terms: vec!["branch worktree checkout machine below under message".to_owned()],
                secondary: false,
                mac: false,
                windows: false,
            },
            Item {
                id: "browser-on-this-computer".to_owned(),
                title: "Open pages on this computer".to_owned(),
                page: "browser".to_owned(),
                terms: vec!["local web engine webkit runtime tab cookies".to_owned()],
                secondary: false,
                mac: false,
                windows: false,
            },
            // Upstream's `t3-connect`.
            Item {
                id: TALIA_CONNECT.to_owned(),
                title: "Talia Connect".to_owned(),
                page: "access".to_owned(),
                terms: vec!["managed tunnel cloud other devices remote link account".to_owned()],
                secondary: false,
                mac: false,
                windows: false,
            },
            Item {
                id: AT_HOME.to_owned(),
                title: "Local network access".to_owned(),
                page: "access".to_owned(),
                terms: vec![
                    "talia connect lan direct home wifi tailscale tailnet port".to_owned(),
                    "account devices without the tunnel".to_owned(),
                ],
                secondary: false,
                mac: false,
                windows: false,
            },
            // Upstream's search does not find the account.
            Item {
                id: CONNECT_ACCOUNT.to_owned(),
                title: "Talia Connect account".to_owned(),
                page: ACCOUNT_PAGE.to_owned(),
                terms: vec![
                    "sign in sign out log in log out login logout signin signout".to_owned(),
                    "manage profile name email password delete another switch user".to_owned(),
                    "machines environments tunnels deregister".to_owned(),
                ],
                secondary: false,
                mac: false,
                windows: false,
            },
            Item {
                id: PHONE.to_owned(),
                title: "Use Talia on your phone or in a browser".to_owned(),
                page: PHONE_PAGE.to_owned(),
                terms: vec![
                    "mobile app iphone ipad android tablet safari chrome web".to_owned(),
                    "qr code scan camera home screen install notices notifications".to_owned(),
                    "talia connect away from home anywhere remote another device".to_owned(),
                ],
                secondary: false,
                mac: false,
                windows: false,
            },
            Item {
                id: JOIN_REQUESTS.to_owned(),
                title: "Talia Connect join requests".to_owned(),
                page: "general".to_owned(),
                terms: vec!["Notifications".to_owned(), "Add machine".to_owned()],
                secondary: false,
                mac: false,
                windows: false,
            },
            Item {
                id: LIVE_WORDS.to_owned(),
                title: "Show words while dictating".to_owned(),
                page: "voice".to_owned(),
                terms: vec!["composer speak streaming model live transcript preview".to_owned()],
                secondary: false,
                mac: false,
                windows: false,
            },
        ]
    })
}

/// More words for a setting of the web app: what it is called here.
fn also(id: &str) -> &'static [&'static str] {
    match id {
        "connect-device-approval" => &["talia connect devices"],
        "hold-webhooks-while-offline" => &["talia connect"],
        navigation_entries::ID => &["workflows"],
        _ => &[],
    }
}

#[must_use]
pub fn item(id: &str) -> Option<&'static Item> {
    let mut all = items().items.iter().chain(own());
    all.find(|item| item.id == id)
}

/// The words of a page, as its heading says them.
#[must_use]
pub fn page_name(page: &str) -> &'static str {
    if page == ACCOUNT_PAGE {
        return "Talia Connect";
    }
    if page == PHONE_PAGE {
        return "Phone & browser";
    }
    items()
        .pages
        .get(page)
        .map_or("", |labels| labels.section.as_str())
}

/// Lower case, one space between words (the web app's `normalizeSearchText`; accents stay, which no
/// title of a setting has).
fn normalized(words: &str) -> String {
    words
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn title_rank(title: &str, query: &str) -> u8 {
    if title == query {
        5
    } else if title.starts_with(query) {
        4
    } else if title.contains(query) {
        3
    } else if query.split(' ').all(|word| title.contains(word)) {
        2
    } else {
        0
    }
}

/// The web app's `searchSettings` over `among`, in its order.
fn rank<'a>(query: &str, among: impl Iterator<Item = &'a Item>) -> Vec<&'a Item> {
    let query = normalized(query);
    if query.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(u8, &Item)> = among
        .filter_map(|item| {
            let title = normalized(&item.title);
            let labels = items().pages.get(&item.page);
            let fields: Vec<String> = std::iter::once(title.clone())
                .chain(
                    labels
                        .into_iter()
                        .flat_map(|one| [normalized(&one.section), normalized(&one.nav)]),
                )
                .chain(item.terms.iter().map(|term| normalized(term)))
                .chain(also(&item.id).iter().map(|term| normalized(term)))
                .collect();
            let has = |words: &str| fields.iter().any(|field| field.contains(words));
            if !query.split(' ').all(has) {
                return None;
            }
            let rank = title_rank(&title, &query).max(u8::from(has(&query)));
            Some((rank, item))
        })
        .collect();
    // Stable: what ranks alike stays in the list's order.
    found.sort_by(|(a, one), (b, other)| one.secondary.cmp(&other.secondary).then(b.cmp(a)));
    found.into_iter().map(|(_, item)| item).collect()
}

/// Whether this system has the setting. SnapShots are the Mac's alone.
#[must_use]
pub fn fits(item: &Item) -> bool {
    (!(item.mac || item.page == "snap-shot") || cfg!(target_os = "macos"))
        && (!item.windows || cfg!(target_os = "windows"))
}

/// What the ids of the shortcuts among the settings begin with, before the command.
pub const KEYBINDING: &str = "keybinding-";

fn is_built(id: &str) -> bool {
    BUILT.contains(&id)
        || id
            .strip_prefix(KEYBINDING)
            .is_some_and(crate::shortcuts::page::listed)
}

/// The settings this app has that fit `query`, the best first.
#[must_use]
pub fn search(query: &str) -> Vec<&'static Item> {
    let built = { items().items.iter().chain(own()) }
        .filter(|item| is_built(&item.id))
        .filter(|item| fits(item));
    rank(query, built)
}

/// Where a setting's value is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// By the server, so it holds in the web app too.
    Server,
    /// On this device, as the web app keeps it in the browser.
    Device,
}

/// A value of a setting, as it can stand in the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Val {
    Null,
    Bool(bool),
    Number(i64),
    /// So many hundredths, as a number; a whole one without a point.
    Percent(i64),
    Text(&'static str),
}

impl Val {
    #[must_use]
    pub fn json(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(value) => value.into(),
            Self::Number(value) => value.into(),
            Self::Percent(value) if value % 100 == 0 => (value / 100).into(),
            #[expect(clippy::cast_precision_loss, reason = "a small zoom")]
            Self::Percent(value) => (value as f64 / 100.0).into(),
            Self::Text(value) => value.into(),
        }
    }
}

/// One entry of a select.
#[derive(Debug)]
pub struct Choice {
    pub value: Val,
    /// What the closed select says.
    pub label: &'static str,
}

#[derive(Debug)]
pub enum Control {
    Switch,
    /// The switch over how checkouts are joined into projects ([`groups::Mode`]): off keeps each
    /// on its own.
    Grouping,
    Select(&'static [Choice]),
    /// A switch over a value that is none while it is off; `on` is what switching on gives it.
    Nullable {
        on: Val,
    },
    /// A whole number, with its unit after it.
    Number {
        min: i64,
        max: i64,
        unit: &'static str,
    },
    /// A line of text, or several under the row's words.
    Text {
        placeholder: &'static str,
        long: bool,
    },
}

/// A setting that draws itself.
#[derive(Debug)]
pub struct Setting {
    /// The search's id, which gives the title; also the row's key.
    pub id: &'static str,
    /// The web app's page.
    pub page: &'static str,
    /// The heading over the card it stands in.
    pub section: &'static str,
    pub key: &'static str,
    pub held: Held,
    pub about: &'static str,
    /// The control's name, and the name of the arrow that takes the setting back.
    pub label: &'static str,
    pub reset: &'static str,
    pub control: Control,
    pub default: Val,
    /// A key that must have a value, and not be off, for the row to be there.
    pub with: Option<&'static str>,
}

macro_rules! choices {
    ($($value:expr => $label:literal),+ $(,)?) => {
        &[$(Choice { value: $value, label: $label }),+]
    };
}

const EFFORT_DISPLAY: &str = "effortDisplay";

/// Whether the reasoning effort under the message field is drawn as bars.
#[must_use]
pub fn effort_bars(device: &Device) -> bool {
    device.value(EFFORT_DISPLAY) == "bars"
}

/// "Hide window controls when the sidebar is collapsed": the Mac's three buttons.
pub const HIDE_WINDOW_CONTROLS: &str = "hideWindowControlsWhenSidebarCollapsed";

/// Whether a thread's details card is there until the person puts it away.
pub const DETAILS_OPEN: &str = "threadDetailsStartOpen";

/// Whether the machine, the checkout and the branch stay under the message field of a thread that
/// has started.
pub const COMPOSER_CONTEXT: &str = "persistComposerContextStrip";

/// "Fast worktree checkout", which only a server that can clone a folder has: a Mac's.
pub const FAST_CHECKOUT: &str = "worktree-fast-checkout";

/// The settings that draw themselves, in the order of their pages.
pub const TABLE: &[Setting] = &[
    Setting {
        id: DETAILS_OPEN_ID,
        page: "appearance",
        section: "Interface",
        key: DETAILS_OPEN,
        held: Held::Device,
        about: "When off, the card stays hidden until you open it in a thread.",
        label: "Open thread details by default",
        reset: "Reset thread details to open by default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "composer-context",
        page: "appearance",
        section: "Interface",
        key: COMPOSER_CONTEXT,
        held: Held::Device,
        about: "Keep branch and worktree controls below the composer after a thread starts.",
        label: "Keep composer context visible in active threads",
        reset: "Reset composer context to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "effort-display",
        page: "appearance",
        section: "Interface",
        key: EFFORT_DISPLAY,
        held: Held::Device,
        about: "Show reasoning effort in the composer as its name, such as High, or as bars.",
        label: "Effort display",
        reset: "Reset effort display to default",
        control: Control::Select(choices![
            Val::Text("label") => "Word",
            Val::Text("bars") => "Bars",
        ]),
        default: Val::Text("label"),
        with: None,
    },
    Setting {
        id: "math-rendering",
        page: "appearance",
        section: "Interface",
        key: "mathRenderingEnabled",
        held: Held::Device,
        about: "Typeset LaTeX math, such as $x^2$ or \\[x^2\\], in messages and Markdown previews.",
        label: "Render math",
        reset: "Reset math rendering to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "send-shortcut",
        page: "chat",
        section: "Composer",
        key: "sendShortcut",
        held: Held::Device,
        about: "Choose when Enter sends a prompt or inserts a new line",
        label: "Send shortcut",
        reset: "Reset send shortcut to default",
        control: Control::Select(if cfg!(target_os = "macos") {
            choices![
                Val::Text("enter") => "Enter",
                Val::Text("mod-enter-multiline") => "⌘ + Enter for multiline prompts",
                Val::Text("mod-enter") => "⌘ + Enter always",
            ]
        } else {
            choices![
                Val::Text("enter") => "Enter",
                Val::Text("mod-enter-multiline") => "Ctrl + Enter for multiline prompts",
                Val::Text("mod-enter") => "Ctrl + Enter always",
            ]
        }),
        default: Val::Text("enter"),
        with: None,
    },
    Setting {
        id: "resize-image-attachments",
        page: "chat",
        section: "Composer",
        key: "resizeImageAttachments",
        held: Held::Device,
        about: "Scale attached images to at most 2000px on the longest edge. Turn off to keep original dimensions up to 10 MB; some providers reject oversized images in long threads. Saved on this device.",
        label: "Resize image attachments",
        reset: "Reset image attachment resizing to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "skills-in-slash-menu",
        page: "chat",
        section: "Composer",
        key: "showSkillsInSlashMenu",
        held: Held::Device,
        about: "Include skills in the / command menu.",
        label: "Show skills in slash menu",
        reset: "Reset skills in slash menu to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "follow-up-behavior",
        page: "chat",
        section: "Follow-ups",
        key: "followUpBehavior",
        held: Held::Device,
        // Said with the keys of the send shortcut: `about`.
        about: "",
        label: "Follow-up behavior",
        reset: "Reset follow-up behavior to default",
        control: Control::Select(choices![
            Val::Text("queue") => "Queue",
            Val::Text("steer") => "Steer",
        ]),
        default: Val::Text("steer"),
        with: None,
    },
    Setting {
        id: "project-grouping",
        page: "general",
        section: "Sidebar",
        key: groups::MODE,
        held: Held::Device,
        about: "Combine matching repositories across environments.",
        label: "Project grouping",
        reset: "Reset project grouping to default",
        control: Control::Grouping,
        default: Val::Text("repository"),
        with: None,
    },
    Setting {
        id: "project-order",
        page: "general",
        section: "Sidebar",
        key: "sidebarProjectSortOrder",
        held: Held::Device,
        about: "Order of projects in the sidebar project picker and command palette.",
        label: "Project order",
        reset: "Reset project order to default",
        control: Control::Select(choices![
            Val::Text("updated_at") => "Last user message",
            Val::Text("created_at") => "Created at",
            Val::Text("manual") => "Manual",
        ]),
        default: Val::Text("updated_at"),
        with: None,
    },
    Setting {
        id: "working-shelf",
        page: "general",
        section: "Sidebar",
        key: "sidebarWorkingShelfEnabled",
        held: Held::Device,
        about: "Fold running threads into a Working section. Needs you stays at the top, newest \
                first.",
        label: "Working section",
        reset: "Reset working section to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: THREAD_LIST,
        page: "general",
        section: "Sidebar",
        key: short_list::CHOICE,
        held: Held::Device,
        about: "Cards have three lines. Short has two and sorts by what needs you.",
        label: "Thread list",
        reset: "Reset thread list to default",
        control: Control::Select(choices![
            Val::Text("cards") => "Cards",
            Val::Text(short_list::SHORT) => "Short",
        ]),
        default: Val::Text("cards"),
        with: None,
    },
    Setting {
        id: "archive-confirmation",
        page: "general",
        section: "Confirmations",
        key: "confirmThreadArchive",
        held: Held::Device,
        about: "Ask before a thread is archived.",
        label: "Confirm thread archiving",
        reset: "Reset archive confirmation to default",
        default: Val::Bool(false),
        control: Control::Switch,
        with: None,
    },
    Setting {
        id: "unpin-confirmation",
        page: "general",
        section: "Confirmations",
        key: "confirmThreadUnpin",
        held: Held::Device,
        about: "Ask before unpinning a thread from the pinned section.",
        label: "Confirm thread unpinning",
        reset: "Reset unpin confirmation to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "delete-confirmation",
        page: "general",
        section: "Confirmations",
        key: "confirmThreadDelete",
        held: Held::Device,
        about: "Ask before deleting a thread and its chat history.",
        label: "Confirm thread deletion",
        reset: "Reset delete confirmation to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "terminal-close-confirmation",
        page: "general",
        section: "Confirmations",
        key: "confirmTerminalClose",
        held: Held::Device,
        about: "Ask before closing terminals and stopping their running processes.",
        label: "Confirm terminal close",
        reset: "Reset terminal close confirmation to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "usage-limits-show-used",
        page: "general",
        section: "Display",
        key: "usageLimitsShowUsed",
        held: Held::Device,
        about: "Fill usage limit bars from 0% to 100% used instead of draining the remaining allowance.",
        label: "Show usage consumed",
        reset: "Reset usage limit bar direction to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "time-format",
        page: "general",
        section: "Display",
        key: "timestampFormat",
        held: Held::Device,
        about: "System default follows your OS clock preference.",
        label: "Timestamp format",
        reset: "Reset time format to default",
        control: Control::Select(choices![
            Val::Text("locale") => "System default",
            Val::Text("12-hour") => "12-hour",
            Val::Text("24-hour") => "24-hour",
        ]),
        default: Val::Text("locale"),
        with: None,
    },
    Setting {
        id: "add-project-starts-in",
        page: "threads",
        section: "New projects",
        key: "addProjectBaseDirectory",
        held: Held::Server,
        about: "Leave empty to use \"~/\" when the Add Project browser opens.",
        label: "Add project base directory",
        reset: "Reset add project base directory to default",
        control: Control::Text {
            placeholder: "~/",
            long: false,
        },
        default: Val::Text(""),
        with: None,
    },
    Setting {
        id: "ghq-clone-layout",
        page: "threads",
        section: "New projects",
        key: "ghqCloneLayout",
        held: Held::Server,
        about: "Clones go to github.com/owner/repo under the folder above, like ghq.",
        label: "Clone into host folders",
        reset: "Reset clone into host folders to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "auto-resume-limited-threads",
        page: "threads",
        section: "Usage limits",
        key: "autoResumeLimitedThreads",
        held: Held::Server,
        about: "Automatically resume threads when their usage limits reset. You can cancel \
                auto-resume in each thread.",
        label: "Resume after usage limits",
        reset: "Reset resume after usage limits to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "snooze-limited-threads",
        page: "threads",
        section: "Usage limits",
        key: "snoozeLimitedThreads",
        held: Held::Server,
        about: "Snooze threads until their usage limits reset. Enable auto-resume to continue the \
                agent after the reset.",
        label: "Snooze until limits reset",
        reset: "Reset snooze until limits reset to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "auto-settle-merged-threads",
        page: "threads",
        section: "Auto-settle",
        key: "sidebarAutoSettleOnMerge",
        held: Held::Server,
        about: "Settle a thread when its pull request merges. Closed pull requests still settle \
                automatically.",
        label: "Auto-settle merged threads",
        reset: "Reset auto-settle on merge to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "auto-settle-inactive-threads",
        page: "threads",
        section: "Auto-settle",
        key: "sidebarAutoSettleAfterDays",
        held: Held::Server,
        about: "Sidebar threads with no activity for this long settle automatically.",
        label: "Auto-settle inactive threads",
        reset: "Reset auto-settle to default",
        control: Control::Nullable { on: Val::Number(7) },
        default: Val::Number(7),
        with: None,
    },
    Setting {
        id: "days-before-auto-settle",
        page: "threads",
        section: "Auto-settle",
        key: "sidebarAutoSettleAfterDays",
        held: Held::Server,
        about: "Any new activity un-settles a thread automatically.",
        label: "Days of inactivity before auto-settle",
        reset: "Reset days before auto-settle to default",
        control: Control::Number {
            min: 1,
            max: 90,
            unit: "days",
        },
        default: Val::Number(7),
        with: Some("sidebarAutoSettleAfterDays"),
    },
    Setting {
        id: "keep-threads-with-pull-requests",
        page: "threads",
        section: "Auto-settle",
        key: "sidebarAutoSettleKeepPullRequests",
        held: Held::Server,
        about: "Inactivity does not settle threads with a pull request. Merge and close still do.",
        label: "Keep threads with a PR",
        reset: "Reset keep threads with a PR to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: Some("sidebarAutoSettleAfterDays"),
    },
    Setting {
        id: "prompt-suggestions",
        page: "threads",
        section: "Text generation",
        key: "promptSuggestionsEnabled",
        held: Held::Server,
        about: "Show a predicted next message in the empty composer after a turn, for providers \
                that support it. Tab uses it on web and desktop, Space on mobile. Each is an \
                extra cached request on your plan. Open threads may need a restart to pick up a \
                change.",
        label: "Suggest next prompt",
        reset: "Reset suggest next prompt to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "thread-title-instructions",
        page: "threads",
        section: "Text generation",
        key: "threadTitleInstructions",
        held: Held::Server,
        about: "Appended to the prompt for new and regenerated thread titles.",
        label: "Thread title instructions",
        reset: "Reset thread title instructions to default",
        control: Control::Text {
            placeholder: "Keep titles to a few words. Lead with the main subject.",
            long: true,
        },
        default: Val::Text(""),
        with: None,
    },
    Setting {
        id: "response-streaming",
        page: "threads",
        section: "Text generation",
        key: "responseStreamingMode",
        held: Held::Server,
        // Said for the value: `about`.
        about: "",
        label: "Response streaming",
        reset: "Reset response streaming to default",
        control: Control::Select(choices![
            Val::Text("turn") => "Wait for the full response",
            Val::Text("paragraph") => "Show finished paragraphs",
        ]),
        default: Val::Text("paragraph"),
        with: None,
    },
    Setting {
        id: "side-thread-open-target",
        page: "chat",
        section: "Subagents and side chats",
        key: "sideThreadOpenTarget",
        held: Held::Device,
        // Said for what is chosen: `about`.
        about: "",
        label: "Open subagents and side chats in",
        reset: "Reset where subagents and side chats open to default",
        control: Control::Select(choices![
            Val::Text("panel") => "Side panel",
            Val::Text("main") => "Main view",
        ]),
        default: Val::Text("panel"),
        with: None,
    },
    Setting {
        id: "open-threads-at-last-user-message",
        page: "chat",
        section: "Opening threads",
        key: "openThreadsAtLastUserMessage",
        held: Held::Device,
        about: "Show your last message at the top with the reply below it, instead of jumping to the end.",
        label: "Open threads at your last message",
        reset: "Reset open threads at your last message to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "tool-call-visibility",
        page: "chat",
        section: "Activity",
        key: "toolCallVisibility",
        held: Held::Device,
        about: "Hide the commands, edits, and searches agents run. Hide successful keeps failures. Zen shows only final answers. Approvals, questions, and errors always show.",
        label: "Tool calls in chat",
        reset: "Reset tool calls in chat to default",
        control: Control::Select(choices![
            Val::Text("showAll") => "Show all",
            Val::Text("hideSuccessful") => "Hide successful",
            Val::Text("hideAll") => "Hide all",
            Val::Text("zen") => "Zen",
        ]),
        default: Val::Text("showAll"),
        with: None,
    },
    Setting {
        id: ONE_FOLD_PER_TURN,
        page: "chat",
        section: "Activity",
        key: "oneFoldPerTurn",
        held: Held::Device,
        about: "Fold a turn's work into one Worked for line at its beginning, however many \
                messages you sent into it. Turn off for a line after each of them. Fold each \
                turn's work, in Labs, does this too.",
        label: "One line per finished turn",
        reset: "Reset one line per finished turn to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "screen-reader-announcements",
        page: "chat",
        section: "Screen reader",
        key: "screenReaderAnnouncements",
        held: Held::Device,
        about: "What a screen reader hears from the open thread: a turn starting, needing you, \
                and ending. Status and messages adds what the agent writes before its last \
                message. Everything adds each step.",
        label: "Screen reader announcements",
        reset: "Reset screen reader announcements to default",
        control: Control::Select(choices![
            Val::Text("status") => "Status only",
            Val::Text("messages") => "Status and messages",
            Val::Text("everything") => "Everything",
        ]),
        default: Val::Text("status"),
        with: None,
    },
    Setting {
        id: "screen-reader-window-title",
        page: "chat",
        section: "Screen reader",
        key: "screenReaderWindowTitle",
        held: Held::Device,
        about: "Start the window title with the thread's status, like Needs approval, and its \
                name, so screen readers read them first when you switch apps. Taskbars, shared \
                screens, and time trackers see it too.",
        label: "Screen reader window title",
        reset: "Reset screen reader window title to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "diff-layout",
        page: "diffs",
        section: "Diffs",
        key: "diffLayout",
        held: Held::Device,
        about: "Show diffs stacked or side by side.",
        label: "Diff layout",
        reset: "Reset diff layout to default",
        control: Control::Select(choices![
            Val::Text("stacked") => "Stacked",
            Val::Text("split") => "Split",
        ]),
        default: Val::Text("stacked"),
        with: None,
    },
    Setting {
        id: "hide-whitespace-changes",
        page: "diffs",
        section: "Diffs",
        key: "diffIgnoreWhitespace",
        held: Held::Device,
        about: "Set whether the diff panel ignores whitespace-only edits by default.",
        label: "Hide whitespace changes by default",
        reset: "Reset diff whitespace changes to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "default-diff-file-state",
        page: "diffs",
        section: "Diffs",
        key: "diffFilesCollapsed",
        held: Held::Device,
        about: "Start diff files expanded or collapsed.",
        label: "Default diff file state",
        reset: "Reset default diff file state to default",
        control: Control::Select(choices![
            Val::Bool(false) => "Expanded",
            Val::Bool(true) => "Collapsed",
        ]),
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "diff-color-scheme",
        page: "diffs",
        section: "Diffs",
        key: "diffColorScheme",
        held: Held::Device,
        about: "Choose colors for additions and deletions, including change counts.",
        label: "Diff colors",
        reset: "Reset diff colors to default",
        control: Control::Select(choices![
            Val::Text("red-green") => "Red & green",
            Val::Text("blue-orange") => "Blue & orange",
        ]),
        default: Val::Text("red-green"),
        with: None,
    },
    Setting {
        id: "agent-browser-access",
        page: "browser",
        section: "Agents",
        key: "enableAgentBrowserAccess",
        held: Held::Server,
        about: "Allow agents to use the shared browser. Projects can override it.",
        label: "Agent browser access",
        reset: "Reset default browser access to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "boring-sidebar",
        page: "labs",
        section: "Beta",
        key: "boringSidebarEnabled",
        held: Held::Device,
        about: "Group sidebar threads into project folders. Pinned threads stay on top, and \
                Snoozed and Settled stay below the folders.",
        label: "Boring sidebar (group by project)",
        reset: "Reset boring sidebar to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "boring-sidebar-multiline",
        page: "labs",
        section: "Beta",
        key: "boringSidebarMultilineRows",
        held: Held::Device,
        about: "Show folder threads on two lines: the title, then the items you place on the \
                sidebar thread card in Appearance.",
        label: "Two-line folder rows",
        reset: "Reset two-line folder rows to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: Some("boringSidebarEnabled"),
    },
    Setting {
        id: "thread-groups",
        page: "labs",
        section: "Beta",
        key: "threadGroupsEnabled",
        held: Held::Server,
        about: "In the sidebar, choose Add to group… or Move to group… (under Organize if shown). Forks and agent-started threads join automatically. Subagents stay separate.",
        label: "Thread groups",
        reset: "Reset thread groups to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "thread-group-tint",
        page: "labs",
        section: "Beta",
        key: "sidebarThreadGroupTint",
        held: Held::Device,
        about: "Tint a thread group and its threads with the group's icon color.",
        label: "Group color background",
        reset: "Reset group color background to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "broadcast-mode",
        page: "labs",
        section: "Beta",
        key: "broadcastMode",
        held: Held::Device,
        about: "Hide detected emails, IP addresses and API keys on screen. Some details may \
                still be visible. Sent and copied text stays unchanged.",
        label: "Broadcast mode",
        // The web app's row has no arrow back.
        reset: "",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "workflows-beta",
        page: "labs",
        section: "Beta",
        key: "workflowsEnabled",
        held: Held::Server,
        about: "Run multi-step workflows from files in the workflows folder inside this server's data folder. While off, nothing in that folder runs; runs wait until it is on again.",
        label: "Workflows",
        reset: "Reset workflows to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "workflow-skipped-runs",
        page: "labs",
        section: "Beta",
        key: "workflowSkippedRunsKept",
        held: Held::Server,
        about: "How many skipped runs each workflow keeps in its history. Older skipped runs are \
                deleted; runs that did something are always kept.",
        label: "Skipped runs kept",
        reset: "Reset skipped runs kept to default",
        control: Control::Number {
            min: 0,
            max: 10_000,
            unit: "",
        },
        default: Val::Number(500),
        with: Some("workflowsEnabled"),
    },
    Setting {
        id: "background-compaction-beta",
        page: "labs",
        section: "Beta",
        key: "backgroundCompactionEnabled",
        held: Held::Server,
        about: "Prepare context while the agent works with Codex, Claude, OpenCode 1.x. For OpenCode 2.3.1+, changes apply the next time talia starts the server. In Codex tests, pauses fell from 7–8 seconds to about 20 ms. Codex requires remote compaction v2 and applies changes on the next turn.",
        label: "Background compaction",
        reset: "Reset background compaction to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "mcp-gateway-beta",
        page: "labs",
        section: "Beta",
        key: "mcpGatewayEnabled",
        held: Held::Server,
        about: "Agents reach HTTP MCP servers through talia, which signs them in and keeps the sign-in out of the agent's config. Servers signed in elsewhere sign in again here. Open threads switch over when their agent restarts.",
        label: "MCP gateway",
        reset: "Reset MCP gateway to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: FAST_CHECKOUT,
        page: "labs",
        section: "Beta",
        key: "fastWorktreeCheckout",
        held: Held::Server,
        about: "On a Mac, clone new worktrees from a checkout cached in the talia home folder instead of writing every file. Uses Git's normal checkout when it can't. Turning it off deletes the cache.",
        label: "Fast worktree checkout",
        reset: "Reset fast worktree checkout to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "guest-links",
        page: "labs",
        section: "Beta",
        key: "guestSharingEnabled",
        held: Held::Server,
        about: "Share a thread with a guest who watches it live in a browser and sends messages you approve. Needs Talia Connect: sign in and link this machine in Sharing & access. A tunnel of your own (talia tunnel setup) works too. Turning it off shuts guests out. Links that have not expired work again when you turn it on; use Stop sharing to end one.",
        label: "Guest links",
        reset: "Reset guest links to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "turn-work-fold",
        page: "labs",
        section: "Redesign",
        key: "turnWorkFoldEnabled",
        held: Held::Device,
        about: "Gather a running turn's tool calls and notes under one Working line that folds \
                into its Worked for row when the turn ends, with the tool calls inside shown open.",
        label: "Fold each turn's work",
        reset: "Reset fold each turn's work to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "proactive-panels",
        page: "diffs",
        section: "Pull requests",
        key: crate::proactive::KEY,
        held: Held::Device,
        about: "Open active subagents and linked pull requests first. Otherwise, open Changes for edits to at least 3 files or 50 lines.",
        label: "Open subagents, pull requests, and changes panels proactively",
        reset: "Reset proactive panels to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "pull-request-links-open-in-app",
        page: "diffs",
        section: "Pull requests",
        key: "pullRequestLinksOpenInApp",
        held: Held::Device,
        about: "Clicking a pull request link opens it in talia. Turn off to open pull request links like any other link, on your git host.",
        label: "Open pull requests in talia",
        reset: "Reset open pull requests in talia to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "browser-default-zoom",
        page: "browser",
        section: "Browser defaults",
        key: "browserDefaultZoomFactor",
        held: Held::Device,
        about: "Page zoom applied to new browser tabs.",
        label: "Default browser zoom",
        reset: "Reset default browser zoom to default",
        control: Control::Select(choices![
            Val::Percent(25) => "25%",
            Val::Percent(33) => "33%",
            Val::Percent(50) => "50%",
            Val::Percent(67) => "67%",
            Val::Percent(75) => "75%",
            Val::Percent(80) => "80%",
            Val::Percent(90) => "90%",
            Val::Percent(100) => "100%",
            Val::Percent(110) => "110%",
            Val::Percent(125) => "125%",
            Val::Percent(150) => "150%",
            Val::Percent(175) => "175%",
            Val::Percent(200) => "200%",
            Val::Percent(250) => "250%",
            Val::Percent(300) => "300%",
            Val::Percent(400) => "400%",
            Val::Percent(500) => "500%",
        ]),
        default: Val::Percent(100),
        with: None,
    },
    Setting {
        id: "browser-default-appearance",
        page: "browser",
        section: "Browser defaults",
        key: "browserDefaultAppearance",
        held: Held::Device,
        about: "The color scheme pages prefer. System follows your OS.",
        label: "Default browser appearance",
        reset: "Reset default browser appearance to default",
        control: Control::Select(choices![
            Val::Text("system") => "System",
            Val::Text("light") => "Light",
            Val::Text("dark") => "Dark",
        ]),
        default: Val::Text("system"),
        with: None,
    },
    Setting {
        id: "browser-recording-frame-rate",
        page: "browser",
        section: "Browser defaults",
        key: "browserRecordingFrameRate",
        held: Held::Device,
        about: "30 fps saves CPU and storage; 60 fps is smoother.",
        label: "Browser recording frame rate",
        reset: "Reset browser recording frame rate to default",
        control: Control::Select(choices![
            Val::Number(30) => "30 fps",
            Val::Number(60) => "60 fps",
        ]),
        default: Val::Number(30),
        with: None,
    },
    Setting {
        id: "browser-recording-key-presses",
        page: "browser",
        section: "Browser defaults",
        key: "browserRecordingShowKeyPresses",
        held: Held::Device,
        about: "Show pressed keys and shortcuts in new recordings.",
        label: "Show key presses in recordings",
        reset: "Reset key presses in recordings to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "browser-recording-mouse-presses",
        page: "browser",
        section: "Browser defaults",
        key: "browserRecordingShowMousePresses",
        held: Held::Device,
        about: "Highlight mouse presses and held buttons in new recordings.",
        label: "Show mouse presses in recordings",
        reset: "Reset mouse presses in recordings to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "browser-link-target",
        page: "browser",
        section: "Browser defaults",
        key: "browserLinkTarget",
        held: Held::Device,
        about: "Where links in the chat and terminal open.",
        label: "Open links in",
        reset: "Reset link target to default",
        control: Control::Select(choices![
            Val::Text("system") => "Your default browser",
            Val::Text("app") => "talia",
        ]),
        default: Val::Text("system"),
        with: None,
    },
    Setting {
        id: "source-control-writing-style",
        page: "source-control",
        section: "Commits & pull requests",
        key: "sourceControlWritingStyle.mode",
        held: Held::Server,
        // Said for the value: `about_value`.
        about: "",
        label: "Commit and pull request writing",
        reset: "Reset commit and pull request writing to default",
        control: Control::Select(choices![
            Val::Text("repo_conventions") => "Repository conventions",
            Val::Text("conventional_commits") => "Conventional Commits",
            Val::Text("custom") => "Custom instructions",
        ]),
        default: Val::Text("repo_conventions"),
        with: None,
    },
    Setting {
        id: "follow-change-request-templates",
        page: "source-control",
        section: "Commits & pull requests",
        key: "sourceControlWritingStyle.followChangeRequestTemplates",
        held: Held::Server,
        about: "Use the repository's pull request template when it has one.",
        label: "Follow pull request templates",
        reset: "Reset pull request templates to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "review-guides",
        page: "source-control",
        section: "Commits & pull requests",
        key: "reviewGuidesEnabled",
        held: Held::Server,
        about: "Add a Guide tab to pull requests. An agent explains the changes and points out \
                decisions that need review.",
        label: "Review guides",
        reset: "Reset review guides to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "review-guide-instructions",
        page: "source-control",
        section: "Commits & pull requests",
        key: "reviewGuideInstructions",
        held: Held::Server,
        about: "Your preferences for review guides: what to show first, dwell on, or skip. The \
                guide's format and coverage stay the same.",
        label: "Review guide instructions",
        reset: "Reset review guide instructions to default",
        control: Control::Text {
            placeholder: "Show service interfaces before implementations. Skip test files unless \
                          they change behavior. Keep summaries to two sentences.",
            long: true,
        },
        default: Val::Text(""),
        with: None,
    },
    Setting {
        id: "remove-agent-credits-on-merge",
        page: "source-control",
        section: "Merging",
        key: "removeAgentCreditsOnMerge",
        held: Held::Server,
        about: "Remove recognized agent credit lines from merge and squash messages on hosts that \
                support it, keeping human co-authors. Includes auto-merge. Excludes merge queues, \
                stack merges, and existing commits.",
        label: "Remove agent credits when merging",
        reset: "Reset agent credit removal to default",
        control: Control::Switch,
        default: Val::Bool(false),
        with: None,
    },
    Setting {
        id: "pull-request-merge-method",
        page: "source-control",
        section: "Merging",
        key: "pullRequestMergeMethod",
        held: Held::Server,
        // Said for the scope: the row's own words.
        about: "Pull requests start with this method, or the one you used last.",
        label: "Default pull request merge method",
        reset: "Reset default merge method to default",
        control: Control::Select(choices![
            Val::Null => "Last selected",
            Val::Text("merge") => "Merge",
            Val::Text("squash") => "Squash and merge",
            Val::Text("rebase") => "Rebase and merge",
        ]),
        default: Val::Null,
        with: None,
    },
    Setting {
        id: "browser-auto-show-floating-preview",
        page: "browser",
        section: "Browser defaults",
        key: "browserAutoShowFloatingPreview",
        held: Held::Device,
        about: "Show the floating preview when an agent opens a browser or device unless the agent says otherwise, and when you close the right panel.",
        label: "Auto-show floating preview",
        reset: "Reset auto-show floating preview to default",
        control: Control::Switch,
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "browser-on-this-computer",
        page: "browser",
        section: "Browser defaults",
        key: "browserOnThisComputer",
        held: Held::Device,
        about: "New tabs run in this computer's own web engine instead of the server's browser. Cookies and downloads stay here, and you sign in anew: the sign-ins of the server's browser don't come along. If the server is on this computer, agents work in these tabs too, with the sign-ins you made in them. Agents of a server on another computer keep to that server's browser, and your tabs too if it lets no other device reach its ports.",
        label: "Open pages on this computer",
        reset: "Reset where pages open to default",
        control: Control::Switch,
        // Not on every system, see `Device::at_first`.
        default: Val::Bool(true),
        with: None,
    },
    Setting {
        id: "browser-search-engine",
        page: "browser",
        section: "Browser defaults",
        key: "browserSearchEngine",
        held: Held::Device,
        about: "What the address bar searches when you type something that isn't a URL.",
        label: "Search engine",
        reset: "Reset search engine to default",
        control: Control::Select(choices![
            Val::Text("duckduckgo") => "DuckDuckGo",
            Val::Text("google") => "Google",
            Val::Text("bing") => "Bing",
            Val::Text("brave") => "Brave Search",
            Val::Text("kagi") => "Kagi",
            Val::Text("ecosia") => "Ecosia",
            Val::Text("custom") => "Custom",
        ]),
        default: Val::Text("duckduckgo"),
        with: None,
    },
];

/// The instructions of the custom writing style: the field under the row of its mode, which is
/// typed and sent as the table's fields are.
pub static INSTRUCTIONS: Setting = Setting {
    id: "source-control-writing-instructions",
    page: "source-control",
    section: "Commits & pull requests",
    key: "sourceControlWritingStyle.customInstructions",
    held: Held::Server,
    about: "",
    label: "Custom commit and pull request instructions",
    reset: "",
    control: Control::Text {
        placeholder: "Keep commit subjects under 60 characters. Keep pull request descriptions \
                      short and plain.",
        long: true,
    },
    default: Val::Text(""),
    with: None,
};

/// Every setting that can be typed or chosen: the table's, and the fields under a row.
pub fn all() -> impl Iterator<Item = &'static Setting> {
    TABLE.iter().chain(std::iter::once(&INSTRUCTIONS))
}

/// The key of the settings that holds a setting's key: `sourceControlWritingStyle.mode` is a field
/// of an object.
#[must_use]
pub fn head(key: &str) -> &str {
    key.split_once('.').map_or(key, |(head, _)| head)
}

/// The value of a setting's key in `settings`.
#[must_use]
pub fn read<'a>(settings: &'a Value, key: &str) -> Option<&'a Value> {
    key.split('.').try_fold(settings, |at, part| at.get(part))
}

/// Whether a project can have its own value of this key.
#[must_use]
pub fn scoped(key: &str) -> bool {
    SCOPED.contains(&head(key))
}

#[must_use]
pub fn setting(key: &str) -> Option<&'static Setting> {
    TABLE.iter().find(|setting| setting.key == key)
}

/// What this app keeps for itself of the web app's client settings, by their keys. Only what was
/// changed stands in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device(Map<String, Value>);

impl Device {
    /// The value in force: what was chosen, else the default of the table.
    #[must_use]
    pub fn value(&self, key: &str) -> Value {
        self.0
            .get(key)
            .cloned()
            .unwrap_or_else(|| self.at_first(key))
    }

    /// What holds for a key that nothing was chosen for.
    #[must_use]
    pub fn at_first(&self, key: &str) -> Value {
        if key == browser_settings::ON_THIS_COMPUTER {
            // Off as before until what was chosen earlier is settled.
            let is_settled = self.0.contains_key(browser_settings::SETTLED);
            return json!(is_settled && browser_settings::starts_on());
        }
        setting(key).map_or(Value::Null, |one| one.default.json())
    }

    #[must_use]
    pub fn is(&self, key: &str, value: Val) -> bool {
        self.value(key) == value.json()
    }

    #[must_use]
    pub fn on(&self, key: &str) -> bool {
        self.value(key) == json!(true)
    }

    /// What was chosen for a key, without the table's default and without a copy of it.
    #[must_use]
    pub fn kept(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// Keeps `value`, or forgets the key when it is what it would be anyway. Where a page opens is
    /// kept also then: what somebody chose holds when the default changes.
    pub fn set(&mut self, key: &str, value: Value) {
        let is_usual = key != browser_settings::ON_THIS_COMPUTER && value == self.at_first(key);
        if is_usual || value.is_null() {
            self.0.remove(key);
        } else {
            self.0.insert(key.to_owned(), value);
        }
    }
}

const DEVICE: &str = "preferences.json";
/// It is settled for whom pages open on this computer ([`Store::settle_browser`]).
const SETTLED: &str = "browser-settled";

impl Store {
    /// What was chosen on this device; nothing when the file cannot be read.
    #[must_use]
    pub fn device(&self) -> Device {
        let kept = std::fs::read_to_string(self.folder().join(DEVICE));
        let kept = kept
            .ok()
            .and_then(|text| serde_json::from_str::<Map<String, Value>>(&text).ok());
        let mut kept = kept.unwrap_or_default();
        if self.is_settled() {
            kept.insert(browser_settings::SETTLED.to_owned(), json!(true));
        }
        Device(kept)
    }

    /// Changes one key of what was chosen, as the file has it now, and gives back all of it.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn change_device(
        &self,
        key: &str,
        change: impl FnOnce(Value) -> Value,
    ) -> io::Result<Device> {
        let _lock = self.hold_choices()?;
        let mut device = self.device();
        device.set(key, change(device.value(key)));
        self.put_device(&device)?;
        Ok(device)
    }

    fn put_device(&self, device: &Device) -> io::Result<()> {
        let mut kept = device.0.clone();
        kept.remove(browser_settings::SETTLED);
        let text = Value::Object(kept).to_string();
        self.put_choice(DEVICE, text.as_bytes())
    }

    /// New tabs run on this computer by default, but not for somebody who had that on once and
    /// switched it off when off was the default, of which only the pages' folder is left. Done once
    /// for all time, before a page can run and make that folder. That it is done has a file of its own:
    /// a damaged one of the choices is written anew without what stood there.
    ///
    /// # Errors
    /// When a file cannot be read or written: it stays off, and is done at the next start.
    pub fn settle_browser(&self) -> io::Result<()> {
        if self.is_settled() {
            return Ok(());
        }
        let _lock = self.hold_choices()?;
        // Not over a file that this app cannot read.
        let mut device = match std::fs::read(self.folder().join(DEVICE)) {
            Ok(text) => Device(serde_json::from_slice(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Device::default(),
            Err(error) => return Err(error),
        };
        // Another app that starts now may have done it.
        if self.is_settled() {
            return Ok(());
        }
        let key = browser_settings::ON_THIS_COMPUTER;
        if device.kept(key).is_none() && self.browser_folder().join("profiles").try_exists()? {
            // First this: whatever ends the app now, the next start finds it chosen.
            device.set(key, json!(false));
            self.put_device(&device)?;
        }
        self.put_choice(SETTLED, b"")
    }

    fn is_settled(&self) -> bool {
        self.folder().join(SETTLED).exists()
    }
}

/// The keys a project can have its own value of (`PROJECT_SCOPED_SERVER_SETTING_KEYS`).
pub const SCOPED: &[&str] = &[
    "worktreeCleanup",
    "defaultModelSelection",
    "defaultRuntimeMode",
    "defaultThreadEnvMode",
    "newWorktreesStartFromOrigin",
    "worktreeSubmodules",
    "defaultAutoPull",
    "defaultProjectScripts",
    "enableAgentBrowserAccess",
    "enableAgentDeviceAccess",
    "textGenerationModelSelection",
    "threadTitleInstructions",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
    "reviewGuideInstructions",
    "sourceControlWritingStyle",
    "removeAgentCreditsOnMerge",
    "branchNamingMode",
    "branchNamePrefix",
    "branchNameInstructions",
    "pullRequestMergeMethod",
    "sidebarAutoSettleOnMerge",
    "sidebarAutoSettleAfterDays",
    "sidebarAutoSettleKeepPullRequests",
    "continueThreadsAfterServerUpdate",
    "responseStreamingMode",
    "speechProjectCustomWords",
    "mcpServers",
    "disabledSkills",
];

fn entry_of<'a>(settings: &'a Value, project: &str) -> Option<&'a Map<String, Value>> {
    settings["projectSettingsOverrides"][project].as_object()
}

/// Whether the project has its own value of `key`.
#[must_use]
pub fn overridden(settings: &Value, project: &str, key: &str) -> bool {
    entry_of(settings, project).is_some_and(|entry| entry.contains_key(head(key)))
}

/// What the row of `key` stands for within its setting; nothing where that is the whole setting.
/// The writing style has the person's own words under it (`settingField`).
fn fields_of(key: &str) -> Vec<&str> {
    match key.split_once('.') {
        Some((_, "mode")) if head(key) == head(INSTRUCTIONS.key) => {
            vec!["mode", "customInstructions"]
        }
        Some((_, field)) => vec![field],
        None => Vec::new(),
    }
}

/// The projects that have their own value of `key`. Of a key that is one field of a setting, those
/// where this field differs (`overrideChangesField`).
#[must_use]
pub fn overriders<'a>(settings: &'a Value, key: &str) -> Vec<&'a str> {
    let entries = settings["projectSettingsOverrides"].as_object();
    let entries = entries.into_iter().flatten();
    let (all, fields) = (&settings[head(key)], fields_of(key));
    let differs = |own: &Value| {
        fields.is_empty()
            || fields
                .iter()
                .any(|field| own.get(*field) != all.get(*field))
    };
    entries
        .filter(|(_, entry)| entry.get(head(key)).is_some_and(differs))
        .map(|(project, _)| project.as_str())
        .collect()
}

/// The payload that has a project take over `key` again. Of a setting of several fields the
/// others stay the project's own (`clearProjectOverrideField`).
#[must_use]
pub fn take_over(settings: &Value, project: &str, key: &str) -> Value {
    let of = head(key);
    let fields = fields_of(key);
    let own = entry_of(settings, project).and_then(|entry| entry.get(of)?.as_object());
    let kept = own.filter(|_| !fields.is_empty()).and_then(|own| {
        let mut own = own.clone();
        let all = settings.get(of)?.as_object()?;
        for field in fields {
            match all.get(field) {
                Some(value) => own.insert(field.to_owned(), value.clone()),
                None => own.remove(field),
            };
        }
        (own != *all).then_some(Value::Object(own))
    });
    project_patch(settings, project, of, kept)
}

/// The settings as they hold for a project; for none, as they are.
#[must_use]
pub fn effective(settings: &Value, project: Option<&str>) -> Value {
    let mut all = settings.clone();
    let entry = project.and_then(|project| entry_of(settings, project));
    if let (Some(entry), Some(all)) = (entry, all.as_object_mut()) {
        for key in SCOPED {
            if let Some(value) = entry.get(*key) {
                all.insert((*key).to_owned(), value.clone());
            }
        }
    }
    all
}

/// The payload that gives a project its own `value` of `key`, or with none has it take over again.
/// An entry is replaced as a whole.
#[must_use]
pub fn project_patch(settings: &Value, project: &str, key: &str, value: Option<Value>) -> Value {
    let mut entry = entry_of(settings, project).cloned().unwrap_or_default();
    match value {
        Some(value) => {
            entry.insert(key.to_owned(), value);
        }
        None => {
            entry.remove(key);
        }
    }
    let entry = if entry.is_empty() {
        Value::Null
    } else {
        Value::Object(entry)
    };
    let mut projects = Map::new();
    projects.insert(project.to_owned(), entry);
    settings::patch("projectSettingsOverrides", projects.into())
}

/// Puts a project's entry that was sent over what the server last said; null takes it away.
pub fn hold(settings: &mut Value, project: &str, entry: &Value) {
    let Some(settings) = settings.as_object_mut() else {
        return;
    };
    let projects = settings
        .entry("projectSettingsOverrides")
        .or_insert_with(|| Value::Object(Map::new()));
    if let Some(projects) = projects.as_object_mut() {
        if entry.is_null() {
            projects.remove(project);
        } else {
            projects.insert(project.to_owned(), entry.clone());
        }
    }
}

/// The value in force of a setting: the server's, or this device's.
#[must_use]
pub fn value(setting: &Setting, server: &Value, device: &Device) -> Value {
    match setting.held {
        Held::Server => read(server, setting.key)
            .cloned()
            .unwrap_or_else(|| setting.default.json()),
        Held::Device => device.value(setting.key),
    }
}

#[must_use]
pub fn is_default(setting: &Setting, value: &Value) -> bool {
    *value == setting.default.json()
}

/// What the line under a title says. Most say one thing.
#[must_use]
pub fn about(setting: &Setting, device: &Device) -> String {
    match setting.key {
        "followUpBehavior" => follow_up(device),
        "sideThreadOpenTarget" => side_target(device),
        _ => setting.about.to_owned(),
    }
}

/// The same for a setting of the server, whose words may say what its value does.
#[must_use]
pub fn about_value(setting: &Setting, value: &Value, device: &Device) -> String {
    if setting.key == "sourceControlWritingStyle.mode" {
        return match value.as_str() {
            Some("conventional_commits") => {
                "Conventional Commit prefixes, with short pull request titles and descriptions."
            }
            Some("custom") => {
                "Your instructions shape commit messages and pull request titles and descriptions."
            }
            _ => {
                "Commit messages and pull request titles and descriptions match each project's \
                 history."
            }
        }
        .to_owned();
    }
    if setting.key != "responseStreamingMode" {
        return about(setting, device);
    }
    if value == "turn" {
        "Text appears once the agent finishes its turn.".to_owned()
    } else {
        "Each paragraph or code block appears as soon as it is complete.".to_owned()
    }
}

/// Without the web app's words for the middle button and linked environments, which do nothing
/// here.
fn side_target(device: &Device) -> String {
    let key = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    let other = if device.is("sideThreadOpenTarget", Val::Text("main")) {
        "side panel"
    } else {
        "main view"
    };
    format!(
        "Where a click opens a subagent or a side chat. {key}-click opens it in the {other} \
         instead."
    )
}

fn follow_up(device: &Device) -> String {
    let key = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    let opposite = match device.value("sendShortcut").as_str() {
        Some("mod-enter-multiline") => format!(
            "Press {key} + Enter for single-line prompts or {key} + Shift + Enter for multiline \
             prompts to do the opposite for one message."
        ),
        Some("mod-enter") => {
            format!("Press {key} + Shift + Enter to do the opposite for one message.")
        }
        _ => format!("Press {key} + Enter to do the opposite for one message."),
    };
    format!("Queue follow-ups while the agent runs or steer the current run. {opposite}")
}

/// The payload that changes a setting of the server.
#[must_use]
pub fn patch(setting: &Setting, value: Value) -> Value {
    settings::patch(setting.key, value)
}

/// What Return does in the message field (`composerRequiresModifier` and
/// `resolveComposerDispatchMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Return {
    /// A new line in the message.
    Line,
    /// Sends; `queue` has the message wait for the running turn to end.
    Send { queue: bool },
}

/// `command`: Ctrl, or ⌘ on a Mac, is held.
#[must_use]
pub fn on_return(
    device: &Device,
    text: &str,
    command: bool,
    shift: bool,
    running: bool,
    approval: bool,
) -> Return {
    let shortcut = device.value("sendShortcut");
    let needs = match shortcut.as_str() {
        Some("mod-enter") => true,
        Some("mod-enter-multiline") => text.contains(['\n', '\r']),
        _ => false,
    };
    // Shift alone is a new line; with the key that sends it is the other way of sending.
    if (shift && !command) || (needs && !command) {
        return Return::Line;
    }
    let other = if needs { shift } else { command };
    Return::Send {
        queue: queues(device, running, approval, other),
    }
}

/// Whether a message sent now waits for the running turn. `other`: the opposite of the setting was
/// asked for. While an approval waits a message steers.
#[must_use]
pub fn queues(device: &Device, running: bool, approval: bool, other: bool) -> bool {
    let queue = !approval && device.is("followUpBehavior", Val::Text("queue"));
    running && (queue != other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_setting_is_one_the_web_app_knows() {
        for id in BUILT {
            assert!(item(id).is_some(), "{id}");
        }
        for one in TABLE {
            assert!(BUILT.contains(&one.id), "{}", one.id);
            assert_eq!(item(one.id).map(|item| &*item.page), Some(one.page));
        }
    }

    #[test]
    fn defaults_and_what_a_project_can_have_are_the_web_apps() {
        let web: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/setting-defaults.json"
        ))
        .unwrap();
        for one in all() {
            let held = match one.held {
                Held::Server => &web["server"],
                Held::Device => &web["client"],
            };
            // This app's own.
            let ours = [
                short_list::CHOICE,
                "oneFoldPerTurn",
                DETAILS_OPEN,
                browser_settings::ON_THIS_COMPUTER,
            ];
            if ours.contains(&one.key) {
                assert_eq!(read(held, one.key), None);
                continue;
            }
            // The redesigned web app has this one; the pin does not yet.
            if ["resizeImageAttachments", COMPOSER_CONTEXT].contains(&one.key) {
                assert_eq!(held[one.key], Value::Null);
                continue;
            }
            // The redesigned web app says 150 ms. T3 Code as it is released has none, and so has this app.
            if one.key == crate::appearance::PANEL_ANIMATION {
                assert_eq!(read(held, one.key), Some(&json!(150)));
                assert_eq!(one.default.json(), json!(0));
                continue;
            }
            assert_eq!(
                Some(&one.default.json()),
                read(held, one.key),
                "{}",
                one.key
            );
        }
        assert_eq!(web["scoped"], json!(SCOPED));
    }

    #[test]
    fn a_field_is_taken_over_again_without_the_others() {
        let mode = "sourceControlWritingStyle.mode";
        let follow = "sourceControlWritingStyle.followChangeRequestTemplates";
        let style = |mode: &str, follow: bool| {
            json!({"sourceControlWritingStyle":
                {"mode": mode, "followChangeRequestTemplates": follow}})
        };
        let mut settings = style("auto", true);
        settings["projectSettingsOverrides"] =
            json!({"a": style("custom", false), "b": style("custom", true)});
        assert_eq!(overriders(&settings, mode), ["a", "b"]);
        assert_eq!(overriders(&settings, follow), ["a"]);
        let sent = |project: &str, key: &str| {
            take_over(&settings, project, key)["patch"]["projectSettingsOverrides"][project].clone()
        };
        assert_eq!(sent("a", follow), style("custom", true));
        // Nothing else is its own.
        assert_eq!(sent("b", mode), Value::Null);

        // The person's own words belong to the mode.
        let custom = |mode: &str, words: &str| json!({"sourceControlWritingStyle": {"mode": mode, "customInstructions": words}});
        for all in [custom("custom", "A"), custom("auto", "")] {
            let mut settings = all;
            settings["projectSettingsOverrides"] = json!({"a": custom("custom", "B")});
            assert_eq!(overriders(&settings, mode), ["a"]);
            let sent = take_over(&settings, "a", mode);
            assert_eq!(sent["patch"]["projectSettingsOverrides"]["a"], Value::Null);
        }
    }

    #[test]
    fn a_project_has_its_own_value_and_takes_over_again() {
        let settings = json!({"defaultRuntimeMode": "auto", "autoResumeLimitedThreads": false,
            "projectSettingsOverrides": {"a": {"defaultRuntimeMode": "full-access",
                "autoResumeLimitedThreads": true}}});
        assert!(overridden(&settings, "a", "defaultRuntimeMode"));
        assert!(!overridden(&settings, "b", "defaultRuntimeMode"));
        assert_eq!(overriders(&settings, "defaultRuntimeMode"), ["a"]);
        let held = effective(&settings, Some("a"));
        assert_eq!(held["defaultRuntimeMode"], "full-access");
        // Not a key of a project.
        assert_eq!(held["autoResumeLimitedThreads"], false);
        assert_eq!(effective(&settings, None), settings);

        let patch = project_patch(&settings, "b", "responseStreamingMode", Some("turn".into()));
        assert_eq!(
            patch,
            json!({"patch": {"projectSettingsOverrides": {"b": {"responseStreamingMode": "turn"}}}})
        );
        let settings = json!({"projectSettingsOverrides": {"a": {"defaultAutoPull": true}}});
        let patch = project_patch(&settings, "a", "defaultAutoPull", None);
        assert_eq!(
            patch,
            json!({"patch": {"projectSettingsOverrides": {"a": null}}})
        );
        let mut held = settings;
        hold(&mut held, "b", &json!({"defaultAutoPull": false}));
        hold(&mut held, "a", &Value::Null);
        assert_eq!(
            held,
            json!({"projectSettingsOverrides": {"b": {"defaultAutoPull": false}}})
        );
    }

    /// The expected ids come from the web app's own `searchSettings`.
    #[test]
    fn finds_what_the_web_app_finds_in_its_order() {
        #[derive(Deserialize)]
        struct Case {
            query: String,
            ids: Vec<String>,
        }
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../tests/upstream/expected/preferences.json"))
                .unwrap();
        assert!(cases.len() > 30);
        for case in cases {
            // As on Linux, where they were recorded.
            let all = items()
                .items
                .iter()
                .filter(|item| !item.mac && !item.windows);
            let found: Vec<&str> = rank(&case.query, all)
                .iter()
                .map(|item| &*item.id)
                .collect();
            assert_eq!(found, case.ids, "{:?}", case.query);
        }
    }

    #[test]
    fn only_built_settings_are_found() {
        let found: Vec<&str> = search("diff").iter().map(|item| &*item.id).collect();
        assert!(found.contains(&"diff-layout"));
        assert!(found.iter().all(|id| is_built(id)));
        assert!(search("").is_empty());
        for words in ["one line per finished turn", "worked for", "continued"] {
            let found = search(words);
            assert!(
                found.iter().any(|item| item.id == ONE_FOLD_PER_TURN),
                "{words}"
            );
        }
        // What the web app does not have is found too.
        for words in ["thread list", "cards", "short"] {
            assert!(search(words).iter().any(|item| item.id == THREAD_LIST));
        }
        let found = search("workflows");
        assert!(found.iter().any(|item| item.id == navigation_entries::ID));
    }

    #[test]
    fn a_device_keeps_only_what_was_changed_and_no_write_drops_another() {
        let home = tempfile::tempdir().unwrap();
        let (one, two) = (Store::in_home(home.path()), Store::in_home(home.path()));
        assert!(one.device().on("diffIgnoreWhitespace"));
        one.change_device("diffIgnoreWhitespace", |_| json!(false))
            .unwrap();
        two.change_device("diffLayout", |_| json!("split")).unwrap();
        assert!(!two.device().on("diffIgnoreWhitespace"));
        assert_eq!(one.device().value("diffLayout"), "split");
        one.change_device("diffIgnoreWhitespace", |_| json!(true))
            .unwrap();
        let left = one
            .change_device("diffLayout", |_| json!("stacked"))
            .unwrap();
        assert_eq!(left, Device::default());
    }

    fn kept(store: &Store) -> Option<Value> {
        let device = store.device();
        device.kept(browser_settings::ON_THIS_COMPUTER).cloned()
    }

    fn opens_here(store: &Store) -> bool {
        browser_settings::on_this_computer(&store.device())
    }

    #[test]
    fn where_pages_open_is_settled_once_for_who_had_chosen_before() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let profiles = store.browser_folder().join("profiles");
        // Nothing was done yet, and a start that ended before this leaves it so.
        assert!(!opens_here(&store));
        store.settle_browser().unwrap();
        assert_eq!(kept(&store), None);
        assert_eq!(opens_here(&store), browser_settings::starts_on());
        // The first page makes the folder, and the app may end in the middle of anything after.
        std::fs::create_dir_all(&profiles).unwrap();
        store.settle_browser().unwrap();
        assert_eq!(kept(&store), None);

        // Somebody had it on, and switched it off, which left no trace but the folder.
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(store.browser_folder().join("profiles")).unwrap();
        store
            .change_device("diffLayout", |_| json!("split"))
            .unwrap();
        store.settle_browser().unwrap();
        assert_eq!(kept(&store), Some(json!(false)));
        assert_eq!(store.device().value("diffLayout"), "split");
        // The arrow forgets also that, and it stays forgotten.
        store
            .change_device(browser_settings::ON_THIS_COMPUTER, |_| Value::Null)
            .unwrap();
        store.settle_browser().unwrap();
        assert_eq!(kept(&store), None);

        // On is on. Its folder says nothing then.
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(store.browser_folder().join("profiles")).unwrap();
        store
            .change_device(browser_settings::ON_THIS_COMPUTER, |_| json!(true))
            .unwrap();
        store.settle_browser().unwrap();
        assert!(opens_here(&store));
        // Downloads and the like in the folder beside it are none.
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(store.browser_folder().join("downloads")).unwrap();
        store.settle_browser().unwrap();
        assert_eq!(kept(&store), None);
    }

    #[test]
    fn a_damaged_file_is_not_settled_over_and_takes_nothing_back() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(store.browser_folder().join("profiles")).unwrap();
        let file = store.folder().join(DEVICE);
        let damages = || std::fs::write(&file, "{\"diffLayout\": \"spl").unwrap();
        damages();
        assert!(store.settle_browser().is_err());
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "{\"diffLayout\": \"spl"
        );
        assert!(!opens_here(&store));

        // Settled for one who had chosen nothing, whose pages have a folder by now: damage later, and the
        // file that the next choice writes, do not make them one who had switched it off.
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        store.settle_browser().unwrap();
        std::fs::create_dir_all(store.browser_folder().join("profiles")).unwrap();
        std::fs::write(store.folder().join(DEVICE), "{\"diffLayout\": \"spl").unwrap();
        store
            .change_device("diffIgnoreWhitespace", |_| json!(false))
            .unwrap();
        store.settle_browser().unwrap();
        assert_eq!(kept(&store), None);
        assert_eq!(opens_here(&store), browser_settings::starts_on());
    }

    #[test]
    fn an_app_that_ends_while_it_settles_does_it_at_the_next_start() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(store.browser_folder().join("profiles")).unwrap();
        store.settle_browser().unwrap();
        // Between its two writes.
        std::fs::remove_file(store.folder().join(SETTLED)).unwrap();
        assert!(!opens_here(&store));
        store.settle_browser().unwrap();
        assert_eq!(kept(&store), Some(json!(false)));
        let text = std::fs::read_to_string(store.folder().join(DEVICE)).unwrap();
        assert_eq!(text, "{\"browserOnThisComputer\":false}");
    }

    #[test]
    fn it_is_settled_only_after_what_was_chosen_is_written() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        std::fs::create_dir_all(store.browser_folder().join("profiles")).unwrap();
        // In the way of the first of the two writes alone.
        let in_the_way = store.folder().join(format!("{DEVICE}.new"));
        std::fs::create_dir(&in_the_way).unwrap();
        assert!(store.settle_browser().is_err());
        assert!(!store.folder().join(SETTLED).exists());
        std::fs::remove_dir(&in_the_way).unwrap();
        store.settle_browser().unwrap();
        assert_eq!(kept(&store), Some(json!(false)));
        assert!(store.folder().join(SETTLED).exists());
    }

    fn device(pairs: &[(&str, &str)]) -> Device {
        let mut device = Device::default();
        for (key, value) in pairs {
            device.set(key, json!(value));
        }
        device
    }

    #[test]
    fn return_sends_queues_or_breaks_the_line() {
        let plain = Device::default();
        let send = |queue| Return::Send { queue };
        assert_eq!(
            on_return(&plain, "a", false, false, true, false),
            send(false)
        );
        assert_eq!(on_return(&plain, "a", true, false, true, false), send(true));
        assert_eq!(
            on_return(&plain, "a", false, true, true, false),
            Return::Line
        );
        // Nothing runs: nothing to wait for.
        assert_eq!(
            on_return(&plain, "a", true, false, false, false),
            send(false)
        );

        let queue = device(&[("followUpBehavior", "queue")]);
        assert_eq!(
            on_return(&queue, "a", false, false, true, false),
            send(true)
        );
        assert_eq!(
            on_return(&queue, "a", true, false, true, false),
            send(false)
        );
        // While an approval waits a message goes into the turn.
        assert_eq!(
            on_return(&queue, "a", false, false, true, true),
            send(false)
        );

        let always = device(&[("sendShortcut", "mod-enter")]);
        assert_eq!(
            on_return(&always, "a", false, false, true, false),
            Return::Line
        );
        assert_eq!(
            on_return(&always, "a", true, false, true, false),
            send(false)
        );
        assert_eq!(on_return(&always, "a", true, true, true, false), send(true));

        let multi = device(&[("sendShortcut", "mod-enter-multiline")]);
        assert_eq!(
            on_return(&multi, "a", false, false, true, false),
            send(false)
        );
        assert_eq!(
            on_return(&multi, "a\nb", false, false, true, false),
            Return::Line
        );
        assert_eq!(
            on_return(&multi, "a\nb", true, false, true, false),
            send(false)
        );
    }

    #[test]
    fn a_follow_up_is_said_with_the_keys_that_send() {
        let one = setting("followUpBehavior").unwrap();
        assert!(about(one, &Device::default()).contains("Enter to do the opposite"));
        let always = device(&[("sendShortcut", "mod-enter")]);
        assert!(about(one, &always).contains("Shift + Enter to do"));
    }
}
