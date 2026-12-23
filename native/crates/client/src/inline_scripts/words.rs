//! The words, redirections and heredocs of a command, each character with where it stands, and
//! the commands of the substitutions in them: `$(…)`, `<(…)`, `>(…)`, backticks, also inside
//! `$((…))`, `${…}`, double quotes and a heredoc whose delimiter is not quoted.

use std::ops::Range;

/// How deep substitutions are followed (`MAX_SYNTAX_NESTING` of the web app's parser).
const NESTING: usize = 256;

/// How many characters are read into words before the command is left alone: a word holds its
/// substitutions as written, so a deep nest is copied once for each of its levels.
const WORDS: usize = 4 << 20;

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
        mapped.take(source, range);
        mapped
    }

    /// Where a stretch of the text, which is not empty, stands.
    pub fn place(&self, range: Range<usize>) -> Range<usize> {
        self.spans[range.start].start..self.spans[range.end - 1].end
    }

    /// A stretch of `source` as it is, put after what there is.
    fn take(&mut self, source: &str, range: Range<usize>) {
        for (at, c) in source[range.clone()].char_indices() {
            self.raw(c, range.start + at);
        }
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
    /// The commands of its substitutions, by where in it they stand.
    inner: Vec<(usize, Vec<Command>)>,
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

/// The simple commands, those of a command's substitutions after it, or nothing for what needs a
/// real shell parser.
pub(super) fn commands(source: &str) -> Option<Vec<Command>> {
    let mut reader = Reader { left: WORDS };
    let (found, _) = reader.commands(source, 0, false, 0)?;
    Some(found)
}

/// Positions are bytes of the command. A substitution that may not reach past some place is read
/// from the command cut there, so positions stay the command's.
struct Reader {
    /// See [`WORDS`].
    left: usize,
}

impl Reader {
    /// The commands from `from` to the end of `source`, or, `closing`, to the `)` that ends a
    /// substitution; and where reading stopped.
    fn commands(
        &mut self,
        source: &str,
        from: usize,
        closing: bool,
        depth: usize,
    ) -> Option<(Vec<Command>, usize)> {
        let bytes = source.as_bytes();
        let mut all = Vec::new();
        let mut command = Command::default();
        let mut at = from;
        // The next word is where a redirection goes, and whether the output is written there.
        let mut target = None;
        // The number before a redirection.
        let mut stream = None;
        // The heredocs whose bodies begin with the next line: their command and redirection, where
        // the operator stands, and whether the body is taken as it is written.
        let mut waiting: Vec<(usize, usize, usize, bool)> = Vec::new();
        // The `(` and the `case` that are open: the `)` of a case's pattern closes nothing.
        let (mut parens, mut cases) = (0usize, 0usize);
        let blanks =
            |at: usize| source[at..].len() - source[at..].trim_start_matches([' ', '\t']).len();
        while at < bytes.len() {
            match bytes[at] {
                b' ' | b'\t' | b'\r' => at += 1,
                b'#' => at += source[at..].find('\n').unwrap_or(source.len() - at),
                b'<' if bytes.get(at + 1) == Some(&b'<') => {
                    let operator = at;
                    let input = matches!(stream.take(), None | Some("0"));
                    if bytes.get(at + 2) == Some(&b'<') {
                        at += 3;
                        at += blanks(at);
                        let (word, end, inner) = self.word(source, at, depth)?;
                        command.inner.push((operator, inner));
                        command.redirects.push(Redirect::Line { input, word });
                        at = end;
                    } else {
                        let tabbed = bytes.get(at + 2) == Some(&b'-');
                        at += if tabbed { 3 } else { 2 };
                        at += blanks(at);
                        let (delimiter, end, _) = self.word(source, at, depth)?;
                        let quoted = source[delimiter.written].contains(['\'', '"', '\\']);
                        waiting.push((all.len(), command.redirects.len(), operator, quoted));
                        command.redirects.push(Redirect::Heredoc(Heredoc {
                            delimiter: delimiter.read.text,
                            tabbed,
                            input,
                            body: 0..0,
                        }));
                        at = end;
                    }
                }
                // `<(…)` and `>(…)` are words.
                b'<' | b'>' if bytes.get(at + 1) != Some(&b'(') => {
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
                // `((…))` as a command of its own or a condition: its `<<` shifts.
                b'(' if bytes.get(at + 1) == Some(&b'(')
                    && command
                        .words
                        .iter()
                        .all(|word| before_arithmetic(word.value())) =>
                {
                    if self.is_arithmetic(bytes, at + 2)? {
                        let mut inner = Vec::new();
                        let end =
                            self.enclosed(source, at + 2, depth, &mut inner, Enclosed::Arithmetic)?;
                        command.inner.push((at, inner));
                        at = end;
                    } else {
                        all.push(std::mem::take(&mut command));
                        target = None;
                        parens += 1;
                        at += 1;
                    }
                }
                b')' if closing && parens == 0 && cases == 0 => {
                    all.push(command);
                    return waiting.is_empty().then(|| (in_order(all), at + 1));
                }
                end @ (b';' | b'&' | b'|' | b'(' | b')' | b'\n') => {
                    all.push(std::mem::take(&mut command));
                    target = None;
                    at += 1;
                    match end {
                        b'(' => parens += 1,
                        b')' => parens = parens.saturating_sub(1),
                        b'\n' => {
                            for (of, redirect, operator, quoted) in waiting.drain(..) {
                                let command = all.get_mut(of)?;
                                let Redirect::Heredoc(heredoc) =
                                    command.redirects.get_mut(redirect)?
                                else {
                                    return None;
                                };
                                (heredoc.body, at) = body(source, at, heredoc)?;
                                if !quoted {
                                    let inner = self.expanded(source, heredoc.body.clone(), depth);
                                    command.inner.push((operator, inner));
                                }
                            }
                        }
                        _ => {}
                    }
                }
                _ => {
                    let start = at;
                    let (word, end, inner) = self.word(source, at, depth)?;
                    command.inner.push((start, inner));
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
                        // Looked at only where few words stand before, so a long command costs
                        // no more for each.
                        let first = || {
                            command.words.len() < 4
                                && command.words.iter().all(|word| {
                                    matches!(
                                        word.value(),
                                        "then"
                                            | "do"
                                            | "else"
                                            | "if"
                                            | "while"
                                            | "until"
                                            | "{"
                                            | "!"
                                    )
                                })
                        };
                        match &source[start..end] {
                            "case" if first() => cases += 1,
                            "esac" => cases = cases.saturating_sub(1),
                            _ => {}
                        }
                        command.words.push(word);
                    }
                    at = end;
                }
            }
        }
        all.push(command);
        // A heredoc with no line after it has no body, and a substitution has its end.
        (waiting.is_empty() && !closing).then(|| (in_order(all), at))
    }

    /// The word that starts at `from`, where it ends, and the commands of its substitutions.
    fn word(
        &mut self,
        source: &str,
        from: usize,
        depth: usize,
    ) -> Option<(Word, usize, Vec<Command>)> {
        let bytes = source.as_bytes();
        let mut read = Mapped::default();
        let mut mapped = true;
        let mut inner = Vec::new();
        let mut at = from;
        while let Some(c) = source[at..].chars().next() {
            match c {
                '<' | '>' if at == from && bytes.get(at + 1) == Some(&b'(') => {
                    if depth >= NESTING {
                        return None;
                    }
                    let (found, end) = self.commands(source, at + 2, true, depth + 1)?;
                    inner.extend(found);
                    read.take(source, at..end);
                    at = end;
                }
                ' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => {
                    // A quoted `$` before a `(` is no substitution, and no shell takes it.
                    if c == '(' && read.text.ends_with('$') {
                        return None;
                    }
                    break;
                }
                '$' | '`' if opens(bytes, at) => {
                    let end = self.expansion(source, at, depth, &mut inner)?;
                    read.take(source, at..end);
                    at = end;
                }
                '\\' => match source[at + 1..].chars().next() {
                    // A line that goes on.
                    Some('\n') => at += 2,
                    Some(escaped) => {
                        read.escaped(escaped, at);
                        at += 1 + escaped.len_utf8();
                    }
                    None => {
                        read.raw('\\', at);
                        at += 1;
                    }
                },
                '\'' => {
                    let close = at + 1 + source[at + 1..].find('\'')?;
                    read.take(source, at + 1..close);
                    at = close + 1;
                }
                '"' => at = self.double(source, at + 1, depth, &mut read, &mut inner)?,
                // `$"…"` is read as `"…"`.
                '$' if bytes.get(at + 1) == Some(&b'"') => at += 1,
                '$' if bytes.get(at + 1) == Some(&b'\'') => {
                    at += 2;
                    loop {
                        match source[at..].chars().next()? {
                            '\'' => break,
                            '\\' => {
                                mapped = false;
                                let escaped = source[at + 1..].chars().next()?;
                                read.escaped(escaped, at);
                                at += 1 + escaped.len_utf8();
                            }
                            c => {
                                read.raw(c, at);
                                at += c.len_utf8();
                            }
                        }
                    }
                    at += 1;
                }
                c => {
                    read.raw(c, at);
                    at += c.len_utf8();
                }
            }
        }
        self.left = self.left.checked_sub(read.text.len())?;
        let word = Word {
            read,
            written: from..at,
            mapped,
        };
        Some((word, at, inner))
    }

    /// Reads to the `"` that closes what was opened before `from`, and returns where that ends.
    fn double(
        &mut self,
        source: &str,
        from: usize,
        depth: usize,
        read: &mut Mapped,
        inner: &mut Vec<Command>,
    ) -> Option<usize> {
        let mut at = from;
        loop {
            match source.get(at..)?.chars().next()? {
                '"' => return Some(at + 1),
                '$' | '`' if opens(source.as_bytes(), at) => {
                    let end = self.expansion(source, at, depth, inner)?;
                    read.take(source, at..end);
                    at = end;
                }
                // Between double quotes a `\` is itself before most characters.
                '\\' => match source[at + 1..].chars().next() {
                    Some(escaped) if "$`\"\\\n".contains(escaped) => {
                        if escaped != '\n' {
                            read.escaped(escaped, at);
                        }
                        at += 2;
                    }
                    _ => {
                        read.raw('\\', at);
                        at += 1;
                    }
                },
                c => {
                    read.raw(c, at);
                    at += c.len_utf8();
                }
            }
        }
    }

    /// The substitution or `${…}` that [`opens`] at `at`: where it ends, its commands in `inner`.
    fn expansion(
        &mut self,
        source: &str,
        at: usize,
        depth: usize,
        inner: &mut Vec<Command>,
    ) -> Option<usize> {
        if depth >= NESTING {
            return None;
        }
        let bytes = source.as_bytes();
        if bytes[at] == b'`' {
            let mut close = at + 1;
            let mut escaped = false;
            loop {
                match bytes.get(close)? {
                    b'`' => break,
                    b'\\' => {
                        escaped = true;
                        close += 2;
                    }
                    _ => close += 1,
                }
            }
            // With a `\` in it the web app reads another text than is written, and leaves it.
            if !escaped {
                let found = self.commands(&source[..close], at + 1, false, depth + 1);
                inner.extend(found.into_iter().flat_map(|(found, _)| found));
            }
            return Some(close + 1);
        }
        if bytes[at + 1] == b'{' {
            return self.enclosed(source, at + 2, depth, inner, Enclosed::Braces);
        }
        if bytes.get(at + 2) == Some(&b'(') && self.is_arithmetic(bytes, at + 3)? {
            return self.enclosed(source, at + 3, depth, inner, Enclosed::Arithmetic);
        }
        let (found, end) = self.commands(source, at + 2, true, depth + 1)?;
        inner.extend(found);
        Some(end)
    }

    /// [`arithmetic`], counted against what may still be read: a command can ask for it at each
    /// `((`, and every time it may look to the command's end.
    fn is_arithmetic(&mut self, bytes: &[u8], from: usize) -> Option<bool> {
        let most = bytes.len().min(from.saturating_add(self.left));
        let (found, read) = arithmetic(&bytes[..most], from);
        self.left = self.left.saturating_sub(read);
        (self.left > 0).then_some(found)
    }

    /// The inside of `${…}` or `$((…))`, which only has commands in substitutions of its own.
    fn enclosed(
        &mut self,
        source: &str,
        from: usize,
        depth: usize,
        inner: &mut Vec<Command>,
        of: Enclosed,
    ) -> Option<usize> {
        let bytes = source.as_bytes();
        let mut at = from;
        let mut open = 2usize;
        loop {
            match bytes.get(at)? {
                b'}' if of == Enclosed::Braces => return Some(at + 1),
                b'(' if of == Enclosed::Arithmetic => open += 1,
                b')' if of == Enclosed::Arithmetic => {
                    open -= 1;
                    if open == 0 {
                        return Some(at + 1);
                    }
                }
                b'\\' => at += 1,
                b'\'' => {
                    at += 1 + bytes
                        .get(at + 1..)?
                        .iter()
                        .position(|&byte| byte == b'\'')?
                }
                b'"' => {
                    let mut skipped = Mapped::default();
                    at = self.double(source, at + 1, depth + 1, &mut skipped, inner)?;
                    self.left = self.left.checked_sub(skipped.text.len())?;
                    continue;
                }
                b'$' | b'`' if opens(bytes, at) => {
                    at = self.expansion(source, at, depth + 1, inner)?;
                    continue;
                }
                _ => {}
            }
            at += 1;
        }
    }

    /// The commands a shell runs while it fills in a heredoc's body. What does not read ends it.
    fn expanded(&mut self, source: &str, body: Range<usize>, depth: usize) -> Vec<Command> {
        let within = &source[..body.end];
        let bytes = within.as_bytes();
        let mut inner = Vec::new();
        let mut at = body.start;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => at += 2,
                b'$' | b'`' if opens(bytes, at) => {
                    let Some(end) = self.expansion(within, at, depth, &mut inner) else {
                        break;
                    };
                    at = end;
                }
                _ => at += 1,
            }
        }
        inner
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Enclosed {
    Braces,
    Arithmetic,
}

/// Whether a substitution or `${…}` starts at `at`.
fn opens(bytes: &[u8], at: usize) -> bool {
    match bytes.get(at) {
        Some(b'`') => true,
        Some(b'$') => matches!(bytes.get(at + 1), Some(b'(' | b'{')),
        _ => false,
    }
}

/// The words a `((…))` can follow.
fn before_arithmetic(word: &str) -> bool {
    matches!(
        word,
        "for" | "if" | "while" | "until" | "elif" | "then" | "else" | "do" | "!" | "time" | "{"
    )
}

/// Whether what follows `$((` or `((` ends in `))` (else it is a `(…)` that starts with a `(…)`),
/// and how many bytes it took to tell.
fn arithmetic(bytes: &[u8], from: usize) -> (bool, usize) {
    let mut open = 2usize;
    let mut quote = None;
    let mut at = from;
    while let Some(&byte) = bytes.get(at) {
        match (quote, byte) {
            (None | Some(b'"'), b'\\') => at += 1,
            (None, b'\'' | b'"') => quote = Some(byte),
            (Some(mark), _) if mark == byte => quote = None,
            (None, b'(') => open += 1,
            (None, b')') => {
                open -= 1;
                if open == 1 {
                    return (bytes.get(at + 1) == Some(&b')'), at + 1 - from);
                }
            }
            _ => {}
        }
        at += 1;
    }
    (false, bytes.len().saturating_sub(from))
}

/// Each command followed by those of its substitutions, as they stand in it.
fn in_order(all: Vec<Command>) -> Vec<Command> {
    let mut found = Vec::with_capacity(all.len());
    for mut command in all {
        let mut inner = std::mem::take(&mut command.inner);
        inner.sort_by_key(|(at, _)| *at);
        found.push(command);
        found.extend(inner.into_iter().flat_map(|(_, inner)| inner));
    }
    found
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

#[cfg(test)]
mod tests {
    use super::*;

    fn heredocs(source: &str) -> Vec<String> {
        let found = commands(source).expect(source);
        let redirects = found.iter().flat_map(|command| &command.redirects);
        let heredocs = redirects.filter_map(|redirect| match redirect {
            Redirect::Heredoc(heredoc) => Some(heredoc.delimiter.clone()),
            Redirect::Line { .. } => None,
        });
        heredocs.collect()
    }

    #[test]
    fn arithmetic_that_shifts_is_no_heredoc() {
        for line in [
            "(( x = 1 << 2 ))",
            "for ((i = 1; i < 1 << 4; i++)); do :; done",
            "if (( x << 2 )); then :; fi",
            "true && (( y <<= 1 ))",
        ] {
            let source = format!("{line}\ncat <<EOF\nhi\nEOF\n");
            assert_eq!(heredocs(&source), ["EOF"], "{line}");
        }
        // Two subshells are no arithmetic, and `let` takes a heredoc as a shell does.
        assert_eq!(heredocs("((cat <<A\nx\nA\n) )"), ["A"]);
        assert_eq!(heredocs("let x=1<<2\ny\n2\n"), ["2"]);
    }

    #[test]
    fn looking_for_where_arithmetic_ends_is_counted() {
        // The parentheses of the comment keep each `$((` looking to the end of the command.
        let one = "echo $((: # ((\n) )\n";
        assert!(commands(&one.repeat(10)).is_some());
        assert!(commands(&one.repeat(2_000)).is_none());
    }
}
