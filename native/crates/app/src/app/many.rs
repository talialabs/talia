//! One message to several models at once: which are chosen for the new thread being written, the
//! threads that one press starts, and what comes back of those that did not start
//! (`useMultipleModelSend.ts`, `startFanoutThread`). The new thread itself stays one.
//!
//! Every launch goes once. One that the server may have is remembered, and the same words go to
//! that model again only after the user allows it.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};
use talia_native_client::commits::refusal_words;
use talia_native_client::connection::State as Connection;
use talia_native_client::many::{self, Toggled};
use talia_native_client::places::files::File;
use talia_native_client::send::Picture;
use talia_native_client::threads::{self as start, Launch, Workspace};
use talia_native_client::unsent::{Message, Unsent};
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::Main;
use super::notices::Notice;
use super::threads::Stage;

const BLOCKED: &str =
    "The previous request may have started. Open its thread to check before sending again.";
const STILL_IN_USE: &str =
    "Return to the original draft and send or clear its current prompt before restoring.";
/// A button of a question does not answer sooner than this after it opened.
const DOUBLE_CLICK: f64 = 0.5;

#[derive(Default)]
pub struct State {
    /// The presses whose threads are not all answered.
    rounds: Vec<Round>,
    /// Those whose words wait in a message for "Restore prompt".
    held: Vec<Round>,
    doubted: Vec<Doubted>,
    asking: Option<Asking>,
    /// The number of the last press from each new thread.
    latest: HashMap<String, u64>,
    count: u64,
}

/// One press.
struct Round {
    number: u64,
    /// The new thread the words were written in.
    draft: String,
    kept: Message,
    /// The models as they were chosen then.
    chosen: Vec<ModelSelection>,
    waiting: Vec<Target>,
    failed: Vec<ModelSelection>,
    started: usize,
    /// The message that offers it back, while it is held for the field.
    notice: u64,
}

struct Target {
    thread: String,
    model: ModelSelection,
    /// The launch has gone; until then the server takes the pictures.
    sent: bool,
}

/// What a launch was of: the same again could make a second thread.
#[derive(PartialEq, Eq)]
struct Key {
    draft: String,
    instance: String,
    model: String,
    text: String,
}

struct Doubted {
    number: u64,
    key: Key,
    /// The thread it may have started.
    thread: String,
}

/// "Allow retry" is asking.
struct Asking {
    doubted: u64,
    /// The message whose button asked.
    notice: u64,
    shown: Option<f64>,
}

/// What every thread of a press shares.
struct Shared {
    title: String,
    text: String,
    project: String,
    access: &'static str,
    workspace: Workspace,
    context: Option<Value>,
    group: Option<talia_native_client::thread_groups::Group>,
    pictures: Vec<Picture>,
    files: Vec<File>,
}

impl Main {
    /// The open thread is a new one, and the server can start several at once from it.
    #[must_use]
    pub fn offers_several(&self) -> bool {
        let writing = self
            .new_draft()
            .is_some_and(|draft| draft.stage == Stage::Writing);
        writing && self.menu_of().is_none() && many::offered(self.server_config().value())
    }

    /// The models of the open new thread, while its message goes to several.
    #[must_use]
    pub fn several_models(&self) -> Option<&[ModelSelection]> {
        self.several_of(self.thread_id()?)
    }

    pub(crate) fn several_of(&self, thread: &str) -> Option<&[ModelSelection]> {
        self.threads.several(thread)
    }

    pub(crate) fn several_has(&self, instance: &str, slug: &str) -> Option<bool> {
        let several = self.several_models().filter(|_| self.menu_of().is_none())?;
        let mut models = several.iter();
        Some(models.any(|one| one.instance_id == instance && one.model == slug))
    }

    /// Shift and a model: it is added to those the message goes to, or taken from them.
    pub fn toggle_model(&mut self, instance: &str, slug: &str) {
        if !self.offers_several() {
            return;
        }
        let Some(one) = self.selection().map(Cow::into_owned) else {
            return;
        };
        let toggled = many::toggle(self.several_models(), &one, instance, slug);
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let several = match toggled {
            Toggled::Several(several) => Some(several),
            Toggled::One(mut left) => {
                // One model is left: it is the model again, as if it had been chosen.
                if left.instance_id == one.instance_id && left.model == one.model {
                    left = one;
                } else {
                    left.options.clear();
                }
                self.field.chosen.entry(thread.clone()).or_default().model = Some(left);
                None
            }
        };
        if let Some(draft) = self.threads.draft_mut(&thread) {
            draft.several = several;
        }
    }

    /// One model again, as a plain choice in the list makes it.
    pub(crate) fn leave_several(&mut self) {
        if let Some(draft) = self.open_draft_mut() {
            draft.several = None;
        }
    }

    /// The name of a model, as short as it is known.
    pub(crate) fn model_name<'a>(&'a self, selection: &'a ModelSelection) -> &'a str {
        if let Some(model) = self.drawn_catalog().model(selection) {
            return &model.short;
        }
        let entry = self.drawn_accounts().provider(&selection.instance_id);
        let listed = entry.and_then(|entry| entry.listed(&selection.model));
        listed.map_or(&selection.model, |model| {
            model.short.as_deref().unwrap_or(&model.name)
        })
    }

    /// Starts one thread for each of the chosen models with what is in the message field.
    pub(super) fn launch_several(&mut self) {
        let Some(draft) = self.new_draft().filter(|one| one.stage == Stage::Writing) else {
            return;
        };
        let Some(chosen) = draft.several.clone() else {
            return;
        };
        let (id, project) = (draft.row.id.clone(), draft.row.project_id.clone());
        let repo = !draft.has_no_project() && draft.refs.as_ref().is_none_or(|refs| refs.is_repo);
        let base = draft.base().map(|one| one.name.clone());
        let workspace = talia_native_client::starts::strategy(
            true,
            None,
            base.as_deref(),
            repo,
            draft.from_origin(),
        );
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.notice = Some("Not sent. Not connected.".into());
            return;
        }
        if !many::offered(self.server_config().value()) {
            self.notice = Some("Update this server before starting multiple models.".into());
            return;
        }
        let workspace = workspace.filter(|_| repo && !chosen.is_empty());
        let Some(workspace) = workspace else {
            let said = "Multiple models need a new thread in a Git project. Each gets its own \
                        worktree.";
            self.notify(Notice::warning("Choose models and a base branch").text(said));
            return;
        };
        let targets = many::submitted(&chosen, self.selection().as_deref());
        let config = self.project_config(&project);
        let targets: Result<Vec<_>, _> = targets
            .iter()
            .map(|one| many::target(config.value(), one))
            .collect();
        let targets = match targets {
            Ok(targets) => targets,
            Err(why) => {
                self.notice = Some(why);
                return;
            }
        };
        if !self.knows_access(&id) {
            self.notice = Some(super::threads::ACCESS_UNKNOWN.into());
            return;
        }
        let Some(access) = self.access() else {
            return;
        };
        // The project's own commands set every one of the worktrees up.
        if self.asks_commands_first(&id, &project, None) {
            return;
        }
        let written = self.draft_words();
        let text = many::words(&written);
        let context = self.message_context(&id, &text);
        let pictures = self.field.take(&id);
        let files = self.take_files(&id);
        let shared = Shared {
            title: title(&written, &pictures, &files),
            text,
            project,
            access,
            group: self.draft_group(&id),
            workspace,
            context,
            pictures: pictures.clone(),
            files: files.clone(),
        };
        // Another `TextEdit` would lose the keyboard's focus.
        self.leave_quotes();
        self.draft.replace_text("");
        self.notice = None;
        self.doubts.remove(&id);
        self.forget_gone_draft(&id);
        self.threads.menu = None;
        self.many.count += 1;
        let number = self.many.count;
        self.many.latest.insert(id.clone(), number);
        let kept = Message {
            text: written,
            pictures,
            files,
        };
        let mut round = Round {
            number,
            draft: id.clone(),
            kept,
            chosen,
            waiting: Vec::new(),
            failed: Vec::new(),
            started: 0,
            notice: 0,
        };
        let mut blocked = Vec::new();
        let mut launches = Vec::new();
        for model in targets {
            let key = Key {
                draft: id.clone(),
                instance: model.instance_id.clone(),
                model: model.model.clone(),
                text: shared.text.clone(),
            };
            let doubted = self.many.doubted.iter().find(|one| one.key == key);
            if let Some(doubted) = doubted {
                blocked.push((doubted.number, doubted.thread.clone(), model.model.clone()));
                round.failed.push(model);
                continue;
            }
            let thread = self.new_id("thread");
            round.waiting.push(Target {
                thread: thread.clone(),
                model: model.clone(),
                sent: false,
            });
            launches.push((thread, model));
        }
        self.many.rounds.push(round);
        for (doubted, thread, model) in blocked {
            self.say_doubted(doubted, &thread, &model, BLOCKED);
        }
        for (thread, model) in launches {
            self.launch_one(number, thread, model, &shared);
        }
        self.finish_round(number);
    }

    /// Sends the pictures of one thread, if it has any, and then its launch.
    fn launch_one(&mut self, round: u64, thread: String, model: ModelSelection, shared: &Shared) {
        let launch = Launch {
            message: self.new_id("message"),
            thread,
            project: shared.project.clone(),
            text: shared.text.clone(),
            model,
            access: shared.access.to_owned(),
            workspace: shared.workspace.clone(),
            pictures: shared.pictures.clone(),
            files: shared.files.clone(),
            context: shared.context.clone(),
            group: shared.group.clone(),
            reuse: false,
        };
        let title = shared.title.clone();
        if shared.pictures.is_empty() {
            self.send_one(round, launch, &title, json!([]));
            return;
        }
        let payload = start::persist(&launch.thread, &launch.message, &shared.pictures);
        let call = Call::change("assets.persistChatAttachments", payload);
        let pictures = shared.pictures.clone();
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                let stored = answer["attachments"].clone();
                let stored = talia_native_client::send::with_sources(stored, &pictures);
                main.send_one(round, launch, &title, stored);
            }
            // The launch never went, so nothing can have been started.
            Err(refusal) => {
                main.one_failed(round, &launch.thread, &refusal_words(&refusal), false);
            }
        });
    }

    fn send_one(&mut self, round: u64, launch: Launch, title: &str, attachments: Value) {
        let command = self.new_id("command");
        let thread = launch.thread.clone();
        let target = self.round_target(round, &thread);
        let Some(target) = target else {
            return;
        };
        target.sent = true;
        let payload = launch.payload(&command, title, attachments);
        // Sent once: after a broken connection the user says whether it goes again.
        let call = Call::change("orchestration.launchThread", payload);
        self.call(call, move |main, answer| {
            main.one_answered(round, &thread, answer);
        });
    }

    fn round_target(&mut self, round: u64, thread: &str) -> Option<&mut Target> {
        let round = self
            .many
            .rounds
            .iter_mut()
            .find(|one| one.number == round)?;
        round.waiting.iter_mut().find(|one| one.thread == thread)
    }

    fn one_answered(&mut self, round: u64, thread: &str, answer: Result<Value, Refusal>) {
        let refusal = match answer {
            Ok(_) => None,
            // The answer was lost, and the list shows the thread.
            Err(refusal)
                if refusal.tag == NOT_REACHED
                    && !refusal.never_sent()
                    && self.view.shell.thread(thread).is_some() =>
            {
                None
            }
            Err(refusal) => Some(refusal),
        };
        match refusal {
            Some(refusal) => {
                let why = refusal_words(&refusal);
                self.one_failed(round, thread, &why, !refusal.never_sent());
            }
            None => {
                let started = self.many.rounds.iter_mut().find(|one| one.number == round);
                if let Some(round) = started {
                    round.waiting.retain(|one| one.thread != thread);
                    round.started += 1;
                }
                self.finish_round(round);
            }
        }
    }

    /// Says which model did not start. `may_run`: the server may have the thread all the same.
    fn one_failed(&mut self, number: u64, thread: &str, why: &str, may_run: bool) {
        let why = if why.is_empty() {
            "Failed to send message."
        } else {
            why
        };
        let Some(round) = self.many.rounds.iter_mut().find(|one| one.number == number) else {
            return;
        };
        let Some(at) = round.waiting.iter().position(|one| one.thread == thread) else {
            return;
        };
        let model = round.waiting.remove(at).model;
        round.failed.push(model.clone());
        if may_run {
            let key = Key {
                draft: round.draft.clone(),
                instance: model.instance_id,
                model: model.model.clone(),
                text: many::words(&round.kept.text),
            };
            self.many.count += 1;
            let doubted = self.many.count;
            self.many.doubted.push(Doubted {
                number: doubted,
                key,
                thread: thread.to_owned(),
            });
            self.say_doubted(doubted, thread, &model.model, why);
        } else {
            let title = format!("Could not start {}", model.model);
            self.notify(Notice::error(title).text(why));
        }
        self.finish_round(number);
    }

    fn say_doubted(&mut self, doubted: u64, thread: &str, model: &str, why: &str) {
        let thread = thread.to_owned();
        let notice = Notice::error(format!("Could not start {model}"))
            .text(why)
            .stays()
            .keeping("Allow retry", move |main, notice| {
                main.ask_retry(doubted, notice);
            })
            // Its question is drawn for the server on the window only.
            .kept_goes()
            .keeping("Open thread", move |main, _| main.open_started(&thread))
            .kept_goes();
        self.notify(notice);
    }

    fn open_started(&mut self, thread: &str) {
        if self.view.shell.thread(thread).is_some() {
            self.open_thread(thread);
        } else {
            self.notify(Notice::info("That thread is not in the list."));
        }
    }

    /// The press is done with when every thread of it is answered.
    fn finish_round(&mut self, number: u64) {
        let mut rounds = self.many.rounds.iter();
        let Some(at) = rounds.position(|one| one.number == number) else {
            return;
        };
        if !self.many.rounds[at].waiting.is_empty() {
            return;
        }
        let round = self.many.rounds.remove(at);
        if round.started > 0 {
            let count = round.started;
            let threads = if count == 1 { "thread" } else { "threads" };
            let title = format!("Started {count} {threads} in background");
            self.notify(Notice::success(title));
        }
        if round.failed.is_empty() {
            return;
        }
        // Straight back into the field, if it is as the press left it.
        let draft = &round.draft;
        let untouched = self.pane_of(draft).is_some()
            && self.many.latest.get(draft) == Some(&round.number)
            && self.several_of(draft) == Some(round.chosen.as_slice())
            && self.field_is_empty(draft);
        if untouched {
            self.restore_round(round);
            return;
        }
        let number = round.number;
        self.many.held.push(round);
        self.say_held(number);
    }

    fn say_held(&mut self, number: u64) {
        let notice = Notice::error(HELD)
            .text("Your newer draft is unchanged. Restore the failed prompt when this composer is empty.")
            .stays()
            .keeping("Restore prompt", move |main, notice| {
                main.restore_held(number, notice);
            })
            .kept_goes();
        let id = self.notify(notice);
        if let Some(round) = self.many.held.iter_mut().find(|one| one.number == number) {
            round.notice = id;
        }
    }

    /// A held prompt goes with the message that offered it, when the person closes that.
    pub(super) fn drop_held(&mut self, notice: u64) {
        self.many.held.retain(|one| one.notice != notice);
    }

    fn field_is_empty(&mut self, thread: &str) -> bool {
        let words = match self.pane_of(thread) {
            Some(pane) => self.in_pane(pane, |main| main.draft_words()),
            None => self.drafts.get(thread).cloned(),
        };
        words.is_none_or(|words| words.is_empty())
            && self.field.pictures.get(thread).is_none_or(Vec::is_empty)
            && !self.has_files(thread)
    }

    fn has_files(&self, thread: &str) -> bool {
        let attached = self.attached_files().get(thread);
        attached.is_some_and(|files| !files.is_empty())
    }

    /// The words and what was attached are the field's again, for the models that failed.
    fn restore_round(&mut self, round: Round) {
        if let Some(draft) = self.threads.draft_mut(&round.draft) {
            draft.several = Some(round.failed);
        }
        self.field.give_back(&round.draft, round.kept.pictures);
        self.give_files_back(&round.draft, round.kept.files);
        if !round.kept.text.is_empty() {
            self.put_back(&round.draft, round.kept.text);
        }
    }

    fn restore_held(&mut self, number: u64, notice: u64) {
        let Some(at) = self.many.held.iter().position(|one| one.number == number) else {
            self.dismiss_notice(notice);
            return;
        };
        let draft = self.many.held[at].draft.clone();
        let writing = self.threads.draft_mut(&draft);
        let writing = writing.is_some_and(|draft| draft.stage == Stage::Writing);
        if !writing || !self.field_is_empty(&draft) {
            self.say_notice(notice, STILL_IN_USE);
            return;
        }
        let round = self.many.held.remove(at);
        self.restore_round(round);
        self.dismiss_notice(notice);
        self.open_thread(&draft);
    }

    fn ask_retry(&mut self, doubted: u64, notice: u64) {
        if self.many.doubted.iter().any(|one| one.number == doubted) {
            self.many.asking = Some(Asking {
                doubted,
                notice,
                shown: None,
            });
        } else {
            // It was allowed from another message.
            self.dismiss_notice(notice);
        }
    }

    #[must_use]
    pub(crate) fn asks_retry(&self) -> bool {
        self.many.asking.is_some()
    }

    pub(crate) fn retry_question_shown(&mut self, clock: f64) {
        if let Some(asking) = &mut self.many.asking {
            asking.shown = Some(clock);
        }
    }

    /// Not until a double click would be over.
    #[must_use]
    pub(crate) fn takes_retry_answer(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.many.asking.as_ref().and_then(|asking| asking.shown);
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }

    pub(crate) fn keep_guard(&mut self) {
        self.many.asking = None;
    }

    pub(crate) fn allow_retry(&mut self) {
        let Some(asking) = self.many.asking.take() else {
            return;
        };
        self.many.doubted.retain(|one| one.number != asking.doubted);
        self.dismiss_notice(asking.notice);
    }

    /// The words of the presses that are under way, for the disk: what the app ends before it
    /// hears of goes back into the field.
    pub(super) fn unsent_rounds(&self, all: &mut BTreeMap<String, Unsent>) {
        // Also what waits for "Restore prompt": the message and its button end with the app.
        for round in self.many.rounds.iter().chain(&self.many.held) {
            let one = all.entry(round.draft.clone()).or_insert_with(|| Unsent {
                thread: round.draft.clone(),
                ..Unsent::default()
            });
            one.sending.push(round.kept.clone());
        }
    }

    /// The presses under way on a screen this one takes the place of: their answers go with it,
    /// and nothing is sent again by itself.
    pub(super) fn return_rounds(&mut self) {
        // What was held for the field came over as words only: said again, with its button.
        let held: Vec<u64> = self.many.held.iter().map(|one| one.number).collect();
        if !held.is_empty() {
            self.dismiss_titled(HELD);
        }
        for number in held {
            self.say_held(number);
        }
        let waiting: Vec<(u64, String, bool)> = { self.many.rounds.iter() }
            .flat_map(|round| {
                let each = round.waiting.iter();
                each.map(|one| (round.number, one.thread.clone(), one.sent))
            })
            .collect();
        for (round, thread, sent) in waiting {
            if self.view.shell.thread(&thread).is_some() && sent {
                self.one_answered(round, &thread, Ok(Value::Null));
                continue;
            }
            let why = if sent {
                "The server had not confirmed it."
            } else {
                "Its pictures were still on the way."
            };
            self.one_failed(round, &thread, why, sent);
        }
    }
}

impl State {
    /// The presses of a screen this one takes the place of.
    pub(super) fn take_over(&mut self, old: Self) {
        *self = old;
        self.asking = None;
    }
}

const HELD: &str = "A background prompt could not be sent";

/// The title of a new thread until the server has written one.
fn title(written: &str, pictures: &[Picture], files: &[File]) -> String {
    let words = written.trim();
    match files.first() {
        Some(file) if words.is_empty() && pictures.is_empty() => {
            start::title(&format!("File: {}", file.name), 0)
        }
        _ => start::title(words, pictures.len()),
    }
}
