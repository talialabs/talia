//! Node's posix `path` functions on strings, which upstream's `Path` service is
//! on Linux.

/// `path.resolve(base, path)` for an absolute `base`: no `.`, `..`, doubled or
/// trailing separators. Links are not followed.
pub(crate) fn resolve(base: &str, path: &str) -> String {
    let joined = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{base}/{path}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// `path.join(base, ...parts)` for an absolute `base`. A trailing separator on
/// the last part is kept, which `resolve` would drop.
pub(crate) fn join(base: &str, rest: &str) -> String {
    let mut joined = resolve("/", &format!("{base}/{rest}"));
    if rest.ends_with('/') && !joined.ends_with('/') {
        joined.push('/');
    }
    joined
}

/// `path.relative` between two absolute paths.
pub(crate) fn relative(from: &str, to: &str) -> String {
    let from = resolve("/", from);
    let to = resolve("/", to);
    let from: Vec<&str> = from.split('/').filter(|part| !part.is_empty()).collect();
    let to: Vec<&str> = to.split('/').filter(|part| !part.is_empty()).collect();
    let shared = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts = vec![".."; from.len() - shared];
    parts.extend_from_slice(&to[shared..]);
    parts.join("/")
}

/// The path without its trailing separators, but never empty.
fn without_trailing(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() && !path.is_empty() {
        "/"
    } else {
        trimmed
    }
}

/// `path.dirname`.
pub(crate) fn dirname(path: &str) -> &str {
    let path = without_trailing(path);
    if path == "/" {
        return "/";
    }
    match path.rfind('/') {
        None => ".",
        Some(0) => "/",
        Some(at) => &path[..at],
    }
}

/// `path.basename`.
pub(crate) fn basename(path: &str) -> &str {
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().unwrap_or("")
}

/// `path.extname`: from the last dot of the last part, unless that dot starts
/// the name.
pub(crate) fn extname(path: &str) -> &str {
    let name = basename(path);
    match name.rfind('.') {
        None | Some(0) => "",
        Some(_) if name == ".." => "",
        Some(at) => &name[at..],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_node_does() {
        assert_eq!(resolve("/c", "a/../../.."), "/");
        assert_eq!(resolve("/c", "//a///b/./"), "/a/b");
        assert_eq!(join("/a", "b/"), "/a/b/");
        assert_eq!(join("/a", ""), "/a");
        assert_eq!(relative("/a/b", "/a/c/d"), "../c/d");
        assert_eq!(relative("/a", "/a/"), "");
        assert_eq!(relative("/a", "/a/..b"), "..b");
        assert_eq!(dirname("/a/b/"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(dirname("/"), "/");
        assert_eq!(dirname("a"), ".");
        assert_eq!(basename("/a/b/"), "b");
        assert_eq!(basename("/"), "");
        assert_eq!(extname("/a/.env"), "");
        assert_eq!(extname("/a/x.tar.gz"), ".gz");
        assert_eq!(extname("/a/x."), ".");
        assert_eq!(extname("/a.b/x"), "");
        assert_eq!(extname("/a/.."), "");
    }
}
