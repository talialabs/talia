//! Linking this server with another machine and forgetting one, from the settings. The pairing
//! code lives in the open dialog only, and goes with it.

use std::collections::HashSet;

use rune::TextEdit;
use talia_native_client::NOT_REACHED;
use talia_native_client::commits::refusal_words;
use talia_native_client::linking;

use super::Main;
use super::notices::Notice;
use super::settings::Page;

/// An answer that comes sooner is the second press of a double click, which has not read the
/// question.
const DOUBLE_CLICK: f64 = 0.5;

/// Before this machine's name in the other one's list of clients (`LINK_CLIENT_NAME_PREFIX`,
/// a string of the wire).
const LISTED_AS: &str = "T3 Code · ";

#[derive(Default)]
pub struct State {
    pub form: Option<Form>,
    pub question: Option<Question>,
    /// Machines being forgotten.
    pub forgetting: HashSet<String>,
    /// Links sent and not answered: where to.
    sent: Vec<(u64, String)>,
    number: u64,
}

/// The dialog "Link another machine". No `Debug`: it holds the code.
pub struct Form {
    pub address: TextEdit,
    pub code: TextEdit,
    pub access: &'static str,
    pub busy: bool,
    /// The address the code was typed for.
    typed_for: String,
    number: u64,
}

impl Form {
    #[must_use]
    pub fn ready(&self) -> bool {
        !self.busy && !self.address.text.trim().is_empty() && !self.code.text.trim().is_empty()
    }
}

fn secret() -> TextEdit {
    TextEdit::new("").secure()
}

/// "Forget …?"
pub struct Question {
    pub environment_id: String,
    pub label: String,
    /// When its card came up, by the window's clock.
    shown: Option<f64>,
}

fn forget_unanswered(label: &str, alive: &str) -> Notice {
    Notice::warning(format!("No answer about forgetting {label}"))
        .text(format!("It may have been done. {alive}"))
        .stays()
}

impl Main {
    pub fn ask_link(&mut self) {
        self.handoff.link.number += 1;
        self.handoff.link.form = Some(Form {
            address: TextEdit::default(),
            code: secret(),
            access: linking::DEFAULT_ACCESS,
            busy: false,
            typed_for: String::new(),
            number: self.handoff.link.number,
        });
    }

    /// Not while the link is under way: its answer is waited for.
    pub fn close_link(&mut self) {
        if self
            .handoff
            .link
            .form
            .as_ref()
            .is_some_and(|form| !form.busy)
        {
            self.handoff.link.form = None;
        }
    }

    /// A code is for one machine: another address takes it away.
    pub fn link_address_changed(&mut self) {
        if let Some(form) = &mut self.handoff.link.form
            && form.typed_for != form.address.text.trim()
        {
            form.typed_for = form.address.text.trim().to_owned();
            if !form.code.text.is_empty() {
                form.code = secret();
            }
        }
    }

    pub fn pick_link_access(&mut self, access: &'static str) {
        if let Some(form) = &mut self.handoff.link.form {
            form.access = access;
        }
    }

    pub fn send_link(&mut self) {
        let Some(form) = &mut self.handoff.link.form else {
            return;
        };
        if !form.ready() {
            return;
        }
        // However the address got to be another: the code is for the one it was typed for.
        if form.typed_for != form.address.text.trim() {
            form.typed_for = form.address.text.trim().to_owned();
            form.code = secret();
            return;
        }
        // The code stays in its field until the server has taken it: a refused one is not pasted
        // a second time.
        let call = linking::link(&form.address.text, &form.code.text, form.access);
        form.busy = true;
        let number = form.number;
        let to = linking::destination(&form.address.text);
        self.handoff.link.sent.push((number, to.clone()));
        self.call(call, move |main, answer| {
            main.handoff.link.sent.retain(|one| one.0 != number);
            let open = { main.handoff.link.form.as_mut() }.filter(|form| form.number == number);
            match answer {
                Ok(link) => {
                    if open.is_some() {
                        main.handoff.link.form = None;
                    }
                    let label = link["label"].as_str().unwrap_or("the machine");
                    main.notify(Notice::success(format!("Linked {label}")));
                }
                Err(refusal) => {
                    if let Some(form) = open {
                        form.busy = false;
                    }
                    if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                        main.notify(main.link_unanswered(&to));
                    } else {
                        main.notify(
                            Notice::error("Could not link the environment")
                                .text(refusal_words(&refusal)),
                        );
                    }
                }
            }
            main.links_opened();
        });
    }

    pub fn ask_forget_machine(&mut self, environment_id: &str) {
        let Some(Ok(listed)) = &self.handoff.links else {
            return;
        };
        let Some(link) = listed
            .iter()
            .find(|one| one.environment_id == environment_id)
        else {
            return;
        };
        self.handoff.link.question = Some(Question {
            environment_id: link.environment_id.clone(),
            label: link.label.clone(),
            shown: None,
        });
    }

    pub fn keep_link(&mut self) {
        self.handoff.link.question = None;
    }

    pub fn forget_shown(&mut self, clock: f64) {
        if let Some(question) = &mut self.handoff.link.question {
            question.shown = Some(clock);
        }
    }

    /// The yes of the question about `environment_id`, once a double click would be over.
    pub fn forget(&mut self, environment_id: &str, clock: f64, double_click: f64) {
        let read = self.handoff.link.question.as_ref().is_some_and(|question| {
            question.environment_id == environment_id && { question.shown }
                .is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
        });
        if !read {
            return;
        }
        let Some(Question {
            environment_id,
            label,
            ..
        }) = self.handoff.link.question.take()
        else {
            return;
        };
        self.handoff.link.forgetting.insert(environment_id.clone());
        let alive = self.access_may_be_alive(&label);
        let call = linking::unlink(&environment_id);
        self.call(call, move |main, answer| {
            main.handoff.link.forgetting.remove(&environment_id);
            match answer {
                Ok(answer) if linking::left_there(&answer) => {
                    main.notify(
                        Notice::warning(format!("{label} did not answer"))
                            .text(alive)
                            .stays(),
                    );
                }
                Ok(_) => {}
                Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                    main.notify(forget_unanswered(&label, &alive));
                }
                Err(refusal) => {
                    main.notify(
                        Notice::error("Could not forget the link").text(refusal_words(&refusal)),
                    );
                }
            }
            main.links_opened();
        });
    }

    /// How `there` lists this machine, for when its session could not be ended.
    fn access_may_be_alive(&self, there: &str) -> String {
        let here = self.settings.config().value()["environment"]["label"].as_str();
        let listed = here.map_or_else(
            || "this machine".to_owned(),
            |here| format!("“{LISTED_AS}{here}”"),
        );
        format!(
            "Access there may still be alive: it is listed as {listed} in {there}'s Sharing & \
             access. Revoke it there."
        )
    }

    fn link_unanswered(&self, to: &str) -> Notice {
        let alive = self.access_may_be_alive(to);
        Notice::warning(format!("No answer about linking {to}"))
            .text(format!(
                "It may have been done. Look at the linked machines; if it is not among them: \
                 {alive}"
            ))
            .stays()
    }

    /// What to say of links sent and links being forgotten, which will not be answered.
    pub(super) fn links_unanswered(&self) -> Vec<Notice> {
        let sent = self.handoff.link.sent.iter();
        let mut said: Vec<_> = sent.map(|(_, to)| self.link_unanswered(to)).collect();
        for environment in &self.handoff.link.forgetting {
            let listed = self
                .handoff
                .links
                .as_ref()
                .and_then(|list| list.as_ref().ok());
            let label = listed
                .and_then(|list| list.iter().find(|one| one.environment_id == *environment))
                .map_or("the machine", |one| one.label.as_str());
            let alive = self.access_may_be_alive(label);
            said.push(forget_unanswered(label, &alive));
        }
        said
    }

    /// The dialogs go, and the code with them.
    pub(crate) fn drop_link_forms(&mut self) {
        self.handoff.link.form = None;
        self.handoff.link.question = None;
    }

    /// The thread on its way to this machine, if the app knows of one.
    #[must_use]
    pub fn moving_to(&self, environment_id: &str, label: &str) -> Option<&str> {
        let rows = self.view.shell.threads.iter();
        rows.filter(|row| {
            let under_way = row.handoff.as_deref().is_some_and(|one| {
                one.environment_id == environment_id
                    && matches!(one.state.as_str(), "pending" | "departing")
            });
            under_way
                || self
                    .handoff
                    .moving
                    .get(&row.id)
                    .is_some_and(|to| to == label)
        })
        .map(|row| row.title.as_str())
        .next()
    }

    /// The settings page was left: what was typed there goes.
    pub(super) fn links_left(&mut self) {
        if self.own_settings_page() != Some(Page::Links) {
            self.drop_link_forms();
        }
    }
}
