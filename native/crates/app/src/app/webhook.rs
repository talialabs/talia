//! The webhook of a scheduled task in its dialog: its fields, its filters, and its address, which
//! can be copied and replaced.

use rune::{TextEdit, Tx};
use serde_json::json;
use talia_native_client::time::Millis;
use talia_native_client::webhook::{self, Address, MAX_FILTERS, Op, Texts};
use talia_native_client::{Call, NOT_REACHED};

use super::{App, Main};
use crate::app::notices::Notice;

/// How long the button says that it has copied.
const COPIED_FOR: Millis = 2_000;

/// A text field of the webhook. A filter's is named by its row, which keeps its number when
/// another row is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hook {
    MaxAge,
    ReplayKey,
    CoalesceKey,
    Window,
    Header,
    Prefix,
    Secret,
    Path(u64),
    Value(u64),
}

struct Row {
    key: u64,
    path: TextEdit,
    value: TextEdit,
}

pub struct Fields {
    max_age: TextEdit,
    replay_key: TextEdit,
    coalesce_key: TextEdit,
    window: TextEdit,
    header: TextEdit,
    prefix: TextEdit,
    secret: TextEdit,
    filters: Vec<Row>,
    next: u64,
    /// The question before the address is replaced.
    asked: bool,
    rotating: bool,
    /// Until when the copy button says "Copied".
    copied: Option<Millis>,
}

impl Fields {
    pub(super) fn new(texts: Texts) -> Self {
        let filters: Vec<Row> = (texts.filters.into_iter().zip(0..))
            .map(|((path, value), key)| Row {
                key,
                path: TextEdit::new(path),
                value: TextEdit::new(value),
            })
            .collect();
        Self {
            max_age: TextEdit::new(texts.max_age),
            replay_key: TextEdit::new(texts.replay_key),
            coalesce_key: TextEdit::new(texts.coalesce_key),
            window: TextEdit::new(texts.window),
            header: TextEdit::new(texts.header),
            prefix: TextEdit::new(texts.prefix),
            secret: TextEdit::new(texts.secret),
            next: filters.len() as u64,
            filters,
            asked: false,
            rotating: false,
            copied: None,
        }
    }

    pub(super) fn typed(&self) -> Texts {
        let text = |field: &TextEdit| field.text.to_string();
        Texts {
            max_age: text(&self.max_age),
            replay_key: text(&self.replay_key),
            coalesce_key: text(&self.coalesce_key),
            window: text(&self.window),
            header: text(&self.header),
            prefix: text(&self.prefix),
            secret: text(&self.secret),
            filters: (self.filters.iter())
                .map(|row| (text(&row.path), text(&row.value)))
                .collect(),
        }
    }

    pub(super) fn field(&self, field: Hook) -> Option<&TextEdit> {
        let row = |key| self.filters.iter().find(|row| row.key == key);
        Some(match field {
            Hook::MaxAge => &self.max_age,
            Hook::ReplayKey => &self.replay_key,
            Hook::CoalesceKey => &self.coalesce_key,
            Hook::Window => &self.window,
            Hook::Header => &self.header,
            Hook::Prefix => &self.prefix,
            Hook::Secret => &self.secret,
            Hook::Path(key) => &row(key)?.path,
            Hook::Value(key) => &row(key)?.value,
        })
    }

    pub(super) fn field_mut(&mut self, field: Hook) -> Option<&mut TextEdit> {
        Some(match field {
            Hook::MaxAge => &mut self.max_age,
            Hook::ReplayKey => &mut self.replay_key,
            Hook::CoalesceKey => &mut self.coalesce_key,
            Hook::Window => &mut self.window,
            Hook::Header => &mut self.header,
            Hook::Prefix => &mut self.prefix,
            Hook::Secret => &mut self.secret,
            Hook::Path(key) => &mut self.filters.iter_mut().find(|row| row.key == key)?.path,
            Hook::Value(key) => &mut self.filters.iter_mut().find(|row| row.key == key)?.value,
        })
    }

    /// The rows of the filters, in their order.
    #[must_use]
    pub fn filter_keys(&self) -> Vec<u64> {
        self.filters.iter().map(|row| row.key).collect()
    }

    #[must_use]
    pub fn asked(&self) -> bool {
        self.asked
    }

    #[must_use]
    pub fn rotating(&self) -> bool {
        self.rotating
    }

    #[must_use]
    pub fn copied(&self, now: Millis) -> bool {
        self.copied.is_some_and(|until| until > now)
    }

    pub(super) fn changes_at(&self, now: Millis) -> Option<Millis> {
        self.copied.filter(|until| *until > now)
    }
}

impl App {
    /// The answer of the clipboard to a press on the address's copy button.
    pub(crate) fn note_webhook_copied(&mut self, server: &str, done: bool) {
        let now = (self.clock)();
        self.now = now;
        let Some(main) = self.server_mut(server) else {
            return;
        };
        if !done {
            let notice = Notice::error("Failed to copy webhook URL to the clipboard.")
                .text("The system refused the clipboard.");
            main.notify(notice);
        } else if let Some(editor) = main.task_editor_mut() {
            editor.hook.copied = Some(now + COPIED_FOR);
        }
    }
}

impl Main {
    /// The address of the edited task's webhook, as the server has it now. None before the task is
    /// saved with one.
    #[must_use]
    pub fn webhook_address(&self) -> Option<Address> {
        let id = self.task_editor()?.form.editing()?;
        webhook::address(&self.scheduled_task(id)?.raw, &self.origin)
    }

    /// Whether the edited task's webhook has an address that the whole internet can call: what
    /// becomes of its requests while the machine is off is then up to Talia Connect.
    pub(super) fn webhook_is_public(&self) -> bool {
        let task = { self.task_editor() }.and_then(|editor| editor.form.editing());
        let task = task.and_then(|id| self.scheduled_task(id));
        task.is_some_and(|task| task.raw["webhook"]["url"].is_string())
    }

    /// What becomes of a request while the machine is off (`WebhookDeliveryMode`). Upstream's words
    /// end in a link, which would lose what is typed in the dialog: here they name the place.
    pub(crate) fn webhook_delivery(&self) -> Option<&'static str> {
        if !self.webhook_is_public() {
            return None;
        }
        Some(if self.webhooks_are_held()? {
            "Held for up to 24 hours while this environment is offline. You can change that in \
             Sharing & access."
        } else {
            "Forwarded live. Requests fail while this environment is offline. You can change that \
             in Sharing & access."
        })
    }

    /// Copies the address: it holds the webhook's secret, and goes nowhere else.
    pub(crate) fn copy_webhook_address(&mut self, server: String, tx: &mut Tx) {
        let Some(address) = self.webhook_address().filter(|one| one.copyable) else {
            return;
        };
        tx.copy_then(
            address.shown.reveal().to_owned(),
            move |app: &mut App, said, _| {
                app.note_webhook_copied(&server, said.is_ok());
            },
        );
    }

    pub fn add_task_filter(&mut self) {
        if let Some(editor) = self.task_editor_mut()
            && editor.hook.filters.len() < MAX_FILTERS
        {
            let key = editor.hook.next;
            editor.hook.next += 1;
            editor.hook.filters.push(Row {
                key,
                path: TextEdit::new(""),
                value: TextEdit::new(""),
            });
            editor.form.hook.ops.push(Op::Equals);
        }
    }

    pub fn remove_task_filter(&mut self, key: u64) {
        if let Some(editor) = self.task_editor_mut()
            && let Some(at) = editor.hook.filters.iter().position(|row| row.key == key)
        {
            editor.hook.filters.remove(at);
            editor.form.hook.ops.remove(at);
        }
    }

    pub fn choose_task_filter_op(&mut self, key: u64, op: Op) {
        if let Some(editor) = self.task_editor_mut()
            && let Some(at) = editor.hook.filters.iter().position(|row| row.key == key)
            && let Some(old) = editor.form.hook.ops.get_mut(at)
        {
            *old = op;
        }
    }

    pub fn toggle_task_signature(&mut self) {
        if let Some(editor) = self.task_editor_mut() {
            editor.form.hook.signature = !editor.form.hook.signature;
        }
    }

    pub fn choose_task_encoding(&mut self, base64: bool) {
        if let Some(editor) = self.task_editor_mut() {
            editor.form.hook.base64 = base64;
        }
    }

    pub fn ask_rotate_webhook(&mut self) {
        if let Some(editor) = self.task_editor_mut()
            && !editor.hook.rotating
        {
            editor.hook.asked = true;
        }
    }

    /// The new address comes with the list.
    pub fn answer_rotate_webhook(&mut self, yes: bool) {
        let may = self.may_operate();
        let Some(editor) = self.task_editor_mut() else {
            return;
        };
        if !std::mem::take(&mut editor.hook.asked) || !yes || !may {
            return;
        }
        let Some(id) = editor.form.editing().map(str::to_owned) else {
            return;
        };
        editor.hook.rotating = true;
        editor.hook.copied = None;
        let call = Call::change(webhook::ROTATE, json!({"id": id}));
        self.call(call, move |main, answer| {
            if let Some(editor) = main.task_editor_mut()
                && editor.form.editing() == Some(id.as_str())
            {
                editor.hook.rotating = false;
            }
            if let Err(refusal) = answer {
                // Without an answer the old address may well be gone.
                let why = if refusal.tag == NOT_REACHED {
                    "No answer came; it may have been done.".to_owned()
                } else {
                    refusal.text
                };
                main.notify(Notice::error("Could not rotate webhook URL").text(why));
            }
        });
    }
}
