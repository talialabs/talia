//! What in a terminal's line is a link: the web app's `extractTerminalLinks`
//! (`packages/terminal-ghostty/src/links.ts`), with its patterns as they stand there, read by a
//! JavaScript regex engine. `tests/upstream/terminal.mjs` records what that code makes of lines.
//! All places are bytes of the line.

use std::ops::Range;
use std::sync::LazyLock;

use regress::{Flags, Match, Regex};

mod target;

pub use target::{Position, metadata_path, resolve, resolve_target, split_position};

/// A link of a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// A web address; otherwise a path, which is a link only once the server says it is there.
    pub url: bool,
    pub text: String,
    pub start: usize,
    pub end: usize,
    /// A shorter reading that stands in when `text` is no file: its text and where it ends.
    pub fallback: Option<(String, usize)>,
    /// The paths inside a candidate that may also hold prose.
    pub inner: Vec<Link>,
}

impl Link {
    fn path(text: impl Into<String>, start: usize, end: usize) -> Self {
        Self {
            url: false,
            text: text.into(),
            start,
            end,
            fallback: None,
            inner: Vec::new(),
        }
    }
}

#[must_use]
pub fn is_url(value: &str) -> bool {
    let value = value.as_bytes();
    let starts = |head: &str| {
        value
            .get(..head.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(head.as_bytes()))
    };
    starts("http://") || starts("https://")
}

/// A pattern of the web app. One that does not compile finds nothing, and the recorded lines
/// would show it.
struct Pattern(Option<Regex>);

impl Pattern {
    fn new(pattern: &str, flags: &str) -> Self {
        let mut full = pattern.to_owned();
        // The longer names first: one holds the other.
        for (name, part) in PARTS.iter() {
            full = full.replace(name, part);
        }
        Self(Regex::with_flags(&full, Flags::from(flags)).ok())
    }

    fn exec(&self, text: &str) -> Option<Match> {
        self.0.as_ref()?.find(text)
    }

    /// Anchored at `at`, as a sticky pattern.
    fn at(&self, text: &str, at: usize) -> Option<Match> {
        let found = self.0.as_ref()?.find_from(text, at).next()?;
        (found.start() == at).then_some(found)
    }

    fn all(&self, text: &str) -> Vec<Match> {
        match &self.0 {
            Some(regex) => regex.find_iter(text).collect(),
            None => Vec::new(),
        }
    }

    fn test(&self, text: &str) -> bool {
        self.exec(text).is_some()
    }

    /// The first match written anew from its groups; `$1` and `$2` stand for them.
    fn replace(&self, text: &str, with: &str) -> String {
        let Some(found) = self.exec(text) else {
            return text.to_owned();
        };
        let mut new = with.to_owned();
        for number in (1..=2).rev() {
            let group = found.group(number).map_or("", |range| &text[range]);
            new = new.replace(&format!("${number}"), group);
        }
        format!("{}{new}{}", &text[..found.start()], &text[found.end()..])
    }

    /// The first group that took part.
    fn group(&self, text: &str) -> Option<String> {
        let found = self.exec(text)?;
        let range = found.group(1).or_else(|| found.group(2))?;
        Some(text[range].to_owned())
    }
}

/// The pieces the web app builds its patterns of.
static PARTS: LazyLock<Vec<(&'static str, String)>> = LazyLock::new(|| {
    let link = r#"(?:[^\s"'`<>“”‘’«»„‟‹›]|(?<=[\p{L}\p{N}])’(?=[\p{L}\p{N}]))"#;
    let joiner = r"(?<=[\p{L}\p{M}])[\u200C\u200D](?=[\p{L}\p{M}])";
    let bare = format!(
        r"(?:[\p{{L}}\p{{M}}\p{{N}}._$+@-]|(?<=[\p{{L}}\p{{N}}])’(?=[\p{{L}}\p{{N}}])|{joiner})"
    );
    let severity = r":? (?:Error|Warning|Deprecation|Fatal|Hint|Note): ";
    let compiler =
        format!(r"\(\d+(?:, ?\d+)?\)(?=:\s+(?:(?:fatal )?error|warning) [A-Z]+\d+:|{severity})");
    let route = r"\([\p{L}\p{M}\p{N}.,_-]+\)(?=[\\/])";
    let segments = format!(
        r"(?:[\\/](?:\(\.{{1,3}}\))*(?:{bare}|\[{{1,2}}[\p{{L}}\p{{M}}\p{{N}}._-]+(?:=[\p{{L}}\p{{N}}_]+)?\]{{1,2}}|(?<!\$)\{{-?\$[\p{{L}}\p{{M}}\p{{N}}_]*\}}|{route})+)+"
    );
    let location = format!(r"(?:(?::\d+){{1,2}}|{compiler})");
    let shell =
        r#"(?:[^\s"'`<>“”‘’«»„‟‹›|;&]|(?<=(?<!\\)\\)[|;&]|(?<=[\p{L}\p{N}])’(?=[\p{L}\p{N}]))"#;
    let first = format!(r"(?:{bare}|[#,%!^~])");
    let escaped = format!(
        r"(?<escaped>(?:~\/|\.{{1,2}}\/|\/|(?<!{first}){bare}{first}*\/){shell}+(?:(?<=\\) {shell}+)+|(?<!{first}|(?<!\\)\\ ){bare}{first}*(?:\\ {first}*)+\/{shell}*(?:(?<=\\) {shell}+)*)"
    );
    let quoted = format!(
        r"(?:[\p{{L}}\p{{M}}\p{{N}}._ ,&!-]|(?<=[\p{{L}}\p{{N}}])['’](?=[\p{{L}}\p{{N}}])|{joiner})"
    );
    let suffix = r"(?:\([\p{L}\p{M}\p{N} _-]*\)|\[[\p{L}\p{M}\p{N} _-]*\])";
    let folder = format!(r"(?:{quoted}|[$+@])+{suffix}?");
    let dash = r": (\d+): (?:(?:Syntax error: |arithmetic expression: |set: Illegal option -|exit: Illegal number: |cd: can't cd to ).*\S|Bad substitution|(?:\.: )?cannot (?:open|create) [^:]+: (?:No such file|Directory nonexistent|Permission denied)|shift: can't shift that many|local: not in a function|read: arg count|[^:]+: (?:not found|Permission denied|parameter not set(?: or null)?|is read only))\s*$";
    let node = r"(?:(?:\/(?!\/)|[A-Za-z]:[\\/])(?:[^:]|:(?!\s|\/\/))+|file:\/\/\/(?:[A-Za-z]:)?[^:]+):\d+:\d+";
    vec![
        ("@ESCAPED@", escaped),
        ("@SEGMENTS@", segments),
        ("@LOCATION@", location),
        ("@COMPILER@", compiler),
        ("@QUOTED_SUFFIX@", suffix.to_owned()),
        ("@QUOTED_FOLDER@", folder),
        ("@QUOTED_CHAR@", quoted),
        ("@SEVERITY@", severity.to_owned()),
        ("@ROUTE@", route.to_owned()),
        ("@BARE@", bare),
        ("@JOINER@", joiner.to_owned()),
        ("@LINK@", link.to_owned()),
        ("@DASH@", dash.to_owned()),
        ("@NODE@", node.to_owned()),
    ]
});

macro_rules! patterns {
    ($($name:ident = ($pattern:expr, $flags:expr);)*) => {
        $(static $name: LazyLock<Pattern> = LazyLock::new(|| Pattern::new($pattern, $flags));)*
    };
}

patterns! {
    URL = (r"https?://@LINK@+", "iu");
    PROMPT = (r"^PS ((?:[A-Za-z]:[\\/]|\\\\|\/)[^>\r\n]*)>", "u");
    SCRIPT = (r#"^At ((?:[A-Za-z]:[\\/]|\/(?!\/))[^:"<>|?*\r\n]+:\d+) char:(\d+)$"#, "u");
    NODE_FRAME = (r"^\s*at (?:[^(]+ \((@NODE@)\)|(?:async )?(@NODE@))$", "u");
    LOCATION = (r"(?:\.[\p{L}\p{N}_+-]+|(?<=^|[\\/\[])\w+file)(:\d+(?::\d+)?(?=[:\s,)\]]|-\d+: |$)|\(\d+(?:, ?\d+)?\)(?=[: <\w])|\[\d+\](?=: ))", "iu");
    WORD_LOCATION = (r"(?:,|:| on)? line \d+\b(?![\\/])|: \d+: |: syntax error in line \d+|: SyntaxError: | \d+:\d+(?:-\d+(?::\d+)?)?\s*$", "u");
    PATH_NAME = (r#"^(?:[A-Za-z]:[\\/])?(?:[^:"'`<>|\r\n]|(?<=[\p{L}\p{N}])'(?=[\p{L}\p{N}]))+$"#, "u");
    FILE_NAME = (r"\.[\p{L}\p{N}_+-]+$", "u");
    ROOT = (r"^(?:[A-Za-z]:|\.{1,2}|~)?[\\/]", "u");
    LABEL = (r"^(?:(?![A-Za-z]:[\\/])[\w.-]+:(?!\/\/) ?)+", "u");
    ROW_PREFIX = (r"^(?:\d+:\d+:\d+ |SUMMARY: \S+: \S+ |\[[\w.-]+\] |(?:ERROR|WARNING|Found \d+ errors?) in |\s*\d+  |> |[\s│]*on |In |\s+)", "u");
    LOCATION_PREFIX = (r"^(?:In file included from |\s+from | *(?:--+>|┌─+) | *❯ (?:[^\s/]+ (?=\S+\/))?)", "u");
    FIELD = (r"[,:] file |\) at |\b(?:[Ee]rror|[Ww]arning) at |, starting at: |', | panicked at ", "u");
    ROOT_AFTER_SPACE = (r" (?=(?:[A-Za-z]:|\.{1,2}|~)?[\\/])", "u");
    FRAME_BEFORE = (r"(?:^\s*at |\b0x[\da-f]+:)", "iu");
    ON_LINE = (r"^(?: on)? line ", "u");
    ON_OR_IN = (r"^(?:[│ ]*on |In )", "u");
    ROOTED = (r" (?:at|in) (?=(?:[A-Za-z]:|\.{1,2}|~)?[\\/])", "u");
    COLON_DIGIT = (r"^: \d", "u");
    SLASH = (r"[\\/]", "u");
    WORD = (r"^\w+$", "u");
    LINE_ONLY = (r"^, line \d+\.?$", "u");
    IN_LINE = (r"^ line \d+:", "u");
    CHECK_HEADER = (r" [\w/-]+(?: +[A-Z]+)? +[─━]+$", "u");
    HEADER_END = (r"[─━]$", "u");
    HEADER_POSITION = (r"(?::\d+){1,2}$", "u");
    AFTER_RANGE = (r"^-\d+(?=: )", "u");
    LINE_COLUMN_ONLY = (r"^:\d+:\d+$", "u");
    AFTER_COMPILER = (r"^(?: - |: )", "u");
    PARENS_ONLY = (r"^\(\d+\)$", "u");
    TYPE_PREFIX = (r"^(?:\w+\.)*[A-Z]\w*@", "u");
    VERSION = (r"^\d+(?:\.\d+)+$", "u");
    AFTER_COLON = (r"^:(?:\s|in |$)", "u");
    MESSAGE_AFTER = (r"^(?:: (?:error|warning)\b| - | [A-Z]+\d+| at | in )", "iu");
    COMPILER_AFTER = (r"^: [A-Z]+\d+: ", "u");
    PROSE_AFTER = (r"^(?::| - | (?:[A-Z]+\d+|at |in ))", "u");
    ROOT_INSIDE = (r" (?:[A-Za-z]:)?[\\/]", "u");
    SPAN_AFTER = (r"^:\((\d+),\d+\)-\(\d+,\d+\)", "u");
    LINE_AFTER_PATH = (r"^(?:(?::| on|,)? | \((?=line \d+\)))line (\d+)\b(?![\\/])", "u");
    BEFORE_MEMBER = (r"^ (\d+:\d+)(?= {2})", "u");
    LINE_BEFORE_FILE = (r"(?:(?:--|near )line (\d+) of file |bad config line (\d+) in file )", "u");
    BABEL_AFTER = (r"^: .*\((\d+):\d+\)\s*$", "u");
    PRETTIER_AFTER = (r"^: .*\((\d+:\d+)\)\s*$", "u");
    GRAPHVIZ_AFTER = (r"^: syntax error in line (\d+)\b", "u");
    WEBPACK_AFTER = (r"^ (\d+):\d+(?:-\d+(?::\d+)?)?\s*$", "u");
    WEBPACK_BEFORE = (r"^(?:ERROR|WARNING) in $", "u");
    DASH_AFTER = (r"^@DASH@", "u");
    GROOVY_AFTER = (r"^: (\d+): .* @ line \1, column \d+\.\s*$", "u");
    ROLLUP_AFTER = (r"^ \((\d+):\d+\)(?=: |\s*$)", "u");
    PLUGIN_NAME = (r"^[\w:-]+$", "u");
    DASH_FILE = (r"^(.+?(?:\.[\p{L}\p{N}_-]+|:\d+(?::\d+)?))[\u2013\u2014][^\\/]*$", "u");
    PUNCTUATION = (r"(?<![.,;:!?…])[.,;:!?…]+$", "u");
    REQUEST_ROUTE = (r#"(?:^|[\s"'`])(?:GET|HEAD|POST|PUT|PATCH|DELETE|OPTIONS|CONNECT|TRACE|proxying)\s+["'`]?(?:\/|[A-Za-z0-9_-]+\/)[^\s?]*\?\S*"#, "u");
    SCHEME_URL = (r"(?<![A-Za-z\d_+.\\/-])[+-]?[A-Za-z][A-Za-z\d+.-]+:\/\/@LINK@+", "u");
    SCP_REMOTE = (r#"(?<![\w.@-])[\w.-]+@[\w.-]+:[^\s"'`<>]+"#, "u");
    FILE_PATH = (r"@ESCAPED@|(?:~[\\/]|\.{1,2}[\\/]|\/|[A-Za-z]:[\\/]|\\\\)(?:(?!\(\d+, \d+\)@SEVERITY@)@LINK@)+(?:\(\d+, \d+\)(?=@SEVERITY@))?|(?<![\p{L}\p{M}\p{N}._$+@-]|[\p{L}\p{N}]’|@JOINER@)(?:@ROUTE@@SEGMENTS@@LOCATION@|@BARE@+(?:@SEGMENTS@|\.\p{L}[\p{L}\p{M}\p{N}_-]*(?=:\d+:\d|(?<reference>:\d+: )|:\(\d+,\d+\)-\(\d|@COMPILER@|(?<=\.s[ac]ss) \d+:\d+ {2}))@LOCATION@?)", "u");
    QUOTED_CONTENT = (r"^(?:(?:~[\\/]|\.{1,2}[\\/]|\/|[A-Za-z]:[\\/]|\\\\|@QUOTED_FOLDER@[\\/])[^\r\n]*|@QUOTED_CHAR@+(?:@QUOTED_SUFFIX@(?:\.[\p{L}\p{M}\p{N}_-]+)*)?\.[\p{L}\p{M}\p{N}_-]+(?::\d+){0,2})$", "u");
    QUOTED_PROSE = (r"^(?:[^\\/]*[,&!]|(?=[^\\/]* )[^\\/]*[$+@])", "u");
    AFTER_QUOTE = (r"(?::\d+){0,2}", "u");
    LATIN = (r"^[\p{Script=Latin}\p{N}]$", "u");
    STRING_PREFIX = (r"(?<![\p{L}\p{N}_])[bfru]{1,2}$", "iu");
    BEFORE_TEXT = (r"^.+?(?::\d+){1,2}(?=:)", "u");
    POSITIONS_ONLY = (r"^(?::\d+)+$", "u");
    LINE_AND_COLUMN_END = (r"(?::\d+){2}$", "u");
    NAME_BEFORE_TEXT = (r"^(?:[A-Za-z]:)?[^:]+?\.[\p{L}\p{N}_-]+(?=:(?:[^\d\\/]|\/[/*]))", "u");
    PARENTHESIZED = (r"(?<![\\/])\((\d+)(?:[,:] ?(\d+))?\)$", "u");
    CONTEXT_LINE = (r"^(.*?\.[\p{L}\p{N}_]+)-(\d+)-", "u");
    SPAN_POSITION = (r"(?<![\\/]):\((\d+),(\d+)\)-\(\d+,\d+\)$", "u");
    BRACKETED = (r"(?<![\\/]):\[(\d+)(?:,(\d+))?\]$", "u");
    KSH = (r"(?<=\.\p{L}[\p{L}\p{N}]*)\[(\d+)\]$", "u");
    LINE_WORD = (r"(?<![\\/]):line$", "u");
    NUMBER_AFTER_LINE = (r"^ (\d+)\b", "u");
    LINE_AFTER_QUOTE = (r#"^(?:",? line |' line: |': line )(\d+)\b"#, "u");
    BEFORE_FUNCTION = (r"^.+[^\\/]\(\d+\)(?=[\p{L}\p{M}\p{N}_]+\(\)-?$)", "u");
    TS_ERROR = (r"^:\s+(?:error|warning) TS\d+:", "u");
    TS_POSITION = (r"\((\d+),(\d+)\)$", "u");
    ENDS_LINE = (r":\d+(?:-\d+)?$", "u");
    BRACKET_PATH = (r"(?<!\S)\[(?<path>[^ \[\]\r\n][^\[\]\r\n]*)\](?!\S)", "u");
    QUOTE = (r#"["'`]"#, "u");
    TOKENS = (r#"\\[\\\[\]<>]|\[|\](?:\([^\S\n]*<?)?|[()]|(?:https?|file):\/\/|[\s"'`<>]+"#, "iu");
    COMMENT = (r"\/[/*]", "u");
    DRIVE = (r"^[A-Za-z]:", "u");
    FOLDER_TAIL = (r#"^(?:[\\/](?:(?<=\(\d+), (?=\d+\)@SEVERITY@)|[^\s"'`<>])*)?"#, "u");
    FOLDER_BEFORE = (r#"[^\s"'`<>(=:\[{*]"#, "u");
    FOLDER_AFTER = (r#"^(?:$|[\s"'`<>)\]}*]|[:,.;](?:$|\s))"#, "u");
    ENDS_SHORT = (r#"^[\p{L}\p{N}._][^\s]*$"#, "u");
    PLAIN_LINE = (r"[.:/\\(]", "u");
    SPACE = (r"\s", "u");
    FILE_URL = (r"^file:\/\/(?:localhost)?\/(?![\\/])", "iu");
    STARS_BEFORE = (r"(?<!\*)\*+$", "u");
    URI_POSITION = (r":(\d+)(?::(\d+))?$", "u");
    DRIVE_ENCODED = (r"^\/([a-z])%3a\/", "iu");
    BAD_NAME = (r"%00|^\/(?:\/|%2f|%5c)", "iu");
    CODE_SPAN = (r"`[^`]*`", "u");
    STARS = (r"\*+", "u");
    OPENS = (r"^[\s(\[{]?$", "u");
}

/// The character before byte `at`.
fn before_char(line: &str, at: usize) -> Option<char> {
    line[..at].chars().next_back()
}

/// The character at byte `at`.
fn char_at(line: &str, at: usize) -> Option<char> {
    line[at..].chars().next()
}

fn text_of(character: Option<char>) -> String {
    character.map(String::from).unwrap_or_default()
}

fn diagnostic_start(before: &str, after: &str) -> usize {
    if ROOT.test(before) {
        return 0;
    }
    if let Some(prefix) = LOCATION_PREFIX.exec(before) {
        return prefix.end();
    }
    if after.is_empty()
        && let Some(root) = ROOT_AFTER_SPACE.exec(before)
    {
        return root.start() + 1;
    }
    if after.starts_with(']') || after.starts_with(": ") && after.contains(']') {
        let open = before.rfind('[');
        let past = match (open, before.rfind(']')) {
            (Some(open), Some(closed)) => open > closed,
            (Some(_), None) => true,
            _ => false,
        };
        if let Some(open) = open
            && past
            && !before.contains("]:")
        {
            return open + 1;
        }
    }
    if after.starts_with(')') && FRAME_BEFORE.test(before) {
        return before.rfind('(').map_or(0, |at| at + 1);
    }
    if let Some(field) = FIELD.all(before).pop() {
        return field.end();
    }
    if ON_LINE.test(after) && !ON_OR_IN.test(before) {
        let rooted = ROOTED.all(before).pop();
        let at = before.rfind(" at ").max(before.rfind(" in "));
        if let Some(rooted) = rooted {
            let tail = at.map_or(0, |at| at + 4);
            let tail = before.get(tail..).unwrap_or_default();
            if after.starts_with(" on line ") || SLASH.test(tail) {
                return rooted.end();
            }
        }
        if let Some(at) = at {
            return at + 4;
        }
    }
    if after.starts_with(" # ") {
        return before.find(' ').map_or(0, |at| at + 1);
    }
    let prefix = ROW_PREFIX.exec(before).or_else(|| LABEL.exec(before));
    prefix.map_or(0, |found| found.end())
}

fn has_line_marker(prefix: &str, name: &str, after: &str) -> bool {
    if COLON_DIGIT.test(after) {
        return DASH_AFTER.test(after) || GROOVY_AFTER.test(after);
    }
    if SLASH.test(name) {
        return true;
    }
    if !FILE_NAME.test(name) && !(!prefix.is_empty() && WORD.test(name)) {
        return false;
    }
    if name.contains(' ') && !prefix.ends_with(" file ") {
        return after.starts_with(": ");
    }
    if after.starts_with(", line ") {
        return prefix.ends_with(" file ") && LINE_ONLY.test(after);
    }
    if after.starts_with(" on line ") {
        return prefix.contains(": ");
    }
    if after.starts_with(" line ") {
        return !prefix.trim().is_empty() && (prefix != "In " || IN_LINE.test(after));
    }
    true
}

/// A candidate: what matched, where, and for a quoted path the path and the position after it.
#[derive(Clone)]
struct Candidate {
    all: String,
    index: usize,
    quoted: Option<(String, String)>,
    escaped: bool,
}

impl Candidate {
    fn bare(all: impl Into<String>, index: usize) -> Self {
        Self {
            all: all.into(),
            index,
            quoted: None,
            escaped: false,
        }
    }
}

/// A diagnostic's path: what is matched, where, and the name in it.
struct Diagnostic {
    all: String,
    index: usize,
    name: String,
}

fn valid_name(name: &str) -> bool {
    PATH_NAME.test(name) && name.trim() == name && !name.contains("\\ ")
}

fn diagnostic_path(line: &str, continues: bool, location: Option<&Match>) -> Option<Diagnostic> {
    let found = |all: &str, index: usize, name: &str| {
        Some(Diagnostic {
            all: all.to_owned(),
            index,
            name: name.to_owned(),
        })
    };
    if !continues
        && HEADER_END.test(line)
        && let Some(header) = CHECK_HEADER.exec(line)
    {
        let text = &line[..header.start()];
        let name = HEADER_POSITION.replace(text, "");
        if FILE_NAME.test(&name) && valid_name(&name) {
            return found(text, 0, &name);
        }
    }
    if !continues && let Some(leading) = LINE_BEFORE_FILE.exec(line) {
        let index = leading.end();
        let name = line[index..].trim_end();
        if valid_name(name) {
            return found(name, index, name);
        }
    }

    if !continues
        && let Some(word) = WORD_LOCATION.exec(line)
        && location.is_none_or(|location| word.start() < location.start())
    {
        let before = &line[..word.start()];
        let after = &line[word.start()..];
        let start = diagnostic_start(before, after);
        let name = &before[start..];
        if valid_name(name) && has_line_marker(&before[..start], name, after) {
            return found(name, start, name);
        }
    }
    let location = location?;
    let position = &line[location.group(1)?];
    let end = location.end();
    let before = &line[..end - position.len()];
    let after = AFTER_RANGE.replace(&line[end..], "");
    let after = after.as_str();
    let compiler = position.starts_with('(') || LINE_COLUMN_ONLY.test(position);
    if continues && (!compiler || !AFTER_COMPILER.test(after)) {
        return None;
    }
    let typed = (PARENS_ONLY.test(position) && after.starts_with(": "))
        .then(|| TYPE_PREFIX.exec(before))
        .flatten();
    let start = typed.map_or_else(|| diagnostic_start(before, after), |typed| typed.end());
    let name = &before[start..];
    if !valid_name(name) || VERSION.test(name) {
        return None;
    }
    if after.starts_with(':') && !AFTER_COLON.test(after) {
        return None;
    }
    let directory = SLASH.test(name);
    if name.contains(' ') {
        if start == 0
            && !directory
            && !position.starts_with('(')
            && !MESSAGE_AFTER.test(after)
            && !COMPILER_AFTER.test(after)
        {
            return None;
        }
        if !after.is_empty() && start == 0 && !ROOT.test(name) && !PROSE_AFTER.test(after) {
            return None;
        }
        if ROOT.test(name) && ROOT_INSIDE.test(name) {
            return None;
        }
    } else if directory && before_char(before, start) != Some(':') && !position.starts_with('(') {
        return None;
    }
    found(&line[start..end], start, name)
}

fn is_babel_prefix(before: &str) -> bool {
    if before.ends_with("SyntaxError: ") {
        return true;
    }
    let Some(head) = before.strip_suffix("] ") else {
        return false;
    };
    let Some(open) = head.rfind("[plugin:") else {
        return false;
    };
    let name = &head[open + "[plugin:".len()..];
    !name.is_empty() && PLUGIN_NAME.test(name)
}

fn adjacent_position(before: &str, after: &str, continues: bool) -> Option<String> {
    let direct = [&LINE_AFTER_PATH, &SPAN_AFTER, &BEFORE_MEMBER]
        .iter()
        .find_map(|pattern| pattern.group(after));
    if direct.is_some() || continues {
        return direct;
    }
    if before.ends_with(" file ")
        && let Some(leading) = LINE_BEFORE_FILE.exec(before)
        && leading.end() == before.len()
    {
        return LINE_BEFORE_FILE.group(before);
    }
    let when = |yes: bool, pattern: &LazyLock<Pattern>| yes.then(|| pattern.group(after)).flatten();
    when(is_babel_prefix(before), &BABEL_AFTER)
        .or_else(|| when(before == "[error] ", &PRETTIER_AFTER))
        .or_else(|| when(before == "Error: ", &GRAPHVIZ_AFTER))
        .or_else(|| when(WEBPACK_BEFORE.test(before), &WEBPACK_AFTER))
        .or_else(|| DASH_AFTER.group(after))
        .or_else(|| GROOVY_AFTER.group(after))
        .or_else(|| ROLLUP_AFTER.group(after))
}

/// `SCRIPT_PUNCTUATION` of `markdownLinks.ts`.
fn script_punctuation(letter: char) -> bool {
    static MARKS: LazyLock<Pattern> = LazyLock::new(|| {
        Pattern::new(
            r"(?=[\u3000-\u303F\uFF00-\uFFEF\u060C\u061B\u061F\u06D4])[\p{P}\p{S}]",
            "u",
        )
    });
    MARKS.test(&letter.to_string())
}

/// Where ASCII text runs into such a mark.
fn punctuation_after_ascii(text: &str) -> Option<usize> {
    let (at, letter) = text
        .char_indices()
        .find(|(_, letter)| !('!'..='~').contains(letter))?;
    (at > 0 && script_punctuation(letter)).then_some(at)
}

fn without_punctuation(text: &str) -> &str {
    PUNCTUATION
        .exec(text)
        .map_or(text, |found| &text[..found.start()])
}

fn trim_closing(raw: &str, emphasis: &str) -> String {
    let value = punctuation_after_ascii(raw).map_or(raw, |stop| &raw[..stop]);
    let bare = without_punctuation(value);
    let closes = !emphasis.is_empty() && bare.ends_with(emphasis);
    let output = if closes {
        without_punctuation(&bare[..bare.len() - emphasis.len()])
    } else {
        bare
    };
    let opener = |closer: char| match closer {
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
    };
    if output.chars().next_back().and_then(opener).is_none() {
        return output.to_owned();
    }
    let mut depth = [0usize; 3];
    let kind = |open: char| match open {
        '(' => Some(0),
        '[' => Some(1),
        '{' => Some(2),
        _ => None,
    };
    let mut unmatched = Vec::new();
    for (at, letter) in output.char_indices() {
        match opener(letter).and_then(kind) {
            None => {
                if let Some(kind) = kind(letter) {
                    depth[kind] += 1;
                }
            }
            Some(kind) if depth[kind] > 0 => depth[kind] -= 1,
            Some(_) => unmatched.push(at),
        }
    }
    let mut end = output.len();
    while let Some(letter) = output[..end].chars().next_back() {
        let at = end - letter.len_utf8();
        if !unmatched.contains(&at) && !".,;:!?…".contains(letter) {
            break;
        }
        end = at;
    }
    let peeled = &output[..end];
    if !closes && end < output.len() && !emphasis.is_empty() && peeled.ends_with(emphasis) {
        trim_closing(&peeled[..peeled.len() - emphasis.len()], "")
    } else {
        peeled.to_owned()
    }
}

/// The marks of emphasis that are open where the link starts.
fn emphasis_before(line: &str, start: usize) -> String {
    let mut text = line.to_owned().into_bytes();
    for span in CODE_SPAN.all(line) {
        text[span.range()].fill(b' ');
    }
    let text = String::from_utf8_lossy(&text).into_owned();
    let backticks: Vec<usize> = line.match_indices('`').map(|(at, _)| at).collect();
    let before = backticks.iter().filter(|&&at| at < start).count();
    if before % 2 == 1 && before < backticks.len() {
        return String::new();
    }
    // Each run: where it starts and ends, whether it follows a space, and what is open after it.
    let mut open: Vec<String> = Vec::new();
    let mut runs: Vec<(usize, usize, bool, Vec<String>)> = Vec::new();
    for run in STARS.all(&text) {
        let (index, end) = (run.start(), run.end());
        let value = &text[index..end];
        let after_space = OPENS.test(&text_of(before_char(&text, index)));
        if after_space {
            let after = text_of(char_at(&text, end));
            if !after.is_empty() && !SPACE.test(&after) {
                open.push(value.to_owned());
            }
        } else if open.last().is_some_and(|one| one == value) {
            open.pop();
        }
        runs.push((index, end, after_space, open.clone()));
    }
    let complete = runs.iter().filter(|run| run.1 < start).count();
    let stack = complete
        .checked_sub(1)
        .map(|last| runs[last].3.clone())
        .unwrap_or_default();
    let top = || stack.last().cloned().unwrap_or_default();
    match runs.get(complete) {
        Some(cut) if cut.0 < start && !cut.2 => {
            if top() == "*".repeat(start - cut.0) {
                stack
                    .len()
                    .checked_sub(2)
                    .map(|parent| stack[parent].clone())
                    .unwrap_or_default()
            } else {
                top()
            }
        }
        _ => top(),
    }
}

fn overlaps(a: &Link, b: &Link) -> bool {
    a.start < b.end && b.start < a.end
}

fn hits(spans: &[Range<usize>], start: usize, end: usize) -> bool {
    spans
        .iter()
        .any(|span| span.start < end && start < span.end)
}

fn quoted_candidates(line: &str) -> Vec<Candidate> {
    let mut found = Vec::new();
    // The quote that is open of each kind: where, and whether it was escaped.
    let mut openers: [Option<(usize, bool)>; 3] = [None; 3];
    for quote_match in QUOTE.all(line) {
        let index = quote_match.start();
        let quote = &line[index..=index];
        let kind = match quote {
            "\"" => 0,
            "'" => 1,
            _ => 2,
        };
        let slashes = line[..index]
            .bytes()
            .rev()
            .take_while(|&b| b == b'\\')
            .count();
        let run_start = index - slashes;
        let escaped = slashes % 2 == 1;
        let before = text_of(before_char(line, if escaped { run_start } else { index }));
        let after = text_of(char_at(line, index + 1));
        let blank = |text: &str| text.trim().is_empty();
        if let Some((at, was_escaped)) = openers[kind].take()
            && (escaped || !was_escaped)
            && (!blank(&before) || blank(&after))
        {
            let to = if escaped && was_escaped {
                index - 1
            } else {
                index
            };
            let path = line.get(at + 1..to).unwrap_or_default();
            if !QUOTED_CONTENT.test(path) {
                continue;
            }
            let position = if was_escaped {
                None
            } else {
                AFTER_QUOTE.at(line, index + 1)
            };
            let position = position.map_or("", |found| &line[found.range()]);
            found.push(Candidate {
                all: format!("{quote}{path}{quote}{position}"),
                index: at,
                quoted: Some((path.to_owned(), position.to_owned())),
                escaped: false,
            });
            continue;
        }
        let head: Vec<char> = line[..run_start].chars().rev().take(3).collect();
        let head: String = head.into_iter().rev().collect();
        let apostrophe =
            quote == "'" && LATIN.test(&before) && LATIN.test(&after) && !STRING_PREFIX.test(&head);
        if !apostrophe && (!blank(&after) || blank(&before)) {
            openers[kind] = Some((index, escaped));
        }
    }
    if line.contains('[') {
        for bracket in BRACKET_PATH.all(line) {
            let Some(path) = bracket.named_group("path").map(|range| &line[range]) else {
                continue;
            };
            if FILE_NAME.test(path) && QUOTED_CONTENT.test(path) {
                found.push(Candidate {
                    all: line[bracket.range()].to_owned(),
                    index: bracket.start(),
                    quoted: Some((path.to_owned(), String::new())),
                    escaped: false,
                });
            }
        }
    }
    found
}

/// Blanks a Markdown label's `](` and its `)`, at the same length.
fn separate_destinations(line: &str) -> String {
    if !line.contains("](") {
        return line.to_owned();
    }
    let mut labels: Vec<bool> = Vec::new();
    let (mut in_url, mut depth, mut angle) = (false, 0i32, false);
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    for found in TOKENS.all(line) {
        let token = &line[found.range()];
        out.push_str(&line[at..found.start()]);
        at = found.end();
        let mut kept = token.to_owned();
        if angle {
            if !token.starts_with('\\') && token.contains('>') {
                angle = false;
            }
        } else if token == "[" {
            labels.push(!in_url);
        } else if token.starts_with(']') {
            let opens = token.starts_with("](");
            if labels.pop().unwrap_or(false) && opens {
                (in_url, depth, angle) = (false, 1, token.ends_with('<'));
                kept = format!("  {}", &token[2..]);
            } else if opens && depth > 0 {
                depth += 1;
            }
        } else if token == "(" || token == ")" {
            if depth > 0 {
                depth += if token == "(" { 1 } else { -1 };
                if depth == 0 {
                    in_url = false;
                    " ".clone_into(&mut kept);
                }
            }
        } else if !token.starts_with('\\') {
            in_url = token.contains("://");
        }
        out.push_str(&kept);
    }
    out.push_str(&line[at..]);
    out
}

fn context_line_location(text: &str) -> String {
    let drive = if DRIVE.test(text) { 2 } else { 0 };
    if text[drive..].contains(':') {
        return text.to_owned();
    }
    let mut end = COMMENT.exec(text).map_or(text.len(), |found| found.start());
    while end > 0 && text[..end].ends_with(['/', '\\']) {
        end -= 1;
    }
    let head = &text[..end];
    let segment = head.rfind(['/', '\\']).map_or(0, |at| at + 1);
    match CONTEXT_LINE.exec(&head[segment..]) {
        Some(found) => {
            let part = &head[segment..];
            let group = |number| found.group(number).map_or("", |range| &part[range]);
            format!("{}{}:{}", &head[..segment], group(1), group(2))
        }
        None => text.to_owned(),
    }
}

/// Backslash escapes of an unquoted POSIX shell path (`unescapeShellPath`).
fn unescape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut letters = path.chars().peekable();
    while let Some(letter) = letters.next() {
        let escapes =
            |next: char| next.is_whitespace() || "'\"\\()[]{}<>|&;$`!*?#~^=,".contains(next);
        if letter == '\\' && letters.peek().is_some_and(|&next| escapes(next)) {
            out.extend(letters.next());
        } else {
            out.push(letter);
        }
    }
    out
}

fn collect(
    line: &str,
    url: bool,
    candidates: &[Candidate],
    existing: &[Link],
    continues: bool,
) -> Vec<Link> {
    let taken: Vec<Range<usize>> = existing.iter().map(|one| one.start..one.end).collect();
    let mut matches: Vec<Link> = Vec::new();
    for candidate in candidates {
        let quoted = candidate.quoted.as_ref();
        let raw = match quoted {
            Some((path, position)) => format!("{path}{position}"),
            None => candidate.all.clone(),
        };
        let start = candidate.index + usize::from(quoted.is_some());
        if raw.is_empty() {
            continue;
        }
        let mut emphasis_start = start;
        while before_char(line, emphasis_start) == Some('*') {
            emphasis_start -= 1;
        }
        let emphasis = &line[emphasis_start..start];
        let trimmed = if quoted.is_some() {
            raw.clone()
        } else {
            let emphasis = if !emphasis.is_empty() {
                emphasis.to_owned()
            } else if raw.contains('*') {
                emphasis_before(line, start)
            } else {
                String::new()
            };
            trim_closing(&raw, &emphasis)
        };
        if trimmed.is_empty() || !url && is_url(&trimmed) {
            continue;
        }
        let bare = !url && quoted.is_none();
        let cut = bare
            .then(|| BEFORE_TEXT.exec(&trimmed).map(|found| found.end()))
            .flatten();
        let dash = bare.then(|| DASH_FILE.group(&trimmed)).flatten();
        let fallback_text = dash.or_else(|| {
            let cut = cut?;
            (!POSITIONS_ONLY.test(&trimmed[cut..]) || LINE_AND_COLUMN_END.test(&trimmed[..cut]))
                .then(|| trimmed[..cut].to_owned())
        });
        let after_all = line.get(start + trimmed.len()..).unwrap_or_default();
        let text = if !url && TS_ERROR.test(after_all) {
            TS_POSITION.replace(&trimmed, ":$1:$2")
        } else {
            trimmed.clone()
        };
        let located = if bare {
            let mut located = SPAN_POSITION.replace(&text, ":$1:$2");
            for pattern in [&PARENTHESIZED, &BRACKETED] {
                if let Some(found) = pattern.exec(&located) {
                    let with = if found.group(2).is_some() {
                        ":$1:$2"
                    } else {
                        ":$1"
                    };
                    located = pattern.replace(&located, with);
                }
            }
            located = KSH.replace(&located, ":$1");
            let located = context_line_location(&located);
            match NUMBER_AFTER_LINE.group(after_all) {
                Some(row) if LINE_WORD.test(&located) => {
                    LINE_WORD.replace(&located, &format!(":{row}"))
                }
                _ => located,
            }
        } else {
            text.clone()
        };
        let frame = bare
            .then(|| BEFORE_FUNCTION.exec(&text).map(|found| found.end()))
            .flatten();
        let name = bare
            .then(|| NAME_BEFORE_TEXT.exec(&text).map(|found| found.end()))
            .flatten();
        let position = (!url && !ENDS_LINE.test(&trimmed))
            .then(|| match quoted {
                Some(_) => LINE_AFTER_QUOTE.group(after_all),
                None => adjacent_position(&line[..start], after_all, continues),
            })
            .flatten();
        let fallback = if let Some(shorter) = fallback_text {
            let end = start + shorter.len();
            Some((shorter, end))
        } else if located != text {
            Some((located, start + trimmed.len()))
        } else if let Some(frame) = frame {
            let shorter = &text[..frame];
            let mut read = shorter.to_owned();
            if let Some(found) = PARENTHESIZED.exec(shorter) {
                let with = if found.group(2).is_some() {
                    ":$1:$2"
                } else {
                    ":$1"
                };
                read = PARENTHESIZED.replace(shorter, with);
            }
            Some((read, start + frame))
        } else {
            name.map(|name| (text[..name].to_owned(), start + name))
        };
        let spans_quote = quoted.is_some_and(|(_, position)| !position.is_empty());
        let mut link = Link {
            url,
            text: match position {
                Some(position) => format!("{text}:{position}"),
                None => text,
            },
            start,
            end: start + trimmed.len() + usize::from(spans_quote),
            fallback,
            inner: Vec::new(),
        };
        if candidate.escaped {
            link.text = unescape(&link.text);
            if let Some((text, _)) = &mut link.fallback {
                *text = unescape(text);
            }
        }
        if hits(&taken, link.start, link.end) || matches.iter().any(|one| overlaps(one, &link)) {
            continue;
        }
        matches.push(link);
    }
    matches
}

/// Ends a path at the `](` that closes a Markdown label opened before it.
fn end_at_label<'a>(path: &'a str, separated: &str) -> &'a str {
    let mut depth = 0i32;
    for (at, bracket) in path.char_indices().filter(|(_, c)| matches!(c, '[' | ']')) {
        depth += if bracket == '[' { 1 } else { -1 };
        if depth < 0
            && separated
                .get(at..)
                .is_some_and(|rest| rest.starts_with("  "))
        {
            return &path[..at];
        }
    }
    path
}

fn folder_candidates(line: &str, separated: &str, folder: &str) -> Vec<Candidate> {
    let trimmed = folder.trim_end_matches(['/', '\\']);
    let parts: Vec<String> = trimmed
        .split(['/', '\\'])
        .map(|part| {
            let mut escaped = String::new();
            for letter in part.chars() {
                if ".*+?^${}()|[]\\".contains(letter) {
                    escaped.push('\\');
                }
                escaped.push(letter);
            }
            escaped
        })
        .collect();
    let Ok(pattern) = Regex::with_flags(&parts.join("[\\\\/]"), Flags::from("u")) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for root in pattern.find_iter(line) {
        let index = root.start();
        if FOLDER_BEFORE.test(&text_of(before_char(line, index))) {
            continue;
        }
        let root = &line[root.range()];
        let start = index + root.len();
        let tail = FOLDER_TAIL
            .exec(&line[start..])
            .map_or("", |one| &line[start..start + one.end()]);
        let unlabelled = end_at_label(tail, separated.get(start..).unwrap_or_default());
        let whole = format!("{root}{unlabelled}").replace(' ', "_");
        let rest = match punctuation_after_ascii(&whole) {
            Some(stop) if stop > root.len() => &unlabelled[..stop - root.len()],
            _ => unlabelled,
        };
        let after = &line[start + rest.len()..];
        if rest.is_empty() && !FOLDER_AFTER.test(after) {
            continue;
        }
        found.push(Candidate::bare(format!("{root}{rest}"), index));
    }
    found
}

fn add_spaced(link: &mut Link, name: &str) {
    if !matches!(link.inner.len(), 0 | 1) || ROOT.test(&link.text) {
        return;
    }
    let whole = link.clone();
    let from = |offset: usize, inner: Option<Link>| Link {
        url: whole.url,
        start: whole.start + offset,
        end: whole.end,
        text: whole.text.get(offset..).unwrap_or_default().to_owned(),
        fallback: whole
            .fallback
            .as_ref()
            .map(|(text, end)| (text.get(offset..).unwrap_or_default().to_owned(), *end)),
        inner: inner.into_iter().collect(),
    };
    let mut tail = link
        .inner
        .first()
        .cloned()
        .unwrap_or_else(|| from(name.rfind(' ').map_or(0, |at| at + 1), None));
    if tail.end != whole.end || ROOT.test(&tail.text) {
        return;
    }
    for _ in 0..2 {
        let Some(end) = (tail.start - whole.start).checked_sub(1) else {
            break;
        };
        if whole.text.as_bytes().get(end) != Some(&b' ') {
            break;
        }
        let offset = whole.text[..end].rfind(' ').map_or(0, |at| at + 1);
        if offset == 0 || !ENDS_SHORT.test(&whole.text[offset..end]) {
            break;
        }
        tail = from(offset, Some(tail));
    }
    link.inner = vec![tail];
}

/// The links of a line. `folder` is the terminal's; `continues` says that the line goes on past
/// what is given.
#[must_use]
pub fn extract(line: &str, folder: Option<&str>, continues: bool) -> Vec<Link> {
    let spaced_folder = folder.filter(|folder| SPACE.test(folder));
    if !PLAIN_LINE.test(line) && spaced_folder.is_none() {
        return Vec::new();
    }
    if !continues
        && let Some(script) = SCRIPT.exec(line)
        && let (Some(path), Some(column)) = (script.group(1), script.group(2))
    {
        let text = format!("{}:{}", &line[path.clone()], &line[column]);
        return vec![Link::path(text, 3, 3 + path.len())];
    }
    let frame = (!continues).then(|| NODE_FRAME.exec(line)).flatten();
    let location = frame.and_then(|frame| frame.group(1).or_else(|| frame.group(2)));
    let Some(location) = location else {
        return unframed(line, folder, continues, None);
    };
    if line[location.start..].starts_with("file:") {
        return unframed(line, folder, continues, Some(location));
    }
    let mut whole = Link::path(&line[location.clone()], location.start, location.end);
    let bare = DRIVE.replace(&whole.text, "");
    if bare.split(':').count() == 3 {
        return vec![whole];
    }
    let mut others = unframed(line, folder, continues, None);
    whole.inner = others
        .iter()
        .filter(|one| !one.url && overlaps(one, &whole))
        .cloned()
        .collect();
    others.retain(|one| !overlaps(one, &whole));
    others.push(whole);
    others.sort_by_key(|one| one.start);
    others
}

/// The `file:` links among `schemes`, as paths.
fn file_urls(line: &str, schemes: &[(usize, &str)], framed: bool) -> Vec<Link> {
    let mut found = Vec::new();
    for &(index, scheme) in schemes {
        let raw = scheme.strip_prefix(['+', '-']).unwrap_or(scheme);
        let start = index + scheme.len() - raw.len();
        if !FILE_URL.test(raw) {
            continue;
        }
        let emphasis = if raw.contains('*') {
            STARS_BEFORE.exec(&line[..start]).map_or_else(
                || emphasis_before(line, start),
                |stars| line[stars.range()].to_owned(),
            )
        } else {
            String::new()
        };
        let text = trim_closing(raw, &emphasis);
        let Ok(uri) = url::Url::parse(&text) else {
            continue;
        };
        let search = uri.query().filter(|q| !q.is_empty());
        let search = search.map_or(String::new(), |q| format!("?{q}"));
        let hash = uri.fragment().filter(|f| !f.is_empty());
        let hash = hash.map_or(String::new(), |f| format!("#{f}"));
        let path = uri.path();
        let rest = format!("{path}{search}{hash}");
        let position = URI_POSITION
            .exec(&rest)
            .filter(|position| framed || position.start() < path.len());
        let cut = position
            .as_ref()
            .map_or(path.len(), |one| one.start().min(path.len()));
        let filename = DRIVE_ENCODED.replace(&path[..cut], "/$1:/");
        if filename == "/" || BAD_NAME.test(&filename) {
            continue;
        }
        let trailing = match &position {
            Some(position) => {
                let group = |n| position.group(n).map_or("", |range| &rest[range]);
                let column = group(2);
                let column = if column.is_empty() {
                    String::new()
                } else {
                    format!("C{column}")
                };
                format!("#L{}{column}", group(1))
            }
            None => format!("{search}{hash}"),
        };
        found.push(Link::path(
            format!("file://{filename}{trailing}"),
            start,
            start + text.len(),
        ));
    }
    found
}

fn unframed(
    line: &str,
    folder: Option<&str>,
    continues: bool,
    location: Option<Range<usize>>,
) -> Vec<Link> {
    let prompt = PROMPT.exec(line).and_then(|found| found.group(1));
    let prompted: Vec<Link> = prompt
        .filter(|range| !range.is_empty())
        .map(|range| Link::path(&line[range.clone()], 3, 3 + range.len()))
        .into_iter()
        .collect();
    let separated = separate_destinations(line);
    let has_scheme = separated.contains("://");
    let schemes: Vec<(usize, &str)> = match &location {
        Some(location) => vec![(location.start, &line[location.clone()])],
        None if has_scheme => SCHEME_URL
            .all(&separated)
            .iter()
            .map(|one| (one.start(), &line[one.range()]))
            .collect(),
        None => Vec::new(),
    };
    let routes = if line.contains('?') {
        REQUEST_ROUTE.all(line)
    } else {
        Vec::new()
    };
    let not_paths: Vec<Range<usize>> = routes
        .iter()
        .map(Match::range)
        .chain(schemes.iter().map(|&(at, text)| at..at + text.len()))
        .collect();
    let remotes: Vec<Range<usize>> = if line.contains('@') {
        SCP_REMOTE
            .all(line)
            .iter()
            .map(|one| {
                let colon = line[one.range()].find(':').map_or(0, |at| at + 1);
                one.start() + colon..one.end()
            })
            .collect()
    } else {
        Vec::new()
    };
    let files = file_urls(line, &schemes, location.is_some());
    let url_candidates: Vec<Candidate> = if has_scheme {
        URL.all(&separated)
            .iter()
            .map(|one| Candidate::bare(&separated[one.range()], one.start()))
            .collect()
    } else {
        Vec::new()
    };
    let urls = collect(line, true, &url_candidates, &prompted, false);
    let is_path = |link: &Link| {
        if hits(&not_paths, link.start, link.end) {
            return false;
        }
        let tail = remotes.iter().find(|tail| tail.end > link.start);
        tail.is_none_or(|tail| link.start < tail.start || link.end > tail.end)
    };
    let quoted = quoted_candidates(line);
    let folders = folder
        .filter(|folder| SPACE.test(folder))
        .map(|folder| folder_candidates(line, &separated, folder))
        .unwrap_or_default();
    let scan = line.encode_utf16().count() <= 4096;
    let first_location = scan.then(|| LOCATION.exec(line)).flatten();
    let diagnostic = scan
        .then(|| diagnostic_path(line, continues, first_location.as_ref()))
        .flatten();
    let spaced = diagnostic.as_ref().filter(|diagnostic| {
        diagnostic.name.contains(' ')
            && !folders.iter().any(|path| {
                path.index <= diagnostic.index
                    && path.index + path.all.len() >= diagnostic.index + diagnostic.all.len()
            })
    });
    let may_be_prose = |link: &Link| {
        spaced.is_some_and(|spaced| link.start == spaced.index)
            || before_char(line, link.start) == Some('[') && link.text.contains(' ')
            || QUOTED_PROSE.test(&link.text)
    };
    let mut delimiting = quoted;
    if let Some(spaced) = spaced {
        delimiting.push(Candidate::bare(&spaced.all, spaced.index));
    }
    let mut taken = prompted.clone();
    taken.extend(urls.iter().cloned());
    let mut delimited = collect(line, false, &delimiting, &taken, false);
    delimited.retain(|link| !may_be_prose(link) || is_path(link));
    let mut candidates = folders.clone();
    if let Some(diagnostic) = diagnostic.as_ref().filter(|_| spaced.is_none()) {
        candidates.push(Candidate::bare(&diagnostic.all, diagnostic.index));
    }
    for found in FILE_PATH.all(&separated) {
        // The first location needs a diagnostic's context.
        if found.named_group("reference").is_some()
            && first_location
                .as_ref()
                .is_none_or(|first| found.start() <= first.start())
        {
            continue;
        }
        let mut candidate = Candidate::bare(&separated[found.range()], found.start());
        candidate.escaped = found.named_group("escaped").is_some();
        candidates.push(candidate);
    }
    let bare = collect(line, false, &candidates, &taken, continues);
    let mut unquoted = Vec::new();
    for link in bare {
        // The first offered of those it overlaps.
        let over = delimited.iter().position(|one| overlaps(one, &link));
        match over {
            None => unquoted.push(link),
            Some(at) => {
                if may_be_prose(&delimited[at]) && is_path(&link) {
                    delimited[at].inner.push(link);
                }
            }
        }
    }
    if let Some(spaced) = spaced
        && let Some(link) = delimited.iter_mut().find(|one| one.start == spaced.index)
    {
        add_spaced(link, &spaced.name);
    }
    let mut all: Vec<Link> = prompted;
    all.extend(urls);
    all.extend(delimited);
    all.extend(unquoted);
    all.retain(|link| link.url && !files.iter().any(|file| overlaps(file, link)) || is_path(link));
    all.extend(files);
    all.sort_by_key(|link| link.start);
    all
}

#[cfg(test)]
mod tests;
