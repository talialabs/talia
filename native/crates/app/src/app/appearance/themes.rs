//! Themes: choosing, importing, keeping and editing them. What is installed is kept with the other
//! settings of this device (`themePalette.ts` keeps it in the browser).

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::themes::{self, Colors, Mode, Theme, color};

use crate::app::{App, Main, Notice, Screen};

/// The two colours of a guided theme.
pub const SIMPLE: [(&str, &str); 2] = [("canvas", "Background"), ("accent", "Accent")];

/// The colours an advanced theme names, in groups (`THEME_EDITOR_ROLE_GROUPS`).
pub const GROUPS: [(&str, &[(&str, &str)]); 5] = [
    (
        "Foundation",
        &[
            ("canvas", "Background"),
            ("surface", "Surface"),
            ("surfaceRaised", "Raised surface"),
            ("surfaceOverlay", "Overlay"),
            ("text", "Text"),
            ("mutedForeground", "Muted text"),
            ("border", "Border"),
            ("input", "Input"),
        ],
    ),
    (
        "Sidebar",
        &[
            ("sidebar", "Sidebar background"),
            ("sidebarControlSurface", "Sidebar controls"),
            ("sidebarRowSelected", "Sidebar selection"),
        ],
    ),
    (
        "Brand & content",
        &[
            ("accent", "Accent"),
            ("secondary", "Subtle surface"),
            ("accentSurface", "Highlight surface"),
            ("messageAction", "Action"),
            ("messageSurface", "Message surface"),
            ("codeBackground", "Code surface"),
            ("terminalBackground", "Terminal background"),
        ],
    ),
    (
        "Search",
        &[
            ("searchMatchBackground", "Search matches"),
            ("searchMatchActiveBackground", "Current match"),
        ],
    ),
    ("Status", &[("error", "Error"), ("warning", "Warning")]),
];

/// The theme that is being made or changed; the app wears its colours while it is.
pub struct Editor {
    /// The installed theme that is changed; none makes a new one.
    pub editing: Option<String>,
    pub name: TextEdit,
    /// The appearance that was picked; until then the one on the screen.
    pub picked: Option<Mode>,
    pub advanced: bool,
    /// Light and dark.
    pub colors: [Colors; 2],
    /// The appearances the changed theme has.
    modes: Vec<Mode>,
    /// The fields of the colours, by appearance and role.
    fields: [BTreeMap<&'static str, TextEdit>; 2],
    pub problem: Option<String>,
}

fn at(mode: Mode) -> usize {
    usize::from(mode == Mode::Dark)
}

/// What a colour's field holds.
fn shown(colors: &Colors, role: &str) -> String {
    color::to_hex(colors.get(role)).unwrap_or_default()
}

impl Editor {
    fn new(source: Option<&Theme>, editing: Option<String>) -> Self {
        let mut colors = Mode::BOTH.map(themes::stock);
        let mut modes = Vec::new();
        for one in Mode::BOTH {
            if let Some(held) = source.and_then(|theme| theme.colors(one)) {
                colors[at(one)] = held.clone();
                modes.push(one);
            }
        }
        let label = source.filter(|_| editing.is_some());
        let mut editor = Self {
            name: TextEdit::new(label.map_or("", |theme| theme.label.as_str())),
            editing,
            picked: None,
            // A theme not made from two colours keeps the colours it has.
            advanced: source.is_some_and(|theme| !theme.managed),
            colors,
            modes,
            fields: [BTreeMap::new(), BTreeMap::new()],
            problem: None,
        };
        for mode in Mode::BOTH {
            editor.fill(mode, None);
        }
        editor
    }

    /// The roles whose fields are shown.
    pub fn roles(&self) -> Vec<(&'static str, &'static str)> {
        if self.advanced {
            let groups = GROUPS.iter();
            groups
                .flat_map(|(_, roles)| roles.iter().copied())
                .collect()
        } else {
            SIMPLE.to_vec()
        }
    }

    /// Writes the colours into the fields, but not into the one that is typed in.
    fn fill(&mut self, mode: Mode, but: Option<&str>) {
        let colors = self.colors[at(mode)].clone();
        for (role, _) in self.roles() {
            if Some(role) == but {
                continue;
            }
            let text = shown(&colors, role);
            let field = self.fields[at(mode)].entry(role).or_default();
            if field.text != text {
                field.replace_text(text);
            }
        }
    }

    /// Whether an appearance can be edited: a theme that is changed has the ones it has.
    pub fn has(&self, mode: Mode) -> bool {
        self.editing.is_none() || self.modes.contains(&mode)
    }

    /// The appearance whose colours are shown, where `screen` is the one on the screen.
    pub fn mode(&self, screen: Mode) -> Mode {
        let mode = self.picked.unwrap_or(screen);
        if self.has(mode) { mode } else { mode.other() }
    }

    pub fn field(&self, mode: Mode, role: &str) -> Option<&TextEdit> {
        self.fields[at(mode)].get(role)
    }

    fn field_mut(&mut self, mode: Mode, role: &'static str) -> &mut TextEdit {
        self.fields[at(mode)].entry(role).or_default()
    }

    /// The draft for the light and the dark screen, and the appearance both show where one was
    /// picked or is all there is.
    pub fn preview(&self) -> (&[Colors; 2], Option<Mode>) {
        let only = Mode::BOTH.into_iter().find(|one| !self.has(one.other()));
        (&self.colors, only.or(self.picked))
    }

    fn typed(&mut self, mode: Mode, role: &str) {
        let Some(value) = self.fields[at(mode)]
            .get(role)
            .map(|field| field.text.clone())
        else {
            return;
        };
        let value = value.trim();
        let Some(role) = self
            .roles()
            .iter()
            .map(|one| one.0)
            .find(|one| *one == role)
        else {
            return;
        };
        if color::parse(value).is_none() {
            return;
        }
        let colors = &mut self.colors[at(mode)];
        if self.advanced {
            *colors = themes::changed(colors, mode, role, value);
        } else {
            let seed = |name: &str, colors: &Colors| {
                if name == role {
                    value.to_owned()
                } else {
                    colors.get(name).to_owned()
                }
            };
            let (canvas, accent) = (seed("canvas", colors), seed("accent", colors));
            *colors = themes::vivid(mode, &canvas, &accent);
        }
        self.problem = None;
        self.fill(mode, Some(role));
    }
}

/// An imported theme whose id is taken, until the person says which stays.
#[derive(Default)]
pub struct Imports {
    pub waiting: Vec<Theme>,
    /// What the last import said of what it did not take, or took.
    pub said: Vec<(String, bool)>,
    pub paste: TextEdit,
    pub pasting: bool,
    /// Whose removal is asked about.
    pub removing: Option<String>,
}

/// A theme file from disk, read only as far as one may be long.
fn read(path: &Path) -> Result<Theme, String> {
    let unread = || "Could not read that file.".to_owned();
    let about = std::fs::metadata(path).map_err(|_| unread())?;
    // A pipe or a device never ends.
    if !about.is_file() {
        return Err(unread());
    }
    let file = std::fs::File::open(path).map_err(|_| unread())?;
    let mut bytes = Vec::new();
    let most = u64::try_from(themes::LARGEST_FILE).unwrap_or(u64::MAX);
    file.take(most + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unread())?;
    themes::parse_file(&bytes).map_err(|refused| refused.0)
}

impl Main {
    /// The installed themes as they are kept, also what of them this build does not read.
    fn library(&self) -> Vec<Value> {
        let held = self.device().value(themes::LIBRARY);
        held.as_array().cloned().unwrap_or_default()
    }

    fn keep_library(&mut self, library: Vec<Value>) {
        let value = if library.is_empty() {
            Value::Null
        } else {
            Value::Array(library)
        };
        self.keep_preference(themes::LIBRARY, value);
    }

    fn is_taken(&self, id: &str) -> bool {
        let id = Value::from(id);
        self.library().iter().any(|one| one.get("id") == Some(&id))
    }

    /// Adds a theme, in place of the one with its id.
    fn put_theme(&mut self, theme: &Theme) -> Result<(), String> {
        let mut library = self.library();
        let id = Value::from(theme.id.as_str());
        let held = library.iter().position(|one| one.get("id") == Some(&id));
        match held {
            Some(at) => library[at] = theme.value(),
            None if library.len() >= themes::MOST_THEMES => {
                return Err(format!(
                    "{} themes are installed. Remove one first.",
                    themes::MOST_THEMES
                ));
            }
            None => library.push(theme.value()),
        }
        self.keep_library(library);
        Ok(())
    }

    fn say_import(&mut self, words: String, failed: bool) {
        self.appearance.imports.said.push((words, failed));
    }

    /// Installs a theme that was read, or asks what to do where its id is taken.
    fn take_theme(&mut self, theme: Theme) {
        if self.is_taken(&theme.id) {
            self.appearance.imports.waiting.push(theme);
            return;
        }
        match self.put_theme(&theme) {
            Ok(()) => self.say_import(format!("{} added", theme.label), false),
            Err(words) => self.say_import(words, true),
        }
    }
}

impl App {
    /// Sets the looks anew, after a theme changed.
    fn wear(&mut self) {
        if let Some(device) = self.main().map(|main| main.device().clone()) {
            self.restyle(&device);
        }
    }

    /// Wears a theme; "" is the app's own look. A theme of one appearance takes that one only.
    pub fn choose_theme(&mut self, id: &str) {
        let Some(main) = self.main_mut() else {
            return;
        };
        if id.is_empty() {
            for mode in Mode::BOTH {
                main.keep_preference(themes::half(mode), Value::Null);
            }
        } else if let Some(theme) = themes::find(main.device(), id) {
            for mode in Mode::BOTH {
                if theme.colors(mode).is_some() {
                    main.keep_preference(themes::half(mode), json!(theme.id));
                }
            }
        }
        self.wear();
    }

    /// The text of a theme file that was pasted.
    pub fn import_pasted_theme(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        main.appearance.imports.said.clear();
        let text = main.appearance.imports.paste.text.clone();
        match themes::parse_file(text.as_bytes()) {
            Ok(theme) => {
                main.appearance.imports.paste.replace_text(String::new());
                main.appearance.imports.pasting = false;
                main.take_theme(theme);
            }
            Err(refused) => main.say_import(refused.0, true),
        }
        self.wear();
    }

    /// Theme files the person chose.
    pub fn import_theme_files(&mut self, paths: &[PathBuf]) {
        let Some(main) = self.main_mut() else {
            return;
        };
        main.appearance.imports.said.clear();
        main.appearance.imports.waiting.clear();
        // More than the library holds is not read.
        for path in paths.iter().take(themes::MOST_THEMES) {
            match read(path) {
                Ok(theme) => main.take_theme(theme),
                Err(words) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    main.say_import(format!("{name}: {words}"), true);
                }
            }
        }
        self.wear();
    }

    /// Of the first imported theme whose id is taken: it replaces the installed one, both stay, or
    /// it is not taken.
    pub fn answer_import(&mut self, answer: Answer) {
        let Some(main) = self.main_mut() else {
            return;
        };
        if main.appearance.imports.waiting.is_empty() {
            return;
        }
        let mut theme = main.appearance.imports.waiting.remove(0);
        if answer == Answer::Skip {
            return;
        }
        if answer == Answer::Keep {
            let installed = themes::installed(main.device());
            let Some(name) = themes::copy_name(&theme.label, &installed) else {
                let words = format!("Too many copies of \"{}\".", theme.label);
                main.say_import(words, true);
                return;
            };
            theme.id = themes::id_from_name(&name);
            theme.label = name;
        }
        match main.put_theme(&theme) {
            Ok(()) => main.say_import(format!("{} added", theme.label), false),
            Err(words) => main.say_import(words, true),
        }
        self.wear();
    }

    pub fn remove_theme(&mut self, id: &str) {
        let Some(main) = self.main_mut() else {
            return;
        };
        main.appearance.imports.removing = None;
        let gone = Value::from(id);
        let mut library = main.library();
        library.retain(|one| one.get("id") != Some(&gone));
        main.keep_library(library);
        for mode in Mode::BOTH {
            if main.device().value(themes::half(mode)) == gone {
                main.keep_preference(themes::half(mode), Value::Null);
            }
        }
        self.wear();
    }

    /// A copy of a theme, or of the app's own look, to change at will.
    pub fn duplicate_theme(&mut self, id: &str) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let source = themes::find(main.device(), id).unwrap_or_else(own_look);
        let installed = themes::installed(main.device());
        let Some(name) = themes::copy_name(&source.label, &installed) else {
            return;
        };
        let theme = Theme {
            id: themes::id_from_name(&name),
            label: name,
            ..source
        };
        main.appearance.imports.said.clear();
        match main.put_theme(&theme) {
            Ok(()) => main.say_import(format!("{} added", theme.label), false),
            Err(words) => main.say_import(words, true),
        }
    }

    /// Writes a theme's file where the person said.
    pub fn export_theme(&mut self, id: &str, path: &Path) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(mut theme) = themes::find(main.device(), id) else {
            return;
        };
        // A built-in id is taken, so the file could not be read again.
        if themes::is_reserved(&theme.id) {
            theme.id = format!("{}-copy", theme.id);
        }
        match std::fs::write(path, theme.file()) {
            Ok(()) => main.notify(Notice::success("Theme exported").lasting(2500)),
            Err(error) => main.notify(Notice::error("Theme not exported").text(error.to_string())),
        };
    }

    /// Opens the editor on an installed theme, or on a new one that starts from the app's own
    /// colours.
    pub fn edit_theme(&mut self, id: Option<&str>) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let source = id.and_then(|id| themes::find(main.device(), id));
        // A built-in theme is not changed: what is made from it is new.
        let editing = source
            .as_ref()
            .filter(|theme| main.is_taken(&theme.id))
            .map(|theme| theme.id.clone());
        self.theme_editor = Some(Editor::new(source.as_ref(), editing));
        self.wear();
    }

    pub fn close_theme_editor(&mut self) {
        if self.theme_editor.take().is_some() {
            self.wear();
        }
    }

    /// `themeEditor.toggle`: on the theme of the appearance in use.
    pub fn toggle_theme_editor(&mut self) {
        if self.theme_editor.is_some() {
            self.close_theme_editor();
            return;
        }
        // Where the appearance follows the system, the light choice speaks first.
        let mode = if self.dark == Some(true) {
            Mode::Dark
        } else {
            Mode::Light
        };
        let used = self.main().and_then(|main| {
            themes::chosen(main.device(), mode)
                .or_else(|| themes::chosen(main.device(), mode.other()))
        });
        self.edit_theme(used.as_ref().map(|theme| theme.id.as_str()));
    }

    pub fn theme_editor_mode(&mut self, mode: Mode) {
        if let Some(editor) = self.theme_editor.as_mut()
            && editor.has(mode)
        {
            editor.picked = Some(mode);
            self.wear();
        }
    }

    pub fn theme_editor_advanced(&mut self) {
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.advanced = !editor.advanced;
            for mode in Mode::BOTH {
                editor.fill(mode, None);
            }
        }
    }

    /// The field a theme's file is pasted into.
    pub fn theme_paste_field(&mut self) -> &mut TextEdit {
        match &mut self.screen {
            Screen::Main(main) => main.theme_paste(),
            Screen::Pairing(_) => &mut self.nowhere,
        }
    }

    /// The name's field of the editor.
    pub fn theme_name(&mut self) -> &mut TextEdit {
        match self.theme_editor.as_mut() {
            Some(editor) => &mut editor.name,
            None => &mut self.nowhere,
        }
    }

    /// A colour's field of the editor.
    pub fn theme_color(&mut self, mode: Mode, role: &'static str) -> &mut TextEdit {
        match self.theme_editor.as_mut() {
            Some(editor) => editor.field_mut(mode, role),
            None => &mut self.nowhere,
        }
    }

    /// A colour's field was typed in.
    pub fn theme_color_typed(&mut self, mode: Mode, role: &str) {
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.typed(mode, role);
            self.wear();
        }
    }

    /// Keeps the draft; a new theme gets the colours of `mode`.
    pub fn save_theme(&mut self, mode: Mode) {
        let Some(editor) = self.theme_editor.as_ref() else {
            return;
        };
        let name = editor.name.text.trim().to_owned();
        let (editing, advanced) = (editor.editing.clone(), editor.advanced);
        let colors = editor.colors.clone();
        let modes = editor.modes.clone();
        let saved = self
            .main_mut()
            .map(|main| main.save_theme(&name, editing.as_deref(), mode, &modes, &colors));
        match saved {
            Some(Ok(mut theme)) => {
                theme.managed = !advanced;
                let Some(main) = self.main_mut() else {
                    return;
                };
                if let Err(words) = main.put_theme(&theme) {
                    self.theme_problem(words);
                    return;
                }
                self.theme_editor = None;
                self.choose_theme(&theme.id);
            }
            Some(Err(words)) => self.theme_problem(words),
            None => {}
        }
    }

    fn theme_problem(&mut self, words: String) {
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.problem = Some(words);
        }
    }
}

/// What a person answers to an import whose id is taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Replace,
    Keep,
    Skip,
}

/// The app's own look as a theme.
pub(crate) fn own_look() -> Theme {
    Theme {
        id: "t3-code".to_owned(),
        label: "T3 Code".to_owned(),
        appearance: Mode::Light,
        colors: themes::stock(Mode::Light),
        variant: Some(themes::stock(Mode::Dark)),
        managed: false,
    }
}

impl Main {
    /// The theme the editor's state comes to, or why it cannot be saved.
    fn save_theme(
        &self,
        name: &str,
        editing: Option<&str>,
        mode: Mode,
        modes: &[Mode],
        colors: &[Colors; 2],
    ) -> Result<Theme, String> {
        if !themes::is_label(name) {
            return Err("Themes need a name (48 characters or fewer).".to_owned());
        }
        let installed = themes::installed(self.device());
        let id = themes::id_from_name(name);
        let same = installed.iter().find(|one| {
            Some(one.id.as_str()) != editing
                && (one.id == id || one.label.to_lowercase() == name.to_lowercase())
        });
        if let Some(editing) = editing {
            if same.is_some() {
                return Err(format!("A theme named \"{name}\" is already installed."));
            }
            let held = installed.iter().find(|one| one.id == editing);
            let Some(held) = held else {
                return Err(format!("The theme \"{name}\" is not installed."));
            };
            return Ok(Theme {
                id: held.id.clone(),
                label: name.to_owned(),
                appearance: held.appearance,
                colors: colors[at(held.appearance)].clone(),
                variant: modes
                    .contains(&held.appearance.other())
                    .then(|| colors[at(held.appearance.other())].clone()),
                managed: false,
            });
        }
        // A theme of the same name gets the appearance it lacks.
        if let Some(held) = same {
            if held.colors(mode).is_some() {
                let which = mode.name();
                return Err(format!(
                    "\"{}\" already has a {which} palette. Pick another name.",
                    held.label
                ));
            }
            return Ok(Theme {
                variant: Some(colors[at(mode)].clone()),
                ..held.clone()
            });
        }
        if themes::is_reserved(&id) {
            return Err(format!("The theme id \"{id}\" is reserved."));
        }
        Ok(Theme {
            id,
            label: name.to_owned(),
            appearance: mode,
            colors: colors[at(mode)].clone(),
            variant: None,
            managed: false,
        })
    }
}
