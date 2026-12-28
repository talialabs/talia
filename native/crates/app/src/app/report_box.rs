//! The report box in the window's corner: what is written there about talia goes to an agent, a
//! thread like any other, whose answer becomes the text of a public issue. The person reads and
//! changes that text and files it by a press ([`Main::file_report`]); nothing else in the app
//! calls that.
//!
//! What is written, and what was changed of a text, is kept as the drafts of threads are, so that
//! it is there after a restart. The reports on their way are the server's threads whose id says
//! so; how far each is, is read from its thread and from the server's note of what was filed.

use std::collections::HashSet;

use rune::{TextEdit, Tx, WakeKey};
use serde_json::{Value, json};
use talia_native_client::commits::refusal_words;
use talia_native_client::connection::State as Connection;
use talia_native_client::events::Failure;
use talia_native_client::fault_reports::{Public, asks_to_pair, refused, sent};
use talia_native_client::report_box::{
    self as rules, ALONE, Answer, Around, BUTTON, Checked, NoModel, NoWriter, Refused, THREAD,
    TITLE, WRITER, WRITING, Writer,
};
use talia_native_client::requests::Decision;
use talia_native_client::send::{Outgoing, with_sources};
use talia_native_client::thread::{Kind, RunStatus, ThreadFold, ThreadView};
use talia_native_client::threads::actions::archive;
use talia_native_client::threads::{self as start, Launch, Workspace};
use talia_native_client::time::{Millis, millis};
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Action, Call, Follow, NOT_REACHED, News, Refusal};
use talia_native_client::{catalog, limits, readable_error, retry, settings};

use super::fault_reports::Failure as NotFiled;
use super::model_picker::{Job, Offer};
use super::pages::Page;
use super::right::Surface;
use super::{App, Main};

/// The key of the field that a new report is written in.
pub(crate) const FIELD: &str = "report-words";
const OLD_SERVER: &str = "This server cannot write reports yet. Update it.";
const NO_TEXT: &str = "The agent ended without a text for the issue.";
/// The most letters of an agent's error that the box shows; the thread has all of it.
const ERROR: usize = 200;
const AGAIN: &str = "Go on, and end with the JSON block.";
const MAY_BE_SENT: &str =
    "The app closed before the server answered. This may have been sent already.";
pub(crate) const WAKE: WakeKey = WakeKey::new(263);
/// How long the typing rests before the server looks at the text.
const REST: Millis = 600;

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
    /// The server cannot write reports: what is written here waits for nothing.
    too_old: bool,
    /// The time as of the last tick, for what a server's answer sets off.
    now: Millis,
    /// Another one than the chosen writes the next report: the person pressed for that.
    instead: bool,
    /// The server knows no other way than Claude.
    only_claude: bool,
    /// Those that were asked without tools and wrote nothing: another one goes first.
    refused: Vec<String>,
}

/// Where the words come from that a model without tools writes a report of.
#[derive(Clone)]
enum From {
    Box(Box<Outgoing>),
    /// A report whose agent has stopped, by its thread. It goes when the new text is there.
    Stopped(String, Turn),
}

/// What the box says of who writes, before anything is sent.
pub(crate) enum Note {
    Says(String),
    /// It gets the words and nothing else.
    Alone(String),
    /// The chosen one is at its limit, and whether another one could write.
    Full(String, bool),
}

/// Why an agent stopped without a text.
pub(crate) struct Stopped {
    pub why: String,
    /// Another try can work.
    pub again: bool,
}

/// The newest turn of a thread and how it stands.
type Turn = Option<(String, RunStatus)>;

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
    /// The question has its answer, and the agent has yet to say more: the newest turn then.
    replied: Option<Turn>,
    /// What the agent asked to do and was told not to.
    declined: HashSet<String>,
    /// Its failed turn was sent again, and the new one has yet to begin.
    asked_again: bool,
    /// Why that did not go, for as long as this is the newest turn.
    not_asked: Option<(Turn, String)>,
    pub title: TextEdit,
    pub body: TextEdit,
    /// The text is there and is the person's: no answer of the agent changes it any more.
    has_text: bool,
    pub reply: TextEdit,
    /// An open issue that says the same.
    pub same: Option<u64>,
    checked: Option<Result<Checked, String>>,
    /// The exact text that `checked` is about.
    looked_at: Option<Public>,
    checking: bool,
    /// When the server is asked about what was typed.
    due: Option<Millis>,
    /// The text is another one than the server is looking at.
    stale: bool,
    pub filing: bool,
    failure: Option<NotFiled>,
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
            replied: None,
            declined: HashSet::new(),
            asked_again: false,
            not_asked: None,
            title: TextEdit::new(""),
            body: TextEdit::new(""),
            has_text: false,
            reply: TextEdit::new(""),
            same: None,
            checked: None,
            looked_at: None,
            checking: false,
            due: None,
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
    pub fn failure(&self) -> Option<&NotFiled> {
        self.failure.as_ref()
    }

    /// The address of its issue.
    #[must_use]
    pub fn issue(&self) -> Option<&str> {
        let noted = self.checked.as_ref().and_then(|it| it.as_ref().ok());
        { self.issue.as_deref() }.or_else(|| noted?.issue.as_deref())
    }

    /// The text as it stands was looked at, and nothing is in its way.
    #[must_use]
    pub fn may_go(&self) -> bool {
        !self.filing
            && !self.checking
            && self.due.is_none()
            && self.looked_at.as_ref() == Some(&self.public())
            && matches!(&self.checked, Some(Ok(checked)) if checked.may_go())
    }

    /// The message that the agent was given.
    fn prompt(&self) -> Option<&str> {
        let view = self.view.as_ref()?;
        view.items.iter().find_map(|item| match &item.kind {
            Kind::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
    }

    /// How many pictures and files the agent was given.
    fn attached(&self) -> usize {
        let items = self.view.iter().flat_map(|view| view.items.iter());
        { items }
            .find_map(|item| match &item.kind {
                Kind::User { attachments, .. } => Some(attachments.len()),
                _ => None,
            })
            .unwrap_or_default()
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

    fn turn(&self) -> Turn {
        let run = self.view.as_ref()?.runs.last()?;
        Some((run.id.clone(), run.status))
    }

    fn last_run(&self) -> Option<RunStatus> {
        self.turn().map(|(_, status)| status)
    }

    /// A model without tools wrote it: it has no thread.
    fn is_alone(&self) -> bool {
        self.thread.starts_with(ALONE)
    }

    fn runs(&self) -> bool {
        matches!(self.last_run(), Some(RunStatus::Held | RunStatus::Running))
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

    /// `machine` is where it was asked.
    fn take_checked(&mut self, answer: Result<Value, Refusal>, machine: &str) {
        self.checked = Some(match answer {
            Ok(answer) => rules::checked(&answer),
            Err(refusal) => Err(refused(&refusal, machine)),
        });
    }

    /// The error that ended its newest turn.
    fn error(&self) -> Option<&Failure> {
        match &retry::latest_failure(self.view.as_ref()?)?.kind {
            Kind::Error(failure) => Some(failure),
            _ => None,
        }
    }

    /// What its thread says went wrong, on one line.
    fn why_stopped(&self) -> String {
        let problem = self.view.as_ref().and_then(|view| view.problem.as_deref());
        let error = problem.or_else(|| Some(&*self.error()?.detail));
        let line = error.map(readable_error::line).unwrap_or_default();
        if line.is_empty() {
            return NO_TEXT.to_owned();
        }
        match line.char_indices().nth(ERROR) {
            Some((at, _)) => format!("The agent stopped: {}…", line[..at].trim_end()),
            None => format!("The agent stopped: {line}"),
        }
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
        if self.replied.is_some() {
            return Stage::Working;
        }
        if self.question.is_some() {
            return Stage::Asks;
        }
        if self.has_text {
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

    /// Why the last reply to its agent is back in the box.
    pub(crate) fn report_says(&self, report: &Report) -> Option<String> {
        let not_asked = report.not_asked.as_ref();
        let not_asked = not_asked.filter(|(turn, _)| *turn == report.turn());
        { not_asked.map(|(_, why)| why.clone()) }.or_else(|| self.field_says(&report.thread))
    }

    /// The account whose limit ended the newest turn of a report.
    fn report_refused(&self, report: &Report) -> Option<Refused> {
        let view = report.view.as_ref()?;
        let last = view.runs.last()?;
        let row = self.view.shell.thread(&report.thread);
        let limited = { row.and_then(|row| row.limited.as_ref()) }.filter(|it| it.run == last.id);
        let failure = report.error().filter(|failure| failure.limit);
        if !last.limited && limited.is_none() && failure.is_none() {
            return None;
        }
        let until = limited.and_then(|it| millis(it.reset_at.as_deref()?));
        Some(Refused {
            instance: row.map(|row| row.selection.instance_id.clone())?,
            at: last.completed,
            until: until.or_else(|| failure?.reset_at),
        })
    }

    /// What goes on with a report: the account it is on, or another one when that has no room.
    fn report_model(&self, report: &Report, now: Millis) -> Result<ModelSelection, NoModel> {
        let row = self.view.shell.thread(&report.thread);
        let own = row.map(|row| row.selection.clone());
        let refused = self.report_refused(report);
        rules::model(self.server_config().value(), own, refused.as_ref(), now)
    }

    /// The model that is chosen for reports of this server; none for any that has usage left.
    #[must_use]
    pub fn report_choice(&self) -> Option<ModelSelection> {
        settings::selection(&self.device().value(WRITER)[&self.machine])
    }

    /// The models that may write one, with the choice as it is shown.
    pub(crate) fn report_writers(&self) -> Offer {
        let chosen = self.report_choice();
        let catalog = self.writers(self.server_config(), Job::Writes, chosen.as_slice());
        Offer::new(catalog, chosen)
    }

    /// The model that writes for the choice: another of its account where that one writes no text.
    fn report_chosen(&self) -> Option<ModelSelection> {
        let kept = self.report_choice()?;
        let shown = self.report_writers().chosen;
        Some(shown.filter(|one| !one.model.is_empty()).unwrap_or(kept))
    }

    /// Keeps the choice for this server.
    pub fn choose_report_writer(&mut self, model: Option<&ModelSelection>) {
        let (machine, model) = (self.machine.clone(), model.map(catalog::selection));
        self.report_box.instead = false;
        self.change_preference(WRITER, move |kept| {
            let mut kept = kept.as_object().cloned().unwrap_or_default();
            match model {
                Some(model) => kept.insert(machine, model),
                None => kept.remove(&machine),
            };
            match kept.is_empty() {
                true => Value::Null,
                false => kept.into(),
            }
        });
    }

    #[must_use]
    pub fn has_report_button(&self) -> bool {
        self.device().value(BUTTON) != false
    }

    pub fn show_report_button(&mut self, on: bool) {
        self.keep_preference(BUTTON, if on { Value::Null } else { json!(false) });
    }

    /// Who writes the next report. `project` is where a Claude would read.
    fn report_writer(&self, project: &str, alone: bool, now: Millis) -> Result<Writer, NoWriter> {
        let config = self.server_config().value();
        let chosen = self.report_chosen().filter(|_| !self.report_box.instead);
        let configured = start::configured_model(config, project);
        rules::writer(
            config,
            chosen.as_ref(),
            configured,
            alone,
            &self.report_box.refused,
            now,
        )
    }

    /// What this server calls a provider or a model API.
    pub(crate) fn writer_name(&self, instance: &str) -> String {
        let api = self.generators().into_iter().find(|one| one.id == instance);
        let providers = settings::providers(self.server_config());
        let own = || providers.into_iter().find(|one| one.instance == instance);
        { api.map(|one| one.name()) }
            .or_else(|| own().map(|one| one.name))
            .unwrap_or_else(|| instance.to_owned())
    }

    /// What there is to say of who writes, if anything.
    pub(crate) fn report_note(&self, now: Millis) -> Option<Note> {
        let writer = |chosen: bool| {
            let config = self.server_config().value();
            let choice = self.report_chosen().filter(|_| chosen);
            let alone = !self.report_box.only_claude;
            let configured = start::configured_model(config, "");
            rules::writer(
                config,
                choice.as_ref(),
                configured,
                alone,
                &self.report_box.refused,
                now,
            )
        };
        match writer(!self.report_box.instead) {
            Ok(writer) if writer.alone => Some(Note::Alone(format!(
                "{} writes it from your words only. It does not see pictures, files or talia's \
                 source.",
                self.writer_name(&writer.model.instance_id)
            ))),
            Ok(writer) if self.report_box.instead => Some(Note::Says(format!(
                "{} writes this one.",
                self.writer_name(&writer.model.instance_id)
            ))),
            Ok(_) => None,
            Err(why @ NoWriter::Full(_)) => {
                Some(Note::Full(self.no_writer(&why, now), writer(false).is_ok()))
            }
            Err(_) => None,
        }
    }

    /// The person has another one write the next report than the one they chose.
    pub(crate) fn write_report_with_another(&mut self) {
        self.report_box.instead = true;
        self.report_box.error = None;
    }

    fn no_writer(&self, why: &NoWriter, now: Millis) -> String {
        let chosen = self.report_choice();
        let name = chosen.map(|one| self.writer_name(&one.instance_id));
        let name = name.unwrap_or_default();
        match why {
            NoWriter::Nothing => {
                "Nothing on this server can write a report. Settings, Reports says what can."
                    .to_owned()
            }
            NoWriter::NoRoom(opens) => no_room(*opens, now),
            NoWriter::Full(Some(until)) => format!(
                "{name} is at its usage limit. It resets {}.",
                limits::clock_time(*until, now)
            ),
            NoWriter::Full(None) => format!("{name} is at its usage limit."),
            NoWriter::Gone => format!(
                "{name} cannot write reports on this server now. Choose another one in Settings, \
                 Reports."
            ),
            NoWriter::OldServer => {
                format!("This server can have only Claude write reports, not {name}. Update it.")
            }
        }
    }

    /// Who goes on where no Claude can: one without tools that has room.
    fn report_stand_in(&self, now: Millis) -> Option<Writer> {
        let config = self.server_config().value();
        let alone = !self.report_box.only_claude;
        let writer =
            rules::writer(config, None, None, alone, &self.report_box.refused, now).ok()?;
        writer.alone.then_some(writer)
    }

    /// Why a report stopped, and whether "Try again" can help.
    pub(crate) fn report_stopped(&self, report: &Report, now: Millis) -> Stopped {
        let model = self.report_model(report, now);
        if let (Err(NoModel::NoRoom(_)), Some(other)) = (&model, self.report_stand_in(now)) {
            let why = format!(
                "No Claude account has room now. “Try again” has {} write it, from your words only.",
                self.writer_name(&other.model.instance_id)
            );
            return Stopped { why, again: true };
        }
        if let Err(NoModel::NoRoom(opens)) = model {
            let why = no_room(opens, now);
            return Stopped { why, again: false };
        }
        let why = match (self.report_refused(report), model) {
            (Some(refused), Ok(model)) if model.instance_id != refused.instance => {
                "The Claude account reached its usage limit. “Try again” goes on with another one."
                    .to_owned()
            }
            (Some(Refused { until: None, .. }), _) => {
                "The Claude account reached a limit and did not say until when.".to_owned()
            }
            (Some(_), _) => "The Claude account reached its usage limit.".to_owned(),
            (None, _) => report.why_stopped(),
        };
        Stopped { why, again: true }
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
        if self.report_box.error.is_none()
            && self.report_is_written()
            && self.may_have_arrived(WRITING)
        {
            self.report_box.error = Some(MAY_BE_SENT.to_owned());
        }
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
        if !self.report_is_written() {
            self.forget_doubt(WRITING);
        }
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
        self.forget_doubt(WRITING);
        // Kept on disk until the server has it.
        self.sending(WRITING, &message);
        self.report_box.field.replace_text("");
        self.drafts.remove(WRITING);
        self.report_box.error = None;
        self.report_box.open = false;
        self.report_box.starting.push(message.clone());
        self.call(rules::look(), move |main, answer| match answer {
            Ok(look) if look["repository"].is_string() => {
                main.report_box.too_old = false;
                main.report_box.only_claude = !rules::writes_alone(&look);
                main.place_report(message, around, look);
            }
            Ok(_) => {
                main.report_box.too_old = true;
                main.report_failed(&message, OLD_SERVER.to_owned());
            }
            Err(refusal) if rules::is_unknown_there(&refusal) => {
                main.report_box.too_old = true;
                main.report_failed(&message, OLD_SERVER.to_owned());
            }
            Err(refusal) => {
                let why = refused(&refusal, &main.environment);
                main.report_failed(&message, why);
            }
        });
    }

    /// Finds the folder the agent reads in: talia's source where the server has it.
    fn place_report(&mut self, message: Outgoing, mut around: Around, look: Value) {
        let source = rules::checkout(&self.view.shell.projects).map(|it| it.id.clone());
        around.source = source.is_some();
        // One without tools needs no folder.
        let now = self.report_box.now;
        let writer = self.report_writer(source.as_deref().unwrap_or_default(), true, now);
        if writer.is_ok_and(|one| one.alone) && !self.report_box.only_claude {
            self.launch_report(message, &around, &look, source.unwrap_or_default());
            return;
        }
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
        let now = self.report_box.now;
        let model = match self.report_writer(&project, !self.report_box.only_claude, now) {
            Ok(Writer { model, alone: true }) => {
                let unseen = message.pictures.len() + message.files.len();
                let prompt = rules::prompt_alone(&message.text, around, look, unseen);
                self.write_alone(From::Box(Box::new(message)), &model, prompt);
                return;
            }
            Ok(Writer { model, .. }) => model,
            Err(why) => {
                let why = self.no_writer(&why, now);
                self.report_failed(&message, why);
                return;
            }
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
            reuse: false,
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

    /// Has a model without tools write the text. There is no thread: what comes back is kept here
    /// as a text that the person changed is.
    fn write_alone(&mut self, from: From, model: &ModelSelection, prompt: String) {
        let writer = model.instance_id.clone();
        self.call(rules::write(model, &prompt), move |main, answer| {
            let said = match answer {
                Ok(said) => rules::written(&said, &prompt),
                Err(refusal) => Err(refusal_words(&refusal)),
            };
            let (public, same) = match said {
                Ok(written) => written,
                Err(why) => {
                    if !main.report_box.refused.contains(&writer) {
                        main.report_box.refused.push(writer);
                    }
                    return main.not_written(&from, why);
                }
            };
            main.report_box.refused.retain(|one| *one != writer);
            if !main.is_wanted(&from) {
                return;
            }
            let thread = format!("{ALONE}{}", main.uuid());
            let kept = format!("{}\n{}", public.title, public.body);
            main.keep_report_words(&rules::changed_key(&thread), kept);
            main.show_kept_reports();
            if let Some(one) = main.report_mut(&thread) {
                one.same = same;
            }
            main.report_box.instead = false;
            match &from {
                From::Box(message) => main.report_left(message),
                From::Stopped(old, _) => {
                    let shown = main.report_box.shown.as_deref() == Some(old);
                    // Words in the field of the thread itself: no press threw them away.
                    let typed = main.drafts.get(old).cloned();
                    main.put_report_away(old);
                    if let Some(typed) = typed {
                        main.drafts.insert(old.clone(), typed);
                    }
                    if shown {
                        main.report_box.shown = Some(thread.clone());
                    }
                }
            }
        });
    }

    /// Whether a text is still waited for: a report can be thrown away, or go on by itself.
    fn is_wanted(&mut self, from: &From) -> bool {
        match from {
            From::Box(_) => true,
            From::Stopped(thread, turn) => self
                .report_mut(thread)
                .is_some_and(|one| one.asked_again && one.turn() == *turn),
        }
    }

    fn not_written(&mut self, from: &From, why: String) {
        match from {
            From::Box(message) => self.report_failed(message, why),
            From::Stopped(thread, turn) => {
                if let Some(one) = self.report_mut(thread) {
                    one.replied = None;
                    one.asked_again = false;
                    one.not_asked = Some((turn.clone(), format!("Not written. {why}")));
                }
            }
        }
    }

    /// The words of a report that stopped go to a model without tools.
    fn write_stopped_alone(&mut self, thread: &str, model: ModelSelection) {
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        let asked = one.prompt();
        let Some(words) = asked.and_then(rules::words).map(str::to_owned) else {
            let why = "Not written. The words of this report could not be read.";
            one.not_asked = Some((one.turn(), why.to_owned()));
            return;
        };
        let around = Around {
            app: super::releases::built_as().map(str::to_owned),
            screen: { asked.and_then(rules::screen) }
                .unwrap_or("unknown")
                .to_owned(),
            source: false,
        };
        let unseen = one.attached();
        let turn = one.turn();
        one.replied = Some(turn.clone());
        one.asked_again = true;
        one.not_asked = None;
        let from = From::Stopped(thread.to_owned(), turn);
        self.call(rules::look(), move |main, answer| match answer {
            // The words go nowhere for a report that is gone.
            Ok(_) if !main.is_wanted(&from) => {}
            Ok(look) if rules::writes_alone(&look) => {
                let prompt = rules::prompt_alone(&words, &around, &look, unseen);
                main.write_alone(from, &model, prompt);
            }
            Ok(_) => {
                main.report_box.only_claude = true;
                main.not_written(&from, OLD_SERVER.to_owned());
            }
            Err(refusal) => {
                let why = refused(&refusal, &main.environment);
                main.not_written(&from, why);
            }
        });
    }

    /// The texts without a thread that this device keeps, also from before a restart.
    fn show_kept_reports(&mut self) {
        let kept: Vec<String> = { self.drafts.keys() }
            .filter_map(|key| rules::changed_thread(key))
            .filter(|thread| thread.starts_with(ALONE))
            .map(str::to_owned)
            .collect();
        for thread in kept {
            if self.report_mut(&thread).is_none() {
                let report = self.kept_report(&thread);
                self.report_box.all.push(report);
            }
            // No thread of it says that the connection is there.
            let unseen = |one: &mut Report| one.looked_at.is_none() && !one.checking;
            if self.report_mut(&thread).is_some_and(unseen) {
                self.check_report(&thread);
            }
        }
    }

    /// A report with the text of it that is kept here, if there is one.
    fn kept_report(&self, thread: &str) -> Report {
        let mut report = Report::new(thread);
        if let Some(changed) = self.drafts.get(&rules::changed_key(thread)) {
            let (title, body) = changed.split_once('\n').unwrap_or((changed, ""));
            // One that was emptied is written by the agent's answer again.
            if !body.trim().is_empty() || report.is_alone() {
                report.title.replace_text(title);
                report.body.replace_text(body);
                report.has_text = true;
            }
        }
        report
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
                    main.report_box.instead = false;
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
        let shell = &self.view.shell;
        // Before the server's own list is here, no report is missing from it.
        if !shell.loaded || shell.copied {
            return;
        }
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
        self.show_kept_reports();
        for thread in there {
            if !self.report_box.gone.contains(&thread) {
                self.follow_report(&thread);
                if let Some(one) = self.report_mut(&thread) {
                    one.listed = true;
                }
            }
        }
    }

    /// A reply that did not arrive is in the drafts again.
    fn take_replies_back(&mut self) {
        for one in &mut self.report_box.all {
            let words = self.drafts.get(&one.thread);
            // What a failed turn is sent again with is no draft: words there are of the thread's field.
            if let Some(words) = words.filter(|_| one.replied.is_some() && !one.asked_again) {
                one.reply.replace_text(words.clone());
                one.replied = None;
            }
        }
    }

    /// The time of a press.
    pub(crate) fn report_pressed(&mut self, now: Millis) {
        self.report_box.now = now;
    }

    /// Asks about what was typed once that rests. Returns when to come again.
    pub fn report_tick(&mut self, now: Millis) -> Option<Millis> {
        self.report_box.now = now;
        self.take_replies_back();
        let all = self.report_box.all.iter();
        let due = all.filter(|one| one.due.is_some_and(|due| due <= now));
        let due: Vec<String> = due.map(|one| one.thread.clone()).collect();
        for thread in due {
            self.check_report(&thread);
        }
        { self.report_box.all.iter() }
            .filter_map(|one| one.due)
            .min()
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
            let mut report = self.kept_report(thread);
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
        // The turn that had the reply is over; what it said, if anything, is taken in below.
        let turn = one.turn();
        if !one.runs() && one.replied.as_ref().is_some_and(|then| *then != turn) {
            one.replied = None;
            one.question = None;
            one.asked_again = false;
        }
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
        // A text of before a restart, or of before the server was paired again.
        let unseen = |one: &mut Report| one.has_text && one.looked_at.is_none() && !one.checking;
        if self.report_mut(thread).is_some_and(unseen) {
            self.check_report(thread);
        }
    }

    fn take_report_answer(&mut self, thread: &str, id: String, said: &str) {
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        one.taken = Some(id);
        one.replied = None;
        one.asked_again = false;
        // What is on the screen is what a press files.
        if one.has_text {
            return;
        }
        let answer = rules::answer(said, one.prompt().unwrap_or_default());
        one.question = None;
        match answer {
            Some(Answer::Text { public, same }) => {
                one.same = same;
                one.title.replace_text(public.title);
                one.body.replace_text(public.body);
                one.has_text = true;
                self.check_report(thread);
            }
            Some(Answer::Question(question)) => one.question = Some(question),
            None => {}
        }
    }

    /// The person changed the text of an issue. Returns when [`Main::report_tick`] is due.
    pub(crate) fn report_text_typed(&mut self, thread: &str, now: Millis) -> Option<Millis> {
        let one = self.report_mut(thread)?;
        one.failure = None;
        let due = now + REST;
        one.due = Some(due);
        for edit in [&mut one.title, &mut one.body] {
            if !edit.text.chars().all(rules::is_shown) {
                let shown = rules::shown(&edit.text);
                edit.amend_text(shown);
            }
        }
        let title = one.title.text.replace('\n', " ");
        let words = format!("{title}\n{}", one.body.text);
        self.keep_report_words(&rules::changed_key(thread), words);
        Some(due)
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
        one.due = None;
        if !one.has_text {
            return;
        }
        one.stale = one.checking;
        if std::mem::replace(&mut one.checking, true) {
            return;
        }
        let shown = one.public();
        let call = rules::check(thread, &shown);
        let thread = thread.to_owned();
        self.call(call, move |main, answer| {
            let machine = main.environment.clone();
            let Some(one) = main.report_mut(&thread) else {
                return;
            };
            one.checking = false;
            one.looked_at = Some(shown);
            one.take_checked(answer, &machine);
            if one.stale {
                main.check_report(&thread);
            }
        });
    }

    /// For scenes and tests: what the server says of the text as it is.
    pub fn show_checked(&mut self, thread: &str, answer: Result<Value, Refusal>) {
        let machine = self.environment.clone();
        if let Some(one) = self.report_mut(thread) {
            (one.checking, one.due) = (false, None);
            one.looked_at = Some(one.public());
            one.take_checked(answer, &machine);
        }
    }

    /// For scenes and tests: the thread of a report is this now.
    pub fn show_report_thread_of(&mut self, thread: &str, view: ThreadView) {
        if self.report_mut(thread).is_none() {
            self.report_box.all.push(Report::new(thread));
        }
        self.show_report_thread(thread, view);
    }

    /// For scenes and tests: what somebody types into the box.
    pub fn write_report(&mut self, words: &str) {
        self.report_box.field.replace_text(words);
        self.report_typed();
    }

    /// For tests: words that were left in the message field of this thread itself.
    pub fn keep_draft(&mut self, thread: &str, words: String) {
        self.keep_report_words(thread, words);
    }

    /// For tests: what [`Self::keep_draft`] left there.
    #[must_use]
    pub fn kept_draft(&self, thread: &str) -> Option<&str> {
        self.drafts.get(thread).map(String::as_str)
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
            let machine = main.environment.clone();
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
                Err(refusal) => Some((refused(&refusal, &machine), None)),
            };
            one.failure = failed.map(|(why, page)| NotFiled {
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
        self.forget_doubt(thread);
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
        let stopped = one.stage() == Stage::Stopped;
        let mut model = None;
        if stopped {
            let now = self.report_box.now;
            let Some(one) = self.report_box.all.iter().find(|one| one.thread == thread) else {
                return;
            };
            let chosen = match self.report_model(one, now) {
                Ok(chosen) => Some(chosen),
                Err(NoModel::NoRoom(_)) => {
                    // The box says who, or that there is nobody.
                    if let Some(other) = self.report_stand_in(now) {
                        self.write_stopped_alone(thread, other.model);
                    }
                    return;
                }
                Err(NoModel::NoClaude) => None,
            };
            let row = self.view.shell.thread(thread);
            let own = row.map(|row| &row.selection);
            let other = chosen.filter(|chosen| own.is_some_and(|own| own != chosen));
            model = other.map(|other| catalog::selection(&other));
            // The whole of what failed, with its pictures: another account has seen none of it.
            if let Some(failed) = one.view.as_ref().and_then(retry::failed) {
                self.ask_report_again(thread, &failed, model.as_ref());
                return;
            }
        }
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        one.not_asked = None;
        one.replied = Some(one.turn());
        one.reply.replace_text("");
        self.drafts.remove(thread);
        let message = Outgoing {
            id: self.new_id("command"),
            text,
            model,
            ..Outgoing::default()
        };
        self.sending(thread, &message);
        let thread = thread.to_owned();
        self.act(Action::Send { thread, message });
    }

    /// Sends the message of the failed turn once more, with `model` if another account goes on.
    fn ask_report_again(&mut self, thread: &str, failed: &retry::Failed, model: Option<&Value>) {
        let payload = retry::payload(&self.new_id("command"), thread, failed, model);
        let Some(one) = self.report_mut(thread) else {
            return;
        };
        one.replied = Some(one.turn());
        one.asked_again = true;
        one.not_asked = None;
        let thread = thread.to_owned();
        self.call(Call::command(payload), move |main, answer| {
            let Some(one) = main.report_mut(&thread) else {
                return;
            };
            if let Err(refusal) = answer {
                one.asked_again = false;
                one.replied = None;
                let why = refusal_words(&refusal);
                let why = if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                    format!("It is not known whether this was sent. {why}")
                } else {
                    format!("Not sent. {why}")
                };
                one.not_asked = Some((one.turn(), why));
            }
        });
    }

    /// The report is done with: its thread goes to the archive, where it can be found.
    pub fn put_report_away(&mut self, thread: &str) {
        let mut all = self.report_box.all.iter();
        let Some(at) = all.position(|one| one.thread == thread) else {
            return;
        };
        let report = self.report_box.all.remove(at);
        if report.is_alone() {
            // The server has nothing of it to put away.
            self.leave_report(report);
            return;
        }
        let runs = report.runs();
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
            // Its answer will not come; the thread says whether it went.
            if std::mem::take(&mut one.asked_again) {
                one.replied = None;
            }
            // The new connection is asked about it.
            one.looked_at = None;
            one.failure.take_if(|failure| asks_to_pair(&failure.why));
        }
        // It may be the pairing that was asked for.
        self.report_box.error.take_if(|why| asks_to_pair(why));
        for message in std::mem::take(&mut self.report_box.starting) {
            let why = "The connection was replaced before the server answered.";
            self.report_failed(&message, why.to_owned());
        }
        self.sync_reports();
    }
}

/// What is said when no account can write.
fn no_room(opens: Option<Millis>, now: Millis) -> String {
    let full = "No account on this server that can write reports has room now.";
    match opens {
        Some(at) => format!(
            "{full} The first one resets {}.",
            limits::clock_time(at, now)
        ),
        None => full.to_owned(),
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
                some || main.report_is_written() && !state.too_old,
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

    /// Returns when to come again.
    pub(super) fn report_tick(&mut self, now: Millis) -> Option<Millis> {
        let server = self.report_server();
        self.report_screen_of(server.as_deref())?.report_tick(now)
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

    /// What the button would show, of whichever server it is: for where there is no button.
    pub(crate) fn report_sign(&self) -> Sign {
        let all = self.all_screens().map(|(_, main)| main);
        // A server that has not answered yet is in no list.
        let all = all.chain(self.report_screen().map(|(_, main)| main));
        all.map(Main::report_sign).max().unwrap_or_default()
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
