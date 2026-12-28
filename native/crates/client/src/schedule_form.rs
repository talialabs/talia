//! The form of a scheduled task, new or edited, and what it saves (`scheduledTasksSettings.logic.ts`:
//! `taskToDraft`, `scheduleFromDraft`). What the form does not show goes back as the server had it,
//! or is left out so that the server keeps it.

use jiff::tz::TimeZone;
use serde_json::{Value, json};

use crate::catalog;
use crate::project_accounts;
use crate::settings;
use crate::spread;
use crate::threads::is_installed;
use crate::webhook;
use crate::wire::ModelSelection;

pub const UPSERT: &str = "scheduledTasks.upsert";

/// The model that a task of `project` starts with (`scheduledTaskDefaultModel`): the project's
/// default, the one for all, or the first that the list of models shows, one marked as a default
/// before the others. Each only where a task can run on it. `config`: the answer of
/// `server.getConfig`.
#[must_use]
pub fn first_choice(config: &Value, project: &str) -> Option<ModelSelection> {
    let held = &config["settings"];
    let allowed = config["managedPolicy"]["limits"]["providers"]["allowedDrivers"].as_array();
    let runs = |provider: &&Value| {
        allowed.is_none_or(|drivers| drivers.contains(&provider["driver"]))
            && spread::on(config, project, provider)
            && is_installed(provider)
            && provider["auth"]["status"] != "unauthenticated"
    };
    let providers = config["providers"].as_array()?;
    let models = |provider: &Value| provider["models"].as_array().cloned().unwrap_or_default();

    let configured = [
        project_accounts::default_model(held, project),
        &held["defaultModelSelection"],
    ];
    for chosen in configured.into_iter().filter_map(settings::selection) {
        let mut all = providers.iter();
        let provider = all.find(|one| one["instanceId"] == *chosen.instance_id);
        let Some(provider) = provider.filter(runs) else {
            continue;
        };
        let models = models(provider);
        let named = |model: &&Value| model["slug"] == *chosen.model;
        let also = |model: &&Value| {
            let names = model["aliases"].as_array();
            names.is_some_and(|names| names.iter().any(|name| *name == *chosen.model))
        };
        let model = { models.iter().find(named) }.or_else(|| models.iter().find(also));
        let gone = model.map_or(provider["driver"] == "antigravity", |model| {
            model["isLegacy"] == true
        });
        if !gone {
            return Some(chosen);
        }
    }

    let mut listed: Vec<(&Value, Value)> = Vec::new();
    for provider in providers.iter().filter(runs) {
        let id = provider["instanceId"].as_str().unwrap_or_default();
        let kept = &held["providerModelPreferences"][id];
        let place = |key: &str, model: &Value| {
            let all = kept[key].as_array()?;
            all.iter().position(|slug| *slug == model["slug"])
        };
        let mut models = models(provider);
        models.retain(|model| {
            let hidden = model["isCustom"] != true && place("hiddenModels", model).is_some();
            model["isLegacy"] != true && !hidden
        });
        models.sort_by_key(|model| place("modelOrder", model).unwrap_or(usize::MAX));
        listed.extend(
            models
                .into_iter()
                .map(|model| (&provider["instanceId"], model)),
        );
    }
    let default = listed.iter().find(|(_, model)| model["isDefault"] == true);
    let (instance, model) = default.or(listed.first())?;
    Some(ModelSelection {
        instance_id: instance.as_str()?.to_owned(),
        model: model["slug"].as_str()?.to_owned(),
        options: Vec::new(),
    })
}

/// When a task runs, of the ways the form offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Time,
    Once,
    Interval,
    Webhook,
}

/// The folder a run works in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// The project's own folder.
    Checkout,
    /// A new worktree for each run.
    #[default]
    Worktree,
    /// A checkout that is already there.
    Existing,
}

/// An example offered while there is no task (`scheduledTaskTemplates.ts`).
#[derive(Debug)]
pub struct Template {
    pub id: &'static str,
    /// When it runs, in words.
    pub badge: &'static str,
    pub title: &'static str,
    /// Also the task's prompt.
    pub about: &'static str,
    pub every: Every,
}

#[derive(Debug)]
pub enum Every {
    /// At this time on these days, Sunday first.
    Day(&'static str, [bool; 7]),
    Minutes(u32),
}

pub static TEMPLATES: [Template; 3] = [
    Template {
        id: "dependency-check",
        badge: "Daily at 02:00",
        title: "Nightly dependency check",
        about: "Update outdated dependencies and open a PR if tests pass.",
        every: Every::Day("02:00", [true; 7]),
    },
    Template {
        id: "triage-issues",
        badge: "Weekdays at 09:30",
        title: "Triage new issues",
        about: "Label and summarize issues opened since yesterday.",
        every: Every::Day("09:30", [false, true, true, true, true, true, false]),
    },
    Template {
        id: "flaky-tests",
        badge: "Every 6 hours",
        title: "Watch flaky tests",
        about: "Rerun the flaky suite and report tests that failed twice.",
        every: Every::Minutes(360),
    },
];

/// Where the runs of a task go (`ScheduledTaskThreadMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Runs {
    #[default]
    NewThread,
    /// One thread, and its conversation goes on.
    Continue,
    /// One thread, where each run knows nothing of the ones before.
    FreshSession,
}

impl Runs {
    pub const ALL: [Self; 3] = [Self::NewThread, Self::Continue, Self::FreshSession];

    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::NewThread => "new_thread",
            Self::Continue => "continue",
            Self::FreshSession => "fresh_session",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::NewThread => "New thread each run",
            Self::Continue => "One thread, continuing the conversation",
            Self::FreshSession => "One thread, fresh session each run",
        }
    }

    /// The mode of a stored task; servers before the modes leave it out, and their bound tasks
    /// continue the conversation (`scheduledTaskThreadMode`).
    fn of(task: &Value) -> Self {
        let named = task["threadMode"].as_str();
        let named = named.and_then(|named| Self::ALL.into_iter().find(|one| one.wire() == named));
        named.unwrap_or(if task["threadId"].is_string() {
            Self::Continue
        } else {
            Self::NewThread
        })
    }
}

/// The thread a stored task's runs go to.
fn bound(task: &Value) -> Option<&str> {
    let thread = task["threadId"].as_str();
    thread.filter(|_| Runs::of(task) != Runs::NewThread)
}

fn place_of(task: &Value) -> Place {
    match task["workspaceStrategy"]["type"].as_str() {
        Some("worktree") => Place::Worktree,
        Some("existing_worktree") => Place::Existing,
        _ => Place::Checkout,
    }
}

/// What is typed into the form.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    pub title: String,
    pub prompt: String,
    /// `HH:MM`, in the server's zone.
    pub time: String,
    /// `YYYY-MM-DD HH:MM`, in this computer's zone.
    pub run_at: String,
    pub minutes: String,
    /// The branch a new worktree starts from; empty for the project's default.
    pub base: String,
    pub path: String,
    /// The command that decides whether a timed run starts.
    pub gate: String,
    pub hook: webhook::Texts,
}

/// What is chosen in the form.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    /// The task as the server last said it, when one is edited.
    pub task: Option<Value>,
    pub mode: Mode,
    /// Sunday first.
    pub days: [bool; 7],
    pub project: String,
    pub place: Place,
    pub runs: Runs,
    /// The thread the runs go to; none where the first run starts it, or each run its own.
    pub thread: Option<String>,
    /// "Steer or start" in place of "Queue".
    pub steers: bool,
    /// The server has the modes: one before them would not take the choice.
    pub offers_runs: bool,
    /// The server runs a gate script: one before it would ignore it and start every run.
    pub offers_gate: bool,
    /// What was chosen. None where nobody did, as the web app's.
    pub model: Option<ModelSelection>,
    pub enabled: bool,
    pub hook: webhook::Choices,
}

impl Form {
    /// A new task: at nine on weekdays, in a new worktree.
    #[must_use]
    pub fn new(project: &str) -> (Self, Typed) {
        let form = Self {
            task: None,
            mode: Mode::Time,
            days: [false, true, true, true, true, true, false],
            project: project.to_owned(),
            place: Place::Worktree,
            runs: Runs::NewThread,
            thread: None,
            steers: false,
            offers_runs: false,
            offers_gate: false,
            model: None,
            enabled: true,
            hook: webhook::opened(&Value::Null).0,
        };
        let typed = Typed {
            time: "09:00".to_owned(),
            minutes: "15".to_owned(),
            hook: webhook::opened(&Value::Null).1,
            ..Typed::default()
        };
        (form, typed)
    }

    /// A new task that starts as an example says.
    #[must_use]
    pub fn from_template(project: &str, template: &Template) -> (Self, Typed) {
        let (mut form, mut typed) = Self::new(project);
        template.title.clone_into(&mut typed.title);
        template.about.clone_into(&mut typed.prompt);
        match template.every {
            Every::Day(time, days) => {
                time.clone_into(&mut typed.time);
                form.days = days;
            }
            Every::Minutes(minutes) => {
                form.mode = Mode::Interval;
                typed.minutes = minutes.to_string();
            }
        }
        (form, typed)
    }

    /// Chooses where the runs go. A new thread each run lets the bound one go.
    pub fn choose_runs(&mut self, runs: Runs) {
        self.runs = runs;
        if runs == Runs::NewThread {
            self.unbind();
        }
    }

    /// The runs no longer go to a thread; its own folder is not the place for new ones
    /// (`unbindDraftFromThread`).
    pub fn unbind(&mut self) {
        if self.thread.take().is_some() && self.place == Place::Checkout {
            self.place = Place::Worktree;
        }
    }

    /// Another project: a thread of the one before cannot take its runs. Back in the task's own,
    /// the saved thread and its place return (`changeDraftProject`).
    pub fn choose_project(&mut self, project: &str) {
        if project == self.project {
            return;
        }
        project.clone_into(&mut self.project);
        let saved = (self.task.as_ref()).filter(|task| task["projectId"] == project);
        match saved.and_then(|task| Some((bound(task)?, place_of(task)))) {
            Some((thread, place)) if self.runs != Runs::NewThread => {
                self.thread = Some(thread.to_owned());
                self.place = place;
            }
            _ => self.unbind(),
        }
    }

    /// The form of a task the server has; none for a schedule newer than the app.
    #[must_use]
    pub fn edit(task: &Value) -> Option<(Self, Typed)> {
        Self::edit_in(task, &TimeZone::system())
    }

    fn edit_in(task: &Value, here: &TimeZone) -> Option<(Self, Typed)> {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let schedule = &task["schedule"];
        let (mut form, mut typed) = Self::new(&text(&task["projectId"]));
        form.mode = match schedule["type"].as_str()? {
            "fixed_time" => {
                // A time field shows an unpadded hour, which agents may save, as it is padded.
                let time = text(&schedule["timeOfDay"]);
                typed.time = format!("{time:0>5}");
                let days = schedule["weekdays"].as_array();
                let days: Vec<u64> = (days.into_iter().flatten())
                    .filter_map(Value::as_u64)
                    .collect();
                form.days =
                    std::array::from_fn(|day| days.is_empty() || days.contains(&(day as u64)));
                Mode::Time
            }
            "once" => {
                typed.run_at = local(schedule["runAt"].as_str()?, here)?;
                Mode::Once
            }
            "webhook" => {
                (form.hook, typed.hook) = webhook::opened(schedule);
                Mode::Webhook
            }
            "interval" => {
                let every = schedule["everyMs"].as_f64()?;
                typed.minutes = format!("{}", (every / 60_000.0).max(1.0));
                Mode::Interval
            }
            _ => return None,
        };
        form.runs = Runs::of(task);
        form.thread = bound(task).map(str::to_owned);
        form.steers = task["sendMode"] == "auto";
        typed.title = text(&task["title"]);
        typed.gate = text(&task["gateScript"]);
        typed.prompt = text(&task["prompt"]);
        let strategy = &task["workspaceStrategy"];
        form.place = match strategy["type"].as_str() {
            Some("worktree") => {
                typed.base = text(&strategy["baseRef"]);
                Place::Worktree
            }
            Some("existing_worktree") => {
                typed.path = text(&strategy["worktreePath"]);
                Place::Existing
            }
            _ => Place::Checkout,
        };
        form.model = serde_json::from_value(task["modelSelection"].clone()).ok();
        form.enabled = task["enabled"] == true;
        form.task = Some(task.clone());
        Some((form, typed))
    }

    #[must_use]
    pub fn editing(&self) -> Option<&str> {
        self.task.as_ref()?["id"].as_str()
    }

    /// The payload of [`UPSERT`]. `default_base` is the project's default branch, if it is known,
    /// and `live` the edited task as the server has it now.
    ///
    /// # Errors
    /// What the person has to put right.
    pub fn save(
        &self,
        typed: &Typed,
        default_base: Option<&str>,
        live: Option<&Value>,
    ) -> Result<Value, String> {
        self.save_in(typed, default_base, live, &TimeZone::system())
    }

    fn save_in(
        &self,
        typed: &Typed,
        default_base: Option<&str>,
        live: Option<&Value>,
        here: &TimeZone,
    ) -> Result<Value, String> {
        let (title, prompt) = (typed.title.trim(), typed.prompt.trim());
        let model = self.model.as_ref();
        let Some(model) =
            model.filter(|_| !title.is_empty() && !prompt.is_empty() && !self.project.is_empty())
        else {
            return Err("Add a title, prompt, project, and model.".to_owned());
        };
        let schedule = match self.mode {
            Mode::Webhook => webhook::schedule(&self.hook, &typed.hook, self.task.as_ref(), live)?,
            _ => self.schedule(typed, here)?,
        };
        let workspace = self.workspace(typed, default_base)?;
        let kept = |key: &str, new: &str| {
            let stored = self.task.as_ref().and_then(|task| task[key].as_str());
            stored.unwrap_or(new).to_owned()
        };
        let mut input = json!({
            "title": title,
            "prompt": prompt,
            "enabled": self.enabled,
            "schedule": schedule,
            "projectId": self.project,
            "workspaceStrategy": workspace,
            "modelSelection": catalog::selection(model),
            "runtimeMode": kept("runtimeMode", "full-access"),
            "interactionMode": kept("interactionMode", "default"),
            "creationSource": "web",
        });
        match &self.task {
            Some(task) => {
                input["id"] = task["id"].clone();
                input["requireExisting"] = true.into();
            }
            None => input["threadMode"] = self.runs.wire().into(),
        }
        // Only a changed choice is sent, so that a form from before keeps what was changed
        // elsewhere.
        let stored = self.task.as_ref().and_then(bound);
        if self.thread.as_deref() != stored {
            input["threadId"] = self.thread.clone().into();
            if self.thread.is_none() {
                input["unbindThread"] = true.into();
            }
        }
        if self.offers_runs {
            input["threadMode"] = self.runs.wire().into();
        }
        // Only a changed one is sent, as above: an untouched field neither brings back a command
        // that was changed elsewhere meanwhile nor takes away one. Empty takes it away.
        let script = typed.gate.trim();
        let stored = self
            .task
            .as_ref()
            .and_then(|task| task["gateScript"].as_str());
        if self.offers_gate && script != stored.unwrap_or_default() {
            input["gateScript"] = (!script.is_empty()).then_some(script).into();
        }
        let steered = (self.task.as_ref()).is_some_and(|task| task["sendMode"] == "auto");
        if self.steers != steered {
            input["sendMode"] = if self.steers { "auto" } else { "queue" }.into();
        }
        Ok(input)
    }

    fn schedule(&self, typed: &Typed, here: &TimeZone) -> Result<Value, &'static str> {
        match self.mode {
            Mode::Time => {
                let time = time(&typed.time).ok_or("Pick a time, such as 09:30.")?;
                let days: Vec<usize> = (0..7).filter(|day| self.days[*day]).collect();
                let mut schedule = json!({"type": "fixed_time", "timeOfDay": time});
                if !days.is_empty() && days.len() < 7 {
                    schedule["weekdays"] = days.into();
                }
                Ok(schedule)
            }
            Mode::Interval => {
                let minutes: f64 = typed.minutes.trim().parse().unwrap_or(0.0);
                if !(1.0..=1e9).contains(&minutes) {
                    return Err("Enter an interval of at least one minute.");
                }
                #[expect(clippy::cast_possible_truncation, reason = "bounded above")]
                let every = (minutes * 60_000.0).round() as i64;
                Ok(json!({"type": "interval", "everyMs": every}))
            }
            Mode::Once => {
                // An unchanged time goes back as it was: its second may repeat in this zone.
                let saved = (self.task.as_ref())
                    .and_then(|task| task["schedule"]["runAt"].as_str())
                    .filter(|saved| local(saved, here).as_deref() == Some(typed.run_at.trim()));
                let run_at = match saved {
                    Some(saved) => saved.to_owned(),
                    None => instant(typed.run_at.trim(), here)?,
                };
                Ok(json!({"type": "once", "runAt": run_at}))
            }
            Mode::Webhook => Err("A webhook's schedule has its own fields."),
        }
    }

    fn workspace(&self, typed: &Typed, default_base: Option<&str>) -> Result<Value, &'static str> {
        let stored = self.task.as_ref().map(|task| &task["workspaceStrategy"]);
        let unchanged = |kind: &str, key: &str, now: &str| {
            stored
                .filter(|stored| stored["type"] == kind)
                .filter(|stored| stored[key].as_str().unwrap_or_default() == now)
                .cloned()
        };
        Ok(match self.place {
            Place::Checkout => stored
                .filter(|stored| stored["type"] == "root")
                .cloned()
                .unwrap_or_else(|| json!({"type": "root"})),
            Place::Existing => {
                let path = typed.path.trim();
                if path.is_empty() {
                    return Err("Enter the path of the checkout to run in.");
                }
                unchanged("existing_worktree", "worktreePath", path)
                    .unwrap_or_else(|| json!({"type": "existing_worktree", "worktreePath": path}))
            }
            Place::Worktree => {
                let typed = typed.base.trim();
                unchanged("worktree", "baseRef", typed).unwrap_or_else(|| {
                    let base = match typed {
                        "" => default_base.unwrap_or("main"),
                        base => base,
                    };
                    let from_origin = stored
                        .filter(|stored| stored["type"] == "worktree")
                        .is_none_or(|stored| stored["startFromOrigin"] == true);
                    json!({"type": "worktree", "baseRef": base, "startFromOrigin": from_origin})
                })
            }
        })
    }
}

/// `HH:MM` of what was typed.
fn time(typed: &str) -> Option<String> {
    let (hour, minute) = typed.trim().split_once(':')?;
    let hour: u8 = hour.parse().ok().filter(|hour| *hour < 24)?;
    let minute: u8 = (minute.len() == 2).then(|| minute.parse().ok())??;
    (minute < 60).then(|| format!("{hour:02}:{minute:02}"))
}

const LOCAL: &str = "%Y-%m-%d %H:%M";

/// An instant of the wire as the form writes it.
fn local(instant: &str, here: &TimeZone) -> Option<String> {
    let at: jiff::Timestamp = instant.parse().ok()?;
    Some(
        at.to_zoned_datetime(here.clone())
            .strftime(LOCAL)
            .to_string(),
    )
}

/// What was typed as an instant of the wire.
fn instant(typed: &str, here: &TimeZone) -> Result<String, &'static str> {
    let wrong = "Pick a date and time, such as 2026-12-24 09:30.";
    let civil = jiff::civil::DateTime::strptime(LOCAL, typed).map_err(|_| wrong)?;
    let zoned = civil.to_zoned_datetime(here.clone()).map_err(|_| wrong)?;
    // A time that a change to summer time skips comes back as another clock time.
    if zoned.datetime() != civil {
        return Err("That time does not exist in your time zone.");
    }
    let at = zoned.timestamp();
    Ok(at.strftime("%Y-%m-%dT%H:%M:%S.000Z").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone() -> TimeZone {
        TimeZone::get("Europe/Madrid").unwrap()
    }

    fn model() -> ModelSelection {
        serde_json::from_value(json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5"}))
            .unwrap()
    }

    fn filled() -> (Form, Typed) {
        let (mut form, mut typed) = Form::new("p1");
        form.model = Some(model());
        typed.title = " Tidy ".to_owned();
        typed.prompt = "Tidy up.".to_owned();
        (form, typed)
    }

    #[test]
    fn a_new_task_saves_what_was_typed() {
        let (form, typed) = filled();
        let input = form.save_in(&typed, Some("trunk"), None, &zone()).unwrap();
        assert_eq!(
            input,
            json!({
                "title": "Tidy", "prompt": "Tidy up.", "enabled": true,
                "schedule": {"type": "fixed_time", "timeOfDay": "09:00",
                             "weekdays": [1, 2, 3, 4, 5]},
                "projectId": "p1",
                "workspaceStrategy": {"type": "worktree", "baseRef": "trunk",
                                      "startFromOrigin": true},
                "modelSelection": catalog::selection(&model()),
                "runtimeMode": "full-access", "interactionMode": "default",
                "creationSource": "web", "threadMode": "new_thread",
            })
        );
    }

    #[test]
    fn a_gate_script_goes_only_to_a_server_that_runs_it() {
        let (mut form, mut typed) = filled();
        typed.gate = " test -f \"a b\" ".to_owned();
        let sent = |form: &Form, typed: &Typed| {
            let input = form.save_in(typed, None, None, &zone()).unwrap();
            input.get("gateScript").cloned()
        };
        assert_eq!(sent(&form, &typed), None);
        form.offers_gate = true;
        assert_eq!(sent(&form, &typed), Some(json!("test -f \"a b\"")));
        typed.gate = "  ".to_owned();
        assert_eq!(sent(&form, &typed), None);

        let mut task = stored(json!({"type": "interval", "everyMs": 90_000}));
        task["gateScript"] = "exit 1".into();
        let (mut form, mut typed) = Form::edit_in(&task, &zone()).unwrap();
        assert_eq!(typed.gate, "exit 1");
        form.offers_gate = true;
        assert_eq!(sent(&form, &typed), None);
        typed.gate = String::new();
        assert_eq!(sent(&form, &typed), Some(Value::Null));
    }

    #[test]
    fn what_is_missing_or_wrong_is_said() {
        let (mut form, mut typed) = filled();
        let save =
            |form: &Form, typed: &Typed| form.save_in(typed, None, None, &zone()).unwrap_err();
        for wrong in ["", "9", "24:00", "09:60", "09:5"] {
            typed.time = wrong.to_owned();
            assert_eq!(
                save(&form, &typed),
                "Pick a time, such as 09:30.",
                "{wrong}"
            );
        }
        form.mode = Mode::Interval;
        typed.minutes = "0.5".to_owned();
        assert_eq!(
            save(&form, &typed),
            "Enter an interval of at least one minute."
        );
        form.mode = Mode::Once;
        typed.run_at = "tomorrow".to_owned();
        assert!(save(&form, &typed).starts_with("Pick a date and time"));
        // Clocks in Madrid skip from 2:00 to 3:00 on this night.
        typed.run_at = "2027-03-28 02:30".to_owned();
        assert_eq!(
            save(&form, &typed),
            "That time does not exist in your time zone."
        );
        typed.run_at = "2027-03-28 03:30".to_owned();
        form.place = Place::Existing;
        assert_eq!(
            save(&form, &typed),
            "Enter the path of the checkout to run in."
        );
        typed.title = " ".to_owned();
        assert_eq!(
            save(&form, &typed),
            "Add a title, prompt, project, and model."
        );
    }

    fn stored(schedule: Value) -> Value {
        json!({"id": "task-1", "title": "Tidy", "prompt": "Tidy up.", "enabled": false,
            "schedule": schedule, "projectId": "p1", "threadId": "th", "threadMode": "continue",
            "workspaceStrategy": {"type": "worktree", "baseRef": "release",
                                  "branch": "kept", "startFromOrigin": false},
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "approval-required", "interactionMode": "plan"})
    }

    #[test]
    fn an_edit_sends_back_what_the_form_does_not_show() {
        let task = stored(json!({"type": "fixed_time", "timeOfDay": "9:05"}));
        let (mut form, mut typed) = Form::edit_in(&task, &zone()).unwrap();
        assert_eq!((typed.time.as_str(), form.days), ("09:05", [true; 7]));
        typed.title = "Tidy more".to_owned();
        let input = form.save_in(&typed, Some("trunk"), None, &zone()).unwrap();
        assert_eq!(input["id"], "task-1");
        assert_eq!(input["requireExisting"], true);
        assert_eq!(input["enabled"], false);
        assert_eq!(
            input["schedule"],
            json!({"type": "fixed_time", "timeOfDay": "09:05"})
        );
        assert_eq!(input["workspaceStrategy"], task["workspaceStrategy"]);
        assert_eq!(input["runtimeMode"], "approval-required");
        assert_eq!(input["interactionMode"], "plan");
        for left_out in [
            "threadId",
            "unbindThread",
            "threadMode",
            "sendMode",
            "gateScript",
        ] {
            assert!(input.get(left_out).is_none(), "{left_out}");
        }
        typed.base = "main".to_owned();
        form.choose_project("p2");
        let input = form.save_in(&typed, None, None, &zone()).unwrap();
        assert_eq!(
            input["workspaceStrategy"],
            json!({"type": "worktree", "baseRef": "main", "startFromOrigin": false})
        );
        assert_eq!(
            (&input["threadId"], &input["unbindThread"]),
            (&Value::Null, &json!(true))
        );
    }

    #[test]
    fn a_time_of_one_run_and_an_interval_go_round() {
        let task = stored(json!({"type": "once", "runAt": "2026-12-24T08:30:15.000Z"}));
        let (form, mut typed) = Form::edit_in(&task, &zone()).unwrap();
        assert_eq!(typed.run_at, "2026-12-24 09:30");
        let save =
            |typed: &Typed| form.save_in(typed, None, None, &zone()).unwrap()["schedule"].clone();
        assert_eq!(save(&typed)["runAt"], "2026-12-24T08:30:15.000Z");
        typed.run_at = "2026-12-24 10:00".to_owned();
        assert_eq!(save(&typed)["runAt"], "2026-12-24T09:00:00.000Z");

        let task = stored(json!({"type": "interval", "everyMs": 90_000}));
        let (form, typed) = Form::edit_in(&task, &zone()).unwrap();
        assert_eq!(typed.minutes, "1.5");
        let input = form.save_in(&typed, None, None, &zone()).unwrap();
        assert_eq!(
            input["schedule"],
            json!({"type": "interval", "everyMs": 90_000})
        );
        assert!(Form::edit_in(&stored(json!({"type": "on_the_moon"})), &zone()).is_none());
    }

    #[test]
    fn the_examples_are_upstreams_and_save_their_own_schedule() {
        let web: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/task-templates.json"
        ))
        .unwrap();
        let web = web.as_array().unwrap();
        assert_eq!(web.len(), TEMPLATES.len());
        for (theirs, ours) in web.iter().zip(&TEMPLATES) {
            assert_eq!(theirs["id"], ours.id);
            assert_eq!(theirs["badge"], ours.badge);
            assert_eq!(theirs["title"], ours.title);
            assert_eq!(theirs["description"], ours.about);
            let (mut form, typed) = Form::from_template("p1", ours);
            form.model = Some(model());
            let saved = form.save_in(&typed, None, None, &zone()).unwrap();
            // The web app's form leaves out a list of every day, and so does this one.
            let mut wanted = theirs["schedule"].clone();
            if wanted["weekdays"]
                .as_array()
                .is_some_and(|days| days.len() == 7)
            {
                wanted.as_object_mut().unwrap().remove("weekdays");
            }
            assert_eq!(saved["schedule"], wanted, "{}", ours.id);
            assert_eq!(saved["prompt"], ours.about);
        }
    }

    #[test]
    fn a_thread_the_runs_go_to_is_chosen_let_go_and_sent_only_where_it_changed() {
        let (mut form, typed) = filled();
        form.offers_runs = true;
        form.choose_runs(Runs::Continue);
        form.thread = Some("t1".to_owned());
        form.steers = true;
        let input = form.save_in(&typed, None, None, &zone()).unwrap();
        assert_eq!(input["threadId"], "t1");
        assert_eq!(input["threadMode"], "continue");
        assert_eq!(input["sendMode"], "auto");
        form.choose_runs(Runs::NewThread);
        let input = form.save_in(&typed, None, None, &zone()).unwrap();
        assert_eq!(input["threadId"], Value::Null);
        assert!(input.get("unbindThread").is_none());

        let mut task = stored(json!({"type": "interval", "everyMs": 60_000}));
        task["threadId"] = "t1".into();
        task["threadMode"] = "fresh_session".into();
        task["workspaceStrategy"] = json!({"type": "root"});
        let (mut form, typed) = Form::edit_in(&task, &zone()).unwrap();
        form.offers_runs = true;
        assert_eq!(form.runs, Runs::FreshSession);
        let input = form.save_in(&typed, None, None, &zone()).unwrap();
        assert!(input.get("threadId").is_none() && input.get("sendMode").is_none());
        let own = form.project.clone();
        form.choose_project("elsewhere");
        assert_eq!(
            (form.thread.as_deref(), form.place),
            (None, Place::Worktree)
        );
        let input = form.save_in(&typed, None, None, &zone()).unwrap();
        assert_eq!(
            (&input["threadId"], &input["unbindThread"]),
            (&Value::Null, &json!(true))
        );
        form.choose_project(&own);
        assert_eq!(
            (form.thread.as_deref(), form.place),
            (Some("t1"), Place::Checkout)
        );
    }
}
