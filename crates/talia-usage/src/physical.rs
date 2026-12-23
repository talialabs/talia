//! `readPhysicalSourceId` of `usage/usageTranscriptReader.ts`: one Windows
//! folder named alike by the server on Windows and by one in WSL that reads it
//! through drvfs. Only servers the desktop app started have a scope, and only
//! folders on a Windows drive have a name.

use std::fs;
use std::path::Path;

use sha2::{Digest as _, Sha256};
use talia_prims::js;

/// The variable the desktop app sets on the servers it starts.
pub(crate) const SCOPE: &str = "T3CODE_DESKTOP_HOST_SCOPE";
pub(crate) const MOUNTS: &str = "/proc/self/mountinfo";

/// `\040` and its like.
fn unescaped(field: &str) -> String {
    let mut out = Vec::with_capacity(field.len());
    let mut rest = field.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let code = (byte == b'\\')
            .then(|| after.get(..3))
            .flatten()
            .filter(|digits| digits.iter().all(|d| matches!(d, b'0'..=b'7')))
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match code {
            Some(code) => {
                out.push(code);
                rest = &after[3..];
            }
            None => {
                out.push(byte);
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A drive letter or a share, and nothing below it.
fn is_windows_root(source: &str) -> bool {
    let source = source.strip_suffix('\\').unwrap_or(source);
    match source.as_bytes() {
        [letter, b':'] => letter.is_ascii_alphabetic(),
        _ => source.strip_prefix(r"\\").is_some_and(|share| {
            let parts: Vec<&str> = share.split('\\').collect();
            parts.len() == 2 && parts.iter().all(|part| !part.is_empty())
        }),
    }
}

fn normalized(path: &str) -> String {
    let mut path = path.strip_suffix('\\').unwrap_or(path).to_owned();
    if let [letter @ b'a'..=b'z', b':', ..] = path.as_bytes() {
        let upper = char::from(letter.to_ascii_uppercase());
        path.replace_range(..1, upper.encode_utf8(&mut [0; 4]));
    }
    path
}

struct Mount {
    point: String,
    /// The Windows folder that is mounted there, if one is.
    windows: Option<String>,
}

/// `windowsMountFor`: the Windows folder behind the deepest mount holding
/// `dir`, with that mount's place.
fn mount_of(mounts: &str, dir: &str) -> Option<(String, String)> {
    let mut deepest: Option<Mount> = None;
    for line in mounts.split('\n') {
        let fields: Vec<&str> = line.split(' ').collect();
        let Some(separator) = fields.iter().skip(6).position(|field| *field == "-") else {
            continue;
        };
        let separator = separator + 6;
        let field = |at: usize| fields.get(at).copied().unwrap_or_default();
        let point = unescaped(field(4));
        let holds = point == "/"
            || dir == point
            || dir
                .strip_prefix(&point)
                .is_some_and(|rest| point.ends_with('/') || rest.starts_with('/'));
        let deeper = deepest.as_ref();
        if !holds || deeper.is_some_and(|held| held.point.len() > point.len()) {
            continue;
        }
        // WSL2 mounts drives over 9p; WSL1 as `drvfs`.
        let options: Vec<&str> = field(separator + 3).split([',', ';']).collect();
        let source = if options.contains(&"aname=drvfs") {
            let path = options.iter().find_map(|o| o.strip_prefix("path="));
            path.map(str::to_owned)
        } else {
            (field(separator + 1) == "drvfs").then(|| unescaped(field(separator + 2)))
        };
        let windows = source
            .filter(|source| is_windows_root(source))
            .map(|source| {
                let root = unescaped(fields.get(3).copied().unwrap_or("/"));
                let mut parts = vec![normalized(&source)];
                let below = root.split('/').filter(|part| !part.is_empty());
                parts.extend(below.map(str::to_owned));
                parts.join(r"\")
            });
        deepest = Some(Mount { point, windows });
    }
    let deepest = deepest?;
    Some((deepest.point, deepest.windows?))
}

/// drvfs keeps the casing a path was typed with; these are the names on disk.
fn on_disk(point: &str, below: &str) -> Option<Vec<String>> {
    let mut current = Path::new(point).to_path_buf();
    let mut names = Vec::new();
    for part in below.split('/').filter(|part| !part.is_empty()) {
        let entries: Vec<String> = fs::read_dir(&current)
            .ok()?
            .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<Result<_, _>>()
            .ok()?;
        let name = match entries.iter().any(|entry| entry == part) {
            true => part.to_owned(),
            false => {
                let folded = js::to_upper_case(part);
                let mut alike = entries
                    .into_iter()
                    .filter(|entry| js::to_upper_case(entry) == folded);
                let name = alike.next()?;
                if alike.next().is_some() {
                    return None;
                }
                name
            }
        };
        current.push(&name);
        names.push(name);
    }
    Some(names)
}

/// The name of the folder `dir`, or none.
pub(crate) fn source_id(dir: &Path, scope: &str, mounts: &str) -> Option<String> {
    let dir = dir.to_str()?;
    let (point, windows) = mount_of(mounts, dir)?;
    let mut path = vec![windows];
    path.extend(on_disk(&point, dir.get(point.len()..)?)?);
    let digest = Sha256::digest(format!("{scope}\0{}", path.join(r"\")).as_bytes());
    Some(
        digest
            .iter()
            .take(16)
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // WSL's drives: a Mac has none, and its disk takes `a` and `A` for one name.
    #[cfg(target_os = "linux")]
    #[test]
    fn folders_on_a_windows_drive_are_named_as_upstream_names_them() {
        let folder = tempfile::tempdir().expect("a folder");
        let root = folder.path().canonicalize().expect("real");
        let root = root.to_str().expect("text");
        let text = include_str!("../tests/fixtures/usage.json").replace("{root}", root);
        let recorded: serde_json::Value = serde_json::from_str(&text).expect("json");
        let recorded = &recorded["physical"];
        for made in recorded["folders"].as_array().expect("folders") {
            fs::create_dir_all(made.as_str().expect("a path")).expect("made");
        }
        let mounts = recorded["mounts"].as_str().expect("mounts");
        let scope = recorded["scope"].as_str().expect("a scope");
        let cases = recorded["cases"].as_array().expect("cases");
        assert!(cases.iter().any(|case| case[1].is_string()));
        for case in cases {
            let dir = case[0].as_str().expect("a path");
            let id = source_id(Path::new(dir), scope, mounts);
            assert_eq!(id.as_deref(), case[1].as_str(), "{dir}");
        }
    }
}
