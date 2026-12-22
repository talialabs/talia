//! Links and inline code that the chat shows as file chips, and the chip's
//! label (`shared/markdownLinks.ts`, `shared/fileLinks.ts`, `shared/path.ts`).

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regress::{Flags, Regex};

use crate::js;

pub(crate) fn regex(pattern: &str, flags: &str) -> Regex {
    Regex::with_flags(pattern, Flags::from(flags)).expect("a constant pattern compiles")
}

macro_rules! pattern {
    ($name:ident, $pattern:expr, $flags:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| regex($pattern, $flags));
    };
}

fn matches(pattern: &Regex, text: &str) -> bool {
    pattern.find(text).is_some()
}

pattern!(RELATIVE_PREFIX, r"^(~\/|\.{1,2}\/)", "");
pattern!(ESCAPED_CURRENCY, r"^~?\\\$\d", "");
pattern!(ROOT_ONLY, r"^(?:~\/|\.{1,2}\/|\/|[A-Za-z]:[\\/]|\\\\)$", "");
pattern!(EXTERNAL_SCHEME, r"^([A-Za-z][A-Za-z0-9+.\-]*):(.*)$", "");
pattern!(POSITION_SUFFIX, r":\d+(?::\d+|-\d+)?$", "");
pattern!(SUFFIX_CAPTURE, r":(\d+)(?::(\d+)|-(\d+))?$", "");
pattern!(
    HASH_CAPTURE,
    r"^#L(\d+)(?:C(\d+))?(?:-L?(\d+)(?:C\d+)?)?$",
    "i"
);
pattern!(
    CODE_POSITION,
    r"(?::\d+(?::\d+|-\d+)?|#L\d+(?:C\d+)?(?:-L?\d+(?:C\d+)?)?)$",
    "i"
);
pattern!(POSITION_ONLY, r"^\d+(?::\d+|-\d+)?$", "");
pattern!(ELIDED, r"(?:^|[\\/])(?:\.{3,}|…)(?:[\\/]|$)", "");
pattern!(EXTENSION, r"\.[A-Za-z0-9_\-]+$", "");
pattern!(ANY_EXTENSION, r"\.[^.\/\\]+$", "");
pattern!(VERSION_SUFFIX, r"\d\.\d[^.]*$", "");
pattern!(NUMERIC_DOTTED, r"^\d+(?:\.\d+)+$", "");
pattern!(DOTFILE, r"^\.[\p{L}\p{N}][\p{L}\p{M}\p{N}_\-]*$", "u");
pattern!(SPACED_ROOT, r"^(?:\/|~\/|[A-Za-z]:[\\/]|\\\\)", "");
pattern!(
    SPACED_BODY,
    r"^(?:[\p{L}\p{M}\p{N}._$+@()\[\]\-]+(?: +(?!-+\p{L})[\p{L}\p{M}\p{N}._$+@()\[\]\-]+)*(?:[\\/]|$))+$",
    "u"
);
pattern!(SHELL_VARIABLE, r"^\$[A-Z_][A-Z0-9_]*\/", "");
pattern!(DRIVE, r"^[A-Za-z]:[\\/]", "");
pattern!(SLASHED_DRIVE, r"^\/[A-Za-z]:[\\/]", "");

const PARAM: &str =
    r"(?:\[[\p{L}\p{M}\p{N}._\-]+=[\p{L}\p{N}_]+\]|(?<!\$)\{-?\$[\p{L}\p{M}\p{N}_]*\})";

static RELATIVE_FILE_PATH: LazyLock<Regex> = LazyLock::new(|| {
    let name = format!(
        r"(?:[\p{{L}}\p{{M}}\p{{N}}._$+@()\[\]&',!#%?\-]|{PARAM})+(?: +(?:[\p{{L}}\p{{M}}\p{{N}}._$+@()\[\]&',!#%?\-]|{PARAM})+)*"
    );
    regex(
        &format!(r"^(?:{name}\/)+(?:{name}(?::\d+(?::\d+|-\d+)?)?)?$"),
        "u",
    )
});

static RELATIVE_FILE_NAME: LazyLock<Regex> = LazyLock::new(|| {
    let word = format!(r"(?:[\p{{L}}\p{{M}}\p{{N}}._$+()\[\]&',!#%?\-]|{PARAM})+");
    regex(
        &format!(r"^{word}(?: +{word})*\.[\p{{L}}\p{{M}}\p{{N}}_\-]+(?::\d+(?::\d+|-\d+)?)?$"),
        "u",
    )
});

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

const EXTENSIONLESS: [&str; 37] = [
    "Makefile",
    "makefile",
    "GNUmakefile",
    "Dockerfile",
    "Containerfile",
    "Justfile",
    "justfile",
    "Rakefile",
    "Gemfile",
    "Procfile",
    "Brewfile",
    "Caddyfile",
    "Vagrantfile",
    "Jenkinsfile",
    "Podfile",
    "Fastfile",
    "Appfile",
    "Pipfile",
    "Tiltfile",
    "Earthfile",
    "Snakefile",
    "Dangerfile",
    "Guardfile",
    "Capfile",
    "Cartfile",
    "Berksfile",
    "BUILD",
    "WORKSPACE",
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "AUTHORS",
    "CONTRIBUTORS",
    "CHANGELOG",
    "README",
    "CODEOWNERS",
];

const GENERIC_TLDS: [&str; 24] = [
    "com", "net", "org", "io", "dev", "app", "ai", "co", "edu", "gov", "mil", "info", "biz", "xyz",
    "me", "tv", "gg", "chat", "cloud", "site", "online", "tech", "store", "link",
];

// C++ sources end in `.cc`, so `allocator.cc:217` names a file, not a host.
const COUNTRY_TLDS: [&str; 32] = [
    "uk", "de", "fr", "nl", "se", "no", "fi", "dk", "pl", "ch", "at", "be", "es", "it", "pt", "eu",
    "us", "ca", "au", "nz", "jp", "kr", "cn", "br", "ru", "mx", "ie", "cz", "tr", "sg", "hk", "cc",
];

fn is_separator(character: char) -> bool {
    character == '/' || character == '\\'
}

fn is_unc(path: &str) -> bool {
    path.starts_with(r"\\")
}

fn is_windows_absolute(path: &str) -> bool {
    is_unc(path) || matches(&DRIVE, path)
}

fn is_network(path: &str) -> bool {
    path.starts_with(r"\\") || path.starts_with("//")
}

fn is_posix_absolute(path: &str) -> bool {
    path.starts_with('/') && !is_network(path) && !matches(&SLASHED_DRIVE, path)
}

/// The last segment of a path (`fileBasename`).
pub(crate) fn basename(path: &str) -> &str {
    let posix = is_posix_absolute(path);
    let trimmed = path.trim_end_matches(|c| c == '/' || (!posix && c == '\\'));
    if trimmed.is_empty() {
        return path;
    }
    let at = match posix {
        true => trimmed.rfind('/'),
        false => trimmed.rfind(is_separator),
    };
    at.map_or(trimmed, |at| &trimmed[at + 1..])
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Position {
    pub(crate) path: String,
    pub(crate) line: Option<u64>,
    pub(crate) column: Option<u64>,
    pub(crate) end_line: Option<u64>,
}

/// `splitFilePathPosition`: `:line` on the path, else `#L` in the hash.
fn split_position(path: &str, hash: &str) -> Position {
    let found = |pattern: &Regex, text: &str| {
        let found = pattern.find(text)?;
        let group = |at: usize| {
            found
                .group(at)
                .map(|range| text[range].parse().unwrap_or(u64::MAX))
        };
        Some((found.range().start, group(1)?, group(2), group(3)))
    };
    let (path, position) = match found(&SUFFIX_CAPTURE, path) {
        Some((start, line, column, end)) => (&path[..start], Some((line, column, end))),
        None => (
            path,
            found(&HASH_CAPTURE, hash).map(|(_, line, column, end)| (line, column, end)),
        ),
    };
    let mut result = Position {
        path: path.to_owned(),
        ..Position::default()
    };
    if let Some((line, column, end_line)) = position {
        result.line = Some(line);
        result.column = column;
        result.end_line = end_line;
    }
    result
}

fn has_extension_or_is_dotfile(name: &str) -> bool {
    matches(&EXTENSION, name) || matches(&DOTFILE, name)
}

fn is_spaced_absolute(text: &str) -> bool {
    let Some(root) = SPACED_ROOT.find(text) else {
        return false;
    };
    let root = &text[root.range()];
    let rest = &text[root.len()..];
    let body = match CODE_POSITION.find(rest) {
        Some(found) => &rest[..found.range().start],
        None => rest,
    };
    if !matches(&SPACED_BODY, body) {
        return false;
    }
    let first_space = body
        .find(' ')
        .unwrap_or_else(|| body.len().saturating_sub(1));
    let mut folders: Vec<&str> = body[..first_space].split(is_separator).collect();
    folders.pop();
    if folders.iter().any(|&f| f == "bin" || f == "sbin") {
        return false;
    }
    let space_in_folder = body[first_space..].contains(is_separator);
    if root == r"\\" && folders.len() < if space_in_folder { 1 } else { 2 } {
        return false;
    }
    let home = ["Users/", "Users\\", "home/", "home\\"];
    if !space_in_folder && root == "/" && !home.iter().any(|h| body.starts_with(h)) {
        return false;
    }
    if body.ends_with(is_separator) {
        return true;
    }
    let name = body.rsplit(is_separator).next().unwrap_or_default();
    has_extension_or_is_dotfile(name) || EXTENSIONLESS.contains(&name)
}

fn looks_like_hostname(segment: &str, has_position: bool) -> bool {
    if segment.starts_with('.') {
        return false;
    }
    let lowered = segment.to_lowercase();
    if lowered == "localhost" || matches(&NUMERIC_DOTTED, segment) {
        return true;
    }
    let Some((_, last)) = lowered.rsplit_once('.') else {
        return false;
    };
    GENERIC_TLDS.contains(&last) || (!has_position && COUNTRY_TLDS.contains(&last))
}

/// `decodeURIComponent`, or the text itself where that throws.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let digits = bytes
                .get(at + 1..at + 3)
                .and_then(|pair| std::str::from_utf8(pair).ok())
                .filter(|pair| pair.bytes().all(|b| b.is_ascii_hexdigit()))
                .and_then(|pair| u8::from_str_radix(pair, 16).ok());
            let Some(byte) = digits else {
                return text.to_owned();
            };
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The path of an inline code span that names a file.
pub(crate) fn inline_code_candidate(code: &str) -> Option<String> {
    let trimmed = talia_prims::js::trim(code);
    if trimmed.is_empty() || trimmed.contains(['`', '<', '>']) {
        return None;
    }
    if trimmed.contains(talia_prims::js::is_js_whitespace) && !is_spaced_absolute(trimmed) {
        return None;
    }
    if matches(&ESCAPED_CURRENCY, trimmed) {
        return None;
    }
    let candidate = match is_windows_absolute(trimmed) {
        true => trimmed.to_owned(),
        false => trimmed.replace('\\', "/"),
    };
    let position = CODE_POSITION.find(&candidate);
    let has_position = position.is_some();
    let bare = match &position {
        Some(found) => &candidate[..found.range().start],
        None => &candidate,
    };
    if bare.contains(['#', '?'])
        || matches(&SHELL_VARIABLE, &candidate)
        || (!has_position && !candidate.contains(is_separator))
        || matches(&ELIDED, bare)
        || matches(&ROOT_ONLY, bare)
    {
        return None;
    }
    let explicit = matches(&RELATIVE_PREFIX, &candidate)
        || candidate.starts_with('/')
        || is_windows_absolute(&candidate);
    if explicit {
        return Some(candidate);
    }
    if bare.ends_with('/') {
        return None;
    }
    let decoded = decode(bare.split(['#', '?']).next().unwrap_or_default());
    if decoded.contains(['&', '\'', ',', '!', '#', '%', '?']) {
        return None;
    }
    if looks_like_hostname(bare.split('/').next().unwrap_or(bare), has_position) {
        return None;
    }
    let path = bare.trim_end_matches(is_separator);
    let name = basename(path);
    if matches(&VERSION_SUFFIX, name) {
        return None;
    }
    if !has_extension_or_is_dotfile(name) {
        if !has_position {
            return EXTENSIONLESS.contains(&name).then_some(candidate);
        }
        if bare.contains('/') && !matches(&ANY_EXTENSION, name) && !EXTENSIONLESS.contains(&name) {
            return None;
        }
    }
    Some(candidate)
}

fn looks_like_file(path: &str, authored: &str, has_line: bool) -> bool {
    if is_windows_absolute(path) || matches(&RELATIVE_PREFIX, path) {
        return true;
    }
    if path.starts_with('/') {
        if POSIX_ROOTS.iter().any(|root| authored.starts_with(root))
            || matches(&POSITION_SUFFIX, authored)
        {
            return true;
        }
        let name = authored.rsplit('/').next().unwrap_or_default();
        return (has_line && !name.is_empty())
            || EXTENSIONLESS.contains(&name)
            || has_extension_or_is_dotfile(
                name.trim_end_matches(talia_prims::js::is_js_whitespace),
            );
    }
    EXTENSIONLESS.contains(&path)
        || matches(&DOTFILE, path)
        || matches(&RELATIVE_FILE_PATH, authored)
        || matches(&RELATIVE_FILE_NAME, path)
}

fn has_external_scheme(path: &str) -> bool {
    if is_windows_absolute(path) {
        return false;
    }
    let Some(found) = EXTERNAL_SCHEME.find(path) else {
        return false;
    };
    let rest = found.group(2).map_or("", |range| &path[range]);
    rest.starts_with("//") || !matches(&POSITION_ONLY, rest)
}

fn path_position(path: &str, hash: &str, file_url: bool) -> Option<Position> {
    let position = split_position(path, hash);
    (!matches(&ELIDED, &position.path)
        && (file_url || looks_like_file(&position.path, path, position.line.is_some())))
    .then_some(position)
}

fn strip_drive_slash(path: &str) -> &str {
    match matches(&SLASHED_DRIVE, path) {
        true => &path[1..],
        false => path,
    }
}

/// The path and hash of a `file:` URL.
fn file_url(href: &str) -> Option<(String, String)> {
    let parsed = url::Url::parse(href).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    let path = match parsed
        .host_str()
        .filter(|h| !h.is_empty() && *h != "localhost")
    {
        Some(host) => format!(r"\\{host}{}", parsed.path().replace('/', "\\")),
        None => parsed.path().to_owned(),
    };
    if path.is_empty() {
        return None;
    }
    let hash = parsed
        .fragment()
        .map_or_else(String::new, |f| format!("#{f}"));
    Some((strip_drive_slash(&path).to_owned(), hash))
}

/// `parseMarkdownFileLink`: the file a link destination names.
pub(crate) fn parse_link(href: &str) -> Option<Position> {
    let ascii_space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c');
    let mut normalized = href.trim_matches(ascii_space);
    if let Some(inner) = normalized
        .strip_prefix('<')
        .and_then(|n| n.strip_suffix('>'))
    {
        normalized = inner;
    }
    if normalized.is_empty() || normalized.starts_with('#') || normalized.starts_with("//") {
        return None;
    }
    if normalized.len() >= 8 && normalized.as_bytes()[..8].eq_ignore_ascii_case(b"sandbox:") {
        let rest = &normalized[8..];
        let (path, hash) = split_search(rest);
        let path = decode(path);
        if !(path.starts_with('/') || matches(&DRIVE, &path))
            || path.len() < 2
            || is_network(&path)
            || path.contains(['\0', '\t', '\r', '\n'])
        {
            return None;
        }
        let position = split_position(strip_drive_slash(&path), &decode(hash));
        return (!matches(&ELIDED, &position.path)).then_some(position);
    }
    let from_url = match normalized.to_lowercase().starts_with("file:") {
        true => file_url(normalized),
        false => None,
    };
    let (path, hash) = match &from_url {
        Some((path, hash)) => (path.as_str(), hash.as_str()),
        None => split_search(normalized),
    };
    let decoded = decode(path.trim_matches(ascii_space));
    let decoded =
        decoded.trim_start_matches(['\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{feff}']);
    let path = strip_drive_slash(decoded);
    let hash = decode(hash.trim_matches(ascii_space));
    if path.is_empty() || has_external_scheme(path) {
        return None;
    }
    let position = path_position(path, &hash, from_url.is_some());
    if position.is_some() || path.starts_with(is_separator) || is_windows_absolute(path) {
        return position;
    }
    if matches(&ESCAPED_CURRENCY, path) || !path.contains('\\') {
        return None;
    }
    path_position(&path.replace('\\', "/"), &hash, false)
}

/// The path without its query, and the hash.
fn split_search(value: &str) -> (&str, &str) {
    let (path, hash) = match value.find('#') {
        Some(at) => (&value[..at], &value[at..]),
        None => (value, ""),
    };
    (path.split('?').next().unwrap_or_default(), hash)
}

/// `.` and `..` resolved against the folder of the thread.
fn join(base: &str, relative: &str) -> String {
    let relative = relative.strip_prefix("~/").unwrap_or(relative);
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for part in relative.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let trailing = if relative.ends_with('/') { "/" } else { "" };
    format!("/{}{trailing}", parts.join("/"))
}

/// The file of a link, with its path made absolute (`resolveMarkdownFileLink`).
pub(crate) fn resolve(href: &str, cwd: Option<&str>) -> Option<Position> {
    let mut position = parse_link(href)?;
    let absolute = !matches(&RELATIVE_PREFIX, &position.path)
        && (position.path.starts_with('/') || is_windows_absolute(&position.path));
    if absolute {
        // A share of another host is not opened.
        if is_network(&position.path) && !cwd.is_some_and(|cwd| position.path.starts_with(cwd)) {
            return None;
        }
    } else {
        position.path = join(cwd?, &position.path);
    }
    Some(position)
}

fn normalize_label_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("./")
        .unwrap_or(&path)
        .trim_end_matches('/')
        .to_owned()
}

/// Whether a link's text only repeats where it leads, so the chat shows a chip
/// in its place (`isMarkdownFileLinkLabel`).
pub(crate) fn is_link_label(label: &str, href: &str) -> bool {
    let Some(destination) = parse_link(href) else {
        return false;
    };
    let trimmed = talia_prims::js::trim(label);
    let windows = is_windows_absolute(&destination.path);
    let fold = |path: String| if windows { path.to_lowercase() } else { path };
    let wanted = fold(normalize_label_path(&destination.path));
    let same = |position: &Position| {
        let agrees = |ours: Option<u64>, theirs: Option<u64>| ours.is_none() || ours == theirs;
        if !(agrees(position.line, destination.line)
            && agrees(position.column, destination.column)
            && agrees(position.end_line, destination.end_line))
        {
            return false;
        }
        let path = fold(normalize_label_path(&position.path));
        path.is_empty() || wanted == path || wanted.ends_with(&format!("/{path}"))
    };
    if let Some(at) = trimmed.rfind('#') {
        let (path, hash) = trimmed.split_at(at);
        let anchored = split_position(path, hash);
        if anchored.line.is_some() && anchored.path == path && same(&anchored) {
            return true;
        }
    }
    same(&split_position(trimmed, "")) || (!trimmed.is_empty() && same(&split_position(label, "")))
}

fn path_key(path: &str) -> String {
    match is_posix_absolute(path) {
        true => path.to_owned(),
        false => path.replace('\\', "/"),
    }
}

/// Which folders tell apart files of one name (`buildFileLinkParentSuffixByPath`).
pub(crate) fn parent_suffixes(paths: &[String]) -> HashMap<String, String> {
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    let mut seen = HashSet::new();
    for path in paths {
        let key = path_key(path);
        let Some(name) = key.split('/').rfind(|s| !s.is_empty()) else {
            continue;
        };
        let name = js::nfc(name);
        if seen.insert(key.clone()) {
            groups.entry(name).or_default().push(key);
        }
    }
    let mut suffixes = HashMap::new();
    for paths in groups.into_values().filter(|group| group.len() > 1) {
        let parents: Vec<Vec<String>> = paths
            .iter()
            .map(|path| {
                let composed = js::nfc(path);
                let mut parts: Vec<String> = composed
                    .split('/')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                parts.pop();
                parts
            })
            .collect();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for parts in &parents {
            for depth in 1..=parts.len() {
                *counts
                    .entry(parts[parts.len() - depth..].join("/"))
                    .or_default() += 1;
            }
        }
        for (path, parts) in paths.into_iter().zip(parents) {
            // Two folders at least, where there are two.
            let depth = (1..=parts.len())
                .find(|depth| counts[&parts[parts.len() - depth..].join("/")] == 1)
                .unwrap_or(parts.len())
                .max(2)
                .min(parts.len());
            let suffix = parts[parts.len() - depth..].join("/");
            if !suffix.is_empty() {
                suffixes.insert(path, suffix);
            }
        }
    }
    suffixes
}

/// The chip's text (`fileLinkLabel`).
pub(crate) fn label(file: &Position, suffixes: &HashMap<String, String>) -> String {
    let mut parts = vec![basename(&file.path).to_owned()];
    if let Some(suffix) = suffixes.get(&path_key(&file.path)) {
        parts.push(suffix.clone());
    }
    if let Some(line) = file.line.filter(|&line| line > 0) {
        let rest = match (file.end_line, file.column) {
            (Some(end), _) if end > 0 => format!("–{end}"),
            (_, Some(column)) if column > 0 => format!(":C{column}"),
            _ => String::new(),
        };
        parts.push(format!("L{line}{rest}"));
    }
    parts.retain(|part| !part.is_empty());
    js::nfc(&parts.join(" · "))
}
