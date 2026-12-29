//! Compacting a thread whose prompt cache has run out: the setting, when the offer stands, and how
//! the conversation names such a compaction. Upstream's `contextWindow.ts`, `handoff.ts` and
//! `idleCompactionOf`.

use std::collections::HashMap;

use serde_json::{Value, json};
use talia_prims::answer_files::split;

use crate::forks::lineage::Transfer;
use crate::rewind::ThreadRecord;
use crate::time::{Millis, millis};
use crate::wire::{Attempt, ProviderThread, ProviderTurn, Run, RuntimeRequest, TurnItem};

/// A smaller context is not worth a compaction.
pub const MIN_TOKENS: u64 = 200_000;

/// How long a prompt cache lasts, where the provider does not say.
const CACHE_TTL_MS: Millis = 70 * 60_000;

/// When an idle thread is compacted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    OnReturn,
    BeforeExpiry,
    Off,
}

impl Mode {
    pub const ALL: [Self; 3] = [Self::OnReturn, Self::BeforeExpiry, Self::Off];

    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::OnReturn => "onReturn",
            Self::BeforeExpiry => "beforeCacheExpires",
            Self::Off => "off",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::OnReturn => "When you return",
            Self::BeforeExpiry => "Before the cache expires (beta)",
            Self::Off => "Never",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.wire() == word)
    }
}

/// What the server's settings say for every provider. A server from before there were modes says
/// it in `compactIdleThreads`.
#[must_use]
pub fn global_mode(settings: &Value) -> Mode {
    if let Some(mode) = settings["idleCompaction"].as_str().and_then(Mode::parse) {
        return mode;
    }
    match &settings["compactIdleThreads"] {
        Value::String(word) => Mode::parse(word).unwrap_or_default(),
        Value::Bool(true) => Mode::BeforeExpiry,
        _ => Mode::OnReturn,
    }
}

/// What holds for a provider: its own choice, else the one for all.
#[must_use]
pub fn mode(settings: &Value, instance: &str) -> Mode {
    let own = settings["providerInstances"][instance]["config"]["idleCompaction"].as_str();
    own.and_then(Mode::parse)
        .unwrap_or_else(|| global_mode(settings))
}

/// Whether the server takes all three modes; an older one only knows on and off.
#[must_use]
pub fn reads_modes(settings: &Value) -> bool {
    !settings["idleCompaction"].is_null() || settings["compactIdleThreads"].is_string()
}

/// What to write so that `mode` holds (`idleCompactionPatch`).
#[must_use]
pub fn patch(settings: &Value, mode: Mode) -> Value {
    if !settings["idleCompaction"].is_null() {
        json!({"idleCompaction": mode.wire()})
    } else if reads_modes(settings) {
        json!({"compactIdleThreads": mode.wire()})
    } else {
        json!({"compactIdleThreads": mode == Mode::BeforeExpiry})
    }
}

/// `212345` as `212k`, as the web app's `formatContextWindowTokens` writes it.
#[must_use]
pub fn tokens(value: u64) -> String {
    let tenths = |count: u64| match count % 10 {
        0 => (count / 10).to_string(),
        rest => format!("{}.{rest}", count / 10),
    };
    let rounded = |unit: u64| value.saturating_add(unit / 2) / unit;
    match value {
        0..1_000 => value.to_string(),
        1_000..10_000 => format!("{}k", tenths(rounded(100))),
        10_000..999_500 => format!("{}k", rounded(1_000)),
        _ => format!("{}m", tenths(rounded(100_000))),
    }
}

/// Whether a message is a `/compact` request, with or without words after it.
fn asks_compaction(text: &str) -> bool {
    let start = text.get(..8);
    start.is_some_and(|start| start.eq_ignore_ascii_case("/compact"))
        && text[8..].chars().next().is_none_or(char::is_whitespace)
}

/// Whether the message goes behind a compaction of its own, while one is offered and the user has
/// not chosen to keep the whole history.
#[must_use]
pub fn compacts_first(keep_full_history: bool, text: &str) -> bool {
    !keep_full_history && !asks_compaction(text)
}

/// How full the context is, and since when it has lain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    pub used: u64,
    pub since: Millis,
    /// How long the provider keeps its prompt cache, where it says.
    pub ttl: Option<Millis>,
}

/// From when coming back to the thread means reading all of it again (`resumeCompactionAvailableAtMs`).
#[must_use]
pub fn available_at(driver: &str, usage: Usage) -> Option<Millis> {
    (driver == "claudeAgent" && usage.used >= MIN_TOKENS)
        .then(|| usage.since + usage.ttl.unwrap_or(CACHE_TTL_MS))
}

/// What a thread says that decides whether to offer a compaction. What the app knows beside it,
/// such as the mode and the chosen model, is not here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    pub usage: Option<Usage>,
    /// The provider's own question about it was answered "Don't ask again".
    pub dismissed: bool,
    /// A message waits for the user's word, as after Stop.
    pub held: bool,
    /// The provider instance the last turn ran with.
    pub last: Option<String>,
}

/// What [`facts`] reads of a thread.
pub(crate) struct Source<'a> {
    pub record: &'a ThreadRecord,
    pub runs: &'a [Run],
    pub attempts: &'a [Attempt],
    pub turns: &'a [ProviderTurn],
    pub agents: &'a [ProviderThread],
    pub active_agent: Option<&'a str>,
    pub transfers: &'a [Transfer],
    /// The newest compaction that finished: what was left after it, when, and by which agent.
    pub compaction: Vec<Compacted>,
}

/// A compaction that finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Compacted {
    pub after: Option<u64>,
    pub at: Millis,
    pub agent: Option<String>,
}

pub(crate) fn facts(source: &Source<'_>, requests: &HashMap<String, RuntimeRequest>) -> Facts {
    let last = source.runs.iter().rev().find(|run| {
        run.status != "rolled_back"
            && (run.started_at.is_some()
                || (run.status == "starting" && run.context_handoff_id.is_some()))
    });
    Facts {
        usage: usage(source),
        dismissed: requests.values().any(never_ask),
        held: { source.runs.iter() }
            .any(|run| run.status == "queued" && run.queue_held == Some(true)),
        last: last
            .and_then(|run| run.model_selection.as_ref())
            .map(|selection| selection.instance_id.clone()),
    }
}

/// `deriveLatestContextWindowSnapshot` over `latestProviderTurnTokenUsage`.
fn usage(source: &Source<'_>) -> Option<Usage> {
    let rolled_back = |attempt: &str| {
        let attempt = source.attempts.iter().find(|one| one.id == attempt);
        attempt.is_some_and(|attempt| {
            { source.runs.iter() }
                .any(|run| run.id == attempt.run_id && run.status == "rolled_back")
        })
    };
    let agent = source
        .active_agent
        .and_then(|id| source.agents.iter().find(|agent| agent.id == id));
    let of_turns = { source.turns.iter() }
        .filter(|turn| !turn.run_attempt_id.as_deref().is_some_and(rolled_back))
        .filter(|turn| {
            agent.is_none_or(|agent| turn.provider_thread_id.as_ref() == Some(&agent.id))
        })
        .filter_map(|turn| turn.token_usage.as_ref())
        .filter_map(|usage| Some((millis(&usage.updated_at)?, usage)))
        // Of equal ones the later.
        .max_by_key(|(at, _)| *at);
    let live = of_turns.or_else(|| {
        if agent.is_some_and(|agent| agent.context_usage.is_some()) {
            return None;
        }
        forked(source)
    });
    let live = live.map(|(at, usage)| Usage {
        used: usage.context.used_tokens,
        since: at,
        ttl: usage
            .prompt_cache_ttl_ms
            .and_then(|ttl| Millis::try_from(ttl).ok()),
    });
    let said = live.or_else(|| {
        let agent = agent?;
        Some(Usage {
            used: agent.context_usage?.used_tokens,
            since: millis(&agent.updated_at)?,
            ttl: None,
        })
    });
    // How long the cache lasts is what the newest turn says, whatever the size is taken from.
    let ttl = live.and_then(|live| live.ttl);
    let active = agent.map(|agent| agent.id.as_str());
    let compaction = { source.compaction.iter() }.rfind(|one| {
        let agent = one.agent.as_deref();
        agent.is_none_or(|id| active.is_none_or(|active| id == active))
    });
    match compaction {
        Some(one) if said.is_none_or(|said| one.at > said.since) => Some(Usage {
            used: one.after?,
            since: one.at,
            ttl,
        }),
        _ => said,
    }
}

/// A fork that has not run yet starts with its source's history.
fn forked<'a>(source: &Source<'a>) -> Option<(Millis, &'a crate::wire::TokenUsage)> {
    let from = source.record.forked_from.as_ref()?;
    if from.kind != "run" {
        return None;
    }
    let transfer = source.transfers.iter().find(|transfer| {
        transfer.kind == "fork"
            && transfer.target_thread_id == source.record.id
            && transfer.source_thread_id == from.thread_id
            && transfer.source_point["runId"].as_str() == from.run_id.as_deref()
            && transfer.source_provider_instance_id.as_deref()
                == Some(&source.record.model_selection.instance_id)
            && (transfer.status == "pending" || transfer.resolution["strategy"] == "native_fork")
    })?;
    let usage = transfer.source_token_usage.as_ref()?;
    Some((millis(&usage.updated_at)?, usage))
}

/// The choice of the provider's question that ends the asking.
const NEVER: &str = "Don't ask again";

/// Whether an answer to the provider's question said to stop asking (`hasDismissedResumeCompaction`).
fn never_ask(request: &RuntimeRequest) -> bool {
    request.kind == "user_input"
        && request.status == "resolved"
        && request.answers.as_object().is_some_and(|answers| {
            // Files that went with the choice stand under it.
            let chosen = |answer: &Value| answer.as_str().map(|answer| split(answer).0 == NEVER);
            { answers.iter() }
                .any(|(question, answer)| is_question(question) && chosen(answer) == Some(true))
        })
}

/// `This session is 2h 5m old and uses 212,345 tokens. Compact it before continuing?`
fn is_question(words: &str) -> bool {
    let digits = |word: &str, most: usize| {
        !word.is_empty() && word.len() <= most && word.bytes().all(|byte| byte.is_ascii_digit())
    };
    let run = || {
        let words = words.strip_prefix("This session is ")?;
        let (age, count) = words.split_once(" old and uses ")?;
        let count = count.strip_suffix(" tokens. Compact it before continuing?")?;
        let minutes = |part: &str| {
            part.strip_suffix('m')
                .is_some_and(|m| digits(m, usize::MAX))
        };
        let age_ok = match age.split_once(' ') {
            Some((hours, rest)) => {
                let hours = hours.strip_suffix('h');
                hours.is_some_and(|h| digits(h, usize::MAX)) && minutes(rest)
            }
            None => minutes(age),
        };
        let mut groups = count.split(',');
        let first = groups.next().is_some_and(|first| digits(first, 3));
        Some(age_ok && first && groups.all(|group| group.len() == 3 && digits(group, 3)))
    };
    run() == Some(true)
}

/// Why a compaction was asked for by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// With the message of a user who came back.
    OnReturn,
    /// By the server, before the cache ran out.
    BeforeExpiry,
}

impl Reason {
    /// What the working line or the live line says.
    #[must_use]
    pub fn compacting(self) -> &'static str {
        match self {
            Self::OnReturn => "Compacting\u{2026}",
            Self::BeforeExpiry => "Compacting before the cache expires\u{2026}",
        }
    }

    /// What the line of one that worked says.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::OnReturn => "Context compacted before sending",
            Self::BeforeExpiry => "Auto-compacted before cache expiry",
        }
    }
}

/// `idleCompactionOf`: whether a message is such a request.
pub(crate) fn reason(item: &TurnItem) -> Option<Reason> {
    let attached = item.attachments.as_ref().is_some_and(|all| !all.is_empty());
    let text = item.text.as_deref().unwrap_or_default();
    if item.kind != "user_message" || !super::compact::is_command(text, attached) {
        return None;
    }
    match item.idle_compaction.as_deref() {
        Some("onReturn") => Some(Reason::OnReturn),
        Some("beforeCacheExpires") => Some(Reason::BeforeExpiry),
        Some(_) => None,
        None => (item.created_by.as_deref() == Some("agent")
            && item.creation_source.as_deref() == Some("server"))
        .then_some(Reason::BeforeExpiry),
    }
}

/// Whether a handoff of the history stands between the last turn and the provider `chosen`
/// (`resolvePendingHandoff`). `providers` is the server's own list.
#[must_use]
pub fn hands_over(facts: &Facts, providers: &Value, chosen: &str) -> bool {
    let Some(last) = facts.last.as_deref() else {
        return false;
    };
    if last == chosen {
        return false;
    }
    let find = |instance: &str| {
        let all = providers.as_array()?;
        all.iter().find(|one| one["instanceId"] == instance)
    };
    let (source, target) = (find(last), find(chosen));
    let key = |one: Option<&Value>| {
        let key = one.and_then(|one| one["continuation"]["groupKey"].as_str());
        key.map(str::to_owned)
    };
    let driver = |one: Option<&Value>| one.map(|one| one["driver"].clone());
    let group = key(source);
    group.is_none() || driver(source) != driver(target) || group != key(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::ThreadFold;

    /// What `tests/upstream/idle-compaction.mjs` recorded of the web app's own code.
    fn upstream() -> Value {
        let recorded = include_str!("../../tests/upstream/expected/idle-compaction.json");
        serde_json::from_str(recorded).unwrap()
    }

    fn list(value: &Value) -> &[Value] {
        value.as_array().unwrap()
    }

    #[test]
    fn settings_say_what_upstreams_do() {
        for case in list(&upstream()["settings"]) {
            let settings = &case["settings"];
            assert_eq!(global_mode(settings).wire(), case["global"], "{settings}");
            assert_eq!(
                mode(settings, "claude").wire(),
                case["claude"],
                "{settings}"
            );
            assert_eq!(reads_modes(settings), case["reads"], "{settings}");
            let patches = Mode::ALL.map(|mode| patch(settings, mode));
            assert_eq!(json!(patches), case["patches"], "{settings}");
        }
    }

    #[test]
    fn a_conversation_is_offered_as_upstream_offers_it() {
        let recorded = upstream();
        for case in list(&recorded["conversations"]) {
            let name = &case["name"];
            let mut projection = case["projection"].clone();
            let rows: Vec<Value> = list(&projection["turnItems"])
                .iter()
                .map(|item| json!({"visibility": "local", "item": item}))
                .collect();
            projection["visibleTurnItems"] = json!(rows);
            let mut fold = ThreadFold::new("t");
            let snapshot =
                json!({"kind": "snapshot", "snapshotSequence": 1, "projection": projection});
            fold.apply(serde_json::from_value(snapshot).unwrap())
                .unwrap();
            let facts = fold.view().resume.clone();

            let usage = facts
                .usage
                .map(|usage| (usage.used, usage.since, usage.ttl));
            let expected = &case["usage"];
            let expected = expected.is_object().then(|| {
                let since = millis(expected["since"].as_str().unwrap()).unwrap();
                let used = expected["used"].as_u64().unwrap();
                (used, since, expected["ttl"].as_i64())
            });
            assert_eq!(usage, expected, "{name}");
            let at = facts
                .usage
                .and_then(|usage| available_at("claudeAgent", usage));
            assert_eq!(at, case["availableAt"].as_i64(), "{name}");
            assert_eq!(facts.dismissed, case["dismissed"], "{name}");
            for chosen in list(&case["handsOver"]) {
                let to = chosen[0].as_str().unwrap();
                let over = hands_over(&facts, &recorded["providers"], to);
                assert_eq!(over, chosen[1], "{name} to {to}");
            }
        }
    }

    #[test]
    fn never_with_a_file_is_never() {
        let file = talia_prims::answer_files::line("file", "a.txt", "/files/a.txt", None).unwrap();
        for (answer, never) in [
            (NEVER.to_owned(), true),
            (format!("{NEVER}\n\n{file}"), true),
            (format!("{NEVER}\n\nabout this"), false),
            (format!("Keep full history\n\n{file}"), false),
        ] {
            let question = "This session is 2h 5m old and uses 212,345 tokens. \
                Compact it before continuing?";
            let request = json!({"id": "r", "kind": "user_input", "status": "resolved",
                "answers": {question: answer}});
            let request: RuntimeRequest = serde_json::from_value(request).unwrap();
            assert_eq!(never_ask(&request), never, "{answer:?}");
        }
    }

    #[test]
    fn messages_and_numbers_are_read_as_upstream_reads_them() {
        let recorded = upstream();
        for case in list(&recorded["messages"]) {
            let mut item = case["message"].clone();
            item["type"] = json!("user_message");
            let item: TurnItem = serde_json::from_value(item).unwrap();
            let reason = reason(&item).map(|reason| match reason {
                Reason::OnReturn => "onReturn",
                Reason::BeforeExpiry => "beforeCacheExpires",
            });
            assert_eq!(json!(reason), case["reason"], "{}", case["message"]);
        }
        for case in list(&recorded["typed"]) {
            let text = case[0].as_str().unwrap();
            assert_eq!(!compacts_first(false, text), case[1], "{text:?}");
        }
        for case in list(&recorded["questions"]) {
            let words = case[0].as_str().unwrap();
            assert_eq!(is_question(words), case[1], "{words:?}");
        }
        let context = include_str!("../../tests/upstream/expected/context.json");
        let context: Value = serde_json::from_str(context).unwrap();
        for case in list(&context["tokens"]) {
            let value = case[0].as_u64().unwrap();
            assert_eq!(json!(tokens(value)), case[1], "{value}");
        }
    }
}
