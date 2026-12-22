//! `EDITORS` of `contracts/src/editor.ts`, in its order.

use talia_contracts::EditorId;

/// How an editor is told where in a file to go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Style {
    /// `path:line:column`, as it is.
    DirectPath,
    /// `--goto path:line:column`.
    Goto,
    /// `--line n --column n path`; these are JetBrains'.
    LineColumn,
}

#[derive(Debug)]
pub(crate) struct Editor {
    pub(crate) id: EditorId,
    pub(crate) label: &'static str,
    /// None for the file manager.
    pub(crate) commands: &'static [&'static str],
    pub(crate) base_args: &'static [&'static str],
    pub(crate) style: Style,
}

const fn editor(
    id: EditorId,
    label: &'static str,
    commands: &'static [&'static str],
    style: Style,
) -> Editor {
    Editor {
        id,
        label,
        commands,
        base_args: &[],
        style,
    }
}

pub(crate) static EDITORS: [Editor; 22] = {
    use EditorId as Id;
    use Style::{DirectPath, Goto, LineColumn};
    [
        Editor {
            // File and workspace opens must target the IDE, not the Agents Window.
            base_args: &["--classic"],
            ..editor(Id::Cursor, "Cursor", &["cursor"], Goto)
        },
        editor(Id::Trae, "Trae", &["trae"], Goto),
        Editor {
            base_args: &["ide"],
            ..editor(Id::Kiro, "Kiro", &["kiro"], Goto)
        },
        editor(Id::Vscode, "VS Code", &["code"], Goto),
        editor(
            Id::VscodeInsiders,
            "VS Code Insiders",
            &["code-insiders"],
            Goto,
        ),
        editor(Id::Vscodium, "VSCodium", &["codium"], Goto),
        editor(Id::Zed, "Zed", &["zed", "zeditor"], DirectPath),
        // The IDE ships antigravity-ide; agy is the standalone CLI.
        editor(
            Id::Antigravity,
            "Antigravity",
            &["antigravity-ide", "agy-ide"],
            Goto,
        ),
        editor(Id::Idea, "IntelliJ IDEA", &["idea"], LineColumn),
        editor(Id::Aqua, "Aqua", &["aqua"], LineColumn),
        editor(Id::Clion, "CLion", &["clion"], LineColumn),
        editor(Id::Datagrip, "DataGrip", &["datagrip"], LineColumn),
        editor(Id::Dataspell, "DataSpell", &["dataspell"], LineColumn),
        editor(Id::Goland, "GoLand", &["goland"], LineColumn),
        editor(Id::Phpstorm, "PhpStorm", &["phpstorm"], LineColumn),
        editor(Id::Pycharm, "PyCharm", &["pycharm"], LineColumn),
        editor(Id::Rider, "Rider", &["rider"], LineColumn),
        editor(Id::Rubymine, "RubyMine", &["rubymine"], LineColumn),
        editor(Id::Rustrover, "RustRover", &["rustrover"], LineColumn),
        editor(Id::Webstorm, "WebStorm", &["webstorm"], LineColumn),
        editor(Id::FileManager, "File Manager", &[], DirectPath),
        editor(Id::Devin, "Devin", &["devin-desktop"], Goto),
    ]
};
