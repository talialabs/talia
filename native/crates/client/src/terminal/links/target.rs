//! Where a path in a terminal points (`resolveTerminalLinkTarget`, `splitFilePathPosition` of
//! `shared/fileLinks.ts`), and what the server is asked whether it is there
//! (`getFileMetadataQueryAtom`).

/// A path with the line and column its end names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

/// `:12`, `:12:5` or `:12-20` at the end.
#[must_use]
pub fn split_position(text: &str) -> Position {
    let digits = |text: &str| -> Option<(usize, u32)> {
        let start = text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let number = text[start..].parse().ok()?;
        Some((start, number))
    };
    let none = || Position {
        path: text.to_owned(),
        line: None,
        column: None,
    };
    let Some((last_at, last)) = digits(text) else {
        return none();
    };
    let head = &text[..last_at];
    let (path, line, column) = if let Some(head) = head.strip_suffix(':') {
        match digits(head).filter(|(at, _)| head[..*at].ends_with(':')) {
            Some((at, line)) => (&head[..at - 1], line, Some(last)),
            None => (head, last, None),
        }
    } else if let Some(head) = head.strip_suffix('-') {
        match digits(head).filter(|(at, _)| head[..*at].ends_with(':')) {
            Some((at, line)) => (&head[..at - 1], line, None),
            None => return none(),
        }
    } else {
        return none();
    };
    Position {
        path: path.to_owned(),
        line: (line > 0).then_some(line),
        column: column.filter(|&column| column > 0),
    }
}

fn windows(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with("\\\\")
        || bytes.len() >= 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes.get(2), None | Some(b'/' | b'\\'))
}

fn absolute(path: &str) -> bool {
    path.starts_with('/') || windows(path)
}

fn join(base: &str, next: &str, back: bool) -> String {
    if back {
        let base = base.trim_end_matches(['/', '\\']);
        format!("{base}\\{}", next.replace('/', "\\"))
    } else {
        let base = base.trim_end_matches('/');
        format!("{base}/{}", next.trim_start_matches('/'))
    }
}

/// The home folder `cwd` sits in, where only one level below `/home` or `/Users` names it.
fn home_of(cwd: &str) -> Option<&str> {
    for head in ["/Users/", "/home/"] {
        if let Some(rest) = cwd.strip_prefix(head) {
            let name = rest.split('/').next().filter(|name| !name.is_empty())?;
            return Some(&cwd[..head.len() + name.len()]);
        }
    }
    (cwd == "/root" || cwd.starts_with("/root/")).then_some("/root")
}

/// Where a link's text points (`resolveTerminalLinkTarget`): a `file:` address stays one, with no
/// host unless it names a share; a path is taken from `cwd`.
#[must_use]
pub fn resolve_target(text: &str, cwd: &str, host: Option<&str>, home: Option<&str>) -> String {
    let file = text
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case("file://"));
    let url = file.then(|| url::Url::parse(text).ok()).flatten();
    let Some(mut url) = url else {
        return resolve(text, cwd, home);
    };
    let own = url.host_str().is_some_and(|named| {
        named.eq_ignore_ascii_case("localhost")
            || host.is_some_and(|host| named.eq_ignore_ascii_case(host))
    });
    if own {
        // Clearing a host of a file address cannot fail.
        let _ = url.set_host(None);
    }
    url.into()
}

/// `safeDecodeURIComponent`: a text that does not decode stays as it is.
fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let hex = tail.get(..2).and_then(|hex| std::str::from_utf8(hex).ok());
        let Some(value) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) else {
            return text.to_owned();
        };
        bytes.push(value);
        rest = &tail[2..];
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_owned())
}

/// `normalizeFileMetadataPath`: no separators at the end; a Windows path in one spelling.
fn normalize(path: &str) -> String {
    let path = if windows(path.trim()) {
        path.trim()
    } else {
        path
    };
    let trimmed = if path.starts_with('/') {
        path.trim_end_matches('/')
    } else {
        path.trim_end_matches(['/', '\\'])
    };
    let drive = |path: &str| path.len() == 2 && path.ends_with(':');
    let trimmed = if trimmed.is_empty() || drive(path) {
        path
    } else {
        trimmed
    };
    if !windows(path) {
        return trimmed.to_owned();
    }
    let root = if drive(trimmed) { "\\" } else { "" };
    format!("{trimmed}{root}").replace('/', "\\").to_lowercase()
}

/// The path from the root, with its position.
#[must_use]
pub fn resolve(text: &str, cwd: &str, home: Option<&str>) -> String {
    let mut position = split_position(text);
    let path = &position.path;
    if path.starts_with("~/") || windows(cwd) && path.starts_with("~\\") {
        if let Some(home) = home
            .filter(|home| !home.is_empty())
            .or_else(|| home_of(cwd))
        {
            position.path = join(home, &path[2..], windows(home));
        }
    } else if !absolute(path) {
        let mut path = path.as_str();
        while let Some(rest) = path.strip_prefix("./") {
            path = rest;
        }
        position.path = join(cwd, path, windows(cwd));
    }
    match (position.line, position.column) {
        (None, _) => position.path,
        (Some(line), None) => format!("{}:{line}", position.path),
        (Some(line), Some(column)) => format!("{}:{line}:{column}", position.path),
    }
}

/// What the server is asked about for a link's text; none for what it must not be asked about.
#[must_use]
pub fn metadata_path(target: &str, cwd: &str) -> Option<String> {
    let path = if target
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case("file://"))
    {
        let url = url::Url::parse(target).ok()?;
        // A share on another machine is never asked about.
        if url.host_str().is_some_and(|host| host != "localhost") {
            return None;
        }
        let path = decode(url.path());
        // `/c:/x` is the Windows path `c:/x`.
        match path.strip_prefix('/').filter(|rest| windows(rest)) {
            Some(rest) => rest.to_owned(),
            None => path,
        }
    } else {
        let path = split_position(target).path;
        if path.starts_with("~/") || cwd.is_empty() {
            path
        } else {
            resolve(&path, cwd, None)
        }
    };
    let path = normalize(&path);
    let path = path.as_str();
    // A server stats what it is asked about, and a network path signs a Windows user in there.
    let network = {
        let bytes = path.as_bytes();
        bytes.len() > 1 && matches!(bytes[0], b'/' | b'\\') && matches!(bytes[1], b'/' | b'\\')
    };
    let asked = (absolute(path) || path.starts_with("~/")) && !network && path.len() <= 4096;
    asked.then(|| path.to_owned())
}
