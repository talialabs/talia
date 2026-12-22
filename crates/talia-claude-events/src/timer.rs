//! Commands that only wait: `sleep 60; echo done` in the background is a timer
//! the agent set to check back.

use crate::failure::regex;

// `CLAUDE_SLEEP_TIMER_START`: plain, computed and variable durations, quoted or
// not.
regex!(
    START,
    r#"^[ \t\n]*sleep(?:[ \t]+(?:(?:\.?[0-9](?-u:[\w.])*|\$\(\([0-9\s+*/%-]+\)\)|\$\{(?-u:\w)+(?::?[-=][0-9](?-u:[\w.])*)?\}|\$(?-u:\w)+)|"(?:\.?[0-9](?-u:[\w.])*|\$\(\([0-9\s+*/%-]+\)\)|\$\{(?-u:\w)+(?::?[-=][0-9](?-u:[\w.])*)?\}|\$(?-u:\w)+)"|'\.?[0-9](?-u:[\w.])*'))+[ \t]*(?:$|;|&&|\n)"#
);
regex!(
    REPORT,
    r"^[ \t]*(?:$|(?:date|echo|printf|true|:)(?:[ \t]|$))"
);

/// `isClaudeSleepTimer`: it sleeps for a finite time and at most prints the
/// time or a note after that. Any other step may never end.
pub(crate) fn is_sleep_timer(command: &str) -> bool {
    let Some(start) = START.find(command) else {
        return false;
    };
    steps(&command[start.end()..])
        .is_some_and(|steps| steps.iter().all(|step| REPORT.is_match(step)))
}

/// `splitClaudeSleepTimerSteps`: splits at unquoted `;`, `&&` and newlines.
/// `None` for anything a report does not need and that could run or hide
/// another command.
fn steps(tail: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = tail.chars().collect();
    let at = |index: usize| chars.get(index).copied();
    let mut steps = Vec::new();
    let mut step = String::new();
    let mut quote = None;
    let mut index = 0;
    while let Some(ch) = at(index) {
        let next = at(index + 1);
        index += 1;
        if quote == Some('\'') {
            if ch == '\'' {
                quote = None;
            }
            step.push(ch);
            continue;
        }
        if ch == '\\' {
            step.push(ch);
            step.push(next?);
            index += 1;
            continue;
        }
        if ch == '`' || (ch == '$' && matches!(next, Some('(' | '{' | '\'' | '"'))) {
            return None;
        }
        if quote == Some('"') {
            if ch == '"' {
                quote = None;
            }
            step.push(ch);
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            ';' | '\n' => {
                steps.push(std::mem::take(&mut step));
                continue;
            }
            '&' if next == Some('&') => {
                steps.push(std::mem::take(&mut step));
                index += 1;
                continue;
            }
            '&' if next != Some('>') && (index < 2 || at(index - 2) != Some('>')) => {
                return None;
            }
            '|' | '(' | ')' | '<' | '#' => return None,
            _ => {}
        }
        step.push(ch);
    }
    if quote.is_some() {
        return None;
    }
    steps.push(step);
    Some(steps)
}
