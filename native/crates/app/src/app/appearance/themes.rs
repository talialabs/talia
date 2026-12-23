//! Themes: choosing, importing, keeping and editing them. What is installed is kept with the other
//! settings of this device (`themePalette.ts` keeps it in the browser).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::themes::{self, Colors, Mode, Theme, color};

use super::theme_search::Search;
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

/// What a role is painted in while its uses are pointed out.

/// The outlined uses of a role.
pub struct Uses {
    pub role: &'static str,
    pub name: &'static str,
    /// Left, top, width and height in the window.
    pub rects: Vec<[f32; 4]>,
}

/// The theme that is being made or changed; the app wears its colours while it is.
pub struct Editor {
    /// The installed theme that is changed; none makes a new one.
    pub editing: Option<String>,
    pub name: TextEdit,
    /// What narrows the colours of the advanced list.
    pub filter: TextEdit,
    /// The appearance that was picked; until then the one on the screen.
    pub picked: Option<Mode>,
    pub advanced: bool,
    /// Only the editor's head is shown, so that the app behind it can be seen.
    pub minimized: bool,
    /// Colours worn for one frame, to find what a role paints (`theme_inspect.rs`).
    probe: Option<[Colors; 2]>,
    /// The role whose uses are outlined, and where they are.
    pub uses: Option<Uses>,
    /// A press on the app names the colour of what is under it.
    pub picking: bool,
    /// Light and dark.
    pub colors: [Colors; 2],
    /// The appearances the changed theme has, and the name it had.
    modes: Vec<Mode>,
    label: String,
    /// The installed themes other than the changed one.
    others: Vec<Theme>,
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
    fn new(source: Option<&Theme>, editing: Option<String>, mut others: Vec<Theme>) -> Self {
        let mut colors = Mode::BOTH.map(themes::stock);
        let mut modes = Vec::new();
        for one in Mode::BOTH {
            if let Some(held) = source.and_then(|theme| theme.colors(one)) {
                colors[at(one)] = held.clone();
                modes.push(one);
            }
        }
        let held = source.filter(|_| editing.is_some());
        let label = held.map_or_else(String::new, |theme| theme.label.clone());
        others.retain(|one| Some(one.id.as_str()) != editing.as_deref());
        let mut editor = Self {
            name: TextEdit::new(label.as_str()),
            label,
            others,
            editing,
            filter: TextEdit::new(""),
            picked: None,
            // A theme not made from two colours keeps the colours it has.
            advanced: source.is_some_and(|theme| !theme.managed),
            minimized: false,
            probe: None,
            uses: None,
            picking: false,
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

    /// The installed theme, other than the changed one, whose name this theme has.
    fn namesake(&self) -> Option<&Theme> {
        same_name(&self.others, self.name.text.trim(), None)
    }

    /// Whether an appearance can be edited: a theme that is changed has the ones it has, and a
    /// new one with a taken name those that theme lacks.
    pub fn has(&self, mode: Mode) -> bool {
        if self.editing.is_some() {
            return self.modes.contains(&mode);
        }
        self.namesake()
            .is_none_or(|held| held.colors(mode).is_none())
    }

    /// Why an appearance cannot be picked, if one cannot.
    pub fn locked(&self) -> Option<String> {
        let mode = Mode::BOTH.into_iter().find(|one| !self.has(*one))?;
        let which = mode.name();
        if self.editing.is_some() {
            return Some(format!(
                "“{}” has no {which} palette. Create a theme with the same name to add one.",
                self.label
            ));
        }
        let held = &self.namesake()?.label;
        Some(if self.has(mode.other()) {
            format!("“{held}” already has a {which} palette.")
        } else {
            format!("“{held}” already has light and dark palettes. Pick another name.")
        })
    }

    /// The appearance whose colours are shown, where `screen` is the one on the screen.
    pub fn mode(&self, screen: Mode) -> Mode {
        let mode = self.picked.unwrap_or(screen);
        if !self.has(mode) && self.has(mode.other()) {
            mode.other()
        } else {
            mode
        }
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
        let mut modes = Mode::BOTH.into_iter();
        let only = modes.find(|one| self.has(*one) && !self.has(one.other()));
        let colors = self.probe.as_ref().unwrap_or(&self.colors);
        (colors, only.or(self.picked))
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
        // The colour that is typed is to be seen, not the one that points out.
        self.uses = None;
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

/// The dialog "Add a theme" while it is open.
#[derive(Default)]
pub struct Adding {
    /// The field with the theme's text.
    pub paste: TextEdit,
    /// The name of the file whose text is in the field.
    pub file: Option<String>,
    /// What the field's text reads as, for the dialog to show how it looks.
    pub read: Option<Theme>,
    /// Why the last attempt added nothing, or not everything.
    pub error: Option<String>,
    /// Themes whose ids are taken, until the person says which stays.
    pub conflicts: Vec<Theme>,
    conflicts_file: Option<String>,
    /// "Search community themes" is shown in place of the file and the text.
    pub search: Option<Search>,
}

#[derive(Default)]
pub struct Imports {
    pub adding: Option<Adding>,
    /// Whose removal is asked about.
    pub removing: Option<String>,
    /// The themes of a package of which some are to be removed.
    pub bulk: Option<Bulk>,
}

/// "Remove themes from …": the installed themes of one package, and those that are ticked.
pub struct Bulk {
    pub package: String,
    /// The id and the name of each.
    pub themes: Vec<(String, String)>,
    pub ticked: BTreeSet<String>,
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// The text of a theme file from disk, read only as far as one may be long.
fn read(path: &Path) -> Result<String, String> {
    let unread = || "Could not read that file. Paste the JSON below instead.".to_owned();
    let about = std::fs::metadata(path).map_err(|_| unread())?;
    // A folder has no text, and a pipe or a device never ends.
    if !about.is_file() {
        return Err(unread());
    }
    if let Some(words) = themes::oversized(about.len()) {
        return Err(words);
    }
    let file = std::fs::File::open(path).map_err(|_| unread())?;
    let mut bytes = Vec::new();
    let most = u64::try_from(themes::LARGEST_FILE).unwrap_or(u64::MAX);
    file.take(most + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unread())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

impl Main {
    /// The installed themes as they are kept, also what of them this build does not read.
    pub(super) fn library(&self) -> Vec<Value> {
        let held = self.device().value(themes::LIBRARY);
        held.as_array().cloned().unwrap_or_default()
    }

    pub(super) fn keep_library(&mut self, library: Vec<Value>) {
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

    /// Says which themes were added or updated.
    pub(super) fn say_themes(&mut self, labels: &[String], updated: bool) {
        let done = if updated { "updated" } else { "added" };
        let title = match labels {
            [] => return,
            [one] => format!("{one} {done}"),
            many => format!("{} themes {done}", many.len()),
        };
        self.notify(Notice::success(title).text(labels.join(", ")));
    }

    /// Reads and installs several files at once. Ones whose id is taken wait for an answer.
    fn add_theme_files(&mut self, paths: &[PathBuf]) {
        let mut failures = Vec::new();
        if paths.len() > themes::MOST_THEMES {
            let most = themes::MOST_THEMES;
            failures.push(format!("Only the first {most} files were read."));
        }
        let mut parsed = Vec::new();
        for path in paths.iter().take(themes::MOST_THEMES) {
            let name = file_name(path);
            let theme = read(path)
                .and_then(|text| themes::parse_import(&text).map_err(|refused| refused.0));
            match theme {
                Ok(theme) => parsed.push((theme, Some(name))),
                Err(words) => failures.push(format!("{name}: {words}")),
            }
        }
        let paired = themes::paired(themes::unclashed(parsed));
        let paired = paired.into_iter().map(|theme| (theme, None)).collect();
        let (mut added, mut conflicts) = (Vec::new(), Vec::new());
        for theme in themes::unclashed(paired) {
            if self.is_taken(&theme.id) {
                conflicts.push(theme);
                continue;
            }
            match self.put_theme(&theme) {
                Ok(()) => added.push(theme.label),
                Err(words) => failures.push(format!("{}: {words}", theme.label)),
            }
        }
        self.say_themes(&added, false);
        let close = conflicts.is_empty() && failures.is_empty() && !added.is_empty();
        if let Some(adding) = self.appearance.imports.adding.as_mut() {
            adding.error = (!failures.is_empty()).then(|| failures.join("; "));
            adding.conflicts_file = None;
            adding.conflicts = conflicts;
        }
        if close {
            self.appearance.imports.adding = None;
        }
    }
}

impl App {
    /// Sets the looks anew, after a theme changed.
    pub(super) fn wear(&mut self) {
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

    /// "Add theme": opens the dialog that takes a theme's file or its text.
    pub fn add_theme(&mut self) {
        if let Some(main) = self.main_mut() {
            main.appearance.imports.adding = Some(Adding::default());
        }
    }

    pub fn close_add_theme(&mut self) {
        if let Some(main) = self.main_mut() {
            main.appearance.imports.adding = None;
        }
    }

    fn adding(&mut self) -> Option<&mut Adding> {
        self.main_mut()?.appearance.imports.adding.as_mut()
    }

    /// The text of the dialog was changed. One that is too long to read is not kept.
    pub fn theme_paste_typed(&mut self) {
        if let Some(adding) = self.adding() {
            let length = u64::try_from(adding.paste.text.len()).unwrap_or(u64::MAX);
            adding.error = themes::oversized(length);
            if adding.error.is_some() {
                adding.paste.replace_text(String::new());
                adding.file = None;
            }
            adding.read = themes::parse_import(&adding.paste.text).ok();
        }
    }

    /// Theme files that were chosen or dropped. One is put into the field, to be looked at and
    /// added; several are added at once.
    pub fn import_theme_files(&mut self, paths: &[PathBuf]) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(adding) = main.appearance.imports.adding.as_mut() else {
            return;
        };
        match paths {
            [] => {}
            [path] => match read(path) {
                Ok(text) => {
                    adding.read = themes::parse_import(&text).ok();
                    adding.paste.replace_text(text);
                    adding.file = Some(file_name(path));
                    adding.error = None;
                    adding.conflicts.clear();
                }
                Err(words) => adding.error = Some(words),
            },
            _ => main.add_theme_files(paths),
        }
        self.wear();
    }

    /// "Add theme" of the dialog: installs the field's theme and wears it.
    pub fn import_pasted_theme(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(adding) = main.appearance.imports.adding.as_ref() else {
            return;
        };
        let parsed = themes::parse_import(&adding.paste.text);
        let file = adding.file.clone();
        let added = match parsed {
            Ok(theme) if main.is_taken(&theme.id) => {
                if let Some(adding) = main.appearance.imports.adding.as_mut() {
                    adding.error = None;
                    adding.conflicts_file = file;
                    adding.conflicts = vec![theme];
                }
                return;
            }
            Ok(theme) => main.put_theme(&theme).map(|()| theme),
            Err(refused) => Err(refused.0),
        };
        match added {
            Ok(theme) => {
                main.appearance.imports.adding = None;
                let now = match (theme.variant.is_some(), theme.appearance) {
                    (true, _) => "It's now active.",
                    (false, Mode::Light) => "It's now your light theme.",
                    (false, Mode::Dark) => "It's now your dark theme.",
                };
                let title = format!("{} added", theme.label);
                main.notify(Notice::success(title).text(now));
                self.choose_theme(&theme.id);
            }
            Err(words) => {
                if let Some(adding) = self.adding() {
                    adding.error = Some(words);
                }
            }
        }
    }

    /// Themes whose ids are taken: they replace the installed ones, or both stay.
    pub fn answer_import(&mut self, answer: Answer) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(adding) = main.appearance.imports.adding.as_mut() else {
            return;
        };
        let conflicts = std::mem::take(&mut adding.conflicts);
        let file = adding.conflicts_file.take();
        let file = file.filter(|_| conflicts.len() == 1);
        let (mut done, mut failures) = (Vec::new(), Vec::new());
        for theme in conflicts {
            let installed = themes::installed(main.device());
            let resolved = match answer {
                Answer::Update => match installed.iter().find(|one| one.id == theme.id) {
                    Some(held) => Ok(Theme {
                        collection: held.collection.clone().or(theme.collection.clone()),
                        ..theme.clone()
                    }),
                    None => Err(format!("The theme \"{}\" is not installed.", theme.label)),
                },
                Answer::Keep => themes::versioned_copy(&theme, file.as_deref(), &installed)
                    .ok_or_else(|| format!("Too many copies of \"{}\".", theme.label)),
            };
            match resolved.and_then(|one| main.put_theme(&one).map(|()| one)) {
                Ok(one) => done.push(one.label),
                Err(words) => failures.push(format!("{}: {words}", theme.label)),
            }
        }
        main.say_themes(&done, answer == Answer::Update);
        if let Some(adding) = main.appearance.imports.adding.as_mut() {
            if !failures.is_empty() {
                let earlier = adding.error.take().into_iter();
                let all: Vec<String> = earlier.chain(failures).collect();
                adding.error = Some(all.join("; "));
            } else if adding.error.is_none() {
                main.appearance.imports.adding = None;
            }
        }
        self.wear();
    }

    /// "Back": the themes that were asked about are not taken.
    pub fn back_from_theme_conflicts(&mut self) {
        if let Some(adding) = self.adding() {
            adding.conflicts.clear();
        }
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

    pub fn close_theme_removal(&mut self) {
        if let Some(main) = self.main_mut() {
            main.appearance.imports.bulk = None;
        }
    }

    /// "Remove selected": the ticked themes of a package.
    pub fn remove_ticked_themes(&mut self) {
        let bulk = self
            .main_mut()
            .and_then(|main| main.appearance.imports.bulk.take());
        for id in bulk.into_iter().flat_map(|bulk| bulk.ticked) {
            self.remove_theme(&id);
        }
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
            // Updating a package replaces every theme in it, so a copy is not of it.
            collection: None,
            ..source
        };
        match main.put_theme(&theme) {
            Ok(()) => main.say_themes(&[theme.label], false),
            Err(words) => {
                main.notify(Notice::error("Theme not copied").text(words));
            }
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
        // Written beside the file and then put in its place, so that a file that was there stays
        // whole when this does not work. A link to a file stays a link. The folder is the person's:
        // a plain `.new` there could be a file of theirs.
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        let mut beside = path.clone().into_os_string();
        beside.push(".talia-new");
        let file = theme.file();
        let written = match std::fs::write(&beside, &file) {
            // The folder takes no new file: the one of the person's choice is written as it is.
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                std::fs::write(&path, &file)
            }
            new => new
                .and_then(|()| std::fs::rename(&beside, &path))
                .inspect_err(|_| {
                    let _ = std::fs::remove_file(&beside);
                }),
        };
        match written {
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
        let others = themes::installed(main.device());
        self.theme_editor = Some(Editor::new(source.as_ref(), editing, others));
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
            editor.uses = None;
            self.wear();
        }
    }

    pub fn theme_editor_advanced(&mut self) {
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.advanced = !editor.advanced;
            editor.uses = None;
            for mode in Mode::BOTH {
                editor.fill(mode, None);
            }
        }
    }

    pub fn theme_editor_minimize(&mut self) {
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.minimized = !editor.minimized;
        }
    }

    /// Wears `probe` instead of the editor's colours, for the frame `theme_inspect.rs` reads.
    pub(crate) fn theme_editor_probe(&mut self, probe: Option<[Colors; 2]>) {
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.probe = probe;
            self.wear();
        }
    }

    /// Opens the field of a picked colour: the list narrowed to its name.
    pub(crate) fn theme_editor_show(&mut self, name: &str, advanced: bool) {
        if self
            .theme_editor
            .as_ref()
            .is_some_and(|one| one.advanced != advanced)
        {
            self.theme_editor_advanced();
        }
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.filter = TextEdit::new(if advanced { name } else { "" });
            editor.minimized = false;
        }
    }

    /// "Inspect app colors" and "Cancel inspecting app colors".
    pub fn theme_editor_inspect(&mut self) {
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.picking = !editor.picking;
            editor.uses = None;
        }
    }

    /// The field a theme's file is pasted into.
    pub fn theme_paste_field(&mut self) -> &mut TextEdit {
        match &mut self.screen {
            Screen::Main(main) => match main.appearance.imports.adding.as_mut() {
                Some(adding) => &mut adding.paste,
                None => &mut self.nowhere,
            },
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

    /// The name was typed in: a taken one decides which appearance is shown.
    pub fn theme_name_typed(&mut self) {
        if let Some(editor) = self.theme_editor.as_mut() {
            editor.problem = None;
            self.wear();
        }
    }

    /// The field that filters the editor's colours.
    pub fn theme_filter(&mut self) -> &mut TextEdit {
        match self.theme_editor.as_mut() {
            Some(editor) => &mut editor.filter,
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
        let Some(main) = self.main_mut() else {
            return;
        };
        let saved = main.save_theme(&name, editing.as_deref(), mode, &modes, &colors, advanced);
        let kept = saved.and_then(|saved| main.put_theme(&saved.theme).map(|()| saved));
        match kept {
            Ok(Saved { theme, retired }) => {
                self.theme_editor = None;
                let changed = editing.is_some() && retired.is_none();
                if let Some(retired) = retired {
                    self.remove_theme(&retired);
                }
                // Changing a theme does not put it on: one that is worn is drawn anew.
                if changed {
                    self.wear();
                } else {
                    self.choose_theme(&theme.id);
                }
            }
            Err(words) => self.theme_problem(words),
        }
    }

    /// What the editor's button says: it makes a theme, changes one, gives the theme of the same
    /// name the appearance it lacks, or moves the changed one into it.
    #[must_use]
    pub fn theme_save_words(&self, mode: Mode) -> String {
        let editor = self.theme_editor.as_ref();
        let held = editor.and_then(Editor::namesake);
        if editor.is_some_and(|editor| editor.editing.is_some()) {
            return held.map_or_else(
                || "Save changes".to_owned(),
                |held| format!("Merge into “{}”", held.label),
            );
        }
        match held {
            Some(held) if held.colors(mode).is_none() => match mode {
                Mode::Light => "Add light palette",
                Mode::Dark => "Add dark palette",
            },
            _ => "Create theme",
        }
        .to_owned()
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
    Update,
    Keep,
}

/// The app's own look as a theme.
pub(crate) fn own_look() -> Theme {
    Theme {
        id: "t3-code".to_owned(),
        label: "talia".to_owned(),
        appearance: Mode::Light,
        colors: themes::stock(Mode::Light),
        variant: Some(themes::stock(Mode::Dark)),
        managed: false,
        collection: None,
        css: None,
        syntax: None,
    }
}

/// The installed theme, other than `editing`, that a theme of this name would be one with.
fn same_name<'a>(installed: &'a [Theme], name: &str, editing: Option<&str>) -> Option<&'a Theme> {
    if name.is_empty() {
        return None;
    }
    let id = themes::id_from_name(name);
    installed.iter().find(|one| {
        Some(one.id.as_str()) != editing
            && (one.id == id || one.label.to_lowercase() == name.to_lowercase())
    })
}

/// What saving the editor comes to: the theme to keep, and one that went into it.
struct Saved {
    theme: Theme,
    retired: Option<String>,
}

impl Saved {
    fn new(theme: Theme) -> Self {
        Self {
            theme,
            retired: None,
        }
    }
}

/// The colours of code of `target`, with those of `moved` for the appearances it brings.
fn joined_syntax(target: &Theme, moved: &Theme, modes: &[Mode]) -> Option<Value> {
    let held = target.syntax.as_ref().and_then(Value::as_object);
    let mut syntax = held.cloned().unwrap_or_default();
    for mode in modes {
        if let Some(one) = moved.syntax.as_ref().and_then(|all| all.get(mode.name())) {
            syntax.insert(mode.name().to_owned(), one.clone());
        }
    }
    (!syntax.is_empty()).then_some(Value::Object(syntax))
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
        advanced: bool,
    ) -> Result<Saved, String> {
        if !themes::is_label(name) {
            return Err("Themes need a name (48 characters or fewer).".to_owned());
        }
        let installed = themes::installed(self.device());
        let id = themes::id_from_name(name);
        let same = same_name(&installed, name, editing);
        if let Some(editing) = editing {
            let held = installed.iter().find(|one| one.id == editing);
            let Some(held) = held else {
                return Err(format!("The theme \"{name}\" is not installed."));
            };
            // Renamed to another theme's name, it goes into that theme.
            if let Some(target) = same {
                let taken = modes.iter().find(|one| target.colors(**one).is_some());
                if let Some(taken) = taken {
                    let which = taken.name();
                    return Err(format!(
                        "“{}” already has a {which} palette. Pick another name.",
                        target.label
                    ));
                }
                if held.css.is_some() && target.css.is_some() && held.css != target.css {
                    return Err(format!(
                        "“{}” has different custom CSS. Use the same CSS or pick another name.",
                        target.label
                    ));
                }
                let brought = target.appearance.other();
                return Ok(Saved {
                    theme: Theme {
                        variant: Some(colors[at(brought)].clone()),
                        managed: target.managed && !advanced,
                        css: held.css.clone().or_else(|| target.css.clone()),
                        syntax: joined_syntax(target, held, modes),
                        ..target.clone()
                    },
                    retired: Some(held.id.clone()),
                });
            }
            return Ok(Saved::new(Theme {
                id: held.id.clone(),
                label: name.to_owned(),
                appearance: held.appearance,
                colors: colors[at(held.appearance)].clone(),
                variant: modes
                    .contains(&held.appearance.other())
                    .then(|| colors[at(held.appearance.other())].clone()),
                managed: !advanced,
                collection: held.collection.clone(),
                css: held.css.clone(),
                syntax: held.syntax.clone(),
            }));
        }
        // A theme of the same name gets the appearance it lacks.
        if let Some(held) = same {
            if held.colors(mode).is_some() {
                return Err(format!(
                    "“{}” already has light and dark palettes. Pick another name.",
                    held.label
                ));
            }
            return Ok(Saved::new(Theme {
                variant: Some(colors[at(mode)].clone()),
                managed: held.managed && !advanced,
                ..held.clone()
            }));
        }
        if themes::is_reserved(&id) {
            return Err(format!("The theme id \"{id}\" is reserved."));
        }
        Ok(Saved::new(Theme {
            id,
            label: name.to_owned(),
            appearance: mode,
            colors: colors[at(mode)].clone(),
            variant: None,
            managed: !advanced,
            collection: None,
            css: None,
            syntax: None,
        }))
    }
}
