//! What a terminal shows while a script starts and runs: when the shell reads
//! commands, the script's lines and its exit code
//! (`observeTerminalCompletion` and `watchShellReadiness`).

use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use regex::Regex;
use talia_kernel::ShellEvent;
use talia_prims::Clock;
use talia_prims::js::{is_js_whitespace, trim_end};
use tokio::sync::watch;

use crate::text::cut_graphemes;

const LINE_LIMIT: usize = 400;
const PARTIAL_LINE_LIMIT: usize = 4_096;
/// Line editors turn bracketed paste on when they begin to read a command.
const PASTE_ON: &str = "\x1b[?2004h";
const PASTE_OFF: &str = "\x1b[?2004l";
/// Longer than one look at the shell's processes, so that a question at its
/// start is seen as a running command first.
const QUIET: Duration = Duration::from_secs(3);
/// A shell with an empty prompt never shows one.
const PROMPT: Duration = Duration::from_secs(1);

pub(super) type OnLine = Arc<dyn Fn(&str) + Send + Sync>;

/// Escape sequences, and the start of one that goes on in the next output.
fn without_control(text: &str) -> String {
    static ESCAPES: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b(?:\[[0-?]*[ -/]*|\][^\x07\x1b]*\x1b?|[ -/]*)$|\x1b[ -/]*[0-~]",
        )
        .ok()
    });
    let text = match &*ESCAPES {
        Some(escapes) => escapes.replace_all(text, ""),
        None => text.into(),
    };
    text.chars()
        .filter(|c| !matches!(c, '\0'..='\x08' | '\x0b' | '\x0c' | '\x0e'..='\x1f' | '\x7f'))
        .collect()
}

/// Whether a line editor reads, from output that may come in pieces.
#[derive(Default)]
struct LineEditor {
    reading: bool,
    carry: String,
}

impl LineEditor {
    fn output(&mut self, data: &str) {
        let text = std::mem::take(&mut self.carry) + data;
        match (text.rfind(PASTE_ON), text.rfind(PASTE_OFF)) {
            (None, None) => {}
            (on, off) => self.reading = on > off,
        }
        let keep = text.char_indices().rev().nth(PASTE_ON.len() - 2);
        self.carry = text[keep.map_or(0, |(at, _)| at)..].to_owned();
    }
}

/// How a script ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct End {
    /// `None` when the terminal was gone first.
    pub exit_code: Option<i64>,
    /// It was not typed: nobody may run it any more.
    pub skipped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shell {
    /// A line editor reads.
    Reads,
    /// Nothing happened for a while.
    Quiet,
    Exited,
}

#[derive(Clone, Default)]
struct Signals {
    end: Option<End>,
    prompt_returned: bool,
    shell: Option<Shell>,
    activity: u64,
    busy: bool,
}

/// The script's own output.
struct Script {
    sentinel: String,
    on_line: OnLine,
    /// The shell shows what is typed behind its prompt. A line that ends with
    /// one of these there is not output.
    typed: Vec<String>,
    /// The end of the output so far, without a newline.
    line: String,
    editor: LineEditor,
    /// The shell has one, so its prompt is back only when it reads.
    has_editor: bool,
}

#[derive(Default)]
struct State {
    script: Option<Script>,
    startup: LineEditor,
}

pub(super) struct Screen {
    state: Mutex<State>,
    signals: watch::Sender<Signals>,
}

impl Script {
    fn exit_code(&self, line: &str) -> Option<Option<i64>> {
        // The echo of what was typed has the sentinel without a number.
        for (at, _) in line.match_indices(&self.sentinel) {
            let rest = &line[at + self.sentinel.len()..];
            let digits = rest.strip_prefix('-').unwrap_or(rest);
            let count = digits.bytes().take_while(u8::is_ascii_digit).count();
            if count > 0 {
                let end = rest.len() - digits.len() + count;
                return Some(rest[..end].parse().ok());
            }
        }
        None
    }

    fn is_typed(&self, line: &str) -> bool {
        self.typed.iter().any(|typed| {
            line.strip_suffix(typed.as_str())
                .is_some_and(|before| before.chars().next_back().is_none_or(is_js_whitespace))
        })
    }
}

impl Screen {
    /// With a sentinel the lines and the end of the script are followed.
    pub fn new(script: Option<(String, OnLine)>) -> Self {
        let script = script.map(|(sentinel, on_line)| Script {
            sentinel,
            on_line,
            typed: Vec::new(),
            line: String::new(),
            editor: LineEditor::default(),
            has_editor: false,
        });
        Self {
            state: Mutex::new(State {
                script,
                startup: LineEditor::default(),
            }),
            signals: watch::Sender::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn settle(&self, exit_code: Option<i64>, skipped: bool) {
        self.signals.send_modify(|signals| {
            signals.end.get_or_insert(End { exit_code, skipped });
        });
    }

    fn prompt_returned(&self) {
        self.signals.send_modify(|it| it.prompt_returned = true);
    }

    fn line(&self, script: &Script, raw: &str) {
        if let Some(exit_code) = script.exit_code(raw) {
            return self.settle(exit_code, false);
        }
        let clean = without_control(raw);
        let clean = trim_end(&clean);
        if clean.is_empty() || clean.contains(&script.sentinel) || script.is_typed(clean) {
            return;
        }
        (script.on_line)(cut_graphemes(clean, LINE_LIMIT));
    }

    fn output(&self, script: &mut Script, data: &str) {
        script.editor.output(data);
        let text = std::mem::take(&mut script.line) + data;
        // A bare carriage return draws progress again in the same place.
        let text = text.replace("\r\n", "\n");
        let mut lines: Vec<&str> = text.split(['\r', '\n']).collect();
        let last = lines.pop().unwrap_or_default();
        // The sentinel has a line of its own, so the end is enough.
        let mut length = 0;
        let kept = last.char_indices().rev().take_while(|(_, c)| {
            length += c.len_utf16();
            length <= PARTIAL_LINE_LIMIT
        });
        let start = kept.last().map_or(last.len(), |(at, _)| at);
        script.line = last[start..].to_owned();
        for line in lines {
            self.line(script, line);
        }
        let ended = self.signals.borrow().end.is_some();
        if ended
            && (script.editor.reading || !script.has_editor)
            && !without_control(&script.line).is_empty()
        {
            self.prompt_returned();
        }
    }

    pub fn event(&self, event: &ShellEvent) {
        let mut state = self.state();
        let state = &mut *state;
        let gone = matches!(event, ShellEvent::Exited { .. } | ShellEvent::Closed);
        if let Some(script) = &mut state.script {
            match event {
                ShellEvent::Output(data) => self.output(script, data),
                _ if gone => self.abandon(false),
                _ => {}
            }
        }
        match event {
            // A new shell runs nothing.
            ShellEvent::Started => state.startup = LineEditor::default(),
            ShellEvent::Output(data) => state.startup.output(data),
            _ => {}
        }
        let reads = state.startup.reading;
        self.signals.send_modify(|signals| {
            signals.activity += 1;
            match event {
                ShellEvent::Started => signals.busy = false,
                ShellEvent::Activity { running } => signals.busy = *running,
                _ => {}
            }
            if gone {
                signals.shell.get_or_insert(Shell::Exited);
            } else if reads {
                signals.shell.get_or_insert(Shell::Reads);
            }
        });
    }

    /// The script will not run, or nobody will see its end.
    pub fn abandon(&self, skipped: bool) {
        self.settle(None, skipped);
        self.prompt_returned();
    }

    pub fn typed(&self, lines: Vec<String>) {
        if let Some(script) = &mut self.state().script {
            script.typed = lines;
        }
    }

    pub fn has_line_editor(&self) {
        if let Some(script) = &mut self.state().script {
            script.has_editor = true;
        }
    }

    /// A question of the shell's start files waits on a line without an end.
    fn show_partial_line(&self) {
        if let Some(script) = &mut self.state().script {
            let line = std::mem::take(&mut script.line);
            self.line(script, &line);
        }
    }

    /// Waits until the shell takes a command. What is typed earlier can be read
    /// by a question of its start files, and is lost to the shell.
    pub async fn shell(&self, clock: &dyn Clock) -> Shell {
        let mut signals = self.signals.subscribe();
        let quiet = async {
            loop {
                let seen = self.signals.borrow().activity;
                clock.sleep(QUIET).await;
                let (now, busy) = {
                    let signals = self.signals.borrow();
                    (signals.activity, signals.busy)
                };
                if now != seen {
                    continue;
                }
                if !busy {
                    return Shell::Quiet;
                }
                self.show_partial_line();
            }
        };
        let told = async {
            let found = signals.wait_for(|signals| signals.shell.is_some()).await;
            found.ok().and_then(|signals| signals.shell)
        };
        tokio::select! {
            biased;
            shell = told => shell.unwrap_or(Shell::Exited),
            shell = quiet => shell,
        }
    }

    /// Waits for the end, and shortly for the prompt after it: closing the
    /// terminal earlier would take the prompt for a sign of life.
    pub async fn end(&self, clock: &dyn Clock) -> End {
        let mut signals = self.signals.subscribe();
        let end = signals.wait_for(|signals| signals.end.is_some()).await;
        let end = end.ok().and_then(|signals| signals.end);
        tokio::select! {
            _ = signals.wait_for(|signals| signals.prompt_returned) => {}
            () = clock.sleep(PROMPT) => {}
        }
        end.unwrap_or(End {
            exit_code: None,
            skipped: false,
        })
    }
}
