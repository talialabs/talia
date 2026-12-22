//! `HomeWidgetService`: the rows of `home_widgets`, as upstream reads and
//! writes them.
//!
//! What is stored and sent goes through upstream's schemas (`talia-schema`):
//! reading leaves out the elements a newer server wrote, writing and the
//! phone's taps refuse them.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use talia_app::Need;
use talia_contracts_rpc::HomeWidgetApplyEditsInput;
use talia_kernel::Env;
use talia_prims::DateTimeUtc;
use talia_store::rusqlite::{self, Row, params};
use talia_store::{FromRow, Query as _, Store};
use tokio::sync::watch;

/// Enough for any real Home Screen; stops a looping agent from filling the
/// table.
const MAX_HOME_WIDGETS: i64 = 50;

const COLUMNS: &str = "widget_id, title, elements_json, thread_id, created_at, updated_at";

/// `HomeWidgetError`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct WidgetError {
    pub message: String,
    pub widget_id: Option<String>,
}

impl WidgetError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            widget_id: None,
        }
    }

    fn of(id: &str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            widget_id: Some(id.to_owned()),
        }
    }

    /// The error as the RPC sends it. Upstream also sends the SQL or decoding
    /// error as `cause`, which talia only logs.
    #[must_use]
    pub fn wire(&self) -> Value {
        let mut wire = Map::new();
        wire.insert("_tag".into(), "HomeWidgetError".into());
        wire.insert("message".into(), self.message.as_str().into());
        if let Some(id) = &self.widget_id {
            wire.insert("widgetId".into(), id.as_str().into());
        }
        wire.into()
    }
}

/// What can end a transaction.
#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Widget(#[from] WidgetError),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error("a stored widget is unreadable: {0}")]
    Unreadable(String),
}

impl Failure {
    /// The refusal as it is, and anything else under `message`.
    fn told(self, id: Option<&str>, message: &str) -> WidgetError {
        match self {
            Self::Widget(error) => error,
            error => {
                tracing::warn!(?id, %error, "{message}");
                WidgetError {
                    message: message.to_owned(),
                    widget_id: id.map(str::to_owned),
                }
            }
        }
    }
}

struct Stored {
    id: String,
    title: String,
    elements: String,
    thread_id: Option<String>,
    created_at: String,
    updated_at: String,
}

impl FromRow for Stored {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            title: row.get(1)?,
            elements: row.get(2)?,
            thread_id: row.get(3)?,
            created_at: row.get(4)?,
            updated_at: row.get(5)?,
        })
    }
}

/// `toWidget`.
fn widget(row: Stored, elements: Vec<Value>) -> Value {
    let mut widget = Map::new();
    widget.insert("id".into(), row.id.into());
    widget.insert("title".into(), row.title.into());
    widget.insert("elements".into(), elements.into());
    if let Some(thread_id) = row.thread_id {
        widget.insert("threadId".into(), thread_id.into());
    }
    widget.insert("createdAt".into(), row.created_at.into());
    widget.insert("updatedAt".into(), row.updated_at.into());
    widget.into()
}

fn schema(name: &str) -> Result<talia_schema::Schema, Failure> {
    talia_schema::schema(name).ok_or_else(|| Failure::Unreadable(format!("no schema {name}")))
}

/// What upstream's decoder and then its encoder make of `value`.
fn normalised(schema: &talia_schema::Schema, value: &Value) -> Result<Value, Failure> {
    schema
        .decode(value)
        .and_then(|decoded| schema.encode(&decoded))
        .map_err(|error| Failure::Unreadable(error.to_string()))
}

fn parsed(text: &str) -> Result<Value, Failure> {
    talia_json::from_str(text).map_err(|error| Failure::Unreadable(error.to_string()))
}

/// The elements of a stored list that can be read: upstream's
/// `ForwardCompatibleArray`.
fn readable(elements: &str) -> Result<Vec<Value>, Failure> {
    let element = schema("HomeWidgetElement")?;
    let Value::Array(items) = parsed(elements)? else {
        return Err(Failure::Unreadable("elements are not a list".into()));
    };
    Ok(items
        .iter()
        .filter_map(|item| normalised(&element, item).ok())
        .collect())
}

/// `HomeWidgetContent`, every element of it readable.
fn content(title: &Value, elements: Value) -> Result<Value, Failure> {
    normalised(
        &schema("HomeWidgetContent")?,
        &json!({ "title": title, "elements": elements }),
    )
}

fn strict(elements: &str) -> Result<Vec<Value>, Failure> {
    // The stored title has no rules of its own.
    let content = content(&Value::from("stored"), parsed(elements)?)?;
    match content.get("elements") {
        Some(Value::Array(items)) => Ok(items.clone()),
        _ => Err(Failure::Unreadable("elements are not a list".into())),
    }
}

fn written(elements: &[Value]) -> Result<String, Failure> {
    talia_json::to_string(&elements).map_err(|error| Failure::Unreadable(error.to_string()))
}

fn is_prompt_button(element: &Value) -> bool {
    element["type"] == "button" && element["action"]["type"] == "prompt"
}

fn has_prompt_button(elements: &[Value]) -> bool {
    elements.iter().any(|element| {
        is_prompt_button(element)
            || (element["type"] == "row"
                && element["items"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(is_prompt_button)))
    })
}

/// Applies each tap whose element (and list item) still has the label (or text)
/// it was made on; of two for one place, the later one.
fn apply_phone_edits(elements: &mut [Value], input: &HomeWidgetApplyEditsInput) -> i64 {
    let mut applied = 0;
    for (index, element) in (0_i64..).zip(elements.iter_mut()) {
        if element["type"] == "list" && element["toggleable"] == true {
            let Some(items) = element.get_mut("items").and_then(Value::as_array_mut) else {
                continue;
            };
            for (item_index, item) in (0_i64..).zip(items.iter_mut()) {
                let edit = input.items.iter().rev().find(|edit| {
                    edit.element == index
                        && edit.item == item_index
                        && item["text"] == edit.text.as_str()
                });
                let (Some(edit), Some(item)) = (edit, item.as_object_mut()) else {
                    continue;
                };
                applied += 1;
                item.insert("done".into(), edit.done.into());
            }
        } else if element["type"] == "counter" {
            let edit = input
                .counters
                .iter()
                .rev()
                .find(|edit| edit.element == index && element["label"] == edit.label.as_str());
            let (Some(edit), Some(counter)) = (edit, element.as_object_mut()) else {
                continue;
            };
            applied += 1;
            counter.insert("value".into(), edit.value.into());
        }
    }
    applied
}

/// `updated_at` is the widget's version, so every change must move it forward.
fn next_updated_at(previous: Option<&str>, now: &str) -> Result<String, Failure> {
    match previous {
        Some(previous) if now <= previous => DateTimeUtc::parse(previous)
            .and_then(|previous| previous.checked_add_millis(1))
            .map(DateTimeUtc::format_iso)
            .ok_or_else(|| Failure::Unreadable(format!("{previous} is not a time"))),
        _ => Ok(now.to_owned()),
    }
}

#[derive(Clone)]
pub struct Widgets {
    store: Need<Store>,
    env: Need<Env>,
    changes: Arc<watch::Sender<()>>,
}

impl Widgets {
    #[must_use]
    pub fn new(store: Need<Store>, env: Need<Env>) -> Self {
        Self {
            store,
            env,
            changes: Arc::new(watch::Sender::new(())),
        }
    }

    /// Marked after every change. Changes that come faster than they are read
    /// count once, since the whole list is read again anyway.
    #[must_use]
    pub fn changes(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }

    /// The widgets, the one changed last first.
    ///
    /// # Errors
    ///
    /// When the table cannot be read, or a row of it is not a widget's.
    pub async fn list(&self) -> Result<Vec<Value>, WidgetError> {
        let rows = self
            .store
            .get()
            .read(|conn| -> Result<Vec<Stored>, Failure> {
                Ok(conn.all(
                    &format!("SELECT {COLUMNS} FROM home_widgets ORDER BY updated_at DESC"),
                    [],
                )?)
            })
            .await
            .map_err(|error| error.told(None, "Could not read Home Screen widgets."))?;
        rows.into_iter()
            .map(|row| {
                let elements = readable(&row.elements)?;
                Ok(widget(row, elements))
            })
            .collect::<Result<_, Failure>>()
            .map_err(|error| error.told(None, "Stored Home Screen widgets are unreadable."))
    }

    /// Creates the widget without an `id`, otherwise replaces that widget's
    /// content (`content`: a `HomeWidgetContent`). `thread_id` is the thread
    /// that writes it.
    ///
    /// # Errors
    ///
    /// When the content is not a widget's, no widget has the id, there are too
    /// many already, or a prompt button has no thread to send to.
    pub async fn set(
        &self,
        id: Option<String>,
        input: Value,
        thread_id: Option<String>,
    ) -> Result<Value, WidgetError> {
        let invalid = |error: Failure| {
            tracing::debug!(%error, "refused widget content");
            WidgetError::new("Widget content is invalid.")
        };
        let valid = content(&input["title"], input["elements"].clone()).map_err(invalid)?;
        let (Some(title), Some(elements)) = (valid["title"].as_str(), valid["elements"].as_array())
        else {
            return Err(WidgetError::new("Widget content is invalid."));
        };
        let title = title.to_owned();
        let elements_json = written(elements).map_err(invalid)?;
        let needs_thread = has_prompt_button(elements);
        let env = Arc::clone(self.env.get());
        let now = env.now().to_string();
        let changes = Arc::clone(&self.changes);
        let target = id.clone();
        self.store
            .get()
            .write(move |tx| -> Result<Value, Failure> {
                if needs_thread && thread_id.is_none() {
                    let existing: Option<Stored> = match &target {
                        Some(id) => tx.first(
                            &format!("SELECT {COLUMNS} FROM home_widgets WHERE widget_id = ?"),
                            [id],
                        )?,
                        None => None,
                    };
                    if existing.and_then(|row| row.thread_id).is_none() {
                        return Err(WidgetError::new(
                            "A prompt button sends to the thread that set the widget. Set it from a thread, or use another action.",
                        )
                        .into());
                    }
                }
                let saved: Stored = if let Some(id) = &target {
                    let previous: Option<Stored> = tx.first(
                        &format!("SELECT {COLUMNS} FROM home_widgets WHERE widget_id = ?"),
                        [id],
                    )?;
                    let updated_at = next_updated_at(
                        previous.as_ref().map(|row| row.updated_at.as_str()),
                        &now,
                    )?;
                    let updated = tx.first(
                        &format!(
                            "UPDATE home_widgets
                             SET title = ?, elements_json = ?,
                               thread_id = COALESCE(?, thread_id), updated_at = ?
                             WHERE widget_id = ?
                             RETURNING {COLUMNS}"
                        ),
                        params![title, elements_json, thread_id, updated_at, id],
                    )?;
                    updated.ok_or_else(|| {
                        WidgetError::of(
                            id,
                            format!("No Home Screen widget has id {id}. Call t3_widget_list."),
                        )
                    })?
                } else {
                    let count: i64 = tx
                        .query_row("SELECT COUNT(*) FROM home_widgets", [], |row| row.get(0))
                        .map_err(talia_store::Error::from)?;
                    if count >= MAX_HOME_WIDGETS {
                        return Err(WidgetError::new(format!(
                            "There are already {MAX_HOME_WIDGETS} Home Screen widgets. Update or delete one."
                        ))
                        .into());
                    }
                    let created = format!("home-widget:{}", env.uuids.v4());
                    let inserted = tx.first(
                        &format!(
                            "INSERT INTO home_widgets ({COLUMNS}) VALUES (?, ?, ?, ?, ?, ?)
                             RETURNING {COLUMNS}"
                        ),
                        params![created, title, elements_json, thread_id, now, now],
                    )?;
                    inserted.ok_or_else(|| Failure::Unreadable("nothing was inserted".into()))?
                };
                let elements = strict(&saved.elements)?;
                tx.after_commit(move || {
                    changes.send_replace(());
                });
                Ok(widget(saved, elements))
            })
            .await
            .map_err(|error| error.told(None, "Could not save the Home Screen widget."))
    }

    /// `{id}`.
    ///
    /// # Errors
    ///
    /// When no widget has the id, or it cannot be deleted.
    pub async fn delete(&self, id: String) -> Result<Value, WidgetError> {
        let changes = Arc::clone(&self.changes);
        let target = id.clone();
        self.store
            .get()
            .write(move |tx| -> Result<Value, Failure> {
                let deleted = tx.run("DELETE FROM home_widgets WHERE widget_id = ?", [&target])?;
                if deleted == 0 {
                    return Err(WidgetError::of(
                        &target,
                        format!("No Home Screen widget has id {target}."),
                    )
                    .into());
                }
                tx.after_commit(move || {
                    changes.send_replace(());
                });
                Ok(json!({ "id": target }))
            })
            .await
            .map_err(|error| error.told(Some(&id), "Could not delete the Home Screen widget."))
    }

    /// Keeps the phone's toggles and counters whose elements an agent has not
    /// moved since: `{applied, updatedAt?}`.
    ///
    /// # Errors
    ///
    /// When the widget cannot be read whole or written.
    pub async fn apply_edits(
        &self,
        input: HomeWidgetApplyEditsInput,
    ) -> Result<Value, WidgetError> {
        let now = self.env.get().now().to_string();
        let changes = Arc::clone(&self.changes);
        let id = input.id.as_str().to_owned();
        let target = id.clone();
        self.store
            .get()
            .write(move |tx| -> Result<Value, Failure> {
                let nothing = || json!({ "applied": 0 });
                let row: Option<Stored> = tx.first(
                    &format!("SELECT {COLUMNS} FROM home_widgets WHERE widget_id = ?"),
                    [&target],
                )?;
                let Some(row) = row else {
                    return Ok(nothing());
                };
                let mut elements = strict(&row.elements)?;
                let applied = apply_phone_edits(&mut elements, &input);
                if applied == 0 {
                    return Ok(nothing());
                }
                let updated_at = next_updated_at(Some(&row.updated_at), &now)?;
                tx.run(
                    "UPDATE home_widgets SET elements_json = ?, updated_at = ? WHERE widget_id = ?",
                    params![written(&elements)?, updated_at, target],
                )?;
                tx.after_commit(move || {
                    changes.send_replace(());
                });
                Ok(json!({ "applied": applied, "updatedAt": updated_at }))
            })
            .await
            .map_err(|error| error.told(Some(&id), "Could not save the widget's changes."))
    }
}
