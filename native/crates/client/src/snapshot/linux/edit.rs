//! Changes to a compositor's config (`captureConfigEdit.ts`): talia's own binding is put in or
//! taken out, and nothing else is touched.

use regress::Regex;

use super::kdl::{self, Node};
use super::keys::{self, DEFAULT_KEYS, Format, Unfit, js_space, unfit};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Install,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub after: String,
    pub shortcut: String,
}

fn same_keys(left: &str, right: &str) -> bool {
    match (keys::config_keys(left), keys::config_keys(right)) {
        (Ok(left), Ok(right)) => left.label == right.label,
        _ => false,
    }
}

/// A span of the text to take out; `kept` stays in its place.
struct Range {
    start: usize,
    end: usize,
    kept: Option<String>,
}

fn regex(pattern: &str) -> Result<Regex, Unfit> {
    Regex::new(pattern).or_else(|error| unfit(error.to_string()))
}

fn niri_binds(source: &str) -> Result<Option<Node>, Unfit> {
    let mut blocks = kdl::read(source)?;
    blocks.retain(|node| node.name == "binds");
    if blocks.len() > 1 || blocks.iter().any(|node| node.close.is_none()) {
        return unfit("This Niri config has an unexpected binds section. Check it in Advanced.");
    }
    Ok(blocks.pop())
}

fn values(node: &Node) -> Vec<&str> {
    node.header
        .iter()
        .map(|token| token.value.as_str())
        .collect()
}

/// Whether a binding of Niri's does what talia's does, whatever its keys.
struct Ours(Vec<String>);

impl Ours {
    fn of(app_id: &str) -> Result<Self, Unfit> {
        let line = keys::binding(Format::Niri, app_id, DEFAULT_KEYS)?;
        let nodes = kdl::read(&line)?;
        let Some(action) = nodes.first().and_then(|node| node.children.first()) else {
            return unfit("Invalid capture application ID.");
        };
        Ok(Self(
            values(action).into_iter().map(str::to_owned).collect(),
        ))
    }

    fn is(&self, node: &Node) -> bool {
        matches!(node.children.as_slice(), [action] if action.children.is_empty()
            && values(action) == self.0)
    }
}

/// A binding of a Hyprland config.
struct Bind {
    start: usize,
    end: usize,
    keys: String,
    action: String,
}

fn group<'a>(line: &'a str, found: &regress::Match, index: usize) -> &'a str {
    found.group(index).map_or("", |range| &line[range])
}

fn hyprland_binds(source: &str, lua: bool) -> Result<Vec<Bind>, Unfit> {
    let legacy = regex(r"^\s*bind([a-z]*)\s*=\s*([^,]*),\s*([^,]*),\s*(.*?)\s*(?:#.*)?$")?;
    let modern = regex(r#"^\s*hl\.bind\(\s*(["'])(.*?)\1\s*,(.*)$"#)?;
    let global = regex(r#"^\s*hl\.dsp\.global\(\s*(["'])(.*?)\1\s*\)\s*\)\s*;?\s*(?:--.*)?$"#)?;
    let spaces = regex(r"\s+")?;
    let mut bindings = Vec::new();
    let mut start = 0;
    for line in source.split_inclusive('\n') {
        let end = start + line.len();
        let trimmed = line.trim_end_matches(js_space);
        if !lua && let Some(found) = legacy.find(trimmed) {
            // The d flag inserts a description field before the dispatcher.
            let fields: Vec<&str> = group(trimmed, &found, 4).split(',').collect();
            let dispatcher = usize::from(group(trimmed, &found, 1).contains('d'));
            let held = group(trimmed, &found, 2).trim_matches(js_space);
            let mut keys = spaces.find_iter(held).rev_replace(held, "+");
            keys.push('+');
            keys.push_str(group(trimmed, &found, 3).trim_matches(js_space));
            let is_global = fields
                .get(dispatcher)
                .is_some_and(|field| field.trim_matches(js_space) == "global");
            let action = if is_global {
                fields[dispatcher + 1..]
                    .join(",")
                    .trim_matches(js_space)
                    .to_owned()
            } else {
                String::new()
            };
            bindings.push(Bind {
                start,
                end,
                keys,
                action,
            });
        }
        if lua && let Some(found) = modern.find(trimmed) {
            let rest = group(trimmed, &found, 3);
            let action = global
                .find(rest)
                .map(|found| group(rest, &found, 2).to_owned())
                .unwrap_or_default();
            bindings.push(Bind {
                start,
                end,
                keys: group(trimmed, &found, 2).to_owned(),
                action,
            });
        }
        start = end;
    }
    Ok(bindings)
}

/// A file that a Niri config reads too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Include {
    pub path: String,
    pub optional: bool,
}

/// `niriConfigIncludes`.
///
/// # Errors
/// A config that is not read, or an include without a path.
pub fn niri_includes(source: &str) -> Result<Vec<Include>, Unfit> {
    kdl::read(source)?
        .iter()
        .filter(|node| node.name == "include")
        .map(|node| {
            let header = &node.header;
            let path = header
                .iter()
                .enumerate()
                .find(|(index, token)| *index > 0 && token.quoted && header[index - 1].value != "=")
                .map(|(_, token)| token.value.clone())
                .filter(|path| !path.is_empty());
            let Some(path) = path else {
                return unfit("Couldn't resolve a Niri include. Choose the config in Advanced.");
            };
            let optional = header.windows(3).any(|three| {
                three[0].value == "optional" && three[1].value == "=" && three[2].value == "true"
            });
            Ok(Include { path, optional })
        })
        .collect()
}

/// Whether another binding of `source` holds `keys` (`niriConfigConflict`).
///
/// # Errors
/// A config that is not read.
pub fn niri_conflict(source: &str, app_id: &str, keys: &str) -> Result<bool, Unfit> {
    let Some(binds) = niri_binds(source)? else {
        return Ok(false);
    };
    let ours = Ours::of(app_id)?;
    Ok(binds
        .children
        .iter()
        .any(|node| same_keys(&node.name, keys) && !ours.is(node)))
}

fn floor(text: &str, mut at: usize) -> usize {
    at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

fn remove(source: &str, mut ranges: Vec<Range>) -> String {
    ranges.sort_by(|a, b| b.start.cmp(&a.start));
    let mut result = source.to_owned();
    for range in ranges {
        let line_start = source[..range.start].rfind('\n').map_or(0, |at| at + 1);
        let next = source[range.end..].find('\n').map(|at| range.end + at);
        let line_end = next.unwrap_or(source.len());
        let whole = range.kept.as_deref().is_none_or(str::is_empty)
            && source[line_start..range.start]
                .trim_matches(js_space)
                .is_empty()
            && source[range.end..line_end]
                .trim_matches(js_space)
                .is_empty();
        let from = if whole { line_start } else { range.start };
        let to = if whole {
            (line_end + 1).min(source.len())
        } else {
            range.end
        };
        let mut next = result[..floor(&result, from)].to_owned();
        next.push_str(range.kept.as_deref().unwrap_or_default());
        next.push_str(&result[floor(&result, to)..]);
        result = next;
    }
    result
}

/// A top-level return must end the chunk, so appending a binding after it would break the config.
/// Block depth, not indentation, decides scope. Long brackets are refused before this runs.
fn lua_returns_early(source: &str) -> Result<bool, Unfit> {
    let quiet = regex(r#"--[^\n]*|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'"#)?;
    let code = quiet.find_iter(source).rev_replace(source, " ");
    let words = regex(r"\b(?:function|if|do|repeat|end|until|return)\b")?;
    let mut depth = 0_i64;
    for found in words.find_iter(&code) {
        match &code[found.range()] {
            "return" if depth == 0 => return Ok(true),
            "return" => {}
            "end" | "until" => depth -= 1,
            _ => depth += 1,
        }
    }
    Ok(false)
}

/// Every match of a pattern, put aside for `with`.
trait Replace {
    fn rev_replace(self, text: &str, with: &str) -> String;
}

impl<I: Iterator<Item = regress::Match>> Replace for I {
    fn rev_replace(self, text: &str, with: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for found in self {
            out.push_str(&text[done..found.start()]);
            out.push_str(with);
            done = found.end();
        }
        out.push_str(&text[done..]);
        out
    }
}

/// `editCaptureConfig`.
///
/// # Errors
/// A config that is not changed safely, or keys that are taken; the words are the web app's.
pub fn edit(
    source: &str,
    format: Format,
    app_id: &str,
    operation: Operation,
    requested: Option<&str>,
) -> Result<Edit, Unfit> {
    let long_bracket = || regex(r"\[=*\[").map(|r| r.find(source).is_some());
    if format == Format::HyprlandLua && (long_bracket()? || lua_returns_early(source)?) {
        return unfit(
            "This Lua config needs a manual edit. Choose your bindings file or use manual setup in Advanced.",
        );
    }
    let niri = format == Format::Niri;
    let existing: Vec<(Range, String)> = if niri {
        let ours = Ours::of(app_id)?;
        niri_binds(source)?
            .map(|binds| binds.children)
            .unwrap_or_default()
            .into_iter()
            .filter(|node| ours.is(node))
            .map(|node| {
                let range = Range {
                    start: node.start,
                    end: node.end,
                    kept: node.kept,
                };
                (range, node.name)
            })
            .collect()
    } else {
        let action = format!("{app_id}:{}", super::HYPRLAND_CAPTURE_ACTION);
        hyprland_binds(source, format == Format::HyprlandLua)?
            .into_iter()
            .filter(|bind| bind.action == action)
            .map(|bind| {
                let range = Range {
                    start: bind.start,
                    end: bind.end,
                    kept: None,
                };
                (range, bind.keys)
            })
            .collect()
    };
    let chosen = requested.or_else(|| existing.first().map(|(_, keys)| keys.as_str()));
    let keys = keys::config_keys(chosen.unwrap_or(DEFAULT_KEYS))?.label;
    if operation == Operation::Install && existing.len() == 1 && same_keys(&existing[0].1, &keys) {
        return Ok(Edit {
            after: source.to_owned(),
            shortcut: keys,
        });
    }
    let mut after = remove(
        source,
        existing.into_iter().map(|(range, _)| range).collect(),
    );
    if operation == Operation::Remove {
        return Ok(Edit {
            after,
            shortcut: keys,
        });
    }
    let conflict = if niri {
        niri_conflict(&after, app_id, &keys)?
    } else {
        hyprland_binds(&after, format == Format::HyprlandLua)?
            .iter()
            .any(|bind| same_keys(&bind.keys, &keys))
    };
    if conflict {
        return unfit(format!(
            "{keys} is already used in this config. Choose another shortcut."
        ));
    }
    let newline = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let binding = keys::binding(format, app_id, &keys)?;
    let gap = if !after.is_empty() && !after.ends_with('\n') {
        newline
    } else {
        ""
    };
    if niri {
        match niri_binds(&after)?.and_then(|block| block.close) {
            Some(close) => {
                let line_start = after[..close].rfind('\n').map_or(0, |at| at + 1);
                let indent = after[line_start..close].to_owned();
                after = if indent.trim_matches(js_space).is_empty() {
                    format!(
                        "{}{indent}    {binding}{newline}{}",
                        &after[..line_start],
                        &after[line_start..]
                    )
                } else {
                    format!(
                        "{}{newline}    {binding}{newline}{}",
                        &after[..close],
                        &after[close..]
                    )
                };
            }
            None => {
                let block =
                    format!("{gap}{newline}binds {{{newline}    {binding}{newline}}}{newline}");
                after.push_str(&block);
            }
        }
        kdl::read(&after)?;
    } else {
        // Do not append executable Lua inside a block/string, or after an early return.
        after.push_str(&format!("{gap}{newline}{binding}{newline}"));
    }
    Ok(Edit {
        after,
        shortcut: keys,
    })
}
