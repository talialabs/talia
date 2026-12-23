//! `service.env` on a Mac. systemd reads it and gives the server its variables;
//! launchd has nothing like that, so the server reads it and runs again in its
//! own place with them. Read as systemd does (`tests/service_env/`).

use std::collections::BTreeMap;
use std::io;
use std::iter::Peekable;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;
use std::str::Chars;

use talia_service::{ENVIRONMENT_FILE, LABEL, output_file};

/// Names the process that has read the file, as `login_path::READ_BY` does.
const READ_BY: &str = "TALIA_SERVICE_ENV_READ";
/// launchd starts one that fails again for ever, and each says why.
const LARGEST_OUTPUT: u64 = 1 << 20;

/// Whether launchd has started this process as `talia service`.
fn is_ours() -> bool {
    std::env::var("XPC_SERVICE_NAME").is_ok_and(|job| job == LABEL)
}

/// Runs the program again with the variables of the file. Returns only when
/// there are none, or that failed.
pub fn take_up(base_dir: &Path) -> io::Result<()> {
    let own = std::process::id().to_string();
    if !is_ours() || std::env::var(READ_BY).is_ok_and(|by| by == own) {
        return Ok(());
    }
    let output = output_file(base_dir);
    if std::fs::metadata(&output).is_ok_and(|output| output.len() > LARGEST_OUTPUT) {
        // launchd adds to it, so this empties what is written to.
        std::fs::File::create(&output)?;
    }
    let variables = match std::fs::read(base_dir.join(ENVIRONMENT_FILE)) {
        Ok(text) => variables(&String::from_utf8_lossy(&text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if variables.is_empty() {
        return Ok(());
    }
    let mut arguments = std::env::args_os();
    let mut again = Command::new(std::env::current_exe()?);
    if let Some(name) = arguments.next() {
        again.arg0(name);
    }
    again.args(arguments).envs(variables).env(READ_BY, own);
    Err(again.exec())
}

fn is_end(character: char) -> bool {
    matches!(character, '\n' | '\r')
}

/// What stands between quotes, behind the first.
fn quoted(text: &mut Peekable<Chars>, quote: char, value: &mut String) {
    while let Some(character) = text.next() {
        match character {
            _ if character == quote => return,
            '\\' if quote == '"' => match text.next() {
                Some('\n') | None => {}
                Some(sign @ ('"' | '\\' | '`' | '$')) => value.push(sign),
                Some(other) => value.extend(['\\', other]),
            },
            _ => value.push(character),
        }
    }
}

/// The rest of the line without quotes at its start, and without the space at
/// its end.
fn plain(text: &mut Peekable<Chars>, value: &mut String) {
    let mut length = value.len();
    while let Some(character) = text.next_if(|next| !is_end(*next)) {
        if character == '\\' {
            value.extend(text.next().filter(|next| *next != '\n'));
            length = value.len();
        } else {
            value.push(character);
            if !character.is_ascii_whitespace() {
                length = value.len();
            }
        }
    }
    value.truncate(length);
}

fn is_name(name: &str) -> bool {
    !name.starts_with(|first: char| first.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// systemd's `parse_env_file_internal`.
fn variables(text: &str) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    let mut text = text.chars().peekable();
    loop {
        while text.next_if(char::is_ascii_whitespace).is_some() {}
        let Some(first) = text.peek() else {
            return all;
        };
        if matches!(first, '#' | ';') {
            while text.next_if(|next| !is_end(*next)).is_some() {}
            continue;
        }
        let mut name = String::new();
        while let Some(next) = text.next_if(|next| *next != '=' && !is_end(*next)) {
            name.push(next);
        }
        if text.next_if_eq(&'=').is_none() {
            continue;
        }
        let mut value = String::new();
        // Quoted parts beside each other are one value; behind a plain one a
        // quote is a sign like any other.
        while let Some(next) = text.next_if(|next| !is_end(*next)) {
            match next {
                '"' | '\'' => quoted(&mut text, next, &mut value),
                '\\' => {
                    value.extend(text.next().filter(|next| *next != '\n'));
                    plain(&mut text, &mut value);
                }
                next if next.is_ascii_whitespace() => {}
                next => {
                    value.push(next);
                    plain(&mut text, &mut value);
                }
            }
        }
        let name = name.trim_end();
        if is_name(name) && !value.contains('\0') {
            all.insert(name.to_owned(), value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_read_as_systemd_reads_it() {
        let read = variables(include_str!("../tests/service_env/service.env"));
        let expected = include_str!("../tests/service_env/expected.json");
        let expected: BTreeMap<String, String> = talia_json::from_str(expected).unwrap();
        assert_eq!(read, expected);
    }
}
