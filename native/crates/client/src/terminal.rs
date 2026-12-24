//! Terminals one can type in: the requests, and what their answers mean.

pub mod context;
pub mod kept;
pub mod links;
pub mod search;
mod vt;

use serde::Deserialize;
use serde_json::{Value, json};

pub use vt::{
    Color, Cursor, Key, Match, Mods, Pointer, Reading, Row, Run, Screen, Select, Shape, Size,
    Style, Vt,
};

/// The longest `data` of one `terminal.write`, in UTF-16 units (`TERMINAL_WRITE_MAX_LENGTH`).
const WRITE_MAX: usize = 65_536;

const PASTE_START: &str = "\x1b[200~";

/// The folder a shell starts in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub cwd: String,
    /// The project's folder.
    pub root: String,
    /// The thread works in a worktree of its own, which is `cwd`.
    pub worktree: bool,
}

/// `terminal.open`, as the web app opens a shell of a thread.
#[must_use]
pub fn open(thread: &str, terminal: &str, place: &Place, size: Size) -> Value {
    let mut env = json!({"T3CODE_PROJECT_ROOT": place.root});
    if place.worktree {
        env["T3CODE_WORKTREE_PATH"] = place.cwd.as_str().into();
    }
    let mut payload = json!({
        "threadId": thread, "terminalId": terminal, "cwd": place.cwd,
        "cols": size.cols, "rows": size.rows, "env": env,
    });
    if place.worktree {
        payload["worktreePath"] = place.cwd.as_str().into();
    }
    payload
}

/// `terminal.attach` to what [`open`] opened. It is sent again after a reconnect: then a server
/// that has restarted opens the shell again, and one whose terminal was closed meanwhile does not.
#[must_use]
pub fn attach(thread: &str, terminal: &str, place: &Place, size: Size) -> Value {
    let mut payload = open(thread, terminal, place, size);
    payload["resume"] = true.into();
    payload
}

#[must_use]
pub fn resize(thread: &str, terminal: &str, size: Size) -> Value {
    json!({"threadId": thread, "terminalId": terminal, "cols": size.cols, "rows": size.rows})
}

/// Ends the shell and forgets what it printed.
#[must_use]
pub fn close(thread: &str, terminal: &str) -> Value {
    json!({"threadId": thread, "terminalId": terminal, "deleteHistory": true})
}

/// What goes to the program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// Typed or pasted.
    Typed(String),
    /// The screen's answer to a question of the program.
    Reply(String),
}

/// `terminal.write`, as many as it takes, to be sent one after the other. A long one is marked so
/// that the server writes its parts as one (`terminalWritePhase`).
#[must_use]
pub fn writes(thread: &str, terminal: &str, input: &Input) -> Vec<Value> {
    let (data, reply) = match input {
        Input::Typed(data) => (data, false),
        Input::Reply(data) => (data, true),
    };
    let mut chunks = Vec::new();
    let mut rest = data.as_str();
    while !rest.is_empty() {
        let mut units = 0;
        let end = rest
            .char_indices()
            .find(|(_, c)| {
                units += c.len_utf16();
                units > WRITE_MAX
            })
            .map_or(rest.len(), |(at, _)| at);
        let (chunk, left) = rest.split_at(end);
        chunks.push(chunk);
        rest = left;
    }
    let count = chunks.len();
    let kind = if data.starts_with(PASTE_START) {
        "bracketedPaste"
    } else {
        "plainWrite"
    };
    { chunks.into_iter().enumerate() }
        .map(|(index, chunk)| {
            let mut payload = json!({"threadId": thread, "terminalId": terminal, "data": chunk});
            if reply {
                payload["reply"] = true.into();
            } else if count > 1 {
                payload[kind] = match index {
                    0 => "start",
                    _ if index + 1 == count => "end",
                    _ => "continue",
                }
                .into();
            }
            payload
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    #[default]
    Starting,
    Running,
    Exited,
    Error,
}

/// What `terminal.attach` tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// All there is, at the start and after a restart or a reconnect.
    Snapshot {
        history: String,
        /// The grid of the shell, which every viewer draws.
        size: Option<Size>,
        status: Status,
        error: Option<String>,
    },
    Output(String),
    /// The screen was emptied; the text is the start of an escape sequence that was cut.
    Cleared(String),
    Exited,
    /// Closed by someone else.
    Closed,
    Error(String),
    /// The grid of the shell is another one.
    Size(Size),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Event {
    Snapshot {
        snapshot: Snapshot,
    },
    Restarted {
        snapshot: Snapshot,
    },
    Output {
        data: String,
    },
    Cleared {
        #[serde(default, rename = "pendingControlSequence")]
        pending: String,
    },
    Exited {},
    Closed {},
    Error {
        message: String,
    },
    Activity {
        cols: Option<u16>,
        rows: Option<u16>,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct Snapshot {
    #[serde(default)]
    history: String,
    #[serde(default, deserialize_with = "status")]
    status: Status,
    cols: Option<u16>,
    rows: Option<u16>,
    error: Option<String>,
}

/// A status of a newer server does not cost the screen: the shell is taken to be there.
fn status<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Status, D::Error> {
    let value = serde_json::Value::deserialize(value)?;
    Ok(Status::deserialize(value).unwrap_or(Status::Running))
}

fn grid(cols: Option<u16>, rows: Option<u16>) -> Option<Size> {
    Some(Size::new(cols?, rows?))
}

/// One event of the stream. None for what changes nothing here.
#[must_use]
pub fn heard(event: &Value) -> Option<Heard> {
    Some(match Event::deserialize(event).ok()? {
        Event::Snapshot { snapshot } | Event::Restarted { snapshot } => Heard::Snapshot {
            size: grid(snapshot.cols, snapshot.rows),
            history: snapshot.history,
            status: snapshot.status,
            error: snapshot.error,
        },
        Event::Output { data } => Heard::Output(data),
        Event::Cleared { pending } => Heard::Cleared(pending),
        Event::Exited {} => Heard::Exited,
        Event::Closed {} => Heard::Closed,
        Event::Error { message } => Heard::Error(message),
        Event::Activity { cols, rows } => Heard::Size(grid(cols, rows)?),
        Event::Other => return None,
    })
}

/// A terminal as `subscribeTerminalMetadata` lists it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub thread_id: String,
    pub terminal_id: String,
    /// The running program, or `Terminal 1` while the shell is idle.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub has_running_subprocess: bool,
    /// How the last command ended, where the shell tells.
    #[serde(default)]
    pub last_command_exit_code: Option<i64>,
    #[serde(default)]
    status: String,
}

impl Listed {
    /// It has no shell, which ended by itself or did not start; the server keeps what it printed.
    #[must_use]
    pub fn has_ended(&self) -> bool {
        matches!(self.status.as_str(), "exited" | "error")
    }
}

/// Brings the list up to date with one event of `subscribeTerminalMetadata`.
pub fn list(terminals: &mut Vec<Listed>, event: &Value) {
    let parse = |value: &Value| Listed::deserialize(value).ok();
    let same = |one: &Listed, thread: &str, terminal: &str| {
        one.thread_id == thread && one.terminal_id == terminal
    };
    match event["type"].as_str() {
        Some("snapshot") => {
            let all = event["terminals"].as_array();
            *terminals = all.into_iter().flatten().filter_map(parse).collect();
        }
        Some("upsert") => {
            let Some(new) = parse(&event["terminal"]) else {
                return;
            };
            terminals.retain(|one| !same(one, &new.thread_id, &new.terminal_id));
            terminals.push(new);
        }
        Some("remove") => {
            let thread = event["threadId"].as_str().unwrap_or_default();
            let terminal = event["terminalId"].as_str().unwrap_or_default();
            terminals.retain(|one| !same(one, thread, terminal));
        }
        _ => {}
    }
}

/// The number in `term-3`, `terminal-3` and `term-3-<uuid>` (`terminalNumber`).
#[must_use]
pub fn number(terminal: &str) -> Option<&str> {
    let lower = terminal.get(..9).map(str::to_ascii_lowercase);
    let rest = if lower.as_deref() == Some("terminal-") {
        &terminal[9..]
    } else {
        let start = terminal.get(..5)?;
        start
            .eq_ignore_ascii_case("term-")
            .then(|| &terminal[5..])?
    };
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (number, suffix) = rest.split_at(end);
    let uuid = |suffix: &str| {
        let parts: Vec<_> = suffix.split('-').collect();
        parts.len() == 6 && parts[0].is_empty() && { parts[1..].iter().zip([8, 4, 4, 4, 12]) }.all(
            |(part, length)| part.len() == length && part.bytes().all(|b| b.is_ascii_hexdigit()),
        )
    };
    (!number.is_empty() && (suffix.is_empty() || uuid(suffix))).then_some(number)
}

/// What a terminal's tab says (`resolveTerminalSessionLabel`).
#[must_use]
pub fn label(terminal: &str, listed: Option<&Listed>) -> String {
    let fallback =
        number(terminal).map_or_else(|| terminal.to_owned(), |n| format!("Terminal {n}"));
    let Some(listed) = listed else {
        return fallback;
    };
    let label = listed.label.trim();
    let idle = !listed.has_running_subprocess && label == fallback;
    if label.is_empty() || idle {
        fallback
    } else {
        label.to_owned()
    }
}

/// The id of a new terminal: the lowest number none of `used` has (`nextTerminalId`). `suffix` is
/// for when the server's terminals are not known yet, so that no unseen one is met.
#[must_use]
pub fn next_id<'a>(used: impl IntoIterator<Item = &'a str>, suffix: Option<&str>) -> String {
    let used: Vec<_> = used.into_iter().filter_map(number).collect();
    let mut next = 1;
    while used.contains(&next.to_string().as_str()) {
        next += 1;
    }
    match suffix {
        Some(suffix) => format!("term-{next}-{suffix}"),
        None => format!("term-{next}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(worktree: bool) -> Place {
        Place {
            cwd: "/repo/wt".to_owned(),
            root: "/repo".to_owned(),
            worktree,
        }
    }

    #[test]
    fn a_shell_opens_with_the_variables_the_web_app_gives_it() {
        let size = Size::new(100, 30);
        let payload = open("t", "term-1", &place(true), size);
        assert_eq!(
            payload,
            json!({
                "threadId": "t", "terminalId": "term-1", "cwd": "/repo/wt",
                "worktreePath": "/repo/wt", "cols": 100, "rows": 30,
                "env": {"T3CODE_PROJECT_ROOT": "/repo", "T3CODE_WORKTREE_PATH": "/repo/wt"},
            })
        );
        assert_eq!(
            open("t", "term-1", &place(false), size)["worktreePath"],
            Value::Null
        );
        assert_eq!(attach("t", "term-1", &place(false), size)["resume"], true);
    }

    #[test]
    fn a_long_paste_goes_in_parts_that_say_so() {
        let typed = writes("t", "a", &Input::Typed("ls\r".to_owned()));
        assert_eq!(
            typed,
            [json!({"threadId": "t", "terminalId": "a", "data": "ls\r"})]
        );
        // The pair of the last letter may not be cut.
        let long = format!(
            "{PASTE_START}{}😀z",
            "a".repeat(WRITE_MAX - PASTE_START.len() - 1)
        );
        let parts = writes("t", "a", &Input::Typed(long.clone()));
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0]["bracketedPaste"], "start");
        assert_eq!(parts[1]["bracketedPaste"], "end");
        assert_eq!(parts[1]["data"], "😀z");
        let joined: String = { parts.iter() }
            .filter_map(|part| part["data"].as_str())
            .collect();
        assert_eq!(joined, long);
        let reply = writes("t", "a", &Input::Reply("\x1b[1;1R".to_owned()));
        assert_eq!(reply[0]["reply"], true);
    }

    #[test]
    fn the_stream_is_read() {
        let snapshot = json!({"type": "snapshot", "snapshot": {
            "history": "$ ", "status": "running", "cols": 80, "rows": 24, "pid": 7,
        }});
        assert_eq!(
            heard(&snapshot),
            Some(Heard::Snapshot {
                history: "$ ".to_owned(),
                size: Some(Size::new(80, 24)),
                status: Status::Running,
                error: None,
            })
        );
        let output = json!({"type": "output", "data": "x"});
        assert_eq!(heard(&output), Some(Heard::Output("x".to_owned())));
        let grid = json!({"type": "activity", "hasRunningSubprocess": true, "cols": 40, "rows": 9});
        assert_eq!(heard(&grid), Some(Heard::Size(Size::new(40, 9))));
        assert_eq!(heard(&json!({"type": "activity", "label": "vim"})), None);
        assert_eq!(heard(&json!({"type": "new kind"})), None);
        let exited = json!({"type": "exited", "exitCode": 0, "exitSignal": null});
        assert_eq!(heard(&exited), Some(Heard::Exited));
    }

    #[test]
    fn a_status_of_a_newer_server_keeps_the_screen() {
        let snapshot = json!({"type": "snapshot", "snapshot": {
            "history": "$ ", "status": "suspended", "cols": 80, "rows": 24,
        }});
        assert_eq!(
            heard(&snapshot),
            Some(Heard::Snapshot {
                history: "$ ".to_owned(),
                size: Some(Size::new(80, 24)),
                status: Status::Running,
                error: None,
            })
        );
    }

    #[test]
    fn terminals_are_numbered_and_named_as_the_web_app_does() {
        let uuid = "term-2-0f8fad5b-d9cb-469f-a165-70867728950e";
        assert_eq!(number(uuid), Some("2"));
        assert_eq!(number("Terminal-12"), Some("12"));
        assert_eq!(number("term-2-x"), None);
        assert_eq!(number("setup-1"), None);
        assert_eq!(next_id(["term-1", uuid, "term-4"], None), "term-3");
        assert_eq!(next_id([], Some("x")), "term-1-x");
        let mut listed = Vec::new();
        let one = json!({"threadId": "t", "terminalId": "term-1", "label": "Terminal 1"});
        list(
            &mut listed,
            &json!({"type": "snapshot", "terminals": [one]}),
        );
        assert_eq!(label("term-1", listed.first()), "Terminal 1");
        let vim = json!({"type": "upsert", "terminal": {
            "threadId": "t", "terminalId": "term-1", "label": "vim", "hasRunningSubprocess": true,
        }});
        list(&mut listed, &vim);
        assert_eq!(listed.len(), 1);
        assert_eq!(label("term-1", listed.first()), "vim");
        list(
            &mut listed,
            &json!({"type": "remove", "threadId": "t", "terminalId": "term-1"}),
        );
        assert!(listed.is_empty());
        assert_eq!(label("build", None), "build");
    }
}
