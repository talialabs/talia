//! What the message field suggests for `@`, `#`, `/` and `$`, and what choosing one writes into it
//! (`useComposerMenuItems.ts` and `onSelectComposerItem` of the web app).

pub mod actions;
mod clone_layout;
pub mod clones;
pub mod files;
pub mod link;
pub mod projects;
pub mod pulls;
pub mod removal;
mod search;
pub mod trigger;

use serde_json::{Value, json};

use crate::model_list::{Mention as Model, written};
use crate::palette;
use crate::pull_list::Entry;
use crate::usage::pools::panel;

pub use search::skills as ranked_skills;
pub use trigger::{Kind, Trigger, detect};
pub(crate) use trigger::{is_currency, is_script_punctuation};

/// How many files and folders one search asks for.
const MOST_ENTRIES: u32 = 80;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub display: Option<String>,
    pub description: Option<String>,
    pub short: Option<String>,
    pub scope: Option<String>,
    pub path: String,
    pub enabled: bool,
    pub user_invocable: bool,
}

impl Skill {
    /// What the list calls it.
    #[must_use]
    pub fn label(&self) -> &str {
        let display = self.display.as_deref().map(str::trim);
        display.filter(|one| !one.is_empty()).unwrap_or(&self.name)
    }

    fn key(&self) -> String {
        self.name.trim().to_lowercase()
    }

    fn offered(&self) -> bool {
        self.enabled && self.user_invocable
    }

    /// The group of the `$` list: where it comes from.
    fn source<'a>(&self, provider: &'a str) -> &'a str {
        let path = self.path.replace('\\', "/");
        if path.contains("/.codex/plugins/") || path.contains("/.agents/plugins/") {
            return "Plugins";
        }
        let scope = self.scope.as_deref().unwrap_or_default().trim();
        match scope.to_lowercase().as_str() {
            "user" | "personal" => "Personal",
            "repo" | "repository" | "project" | "workspace" | "local" => "Project",
            _ => provider,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub description: Option<String>,
    pub hint: Option<String>,
}

/// The commands and skills of one provider, in one folder or on the machine.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Abilities {
    pub commands: Vec<Command>,
    pub skills: Vec<Skill>,
}

/// What a provider of `server.getConfig` can be asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Provided {
    pub driver: String,
    pub machine: Abilities,
    /// Scanned folders, by folder.
    pub folders: Vec<(String, Abilities)>,
}

impl Provided {
    /// What applies in `cwd`, and whether that folder has been scanned.
    #[must_use]
    pub fn in_folder(&self, cwd: &str) -> (&Abilities, bool) {
        let folder = self.folders.iter().find(|(one, _)| one == cwd);
        folder.map_or((&self.machine, false), |(_, abilities)| (abilities, true))
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

fn abilities(value: &Value) -> Abilities {
    let commands = list(value, "slashCommands").iter().filter_map(|command| {
        Some(Command {
            name: text(command, "name")?,
            description: text(command, "description"),
            hint: text(&command["input"], "hint"),
        })
    });
    let skills = list(value, "skills").iter().filter_map(|skill| {
        Some(Skill {
            name: text(skill, "name")?,
            display: text(skill, "displayName"),
            description: text(skill, "description"),
            short: text(skill, "shortDescription"),
            scope: text(skill, "scope"),
            path: text(skill, "path").unwrap_or_default(),
            enabled: skill["enabled"] == json!(true),
            user_invocable: skill["userInvocable"] != json!(false),
        })
    });
    Abilities {
        commands: commands.collect(),
        skills: skills.collect(),
    }
}

/// Reads one provider of `server.getConfig` or `server.refreshProviders`.
#[must_use]
pub fn provided(provider: &Value) -> Provided {
    let folders = list(provider, "workspaceSnapshots");
    let folders = folders
        .iter()
        .filter_map(|folder| Some((text(folder, "cwd")?, abilities(folder))));
    Provided {
        driver: text(provider, "driver").unwrap_or_default(),
        machine: abilities(provider),
        folders: folders.collect(),
    }
}

/// The request that has the server look into a folder for commands and skills.
#[must_use]
pub fn scan(instance: &str, cwd: &str) -> (&'static str, Value) {
    let payload = json!({"instanceId": instance, "cwd": cwd});
    ("server.refreshProviders", payload)
}

/// The provider `instance` in the answer to [`scan`].
#[must_use]
pub fn scanned(answer: &Value, instance: &str) -> Option<Provided> {
    let mut providers = list(answer, "providers").iter();
    let provider = providers.find(|one| one["instanceId"] == instance)?;
    Some(provided(provider))
}

/// A file or folder of the thread's folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub path: String,
    pub folder: bool,
}

#[must_use]
pub fn search(cwd: &str, query: &str) -> (&'static str, Value) {
    let query = crate::browse::cut(query.trim());
    let payload = json!({"cwd": cwd, "query": query, "limit": MOST_ENTRIES});
    ("projects.searchEntries", payload)
}

#[must_use]
pub fn found(answer: &Value) -> Vec<Found> {
    let entries = list(answer, "entries").iter().filter_map(|entry| {
        Some(Found {
            path: text(entry, "path")?,
            folder: entry["kind"] == "directory",
        })
    });
    entries.collect()
}

/// A project that `@` can name.
#[derive(Clone, Copy, Debug)]
pub struct Project<'a> {
    pub title: &'a str,
    pub root: &'a str,
}

/// What choosing a row does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Writes a link to a file or folder.
    Path(String),
    /// Writes a thread's chip.
    Thread {
        id: String,
        title: String,
        /// The linked machine it is on.
        environment: Option<String>,
    },
    /// Writes a machine's chip.
    Machine { id: String, label: String },
    /// Writes a pull request's chip.
    Pull(Box<Entry>),
    /// Opens the list of models.
    Model,
    /// Writes a model's mention, which is what is carried.
    Mention(String),
    /// Opens "Add a secret".
    Secret,
    /// Forks the thread from its last answer.
    Fork,
    /// The next message starts a fresh session.
    Clear,
    /// Shows the provider's usage limits over the field.
    Limits,
    /// Writes `/name `.
    Command(String),
    /// Writes `$name `.
    Skill(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    File,
    Folder,
    Thread,
    Machine,
    Model,
    /// A model of Claude, which has a mark of its own.
    Claude,
    Secret,
    Command,
    Skill,
    Pull(State),
}

/// Where a pull request stands, as its row says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Open,
    Draft,
    Closed,
    Merged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Stays the same while the list is searched.
    pub id: String,
    pub sign: Sign,
    /// Set apart in front of the label: `/skill:`.
    pub prefix: &'static str,
    pub label: String,
    pub description: String,
    /// The second line of the description: the machine a thread is on.
    pub below: String,
    /// The heading it stands under.
    pub group: String,
    /// What stands at the row's end, such as a thread's age.
    pub metadata: String,
    pub pick: Pick,
}

/// A thread a mention offers, already matched and in order.
#[derive(Clone, Debug)]
pub struct Mention<'a> {
    pub id: &'a str,
    pub title: &'a str,
    /// The linked machine it is on: its environment, and its name, which stands under the row.
    /// None for a thread of this server.
    pub machine: Option<(&'a str, &'a str)>,
    pub description: String,
    pub age: String,
}

/// A machine a mention offers, already matched.
#[derive(Clone, Copy, Debug)]
pub struct Machine<'a> {
    pub id: &'a str,
    pub label: &'a str,
}

/// What the rows are made from.
pub struct Offer<'a> {
    pub abilities: &'a Abilities,
    pub driver: &'a str,
    /// The provider's name, as the headings give it.
    pub provider: &'a str,
    /// Nothing but spaces stands before the trigger: only then does a command work.
    pub at_start: bool,
    /// `/compact` can be sent: the thread has something to compact and nothing else goes along.
    pub compact: bool,
    /// The provider's `/clear` is left out: it would clear a session that is still taken for live.
    pub hide_clear: bool,
    /// The app's own `/clear` is offered: the next message starts a fresh session.
    pub clear: bool,
    /// The last answer can be forked from, so `/fork` is offered.
    pub fork: bool,
    /// The provider says something of its limits, which `/usage-limits` shows.
    pub limits: bool,
    /// `/side` and `/btw` are offered, with why neither can be used just now.
    pub side: Option<Option<&'static str>>,
    /// The setting "Show skills in slash menu".
    pub skills_in_slash: bool,
    /// The server saves keys: "/secret" adds one.
    pub secret: bool,
    /// The models `@` offers, already matched and in order.
    pub models: &'a [Model<'a>],
    pub projects: &'a [Project<'a>],
    pub found: &'a [Found],
    pub threads: &'a [Mention<'a>],
    pub machines: &'a [Machine<'a>],
    /// The pull requests `#` offers, already matched and in order, and the project's own
    /// repository.
    pub pulls: &'a [Entry],
    pub repository: &'a str,
}

const PATHS: &str = "Files and folders";

fn base_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

fn paths(offer: &Offer<'_>, query: &str) -> Vec<Row> {
    let query = palette::folded(query);
    let mut exact = Vec::new();
    let mut partial = Vec::new();
    for project in offer.projects.iter().filter(|_| !query.is_empty()) {
        let title = palette::folded(project.title);
        let folder = palette::folded(base_name(project.root));
        if title == query || folder == query {
            exact.push(project);
        } else if title.contains(&query) || folder.contains(&query) {
            partial.push(project);
        }
    }
    let projects = exact.into_iter().chain(partial).take(5).map(|project| Row {
        id: format!("project:{}", project.root),
        sign: Sign::Folder,
        prefix: "",
        label: project.title.to_owned(),
        description: project.root.to_owned(),
        below: String::new(),
        group: PATHS.to_owned(),
        metadata: String::new(),
        pick: Pick::Path(project.root.to_owned()),
    });
    let entries = offer.found.iter().map(|entry| Row {
        id: format!("path:{}", entry.path),
        sign: if entry.folder {
            Sign::Folder
        } else {
            Sign::File
        },
        prefix: "",
        label: base_name(&entry.path).to_owned(),
        description: entry
            .path
            .rsplit_once('/')
            .map_or_else(String::new, |(folder, _)| folder.to_owned()),
        below: String::new(),
        group: PATHS.to_owned(),
        metadata: String::new(),
        pick: Pick::Path(entry.path.clone()),
    });
    projects.chain(entries).collect()
}

fn skill_description(skill: &Skill, else_words: &str) -> String {
    let said = skill.short.clone().or_else(|| skill.description.clone());
    said.unwrap_or_else(|| match skill.scope.as_deref() {
        Some(scope) if !scope.is_empty() => format!("{scope} skill"),
        _ => else_words.to_owned(),
    })
}

fn slash(offer: &Offer<'_>, query: &str) -> Vec<Row> {
    let skills = search::skills(&offer.abilities.skills, "");
    // Without them in this menu they are still reached with `$`.
    let listed = offer.skills_in_slash;
    let names: Vec<String> = skills.iter().map(|skill| skill.key()).collect();
    let mut all = vec![search::Entry::Own {
        name: "model",
        description: "Switch response model for this thread",
    }];
    if let Some(barred) = offer.side {
        for (name, said) in [
            ("side", "Ask a side question in a new side chat"),
            ("btw", "Same as /side"),
        ] {
            all.push(search::Entry::Own {
                name,
                description: barred.unwrap_or(said),
            });
        }
    }
    all.extend(offer.secret.then_some(search::Entry::Own {
        name: "secret",
        description: "Add a key or password, kept out of chat",
    }));
    if offer.fork {
        all.push(search::Entry::Own {
            name: "fork",
            description: "Fork from the last response",
        });
    }
    if offer.clear {
        all.push(search::Entry::Own {
            name: "clear",
            description: "Start a fresh session; earlier messages stay visible",
        });
    }
    // Claude Code lists each skill as a command too; those are the skills.
    let shadows = offer.driver == "antigravity";
    let commands = offer.abilities.commands.iter().filter(|command| {
        let name = command.name.trim().to_lowercase();
        (shadows || !names.contains(&name))
            && (command.name != "compact" || offer.compact)
            && command.name != "fork"
            && (offer.side.is_none() || !matches!(command.name.as_str(), "side" | "btw"))
            && (command.name != "clear" || !offer.hide_clear)
            && (command.name != panel::COMMAND || !offer.limits)
    });
    all.extend(commands.map(|command| {
        let said = command.description.clone().or_else(|| command.hint.clone());
        let said = said.unwrap_or_else(|| "Run provider command".to_owned());
        search::Entry::Command(command, said)
    }));
    // The app's own, among the provider's, since it is about that provider.
    let limits = Command {
        name: panel::COMMAND.to_owned(),
        ..Command::default()
    };
    all.extend(
        (offer.limits).then(|| search::Entry::Command(&limits, panel::DESCRIPTION.to_owned())),
    );
    all.extend(
        skills
            .into_iter()
            .filter(|_| listed)
            .map(|skill| search::Entry::Skill(skill, skill_description(skill, ""))),
    );
    // Only skills, the model picker and "/secret" work inside a message.
    all.retain(|entry| {
        offer.at_start
            || matches!(
                entry,
                search::Entry::Skill(..)
                    | search::Entry::Own {
                        name: "model" | "secret",
                        ..
                    }
            )
    });
    let ranked = search::entries(all, query);
    let commands: Vec<String> = ranked
        .iter()
        .filter_map(|entry| match entry {
            search::Entry::Command(command, _) => Some(command.name.trim().to_lowercase()),
            _ => None,
        })
        .collect();
    let rows = ranked.into_iter().filter_map(|entry| {
        Some(match entry {
            search::Entry::Own { name, description } => {
                let (sign, pick) = match name {
                    "secret" => (Sign::Secret, Pick::Secret),
                    "fork" => (Sign::Command, Pick::Fork),
                    "clear" => (Sign::Command, Pick::Clear),
                    "model" => (Sign::Model, Pick::Model),
                    _ => (Sign::Command, Pick::Command(name.to_owned())),
                };
                Row {
                    id: format!("slash:{name}"),
                    sign,
                    prefix: "",
                    label: format!("/{name}"),
                    description: description.to_owned(),
                    below: String::new(),
                    group: "talia".to_owned(),
                    metadata: String::new(),
                    pick,
                }
            }
            search::Entry::Command(command, description) => Row {
                id: format!("command:{}", command.name),
                sign: Sign::Command,
                prefix: "",
                label: format!("/{}", command.name),
                description,
                below: String::new(),
                group: offer.provider.to_owned(),
                metadata: String::new(),
                pick: if offer.limits && command.name == panel::COMMAND {
                    Pick::Limits
                } else {
                    Pick::Command(command.name.clone())
                },
            },
            search::Entry::Skill(skill, description) => {
                if commands.contains(&skill.key()) {
                    return None;
                }
                Row {
                    id: format!("skill:{}", skill.name),
                    sign: Sign::Skill,
                    prefix: "/skill:",
                    label: skill.label().to_owned(),
                    description,
                    below: String::new(),
                    group: "Skills".to_owned(),
                    metadata: String::new(),
                    pick: Pick::Skill(skill.name.clone()),
                }
            }
        })
    });
    grouped(rows.collect())
}

fn dollar(offer: &Offer<'_>, query: &str) -> Vec<Row> {
    let found = search::skills(&offer.abilities.skills, query);
    let rows = found.into_iter().map(|skill| Row {
        id: format!("skill:{}", skill.name),
        sign: Sign::Skill,
        prefix: "",
        label: skill.label().to_owned(),
        description: skill_description(skill, "Run provider skill"),
        below: String::new(),
        group: skill.source(offer.provider).to_owned(),
        metadata: String::new(),
        pick: Pick::Skill(skill.name.clone()),
    });
    grouped(rows.collect())
}

/// Each group's rows together, groups in the order their first row came.
fn grouped(rows: Vec<Row>) -> Vec<Row> {
    let mut groups: Vec<(String, Vec<Row>)> = Vec::new();
    for row in rows {
        match groups.iter_mut().find(|(group, _)| *group == row.group) {
            Some((_, rows)) => rows.push(row),
            None => groups.push((row.group.clone(), vec![row])),
        }
    }
    groups.into_iter().flat_map(|(_, rows)| rows).collect()
}

fn threads<'a>(offer: &'a Offer<'_>) -> impl Iterator<Item = Row> + 'a {
    offer.threads.iter().map(|thread| Row {
        id: match thread.machine {
            Some((environment, _)) => format!("thread:{environment}:{}", thread.id),
            None => format!("thread:{}", thread.id),
        },
        sign: Sign::Thread,
        prefix: "",
        label: thread.title.to_owned(),
        description: thread.description.clone(),
        below: thread
            .machine
            .map_or_else(String::new, |(_, name)| name.to_owned()),
        group: "Threads".to_owned(),
        metadata: thread.age.clone(),
        pick: Pick::Thread {
            id: thread.id.to_owned(),
            title: thread.title.to_owned(),
            environment: thread
                .machine
                .map(|(environment, _)| environment.to_owned()),
        },
    })
}

fn machines<'a>(offer: &'a Offer<'_>) -> impl Iterator<Item = Row> + 'a {
    offer.machines.iter().map(|machine| Row {
        id: format!("environment:{}", machine.id),
        sign: Sign::Machine,
        prefix: "",
        label: machine.label.to_owned(),
        description: "Machine".to_owned(),
        below: String::new(),
        group: "Machines".to_owned(),
        metadata: String::new(),
        pick: Pick::Machine {
            id: machine.id.to_owned(),
            label: machine.label.to_owned(),
        },
    })
}

fn models<'a>(offer: &'a Offer<'_>) -> impl Iterator<Item = Row> + 'a {
    offer.models.iter().map(|model| Row {
        id: format!("model:{}:{}", model.instance, model.slug),
        sign: if model.driver == "claudeAgent" {
            Sign::Claude
        } else {
            Sign::Model
        },
        prefix: "",
        label: model.label.to_owned(),
        description: model.description.to_owned(),
        below: String::new(),
        group: "Models".to_owned(),
        metadata: String::new(),
        pick: Pick::Mention(written(model.instance, model.slug)),
    })
}

fn pull_rows<'a>(offer: &'a Offer<'_>) -> impl Iterator<Item = Row> + 'a {
    offer.pulls.iter().map(|pull| Row {
        id: format!("pull-request:{}:{}", pull.project_id, pull.key()),
        sign: Sign::Pull(match pull.state.as_str() {
            "open" if pull.is_draft => State::Draft,
            "open" => State::Open,
            "merged" => State::Merged,
            _ => State::Closed,
        }),
        prefix: "",
        label: format!("#{}", pull.number),
        description: pull.title.clone(),
        below: String::new(),
        group: "Pull requests".to_owned(),
        metadata: if pulls::same(&pull.repository, offer.repository) {
            String::new()
        } else {
            pull.repository.clone()
        },
        pick: Pick::Pull(Box::new(pull.clone())),
    })
}

/// The rows of the list, in the order the keys go through them.
#[must_use]
pub fn rows(trigger: &Trigger, offer: &Offer<'_>) -> Vec<Row> {
    match trigger.kind {
        // Models stand first, then threads and machines before files: the order the web app's
        // sort of its groups ends up with (`groupComposerCommandItems`).
        Kind::Path => models(offer)
            .chain(threads(offer))
            .chain(machines(offer))
            .chain(paths(offer, &trigger.query))
            .collect(),
        // `#` lists pull requests, then threads.
        Kind::Pull => pull_rows(offer).chain(threads(offer)).collect(),
        Kind::Slash => slash(offer, &trigger.query),
        Kind::Skill => dollar(offer, &trigger.query),
    }
}

/// What the field holds after a row was chosen, and where the caret is then.
#[must_use]
pub fn apply(text: &str, trigger: &Trigger, pick: &Pick) -> (String, usize) {
    let words = match pick {
        Pick::Path(path) => format!("{} ", link::file_link(path)),
        Pick::Thread { id, title, .. } => format!("{} ", crate::forks::aside::link(title, id)),
        Pick::Machine { id, label } => format!("{} ", crate::forks::aside::machine(id, label).0),
        Pick::Pull(pull) => format!("{} ", pulls::chip(pull).0),
        Pick::Command(name) => format!("/{name} "),
        Pick::Skill(name) => format!("${name} "),
        Pick::Mention(written) => format!("{written} "),
        // The word goes, and the list of models opens.
        Pick::Model | Pick::Secret | Pick::Fork | Pick::Clear | Pick::Limits => String::new(),
    };
    trigger::replace(text, trigger, &words)
}

#[cfg(test)]
mod tests;
