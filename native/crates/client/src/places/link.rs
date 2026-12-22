//! A file or folder as the message names it: the markdown link of `serializeComposerFileLink`.

use std::fmt::Write as _;

/// `[name](path)`, with `./` where the path alone would not read as one.
#[must_use]
pub fn file_link(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let mut label = String::new();
    for c in name.chars() {
        match c {
            '[' => label.push_str("&#91;"),
            ']' => label.push_str("&#93;"),
            '\\' | '*' | '_' | '~' | '&' | '`' | '<' => label.extend(['\\', c]),
            _ => label.push(c),
        }
    }
    let prefix = if needs_dot_slash(path) { "./" } else { "" };
    format!("[{label}]({prefix}{})", destination(path))
}

/// `encodeURI`, then what a markdown destination or a URL would read as more than the path.
fn destination(path: &str) -> String {
    let mut out = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b";,/:@=+$-_.!~*'".contains(&byte) {
            out.push(char::from(byte));
        } else {
            // Writing into a text does not fail.
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn has_scheme(path: &str) -> bool {
    let Some((scheme, _)) = path.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

fn is_rooted(path: &str) -> bool {
    let drive = match path.as_bytes() {
        [letter, b':', slash, ..] => letter.is_ascii_alphabetic() && matches!(slash, b'\\' | b'/'),
        _ => false,
    };
    drive || path.starts_with(['\\', '/'])
}

fn needs_dot_slash(path: &str) -> bool {
    !path.is_empty() && !is_rooted(path) && (has_scheme(path) || !reads_as_file(path))
}

/// Whether a link to the relative `path` is read as a file (`parseMarkdownFileLink`).
fn reads_as_file(path: &str) -> bool {
    if path.starts_with("~\\$") || path.starts_with("\\$") {
        return false;
    }
    looks_like_file(path) || path.contains('\\') && looks_like_file(&path.replace('\\', "/"))
}

fn looks_like_file(path: &str) -> bool {
    // A shortened path, `a/.../b`, names no file.
    let elided =
        |segment: &str| segment == "…" || segment.len() >= 3 && segment.chars().all(|c| c == '.');
    if path.split(['/', '\\']).any(elided) {
        return false;
    }
    if ["~/", "./", "../"].iter().any(|it| path.starts_with(it)) {
        return true;
    }
    if EXTENSIONLESS.contains(&path) || is_dotfile(path) {
        return true;
    }
    match path.rsplit_once('/') {
        // Folders, and a last name that may be missing or carry a line.
        Some((folders, last)) => {
            folders.split('/').all(is_name) && (last.is_empty() || is_name(without_position(last)))
        }
        // A bare name needs an extension, and no `@`: that is an address.
        None => {
            let path = without_position(path);
            !path.contains('@')
                && is_name(path)
                && path.rsplit_once('.').is_some_and(|(stem, extension)| {
                    !stem.is_empty()
                        && !stem.ends_with(' ')
                        && !extension.is_empty()
                        && extension
                            .chars()
                            .all(|c| is_letter(c) || matches!(c, '_' | '-'))
                })
        }
    }
}

fn is_dotfile(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.') else {
        return false;
    };
    rest.chars().next().is_some_and(char::is_alphanumeric)
        && rest.chars().all(|c| is_letter(c) || matches!(c, '_' | '-'))
}

/// A letter, a number or a mark.
fn is_letter(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}'
            | '\u{20d0}'..='\u{20ff}' | '\u{3099}'..='\u{309a}' | '\u{fe20}'..='\u{fe2f}')
}

/// Words of a name, with spaces between them. `[id=kind]` and `{-$lang}` of routers count.
fn is_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with(' ') || name.ends_with(' ') {
        return false;
    }
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        if let Some(length) = matcher(rest) {
            rest = &rest[length..];
        } else if is_letter(c) || " ._$+@()[]&',!#%?-".contains(c) {
            rest = &rest[c.len_utf8()..];
        } else {
            return false;
        }
    }
    true
}

/// The length of a `[name=kind]` or `{-$name}` at the start.
fn matcher(text: &str) -> Option<usize> {
    let word = |c: char| is_letter(c) || c == '_';
    if let Some(rest) = text.strip_prefix('[') {
        let (inner, _) = rest.split_once(']')?;
        let (name, kind) = inner.split_once('=')?;
        let fits = !name.is_empty()
            && name.chars().all(|c| word(c) || matches!(c, '.' | '-'))
            && !kind.is_empty()
            && kind.chars().all(word);
        return fits.then_some(inner.len() + 2);
    }
    let rest = text.strip_prefix('{')?;
    let (inner, _) = rest.split_once('}')?;
    let name = inner.strip_prefix('-').unwrap_or(inner).strip_prefix('$')?;
    name.chars().all(word).then_some(inner.len() + 2)
}

/// Without a `:12`, `:12:4` or `:12-20` at the end.
fn without_position(name: &str) -> &str {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let Some((rest, last)) = name.rsplit_once(':') else {
        return name;
    };
    if let Some((from, to)) = last.split_once('-') {
        return if digits(from) && digits(to) {
            rest
        } else {
            name
        };
    }
    if !digits(last) {
        return name;
    }
    match rest.rsplit_once(':') {
        Some((before, line)) if digits(line) => before,
        _ => rest,
    }
}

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
