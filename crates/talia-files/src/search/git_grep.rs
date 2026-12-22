//! The content search while the engine's content index is still being built:
//! `git grep`, filtered and ranged as the engine would.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::{Regex, RegexBuilder};
use talia_git::{Done, Invoke};
use talia_prims::js::{trim, utf16_len};
use tokio::sync::{OnceCell, Semaphore};

use super::contents::{ContentMatch, ContentResult, MAX_MATCHES_PER_FILE};
use super::grep_query::{
    ContentQuery, escape_regexp, fold_literal, folds_case, is_grep_filter_word, split_words,
};
use super::ignore_file::Decision;
use super::index::{Decider, Index, blocking, locked};
use super::ranges::{Range, Units, find_word_ranges, locate_matches};
use crate::node_path;

const MAX_OUTPUT: usize = 4 * 1024 * 1024;
/// Larger files are left to the engine, which skips them.
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
const MAX_EXCLUDE_CHARS: usize = 16_000;
const LINE_MAX_UNITS: usize = 512;
const TIMEOUT: Duration = Duration::from_secs(30);
const CRLF_PREFIX: &str = "(*ANYCRLF)(?m)";

/// Each git grep holds up to four files in memory, so four run at a time.
static RUNNING: Semaphore = Semaphore::const_new(4);

static NO_PCRE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new("(?i)USE_LIBPCRE|Perl-compatible").ok());

struct Pass {
    /// Looks at ignored files too, for those a `.ignore` takes back.
    ignored_too: bool,
    pathspecs: Vec<String>,
}

pub(super) struct Passes {
    main: Pass,
    reincluded: Option<Pass>,
}

/// The scan of one moment, shared by the searches that arrive during it.
pub(super) type Planned = Arc<OnceCell<Option<Arc<Passes>>>>;

#[derive(Clone, Copy)]
struct Options {
    regex: bool,
    ignore_case: bool,
    max_per_file: usize,
    only_matching: bool,
    whole_word: bool,
}

/// The records of `git grep -z`: NUL-ended fields, then the line.
fn records(stdout: &str, fields: usize, truncated: bool) -> Vec<Vec<&str>> {
    let mut found = Vec::new();
    let mut rest = stdout;
    'records: while !rest.is_empty() {
        let mut record = Vec::with_capacity(fields);
        for _ in 0..fields - 1 {
            let Some((field, after)) = rest.split_once('\0') else {
                break 'records;
            };
            record.push(field);
            rest = after;
        }
        match rest.split_once('\n') {
            Some((line, after)) => {
                record.push(line);
                found.push(record);
                rest = after;
            }
            None => {
                if !truncated {
                    record.push(rest);
                    found.push(record);
                }
                break;
            }
        }
    }
    found
}

/// The start of `line` that fits in `units`, without splitting a character.
fn prefix(line: &str, units: usize) -> &str {
    let mut used = 0;
    for (at, ch) in line.char_indices() {
        used += ch.len_utf16();
        if used > units {
            return &line[..at];
        }
    }
    line
}

impl Index {
    /// The pathspecs that keep a pass away from every file over the size cap,
    /// or `None` when they cannot be listed or would not fit.
    async fn oversized_excludes(&self, listed: &[String]) -> Option<Vec<String>> {
        let mut seen = HashSet::new();
        let mut paths = Vec::new();
        let mut pending = Vec::new();
        let done = {
            let mut sink = |chunk: &[u8]| {
                pending.extend_from_slice(chunk);
                let mut start = 0;
                while let Some(length) = pending[start..].iter().position(|b| *b == 0) {
                    let path = String::from_utf8_lossy(&pending[start..start + length]);
                    start += length + 1;
                    if seen.insert(path.clone().into_owned()) {
                        paths.push(path.into_owned());
                    }
                }
                pending.drain(..start);
            };
            let mut args: Vec<&str> = vec![
                "-c",
                "core.fsmonitor=false",
                "ls-files",
                "--cached",
                "--others",
                "-z",
            ];
            args.extend(listed.iter().map(String::as_str));
            let invoke = Invoke::new(
                "WorkspaceSearchIndex.gitGrepSizeScan",
                self.cwd.as_ref(),
                args,
            )
            .allow_failure()
            .timeout(TIMEOUT)
            .max_output(0)
            .on_stdout(&mut sink);
            self.git.attempt(invoke).await
        };
        if done?.exit_code != 0 {
            return None;
        }
        let cwd = self.cwd.clone();
        blocking(move || {
            let mut excludes: Vec<String> = Vec::new();
            let mut length = 0;
            for path in paths {
                // Like git grep, which reads regular files and follows no link.
                let oversized = std::fs::symlink_metadata(node_path::join(&cwd, &path))
                    .is_ok_and(|info| info.is_file() && info.size() > MAX_FILE_BYTES);
                if !oversized {
                    continue;
                }
                let exclude = format!(":(exclude,literal){path}");
                length += utf16_len(&exclude) + usize::from(!excludes.is_empty());
                if length > MAX_EXCLUDE_CHARS {
                    return None;
                }
                excludes.push(exclude);
            }
            Some(excludes)
        })
        .await
    }

    /// Like the engine, a `.ignore` re-include overrules git's ignore rules,
    /// so those paths are searched in a second pass.
    async fn plan_passes(&self) -> Option<Arc<Passes>> {
        let excludes = self
            .oversized_excludes(&["--exclude-standard".to_owned()])
            .await?;
        let main = Pass {
            ignored_too: false,
            pathspecs: if excludes.is_empty() {
                Vec::new()
            } else {
                std::iter::once(".".to_owned()).chain(excludes).collect()
            },
        };
        let mut reincluded: Vec<String> = self
            .ignored()
            .reincluded
            .iter()
            .map(|path| format!(":(literal){path}"))
            .collect();
        if reincluded.is_empty() {
            return Some(Arc::new(Passes {
                main,
                reincluded: None,
            }));
        }
        let listed: Vec<String> = std::iter::once("--".to_owned())
            .chain(reincluded.iter().cloned())
            .collect();
        reincluded.extend(self.oversized_excludes(&listed).await?);
        Some(Arc::new(Passes {
            main,
            reincluded: Some(Pass {
                ignored_too: true,
                pathspecs: reincluded,
            }),
        }))
    }

    async fn shared_passes(&self) -> Option<Arc<Passes>> {
        let planned = Arc::clone(locked(&self.planned).get_or_insert_with(Planned::default));
        let passes = planned.get_or_init(|| self.plan_passes()).await.clone();
        let mut slot = locked(&self.planned);
        if slot.as_ref().is_some_and(|s| Arc::ptr_eq(s, &planned)) {
            *slot = None;
        }
        passes
    }

    async fn grep_pass(&self, pattern: &str, options: Options, pass: &Pass) -> Option<Done> {
        let count = options.max_per_file.to_string();
        let mut args: Vec<&str> = vec![
            "-c",
            "core.quotePath=false",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "grep.column=false",
            "-c",
            "grep.fullName=false",
            // Each thread holds one whole file in memory.
            "-c",
            "grep.threads=4",
            "-c",
            "submodule.recurse=false",
            "grep",
            "--untracked",
        ];
        if pass.ignored_too {
            args.push("--no-exclude-standard");
        }
        args.extend(["--no-color", "-I", "-n", "-z", "-m", &count]);
        if options.only_matching {
            args.extend(["-o", "--column"]);
        }
        if options.ignore_case {
            args.push("-i");
        }
        if options.whole_word {
            args.push("-w");
        }
        args.extend([if options.regex { "-P" } else { "-F" }, "-e", pattern]);
        if !pass.pathspecs.is_empty() {
            args.push("--");
            args.extend(pass.pathspecs.iter().map(String::as_str));
        }
        let args: Vec<OsString> = args.into_iter().map(OsString::from).collect();
        let mut invoke = Invoke::new("WorkspaceSearchIndex.gitGrep", self.cwd.as_ref(), args)
            .allow_failure()
            .timeout(TIMEOUT)
            .max_output(MAX_OUTPUT);
        if let Some(locale) = self.git.utf8_locale() {
            invoke = invoke.var("LC_ALL", locale);
        }
        let _permit = RUNNING.acquire().await.ok()?;
        self.git.attempt(invoke).await
    }

    async fn git_grep(&self, pattern: &str, options: Options, passes: &Passes) -> Option<Done> {
        let main = self.grep_pass(pattern, options, &passes.main).await?;
        let Some(second) = &passes.reincluded else {
            return Some(main);
        };
        // A truncated first pass ends inside a record: nothing can follow it.
        if main.exit_code > 1 || main.stdout_truncated {
            return Some(main);
        }
        let reincluded = self.grep_pass(pattern, options, second).await?;
        if reincluded.exit_code > 1 {
            return Some(reincluded);
        }
        Some(Done {
            exit_code: main.exit_code.min(reincluded.exit_code),
            stdout: main.stdout + &reincluded.stdout,
            stdout_truncated: reincluded.stdout_truncated,
            ..main
        })
    }

    /// `searchContentsWithGit`. `None` when git cannot search this folder or
    /// would read the query otherwise than the engine.
    pub(super) async fn search_with_git(
        &self,
        input: &ContentQuery,
        prefilter: bool,
    ) -> Option<ContentResult> {
        let words = split_words(&input.query);
        if words.len() > 1 && words.iter().any(|w| is_grep_filter_word(w)) {
            return None;
        }
        let passes = self.shared_passes().await?;
        // git's -i follows the locale, so accented literals get the folds.
        let folded = (!input.use_regex && !input.case_sensitive && folds_case(&input.query))
            .then(|| fold_literal(&input.query));
        let mut options = Options {
            regex: input.use_regex || folded.is_some(),
            ignore_case: !input.case_sensitive && folded.is_none(),
            max_per_file: MAX_MATCHES_PER_FILE + 1,
            only_matching: false,
            whole_word: prefilter,
        };
        // git hands PCRE2 a CRLF line with its `\r`. A query that sets its own
        // start-of-pattern options keeps them.
        let pattern = if input.use_regex && !input.query.starts_with("(*") {
            format!("{CRLF_PREFIX}{}", input.query)
        } else {
            input.query.clone()
        };
        let mut regex = input.use_regex;
        let mut fallback_error = None;
        let mut result = self
            .git_grep(folded.as_deref().unwrap_or(&pattern), options, &passes)
            .await;
        if let Some(failed) = result.as_ref().filter(|r| regex && r.exit_code == 128) {
            if NO_PCRE.as_ref().is_some_and(|r| r.is_match(&failed.stderr)) {
                return None;
            }
            // The engine searches an invalid pattern as a literal and says why.
            let first = trim(&failed.stderr).split('\n').next().unwrap_or_default();
            let first = if first.is_empty() {
                "Invalid regex"
            } else {
                first
            };
            fallback_error = Some(first.replacen(CRLF_PREFIX, "", 1));
            regex = false;
            options.regex = false;
            result = self.git_grep(&input.query, options, &passes).await;
        }
        let result = result.filter(|r| r.exit_code <= 1)?;

        // Per line: the first match's column and every match's text.
        let mut texts: HashMap<(String, String), (usize, Vec<String>)> = HashMap::new();
        let mut ranges_truncated = false;
        if regex && result.exit_code == 0 {
            let narrowed = self.narrowed(&passes, &result);
            // git finds the ranges too: the user's pattern might backtrack
            // without bound elsewhere.
            let only = Options {
                only_matching: true,
                ..options
            };
            let ranges = self
                .git_grep(&pattern, only, narrowed.as_ref().unwrap_or(&passes))
                .await
                .filter(|r| r.exit_code <= 1)?;
            ranges_truncated = ranges.stdout_truncated;
            if ranges.exit_code == 0 {
                for record in records(&ranges.stdout, 4, ranges.stdout_truncated) {
                    let [path, line, column, text] = record[..] else {
                        continue;
                    };
                    texts
                        .entry((path.to_owned(), line.to_owned()))
                        .or_insert_with(|| (column.parse().unwrap_or(0), Vec::new()))
                        .1
                        .push(text.to_owned());
                }
            }
        }
        let literal = if regex {
            None
        } else {
            let fold = !input.case_sensitive && folded.is_none();
            let pattern = folded.unwrap_or_else(|| escape_regexp(&input.query));
            Some(
                RegexBuilder::new(&pattern)
                    .case_insensitive(fold)
                    .build()
                    .ok()?,
            )
        };
        let found = Found {
            cwd: self.cwd.clone(),
            input: input.clone(),
            prefilter,
            result,
            literal,
            texts,
            ranges_truncated,
        };
        let mut answer = blocking(move || found.read()).await?;
        answer.fallback_error = fallback_error;
        Some(answer)
    }

    /// The ranges need only the files with matches, when one complete pass
    /// names them all.
    fn narrowed(&self, passes: &Passes, result: &Done) -> Option<Passes> {
        if passes.reincluded.is_some() || result.stdout_truncated || result.stdout_invalid_utf8 {
            return None;
        }
        let mut seen = HashSet::new();
        let mut pathspecs: Vec<String> = records(&result.stdout, 3, false)
            .iter()
            .filter_map(|record| record.first())
            .filter(|file| !file.is_empty() && seen.insert(**file))
            .map(|file| format!(":(literal){file}"))
            .collect();
        if pathspecs.is_empty() {
            return None;
        }
        pathspecs.extend(passes.main.pathspecs.iter().filter(|s| *s != ".").cloned());
        let length: usize = pathspecs.iter().map(|s| utf16_len(s) + 1).sum::<usize>() - 1;
        (length <= MAX_EXCLUDE_CHARS).then_some(Passes {
            main: Pass {
                ignored_too: passes.main.ignored_too,
                pathspecs,
            },
            reincluded: None,
        })
    }
}

/// What git found, to be turned into matches off the async threads.
struct Found {
    cwd: String,
    input: ContentQuery,
    prefilter: bool,
    result: Done,
    literal: Option<Regex>,
    texts: HashMap<(String, String), (usize, Vec<String>)>,
    ranges_truncated: bool,
}

impl Found {
    /// `None` when the engine has to look further for whole words.
    fn read(self) -> Option<ContentResult> {
        let Self {
            cwd,
            input,
            prefilter,
            result,
            literal,
            texts,
            ranges_truncated,
        } = self;
        let mut decider = Decider::new(&cwd);
        let mut folders: HashMap<String, bool> = HashMap::new();
        // What `.ignore` files exclude, which git cannot evaluate.
        let mut is_excluded = |path: &str| {
            let segments: Vec<&str> = path.split('/').collect();
            (1..=segments.len()).any(|depth| {
                let candidate = segments[..depth].join("/");
                let folder = depth < segments.len();
                if folder && let Some(&ignored) = folders.get(&candidate) {
                    return ignored;
                }
                let ignored = decider.decide(&candidate, folder) == Some(Decision::Ignored);
                if folder {
                    folders.insert(candidate, ignored);
                }
                ignored
            })
        };
        let mut matches = Vec::new();
        let mut per_file: HashMap<String, usize> = HashMap::new();
        let mut file_capped = false;
        let mut ranges_cut_off = false;
        // git lists a file's lines together.
        let mut previous: Option<&str> = None;
        let mut candidates = 0;
        let mut excluded = false;
        for record in records(&result.stdout, 3, result.stdout_truncated) {
            let [path, number, raw] = record[..] else {
                continue;
            };
            if previous != Some(path) {
                previous = Some(path);
                candidates = 0;
                excluded = is_excluded(path);
            }
            if excluded {
                continue;
            }
            let found = texts.get(&(path.to_owned(), number.to_owned()));
            // Lines past the cut of a truncated ranges run have none.
            if ranges_truncated && found.is_none() {
                ranges_cut_off = true;
                break;
            }
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let content = prefix(line, LINE_MAX_UNITS);
            let ranges: Vec<Range> = match &literal {
                Some(literal) => find_word_ranges(
                    if input.whole_word { line } else { content },
                    literal,
                    input.whole_word,
                ),
                None => {
                    let length = utf16_len(line);
                    let units = Units::of(line);
                    // A match can take in the `\r` that `line` leaves out.
                    found
                        .map(|(column, texts)| locate_matches(raw, *column, texts))
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|r| r.start < length)
                        .map(|r| Range {
                            start: r.start,
                            end: r.end.min(length),
                        })
                        .filter(|r| !input.whole_word || units.is_whole_word(*r))
                        .collect()
                }
            };
            let in_file = per_file.get(path).copied().unwrap_or(0);
            // git's -w takes non-ASCII letters for separators. If rejected
            // lines used up -m, the engine has to look later in the file.
            candidates += 1;
            if prefilter
                && candidates == MAX_MATCHES_PER_FILE + 1
                && (ranges.is_empty() || in_file < MAX_MATCHES_PER_FILE)
            {
                return None;
            }
            if input.whole_word && ranges.is_empty() {
                continue;
            }
            if in_file >= MAX_MATCHES_PER_FILE {
                file_capped = true;
                continue;
            }
            per_file.insert(path.to_owned(), in_file + 1);
            let length = utf16_len(content);
            matches.push(ContentMatch {
                path: path.to_owned(),
                line_number: number.parse().unwrap_or(0),
                line: content.to_owned(),
                // A match past the shown line keeps the line without it.
                ranges: ranges.into_iter().filter(|r| r.end <= length).collect(),
            });
            if matches.len() > input.limit {
                break;
            }
        }
        let truncated =
            matches.len() > input.limit || file_capped || result.stdout_truncated || ranges_cut_off;
        matches.truncate(input.limit);
        Some(ContentResult {
            matches,
            truncated,
            fallback_error: None,
        })
    }
}
