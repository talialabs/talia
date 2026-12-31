//! One thread for the guest of a link (`GuestShareService.ts`): the snapshot,
//! the events, the pages and the items its owner's client gets, without the
//! text of file changes. Who may ask is `talia-guest`'s to decide.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Map, Value};
use talia_app::{Need, RpcError, RpcRequest, RpcSink, Streaming as _};
use talia_contracts::ChatAttachment;
use talia_kernel::{EventSink, SinkError, cause};
use talia_model::{EventBody, Thread, ThreadId, TurnItem, TurnItemId};
use talia_store::Store;
use talia_store::rusqlite::{Connection, OptionalExtension as _, params_from_iter};
use talia_timeline::history::{HistoryRequest, history_page};
use talia_timeline::paging::Cursor;
use talia_timeline::{Item, WireOptions, Work};
use tokio::task::JoinSet;

use crate::backlog::Backlog;

use crate::command_output::{CommandOutputHub, SubscribeCommandOutput};
use crate::encode::Encoder;
use crate::input::Input;
use crate::subscribe::{live, subscription};
use crate::{Live, StreamError};

/// The compact forms the guest page asked for, as the owner's client does.
#[derive(Clone, Copy, Debug, Default)]
pub struct SharedOptions {
    pub compact_turn_items: bool,
    pub dedupe_bodies: bool,
    pub compact_ids: bool,
    pub text_deltas: bool,
    pub compact_item_bodies: bool,
    pub prune_off_window_messages: bool,
}

/// Reads threads for guests.
pub struct SharedThreads {
    pub(crate) store: Need<Store>,
    pub(crate) sink: Need<dyn EventSink>,
    pub(crate) output: Arc<CommandOutputHub>,
}

/// A thread as it was opened.
pub struct SharedThread {
    pub thread: Thread,
    /// What the snapshot shows, with every text.
    pub shown: Vec<Item>,
    /// `{ kind: "snapshot", … }`
    pub snapshot: Value,
    pub live: SharedLive,
}

/// The events after the snapshot.
pub struct SharedLive {
    backlog: Arc<Backlog>,
    /// Takes each event as it comes, also while the guest takes others. Ends
    /// only with why the stream failed, and stops when this is dropped.
    filling: JoinSet<SinkError>,
    encoder: Encoder,
}

/// An event on its way to a guest.
pub struct SharedEvent(Live);

impl SharedEvent {
    pub fn body(&self) -> &EventBody {
        &self.0.event.body
    }
}

impl SharedLive {
    /// The next events, merged where a later one replaces an earlier one.
    /// `None` when the stream ended.
    pub async fn next(&mut self) -> Result<Option<Vec<SharedEvent>>, StreamError> {
        tokio::select! {
            biased;
            Some(failed) = self.filling.join_next() => {
                let failed = failed.map_err(|error| SinkError::Stream {
                    thread_id: None,
                    cause: Some(cause(error)),
                });
                Err(failed.unwrap_or_else(|error| error).into())
            }
            events = self.backlog.next() => {
                Ok(events.map(|events| events.into_iter().map(SharedEvent).collect()))
            }
        }
    }

    /// The events as the guest's page reads them.
    pub fn encode(&mut self, events: Vec<SharedEvent>) -> Result<Vec<Value>, StreamError> {
        let events = events.into_iter().map(|SharedEvent(mut live)| {
            if let EventBody::TurnItemUpdated(item) = &mut live.event.draft.body {
                strip_file_text(item);
            }
            live
        });
        Ok(self.encoder.events(events.collect())?)
    }
}

/// A guest sees that a file changed, never the text of the change, whatever
/// its status (`withoutFileText`).
pub fn strip_file_text(item: &mut TurnItem) {
    if let TurnItem::FileChange(change) = item {
        change.diff_str = None;
        change.old_str = None;
        change.new_str = None;
    }
}

/// The same for a row that is JSON already.
fn strip_row(row: &mut Value) {
    if let Some(item) = row.get_mut("item").and_then(Value::as_object_mut)
        && item.get("type").is_some_and(|kind| kind == "file_change")
    {
        for text in ["diffStr", "oldStr", "newStr"] {
            item.shift_remove(text);
        }
    }
}

/// The same item stays the same allocation: a window leaves the local rows out
/// of `turnItems` by that.
fn strip_items<'a>(items: impl Iterator<Item = &'a mut Item>) {
    let mut stripped: HashMap<*const TurnItem, Item> = HashMap::new();
    for item in items {
        if !matches!(&**item, TurnItem::FileChange(_)) {
            continue;
        }
        let next = stripped.entry(Arc::as_ptr(item)).or_insert_with(|| {
            let mut next = TurnItem::clone(item);
            strip_file_text(&mut next);
            Arc::new(next)
        });
        *item = Arc::clone(next);
    }
}

impl SharedThreads {
    /// The service a test or another crate builds directly.
    pub fn new(store: Arc<Store>, sink: Arc<dyn EventSink>, output: Arc<CommandOutputHub>) -> Self {
        Self {
            store: Need::ready(store),
            sink: Need::ready(sink),
            output,
        }
    }

    /// The thread now, and what happens on it from there.
    pub async fn open(
        &self,
        thread_id: &ThreadId,
        options: SharedOptions,
    ) -> Result<SharedThread, StreamError> {
        let input = Input {
            thread_id: thread_id.clone(),
            after_sequence: None,
            event_log_id: None,
            request_completion_marker: false,
            accept_bounded_snapshot: true,
            accept_compact_turn_items: options.compact_turn_items,
            accept_deduped_bodies: options.dedupe_bodies,
            accept_compact_ids: options.compact_ids,
            accept_compact_item_bodies: options.compact_item_bodies,
            accept_text_deltas: options.text_deltas,
            accept_pruned_off_window_messages: options.prune_off_window_messages,
            accept_history_gap: false,
            // Upstream sends a linked environment nothing folded.
            accept_deferred_work: false,
            accept_deferred_turns: false,
        };
        let id = thread_id.clone();
        let (window, wire) = (input.snapshot_options(), input.wire_options());
        let (sequence, before, response) = self
            .store
            .get()
            .read(move |conn| {
                let mut snapshot = talia_timeline::snapshot_window(conn, &id, &window)?;
                let sequence = i64::try_from(snapshot.snapshot_sequence).unwrap_or(i64::MAX);
                let projection = &mut snapshot.projection;
                let before: Vec<Item> = { projection.visible_turn_items.iter() }
                    .map(|row| Arc::clone(&row.item))
                    .collect();
                let rows = projection.visible_turn_items.iter_mut();
                let rows = rows.map(|row| &mut row.item);
                strip_items(projection.turn_items.iter_mut().chain(rows));
                let response = talia_timeline::bounded_snapshot(snapshot, wire)?;
                Ok::<_, StreamError>((sequence, before, response))
            })
            .await?;
        // The window may hold fewer rows than were read, and a compact form
        // leaves texts out of them.
        let key = |item: &TurnItem| {
            let id = talia_timeline::item::id(item).clone();
            (talia_timeline::item::thread_id(item).clone(), id)
        };
        let rows = response.projection.visible_turn_items.iter();
        let kept: HashSet<_> = rows.map(|row| key(&row.item)).collect();
        let shown = before.into_iter().filter(|item| kept.contains(&key(item)));

        let mut encoder = Encoder::new(&input);
        let snapshot = encoder.snapshot(response.fields, &response.projection);
        let events = self.sink.get().subscribe(subscription(thread_id, sequence));
        let backlog = Arc::new(Backlog::default());
        let mut filling = JoinSet::new();
        let (held, id) = (Arc::clone(&backlog), thread_id.clone());
        filling.spawn(async move { held.fill(events, &id, live).await });
        Ok(SharedThread {
            shown: shown.collect(),
            thread: response.projection.thread,
            snapshot,
            live: SharedLive {
                backlog,
                filling,
                encoder,
            },
        })
    }

    /// Older turns, as the owner's client pages them. `seen` gets each row's
    /// item before its ids are put into a table.
    pub async fn history(
        &self,
        thread_id: &ThreadId,
        cursor: &str,
        compact_ids: bool,
        compact_item_bodies: bool,
        seen: &mut (dyn FnMut(&Value) + Send),
    ) -> Result<Value, StreamError> {
        let request = HistoryRequest {
            cursor: Cursor::decode(cursor)?,
            through_start: false,
            conversation_only: false,
            through_entry_id: None,
            detach: false,
            work: Work::Whole,
        };
        let wire = WireOptions {
            compact_item_bodies,
            ..WireOptions::default()
        };
        let id = thread_id.clone();
        let mut page: Map<String, Value> = self
            .store
            .get()
            .read(move |conn| Ok::<_, StreamError>(history_page(conn, &id, &request, wire)?))
            .await?;
        let rows = page.get_mut("items").and_then(Value::as_array_mut);
        for row in rows.into_iter().flatten() {
            strip_row(row);
            seen(&row["item"]);
        }
        if compact_ids {
            talia_timeline::response::intern_top_ids(&mut page);
        }
        Ok(Value::Object(page))
    }

    /// An item the thread shows: its own, or for a fork one that stays in the
    /// thread it was forked from.
    pub async fn item(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
    ) -> Result<Option<TurnItem>, StreamError> {
        let (thread_id, item_id) = (thread_id.clone(), item_id.clone());
        let read = move |conn: &Connection| {
            let own = talia_timeline::turn_item(conn, &thread_id, &item_id)?;
            if own.is_some() {
                return Ok(own);
            }
            let shown = talia_timeline::read::history_projection(conn, &thread_id)?;
            if shown.thread.forked_from.is_none() {
                return Ok(None);
            }
            let rows = shown.visible_turn_items;
            let Some(row) = { rows.into_iter() }.find(|row| row.source_item_id == item_id) else {
                return Ok(None);
            };
            let stored = talia_timeline::turn_item(conn, &row.source_thread_id, &item_id)?;
            // A mark of the fork itself is no stored item.
            Ok::<_, StreamError>(Some(
                stored.unwrap_or_else(|| Arc::unwrap_or_clone(row.item)),
            ))
        };
        self.store.get().read(read).await
    }

    /// A file of a message that a fork shows from the thread it was forked
    /// from.
    pub async fn inherited_attachment(
        &self,
        thread_id: &ThreadId,
        attachment_id: &str,
    ) -> Result<Option<ChatAttachment>, StreamError> {
        let (thread_id, attachment_id) = (thread_id.clone(), attachment_id.to_owned());
        let read = move |conn: &Connection| {
            let shown = talia_timeline::read::history_projection(conn, &thread_id)?;
            for row in &shown.visible_turn_items {
                if !matches!(&*row.item, TurnItem::UserMessage(_)) {
                    continue;
                }
                if let Some(found) = file_of(
                    conn,
                    row.source_thread_id.as_str(),
                    row.source_item_id.as_str(),
                    &attachment_id,
                )? {
                    return Ok(Some(found));
                }
            }
            Ok::<_, StreamError>(None)
        };
        self.store.get().read(read).await
    }

    /// What a command prints, until its row settles.
    pub async fn command_output(
        &self,
        thread_id: &ThreadId,
        item_id: &TurnItemId,
        out: &mut dyn RpcSink,
    ) -> Result<(), RpcError> {
        let output = SubscribeCommandOutput {
            store: self.store.clone(),
            sink: self.sink.clone(),
            hub: Arc::clone(&self.output),
        };
        let payload = serde_json::json!({ "threadId": thread_id, "itemId": item_id });
        let request = RpcRequest::local("orchestration.subscribeCommandOutput", payload);
        output.run(request, out).await
    }
}

fn file_of(
    conn: &Connection,
    thread_id: &str,
    item_id: &str,
    attachment_id: &str,
) -> Result<Option<ChatAttachment>, StreamError> {
    let found: Option<String> = conn
        .prepare_cached(
            "SELECT attachment.value
             FROM orchestration_v2_projection_turn_items AS item,
               json_each(item.payload_json, '$.attachments') AS attachment
             WHERE item.thread_id = ?1 AND item.turn_item_id = ?2
               AND item.type = 'user_message'
               AND json_extract(attachment.value, '$.id') = ?3
             LIMIT 1",
        )?
        .query_row(
            params_from_iter([thread_id, item_id, attachment_id]),
            |row| row.get(0),
        )
        .optional()?;
    Ok(match found {
        Some(found) => Some(serde_json::from_str(&found)?),
        None => None,
    })
}
