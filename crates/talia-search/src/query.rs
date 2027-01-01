//! The statement a message search runs (`ThreadSearch.ts`,
//! `buildMessageSearch` and `messageHitsQuery`). The SQL is upstream's: the
//! partial indexes and the bounds that keep a search of a large database short
//! depend on it.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use serde::Serialize;

use crate::js;
use crate::palette::fold::fold_search_query;
use crate::palette::message::{
    EXACT_PHRASE_GAP, INDEX_DROPPED_ACCENTS, PHRASE_WORD_ACCENTS, search_tokens,
};

/// The newest hits read per query. A common word stops here instead of reading
/// every message, so time stays flat as history grows.
const HIT_LIMIT: usize = 2000;
/// How many of the newest index hits the filters may pass over to fill that
/// limit.
const CANDIDATE_LIMIT: usize = 10_000;
/// Up to this many index hits, visibility is checked only on the threads they
/// belong to.
const THREAD_PROBE_LIMIT: usize = 200;
/// Without the index, how many of the newest messages a search scans.
const SCAN_LIMIT: usize = 20_000;

/// Latin-1 Supplement and Extended-A/B/Additional letters that fold to ASCII,
/// by the letter they fold to.
struct Accented {
    /// In the order the letters first appear.
    order: Vec<char>,
    forms: HashMap<char, String>,
    all: HashSet<char>,
}

static ACCENTED: LazyLock<Accented> = LazyLock::new(|| {
    let mut order = Vec::new();
    let mut forms: HashMap<char, String> = HashMap::new();
    let mut all = HashSet::new();
    let range = (0xc0..0x250).chain(0x1e00..0x1f00);
    for character in range.filter_map(char::from_u32) {
        let folded = fold_search_query(&character.to_string());
        let mut letters = folded.chars();
        if let (Some(letter @ 'a'..='z'), None) = (letters.next(), letters.next()) {
            forms
                .entry(letter)
                .or_insert_with(|| {
                    order.push(letter);
                    String::new()
                })
                .push(character);
            all.insert(character);
        }
    }
    Accented { order, forms, all }
});

fn forms_of(letter: char) -> &'static str {
    ACCENTED.forms.get(&letter).map_or("", String::as_str)
}

fn is_latin_token(token: &str) -> bool {
    token
        .chars()
        .all(|c| c.is_ascii() || ACCENTED.all.contains(&c))
}

/// SQLite's `lower()` folds ASCII only, so a short word is checked as each
/// spelling it can match.
fn short_spellings(token: &str) -> Vec<String> {
    let characters: Vec<char> = token.chars().collect();
    let forms = |character: char, index: usize| -> Vec<String> {
        if matches!(character, 'σ' | 'ς') {
            return if index > 0 && index == characters.len() - 1 {
                vec!["σ".into(), "ς".into(), "Σ".into()]
            } else {
                vec![character.to_string(), "Σ".into()]
            };
        }
        let plain: String = js::nfd(&character.to_string())
            .chars()
            .filter(|&c| !js::is_mark(u32::from(c)))
            .collect();
        // A plain letter also matches its accented forms, as "İ" for "i".
        let accented = if character.is_ascii_lowercase() {
            forms_of(character)
        } else {
            ""
        };
        let mut out = vec![
            character.to_string(),
            talia_prims::js::to_upper_case(&character.to_string()),
            plain.clone(),
            talia_prims::js::to_upper_case(&plain),
        ];
        out.extend(accented.chars().map(|c| c.to_string()));
        out
    };
    let mut spellings = vec![String::new()];
    for (index, &character) in characters.iter().enumerate() {
        let next = forms(character, index);
        spellings = spellings
            .iter()
            .flat_map(|prefix| next.iter().map(move |form| format!("{prefix}{form}")))
            .collect();
    }
    let mut seen = HashSet::new();
    spellings
        .into_iter()
        .flat_map(|spelling| {
            let composed = js::nfc(&spelling);
            [spelling, composed]
        })
        .filter(|spelling| seen.insert(spelling.clone()))
        .collect()
}

/// A GLOB pattern for `token` anywhere, in any case and with or without Latin
/// accents.
fn accent_glob(token: &str) -> String {
    let mut pattern = String::from("*");
    for character in token.chars() {
        let folded = fold_search_query(&character.to_string());
        let mut letters = folded.chars();
        if let (Some(letter @ 'a'..='z'), None) = (letters.next(), letters.next()) {
            pattern.push('[');
            pattern.push(letter);
            pattern.push(letter.to_ascii_uppercase());
            pattern.push_str(forms_of(letter));
            pattern.push(']');
            continue;
        }
        if matches!(character, 'σ' | 'ς') {
            pattern.push_str("[σςΣ]");
            continue;
        }
        let as_text = character.to_string();
        let upper = talia_prims::js::to_upper_case(&as_text);
        if upper != as_text && js::len(&upper) == character.len_utf16() {
            pattern.push('[');
            pattern.push(character);
            pattern.push_str(&upper);
            pattern.push(']');
        } else if matches!(character, '*' | '?' | '[') {
            pattern.push('[');
            pattern.push(character);
            pattern.push(']');
        } else {
            pattern.push(character);
        }
    }
    pattern.push('*');
    pattern
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Substring {
    token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    ascii_token: Option<String>,
    accent_insensitive: String,
    needs_glob: bool,
}

fn substring(token: &str) -> Substring {
    let ascii_token =
        (!token.is_ascii() && !token.contains('\0') && is_latin_token(token)).then(|| {
            token
                .chars()
                .map(|c| {
                    if ACCENTED.all.contains(&c) {
                        fold_search_query(&c.to_string())
                    } else {
                        c.to_string()
                    }
                })
                .collect()
        });
    Substring {
        ascii_token,
        accent_insensitive: accent_glob(token),
        needs_glob: token.chars().any(|c| {
            ACCENTED.all.contains(&c)
                || (!c.is_ascii()
                    && talia_prims::js::to_upper_case(&c.to_string()) != c.to_string())
        }),
        token: token.to_owned(),
    }
}

/// Hiragana, Katakana, Han and Hangul letters, without the marks and
/// punctuation in their blocks.
fn is_cjk_letter(c: char) -> bool {
    matches!(
        u32::from(c),
        0x3041..=0x3096
            | 0x309d..=0x309f
            | 0x30a1..=0x30fa
            | 0x30fc..=0x30ff
            | 0x3400..=0x4dbf
            | 0x4e00..=0x9fff
            | 0xac00..=0xd7af
            | 0xf900..=0xfaff
    )
}

fn is_cjk_word(token: &str) -> bool {
    token.chars().count() >= 2 && token.chars().all(is_cjk_letter)
}

fn quoted(tokens: &[&str]) -> String {
    tokens
        .iter()
        .map(|token| format!("\"{}\"", token.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The strings of a list of tokens always serialise.
fn json<T: Serialize>(value: &T) -> String {
    talia_json::to_string(value).unwrap_or_else(|_| "[]".to_owned())
}

/// Which indexes the database has.
#[derive(Clone, Copy)]
pub(crate) struct Indexes {
    pub(crate) trigram: bool,
    pub(crate) cjk: bool,
}

/// The inputs of one message search.
pub(crate) struct MessageSearch {
    /// The trigram index's FTS5 query, when it can serve the query.
    pub(crate) matches: Option<String>,
    /// The CJK pair index's. With both `None` the search scans messages.
    pub(crate) cjk_matches: Option<String>,
    /// Tokens every hit must contain, as JSON.
    substrings: String,
    has_substrings: bool,
    has_ascii_token: bool,
    /// Spellings of short words outside folded Latin, as JSON.
    spellings: String,
    has_spellings: bool,
    pub(crate) hit_limit: usize,
}

/// `None` when the query has no token long enough to search.
pub(crate) fn message_search(query: &str, indexes: Indexes) -> Option<MessageSearch> {
    let tokens = search_tokens(query);
    if tokens.long.is_empty() {
        return None;
    }
    let long: Vec<&str> = tokens.long.iter().map(String::as_str).collect();
    let indexed = indexes.trigram && long.iter().all(|token| token.chars().count() >= 3);
    // A two-character CJK word is too short for trigrams, so such a query
    // reads the pair index for its CJK words.
    let cjk_words: Vec<&str> = if !indexed && indexes.cjk {
        long.iter().copied().filter(|t| is_cjk_word(t)).collect()
    } else {
        Vec::new()
    };
    let pairs: Vec<String> = cjk_words
        .iter()
        .flat_map(|word| {
            let letters: Vec<char> = word.chars().collect();
            letters
                .windows(2)
                .map(|pair| pair.iter().collect::<String>())
                .collect::<Vec<_>>()
        })
        .collect();
    let pairs: Vec<&str> = pairs.iter().map(String::as_str).collect();
    let narrowing = tokens
        .short
        .iter()
        .map(String::as_str)
        .filter(|t| is_latin_token(t));
    let phrases = quoted(&long);
    // An exact query's words sit together, so the index reads only hits that
    // hold them that close.
    let near = (tokens.exact && long.len() > 1).then(|| {
        js::len(&tokens.words.join(" "))
            + (tokens.words.len() - 1) * (EXACT_PHRASE_GAP + PHRASE_WORD_ACCENTS)
    });
    let substrings: Vec<Substring> = if indexed {
        narrowing.map(substring).collect()
    } else {
        long.iter()
            .copied()
            .filter(|token| js::len(token) > 2 || !cjk_words.contains(token))
            .chain(narrowing)
            .map(substring)
            .collect()
    };
    let spellings: Vec<Vec<String>> = tokens
        .short
        .iter()
        .filter(|token| !is_latin_token(token))
        .map(|token| short_spellings(token))
        .collect();
    Some(MessageSearch {
        matches: indexed.then(|| match near {
            Some(near) => format!("NEAR({phrases}, {near})"),
            None => phrases.clone(),
        }),
        cjk_matches: (!pairs.is_empty()).then(|| quoted(&pairs)),
        // The matcher drops most hits that hold a phrase's words apart, so a
        // phrase reads every candidate.
        hit_limit: if tokens.exact && tokens.words.len() > 1 {
            CANDIDATE_LIMIT
        } else {
            HIT_LIMIT
        },
        has_substrings: !substrings.is_empty(),
        has_ascii_token: substrings.iter().any(|s| s.ascii_token.is_some()),
        substrings: json(&substrings),
        has_spellings: !spellings.is_empty(),
        spellings: json(&spellings),
    })
}

/// Threads eligible for thread search (`searchableThreadCondition`).
pub(crate) fn searchable_thread(alias: &str) -> String {
    let field = |path: &str| {
        format!(
            "(CASE WHEN json_valid({alias}.payload_json) \
             THEN json_extract({alias}.payload_json, '{path}') END)"
        )
    };
    format!(
        "(
  {alias}.deleted_at IS NULL
  AND {alias}.archived_at IS NULL
  AND {relationship} IS NOT 'subagent'
  AND {side_chat} IS NOT 1
  AND NOT (
    json_valid({alias}.payload_json) IS 1
    AND (
      json_extract({alias}.payload_json, '$.lineage.workflowStep') IS 1
      OR json_type({alias}.payload_json, '$.delegatedFrom') IS 'object'
      OR json_extract({alias}.payload_json, '$.handoff.state') IS 'departed'
    )
  )
)",
        relationship = field("$.lineage.relationshipToParent"),
        side_chat = field("$.lineage.sideChat"),
    )
}

// SQLite's ltrim needs the characters matched by JavaScript's `\s`.
const PREFIX_WHITESPACE: &str = "\t\n\u{b}\u{c}\r \u{a0}\u{1680}\u{2000}\u{2001}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

const ATTACHMENT_ONLY_PROMPT: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

fn not_placeholder() -> String {
    format!(
        "
  CASE
    WHEN NOT json_valid(messages.payload_json) THEN NULL
    WHEN substr(json_extract(messages.payload_json, '$.text'), 1, 11) = 'Ultrathink:' COLLATE NOCASE
      THEN ltrim(substr(json_extract(messages.payload_json, '$.text'), 12), '{PREFIX_WHITESPACE}')
    ELSE json_extract(messages.payload_json, '$.text')
  END COLLATE BINARY <> '{ATTACHMENT_ONLY_PROMPT}'
"
    )
}

/// What a scan may match (`indexedMessageCondition`).
fn indexed_message() -> String {
    let excluded = "
  excluded_threads.deleted_at IS NOT NULL
  OR excluded_threads.archived_at IS NOT NULL
  OR (
    json_valid(excluded_threads.payload_json) IS 1
    AND (
      json_extract(excluded_threads.payload_json, '$.lineage.relationshipToParent') IS 'subagent'
      OR json_extract(excluded_threads.payload_json, '$.lineage.sideChat') IS 1
      OR json_extract(excluded_threads.payload_json, '$.lineage.workflowStep') IS 1
      OR json_type(excluded_threads.payload_json, '$.delegatedFrom') IS 'object'
      OR json_extract(excluded_threads.payload_json, '$.handoff.state') IS 'departed'
    )
  )
";
    format!(
        "
  messages.streaming = 0
  AND json_valid(messages.payload_json)
  AND (
    messages.role = 'assistant'
    OR (
      messages.role = 'user'
      AND COALESCE(json_extract(messages.payload_json, '$.createdBy'), 'user') = 'user'
    )
  )
  AND NOT EXISTS (
    SELECT 1 FROM orchestration_v2_projection_threads AS excluded_threads
    WHERE excluded_threads.thread_id = messages.thread_id
      AND ({excluded})
  )
  AND {}
",
        not_placeholder()
    )
}

/// A message's text with apostrophes folded and without the separate accents
/// the index drops.
fn unaccented_text() -> String {
    let readable = "COALESCE(messages.search_text, json_extract(messages.payload_json, '$.text'))";
    let text = format!("replace(replace({readable}, '’', ''''), '‘', '''')");
    let stripped = INDEX_DROPPED_ACCENTS
        .chars()
        .fold(text.clone(), |inner, accent| {
            format!("replace({inner}, '{accent}', '')")
        });
    // Each dropped accent starts with byte 0xCC: a byte search skips the slow
    // scan for messages that cannot hold one.
    format!(
        "CASE WHEN instr(CAST({text} AS BLOB), x'cc') > 0 AND {text} GLOB '*[{INDEX_DROPPED_ACCENTS}]*' THEN {stripped} ELSE {text} END"
    )
}

/// For ASCII tokens, only text that may hold an accented letter needs the GLOB.
fn holds_accented_latin() -> String {
    let mut leads = Vec::new();
    for letter in &ACCENTED.order {
        for character in forms_of(*letter).chars() {
            let lead = character.encode_utf8(&mut [0; 4]).as_bytes()[0];
            if !leads.contains(&lead) {
                leads.push(lead);
            }
        }
    }
    leads
        .iter()
        .map(|lead| format!("instr(CAST(message.text AS BLOB), x'{lead:02x}') > 0"))
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// The statement and its parameters, in order.
pub(crate) struct Statement {
    pub(crate) sql: String,
    pub(crate) params: Vec<String>,
}

impl MessageSearch {
    fn index_match(&self) -> Option<&str> {
        self.cjk_matches.as_deref().or(self.matches.as_deref())
    }

    /// Filters hidden threads before the hit limit; the matcher checks word
    /// starts and ranking.
    pub(crate) fn statement(
        &self,
        project_ids: Option<&str>,
        excluded_thread_ids: &str,
    ) -> Statement {
        let mut params: Vec<String> = Vec::new();
        let mut bind = |value: &str| {
            params.push(value.to_owned());
            format!("?{}", params.len())
        };
        let index = if self.cjk_matches.is_none() {
            "orchestration_v2_message_search"
        } else {
            "orchestration_v2_message_cjk_search"
        };
        let index_match = self.index_match().map(&mut bind);
        let projects = project_ids.map(&mut bind);
        let excluded = bind(excluded_thread_ids);
        let visible = format!(
            "
    SELECT threads.thread_id, threads.project_id
    FROM orchestration_v2_projection_threads AS threads
    INNER JOIN projection_projects AS projects
      ON projects.project_id = threads.project_id
    WHERE {searchable}
      AND projects.deleted_at IS NULL
      {scope}
      AND threads.thread_id NOT IN (SELECT value FROM json_each({excluded}))
  ",
            searchable = searchable_thread("threads"),
            scope = projects.as_ref().map_or_else(String::new, |ids| format!(
                "AND threads.project_id IN (SELECT value FROM json_each({ids}))"
            )),
        );
        // SQLite checks the join after every WHERE term, so with a project
        // scope most hits would pay for the checks before the join drops them.
        let defer = index_match.is_some() && projects.is_some();
        let few_hits = index_match.as_ref().map_or_else(String::new, |matched| {
            format!(
                "few_hits AS MATERIALIZED (
            SELECT {index}.rowid AS rowid
            FROM {index}
            WHERE {index} MATCH {matched}
            LIMIT {probe}
          ),",
                probe = THREAD_PROBE_LIMIT + 1,
            )
        });
        let eligible = match index_match {
            None => visible,
            Some(_) => format!(
                "
          {visible}
            AND (SELECT count(*) FROM few_hits) > {THREAD_PROBE_LIMIT}
          UNION ALL
          {visible}
            AND threads.thread_id IN (
              SELECT messages.thread_id
              FROM few_hits
              CROSS JOIN orchestration_v2_projection_messages AS messages
                ON messages.rowid = few_hits.rowid
              WHERE (SELECT count(*) FROM few_hits) <= {THREAD_PROBE_LIMIT}
            )
        "
            ),
        };
        let columns = "messages.message_id AS \"messageId\",
            messages.thread_id AS \"threadId\",
            eligible.project_id AS \"projectId\",
            messages.role AS source,
            COALESCE(messages.search_text, json_extract(messages.payload_json, '$.text')) AS text,
            messages.search_text IS NOT NULL AS \"hasSearchText\",
            messages.created_at AS \"messageCreatedAt\"";
        let select = match &index_match {
            None => format!(
                "
          SELECT
            {columns}
          FROM orchestration_v2_projection_messages AS messages
          INNER JOIN eligible ON eligible.thread_id = messages.thread_id
          WHERE {indexed}
            AND messages.rowid > (
              SELECT coalesce(max(rowid), 0) FROM orchestration_v2_projection_messages
            ) - {SCAN_LIMIT}
        ",
                indexed = indexed_message(),
            ),
            Some(matched) => format!(
                ",
          fts_hits AS (
            SELECT {index}.rowid AS rowid
            FROM {index}
            WHERE {index} MATCH {matched}
            ORDER BY {index}.rowid DESC
            {candidates}
          )
          SELECT
            {columns}
          FROM fts_hits
          CROSS JOIN orchestration_v2_projection_messages AS messages
            ON messages.rowid = fts_hits.rowid
          INNER JOIN eligible ON eligible.thread_id = messages.thread_id
          WHERE {guard}
            {placeholder}
        ",
                // A CJK pair is common, and the words beside it are only
                // checked below, so pair hits are read until enough pass.
                candidates = match self.cjk_matches {
                    None => format!("LIMIT {CANDIDATE_LIMIT}"),
                    Some(_) => String::new(),
                },
                guard = if defer {
                    "CASE WHEN eligible.thread_id IS NOT NULL AND"
                } else {
                    ""
                },
                placeholder = not_placeholder(),
            ),
        };
        let substring_filter = if self.has_substrings {
            let substrings = bind(&self.substrings);
            let with_glob = format!(
                "
    instr(lower(message.text), json_extract(substring.value, '$.token')) = 0
      AND NOT (
        (json_extract(substring.value, '$.needsGlob') OR {latin})
        AND message.text GLOB json_extract(substring.value, '$.accentInsensitive')
      )
  ",
                latin = holds_accented_latin(),
            );
            // Only accented Latin filters have an ASCII alternative.
            let miss = if self.has_ascii_token {
                format!(
                    "CASE
        WHEN json_extract(substring.value, '$.asciiToken') IS NOT NULL
          AND length(message.text) = length(CAST(message.text AS BLOB))
        THEN instr(lower(message.text), json_extract(substring.value, '$.asciiToken')) = 0
        ELSE {with_glob}
      END"
                )
            } else {
                with_glob
            };
            format!(
                "
            AND NOT EXISTS (
              SELECT 1 FROM (SELECT {text} AS text) AS message,
                json_each({substrings}) AS substring
              WHERE {miss}
            )
          ",
                text = unaccented_text(),
            )
        } else {
            String::new()
        };
        let spelling_filter = if self.has_spellings {
            let spellings = bind(&self.spellings);
            format!(
                "
            AND NOT EXISTS (
              SELECT 1 FROM (SELECT {text} AS text) AS message,
                json_each({spellings}) AS token
              WHERE NOT EXISTS (
                SELECT 1 FROM json_each(token.value) AS spelling
                WHERE instr(message.text, spelling.value) > 0
              )
            )
          ",
                text = unaccented_text(),
            )
        } else {
            String::new()
        };
        let sql = format!(
            "
    WITH {few_hits}
    eligible AS MATERIALIZED ({eligible}
    ){select}
      -- Answers to an agent's question show inside its question card.
      AND messages.message_id NOT LIKE 'async-answer:%'
      -- What a retry sent again is shown once, where it was first said.
      AND json_extract(messages.payload_json, '$.retryOfRunId') IS NULL
      -- Nor can find reach a rolled-back turn, or a message of a stopped turn
      -- that no shown item carries.
      AND NOT EXISTS (
        SELECT 1 FROM orchestration_v2_projection_runs AS runs
        WHERE runs.run_id = messages.run_id
          AND (
            runs.status = 'rolled_back'
            OR (
              runs.status = 'cancelled'
              AND NOT EXISTS (
                SELECT 1 FROM orchestration_v2_projection_turn_items AS items
                WHERE items.thread_id = messages.thread_id
                  AND items.type IN ('user_message', 'assistant_message')
                  AND json_valid(items.payload_json)
                  AND json_extract(items.payload_json, '$.messageId') = +messages.message_id
                  AND items.run_id = runs.run_id
                  AND (
                    json_extract(items.payload_json, '$.inputIntent') IS NOT 'queued_turn'
                    OR json_extract(runs.payload_json, '$.startedAt') IS NOT NULL
                  )
              )
            )
          )
      )
      {substring_filter}
      {spelling_filter}
    {end}
    ORDER BY {order} DESC
    LIMIT {limit}
  ",
            end = if defer { "THEN 1 ELSE 0 END" } else { "" },
            // The index's own rowid, so FTS5 returns hits newest first and
            // stops at the limit.
            order = if index_match.is_none() {
                "messages.rowid"
            } else {
                "fts_hits.rowid"
            },
            limit = self.hit_limit,
        );
        Statement { sql, params }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accented_letters_are_grouped_by_their_plain_form() {
        assert!(forms_of('e').starts_with('È'));
        assert!(holds_accented_latin().contains("x'c3'"));
    }
}
