//! The words, redirections and heredocs of a command, each character with where it stands.

use std::ops::Range;

/// What a program gets of some of the command's characters: the text, and for each of its bytes
/// the bytes of the command that spell it.
#[derive(Clone, Default, Debug)]
pub(super) struct Mapped {
    pub text: String,
    pub spans: Vec<Range<usize>>,
}

impl Mapped {
    /// A character that stands as it is.
    pub fn raw(&mut self, c: char, at: usize) {
        self.text.push(c);
        (self.spans).extend((0..c.len_utf8()).map(|byte| at + byte..at + byte + 1));
    }

    /// A character spelled by the `\` at `at` and itself.
    fn escaped(&mut self, c: char, at: usize) {
        self.text.push(c);
        let spelled = at..at + 1 + c.len_utf8();
        (self.spans).extend(std::iter::repeat_n(spelled, c.len_utf8()));
    }

    /// A stretch of `source` as it is.
    pub fn slice(source: &str, range: Range<usize>) -> Self {
        let mut mapped = Self::default();
        for (at, c) in source[range.clone()].char_indices() {
            mapped.raw(c, range.start + at);
        }
        mapped
    }

    /// Where a stretch of the text, which is not empty, stands.
    pub fn place(&self, range: Range<usize>) -> Range<usize> {
        self.spans[range.start].start..self.spans[range.end - 1].end
    }

    /// The same, for a text that was itself read out of `outer`.
    pub fn within(mut self, outer: &Self) -> Self {
        for span in &mut self.spans {
            *span = outer.place(span.clone());
        }
        self
    }
}

/// One word of a command.
pub(super) struct Word {
    pub read: Mapped,
    /// As it is written.
    pub written: Range<usize>,
    /// Whether every character of it has a place: not so for `$'\x41'`.
    pub mapped: bool,
}

impl Word {
    pub fn value(&self) -> &str {
        &self.read.text
    }
}

/// One simple command.
#[derive(Default)]
pub(super) struct Command {
    pub words: Vec<Word>,
    /// Heredocs and here-strings, in their order.
    pub redirects: Vec<Redirect>,
    /// The file its output goes to.
    pub written: Option<String>,
}

pub(super) enum Redirect {
    /// `<<<`
    Line {
        input: bool,
        word: Word,
    },
    Heredoc(Heredoc),
}

pub(super) struct Heredoc {
    pub delimiter: String,
    /// `<<-`, whose last line may be indented with tabs.
    tabbed: bool,
    /// It is the command's standard input.
    pub input: bool,
    pub body: Range<usize>,
}

/// The simple commands, or nothing for what needs a real shell parser.
pub(super) fn commands(source: &str) -> Option<Vec<Command>> {
    let bytes = source.as_bytes();
    let mut all = Vec::new();
    let mut command = Command::default();
    let mut at = 0;
    // The next word is where a redirection goes, and whether the output is written there.
    let mut target = None;
    // The number before a redirection.
    let mut stream = None;
    // The heredocs whose bodies begin with the next line: their command and redirection.
    let mut waiting: Vec<(usize, usize)> = Vec::new();
    let blanks =
        |at: usize| source[at..].len() - source[at..].trim_start_matches([' ', '\t']).len();
    while at < bytes.len() {
        match bytes[at] {
            b' ' | b'\t' | b'\r' => at += 1,
            b'#' => at += source[at..].find('\n').unwrap_or(source.len() - at),
            b'<' if bytes.get(at + 1) == Some(&b'<') => {
                let input = matches!(stream.take(), None | Some("0"));
                if bytes.get(at + 2) == Some(&b'<') {
                    at += 3;
                    at += blanks(at);
                    let (word, end) = word(source, at)?;
                    command.redirects.push(Redirect::Line { input, word });
                    at = end;
                } else {
                    let tabbed = bytes.get(at + 2) == Some(&b'-');
                    at += if tabbed { 3 } else { 2 };
                    at += blanks(at);
                    let (delimiter, end) = word(source, at)?;
                    waiting.push((all.len(), command.redirects.len()));
                    command.redirects.push(Redirect::Heredoc(Heredoc {
                        delimiter: delimiter.read.text,
                        tabbed,
                        input,
                        body: 0..0,
                    }));
                    at = end;
                }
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
                    for (of, redirect) in waiting.drain(..) {
                        let redirects = &mut all.get_mut(of)?.redirects;
                        let Redirect::Heredoc(heredoc) = redirects.get_mut(redirect)? else {
                            return None;
                        };
                        (heredoc.body, at) = body(source, at, heredoc)?;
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
                        command.written = Some(word.read.text);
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
    let mut read = Mapped::default();
    let mut mapped = true;
    let mut chars = source[from..]
        .char_indices()
        .map(|(at, c)| (from + at, c))
        .peekable();
    let mut end = source.len();
    while let Some((at, c)) = chars.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => {
                // `$(…)` has words of its own.
                if c == '(' && read.text.ends_with('$') {
                    return None;
                }
                end = at;
                break;
            }
            '`' => return None,
            '\\' => match chars.next() {
                // A line that goes on.
                Some((_, '\n')) => {}
                Some((_, escaped)) => read.escaped(escaped, at),
                None => read.raw('\\', at),
            },
            '\'' => loop {
                let (at, c) = chars.next()?;
                if c == '\'' {
                    break;
                }
                read.raw(c, at);
            },
            '"' => loop {
                let (at, c) = chars.next()?;
                match c {
                    '"' => break,
                    '`' => return None,
                    '$' if source[at + 1..].starts_with('(') => return None,
                    // Between double quotes a `\` is itself before most characters.
                    '\\' => match chars.next_if(|(_, next)| "$`\"\\\n".contains(*next)) {
                        Some((_, '\n')) => {}
                        Some((_, escaped)) => read.escaped(escaped, at),
                        None => read.raw('\\', at),
                    },
                    c => read.raw(c, at),
                }
            },
            // `$"…"` is read as `"…"`.
            '$' if chars.peek().is_some_and(|(_, next)| *next == '"') => {}
            '$' if chars.peek().is_some_and(|(_, next)| *next == '\'') => {
                chars.next();
                loop {
                    let (at, c) = chars.next()?;
                    match c {
                        '\'' => break,
                        '\\' => {
                            mapped = false;
                            read.escaped(chars.next()?.1, at);
                        }
                        c => read.raw(c, at),
                    }
                }
            }
            c => read.raw(c, at),
        }
    }
    let word = Word {
        read,
        written: from..end,
        mapped,
    };
    Some((word, end))
}
