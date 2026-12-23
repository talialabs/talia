//! What one file change of an agent did, as a patch: the web app's `toolCallDiff` over the item
//! `orchestration.getTurnItem` answers. The providers record a change in several shapes. Not ported:
//! the header rewrite for a lone file `OpenCode` adds or deletes, which is shown as recorded.

use serde_json::{Value, json};

/// The end of a text the server cut before sending it.
const CUT: &str = "\n… output truncated for transport";

#[must_use]
pub fn payload(thread: &str, item: &str) -> Value {
    json!({"threadId": thread, "itemId": item})
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolDiff {
    /// As git writes one, with the paths as they were recorded.
    pub patch: String,
    /// Where there is no patch but the file before and after: its path and those two.
    pub texts: Option<(String, String, String)>,
    /// Only the start of it was sent.
    pub cut: bool,
}

/// A recorded text without the note that it was cut.
fn recorded(value: &Value) -> (Option<&str>, bool) {
    match value.as_str() {
        Some(text) => match text.strip_suffix(CUT) {
            Some(start) => (Some(start), true),
            None => (Some(text), false),
        },
        None => (None, false),
    }
}

/// Reads the answer; none if its item is no file change.
#[must_use]
pub fn read(answer: &Value) -> Option<ToolDiff> {
    let item = answer.get("item")?;
    (item["type"] == "file_change").then(|| of(item))
}

fn of(item: &Value) -> ToolDiff {
    let changes = item["changes"].as_array().map_or(&[][..], Vec::as_slice);
    let change = changes.first();
    let operation = change.and_then(|change| change["operation"].as_str());
    let file = item["fileName"].as_str().unwrap_or_default();

    let (diff, diff_cut) = recorded(&item["diffStr"]);
    // Of an added or deleted file with nothing recorded, the other side is empty.
    let empty = (diff == Some("")).then_some("");
    let side = |key: &str, without: &str| {
        let (text, cut) = recorded(&item[key]);
        (
            text.or_else(|| empty.filter(|_| operation == Some(without))),
            cut,
        )
    };
    let (before, before_cut) = side("oldStr", "delete");
    let (after, after_cut) = side("newStr", "add");
    let cut = diff_cut || before_cut || after_cut;

    if diff.is_none_or(|diff| diff.trim().is_empty())
        && !cut
        && item["status"] == "completed"
        && changes.len() <= 1
        && let (Some(before), Some(after)) = (before, after)
        && before != after
    {
        let path = change.and_then(|change| change["path"].as_str());
        return ToolDiff {
            texts: Some((
                path.unwrap_or(file).to_owned(),
                before.to_owned(),
                after.to_owned(),
            )),
            ..ToolDiff::default()
        };
    }

    // A cut inside a later file's header leaves a section without a hunk.
    let mut diff = diff.unwrap_or_default();
    if diff_cut && changes.len() > 1 {
        let last = diff.rfind("\ndiff --git ").max(diff.rfind("\nIndex: "));
        if let Some(last) = last
            && !diff[last..].contains("\n@@")
        {
            diff = &diff[..=last];
        }
    }
    ToolDiff {
        patch: patch(diff, file, changes),
        texts: None,
        cut,
    }
}

/// The recorded text made a whole patch, where it is not one.
fn patch(diff: &str, file: &str, changes: &[Value]) -> String {
    let change = changes.first();
    let operation = change.and_then(|change| change["operation"].as_str());
    let many =
        changes.len() > 1 && (diff.starts_with("Index: ") || diff.starts_with("diff --git "));
    // The content of an added or deleted file, not a patch of it.
    let whole = !many && matches!(operation, Some("add" | "delete"));
    let headed = diff.starts_with("diff --git ") || diff.starts_with("--- ");
    if diff.is_empty() || headed || !whole && !diff.trim_start().starts_with("@@ ") {
        return diff.to_owned();
    }
    let added = operation == Some("add");
    let hunk;
    let mut diff = diff;
    if whole {
        let ends = diff.ends_with('\n');
        let lines: Vec<&str> = diff
            .strip_suffix('\n')
            .unwrap_or(diff)
            .split('\n')
            .collect();
        let sign = if added { '+' } else { '-' };
        let range = format!("1,{}", lines.len());
        let (old, new) = if added {
            ("0,0", range.as_str())
        } else {
            (range.as_str(), "0,0")
        };
        let body: Vec<String> = lines.iter().map(|line| format!("{sign}{line}")).collect();
        let last = if ends {
            ""
        } else {
            "\\ No newline at end of file\n"
        };
        hunk = format!("@@ -{old} +{new} @@\n{}\n{last}", body.join("\n"));
        diff = &hunk;
    }
    let path = |key: &str| {
        let recorded = change.and_then(|change| change[key].as_str());
        recorded.unwrap_or(file)
    };
    let quoted = |text: String| talia_json::stringify(&Value::String(text));
    let old = quoted(format!("a/{}", path("oldPath")));
    let new = quoted(format!("b/{}", path("path")));
    let before = if operation == Some("add") {
        "/dev/null"
    } else {
        &old
    };
    let after = if operation == Some("delete") {
        "/dev/null"
    } else {
        &new
    };
    let mode = match operation {
        Some("add") => "new file mode 100644\n",
        Some("delete") => "deleted file mode 100644\n",
        _ => "",
    };
    format!(
        "diff --git {old} {new}\n{mode}--- {before}\n+++ {after}\n{}",
        diff.trim_start()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_patches_are_the_web_apps() {
        let cases = include_str!("../../tests/upstream/expected/tool-patch.json");
        let cases: Vec<Value> = serde_json::from_str(cases).unwrap();
        assert!(cases.len() > 10);
        for case in cases {
            let item = &case["item"];
            let read = read(&json!({"item": item})).unwrap();
            assert_eq!(read.patch, case["patch"].as_str().unwrap(), "{item}");
            assert_eq!(read.cut, case["truncated"] == true, "{item}");
        }
    }

    #[test]
    fn a_change_without_a_patch_gives_both_sides() {
        let item = json!({
            "type": "file_change", "status": "completed", "fileName": "lamp.txt",
            "oldStr": "off\n", "newStr": "on\n",
        });
        let sides = read(&json!({"item": item})).unwrap().texts.unwrap();
        assert_eq!(sides, ("lamp.txt".into(), "off\n".into(), "on\n".into()));
        assert_eq!(read(&json!({"item": {"type": "command_execution"}})), None);
    }
}
