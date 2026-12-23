//! The card of the GitHub App's sign-in: the attempt that runs, and what became of it.

use talia_native_client::Refusal;
use talia_native_client::app_sign_in::{self, APP_NAME, Prompt};
use talia_native_client::time::Millis;

use super::{Main, UNREADABLE, lost};
use crate::app::notices::Notice;

/// How long the button says that the code was copied, as the web app's.
const COPIED_FOR: Millis = 1_500;

/// Where the attempt of this window stands.
#[derive(Debug, Default, PartialEq, Eq)]
pub enum Step {
    #[default]
    Idle,
    /// The server is asking GitHub for a code.
    Starting,
    /// The person has the code.
    Waiting(Prompt),
    Failed(String),
}

#[derive(Default)]
pub struct State {
    step: Step,
    /// Moves with every newer attempt, cancel, sign-out and leaving of the page: an answer of what
    /// was sent before changes nothing here.
    attempt: u64,
    /// Until when the copy button says "Copied".
    copied: Option<Millis>,
    /// The account was asked to be shown.
    revealed: bool,
}

impl State {
    /// Puts the card back as new. What was sent is not the card's any more.
    pub(super) fn leave(&mut self) {
        self.attempt += 1;
        self.step = Step::Idle;
        self.copied = None;
        self.revealed = false;
    }
}

impl Main {
    #[must_use]
    pub fn app_sign_in(&self) -> &Step {
        &self.trackers.sign_in.step
    }

    #[must_use]
    pub fn app_signed_in(&self) -> bool {
        app_sign_in::signed_in(self.server_config().settings())
    }

    #[must_use]
    pub fn app_code_copied(&self) -> bool {
        self.trackers.sign_in.copied.is_some()
    }

    #[must_use]
    pub fn app_account_shown(&self) -> bool {
        self.trackers.sign_in.revealed
    }

    pub fn show_app_account(&mut self, shown: bool) {
        self.trackers.sign_in.revealed = shown;
    }

    /// The code was put on the clipboard at `now`. Says when the button takes its word back.
    pub fn app_code_was_copied(&mut self, now: Millis) -> Millis {
        let until = now + COPIED_FOR;
        self.trackers.sign_in.copied = Some(until);
        until
    }

    /// Takes back a "Copied" whose time is over. True when there was one.
    pub(crate) fn expire_app_code_copied(&mut self, now: Millis) -> bool {
        let copied = &mut self.trackers.sign_in.copied;
        let over = copied.is_some_and(|until| until <= now);
        if over {
            *copied = None;
        }
        over
    }

    /// Asks the server for a code, then waits for the person to type it on GitHub.
    pub fn start_app_sign_in(&mut self) {
        let running = matches!(self.app_sign_in(), Step::Starting | Step::Waiting(_));
        if running || !self.may_write_tokens() {
            return;
        }
        let card = &mut self.trackers.sign_in;
        card.attempt += 1;
        card.step = Step::Starting;
        card.copied = None;
        let attempt = card.attempt;
        self.call(app_sign_in::start(), move |main, answer| {
            if main.trackers.sign_in.attempt != attempt {
                return;
            }
            let prompt = match answer {
                Ok(answer) => Prompt::read(&answer).ok_or_else(|| UNREADABLE.to_owned()),
                Err(refusal) => Err(failure(&refusal)),
            };
            match prompt {
                Ok(prompt) => {
                    main.trackers.sign_in.step = Step::Waiting(prompt);
                    main.wait_for_app_sign_in(attempt);
                }
                Err(why) => main.trackers.sign_in.step = Step::Failed(why),
            }
        });
    }

    fn wait_for_app_sign_in(&mut self, attempt: u64) {
        self.call(app_sign_in::wait(), move |main, answer| {
            let signed = answer.is_ok();
            if main.trackers.sign_in.attempt == attempt {
                main.trackers.sign_in.step = match answer {
                    Ok(_) => Step::Idle,
                    Err(refusal) => Step::Failed(failure(&refusal)),
                };
            }
            // A session that was saved is there, whoever owns the card by now.
            if signed {
                main.look_after_sign_in();
            }
        });
    }

    fn look_after_sign_in(&mut self) {
        self.read_settings_again();
        // A scan that is on its way may have looked before.
        if self.trackers.shown {
            self.scan_anew();
        }
    }

    pub fn cancel_app_sign_in(&mut self) {
        self.trackers.sign_in.leave();
        // Its answer says nothing: the card is idle whatever the server does.
        self.call(app_sign_in::cancel(), |_, _| {});
    }

    pub fn app_sign_out(&mut self) {
        if !self.may_write_tokens() {
            return;
        }
        self.trackers.sign_in.leave();
        let call = app_sign_in::sign_out(self.server_config().settings());
        self.call(call, |main, answer| {
            let words = match answer {
                Ok(settings) => {
                    main.settings_saved(settings);
                    if main.trackers.shown {
                        main.scan_anew();
                    }
                    return;
                }
                Err(refusal) if lost(&refusal) && !refusal.never_sent() => {
                    "No answer from the server: you may have been signed out.".to_owned()
                }
                Err(refusal) => {
                    let why = app_sign_in::why(&refusal);
                    format!("Could not sign out of {APP_NAME}: {why}")
                }
            };
            main.notify(Notice::error(words));
        });
    }
}

fn failure(refusal: &Refusal) -> String {
    if lost(refusal) && !refusal.never_sent() {
        "No answer from the server. Start again.".to_owned()
    } else {
        app_sign_in::why(refusal)
    }
}
