//! Inline code of an answer that names a file, and the link it then is
//! (`inlineCodeFilePathCandidate` and `resolveMarkdownFileLink` in `markdownLinks.ts`).

use std::sync::LazyLock;

use regress::{Flags, Regex};

/// The web app's pattern, as it writes it.
struct Pattern(LazyLock<Option<Regex>, Box<dyn FnOnce() -> Option<Regex> + Send>>);

impl Pattern {
    fn new(source: impl Into<String>) -> Self {
        Self::flagged(source, "u")
    }

    fn flagged(source: impl Into<String>, flags: &'static str) -> Self {
        let source = source.into();
        Self(LazyLock::new(Box::new(move || {
            Regex::with_flags(&source, Flags::from(flags)).ok()
        })))
    }

    fn test(&self, text: &str) -> bool {
        self.0.as_ref().is_some_and(|re| re.find(text).is_some())
    }

    fn find(&self, text: &str) -> Option<regress::Match> {
        self.0.as_ref()?.find(text)
    }
}

macro_rules! patterns {
    ($($name:ident = $make:expr;)*) => {
        $(static $name: LazyLock<Pattern> = LazyLock::new(|| $make);)*
    };
}

/// A SvelteKit matcher (`[id=integer]`) or a TanStack Router param (`{-$locale}`).
const PARAM: &str =
    r"(?:\[[\p{L}\p{M}\p{N}._-]+=[\p{L}\p{N}_]+\]|(?<!\$)\{-?\$[\p{L}\p{M}\p{N}_]*\})";
const DOTFILE: &str = r"\.[\p{L}\p{N}][\p{L}\p{M}\p{N}_-]*";

fn path_name() -> String {
    let word = format!(r"(?:[\p{{L}}\p{{M}}\p{{N}}._$+@()[\]&',!#%?-]|{PARAM})+");
    format!("{word}(?: +{word})*")
}

patterns! {
    RELATIVE_PREFIX = Pattern::new(r"^(~\/|\.{1,2}\/)");
    ESCAPED_CURRENCY = Pattern::new(r"^~?\\\$\d");
    ROOT_ONLY = Pattern::new(r"^(?:~\/|\.{1,2}\/|\/|[A-Za-z]:[\\/]|\\\\)$");
    RELATIVE_FILE_PATH = {
        let name = path_name();
        Pattern::new(format!(r"^(?:{name}\/)+(?:{name}(?::\d+(?::\d+|-\d+)?)?)?$"))
    };
    RELATIVE_FILE_NAME = {
        let word = format!(r"(?:[\p{{L}}\p{{M}}\p{{N}}._$+()[\]&',!#%?-]|{PARAM})+");
        Pattern::new(format!(
            r"^{word}(?: +{word})*\.[\p{{L}}\p{{M}}\p{{N}}_-]+(?::\d+(?::\d+|-\d+)?)?$"
        ))
    };
    DOTFILE_NAME = Pattern::new(format!("^{DOTFILE}$"));
    EXTERNAL_SCHEME = Pattern::new(r"^([A-Za-z][A-Za-z0-9+.-]*):(.*)$");
    POSITION_SUFFIX = Pattern::new(r":(\d+)(?::(\d+)|-(\d+))?$");
    POSITION_HASH = Pattern::flagged(r"^#L(\d+)(?:C(\d+))?(?:-L?(\d+)(?:C\d+)?)?$", "i");
    CODE_POSITION = Pattern::flagged(
        r"(?::\d+(?::\d+|-\d+)?|#L\d+(?:C\d+)?(?:-L?\d+(?:C\d+)?)?)$",
        "i"
    );
    POSITION_ONLY = Pattern::new(r"^\d+(?::\d+|-\d+)?$");
    SPACE = Pattern::new(r"\s");
    SPACED_ROOT = Pattern::new(r"^(?:\/|~\/|[A-Za-z]:[\\/]|\\\\)");
    SPACED_BODY = Pattern::new(
        r"^(?:[\p{L}\p{M}\p{N}._$+@()[\]-]+(?: +(?!-+\p{L})[\p{L}\p{M}\p{N}._$+@()[\]-]+)*(?:[\\/]|$))+$"
    );
    ELIDED = Pattern::new(r"(?:^|[\\/])(?:\.{3,}|…)(?:[\\/]|$)");
    EXTENSION = Pattern::new(r"\.[A-Za-z0-9_-]+$");
    ANY_EXTENSION = Pattern::new(r"\.[^./\\]+$");
    VERSION_SUFFIX = Pattern::new(r"\d\.\d[^.]*$");
    NUMERIC_DOTTED = Pattern::new(r"^\d+(?:\.\d+)+$");
    SHELL_VARIABLE = Pattern::new(r"^\$[A-Z_][A-Z0-9_]*\/");
    INVISIBLE_PREFIX = Pattern::new(
        r"^[\u200B-\u200D\u2060\uFEFF]+(?=\/(?![\\/])|[A-Za-z]:[\\/])"
    );
    LINK_BASE_ROOT = Pattern::flagged(
        r"^(?:[\\/]{2}(?:[?.][\\/](?:UNC[\\/])?)?[^\\/]+[\\/][^\\/]+(?:[\\/]+|$)|[A-Za-z]:[\\/]+|\/)",
        "i"
    );
}

const POSIX_ROOTS: [&str; 24] = [
    "/Users/",
    "/home/",
    "/tmp/",
    "/var/",
    "/etc/",
    "/opt/",
    "/mnt/",
    "/Volumes/",
    "/private/",
    "/root/",
    "/usr/",
    "/bin/",
    "/sbin/",
    "/lib/",
    "/lib64/",
    "/srv/",
    "/dev/",
    "/proc/",
    "/sys/",
    "/run/",
    "/boot/",
    "/media/",
    "/workspace/",
    "/workspaces/",
];

const NAMES_WITHOUT_EXTENSION: &str = "Makefile makefile GNUmakefile Dockerfile Containerfile \
    Justfile justfile Rakefile Gemfile Procfile Brewfile Caddyfile Vagrantfile Jenkinsfile \
    Podfile Fastfile Appfile Pipfile Tiltfile Earthfile Snakefile Dangerfile Guardfile Capfile \
    Cartfile Berksfile BUILD WORKSPACE LICENSE LICENCE COPYING NOTICE AUTHORS CONTRIBUTORS \
    CHANGELOG README CODEOWNERS";

const HOST_ENDINGS: &str = "com net org io dev app ai co edu gov mil info biz xyz me tv gg chat \
    cloud site online tech store link";

const COUNTRY_ENDINGS: &str = "uk de fr nl se no fi dk pl ch at be es it pt eu us ca au nz jp \
    kr cn br ru mx ie cz tr sg hk cc";

fn listed(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|one| one == word)
}

fn named_without_extension(name: &str) -> bool {
    listed(NAMES_WITHOUT_EXTENSION, name)
}

fn has_extension_or_is_dotfile(name: &str) -> bool {
    EXTENSION.test(name) || DOTFILE_NAME.test(name)
}

fn is_windows_drive(path: &str) -> bool {
    let mut chars = path.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.next() == Some(':')
        && matches!(chars.next(), None | Some('/' | '\\'))
}

pub(crate) fn is_windows_absolute(path: &str) -> bool {
    path.starts_with("\\\\") || is_windows_drive(path)
}

pub(crate) fn is_network(path: &str) -> bool {
    let mut chars = path.chars();
    matches!(chars.next(), Some('/' | '\\')) && matches!(chars.next(), Some('/' | '\\'))
}

pub(crate) fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || is_windows_absolute(path)
}

/// Absolute, or from the home folder.
fn is_host_path(path: &str) -> bool {
    is_absolute(path) || path.starts_with("~/") || path.starts_with("~\\")
}

pub(crate) fn separator(c: char) -> bool {
    c == '/' || c == '\\'
}

/// JavaScript's `trim`.
fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

fn spaced_absolute_path(text: &str) -> bool {
    let Some(root) = SPACED_ROOT.find(text) else {
        return false;
    };
    let root = &text[root.range()];
    let rest = &text[root.len()..];
    let body = CODE_POSITION
        .find(rest)
        .map_or(rest, |at| &rest[..at.start()]);
    if !SPACED_BODY.test(body) {
        return false;
    }
    // Without a space the web app's `slice(0, -1)` leaves all but the last letter.
    let space = body
        .find(' ')
        .unwrap_or_else(|| body.char_indices().next_back().map_or(0, |(at, _)| at));
    let mut before: Vec<&str> = body[..space].split(separator).collect();
    before.pop();
    if before.iter().any(|one| *one == "bin" || *one == "sbin") {
        return false;
    }
    let space_in_folder = body[space..].contains(separator);
    if root == "\\\\" && before.len() < if space_in_folder { 1 } else { 2 } {
        return false;
    }
    let under_a_user = ["Users/", "Users\\", "home/", "home\\"]
        .iter()
        .any(|start| body.starts_with(start));
    if !space_in_folder && root == "/" && !under_a_user {
        return false;
    }
    if body.ends_with(separator) {
        return true;
    }
    let name = body.rsplit(separator).next().unwrap_or_default();
    has_extension_or_is_dotfile(name) || named_without_extension(name)
}

fn looks_like_a_host(segment: &str, has_position: bool) -> bool {
    if segment.starts_with('.') {
        return false;
    }
    let lower = segment.to_lowercase();
    if lower == "localhost" || NUMERIC_DOTTED.test(segment) {
        return true;
    }
    let Some((_, last)) = lower.rsplit_once('.') else {
        return false;
    };
    listed(HOST_ENDINGS, last) || (!has_position && listed(COUNTRY_ENDINGS, last))
}

/// The path inline code names, if it reads as one.
fn candidate(code: &str) -> Option<String> {
    let trimmed = trim(code);
    if trimmed.is_empty() || trimmed.contains(['`', '<', '>']) {
        return None;
    }
    if SPACE.test(trimmed) && !spaced_absolute_path(trimmed) {
        return None;
    }
    if ESCAPED_CURRENCY.test(trimmed) {
        return None;
    }
    let candidate = if is_windows_absolute(trimmed) {
        trimmed.to_owned()
    } else {
        trimmed.replace('\\', "/")
    };
    let position = CODE_POSITION.find(&candidate);
    let has_position = position.is_some();
    let without = position.map_or(&*candidate, |at| &candidate[..at.start()]);
    if without.contains(['#', '?'])
        || SHELL_VARIABLE.test(&candidate)
        || (!has_position && !candidate.contains(separator))
        || ELIDED.test(without)
        || ROOT_ONLY.test(without)
    {
        return None;
    }
    let explicit = RELATIVE_PREFIX.test(&candidate) || is_absolute(&candidate);
    if !explicit {
        if without.ends_with('/') {
            return None;
        }
        let whole = split_hash(without).0;
        let decoded = decode(whole).unwrap_or_else(|| whole.to_owned());
        if decoded.contains(['&', '\'', ',', '!', '#', '%', '?']) {
            return None;
        }
        let first = without.split('/').next().unwrap_or(without);
        if looks_like_a_host(first, has_position) {
            return None;
        }
        let path = without.trim_end_matches(separator);
        let name = path.rsplit(separator).next().unwrap_or_default();
        if VERSION_SUFFIX.test(name) {
            return None;
        }
        if !has_extension_or_is_dotfile(name) {
            if !has_position {
                return named_without_extension(name).then_some(candidate);
            }
            if without.contains('/') && !ANY_EXTENSION.test(name) && !named_without_extension(name)
            {
                return None;
            }
        }
    }
    Some(candidate)
}

/// A link's path before its `?` and `#`, and its `#`.
fn split_hash(value: &str) -> (&str, &str) {
    let (rest, hash) = value.split_at(value.find('#').unwrap_or(value.len()));
    (rest.split('?').next().unwrap_or(rest), hash)
}

/// `decodeURIComponent`, or nothing where that throws.
pub(crate) fn decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            out.push(byte);
            continue;
        }
        let high = char::from(bytes.next()?).to_digit(16)?;
        let low = char::from(bytes.next()?).to_digit(16)?;
        out.push(u8::try_from(high * 16 + low).ok()?);
    }
    String::from_utf8(out).ok()
}

fn decode_or_keep(text: &str) -> String {
    decode(text).unwrap_or_else(|| text.to_owned())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Position {
    path: String,
    line: Option<u64>,
    column: Option<u64>,
}

impl Position {
    fn written(&self) -> String {
        match (self.line, self.column) {
            (None, _) => self.path.clone(),
            (Some(line), None) => format!("{}:{line}", self.path),
            (Some(line), Some(column)) => format!("{}:{line}:{column}", self.path),
        }
    }
}

fn split_position(path: &str, hash: &str) -> Position {
    let number = |text: &str, group: Option<regress::Range>| -> Option<u64> {
        text[group?].parse().ok().filter(|number| *number > 0)
    };
    if let Some(found) = POSITION_SUFFIX.find(path) {
        return Position {
            path: path[..found.start()].to_owned(),
            line: number(path, found.group(1)),
            column: number(path, found.group(2)),
        };
    }
    let found = POSITION_HASH.find(hash);
    Position {
        path: path.to_owned(),
        line: found
            .as_ref()
            .and_then(|found| number(hash, found.group(1))),
        column: found
            .as_ref()
            .and_then(|found| number(hash, found.group(2))),
    }
}

fn looks_like_a_posix_file(path: &str, has_line: bool) -> bool {
    if !path.starts_with('/') {
        return false;
    }
    if POSIX_ROOTS.iter().any(|root| path.starts_with(root)) || POSITION_SUFFIX.test(path) {
        return true;
    }
    let name = path.rsplit('/').next().unwrap_or_default();
    if has_line && !name.is_empty() {
        return true;
    }
    named_without_extension(name) || has_extension_or_is_dotfile(name.trim_end())
}

fn parse_path(path: &str, hash: &str, file_url: bool) -> Option<Position> {
    let position = split_position(path, hash);
    if ELIDED.test(&position.path) {
        return None;
    }
    let bare = &*position.path;
    let looks = file_url
        || if is_windows_absolute(bare) || RELATIVE_PREFIX.test(bare) {
            true
        } else if bare.starts_with('/') {
            looks_like_a_posix_file(path, position.line.is_some())
        } else {
            named_without_extension(bare)
                || DOTFILE_NAME.test(bare)
                || RELATIVE_FILE_PATH.test(path)
                || RELATIVE_FILE_NAME.test(bare)
        };
    looks.then_some(position)
}

fn without_drive_slash(path: String) -> String {
    match path.strip_prefix('/') {
        Some(rest) if is_windows_drive(rest) && rest.len() > 2 => rest.to_owned(),
        _ => path,
    }
}

/// The path and `#` of a `file:` address.
fn file_url(href: &str) -> Option<(String, String)> {
    let url = url::Url::parse(href).ok()?;
    if url.scheme() != "file" {
        return None;
    }
    let path = match url.host_str() {
        Some(host) if !host.is_empty() && host != "localhost" => {
            format!("\\\\{host}{}", url.path().replace('/', "\\"))
        }
        _ => url.path().to_owned(),
    };
    if path.is_empty() {
        return None;
    }
    // A literal `%` stays one, so that the escapes beside it still decode.
    let mut quoted = String::with_capacity(path.len());
    for (at, c) in path.char_indices() {
        quoted.push(c);
        let escape = path.as_bytes().get(at + 1..at + 3);
        if c == '%' && !escape.is_some_and(|two| two.iter().all(u8::is_ascii_hexdigit)) {
            quoted.push_str("25");
        }
    }
    let path = if decode(&quoted).is_some() {
        quoted
    } else {
        path
    };
    let hash = url.fragment().filter(|hash| !hash.is_empty());
    Some((
        without_drive_slash(path),
        hash.map(|hash| format!("#{hash}")).unwrap_or_default(),
    ))
}

/// A `sandbox:` address, which names a file of the thread's machine.
pub(crate) fn is_sandbox(href: &str) -> bool {
    sandbox(href).is_some()
}

fn sandbox(href: &str) -> Option<Position> {
    let (prefix, rest) = href.split_at_checked(8)?;
    if !prefix.eq_ignore_ascii_case("sandbox:") {
        return None;
    }
    let (path, hash) = split_hash(rest);
    let path = decode_or_keep(path);
    let rooted = path.starts_with('/') || (is_windows_drive(&path) && path.len() > 2);
    if !rooted || path.len() < 2 || is_network(&path) || path.contains(['\0', '\t', '\r', '\n']) {
        return None;
    }
    let position = split_position(&without_drive_slash(path), &decode_or_keep(hash));
    (!ELIDED.test(&position.path)).then_some(position)
}

fn has_external_scheme(path: &str) -> bool {
    if is_windows_absolute(path) {
        return false;
    }
    let Some(found) = EXTERNAL_SCHEME.find(path) else {
        return false;
    };
    let rest = found.group(2).map_or("", |at| &path[at]);
    rest.starts_with("//") || !POSITION_ONLY.test(rest)
}

/// The file a link's destination names (`parseMarkdownFileLink`).
pub(crate) fn parse(href: &str) -> Option<Position> {
    let ascii = [' ', '\t', '\r', '\n'];
    let mut href = href.trim_matches(ascii);
    if let Some(inner) = href.strip_prefix('<').and_then(|h| h.strip_suffix('>')) {
        href = inner;
    }
    if href.is_empty() || href.starts_with('#') || href.starts_with("//") {
        return None;
    }
    if let Some(position) = sandbox(href) {
        return Some(position);
    }
    let url = href
        .get(..5)
        .filter(|start| start.eq_ignore_ascii_case("file:"))
        .and_then(|_| file_url(href));
    let is_url = url.is_some();
    let (path, hash) = url.unwrap_or_else(|| {
        let (path, hash) = split_hash(href);
        (path.to_owned(), hash.to_owned())
    });
    let mut path = decode_or_keep(path.trim_matches(ascii));
    if let Some(found) = INVISIBLE_PREFIX.find(&path) {
        path.replace_range(found.range(), "");
    }
    let path = without_drive_slash(path);
    let hash = decode_or_keep(hash.trim_matches(ascii));
    if path.is_empty() || has_external_scheme(&path) {
        return None;
    }
    let position = parse_path(&path, &hash, is_url);
    if position.is_some() || path.starts_with(separator) || is_windows_absolute(&path) {
        return position;
    }
    if ESCAPED_CURRENCY.test(&path) || !path.contains('\\') {
        return None;
    }
    parse_path(&path.replace('\\', "/"), &hash, false)
}

fn join(base: &str, next: &str, windows: bool) -> String {
    if windows {
        let base = base.trim_end_matches(separator);
        format!("{base}\\{}", next.replace('/', "\\"))
    } else {
        format!(
            "{}/{}",
            base.trim_end_matches('/'),
            next.trim_start_matches('/')
        )
    }
}

fn without_dot_slashes(mut path: &str) -> &str {
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    path
}

/// The home folder a thread's folder sits in.
fn home_of(cwd: &str) -> Option<&str> {
    if cwd == "/root" || cwd.starts_with("/root/") {
        return Some("/root");
    }
    for parent in ["/Users/", "/home/"] {
        if let Some(rest) = cwd.strip_prefix(parent) {
            let user = rest.split('/').next().filter(|user| !user.is_empty())?;
            return cwd.get(..parent.len() + user.len());
        }
    }
    let drive = cwd.get(..3).filter(|drive| is_windows_drive(drive))?;
    let rest = cwd.get(3..)?;
    let (users, rest) = rest.split_at_checked(5)?;
    if !users.eq_ignore_ascii_case("users") || !rest.starts_with(separator) {
        return None;
    }
    let user = rest[1..]
        .split(separator)
        .next()
        .filter(|u| !u.is_empty())?;
    cwd.get(..drive.len() + users.len() + 1 + user.len())
}

/// A relative path of a link from `base`, its `.` and `..` taken out.
fn from_folder(path: &str, base: &str) -> String {
    let windows = is_windows_absolute(base);
    let joined = join(base, without_dot_slashes(path), windows);
    let Some(root) = LINK_BASE_ROOT.find(base) else {
        return joined;
    };
    let root = &base[root.range()];
    let split = move |c: char| c == '/' || (windows && c == '\\');
    if !path.split(split).any(|part| part == "." || part == "..") {
        return joined;
    }
    let mut parts: Vec<&str> = base[root.len()..]
        .split(split)
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    for part in path.split(split) {
        match part {
            "" | "." => {}
            // Above the root there is nothing to take away.
            ".." if matches!(parts.last(), None | Some(&"..")) => return joined,
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let between = if windows { "\\" } else { "/" };
    let trailing = !parts.is_empty() && (path.ends_with(split) || path.is_empty());
    let resolved = format!(
        "{}{between}{}{}",
        root.trim_end_matches(separator),
        parts.join(between),
        if trailing { between } else { "" }
    );
    if is_network(&resolved) == is_network(base) {
        resolved
    } else {
        joined
    }
}

/// Whether `path` is in the folder `cwd`, for the one share a link may reach.
fn in_folder(path: &str, cwd: &str) -> bool {
    let windows = is_windows_absolute(cwd) || (is_network(cwd) && path.starts_with("\\\\"));
    let same = |text: &str| {
        if windows {
            text.replace('\\', "/").to_lowercase()
        } else {
            text.to_owned()
        }
    };
    let (path, root) = (same(path), same(cwd));
    let root = root.trim_end_matches('/');
    let Some(rest) = path.strip_prefix(root) else {
        return false;
    };
    rest.is_empty()
        || rest
            .strip_prefix('/')
            .is_some_and(|rest| !crate::file_link::leaves(rest))
}

/// The path, with its line, that a link to `target` opens (`resolveMarkdownFileLink`).
fn resolve(target: &Position, cwd: &str, home: Option<&str>) -> Option<String> {
    let written = target.written();
    let relative = RELATIVE_PREFIX.test(&written) || !is_absolute(&written);
    if !relative {
        let barred = is_network(&target.path) && !in_folder(&target.path, cwd);
        return (!barred).then_some(written);
    }
    if cwd.is_empty() {
        return None;
    }
    if !is_host_path(&target.path) {
        let path = from_folder(&target.path, cwd);
        return Some(
            Position {
                path,
                ..target.clone()
            }
            .written(),
        );
    }
    let mut position = split_position(&written, "");
    let path = &position.path;
    if path.starts_with("~/") || (is_windows_absolute(cwd) && path.starts_with("~\\")) {
        if let Some(home) = home.filter(|h| !h.is_empty()).or_else(|| home_of(cwd)) {
            position.path = join(home, &path[2..], is_windows_absolute(home));
        }
    } else if !is_absolute(path) {
        position.path = join(cwd, without_dot_slashes(path), is_windows_absolute(cwd));
    }
    Some(position.written())
}

/// Where the inline code `code` of an answer leads, if it names a file: a destination that
/// [`crate::file_link::target`] opens. One in the thread's folder stays as it is written, so that
/// it is looked for where it is not there ([`crate::file_by_name`]). `cwd` is the thread's folder,
/// `home` the server's home folder, `drive_paths` false where the server says it cannot open
/// `C:\x`.
#[must_use]
pub fn link(code: &str, cwd: &str, home: Option<&str>, drive_paths: bool) -> Option<String> {
    let position = parse(&candidate(code)?)?;
    let target = resolve(&position, cwd, home)?;
    let path = split_position(&target, "").path;
    // The file pane opens no folder.
    let folder = path.ends_with(separator) || path == cwd.trim_end_matches('/');
    if folder || (!drive_paths && is_windows_drive(&path)) {
        return None;
    }
    let href = |file: &str| {
        let file = file.replace('%', "%25").replace('#', "%23");
        format!("{}{}", file.replace('?', "%3F"), &target[path.len()..])
    };
    // One that climbs is of a certain place, and is never looked for.
    let climbs = position.path.split(separator).any(|part| part == "..");
    let written = !climbs && !is_host_path(&position.path);
    let written = written.then(|| href(&position.path));
    let same = |written: &String| {
        crate::file_link::target(written, cwd)
            .is_some_and(|file| join(cwd, &file.path, is_windows_absolute(cwd)) == path)
    };
    Some(written.filter(same).unwrap_or_else(|| href(&path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn inline_code_is_a_file_where_the_web_app_says_so() {
        let answers: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/code_path.json"))
                .expect("recorded answers");
        let cwd = answers["cwd"].as_str().expect("a folder");
        let home = answers["home"].as_str();
        let cases = answers["cases"].as_array().expect("cases");
        for case in cases {
            let code = case["code"].as_str().expect("code");
            let in_cwd = case["cwd"].as_str().unwrap_or(cwd);
            let home = if case["noHome"] == true { None } else { home };
            assert_eq!(
                candidate(code).as_deref(),
                case["candidate"].as_str(),
                "candidate of {code:?}"
            );
            let target = candidate(code)
                .and_then(|path| parse(&path))
                .and_then(|position| resolve(&position, in_cwd, home));
            assert_eq!(
                target.as_deref(),
                case["target"].as_str(),
                "target of {code:?}"
            );
            let opened = link(code, in_cwd, home, true)
                .and_then(|href| crate::file_link::target(&href, in_cwd));
            // Folders, which the web app links and the file pane here cannot open.
            let expected = case["panel"]
                .as_str()
                .filter(|path| !path.ends_with(separator) && *path != ".");
            assert_eq!(
                opened.as_ref().map(|target| &*target.path),
                expected,
                "file of {code:?}"
            );
            if expected.is_some() {
                assert_eq!(
                    opened.and_then(|target| target.line).map(u64::from),
                    case["line"].as_u64(),
                    "line of {code:?}"
                );
            }
        }
        assert!(cases.len() > 100, "{}", cases.len());
    }

    #[test]
    fn a_path_from_the_folder_stays_as_it_is_written() {
        let link = |code: &str| link(code, "/work/app", None, true);
        for (code, leads) in [
            ("signal.rs:7", "signal.rs:7"),
            ("src/signal.rs#L7", "src/signal.rs:7"),
            ("./run.sh", "./run.sh"),
            ("docs/My%20File.md", "docs/My File.md"),
            // One that climbs, and one a link of this form would not be read as a file.
            ("a/../c.ts", "/work/app/c.ts"),
            ("../../../a.ts", "/work/app/../../../a.ts"),
            ("Makefile:12", "/work/app/Makefile:12"),
            ("/work/app/src/a.ts", "/work/app/src/a.ts"),
        ] {
            assert_eq!(link(code).as_deref(), Some(leads), "{code}");
        }
        let there = super::link("signal.rs:7", r"C:\work\app", None, true);
        assert_eq!(there.as_deref(), Some("signal.rs:7"));
    }

    #[test]
    fn a_server_without_drive_paths_links_none() {
        assert!(link(r"C:\work\a.ts", "/work/app", None, true).is_some());
        assert_eq!(link(r"C:\work\a.ts", "/work/app", None, false), None);
    }
}
