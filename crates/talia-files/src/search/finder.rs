//! One folder indexed by the engine upstream searches with
//! (`@ff-labs/fff-node` is the Node binding of `fff-search`), with the options
//! upstream's `WorkspaceSearchIndex.ts` creates it with. Every call here
//! blocks.

use std::time::Duration;

use fff_search::{
    DirSearchConfig, FFFMode, FilePicker, FilePickerOptions, FuzzySearchOptions, MixedItemRef,
    MixedSearchConfig, PaginationArgs, QueryParser, SharedFilePicker, SharedFrecency, WatchEvent,
    WatchOptions,
};

use super::results::{Hit, Kind, Page};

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
