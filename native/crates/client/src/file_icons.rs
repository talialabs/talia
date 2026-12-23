//! Which icon the web app draws for a file or a language: its `pierre-icons.ts`, over the rules of
//! `@pierre/trees` and of its own, which `table.rs` holds.

mod table;

/// An icon by the name of its drawing, with its token in Pierre's set if it is one of those.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileIcon {
    pub name: &'static str,
    pub token: Option<&'static str>,
}

impl FileIcon {
    /// False for the icon of a file nothing is known about.
    #[must_use]
    pub fn specific(self) -> bool {
        self.token != Some("default")
    }
}

fn find(rules: &[(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    let found = rules.iter().find(|(of, _)| *of == key);
    found.map(|(_, value)| *value)
}

/// What follows each dot of the name, the longest first.
fn extensions(name: &str) -> impl Iterator<Item = &str> {
    { name.match_indices('.') }.map(|(at, _)| &name[at + 1..])
}

/// The icon of a file.
#[must_use]
pub fn of_path(path: &str) -> FileIcon {
    let file = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let own = find(table::NAMES, &file)
        .or_else(|| {
            let part = { table::CONTAINS.iter() }.find(|(part, _)| file.contains(part));
            part.map(|(_, icon)| *icon)
        })
        .or_else(|| extensions(&file).find_map(|it| find(table::EXTENSIONS, it)));
    if let Some(name) = own {
        let token = (name == "file-tree-builtin-image").then_some("image");
        return FileIcon { name, token };
    }
    let token = find(table::BUILT_NAMES, &file)
        .or_else(|| extensions(&file).find_map(|it| find(table::BUILT_EXTENSIONS, it)))
        .unwrap_or("default");
    FileIcon {
        name: find(table::TOKENS, token).unwrap_or("file-tree-builtin-default"),
        token: Some(token),
    }
}

/// The name of a file of this language, by which the web app picks the language's icon.
#[must_use]
pub fn file_of(language: &str) -> String {
    let id = language.to_lowercase();
    if id == "dockerfile" {
        return "Dockerfile".to_owned();
    }
    let extension = match id.as_str() {
        "bash" | "shell" | "shellscript" => "sh",
        "csharp" => "cs",
        "elixir" => "ex",
        "haskell" => "hs",
        "javascript" => "js",
        "kotlin" => "kt",
        "markdown" => "md",
        "plaintext" => "txt",
        "powershell" => "ps1",
        "python" => "py",
        "ruby" => "rb",
        "rust" => "rs",
        "swift" => "swift",
        "typescript" => "ts",
        "yaml" => "yml",
        other => other,
    };
    format!("file.{extension}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_upstreams() {
        let expected = include_str!("../tests/upstream/expected/file-icons.json");
        let expected: serde_json::Value = serde_json::from_str(expected).expect("is JSON");
        let languages = expected["languages"].as_array().expect("a list");
        for case in languages {
            let language = case["language"].as_str().expect("a language");
            assert_eq!(file_of(language), case["file"], "{language}");
        }
        let paths = expected["paths"].as_array().expect("a list");
        for case in languages.iter().chain(paths) {
            let path = case["path"].as_str().or(case["file"].as_str());
            let icon = of_path(path.expect("a path"));
            assert_eq!(icon.name, case["icon"], "{case}");
            assert_eq!(icon.token, case["token"].as_str(), "{case}");
        }
    }
}
