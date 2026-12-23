//! What one line of a Codex rollout used (`Drivers/codexUsage.ts`).
//!
//! A `token_count` line carries the last request and the running total, with no
//! model and no speed, so those are carried from the lines before. A request
//! counts when the total moved by it; `token_usage_record` lines, where Codex
//! writes them, name each request by itself and are taken instead.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_prims::DateTimeUtc;

use crate::records::{Names, Provider, Record, Speed, Totals};

/// Every line that carries usage or says how to read it has one of these.
pub(crate) const MARKERS: [&str; 5] = [
    "\"token_count\"",
    "\"token_usage_record\"",
    "\"turn_context\"",
    "\"thread_settings_applied\"",
    "\"session_meta\"",
];

/// A fork copies its parent's history in a burst; its own usage follows a turn
/// of the model.
const FORK_COPY_MAX_GAP: i64 = 1000;

const INPUT: usize = 0;
const CACHED: usize = 1;
const WRITTEN: usize = 2;
const OUTPUT: usize = 3;
const REASONING: usize = 4;
const TOTAL: usize = 5;

/// `CodexTokenUsage`, in the order of its fields.
type Usage = [u64; 6];

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "checked to be a whole number from zero up"
)]
fn whole(value: &Value) -> Option<u64> {
    value.as_u64().or_else(|| {
        let number = value.as_f64()?;
        (number >= 0.0 && number.fract() == 0.0).then_some(number as u64)
    })
}

/// A count that says more cached, or less in all, than it can is no count.
fn checked(usage: Usage) -> Option<Usage> {
    let cached = usage[CACHED].checked_add(usage[WRITTEN])?;
    let both = usage[INPUT].checked_add(usage[OUTPUT])?;
    (cached <= usage[INPUT] && usage[REASONING] <= usage[OUTPUT] && usage[TOTAL] >= both)
        .then_some(usage)
}

fn usage(value: &Value) -> Option<Usage> {
    let input = whole(value.get("input_tokens")?)?;
    let output = whole(value.get("output_tokens")?)?;
    let optional = |name: &str, missing: u64| value.get(name).map_or(Some(missing), whole);
    checked([
        input,
        optional("cached_input_tokens", 0)?,
        optional("cache_write_input_tokens", 0)?,
        output,
        optional("reasoning_output_tokens", 0)?,
        optional("total_tokens", input.checked_add(output)?)?,
    ])
}

fn advance(previous: Option<Usage>, last: &Usage) -> Option<Usage> {
    let mut sum = previous.unwrap_or_default();
    for (total, more) in sum.iter_mut().zip(last) {
        *total = total.checked_add(*more)?;
    }
    checked(sum)
}

fn minus(from: &Usage, what: &Usage) -> Option<Usage> {
    let mut left = *from;
    for (left, what) in left.iter_mut().zip(what) {
        *left = left.checked_sub(*what)?;
    }
    checked(left)
}

/// What a request is billed as, fixed when it is read.
#[derive(Clone)]
struct Attribution {
    at: i64,
    model: Arc<str>,
    speed: Speed,
    /// The turn, where no line before has said the speed.
    turn: Option<Arc<str>>,
}

#[derive(Clone)]
struct Request {
    billed: Attribution,
    usage: Usage,
}

/// What was read of one rollout so far.
#[derive(Clone, Default)]
pub(crate) struct State {
    model: Option<Arc<str>>,
    speed: Speed,
    session: Arc<str>,
    saw_meta: bool,
    /// The turn of the last `turn_context` that named its model too.
    turn: Option<Arc<str>>,
    /// Only OpenAI's own requests have a speed to look up.
    openai: bool,
    saw_settings: bool,
    last_signature: Option<Usage>,
    cumulative: Option<Usage>,
    /// The time and request of the last start of the counters.
    sequence_start: Option<(i64, Usage)>,
    cumulative_at: Option<i64>,
    /// `token_usage_record`s without a response id since the last total.
    pending: Vec<Request>,
    ledger: bool,
    /// While the lines copied from a parent thread go by.
    fork_anchor: Option<i64>,
    malformed: Vec<i64>,
}

/// An interrupted turn can end before a total reports its last request. Those
/// are billed only when the records since the previous total explain the whole
/// gap; `last` is the final one.
fn unreported(
    previous: Option<Usage>,
    cumulative: &Usage,
    last: &Usage,
    pending: &[Request],
) -> Option<Vec<Request>> {
    let (previous, (end, before)) = (previous?, pending.split_last()?);
    let explained = (0..cumulative.len()).all(|key| {
        let sum: u64 = pending.iter().map(|request| request.usage[key]).sum();
        cumulative[key].checked_sub(previous[key]) == Some(sum)
    });
    if !explained {
        return None;
    }
    let rest = minus(&end.usage, last)?;
    let mut all = before.to_vec();
    all.push(Request {
        billed: end.billed.clone(),
        usage: rest,
    });
    all.retain(|request| request.usage[INPUT] + request.usage[OUTPUT] > 0);
    Some(all)
}

impl State {
    pub(crate) fn into_malformed(self) -> Vec<i64> {
        self.malformed
    }

    fn date(&mut self, at: i64) {
        self.cumulative_at = Some(self.cumulative_at.map_or(at, |held| held.max(at)));
    }

    /// A total that counts from zero forgets where the last count started.
    fn rebase(&mut self, cumulative: Usage, at: i64) {
        self.cumulative = Some(cumulative);
        self.date(at);
        self.pending.clear();
        if cumulative[INPUT] + cumulative[OUTPUT] == 0 {
            self.sequence_start = None;
        }
    }

    /// Whether the line is one of those a fork copied, which the parent's
    /// rollout bills.
    fn copied(&mut self, at: i64) -> bool {
        let Some(anchor) = self.fork_anchor else {
            return false;
        };
        if at - anchor < FORK_COPY_MAX_GAP {
            self.fork_anchor = Some(at);
            return true;
        }
        self.fork_anchor = None;
        self.last_signature = None;
        false
    }

    fn attribution(&self, at: i64) -> Option<Attribution> {
        Some(Attribution {
            at,
            model: Arc::clone(self.model.as_ref()?),
            speed: self.speed,
            turn: self.turn.clone().filter(|_| !self.saw_settings),
        })
    }

    fn record(&self, request: &Request, key: Option<String>) -> Record {
        let usage = &request.usage;
        Record {
            provider: Provider::Codex,
            at: request.billed.at,
            model: Arc::clone(&request.billed.model),
            priced_as: None,
            session: Arc::clone(&self.session),
            totals: Totals {
                // `input_tokens` holds the cached ones too.
                input: usage[INPUT] - usage[CACHED] - usage[WRITTEN],
                cached: usage[CACHED],
                created: usage[WRITTEN],
                created_1h: 0,
                output: usage[OUTPUT],
                reasoning: usage[REASONING],
            },
            cost: None,
            speed: request.billed.speed,
            calls: 0,
            key: key.map(Into::into),
            unresolved: (request.billed.turn.clone())
                .filter(|_| self.openai && !self.session.is_empty()),
        }
    }

    pub(crate) fn feed(&mut self, line: &[u8], names: &mut Names, records: &mut Vec<Record>) {
        let Ok(line) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let payload = &line["payload"];
        if !payload.is_object() {
            return;
        }
        let time = line["timestamp"].as_str().and_then(DateTimeUtc::parse);
        let at = time.map(DateTimeUtc::millis);
        match line["type"].as_str() {
            Some("session_meta") => self.meta(payload, at, names),
            Some("turn_context") => {
                self.ledger = false;
                let model = payload["model"].as_str();
                if let Some(model) = model {
                    self.model = (!model.is_empty()).then(|| names.of(model));
                }
                self.turn = (payload["turn_id"].as_str())
                    .filter(|turn| !turn.is_empty() && model.is_some_and(|m| !m.is_empty()))
                    .map(|turn| names.of(turn));
            }
            Some("token_usage_record") => {
                if let (Some(at), Some(usage)) = (at, usage(&payload["usage"])) {
                    self.ledger_entry(payload, at, usage, records);
                }
            }
            _ if payload["type"] == "thread_settings_applied" => {
                let settings = &payload["thread_settings"];
                if settings.is_object() {
                    self.saw_settings = true;
                    let tier = settings["service_tier"].as_str();
                    self.speed = match tier {
                        Some("priority" | "fast") => Speed::Fast,
                        Some("ultrafast") => Speed::Ultrafast,
                        _ => Speed::Standard,
                    };
                }
            }
            _ if payload["type"] == "token_count" => {
                let info = &payload["info"];
                if let (true, Some(at)) = (info.is_object(), at) {
                    self.count(info, at, records);
                }
            }
            _ => {}
        }
    }

    fn meta(&mut self, payload: &Value, at: Option<i64>, names: &mut Names) {
        // Only the first names this session; a fork copies its ancestors' too.
        if self.saw_meta {
            return;
        }
        self.saw_meta = true;
        let id = payload.get("id").filter(|id| !id.is_null());
        if let Some(id) = id.unwrap_or(&payload["session_id"]).as_str() {
            self.session = names.of(id);
        }
        self.openai = payload["model_provider"] == "openai";
        let spawned = &payload["source"]["subagent"]["thread_spawn"]["parent_thread_id"];
        if payload["forked_from_id"].is_string() || spawned.is_string() {
            self.fork_anchor = at;
        }
    }

    fn ledger_entry(&mut self, payload: &Value, at: i64, usage: Usage, records: &mut Vec<Record>) {
        let Some(billed) = self.attribution(at) else {
            return;
        };
        if self.copied(at) {
            return;
        }
        let request = Request { billed, usage };
        let Some(response) = payload["response_id"].as_str().filter(|id| !id.is_empty()) else {
            self.ledger = false;
            self.pending.push(request);
            return;
        };
        self.ledger = true;
        let pending = std::mem::take(&mut self.pending);
        for earlier in &pending {
            self.cumulative = advance(self.cumulative, &earlier.usage);
        }
        self.cumulative = advance(self.cumulative, &usage);
        self.date(at);
        records.extend(pending.iter().map(|earlier| self.record(earlier, None)));
        let key = json!(["codex", &*self.session, response]).to_string();
        records.push(self.record(&request, Some(key)));
    }

    /// A `token_count` line.
    fn count(&mut self, info: &Value, at: i64, records: &mut Vec<Record>) {
        let Some(billed) = self.attribution(at) else {
            return;
        };
        let last = usage(&info["last_token_usage"]);
        let raw = info.get("total_token_usage").filter(|raw| !raw.is_null());
        let cumulative = raw.and_then(usage);

        if self.copied(at) {
            // Billed in the parent, but it is where this session's totals start.
            if let Some(cumulative) = cumulative {
                self.rebase(cumulative, at);
            } else if let (None, Some(last)) = (raw, last)
                && Some(last) != self.last_signature
            {
                self.cumulative = advance(self.cumulative, &last);
                self.date(at);
            }
            self.last_signature = last;
            return;
        }
        // Totals can rewind on a resume and leave out compaction; where the
        // requests are named, those count.
        if self.ledger {
            if let Some(cumulative) = cumulative {
                self.rebase(cumulative, at);
            }
            return;
        }

        let (previous, previous_at) = (self.cumulative, self.cumulative_at);
        let pending = self.pending.clone();
        // A valid total is the next baseline even when its request is not valid.
        if let Some(cumulative) = cumulative {
            self.rebase(cumulative, at);
        }
        let Some(last) = last.filter(|_| raw.is_none() || cumulative.is_some()) else {
            self.malformed.push(at);
            return;
        };
        // No tokens: the line tells how full the context is, not of a request.
        if last[INPUT] + last[OUTPUT] == 0 {
            self.last_signature = None;
            return;
        }
        if cumulative.is_some() && cumulative == previous {
            return;
        }
        if last[INPUT].checked_add(last[OUTPUT]) != Some(last[TOTAL]) {
            self.malformed.push(at);
            return;
        }

        let mut earlier = Vec::new();
        if let Some(cumulative) = cumulative {
            // A resume in a new process starts the totals at this request.
            let restarted = cumulative == last;
            let start = (at, last);
            // Only the same line is a repeat; a later one can start the same way.
            if restarted && self.sequence_start == Some(start) {
                self.cumulative = previous;
                if previous_at.is_none() {
                    self.cumulative_at = None;
                }
                return;
            }
            let lowered = previous
                .is_some_and(|held| cumulative.iter().zip(&held).any(|(now, held)| now < held));
            let rewound = lowered && previous_at.is_some_and(|held| at > held);
            let reconciled = match previous {
                Some(held) if !rewound => (0..last.len())
                    .all(|key| cumulative[key].checked_sub(held[key]) == Some(last[key])),
                _ => minus(&cumulative, &last).is_some(),
            };
            if !restarted && !reconciled {
                let Some(bridged) = unreported(previous, &cumulative, &last, &pending) else {
                    // A total from before the baseline is a repeat, not the next
                    // baseline.
                    let repeated = previous_at.is_some_and(|held| {
                        at < held
                            || (at == held && lowered && cumulative[INPUT] + cumulative[OUTPUT] > 0)
                    });
                    if repeated {
                        self.cumulative = previous;
                        self.pending = pending;
                    }
                    self.malformed.push(at);
                    return;
                };
                earlier = bridged;
            } else if !restarted && rewound {
                // A rewound total vouches only for its own request: those read
                // before it can be neither billed nor ruled out.
                if let Some(end) = pending.last() {
                    let lost = pending.len() - usize::from(end.usage == last);
                    self.malformed.extend(std::iter::repeat_n(at, lost));
                }
            }
            if restarted {
                self.sequence_start = Some(start);
            }
        } else {
            if Some(last) == self.last_signature {
                return;
            }
            let Some(advanced) = advance(previous, &last) else {
                self.malformed.push(at);
                return;
            };
            self.cumulative = Some(advanced);
            self.date(at);
        }
        self.last_signature = Some(last);
        records.extend(earlier.iter().map(|request| self.record(request, None)));
        records.push(self.record(
            &Request {
                billed,
                usage: last,
            },
            None,
        ));
    }
}
