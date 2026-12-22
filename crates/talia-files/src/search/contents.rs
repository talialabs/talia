//! `projects.searchContents` on one index (`WorkspaceSearchIndex.ts`).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::{Map, Value};
use talia_prims::js::utf16_len;

use super::finder::{GrepHit, GrepPage, GrepRequest};
use super::grep_query::{
    ContentQuery, can_prefilter_whole_word, engine_query, escape_regexp, simplify_whole_word_regex,
    whole_word_prefilter, whole_word_regex, whole_word_regex_prefilter,
};
use super::index::{Index, IndexError, blocking};
use super::ranges::{
    LINE_PREVIEW_BYTES, Range, Units, find_word_ranges, map_byte_ranges, may_have_more_content,
};
use crate::node_path;

pub(super) const MAX_MATCHES_PER_FILE: usize = 100;
const TIME_BUDGET: Duration = Duration::from_millis(250);
const READY_TIMEOUT: Duration = Duration::from_secs(15);
const READY_POLL: Duration = Duration::from_millis(50);

pub(super) struct ContentMatch {
    pub path: String,
    pub line_number: u64,
    pub line: String,
    pub ranges: Vec<Range>,
}

pub(crate) struct ContentResult {
    pub(super) matches: Vec<ContentMatch>,
    pub(super) truncated: bool,
    /// Why a regex was searched as text instead.
    pub(super) fallback_error: Option<String>,
}

impl ContentResult {
    pub(crate) fn wire(self) -> Value {
        let matches: Vec<Value> = self
            .matches
            .into_iter()
            .map(|found| {
                let mut entry = Map::new();
                entry.insert("path".into(), found.path.into());
                entry.insert("lineNumber".into(), found.line_number.into());
                entry.insert("lineContent".into(), found.line.into());
                let ranges: Vec<Value> = found.ranges.into_iter().map(Range::wire).collect();
                entry.insert("matchRanges".into(), ranges.into());
                entry.into()
            })
            .collect();
        let mut result = Map::new();
        result.insert("matches".into(), matches.into());
        result.insert("truncated".into(), self.truncated.into());
        if let Some(error) = self.fallback_error {
            result.insert("regexFallbackError".into(), error.into());
        }
        result.into()
    }
}

/// Tells a running grep to stop when its request is given up.
struct StopOnDrop(Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Without the CRLF flags, which are not the user's.
fn strip_internal_flags(error: &str) -> String {
    error.replace("(?Ri)", "(?i)").replace("(?R)", "")
}

/// The whole lines behind hits whose line holds U+FFFD or was cut, by their
/// place in `hits`. A file that cannot be read gives none.
fn raw_lines(cwd: &str, hits: &[(usize, GrepHit)], limit: usize) -> HashMap<usize, Vec<u8>> {
    let mut lines = HashMap::new();
    let mut files: Vec<(&str, Vec<&(usize, GrepHit)>)> = Vec::new();
    for hit in hits {
        match files.iter_mut().find(|(path, _)| *path == hit.1.path) {
            Some((_, of_file)) => of_file.push(hit),
            None => files.push((&hit.1.path, vec![hit])),
        }
    }
    let mut buffer = vec![0; limit];
    for (path, hits) in files {
        let Ok(file) = File::open(node_path::join(cwd, path)) else {
            continue;
        };
        let (mut window_start, mut window_size) = (0_u64, 0);
        for (at, hit) in hits {
            let offset = hit
                .byte_offset
                .checked_sub(window_start)
                .and_then(|o| usize::try_from(o).ok())
                .filter(|o| *o < window_size);
            // A partial trailing line still needs its own full preview.
            let reused = offset.filter(|&o| buffer[o..window_size].contains(&b'\n'));
            let (slice, read) = match reused {
                Some(o) => (&buffer[o..window_size], limit),
                None => {
                    let mut read = 0;
                    let mut failed = false;
                    while read < limit {
                        match file.read_at(&mut buffer[read..], hit.byte_offset + read as u64) {
                            Ok(0) => break,
                            Ok(count) => read += count,
                            Err(_) => {
                                failed = true;
                                break;
                            }
                        }
                    }
                    if failed {
                        break;
                    }
                    window_start = hit.byte_offset;
                    window_size = read;
                    (&buffer[..read], read)
                }
            };
            let newline = slice.iter().position(|b| *b == b'\n');
            let at_end = newline.is_some() || read < limit;
            let mut raw = &slice[..newline.unwrap_or(slice.len())];
            if at_end {
                while let Some(shorter) = raw.strip_suffix(b"\r") {
                    raw = shorter;
                }
            }
            let decoded = String::from_utf8_lossy(raw);
            let may_be_cut = !at_end || limit > LINE_PREVIEW_BYTES;
            let same = if may_be_cut {
                decoded.starts_with(&hit.line)
            } else {
                decoded == hit.line.as_str()
            };
            if same && hit.ranges.iter().all(|&(_, end)| end as usize <= raw.len()) {
                lines.insert(*at, raw.to_vec());
            }
        }
    }
    lines
}

impl Index {
    pub(crate) async fn is_content_ready(&self) -> bool {
        if !self.content_pending.load(Ordering::Acquire) {
            return true;
        }
        let finder = Arc::clone(&self.finder);
        let ready = blocking(move || finder.content_ready()).await;
        if ready {
            self.content_pending.store(false, Ordering::Release);
        }
        ready
    }

    async fn wait_for_content(&self) -> Result<(), IndexError> {
        let deadline = self.clock.monotonic() + READY_TIMEOUT;
        while !self.is_content_ready().await {
            if self.clock.monotonic() >= deadline {
                return Err(IndexError::ScanTimedOut);
            }
            self.clock.sleep(READY_POLL).await;
        }
        Ok(())
    }

    async fn grep(&self, request: GrepRequest) -> Result<GrepPage, IndexError> {
        let finder = Arc::clone(&self.finder);
        blocking(move || finder.grep(&request))
            .await
            .map_err(|reason| IndexError::Search { reason })
    }

    /// `searchContents`. `use_index` off takes the path of an index that is
    /// still being built.
    pub(crate) async fn search_contents(
        self: &Arc<Self>,
        input: &ContentQuery,
        use_index: bool,
    ) -> Result<ContentResult, IndexError> {
        let word_regex = (input.whole_word && input.use_regex)
            .then(|| simplify_whole_word_regex(&input.query))
            .flatten();
        if word_regex.as_deref() == Some("") {
            return Ok(ContentResult {
                matches: Vec::new(),
                truncated: false,
                fallback_error: None,
            });
        }
        let search = word_regex.clone().map_or_else(
            || input.clone(),
            |query| ContentQuery {
                query,
                ..input.clone()
            },
        );
        let prefilter = can_prefilter_whole_word(input);
        // Content reads never reach the symlink scan, which subscribes paths.
        self.ensure_watching().await;
        self.reload_ignored(true).await;
        let ready = use_index && self.is_content_ready().await;
        if !ready {
            if let Some(found) = self.search_with_git(&search, prefilter).await {
                return Ok(found);
            }
            self.wait_for_content().await?;
        }
        self.search_index(input, &search, word_regex.is_some(), prefilter, ready)
            .await
    }

    async fn search_index(
        &self,
        input: &ContentQuery,
        search: &ContentQuery,
        word_only: bool,
        prefilter: bool,
        was_ready: bool,
    ) -> Result<ContentResult, IndexError> {
        let failed = |error: regex::Error| IndexError::Search {
            reason: error.to_string(),
        };
        let words = prefilter
            .then(|| whole_word_prefilter(input))
            .transpose()
            .map_err(failed)?;
        // After git's ASCII word check fell short, go straight to the exact
        // boundaries.
        let (mut query, mut regex) = match &words {
            Some(words) => {
                let pattern = if was_ready {
                    &words.pattern
                } else {
                    &words.exact
                };
                (pattern.clone(), true)
            }
            None => engine_query(search),
        };
        let stop = StopOnDrop(Arc::default());
        let deadline = self.clock.monotonic() + TIME_BUDGET;
        let remaining = || {
            let left = deadline.saturating_sub(self.clock.monotonic());
            u64::try_from(left.as_nanos().div_ceil(1_000_000))
                .unwrap_or(u64::MAX)
                .max(1)
        };
        let ask = |pattern: &str, regex, max_per_file, page_size, offset, time_ms, smart_case| {
            GrepRequest {
                pattern: pattern.to_owned(),
                regex,
                smart_case,
                max_per_file,
                page_size,
                offset,
                time_ms,
                stop: Arc::clone(&stop.0),
            }
        };
        // Wrapping makes some invalid regexes valid, so the regex as typed is
        // compiled first.
        let mut wrapped = (regex && input.whole_word && words.is_none())
            .then(|| whole_word_regex_prefilter(&query))
            .flatten();
        if wrapped.is_some() {
            let budget = u64::try_from(TIME_BUDGET.as_millis()).unwrap_or(u64::MAX);
            let typed = self.grep(ask(&query, true, 1, 1, 0, budget, false)).await?;
            if typed.fallback_error.is_some() {
                wrapped = None;
            } else if typed.hits.is_empty() && typed.next_offset.is_none() {
                return Ok(ContentResult {
                    matches: Vec::new(),
                    truncated: false,
                    fallback_error: None,
                });
            }
        }
        // Cursors advance per file, and filtering whole words needs enough
        // candidates before they do.
        let page_size = if input.whole_word {
            input.limit.max(MAX_MATCHES_PER_FILE)
        } else {
            input.limit
        };
        let per_file = MAX_MATCHES_PER_FILE.min(page_size) + 1;
        let mut matches = Vec::new();
        let mut matches_per_file: HashMap<String, usize> = HashMap::new();
        let mut file_capped = false;
        let mut next = None;
        let mut fallback_error = None;
        loop {
            let offset = next.unwrap_or(0);
            let smart_case = !input.case_sensitive && !regex;
            let result = self
                .grep(ask(
                    wrapped.as_deref().unwrap_or(&query),
                    regex,
                    per_file,
                    page_size,
                    offset,
                    remaining(),
                    smart_case,
                ))
                .await?;
            // The engine searches an invalid pattern as a literal, which would
            // keep our flags and escapes.
            if regex
                && (!input.case_sensitive || query != search.query)
                && let Some(error) = &result.fallback_error
            {
                fallback_error = Some(strip_internal_flags(error));
                (query, regex) = engine_query(&ContentQuery {
                    use_regex: false,
                    ..input.clone()
                });
                continue;
            }
            let ignored = self.ignored();
            let visible: Vec<(usize, GrepHit)> = result
                .hits
                .into_iter()
                .filter(|hit| !ignored.hides(&hit.path))
                .enumerate()
                .collect();
            let replaced: Vec<(usize, GrepHit)> = if words.is_some() {
                Vec::new()
            } else {
                visible
                    .iter()
                    .filter(|(_, hit)| !hit.ranges.is_empty() && hit.line.contains('\u{fffd}'))
                    .cloned()
                    .collect()
            };
            let raw = self.read_lines(replaced, LINE_PREVIEW_BYTES).await;
            let mut ranges: Vec<Vec<Range>> = visible
                .iter()
                .map(|(at, hit)| match &words {
                    Some(words) => find_word_ranges(&hit.line, &words.word, true),
                    None => {
                        let mapped =
                            map_byte_ranges(&hit.line, &hit.ranges, raw.get(at).map(Vec::as_slice));
                        let units = Units::of(&hit.line);
                        mapped
                            .into_iter()
                            .filter(|r| !input.whole_word || units.is_whole_word(*r))
                            .collect()
                    }
                })
                .collect();
            if input.whole_word {
                // A character can straddle the cut: read enough to check it.
                let edges: Vec<(usize, GrepHit)> = visible
                    .iter()
                    .filter(|(at, hit)| {
                        let length = utf16_len(&hit.line);
                        ranges[*at].iter().any(|r| r.end == length)
                            && may_have_more_content(&hit.line)
                    })
                    .cloned()
                    .collect();
                if !edges.is_empty() {
                    let at_edge: Vec<usize> = edges.iter().map(|(at, _)| *at).collect();
                    let extended = self.read_lines(edges, LINE_PREVIEW_BYTES + 4).await;
                    for at in at_edge {
                        let length = utf16_len(&visible[at].1.line);
                        let line = extended
                            .get(&at)
                            .map(|l| Units::of(&String::from_utf8_lossy(l)));
                        ranges[at].retain(|r| {
                            r.end < length || line.as_ref().is_some_and(|l| l.is_whole_word(*r))
                        });
                    }
                }
            }
            // ASCII boundaries admit non-ASCII neighbours. If those used up a
            // file's cap, the exact ones are needed before the cursor moves on.
            if let Some(words) = &words
                && query != words.exact
                && visible.len() > MAX_MATCHES_PER_FILE
            {
                let mut lines: HashMap<&str, (usize, bool)> = HashMap::new();
                for (at, hit) in &visible {
                    let file = lines.entry(&hit.path).or_default();
                    file.0 += 1;
                    file.1 |= ranges[*at].is_empty();
                }
                if lines
                    .values()
                    .any(|&(count, rejected)| count > MAX_MATCHES_PER_FILE && rejected)
                {
                    query.clone_from(&words.exact);
                    continue;
                }
            }
            // A hit past the preview has no range to check, so the engine
            // checks the whole line, over the same page.
            let mut confirmed: HashSet<(String, u64)> = HashSet::new();
            if input.whole_word
                && result.fallback_error.is_none()
                && visible
                    .iter()
                    .any(|(at, hit)| ranges[*at].is_empty() && may_have_more_content(&hit.line))
            {
                let confirmation = match &words {
                    Some(words) => words.exact.clone(),
                    None => whole_word_regex(
                        &if regex {
                            query.clone()
                        } else {
                            let flag = if input.case_sensitive { "" } else { "i" };
                            format!("(?{flag}:{})", escape_regexp(&input.query))
                        },
                        word_only,
                    ),
                };
                // When it is the query itself, the page at hand is the answer.
                let again = if confirmation == query {
                    None
                } else {
                    Some(
                        self.grep(ask(
                            &confirmation,
                            true,
                            per_file,
                            page_size,
                            offset,
                            remaining(),
                            false,
                        ))
                        .await?,
                    )
                };
                match again {
                    None => confirmed.extend(
                        visible
                            .iter()
                            .map(|(_, hit)| (hit.path.clone(), hit.line_number)),
                    ),
                    Some(page) if page.fallback_error.is_none() => confirmed
                        .extend(page.hits.into_iter().map(|hit| (hit.path, hit.line_number))),
                    Some(_) => {}
                }
            }
            for ((_, hit), ranges) in visible.into_iter().zip(ranges) {
                if input.whole_word
                    && ranges.is_empty()
                    && (!confirmed.contains(&(hit.path.clone(), hit.line_number))
                        || (!word_only && !may_have_more_content(&hit.line)))
                {
                    continue;
                }
                let in_file = matches_per_file.entry(hit.path.clone()).or_default();
                if *in_file >= MAX_MATCHES_PER_FILE {
                    file_capped = true;
                    continue;
                }
                *in_file += 1;
                matches.push(ContentMatch {
                    path: hit.path,
                    line_number: hit.line_number,
                    line: hit.line,
                    ranges,
                });
            }
            next = result.next_offset;
            if let Some(error) = &result.fallback_error {
                fallback_error.get_or_insert_with(|| strip_internal_flags(error));
            }
            if !(matches.len() < input.limit && next.is_some() && self.clock.monotonic() < deadline)
            {
                break;
            }
        }
        let truncated = matches.len() > input.limit || file_capped || next.is_some();
        matches.truncate(input.limit);
        Ok(ContentResult {
            matches,
            truncated,
            fallback_error,
        })
    }

    async fn read_lines(
        &self,
        hits: Vec<(usize, GrepHit)>,
        limit: usize,
    ) -> HashMap<usize, Vec<u8>> {
        if hits.is_empty() {
            return HashMap::new();
        }
        let cwd = self.cwd.clone();
        blocking(move || raw_lines(&cwd, &hits, limit)).await
    }
}
