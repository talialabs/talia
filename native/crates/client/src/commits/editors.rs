//! Opening a folder or a file in an editor of the server's machine (`shell.openInEditor`), as the
//! web app's "Open in" picker (`OpenInPicker.tsx`).

use serde_json::{Value, json};

pub const OPEN: &str = "shell.openInEditor";

/// The editors of the contract in the order the web app's list has them (`editorIconOptions`), with
/// their names. Devin is last where one is preferred (`EDITORS`).
const EDITORS: [(&str, &str); 22] = [
    ("cursor", "Cursor"),
    ("trae", "Trae"),
    ("kiro", "Kiro"),
    ("vscode", "VS Code"),
    ("vscode-insiders", "VS Code Insiders"),
    ("vscodium", "VSCodium"),
    ("zed", "Zed"),
    ("antigravity", "Antigravity"),
    ("devin", "Devin"),
    ("idea", "IntelliJ IDEA"),
    ("aqua", "Aqua"),
    ("clion", "CLion"),
    ("datagrip", "DataGrip"),
    ("dataspell", "DataSpell"),
    ("goland", "GoLand"),
    ("phpstorm", "PhpStorm"),
    ("pycharm", "PyCharm"),
    ("rider", "Rider"),
    ("rubymine", "RubyMine"),
    ("rustrover", "RustRover"),
    ("webstorm", "WebStorm"),
    ("file-manager", "File Manager"),
];

/// The name of the file manager on this kind of computer (`getLocalFileManagerName`).
fn file_manager() -> &'static str {
    if cfg!(target_os = "macos") {
        "Finder"
    } else if cfg!(target_os = "windows") {
        "File Explorer"
    } else {
        "Files"
    }
}

/// The editors that the server's configuration says are there, by id and name.
#[must_use]
pub fn editors(config: &Value) -> Vec<(&'static str, &'static str)> {
    let offered = config["availableEditors"].as_array();
    let has = |id: &str| offered.is_some_and(|all| all.iter().any(|one| one == id));
    let named = EDITORS.iter().filter(|(id, _)| has(id));
    named
        .map(|&(id, name)| match id {
            "file-manager" => (id, file_manager()),
            _ => (id, name),
        })
        .collect()
}

/// The one that "Open in …" takes: the one used last, or else the first of the contract's list.
#[must_use]
pub fn preferred(
    editors: &[(&'static str, &'static str)],
    last: Option<&str>,
) -> Option<(&'static str, &'static str)> {
    let last = editors.iter().find(|(id, _)| Some(*id) == last);
    let first = || { editors.iter() }.find(|(id, _)| !matches!(*id, "devin" | "file-manager"));
    let devin = || editors.iter().find(|(id, _)| *id == "devin");
    last.or_else(first)
        .or_else(|| editors.iter().find(|(id, _)| *id == "file-manager"))
        .or_else(devin)
        .copied()
}

#[must_use]
pub fn open_payload(path: &str, editor: &str) -> Value {
    json!({ "cwd": path, "editor": editor, "position": {} })
}

/// A changed file's path under the checkout's root (`joinDiffFilePath`).
#[must_use]
pub fn join(root: &str, path: &str) -> String {
    let separator = if root.contains('\\') && !root.contains('/') {
        '\\'
    } else {
        '/'
    };
    let root = root.trim_end_matches(['/', '\\']);
    format!("{root}{separator}{path}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editors_of_the_configuration_are_listed_in_order() {
        let config =
            json!({"availableEditors": ["file-manager", "zed", "devin", "vscode", "nvim"]});
        let found = editors(&config);
        let ids: Vec<&str> = found.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["vscode", "zed", "devin", "file-manager"]);
        assert_eq!(preferred(&found, None), Some(("vscode", "VS Code")));
        assert_eq!(preferred(&found, Some("zed")), Some(("zed", "Zed")));
        assert_eq!(preferred(&found, Some("kiro")), Some(("vscode", "VS Code")));
        let devin = editors(&json!({"availableEditors": ["devin", "file-manager"]}));
        assert_eq!(
            preferred(&devin, None).map(|(id, _)| id),
            Some("file-manager")
        );
        assert!(editors(&json!({})).is_empty());
    }

    #[test]
    fn a_file_is_under_the_root() {
        assert_eq!(join("/work/a/", "src/b.rs"), "/work/a/src/b.rs");
        assert_eq!(join("C:\\work", "b.rs"), "C:\\work\\b.rs");
    }
}
