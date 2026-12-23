//! What the log of a session says became of a prompt
//! (`AntigravityTurnOutcome.ts`). `agy` reports a failed call of Google's API as
//! words of the chat and `end_turn`; the log ends such a turn with an error step.

use std::any::Any;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use talia_acp::flavor::{OutcomeCheck, PromptFault, PromptOutcome};
use talia_acp::regex;
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::ProviderFailure;
use talia_prims::DateTimeUtc;
use talia_provider::failure::{FailureInput, provider_failure};

use crate::records::is_native_id;
use crate::records::managed;
use crate::session_files::proto_fields;

const USER_INPUT: i64 = 14;
const PLANNER_RESPONSE: i64 = 15;
const ERROR_MESSAGE: i64 = 17;
const DONE: i64 = 3;
/// The error leads the payload; a Go stack trace follows it.
const MAX_ERROR_PAYLOAD: i64 = 16_384;
const MAX_PLANNER_PAYLOAD: i64 = 1024 * 1024;

const QUOTA_MESSAGE: &str = "You have reached your Antigravity quota for this period.";

// The Go harness's rendering of a Google API error. A message stops at the next
// error, which is looked for by hand.
regex!(API_HEAD, r"Error [0-9]{3}, Message: ");
regex!(API_STATUS, r"^(?:[A-Z_]+|[0-9]{3}[^,\n]*)");
// Antigravity 1.5 with a Google account writes "STATUS (code NNN): message".
regex!(
    STATUS_ERROR,
    r"(?:^|[^A-Z_])([A-Z_]+) \(code ([0-9]{3})\): (\P{Cc}+)"
);
regex!(ERROR_JSON, r#"\{\s*"error"\s*:"#);
regex!(
    QUOTA_EXHAUSTED,
    r#"(?-u:\b)reason"?\s*:\s*"?QUOTA_EXHAUSTED(?-u:\b)"#
);
regex!(
    THINKING_SIGNATURE,
    r"(?-u:\b)messages\.[0-9]+\.content\.[0-9]+(?:\.thinking\.signature: Field required|: Invalid `signature` in `thinking` block)"
);
regex!(
    MEDIA_BUDGET,
    r"(?-u:\b)mediaresolve: request inline media budget exceeded(?-u:\b)"
);
regex!(
    RESET_TIMESTAMP,
    r#"(?-u:\b)quotaResetTimeStamp"?\s*:\s*"?([^\s\]",}]+)"#
);
regex!(
    RESET_DELAY,
    r#"(?-u:\b)quotaResetDelay"?\s*:\s*"?((?:[0-9]+(?:\.[0-9]+)?(?:ns|us|µs|μs|ms|h|m|s))+)[\s\]",}]"#
);
regex!(
    RETRY_DELAY,
    r#"(?-u:\b)retryDelay"?\s*:\s*"?((?:[0-9]+(?:\.[0-9]+)?(?:ns|us|µs|μs|ms|h|m|s))+)[\s\]",}]"#
);
regex!(
    RESETS_IN,
    r"(?-u:\b)Resets in ((?:[0-9]+(?:\.[0-9]+)?(?:ns|us|µs|μs|ms|h|m|s))+)(?:$|[^0-9A-Za-z_.]|\.(?:$|[^0-9]))"
);
regex!(
    DURATION_PART,
    r"([0-9]+(?:\.[0-9]+)?)(ns|us|µs|μs|ms|h|m|s)"
);
// How Go and Antigravity's stream reader write a dropped connection.
regex!(
    STREAM_IDLE,
    r"(?-u:\b)request failed: stream idle timeout(?-u:\b)"
);
regex!(
    TRANSPORT,
    r#"(?-u:\b)(?:stream reading error|request failed: (?:Post|Get) "https?://[^"\n]{1,512}"): (?:[^\n]{0,256}(?:unexpected EOF|connection reset by peer|broken pipe|network is unreachable|no such host|TLS handshake timeout|i/o timeout|context deadline exceeded|connection refused|use of closed network connection)|(?:[^\n]{0,255}[^A-Za-z0-9_\n])?EOF)(?:$|[^A-Za-z_])"#
);

const NETWORK_BANNER: &str =
    "There was a network issue connecting to the server, please try again.";

/// The last step of a prompt, and whether the model answered in its turn.
struct LastStep {
    kind: i64,
    payload: Vec<u8>,
    reached_model: bool,
    planner_final: bool,
}

/// Where a prompt began in the log of its session.
#[derive(Debug, Clone)]
struct Baseline {
    root: PathBuf,
    /// The file as it was; `None` for a log this prompt creates.
    identity: Option<(u64, u64)>,
    start: i64,
}

/// The check of one prompt.
#[derive(Debug)]
pub struct PromptLog {
    session: String,
    /// `None` when the log cannot be read: only the agent's own reason counts.
    baseline: Option<Baseline>,
    /// Where the turn's first prompt began, for one sent into a turn.
    turn_start: i64,
    steered: bool,
}

fn parts(session: &str) -> String {
    format!("{session}.db")
}

fn conversation(root: &Path, session: &str) -> Option<(PathBuf, (u64, u64))> {
    let name = parts(session);
    let (path, info) = managed(root, &["antigravity-acp", "conversations", &name], true)?;
    Some((path, (info.dev(), info.ino())))
}

fn open(file: &Path) -> rusqlite::Result<Connection> {
    let database = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    database.busy_timeout(Duration::from_millis(100))?;
    Ok(database)
}

fn has_steps(database: &Connection) -> rusqlite::Result<bool> {
    let query = "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'steps'";
    let found = database.query_row(query, [], |_| Ok(())).optional()?;
    Ok(found.is_some())
}

/// Where the next prompt's steps begin. `Err` when the log cannot be read.
fn last_index(file: &Path) -> rusqlite::Result<i64> {
    let database = open(file)?;
    if !has_steps(&database)? {
        return Ok(-1);
    }
    let index: Option<i64> =
        database.query_row("SELECT max(idx) AS idx FROM steps", [], |row| row.get(0))?;
    Ok(index.unwrap_or(-1))
}

/// Takes down where the prompt that is about to be sent begins. `turn` is the
/// check of the turn's first prompt, for a message into the turn. Blocks.
#[must_use]
pub fn watch(profile: &Path, session: &str, turn: Option<&PromptLog>) -> PromptLog {
    let mut log = PromptLog {
        session: session.to_owned(),
        baseline: None,
        turn_start: 0,
        steered: turn.is_some(),
    };
    if !is_native_id(session) {
        return log;
    }
    let Some(root) = std::fs::canonicalize(profile).ok() else {
        return log;
    };
    if managed(&root, &["antigravity-acp", "conversations"], false).is_none() {
        return log;
    }
    let (identity, start) = match conversation(&root, session) {
        Some((path, identity)) => (Some(identity), last_index(&path).ok()),
        None => {
            // A path that is there but fails the proof is a link or another
            // foreign entry.
            let path = root
                .join("antigravity-acp/conversations")
                .join(parts(session));
            match std::fs::symlink_metadata(path) {
                Err(error) if error.kind() == ErrorKind::NotFound => (None, Some(-1)),
                Ok(_) | Err(_) => {
                    tracing::warn!("the Antigravity session log is not this session's own file");
                    return log;
                }
            }
        }
    };
    let Some(start) = start else {
        tracing::warn!("could not read the Antigravity session log before the prompt");
        return log;
    };
    // A turn baseline from an earlier copy of this log has no bearing on this one.
    log.turn_start = turn
        .filter(|turn| turn.session == session)
        .and_then(|turn| turn.baseline.as_ref())
        .filter(|before| {
            before.root == root
                && before.start <= start
                && (before.identity.is_none() || before.identity == identity)
        })
        .map_or(start, |before| before.start);
    log.baseline = Some(Baseline {
        root,
        identity,
        start,
    });
    log
}

impl PromptLog {
    fn last_step(&self, baseline: &Baseline, file: &Path) -> rusqlite::Result<Option<LastStep>> {
        let database = open(file)?;
        if !has_steps(&database)? {
            return Ok(None);
        }
        let mut statement = database.prepare("SELECT name FROM pragma_table_info('steps')")?;
        let columns = statement.query_map([], |row| row.get::<_, String>(0))?;
        let columns: Vec<String> = columns.collect::<Result<_, _>>()?;
        let status = columns.iter().any(|it| it == "status");
        let format = columns.iter().any(|it| it == "step_format");
        let query = format!(
            "SELECT idx, step_type, {}, {}, substr(step_payload, 1, ?1) \
             FROM steps WHERE idx > ?2 ORDER BY idx DESC LIMIT 1",
            if status { "status" } else { "NULL" },
            if format { "step_format" } else { "NULL" },
        );
        type Row = (
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
            Option<Vec<u8>>,
        );
        let row: Option<Row> = database
            .query_row(&query, [MAX_ERROR_PAYLOAD, baseline.start], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .optional()?;
        let Some((index, Some(kind), status, step_format, payload)) = row else {
            return Ok(None);
        };
        let payload = payload.unwrap_or_default();
        let between = |low: i64, high: i64, kind: i64| -> rusqlite::Result<bool> {
            let query =
                "SELECT 1 FROM steps WHERE idx > ?1 AND idx < ?2 AND step_type = ?3 LIMIT 1";
            let found = database.query_row(query, [low, high, kind], |_| Ok(()));
            Ok(found.optional()?.is_some())
        };
        // A DONE planner step with calls still expects them to run.
        let mut planner_final = kind == PLANNER_RESPONSE && status == Some(DONE);
        // A steer's reply only counts once agy has read the steer.
        if planner_final && self.steered {
            planner_final = match index {
                Some(index) => between(baseline.start, index, USER_INPUT)?,
                None => false,
            };
        }
        if planner_final && format {
            planner_final = match index {
                Some(index) if step_format == Some(0) => {
                    let query = "SELECT step_payload FROM steps \
                                 WHERE idx = ?1 AND length(step_payload) <= ?2";
                    let full: Option<Option<Vec<u8>>> = database
                        .query_row(query, [index, MAX_PLANNER_PAYLOAD], |row| row.get(0))
                        .optional()?;
                    full.flatten()
                        .is_some_and(|it| has_tool_calls(&it) == Some(false))
                }
                _ => false,
            };
        }
        let reached_model = between(self.turn_start, i64::MAX, PLANNER_RESPONSE)?;
        Ok(Some(LastStep {
            kind,
            payload,
            reached_model,
            planner_final,
        }))
    }

    /// What became of the prompt: `now` is absent for a prompt given up long
    /// after its error, where a relative delay has no anchor. Blocks.
    #[must_use]
    pub fn outcome(&self, stop_reason: &str, now: Option<i64>) -> Option<PromptOutcome> {
        let step = self.baseline.as_ref().and_then(|before| {
            // The same file as before the prompt, or one this prompt created.
            let (path, identity) = conversation(&before.root, &self.session)?;
            if before.identity.is_some_and(|it| it != identity) {
                return None;
            }
            self.last_step(before, &path).unwrap_or_else(|_| {
                tracing::warn!("could not read the Antigravity session log after the prompt");
                None
            })
        });
        let failed = turn_failure(stop_reason, step.as_ref(), now);
        // The reply finished but `session/prompt` never answered.
        match failed {
            Some(fault) => Some(PromptOutcome::Failed(Box::new(fault))),
            None => (now.is_none() && step.is_some_and(|it| it.planner_final))
                .then_some(PromptOutcome::Completed),
        }
    }
}

/// Whether a `PLANNER_RESPONSE` payload holds calls; `None` when unreadable.
fn has_tool_calls(payload: &[u8]) -> Option<bool> {
    let fields = proto_fields(payload)?;
    let planner = fields.iter().find(|(field, _)| *field == 20)?.1;
    let planner = proto_fields(planner)?;
    Some(planner.iter().any(|(field, _)| *field == 7))
}

/// `resetAtFrom`
fn reset_at(text: &str, now: Option<i64>) -> Option<String> {
    let timestamp = RESET_TIMESTAMP
        .captures(text)
        .map(|found| found[1].to_owned());
    if let Some(timestamp) = timestamp.filter(|it| DateTimeUtc::parse(it).is_some()) {
        return Some(timestamp);
    }
    let delay = [&RESET_DELAY, &RETRY_DELAY, &RESETS_IN]
        .into_iter()
        .find_map(|pattern| Some(pattern.captures(text)?[1].to_owned()));
    let (delay, now) = (delay?, now?);
    let mut milliseconds = 0.0_f64;
    for part in DURATION_PART.captures_iter(&delay) {
        let unit = match &part[2] {
            "ns" => 1e-6,
            "us" | "µs" | "μs" => 1e-3,
            "ms" => 1.0,
            "s" => 1_000.0,
            "m" => 60_000.0,
            _ => 3_600_000.0,
        };
        milliseconds += part[1].parse::<f64>().unwrap_or(0.0) * unit;
    }
    if milliseconds <= 0.0 {
        return None;
    }
    #[expect(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
    let at = (now as f64 + milliseconds).trunc() as i64;
    Some(DateTimeUtc::from_millis(at)?.format_iso())
}

/// The HTTP status, the message and the name of the status.
fn api_error(text: &str) -> Option<(String, String, String)> {
    let heads: Vec<(usize, usize)> = API_HEAD
        .find_iter(text)
        .map(|found| (found.start(), found.end()))
        .collect();
    for &(start, end) in &heads {
        let Some(length) = text[end..].find(", Status: ") else {
            continue;
        };
        let stop = end + length;
        let cut_short = heads.iter().any(|&(next, _)| next >= end && next < stop);
        if length == 0 || cut_short {
            continue;
        }
        let Some(status) = API_STATUS.find(&text[stop + ", Status: ".len()..]) else {
            continue;
        };
        let code = text[start + "Error ".len()..start + "Error ".len() + 3].to_owned();
        return Some((code, text[end..stop].to_owned(), status.as_str().to_owned()));
    }
    let found = STATUS_ERROR.captures(text)?;
    Some((
        found[2].to_owned(),
        found[3].to_owned(),
        found[1].to_owned(),
    ))
}

/// The JSON object that opens at `start`.
fn balanced_object(text: &str, start: usize) -> Option<&str> {
    let (mut depth, mut in_string, mut escaped) = (0_usize, false, false);
    for (at, byte) in text.bytes().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&text[start..=at]);
                }
            }
            _ => {}
        }
    }
    None
}

/// The link of Google's request to verify the account, when the error asks it.
fn verification(text: &str) -> Option<Option<String>> {
    for found in ERROR_JSON.find_iter(text) {
        let Some(json) = balanced_object(text, found.start()) else {
            continue;
        };
        let Ok(response) = talia_json::parse(json) else {
            continue;
        };
        let error = &response["error"];
        if error["code"].as_f64() != Some(403.0)
            || error["status"] != "PERMISSION_DENIED"
            || !error["details"].is_array()
        {
            continue;
        }
        let info = error["details"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|detail| {
                let metadata = &detail["metadata"];
                detail["@type"] == "type.googleapis.com/google.rpc.ErrorInfo"
                    && detail["domain"] == "cloudcode-pa.googleapis.com"
                    && detail["reason"] == "VALIDATION_REQUIRED"
                    && (metadata.is_object() || metadata.is_null())
            });
        if let Some(info) = info {
            let url = info["metadata"]["validation_url"].as_str();
            return Some(url.map(str::to_owned));
        }
    }
    None
}

fn fault(failure: ProviderFailure) -> PromptFault {
    PromptFault {
        failure,
        broken: false,
        resume_with: None,
    }
}

/// `turnFailure`
fn turn_failure(
    stop_reason: &str,
    step: Option<&LastStep>,
    now: Option<i64>,
) -> Option<PromptFault> {
    let error = step
        .filter(|step| step.kind == ERROR_MESSAGE)
        .map(|step| String::from_utf8_lossy(&step.payload).into_owned());
    // The agent maps only the SDK's QUOTA_EXHAUSTED stop reason to `refusal`.
    if error.is_none() && stop_reason != "refusal" {
        return None;
    }
    let text = error.unwrap_or_default();
    let api = api_error(&text);
    let reset = reset_at(&text, now);
    if stop_reason == "refusal" || QUOTA_EXHAUSTED.is_match(&text) {
        return Some(fault(provider_failure(FailureInput {
            class: Some(FailureClass::UsageLimit),
            message: Some(QUOTA_MESSAGE),
            code: Some(api.as_ref().map_or("QUOTA_EXHAUSTED", |it| &it.2)),
            retryable: Some(true),
            reset_at: reset.as_deref(),
            ..FailureInput::default()
        })));
    }
    let broken = |message: &str, code: &str| PromptFault {
        broken: true,
        ..fault(provider_failure(FailureInput {
            class: Some(FailureClass::ProviderError),
            message: Some(message),
            code: Some(code),
            retryable: Some(true),
            ..FailureInput::default()
        }))
    };
    if THINKING_SIGNATURE.is_match(&text) {
        return Some(broken(
            "Antigravity's saved conversation can no longer be sent to the model. The next message starts a fresh Antigravity session with this thread's context.",
            "INVALID_THINKING_SIGNATURE",
        ));
    }
    if MEDIA_BUDGET.is_match(&text) {
        return Some(broken(
            "Antigravity's saved conversation holds more images, audio or video than it can send to the model. The next message starts a fresh Antigravity session with this thread's context.",
            "INLINE_MEDIA_BUDGET_EXCEEDED",
        ));
    }
    if let Some(url) = verification(&text) {
        return Some(fault(provider_failure(FailureInput {
            class: Some(FailureClass::PermissionError),
            message: Some("Verify your Google account, then retry this turn."),
            code: Some("VALIDATION_REQUIRED"),
            retryable: Some(false),
            verification_url: url.as_deref(),
            ..FailureInput::default()
        })));
    }
    let reached = step.is_some_and(|step| step.reached_model);
    let resume = reached.then_some("continue");
    let Some((http, message, status)) = api else {
        let idle = STREAM_IDLE.is_match(&text);
        if idle || text.contains(NETWORK_BANNER) || TRANSPORT.is_match(&text) {
            let (message, code) = if idle {
                (
                    "Antigravity timed out waiting for a response from the server. Retry this turn.",
                    "STREAM_IDLE_TIMEOUT",
                )
            } else {
                (
                    "There was a network issue connecting to Antigravity. Retry this turn.",
                    "NETWORK_ERROR",
                )
            };
            return Some(PromptFault {
                resume_with: resume,
                ..fault(provider_failure(FailureInput {
                    class: Some(FailureClass::TransportError),
                    message: Some(message),
                    code: Some(code),
                    retryable: Some(true),
                    ..FailureInput::default()
                }))
            });
        }
        return Some(fault(provider_failure(FailureInput {
            class: Some(FailureClass::ProviderError),
            message: Some("Antigravity stopped this turn because of an error."),
            ..FailureInput::default()
        })));
    };
    let limited = http == "429" || status == "RESOURCE_EXHAUSTED";
    // A 404 before the model answered is an unknown model; after, a passing error.
    let transient = http == "404" && reached;
    let class = if limited {
        FailureClass::UsageLimit
    } else {
        FailureClass::ProviderError
    };
    let server = http.parse::<u16>().is_ok_and(|it| it >= 500);
    Some(PromptFault {
        resume_with: transient.then_some("continue"),
        ..fault(provider_failure(FailureInput {
            class: Some(class),
            message: Some(talia_prims::js::trim(&message)),
            code: Some(&status),
            retryable: Some(limited || transient || server),
            reset_at: reset.as_deref(),
            ..FailureInput::default()
        }))
    })
}

/// The check that `talia-acp` asks after a prompt.
#[derive(Debug)]
pub(crate) struct Watch {
    pub log: std::sync::Arc<PromptLog>,
}

#[async_trait]
impl OutcomeCheck for Watch {
    async fn check(&self, stop_reason: &str, now: Option<i64>) -> Option<PromptOutcome> {
        let log = std::sync::Arc::clone(&self.log);
        let reason = stop_reason.to_owned();
        let read = tokio::task::spawn_blocking(move || log.outcome(&reason, now));
        read.await.unwrap_or_default()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
