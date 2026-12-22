//! What a terminal's tab is called.

/// `MAX_TERMINAL_LABEL_LENGTH`, in UTF-16 units.
const MAX_LABEL: usize = 128;

/// The number of `term-3` or `terminal-3`, with or without a UUID after it.
fn number(terminal_id: &str) -> Option<&str> {
    let lower = terminal_id.to_ascii_lowercase();
    let prefix = ["term-", "terminal-"]
        .into_iter()
        .find(|prefix| lower.starts_with(prefix))?;
    let rest = &terminal_id[prefix.len()..];
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (digits, suffix) = rest.split_at(digits);
    let uuid = suffix.strip_prefix('-').is_some_and(|uuid| {
        uuid.split('-').map(str::len).eq([8, 4, 4, 4, 12])
            && uuid.chars().all(|c| c == '-' || c.is_ascii_hexdigit())
    });
    (!digits.is_empty() && (suffix.is_empty() || uuid)).then_some(digits)
}

fn truncate(text: &str) -> String {
    let mut units = 0;
    text.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= MAX_LABEL
        })
        .collect()
}

/// The command running in the terminal, else its number.
#[must_use]
pub fn label(terminal_id: &str, running_command: Option<&str>) -> String {
    if let Some(command) = running_command.map(talia_prims::js::trim)
        && !command.is_empty()
    {
        return truncate(command);
    }
    match number(terminal_id) {
        Some(number) => truncate(&format!("Terminal {number}")),
        None => truncate(terminal_id),
    }
}
