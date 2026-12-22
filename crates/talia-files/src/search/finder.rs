//! One folder indexed by the engine upstream searches with
//! (`@ff-labs/fff-node` is the Node binding of `fff-search`), with the options
//! upstream's `WorkspaceSearchIndex.ts` creates it with. Every call here
//! blocks.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use fff_search::{
    DirSearchConfig, FFFMode, FilePicker, FilePickerOptions, FuzzySearchOptions, GrepMode,
    GrepSearchOptions, MixedItemRef, MixedSearchConfig, PaginationArgs, QueryParser,
    SharedFilePicker, SharedFrecency, WatchEvent, WatchOptions, parse_grep_query,
};

use super::results::{Hit, Kind, Page};

/// Files over this size are not searched.
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// One page of a content search.
pub(super) struct GrepRequest {
    pub pattern: String,
    pub regex: bool,
    pub smart_case: bool,
    pub max_per_file: usize,
    pub page_size: usize,
    pub offset: usize,
    pub time_ms: u64,
    /// Set to end the search early.
    pub stop: Arc<AtomicBool>,
}

#[derive(Clone)]
pub(super) struct GrepHit {
    pub path: String,
    pub line_number: u64,
    /// Where the line starts in the file.
    pub byte_offset: u64,
    pub line: String,
    /// Byte ranges of the matches within `line`.
    pub ranges: Vec<(u32, u32)>,
}

pub(super) struct GrepPage {
    pub hits: Vec<GrepHit>,
    /// Where the next page starts, when there are files left.
    pub next_offset: Option<usize>,
    /// Why the pattern was searched as text although a regex was asked for.
    pub fallback_error: Option<String>,
}

pub(crate) struct Finder {
    picker: SharedFilePicker,
    frecency: SharedFrecency,
}

/// The `page` of the binding: none asked is a hundred.
fn pagination(offset: usize, limit: usize) -> PaginationArgs {
    PaginationArgs {
        offset,
        limit: if limit == 0 { 100 } else { limit },
    }
}

fn options(picker: &FilePicker, page: PaginationArgs) -> FuzzySearchOptions<'_> {
    FuzzySearchOptions {
        max_threads: 0,
        current_file: None,
        project_path: Some(picker.base_path()),
        combo_boost_score_multiplier: 100,
        min_combo_count: 3,
        pagination: page,
    }
}

impl Finder {
    /// Starts indexing `base`; the scan goes on in the background.
    pub(crate) fn create(base: &str, content: bool) -> Result<Self, String> {
        let picker = SharedFilePicker::default();
        let frecency = SharedFrecency::default();
        FilePicker::new_with_shared_state(
            picker.clone(),
            frecency.clone(),
            FilePickerOptions {
                base_path: base.to_owned(),
                enable_mmap_cache: false,
                enable_content_indexing: content,
                mode: FFFMode::Neovim,
                cache_budget: None,
                watch: true,
                follow_symlinks: false,
                enable_fs_root_scanning: false,
                enable_home_dir_scanning: false,
                git_recency: Default::default(),
            },
        )
        .map_err(|error| format!("Failed to init file picker: {error}"))?;
        Ok(Self { picker, frecency })
    }

    pub(crate) fn with<T>(&self, run: impl FnOnce(&FilePicker) -> T) -> Result<T, String> {
        let guard = self
            .picker
            .read()
            .map_err(|error| format!("Failed to acquire file picker lock: {error}"))?;
        let picker = guard
            .as_ref()
            .ok_or_else(|| "File picker not initialized. Call fff_create first.".to_owned())?;
        Ok(run(picker))
    }

    /// Whether the scan finished within `timeout`.
    pub(crate) fn wait_for_scan(&self, timeout: Duration) -> bool {
        self.picker.wait_for_scan(timeout)
    }

    pub(crate) fn is_scanning(&self) -> bool {
        self.with(|picker| picker.get_scan_progress().is_scanning)
            .unwrap_or(true)
    }

    pub(crate) fn files(&self, query: &str, limit: usize) -> Result<Page, String> {
        self.with(|picker| {
            let parsed = QueryParser::default().parse(query);
            let found = picker.fuzzy_search(&parsed, None, options(picker, pagination(0, limit)));
            Page {
                items: found
                    .items
                    .iter()
                    .map(|item| Hit {
                        path: item.relative_path(picker),
                        kind: Kind::File,
                    })
                    .collect(),
                total_matched: found.total_matched,
                total_files: found.total_files,
            }
        })
    }

    pub(crate) fn directories(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Page, String> {
        self.with(|picker| {
            let parsed = QueryParser::new(DirSearchConfig).parse(query);
            let found = picker
                .fuzzy_search_directories(&parsed, options(picker, pagination(offset, limit)));
            Page {
                items: found
                    .items
                    .iter()
                    .map(|item| Hit {
                        path: item.relative_path(picker),
                        kind: Kind::Directory,
                    })
                    .collect(),
                total_matched: found.total_matched,
                total_files: 0,
            }
        })
    }

    pub(crate) fn mixed(&self, query: &str, limit: usize) -> Result<Page, String> {
        self.with(|picker| {
            let parsed = QueryParser::new(MixedSearchConfig).parse(query);
            let found =
                picker.fuzzy_search_mixed(&parsed, None, options(picker, pagination(0, limit)));
            Page {
                items: found
                    .items
                    .iter()
                    .map(|item| match item {
                        MixedItemRef::File(file) => Hit {
                            path: file.relative_path(picker),
                            kind: Kind::File,
                        },
                        MixedItemRef::Dir(dir) => Hit {
                            path: dir.relative_path(picker),
                            kind: Kind::Directory,
                        },
                    })
                    .collect(),
                total_matched: found.total_matched,
                total_files: found.total_files,
            }
        })
    }

    /// Whether the scan and the index of the files' contents are done.
    pub(crate) fn content_ready(&self) -> bool {
        self.with(|picker| {
            let progress = picker.get_scan_progress();
            !progress.is_scanning && progress.is_warmup_complete
        })
        .unwrap_or(false)
    }

    pub(super) fn grep(&self, request: &GrepRequest) -> Result<GrepPage, String> {
        self.with(|picker| {
            let parsed = parse_grep_query(&request.pattern);
            let options = GrepSearchOptions {
                max_file_size: MAX_FILE_BYTES,
                max_matches_per_file: request.max_per_file,
                smart_case: request.smart_case,
                casing: None,
                file_offset: request.offset,
                page_limit: if request.page_size == 0 {
                    50
                } else {
                    request.page_size
                },
                mode: if request.regex {
                    GrepMode::Regex
                } else {
                    GrepMode::PlainText
                },
                time_budget_ms: request.time_ms,
                enforce_time_budget: false,
                before_context: 0,
                after_context: 0,
                classify_definitions: false,
                trim_whitespace: false,
                abort_signal: Some(Arc::clone(&request.stop)),
            };
            let found = picker.grep(&parsed, &options);
            let hits = found
                .matches
                .into_iter()
                .filter_map(|hit| {
                    let file = found.files.get(hit.file_index)?;
                    // The binding hands the line over as a C string, which
                    // cannot hold a NUL.
                    let line = if hit.line_content.contains('\0') {
                        String::new()
                    } else {
                        hit.line_content
                    };
                    Some(GrepHit {
                        path: file.relative_path(picker),
                        line_number: hit.line_number,
                        byte_offset: hit.byte_offset,
                        line,
                        ranges: hit.match_byte_offsets.to_vec(),
                    })
                })
                .collect();
            GrepPage {
                hits,
                next_offset: (found.next_file_offset > 0).then_some(found.next_file_offset),
                fallback_error: found.regex_fallback_error,
            }
        })
    }

    /// Starts a rescan of the folder.
    pub(crate) fn rescan(&self) -> Result<(), String> {
        self.picker
            .trigger_full_rescan_async(&self.frecency)
            .map_err(|error| format!("Failed to trigger rescan: {error}"))
    }

    /// Reports changes to `changed`. False until the engine's watcher is up.
    pub(crate) fn watch(&self, changed: impl Fn(&[WatchEvent]) + Send + Sync + 'static) -> bool {
        self.picker
            .watch("", WatchOptions::default(), move |_, events| {
                changed(events)
            })
            .is_ok()
    }
}

impl Drop for Finder {
    /// Ends the watcher and frees the index, which waits for a running
    /// callback; off the async threads when there are any.
    fn drop(&mut self) {
        let picker = self.picker.clone();
        let frecency = self.frecency.clone();
        let destroy = move || {
            picker.shutdown_watches_and_wait();
            if let Ok(mut guard) = picker.write() {
                drop(guard.take());
            }
            if let Ok(mut guard) = frecency.write() {
                drop(guard.take());
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(destroy)),
            Err(_) => destroy(),
        }
    }
}
