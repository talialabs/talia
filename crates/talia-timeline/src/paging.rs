//! History cursors and the rows one page takes (`threadHistoryPaging.ts`).

use std::collections::HashSet;

use base64::Engine as _;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::{DecodePaddingMode, general_purpose};
use serde::Serialize;
use serde_json::{Map, Value};
use talia_model::{RunId, ThreadId, TurnItem};

use crate::error::{Error, Result};
use crate::item;
use crate::policy::PagePolicy;
use crate::projection::{Visibility, VisibleItem};

const CURSOR_MAX_LENGTH: usize = 4_096;

const DECODE: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// Where a page ends: the oldest row the client holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    pub snapshot_sequence: u64,
    pub source_thread_id: String,
    pub source_item_id: String,
    pub position: u64,
    /// The item's ordinal, for a row of the thread itself.
    pub ordinal: Option<u64>,
    pub inclusive: bool,
}

impl Cursor {
    pub fn before(snapshot_sequence: u64, row: &VisibleItem) -> Self {
        Self {
            snapshot_sequence,
            source_thread_id: row.source_thread_id.to_string(),
            source_item_id: row.source_item_id.to_string(),
            position: row.position,
            ordinal: (row.visibility == Visibility::Local).then(|| item::ordinal(&row.item)),
            inclusive: false,
        }
    }

    pub fn encode(&self) -> String {
        let mut payload = Map::new();
        payload.insert("v".into(), 1.into());
        payload.insert("seq".into(), self.snapshot_sequence.into());
        payload.insert("st".into(), self.source_thread_id.clone().into());
        payload.insert("si".into(), self.source_item_id.clone().into());
        payload.insert("p".into(), self.position.into());
        if let Some(ordinal) = self.ordinal {
            payload.insert("o".into(), ordinal.into());
        }
        if self.inclusive {
            payload.insert("inclusive".into(), true.into());
        }
        let text = talia_json::stringify(&Value::Object(payload));
        general_purpose::URL_SAFE_NO_PAD.encode(text)
    }

    pub fn decode(cursor: &str) -> Result<Self> {
        if cursor.is_empty() || cursor.len() > CURSOR_MAX_LENGTH {
            return Err(Error::InvalidCursor);
        }
        let bytes = DECODE.decode(cursor).map_err(|_| Error::InvalidCursor)?;
        let payload: Value = talia_json::from_str(&String::from_utf8_lossy(&bytes))
            .map_err(|_| Error::InvalidCursor)?;
        let text = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or(Error::InvalidCursor)
        };
        let number = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_u64)
                .ok_or(Error::InvalidCursor)
        };
        if number("v")? != 1 {
            return Err(Error::InvalidCursor);
        }
        Ok(Self {
            snapshot_sequence: payload
                .get("seq")
                .and_then(Value::as_u64)
                .ok_or(Error::InvalidCursor)?,
            source_thread_id: text("st")?,
            source_item_id: text("si")?,
            position: number("p")?,
            ordinal: match payload.get("o") {
                None => None,
                Some(_) => Some(number("o")?),
            },
            inclusive: payload.get("inclusive").and_then(Value::as_bool) == Some(true),
        })
    }
}

/// The bytes `value` takes as upstream counts them: `JSON.stringify` of the
/// decoded object, which leaves absent fields out.
pub(crate) fn encoded_bytes(value: &impl Serialize) -> usize {
    talia_contracts::stored::with(|| talia_json::to_string(value)).map_or(0, |text| text.len())
}

/// What a row costs a bounded snapshot: a row of the thread itself is in
/// `turnItems` as well.
pub fn snapshot_row_bytes(row: &VisibleItem, thread_id: &ThreadId) -> usize {
    let bytes = encoded_bytes(row);
    if row.visibility == Visibility::Local || row.source_thread_id == *thread_id {
        bytes + encoded_bytes(&*row.item)
    } else {
        bytes
    }
}

pub fn is_human_user_message(item: &TurnItem) -> bool {
    matches!(item, TurnItem::UserMessage(message)
        if message.created_by == talia_contracts::OrchestrationV2Actor::User)
}

/// What came before the rows a selection is given.
#[derive(Clone, Debug, Default)]
pub struct Prefix {
    pub started_runs: HashSet<RunId>,
    pub has_user_turn: bool,
    pub has_human_user_message: bool,
}

/// Which rows start a raw turn.
fn turn_starts(rows: &[VisibleItem], prefix: Option<&Prefix>) -> Vec<bool> {
    let mut started: HashSet<&RunId> = prefix
        .map(|prefix| prefix.started_runs.iter().collect())
        .unwrap_or_default();
    rows.iter()
        .map(|row| {
            let notification = matches!(*row.item, TurnItem::Notification(_));
            if !notification && !matches!(*row.item, TurnItem::UserMessage(_)) {
                return false;
            }
            let first_input = item::run_id(&row.item).is_some_and(|run| started.insert(run));
            if notification {
                first_input
            } else {
                item::is_turn_start(&row.item)
            }
        })
        .collect()
}

/// A page of rows, oldest first.
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub items: Vec<VisibleItem>,
    pub next_cursor: Option<Cursor>,
    pub has_more_history: bool,
    pub has_earlier_user_message: bool,
    /// The oldest row looked at, when there was a prefix to the rows.
    pub oldest_scanned: Option<VisibleItem>,
}

/// The newest rows before `end` that `policy` allows. One row is always taken,
/// so an oversized item cannot stop paging.
pub fn select_older(
    rows: &[VisibleItem],
    end: usize,
    snapshot_sequence: u64,
    policy: &PagePolicy,
    row_bytes: impl Fn(&VisibleItem) -> usize,
    prefix: Option<&Prefix>,
) -> Page {
    let end = end.min(rows.len());
    if end == 0 {
        return Page::default();
    }
    let candidates = &rows[..end];
    let starts = turn_starts(candidates, prefix);
    let has_user_turns = prefix.is_some_and(|prefix| prefix.has_user_turn)
        || candidates.iter().any(|row| item::is_user_turn(&row.item));
    let max_items = if has_user_turns {
        policy.max_turn_items
    } else {
        policy.max_items
    };
    let mut selected: Vec<VisibleItem> = Vec::new();
    let mut bytes = 0;
    let mut user_turns = 0;
    let mut raw_turns = 0;
    for (index, row) in candidates.iter().enumerate().rev() {
        let turns_full = has_user_turns
            && (user_turns >= policy.max_user_turns
                || raw_turns >= policy.max_raw_turns);
        if !selected.is_empty() && (selected.len() as i64 >= max_items || turns_full) {
            break;
        }
        let cost = row_bytes(row);
        if !selected.is_empty() && bytes + cost > policy.max_encoded_bytes {
            break;
        }
        selected.push(row.clone());
        bytes += cost;
        if item::is_user_turn(&row.item) {
            user_turns += 1;
        }
        if starts[index] {
            raw_turns += 1;
        }
    }
    let oldest_scanned = prefix.and_then(|_| selected.last().cloned());
    // Inside a turn longer than a cold-open window no selected row starts a
    // user turn; the snapshot query uses `max_items` there.
    if user_turns == 0 && policy.trim_unmatched_turn {
        selected.truncate(usize::try_from(policy.max_items).unwrap_or(0));
    }
    selected.reverse();

    let oldest_index = selected.first().and_then(|oldest| {
        rows.iter().position(|row| {
            row.source_thread_id == oldest.source_thread_id
                && row.source_item_id == oldest.source_item_id
        })
    });
    let has_more_history = oldest_index.is_some_and(|index| index > 0);
    let has_earlier_user_message = has_more_history && user_turns == 0 && {
        let before = &rows[..oldest_index.unwrap_or(0)];
        if selected.iter().any(|row| is_human_user_message(&row.item)) {
            prefix.is_some_and(|prefix| prefix.has_user_turn)
                || before.iter().any(|row| item::is_user_turn(&row.item))
        } else {
            prefix.is_some_and(|prefix| prefix.has_user_turn || prefix.has_human_user_message)
                || before.iter().any(|row| is_human_user_message(&row.item))
        }
    };
    let next_cursor = selected
        .first()
        .filter(|_| has_more_history)
        .map(|oldest| Cursor::before(snapshot_sequence, oldest));
    for (position, row) in selected.iter_mut().enumerate() {
        row.position = position as u64;
    }
    Page {
        items: selected,
        next_cursor,
        has_more_history,
        has_earlier_user_message,
        oldest_scanned,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_come_back() {
        let cursor = Cursor {
            snapshot_sequence: 12,
            source_thread_id: "thread:a".into(),
            source_item_id: "turn-item:b".into(),
            position: 0,
            ordinal: Some(3),
            inclusive: false,
        };
        assert_eq!(Cursor::decode(&cursor.encode()).ok(), Some(cursor));
        assert!(Cursor::decode("").is_err());
        assert!(Cursor::decode("bm90IGpzb24").is_err());
    }
}
