//! "Use in another app (MCP)": the dialog's state and what changes it.
//!
//! An approval code lets whoever has it sign an agent in. It is asked for on a press, kept only
//! while the dialog shows it, and forgotten when its time is over, the level changes, the dialog
//! closes or the server refuses this app. It is never copied or sent by itself.

use talia_native_client::access::{self, Ask, Secret};
use talia_native_client::mcp_apps::{self, APPS, AgentApp};
use talia_native_client::network;
use talia_native_client::time::Millis;

use super::Pending;
use crate::app::Main;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    App,
    Access,
    Connect,
}

/// The app chosen: one of the list, or "Something else…".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    App(usize),
    Other,
}

impl Choice {
    #[must_use]
    pub fn app(self) -> Option<&'static AgentApp> {
        match self {
            Self::App(index) => APPS.get(index),
            Self::Other => None,
        }
    }
}

/// What stands between the dialog and its steps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gate {
    /// The server gives no approval codes.
    Update,
    /// An agent signs in over HTTPS, or on the server's own machine: only Talia Connect gives it an
    /// address.
    NoUrl,
    /// `public` is false when an app in a cloud cannot reach the URL.
    Open { url: String, public: bool },
}

pub struct Wizard {
    pub step: Step,
    pub choice: Option<Choice>,
    picked: Option<&'static str>,
    /// "Set up another way".
    pub another_way: bool,
    /// The code and when it is over, by this app's clock.
    code: Option<(Secret, Millis)>,
    pub expired: bool,
    pub getting: bool,
    /// No code came.
    pub failed: bool,
    /// So that a late answer finds no other dialog and no other level.
    number: u64,
}

impl Wizard {
    fn forget_code(&mut self) {
        self.code = None;
        self.expired = false;
        self.getting = false;
        self.failed = false;
    }
}

impl Main {
    #[must_use]
    pub fn mcp_wizard(&self) -> Option<&Wizard> {
        self.access.wizard.as_ref()
    }

    #[must_use]
    pub fn mcp_gate(&self) -> Gate {
        let config = self.server_config().value();
        if config["environment"]["capabilities"]["mcpApprovalCodes"] != true {
            return Gate::Update;
        }
        // As in the web app, the tunnel counts once the machine was reached there.
        let far = self.connect_mcp_url();
        let far = far.and_then(|(url, reached)| (reached == Some(true)).then_some(url));
        match far.or_else(|| network::mcp_url(&self.origin)) {
            Some(url) => {
                let public = network::public(&url);
                Gate::Open { url, public }
            }
            None => Gate::NoUrl,
        }
    }

    /// Whether the app chosen runs in a cloud and has no address to reach the machine at, also when
    /// it had one before.
    #[must_use]
    pub fn mcp_out_of_reach(&self) -> bool {
        let choice = self.access.wizard.as_ref().and_then(|one| one.choice);
        let hosted = choice.and_then(Choice::app);
        hosted.is_some_and(|app| !app.runs_commands())
            && !matches!(self.mcp_gate(), Gate::Open { public: true, .. })
    }

    /// Why this session cannot give an agent the level.
    #[must_use]
    pub fn level_refusal(&self, level: &str) -> Option<String> {
        let environment = &self.environment;
        if self.may(access::WRITE) != Some(true) {
            return Some(format!(
                "This device needs the Manage access permission on {environment}."
            ));
        }
        let all = mcp_apps::level_scopes(level);
        (!all.iter().all(|scope| self.may(scope) == Some(true)))
            .then(|| format!("This device cannot grant this on {environment}."))
    }

    /// The level of the agent: the chosen one, else the first of the defaults that can be given.
    #[must_use]
    pub fn mcp_level(&self) -> Option<&'static str> {
        let picked = self.access.wizard.as_ref()?.picked;
        picked.or_else(|| {
            { mcp_apps::DEFAULT_LEVELS.into_iter() }
                .find(|level| self.level_refusal(level).is_none())
        })
    }

    /// The code, while it holds, with the time it has left as `m:ss`.
    #[must_use]
    pub fn approval_code(&self) -> Option<(&Secret, String)> {
        let (code, until) = self.access.wizard.as_ref()?.code.as_ref()?;
        let left = (until - self.access.now) / 1000;
        (*until > self.access.now).then(|| (code, format!("{}:{:02}", left / 60, left % 60)))
    }

    pub fn open_mcp_wizard(&mut self) {
        let number = self.next_access();
        self.access.wizard = Some(Wizard {
            step: Step::App,
            choice: None,
            picked: None,
            another_way: false,
            code: None,
            expired: false,
            getting: false,
            failed: false,
            number,
        });
    }

    pub fn close_mcp_wizard(&mut self) {
        self.access.wizard = None;
    }

    pub fn choose_agent(&mut self, choice: Choice) {
        if let Some(wizard) = &mut self.access.wizard {
            wizard.choice = Some(choice);
            wizard.another_way = choice == Choice::Other;
        }
    }

    pub fn choose_level(&mut self, level: &'static str) {
        if self.level_refusal(level).is_some() {
            return;
        }
        let number = self.next_access();
        if let Some(wizard) = &mut self.access.wizard
            && wizard.picked != Some(level)
        {
            wizard.picked = Some(level);
            wizard.forget_code();
            wizard.number = number;
        }
    }

    pub fn mcp_next(&mut self) {
        if self.mcp_out_of_reach() {
            return;
        }
        let level = self.mcp_level();
        if let Some(wizard) = &mut self.access.wizard {
            wizard.step = match wizard.step {
                Step::App if wizard.choice.is_some() => Step::Access,
                Step::Access if level.is_some() => Step::Connect,
                other => other,
            };
        }
    }

    pub fn mcp_back(&mut self) {
        if let Some(wizard) = &mut self.access.wizard {
            wizard.step = match wizard.step {
                Step::Connect => Step::Access,
                _ => Step::App,
            };
        }
    }

    /// A press on one of the steps. Only back: what comes next is asked for one by one.
    pub(crate) fn mcp_goes_back_to(&mut self, step: Step) {
        if let Some(wizard) = &mut self.access.wizard
            && (step == Step::App || wizard.step == Step::Connect && step == Step::Access)
        {
            wizard.step = step;
        }
    }

    pub fn toggle_another_way(&mut self) {
        if let Some(wizard) = &mut self.access.wizard {
            wizard.another_way = !wizard.another_way;
        }
    }

    /// Asks for a code at the chosen level. The press on "Get code" is the only thing that does.
    pub fn get_approval_code(&mut self) {
        let Some(level) = self.mcp_level() else {
            return;
        };
        if self.level_refusal(level).is_some() {
            return;
        }
        let Some(wizard) = &mut self.access.wizard else {
            return;
        };
        if wizard.getting {
            return;
        }
        wizard.forget_code();
        wizard.getting = true;
        // The level stays what the code was asked for, whatever can be given later.
        wizard.picked = Some(level);
        let number = wizard.number;
        self.ask_access(Ask::ApprovalCode { access: level }, Pending::Code(number));
    }

    pub(super) fn code_answered(&mut self, asked: u64, code: Option<Secret>) {
        let now = self.access.now;
        if let Some(wizard) = &mut self.access.wizard
            && wizard.number == asked
        {
            wizard.getting = false;
            match code {
                Some(code) => wizard.code = Some((code, now + access::LINK_LIFETIME)),
                None => wizard.failed = true,
            }
        }
    }

    /// True when a code's time has just run out.
    pub(super) fn code_tick(&mut self, now: Millis) -> bool {
        let Some(wizard) = &mut self.access.wizard else {
            return false;
        };
        let over = matches!(wizard.code, Some((_, until)) if until <= now);
        if over {
            wizard.code = None;
            wizard.expired = true;
        }
        over
    }

    /// Whether a code's time is running, so that the dialog changes every second.
    pub(super) fn code_runs(&self) -> bool {
        self.access
            .wizard
            .as_ref()
            .is_some_and(|wizard| wizard.code.is_some())
    }
}
