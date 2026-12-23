//! The script a command hands to another program in its arguments, as in `bash -c '…'`, so that it
//! can be coloured in its own language (`embeddedScripts.ts`, the shells, Python and Node).
//!
//! The web app parses the shell. This reads words, quotes and heredocs only, and finds nothing
//! where that is not enough: a command substitution, a script with a `\` in double quotes.

use std::ops::Range;

/// How far a script inside a script is followed.
const DEPTH: usize = 4;

/// One word of a command.
struct Word {
    value: String,
    /// Where `value` stands as it is, bare or between quotes.
    quoted: Option<Range<usize>>,
}

/// One simple command.
#[derive(Default)]
struct Command {
    words: Vec<Word>,
    heredocs: Vec<Heredoc>,
    /// The file its output goes to.
    written: Option<String>,
}

struct Heredoc {
    delimiter: String,
    /// `<<-`, whose last line may be indented with tabs.
    tabbed: bool,
    /// It is the command's standard input.
    input: bool,
    body: Range<usize>,
}

/// What a program that reads scripts is given.
enum Given<'a> {
    Script(&'a Word),
    /// It reads one from its input.
    Input,
    Neither,
}

/// Where the scripts of a command stand, and their languages. A script inside another comes after
/// it.
#[must_use]
pub fn inline_scripts(command: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut found = Vec::new();
    scan(command, 0, 0, &mut found);
    found
}

fn scan(source: &str, at: usize, depth: usize, found: &mut Vec<(Range<usize>, &'static str)>) {
    for command in commands(source).unwrap_or_default() {
        for (range, language) in scripts(&command, source) {
            let inner = &source[range.clone()];
            if inner.trim().is_empty() {
                continue;
            }
            found.push((at + range.start..at + range.end, language));
            if language == "shellscript" && depth + 1 < DEPTH {
                scan(inner, at + range.start, depth + 1, found);
            }
        }
    }
}

/// The simple commands, or nothing for what is not read here.
fn commands(source: &str) -> Option<Vec<Command>> {
    let bytes = source.as_bytes();
    let mut all = Vec::new();
    let mut command = Command::default();
    let mut at = 0;
    // The next word is where a redirection goes, and whether the output is written there.
    let mut target = None;
    // The number before a redirection.
    let mut stream = None;
    // Heredocs whose bodies begin with the next line, and the commands they are of.
    let mut waiting: Vec<(usize, Heredoc)> = Vec::new();
    while at < bytes.len() {
        match bytes[at] {
            b' ' | b'\t' | b'\r' => at += 1,
            b'#' => at += source[at..].find('\n').unwrap_or(source.len() - at),
            b'<' if bytes.get(at + 1) == Some(&b'<') => {
                // `<<<` is not read here.
                if bytes.get(at + 2) == Some(&b'<') {
                    return None;
                }
                let tabbed = bytes.get(at + 2) == Some(&b'-');
                at += if tabbed { 3 } else { 2 };
                at += source[at..].len() - source[at..].trim_start_matches([' ', '\t']).len();
                let (delimiter, end) = word(source, at)?;
                let input = matches!(stream.take(), None | Some("0"));
                let heredoc = Heredoc {
                    delimiter: delimiter.value,
                    tabbed,
                    input,
                    body: 0..0,
                };
                waiting.push((all.len(), heredoc));
                at = end;
            }
            b'<' | b'>' => {
                let output = bytes[at] == b'>' && matches!(stream.take(), None | Some("1"));
                at += 1;
                // `>>`, `>&`, `>|`; what follows `>&` is a stream and no file.
                let mut copies = false;
                while matches!(bytes.get(at), Some(b'>' | b'&' | b'|')) {
                    copies |= bytes[at] == b'&';
                    at += 1;
                }
                target = Some(output && !copies);
            }
            b'&' if bytes.get(at + 1) == Some(&b'>') => at += 1,
            end @ (b';' | b'&' | b'|' | b'(' | b')' | b'\n') => {
                all.push(std::mem::take(&mut command));
                target = None;
                at += 1;
                if end == b'\n' {
                    for (of, mut heredoc) in waiting.drain(..) {
                        let (body, after) = body(source, at, &heredoc)?;
                        heredoc.body = body;
                        at = after;
                        all.get_mut(of)?.heredocs.push(heredoc);
                    }
                }
            }
            _ => {
                let (word, end) = word(source, at)?;
                // The number of `2>` is no word.
                let number = matches!(bytes.get(end), Some(b'<' | b'>'))
                    && source[at..end].bytes().all(|byte| byte.is_ascii_digit());
                if number {
                    stream = Some(&source[at..end]);
                } else if let Some(output) = target.take() {
                    if output {
                        command.written = Some(word.value);
                    }
                } else {
                    command.words.push(word);
                }
                at = end;
            }
        }
    }
    all.push(command);
    // A heredoc with no line after it has no body.
    waiting.is_empty().then_some(all)
}

/// The body of a heredoc that starts at `from`, and where its last line ends.
fn body(source: &str, from: usize, heredoc: &Heredoc) -> Option<(Range<usize>, usize)> {
    let mut at = from;
    for line in source[from..].split_inclusive('\n') {
        let mut said = line.strip_suffix('\n').unwrap_or(line);
        if heredoc.tabbed {
            said = said.trim_start_matches('\t');
        }
        if said == heredoc.delimiter {
            return Some((from..at, at + line.len()));
        }
        at += line.len();
    }
    None
}

/// The word that starts at `from`, and where it ends.
fn word(source: &str, from: usize) -> Option<(Word, usize)> {
    let mut value = String::new();
    let mut quoted = None;
    let mut parts = 0;
    let mut chars = source[from..].char_indices().peekable();
    let mut end = source.len();
    while let Some((at, c)) = chars.next() {
        let at = from + at;
        match c {
            ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => {
                // `$(…)` has words of its own.
                if c == '(' && value.ends_with('$') {
                    return None;
                }
                end = at;
                break;
            }
            '`' => return None,
            '\\' => {
                parts += 1;
                match chars.next() {
                    // A line that goes on.
                    Some((_, '\n')) | None => {}
                    Some((_, escaped)) => value.push(escaped),
                }
            }
            '\'' => {
                let start = at + 1;
                let close = start + source[start..].find('\'')?;
                value.push_str(&source[start..close]);
                quoted = Some(start..close);
                parts += 1;
                while chars.next_if(|(next, _)| from + next <= close).is_some() {}
            }
            '"' => {
                let start = at + 1;
                let mut plain = true;
                let close = loop {
                    let (next, c) = chars.next()?;
                    let next = from + next;
                    match c {
                        '"' => break next,
                        '`' => return None,
                        '$' if source[next + 1..].starts_with('(') => return None,
                        '\\' => {
                            plain = false;
                            value.push(chars.next()?.1);
                        }
                        c => value.push(c),
                    }
                };
                quoted = plain.then_some(start..close);
                parts += 1;
            }
            // `$'…'` is read in its own way.
            '$' if chars.peek().is_some_and(|(_, next)| *next == '\'') => return None,
            c => {
                value.push(c);
                // A stretch of bare letters is a part too.
                if quoted.is_some() || parts == 0 {
                    parts += 1;
                }
            }
        }
    }
    let bare = source[from..end] == value;
    let quoted = quoted
        .filter(|range: &Range<usize>| {
            parts == 1 && range.start == from + 1 && range.end + 1 == end
        })
        .or_else(|| bare.then_some(from..end));
    Some((Word { value, quoted }, end))
}

fn program(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

/// The options of a program that runs another, which take the next word.
fn wrapper(name: &str) -> Option<&'static str> {
    Some(match name {
        "env" => "-a --argv0 -u --unset -C --chdir",
        "sudo" => {
            "-u --user -g --group -C --close-from -D --chdir -p --prompt -h --host -r --role \
             -t --type -T --command-timeout -R --chroot"
        }
        "nice" => "-n --adjustment",
        "nohup" | "command" | "builtin" => "",
        "exec" => "-a",
        "timeout" | "gtimeout" => "-k --kill-after -s --signal",
        "arch" => "-arch -d -e",
        _ => return None,
    })
}

fn assigns(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The program a command runs, and the words after it.
fn called(words: &[Word]) -> Option<(String, &[Word])> {
    let mut at = 0;
    // What the shell reads itself.
    while words.get(at).is_some_and(|word| {
        let reserved = [
            "then", "do", "else", "elif", "if", "while", "until", "!", "{", "time",
        ];
        assigns(&word.value) || reserved.contains(&word.value.as_str())
    }) {
        at += 1;
    }
    loop {
        let name = program(&words.get(at)?.value);
        let Some(takes) = wrapper(&name) else {
            return Some((name, &words[at + 1..]));
        };
        at += 1;
        let mut ended = false;
        while let Some(word) = words.get(at) {
            let value = word.value.as_str();
            let option = !ended && value.starts_with('-');
            ended |= option && value == "--";
            if !option && !assigns(value) {
                break;
            }
            let next = option && takes.split_whitespace().any(|one| one == value);
            at += if next { 2 } else { 1 };
        }
        if name == "timeout" || name == "gtimeout" {
            // How long.
            at += 1;
        }
    }
}

fn scripts(command: &Command, source: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut found = Vec::new();
    let Some((name, args)) = called(&command.words) else {
        return found;
    };
    let python = name
        .strip_prefix("python")
        .is_some_and(|version| version.chars().all(|c| c.is_ascii_digit() || c == '.'))
        || matches!(name.as_str(), "pypy" | "pypy3" | "py");
    let (given, language) = match name.as_str() {
        "sh" | "bash" | "zsh" | "dash" | "ash" | "ksh" => (shell(&name, args), Some("shellscript")),
        "node" => (inline(args, false), Some("javascript")),
        _ if python => (inline(args, true), Some("python")),
        _ => (Given::Neither, None),
    };
    if let (Given::Script(word), Some(language)) = (&given, language) {
        found.extend(word.quoted.clone().map(|range| (range, language)));
    }
    let read = language.filter(|_| matches!(given, Given::Input));
    let file = match name.as_str() {
        "cat" => command.written.as_deref(),
        "tee" => (args.iter())
            .map(|word| word.value.as_str())
            .find(|word| !word.starts_with('-')),
        _ => None,
    };
    let written = file.and_then(|file| language_of_file(file.rsplit_once('.')?.1));
    for heredoc in &command.heredocs {
        let piped = heredoc.input.then(|| read.or(written)).flatten();
        let language = piped.or_else(|| language_of(&heredoc.delimiter));
        // The line break before the delimiter is the body's.
        if let Some(language) = language.filter(|_| !source[heredoc.body.clone()].is_empty()) {
            found.push((heredoc.body.clone(), language));
        }
    }
    found
}

/// The language a heredoc's delimiter names.
fn language_of(name: &str) -> Option<&'static str> {
    Some(match name.to_ascii_lowercase().as_str() {
        "py" | "python" => "python",
        "js" | "javascript" => "javascript",
        "ts" | "typescript" => "typescript",
        "sql" => "sql",
        "json" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "sh" | "bash" | "shell" => "shellscript",
        "rb" | "ruby" => "ruby",
        "html" => "html",
        "css" => "css",
        "md" | "markdown" => "markdown",
        "xml" => "xml",
        "diff" | "patch" => "diff",
        _ => return None,
    })
}

/// The language of a file with this ending, as the web app's `getFiletypeFromFileName` names it.
fn language_of_file(ending: &str) -> Option<&'static str> {
    Some(match ending {
        "py" => "python",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "jsx",
        "ts" => "typescript",
        "tsx" => "tsx",
        "sh" | "bash" | "zsh" => "zsh",
        "json" => "json",
        "yaml" => "yaml",
        "yml" => "yml",
        "toml" => "toml",
        "sql" => "sql",
        "rb" => "ruby",
        "rs" => "rust",
        "go" => "go",
        "html" => "html",
        "css" => "css",
        "md" => "markdown",
        "xml" => "xml",
        "diff" | "patch" => "diff",
        _ => return None,
    })
}

/// Whether `flag` is a bundle of short options with `letter` in it.
fn bundle(flag: &str, plus: bool, letter: char) -> bool {
    let letters = flag
        .strip_prefix('-')
        .or_else(|| flag.strip_prefix('+').filter(|_| plus));
    letters.is_some_and(|letters| {
        letters.contains(letter) && letters.chars().all(|c| c.is_ascii_alphabetic())
    })
}

/// The script of `sh -c` is the first word after the options; without it, or with `-s`, a shell
/// reads its input.
fn shell<'a>(program: &str, args: &'a [Word]) -> Given<'a> {
    let attached = matches!(program, "zsh" | "ksh");
    let mut inline = false;
    let mut input = false;
    let mut ended = false;
    let mut at = 0;
    while let Some(word) = args.get(at) {
        at += 1;
        let flag = word.value.as_str();
        if !ended && (flag == "--" || inline && flag == "-") {
            ended = true;
            continue;
        }
        if ended || !flag.starts_with(['-', '+']) || flag == "-" {
            return if inline {
                Given::Script(word)
            } else if input || flag == "-" {
                Given::Input
            } else {
                Given::Neither
            };
        }
        if inline && flag.starts_with("--") && matches!(program, "bash" | "dash" | "sh") {
            return Given::Neither;
        }
        let options = match flag.split_once('o') {
            Some((before, _)) if attached => before,
            _ => flag,
        };
        inline |= bundle(options, program == "zsh", 'c');
        input |= bundle(options, false, 's');
        at += if flag.starts_with("--") {
            let takes = match program {
                "zsh" => flag == "--emulate",
                "bash" | "sh" => matches!(flag, "--rcfile" | "--init-file"),
                _ => false,
            };
            usize::from(takes)
        } else if !bundle(flag, true, 'o') && !bundle(flag, true, 'O') {
            0
        } else if attached {
            usize::from(flag.find('o') == Some(flag.len() - 1))
        } else {
            flag.matches(['o', 'O']).count()
        };
        ended |= program == "zsh" && bundle(options, true, 'b');
    }
    if inline { Given::Neither } else { Given::Input }
}

/// The script of `python -c` or `node -e`.
fn inline(args: &[Word], python: bool) -> Given<'_> {
    let takes = if python {
        "-W -X --check-hash-based-pycs"
    } else {
        "-r --require --import --loader -C --conditions --input-type --env-file \
         --env-file-if-exists --experimental-loader --title --inspect-port --dns-result-order \
         --heapsnapshot-signal --icu-data-dir --test-name-pattern --test-reporter \
         --trace-event-file-pattern --v8-pool-size --disable-warning --unhandled-rejections \
         --redirect-warnings"
    };
    let mut at = 0;
    while let Some(word) = args.get(at) {
        at += 1;
        let flag = word.value.as_str();
        // The first word that is no option is a file, and ends what is the program's.
        if flag == "-" || flag == "--" && args.get(at).is_none_or(|next| next.value == "-") {
            return Given::Input;
        }
        if flag == "--" || !flag.starts_with('-') {
            return Given::Neither;
        }
        // Python's `-uc`, and `-c` with its script against it.
        let mut name = flag.to_owned();
        let mut attached = flag.starts_with("--") && flag.contains('=');
        if python && !flag.starts_with("--") {
            let letters = flag[1..].find(|c| !"bBdEiIOPqRsStuvx".contains(c));
            if let Some((skip, letter)) =
                letters.and_then(|skip| Some((skip, flag[1 + skip..].chars().next()?)))
            {
                name = format!("-{letter}");
                attached = flag.len() > 1 + skip + letter.len_utf8();
            }
        }
        if python && name == "-m" {
            return Given::Neither;
        }
        let script = if python {
            name == "-c"
        } else {
            matches!(name.as_str(), "-e" | "--eval" | "-pe" | "-p" | "--print")
        };
        if script {
            let Some(next) = args.get(at) else {
                return Given::Neither;
            };
            let print = matches!(name.as_str(), "-p" | "--print");
            if print && next.value.starts_with('-') {
                continue;
            }
            return if attached {
                Given::Neither
            } else {
                Given::Script(next)
            };
        }
        if !attached && takes.split_whitespace().any(|one| one == name) {
            at += 1;
        }
    }
    Given::Input
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn scripts_are_found_where_the_web_app_finds_them() {
        let expected = include_str!("../tests/upstream/expected/inline-scripts.json");
        let expected: Value = serde_json::from_str(expected).unwrap();
        let cases = expected["same"].as_array().unwrap();
        assert!(cases.len() > 20);
        for case in cases {
            let command = case["command"].as_str().unwrap();
            let found: Vec<Value> = (inline_scripts(command).into_iter())
                .map(|(range, language)| serde_json::json!([range.start, range.end, language]))
                .collect();
            assert_eq!(&Value::Array(found), &case["scripts"], "{command}");
        }
        for command in expected["plain"].as_array().unwrap() {
            let command = command.as_str().unwrap();
            assert!(inline_scripts(command).is_empty(), "{command}");
        }
    }
}
