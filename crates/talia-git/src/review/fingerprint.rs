//! What tells a client that a file of the preview is still the one it has
//! (`includeFileFingerprints`): the modes and blob ids git compared, and how
//! git would convert the bytes. Where that cannot be known there is none, and
//! the client reads the file again.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest as _, Sha256};
use talia_contracts::TrimmedNonEmptyString;
use talia_contracts_rpc::ReviewDiffFileStat;
use tokio::io::AsyncReadExt as _;

use crate::checkpoints::git_bool;
use crate::core::Exec;
use crate::driver::{GitDriver, resolve_path};
use crate::error::{Error, Result};
use crate::patch_path::unquote;
use crate::process::Env;
use crate::status::parse::{Numstat, RawMeta};

use super::METADATA_MAX_OUTPUT_BYTES;

const MAX_BYTES: usize = 128 * 1024;
const TOTAL_BYTES: usize = 1024 * 1024;
const PATHSPEC_CHUNK: usize = 8_000;
const EMPTY_BLOBS: [&str; 2] = [
    " e69de29bb2d1d6434b8b29ae775ad8c2e48c5391 0",
    " 473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813 0",
];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn short(bytes: &[u8]) -> String {
    let mut digest = hex(&Sha256::digest(bytes));
    digest.truncate(16);
    digest
}

fn prefix(oid: &str) -> &str {
    oid.get(..16).unwrap_or(oid)
}

fn is_zero(oid: &str) -> bool {
    !oid.is_empty() && oid.bytes().all(|b| b == b'0')
}

/// The id git would give these bytes as a blob.
fn blob_id(bytes: &[u8], length: usize) -> String {
    let mut object = format!("blob {}\0", bytes.len()).into_bytes();
    object.extend_from_slice(bytes);
    if length == 64 {
        hex(&Sha256::digest(&object))
    } else {
        let algorithm = &ring::digest::SHA1_FOR_LEGACY_USE_ONLY;
        hex(ring::digest::digest(algorithm, &object).as_ref())
    }
}

fn crlf_to_lf(bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(bytes.len());
    for (at, &byte) in bytes.iter().enumerate() {
        if byte != b'\r' || bytes.get(at + 1) != Some(&b'\n') {
            result.push(byte);
        }
    }
    result
}

#[derive(Clone, Debug)]
enum NewContent {
    /// The blob git compared.
    Oid(String),
    /// The bytes of the work tree, with the path git may convert them for.
    Bytes {
        bytes: Arc<Vec<u8>>,
        filter_path: Option<String>,
        /// The index holds LF-only text or the empty blob, so it cannot keep
        /// git from converting CRLF.
        lf_index: bool,
    },
}

/// What a single-file read hashed, so the patch's header can confirm that git
/// diffed the same.
#[derive(Debug)]
pub(crate) struct Shown {
    meta: RawMeta,
    binary: bool,
    new_content: NewContent,
}

#[derive(Debug)]
struct Hashed {
    hash: String,
    bytes: Arc<Vec<u8>>,
}

#[derive(Debug)]
struct Config {
    digest: String,
    external_clean_filters: HashSet<String>,
    auto_crlf: bool,
}

#[derive(Debug)]
struct Attributes {
    encoded: String,
    filter: Option<String>,
    auto_eol: Option<bool>,
    may_convert: bool,
}

#[derive(Clone, Debug, Default)]
struct IndexEntry {
    entry: String,
    lf_index: bool,
}

struct Conversion {
    payload: String,
    encoded: bool,
    auto_eol: bool,
    may_convert: bool,
}

/// The index a lookup was made in, and the path.
type Key = (OsString, String);

fn key(env: &Env, path: &str) -> Key {
    let index = env.get(std::ffi::OsStr::new("GIT_INDEX_FILE"));
    (index.cloned().unwrap_or_default(), path.to_owned())
}

/// What one request reads once, however many comparisons it makes.
pub(crate) struct Fingerprints {
    cwd: PathBuf,
    enabled: bool,
    single_file: bool,
    unreserved: usize,
    worktree: HashMap<PathBuf, Option<Arc<Hashed>>>,
    links: HashMap<PathBuf, Option<Arc<Hashed>>>,
    config: Option<Option<Arc<Config>>>,
    attributes: HashMap<Key, Option<Arc<Attributes>>>,
    index: HashMap<Key, Option<IndexEntry>>,
}

impl Fingerprints {
    pub fn new(cwd: &Path, enabled: bool, single_file: bool) -> Self {
        Self {
            cwd: cwd.to_owned(),
            enabled,
            single_file,
            unreserved: TOTAL_BYTES,
            worktree: HashMap::new(),
            links: HashMap::new(),
            config: None,
            attributes: HashMap::new(),
            index: HashMap::new(),
        }
    }

    pub fn forget(&mut self) {
        self.worktree.clear();
        self.links.clear();
        self.config = None;
        self.attributes.clear();
        self.index.clear();
    }

    /// Only a path below the root.
    fn file_path(&self, path: &str) -> Option<PathBuf> {
        let full = resolve_path(&self.cwd, path);
        (full != self.cwd && full.starts_with(&self.cwd)).then_some(full)
    }
}

pub(crate) struct Sides<'a> {
    pub compares_worktree: bool,
    pub probe_eol: bool,
    pub env: &'a Env,
}

struct Pending {
    old_tag: String,
    status: String,
}

enum Entry {
    Done,
    /// Git's own ids, or a link's target.
    Resolved(Pending, String, NewContent),
    /// A work tree file to hash.
    File(Pending, PathBuf),
}

fn parse_attributes(stdout: &str, paths: &[String]) -> Option<HashMap<String, Attributes>> {
    if !stdout.is_empty() && !stdout.ends_with('\0') {
        return None;
    }
    let fields: Vec<&str> = stdout
        .strip_suffix('\0')
        .map_or_else(Vec::new, |body| body.split('\0').collect());
    if !fields.len().is_multiple_of(3) {
        return None;
    }
    type Read<'a> = (Vec<String>, Option<&'a str>, Option<bool>, bool);
    let mut by_path: HashMap<&str, Read<'_>> = paths
        .iter()
        .map(|path| (path.as_str(), Read::default()))
        .collect();
    let units = talia_prims::js::utf16_len;
    for &[path, attr, value] in fields.as_chunks::<3>().0 {
        let entry = by_path.get_mut(path)?;
        entry
            .0
            .push(format!("{}:{attr}={}:{value}", units(attr), units(value)));
        if matches!(attr, "ident" | "working-tree-encoding" | "filter") {
            entry.3 = true;
        }
        if attr == "filter" {
            entry.1 = Some(value);
        } else if attr == "text" {
            entry.2 = Some(value == "auto");
        } else if attr == "eol" || attr == "crlf" {
            entry.2.get_or_insert(false);
        }
    }
    let parsed = by_path.into_iter().map(|(path, read)| {
        let (mut entries, filter, auto_eol, may_convert) = read;
        entries.sort();
        let attributes = Attributes {
            encoded: entries.join("\0"),
            filter: filter.map(str::to_owned),
            auto_eol,
            may_convert: may_convert || auto_eol.is_some(),
        };
        (path.to_owned(), attributes)
    });
    Some(parsed.collect())
}

fn parse_config(stdout: &str) -> Option<Config> {
    let body = stdout.strip_suffix('\0')?;
    let mut auto_crlf = false;
    let mut clean = HashMap::new();
    let mut process = HashMap::new();
    for record in body.split('\0') {
        let (name, value) = match record.split_once('\n') {
            Some((name, value)) => (name, Some(value)),
            None => (record, None),
        };
        if name == "core.autocrlf" {
            auto_crlf = value.is_some_and(|v| v.eq_ignore_ascii_case("input")) || git_bool(value);
        }
        let Some(filter) = name.strip_prefix("filter.") else {
            continue;
        };
        // A key without a value counts as set; an empty one switches off.
        let active = value.is_none_or(|v| !v.is_empty());
        if let Some(filter) = filter.strip_suffix(".clean") {
            clean.insert(filter.to_owned(), active);
        } else if let Some(filter) = filter.strip_suffix(".process") {
            process.insert(filter.to_owned(), active);
        }
    }
    let external_clean_filters = clean
        .into_iter()
        .chain(process)
        .filter_map(|(name, active)| active.then_some(name))
        .collect();
    Some(Config {
        digest: hex(&Sha256::digest(stdout.as_bytes())),
        external_clean_filters,
        auto_crlf,
    })
}

fn unless_cancelled<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::Cancelled) => Err(Error::Cancelled),
        Err(_) => Ok(None),
    }
}

/// The header a patch section has about the file.
#[derive(Default)]
struct Header<'a> {
    oids: Option<(&'a str, &'a str)>,
    old_mode: Option<&'a str>,
    new_mode: Option<&'a str>,
    binary: bool,
    hunks: bool,
    renamed_from: Option<String>,
    renamed_to: Option<String>,
}

fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_mode(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| (b'0'..=b'7').contains(&b))
}

fn index_line(rest: &str) -> Option<(&str, &str, Option<&str>)> {
    let (oids, mode) = match rest.split_once(' ') {
        Some((oids, mode)) => (oids, Some(mode)),
        None => (rest, None),
    };
    let (old, new) = oids.split_once("..")?;
    (is_hex(old) && is_hex(new) && mode.is_none_or(is_mode)).then_some((old, new, mode))
}

fn parse_header(section: &str) -> Header<'_> {
    let mut header = Header::default();
    for line in section.split('\n') {
        if line.starts_with("@@") {
            header.hunks = true;
            break;
        }
        let mode = |prefix: &str| line.strip_prefix(prefix).filter(|mode| is_mode(mode));
        if let Some((old, new, both)) = line.strip_prefix("index ").and_then(index_line) {
            header.oids = Some((old, new));
            if both.is_some() {
                header.old_mode = both;
                header.new_mode = both;
            }
        } else if let Some(old) = mode("old mode ") {
            header.old_mode = Some(old);
        } else if let Some(new) = mode("new mode ") {
            header.new_mode = Some(new);
        } else if let Some(new) = mode("new file mode ") {
            header.old_mode = Some("000000");
            header.new_mode = Some(new);
        } else if let Some(old) = mode("deleted file mode ") {
            header.old_mode = Some(old);
            header.new_mode = Some("000000");
        } else if let Some(from) = line.strip_prefix("rename from ") {
            header.renamed_from = Some(unquote(from));
        } else if let Some(to) = line.strip_prefix("rename to ") {
            header.renamed_to = Some(unquote(to));
        } else if line.starts_with("Binary files ") && line.ends_with(" differ") {
            header.binary = true;
        }
    }
    header
}

/// One section for each file, in the order of the numstat records.
pub(crate) fn sections(patch: &str) -> Vec<&str> {
    let mut starts = Vec::new();
    let mut at = 0;
    for line in patch.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            starts.push(at);
        }
        at += line.len();
    }
    starts.push(patch.len());
    starts
        .windows(2)
        .map(|pair| &patch[pair[0]..pair[1]])
        .collect()
}

impl GitDriver {
    async fn conversion_config(&self, cwd: &Path) -> Result<Option<Config>> {
        let server = &self.vcs.settings.env;
        // Replace refs change the diffed content but not the ids hashed here.
        let replaced = server.get(std::ffi::OsStr::new("GIT_REPLACE_REF_BASE"));
        if replaced.is_some_and(|base| !base.is_empty()) {
            return Ok(None);
        }
        let mut config = Exec::new(
            "GitVcsDriver.getReviewDiffPreview.conversionConfig",
            cwd,
            [
                "config",
                "--includes",
                "--null",
                "--get-regexp",
                r"^(core\.|diff\.|filter\.)",
            ],
        )
        .allow_failure()
        .max_output(MAX_BYTES);
        // Only `git config` honors it; `git diff` reads the whole stack.
        config.unset.push("GIT_CONFIG");
        let refs = Exec::new(
            "GitVcsDriver.getReviewDiffPreview.replaceRefs",
            cwd,
            [
                "for-each-ref",
                "--count=1",
                "--format=%(refname)",
                "refs/replace/",
            ],
        );
        let (config, refs) = tokio::join!(self.run_git(config), self.run_git(refs));
        let (Some(config), Some(refs)) = (unless_cancelled(config)?, unless_cancelled(refs)?)
        else {
            return Ok(None);
        };
        // Git exits 1 when no key matches, even if tracing wrote to stderr.
        let complete = config.exit_code == 0 || (config.exit_code == 1 && config.stdout.is_empty());
        if !refs.stdout.is_empty() || config.stdout_truncated || !complete {
            return Ok(None);
        }
        if config.stdout.is_empty() {
            return Ok(Some(Config {
                digest: String::new(),
                external_clean_filters: HashSet::new(),
                auto_crlf: false,
            }));
        }
        Ok(parse_config(&config.stdout))
    }

    async fn read_attributes(
        &self,
        context: &mut Fingerprints,
        paths: &[String],
        env: &Env,
    ) -> Result<()> {
        let missing: Vec<String> = paths
            .iter()
            .filter(|path| !context.attributes.contains_key(&key(env, path)))
            .cloned()
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let input = format!("{}\0", missing.join("\0"));
        let exec = Exec::new(
            "GitVcsDriver.getReviewDiffPreview.attributes",
            &context.cwd,
            ["check-attr", "--all", "-z", "--stdin"],
        )
        .env(env)
        .stable()
        .allow_failure()
        .stdin(input.as_bytes())
        .max_output(METADATA_MAX_OUTPUT_BYTES);
        let ran = unless_cancelled(self.run_git(exec).await)?;
        let mut found = ran
            .filter(|ran| {
                let unreadable = ran.stderr.to_ascii_lowercase();
                ran.exit_code == 0
                    && !unreadable.starts_with("warning: unable to access ")
                    && !unreadable.contains("\nwarning: unable to access ")
            })
            .and_then(|ran| parse_attributes(&ran.stdout, &missing))
            .unwrap_or_default();
        for path in missing {
            let attributes = found.remove(&path).map(Arc::new);
            context.attributes.insert(key(env, &path), attributes);
        }
        Ok(())
    }

    /// `mode oid stage` of every stage of each path, empty when it has none.
    /// With `eol`, whether that is one regular file without CRLF.
    async fn read_index_entries(
        &self,
        cwd: &Path,
        paths: &[String],
        env: &Env,
        eol: bool,
    ) -> Result<Option<HashMap<String, IndexEntry>>> {
        // `ls-files` takes no pathspecs on stdin.
        let mut chunks: Vec<(Vec<String>, usize)> = Vec::new();
        for path in paths {
            let spec = format!(":(top,literal){path}");
            let length = talia_prims::js::utf16_len(&spec);
            match chunks.last_mut() {
                Some((chunk, size)) if *size + length <= PATHSPEC_CHUNK => {
                    *size += length + 1;
                    chunk.push(spec);
                }
                _ => chunks.push((vec![spec], length)),
            }
        }
        let mut entries: HashMap<String, IndexEntry> = paths
            .iter()
            .map(|path| (path.clone(), IndexEntry::default()))
            .collect();
        for (chunk, _) in chunks {
            let mut args = vec!["ls-files", "--stage"];
            if eol {
                args.push("--eol");
            }
            args.extend(["-z", "--"]);
            args.extend(chunk.iter().map(String::as_str));
            let mut exec = Exec::new("GitVcsDriver.getReviewDiffPreview.indexEntries", cwd, args)
                .env(env)
                .allow_failure()
                .max_output(METADATA_MAX_OUTPUT_BYTES);
            // `--eol` reads the blob; a missing one must not be fetched.
            if eol {
                exec = exec.var("GIT_NO_LAZY_FETCH", "1");
            }
            let Some(ran) = unless_cancelled(self.run_git(exec).await)? else {
                return Ok(None);
            };
            if ran.exit_code != 0 || ran.stdout_truncated {
                return Ok(None);
            }
            for record in ran.stdout.split('\0').filter(|r| !r.is_empty()) {
                let Some((stage, rest)) = record.split_once('\t') else {
                    return Ok(None);
                };
                let path = if eol {
                    match rest.split_once('\t') {
                        Some((_, path)) => path,
                        None => return Ok(None),
                    }
                } else {
                    rest
                };
                // A literal pathspec also matches below a folder of that name.
                let Some(current) = entries.get_mut(path) else {
                    continue;
                };
                current.lf_index = eol
                    && current.entry.is_empty()
                    && is_regular_stage_zero(stage)
                    && (rest.starts_with("i/lf ")
                        || EMPTY_BLOBS.iter().any(|blob| stage.ends_with(blob)));
                current.entry.push_str(stage);
                current.entry.push(';');
            }
        }
        Ok(Some(entries))
    }

    async fn inspect(
        &self,
        context: &mut Fingerprints,
        meta: &RawMeta,
        file: &ReviewDiffFileStat,
        sides: &Sides<'_>,
    ) -> Result<Entry> {
        let pending = Pending {
            old_tag: format!(
                "{}:{}:{}",
                meta.old_mode,
                meta.new_mode,
                prefix(&meta.old_oid)
            ),
            status: meta.status.clone(),
        };
        // A dirty submodule can report the id of a commit, so it gets none.
        if meta.new_mode == "160000" && (sides.compares_worktree || is_zero(&meta.new_oid)) {
            return Ok(Entry::Done);
        }
        let Some(full) = context.file_path(&file.path) else {
            return Ok(Entry::Done);
        };
        if let Some(previous) = &file.previous_path
            && context.file_path(previous).is_none()
        {
            return Ok(Entry::Done);
        }
        // Rename detection hashes an added file only when the diff also deletes
        // one, so its id depends on the rest of the diff.
        let hashes_worktree =
            is_zero(&meta.new_oid) || (sides.compares_worktree && meta.status == "A");
        if meta.new_mode == "000000" || !hashes_worktree {
            let content = NewContent::Oid(meta.new_oid.clone());
            let tag = prefix(&meta.new_oid).to_owned();
            return Ok(Entry::Resolved(pending, tag, content));
        }
        if meta.new_mode != "120000" {
            return Ok(Entry::File(pending, full));
        }
        if !context.links.contains_key(&full) {
            let target = tokio::fs::read_link(&full).await.ok().map(|target| {
                let bytes = target.to_string_lossy().into_owned().into_bytes();
                Arc::new(Hashed {
                    hash: short(&bytes),
                    bytes: Arc::new(bytes),
                })
            });
            context.links.insert(full.clone(), target);
        }
        Ok(match context.links.get(&full).and_then(Option::as_ref) {
            None => Entry::Done,
            Some(target) => Entry::Resolved(
                pending,
                format!("link-{}", target.hash),
                NewContent::Bytes {
                    bytes: Arc::clone(&target.bytes),
                    filter_path: None,
                    lf_index: false,
                },
            ),
        })
    }

    /// Files above the budget get no fingerprint.
    async fn hash_file(context: &mut Fingerprints, full: &Path) -> Option<Arc<Hashed>> {
        if let Some(hashed) = context.worktree.get(full) {
            return hashed.clone();
        }
        let meta = tokio::fs::metadata(full).await.ok()?;
        let size = usize::try_from(meta.len()).unwrap_or(usize::MAX);
        if !meta.is_file() || size > MAX_BYTES || context.unreserved < size {
            return None;
        }
        context.unreserved -= size;
        let read = async {
            let mut bytes = Vec::with_capacity(size);
            let file = tokio::fs::File::open(full).await?;
            file.take(MAX_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await?;
            std::io::Result::Ok(bytes)
        };
        let bytes = read.await.ok().filter(|bytes| {
            // It may have changed since it was measured.
            let grown = bytes.len().saturating_sub(size);
            bytes.len() <= MAX_BYTES && grown <= context.unreserved
        });
        let hashed = match bytes {
            Some(bytes) => {
                context.unreserved += size.saturating_sub(bytes.len());
                context.unreserved -= bytes.len().saturating_sub(size);
                Some(Arc::new(Hashed {
                    hash: short(&bytes),
                    bytes: Arc::new(bytes),
                }))
            }
            None => {
                context.unreserved += size;
                None
            }
        };
        context.worktree.insert(full.to_owned(), hashed.clone());
        hashed
    }

    async fn conversions(
        &self,
        context: &mut Fingerprints,
        files: &[ReviewDiffFileStat],
        entries: &[Entry],
        env: &Env,
    ) -> Result<Vec<Option<Conversion>>> {
        let mut paths: Vec<String> = files
            .iter()
            .zip(entries)
            .filter(|(_, entry)| !matches!(entry, Entry::Done))
            .flat_map(|(file, _)| std::iter::once(&file.path).chain(&file.previous_path))
            .cloned()
            .collect();
        paths.sort();
        paths.dedup();
        if paths.is_empty() {
            return Ok(files.iter().map(|_| None).collect());
        }
        let config = match &context.config {
            Some(config) => config.clone(),
            None => {
                let config = self.conversion_config(&context.cwd).await?.map(Arc::new);
                context.config = Some(config.clone());
                config
            }
        };
        self.read_attributes(context, &paths, env).await?;
        let conversions = files.iter().zip(entries).map(|(file, entry)| {
            if matches!(entry, Entry::Done) {
                return None;
            }
            let config = config.as_deref()?;
            let attributes = |path: &str| context.attributes.get(&key(env, path))?.as_deref();
            let own = attributes(&file.path)?;
            let previous = match &file.previous_path {
                Some(previous) => Some(attributes(previous)?),
                None => None,
            };
            // A clean filter's script can change without anything read here
            // changing.
            if !matches!(entry, Entry::Resolved(..))
                && own
                    .filter
                    .as_ref()
                    .is_some_and(|filter| config.external_clean_filters.contains(filter))
            {
                return None;
            }
            let mut payload = format!("cfg:{}\0p:{}", config.digest, own.encoded);
            if let Some(previous) = previous {
                payload.push_str("\0prev:");
                payload.push_str(&previous.encoded);
            }
            Some(Conversion {
                payload,
                encoded: own.encoded.contains(":working-tree-encoding="),
                auto_eol: own.auto_eol.unwrap_or(config.auto_crlf),
                may_convert: own.may_convert || config.auto_crlf,
            })
        });
        Ok(conversions.collect())
    }

    /// The files with their fingerprints, and for a single-file read what each
    /// fingerprint hashed.
    pub(crate) async fn attach_fingerprints(
        &self,
        context: &mut Fingerprints,
        parsed: &Numstat,
        mut files: Vec<ReviewDiffFileStat>,
        sides: Sides<'_>,
    ) -> Result<(Vec<ReviewDiffFileStat>, Vec<Option<Shown>>)> {
        let mut shown: Vec<Option<Shown>> = files.iter().map(|_| None).collect();
        if !context.enabled {
            return Ok((files, shown));
        }
        let mut entries = Vec::with_capacity(files.len());
        for file in &files {
            entries.push(match parsed.raw.get(&file.path) {
                Some(meta) => self.inspect(context, meta, file, &sides).await?,
                None => Entry::Done,
            });
        }
        let conversions = self
            .conversions(context, &files, &entries, sides.env)
            .await?;
        let mut contents = Vec::with_capacity(files.len());
        for (entry, conversion) in entries.iter().zip(&conversions) {
            contents.push(match (entry, conversion) {
                (Entry::File(_, full), Some(_)) => Self::hash_file(context, full).await,
                _ => None,
            });
        }

        // Git consults the index only for automatic CRLF conversion. An
        // encoding can bring CR in while decoding.
        let mut consulted = Vec::new();
        let mut probe_eol = false;
        for ((file, content), conversion) in files.iter().zip(&contents).zip(&conversions) {
            let (Some(content), Some(conversion)) = (content, conversion) else {
                continue;
            };
            if !content.bytes.contains(&b'\r') && !conversion.encoded {
                continue;
            }
            consulted.push(file.path.clone());
            probe_eol = context.single_file
                && sides.probe_eol
                && files.len() == 1
                && !parsed.binary.contains(&file.path)
                && conversion.auto_eol
                && content.bytes.windows(2).any(|pair| pair == b"\r\n");
        }
        consulted.sort();
        let probed = if probe_eol {
            self.read_index_entries(&context.cwd, &consulted, sides.env, true)
                .await?
        } else {
            let missing: Vec<String> = consulted
                .iter()
                .filter(|path| !context.index.contains_key(&key(sides.env, path)))
                .cloned()
                .collect();
            if !missing.is_empty() {
                let mut found = self
                    .read_index_entries(&context.cwd, &missing, sides.env, false)
                    .await?
                    .unwrap_or_default();
                for path in missing {
                    let entry = found.remove(&path);
                    context.index.insert(key(sides.env, &path), entry);
                }
            }
            None
        };

        let parts = entries.into_iter().zip(conversions).zip(contents);
        for ((file, slot), ((entry, conversion), content)) in
            files.iter_mut().zip(&mut shown).zip(parts)
        {
            let Some(conversion) = conversion else {
                continue;
            };
            let (pending, content_tag, new_content, index) = match entry {
                Entry::Done => continue,
                Entry::Resolved(pending, tag, new_content) => {
                    (pending, tag, new_content, IndexEntry::default())
                }
                Entry::File(pending, _) => {
                    let Some(content) = content else { continue };
                    // Sorted above, and one entry for each of many files.
                    let index = if consulted.binary_search(&file.path).is_err() {
                        Some(IndexEntry::default())
                    } else if probe_eol {
                        probed
                            .as_ref()
                            .and_then(|found| found.get(&file.path).cloned())
                    } else {
                        context
                            .index
                            .get(&key(sides.env, &file.path))
                            .cloned()
                            .flatten()
                    };
                    let Some(index) = index else { continue };
                    let tag = format!("wt-{}", content.hash);
                    let new_content = NewContent::Bytes {
                        bytes: Arc::clone(&content.bytes),
                        filter_path: conversion.may_convert.then(|| file.path.clone()),
                        lf_index: index.lf_index,
                    };
                    (pending, tag, new_content, index)
                }
            };
            let mut payload = conversion.payload;
            if !index.entry.is_empty() {
                payload.push_str("\0idx:");
                payload.push_str(&index.entry);
            }
            let fingerprint = format!(
                "{}:{content_tag}-{}:{}",
                pending.old_tag,
                short(payload.as_bytes()),
                pending.status
            );
            file.fingerprint = TrimmedNonEmptyString::new(fingerprint).ok();
            if context.single_file
                && let Some(meta) = parsed.raw.get(&file.path)
            {
                *slot = Some(Shown {
                    meta: meta.clone(),
                    binary: parsed.binary.contains(&file.path),
                    new_content,
                });
            }
        }
        Ok((files, shown))
    }

    /// Whether a patch section diffed exactly the blobs and modes a fingerprint
    /// hashed.
    async fn patch_shows_content(
        &self,
        cwd: &Path,
        file: &ReviewDiffFileStat,
        shown: &Shown,
        section: &str,
        env: &Env,
    ) -> Result<bool> {
        let meta = &shown.meta;
        let header = parse_header(section);
        if header.binary != shown.binary || (header.oids.is_none() && header.hunks) {
            return Ok(false);
        }
        if let Some(previous) = &file.previous_path {
            if header.renamed_from.as_ref() != Some(previous)
                || header.renamed_to.as_ref() != Some(&file.path)
            {
                return Ok(false);
            }
        } else {
            if header.renamed_from.is_some() || header.renamed_to.is_some() {
                return Ok(false);
            }
            // Without a rename both names are as long, spaces and quotes too.
            let line = section
                .strip_prefix("diff --git ")
                .and_then(|rest| rest.split('\n').next())
                .unwrap_or_default();
            let middle = line.len() / 2;
            if line.as_bytes().get(middle) != Some(&b' ')
                || unquote(&line[..middle]) != format!("a/{}", file.path)
                || unquote(&line[middle + 1..]) != format!("b/{}", file.path)
            {
                return Ok(false);
            }
        }
        // No mode in the header: git saw the same one on both sides.
        let (old_mode, new_mode) = match (header.old_mode, header.new_mode) {
            (None, None) => (Some(meta.old_mode.as_str()), Some(meta.old_mode.as_str())),
            modes => modes,
        };
        if old_mode != Some(meta.old_mode.as_str()) || new_mode != Some(meta.new_mode.as_str()) {
            return Ok(false);
        }
        let (old_oid, new_oid) = header
            .oids
            .unwrap_or((meta.old_oid.as_str(), meta.old_oid.as_str()));
        if old_oid != meta.old_oid {
            return Ok(false);
        }
        let (bytes, filter_path, lf_index) = match &shown.new_content {
            NewContent::Oid(oid) => return Ok(new_oid == oid),
            NewContent::Bytes {
                bytes,
                filter_path,
                lf_index,
            } => (bytes, filter_path, *lf_index),
        };
        let matches_raw = blob_id(bytes, new_oid.len()) == new_oid;
        let Some(filter_path) = filter_path else {
            return Ok(matches_raw);
        };
        if !matches_raw && (!lf_index || shown.binary) {
            return Ok(false);
        }
        let path = format!("--path={filter_path}");
        let exec = Exec::new(
            "GitVcsDriver.getReviewDiffPreview.hashObject",
            cwd,
            ["hash-object", &path, "--stdin"],
        )
        .env(env)
        .stdin(bytes)
        .allow_failure()
        .max_output(1024);
        let filtered = unless_cancelled(self.run_git(exec).await)?
            .filter(|ran| ran.exit_code == 0)
            .map_or_else(String::new, |ran| {
                talia_prims::js::trim(&ran.stdout).to_owned()
            });
        if filtered != new_oid {
            return Ok(false);
        }
        // Git keeps CRLF when the index already has it, so prove that newlines
        // are all that changed.
        Ok(matches_raw || blob_id(&crlf_to_lf(bytes), new_oid.len()) == new_oid)
    }

    /// A file read's patch reads the repository again after its stat. A
    /// fingerprint stays only when the patch shows the hashed content and
    /// `after`, a stat taken since with nothing remembered, agrees.
    pub(crate) async fn confirm_fingerprints(
        &self,
        cwd: &Path,
        mut files: Vec<ReviewDiffFileStat>,
        shown: &[Option<Shown>],
        patch: &str,
        env: &Env,
        after: &[ReviewDiffFileStat],
    ) -> Result<Vec<ReviewDiffFileStat>> {
        let sections = sections(patch);
        let matched = sections.len() == files.len();
        for (index, file) in files.iter_mut().enumerate() {
            if file.fingerprint.is_none() {
                continue;
            }
            let section = matched
                .then(|| sections[index])
                .zip(shown.get(index).and_then(Option::as_ref));
            let patch_agrees = match section {
                Some((section, shown)) => {
                    self.patch_shows_content(cwd, file, shown, section, env)
                        .await?
                }
                None => false,
            };
            let stat_agrees = after.iter().any(|next| {
                next.path == file.path
                    && next.previous_path == file.previous_path
                    && next.fingerprint == file.fingerprint
            });
            if !(patch_agrees && stat_agrees) {
                file.fingerprint = None;
            }
        }
        Ok(files)
    }
}

/// `100644 <oid> 0` or `100755 <oid> 0`.
fn is_regular_stage_zero(stage: &str) -> bool {
    let mut parts = stage.split(' ');
    matches!(parts.next(), Some("100644" | "100755"))
        && parts.next().is_some_and(is_hex)
        && parts.next() == Some("0")
        && parts.next().is_none()
}
