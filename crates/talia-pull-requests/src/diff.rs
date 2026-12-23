//! `pullRequests.diff` on GitHub (`getPullRequestDiff`): the whole patch, or
//! the changed files page by page when GitHub refuses to send one, one
//! commit's, or one file GitHub withheld from the pages.

use std::collections::HashMap;

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::answers::About;
use crate::github::{Context, GitHubError, RestRequest, RestResponse, carrying};
use crate::list::{Listing, Repository};
use crate::summary::ReadFailure;

const OPERATION: &str = "getPullRequestDiff";
const MAX_BYTES: usize = 8 * 1024 * 1024;
const WITHHELD_MAX_BYTES: usize = 32 * 1024 * 1024;
const WITHHELD_MAX_LINE: usize = 1_000;
const TIMEOUT: Duration = Duration::from_secs(60);
const PAGE_SIZE: usize = 30;
const TTL_MS: i64 = 60_000;
const COMMIT_TTL_MS: i64 = 10 * 60_000;
/// How old a patch may be to be given at once (`DIFF_STALE_WINDOW`).
const STALE_MS: i64 = 10 * 60_000;
/// A patch longer than this is read again rather than kept.
const KEPT_BYTES: usize = 512 * 1024;
const ENTRY: &str = "diff --git ";

struct Named {
    key: String,
    about: About,
    repository: Repository,
    ttl: i64,
}

enum Failed {
    GitHub(GitHubError),
    Told(&'static str),
}

impl From<GitHubError> for Failed {
    fn from(error: GitHubError) -> Self {
        Self::GitHub(error)
    }
}

const UNREADABLE: Failed =
    Failed::Told("GitHub returned an unreadable getPullRequestDiff response.");

fn told(detail: &str) -> Value {
    json!({
        "_tag": "PullRequestOperationError",
        "operation": "diff",
        "detail": detail,
    })
}

impl Listing {
    /// Upstream's `pullRequests.diff`, or its error. A patch read in the last
    /// ten minutes is given at once, and one past its time is read again behind
    /// it (`staleDiff`).
    pub async fn diff(self: &Arc<Self>, input: &Value) -> Result<Value, Value> {
        let input = self.with_listed_commit(input).await?;
        let found = self.diff_named(&input).await?;
        if let Some(held) = self.held(&found.key, found.ttl, found.ttl) {
            return Ok(held);
        }
        if let Some(old) = self.held(&found.key, STALE_MS, STALE_MS) {
            let this = Arc::clone(self);
            let read = async move {
                if let Err(error) = this.diff_read(&input, &found).await {
                    tracing::warn!(%error, "a diff could not be read again behind the earlier one");
                }
            };
            self.behind.spawn(carrying(read));
            return Ok(old);
        }
        self.diff_read(&input, &found).await
    }

    /// `input` with its commit named in full, where the forge needs that to be
    /// one the pull request lists.
    async fn with_listed_commit(&self, input: &Value) -> Result<Value, Value> {
        let mut input = input.clone();
        if let Some(wanted) = input["commit"].as_str()
            && self.on_gitlab(&input).await.is_none()
            && self.on_forgejo(&input).await.is_none()
            && self.on_bitbucket(&input).await.is_none()
            && self.on_azure(&input).await.is_none()
            && self.on_gitcafe(&input).await.is_none()
            && self.on_tanstack(&input).await.is_none()
        {
            let wanted = wanted.to_lowercase();
            input["commit"] = json!(self.listed_commit(&input, "diff", &wanted).await?);
        }
        Ok(input)
    }

    /// What a diff is held under, and whose it is.
    async fn diff_named(&self, input: &Value) -> Result<Named, Value> {
        let repository = if let Some((_, repository)) = self.on_gitlab(input).await {
            repository
        } else if let Some((_, repository)) = self.on_forgejo(input).await {
            repository
        } else if let Some((_, repository)) = self.on_bitbucket(input).await {
            repository
        } else if let Some((_, repository)) = self.on_azure(input).await {
            repository
        } else if let Some((_, repository)) = self.on_gitcafe(input).await {
            repository
        } else if let Some((_, repository)) = self.on_tanstack(input).await {
            repository
        } else if let Some((_, repository)) = self.on_origin(input).await {
            repository
        } else {
            self.addressed(input).await?
        };
        let number = input["number"].as_u64().unwrap_or_default();
        let ttl = if input["commit"].is_string() {
            COMMIT_TTL_MS
        } else {
            TTL_MS
        };
        let about = About::of(&repository, number);
        // A push makes a new key once a detail or a summary has seen it, so
        // the patch of the earlier head is not given for it. A commit's diff
        // never changes.
        let updated = if input["commit"].is_string() {
            None
        } else {
            self.readings.updated_at(&about)
        };
        Ok(Named {
            key: format!("diff {} {} {input}", repository.login, json!(updated)),
            about,
            repository,
            ttl,
        })
    }

    /// The diff as held while it is good, else from the host, one read for all
    /// who ask at once.
    async fn diff_read(&self, input: &Value, named: &Named) -> Result<Value, Value> {
        let flight = self.flight(named.key.clone());
        let _flight = flight.lock().await;
        if let Some(held) = self.held(&named.key, named.ttl, named.ttl) {
            return Ok(held);
        }
        let mark = self.mark(&named.about);
        let found = if let Some((glab, repository)) = self.on_gitlab(input).await {
            self.gitlab_diff(glab, &repository, input).await?
        } else if let Some((gt, repository)) = self.on_forgejo(input).await {
            self.forgejo_diff(gt, &repository, input).await?
        } else if let Some((api, repository)) = self.on_bitbucket(input).await {
            self.bitbucket_diff(api, &repository, input).await?
        } else if let Some((pages, repository)) = self.on_azure(input).await {
            self.azure_diff(pages, &repository, input).await?
        } else if let Some((api, repository)) = self.on_gitcafe(input).await {
            self.gitcafe_diff(api, &repository, input).await?
        } else if let Some((api, repository)) = self.on_tanstack(input).await {
            self.tanstack_diff(api, &repository, input).await?
        } else if let Some((pages, repository)) = self.on_origin(input).await {
            self.origin_diff(pages, &repository, input).await?
        } else {
            let found = self.patch(&named.repository, input).await;
            found.map_err(|failed| match failed {
                Failed::Told(detail) => told(detail),
                Failed::GitHub(error) => {
                    let mut wire = ReadFailure::from(error).wire();
                    if wire["_tag"] == "PullRequestOperationError" {
                        wire["operation"] = json!("diff");
                    }
                    wire
                }
            })?
        };
        if self.mark(&named.about) != mark {
            return Ok(found);
        }
        let about = named.about.clone();
        if found["patch"].as_str().map_or(0, str::len) <= KEPT_BYTES {
            self.hold_about(named.key.clone(), about.clone(), found.clone());
        }
        // Which files it names is kept also where the patch is not; one
        // withheld file is not the page's file list.
        if input["path"].is_null() {
            let key = paths_key(input, &named.repository.login);
            self.hold_about(key, about, changed_paths(&found));
        }
        Ok(found)
    }

    /// Whether the diff the pull request shows has this pair of paths
    /// (`changesFile`): the credential must not read any other file. Never by
    /// an earlier diff past its time.
    pub(crate) async fn changes_file(&self, input: &Value) -> Result<bool, Value> {
        let wanted = json!([input["oldPath"], input["newPath"]]);
        // TanStack Source lists the files whole, apart from the patch, which
        // may leave some out. A diff already read is answered from its patch.
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let number = input["number"].as_u64().unwrap_or_default();
            let key = paths_key(input, &repository.login);
            let slice = match self.held(&key, TTL_MS, TTL_MS) {
                Some(slice) => slice,
                None => {
                    let about = About::of(&repository, number);
                    let mark = self.mark(&about);
                    let listed = self.tanstack_changed_paths(api, &repository, number);
                    let slice = json!({ "files": listed.await?, "nextCursor": null });
                    self.hold_read(key, about, mark, slice.clone());
                    slice
                }
            };
            let files = slice["files"].as_array();
            return Ok(files.is_some_and(|files| files.contains(&wanted)));
        }
        let mut page = Map::new();
        for field in ["projectId", "repository", "host", "number", "commit"] {
            if let Some(value) = input.get(field) {
                page.insert(field.to_owned(), value.clone());
            }
        }
        let mut page = self.with_listed_commit(&Value::Object(page)).await?;
        loop {
            let named = self.diff_named(&page).await?;
            let paths = paths_key(&page, &named.repository.login);
            let slice = match self.held(&paths, TTL_MS, TTL_MS) {
                Some(slice) => slice,
                // GitCafe lists paths without their hunks, in larger pages.
                None if let Some((api, repository)) = self.on_gitcafe(&page).await => {
                    let mark = self.mark(&named.about);
                    let found = self.gitcafe_paths(api, &repository, &page).await?;
                    self.hold_read(paths, named.about.clone(), mark, found.clone());
                    found
                }
                None => changed_paths(&self.diff_read(&page, &named).await?),
            };
            let files = slice["files"].as_array();
            if files.is_some_and(|files| files.contains(&wanted)) {
                return Ok(true);
            }
            let next = &slice["nextCursor"];
            // A cursor handed out twice would walk for ever.
            if next.is_null() || *next == page["cursor"] {
                return Ok(false);
            }
            page["cursor"] = next.clone();
        }
    }

    /// A host reads a commit's diff from the repository, not from the pull
    /// request, so only a commit the pull request lists is asked for
    /// (`withListedCommit`).
    pub(crate) async fn listed_commit(
        &self,
        input: &Value,
        operation: &str,
        wanted: &str,
    ) -> Result<String, Value> {
        let mut of = input.as_object().cloned().unwrap_or_default();
        for key in ["commit", "cursor", "path"] {
            of.remove(key);
        }
        let activity = self.activity(&Value::Object(of)).await?;
        let sha = (7..=64).contains(&wanted.len()) && wanted.chars().all(|c| c.is_ascii_hexdigit());
        let mut listed = activity["commits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|commit| commit["oid"].as_str())
            .filter(|oid| sha && oid.to_lowercase().starts_with(wanted));
        match (listed.next(), listed.next()) {
            (Some(oid), None) => Ok(oid.to_owned()),
            _ => {
                let mut error = told("This commit is not part of the change request.");
                error["operation"] = json!(operation);
                error["reason"] = json!("not-found");
                Err(error)
            }
        }
    }

    async fn patch(&self, repository: &Repository, input: &Value) -> Result<Value, Failed> {
        let number = input["number"].as_u64().unwrap_or_default();
        let name = &repository.name;
        let commit = input["commit"].as_str();
        let whole = |max| {
            let path = match commit {
                None => format!("repos/{name}/pulls/{number}"),
                Some(sha) => format!("repos/{name}/commits/{sha}"),
            };
            let mut request = RestRequest::get(path);
            request.accept = Some("application/vnd.github.diff");
            request.max_bytes = Some(max);
            self.ask(repository, request)
        };
        if let Some(path) = input["path"].as_str() {
            let response = whole(WITHHELD_MAX_BYTES).await?;
            let section = file_section(&response.body, path);
            return match section.filter(|_| !response.truncated) {
                Some(section) => Ok(json!({
                    "patch": cut_long_lines(section, WITHHELD_MAX_LINE),
                    "truncated": false,
                    "nextCursor": null,
                })),
                None => Err(UNREADABLE),
            };
        }
        if let Some(cursor) = input["cursor"].as_str() {
            let page = cursor_page(cursor).ok_or(Failed::Told(
                "The diff cursor was not one this pull request handed out.",
            ))?;
            return self.files_page(repository, number, page, commit).await;
        }
        // A withheld file is cut from the whole diff, so it can be read unless
        // GitHub refuses that.
        let readable = async |listing: &Self| {
            let mut slice = listing.files_page(repository, number, 1, commit).await?;
            slice["withheldFilesReadable"] = json!(true);
            Ok(slice)
        };
        if commit.is_some() {
            return readable(self).await;
        }
        let first = match whole(MAX_BYTES).await {
            Ok(response) if response.truncated => readable(self).await,
            Ok(response) => Ok(json!({
                "patch": response.body,
                "truncated": false,
                "nextCursor": null,
            })),
            Err(error) => Err(error.into()),
        };
        match first {
            // Above 300 files or about 20,000 lines GitHub refuses the whole
            // diff, and then any single file of it too.
            Err(Failed::GitHub(refusal @ GitHubError::Response { .. })) => self
                .files_page(repository, number, 1, commit)
                .await
                .map_err(|_| Failed::GitHub(refusal)),
            found => found,
        }
    }

    async fn ask(
        &self,
        repository: &Repository,
        mut request: RestRequest,
    ) -> Result<RestResponse, GitHubError> {
        request.timeout = Some(TIMEOUT);
        let context = Context::new(&repository.host, OPERATION);
        self.github.rest(&context, request).await
    }

    async fn files_page(
        &self,
        repository: &Repository,
        number: u64,
        page: u64,
        commit: Option<&str>,
    ) -> Result<Value, Failed> {
        let name = &repository.name;
        let paging = format!("per_page={PAGE_SIZE}&page={page}");
        let path = match commit {
            None => format!("repos/{name}/pulls/{number}/files?{paging}"),
            Some(sha) => format!("repos/{name}/commits/{sha}?{paging}"),
        };
        let mut request = RestRequest::get(path);
        request.max_bytes = Some(MAX_BYTES);
        let response = self.ask(repository, request).await?;
        if response.truncated {
            return Err(UNREADABLE);
        }
        let mut body = response.json().ok_or(UNREADABLE)?;
        if commit.is_some() {
            if !body.is_object() {
                return Err(UNREADABLE);
            }
            body = match body["files"].take() {
                Value::Null => json!([]),
                files => files,
            };
        }
        let files = body.as_array().ok_or(UNREADABLE)?;
        let mut slice = files_patch(files);
        let next = (files.len() >= PAGE_SIZE).then(|| (page + 1).to_string());
        slice.insert("nextCursor".to_owned(), json!(next));
        Ok(Value::Object(slice))
    }
}

fn cursor_page(cursor: &str) -> Option<u64> {
    let digits =
        cursor.len() <= 7 && !cursor.starts_with('0') && cursor.chars().all(|c| c.is_ascii_digit());
    digits.then(|| cursor.parse().ok()).flatten()
}

/// The patch of a page of the files API, which leaves out the `diff --git`
/// headers a patch viewer needs.
fn files_patch(files: &[Value]) -> Map<String, Value> {
    let mut patch = String::new();
    let mut omitted = Vec::new();
    for file in files {
        let Some(filename) = file["filename"].as_str() else {
            continue;
        };
        let hunks = file["patch"].as_str().unwrap_or_default();
        let status = file["status"].as_str().unwrap_or_default();
        let status = talia_prims::js::trim(status).to_lowercase();
        let additions = file["additions"].as_u64().unwrap_or_default();
        let deletions = file["deletions"].as_u64().unwrap_or_default();
        let changed = additions + deletions > 0;
        // A rename without hunks is complete. Without hunks anything else that
        // changed leaves a gap: GitHub drops large patches.
        if hunks.is_empty() && (changed || status == "modified") {
            omitted.push(json!({
                "path": filename,
                "additions": additions,
                "deletions": deletions,
            }));
        }
        let old = file["previous_filename"]
            .as_str()
            .filter(|old| status == "renamed" && !old.is_empty())
            .unwrap_or(filename);
        let before = quoted(&format!("a/{old}"));
        let after = quoted(&format!("b/{filename}"));
        let _ = writeln!(patch, "{ENTRY}{before} {after}");
        match status.as_str() {
            "added" => patch.push_str("new file mode 100644\n"),
            "removed" => patch.push_str("deleted file mode 100644\n"),
            "renamed" => {
                let similarity = if !hunks.is_empty() || changed { 0 } else { 100 };
                let _ = write!(
                    patch,
                    "similarity index {similarity}%\nrename from {}\nrename to {}\n",
                    quoted(old),
                    quoted(filename)
                );
            }
            _ => {}
        }
        let before = if status == "added" {
            "/dev/null"
        } else {
            &before
        };
        let after = if status == "removed" {
            "/dev/null"
        } else {
            &after
        };
        let _ = writeln!(patch, "--- {before}\n+++ {after}");
        patch.push_str(hunks);
        if !hunks.is_empty() && !hunks.ends_with('\n') {
            patch.push('\n');
        }
    }
    let mut slice = Map::new();
    slice.insert("patch".to_owned(), json!(patch));
    slice.insert("truncated".to_owned(), json!(!omitted.is_empty()));
    if !omitted.is_empty() {
        slice.insert("omittedFileStats".to_owned(), json!(omitted));
    }
    slice
}

/// A path as Git writes it in a patch header.
pub(crate) fn quoted(path: &str) -> String {
    if !path
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_ascii_control())
    {
        return path.to_owned();
    }
    let mut written = String::from("\"");
    for c in path.chars() {
        match c {
            '"' => written.push_str("\\\""),
            '\\' => written.push_str("\\\\"),
            '\u{7}' => written.push_str("\\a"),
            '\u{8}' => written.push_str("\\b"),
            '\t' => written.push_str("\\t"),
            '\n' => written.push_str("\\n"),
            '\u{b}' => written.push_str("\\v"),
            '\u{c}' => written.push_str("\\f"),
            '\r' => written.push_str("\\r"),
            c if c.is_ascii_control() => {
                let _ = write!(written, "\\{:03o}", u32::from(c));
            }
            c => written.push(c),
        }
    }
    written.push('"');
    written
}

/// Undoes [`quoted`], and Git's octal escapes of single bytes.
pub(crate) fn unquoted(token: &str) -> String {
    let body = token
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(token);
    let mut bytes = Vec::with_capacity(body.len());
    let mut rest = body.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        rest = after;
        if first != b'\\' {
            bytes.push(first);
            continue;
        }
        let named = after.first().and_then(|escaped| match escaped {
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            b'a' => Some(7),
            b'b' => Some(8),
            b'f' => Some(12),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'v' => Some(11),
            _ => None,
        });
        let octal = after.get(..3).and_then(|digits| {
            let digits = std::str::from_utf8(digits).ok()?;
            let all = digits.bytes().all(|d| (b'0'..=b'7').contains(&d));
            all.then(|| u32::from_str_radix(digits, 8).ok()).flatten()
        });
        if let Some(named) = named {
            bytes.push(named);
            rest = &after[1..];
        } else if let Some(octal) = octal {
            bytes.push(u8::try_from(octal & 0xff).unwrap_or_default());
            rest = &after[3..];
        } else {
            bytes.push(b'\\');
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The two paths a `diff --git` line names. Unquoted paths with spaces are
/// only told apart when both sides are the same.
fn header_paths(rest: &str) -> [Option<String>; 2] {
    let side = |token: &str, prefix: &str| unquoted(token).strip_prefix(prefix).map(str::to_owned);
    if rest.starts_with('"') {
        let mut escaped = false;
        let end = rest.char_indices().skip(1).find(|(_, c)| {
            let ends = *c == '"' && !escaped;
            escaped = *c == '\\' && !escaped;
            ends
        });
        return match end.and_then(|(end, _)| Some((end, rest[end + 1..].strip_prefix(' ')?))) {
            Some((end, second)) => [side(&rest[..=end], "a/"), side(second, "b/")],
            None => [None, None],
        };
    }
    if rest.ends_with('"') {
        return match rest.split_once(" \"") {
            Some((first, second)) => [side(first, "a/"), side(&format!("\"{second}"), "b/")],
            None => [None, None],
        };
    }
    if !rest.starts_with("a/") {
        return [None, None];
    }
    let splits: Vec<usize> = rest.match_indices(" b/").map(|(at, _)| at).collect();
    let same = splits
        .iter()
        .find(|&&at| rest.get(2..at) == rest.get(at + 3..));
    let chosen = same.or_else(|| (splits.len() == 1).then(|| &splits[0]));
    match chosen {
        Some(&at) => [
            rest.get(2..at).map(str::to_owned),
            rest.get(at + 3..).map(str::to_owned),
        ],
        None => [None, None],
    }
}

/// Where the paths of one page of a diff are kept.
fn paths_key(input: &Value, login: &str) -> String {
    format!(
        "paths {login} {} {} {} {} {} {}",
        input["projectId"],
        input["host"],
        input["repository"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase(),
        input["number"],
        input["cursor"],
        input["commit"],
    )
}

/// The `[old, new]` of every file a page of a diff names, and where the next
/// page starts (`parseDiffFilePaths`).
fn changed_paths(slice: &Value) -> Value {
    let patch = slice["patch"].as_str().unwrap_or_default();
    let next = |from: usize| {
        let found = patch[from..].find(&format!("\n{ENTRY}"));
        found.map(|at| from + at + 1)
    };
    let mut start = if patch.starts_with(ENTRY) {
        Some(0)
    } else {
        next(0)
    };
    let mut files = Vec::new();
    while let Some(at) = start {
        start = next(at);
        let section = &patch[at..start.unwrap_or(patch.len())];
        let [old, new] = section_sides(section.strip_suffix('\n').unwrap_or(section));
        if old.is_some() || new.is_some() {
            files.push(json!([
                old.as_ref().or(new.as_ref()),
                new.as_ref().or(old.as_ref())
            ]));
        }
    }
    json!({ "files": files, "nextCursor": slice["nextCursor"] })
}

/// The head's blob of each file of a patch that has an `index` line, by the
/// path the file has (`parseDiffFileRevisions`).
pub(crate) fn file_revisions(patch: &str) -> HashMap<String, String> {
    let next = |from: usize| {
        let found = patch[from..].find(&format!("\n{ENTRY}"));
        found.map(|at| from + at + 1)
    };
    let mut start = if patch.starts_with(ENTRY) {
        Some(0)
    } else {
        next(0)
    };
    let mut revisions = HashMap::new();
    while let Some(at) = start {
        start = next(at);
        let section = &patch[at..start.unwrap_or(patch.len())];
        let section = section.strip_suffix('\n').unwrap_or(section);
        let header = section.split_once("\n@@").map_or(section, |(head, _)| head);
        let index = header
            .split('\n')
            .filter_map(|line| line.strip_prefix("index "))
            .next_back();
        // `old..new mode`.
        let head = index
            .and_then(|index| index.split_once(".."))
            .and_then(|(_, after)| after.split(' ').next())
            .filter(|head| !head.is_empty());
        let path = section_path(section).filter(|path| !path.is_empty());
        if let (Some(path), Some(head)) = (path, head) {
            revisions.insert(path, head.to_owned());
        }
    }
    revisions
}

/// The path a section of a patch is about: the new one, or the old one.
fn section_path(section: &str) -> Option<String> {
    let [old, new] = section_sides(section);
    new.or(old)
}

/// The old and new paths a section's header lines name.
fn section_sides(section: &str) -> [Option<String>; 2] {
    let header = section
        .split_once("\n@@")
        .map_or(section, |(header, _)| header);
    let mut lines = header.split('\n');
    let first = lines.next().and_then(|line| line.strip_prefix(ENTRY));
    let Some(first) = first else {
        return [None, None];
    };
    let [mut old, mut new] = header_paths(first);
    // Git ends a name with a tab when it holds a space.
    let side = |rest: &str, prefix: &str| {
        let token = rest.split_once('\t').map_or(rest, |(token, _)| token);
        (token != "/dev/null").then(|| {
            let path = unquoted(token);
            path.strip_prefix(prefix).map(str::to_owned).unwrap_or(path)
        })
    };
    for line in lines {
        if let Some(rest) = line.strip_prefix("copy from ") {
            old = Some(unquoted(rest));
        } else if let Some(rest) = line.strip_prefix("copy to ") {
            new = Some(unquoted(rest));
        } else if let Some(rest) = line.strip_prefix("rename from ") {
            old = Some(unquoted(rest));
        } else if let Some(rest) = line.strip_prefix("rename to ") {
            new = Some(unquoted(rest));
        } else if let Some(rest) = line.strip_prefix("--- ") {
            old = side(rest, "a/");
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            new = side(rest, "b/");
        }
    }
    [old, new]
}

/// The one file's section of a patch of many.
fn file_section<'a>(patch: &'a str, path: &str) -> Option<&'a str> {
    let next = |from: usize| {
        let found = patch[from..].find(&format!("\n{ENTRY}"));
        found.map(|at| from + at + 1)
    };
    let mut start = if patch.starts_with(ENTRY) {
        Some(0)
    } else {
        next(0)
    };
    while let Some(at) = start {
        let end = next(at);
        let section = &patch[at..end.unwrap_or(patch.len())];
        if section_path(section).as_deref() == Some(path) {
            return Some(section);
        }
        start = end;
    }
    None
}

/// `1234567` as `1,234,567`.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut written = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            written.push(',');
        }
        written.push(digit);
    }
    written
}

/// Cuts hunk lines past `max` characters, as JavaScript counts them, and says
/// how much was cut. Headers stay whole.
fn cut_long_lines(patch: &str, max: usize) -> String {
    let mut in_body = false;
    let lines = patch.split('\n').map(|line| {
        if line.starts_with(ENTRY) {
            in_body = false;
        } else if line.starts_with("@@") {
            in_body = true;
        }
        let (content, end) = match line.strip_suffix('\r') {
            Some(content) => (content, "\r"),
            None => (line, ""),
        };
        let length: usize = content.chars().map(char::len_utf16).sum();
        if !in_body || length <= max + 1 {
            return line.to_owned();
        }
        let (mut kept, mut bytes) = (0, 0);
        for c in content.chars() {
            if kept + c.len_utf16() > max + 1 {
                break;
            }
            kept += c.len_utf16();
            bytes += c.len_utf8();
        }
        format!(
            "{} …[{} more characters]{end}",
            &content[..bytes],
            grouped(length - kept)
        )
    });
    lines.collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::file_revisions;
    #[test]
    fn the_head_blob_of_each_file_is_read_from_a_patch() {
        let patch = "diff --git a/a b b/a b\nindex 111..222 100644\n--- a/a b\t\n+++ b/a b\t\n\
                     @@ -1 +1 @@\n-index 9..9\n+x\n\
                     diff --git a/gone b/gone\ndeleted file mode 100644\nindex 333..000\n\
                     --- a/gone\n+++ /dev/null\n\
                     diff --git a/old b/new\nsimilarity index 90%\nrename from old\nrename to new\n\
                     index 444..555 100644\n\
                     diff --git \"a/q\\ttab\" \"b/q\\ttab\"\nindex 1..2\n\
                     diff --git a/mode b/mode\nold mode 100644\nnew mode 100755\n";
        let mut found: Vec<(String, String)> = file_revisions(patch).into_iter().collect();
        found.sort();
        let expected = [
            ("a b", "222"),
            ("gone", "000"),
            ("new", "555"),
            ("q\ttab", "2"),
        ];
        assert_eq!(found, expected.map(|(a, b)| (a.to_owned(), b.to_owned())));
    }

    use super::{file_section, grouped, quoted, section_path, unquoted};

    #[test]
    fn a_path_is_read_back_as_it_was_quoted() {
        let path = "a/odd \"name\"\twith\\marks\u{1}.txt";
        assert_eq!(unquoted(&quoted(path)), path);
        assert_eq!(unquoted("\"a/\\303\\251.txt\""), "a/é.txt");
    }

    #[test]
    fn a_section_is_found_by_the_path_it_is_about() {
        let patch = "diff --git a/x y b/x y\nold mode 100644\nnew mode 100755\n\
                     diff --git a/o b/n\nrename from o\nrename to n\n\
                     diff --git a/gone b/gone\n--- a/gone\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n";
        assert!(file_section(patch, "x y").is_some_and(|found| found.contains("100755")));
        assert!(file_section(patch, "n").is_some_and(|found| found.contains("rename")));
        assert!(file_section(patch, "o").is_none());
        assert!(file_section(patch, "gone").is_some());
        assert_eq!(
            section_path("diff --git \"a/q\\t\" \"b/q\\t\""),
            Some("q\t".to_owned())
        );
        assert_eq!(grouped(1_234_567), "1,234,567");
    }
}
