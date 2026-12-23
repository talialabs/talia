//! The files that define a server's workflows: what `workflows.getDefinition` answers, and what
//! saving and deleting one say.

use std::ops::Range;

use serde_json::{Value, json};

pub const GET: &str = "workflows.getDefinition";
pub const SAVE: &str = "workflows.saveDefinition";
pub const DELETE: &str = "workflows.deleteDefinition";

/// What a new file starts as (`newWorkflow.js.template`).
pub const TEMPLATE: &str = r#"const { workflow, step, agent, ask, stop } = T3;

workflow(
  "my-workflow",
  { version: 1, payload: Schema.Struct({}) },
  Effect.fn(function* () {
    // yield* agent("first", { project: "/path/to/project", brief: "What to do." });
  }),
);
"#;

#[must_use]
pub fn save(name: &str, source: &str) -> Value {
    json!({ "name": name, "source": source })
}

#[must_use]
pub fn delete(name: &str) -> Value {
    json!({ "name": name })
}

/// The name a new file gets: with an ending the server runs.
#[must_use]
pub fn file_name(wanted: &str) -> Option<String> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return None;
    }
    let ends = [".ts", ".mts", ".js", ".mjs"]
        .iter()
        .any(|ending| wanted.ends_with(ending));
    Some(if ends {
        wanted.to_owned()
    } else {
        format!("{wanted}.ts")
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub message: String,
    pub line: Option<u64>,
}

impl Problem {
    #[must_use]
    pub fn said(&self) -> String {
        match self.line {
            Some(line) => format!("Line {line}: {}", self.message),
            None => self.message.clone(),
        }
    }
}

/// Where the `line`th line of `source` is, from 1 as problems count, without its end.
#[must_use]
pub fn line_range(source: &str, line: u64) -> Option<Range<usize>> {
    let skipped = usize::try_from(line.checked_sub(1)?).ok()?;
    let mut start = 0;
    for (index, whole) in source.split_inclusive('\n').enumerate() {
        if index == skipped {
            let words = whole.trim_end_matches(['\n', '\r']);
            return Some(start..start + words.len());
        }
        start += whole.len();
    }
    // What follows the last line's end is a line too, an empty one.
    let count = source.split_inclusive('\n').count();
    let open = source.is_empty() || source.ends_with('\n');
    (open && skipped == count).then_some(start..start)
}

fn problems(value: &Value) -> Vec<Problem> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|one| {
            Some(Problem {
                message: one["message"].as_str()?.to_owned(),
                line: one["line"].as_u64(),
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    pub name: String,
    /// As it is on disk, which is not what runs while it has problems.
    pub source: String,
    /// The names of the workflows its last good version defines.
    pub workflows: Vec<String>,
    pub problems: Vec<Problem>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Files {
    pub directory: String,
    /// The server was pointed at one file: none can be added or taken away.
    pub single: bool,
    pub files: Vec<File>,
    /// What is wrong between files.
    pub problems: Vec<Problem>,
}

impl Files {
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        let files = value["files"].as_array()?;
        Some(Self {
            directory: value["directory"].as_str()?.to_owned(),
            single: value["single"] == true,
            files: files
                .iter()
                .filter_map(|file| {
                    let tags = file["workflows"].as_array().into_iter().flatten();
                    Some(File {
                        name: file["name"].as_str()?.to_owned(),
                        source: file["source"].as_str()?.to_owned(),
                        workflows: tags
                            .filter_map(Value::as_str)
                            // `name@version`.
                            .map(|tag| tag.rsplit_once('@').map_or(tag, |(name, _)| name))
                            .map(str::to_owned)
                            .collect(),
                        problems: problems(&file["problems"]),
                    })
                })
                .collect(),
            problems: problems(&value["problems"]),
        })
    }

    #[must_use]
    pub fn file(&self, name: &str) -> Option<&File> {
        self.files.iter().find(|file| file.name == name)
    }
}

/// What saving or deleting a file came to.
#[must_use]
pub fn change(value: &Value) -> (bool, Vec<Problem>) {
    (value["changed"] == true, problems(&value["problems"]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_file_gets_an_ending_and_tags_lose_their_version() {
        assert_eq!(file_name(" release ").as_deref(), Some("release.ts"));
        assert_eq!(file_name("a.mjs").as_deref(), Some("a.mjs"));
        assert_eq!(file_name("  "), None);
        let files = Files::read(&json!({"directory": "/w", "single": false, "revision": 1,
            "problem": null, "problems": [{"message": "twice"}],
            "files": [{"name": "a.ts", "source": "x", "workflows": ["ship@2"],
                "problems": [{"message": "bad", "file": "a.ts", "line": 3}]}]}))
        .unwrap();
        assert_eq!(files.files[0].workflows, ["ship"]);
        assert_eq!(files.files[0].problems[0].said(), "Line 3: bad");
    }

    #[test]
    fn a_problems_line_is_found_in_the_source() {
        let source = "one\r\nzwöi\n\nfour";
        let line = |number| line_range(source, number).map(|range| &source[range]);
        assert_eq!(line(1), Some("one"));
        assert_eq!(line(2), Some("zwöi"));
        assert_eq!(line(3), Some(""));
        assert_eq!(line(4), Some("four"));
        assert_eq!((line(0), line(5)), (None, None));
        assert_eq!(line_range("a\n", 2), Some(2..2));
    }
}
