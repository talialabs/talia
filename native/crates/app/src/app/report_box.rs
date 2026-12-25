//! The report box in the window's corner: what is written there about talia goes to an agent, a
//! thread like any other, whose answer becomes the text of a public issue. The person reads and
//! changes that text and files it by a press ([`Main::file_report`]); nothing else in the app
//! calls that.
//!
//! What is written, and what was changed of a text, is kept as the drafts of threads are, so that
//! it is there after a restart. The reports on their way are the server's threads whose id says
//! so; how far each is, is read from its thread and from the server's note of what was filed.

use std::collections::HashSet;

use rune::{TextEdit, Tx};
use serde_json::{Value, json};
use talia_native_client::commits::refusal_words;
use talia_native_client::connection::State as Connection;
use talia_native_client::fault_reports::{Public, sent};
use talia_native_client::report_box::{
    self as rules, Answer, Around, Checked, THREAD, TITLE, WRITING,
};
use talia_native_client::requests::Decision;
use talia_native_client::send::{Outgoing, with_sources};
use talia_native_client::thread::{Kind, RunStatus, ThreadFold, ThreadView};
use talia_native_client::threads::actions::archive;
use talia_native_client::threads::{self as start, Launch, Workspace};
use talia_native_client::{Action, Call, Follow, News, Refusal};

use super::fault_reports::Failure;
use super::pages::Page;
use super::right::Surface;
use super::{App, Main};

/// The key of the field that a new report is written in.
pub(crate) const FIELD: &str = "report-words";
const OLD_SERVER: &str = "This server cannot write reports yet. Update it.";
const AGAIN: &str = "Go on, and end with the JSON block.";

#[derive(Default)]
pub struct State {
    open: bool,
    /// The report in the box; none is the field for a new one.
    shown: Option<String>,
    field: TextEdit,
    /// Those that were sent and have no thread yet.
    starting: Vec<Outgoing>,
    /// Why the last one did not start, or a file was not taken.
    error: Option<String>,
    all: Vec<Report>,
    /// Those that were put away, until the list says so too.
    gone: HashSet<String>,
}

pub struct Report {
    pub thread: String,
    fold: ThreadFold,
    view: Option<ThreadView>,
    following: Option<u64>,
    /// The list had it.
    listed: bool,
    /// The agent's answer that the text was made of, by its line in the thread.
    taken: Option<String>,
    question: Option<String>,
    /// The question has its answer, and the agent has yet to say more.
    replied: bool,
    /// What the agent asked to do and was told not to.
    declined: HashSet<String>,
    pub title: TextEdit,
    pub body: TextEdit,
    pub reply: TextEdit,
    /// An open issue that says the same.
    pub same: Option<u64>,
    checked: Option<Result<Checked, String>>,
    checking: bool,
    /// The text is another one than the server is looking at.
    stale: bool,
    pub filing: bool,
    failure: Option<Failure>,
    issue: Option<String>,
}

/// How far a report is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Working,
    /// The agent needs an answer.
    Asks,
    /// Its text can be read and filed.
    Ready,
    /// The agent ended without a text, or waits for something the box does not have.
    Stopped,
    Filed,
    /// It was sent, and GitHub did not say whether it took it.
    Unsure,
}

impl Stage {
    fn needs_you(self) -> bool {
        matches!(self, Self::Asks | Self::Ready | Self::Stopped)
    }
}

/// What the button in the corner shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sign {
    #[default]
    Quiet,
    Working,
    NeedsYou,
}

impl Report {
    fn new(thread: &str) -> Self {
        Self {
            thread: thread.to_owned(),
            fold: ThreadFold::new(thread),
            view: None,
            following: None,
            listed: false,
            taken: None,
            question: None,
            replied: false,
            declined: HashSet::new(),
            title: TextEdit::new(""),
            body: TextEdit::new(""),
            reply: TextEdit::new(""),
            same: None,
            checked: None,
            checking: false,
            stale: false,
            filing: false,
            failure: None,
            issue: None,
        }
    }

    #[must_use]
    pub fn public(&self) -> Public {
        Public {
            title: self.title.text.trim().to_owned(),
            body: self.body.text.clone(),
        }
    }

    #[must_use]
    pub fn checked(&self) -> Option<&Result<Checked, String>> {
        self.checked.as_ref()
    }

    #[must_use]
    pub fn question(&self) -> Option<&str> {
        self.question.as_deref()
    }

    #[must_use]
    pub fn failure(&self) -> Option<&Failure> {
        self.failure.as_ref()
    }

    /// The address of its issue.
    #[must_use]
    pub fn issue(&self) -> Option<&str> {
        let noted = self.checked.as_ref().and_then(|it| it.as_ref().ok());
        { self.issue.as_deref() }.or_else(|| noted?.issue.as_deref())
    }

    #[must_use]
    pub fn may_go(&self) -> bool {
        !self.filing && matches!(&self.checked, Some(Ok(checked)) if checked.may_go())
    }

    /// The message that the agent was given.
    fn prompt(&self) -> Option<&str> {
        let view = self.view.as_ref()?;
        view.items.iter().find_map(|item| match &item.kind {
            Kind::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
    }

    /// What it is called in the box: its title, or how the person's words begin.
    #[must_use]
    pub fn name(&self) -> String {
        let title = self.title.text.trim();
        let words = || self.prompt().and_then(rules::words);
        let name = if title.is_empty() {
            words().unwrap_or_default()
        } else {
            title
        };
        match name.lines().next().unwrap_or_default() {
            "" => "A report".to_owned(),
            line => line.to_owned(),
        }
    }

    fn last_run(&self) -> Option<RunStatus> {
        let runs = &self.view.as_ref()?.runs;
        runs.last().map(|run| run.status)
    }

    /// What the agent said last, once its turn is over, and the id of that line.
    fn said(&self) -> Option<(&str, &str)> {
        if self.last_run() != Some(RunStatus::Completed) {
            return None;
        }
        let items = &self.view.as_ref()?.items;
        items.iter().rev().find_map(|item| match &item.kind {
            Kind::Assistant {
                text,
                streaming: false,
            } => Some((&*item.id, &**text)),
            _ => None,
        })
    }

    #[must_use]
    pub fn stage(&self) -> Stage {
        if self.issue().is_some() {
            return Stage::Filed;
        }
        if matches!(&self.checked, Some(Ok(checked)) if checked.sent) {
            return Stage::Unsure;
        }
        // What the person changed is there before the thread has been read.
        if self.replied {
            return Stage::Working;
        }
        if self.question.is_some() {
            return Stage::Asks;
        }
        if !self.body.text.is_empty() {
            return Stage::Ready;
        }
        let Some(view) = self.view.as_ref().filter(|view| view.loaded) else {
            return match &self.view {
                Some(view) if view.problem.is_some() => Stage::Stopped,
                _ => Stage::Working,
            };
        };
        let waits = view.items.iter().any(|item| match &item.kind {
            Kind::Question(asked) => asked.waiting.pending && !asked.message,
            _ => false,
        });
        match self.last_run() {
            None | Some(RunStatus::Held | RunStatus::Running) if !waits => Stage::Working,
            _ => Stage::Stopped,
        }
    }
}

impl Main {
    #[must_use]
    pub fn report_box_open(&self) -> bool {
        self.report_box.open
    }

    #[must_use]
    pub fn report_shown(&self) -> Option<&Report> {
        let shown = self.report_box.shown.as_deref()?;
        self.report_box.all.iter().find(|one| one.thread == shown)
    }

    #[must_use]
    pub fn reports_under_way(&self) -> &[Report] {
        &self.report_box.all
    }

    /// How the words begin that have no thread yet.
    pub(crate) fn reports_starting(&self) -> impl Iterator<Item = &str> {
        let starting = self.report_box.starting.iter();
        starting.map(|one| one.text.lines().next().unwrap_or_default())
    }

    #[must_use]
    pub fn report_error(&self) -> Option<&str> {
        self.report_box.error.as_deref()
    }

    #[must_use]
    pub fn report_words(&self) -> &TextEdit {
        &self.report_box.field
    }

    pub(crate) fn report_words_mut(&mut self) -> &mut TextEdit {
        &mut self.report_box.field
    }

    pub(crate) fn report_mut(&mut self, thread: &str) -> Option<&mut Report> {
        let mut all = self.report_box.all.iter_mut();
        all.find(|one| one.thread == thread)
    }

    /// Something was written here that did not go.
    fn report_is_written(&self) -> bool {
        let words = self
            .drafts
            .get(WRITING)
            .is_some_and(|it| !it.trim().is_empty());
        words || !self.pictures_for(WRITING).is_empty() || !self.files_for(WRITING).is_empty()
    }

    #[must_use]
    pub fn report_can_be_sent(&self) -> bool {
        self.report_is_written() && self.files_ready_of(WRITING)
    }

    #[must_use]
    pub fn report_sign(&self) -> Sign {
        let state = &self.report_box;
        if state.error.is_some() || state.all.iter().any(|one| one.stage().needs_you()) {
            return Sign::NeedsYou;
        }
        let works = state.all.iter().any(|one| one.stage() == Stage::Working);
        if works || !state.starting.is_empty() {
            Sign::Working
        } else {
            Sign::Quiet
        }
    }

    pub(crate) fn open_report_box(&mut self) {
        let words = self.drafts.get(WRITING).cloned().unwrap_or_default();
        self.report_box.field.replace_text(words);
        self.report_box.open = true;
        // What waits for the person comes first, unless they were writing.
        let waits = self
            .report_box
            .all
            .iter()
            .find(|one| one.stage().needs_you());
        let waits = waits.map(|one| one.thread.clone());
        let writes = self.report_is_written() || self.report_box.error.is_some();
        self.show_report_of(waits.filter(|_| !writes));
    }

    /// Everything stays as it is; what was filed and seen is done with.
    pub fn close_report_box(&mut self) {
        self.report_box.open = false;
        self.report_box.error = None;
        let filed = self
            .report_shown()
            .filter(|one| one.stage() == Stage::Filed);
        if let Some(filed) = filed.map(|one| one.thread.clone()) {
            self.put_report_away(&filed);
        }
    }

    /// Shows one report, or the field for a new one.
    pub fn show_report_of(&mut self, thread: Option<String>) {
        self.report_box.shown.clone_from(&thread);
        if let Some(thread) = thread {
            // GitHub and the names the server knows may have changed since.
            self.check_report(&thread);
        }
    }

    /// The person wrote in the field for a new report.
    pub(crate) fn report_typed(&mut self) {
        let words = self.report_box.field.text.clone();
        self.report_box.error = None;
        self.keep_report_words(WRITING, words);
    }

    fn keep_report_words(&mut self, key: &str, words: String) {
        if words.is_empty() {
            self.drafts.remove(key);
        } else {
            self.drafts.insert(key.to_owned(), words);
        }
    }

    /// Takes pictures or files into the box; why one is not taken stands there too.
    pub(crate) fn attach_to_report<T>(&mut self, attach: impl FnOnce(&mut Self) -> T) -> T {
        let earlier = self.notice.take();
        let taken = attach(self);
        self.report_box.error = self.notice.take();
        self.notice = earlier;
        taken
    }

    /// Gives what is in the box to an agent. The box closes at once.
    pub fn send_report_box(&mut self) {
        self.renew_files_of(WRITING);
        if !self.report_can_be_sent() {
            return;
        }
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.report_box.error = Some("Not sent. Not connected.".to_owned());
            return;
        }
        let around = Around {
            app: super::releases::built_as().map(str::to_owned),
            screen: self.what_is_in_front(),
            source: false,
        };
        let message = Outgoing {
            id: self.new_id("message"),
            text: self.report_box.field.text.trim().to_owned(),
            pictures: self.field.take(WRITING),
            files: self.take_files(WRITING),
            ..Outgoing::default()
        };
        // Kept on disk until the server has it.
        self.sending(WRITING, &message);
        self.report_box.field.replace_text("");
        self.drafts.remove(WRITING);
        self.report_box.error = None;
        self.report_box.open = false;
        self.report_box.starting.push(message.clone());
        self.call(rules::look(), move |main, answer| match answer {
            Ok(look) if look["repository"].is_string() => main.place_report(message, around, look),
            Ok(_) => main.report_failed(&message, OLD_SERVER.to_owned()),
            Err(refusal) => main.report_failed(&message, refusal_words(&refusal)),
        });
    }

    /// Finds the folder the agent reads in: talia's source where the server has it.
    fn place_report(&mut self, message: Outgoing, mut around: Around, look: Value) {
        let source = rules::checkout(&self.view.shell.projects).map(|it| it.id.clone());
        around.source = source.is_some();
        if let Some(project) = source.or_else(|| self.scratch_project()) {
            self.launch_report(message, &around, &look, project);
            return;
        }
        let call = talia_native_client::starts::ensure_scratch();
        let call = Call::change("projects.ensureScratch", call);
        self.call(call, move |main, answer| match answer {
            Ok(answer) => match answer["projectId"].as_str() {
                Some(project) => main.launch_report(message, &around, &look, project.to_owned()),
                None => main.report_failed(&message, OLD_SERVER.to_owned()),
            },
            Err(refusal) => main.report_failed(&message, refusal_words(&refusal)),
        });
    }

    fn launch_report(&mut self, message: Outgoing, around: &Around, look: &Value, project: String) {
        let root = self.project(&project);
        let root = root.map(|it| it.workspace_root.clone()).unwrap_or_default();
        let defaults = start::defaults(self.server_config().value(), &project, &root, true);
        let Some(model) = defaults.model.or(defaults.first_model) else {
            self.report_failed(&message, "No agent is set up on this server.".to_owned());
            return;
        };
        let launch = Launch {
            thread: format!("{THREAD}{}", self.uuid()),
            message: message.id.clone(),
            project,
            text: rules::prompt(&message.text, around, look),
            model,
            // It reads. What asks for more is declined (`report_news`).
            access: "approval-required".to_owned(),
            workspace: Workspace::Checkout { branch: None },
            pictures: message.pictures.clone(),
            files: message.files.clone(),
            context: None,
            group: None,
        };
        if launch.pictures.is_empty() {
            self.start_report(message, &launch, json!([]));
            return;
        }
        let payload = start::persist(&launch.thread, &launch.message, &launch.pictures);
        let call = Call::change("assets.persistChatAttachments", payload);
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                let stored = with_sources(answer["attachments"].clone(), &launch.pictures);
                main.start_report(message, &launch, stored);
            }
            Err(refusal) => main.report_failed(&message, refusal_words(&refusal)),
        });
    }

    fn start_report(&mut self, message: Outgoing, launch: &Launch, attachments: Value) {
        let command = self.new_id("command");
        let mut payload = launch.payload(&command, TITLE, attachments);
        // The words of a report are not to become a title.
        payload["generateTitle"] = json!(false);
        let thread = launch.thread.clone();
        // Sent once: when the answer is lost, the list says whether the thread is there.
        let call = Call::change("orchestration.launchThread", payload);
        self.call(call, move |main, answer| {
            let there = main.view.shell.thread(&thread).is_some();
            match answer {
                Err(refusal) if !there => main.report_failed(&message, refusal_words(&refusal)),
                _ => {
                    main.report_left(&message);
                    main.follow_report(&thread);
                }
            }
        });
    }

    fn report_left(&mut self, message: &Outgoing) {
        self.sending_ended(WRITING, message);
        self.report_box.starting.retain(|one| one != message);
    }

    /// It did not start: everything is in the box again, and why.
    fn report_failed(&mut self, message: &Outgoing, why: String) {
        self.report_left(message);
        self.put_back(WRITING, message.text.clone());
        self.field.give_back(WRITING, message.pictures.clone());
        self.give_files_back(WRITING, message.files.clone());
        let words = self.drafts.get(WRITING).cloned().unwrap_or_default();
        self.report_box.field.replace_text(words);
        self.report_box.error = Some(format!("Not sent. {why}"));
    }

    /// What was in front when it was written, in talia's words and none of the person's.
    fn what_is_in_front(&self) -> String {
        if self.settings_page().is_some() {
            return "the settings".to_owned();
        }
        let page = match self.page() {
            Some(Page::Usage) => "the usage page",
            Some(Page::Issues) => "the list of issues",
            Some(Page::Pulls) => "the list of pull requests",
            Some(Page::Workflows) => "the list of workflows",
            Some(Page::NewTab) => "a new tab",
            None if self.new_draft().is_some() => "a new thread",
            None => match self.surface() {
                Some(Surface::Diff) => "a diff",
                Some(Surface::Terminal(_)) => "a terminal",
                Some(Surface::File(_) | Surface::Attachment { .. }) => "a file",
                Some(Surface::Files) => "the files of a thread",
                Some(Surface::Browser(_)) => "the browser",
                Some(Surface::PullRequest { .. }) => "a pull request",
                Some(Surface::Issue { .. }) => "an issue",
                Some(_) => "a panel of a thread",
                None => "a thread",
            },
        };
        match self.splits() {
            true => format!("{page}, beside other panes"),
            false => page.to_owned(),
        }
    }

    /// Follows the reports the list has, and lets go of those it does not have any more.
    pub(super) fn sync_reports(&mut self) {
        let rows = self.view.shell.threads.iter();
        let there: HashSet<String> = rows
            .filter(|row| rules::is_report(&row.id))
            .map(|row| row.id.clone())
            .collect();
        self.report_box.gone.retain(|one| there.contains(one));
        let all = &mut self.report_box.all;
        let left: Vec<Report> = all
            .extract_if(.., |one| one.listed && !there.contains(&one.thread))
            .collect();
        for one in left {
            self.leave_report(one);
        }
        for thread in there {
            if !self.report_box.gone.contains(&thread) {
                self.follow_report(&thread);
                if let Some(one) = self.report_mut(&thread) {
                    one.listed = true;
                }
            }
        }
        // A reply that did not arrive is in the drafts again.
        let mut all = std::mem::take(&mut self.report_box.all);
        for one in all.iter_mut().filter(|one| one.replied) {
            if let Some(words) = self.drafts.get(&one.thread) {
                one.reply.replace_text(words.clone());
                one.replied = false;
            }
        }
        self.report_box.all = all;
    }

    fn leave_report(&mut self, report: Report) {
        if let Some(number) = report.following {
            self.unfollow(number);
        }
        self.drafts.remove(&report.thread);
        self.drafts.remove(&rules::changed_key(&report.thread));
        if self.report_box.shown.as_ref() == Some(&report.thread) {
            self.report_box.shown = None;
        }
    }

    fn follow_report(&mut self, thread: &str) {
        if self.report_mut(thread).is_none() {
            let mut report = Report::new(thread);
            if let Some(changed) = self.drafts.get(&rules::changed_key(thread)) {
                let (title, body) = changed.split_once('\n').unwrap_or((changed, ""));
                report.title.replace_text(title);
                report.body.replace_text(body);
            }
            if let Some(reply) = self.drafts.get(thread) {
                report.reply.replace_text(reply.clone());
            }
            self.report_box.all.push(report);
        }
        if self
            .report_mut(thread)
            .is_none_or(|one| one.following.is_some())
        {
            return;
        }
        let payload = json!({
            "threadId": thread, "requestCompletionMarker": true, "acceptTextDeltas": true,
        });
        let follow = Follow::retrying("orchestration.subscribeThread", payload);
        let heard = thread.to_owned();
        let number = self.follow(follow, move |main, news| main.report_news(&heard, news));
        if let Some(one) = self.report_mut(thread) {
            one.following = Some(number);
        }
    }

    fn report_news(&mut self, thread: &str, news: News) {
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        match news {
            News::Again => {
                one.fold = ThreadFold::new(thread);
                one.declined.clear();
            }
            News::Values(values) => {
                if !super::forks::apply(&mut one.fold, values) {
                    // Something is missing: ask again from the start.
                    one.fold = ThreadFold::new(thread);
                    if let Some(number) = one.following.take() {
                        self.unfollow(number);
                    }
                    self.follow_report(thread);
                    return;
                }
                let view = one.fold.view();
                if view.loaded || view.problem.is_some() {
                    self.show_report_thread(thread, view);
                }
            }
            News::Ended(refusal) => {
                if let Some(refusal) = refusal.filter(|_| one.view.is_none()) {
                    one.fold.set_problem(refusal.text);
                    one.view = Some(one.fold.view());
                }
            }
        }
    }

    /// Takes in what the thread of a report says now.
    fn show_report_thread(&mut self, thread: &str, view: ThreadView) {
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        let asked: Vec<Action> = { view.items.iter() }
            .filter_map(|item| {
                let thread = thread.to_owned();
                match &item.kind {
                    Kind::Approval(it) if it.waiting.pending => Some(Action::Decide {
                        thread,
                        request: it.request.clone(),
                        decision: Decision::Decline,
                        feedback: None,
                    }),
                    // It asks in its answer, where the box shows it.
                    Kind::Question(it) if it.waiting.pending && it.message => {
                        Some(Action::Dismiss {
                            thread,
                            request: it.request.clone(),
                        })
                    }
                    _ => None,
                }
            })
            .collect();
        one.view = Some(view);
        let said = one
            .said()
            .filter(|(id, _)| one.taken.as_deref() != Some(id));
        let said = said.map(|(id, text)| (id.to_owned(), text.to_owned()));
        for action in asked {
            let (Action::Decide { request, .. } | Action::Dismiss { request, .. }) = &action else {
                continue;
            };
            let request = request.clone();
            if self
                .report_mut(thread)
                .is_some_and(|one| one.declined.insert(request))
            {
                self.act(action);
            }
        }
        if let Some((id, said)) = said {
            self.take_report_answer(thread, id, &said);
        }
    }

    fn take_report_answer(&mut self, thread: &str, id: String, said: &str) {
        let changed = self.drafts.contains_key(&rules::changed_key(thread));
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        let answer = rules::answer(said, one.prompt().unwrap_or_default());
        one.taken = Some(id);
        one.question = None;
        one.replied = false;
        match answer {
            Some(Answer::Text { public, same }) => {
                one.same = same;
                // What the person changed before a restart stays.
                if !changed {
                    one.title.replace_text(public.title);
                    one.body.replace_text(public.body);
                }
                self.check_report(thread);
            }
            Some(Answer::Question(question)) => one.question = Some(question),
            None => {}
        }
    }

    /// The person changed the text of an issue.
    pub(crate) fn report_text_typed(&mut self, thread: &str) {
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        one.failure = None;
        let title = one.title.text.replace('\n', " ");
        let words = format!("{title}\n{}", one.body.text);
        self.keep_report_words(&rules::changed_key(thread), words);
        self.check_report(thread);
    }

    pub(crate) fn report_reply_typed(&mut self, thread: &str) {
        let words = self.report_mut(thread).map(|one| one.reply.text.clone());
        self.keep_report_words(thread, words.unwrap_or_default());
    }

    /// Asks the server what is private in the text. One question at a time: what was changed in
    /// between is asked about after its answer.
    fn check_report(&mut self, thread: &str) {
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        if one.body.text.is_empty() {
            return;
        }
        one.stale = one.checking;
        if std::mem::replace(&mut one.checking, true) {
            return;
        }
        let call = rules::check(thread, &one.public());
        let thread = thread.to_owned();
        self.call(call, move |main, answer| {
            let Some(one) = main.report_mut(&thread) else {
                return;
            };
            one.checking = false;
            let stale = one.stale;
            main.show_checked(&thread, answer);
            if stale {
                main.check_report(&thread);
            }
        });
    }

    /// Takes in what the server says of a text. Scenes give their own.
    pub fn show_checked(&mut self, thread: &str, answer: Result<Value, Refusal>) {
        if let Some(one) = self.report_mut(thread) {
            one.checked = Some(match answer {
                Ok(answer) => rules::checked(&answer),
                Err(refusal) => Err(refusal_words(&refusal)),
            });
        }
    }

    /// For scenes: a report whose thread is this.
    pub fn show_report_thread_of(&mut self, thread: &str, view: ThreadView) {
        self.report_box.all.push(Report::new(thread));
        self.show_report_thread(thread, view);
    }

    /// For scenes and tests: what somebody types into the box.
    pub fn write_report(&mut self, words: &str) {
        self.report_box.field.replace_text(words);
        self.report_typed();
    }

    /// For scenes: why the last report did not start.
    pub fn show_report_error(&mut self, why: &str) {
        self.report_box.error = Some(why.to_owned());
    }

    /// Files the issue whose exact text is in view. A press of a person, and only that, gets here.
    pub fn file_report(&mut self, thread: &str) {
        let in_view = self.report_box.open && self.report_box.shown.as_deref() == Some(thread);
        let Some(one) = self
            .report_mut(thread)
            .filter(|one| in_view && one.may_go())
        else {
            return;
        };
        one.filing = true;
        one.failure = None;
        let call = rules::send(thread, &one.public());
        let thread = thread.to_owned();
        self.call(call, move |main, answer| {
            let Some(one) = main.report_mut(&thread) else {
                return;
            };
            one.filing = false;
            let failed = match answer {
                Ok(answer) => match sent(&answer) {
                    Ok(issue) => {
                        one.issue = issue.filter(|it| it.starts_with("https://"));
                        None
                    }
                    Err(failed) => Some(failed),
                },
                Err(refusal) => Some((refusal_words(&refusal), None)),
            };
            one.failure = failed.map(|(why, page)| Failure {
                id: thread.clone(),
                why,
                page,
            });
            // Whether it arrived, the server says.
            main.check_report(&thread);
        });
    }

    /// Answers the agent's question, or asks it to try again when it ended without a text.
    pub fn answer_report(&mut self, thread: &str) {
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        let text = match one.stage() {
            Stage::Asks => one.reply.text.trim().to_owned(),
            Stage::Stopped => AGAIN.to_owned(),
            _ => return,
        };
        if text.is_empty() {
            return;
        }
        one.replied = true;
        one.reply.replace_text("");
        self.drafts.remove(thread);
        let message = Outgoing {
            id: self.new_id("command"),
            text,
            ..Outgoing::default()
        };
        self.sending(thread, &message);
        let thread = thread.to_owned();
        self.act(Action::Send { thread, message });
    }

    /// The report is done with: its thread goes to the archive, where it can be found.
    pub fn put_report_away(&mut self, thread: &str) {
        let mut all = self.report_box.all.iter();
        let Some(at) = all.position(|one| one.thread == thread) else {
            return;
        };
        let report = self.report_box.all.remove(at);
        let runs = matches!(
            report.last_run(),
            Some(RunStatus::Held | RunStatus::Running)
        );
        let kept = self.drafts.get(&rules::changed_key(thread)).cloned();
        self.leave_report(report);
        self.report_box.gone.insert(thread.to_owned());
        if runs {
            self.act(Action::Stop {
                thread: thread.to_owned(),
            });
        }
        let payload = archive(&self.new_id("command"), thread);
        let call = Call::change("orchestration.dispatchCommand", payload);
        let thread = thread.to_owned();
        self.call(call, move |main, answer| {
            if answer.is_err() {
                // It is there again, as it was.
                if let Some(kept) = kept {
                    main.drafts.insert(rules::changed_key(&thread), kept);
                }
                main.report_box.gone.remove(&thread);
                main.sync_reports();
            }
        });
    }

    /// The box of a screen this one takes the place of. What was on its way goes back into it.
    pub(super) fn take_over_reports(&mut self, old: State) {
        self.report_box = old;
        for one in &mut self.report_box.all {
            one.following = None;
            (one.checking, one.stale, one.filing) = (false, false, false);
        }
        for message in std::mem::take(&mut self.report_box.starting) {
            let why = "The connection was replaced before the server answered.";
            self.report_failed(&message, why.to_owned());
        }
        self.sync_reports();
    }
}

impl App {
    /// The server whose box it is and its screen: where it is open, then where something waits, is
    /// on its way or is written, then the one with the keyboard. A server has no id before it has
    /// answered; then it is the only one.
    pub(crate) fn report_screen(&self) -> Option<(Option<&str>, &Main)> {
        let rank = |main: &Main| {
            let state = &main.report_box;
            let some = !state.all.is_empty() || !state.starting.is_empty();
            (
                state.open,
                main.report_sign(),
                some || main.report_is_written(),
            )
        };
        let mut best = None;
        for (server, main) in self.all_screens() {
            let one = rank(main);
            if best.is_none_or(|(_, _, before)| one > before) {
                best = Some((server, main, one));
            }
        }
        match best {
            Some((server, main, _)) => Some((Some(server), main)),
            None => self.front_main().map(|main| (None, main)),
        }
    }

    /// The server of the box, to find its screen again later.
    pub(crate) fn report_server(&self) -> Option<String> {
        self.report_screen()?.0.map(str::to_owned)
    }

    pub(crate) fn report_screen_of(&mut self, server: Option<&str>) -> Option<&mut Main> {
        match server {
            Some(server) => self.screen_of_mut(server),
            None => self.main_mut(),
        }
    }

    /// A report of the server whose box is drawn, for its fields.
    pub(crate) fn report_of(&mut self, thread: &str) -> Option<&mut Report> {
        let server = self.report_server();
        crate::pane_view::routed();
        self.report_screen_of(server.as_deref())?.report_mut(thread)
    }

    /// Opens the box, or closes it.
    pub(crate) fn toggle_report_box(&mut self, tx: &mut Tx) {
        let server = self.report_server();
        let Some(main) = self.report_screen_of(server.as_deref()) else {
            return;
        };
        if main.report_box_open() {
            main.close_report_box();
        } else {
            self.show_report_box(tx);
        }
    }

    /// Opens the box, wherever one is in the app.
    pub(crate) fn show_report_box(&mut self, tx: &mut Tx) {
        let server = self.report_server();
        let Some(main) = self.report_screen_of(server.as_deref()) else {
            return;
        };
        if !main.report_box_open() {
            main.open_report_box();
        }
        if main.report_shown().is_none() {
            tx.focus(FIELD, false);
        }
    }
}
