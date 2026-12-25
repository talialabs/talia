//! The layout as it is saved, in the web app's words, and reading it again.

use serde_json::{Map, Value, json};

use super::*;

impl ThreadRef {
    fn json(&self) -> Value {
        json!({"environmentId": self.environment, "threadId": self.thread})
    }

    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            environment: value.get("environmentId")?.as_str()?.to_owned(),
            thread: value.get("threadId")?.as_str()?.to_owned(),
        })
    }
}

impl Target {
    fn json(&self) -> Value {
        match self {
            Self::Draft(draft) => json!({"kind": "draft", "draftId": draft}),
            Self::Thread(thread) => json!({"kind": "server", "threadRef": thread.json()}),
        }
    }

    fn read(value: &Value) -> Option<Self> {
        match value.get("kind")?.as_str()? {
            "draft" => Some(Self::Draft(value.get("draftId")?.as_str()?.to_owned())),
            "server" => ThreadRef::read(value.get("threadRef")?).map(Self::Thread),
            _ => None,
        }
    }
}

impl Content {
    pub(super) fn json(&self) -> Value {
        match self {
            Self::Chat(target) => json!({"kind": "chat", "target": target.json()}),
            Self::Page { kind, href, thread } => {
                let mut page = Map::new();
                page.insert("kind".to_owned(), json!(kind.name()));
                page.extend(href.iter().map(|href| ("href".to_owned(), json!(href))));
                let thread = thread.iter();
                page.extend(thread.map(|thread| ("threadRef".to_owned(), thread.json())));
                Value::Object(page)
            }
            Self::Launcher { id, context } => {
                let context = context.as_ref().map(Target::json);
                json!({"kind": "launcher", "id": id, "context": context})
            }
            Self::Surface { thread, surface } => {
                json!({"kind": "surface", "threadRef": thread.json(), "surfaceId": surface})
            }
        }
    }

    /// None for what cannot be read, such as a tab of a later version.
    pub(super) fn read(value: &Value, ids: Ids) -> Option<Self> {
        let kind = value.get("kind")?.as_str()?;
        if let Some(kind) = PageKind::ALL.into_iter().find(|page| page.name() == kind) {
            let href = value.get("href").map(Value::as_str);
            if href.is_some_and(|href| !href.is_some_and(|href| is_href_of(kind, href))) {
                return None;
            }
            // These two were tabs once.
            if matches!(kind, PageKind::Settings | PageKind::Usage) {
                return Some(Self::launcher(None, ids));
            }
            let href = href.flatten().map(str::to_owned);
            let thread = value.get("threadRef").and_then(ThreadRef::read);
            return Some(Self::Page { kind, href, thread });
        }
        let thread = || ThreadRef::read(value.get("threadRef")?);
        match kind {
            "chat" => Target::read(value.get("target")?).map(Self::Chat),
            "launcher" => Some(Self::Launcher {
                id: value.get("id")?.as_str()?.to_owned(),
                context: match value.get("context")? {
                    Value::Null => None,
                    context => Some(Target::read(context)?),
                },
            }),
            "surface" => Some(Self::Surface {
                surface: value.get("surfaceId")?.as_str()?.to_owned(),
                thread: thread()?,
            }),
            // Saved before surfaces were tabs of their own.
            "panel" | "terminal" => {
                value.get("ownerTabId")?.as_str()?;
                let surface = if kind == "panel" { OLD_PANEL } else { TERMINAL };
                Some(Self::Surface {
                    surface: surface.to_owned(),
                    thread: thread()?,
                })
            }
            _ => None,
        }
    }
}

fn is_href_of(kind: PageKind, href: &str) -> bool {
    let path = href.split(['?', '#']).next().unwrap_or_default();
    match kind {
        PageKind::Settings => path.starts_with("/settings/"),
        _ => path.strip_prefix('/') == Some(kind.name()),
    }
}

/// A string, or null where there must at least be that.
fn name(value: &Value, field: &str) -> Option<Option<String>> {
    match value.get(field)? {
        Value::Null => Some(None),
        Value::String(text) => Some(Some(text.clone())),
        _ => None,
    }
}

fn list<T>(value: &Value, field: &str, read: impl FnMut(&Value) -> Option<T>) -> Option<Vec<T>> {
    value.get(field)?.as_array()?.iter().map(read).collect()
}

fn positive(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|number| *number > 0.0)
}

impl Tab {
    fn json(&self) -> Value {
        let mut tab = Map::new();
        tab.insert("id".to_owned(), json!(self.id));
        tab.insert("content".to_owned(), self.content.json());
        match &self.hold {
            Hold::Kept => {}
            Hold::Ghost => drop(tab.insert("ghostOf".to_owned(), Value::Null)),
            Hold::GhostOf(thread) => drop(tab.insert("ghostOf".to_owned(), thread.json())),
        }
        Value::Object(tab)
    }

    fn read(value: &Value, ids: Ids) -> Option<Self> {
        Some(Self {
            id: value.get("id")?.as_str()?.to_owned(),
            content: Content::read(value.get("content")?, ids)?,
            hold: match value.get("ghostOf") {
                Some(Value::Null) => Hold::Ghost,
                Some(thread) => ThreadRef::read(thread).map_or(Hold::Kept, Hold::GhostOf),
                None => Hold::Kept,
            },
        })
    }
}

impl Pane {
    fn read(value: &Value, ids: Ids) -> Option<Self> {
        Some(Self {
            id: value.get("id")?.as_str()?.to_owned(),
            size: positive(value.get("size")).filter(|size| *size <= 1.0)?,
            active: name(value, "activeTabId")?,
            // One that cannot be read takes none of the others along.
            tabs: { value.get("tabs")?.as_array()?.iter() }
                .filter_map(|tab| Tab::read(tab, ids))
                .collect(),
        })
    }
}

impl Column {
    fn read(value: &Value, ids: Ids) -> Option<Self> {
        Some(Self {
            id: value.get("id")?.as_str()?.to_owned(),
            width: positive(value.get("width"))?,
            panes: list(value, "panes", |pane| Pane::read(pane, ids))?,
        })
    }
}

impl Workspace {
    fn read(value: &Value, ids: Ids) -> Option<Self> {
        Some(Self {
            id: value.get("id")?.as_str()?.to_owned(),
            name: name(value, "name")?,
            focused: name(value, "focusedPaneId")?,
            columns: list(value, "columns", |column| Column::read(column, ids))?,
            camera: positive(value.get("cameraWidth")),
            panel: { value.get("panelPaneId") }.and_then(|id| id.as_str().map(str::to_owned)),
        })
    }
}

impl Layout {
    /// As the web app saves it.
    #[must_use]
    pub fn json(&self) -> Value {
        let pane = |pane: &Pane| {
            let tabs: Vec<Value> = pane.tabs.iter().map(Tab::json).collect();
            json!({"id": pane.id, "tabs": tabs, "activeTabId": pane.active, "size": pane.size})
        };
        let column = |column: &Column| {
            let panes: Vec<Value> = column.panes.iter().map(pane).collect();
            json!({"id": column.id, "panes": panes, "width": column.width})
        };
        let workspace = |one: &Workspace| {
            let columns: Vec<Value> = one.columns.iter().map(column).collect();
            let mut kept = json!({
                "id": one.id, "name": one.name, "columns": columns,
                "focusedPaneId": one.focused, "cameraWidth": one.camera,
            });
            if let Some(panel) = &one.panel {
                kept["panelPaneId"] = json!(panel);
            }
            kept
        };
        let workspaces: Vec<Value> = self.workspaces.iter().map(workspace).collect();
        json!({"workspaces": workspaces, "focusedWorkspaceId": self.focused})
    }

    /// A saved layout, or a new one when it cannot be read (`decodePersistedLayoutState`). Unlike
    /// upstream, only the tabs that cannot be read are left out, as long as there are others.
    pub fn read(value: &Value, ids: Ids) -> Self {
        let read = |ids: Ids| {
            let layout = Self {
                workspaces: list(value, "workspaces", |one| Workspace::read(one, ids))?,
                focused: value.get("focusedWorkspaceId")?.as_str()?.to_owned(),
            };
            let tabs = value.pointer("/workspaces/0/columns/0/panes/0/tabs");
            let lost = tabs.is_some_and(|tabs| tabs != &json!([]));
            (!lost || layout.tabs().next().is_some()).then_some(layout)
        };
        match read(ids) {
            Some(mut layout) => {
                layout.normalize(ids);
                layout
            }
            None => Self::new(ids),
        }
    }
}
